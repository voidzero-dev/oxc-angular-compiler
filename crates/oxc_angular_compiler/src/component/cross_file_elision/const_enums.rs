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
//! The shapes are also kept for the whole process (see [`FILE_SHAPES`]):
//! each transform call has its own analyzer, a package's typings are large
//! (`@angular/core` reads about 670 KB), and a dev server or watch build
//! compiles the files importing one project file again and again.

use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::SystemTime;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Declaration, ExportDefaultDeclarationKind, ImportDeclarationSpecifier, Program, Statement,
    TSEnumDeclaration, TSImportEqualsDeclaration, TSModuleReference, TSNamespaceDeclarationBody,
};
use oxc_parser::Parser;
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::SourceType;
use oxc_syntax::constant_value::ConstantValue;
use rustc_hash::{FxHashMap, FxHashSet};

use super::{CrossFileAnalyzer, Inner, MAX_EXPORT_CHAIN};

/// The shapes of the files (package and project files alike) any analyzer
/// has read, by the path the resolver gives (a real path), with the
/// [`FileStamp`] they were read at. A file whose stamp changed is read
/// again, and one that can't be read any more is forgotten.
static FILE_SHAPES: LazyLock<Mutex<FileShapes>> = LazyLock::new(Mutex::default);

type FileShapes = FxHashMap<String, (FileStamp, Arc<EnumShape>)>;

/// When a file was last changed, and its size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
}

/// Names in one scope: a file's top level, or the exported members of the
/// namespaces of one name.
type Scope = FxHashMap<String, Binding>;

/// The member values of a `const enum`, by member name.
pub(crate) type EnumMembers = FxHashMap<String, ConstantValue>;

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
    /// Anything else (`export default class`, `export import X =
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
    opaque: bool,
    /// The exports written with `type` (`export type { X }`): the module has
    /// no value under that name, whatever the name ends at.
    type_only_exports: FxHashSet<String>,
    /// The imports written with `type`.
    type_only_imports: FxHashSet<String>,
}

/// What a walk of [`Inner::export_path`] went through.
#[derive(Debug, Default)]
struct Walked {
    /// The `(file, path)` pairs already looked at.
    seen: FxHashSet<(String, String)>,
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
        let Some(file) = self.inner.resolve_types(&from_file.to_string_lossy(), import_source)
        else {
            return (PathEnd::Unknown, false);
        };
        let mut walked = Walked::default();
        let end = self
            .inner
            .export_path(&file, path, 0, &mut walked, &Binding::path_end)
            .unwrap_or_default();
        (end, walked.type_only)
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
        let file = self.inner.resolve_types(&from_file.to_string_lossy(), import_source)?;
        self.inner
            .export_path(&file, path, 0, &mut Walked::default(), &|binding: &Binding| {
                (binding.const_enum
                    && !(ambient_only && binding.concrete_enum)
                    && binding.members.is_none())
                .then(|| binding.enum_members.clone())
            })
            .flatten()
    }
}

impl Inner {
    /// `at_end` of the binding `path` ends at, when the module `file`
    /// exports `path[0]`: `Some(T::default())` when unsure, `None` when it
    /// doesn't export that name. `walked` holds the `(file, path)` pairs
    /// already looked at, so a cycle or a second way to the same file ends.
    fn export_path<T: Default>(
        &self,
        file: &str,
        path: &[&str],
        depth: u16,
        walked: &mut Walked,
        at_end: &impl Fn(&Binding) -> T,
    ) -> Option<T> {
        let (name, rest) = path.split_first()?;
        if !walked.seen.insert((file.to_string(), path.join("."))) {
            return None;
        }
        if depth > MAX_EXPORT_CHAIN {
            return Some(T::default());
        }
        let Some(shape) = self.enum_shape(file) else { return Some(T::default()) };
        if shape.opaque {
            return Some(T::default());
        }
        walked.type_only |= shape.type_only_exports.contains(*name);
        match shape.exports.get(*name) {
            Some(Export::Local(local)) => {
                Some(self.local_path(file, &shape, local, rest, depth, walked, at_end))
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
                let Some(target) = self.resolve_types(file, spec) else {
                    return Some(T::default());
                };
                let before = walked.type_only;
                let end = self.export_path(&target, path, depth + 1, walked, at_end);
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
        file: &str,
        spec: &str,
        path: &[&str],
        depth: u16,
        walked: &mut Walked,
        at_end: &impl Fn(&Binding) -> T,
    ) -> T {
        self.resolve_types(file, spec)
            .and_then(|target| self.export_path(&target, path, depth + 1, walked, at_end))
            .unwrap_or_default()
    }

    /// `at_end` of the binding the top-level binding `local` of `file`, then
    /// `rest`, ends at.
    #[expect(clippy::too_many_arguments)]
    fn local_path<T: Default>(
        &self,
        file: &str,
        shape: &EnumShape,
        local: &str,
        rest: &[&str],
        depth: u16,
        walked: &mut Walked,
        at_end: &impl Fn(&Binding) -> T,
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
            None => binding.walk(rest).map(at_end).unwrap_or_default(),
        }
    }

    /// The [`EnumShape`] of `file`, read on first use. `None` when it can't
    /// be read or parsed.
    fn enum_shape(&self, file: &str) -> Option<Arc<EnumShape>> {
        if let Some(shape) = self.enum_shapes.borrow().get(file) {
            return Some(Arc::clone(shape));
        }
        let shape = cached_shape(file)?;
        self.enum_shapes.borrow_mut().insert(file.to_string(), Arc::clone(&shape));
        Some(shape)
    }
}

/// The [`EnumShape`] of `file`, from [`FILE_SHAPES`] while the file keeps
/// its modification time and size.
fn cached_shape(file: &str) -> Option<Arc<EnumShape>> {
    let forget = || {
        FILE_SHAPES.lock().unwrap_or_else(PoisonError::into_inner).remove(file);
    };
    let Ok(meta) = std::fs::metadata(file) else {
        forget();
        return None;
    };
    let stamp = FileStamp { modified: meta.modified().ok(), len: meta.len() };
    let cached = FILE_SHAPES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(file)
        .filter(|(read_at, _)| *read_at == stamp)
        .map(|(_, shape)| Arc::clone(shape));
    if cached.is_some() {
        return cached;
    }
    // Read without the lock: another thread may read the same file too.
    let Some(shape) = read_shape(file) else {
        forget();
        return None;
    };
    let shape = Arc::new(shape);
    FILE_SHAPES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(file.to_string(), (stamp, Arc::clone(&shape)));
    Some(shape)
}

/// Read and parse `file` into its [`EnumShape`].
fn read_shape(file: &str) -> Option<EnumShape> {
    let source = std::fs::read_to_string(file).ok()?;
    let allocator = Allocator::default();
    let source_type = SourceType::from_path(file).unwrap_or_default();
    let parsed = Parser::new(&allocator, &source, source_type).parse();
    if parsed.fatal_error {
        return None;
    }
    // The member values: only a file with a `const enum` needs them.
    let scoping = source.contains("enum").then(|| {
        SemanticBuilder::new().with_enum_eval(true).build(&parsed.program).semantic.into_scoping()
    });
    let declaration_file = source_type.is_typescript_definition();
    Some(collect_enum_shape(&parsed.program, declaration_file, scoping.as_ref()))
}

/// The members of the `const enum` `e` that `scoping` evaluated.
fn enum_members(e: &TSEnumDeclaration<'_>, scoping: Option<&Scoping>) -> EnumMembers {
    let mut members = EnumMembers::default();
    let (Some(scoping), Some(scope)) = (scoping, e.body.scope_id.get()) else { return members };
    for member in &e.body.members {
        let Some(name) = member.id.static_name().as_str() else { continue };
        if let Some(value) = scoping
            .get_binding(scope, name.into())
            .and_then(|symbol| scoping.get_enum_member_value(symbol))
        {
            members.insert(name.to_string(), value.clone());
        }
    }
    members
}

/// Record the `const enum` `e` in `binding`. `ambient` is whether it is in
/// a `declare` context or `.d.ts` file.
fn add_const_enum(
    binding: &mut Binding,
    e: &TSEnumDeclaration<'_>,
    ambient: bool,
    scoping: Option<&Scoping>,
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

/// The [`EnumShape`] of `program`. `declaration_file` is whether it is a
/// `.d.ts` file: without `export {}`, `export ... from`, `export *`,
/// `export =` or `export default <expr>`, its top-level declarations are
/// exported even without `export` (TypeScript's `ExportContext`).
fn collect_enum_shape(
    program: &Program<'_>,
    declaration_file: bool,
    scoping: Option<&Scoping>,
) -> EnumShape {
    let export_context = declaration_file
        && !program.body.iter().any(|stmt| match stmt {
            Statement::ExportNamedDeclaration(_)
            | Statement::ExportFromDeclaration(_)
            | Statement::ExportAllDeclaration(_)
            | Statement::TSExportAssignment(_) => true,
            Statement::ExportDefaultDeclaration(export) => export.declaration.is_expression(),
            _ => false,
        });
    let mut shape = EnumShape::default();
    let mut walk = Walk { scoping, next_block: 0, blocks: Vec::new() };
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
                                name: s.imported.name().to_string(),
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
                    shape.locals.entry(local.to_string()).or_default().import = Some(import);
                    let is_type = matches!(specifier,
                        ImportDeclarationSpecifier::ImportSpecifier(s) if s.import_kind.is_type());
                    if is_type || type_only {
                        shape.type_only_imports.insert(local.to_string());
                    }
                }
            }
            Statement::ExportDeclaration(export) => {
                declare(&mut shape, &export.declaration, declaration_file, true, &mut walk);
            }
            Statement::ExportNamedDeclaration(export) => {
                for spec in &export.specifiers {
                    if export.export_kind.is_type() || spec.export_kind.is_type() {
                        shape.type_only_exports.insert(spec.exported.name().to_string());
                    }
                    let local = spec.local.name().to_string();
                    add_export(&mut shape, &spec.exported.name(), Export::Local(local));
                }
            }
            Statement::ExportFromDeclaration(export) => {
                let Some(spec) = export.source.value.as_str() else { continue };
                for specifier in &export.specifiers {
                    if export.export_kind.is_type() || specifier.export_kind.is_type() {
                        shape.type_only_exports.insert(specifier.exported.name().to_string());
                    }
                    let name = specifier.local.name().to_string();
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
                            shape.type_only_exports.insert(name.name().to_string());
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
                        Export::Local(id.name.to_string())
                    }
                    // `export default interface I {}` binds `I` too.
                    ExportDefaultDeclarationKind::TSInterfaceDeclaration(iface) => {
                        shape.locals.entry(iface.id.name.to_string()).or_default().type_decl = true;
                        Export::Local(iface.id.name.to_string())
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
                add_const_enum(binding, e, ambient, walk.scoping);
            } else {
                binding.value_decl = true;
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
                bind(scope, names, &id.name).value_decl = true;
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
                    bind(scope, names, &id.name).value_decl = true;
                }
            }
        }
        Declaration::TSInterfaceDeclaration(d) => bind(scope, names, &d.id.name).type_decl = true,
        Declaration::TSTypeAliasDeclaration(d) => bind(scope, names, &d.id.name).type_decl = true,
        Declaration::TSImportEqualsDeclaration(d) => {
            let binding = bind(scope, names, &d.id.name);
            if d.import_kind.is_type() {
                binding.type_decl = true;
            } else if let Some(path) = alias_path(d) {
                binding.alias = Some(path);
                binding.alias_blocks.clone_from(&walk.blocks);
            } else {
                binding.value_decl = true;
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
    scoping: Option<&'s Scoping>,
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
fn alias_path(d: &TSImportEqualsDeclaration<'_>) -> Option<Vec<String>> {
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
    key: &mut Vec<String>,
    found: &mut Vec<(Vec<String>, AliasTarget)>,
) {
    chain.push(scope);
    for (name, binding) in scope {
        key.push(name.clone());
        if let Some(alias) = &binding.alias {
            found.push((key.clone(), alias_target(chain, alias, &binding.alias_blocks)));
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
