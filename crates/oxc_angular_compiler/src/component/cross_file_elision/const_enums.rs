//! What an imported type name ends at, for the class metadata `type:` of a
//! constructor parameter. ngtsc's full and partial `typeToValue` write
//! `undefined` when the symbol at the end of the type name is a `ConstEnum`
//! (#623) or has no value declaration (an interface or type alias), wherever
//! it is declared: a source file, a `.d.ts` file or a package's typings,
//! reached through named imports, namespace imports, re-exports,
//! namespaces (`k.NS.Inner`) and `import X = NS.Inner` aliases. The member
//! values of a `const enum` are kept too, so a read of one (`E.A`) can be
//! inlined like TypeScript does.
//!
//! Each file read is kept as an [`EnumShape`]: its imports, `const enum`s,
//! types, values, namespaces and exports. A type name is followed through
//! them the way TypeScript resolves its symbol. Anything that can't be
//! followed gives [`PathEnd::Unknown`], and the caller keeps today's output.
//!
//! The shapes are kept for the whole process (see [`super::modules`]): each
//! transform call has its own analyzer, a package's typings are large
//! (`@angular/core` reads about 670 KB), and a dev server or watch build
//! compiles the files importing one project file again and again.

use std::cell::OnceCell;
use std::path::Path;

use oxc_ast::ast::{
    BindingIdentifier, Declaration, ExportDefaultDeclarationKind, ImportDeclarationSpecifier,
    Program, Statement, TSEnumDeclaration, TSImportEqualsDeclaration, TSModuleReference,
    TSNamespaceDeclarationBody, TSSignature,
};
use oxc_semantic::{Scoping, SemanticBuilder};
use rustc_hash::{FxHashMap, FxHashSet};

use super::modules::{FileId, Searched};
use super::{CrossFileAnalyzer, Inner, MAX_EXPORT_CHAIN};
use crate::component::ambient_enum_reads::{EnumMembers, enum_members};
use crate::component::value_types::may_be_class;

/// Names in one scope: a file's top level, or the exported members of the
/// namespaces of one name.
type Scope = FxHashMap<String, Binding>;

/// What a name is bound to in a [`Scope`]. One name can be a `const enum`
/// and a namespace at once: TypeScript merges them.
#[derive(Debug, Default, Clone)]
struct Binding {
    /// A `const enum` declares the name.
    const_enum: bool,
    /// A `const enum` with a body (outside a `declare` context or `.d.ts`
    /// file) declares the name: it keeps a runtime object.
    concrete_enum: bool,
    /// The member values of the `const enum`s declaring the name, those that
    /// can be evaluated.
    enum_members: EnumMembers,
    /// An interface or type alias declares the name.
    type_decl: bool,
    /// A value declares the name: a class, function, variable, plain enum,
    /// `import X = require(...)` or a namespace holding more than types.
    value_decl: bool,
    /// The type of the value may have a construct signature.
    may_be_class: bool,
    /// A plain enum, a type alias or an interface that can be called declares
    /// the name (see [`ExportedType::declared`]).
    described: bool,
    /// `import X = A.B`: the name it aliases, until [`resolve_aliases`]
    /// copies what that name is bound to.
    alias: Option<Vec<String>>,
    /// A namespace holding only types, namespaces and `export import X =
    /// A.B` aliases: it has a value when one of those aliases does (see
    /// [`settle_namespace_values`]).
    value_from_aliases: bool,
    /// A name a namespace declares without exporting it: it can't be read
    /// through the namespace, but an alias inside the same block can name it.
    local_only: bool,
    /// For a [`Self::local_only`] name, the namespace block declaring it
    /// ([`MANY_BLOCKS`] when blocks of a merged namespace both do).
    block: Option<u32>,
    /// For an alias, the namespace blocks it is declared in, outermost first.
    alias_blocks: Vec<u32>,
    /// The exported members of the namespaces declared under the name,
    /// across all their blocks.
    members: Option<Scope>,
    /// The import that binds the name (top level only).
    import: Option<Import>,
}

/// What an imported type name ends at (see
/// [`CrossFileAnalyzer::type_path_end`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum PathEnd {
    /// Anything that can't be followed: today's output.
    #[default]
    Unknown,
    /// A name with a value declaration: a class, function, variable, plain
    /// enum or a namespace holding more than types.
    Value,
    /// A `const enum`: no value in ngtsc's `typeToValue`.
    ConstEnum,
    /// Only an interface or type alias (no value declaration).
    NoValue,
}

/// What a type name of an import is to `emitDecoratorMetadata` (see
/// [`CrossFileAnalyzer::exported_type`]).
#[derive(Debug, Default)]
pub(crate) struct ExportedType {
    pub(crate) end: PathEnd,
    /// Whether an import or export on the way is written with `type`: the
    /// module then has no value to import under that name, even when the name
    /// ends at a class.
    pub(crate) type_only: bool,
    /// The member values of a `const enum`.
    pub(crate) const_enum: Option<EnumMembers>,
    /// Where a plain enum, a type alias or an interface that can be called is
    /// declared: the declaration says what such a type is at runtime.
    pub(crate) declared: Option<TypeDeclaration>,
    /// Whether it is a type merged with a value that is no class: TypeScript
    /// then describes the type (`interface X` and `const X = new
    /// InjectionToken<X>('x')`).
    pub(crate) is_type_first: bool,
}

/// A type that a file declares.
#[derive(Debug)]
pub(crate) struct TypeDeclaration {
    pub(super) file: FileId,
    /// The top-level name and the names read off it: `["NS", "Alias"]`.
    pub(super) path: Vec<String>,
}

impl TypeDeclaration {
    pub(crate) fn path(&self) -> &[String] {
        &self.path
    }
}

/// Where [`Inner::export_path`] ends.
struct End<'e> {
    binding: &'e Binding,
    file: FileId,
    /// The top-level name in `file`, and the names read off it.
    local: &'e str,
    rest: &'e [&'e str],
}

#[derive(Debug, Clone)]
enum Import {
    /// `import { name as local }`, or `import local` for `"default"`.
    Named { spec: String, name: String },
    /// `import * as local`.
    Namespace { spec: String },
}

#[derive(Debug)]
enum Export {
    /// `export const enum X`, `export { X as Y }`, `export default X`: the
    /// top-level binding it names.
    Local(String),
    /// `export { name as Y } from 'spec'`, `export type` too (see
    /// [`EnumShape::type_only_exports`]).
    From { spec: String, name: String },
    /// `export * as Y from 'spec'`.
    Namespace { spec: String },
    /// Anything else (`export default <expr>`, `export import X =
    /// require(...)`).
    Other,
}

/// What [`Inner::export_path`] needs to know about one file.
#[derive(Debug, Default)]
pub(super) struct EnumShape {
    locals: Scope,
    exports: FxHashMap<String, Export>,
    /// The specifiers of `export * from`, in source order, and whether each
    /// is an `export type *`.
    stars: Vec<(String, bool)>,
    /// `export =`: the module's exports can't be read.
    pub(super) opaque: bool,
    /// The exports written with `type` (`export type { X }`): the module has
    /// no value under that name, whatever the name ends at.
    type_only_exports: FxHashSet<String>,
    /// The imports written with `type`.
    type_only_imports: FxHashSet<String>,
}

/// What a walk of [`Inner::export_path`] went through.
#[derive(Debug, Default)]
struct Walked {
    /// The paths already looked at.
    seen: Searched,
    /// Whether an import or export on the way is written with `type`.
    type_only: bool,
}

impl CrossFileAnalyzer {
    /// What `path`, read from the module `import_source` (as `from_file`
    /// writes it), ends at: a `const enum`, a name with no value (only an
    /// interface or type alias, maybe merged with namespaces that hold only
    /// types), or [`PathEnd::Unknown`] when unsure. `path[0]` is the name the
    /// module exports (`"default"` for a default import), and the rest walks
    /// into namespaces: `k.NS.Inner` of `import * as k` is `["NS", "Inner"]`.
    /// Files read are recorded in [`Self::take_value_dependencies`].
    pub(crate) fn type_path_end(
        &self,
        import_source: &str,
        path: &[&str],
        from_file: &Path,
    ) -> PathEnd {
        self.export_end(import_source, path, from_file).0
    }

    /// [`Self::type_path_end`], and whether an import or export on the way is
    /// written with `type`: the module then has no value to import under that
    /// name, even when the name ends at a class.
    pub(crate) fn export_end(
        &self,
        import_source: &str,
        path: &[&str],
        from_file: &Path,
    ) -> (PathEnd, bool) {
        let Some(file) = self.inner.types_of(from_file, import_source) else {
            return (PathEnd::Unknown, false);
        };
        let mut walked = Walked::default();
        let end = self
            .inner
            .export_path(file, path, 0, &mut walked, &|end: &End<'_>| end.binding.path_end())
            .unwrap_or_default();
        (end, walked.type_only)
    }

    /// What `path` (as in [`Self::type_path_end`]) ends at, for
    /// `emitDecoratorMetadata`.
    pub(crate) fn exported_type(
        &self,
        import_source: &str,
        path: &[&str],
        from_file: &Path,
    ) -> ExportedType {
        let Some(file) = self.inner.types_of(from_file, import_source) else {
            return ExportedType::default();
        };
        let mut walked = Walked::default();
        let at_end = |end: &End<'_>| {
            let binding = end.binding;
            let path = || std::iter::once(&end.local).chain(end.rest);
            ExportedType {
                end: binding.path_end(),
                type_only: false,
                const_enum: (binding.const_enum && binding.members.is_none())
                    .then(|| binding.enum_members.clone()),
                declared: binding.described.then(|| TypeDeclaration {
                    file: end.file,
                    path: path().map(ToString::to_string).collect(),
                }),
                is_type_first: binding.type_decl && !binding.may_be_class,
            }
        };
        let end = self.inner.export_path(file, path, 0, &mut walked, &at_end).unwrap_or_default();
        ExportedType { type_only: walked.type_only, ..end }
    }

    /// The member values of the `const enum` that `path` (as in
    /// [`Self::type_path_end`]) ends at, whose member reads TypeScript
    /// (without `isolatedModules`) inlines. With `ambient_only`, only an
    /// ambient one (`declare const enum`, or one in a `declare namespace` or
    /// `.d.ts` file): it has no runtime object. `None` for anything else,
    /// also a `const enum` merged with a namespace.
    pub(crate) fn const_enum_members(
        &self,
        import_source: &str,
        path: &[&str],
        from_file: &Path,
        ambient_only: bool,
    ) -> Option<EnumMembers> {
        let file = self.inner.types_of(from_file, import_source)?;
        self.inner
            .export_path(file, path, 0, &mut Walked::default(), &|end: &End<'_>| {
                let binding = end.binding;
                (binding.const_enum
                    && !(ambient_only && binding.concrete_enum)
                    && binding.members.is_none())
                .then(|| binding.enum_members.clone())
            })
            .flatten()
    }
}

impl Inner {
    /// The file `spec`, as `from_file` writes it, names.
    fn types_of(&self, from_file: &Path, spec: &str) -> Option<FileId> {
        self.resolve_types_from(self.modules.id(&from_file.to_string_lossy()), spec)
    }

    /// Whether the module `file` exports `name`. `None` when that can't be told: one of the
    /// modules on the way can't be read.
    pub(super) fn exports_name(&self, file: FileId, name: &str) -> Option<bool> {
        match self.export_path(file, &[name], 0, &mut Walked::default(), &|_| true) {
            None => Some(false),
            Some(is_known) => is_known.then_some(true),
        }
    }

    /// `at_end` of where `path` ends, when the module `file`
    /// exports `path[0]`: `Some(T::default())` when unsure, `None` when it
    /// doesn't export that name, or `walked` was there already.
    fn export_path<T: Default>(
        &self,
        file: FileId,
        path: &[&str],
        depth: u16,
        walked: &mut Walked,
        at_end: &impl Fn(&End<'_>) -> T,
    ) -> Option<T> {
        let (name, rest) = path.split_first()?;
        if !walked.seen.insert(file, path) {
            return None;
        }
        if depth > MAX_EXPORT_CHAIN {
            return Some(T::default());
        }
        let Some(facts) = self.modules.facts(file) else { return Some(T::default()) };
        let Some(shape) = &facts.shape else { return Some(T::default()) };
        if shape.opaque {
            return Some(T::default());
        }
        walked.type_only |= shape.type_only_exports.contains(*name);
        match shape.exports.get(*name) {
            Some(Export::Local(local)) => {
                Some(self.local_path(file, shape, local, rest, depth, walked, at_end))
            }
            Some(Export::From { spec, name }) => {
                let path: Vec<&str> =
                    std::iter::once(name.as_str()).chain(rest.iter().copied()).collect();
                Some(self.module_path(file, spec, &path, depth, walked, at_end))
            }
            Some(Export::Namespace { spec }) if !rest.is_empty() => {
                Some(self.module_path(file, spec, rest, depth, walked, at_end))
            }
            Some(Export::Namespace { .. } | Export::Other) => Some(T::default()),
            // `export *` leaves out `default`.
            None if *name == "default" => None,
            // Only a plain `export *` adds names: `export * as ns` adds one.
            None => shape.stars.iter().find_map(|(spec, type_only)| {
                let Some(target) = self.resolve_types_from(file, spec) else {
                    return Some(T::default());
                };
                let before = walked.type_only;
                let end = self.export_path(target, path, depth + 1, walked, at_end);
                walked.type_only =
                    if end.is_some() { walked.type_only || *type_only } else { before };
                end
            }),
        }
    }

    /// [`Self::export_path`] in the module `spec` names from `file`, which
    /// has to export `path[0]`.
    fn module_path<T: Default>(
        &self,
        file: FileId,
        spec: &str,
        path: &[&str],
        depth: u16,
        walked: &mut Walked,
        at_end: &impl Fn(&End<'_>) -> T,
    ) -> T {
        self.resolve_types_from(file, spec)
            .and_then(|target| self.export_path(target, path, depth + 1, walked, at_end))
            .unwrap_or_default()
    }

    /// `at_end` of the binding the top-level binding `local` of `file`, then
    /// `rest`, ends at.
    #[expect(clippy::too_many_arguments)]
    fn local_path<T: Default>(
        &self,
        file: FileId,
        shape: &EnumShape,
        local: &str,
        rest: &[&str],
        depth: u16,
        walked: &mut Walked,
        at_end: &impl Fn(&End<'_>) -> T,
    ) -> T {
        let Some(binding) = shape.locals.get(local) else { return T::default() };
        walked.type_only |= shape.type_only_imports.contains(local);
        match &binding.import {
            Some(Import::Named { spec, name }) => {
                let path: Vec<&str> =
                    std::iter::once(name.as_str()).chain(rest.iter().copied()).collect();
                self.module_path(file, spec, &path, depth, walked, at_end)
            }
            Some(Import::Namespace { spec }) if !rest.is_empty() => {
                self.module_path(file, spec, rest, depth, walked, at_end)
            }
            Some(Import::Namespace { .. }) => T::default(),
            None => binding
                .walk(rest)
                .map(|binding| at_end(&End { binding, file, local, rest }))
                .unwrap_or_default(),
        }
    }
}

/// Whether a type with these `members` has a call signature.
pub(crate) fn can_be_called(members: &[TSSignature<'_>]) -> bool {
    members.iter().any(|member| matches!(member, TSSignature::TSCallSignatureDeclaration(_)))
}

/// The scoping of a file with its enum members evaluated, built for the
/// first `const enum`: few files have one.
struct EnumValues<'p, 'a> {
    program: &'p Program<'a>,
    scoping: OnceCell<Scoping>,
}

impl EnumValues<'_, '_> {
    fn scoping(&self) -> &Scoping {
        self.scoping.get_or_init(|| {
            SemanticBuilder::new().with_enum_eval(true).build(self.program).semantic.into_scoping()
        })
    }
}

/// Record the `const enum` `e` in `binding`. `ambient` is whether it is in
/// a `declare` context or `.d.ts` file.
fn add_const_enum(
    binding: &mut Binding,
    e: &TSEnumDeclaration<'_>,
    ambient: bool,
    scoping: &Scoping,
) {
    binding.const_enum = true;
    binding.concrete_enum |= !(ambient || e.declare);
    binding.enum_members.extend(enum_members(e, scoping));
}

impl Binding {
    /// The binding `path`, read from this binding's namespace members, ends
    /// at (this binding itself for an empty path).
    fn walk(&self, path: &[&str]) -> Option<&Binding> {
        match path.split_first() {
            None => Some(self),
            Some((name, rest)) => {
                self.members.as_ref()?.get(*name).filter(|b| !b.local_only)?.walk(rest)
            }
        }
    }

    /// What a type name that ends at this binding ends at. A name merged
    /// with a namespace holding values has that namespace as its value
    /// declaration; a namespace holding only types has no value.
    fn path_end(&self) -> PathEnd {
        if self.const_enum {
            PathEnd::ConstEnum
        } else if (self.type_decl || self.members.is_some())
            && !self.value_decl
            && self.import.is_none()
        {
            PathEnd::NoValue
        } else if self.value_decl {
            PathEnd::Value
        } else {
            PathEnd::Unknown
        }
    }

    fn merge_members(&mut self, members: Scope) {
        let mine = self.members.get_or_insert_with(Scope::default);
        for (name, binding) in members {
            match mine.entry(name) {
                std::collections::hash_map::Entry::Occupied(mut entry) => {
                    entry.get_mut().merge(binding);
                }
                std::collections::hash_map::Entry::Vacant(entry) => {
                    entry.insert(binding);
                }
            }
        }
    }

    fn merge(&mut self, other: Binding) {
        self.const_enum |= other.const_enum;
        self.concrete_enum |= other.concrete_enum;
        self.enum_members.extend(other.enum_members);
        self.type_decl |= other.type_decl;
        self.value_decl |= other.value_decl;
        self.may_be_class |= other.may_be_class;
        self.described |= other.described;
        self.value_from_aliases |= other.value_from_aliases;
        self.local_only &= other.local_only;
        self.block = match (self.block, other.block) {
            (Some(a), Some(b)) if a != b => Some(MANY_BLOCKS),
            (a, b) => a.or(b),
        };
        if other.alias.is_some() {
            self.alias = other.alias;
            self.alias_blocks = other.alias_blocks;
        }
        if let Some(members) = other.members {
            self.merge_members(members);
        }
        if other.import.is_some() {
            self.import = other.import;
        }
    }
}

/// The [`EnumShape`] of `program`.
pub(super) fn collect_enum_shape(program: &Program<'_>) -> EnumShape {
    let declaration_file = program.source_type.is_typescript_definition();
    let export_context = crate::util::exports_every_declaration(program);
    let mut shape = EnumShape::default();
    let values = &EnumValues { program, scoping: OnceCell::new() };
    let mut walk = Walk { values, next_block: 0, blocks: Vec::new() };
    for stmt in &program.body {
        match stmt {
            Statement::ImportDeclaration(import) => {
                let Some(spec) = import.source.value.as_str() else { continue };
                let type_only = import.import_kind.is_type();
                for specifier in import.specifiers.iter().flatten() {
                    let (local, import) = match specifier {
                        ImportDeclarationSpecifier::ImportSpecifier(s) => (
                            &s.local.name,
                            Import::Named {
                                spec: spec.to_string(),
                                name: s.imported.name().into_string(),
                            },
                        ),
                        ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => (
                            &s.local.name,
                            Import::Named { spec: spec.to_string(), name: "default".to_string() },
                        ),
                        ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                            (&s.local.name, Import::Namespace { spec: spec.to_string() })
                        }
                    };
                    shape.locals.entry(local.into_string()).or_default().import = Some(import);
                    let is_type = matches!(specifier,
                        ImportDeclarationSpecifier::ImportSpecifier(s) if s.import_kind.is_type());
                    if is_type || type_only {
                        shape.type_only_imports.insert(local.into_string());
                    }
                }
            }
            Statement::ExportDeclaration(export) => {
                declare(&mut shape, &export.declaration, declaration_file, true, &mut walk);
            }
            Statement::ExportNamedDeclaration(export) => {
                for spec in &export.specifiers {
                    if export.export_kind.is_type() || spec.export_kind.is_type() {
                        shape.type_only_exports.insert(spec.exported.name().into_string());
                    }
                    let local = spec.local.name().into_string();
                    add_export(&mut shape, &spec.exported.name(), Export::Local(local));
                }
            }
            Statement::ExportFromDeclaration(export) => {
                let Some(spec) = export.source.value.as_str() else { continue };
                for specifier in &export.specifiers {
                    if export.export_kind.is_type() || specifier.export_kind.is_type() {
                        shape.type_only_exports.insert(specifier.exported.name().into_string());
                    }
                    let name = specifier.local.name().into_string();
                    let how = Export::From { spec: spec.to_string(), name };
                    add_export(&mut shape, &specifier.exported.name(), how);
                }
            }
            Statement::ExportAllDeclaration(export) => {
                let Some(spec) = export.source.value.as_str() else { continue };
                let type_only = export.export_kind.is_type();
                match &export.exported {
                    Some(name) => {
                        if type_only {
                            shape.type_only_exports.insert(name.name().into_string());
                        }
                        let how = Export::Namespace { spec: spec.to_string() };
                        add_export(&mut shape, &name.name(), how);
                    }
                    None => shape.stars.push((spec.to_string(), type_only)),
                }
            }
            Statement::ExportDefaultDeclaration(export) => {
                let how = match &export.declaration {
                    ExportDefaultDeclarationKind::Identifier(id) => {
                        Export::Local(id.name.into_string())
                    }
                    ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                        default_value(&mut shape, class.id.as_ref()).may_be_class = true;
                        continue;
                    }
                    ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                        default_value(&mut shape, function.id.as_ref());
                        continue;
                    }
                    // `export default interface I {}` binds `I` too.
                    ExportDefaultDeclarationKind::TSInterfaceDeclaration(iface) => {
                        let binding = shape.locals.entry(iface.id.name.into_string()).or_default();
                        binding.type_decl = true;
                        binding.described |= can_be_called(&iface.body.body);
                        Export::Local(iface.id.name.into_string())
                    }
                    _ => Export::Other,
                };
                add_export(&mut shape, "default", how);
            }
            Statement::TSExportAssignment(_) => shape.opaque = true,
            _ => {
                if let Some(declaration) = stmt.as_declaration() {
                    declare(&mut shape, declaration, declaration_file, export_context, &mut walk);
                }
            }
        }
    }
    resolve_aliases(&mut shape.locals);
    settle_namespace_values(&mut shape.locals);
    shape
}

/// The local name of an `export default class` without one: no source names it.
const UNNAMED_DEFAULT: &str = "*default*";

/// Export the class or function `id` as `default`, also where an
/// `export default interface` came first: TypeScript merges them.
fn default_value<'s>(
    shape: &'s mut EnumShape,
    id: Option<&BindingIdentifier<'_>>,
) -> &'s mut Binding {
    let name = id.map_or(UNNAMED_DEFAULT, |id| id.name.as_str());
    shape.exports.insert("default".to_string(), Export::Local(name.to_string()));
    let binding = shape.locals.entry(name.to_string()).or_default();
    binding.value_decl = true;
    binding
}

fn add_export(shape: &mut EnumShape, name: &str, how: Export) {
    shape.exports.entry(name.to_string()).or_insert(how);
}

/// Add a top-level `declaration` to `shape`, and to its exports when
/// `exported`. `ambient` is whether the file is a `.d.ts` file.
fn declare(
    shape: &mut EnumShape,
    declaration: &Declaration<'_>,
    ambient: bool,
    exported: bool,
    walk: &mut Walk<'_>,
) {
    if let Declaration::TSImportEqualsDeclaration(d) = declaration
        && (d.import_kind.is_type() || alias_path(d).is_none())
    {
        // `export import X = require(...)` isn't followed.
        if exported {
            add_export(shape, &d.id.name, Export::Other);
        }
        return;
    }
    let mut names: Vec<String> = Vec::new();
    declare_in(&mut shape.locals, declaration, ambient, walk, &mut names);
    if exported {
        for name in names {
            let how = Export::Local(name.clone());
            add_export(shape, &name, how);
        }
    }
}

/// Add `declaration` to `scope`, and the names it declares to `names`.
/// `ambient` is whether it is in a `declare` context or `.d.ts` file.
fn declare_in(
    scope: &mut Scope,
    declaration: &Declaration<'_>,
    ambient: bool,
    walk: &mut Walk<'_>,
    names: &mut Vec<String>,
) {
    fn bind<'s>(scope: &'s mut Scope, names: &mut Vec<String>, name: &str) -> &'s mut Binding {
        names.push(name.to_string());
        scope.entry(name.to_string()).or_default()
    }
    match declaration {
        Declaration::TSEnumDeclaration(e) => {
            let binding = bind(scope, names, &e.id.name);
            if e.r#const {
                add_const_enum(binding, e, ambient, walk.values.scoping());
            } else {
                binding.value_decl = true;
                binding.described = true;
            }
        }
        Declaration::TSNamespaceDeclaration(ns) => {
            let members = namespace_members(&ns.body, ambient || ns.declare, walk);
            let binding = bind(scope, names, &ns.id.name);
            set_namespace_value(binding, &ns.body);
            binding.merge_members(members);
        }
        Declaration::ClassDeclaration(class) => {
            if let Some(id) = &class.id {
                let binding = bind(scope, names, &id.name);
                binding.value_decl = true;
                binding.may_be_class = true;
            }
        }
        Declaration::FunctionDeclaration(func) => {
            if let Some(id) = &func.id {
                bind(scope, names, &id.name).value_decl = true;
            }
        }
        Declaration::VariableDeclaration(vars) => {
            for var in &vars.declarations {
                for id in var.id.get_binding_identifiers() {
                    let binding = bind(scope, names, &id.name);
                    binding.value_decl = true;
                    binding.may_be_class |= may_be_class(var);
                }
            }
        }
        Declaration::TSInterfaceDeclaration(d) => {
            let binding = bind(scope, names, &d.id.name);
            binding.type_decl = true;
            binding.described |= can_be_called(&d.body.body);
        }
        Declaration::TSTypeAliasDeclaration(d) => {
            let binding = bind(scope, names, &d.id.name);
            binding.type_decl = true;
            binding.described = true;
        }
        Declaration::TSImportEqualsDeclaration(d) => {
            let binding = bind(scope, names, &d.id.name);
            if d.import_kind.is_type() {
                binding.type_decl = true;
            } else if let Some(path) = alias_path(d) {
                binding.alias = Some(path);
                binding.alias_blocks.clone_from(&walk.blocks);
            } else {
                binding.value_decl = true;
                binding.may_be_class = true;
            }
        }
        Declaration::TSExternalModuleDeclaration(_) | Declaration::TSGlobalDeclaration(_) => {}
    }
}

/// [`Binding::block`] of a hidden name that blocks of a merged namespace
/// both declare.
const MANY_BLOCKS: u32 = u32::MAX;

/// State while reading a file's declarations.
struct Walk<'s> {
    values: &'s EnumValues<'s, 's>,
    /// The id the next namespace block gets.
    next_block: u32,
    /// The namespace blocks being read, outermost first.
    blocks: Vec<u32>,
}

/// The members a namespace body exports: in an `ambient` (`declare`d) one,
/// every member.
fn namespace_members(
    body: &TSNamespaceDeclarationBody<'_>,
    ambient: bool,
    walk: &mut Walk<'_>,
) -> Scope {
    let mut members = Scope::default();
    match body {
        TSNamespaceDeclarationBody::TSModuleBlock(block) => {
            let id = walk.next_block;
            walk.next_block += 1;
            walk.blocks.push(id);
            let mut hidden = Scope::default();
            for stmt in &block.body {
                let (declaration, scope) = match stmt {
                    Statement::ExportDeclaration(export) => (&export.declaration, &mut members),
                    _ => match stmt.as_declaration() {
                        Some(declaration) if ambient => (declaration, &mut members),
                        Some(declaration) => (declaration, &mut hidden),
                        None => continue,
                    },
                };
                declare_in(scope, declaration, ambient, walk, &mut Vec::new());
            }
            walk.blocks.pop();
            for (name, mut binding) in hidden {
                binding.local_only = true;
                binding.block = Some(id);
                members.entry(name).or_insert(binding);
            }
        }
        // `namespace A.B { ... }`: `B` is a member of `A`.
        TSNamespaceDeclarationBody::TSNamespaceDeclaration(ns) => {
            let nested = namespace_members(&ns.body, ambient || ns.declare, walk);
            let binding = members.entry(ns.id.name.to_string()).or_default();
            set_namespace_value(binding, &ns.body);
            binding.merge_members(nested);
        }
    }
    members
}

/// The name `import X = A.B` aliases, `["A", "B"]`. `None` for
/// `import X = require(...)`.
pub(super) fn alias_path(d: &TSImportEqualsDeclaration<'_>) -> Option<Vec<String>> {
    match &d.module_reference {
        TSModuleReference::ExternalModuleReference(_) => None,
        TSModuleReference::IdentifierReference(id) => Some(vec![id.name.to_string()]),
        TSModuleReference::QualifiedName(name) => {
            let mut path: Vec<String> = crate::class_metadata::entity_path(&name.left)?
                .iter()
                .map(ToString::to_string)
                .collect();
            path.push(name.right.name.to_string());
            Some(path)
        }
    }
}

/// Record whether the namespace `body` gives `binding` a value: when it
/// holds more than types, or (decided by [`settle_namespace_values`]) when
/// an `export import X = A.B` in it aliases a value, as TypeScript's
/// module instance state follows the alias.
fn set_namespace_value(binding: &mut Binding, body: &TSNamespaceDeclarationBody<'_>) {
    match types_or_aliases(body) {
        None => binding.value_decl = true,
        Some(aliases) => binding.value_from_aliases |= aliases,
    }
}

/// `None` when the namespace `body` holds more than types, namespaces of
/// types and `export import X = A.B` aliases (like
/// `class_metadata::declares_only_types`), else whether it holds such an
/// alias.
fn types_or_aliases(body: &TSNamespaceDeclarationBody<'_>) -> Option<bool> {
    let block = match body {
        TSNamespaceDeclarationBody::TSModuleBlock(block) => block,
        TSNamespaceDeclarationBody::TSNamespaceDeclaration(ns) => {
            return types_or_aliases(&ns.body);
        }
    };
    let mut aliases = false;
    for stmt in &block.body {
        match stmt {
            Statement::TSInterfaceDeclaration(_)
            | Statement::TSTypeAliasDeclaration(_)
            | Statement::TSImportEqualsDeclaration(_) => {}
            Statement::TSNamespaceDeclaration(ns) => {
                if !crate::class_metadata::declares_only_types(&ns.body) {
                    return None;
                }
            }
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::TSInterfaceDeclaration(_) | Declaration::TSTypeAliasDeclaration(_) => {
                }
                Declaration::TSNamespaceDeclaration(ns) => aliases |= types_or_aliases(&ns.body)?,
                Declaration::TSImportEqualsDeclaration(d)
                    if !d.import_kind.is_type() && alias_path(d).is_some() =>
                {
                    aliases = true;
                }
                _ => return None,
            },
            _ => return None,
        }
    }
    Some(aliases)
}

/// What an alias resolves to in one round of [`resolve_aliases`].
enum AliasTarget {
    Found(Binding),
    /// It names another alias not resolved yet.
    Later,
    /// It can't be followed (an import, a missing name): a value.
    Unknown,
}

/// Bounds the rounds of [`resolve_aliases`] (an alias of an alias...).
const MAX_ALIAS_ROUNDS: usize = 8;

/// Give each `import X = A.B` binding of `top` (at any depth) what `A.B` is
/// bound to, as TypeScript resolves the alias: `A` from the innermost
/// enclosing namespace that declares it, then the file's top level. An
/// alias that can't be followed counts as a value (today's output).
fn resolve_aliases(top: &mut Scope) {
    for _ in 0..MAX_ALIAS_ROUNDS {
        let mut found = Vec::new();
        collect_alias_targets(top, &mut Vec::new(), &mut Vec::new(), &mut found);
        if found.is_empty() {
            return;
        }
        let mut progress = false;
        for (key, target) in found {
            let Some(binding) = binding_at_mut(top, &key) else { continue };
            match target {
                AliasTarget::Found(target) => {
                    binding.alias = None;
                    let local_only = binding.local_only;
                    let block = binding.block;
                    binding.merge(Binding { local_only, block, ..target });
                    progress = true;
                }
                AliasTarget::Unknown => {
                    binding.alias = None;
                    binding.value_decl = true;
                    progress = true;
                }
                AliasTarget::Later => {}
            }
        }
        if !progress {
            break;
        }
    }
    // A cycle, or too long a chain.
    let mut left = Vec::new();
    collect_alias_targets(top, &mut Vec::new(), &mut Vec::new(), &mut left);
    for (key, _) in left {
        if let Some(binding) = binding_at_mut(top, &key) {
            binding.alias = None;
            binding.value_decl = true;
        }
    }
}

/// The key (names from the top level) of each alias binding in `scope`,
/// and its [`AliasTarget`]. `chain` holds the enclosing scopes.
fn collect_alias_targets<'s>(
    scope: &'s Scope,
    chain: &mut Vec<&'s Scope>,
    key: &mut Vec<&'s str>,
    found: &mut Vec<(Vec<String>, AliasTarget)>,
) {
    chain.push(scope);
    for (name, binding) in scope {
        key.push(name);
        if let Some(alias) = &binding.alias {
            let key = key.iter().map(ToString::to_string).collect();
            found.push((key, alias_target(chain, alias, &binding.alias_blocks)));
        }
        if let Some(members) = &binding.members {
            collect_alias_targets(members, chain, key, found);
        }
        key.pop();
    }
    chain.pop();
}

/// What `alias`, declared in the namespace `blocks`, names, looked up from
/// the innermost scope of `chain`. A name another block of a merged
/// namespace declares without exporting it is not seen there.
fn alias_target(chain: &[&Scope], alias: &[String], blocks: &[u32]) -> AliasTarget {
    let Some((head, rest)) = alias.split_first() else { return AliasTarget::Unknown };
    let mut found = None;
    for scope in chain.iter().rev() {
        let Some(binding) = scope.get(head) else { continue };
        match binding.block {
            _ if !binding.local_only => {}
            Some(MANY_BLOCKS) | None => return AliasTarget::Unknown,
            Some(block) if !blocks.contains(&block) => continue,
            Some(_) => {}
        }
        found = Some(binding);
        break;
    }
    let Some(mut binding) = found else { return AliasTarget::Unknown };
    for (i, name) in std::iter::once(head).chain(rest).enumerate() {
        if i > 0 {
            match binding.members.as_ref().and_then(|m| m.get(name)).filter(|b| !b.local_only) {
                Some(next) => binding = next,
                None => return AliasTarget::Unknown,
            }
        }
        if binding.import.is_some() {
            return AliasTarget::Unknown;
        }
        if binding.alias.is_some() {
            return AliasTarget::Later;
        }
    }
    // A namespace whose value is not settled yet.
    if binding.value_from_aliases {
        return AliasTarget::Unknown;
    }
    // Its aliases are resolved where they are declared first.
    if holds_alias(binding) {
        return AliasTarget::Later;
    }
    AliasTarget::Found(binding.clone())
}

/// Whether a member of `binding`, at any depth, is an unresolved alias.
fn holds_alias(binding: &Binding) -> bool {
    binding
        .members
        .as_ref()
        .is_some_and(|members| members.values().any(|m| m.alias.is_some() || holds_alias(m)))
}

/// The binding at `key` (names from the top level).
fn binding_at_mut<'s>(top: &'s mut Scope, key: &[String]) -> Option<&'s mut Binding> {
    let (first, rest) = key.split_first()?;
    let mut binding = top.get_mut(first)?;
    for name in rest {
        binding = binding.members.as_mut()?.get_mut(name)?;
    }
    Some(binding)
}

/// Give each namespace of [`Binding::value_from_aliases`] a value when one
/// of its exported members has one, inner namespaces first.
fn settle_namespace_values(scope: &mut Scope) {
    for binding in scope.values_mut() {
        if let Some(members) = &mut binding.members {
            settle_namespace_values(members);
        }
        if std::mem::take(&mut binding.value_from_aliases) {
            binding.value_decl |= binding
                .members
                .as_ref()
                .is_some_and(|members| members.values().any(|m| !m.local_only && m.value_decl));
        }
    }
}
