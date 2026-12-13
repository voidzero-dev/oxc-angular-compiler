//! What an imported type name ends at, for the class metadata `type:` of a
//! constructor parameter. ngtsc's full and partial `typeToValue` write
//! `undefined` when the symbol at the end of the type name is a `ConstEnum`
//! (#623) or has no value declaration (an interface or type alias), wherever
//! it is declared: a source file, a `.d.ts` file or a package's typings,
//! reached through named imports, namespace imports, re-exports and
//! namespaces (`k.NS.Inner`). The member values of an ambient `const enum`
//! are kept too, so a read of one (`E.A`) can be inlined like TypeScript does.
//!
//! Each file read is kept as an [`EnumShape`]: its imports, `const enum`s,
//! types, values, namespaces and exports. A type name is followed through
//! them the way TypeScript resolves its symbol. Anything that can't be
//! followed gives [`PathEnd::Unknown`], and the caller keeps today's output.
//!
//! The shapes of package files are also kept for the whole process (see
//! [`PACKAGE_SHAPES`]): each transform call has its own analyzer, and a
//! package's typings are large (`@angular/core` reads about 670 KB).

use std::path::Path;
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::SystemTime;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Declaration, ExportDefaultDeclarationKind, ImportDeclarationSpecifier, Program, Statement,
    TSEnumDeclaration, TSNamespaceDeclarationBody,
};
use oxc_parser::Parser;
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::SourceType;
use oxc_syntax::constant_value::ConstantValue;
use rustc_hash::{FxHashMap, FxHashSet};

use super::ng_module_scope::in_node_modules;
use super::{CrossFileAnalyzer, Inner, MAX_EXPORT_CHAIN};

/// The shapes of the package files (under `node_modules`) any analyzer has
/// read, by path, with the [`FileStamp`] they were read at. A file whose
/// stamp changed is read again.
static PACKAGE_SHAPES: LazyLock<Mutex<PackageShapes>> = LazyLock::new(Mutex::default);

type PackageShapes = FxHashMap<String, (FileStamp, Arc<EnumShape>)>;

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
#[derive(Debug, Default)]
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
    /// `import X =` alias or a namespace holding more than types.
    value_decl: bool,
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
    /// A value, or anything that can't be followed: today's output.
    #[default]
    Unknown,
    /// A `const enum`: no value in ngtsc's `typeToValue`.
    ConstEnum,
    /// Only an interface or type alias (no value declaration).
    NoValue,
}

#[derive(Debug)]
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
    /// `export { name as Y } from 'spec'`, `export type` too.
    From { spec: String, name: String },
    /// `export * as Y from 'spec'`.
    Namespace { spec: String },
    /// Anything else (`export default class`, `export import X = ...`).
    Other,
}

/// What [`Inner::export_path`] needs to know about one file.
#[derive(Debug, Default)]
pub(super) struct EnumShape {
    locals: Scope,
    exports: FxHashMap<String, Export>,
    /// The specifiers of `export * from`, in source order.
    stars: Vec<String>,
    /// `export =`: the module's exports can't be read.
    opaque: bool,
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
        let Some(file) = self.inner.resolve_types(&from_file.to_string_lossy(), import_source)
        else {
            return PathEnd::Unknown;
        };
        self.inner
            .export_path(&file, path, 0, &mut FxHashSet::default(), &Binding::path_end)
            .unwrap_or_default()
    }

    /// The member values of the ambient `const enum` (`declare const enum`,
    /// or one in a `declare namespace` or `.d.ts` file) that `path` (as in
    /// [`Self::type_path_end`]) ends at. It has no runtime object, so
    /// TypeScript inlines its member reads. `None` for anything else.
    pub(crate) fn ambient_const_enum_members(
        &self,
        import_source: &str,
        path: &[&str],
        from_file: &Path,
    ) -> Option<EnumMembers> {
        let file = self.inner.resolve_types(&from_file.to_string_lossy(), import_source)?;
        self.inner
            .export_path(&file, path, 0, &mut FxHashSet::default(), &|binding: &Binding| {
                (binding.const_enum && !binding.concrete_enum && binding.members.is_none())
                    .then(|| binding.enum_members.clone())
            })
            .flatten()
    }
}

impl Inner {
    /// `at_end` of the binding `path` ends at, when the module `file`
    /// exports `path[0]`: `Some(T::default())` when unsure, `None` when it
    /// doesn't export that name. `seen` holds the `(file, path)` pairs
    /// already looked at, so a cycle or a second way to the same file ends.
    fn export_path<T: Default>(
        &self,
        file: &str,
        path: &[&str],
        depth: u16,
        seen: &mut FxHashSet<(String, String)>,
        at_end: &impl Fn(&Binding) -> T,
    ) -> Option<T> {
        let (name, rest) = path.split_first()?;
        if !seen.insert((file.to_string(), path.join("."))) {
            return None;
        }
        if depth > MAX_EXPORT_CHAIN {
            return Some(T::default());
        }
        let Some(shape) = self.enum_shape(file) else { return Some(T::default()) };
        if shape.opaque {
            return Some(T::default());
        }
        match shape.exports.get(*name) {
            Some(Export::Local(local)) => {
                Some(self.local_path(file, &shape, local, rest, depth, seen, at_end))
            }
            Some(Export::From { spec, name }) => {
                let path: Vec<&str> =
                    std::iter::once(name.as_str()).chain(rest.iter().copied()).collect();
                Some(self.module_path(file, spec, &path, depth, seen, at_end))
            }
            Some(Export::Namespace { spec }) if !rest.is_empty() => {
                Some(self.module_path(file, spec, rest, depth, seen, at_end))
            }
            Some(Export::Namespace { .. } | Export::Other) => Some(T::default()),
            // `export *` leaves out `default`.
            None if *name == "default" => None,
            // Only a plain `export *` adds names: `export * as ns` adds one.
            None => shape.stars.iter().find_map(|spec| match self.resolve_types(file, spec) {
                Some(target) => self.export_path(&target, path, depth + 1, seen, at_end),
                None => Some(T::default()),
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
        seen: &mut FxHashSet<(String, String)>,
        at_end: &impl Fn(&Binding) -> T,
    ) -> T {
        self.resolve_types(file, spec)
            .and_then(|target| self.export_path(&target, path, depth + 1, seen, at_end))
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
        seen: &mut FxHashSet<(String, String)>,
        at_end: &impl Fn(&Binding) -> T,
    ) -> T {
        let Some(binding) = shape.locals.get(local) else { return T::default() };
        match &binding.import {
            Some(Import::Named { spec, name }) => {
                let path: Vec<&str> =
                    std::iter::once(name.as_str()).chain(rest.iter().copied()).collect();
                self.module_path(file, spec, &path, depth, seen, at_end)
            }
            Some(Import::Namespace { spec }) if !rest.is_empty() => {
                self.module_path(file, spec, rest, depth, seen, at_end)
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
        let shape =
            if in_node_modules(file) { package_shape(file)? } else { Arc::new(read_shape(file)?) };
        self.enum_shapes.borrow_mut().insert(file.to_string(), Arc::clone(&shape));
        Some(shape)
    }
}

/// The [`EnumShape`] of the package file `file`, from [`PACKAGE_SHAPES`]
/// while the file is unchanged.
fn package_shape(file: &str) -> Option<Arc<EnumShape>> {
    let meta = std::fs::metadata(file).ok()?;
    let stamp = FileStamp { modified: meta.modified().ok(), len: meta.len() };
    let cached = PACKAGE_SHAPES
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .get(file)
        .filter(|(read_at, _)| *read_at == stamp)
        .map(|(_, shape)| Arc::clone(shape));
    if cached.is_some() {
        return cached;
    }
    // Read without the lock: another thread may read the same file too.
    let shape = Arc::new(read_shape(file)?);
    PACKAGE_SHAPES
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
            Some((name, rest)) => self.members.as_ref()?.get(*name)?.walk(rest),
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
        } else {
            PathEnd::Unknown
        }
    }

    fn merge_members(&mut self, members: Scope) {
        let mine = self.members.get_or_insert_with(Scope::default);
        for (name, binding) in members {
            mine.entry(name).or_default().merge(binding);
        }
    }

    fn merge(&mut self, other: Binding) {
        self.const_enum |= other.const_enum;
        self.concrete_enum |= other.concrete_enum;
        self.enum_members.extend(other.enum_members);
        self.type_decl |= other.type_decl;
        self.value_decl |= other.value_decl;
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
    for stmt in &program.body {
        match stmt {
            Statement::ImportDeclaration(import) => {
                let Some(spec) = import.source.value.as_str() else { continue };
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
                }
            }
            Statement::ExportDeclaration(export) => {
                declare(&mut shape, &export.declaration, declaration_file, true, scoping);
            }
            Statement::ExportNamedDeclaration(export) => {
                for spec in &export.specifiers {
                    let local = spec.local.name().to_string();
                    add_export(&mut shape, &spec.exported.name(), Export::Local(local));
                }
            }
            Statement::ExportFromDeclaration(export) => {
                let Some(spec) = export.source.value.as_str() else { continue };
                for specifier in &export.specifiers {
                    let name = specifier.local.name().to_string();
                    let how = Export::From { spec: spec.to_string(), name };
                    add_export(&mut shape, &specifier.exported.name(), how);
                }
            }
            Statement::ExportAllDeclaration(export) => {
                let Some(spec) = export.source.value.as_str() else { continue };
                match &export.exported {
                    Some(name) => {
                        let how = Export::Namespace { spec: spec.to_string() };
                        add_export(&mut shape, &name.name(), how);
                    }
                    None => shape.stars.push(spec.to_string()),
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
                    declare(&mut shape, declaration, declaration_file, export_context, scoping);
                }
            }
        }
    }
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
    scoping: Option<&Scoping>,
) {
    if let Declaration::TSImportEqualsDeclaration(d) = declaration {
        // `export import X = ...` isn't followed.
        if exported {
            add_export(shape, &d.id.name, Export::Other);
        }
        return;
    }
    let mut names: Vec<String> = Vec::new();
    declare_in(&mut shape.locals, declaration, ambient, scoping, &mut names);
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
    scoping: Option<&Scoping>,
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
                add_const_enum(binding, e, ambient, scoping);
            } else {
                binding.value_decl = true;
            }
        }
        Declaration::TSNamespaceDeclaration(ns) => {
            let members = namespace_members(&ns.body, ambient || ns.declare, scoping);
            let binding = bind(scope, names, &ns.id.name);
            binding.value_decl |= !crate::class_metadata::declares_only_types(&ns.body);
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
            let binding = scope.entry(d.id.name.to_string()).or_default();
            if d.import_kind.is_type() {
                binding.type_decl = true;
            } else {
                binding.value_decl = true;
            }
        }
        Declaration::TSExternalModuleDeclaration(_) | Declaration::TSGlobalDeclaration(_) => {}
    }
}

/// The members a namespace body exports: in an `ambient` (`declare`d) one,
/// every member.
fn namespace_members(
    body: &TSNamespaceDeclarationBody<'_>,
    ambient: bool,
    scoping: Option<&Scoping>,
) -> Scope {
    let mut members = Scope::default();
    match body {
        TSNamespaceDeclarationBody::TSModuleBlock(block) => {
            for stmt in &block.body {
                let declaration = match stmt {
                    Statement::ExportDeclaration(export) => &export.declaration,
                    _ if ambient => match stmt.as_declaration() {
                        Some(declaration) => declaration,
                        None => continue,
                    },
                    _ => continue,
                };
                declare_in(&mut members, declaration, ambient, scoping, &mut Vec::new());
            }
        }
        // `namespace A.B { ... }`: `B` is a member of `A`.
        TSNamespaceDeclarationBody::TSNamespaceDeclaration(ns) => {
            let nested = namespace_members(&ns.body, ambient || ns.declare, scoping);
            let binding = members.entry(ns.id.name.to_string()).or_default();
            binding.value_decl |= !crate::class_metadata::declares_only_types(&ns.body);
            binding.merge_members(nested);
        }
    }
    members
}
