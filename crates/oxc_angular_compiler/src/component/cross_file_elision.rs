//! Cross-file type-only export detection and imported-value resolution using
//! oxc_resolver and oxc_parser.
//!
//! This module resolves import paths to actual files and analyzes their exports:
//!
//! - `is_type_only_import` determines if exports are type-only (interfaces,
//!   type aliases) or have runtime values, improving `ImportElisionAnalyzer`'s
//!   accuracy — compare-test machinery, since bundlers handle elision in
//!   production.
//! - `resolve_export_value` evaluates exported `const` initializers, and the
//!   types of what a declaration file declares, the way ngtsc's program-wide
//!   checker does, feeding the decorator metadata evaluator
//!   (`TransformOptions::resolve_imported_values`). A value that can't be
//!   resolved or read statically resolves to `None`, and the caller falls back
//!   to the opaque import reference.

use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::cmp::Reverse;
use std::collections::{BinaryHeap, HashMap, VecDeque};
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::rc::{Rc, Weak};
use std::sync::Arc;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    BindingPattern, Class, Declaration, ExportDefaultDeclarationKind, Expression,
    ImportDeclarationSpecifier, Program, Statement, TSNamespaceDeclarationBody,
};
use oxc_parser::Parser;
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::SourceType;
use rustc_hash::{FxHashMap, FxHashSet};

use super::defer_resolver::{ClassUse, declared_class_selector, decorated_class_selector};
use super::{AngularVersion, FileInfo, ImportedName};
use crate::directive::{
    Budget, DeclarationKind, Evaluator, ForeignRef, ImportValueResolver, MAX_DEPTH, RefKind,
    StaticValue, StringConsts, TransformFunction, Value,
};
use crate::ng_module::module_with_providers::OutsideCall;
use crate::util::exports_every_declaration;
use crate::util::read_text::read_text;
pub use modules::ModuleCache;
use modules::{FileFacts, FileId, FileSet, Modules, ReadValue, StarredExport};
use name_guess::NameGuess;
use ng_module_scope::in_node_modules;
pub use types_resolver::TypesResolver;

mod const_enums;
mod inherited_ctor;
mod input_transform;
mod modules;
mod name_guess;
mod ng_module_scope;
mod project_tsconfig;
mod types_resolver;

pub(crate) use ng_module_scope::{CompiledFile, ImportedClass, ImportedKind};

pub(crate) use const_enums::{ExportedType, PathEnd, TypeDeclaration, can_be_called};

/// `replacements` as [`Modules`] looks them up: with the real path of each
/// file, and the replaced ones also as given.
fn replacement_map<K: AsRef<Path>, V: AsRef<Path>>(
    replacements: impl IntoIterator<Item = (K, V)>,
) -> FxHashMap<PathBuf, PathBuf> {
    let mut map = FxHashMap::default();
    for (from, to) in replacements {
        let (from, to) = (from.as_ref(), to.as_ref());
        let to = PathBuf::from(real_path(to));
        map.insert(PathBuf::from(real_path(from)), to.clone());
        map.insert(from.to_path_buf(), to);
    }
    map
}

/// The tsconfig file `file` is compiled with under the tsconfig at
/// `tsconfig_path` (the referenced project that includes it, else the
/// tsconfig itself, see [`project_tsconfig`]). `None` when the tsconfig
/// can't be found, read or parsed.
pub(crate) fn project_tsconfig_file(tsconfig_path: &Path, file: &Path) -> Option<PathBuf> {
    project_tsconfig::tsconfig_for(tsconfig_path, file)
        .map(|tsconfig| tsconfig.path().to_path_buf())
}

type FxIndexSet<T> = indexmap::IndexSet<T, rustc_hash::FxBuildHasher>;
/// The names a module exports, in the order it writes them.
type FxIndexMap<K, V> = indexmap::IndexMap<K, V, rustc_hash::FxBuildHasher>;

/// `(file, exported_name, local_name, implicit_standalone)` -> how a
/// template uses the class (see `Inner::selector_memo`).
type SelectorMemo = FxHashMap<(String, String, String, bool), Option<ClassUse>>;

/// Result of analyzing a file's exports
#[derive(Debug, Clone)]
pub struct ExportInfo {
    /// Whether this export is type-only (interface, type alias)
    pub is_type_only: bool,
    /// If re-export, the source module and original name
    pub re_export_source: Option<(String, String)>,
    /// The local binding this export's value is defined by: its own name for
    /// `export const X = …`, the local name for `export { Y as X }`, and
    /// `"default"` for `export default <expr>` (evaluated lazily, since
    /// `evaluate_name("default")` can't). `None` for types and re-exports.
    ///
    /// Values are evaluated on demand in [`Inner::eval_export`] rather than
    /// when the file is read: what they are can depend on the files it
    /// imports.
    pub(crate) value_local: Option<String>,
    /// The value, when [`Inner::export_value_at`] can answer it without
    /// evaluating it.
    pub(crate) known: Known,
}

/// What the value of an export is, as its declaration alone tells.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Known {
    /// It has to be evaluated.
    Nothing,
    /// A reference to a top-level class or function.
    Reference,
    /// None that ngtsc has: `new InjectionToken('x')`.
    Dynamic,
}

/// `file` as the resolver writes a real path: `/tmp` is a link on macOS,
/// and on Windows without the `\\?\` prefix `canonicalize` adds.
fn real_path(file: &Path) -> String {
    let path = std::fs::canonicalize(file).unwrap_or_else(|_| file.to_path_buf());
    without_verbatim_prefix(&path_text(&path)).into_owned()
}

/// `path.to_string_lossy()`, which looks at each character even when all are valid.
fn path_text(path: &Path) -> Cow<'_, str> {
    path.to_str().map_or_else(|| path.to_string_lossy(), Cow::Borrowed)
}

/// `path` without the `\\?\` prefix of a Windows verbatim path
/// (`\\?\C:\a` -> `C:\a`, `\\?\UNC\server\share` -> `\\server\share`), the
/// way [`real_path`] writes it. Any other path is left as it is.
fn without_verbatim_prefix(path: &str) -> Cow<'_, str> {
    if let Some(share) = path.strip_prefix(r"\\?\UNC\") {
        Cow::Owned(format!(r"\\{share}"))
    } else if let Some(local) = path.strip_prefix(r"\\?\") {
        Cow::Borrowed(local)
    } else {
        Cow::Borrowed(path)
    }
}

/// `target` as `resolve_dts` can take it: a file in `target`'s own
/// directory to resolve from, and `./<last name>` with a `#` escaped. An
/// absolute path is not always a specifier (`C:\lib` reads as the URL
/// scheme `C:`, `\\server\share` as a package, and a `#` starts a
/// fragment), and a relative one does not exist across drives. Only the
/// last name is read as a specifier, so a `?` there still starts a query.
fn dts_lookup(target: &Path) -> Option<(PathBuf, String)> {
    let parent = target.parent()?;
    // oxc_resolver's escape for a `#` that is no fragment.
    let name = target.file_name()?.to_str()?.replace('#', "\0#");
    Some((parent.join("_"), format!("./{name}")))
}

/// What `program` exports, by name (`*:<source>` for an `export *`).
fn exports_of(program: &Program<'_>) -> FxIndexMap<String, ExportInfo> {
    let mut exports = FxIndexMap::default();
    let every_declaration = exports_every_declaration(program);
    // What a namespace or an augmented module holds is exported by the file only with
    // `export = N`, or as the ambient module that is imported.
    let has_inner_exports = program.source_type.is_script()
        || program.body.iter().any(|stmt| matches!(stmt, Statement::TSExportAssignment(_)));
    // TypeScript binds the functions of a file first (`bindEachFunctionsFirst`).
    for functions in [true, false] {
        for stmt in program.body.iter().filter(|stmt| declares_function(stmt) == functions) {
            match stmt.as_declaration() {
                Some(declaration) if every_declaration => {
                    Inner::analyze_declaration(declaration, &mut exports, true);
                }
                Some(_) if !has_inner_exports => {}
                _ => Inner::analyze_statement(stmt, &mut exports, true),
            }
        }
    }
    Inner::mark_known(program, &mut exports);
    exports
}

/// Whether `stmt` declares a function, exported or not.
fn declares_function(stmt: &Statement<'_>) -> bool {
    match stmt {
        Statement::FunctionDeclaration(_) => true,
        Statement::ExportDeclaration(decl) => {
            matches!(decl.declaration, Declaration::FunctionDeclaration(_))
        }
        Statement::ExportDefaultDeclaration(decl) => {
            matches!(decl.declaration, ExportDefaultDeclarationKind::FunctionDeclaration(_))
        }
        _ => false,
    }
}

/// Bounds a re-export chain (`export { X } from ...`, `export *`) followed
/// while resolving a value; deeper chains stay opaque.
const MAX_EXPORT_CHAIN: u16 = 64;

/// The functions of `@angular/core` that most metadata names, and that need no
/// look at its large declaration files: neither is generic or overloaded.
/// Their [`ForeignRef::file`] is empty.
const CORE_FUNCTIONS: [&str; 2] = ["booleanAttribute", "numberAttribute"];

/// Cross-file analyzer for detecting type-only exports and reading exported
/// values.
///
/// This analyzer resolves import paths to actual files, parses them, and
/// determines if exports are type-only (interfaces, type aliases) or have
/// runtime values (classes, functions, variables). The state lives in an
/// `Rc<Inner>` so [`CrossFileResolver`]s handed to the metadata evaluator can
/// outlive the borrow of this analyzer; interior mutability lets the
/// evaluator reenter: evaluating a file's exports can require the values of
/// files it imports.
pub struct CrossFileAnalyzer {
    inner: Rc<Inner>,
}

struct Inner {
    /// Where modules lead, and what the files they lead to hold.
    modules: Arc<Modules>,
    /// Cache of file path -> export analysis
    cache: RefCell<FxHashMap<String, Arc<FileFacts>>>,
    /// Files parsed for what their facts don't have, or for the facts by
    /// [`Self::facts`], so that a file is mostly parsed once.
    parsed: RefCell<FxHashMap<String, Rc<ParsedFile>>>,
    /// Memoized per-export value evaluations: `(file, local_name)` -> value.
    value_memo: RefCell<FxHashMap<(FileId, String), Arc<ReadValue>>>,
    /// Memoized standalone class selectors: `(file, exported_name, local_name,
    /// implicit_standalone)` -> selector (see
    /// [`Self::standalone_directive_selector`]).
    selector_memo: RefCell<SelectorMemo>,
    /// Exports whose evaluation is in progress (circular `const` chains —
    /// `a.A = b.B; b.B = a.A`).
    evaluating_values: RefCell<FxHashSet<(FileId, String)>>,
    /// The address on the stack where [`Self::within_stack`] was called first,
    /// while that call lasts.
    stack_start: Cell<Option<usize>>,
    /// How many calls of functions of other files are being evaluated, each in the one before.
    calls: Cell<u16>,
    /// Files read to resolve exported values, so build tools can watch them.
    value_dependencies: RefCell<FileSet>,
    /// The files whose functions were called from another file.
    called_files: RefCell<FxHashSet<String>>,
    /// The same, for the files [`Self::resolve_types`] gave (those of packages
    /// too, which are left out in the end).
    resolved_files: RefCell<FileSet>,
    /// Handle to this state, for the resolvers of the files in `parsed`
    /// (`parse_file` only sees `&self`).
    this: Weak<Inner>,
    /// Memoized NgModule scope reads (see [`ng_module_scope`]).
    scope: ng_module_scope::ScopeState,
    /// Memoized constructors of imported bases (see [`inherited_ctor`]).
    ctor: inherited_ctor::CtorState,
}

/// A file parsed once per analyzer: its program, and the consts the
/// evaluator reads it through, which resolve its imports with a
/// [`ParsedFileResolver`].
struct ParsedFile {
    // `consts` and `program` borrow `allocator`, which also holds the source
    // text. They're declared first so they drop first; the allocator is boxed
    // so it stays put when `ParsedFile` moves.
    consts: StringConsts<'static>,
    program: &'static Program<'static>,
    allocator: Box<Allocator>,
    /// Whether the text can't be parsed.
    is_broken: bool,
    /// Its scopes and the values of its enums: see [`Self::scoping`].
    scoping: OnceCell<Scoping>,
}

impl ParsedFile {
    /// Run `f` on the file's allocator, program and consts. `f` works for
    /// any lifetime, so nothing borrowed from them outlives `self`.
    fn with<R>(
        &self,
        f: impl for<'a> FnOnce(&'a Allocator, &'a Program<'a>, &'a StringConsts<'a>) -> R,
    ) -> R {
        // SAFETY: `program` and `consts` only borrow `self.allocator`, which
        // lives as long as `self`, so they're valid for the borrow of `self`.
        // `StringConsts` is invariant over its lifetime (its caches are
        // `RefCell`s), hence the cast; `f` can only store data borrowed for
        // that same lifetime in them, i.e. from the allocator.
        let consts = unsafe { &*std::ptr::from_ref(&self.consts).cast::<StringConsts<'_>>() };
        f(&self.allocator, self.program, consts)
    }

    /// Its scopes and the values of its enums, built for the first type of it
    /// that `emitDecoratorMetadata` describes.
    fn scoping(&self) -> &Scoping {
        self.scoping.get_or_init(|| {
            let builder = SemanticBuilder::new().with_enum_eval(true);
            builder.build(self.program).semantic.into_scoping()
        })
    }
}

/// The [`ImportValueResolver`] of a file in [`Inner::parsed`]: a
/// [`CrossFileResolver`] holding a `Weak` handle, so the cache doesn't keep
/// the analyzer alive.
struct ParsedFileResolver {
    inner: Weak<Inner>,
    from_file: PathBuf,
}

impl ImportValueResolver for ParsedFileResolver {
    fn module_call(&self, module: &str, path: &[&str], modules: bool) -> Option<OutsideCall> {
        self.inner.upgrade()?.module_call(&self.from_file, module, path, modules)
    }

    fn resolve(&self, module: &str, name: &str) -> Option<StaticValue> {
        let value = self.inner.upgrade()?.resolve_export_value(module, name, &self.from_file)?;
        Some(reached_through(value, Some(module)))
    }

    fn exports(&self, module: &ForeignRef) -> Option<Vec<(String, Option<StaticValue>)>> {
        self.inner.upgrade()?.export_values_of(module)
    }

    fn own_file(&self) -> Option<String> {
        Some(self.inner.upgrade()?.own_file(&self.from_file))
    }

    fn reads_own_file(&self) -> bool {
        self.inner.upgrade().is_some_and(|inner| inner.reads_own_file(&self.from_file))
    }

    fn forwarded_lists(&self, module: &str, path: &[&str]) -> u8 {
        self.inner.upgrade().map_or(0, |inner| inner.forwarded_lists(&self.from_file, module, path))
    }

    fn lacks(&self, module: &str, name: &str) -> bool {
        self.inner.upgrade().is_some_and(|inner| inner.lacks(module, name, &self.from_file))
    }

    fn assigned(&self, module: &str) -> Option<StaticValue> {
        self.inner.upgrade()?.assigned(module, &self.from_file)
    }

    fn is_module(&self, module: &str) -> bool {
        self.inner.upgrade().is_some_and(|inner| inner.has_exports(module, &self.from_file))
    }

    fn member(&self, target: &ForeignRef, key: &str) -> Option<StaticValue> {
        let value = self.inner.upgrade()?.foreign_member(target, key)?;
        Some(reached_through(value, target.owner.as_deref()))
    }

    fn call(
        &self,
        target: &ForeignRef,
        args: &[StaticValue],
        budget: &Budget,
    ) -> Option<StaticValue> {
        let value = self.inner.upgrade()?.foreign_call(target, args, budget)?;
        Some(reached_through(value, target.owner.as_deref()))
    }

    fn module(&self, module: &str) -> Option<ForeignRef> {
        self.inner.upgrade()?.foreign_module(module, &self.from_file)
    }

    fn imported_name(&self, target: &ForeignRef, source: &str) -> Option<ImportedName> {
        self.inner.upgrade()?.foreign_name(target, &self.from_file, source)
    }

    fn host_directive(
        &self,
        target: &ForeignRef,
        implicit_standalone: bool,
        depth: u32,
    ) -> Option<super::HostDirective> {
        self.inner.upgrade()?.host_directive(target, implicit_standalone, depth)
    }

    fn is_circular_host(&self, target: &ForeignRef, walk: &mut super::HostDirectiveWalk) -> bool {
        self.inner.upgrade().is_some_and(|inner| inner.is_circular_host(target, walk))
    }

    fn uninjectable_class(&self, target: &ForeignRef) -> Option<String> {
        self.inner.upgrade()?.uninjectable_class(target)
    }

    fn transform_function(&self, target: &ForeignRef) -> Option<TransformFunction> {
        self.inner.upgrade()?.transform_function(target)
    }

    fn declaration_kind(&self, target: &ForeignRef) -> Option<DeclarationKind> {
        self.inner.upgrade()?.declaration_kind(target)
    }
}

/// An [`ImportValueResolver`] bound to the file whose imports it resolves:
/// `module` specifiers are resolved relative to `from_file`'s directory,
/// exactly where the importing file's compiler would look.
pub(crate) struct CrossFileResolver {
    inner: Rc<Inner>,
    from_file: PathBuf,
}

impl ImportValueResolver for CrossFileResolver {
    fn module_call(&self, module: &str, path: &[&str], modules: bool) -> Option<OutsideCall> {
        self.inner.module_call(&self.from_file, module, path, modules)
    }

    fn resolve(&self, module: &str, name: &str) -> Option<StaticValue> {
        let value = self.inner.resolve_export_value(module, name, &self.from_file)?;
        Some(reached_through(value, Some(module)))
    }

    fn exports(&self, module: &ForeignRef) -> Option<Vec<(String, Option<StaticValue>)>> {
        self.inner.export_values_of(module)
    }

    fn own_file(&self) -> Option<String> {
        Some(self.inner.own_file(&self.from_file))
    }

    fn reads_own_file(&self) -> bool {
        self.inner.reads_own_file(&self.from_file)
    }

    fn forwarded_lists(&self, module: &str, path: &[&str]) -> u8 {
        self.inner.forwarded_lists(&self.from_file, module, path)
    }

    fn lacks(&self, module: &str, name: &str) -> bool {
        self.inner.lacks(module, name, &self.from_file)
    }

    fn assigned(&self, module: &str) -> Option<StaticValue> {
        self.inner.assigned(module, &self.from_file)
    }

    fn is_module(&self, module: &str) -> bool {
        self.inner.has_exports(module, &self.from_file)
    }

    fn member(&self, target: &ForeignRef, key: &str) -> Option<StaticValue> {
        let value = self.inner.foreign_member(target, key)?;
        Some(reached_through(value, target.owner.as_deref()))
    }

    fn call(
        &self,
        target: &ForeignRef,
        args: &[StaticValue],
        budget: &Budget,
    ) -> Option<StaticValue> {
        let value = self.inner.foreign_call(target, args, budget)?;
        Some(reached_through(value, target.owner.as_deref()))
    }

    fn module(&self, module: &str) -> Option<ForeignRef> {
        self.inner.foreign_module(module, &self.from_file)
    }

    fn imported_name(&self, target: &ForeignRef, source: &str) -> Option<ImportedName> {
        self.inner.foreign_name(target, &self.from_file, source)
    }

    fn import_failure(&self, target: &ForeignRef) -> Option<(String, String)> {
        self.inner.import_failure(target, &self.from_file)
    }

    fn host_directive(
        &self,
        target: &ForeignRef,
        implicit_standalone: bool,
        depth: u32,
    ) -> Option<super::HostDirective> {
        self.inner.host_directive(target, implicit_standalone, depth)
    }

    fn is_circular_host(&self, target: &ForeignRef, walk: &mut super::HostDirectiveWalk) -> bool {
        self.inner.is_circular_host(target, walk)
    }

    fn uninjectable_class(&self, target: &ForeignRef) -> Option<String> {
        self.inner.uninjectable_class(target)
    }

    fn transform_function(&self, target: &ForeignRef) -> Option<TransformFunction> {
        self.inner.transform_function(target)
    }

    fn declaration_kind(&self, target: &ForeignRef) -> Option<DeclarationKind> {
        self.inner.declaration_kind(target)
    }
}

/// A reference to what `path` names in `file` (see [`ForeignRef`]).
fn reference(file: String, path: Vec<String>) -> StaticValue {
    StaticValue::Reference(Arc::new(ForeignRef {
        file,
        path,
        owner: None,
        is_named: false,
        argument: None,
    }))
}

/// `value`, read through an import of `module`, which is the owner of its
/// references (see [`ForeignRef::owner`]) when it isn't a relative path.
fn reached_through(mut value: StaticValue, module: Option<&str>) -> StaticValue {
    if let Some(module) = module.filter(|module| !ng_module_scope::is_relative(module)) {
        value.set_owner(module);
    }
    value
}

/// The value of `path` (see [`ForeignRef::path`]) in the file `program`, whose
/// consts `evaluator` has.
fn declaration_value<'a>(
    evaluator: &Evaluator<'_, 'a>,
    allocator: &'a Allocator,
    program: &'a Program<'a>,
    path: &[String],
) -> Option<Value<'a>> {
    let (name, members) = path.split_first()?;
    let value = if name == "default" {
        let kind = program.body.iter().find_map(|stmt| match stmt {
            Statement::ExportDefaultDeclaration(decl) => match &decl.declaration {
                ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                    Some(RefKind::Class(class))
                }
                ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                    Some(RefKind::Function(function, 0))
                }
                _ => None,
            },
            _ => None,
        })?;
        Value::Reference { name: name.clone(), kind }
    } else {
        evaluator.evaluate_name(allocator.alloc_str(name))
    };
    Some(evaluator.follow(value, members.iter().map(String::as_str)))
}

/// The class `name` of `program`, or the one it exports by default for `"default"`.
fn class_or_default<'a>(program: &'a Program<'a>, name: &str) -> Option<&'a Class<'a>> {
    ng_module_scope::find_class(program, name).or_else(|| {
        program.body.iter().filter(|_| name == "default").find_map(|stmt| match stmt {
            Statement::ExportDefaultDeclaration(decl) => match &decl.declaration {
                ExportDefaultDeclarationKind::ClassDeclaration(class) => Some(&**class),
                _ => None,
            },
            _ => None,
        })
    })
}

/// The [`ClassUse`] of the class `local` declares in `program` (`"default"`
/// for `export default class {}`) and exports as `exported` (see
/// [`decorated_class_selector`]). `consts` are the program's.
fn standalone_class_selector<'a>(
    program: &'a Program<'a>,
    consts: &StringConsts<'a>,
    exported: &str,
    local: &str,
    implicit_standalone: bool,
) -> Option<ClassUse> {
    // A plain `class Local` must be exported as `exported` by a local
    // `export { Local as exported }`: the export map also records namespace
    // members, which can share the name of a top-level class the file doesn't
    // export (or exports under another name).
    let exported_locally = program.body.iter().any(|stmt| match stmt {
        Statement::ExportNamedDeclaration(decl) if !decl.export_kind.is_type() => {
            decl.specifiers.iter().any(|spec| {
                !spec.export_kind.is_type()
                    && spec.local.name() == local
                    && spec.exported.name() == exported
            })
        }
        _ => false,
    });
    let is_local = |class: &Class| class.id.as_ref().is_some_and(|id| id.name == local);
    let class = program.body.iter().find_map(|stmt| match stmt {
        Statement::ClassDeclaration(class) if exported_locally && is_local(class) => Some(&**class),
        Statement::ExportDeclaration(decl) => match &decl.declaration {
            Declaration::ClassDeclaration(class) if is_local(class) => Some(&**class),
            _ => None,
        },
        Statement::ExportDefaultDeclaration(decl) => match &decl.declaration {
            ExportDefaultDeclarationKind::ClassDeclaration(class)
                if is_local(class) || (local == "default" && class.id.is_none()) =>
            {
                Some(&**class)
            }
            _ => None,
        },
        _ => None,
    })?;
    decorated_class_selector(class, consts, implicit_standalone)
}

/// What a `.d.ts` file binds one of its exports to (see
/// [`declared_export_step`]).
enum DeclaredStep {
    /// A class the file declares, under the local name `.1`: its
    /// [`ClassUse`] when it is a standalone component, directive or pipe.
    Class(Option<ClassUse>, String),
    /// The export `.1` of the module `.0`: `export { .1 as name } from '.0'`,
    /// or a local name imported from it.
    Follow(String, String),
    /// Anything else: a type, a variable, a namespace.
    Other,
    /// The file doesn't export the name itself: these `export *` sources,
    /// in source order, each with whether it is `export type *`.
    Stars(Vec<(String, bool)>),
}

/// Whether the class `class` is named `name`.
fn class_named(class: &Class<'_>, name: &str) -> bool {
    class.id.as_ref().is_some_and(|id| id.name == name)
}

/// Whether `decl` declares the value or type `name` (other than a class).
fn declares(decl: &Declaration<'_>, name: &str) -> bool {
    match decl {
        Declaration::VariableDeclaration(vars) => vars
            .declarations
            .iter()
            .any(|var| var.id.get_binding_identifiers().iter().any(|id| id.name == name)),
        Declaration::FunctionDeclaration(f) => f.id.as_ref().is_some_and(|id| id.name == name),
        Declaration::TSInterfaceDeclaration(d) => d.id.name == name,
        Declaration::TSTypeAliasDeclaration(d) => d.id.name == name,
        Declaration::TSEnumDeclaration(d) => d.id.name == name,
        Declaration::TSNamespaceDeclaration(d) => d.id.name == name,
        // `export import name = Ns.X`
        Declaration::TSImportEqualsDeclaration(d) => d.id.name == name,
        _ => false,
    }
}

/// What the `.d.ts` `program` exports as `name`, as TypeScript's
/// `getExportsOfModule` sees it: its own exports first, then its
/// `export *` sources in order (which never re-export `default`).
fn declared_export_step(program: &Program<'_>, name: &str) -> DeclaredStep {
    let mut stars = Vec::new();
    let mut other = false;
    for stmt in &program.body {
        match stmt {
            Statement::ExportDeclaration(decl) => match &decl.declaration {
                Declaration::ClassDeclaration(class) if class_named(class, name) => {
                    return DeclaredStep::Class(declared_class_selector(class), name.to_string());
                }
                // Keep looking: a class may merge with an interface of its name.
                decl => other |= declares(decl, name),
            },
            Statement::ExportNamedDeclaration(decl) => {
                if let Some(spec) = decl.specifiers.iter().find(|spec| spec.exported.name() == name)
                {
                    if decl.export_kind.is_type() || spec.export_kind.is_type() {
                        return DeclaredStep::Other;
                    }
                    return declared_local_binding(program, &spec.local.name());
                }
            }
            Statement::ExportFromDeclaration(decl) => {
                if let Some(spec) = decl.specifiers.iter().find(|spec| spec.exported.name() == name)
                {
                    if decl.export_kind.is_type() || spec.export_kind.is_type() {
                        return DeclaredStep::Other;
                    }
                    // A source with a lone surrogate (`'\uD800'`) can't be resolved.
                    return match decl.source.value.as_str() {
                        Some(source) => {
                            DeclaredStep::Follow(source.to_string(), spec.local.name().to_string())
                        }
                        None => DeclaredStep::Other,
                    };
                }
            }
            Statement::ExportDefaultDeclaration(decl) if name == "default" => {
                return match &decl.declaration {
                    ExportDefaultDeclarationKind::ClassDeclaration(class) => DeclaredStep::Class(
                        declared_class_selector(class),
                        class
                            .id
                            .as_ref()
                            .map_or_else(|| "default".to_string(), |id| id.name.to_string()),
                    ),
                    ExportDefaultDeclarationKind::Identifier(id) => {
                        declared_local_binding(program, &id.name)
                    }
                    _ => DeclaredStep::Other,
                };
            }
            Statement::ExportAllDeclaration(decl) => match &decl.exported {
                Some(exported) if exported.name() == name => return DeclaredStep::Other,
                Some(_) => {}
                None => {
                    if let Some(source) = decl.source.value.as_str() {
                        stars.push((source.to_string(), decl.export_kind.is_type()));
                    }
                }
            },
            _ => {}
        }
    }
    if other {
        DeclaredStep::Other
    } else if name == "default" {
        DeclaredStep::Stars(Vec::new())
    } else {
        DeclaredStep::Stars(stars)
    }
}

/// What the top-level name `local` of the `.d.ts` `program` is bound to: a
/// class it declares, or a value it imports.
fn declared_local_binding(program: &Program<'_>, local: &str) -> DeclaredStep {
    // A class first: it may merge with an interface of its name.
    let class = program.body.iter().find_map(|stmt| match stmt {
        Statement::ClassDeclaration(class) if class_named(class, local) => Some(&**class),
        Statement::ExportDeclaration(decl) => match &decl.declaration {
            Declaration::ClassDeclaration(class) if class_named(class, local) => Some(&**class),
            _ => None,
        },
        Statement::ExportDefaultDeclaration(decl) => match &decl.declaration {
            ExportDefaultDeclarationKind::ClassDeclaration(class) if class_named(class, local) => {
                Some(&**class)
            }
            _ => None,
        },
        _ => None,
    });
    if let Some(class) = class {
        return DeclaredStep::Class(declared_class_selector(class), local.to_string());
    }
    let import = program.body.iter().find_map(|stmt| {
        let Statement::ImportDeclaration(import) = stmt else { return None };
        let step = import.specifiers.iter().flatten().find_map(|spec| match spec {
            ImportDeclarationSpecifier::ImportSpecifier(spec) if spec.local.name == local => {
                Some((spec.import_kind.is_type(), spec.imported.name().to_string()))
            }
            ImportDeclarationSpecifier::ImportDefaultSpecifier(spec)
                if spec.local.name == local =>
            {
                Some((false, "default".to_string()))
            }
            ImportDeclarationSpecifier::ImportNamespaceSpecifier(spec)
                if spec.local.name == local =>
            {
                Some((true, String::new()))
            }
            _ => None,
        })?;
        Some(match (step, import.source.value.as_str()) {
            ((false, imported), Some(source)) if !import.import_kind.is_type() => {
                DeclaredStep::Follow(source.to_string(), imported)
            }
            _ => DeclaredStep::Other,
        })
    });
    import.unwrap_or(DeclaredStep::Other)
}

/// What [`Inner::declared_export`] finds.
enum DeclaredLookup {
    /// The file doesn't export the name: the `export *` that reached it
    /// moves on to the next one, as in TypeScript's `getExportsOfModule`.
    Missing,
    /// The class the name is bound to, with the file that declares it and
    /// its name there, when it is a standalone component, directive or pipe;
    /// `None` when the name is bound to anything else.
    Found(Option<(ClassUse, (String, String))>),
}

/// Whether the value of the export `name` of a file with these `facts` needs its AST.
fn is_evaluated(facts: &FileFacts, name: &str) -> bool {
    let export = facts.exports.get(name);
    export.is_some_and(|export| export.value_local.is_some() && export.known == Known::Nothing)
}

/// Whether `path` is a TypeScript declaration file: `a.d.ts`, `a.d.css.ts`.
pub(crate) fn is_declaration_file(path: &Path) -> bool {
    // Most are none, and few of those have this in their name.
    path.as_os_str().to_str().is_none_or(|path| path.contains(".d."))
        && SourceType::from_path(path).is_ok_and(SourceType::is_typescript_definition)
}

impl CrossFileAnalyzer {
    /// Create a new cross-file analyzer.
    ///
    /// # Arguments
    ///
    /// * `base_dir` - The base directory for module resolution
    /// * `tsconfig_path` - Optional path to tsconfig.json for path aliases
    /// * `_values_enabled` - Unused: files are parsed on demand either way. Was: enable exported-value resolution (the
    ///   `resolve_imported_values` transform option)
    pub fn new(base_dir: &Path, tsconfig_path: Option<&Path>, _values_enabled: bool) -> Self {
        Self::for_file(base_dir, tsconfig_path)
    }

    /// Whether the project of the compiled file sets `verbatimModuleSyntax`:
    /// TypeScript then keeps every import and specifier without `type`.
    pub(crate) fn verbatim_module_syntax(&self) -> bool {
        self.inner
            .modules
            .tsconfig()
            .is_some_and(|tsconfig| tsconfig.compiler_options.verbatim_module_syntax == Some(true))
    }

    /// Whether the project of the compiled file sets `emitDecoratorMetadata`, and then whether it
    /// has `strictNullChecks`, by default `strict_by_default`.
    pub(crate) fn emits_decorator_metadata(&self, strict_by_default: bool) -> Option<bool> {
        let options = &self.inner.modules.tsconfig()?.compiler_options;
        (options.emit_decorator_metadata == Some(true))
            .then(|| options.strict_null_checks.or(options.strict).unwrap_or(strict_by_default))
    }

    /// Whether each file is compiled on its own (`getIsolatedModules`):
    /// TypeScript then inlines no read of another file's `const enum`.
    pub(crate) fn isolated_modules(&self) -> bool {
        self.verbatim_module_syntax()
            || self
                .inner
                .modules
                .tsconfig()
                .is_some_and(|tsconfig| super::tsconfig_lib::isolated_modules(tsconfig.path()))
    }

    /// A cross-file analyzer for compiling `file`, with the aliases of the
    /// project `file` belongs to under `tsconfig_path` (the tsconfig itself,
    /// or the project it references whose `include` lists `file`, as for
    /// the solution-style `tsconfig.json` of `ng new`). A tsconfig that can't
    /// be found, read or parsed is not used.
    pub fn for_file(file: &Path, tsconfig_path: Option<&Path>) -> Self {
        Self::for_compilation(file, tsconfig_path, None, None, None)
    }

    /// [`Self::for_file`] with [`Self::with_file_replacements`], evaluating
    /// for `angular_version`, and sharing what it finds with the other
    /// analyzers of `cache`.
    pub(crate) fn for_compilation(
        file: &Path,
        tsconfig_path: Option<&Path>,
        replacements: Option<&HashMap<PathBuf, PathBuf>>,
        angular_version: Option<AngularVersion>,
        cache: Option<&ModuleCache>,
    ) -> Self {
        let tsconfig = tsconfig_path.and_then(|path| project_tsconfig::tsconfig_for(path, file));
        let new = || {
            let replacements = replacements.map(replacement_map).unwrap_or_default();
            Modules::new(tsconfig.clone(), replacements, angular_version)
        };
        Self::over(match cache {
            Some(cache) => cache.modules(tsconfig.as_ref(), replacements, angular_version, new),
            None => Arc::new(new()),
        })
    }

    fn over(modules: Arc<Modules>) -> Self {
        Self {
            inner: Rc::new_cyclic(|this| Inner {
                modules,
                cache: RefCell::new(FxHashMap::default()),
                parsed: RefCell::new(FxHashMap::default()),
                value_memo: RefCell::new(FxHashMap::default()),
                selector_memo: RefCell::new(FxHashMap::default()),
                evaluating_values: RefCell::new(FxHashSet::default()),
                stack_start: Cell::new(None),
                calls: Cell::new(0),
                value_dependencies: RefCell::new(FileSet::default()),
                called_files: RefCell::new(FxHashSet::default()),
                resolved_files: RefCell::new(FileSet::default()),
                this: this.clone(),
                scope: ng_module_scope::ScopeState::default(),
                ctor: inherited_ctor::CtorState::default(),
            }),
        }
    }

    /// Read `replacements`' values in place of their keys, like the Angular
    /// CLI's `fileReplacements`: a module that resolves to a key resolves to
    /// its value instead, wherever it is imported from. The replacement's own
    /// imports then resolve from its directory, and it is the file reported
    /// as a dependency of the values read.
    ///
    /// Keys and values are compared as the resolver writes paths (real paths),
    /// and keys also as given. One level only, like the CLI: a value is not
    /// looked up again.
    #[must_use]
    pub fn with_file_replacements<K: AsRef<Path>, V: AsRef<Path>>(
        self,
        replacements: impl IntoIterator<Item = (K, V)>,
    ) -> Self {
        let map = replacement_map(replacements);
        let modules = &self.inner.modules;
        let tsconfig = modules.tsconfig().cloned();
        Self::over(Arc::new(Modules::new(tsconfig, map, modules.angular_version())))
    }

    /// Check if an import is type-only by analyzing the source file.
    ///
    /// Returns `true` if the export is definitely type-only (interface, type alias).
    /// Returns `false` if the export has a runtime value or cannot be determined.
    pub fn is_type_only_import(
        &self,
        import_source: &str,
        import_name: &str,
        from_file: &Path,
    ) -> bool {
        self.inner.is_type_only_import(import_source, import_name, from_file)
    }

    /// Resolve the actual source file path for an import, tracing through barrel exports.
    ///
    /// Returns the relative path from `from_file` to the actual source file where
    /// the export is defined, or `None` for unresolvable/package imports.
    pub fn resolve_import_source_path(
        &self,
        import_source: &str,
        import_name: &str,
        from_file: &Path,
    ) -> Option<String> {
        self.inner.resolve_import_source_path(import_source, import_name, from_file)
    }

    /// Whether two specifiers in `from_file` lead to the same module.
    pub(crate) fn is_same_module(&self, one: &str, other: &str, from_file: &Path) -> bool {
        one == other
            || from_file.parent().is_some_and(|dir| {
                let path = |specifier| self.inner.resolve_module_spec(dir, specifier);
                path(one).is_some_and(|one| path(other) == Some(one))
            })
    }

    /// The static value `import_name` is exported with from `import_source`,
    /// as `import_source` is written in `from_file`, following re-export
    /// chains. `None` when unresolvable — the caller keeps the opaque import
    /// reference. Files read are recorded in [`Self::take_value_dependencies`].
    ///
    /// `CrossFileResolver` calls `Inner::resolve_export_value` directly; this
    /// wrapper exists for tests.
    #[cfg(test)]
    pub(crate) fn resolve_export_value(
        &self,
        import_source: &str,
        import_name: &str,
        from_file: &Path,
    ) -> Option<StaticValue> {
        self.inner.resolve_export_value(import_source, import_name, from_file)
    }

    /// The selector of the standalone `@Component` or `@Directive` class (or
    /// the name of the standalone `@Pipe`) that `import_name` is exported as
    /// from `import_source`, as `import_source` is written in `from_file`,
    /// following re-exports. Used to tell whether a template uses the
    /// class, for `@defer` (#313). It comes
    /// with the file that declares the class and the class's name there,
    /// which tell two references to one class apart from two classes.
    ///
    /// A class from a module TypeScript resolves to a `.d.ts` (a package, or
    /// a library built into `dist/`) is read from the `.d.ts` (the `ɵcmp`,
    /// `ɵdir` or `ɵpipe` declaration its compiler wrote), as ngtsc does
    /// (#769).
    ///
    /// `None` when the import can't be followed to a class declaration
    /// (unresolvable paths, a package without typings), the class isn't a
    /// standalone component or directive, or its `selector` or `standalone`
    /// isn't a literal: the caller keeps the import eager. Files read are recorded in
    /// [`Self::take_value_dependencies`], except those in `node_modules`.
    pub(crate) fn standalone_directive_selector(
        &self,
        import_source: &str,
        import_name: &str,
        from_file: &Path,
        implicit_standalone: bool,
    ) -> Option<(ClassUse, (String, String))> {
        self.inner.standalone_directive_selector(
            import_source,
            import_name,
            from_file,
            implicit_standalone,
        )
    }

    /// The resolver the decorator evaluator reads `from_file`'s imported
    /// bindings through (see `TransformOptions::resolve_imported_values`).
    pub(crate) fn value_resolver(&self, from_file: PathBuf) -> CrossFileResolver {
        CrossFileResolver { inner: Rc::clone(&self.inner), from_file }
    }

    /// What `describe` says of the type `declaration`, given the scopes, the
    /// consts and the path of the file that declares it.
    pub(crate) fn described_type(
        &self,
        declaration: &TypeDeclaration,
        describe: impl FnOnce(&Scoping, &StringConsts<'_>, &Path) -> Option<String>,
    ) -> Option<String> {
        let modules = &self.inner.modules;
        let path = modules.path(declaration.file);
        let read = || {
            let file = self.inner.parsed_file(&path)?;
            file.with(|_, _, consts| describe(file.scoping(), consts, Path::new(&path)))
        };
        if in_node_modules(&path) {
            let read = || self.inner.read_of_package(read);
            return modules.runtime_type_of(declaration.file, &declaration.path, read);
        }
        read()
    }

    /// The files read to resolve exported values since the last call, for
    /// `TransformResult::dependencies` / watch wiring: each once, sorted.
    pub(crate) fn take_value_dependencies(&self) -> Vec<String> {
        self.inner.take_value_dependencies()
    }

    /// Clear the analysis cache.
    pub fn clear_cache(&mut self) {
        let modules = self.inner.modules.emptied();
        *self = Self::over(Arc::new(modules));
    }

    /// Get the number of cached files.
    pub fn cache_size(&self) -> usize {
        self.inner.cache_size()
    }
}

impl Inner {
    /// Check if an import is type-only by analyzing the source file.
    ///
    /// Returns `true` if the export is definitely type-only (interface, type alias).
    /// Returns `false` if the export has a runtime value or cannot be determined.
    ///
    /// # Arguments
    ///
    /// * `import_source` - The import source path (e.g., "./types", "@angular/core")
    /// * `import_name` - The name being imported (e.g., "User", "Component")
    /// * `from_file` - The file containing the import statement
    pub fn is_type_only_import(
        &self,
        import_source: &str,
        import_name: &str,
        from_file: &Path,
    ) -> bool {
        // Resolve the import path to a file
        let resolved = match from_file.parent() {
            Some(parent) => match self.modules.resolve(parent, import_source) {
                Some(resolution) => {
                    let full_path = &resolution.path;
                    // Skip node_modules - pre-compiled packages don't have interface
                    // declarations visible in their source. Assume value (conservative).
                    if in_node_modules(&path_text(full_path)) {
                        return false;
                    }
                    full_path.to_string_lossy().to_string()
                }
                None => return false, // Cannot resolve - assume value (conservative)
            },
            None => return false,
        };

        self.analyze_file(&resolved);

        // Check the result from cache
        self.check_export_is_type_only(&resolved, import_name)
    }

    /// Resolve the actual source file path for an import, tracing through barrel exports.
    ///
    /// This is useful for resolving imports like `import { Component } from './index'`
    /// where `./index.ts` contains `export { Component } from './component'`.
    ///
    /// Returns the relative path from `from_file` to the actual source file where
    /// the export is defined.
    ///
    /// # Arguments
    ///
    /// * `import_source` - The import source path (e.g., "./index", "@angular/core")
    /// * `import_name` - The name being imported (e.g., "Component", "User")
    /// * `from_file` - The file containing the import statement
    ///
    /// # Returns
    ///
    /// `Some(path)` if the import can be traced to its source, where `path` is the
    /// relative path from `from_file`'s directory to the source file.
    /// `None` if the import cannot be resolved or is a package import.
    pub fn resolve_import_source_path(
        &self,
        import_source: &str,
        import_name: &str,
        from_file: &Path,
    ) -> Option<String> {
        // Skip package imports - we cannot resolve these
        if import_source.starts_with('@') || !import_source.starts_with('.') {
            return None;
        }

        // Resolve the initial import path to a file
        let resolved = &self.modules.resolve(from_file.parent()?, import_source)?.path;

        let resolved_str = resolved.to_string_lossy().to_string();
        self.analyze_file(&resolved_str);

        // Trace through re-exports to find the actual source
        let source_path = self.trace_export_source(resolved, import_name)?;

        // Calculate relative path from from_file's directory to the source
        let from_dir = from_file.parent()?;
        self.make_relative_path(from_dir, &source_path)
    }

    /// The static value `import_name` is exported with from `import_source`,
    /// as `import_source` is written in `from_file`, following re-export
    /// chains like `is_type_only_import` does. `None` when the import can't
    /// be resolved, the export doesn't exist, or its value isn't statically
    /// analyzable — the caller keeps the opaque import reference either way.
    ///
    /// Files read this way are recorded in [`Self::take_value_dependencies`].
    pub(crate) fn resolve_export_value(
        &self,
        import_source: &str,
        import_name: &str,
        from_file: &Path,
    ) -> Option<StaticValue> {
        if import_source == "@angular/core" && CORE_FUNCTIONS.contains(&import_name) {
            return Some(reference(String::new(), vec![import_name.to_string()]));
        }
        match self.value_module(&path_text(from_file), import_source) {
            Some(file) => self.export_value_at(&file, import_name),
            None => self.no_module(from_file, import_source),
        }
    }

    /// The file that the module `spec`, as the file `from` writes it, has its
    /// values in: its source, or what TypeScript reads for a compiled module
    /// (a package, a `.js` file next to a `.d.ts`): the declaration file.
    fn value_module(&self, from: &str, spec: &str) -> Option<String> {
        let is_typescript = |file: &str| {
            let extension = Path::new(file).extension().and_then(OsStr::to_str);
            matches!(extension, Some("ts" | "tsx" | "mts" | "cts"))
        };
        let source = if is_declaration_file(Path::new(from)) {
            None
        } else {
            self.resolve_module_spec(Path::new(from).parent()?, spec)
                .filter(|file| !in_node_modules(file))
        };
        if source.as_deref().is_some_and(is_typescript) {
            return source;
        }
        let types = self.modules.types_from(self.modules.id(from), spec);
        types.map(|file| self.modules.path(file)).filter(|file| is_typescript(file)).or(source)
    }

    /// The facts of `file`, whose exported values are read: it's watched,
    /// unless a package has it.
    fn value_facts(&self, file: &str) -> Option<Arc<FileFacts>> {
        self.value_facts_for(file, |_| false)
    }

    /// [`Self::value_facts`], with `is_read_next` as in [`Self::facts`].
    fn value_facts_for(
        &self,
        file: &str,
        is_read_next: impl FnOnce(&FileFacts) -> bool,
    ) -> Option<Arc<FileFacts>> {
        self.value_facts_of(self.modules.id(file), is_read_next)
    }

    /// [`Self::value_facts_for`] the `file`.
    fn value_facts_of(
        &self,
        file: FileId,
        is_read_next: impl FnOnce(&FileFacts) -> bool,
    ) -> Option<Arc<FileFacts>> {
        self.value_depends_on(file);
        self.facts(file, is_read_next)
    }

    /// Records that a value is read from `file`, unless a package has it.
    fn value_depends_on(&self, file: FileId) {
        if !self.modules.is_in_package(file) {
            self.value_dependencies.borrow_mut().insert(file);
        }
    }

    fn standalone_directive_selector(
        &self,
        import_source: &str,
        import_name: &str,
        from_file: &Path,
        implicit_standalone: bool,
    ) -> Option<(ClassUse, (String, String))> {
        let mut from = from_file.to_path_buf();
        let mut spec = import_source.to_string();
        let mut name = import_name.to_string();
        for _ in 0..MAX_EXPORT_CHAIN {
            // A module TypeScript resolves to a `.d.ts` (a package, a library
            // built into `dist/`) is compiled: the selector of its class is in
            // the `.d.ts`.
            if let Some(declaration) = self.resolve_declaration(&from, &spec) {
                let mut visited = FxHashSet::default();
                return match self.declared_export(declaration, &name, 0, &mut visited) {
                    DeclaredLookup::Found(found) => found,
                    DeclaredLookup::Missing => None,
                };
            }
            let file = self.resolve_module_spec(from.parent()?, &spec)?;
            if in_node_modules(&file) {
                return None;
            }
            self.value_depends_on(self.modules.id(&file));
            self.analyze_file(&file);
            let info = self.cache.borrow().get(&file)?.exports.get(&name).cloned();
            let Some(info) = info.filter(|info| info.value_local.as_deref() != Some("default"))
            else {
                // `export * from './x'` and `export default X`
                return self.exported_class_use(&file, &name, implicit_standalone);
            };
            match info.re_export_source {
                None => {
                    let local = info.value_local?;
                    return match self.class_selector(&file, &name, &local, implicit_standalone) {
                        Some(selector) => Some((selector, (file, local))),
                        // `import {X} from './x'; export {X};`
                        None => self.exported_class_use(&file, &name, implicit_standalone),
                    };
                }
                Some((source, original)) => {
                    if original == "*" {
                        return None;
                    }
                    from = PathBuf::from(file);
                    spec = source;
                    name = original;
                }
            }
        }
        None
    }

    /// The [`ClassUse`] of the class that `file` exports as `name`, with the file that declares it
    /// and its name there.
    fn exported_class_use(
        &self,
        file: &str,
        name: &str,
        implicit_standalone: bool,
    ) -> Option<(ClassUse, (String, String))> {
        let (file, name) = self.find_export_path(file, &[name.to_string()])?;
        let class_use = self.parsed_file(&file)?.with(|_, program, consts| {
            let class = ng_module_scope::find_class(program, &name)?;
            if is_declaration_file(Path::new(&file)) {
                declared_class_selector(class)
            } else {
                decorated_class_selector(class, consts, implicit_standalone)
            }
        })?;
        Some((class_use, (file, name)))
    }

    /// `spec`, as written in `containing_file`, resolved as TypeScript
    /// resolves it and replaced (`file_replacements`): `None` unless that is
    /// a declaration file.
    fn resolve_declaration(&self, containing_file: &Path, spec: &str) -> Option<String> {
        let path = self.modules.declaration(containing_file, spec)?;
        is_declaration_file(&path).then(|| path.to_string_lossy().into_owned())
    }

    /// The class the `.d.ts` file `file` exports as `name`, following
    /// re-exports, `export *` and `import { X } from …; export { X }`, as
    /// bundled typings split a package into chunks. `visited` holds the
    /// `(file, name)` pairs this lookup has read, so each is read once even
    /// when `export *` loops back; `depth` bounds the chain.
    fn declared_export(
        &self,
        file: String,
        name: &str,
        depth: u16,
        visited: &mut FxHashSet<(String, String)>,
    ) -> DeclaredLookup {
        if !visited.insert((file.clone(), name.to_string())) {
            // `getExportsOfModule` reads each module once.
            return DeclaredLookup::Missing;
        }
        if depth >= MAX_EXPORT_CHAIN {
            return DeclaredLookup::Found(None);
        }
        // A library outside `node_modules` (linked into it, or a tsconfig
        // `paths` entry) is rebuilt while the app is watched.
        self.value_depends_on(self.modules.id(&file));
        let Some(parsed) = self.parsed_file(&file) else { return DeclaredLookup::Missing };
        let step = parsed.with(|_, program, _| declared_export_step(program, name));
        let from = Path::new(&file);
        match step {
            DeclaredStep::Class(class_use, local) => {
                DeclaredLookup::Found(class_use.map(|class_use| (class_use, (file, local))))
            }
            DeclaredStep::Other => DeclaredLookup::Found(None),
            DeclaredStep::Follow(spec, imported) => {
                DeclaredLookup::Found(self.resolve_declaration(from, &spec).and_then(|next| {
                    match self.declared_export(next, &imported, depth + 1, visited) {
                        DeclaredLookup::Found(found) => found,
                        DeclaredLookup::Missing => None,
                    }
                }))
            }
            DeclaredStep::Stars(stars) => {
                for (spec, type_only) in stars {
                    let Some(next) = self.resolve_declaration(from, &spec) else { continue };
                    if let DeclaredLookup::Found(found) =
                        self.declared_export(next, name, depth + 1, visited)
                    {
                        // `export type *` re-exports it as a type.
                        return DeclaredLookup::Found(found.filter(|_| !type_only));
                    }
                }
                DeclaredLookup::Missing
            }
        }
    }

    /// [`standalone_class_selector`] memoized per `(file, exported, local)`,
    /// reading the file through [`Self::parsed_file`].
    fn class_selector(
        &self,
        file_path: &str,
        exported: &str,
        local: &str,
        implicit_standalone: bool,
    ) -> Option<ClassUse> {
        let key =
            (file_path.to_string(), exported.to_string(), local.to_string(), implicit_standalone);
        if let Some(cached) = self.selector_memo.borrow().get(&key) {
            return cached.clone();
        }
        let selector = self.parsed_file(file_path).and_then(|file| {
            file.with(|_, program, consts| {
                standalone_class_selector(program, consts, exported, local, implicit_standalone)
            })
        });
        self.selector_memo.borrow_mut().insert(key, selector.clone());
        selector
    }

    /// Every value `module` exports, for `{ ...ns }` (ngtsc's
    /// `ResolvedModule.getExports()`): each name with the value it resolves
    /// to, or `None` for one that can't be read statically — ngtsc keeps those
    /// as `DynamicValue`s in the object rather than dropping the key. `None` for a
    /// file without exports that is no ES module, or when not all of them can be read
    /// (see [`Self::has_every_export`]).
    fn export_values_of(&self, module: &ForeignRef) -> Option<Vec<(String, Option<StaticValue>)>> {
        let names = self.export_names_at(&module.file);
        if !self.has_every_export(&module.file)
            || (names.is_empty() && !self.is_module(&module.file)?)
        {
            return None;
        }
        let values = names.into_iter().map(|name| {
            let value = self.export_value_at(&module.file, &name);
            (name, value.map(|value| reached_through(value, module.owner.as_deref())))
        });
        Some(values.collect())
    }

    /// The names `file` exports, direct ones first — the first wins when
    /// an `export *` re-exports a name the file also has (`getExportsOfModule`
    /// answers one symbol per name) — then each star export's, which has no
    /// `default`.
    fn export_names_at(&self, file: &str) -> FxIndexSet<String> {
        let mut names = FxIndexSet::default();
        for (at, (_, facts)) in self.export_files(self.modules.id(file), |_| false).enumerate() {
            let own = facts.exports.keys().filter(|name| !name.starts_with("*:"));
            names.extend(own.filter(|name| at == 0 || *name != "default").cloned());
        }
        names
    }

    /// The files that `file` has its exports from, each once: itself, then those of its
    /// `export *`, each before the ones that it has an `export *` of. `is_read_next` as in
    /// [`Self::facts`].
    fn export_files<'f>(
        &'f self,
        file: FileId,
        is_read_next: impl Fn(&FileFacts) -> bool + 'f,
    ) -> impl Iterator<Item = (FileId, Arc<FileFacts>)> + 'f {
        let mut next = Some(file);
        let mut seen = FileSet::default();
        // The files whose `export *`s are being read, and how many of them are.
        let mut open: Vec<(FileId, Arc<FileFacts>, usize)> = Vec::new();
        std::iter::from_fn(move || {
            loop {
                if let Some(id) = next.take()
                    && seen.insert(id)
                    && let Some(facts) = self.value_facts_of(id, &is_read_next)
                {
                    open.push((id, Arc::clone(&facts), 0));
                    return Some((id, facts));
                }
                let (id, facts, read) = open.last_mut()?;
                if *read < facts.bindings.stars.len() {
                    next = self.star_of(*id, facts, *read);
                    *read += 1;
                } else {
                    open.pop();
                }
            }
        })
    }

    /// The file that the `index`th `export *` of `file`, which has these `facts`, names.
    fn star_of(&self, file: FileId, facts: &FileFacts, index: usize) -> Option<FileId> {
        self.modules.star_of(file, facts, index, |file, module| self.value_module(file, module))
    }

    /// What `from_file` imports from `import_source`, for which no file was found: nothing that has
    /// a value, or `None` when TypeScript can find one.
    fn no_module(&self, from_file: &Path, import_source: &str) -> Option<StaticValue> {
        self.modules.finds_all(from_file.parent()?, import_source).then_some(StaticValue::Dynamic)
    }

    /// The value `name` binds to in `file`, direct or through re-exports.
    fn export_value_at(&self, file: &str, name: &str) -> Option<StaticValue> {
        let (mut file, mut name) = (file.to_string(), name.to_string());
        let mut seen = FxHashSet::default();
        while let id = self.modules.id(&file)
            && seen.insert((id, name.clone()))
        {
            let facts = self.value_facts_of(id, |facts| is_evaluated(facts, &name))?;
            if facts.is_assigned() || file.ends_with(".json") {
                // The import of a default is `export = X` itself with `esModuleInterop`.
                return self.assigned_in(&file).filter(|_| name == "default");
            }
            let (exporting, export) = self.value_export(id, facts, &name)?;
            let exporting = if exporting == id { file } else { self.modules.path(exporting) };
            let (source, original) = match export.re_export_source {
                // `export * as ns`: an object of the module's exports.
                Some((source, original)) => (source, (original != "*").then_some(original)),
                None => {
                    // A local export: evaluate its binding lazily. `local` is
                    // `"default"` for `export default <expr>`.
                    let local = export.value_local?;
                    match export.known {
                        Known::Reference => return Some(reference(exporting, vec![local])),
                        Known::Dynamic => return Some(StaticValue::Dynamic),
                        Known::Nothing => {}
                    }
                    // `import { X } from './chunk'; export { X }`, as bundled
                    // typings have it: no need to parse the file for that.
                    let imported = if is_declaration_file(Path::new(&exporting)) {
                        self.value_facts(&exporting)?.bindings.imported(&local)
                    } else {
                        None
                    };
                    match imported {
                        Some(imported) => imported,
                        None => return self.eval_export(&exporting, &local),
                    }
                }
            };
            let Some(next) = self.value_module(&exporting, &source) else {
                return self.no_module(Path::new(&exporting), &source);
            };
            match original {
                Some(original) => (file, name) = (next, original),
                None => {
                    return Some(
                        self.assigned_in(&next).unwrap_or_else(|| reference(next, Vec::new())),
                    );
                }
            }
        }
        // `export {a} from './b'` in `a.ts`, and `export {a} from './a'` in `b.ts`: TypeScript finds
        // nothing for the name.
        Some(StaticValue::Dynamic)
    }

    /// How `file`, which has these `facts`, exports `name`: itself, or one of its `export *`s,
    /// with the file it leads to.
    fn value_export(
        &self,
        file: FileId,
        facts: Arc<FileFacts>,
        name: &str,
    ) -> Option<(FileId, ExportInfo)> {
        if let Some(export) = facts.exports.get(name) {
            return Some((file, export.clone()));
        }
        if name == "default" || facts.bindings.stars.is_empty() {
            return None;
        }
        let found = self.modules.starred_export(file, name, || {
            let search = || self.search_starred_export(file, facts, name);
            let (export, read, _) = self.recorded(search);
            StarredExport { export, read }
        });
        self.value_dependencies.borrow_mut().extend(&found.read);
        found.export.clone()
    }

    /// The export `name` that `file`, which has these `facts`, has of one of its `export *`s.
    ///
    /// ```ts
    /// export * from './button.directive';
    /// export * from './button.options'; // TUI_BUTTON_OPTIONS
    /// ```
    ///
    /// TypeScript takes the first in the order of the file, and rejects a file with two of them
    /// that export different things by the name (TS2308). So a declaration of the name is the one
    /// wherever it is found, and those that `name` suggests come first: the others mostly need not
    /// be read. What is found can also be another name of that declaration that doesn't have its
    /// value (`export type { TUI_BUTTON_OPTIONS } from './button.options'`), or leads back here.
    /// Then the order of the file counts. The same in a declaration file, whose errors nobody sees
    /// (`skipLibCheck`).
    fn search_starred_export(
        &self,
        file: FileId,
        facts: Arc<FileFacts>,
        name: &str,
    ) -> Option<(FileId, ExportInfo)> {
        let export = |file, facts: &FileFacts| Some((file, facts.exports.get(name)?.clone()));
        let is_read_next = |facts: &FileFacts| is_evaluated(facts, name);
        let in_order = |file| {
            let mut files = self.export_files(file, is_read_next);
            files.find_map(|(file, facts)| export(file, &facts))
        };
        let start = file;
        if self.modules.is_declaration(start) {
            return in_order(start);
        }
        let guess = NameGuess::new(name);
        let mut seen = FileSet::default();
        seen.insert(start);
        // The files that don't have the export themselves, and which of their `export *`s are left
        // to be looked at: the best guess first, and the others in the order they are read in.
        let mut open = vec![(file, facts)];
        let mut likely = BinaryHeap::new();
        let mut unlikely = VecDeque::new();
        let mut added = 0;
        loop {
            if let Some((_, facts)) = open.get(added) {
                for (star, module) in facts.bindings.stars.iter().enumerate() {
                    match guess.likeness(module) {
                        0 => unlikely.push_back((added, star)),
                        likeness => likely.push((likeness, Reverse((added, star)))),
                    }
                }
                added += 1;
            }
            let (from, star) = match likely.pop() {
                Some((_, Reverse(star))) => star,
                None => unlikely.pop_front()?,
            };
            let (from, facts) = &open[from];
            let Some(file) = self.star_of(*from, facts, star).filter(|file| seen.insert(*file))
            else {
                continue;
            };
            let found = if self.modules.is_declaration(file) {
                in_order(file)
            } else if let Some(facts) = self.value_facts_of(file, is_read_next) {
                let found = export(file, &facts);
                if found.is_none() {
                    open.push((file, facts));
                }
                found
            } else {
                None
            };
            if let Some((file, export)) = found {
                let is_declared = self.leads_to_declaration(file, &export);
                return if is_declared { Some((file, export)) } else { in_order(start) };
            }
        }
    }

    /// Whether `export`, which `file` has, is a declaration with a value, or another name of one:
    /// `export { X } from './x'` and `import { X } from './x'; export { X }`. `false` when that
    /// isn't told by the files that these name.
    fn leads_to_declaration(&self, file: FileId, export: &ExportInfo) -> bool {
        let (mut file, mut export) = (file, export.clone());
        for _ in 0..MAX_EXPORT_CHAIN {
            if export.is_type_only {
                return false;
            }
            let (source, name) = match (export.re_export_source, export.value_local) {
                // `export * as ns`
                (Some((_, name)), _) if name == "*" => return true,
                (Some(source), _) => source,
                (None, Some(local)) => {
                    let Some(facts) = self.value_facts_of(file, |_| false) else { return false };
                    let bindings = &facts.bindings;
                    let default = bindings.default_name().filter(|_| local == "default");
                    let local = default.unwrap_or(&local);
                    match bindings.imported(local) {
                        Some((source, Some(name))) => (source, name),
                        Some((_, None)) => return true,
                        None => return !bindings.is_alias(local),
                    }
                }
                (None, None) => return false,
            };
            let Some(next) = self.value_module(&self.modules.path(file), &source) else {
                return false;
            };
            file = self.modules.id(&next);
            let facts = self.value_facts_of(file, |facts| is_evaluated(facts, &name));
            let Some(next) = facts.and_then(|facts| facts.exports.get(&name).cloned()) else {
                return false;
            };
            export = next;
        }
        false
    }

    /// The static value `local` is defined with in `file_path`, evaluating
    /// its initializer on demand (memoized per `(file, local)`). Circular
    /// `const` chains end at the [`Self::evaluating_values`] edge instead of
    /// making earlier exports opaque, which is why evaluation happens here
    /// and not eagerly in `analyze_file`.
    fn eval_export(&self, file_path: &str, local: &str) -> Option<StaticValue> {
        self.memoized(file_path, local.to_string(), || self.eval_export_uncached(file_path, local))
    }

    /// The value `name` of `file_path` has, from [`Self::value_memo`] or from
    /// `evaluate`.
    fn memoized(
        &self,
        file_path: &str,
        name: String,
        evaluate: impl FnOnce() -> Option<StaticValue>,
    ) -> Option<StaticValue> {
        let file = self.modules.id(file_path);
        let in_package = self.modules.is_in_package(file);
        if in_package && let Some(known) = self.modules.value_of(file, &name) {
            return known;
        }
        let key = (file, name);
        let known = self.value_memo.borrow().get(&key).cloned();
        let known = known.or_else(|| {
            let known = self.modules.read_value_of(file, &key.1)?;
            self.is_on_disk(file, &known.values, &known.read).then_some(known)
        });
        if let Some(known) = known {
            self.value_dependencies.borrow_mut().extend(&known.values);
            self.resolved_files.borrow_mut().extend(&known.read);
            return known.value.clone();
        }
        if !self.evaluating_values.borrow_mut().insert(key.clone()) {
            return Some(StaticValue::Circular);
        }
        let (value, values, read) = self.recorded(|| self.value_within_stack(evaluate));
        self.value_dependencies.borrow_mut().extend(&values);
        self.resolved_files.borrow_mut().extend(&read);
        let is_outermost = {
            let mut evaluating = self.evaluating_values.borrow_mut();
            evaluating.remove(&key);
            evaluating.is_empty()
        };
        let is_circular = matches!(value, Some(StaticValue::Circular));
        // What needs one of the others that are being evaluated may still have a value when nothing
        // needs it for theirs.
        if is_circular && !is_outermost {
            return value;
        }
        let is_whole = !crate::parser::is_depth_limit_reached();
        if in_package && is_whole && self.is_fixed(&values, &read) {
            self.modules.add_value(file, &key.1, value.as_ref());
            return value;
        }
        let found = Arc::new(ReadValue { value: value.clone(), values, read });
        if is_whole && !is_circular && self.is_on_disk(file, &found.values, &found.read) {
            self.modules.add_read_value(file, &key.1, &found);
        }
        self.value_memo.borrow_mut().insert(key, found);
        value
    }

    /// What `read` finds, `None` when it is called too deep in reads that lead
    /// from file to file: each takes a part of the stack (see
    /// [`DepthLimits::value_stack`](crate::parser::DepthLimits::value_stack)).
    fn within_stack<T>(&self, read: impl FnOnce() -> Option<T>) -> Option<T> {
        let marker = 0_u8;
        let here = std::ptr::from_ref(&marker).addr();
        let outermost = self.stack_start.get();
        let start = outermost.unwrap_or(here);
        if start.abs_diff(here) > crate::parser::depth_limits().value_stack {
            crate::parser::depth_limit_reached();
            return None;
        }
        self.stack_start.set(Some(start));
        let found = read();
        self.stack_start.set(outermost);
        found
    }

    /// [`Self::within_stack`] for a value: ngtsc's evaluator recurses there too, and overflows its
    /// stack on far fewer files.
    fn value_within_stack(
        &self,
        read: impl FnOnce() -> Option<StaticValue>,
    ) -> Option<StaticValue> {
        self.within_stack(|| Some(read())).unwrap_or(Some(StaticValue::Circular))
    }

    /// What `read` gives of a package, and whether that is the same for all
    /// files of a build: whether it took no file of the workspace, to which
    /// the `paths` of the tsconfig can lead from a package, too, and nothing
    /// was too deep to be read here.
    fn read_of_package<T>(&self, read: impl FnOnce() -> T) -> (T, bool) {
        let (found, values, files) = self.recorded(read);
        let is_fixed = self.is_fixed(&values, &files) && !crate::parser::is_depth_limit_reached();
        self.value_dependencies.borrow_mut().extend(&values);
        self.resolved_files.borrow_mut().extend(&files);
        (found, is_fixed)
    }

    /// Whether no edit changes what was read from these files: a package has them all.
    fn is_fixed(&self, values: &FileSet, read: &FileSet) -> bool {
        values.is_empty() && !self.modules.has_workspace_file(read)
    }

    /// See [`ImportValueResolver::own_file`].
    fn own_file(&self, from_file: &Path) -> String {
        self.modules.real_path(&path_text(from_file))
    }

    /// See [`ImportValueResolver::reads_own_file`].
    fn reads_own_file(&self, from_file: &Path) -> bool {
        let file = self.own_file(from_file);
        self.value_dependencies.borrow().contains(self.modules.id(&file))
            || self.called_files.borrow().contains(&file)
    }

    /// See [`ImportValueResolver::lacks`].
    fn lacks(&self, import_source: &str, name: &str, from_file: &Path) -> bool {
        self.value_module(&path_text(from_file), import_source)
            .is_some_and(|file| self.file_lacks(&file, name))
    }

    /// Whether `file` exports no value `name`, as it and the files that it has an `export *` of
    /// tell: `false` when one of them can't be read, or has an `export =`.
    fn file_lacks(&self, file: &str, name: &str) -> bool {
        if !self.has_every_export(file) {
            return false;
        }
        let id = self.modules.id(file);
        let facts = self.value_facts_of(id, |facts| is_evaluated(facts, name));
        facts.and_then(|facts| self.value_export(id, facts, name)).is_none_or(|(_, export)| {
            export.value_local.is_none() && export.re_export_source.is_none()
        })
    }

    /// Whether `file` and the files that it has an `export *` of can be read, and none has an
    /// `export =`. A file that isn't there has no exports (see [`Modules::finds_all`]).
    fn has_every_export(&self, file: &str) -> bool {
        self.value_facts(file).is_some()
            && self.export_files(self.modules.id(file), |_| false).all(|(file, facts)| {
                let file = self.modules.path(file);
                !file.ends_with(".json")
                    && facts.shape.is_some()
                    && !facts.is_assigned()
                    && facts.bindings.stars.iter().all(|source| {
                        self.value_module(&file, source).map_or_else(
                            || self.no_module(Path::new(&file), source).is_some(),
                            |file| self.value_facts(&file).is_some(),
                        )
                    })
            })
    }

    /// See [`ImportValueResolver::assigned`].
    fn assigned(&self, import_source: &str, from_file: &Path) -> Option<StaticValue> {
        match self.value_module(&path_text(from_file), import_source) {
            Some(file) => self.assigned_in(&file),
            None => self.no_module(from_file, import_source),
        }
    }

    /// [`Self::assigned`] for the module `file`.
    fn assigned_in(&self, file: &str) -> Option<StaticValue> {
        if file.ends_with(".json") {
            return Some(StaticValue::Dynamic);
        }
        let facts = self.value_facts(file)?;
        if facts.is_assigned() {
            return self.memoized(file, "export =".to_string(), || {
                self.parsed_file(file)?.with(|_, program, consts| {
                    let assigned = program.body.iter().find_map(|stmt| match stmt {
                        Statement::TSExportAssignment(assigned) => Some(&assigned.expression),
                        _ => None,
                    })?;
                    let evaluator = Evaluator::with_forward_refs(consts).reads_modules();
                    evaluator.to_static(&evaluator.evaluate(assigned), file)
                })
            });
        }
        // Declaration files have `declare module`.
        let has_exports = !facts.exports.is_empty() || !facts.bindings.stars.is_empty();
        (!has_exports && !is_declaration_file(Path::new(file)) && !self.is_module(file)?)
            .then_some(StaticValue::Dynamic)
    }

    /// See [`ImportValueResolver::is_module`].
    fn has_exports(&self, import_source: &str, from_file: &Path) -> bool {
        self.value_module(&path_text(from_file), import_source).is_some_and(|file| {
            !file.ends_with(".json")
                && self.value_facts(&file).is_some_and(|facts| !facts.is_assigned())
                && self.is_module(&file) == Some(true)
        })
    }

    /// Whether `file` is an ES module.
    fn is_module(&self, file: &str) -> Option<bool> {
        self.parsed_file(file)?.with(|_, program, _| {
            Some(program.body.iter().any(|stmt| {
                stmt.is_module_declaration() && !matches!(stmt, Statement::TSExportAssignment(_))
            }))
        })
    }

    /// See [`ImportValueResolver::member`].
    fn foreign_member(&self, target: &ForeignRef, key: &str) -> Option<StaticValue> {
        if target.path.is_empty() {
            return self
                .export_value_at(&target.file, key)
                .or_else(|| self.file_lacks(&target.file, key).then_some(StaticValue::Undefined));
        }
        self.memoized(&target.file, format!("{}.{key}", target.path.join(".")), || {
            self.parsed_file(&target.file)?.with(|allocator, program, consts| {
                let evaluator = Evaluator::with_forward_refs(consts).reads_modules();
                let object = declaration_value(&evaluator, allocator, program, &target.path)?;
                evaluator.to_static(&evaluator.follow(object, [key]), &target.file)
            })
        })
    }

    /// See [`ImportValueResolver::call`].
    fn foreign_call(
        &self,
        target: &ForeignRef,
        args: &[StaticValue],
        budget: &Budget,
    ) -> Option<StaticValue> {
        let calls = self.calls.get();
        if calls > MAX_DEPTH {
            return Some(StaticValue::Circular);
        }
        if calls > 0 && !self.called_files.borrow().contains(&target.file) {
            self.called_files.borrow_mut().insert(target.file.clone());
        }
        self.calls.set(calls + 1);
        let value = self.value_within_stack(|| {
            self.parsed_file(&target.file)?.with(|allocator, program, consts| {
                let evaluator = Evaluator::with_forward_refs(consts).reads_modules();
                let callee = declaration_value(&evaluator, allocator, program, &target.path)?;
                evaluator.to_static(&evaluator.call_with(&callee, args, budget), &target.file)
            })
        });
        self.calls.set(calls);
        value
    }

    /// See [`ImportValueResolver::transform_function`].
    fn transform_function(&self, target: &ForeignRef) -> Option<TransformFunction> {
        if target.file.is_empty() {
            return Some(TransformFunction::Valid);
        }
        let read = || {
            self.parsed_file(&target.file)?.with(|allocator, program, consts| {
                let evaluator = Evaluator::new(consts);
                let value = declaration_value(&evaluator, allocator, program, &target.path)?;
                TransformFunction::of(&value, consts)
            })
        };
        if in_node_modules(&target.file) {
            let read = || self.read_of_package(read);
            return self.modules.function_of(self.modules.id(&target.file), &target.path, read);
        }
        read()
    }

    /// See [`ImportValueResolver::declaration_kind`].
    fn declaration_kind(&self, target: &ForeignRef) -> Option<DeclarationKind> {
        self.parsed_file(&target.file)?.with(|allocator, program, consts| {
            let evaluator = Evaluator::with_forward_refs(consts);
            let value = declaration_value(&evaluator, allocator, program, &target.path)?;
            evaluator.declaration_kind(&value)
        })
    }

    /// See [`ImportValueResolver::module`].
    fn foreign_module(&self, module: &str, from_file: &Path) -> Option<ForeignRef> {
        let file = self.value_module(&path_text(from_file), module)?;
        self.value_facts(&file)?;
        let owner = (!ng_module_scope::is_relative(module)).then(|| module.to_string());
        Some(ForeignRef { file, path: Vec::new(), owner, is_named: false, argument: None })
    }

    /// [`Self::eval_export`] without the memo: evaluate the named binding in
    /// the parsed file.
    fn eval_export_uncached(&self, file_path: &str, local: &str) -> Option<StaticValue> {
        let file = self.parsed_file(file_path)?;
        file.with(|allocator, program, consts| {
            let evaluator = Evaluator::with_forward_refs(consts).reads_modules();
            if local == "default" {
                return self
                    .find_default_expr(&program.body)
                    .and_then(|expr| evaluator.to_static(&evaluator.evaluate(expr), file_path));
            }
            evaluator.to_static(&evaluator.evaluate_name(allocator.alloc_str(local)), file_path)
        })
    }

    /// See [`ImportValueResolver::host_directive`].
    fn host_directive(
        &self,
        target: &ForeignRef,
        implicit_standalone: bool,
        depth: u32,
    ) -> Option<super::HostDirective> {
        // ngtsc reads a compiled one from its typings, which oxc does not.
        if is_declaration_file(Path::new(&target.file)) || in_node_modules(&target.file) {
            return None;
        }
        let [name] = target.path.as_slice() else { return None };
        self.value_depends_on(self.modules.id(&target.file));
        self.parsed_file(&target.file)?.with(|allocator, program, consts| {
            let class = class_or_default(program, name)?;
            let source = program.source_text;
            let file = FileInfo { allocator, source, consts, implicit_standalone };
            super::host_directive(class, file, depth)
        })
    }

    /// See [`ImportValueResolver::is_circular_host`].
    fn is_circular_host(&self, target: &ForeignRef, walk: &mut super::HostDirectiveWalk) -> bool {
        let ForeignRef { file, path, .. } = target;
        let [name] = path.as_slice() else { return false };
        if is_declaration_file(Path::new(file)) || in_node_modules(file) {
            return false;
        }
        let leads_on = |facts: &FileFacts| facts.leads_to_directives;
        // The facts are those of the file on disk.
        if !self.value_facts_for(file, leads_on).is_some_and(|facts| leads_on(&facts))
            && self.compiled_source(file).is_none()
        {
            return false;
        }
        self.parsed_file(file).is_some_and(|parsed| {
            parsed.with(|_, program, consts| {
                class_or_default(program, name).is_some_and(|class| walk.is_circular(class, consts))
            })
        })
    }

    /// See [`ImportValueResolver::uninjectable_class`].
    fn uninjectable_class(&self, target: &ForeignRef) -> Option<String> {
        let ForeignRef { file, path, .. } = target;
        let [name] = path.as_slice() else { return None };
        if is_declaration_file(Path::new(file)) || in_node_modules(file) {
            return None;
        }
        let may_be = |facts: &FileFacts| facts.undecorated.iter().any(|class| **class == **name);
        // The facts are those of the file on disk.
        if !self.value_facts_for(file, may_be).is_some_and(|facts| may_be(&facts))
            && self.compiled_source(file).is_none()
        {
            return None;
        }
        self.parsed_file(file)?.with(|_, program, consts| {
            let class = class_or_default(program, name)?;
            super::scope_errors::uninjectable_name(class, consts).map(ToString::to_string)
        })
    }

    /// `file_path` parsed, from [`Self::parsed`], or read and parsed now.
    /// `None` when the file can't be read, or nests too deep to parse.
    fn parsed_file(&self, file_path: &str) -> Option<Rc<ParsedFile>> {
        if let Some(file) = self.parsed.borrow().get(file_path) {
            return Some(Rc::clone(file));
        }
        let source = match self.compiled_source(file_path) {
            Some(source) => source,
            None => read_text(file_path).ok()?,
        };
        if !crate::parser::source_fits(&source) {
            return None;
        }
        let file = Rc::new(self.parse_file(file_path, &source));
        self.parsed.borrow_mut().insert(file_path.to_string(), Rc::clone(&file));
        Some(file)
    }

    /// Parse `source`, the text of `file_path`, with consts whose imports
    /// resolve from `file_path`.
    fn parse_file(&self, file_path: &str, source: &str) -> ParsedFile {
        let allocator = Box::new(Allocator::default());
        // SAFETY: the boxed allocator outlives the program and consts that
        // borrow it (see `ParsedFile`), and `ParsedFile::with` only lends
        // them for the borrow of the `ParsedFile`.
        let arena: &'static Allocator = unsafe { &*std::ptr::from_ref::<Allocator>(&*allocator) };
        let source = arena.alloc_str(source);
        let source_type = SourceType::from_path(file_path).unwrap_or_default();
        let parsed = Parser::new(arena, source, source_type).parse();
        let program = arena.alloc(parsed.program);
        let resolver = ParsedFileResolver {
            inner: Weak::clone(&self.this),
            from_file: Path::new(file_path).to_path_buf(),
        };
        let consts = crate::directive::collect_string_consts(arena, program)
            .with_angular_version(self.modules.angular_version())
            .with_resolver(Rc::new(resolver));
        let is_broken = parsed.fatal_error;
        ParsedFile { consts, program, allocator, is_broken, scoping: OnceCell::new() }
    }

    /// The facts of `file`. When this reads it, the parse stays in
    /// [`Self::parsed`] if `is_read_next` says so of the facts.
    fn facts(
        &self,
        file: FileId,
        is_read_next: impl FnOnce(&FileFacts) -> bool,
    ) -> Option<Arc<FileFacts>> {
        self.modules.facts_or(file, |path, source| {
            let parsed = self.parse_file(path, source);
            let facts = parsed.with(|_, program, _| FileFacts::of(program, parsed.is_broken));
            if is_read_next(&facts) {
                self.parsed.borrow_mut().insert(path.to_string(), Rc::new(parsed));
            }
            facts
        })
    }

    /// The initializer expression of `export default <expr>`, searching the
    /// same declaration bodies `analyze_statement` walks.
    fn find_default_expr<'a>(&self, body: &'a [Statement<'a>]) -> Option<&'a Expression<'a>> {
        for stmt in body {
            match stmt {
                Statement::ExportDefaultDeclaration(decl) => {
                    return decl.declaration.as_expression();
                }
                Statement::TSExternalModuleDeclaration(module_decl) => {
                    if let Some(block) = &module_decl.body
                        && let Some(expr) = self.find_default_expr(&block.body)
                    {
                        return Some(expr);
                    }
                }
                Statement::TSGlobalDeclaration(global_decl) => {
                    if let Some(expr) = self.find_default_expr(&global_decl.body.body) {
                        return Some(expr);
                    }
                }
                _ => {}
            }
        }
        None
    }

    /// Resolve `spec` from `parent`'s directory into an absolute path. `spec`
    /// may already be absolute — `find_in_star_exports` reports its hops that
    /// way because the specifier is written relative to the star-exporting
    /// file, not the file the consumer is looking at.
    fn resolve_module_spec(&self, parent: &Path, spec: &str) -> Option<String> {
        if Path::new(spec).is_absolute() {
            return Some(self.modules.replace(Path::new(spec)).to_string_lossy().into_owned());
        }
        self.modules.resolve(parent, spec).map(|r| r.path.to_string_lossy().to_string())
    }

    /// The files [`Self::resolve_export_value`] has read since the last call,
    /// each once, sorted.
    pub(crate) fn take_value_dependencies(&self) -> Vec<String> {
        self.called_files.take();
        let mut read = self.resolved_files.take();
        read.extend(&self.value_dependencies.take());
        self.modules.workspace_paths(&read)
    }

    /// Trace an export through re-export chains to find its original source file.
    ///
    /// Returns the absolute path to the file where the export is actually defined, or as far as
    /// the chain can be followed.
    fn trace_export_source(&self, file_path: &Path, export_name: &str) -> Option<PathBuf> {
        let (mut file, mut name) = (path_text(file_path).into_owned(), export_name.to_string());
        let mut followed = None;
        let mut seen = FxHashSet::default();
        while seen.insert((file.clone(), name.clone())) {
            let own = match self.cache.borrow().get(&file) {
                Some(facts) => facts.exports.get(&name).cloned(),
                None => break,
            };
            let Some(export) = own.or_else(|| self.find_in_star_exports(&file, &name)) else {
                break;
            };
            let Some((source, original)) = export.re_export_source else {
                return Some(PathBuf::from(file));
            };
            let parent = Path::new(&file).parent()?;
            let Some(next) = self.resolve_module_spec(parent, &source) else { break };
            self.analyze_file(&next);
            followed = Some(PathBuf::from(&next));
            (file, name) = (next, original);
        }
        followed
    }

    /// The export `export_name` that `file_path` has of an `export * from './other'`, as a
    /// re-export of the file that has it.
    fn find_in_star_exports(&self, file_path: &str, export_name: &str) -> Option<ExportInfo> {
        let mut visited = FxHashSet::default();
        visited.insert(file_path.to_string());
        let mut stars = self.star_sources(file_path);
        while let Some((from, source)) = stars.pop() {
            // `re_export_source` keeps the path before its replacement:
            // consumers pass it to `resolve_module_spec`, which replaces it,
            // and a replaced path must not be replaced again.
            let found =
                Path::new(&*from).parent().and_then(|dir| self.modules.resolve(dir, &source));
            let Some(found) = found else { continue };
            let resolved = found.path.to_string_lossy().to_string();
            if !visited.insert(resolved.clone()) {
                continue;
            }
            self.value_depends_on(self.modules.id(&resolved));
            self.analyze_file(&resolved);
            if let Some(info) =
                self.cache.borrow().get(&resolved).and_then(|facts| facts.exports.get(export_name))
            {
                let unreplaced = found.unreplaced.to_string_lossy().to_string();
                return Some(ExportInfo {
                    is_type_only: info.is_type_only,
                    re_export_source: Some((unreplaced, export_name.to_string())),
                    value_local: None,
                    known: Known::Nothing,
                });
            }
            stars.extend(self.star_sources(&resolved));
        }
        None
    }

    /// The modules that `file_path` has an `export *` of, as it writes them, with its path: the
    /// last one is to be looked at first.
    fn star_sources(&self, file_path: &str) -> Vec<(Rc<str>, String)> {
        let cache = self.cache.borrow();
        let Some(facts) = cache.get(file_path) else { return Vec::new() };
        let from = Rc::<str>::from(file_path);
        let mut sources: Vec<_> = facts
            .exports
            .iter()
            .filter_map(|(key, info)| {
                let (source, name) = info.re_export_source.as_ref()?;
                // "*:./module", or `export * as X`.
                (key.starts_with("*:") || name == "*").then(|| (Rc::clone(&from), source.clone()))
            })
            .collect();
        sources.reverse();
        sources
    }

    /// Convert an absolute path to a relative path from the given base directory.
    fn make_relative_path(&self, from_dir: &Path, to_file: &Path) -> Option<String> {
        // Canonicalize paths to resolve symlinks (important for macOS /var -> /private/var)
        let from_canonical = from_dir.canonicalize().ok()?;
        let to_canonical = to_file.canonicalize().ok()?;

        let relative = pathdiff::diff_paths(&to_canonical, &from_canonical)?;
        // The result is used as an ES module specifier — always `/`, even on
        // Windows where `diff_paths` yields `\`.
        let mut path_str = relative.to_string_lossy().replace('\\', "/");

        // Ensure the path starts with "./" for relative imports
        if !path_str.starts_with('.') {
            path_str = format!("./{path_str}");
        }

        // Remove .ts/.tsx extension for TypeScript imports
        if let Some(stripped) = path_str.strip_suffix(".ts") {
            path_str = stripped.to_string();
        } else if let Some(stripped) = path_str.strip_suffix(".tsx") {
            path_str = stripped.to_string();
        }

        Some(path_str)
    }

    /// Check if an export is type-only, following re-export chains.
    fn check_export_is_type_only(&self, file_path: &str, export_name: &str) -> bool {
        // Get export info from cache (clone to avoid borrow issues)
        let export_info = {
            let cache = self.cache.borrow();
            let Some(facts) = cache.get(file_path) else {
                return false;
            };
            facts.exports.get(export_name).cloned()
        };

        // If not found directly, check star exports (export * from './other')
        let export_info = export_info.or_else(|| self.find_in_star_exports(file_path, export_name));

        let Some(export_info) = export_info else {
            return false;
        };

        // If it's a direct export, return its type-only status
        let Some((source_module, original_name)) = export_info.re_export_source else {
            return export_info.is_type_only;
        };

        // It's a re-export - follow the chain
        // Resolve the re-export source relative to the current file
        let current_file = Path::new(file_path);
        let Some(resolved) = current_file
            .parent()
            .and_then(|parent| self.resolve_module_spec(parent, &source_module))
        else {
            return export_info.is_type_only; // Cannot resolve - use direct info
        };

        self.analyze_file(&resolved);

        // Check the re-export source recursively
        let source_is_type_only = {
            let cache = self.cache.borrow();
            let Some(source) = cache.get(&resolved) else {
                return export_info.is_type_only;
            };
            source.exports.get(&original_name).map(|info| info.is_type_only)
        };

        source_is_type_only.unwrap_or(export_info.is_type_only)
    }

    /// Read the exports of `file_path` into [`Self::cache`], unless they are
    /// there.
    fn analyze_file(&self, file_path: &str) {
        if self.cache.borrow().contains_key(file_path) {
            return;
        }
        if let Some(facts) = self.modules.facts(self.modules.id(file_path)) {
            self.cache.borrow_mut().insert(file_path.to_string(), facts);
        }
    }

    /// Sets [`ExportInfo::known`] of `exports`, those of `program`: for its classes, functions and
    /// instances of classes at the top level, unless a variable or enum of the same name (a
    /// duplicate declaration TypeScript rejects) shadows them for the evaluator.
    fn mark_known(program: &Program, exports: &mut FxIndexMap<String, ExportInfo>) {
        let mut references = FxHashSet::default();
        let mut instances = FxHashSet::default();
        let mut shadowed = Vec::new();
        for stmt in &program.body {
            let declaration = match stmt {
                Statement::ExportDeclaration(decl) => Some(&decl.declaration),
                Statement::ExportDefaultDeclaration(decl) => {
                    references.extend(match &decl.declaration {
                        ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                            class.id.as_ref().map(|id| id.name.as_str())
                        }
                        ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                            function.id.as_ref().map(|id| id.name.as_str())
                        }
                        _ => None,
                    });
                    None
                }
                _ => stmt.as_declaration(),
            };
            match declaration {
                Some(Declaration::ClassDeclaration(class)) => {
                    references.extend(class.id.as_ref().map(|id| id.name.as_str()));
                }
                Some(Declaration::FunctionDeclaration(function)) => {
                    references.extend(function.id.as_ref().map(|id| id.name.as_str()));
                }
                Some(Declaration::VariableDeclaration(vars)) => {
                    for var in &vars.declarations {
                        match (&var.id, &var.init) {
                            (
                                BindingPattern::BindingIdentifier(id),
                                Some(Expression::NewExpression(_)),
                            ) => {
                                instances.insert(id.name.as_str());
                            }
                            (id, _) => {
                                let names = id.get_binding_identifiers();
                                shadowed.extend(names.iter().map(|id| id.name.as_str()));
                            }
                        }
                    }
                }
                Some(Declaration::TSEnumDeclaration(e)) => shadowed.push(e.id.name.as_str()),
                _ => {}
            }
        }
        for name in shadowed {
            references.remove(name);
            instances.remove(name);
        }
        for export in exports.values_mut() {
            if let Some(local) = export.value_local.as_deref().filter(|local| *local != "default") {
                export.known = if instances.contains(local) {
                    Known::Dynamic
                } else if references.contains(local) {
                    Known::Reference
                } else {
                    Known::Nothing
                };
            }
        }
    }

    /// Analyze a statement for export information. `top_level` is whether
    /// `stmt` is in the program body rather than a namespace or module block.
    fn analyze_statement(
        stmt: &Statement,
        exports: &mut FxIndexMap<String, ExportInfo>,
        top_level: bool,
    ) {
        match stmt {
            // export class/function/const/interface/type Foo { ... }
            Statement::ExportDeclaration(decl) => {
                Self::analyze_declaration(&decl.declaration, exports, top_level);
            }
            // Local named export: export { X, Y } / export type { X }
            Statement::ExportNamedDeclaration(decl) => {
                if decl.export_kind.is_type() {
                    for spec in &decl.specifiers {
                        let name = spec.exported.name().into_string();
                        exports.insert(
                            name,
                            ExportInfo {
                                is_type_only: true,
                                re_export_source: None,
                                value_local: None,
                                known: Known::Nothing,
                            },
                        );
                    }
                    return;
                }

                // Export specifiers without source: export { X, Y }. The
                // export binds the LOCAL name — `export { Y as X }` reads `Y`
                // (`export { A }` of an imported `A` resolves through the
                // evaluator's resolver at `eval_export` time).
                for spec in &decl.specifiers {
                    let name = spec.exported.name().into_string();
                    let is_type_only = spec.export_kind.is_type();
                    let value_local = (!is_type_only).then(|| spec.local.name().into_string());
                    exports.insert(
                        name,
                        ExportInfo {
                            is_type_only,
                            re_export_source: None,
                            value_local,
                            known: Known::Nothing,
                        },
                    );
                }
            }
            // Re-export: export { X } from './other' / export type { X } from './other'
            Statement::ExportFromDeclaration(decl) => {
                // Whole-statement `export type { ... } from` — type-only, no re-export chase
                // (matches pre-split behavior where export_kind.is_type() short-circuited
                // before looking at source).
                if decl.export_kind.is_type() {
                    for spec in &decl.specifiers {
                        let name = spec.exported.name().into_string();
                        exports.insert(
                            name,
                            ExportInfo {
                                is_type_only: true,
                                re_export_source: None,
                                value_local: None,
                                known: Known::Nothing,
                            },
                        );
                    }
                    return;
                }

                // A source with a lone surrogate (`'\uD800'`) can't be
                // resolved: keep the specifier's own info, unchased.
                let source = decl.source.value.as_str();
                for spec in &decl.specifiers {
                    let exported_name = spec.exported.name().into_string();
                    let local_name = spec.local.name().into_string();
                    exports.insert(
                        exported_name,
                        ExportInfo {
                            is_type_only: spec.export_kind.is_type(),
                            re_export_source: source.map(|source| (source.to_string(), local_name)),
                            value_local: None,
                            known: Known::Nothing,
                        },
                    );
                }
            }
            Statement::ExportDefaultDeclaration(decl) => {
                let is_type_only = matches!(
                    &decl.declaration,
                    ExportDefaultDeclarationKind::TSInterfaceDeclaration(_)
                );
                let (declares, id) = match &decl.declaration {
                    ExportDefaultDeclarationKind::ClassDeclaration(class) => (true, &class.id),
                    ExportDefaultDeclarationKind::FunctionDeclaration(f) => (true, &f.id),
                    _ => (false, &None),
                };
                // `export default <expr>` is evaluated lazily; the `"default"`
                // local tells `eval_export` to look for the declaration.
                let local = id.as_ref().map_or("default", |id| id.name.as_str());
                let info = ExportInfo {
                    is_type_only,
                    re_export_source: None,
                    value_local: (!is_type_only).then(|| local.to_string()),
                    known: if top_level && declares { Known::Reference } else { Known::Nothing },
                };
                // Like a type, a default interface doesn't replace a class.
                if is_type_only {
                    exports.entry("default".to_string()).or_insert(info);
                } else {
                    exports.insert("default".to_string(), info);
                }
            }
            Statement::ExportAllDeclaration(decl) => {
                // A source with a lone surrogate (`'\uD800'`) can't be resolved.
                let Some(source_module) = decl.source.value.as_str() else { return };
                let source_module = source_module.to_string();
                if let Some(exported) = &decl.exported {
                    // export * as X from './other'
                    exports.insert(
                        exported.name().into_string(),
                        ExportInfo {
                            is_type_only: false, // Namespace re-export - assume value
                            re_export_source: Some((source_module, "*".to_string())),
                            value_local: None,
                            known: Known::Nothing,
                        },
                    );
                } else {
                    // export * from './other' (plain star export)
                    // Use a special key format to track these: "*:./module"
                    let star_key = format!("*:{source_module}");
                    exports.insert(
                        star_key,
                        ExportInfo {
                            is_type_only: false,
                            re_export_source: Some((source_module, "*".to_string())),
                            value_local: None,
                            known: Known::Nothing,
                        },
                    );
                }
            }
            // Ambient external module: declare module "foo" { export ... }
            Statement::TSExternalModuleDeclaration(module_decl) => {
                if let Some(block) = &module_decl.body {
                    for inner_stmt in &block.body {
                        Self::analyze_statement(inner_stmt, exports, false);
                    }
                }
            }
            // namespace Foo { ... } / module Foo { ... } (and nested Foo.Bar)
            Statement::TSNamespaceDeclaration(ns_decl) => {
                Self::analyze_namespace_body(&ns_decl.body, exports);
            }
            // declare global { ... }
            Statement::TSGlobalDeclaration(global_decl) => {
                for inner_stmt in &global_decl.body.body {
                    Self::analyze_statement(inner_stmt, exports, false);
                }
            }
            _ => {}
        }
    }

    /// Walk a namespace body, recursing through nested `namespace A.B` forms.
    fn analyze_namespace_body(
        body: &TSNamespaceDeclarationBody,
        exports: &mut FxIndexMap<String, ExportInfo>,
    ) {
        match body {
            TSNamespaceDeclarationBody::TSModuleBlock(block) => {
                for inner_stmt in &block.body {
                    Self::analyze_statement(inner_stmt, exports, false);
                }
            }
            TSNamespaceDeclarationBody::TSNamespaceDeclaration(nested) => {
                Self::analyze_namespace_body(&nested.body, exports);
            }
        }
    }

    /// Analyze a declaration and add export information. `top_level` is
    /// whether it's declared in the program body (see
    /// [`ExportInfo::known`]).
    fn analyze_declaration(
        decl: &Declaration,
        exports: &mut FxIndexMap<String, ExportInfo>,
        top_level: bool,
    ) {
        // A runtime export binds the declared name; its value is evaluated
        // lazily by `eval_export`. Type declarations have no value local.
        let value_info = |name: &str, is_type_only: bool| ExportInfo {
            is_type_only,
            re_export_source: None,
            value_local: (!is_type_only).then(|| name.to_string()),
            known: Known::Nothing,
        };
        // A class or function evaluates to a reference to itself.
        let reference_info = |name: &str| ExportInfo {
            known: if top_level { Known::Reference } else { Known::Nothing },
            ..value_info(name, false)
        };
        // A value of the same name is the export's value, whichever comes
        // first (`export const X` and `export type X`).
        let declare_type = |exports: &mut FxIndexMap<String, ExportInfo>, name: &str| {
            exports.entry(name.to_string()).or_insert_with(|| value_info(name, true));
        };
        match decl {
            Declaration::TSInterfaceDeclaration(d) => declare_type(exports, &d.id.name),
            Declaration::TSTypeAliasDeclaration(d) => declare_type(exports, &d.id.name),
            Declaration::ClassDeclaration(d) => {
                if let Some(id) = &d.id {
                    exports.insert(id.name.into_string(), reference_info(&id.name));
                }
            }
            Declaration::FunctionDeclaration(d) => {
                if let Some(id) = &d.id {
                    exports.insert(id.name.into_string(), reference_info(&id.name));
                }
            }
            Declaration::VariableDeclaration(d) => {
                // Extract names from variable declarations
                for declarator in &d.declarations {
                    for id in declarator.id.get_binding_identifiers() {
                        exports.insert(id.name.into_string(), value_info(&id.name, false));
                    }
                }
            }
            Declaration::TSEnumDeclaration(d) => {
                // Enums have runtime value (unless const enum with isolatedModules)
                exports.insert(d.id.name.into_string(), value_info(&d.id.name, false));
            }
            Declaration::TSNamespaceDeclaration(d) => {
                // Namespaces can have runtime value; `id` is a BindingIdentifier
                exports.insert(d.id.name.into_string(), value_info(&d.id.name, false));
            }
            // It can stand for a type: an alias is never elided for this.
            Declaration::TSImportEqualsDeclaration(d) => {
                let is_type_only = d.import_kind.is_type();
                exports
                    .entry(d.id.name.into_string())
                    .or_insert_with(|| value_info(&d.id.name, is_type_only));
            }
            Declaration::TSExternalModuleDeclaration(_) | Declaration::TSGlobalDeclaration(_) => {
                // External modules (string id) and global — skip
            }
        }
    }

    /// Get the number of cached files.
    pub fn cache_size(&self) -> usize {
        self.cache.borrow().len()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;
    use tempfile::TempDir;

    /// A Windows verbatim path loses its prefix, as [`real_path`] writes the
    /// tsconfig's path; any other path is kept as it is.
    #[test]
    fn verbatim_prefix_is_removed() {
        for (path, expected) in [
            (r"\\?\C:\app\src\x.ts", r"C:\app\src\x.ts"),
            (r"\\?\C:/app/src/x.ts", "C:/app/src/x.ts"),
            (r"\\?\UNC\server\share\src\x.ts", r"\\server\share\src\x.ts"),
            (r"C:\app\src\x.ts", r"C:\app\src\x.ts"),
            ("C:/app/src/x.ts", "C:/app/src/x.ts"),
            (r"\\server\share\x.ts", r"\\server\share\x.ts"),
            ("/app/src/x.ts", "/app/src/x.ts"),
        ] {
            assert_eq!(without_verbatim_prefix(path), expected, "{path}");
        }
        assert!(matches!(without_verbatim_prefix(r"\\?\C:\x.ts"), Cow::Borrowed(_)));
    }

    /// A `paths` target reaches `resolve_dts` as its last name, from its own
    /// directory, never as an absolute path, which a Windows drive (`C:`),
    /// a UNC root or a `#` breaks.
    #[test]
    fn alias_target_as_last_name() {
        let root = std::env::temp_dir().join("repo");
        let lookup = |target: &Path| dts_lookup(target).unwrap();
        assert_eq!(
            lookup(&root.join("dist").join("my-lib")),
            (root.join("dist").join("_"), "./my-lib".to_string())
        );
        assert_eq!(
            lookup(&root.join("c#").join("my#lib")),
            (root.join("c#").join("_"), "./my\0#lib".to_string())
        );
    }

    #[cfg(windows)]
    #[test]
    fn alias_target_on_windows() {
        for (target, from) in [
            (r"C:\repo\dist\my-lib", r"C:\repo\dist\_"),
            (r"D:\shared\my-lib", r"D:\shared\_"),
            (r"\\server\share\repo\dist\my-lib", r"\\server\share\repo\dist\_"),
        ] {
            assert_eq!(
                dts_lookup(Path::new(target)),
                Some((PathBuf::from(from), "./my-lib".to_string()))
            );
        }
    }

    fn create_test_file(dir: &Path, name: &str, content: &str) -> std::path::PathBuf {
        let file_path = dir.join(name);
        // Create parent directories if they don't exist
        if let Some(parent) = file_path.parent() {
            fs::create_dir_all(parent).ok();
        }
        fs::write(&file_path, content).expect("Failed to write test file");
        file_path
    }

    #[test]
    fn test_interface_export_is_type_only() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "types.ts", "export interface User { name: string; }");
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        assert!(analyzer.is_type_only_import("./types", "User", &main_file));
    }

    #[test]
    fn test_type_alias_export_is_type_only() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "types.ts", "export type UserId = string;");
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        assert!(analyzer.is_type_only_import("./types", "UserId", &main_file));
    }

    #[test]
    fn test_class_export_is_not_type_only() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "service.ts", "export class AuthService {}");
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        assert!(!analyzer.is_type_only_import("./service", "AuthService", &main_file));
    }

    #[test]
    fn test_function_export_is_not_type_only() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "utils.ts", "export function helper() {}");
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        assert!(!analyzer.is_type_only_import("./utils", "helper", &main_file));
    }

    #[test]
    fn test_const_export_is_not_type_only() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "constants.ts", "export const TOKEN = 'token';");
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        assert!(!analyzer.is_type_only_import("./constants", "TOKEN", &main_file));
    }

    #[test]
    fn test_enum_export_is_not_type_only() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "enums.ts", "export enum Status { Active, Inactive }");
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        assert!(!analyzer.is_type_only_import("./enums", "Status", &main_file));
    }

    #[test]
    fn test_re_export_interface_is_type_only() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "types.ts", "export interface Foo {}");
        create_test_file(dir.path(), "index.ts", "export { Foo } from './types';");
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        assert!(analyzer.is_type_only_import("./index", "Foo", &main_file));
    }

    #[test]
    fn test_re_export_class_is_not_type_only() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "service.ts", "export class MyService {}");
        create_test_file(dir.path(), "index.ts", "export { MyService } from './service';");
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        assert!(!analyzer.is_type_only_import("./index", "MyService", &main_file));
    }

    #[test]
    fn test_export_type_specifier_is_type_only() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "types.ts", "export type { Foo } from './foo';");
        create_test_file(dir.path(), "foo.ts", "export class Foo {}"); // Even though Foo is a class
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        // export type { X } is always type-only, regardless of what X is
        assert!(analyzer.is_type_only_import("./types", "Foo", &main_file));
    }

    #[test]
    fn test_mixed_exports() {
        let dir = TempDir::new().unwrap();
        create_test_file(
            dir.path(),
            "mixed.ts",
            r#"
export interface User { name: string; }
export class UserService {}
export type UserId = string;
export const USER_TOKEN = 'token';
"#,
        );
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        assert!(analyzer.is_type_only_import("./mixed", "User", &main_file));
        assert!(!analyzer.is_type_only_import("./mixed", "UserService", &main_file));
        assert!(analyzer.is_type_only_import("./mixed", "UserId", &main_file));
        assert!(!analyzer.is_type_only_import("./mixed", "USER_TOKEN", &main_file));
    }

    #[test]
    fn test_package_imports_are_conservative() {
        let dir = TempDir::new().unwrap();
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        // Package imports should return false (conservative - assume value)
        assert!(!analyzer.is_type_only_import("@angular/core", "Component", &main_file));
        assert!(!analyzer.is_type_only_import("rxjs", "Observable", &main_file));
    }

    #[test]
    fn test_nonexistent_file_is_conservative() {
        let dir = TempDir::new().unwrap();
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        // Non-existent file should return false (conservative)
        assert!(!analyzer.is_type_only_import("./nonexistent", "Foo", &main_file));
    }

    #[test]
    fn test_caching_works() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "types.ts", "export interface User {}");
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);

        // First call - should analyze
        assert!(analyzer.is_type_only_import("./types", "User", &main_file));
        assert_eq!(analyzer.cache_size(), 1);

        // Second call - should use cache
        assert!(analyzer.is_type_only_import("./types", "User", &main_file));
        assert_eq!(analyzer.cache_size(), 1);
    }

    #[test]
    fn test_default_export_interface() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "types.ts", "export default interface User {}");
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        assert!(analyzer.is_type_only_import("./types", "default", &main_file));
    }

    #[test]
    fn test_default_export_class() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "service.ts", "export default class MyService {}");
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        assert!(!analyzer.is_type_only_import("./service", "default", &main_file));
    }

    // Tests for resolve_import_source_path

    #[test]
    fn test_resolve_direct_import() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "component.ts", "export class MyComponent {}");
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        let resolved =
            analyzer.resolve_import_source_path("./component", "MyComponent", &main_file);
        assert_eq!(resolved, Some("./component".to_string()));
    }

    #[test]
    fn test_resolve_barrel_export() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "component.ts", "export class MyComponent {}");
        create_test_file(dir.path(), "index.ts", "export { MyComponent } from './component';");
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        let resolved = analyzer.resolve_import_source_path("./index", "MyComponent", &main_file);
        assert_eq!(resolved, Some("./component".to_string()));
    }

    #[test]
    fn test_resolve_nested_barrel_exports() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "deep/component.ts", "export class DeepComponent {}");
        create_test_file(
            dir.path(),
            "deep/index.ts",
            "export { DeepComponent } from './component';",
        );
        create_test_file(dir.path(), "index.ts", "export { DeepComponent } from './deep';");
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        let resolved = analyzer.resolve_import_source_path("./index", "DeepComponent", &main_file);
        assert_eq!(resolved, Some("./deep/component".to_string()));
    }

    #[test]
    fn test_resolve_star_export() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "service.ts", "export class MyService {}");
        create_test_file(dir.path(), "index.ts", "export * from './service';");
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        let resolved = analyzer.resolve_import_source_path("./index", "MyService", &main_file);
        assert_eq!(resolved, Some("./service".to_string()));
    }

    #[test]
    fn test_resolve_star_export_chain() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "deep/util.ts", "export function helper() {}");
        create_test_file(dir.path(), "deep/index.ts", "export * from './util';");
        create_test_file(dir.path(), "index.ts", "export * from './deep';");
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        let resolved = analyzer.resolve_import_source_path("./index", "helper", &main_file);
        assert_eq!(resolved, Some("./deep/util".to_string()));
    }

    #[test]
    fn test_resolve_mixed_star_and_named_exports() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "types.ts", "export interface Config {}");
        create_test_file(dir.path(), "utils.ts", "export function doSomething() {}");
        create_test_file(
            dir.path(),
            "index.ts",
            r#"
export * from './types';
export { doSomething } from './utils';
"#,
        );
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);

        // Star export
        let resolved_config = analyzer.resolve_import_source_path("./index", "Config", &main_file);
        assert_eq!(resolved_config, Some("./types".to_string()));

        // Named re-export
        let resolved_fn = analyzer.resolve_import_source_path("./index", "doSomething", &main_file);
        assert_eq!(resolved_fn, Some("./utils".to_string()));
    }

    #[test]
    fn test_resolve_package_import_returns_none() {
        let dir = TempDir::new().unwrap();
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        assert!(
            analyzer.resolve_import_source_path("@angular/core", "Component", &main_file).is_none()
        );
        assert!(analyzer.resolve_import_source_path("rxjs", "Observable", &main_file).is_none());
    }

    #[test]
    fn test_resolve_nonexistent_file_returns_none() {
        let dir = TempDir::new().unwrap();
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        assert!(analyzer.resolve_import_source_path("./nonexistent", "Foo", &main_file).is_none());
    }

    #[test]
    fn test_resolve_nonexistent_export_returns_none() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "module.ts", "export class Exists {}");
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        assert!(
            analyzer.resolve_import_source_path("./module", "DoesNotExist", &main_file).is_none()
        );
    }

    #[test]
    fn test_resolve_from_subdirectory() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "shared/component.ts", "export class SharedComponent {}");
        create_test_file(
            dir.path(),
            "shared/index.ts",
            "export { SharedComponent } from './component';",
        );
        // Create a placeholder file in app/ so the directory exists
        create_test_file(dir.path(), "app/main.ts", "// placeholder");
        let main_file = dir.path().join("app/main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        let resolved =
            analyzer.resolve_import_source_path("../shared/index", "SharedComponent", &main_file);
        assert_eq!(resolved, Some("../shared/component".to_string()));
    }

    #[test]
    fn test_resolve_renamed_export() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "original.ts", "export class OriginalName {}");
        create_test_file(
            dir.path(),
            "index.ts",
            "export { OriginalName as RenamedExport } from './original';",
        );
        let main_file = dir.path().join("main.ts");

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);
        let resolved = analyzer.resolve_import_source_path("./index", "RenamedExport", &main_file);
        assert_eq!(resolved, Some("./original".to_string()));
    }

    /// Regression test for quick-access.component.ts:
    /// `import { WIDGET_CONTROL, WidgetControlService } from '../../widget-control'`
    /// where `widget-control/index.ts` has `export * from './widget-control.service'`
    /// and `widget-control.service.ts` has `export interface WidgetControlService { ... }`
    ///
    /// The interface should be detected as type-only through the barrel star export chain.
    #[test]
    fn test_interface_through_star_export_barrel_is_type_only() {
        let dir = TempDir::new().unwrap();
        // widget-control/widget-control.service.ts — interface (type-only)
        create_test_file(
            dir.path(),
            "widget-control/widget-control.service.ts",
            "export interface WidgetControlService { hideWidget(widgetId: string): void; }",
        );
        // widget-control/widget-control.token.ts — const (runtime value)
        create_test_file(
            dir.path(),
            "widget-control/widget-control.token.ts",
            "import { InjectionToken } from '@angular/core';\nexport const WIDGET_CONTROL = new InjectionToken('WidgetControlService');",
        );
        // widget-control/index.ts — barrel re-export via star
        create_test_file(
            dir.path(),
            "widget-control/index.ts",
            "export * from './widget-control.service';\nexport * from './widget-control.token';",
        );

        let main_file = dir.path().join("quick-access/quick-access/main.ts");
        // Create parent dir so the path is valid
        std::fs::create_dir_all(main_file.parent().unwrap()).unwrap();

        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);

        // WidgetControlService is an interface — should be type-only
        assert!(
            analyzer.is_type_only_import(
                "../../widget-control",
                "WidgetControlService",
                &main_file
            ),
            "WidgetControlService interface should be detected as type-only through star export barrel"
        );

        // WIDGET_CONTROL is a const — should NOT be type-only
        assert!(
            !analyzer.is_type_only_import("../../widget-control", "WIDGET_CONTROL", &main_file),
            "WIDGET_CONTROL const should NOT be type-only"
        );
    }

    // ---- resolve_export_value (imported decorator metadata values) ----

    fn resolve(
        analyzer: &CrossFileAnalyzer,
        from: &Path,
        module: &str,
        name: &str,
    ) -> Option<StaticValue> {
        analyzer.resolve_export_value(module, name, from)
    }

    #[test]
    fn test_value_simple_consts() {
        let dir = TempDir::new().unwrap();
        create_test_file(
            dir.path(),
            "other.ts",
            "export const NAME = 'a';\n\
             export const N = 42;\n\
             export const B = true;\n\
             export const INPUTS = ['a', 'b'];\n\
             export const OPTS = { alias: 'b', required: true };\n\
             export const E = 1 + 2;",
        );
        let main_file = dir.path().join("main.ts");
        let analyzer = CrossFileAnalyzer::new(dir.path(), None, true);

        assert!(matches!(
            resolve(&analyzer, &main_file, "./other", "NAME"),
            Some(StaticValue::String(s)) if s == "a"
        ));
        assert!(matches!(
            resolve(&analyzer, &main_file, "./other", "N"),
            Some(StaticValue::Number(n)) if n == 42.0
        ));
        assert!(matches!(
            resolve(&analyzer, &main_file, "./other", "B"),
            Some(StaticValue::Bool(true))
        ));
        assert!(matches!(
            resolve(&analyzer, &main_file, "./other", "INPUTS"),
            Some(StaticValue::Array(items)) if matches!(&items[..], [StaticValue::String(a), StaticValue::String(b)] if a == "a" && b == "b")
        ));
        assert!(matches!(
            resolve(&analyzer, &main_file, "./other", "OPTS"),
            Some(StaticValue::Object(props)) if props.iter().any(|(k, _)| k == "alias")
        ));
        // Computed same-file expressions evaluate too.
        assert!(matches!(
            resolve(&analyzer, &main_file, "./other", "E"),
            Some(StaticValue::Number(n)) if n == 3.0
        ));
    }

    #[test]
    fn test_value_const_chain_across_files() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "a.ts", "export const A = ['a'];");
        create_test_file(
            dir.path(),
            "b.ts",
            "import { A } from './a';\nexport const B = [...A, 'b'];",
        );
        let main_file = dir.path().join("main.ts");
        let analyzer = CrossFileAnalyzer::new(dir.path(), None, true);

        assert!(matches!(
            resolve(&analyzer, &main_file, "./b", "B"),
            Some(StaticValue::Array(items)) if items.len() == 2
        ));
    }

    #[test]
    fn test_value_re_export_chain() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "deep.ts", "export const X = 'deep';");
        create_test_file(dir.path(), "mid.ts", "export { X as Y } from './deep';");
        create_test_file(dir.path(), "index.ts", "export { Y } from './mid';");
        let main_file = dir.path().join("main.ts");
        let analyzer = CrossFileAnalyzer::new(dir.path(), None, true);

        assert!(matches!(
            resolve(&analyzer, &main_file, "./index", "Y"),
            Some(StaticValue::String(s)) if s == "deep"
        ));
    }

    #[test]
    fn test_value_star_export() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "impl.ts", "export const SEL = 'sel';");
        create_test_file(dir.path(), "index.ts", "export * from './impl';");
        let main_file = dir.path().join("main.ts");
        let analyzer = CrossFileAnalyzer::new(dir.path(), None, true);

        assert!(matches!(
            resolve(&analyzer, &main_file, "./index", "SEL"),
            Some(StaticValue::String(s)) if s == "sel"
        ));
    }

    #[test]
    fn test_value_export_default_expression() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "d.ts", "export default 'val';");
        create_test_file(dir.path(), "named.ts", "const X = 'x';\nexport default X;");
        let main_file = dir.path().join("main.ts");
        let analyzer = CrossFileAnalyzer::new(dir.path(), None, true);

        assert!(matches!(
            resolve(&analyzer, &main_file, "./d", "default"),
            Some(StaticValue::String(s)) if s == "val"
        ));
        assert!(matches!(
            resolve(&analyzer, &main_file, "./named", "default"),
            Some(StaticValue::String(s)) if s == "x"
        ));
    }

    #[test]
    fn test_value_local_export_of_imported_binding() {
        // `import { A } from './a'; export { A };` — a "local" export that is
        // really a re-export; ngtsc's checker follows it.
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "a.ts", "export const A = 'a';");
        create_test_file(dir.path(), "b.ts", "import { A } from './a';\nexport { A };");
        let main_file = dir.path().join("main.ts");
        let analyzer = CrossFileAnalyzer::new(dir.path(), None, true);

        assert!(matches!(
            resolve(&analyzer, &main_file, "./b", "A"),
            Some(StaticValue::String(s)) if s == "a"
        ));
    }

    #[test]
    fn test_value_enum_member() {
        let dir = TempDir::new().unwrap();
        create_test_file(
            dir.path(),
            "enums.ts",
            "export enum K { A = 'a', B = 'b' }\nexport const E = K;",
        );
        let main_file = dir.path().join("main.ts");
        let analyzer = CrossFileAnalyzer::new(dir.path(), None, true);

        // The enum evaluates to its member object; `E.A`-shaped access
        // resolves at the member step in the caller's evaluator.
        assert!(matches!(
            resolve(&analyzer, &main_file, "./enums", "E"),
            Some(StaticValue::Object(props)) if props.iter().any(|(k, _)| k == "A")
        ));
    }

    #[test]
    fn test_value_unresolvable_falls_back() {
        let dir = TempDir::new().unwrap();
        create_test_file(
            dir.path(),
            "other.ts",
            "export declare const DECLARED: string;\n\
             export const FN = () => 1;",
        );
        let main_file = dir.path().join("main.ts");
        let analyzer = CrossFileAnalyzer::new(dir.path(), None, true);

        // Missing file, missing export and missing packages all
        // stay opaque (None → the import-reference error).
        assert!(resolve(&analyzer, &main_file, "./missing", "X").is_none());
        assert!(resolve(&analyzer, &main_file, "./other", "NOPE").is_none());
        assert!(resolve(&analyzer, &main_file, "rxjs", "of").is_none());
        // A type that is no literal: ngtsc has a reference to the declaration.
        let declared = resolve(&analyzer, &main_file, "./other", "DECLARED");
        assert!(
            matches!(&declared, Some(StaticValue::Reference(target))
            if target.path == ["DECLARED"]),
            "{declared:?}"
        );
        // ngtsc finds the function and has no value for it.
        let function = resolve(&analyzer, &main_file, "./other", "FN");
        assert!(matches!(function, Some(StaticValue::Dynamic)), "{function:?}");
    }

    #[test]
    fn test_value_circular_files_terminate() {
        // `export const` cycles between files must not hang or panic; each
        // unresolvable link becomes opaque.
        let dir = TempDir::new().unwrap();
        create_test_file(
            dir.path(),
            "a.ts",
            "import { B } from './b';\nexport const A = B;\nexport const SELF = 'a';",
        );
        create_test_file(dir.path(), "b.ts", "import { A } from './a';\nexport const B = A;");
        let main_file = dir.path().join("main.ts");
        let analyzer = CrossFileAnalyzer::new(dir.path(), None, true);

        // The circular pair stays opaque; a directly-static export still resolves.
        assert!(matches!(
            resolve(&analyzer, &main_file, "./a", "SELF"),
            Some(StaticValue::String(s)) if s == "a"
        ));
    }

    #[test]
    fn test_value_cycle_through_analyzing_file_resolves() {
        // `a.C` reads `b.B`, which reads `a.A`. Evaluating eagerly while `a`
        // was in `analyzing` cached `b.B` as opaque and made the result depend
        // on which file was discovered first; ngtsc resolves both.
        let dir = TempDir::new().unwrap();
        create_test_file(
            dir.path(),
            "a.ts",
            "import { B } from './b';\nexport const A = 'a';\nexport const C = B;",
        );
        create_test_file(dir.path(), "b.ts", "import { A } from './a';\nexport const B = A;");
        let main_file = dir.path().join("main.ts");
        let analyzer = CrossFileAnalyzer::new(dir.path(), None, true);

        assert!(matches!(
            resolve(&analyzer, &main_file, "./a", "C"),
            Some(StaticValue::String(s)) if s == "a"
        ));
        assert!(matches!(
            resolve(&analyzer, &main_file, "./b", "B"),
            Some(StaticValue::String(s)) if s == "a"
        ));
    }

    #[test]
    fn test_value_elision_only_analyzer_resolves_on_demand() {
        // `resolve_export_value` works without `values_enabled`: files are
        // parsed on demand.
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "other.ts", "export const V = 'v';");
        let main_file = dir.path().join("main.ts");
        let analyzer = CrossFileAnalyzer::new(dir.path(), None, false);

        assert!(matches!(
            resolve(&analyzer, &main_file, "./other", "V"),
            Some(StaticValue::String(s)) if s == "v"
        ));
    }

    #[test]
    fn test_value_dependencies_recorded() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "other.ts", "export const V = 1;");
        let main_file = dir.path().join("main.ts");
        let analyzer = CrossFileAnalyzer::new(dir.path(), None, true);

        resolve(&analyzer, &main_file, "./other", "V");
        let deps = analyzer.take_value_dependencies();
        assert_eq!(deps.len(), 1);
        assert!(deps.iter().next().unwrap().ends_with("other.ts"));
        // Taken deps don't repeat.
        assert!(analyzer.take_value_dependencies().is_empty());
    }

    /// The files read for `BUTTON_SIZE` of `./index`, and the file whose value it has.
    fn read_for_button_size(files: &[(&str, &str)]) -> (Vec<String>, Option<String>) {
        let dir = TempDir::new().unwrap();
        for (name, text) in files {
            create_test_file(dir.path(), name, text);
        }
        let main_file = dir.path().join("main.ts");
        let analyzer = CrossFileAnalyzer::new(dir.path(), None, true);
        let file_name =
            |path: &str| Path::new(path).file_name().unwrap().to_string_lossy().into_owned();
        let found = match resolve(&analyzer, &main_file, "./index", "BUTTON_SIZE") {
            Some(StaticValue::String(text)) => Some(text),
            Some(StaticValue::Reference(target)) => Some(file_name(&target.file)),
            _ => None,
        };
        let read = analyzer.take_value_dependencies();
        (read.iter().map(|path| file_name(path)).collect(), found)
    }

    #[test]
    fn a_file_whose_name_suggests_an_export_is_read_first() {
        let files = [
            (
                "index.ts",
                "export * from './icon';\nexport * from './button';\nexport * from './size';",
            ),
            ("icon.ts", "export const ICON = 1;"),
            ("size.ts", "export const SIZE = 1;"),
            ("button.ts", "export * from './button-text';\nexport * from './button-size';"),
            ("button-text.ts", "export const BUTTON_TEXT = 1;"),
            ("button-size.ts", "export const BUTTON_SIZE = 'big';"),
        ];
        let (read, found) = read_for_button_size(&files);
        assert_eq!(found.as_deref(), Some("big"));
        assert_eq!(read, ["button-size.ts", "button.ts", "index.ts"]);
        // The others are read when it isn't there.
        let files = files.map(|(name, text)| match name {
            "icon.ts" => (
                name,
                "export * from './button';\nexport * from './index';\nexport * from './last';",
            ),
            "button-size.ts" => ("last.ts", "export const BUTTON_SIZE = 'small';"),
            _ => (name, text),
        });
        let (read, found) = read_for_button_size(&files);
        assert_eq!(found.as_deref(), Some("small"));
        assert_eq!(read.len(), 6, "{read:?}");
    }

    /// TypeScript takes the first of two exports of a name in a declaration file, where nobody
    /// sees that it rejects them.
    #[test]
    fn the_first_export_of_a_declaration_file_counts() {
        let files = [
            ("index.d.ts", "export * from './a';\nexport * from './button-size';"),
            ("a.d.ts", "export * from './b';"),
            ("b.d.ts", "export declare class BUTTON_SIZE {}"),
            ("button-size.d.ts", "export declare class BUTTON_SIZE {}"),
        ];
        let (read, found) = read_for_button_size(&files);
        assert_eq!(found.as_deref(), Some("b.d.ts"));
        assert_eq!(read, ["a.d.ts", "b.d.ts", "index.d.ts"]);
        // The same behind a file of the project.
        let [index, a, b, size] = files;
        let files = [("index.ts", "export * from './types';"), ("types.d.ts", index.1), a, b, size];
        let (_, found) = read_for_button_size(&files);
        assert_eq!(found.as_deref(), Some("b.d.ts"));
    }

    /// A name that two files only pass to each other is found in neither.
    #[test]
    fn test_source_of_circular_re_exports() {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "a.ts", "export { X } from './b';");
        create_test_file(dir.path(), "b.ts", "export { X } from './a';");
        let main = dir.path().join("main.ts");
        let analyzer = CrossFileAnalyzer::new(dir.path(), None, true);
        let path = analyzer.resolve_import_source_path("./a", "X", &main);
        assert_eq!(path.as_deref(), Some("./a"));
        assert!(!analyzer.is_type_only_import("./a", "X", &main));
    }

    #[test]
    fn test_value_circular_star_exports_terminate() {
        // `export *` cycles (a -> b -> a) recursed forever in
        // `find_in_star_exports` because the `analyzing` guard empties once
        // a file is cached. The lookup must terminate with `None`.
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "a.ts", "export * from './b';\nexport const A = 'a';");
        create_test_file(dir.path(), "b.ts", "export * from './a';");
        let main_file = dir.path().join("main.ts");
        let analyzer = CrossFileAnalyzer::new(dir.path(), None, true);

        // X doesn't exist anywhere: follow a -> b -> a once, then stop.
        assert!(resolve(&analyzer, &main_file, "./a", "X").is_none());
        // A direct export in the cycle still resolves.
        assert!(matches!(
            resolve(&analyzer, &main_file, "./a", "A"),
            Some(StaticValue::String(s)) if s == "a"
        ));
        // Same for the type-only path, which shares find_in_star_exports.
        assert!(!analyzer.is_type_only_import("./a", "X", &main_file));
    }

    #[test]
    fn test_value_star_export_nested_dirs() {
        // The star specifier is written relative to the barrel's directory;
        // `resolve_export_value` must resolve it there, not relative to the
        // importing file.
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "feat/lib/impl.ts", "export const SEL = 'nested';");
        create_test_file(dir.path(), "feat/index.ts", "export * from './lib/impl';");
        let main_file = dir.path().join("app/main.ts");
        std::fs::create_dir_all(main_file.parent().unwrap()).unwrap();
        let analyzer = CrossFileAnalyzer::new(dir.path(), None, true);

        assert!(matches!(
            resolve(&analyzer, &main_file, "../feat", "SEL"),
            Some(StaticValue::String(s)) if s == "nested"
        ));
        // Every file read along the hop chain lands in dependencies. Paths
        // are OS-native (`\` on Windows) — normalize before suffix checks.
        let deps = analyzer.take_value_dependencies();
        let normalized: Vec<String> = deps.iter().map(|d| d.replace('\\', "/")).collect();
        assert!(
            normalized.iter().any(|d| d.ends_with("feat/index.ts")),
            "{normalized:?} should contain the barrel"
        );
        assert!(
            normalized.iter().any(|d| d.ends_with("feat/lib/impl.ts")),
            "{normalized:?} should contain the star-exported file"
        );
    }

    #[test]
    fn test_standalone_directive_selector_is_memoized() {
        // The selector is read from the file parsed on first use and
        // memoized, not re-read from disk on every lookup, until the caches
        // are cleared. The file is still reported as a dependency each time.
        let dir = TempDir::new().unwrap();
        let component = "import { Component } from '@angular/core';\n@Component({ selector: 'app-a' })\nexport class LazyCmp {}";
        let lazy = create_test_file(dir.path(), "lazy.ts", component);
        let main_file = dir.path().join("main.ts");
        let mut analyzer = CrossFileAnalyzer::new(dir.path(), None, true);
        let selector = |analyzer: &CrossFileAnalyzer| {
            analyzer
                .standalone_directive_selector("./lazy", "LazyCmp", &main_file, true)
                .map(|(selector, _)| selector)
        };

        let app = |selector: &str| Some(ClassUse::Selector(selector.to_string()));
        assert_eq!(selector(&analyzer), app("app-a"));
        assert_eq!(analyzer.take_value_dependencies().len(), 1);

        fs::write(&lazy, component.replace("app-a", "app-b")).unwrap();
        assert_eq!(selector(&analyzer), app("app-a"));
        assert_eq!(analyzer.take_value_dependencies().len(), 1);

        analyzer.clear_cache();
        assert_eq!(selector(&analyzer), app("app-b"));
    }

    #[test]
    fn test_value_file_parsed_once() {
        // The first evaluation's parse serves every later one in the file: an
        // edit made after it isn't seen.
        let dir = TempDir::new().unwrap();
        let meta =
            create_test_file(dir.path(), "meta.ts", "export const A = 'a';\nexport const B = 'b';");
        let main_file = dir.path().join("main.ts");
        let analyzer = CrossFileAnalyzer::new(dir.path(), None, true);

        assert!(matches!(
            resolve(&analyzer, &main_file, "./meta", "A"),
            Some(StaticValue::String(s)) if s == "a"
        ));
        fs::write(&meta, "export const A = 'x';\nexport const B = 'y';").unwrap();
        assert!(matches!(
            resolve(&analyzer, &main_file, "./meta", "B"),
            Some(StaticValue::String(s)) if s == "b"
        ));
        assert_eq!(analyzer.inner.parsed.borrow().len(), 1);
    }

    #[test]
    fn test_value_analysis_does_not_keep_asts_of_barrel_files() {
        // Analyzing a wide `export *` barrel keeps only export maps; just the
        // file whose value is evaluated is parsed and kept.
        let dir = TempDir::new().unwrap();
        let mut barrel = String::new();
        for i in 0..5 {
            create_test_file(
                dir.path(),
                &format!("f{i}.ts"),
                &format!("export const V{i} = 'v{i}';"),
            );
            barrel.push_str(&format!("export * from './f{i}';\n"));
        }
        create_test_file(dir.path(), "barrel.ts", &barrel);
        let main_file = dir.path().join("main.ts");
        let analyzer = CrossFileAnalyzer::new(dir.path(), None, true);

        assert!(matches!(
            resolve(&analyzer, &main_file, "./barrel", "V4"),
            Some(StaticValue::String(s)) if s == "v4"
        ));
        assert_eq!(analyzer.inner.parsed.borrow().len(), 1);
    }

    #[test]
    fn test_value_class_and_function_exports_are_references() {
        // Top-level classes and functions resolve to a reference without
        // being evaluated.
        let dir = TempDir::new().unwrap();
        create_test_file(
            dir.path(),
            "decls.ts",
            "export class C {}\nexport function f() { return 1; }\nexport const V = 'v';",
        );
        let main_file = dir.path().join("main.ts");
        let analyzer = CrossFileAnalyzer::new(dir.path(), None, true);

        for name in ["C", "f"] {
            assert!(matches!(
                resolve(&analyzer, &main_file, "./decls", name),
                Some(StaticValue::Reference(target))
                    if target.path == [name] && target.file.ends_with("decls.ts")
            ));
        }
        assert!(analyzer.inner.value_memo.borrow().is_empty());
        assert!(matches!(
            resolve(&analyzer, &main_file, "./decls", "V"),
            Some(StaticValue::String(s)) if s == "v"
        ));
    }

    /// What is made with `new` has no value, which the declaration alone tells: a token is named
    /// by most providers, and its file isn't parsed for that.
    #[test]
    fn test_value_instance_export_is_dynamic() {
        let dir = TempDir::new().unwrap();
        let tokens = "export const TOKEN = new InjectionToken<string>('t');\n\
                      let map = new Map();\n\
                      export { map as MAP };";
        create_test_file(dir.path(), "tokens.ts", tokens);
        let duplicates = "export const A = new Map();\nexport enum A { X }\n\
                          export var B = new Map();\nexport var B = 'b';\n\
                          export const [C] = [new Map()];\n\
                          export const D = (new Map());";
        create_test_file(dir.path(), "duplicates.ts", duplicates);
        let main_file = dir.path().join("main.ts");
        let analyzer = CrossFileAnalyzer::new(dir.path(), None, true);

        for name in ["TOKEN", "MAP"] {
            let value = resolve(&analyzer, &main_file, "./tokens", name);
            assert!(matches!(value, Some(StaticValue::Dynamic)), "{name}: {value:?}");
        }
        assert!(analyzer.inner.value_memo.borrow().is_empty());
        assert!(analyzer.inner.parsed.borrow().is_empty());

        // Any other declaration is evaluated.
        for name in ["A", "B", "C", "D"] {
            resolve(&analyzer, &main_file, "./duplicates", name);
        }
        assert_eq!(analyzer.inner.value_memo.borrow().len(), 4);
    }

    #[test]
    fn test_value_namespace_class_export_still_evaluates() {
        // A namespace member's export entry evaluates the top-level name it
        // shares (here a `const`): only top-level declarations skip
        // evaluation, as do ones a top-level variable doesn't shadow.
        let dir = TempDir::new().unwrap();
        create_test_file(
            dir.path(),
            "ns.ts",
            "export const Foo = 'x';\nexport namespace N { export class Foo {} }",
        );
        create_test_file(dir.path(), "dup.ts", "const Bar = 'y';\nexport class Bar {}");
        let main_file = dir.path().join("main.ts");
        let analyzer = CrossFileAnalyzer::new(dir.path(), None, true);

        assert!(matches!(
            resolve(&analyzer, &main_file, "./ns", "Foo"),
            Some(StaticValue::String(s)) if s == "x"
        ));
        assert!(matches!(
            resolve(&analyzer, &main_file, "./dup", "Bar"),
            Some(StaticValue::String(s)) if s == "y"
        ));
    }
}
