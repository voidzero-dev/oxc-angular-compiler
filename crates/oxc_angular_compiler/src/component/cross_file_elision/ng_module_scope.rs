//! Static NgModule scopes (#655).
//!
//! A partial declaration, or a static definition, of a component an NgModule declares carries no
//! `dependencies`: ngtsc lists the module's compilation scope there, which it
//! reads from the whole program. Oxc compiles one file at a time, and a
//! component's file doesn't name the module that declares it. The module's
//! file does, so it calls `ɵɵsetComponentScope` for each component it
//! declares, with the scope read here: the `@NgModule` of a source file, or
//! the `ɵmod` type of a declaration file, like ngtsc's `LocalModuleScopeRegistry`
//! and `DtsMetadataReader`.
//!
//! Anything that can't be read statically gives `None`, and the caller emits
//! what it did before.
//!
//! The same reads tell which entries of an NgModule's `imports` and `exports`
//! are directives or pipes, which its `ɵinj` leaves out (#623).

use std::cell::{OnceCell, RefCell};
use std::collections::hash_map::Entry;
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    ArrayExpressionElement, Class, ClassElement, Declaration, ExportDefaultDeclarationKind,
    Expression, ImportDeclarationSpecifier, ObjectPropertyKind, Program, PropertyKey, Statement,
    TSLiteral, TSSignature, TSTupleElement, TSType, TSTypeName, TSTypeOperatorOperator,
};
use oxc_span::GetSpan;
use rustc_hash::{FxHashMap, FxHashSet};

use super::const_enums::alias_path;
use super::modules::{FileFacts, FileId, FileSet, Loading, Searched};
use super::{CrossFileAnalyzer, Inner, MAX_EXPORT_CHAIN, is_declaration_file, path_text};
use crate::component::metadata::{
    ComponentScope, DeclaredScopes, DirectiveBindings, DirectiveSelector, ImportedName,
    ModuleComponentScope, ModuleExports, ScopeClass, ScopeClassUse, ScopeEntry, ScopeKind,
    ScopedComponent, WrittenName,
};
use crate::component::transform::strip_bom;
use crate::directive::{
    AliasTarget, Evaluator, ForeignRef, RefKind, StringConsts, Value, angular_decorator_config,
    config_property, declared_bindings, evaluate_string_value, find_angular_class_decorator,
    try_unwrap_forward_ref,
};
use crate::ng_module::module_with_providers::{
    Answer, MwpInit, MwpModule, MwpRead, MwpType, NamedClass, OutsideCall, Question, Use,
    evaluated, function_ng_module, module_with_providers_init, static_method,
    static_method_ng_module, top_level_const_init, top_level_function,
};
use crate::ng_module::{
    EntryPlan, Forward, InjectorEntry, InjectorPlans, ResolvedRef, exports_plan, imports_plan,
};
use crate::util::chars::js_trim;
use crate::util::read_text::read_text;

mod imported_classes;
pub(crate) use imported_classes::{ImportedClass, ImportedKind};

/// A top-level declaration: the file declaring it and its name there
/// (`"default"` for an anonymous `export default class`).
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
struct Decl {
    file: String,
    name: String,
}

/// A reference to a class as some file writes it: `name`, `namespace.name`,
/// or `name.method(...)`, a static method returning `ModuleWithProviders`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
struct RawRef {
    file: String,
    namespace: Option<String>,
    name: String,
    method: Option<String>,
    /// The `ngModule` of a `{ ngModule: X }` literal.
    is_mwp: bool,
    /// Written in a `forwardRef`.
    forward: Forward,
    /// The class itself, when the evaluator found it in another file.
    target: Option<Box<ForeignRef>>,
    /// Where it is written, in its file.
    pos: u32,
}

impl RawRef {
    /// How a list writes it.
    fn text(&self) -> String {
        match &self.namespace {
            Some(namespace) => format!("{namespace}.{}", self.name),
            None => self.name.clone(),
        }
    }
}

/// A class a list names, after `const` lists are flattened: the reference
/// that names it, where it was found.
struct Flat {
    raw: RawRef,
    class: ClassRef,
    declared: Arc<Declared>,
    /// Reached through a `ModuleWithProviders`.
    is_mwp: bool,
    /// Reached through a `forwardRef`.
    forward: Forward,
    /// The constants that stand for the class itself (`const X = A`), from the class outwards: the
    /// other names of it, which an array does not hand on.
    aliases: Vec<RawRef>,
}

/// A class a reference resolves to, and the non-relative module specifier
/// it was imported through, if any (ngtsc's `bestGuessOwningModule`): the
/// specifier the compiled file imports it from.
#[derive(Debug, Clone)]
struct ClassRef {
    decl: Decl,
    owner: Option<String>,
}

/// What a declaration is to a module scope.
#[derive(Debug)]
enum Declared {
    Directive {
        selector: DirectiveSelector,
        is_component: bool,
        standalone: Standalone,
        /// What a component brings into an injector through its imports.
        imports: CmpImports,
    },
    Pipe {
        name: Option<String>,
        standalone: Standalone,
    },
    NgModule {
        declarations: Vec<RawRef>,
        imports: Vec<RawRef>,
        exports: Vec<RawRef>,
        /// A declaration file's NgModule, or one with a `providers` key (any
        /// value), as ngtsc's `mayDeclareProviders`.
        may_declare_providers: bool,
    },
    /// A `const` that holds references: an array to spread or to name in a list, or another name for
    /// one of them.
    List {
        refs: Vec<RawRef>,
        is_array: bool,
    },
    /// A `declare const X: readonly [typeof A, typeof B]` list, by its type.
    TypeList(Vec<RawRef>),
}

impl Declared {
    /// The references of a `const` that holds some, and whether it is an array of them.
    fn list(&self) -> Option<(&[RawRef], bool)> {
        match self {
            Self::List { refs, is_array } => Some((refs, *is_array)),
            Self::TypeList(refs) => Some((refs, true)),
            _ => None,
        }
    }
}

/// Whether a component, directive or pipe is standalone.
#[derive(Debug, Clone, Copy)]
enum Standalone {
    Is(bool),
    /// It has no `standalone`: the version of Angular tells.
    Default,
    /// It has one that can't be read, or is a `jit: true` class.
    Unknown,
}

impl Standalone {
    fn known(self, implicit_standalone: bool) -> Option<bool> {
        match self {
            Self::Is(standalone) => Some(standalone),
            Self::Default => Some(implicit_standalone),
            Self::Unknown => None,
        }
    }
}

/// A declaration as [`Inner::read_declaration`] reads it.
#[derive(Debug)]
pub(super) struct ReadDeclaration {
    declared: Option<Arc<Declared>>,
    /// The files read for the values it names.
    values: FileSet,
    read: FileSet,
}

impl ReadDeclaration {
    /// The files that it was read with.
    pub(super) fn read(&self) -> [&FileSet; 2] {
        [&self.values, &self.read]
    }
}

/// The [`DirectiveBindings`] of a directive, with the files read for them.
#[derive(Debug)]
pub(super) struct ReadBindings {
    bindings: Arc<DirectiveBindings>,
    values: FileSet,
    read: FileSet,
}

impl ReadBindings {
    /// The files that they were read with.
    pub(super) fn read(&self) -> [&FileSet; 2] {
        [&self.values, &self.read]
    }
}

/// What a component brings into an NgModule's injector through its
/// imports (ngtsc's `mayExportProviders`).
#[derive(Debug)]
enum CmpImports {
    /// A standalone source component's imports.
    Read(Vec<RawRef>),
    /// Taken to bring in providers: a component of a declaration file
    /// (ngtsc's `assumedToExportProviders`), or one that is not standalone
    /// (an error in `imports`, so it is kept).
    Providers,
    /// Not known: its `standalone` or `imports` can't be read. Also used
    /// for a directive, which never brings in providers.
    Unknown,
}

/// A directive or pipe of a scope, before it's named for the compiled file.
#[derive(Debug, Clone)]
struct ScopeItem {
    class: ClassRef,
    kind: ScopeKind,
    /// How the compiled file writes it, when it does.
    written: Option<WrittenName>,
}

/// The scope of the components an NgModule declares.
struct CompilationScope {
    items: Vec<ScopeItem>,
    /// Its components, in the order it declares them.
    components: Vec<ClassRef>,
}

impl CompilationScope {
    fn find(&self, class: &Decl) -> Option<&ScopeItem> {
        self.items.iter().find(|item| item.class.decl == *class)
    }
}

/// What references are read through, from the list they are in.
#[derive(Default)]
struct Through {
    /// A `forwardRef`.
    forward: Forward,
    /// See [`Flat::aliases`].
    aliases: Vec<RawRef>,
}

/// How a file exports a name.
#[derive(Debug, PartialEq, Eq)]
enum Export {
    /// `export class X`, `export { Y as X }`: the local binding.
    Local(String),
    /// `export { Y as X } from 'spec'`.
    From { spec: String, name: String },
}

/// A top-level binding of a file.
#[derive(Debug, PartialEq, Eq)]
enum Local {
    /// A class, variable or function the file declares.
    Declared,
    /// An import of `imported` from `spec`; `None` for `import * as`.
    Import { spec: String, imported: Option<String> },
}

/// A file's exports and top-level bindings.
#[derive(Debug, Default, PartialEq, Eq)]
pub(super) struct FileExports {
    /// Export names, in source order.
    names: Vec<String>,
    named: FxHashMap<String, Export>,
    /// The specifiers of `export * from`.
    pub(super) stars: Vec<String>,
    /// `export * as ns from 'spec'`: `ns` -> `spec`.
    namespaces: FxHashMap<String, String>,
    locals: FxHashMap<String, Local>,
    /// `import X = ns.A`: `X` -> `["ns", "A"]`. Those are also [`Local::Declared`].
    aliases: FxHashMap<String, Vec<String>>,
    /// The specifiers of its imports, in source order.
    import_specs: Vec<String>,
    /// Its imports and re-exports but `import type`.
    pub(super) loads: Vec<Load>,
}

/// An import or re-export.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Load {
    pub(super) spec: String,
    /// Whether it loads the module at run time: whether it's not of types only.
    pub(super) is_run: bool,
    /// Whether ngtsc's import graph has it (`ImportGraph.scanImports`): a re-export of types is
    /// in it, `import {} from` isn't.
    pub(super) is_in_graph: bool,
}

impl FileExports {
    /// Whether the file declares something itself: a barrel doesn't.
    fn has_declarations(&self) -> bool {
        self.locals.values().any(|local| matches!(local, Local::Declared))
    }

    /// The specifier and the export that the top-level name `local` is an
    /// import of: no export for an `import * as local`.
    pub(super) fn imported(&self, local: &str) -> Option<(String, Option<String>)> {
        match self.locals.get(local)? {
            Local::Import { spec, imported } => Some((spec.clone(), imported.clone())),
            Local::Declared => None,
        }
    }

    /// Whether the top-level name `local` is an `import local = ns.X`.
    pub(super) fn is_alias(&self, local: &str) -> bool {
        self.aliases.contains_key(local)
    }

    /// The top-level name that the default export is: `X` for `export default X`.
    pub(super) fn default_name(&self) -> Option<&str> {
        match self.named.get("default")? {
            Export::Local(local) => Some(local),
            Export::From { .. } => None,
        }
    }
}

/// The [`FileExports`] of a file.
enum Bindings {
    /// Of the file being compiled.
    Compiled(Arc<FileExports>),
    OnDisk(Arc<FileFacts>),
}

impl std::ops::Deref for Bindings {
    type Target = FileExports;

    fn deref(&self) -> &FileExports {
        match self {
            Self::Compiled(bindings) => bindings,
            Self::OnDisk(facts) => &facts.bindings,
        }
    }
}

/// Per NgModule, and the module it was imported through, its exported scope.
type ExportedScopes = FxHashMap<(Decl, Option<String>), Option<Rc<[ScopeItem]>>>;

/// The file being compiled, by the parse the compiler has of it.
#[derive(Clone, Copy)]
pub(crate) struct CompiledFile<'f, 'a> {
    pub(crate) path: &'f Path,
    pub(crate) program: &'a Program<'a>,
    pub(crate) consts: &'f StringConsts<'a>,
}

/// The file being compiled, as the scope queries read it.
struct Compiled {
    file: FileId,
    source: String,
    bindings: Arc<FileExports>,
    /// The files it loads.
    loads: OnceCell<Arc<[FileId]>>,
    /// Whether `bindings` are those of the file on disk.
    as_on_disk: OnceCell<bool>,
}

/// The names a module exports, with those of its `export *` modules.
#[derive(Debug, Default)]
pub(super) struct ExportNames {
    /// The name it exports each declaration by, preferring the
    /// declaration's own name.
    names: FxHashMap<Decl, String>,
    /// The files looked at.
    read: FileSet,
}

impl ExportNames {
    /// The files that were looked at.
    pub(super) fn read(&self) -> &FileSet {
        &self.read
    }
}

/// Memoized reads of [`Inner`]'s scope queries.
#[derive(Default)]
pub(super) struct ScopeState {
    /// The file being compiled, once a query named it, by the key it is
    /// read by: its text can differ from what is on disk.
    compiled: RefCell<Option<Compiled>>,
    declared: RefCell<FxHashMap<Decl, Option<Arc<Declared>>>>,
    exported: RefCell<ExportedScopes>,
    /// Per NgModule of the compiled file, its compilation scope.
    compilation: RefCell<FxHashMap<Decl, Option<Rc<CompilationScope>>>>,
    /// The NgModule of the compiled file that declares each component.
    declaring_modules: RefCell<Option<FxHashMap<Decl, Decl>>>,
    /// Modules whose exported scope is being read: a cycle gives `None`.
    visiting: RefCell<FxHashSet<Decl>>,
    /// Per module file, the name it exports each declaration by.
    export_names: RefCell<FxHashMap<FileId, Arc<ExportNames>>>,
    /// The files found to load the one being compiled, and those found not to.
    loading: RefCell<Loading>,
    /// The declaration each `(file, name)` is exported as.
    found_exports: RefCell<FxHashMap<(String, String), Option<Decl>>>,
    /// `const` lists being flattened: a list that spreads itself has none.
    flattening: RefCell<FxHashSet<Decl>>,
    /// What [`Inner::forwarded_lists`] has for a declaration, or the member of one.
    forwarded_lists: RefCell<FxHashMap<(Decl, Option<String>), u8>>,
}

impl CrossFileAnalyzer {
    /// The scopes of the components that the `@NgModule` class `class_name` of `file` declares (see
    /// [`Inner::compilation_scope`]). `source` is the text of `file` being compiled. `None` when
    /// part of it can't be read statically.
    pub(crate) fn ng_module_component_scopes(
        &self,
        file: &Path,
        source: &str,
        class_name: &str,
    ) -> Option<DeclaredScopes> {
        let file = self.inner.set_compiled_source(file, source);
        let inner = &self.inner;
        let module = Decl { file: file.clone(), name: class_name.into() };
        let scope = inner.compilation_scope(&module)?;
        let mut entries: Option<Rc<[ScopeEntry]>> = None;
        let mut scopes = DeclaredScopes { is_whole: true, ..DeclaredScopes::default() };
        for class in &scope.components {
            if class.decl.file == file {
                scopes.own.push(class.decl.name.clone());
                continue;
            }
            let entries = match &entries {
                Some(entries) => entries,
                None => entries.insert(inner.named_entries(&scope.items, &file)?.into()),
            };
            let component = inner.imported_name(class, &file)?;
            scopes.others.push(ModuleComponentScope {
                loads_back: inner.loads_back(&file, &component, &class.decl),
                component,
                declaration: (class.decl.file.clone(), class.decl.name.clone()),
                entries: Rc::clone(entries),
            });
        }
        // See [`Inner::output_name`].
        scopes.is_whole &= entries.iter().flat_map(|entries| &**entries).all(|entry| {
            !matches!(&entry.name, ImportedName::Module { specifier, .. }
                if is_relative(specifier) && in_node_modules(specifier))
        });
        Some(scopes)
    }

    /// The template of the component `name` that `file` declares. `None` when it can't be read, or
    /// when it is no plain HTML with `{{ }}`: a bundler may translate the file from something else.
    pub(crate) fn component_template(&self, (file, name): &(String, String)) -> Option<String> {
        let inner = &self.inner;
        inner.resolved_files.borrow_mut().insert(inner.modules.id(file));
        let (text, is_inline) = inner.parsed_file(file)?.with(|_, program, consts| {
            let (config, _) = angular_decorator_config(find_class(program, name)?, consts)?;
            let field = |key: &str| config_property(config?, key);
            if ["interpolation", "jit"].iter().any(|key| field(key).is_some()) {
                return None;
            }
            let (value, is_inline) = match (field("template"), field("templateUrl")) {
                (Some(template), None) => (template, true),
                (None, Some(url)) => (url, false),
                _ => return None,
            };
            Some((Evaluator::new(consts).evaluate(value).as_str()?.to_string(), is_inline))
        })?;
        if is_inline {
            return Some(text);
        }
        let (_, extension) = text.rsplit_once('.')?;
        if !["html", "htm", "svg"].iter().any(|it| extension.eq_ignore_ascii_case(it)) {
            return None;
        }
        // Relative to the component also with a leading `/`, as for the Angular CLI.
        let path = Path::new(file).parent()?.join(text.trim_start_matches('/'));
        let path = inner.modules.real_path(&path_text(&path));
        let template = read_text(&path).ok()?;
        inner.resolved_files.borrow_mut().insert(inner.modules.id(&path));
        Some(strip_bom(&template).to_string())
    }

    /// Whether the compiler can tell what the `@NgModule` class `class_name` of `file` exports.
    /// `source` is the text of `file` being compiled.
    pub(crate) fn knows_exports(&self, file: &Path, source: &str, class_name: &str) -> bool {
        let file = self.inner.set_compiled_source(file, source);
        let module = Decl { file, name: class_name.into() };
        self.inner.declared(&module).is_some_and(|declared| {
            let Declared::NgModule { exports, .. } = &*declared else { return false };
            let module = ClassRef { decl: module, owner: None };
            self.inner.exported_scope(&module, exports).is_some()
        })
    }

    /// What the NgModules export that the component or `@NgModule` class `class_name` of `file`
    /// imports, or that this module exports, too. `source` is the text of `file` being compiled.
    /// With the entries that can't be read, or not all of what they export.
    pub(crate) fn imported_exports(
        &self,
        file: &Path,
        source: &str,
        class_name: &str,
    ) -> (Vec<ModuleExports>, Vec<String>) {
        let file = self.inner.set_compiled_source(file, source);
        let inner = &self.inner;
        let mut modules: Vec<ModuleExports> = Vec::new();
        let mut unread = Vec::new();
        let declared = inner.declared(&Decl { file: file.clone(), name: class_name.into() });
        let refs: Vec<&RawRef> = match declared.as_deref() {
            Some(Declared::NgModule { imports, exports, .. }) => {
                imports.iter().chain(exports).collect()
            }
            Some(Declared::Directive { imports: CmpImports::Read(refs), .. }) => {
                refs.iter().collect()
            }
            _ => Vec::new(),
        };
        for raw in refs {
            let Some(flat) = inner.flatten(std::slice::from_ref(raw), None, 0, &Through::default())
            else {
                unread.push(raw.text());
                continue;
            };
            for flat in flat {
                let Declared::NgModule { exports, .. } = &*flat.declared else { continue };
                let name = |class: &ClassRef| inner.output_name(class, &file);
                let scope = inner.exported_scope(&flat.class, exports);
                let known: Option<Vec<_>> =
                    scope.map(|items| items.iter().filter_map(|item| name(&item.class)).collect());
                // In a file that loads this one, the module does not exist yet when this one runs.
                let module =
                    name(&flat.class).filter(|it| !inner.loads_back(&file, it, &flat.class.decl));
                let (Some(module), Some(exports)) = (module, known) else {
                    unread.push(flat.class.decl.name.clone());
                    continue;
                };
                if !exports.is_empty() && !modules.iter().any(|known| known.module == module) {
                    modules.push(ModuleExports { module, exports });
                }
            }
        }
        (modules, unread)
    }

    /// The scope ngtsc reads for a component of `compiled`: for a standalone one what its `imports`
    /// give (`StandaloneComponentScopeReader`), an NgModule followed by what it exports; for another
    /// one the compilation scope of the NgModule that declares it, when that is in the same file.
    /// `None` when it can't be read.
    pub(crate) fn component_scope(
        &self,
        compiled: CompiledFile<'_, '_>,
        component: ScopedComponent<'_, '_>,
    ) -> Option<ComponentScope> {
        let file = self.inner.set_compiled_file(compiled);
        let inner = &self.inner;
        let own = Decl { file: file.clone(), name: component.name.into() };
        let is_top_level = find_class(compiled.program, component.name)
            .is_some_and(|class| class.span.end == component.end);
        if !component.standalone {
            let module = is_top_level.then(|| inner.declaring_module(&own)).flatten()?;
            let scope = inner.compilation_scope(&module)?;
            let classes = scope.items.iter().map(ScopeItem::to_class).collect();
            return Some(ComponentScope { classes, ..ComponentScope::default() });
        }

        let mut scope = ComponentScope::default();
        // What the decorator lists, or the names the caller read of it.
        let read = || read_declared(compiled.program, compiled.consts, &own);
        let declared = is_top_level.then(|| inner.declared_by(&own, read)).flatten();
        let named: Vec<RawRef>;
        let refs = match declared.as_deref() {
            Some(Declared::Directive { imports: CmpImports::Read(refs), .. }) => refs,
            _ => {
                let read = component.imports.iter().map(|import| RawRef {
                    file: file.clone(),
                    namespace: import.namespace.map(|namespace| namespace.to_string()),
                    name: import.name.to_string(),
                    forward: if import.is_forward_reference { Forward::Class } else { Forward::No },
                    pos: import.span.start,
                    ..RawRef::default()
                });
                named = read.collect();
                if is_top_level && named.is_empty() {
                    scope.unread.extend(inner.imports_text(&own));
                }
                &named
            }
        };
        let bindings = inner.file_exports(&file)?;
        let is_import =
            |name: &str| matches!(bindings.locals.get(name), Some(Local::Import { .. }));
        // Where each class is in it: the component's own is no entry of `classes`.
        let mut listed = FxHashMap::from_iter([(own, None)]);
        for raw in refs {
            let known = is_top_level || is_import(raw.namespace.as_deref().unwrap_or(&raw.name));
            let Some(flat) = known
                .then(|| inner.flatten(std::slice::from_ref(raw), None, 0, &Through::default()))
                .flatten()
            else {
                scope.has_forward_ref |= raw.forward.is_forward();
                // A class without the decorator of one is an error of ngtsc's.
                let is_error = || {
                    let class = inner.resolve_ref(raw, None, 0);
                    class.is_some_and(|class| inner.is_undecorated(&class))
                };
                if known && !is_error() {
                    scope.unread.push(raw.text());
                }
                scope.classes.push(ScopeClass {
                    kind: None,
                    declaration: Default::default(),
                    owner: None,
                    written: Some(WrittenName {
                        namespace: raw.namespace.clone(),
                        name: raw.name.clone(),
                        pos: raw.pos,
                    }),
                    import: None,
                });
                continue;
            };
            for flat in flat {
                scope.has_forward_ref |= flat.forward.is_forward();
                // Only a name of the class itself can be loaded in its place.
                let import = (flat.raw == *raw && raw.namespace.is_none() && is_import(&raw.name))
                    .then(|| raw.name.clone());
                let decl = flat.class.decl.clone();
                if let Some(index) = listed.get(&decl) {
                    if let Some(index) = *index
                        && import.is_some()
                    {
                        let listed: &mut ScopeClass = &mut scope.classes[index];
                        listed.import = listed.import.take().or(import);
                    }
                    continue;
                }
                listed.insert(decl, Some(scope.classes.len()));
                let kind = match &*flat.declared {
                    Declared::NgModule { .. } => Some(ScopeKind::NgModule),
                    declared => scope_kind(declared),
                };
                let item = ScopeItem {
                    written: flat.written(&file),
                    kind: ScopeKind::NgModule,
                    class: flat.class,
                };
                scope.classes.push(ScopeClass { kind, import, ..item.to_class() });
                let Declared::NgModule { exports, .. } = &*flat.declared else { continue };
                let exported = inner.exported_scope(&item.class, exports);
                let module = &item.class.decl.name;
                if exported.is_none() && !scope.unread_exports.contains(module) {
                    scope.unread_exports.push(module.clone());
                }
                for item in exported.iter().flat_map(|exported| exported.iter()) {
                    if !listed.contains_key(&item.class.decl) {
                        listed.insert(item.class.decl.clone(), Some(scope.classes.len()));
                        scope.classes.push(item.to_class());
                    }
                }
            }
        }
        Some(scope)
    }

    /// The names of the NgModules that the `@NgModule` class `class_name` of `file` imports and
    /// whose exports can't be read, when that leaves the components it declares without a scope
    /// (see [`Inner::compilation_scope`]). `source` is the text of `file` being compiled.
    pub(crate) fn unread_module_exports(
        &self,
        file: &Path,
        source: &str,
        class_name: &str,
    ) -> Vec<String> {
        let file = self.inner.set_compiled_source(file, source);
        let inner = &self.inner;
        let module = Decl { file, name: class_name.into() };
        if inner.compilation_scope(&module).is_some() {
            return Vec::new();
        }
        let Some(declared) = inner.declared(&module) else { return Vec::new() };
        let Declared::NgModule { declarations, imports, .. } = &*declared else {
            return Vec::new();
        };
        if declarations.is_empty() {
            return Vec::new();
        }
        let imports = inner.flatten(imports, None, 0, &Through::default()).unwrap_or_default();
        imports
            .into_iter()
            .filter(|flat| {
                matches!(&*flat.declared, Declared::NgModule { exports, .. }
                    if inner.exported_scope(&flat.class, exports).is_none())
            })
            .map(|flat| flat.class.decl.name)
            .collect()
    }

    /// What the partial declaration of a component of `compiled` whose class ends at `end` says of
    /// `class`, a class of its scope (see [`Self::component_scope`]).
    pub(crate) fn scope_class_use(
        &self,
        compiled: CompiledFile<'_, '_>,
        class: &ScopeClass,
        end: u32,
    ) -> ScopeClassUse {
        let file = self.inner.set_compiled_file(compiled);
        let inner = &self.inner;
        let (declaring, name) = class.declaration.clone();
        let decl = Decl { file: declaring, name };
        let bindings = match &class.kind {
            Some(ScopeKind::Directive { .. }) => inner.bindings(&decl),
            _ => Arc::default(),
        };
        let class = ClassRef { decl, owner: class.owner.clone() };
        let name = inner.output_name(&class, &file);
        let unnamed = if name.is_none() { inner.unimportable(&class, &file) } else { None };
        // It takes the imports of all files that the class leads to, most of which nothing else
        // reads.
        let loads_back = name.as_ref().is_some_and(|name| {
            matches!(name, ImportedName::Module { .. })
                && inner.loads_back(&file, name, &class.decl)
        });
        // ngtsc compares the positions of the two names (`isExpressionForwardReference`).
        let is_declared_later = class.decl.file == file
            && find_class(compiled.program, &class.decl.name)
                .is_some_and(|class| class.span.start >= end);
        ScopeClassUse { name, unnamed, is_declared_later, loads_back, bindings }
    }

    /// Whether an import of the file that declares `class`, one of the scope of a component of
    /// `compiled`, closes a cycle (`CycleAnalyzer.wouldCreateCycle`), as far as the imports that
    /// are written tell: ngtsc also counts those it has added to the files it compiled before.
    pub(crate) fn creates_cycle(&self, compiled: CompiledFile<'_, '_>, class: &ScopeClass) -> bool {
        let file = self.inner.set_compiled_file(compiled);
        self.inner.import_closes_cycle(&class.declaration.0, &file)
    }

    /// What the `ɵinj` of the `@NgModule` class `class_name` of `file` does
    /// with each top-level `imports` and `exports` entry (#623), as ngtsc's
    /// `NgModuleDecoratorHandler.resolve` does (see `injector_imports`).
    /// `consts` are those of `source`, the text of `file` the entries are
    /// read from. In `imports`, a directive or pipe is left out, and so is a
    /// standalone component that brings in no providers. In `exports`, so
    /// is a component of the module's compilation scope, where it stays
    /// reachable through `imports`. An entry that doesn't resolve stays.
    pub(crate) fn injector_plans<'s>(
        &self,
        file: &Path,
        source: &str,
        class_name: &str,
        consts: &StringConsts<'s>,
        imports: &[Option<InjectorEntry<'s>>],
        exports: &[Option<InjectorEntry<'s>>],
    ) -> InjectorPlans {
        let file = self.inner.set_compiled_source(file, source);
        let inner = &self.inner;
        let module = Decl { file: file.clone(), name: class_name.into() };
        let scope = OnceCell::new();
        // The classes `entry` names, `kept` telling which stay.
        let resolve = |entry: &InjectorEntry<'s>, kept: &dyn Fn(&Flat) -> Option<bool>| {
            let raws = list_refs(entry.expr, consts, &file)?;
            let refs = inner
                .flatten(&raws, None, 0, &Through::default())?
                .iter()
                .map(|flat| {
                    let kept = kept(flat);
                    ResolvedRef {
                        kept,
                        name: kept
                            .filter(|kept| *kept)
                            .and_then(|_| inner.injector_name(flat, &file)),
                        is_mwp: flat.is_mwp,
                        forward: flat.forward,
                    }
                })
                .collect::<Vec<_>>();
            Some(refs)
        };
        let imports = imports
            .iter()
            .map(|entry| {
                let Some(entry) = entry else { return EntryPlan::Keep };
                let refs = resolve(entry, &|flat| match &*flat.declared {
                    Declared::Directive { is_component: false, .. } | Declared::Pipe { .. } => {
                        Some(false)
                    }
                    Declared::Directive { .. } => inner.may_export_providers(&flat.class),
                    Declared::NgModule { .. } => Some(true),
                    Declared::List { .. } | Declared::TypeList(_) => None,
                });
                imports_plan(refs.as_deref(), entry.is_spread)
            })
            .collect();
        let exports = exports
            .iter()
            .map(|entry| {
                let Some(entry) = entry else { return EntryPlan::Keep };
                let refs = resolve(entry, &|flat| match &*flat.declared {
                    Declared::Directive { is_component: false, .. } | Declared::Pipe { .. } => {
                        Some(false)
                    }
                    // Not known without the module's scope.
                    Declared::Directive { .. } => scope
                        .get_or_init(|| inner.compilation_scope(&module))
                        .as_ref()
                        .map(|scope| scope.find(&flat.class.decl).is_none()),
                    Declared::NgModule { .. } => Some(true),
                    Declared::List { .. } | Declared::TypeList(_) => None,
                });
                exports_plan(refs.as_deref())
            })
            .collect();
        InjectorPlans { imports, exports }
    }
}

impl CrossFileAnalyzer {
    /// What a binding `file` imports gives in an NgModule's lists (`source`
    /// is the text of `file`), like ngtsc's `resolveTypeList`: a class, a
    /// `const` list (flattened), or a `ModuleWithProviders` (a method or
    /// function call or a constant), whose NgModule is named through an import of the
    /// file it comes from, as ngtsc names a class it found in another file
    /// (`i1.DepModule`). `None` when it can't be read, or a
    /// `ModuleWithProviders` names no NgModule.
    pub(crate) fn read_imported_ref(
        &self,
        file: &Path,
        source: &str,
        question: &Question<'_>,
    ) -> Option<Answer> {
        let file = self.inner.set_compiled_source(file, source);
        let inner = &self.inner;
        let raw = RawRef {
            file: file.clone(),
            namespace: question.namespace.map(Into::into),
            name: question.name.into(),
            ..RawRef::default()
        };
        // Whether a class may not be defined yet when this file runs.
        let unready = |class: &ClassRef| {
            inner
                .imported_name(class, &file)
                .is_none_or(|name| inner.loads_back(&file, &name, &class.decl))
        };
        let named = |class: &ClassRef| {
            Some(match inner.output_name(class, &file)? {
                ImportedName::Local(name) => NamedClass::Local(name),
                ImportedName::Module { specifier, name } => NamedClass::Module { specifier, name },
            })
        };
        if let Use::Class(target) = question.r#use {
            let class = inner.foreign_class(target)?;
            // Like a name's below, it has to be a class Angular compiles.
            inner.declared(&class.decl)?;
            let unready = unready(&class);
            return Some(Answer::Classes {
                classes: vec![named(&class)?],
                unready,
                forward_ref: false,
            });
        }
        let holder = inner.resolve_ref(&raw, None, 0)?;
        // A `ModuleWithProviders` names an NgModule.
        let ng_module = |module: ClassRef| {
            let Declared::NgModule { .. } = &*inner.declared(&module.decl)? else { return None };
            let unready = unready(&module);
            Some(Answer::Classes { classes: vec![named(&module)?], unready, forward_ref: false })
        };
        // A list, flattened. Its classes are named through the files that
        // declare them, never through the binding, so only their files
        // count for `unready` (ngtsc writes no wrap for them either).
        let list = |holder: &ClassRef, items: &[RawRef]| {
            let mut classes = Vec::new();
            let mut forward_ref = false;
            inner.flatten_list(holder, items, &mut classes, &mut forward_ref, 0)?;
            let unready = classes.iter().any(unready);
            let classes = classes.iter().map(named).collect::<Option<_>>()?;
            Some(Answer::Classes { classes, unready, forward_ref })
        };
        match question.r#use {
            Use::Method(method) => {
                return ng_module(inner.mwp_read(&holder, Some(method), 1).known()?);
            }
            Use::Call => return ng_module(inner.mwp_read(&holder, None, 1).known()?),
            Use::Member(path) => return list(&holder, &inner.member_refs(&holder, path)?),
            Use::Name | Use::Spread | Use::Class(_) => {}
        }
        let (holder, is_alias) = match inner.behind_aliases(&holder) {
            Some(class) => (class, true),
            None => (holder, false),
        };
        let list = |items: &[RawRef]| list(&holder, items);
        match inner.declared(&holder.decl).as_deref() {
            // A spread must be of an array (`read_declared` also gives a
            // list for `const X = A.forRoot()`). A declaration file's
            // `declare const X: [typeof A, typeof B]` is read by its type,
            // like ngtsc's evaluator does.
            Some(Declared::List { refs, is_array: true }) => list(refs),
            Some(Declared::TypeList(items)) => list(items),
            _ if matches!(question.r#use, Use::Spread) => None,
            // A constant holding a `ModuleWithProviders`, or a `forwardRef`.
            Some(Declared::List { refs, .. }) => match inner.mwp_const_module(&holder) {
                Some(module) => ng_module(module),
                None => list(refs),
            },
            None => ng_module(inner.mwp_const_module(&holder)?),
            // A class.
            Some(_) => {
                let unready = unready(&holder);
                Some(match question.namespace {
                    // Read through the binding, so the file it is imported
                    // from (a barrel, say) must not load this one back.
                    None => Answer::AsWritten {
                        class: (is_alias || inner.is_renamed(&file, question.name, &holder.decl))
                            .then(|| named(&holder))
                            .flatten(),
                        unready: unready || inner.binding_loads_back(&file, question.name),
                    },
                    Some(_) => Answer::Classes {
                        classes: vec![named(&holder)?],
                        unready,
                        forward_ref: false,
                    },
                })
            }
        }
    }
}

/// `items` with each class once, where it first appears but as it appears last, as in a `Map` of
/// JavaScript.
fn once_each(items: Vec<ScopeItem>) -> Vec<ScopeItem> {
    let mut places: FxHashMap<Decl, usize> = FxHashMap::default();
    let mut listed: Vec<ScopeItem> = Vec::with_capacity(items.len());
    for item in items {
        match places.entry(item.class.decl.clone()) {
            Entry::Occupied(place) => listed[*place.get()] = item,
            Entry::Vacant(place) => {
                place.insert(listed.len());
                listed.push(item);
            }
        }
    }
    listed
}

/// [`once_each`], the directives before the pipes: ngtsc has a `Map` of each kind for the NgModules
/// it compiles.
fn by_kind(items: Vec<ScopeItem>) -> Vec<ScopeItem> {
    let mut items = once_each(items);
    items.sort_by_key(|item| matches!(item.kind, ScopeKind::Pipe { .. }));
    items
}

impl ScopeItem {
    fn to_class(&self) -> ScopeClass {
        let ClassRef { decl, owner } = &self.class;
        ScopeClass {
            kind: Some(self.kind.clone()),
            declaration: (decl.file.clone(), decl.name.clone()),
            owner: owner.clone(),
            written: self.written.clone(),
            import: None,
        }
    }
}

impl Flat {
    /// The class in a scope of the compiled `file`. `None` for an NgModule.
    fn to_item(&self, file: &str) -> Option<ScopeItem> {
        Some(ScopeItem {
            kind: scope_kind(&self.declared)?,
            written: self.written(file),
            class: self.class.clone(),
        })
    }

    /// How the text of `file` writes the class: the first identifier of it there, from the class
    /// outwards, or else `ns.X` (ngtsc's `Reference.getExpressionIn`).
    fn written(&self, file: &str) -> Option<WrittenName> {
        if self.is_mwp {
            return None;
        }
        let names = || {
            std::iter::once(&self.raw)
                .chain(&self.aliases)
                .filter(|raw| raw.file == file && raw.target.is_none())
        };
        let raw = names().find(|raw| raw.namespace.is_none()).or_else(|| names().next())?;
        Some(WrittenName { namespace: raw.namespace.clone(), name: raw.name.clone(), pos: raw.pos })
    }
}

/// The scope kind of a directive or pipe.
fn scope_kind(declared: &Declared) -> Option<ScopeKind> {
    match declared {
        Declared::Directive { selector, is_component, .. } => {
            Some(ScopeKind::Directive { selector: selector.clone(), is_component: *is_component })
        }
        Declared::Pipe { name, .. } => Some(ScopeKind::Pipe { name: name.clone() }),
        Declared::NgModule { .. } | Declared::List { .. } | Declared::TypeList(_) => None,
    }
}

/// Whether `file` is in a package rather than the workspace.
pub(super) fn in_node_modules(file: &str) -> bool {
    file.contains("node_modules")
        && Path::new(file).components().any(|part| part.as_os_str() == "node_modules")
}

/// Whether `spec` names a module by path rather than by package.
pub(super) fn is_relative(spec: &str) -> bool {
    spec.starts_with('.') || Path::new(spec).is_absolute()
}

impl Inner {
    /// Take `source` as the text of `file`, the file being compiled, in
    /// place of what's on disk. Returns the key it's read by.
    fn set_compiled_source(&self, file: &Path, source: &str) -> String {
        self.set_compiled(file, source, |key| {
            let parsed = Rc::new(self.parse_file(key, source));
            let bindings = parsed.with(|_, program, _| collect_file_exports(program));
            self.parsed.borrow_mut().insert(key.to_string(), parsed);
            bindings
        })
    }

    /// [`Self::set_compiled_source`] for a `file` that is parsed already. It
    /// is parsed again only for what a scope has of its classes.
    fn set_compiled_file(&self, file: CompiledFile<'_, '_>) -> String {
        self.set_compiled(file.path, file.program.source_text, |key| {
            self.parsed.borrow_mut().remove(key);
            collect_file_exports(file.program)
        })
    }

    fn set_compiled(
        &self,
        file: &Path,
        source: &str,
        bindings: impl FnOnce(&str) -> FileExports,
    ) -> String {
        let key = self.modules.real_path(&file.to_string_lossy());
        let file = self.modules.id(&key);
        let is_current = |compiled: &Compiled| compiled.file == file && compiled.source == source;
        if !self.scope.compiled.borrow().as_ref().is_some_and(is_current) {
            let bindings = Arc::new(bindings(&key));
            *self.scope.compiled.borrow_mut() = Some(Compiled {
                file,
                source: source.to_string(),
                bindings,
                loads: OnceCell::new(),
                as_on_disk: OnceCell::new(),
            });
            self.scope.loading.take();
        }
        key
    }

    /// The text of the file being compiled, if that is `file`.
    pub(super) fn compiled_source(&self, file: &str) -> Option<String> {
        let compiled = self.scope.compiled.borrow();
        let compiled = compiled.as_ref()?;
        (compiled.file == self.modules.id(file)).then(|| compiled.source.clone())
    }

    /// Resolve `spec` the way TypeScript does from `from_file`: `.d.ts`
    /// files for packages, `.ts` for `./x.js`.
    pub(super) fn resolve_types(&self, from_file: &str, spec: &str) -> Option<String> {
        let file = self.resolve_types_from(self.modules.id(from_file), spec)?;
        Some(self.modules.path(file))
    }

    /// [`Self::resolve_types`] by the ids of the files.
    pub(super) fn resolve_types_from(&self, from_file: FileId, spec: &str) -> Option<FileId> {
        let file = self.modules.types_from(from_file, spec)?;
        self.resolved_files.borrow_mut().insert(file);
        Some(file)
    }

    /// Whether the class `decl`, which `file` refers to as `name`, can be
    /// read before it exists when `file` runs: whether the file it's
    /// imported from or the one that declares it loads `file` back.
    fn loads_back(&self, file: &str, name: &ImportedName, decl: &Decl) -> bool {
        let loaded = match name {
            ImportedName::Local(_) => None,
            ImportedName::Module { specifier, .. } => self.resolve_types(file, specifier),
        };
        loaded.iter().chain([&decl.file]).any(|from| {
            from != file && self.modules.real_path(from) != file && self.imports_file(from, file)
        })
    }

    /// Whether the file `file` imports `binding` from loads `file` back.
    fn binding_loads_back(&self, file: &str, binding: &str) -> bool {
        let Some(exports) = self.file_exports(file) else { return true };
        let Some(Local::Import { spec, .. }) = exports.locals.get(binding) else { return false };
        self.resolve_types(file, spec).is_none_or(|from| {
            from != file && self.modules.real_path(&from) != file && self.imports_file(&from, file)
        })
    }

    /// Whether `file` imports the class `decl` as `binding` by another name than its own: a
    /// default export, or `export { A as B }`.
    fn is_renamed(&self, file: &str, binding: &str, decl: &Decl) -> bool {
        self.file_exports(file).is_some_and(|exports| {
            matches!(exports.locals.get(binding), Some(Local::Import { imported: Some(name), .. })
                if *name != decl.name)
        })
    }

    /// Whether loading the workspace file `from` loads `target`, the file
    /// being compiled: whether it imports or re-exports it, directly or
    /// through other workspace files.
    fn imports_file(&self, from: &str, target: &str) -> bool {
        let modules = &self.modules;
        let loads = |file: FileId| match &*self.scope.compiled.borrow() {
            Some(compiled) if compiled.file == file => {
                let loads = || modules.resolve_loads(file, &compiled.bindings);
                Some(Arc::clone(compiled.loads.get_or_init(loads)))
            }
            _ => modules.loads_of(file),
        };
        let mut read = self.resolved_files.borrow_mut();
        let mut loading = self.scope.loading.borrow_mut();
        modules.loads(modules.id(from), modules.id(target), &loads, &mut loading, &mut read)
    }

    /// Whether `target`, the file being compiled, would be in a cycle of ngtsc's import graph if
    /// it imported `from` (`CycleAnalyzer.wouldCreateCycle`).
    fn import_closes_cycle(&self, from: &str, target: &str) -> bool {
        let modules = &self.modules;
        let imports = |file: FileId| {
            let exports = self.exports_of(file)?;
            let imports = exports.loads.iter().filter(|load| load.is_in_graph);
            let imported = imports.filter_map(|load| modules.types_from(file, &load.spec));
            // `ImportGraph` records no import of a declaration file.
            Some(imported.filter(|file| !modules.is_declaration(*file)).collect())
        };
        let mut read = FileSet::default();
        let is_cycle = modules.loads(
            modules.id(from),
            modules.id(target),
            &imports,
            &mut Loading::default(),
            &mut read,
        );
        self.resolved_files.borrow_mut().extend(&read);
        is_cycle
    }

    /// The exports and top-level bindings of `file`.
    fn file_exports(&self, file: &str) -> Option<Bindings> {
        self.exports_of(self.modules.id(file))
    }

    /// [`Self::file_exports`] by the id of the file.
    fn exports_of(&self, file: FileId) -> Option<Bindings> {
        self.exports_for(file, |_| false)
    }

    /// [`Self::exports_of`], with `is_read_next` as in [`Self::facts`].
    fn exports_for(
        &self,
        file: FileId,
        is_read_next: impl FnOnce(&FileFacts) -> bool,
    ) -> Option<Bindings> {
        if let Some(compiled) = &*self.scope.compiled.borrow()
            && compiled.file == file
        {
            return Some(Bindings::Compiled(Arc::clone(&compiled.bindings)));
        }
        self.facts(file, is_read_next).map(Bindings::OnDisk)
    }

    /// The declaration `file` exports as `name`, following re-exports.
    fn find_export(&self, file: &str, name: &str) -> Option<Decl> {
        let key = (file.to_string(), name.to_string());
        if let Some(found) = self.scope.found_exports.borrow().get(&key) {
            return found.clone();
        }
        let found = self.search_export(self.modules.id(file), name, 0, &mut Searched::default());
        self.scope.found_exports.borrow_mut().insert(key, found.clone());
        found
    }

    /// The declaration (file and top-level name) that `path` names in the
    /// module `file`: `path[0]` is an export of it; each name before the
    /// last is a namespace export (`export * as ns`, or an `import * as`
    /// binding the file exports), which the next name is read off. As
    /// TypeScript resolves `ns.Base`, `m.ns.Base`.
    pub(super) fn find_export_path(&self, file: &str, path: &[String]) -> Option<(String, String)> {
        let (last, namespaces) = path.split_last()?;
        let mut module = file.to_string();
        for name in namespaces {
            module = self.namespace_export(&module, name, 0, &mut FxHashSet::default())?;
        }
        self.find_export(&module, last).map(|decl| (decl.file, decl.name))
    }

    /// The module that `file` exports as the namespace `name`, following
    /// named re-exports and `export *` like [`Self::search_export`].
    fn namespace_export(
        &self,
        file: &str,
        name: &str,
        depth: u16,
        seen: &mut FxHashSet<(String, String)>,
    ) -> Option<String> {
        if depth > MAX_EXPORT_CHAIN || !seen.insert((file.to_string(), name.to_string())) {
            return None;
        }
        let exports = self.file_exports(file)?;
        if let Some(spec) = exports.namespaces.get(name) {
            return self.resolve_types(file, spec);
        }
        match exports.named.get(name) {
            Some(Export::Local(local)) => match exports.locals.get(local)? {
                Local::Declared => None,
                Local::Import { spec, imported: None } => self.resolve_types(file, spec),
                Local::Import { spec, imported: Some(imported) } => self.namespace_export(
                    &self.resolve_types(file, spec)?,
                    imported,
                    depth + 1,
                    seen,
                ),
            },
            Some(Export::From { spec, name }) => {
                self.namespace_export(&self.resolve_types(file, spec)?, name, depth + 1, seen)
            }
            None if name == "default" => None,
            None => exports.stars.iter().find_map(|spec| {
                self.namespace_export(&self.resolve_types(file, spec)?, name, depth + 1, seen)
            }),
        }
    }

    /// [`Self::find_export`], looking at each `(file, name)` once, as
    /// TypeScript does: an `export *` cycle ends, and no path is followed
    /// twice.
    fn search_export(
        &self,
        file: FileId,
        name: &str,
        depth: u16,
        seen: &mut Searched,
    ) -> Option<Decl> {
        if depth > MAX_EXPORT_CHAIN || !seen.insert(file, &[name]) {
            return None;
        }
        // What the class says of itself is mostly read next, or another class next to it.
        let exports = self.exports_for(file, |facts| facts.bindings.has_declarations())?;
        match exports.named.get(name) {
            Some(Export::Local(local)) => match exports.locals.get(local)? {
                Local::Declared => {
                    Some(Decl { file: self.modules.path(file), name: local.clone() })
                }
                Local::Import { spec, imported: Some(imported) } => {
                    let file = self.resolve_types_from(file, spec)?;
                    self.search_export(file, imported, depth + 1, seen)
                }
                Local::Import { imported: None, .. } => None,
            },
            Some(Export::From { spec, name }) => {
                self.search_export(self.resolve_types_from(file, spec)?, name, depth + 1, seen)
            }
            None if name == "default" => None,
            None => exports.stars.iter().find_map(|spec| {
                self.search_export(self.resolve_types_from(file, spec)?, name, depth + 1, seen)
            }),
        }
    }

    /// The class `raw` names, reached through the module `owner` names.
    fn resolve_ref(&self, raw: &RawRef, owner: Option<&str>, depth: u16) -> Option<ClassRef> {
        if depth > MAX_EXPORT_CHAIN {
            return None;
        }
        if let Some(target) = &raw.target {
            let mut class = self.foreign_class(target)?;
            class.owner = class.owner.or_else(|| owner.map(Into::into));
            return Some(class);
        }
        let exports = self.file_exports(&raw.file)?;
        let binding = raw.namespace.as_deref().unwrap_or(&raw.name);
        let (decl, owner) = match (exports.locals.get(binding)?, &raw.namespace) {
            (Local::Declared, None) => {
                (Decl { file: raw.file.clone(), name: raw.name.clone() }, owner.map(Into::into))
            }
            (Local::Import { spec, imported }, namespace) => {
                let name = match (imported, namespace) {
                    (Some(imported), None) => imported.as_str(),
                    (None, Some(_)) => raw.name.as_str(),
                    _ => return None,
                };
                let decl = self.find_export(&self.resolve_types(&raw.file, spec)?, name)?;
                let owner =
                    if is_relative(spec) { owner.map(Into::into) } else { Some(spec.clone()) };
                (decl, owner)
            }
            (Local::Declared, Some(_)) => return None,
        };
        let class = ClassRef { decl, owner };
        match &raw.method {
            None => Some(class),
            Some(method) => self.mwp_read(&class, Some(method), depth + 1).known(),
        }
    }

    /// What `holder.method(...)`, or `holder(...)` without a method, gives:
    /// the NgModule of the `ModuleWithProviders` it returns, read in ngtsc's
    /// order (see `static_method_ng_module`), following a call it returns.
    fn mwp_read(&self, holder: &ClassRef, method: Option<&str>, depth: u16) -> MwpRead<ClassRef> {
        enum Found {
            Module(RawRef),
            Call { holder: RawRef, method: String, fallback: MwpRead<RawRef> },
            Dynamic,
        }
        if depth > MAX_EXPORT_CHAIN {
            return MwpRead::Unknown;
        }
        let file = &holder.decl.file;
        let found = self.parsed_file(file).and_then(|parsed| {
            parsed.with(|_, program, _| {
                let name = &holder.decl.name;
                let module = match method {
                    Some(method) => static_method_ng_module(find_class(program, name)?, method)?,
                    None => function_ng_module(top_level_function(program, name)?)?,
                };
                Some(match module {
                    MwpModule::Value(value) => Found::Module(value_ref(value, file)?),
                    MwpModule::Type(name) => Found::Module(type_name_ref(file, name)?),
                    MwpModule::Dynamic => Found::Dynamic,
                    MwpModule::Call { namespace, class, method, fallback } => Found::Call {
                        holder: RawRef {
                            file: file.clone(),
                            namespace: namespace.map(Into::into),
                            name: class.into(),
                            ..RawRef::default()
                        },
                        method: method.into(),
                        fallback: match fallback {
                            Some(MwpType::Module(name)) => {
                                type_name_ref(file, name).map_or(MwpRead::Unknown, MwpRead::Known)
                            }
                            Some(MwpType::Dynamic) => MwpRead::Dynamic,
                            None => MwpRead::Unknown,
                        },
                    },
                })
            })
        });
        let owner = holder.owner.as_deref();
        let resolve = |raw: &RawRef| {
            self.resolve_ref(raw, owner, depth + 1).map_or(MwpRead::Unknown, MwpRead::Known)
        };
        match found {
            // `const Y = X; Y.method()`
            None => match self.behind_aliases(holder) {
                Some(holder) => self.mwp_read(&holder, method, depth + 1),
                None => MwpRead::Unknown,
            },
            Some(Found::Module(raw)) => resolve(&raw),
            Some(Found::Dynamic) => MwpRead::Dynamic,
            Some(Found::Call { holder, method, fallback }) => {
                let MwpRead::Known(holder) = resolve(&holder) else { return MwpRead::Unknown };
                match self.mwp_read(&holder, Some(&method), depth + 1) {
                    MwpRead::Dynamic => match fallback {
                        MwpRead::Known(raw) => resolve(&raw),
                        MwpRead::Dynamic => MwpRead::Dynamic,
                        MwpRead::Unknown => MwpRead::Unknown,
                    },
                    read => read,
                }
            }
        }
    }

    /// The references in the member `path` (`a.b`) of the object the
    /// variable `decl` holds.
    fn member_refs(&self, object: &ClassRef, path: &[&str]) -> Option<Vec<RawRef>> {
        let decl = &object.decl;
        self.parsed_file(&decl.file)?.with(|_, program, consts| {
            let init = top_level_const_init(program, &decl.name)?;
            evaluated_refs(init, path, consts, &decl.file, Around::default())
        })
    }

    /// What `name` stands for when it is a constant with another name of it (`const X = A`), also
    /// in a declaration file (`declare const X: typeof A`), through all of them.
    fn behind_aliases(&self, name: &ClassRef) -> Option<ClassRef> {
        let mut found = None;
        for _ in 0..=MAX_EXPORT_CHAIN {
            let name = found.as_ref().unwrap_or(name);
            match self.declared(&name.decl).as_deref() {
                Some(Declared::List { refs, is_array: false }) => match refs.as_slice() {
                    [raw] if !raw.is_mwp && !raw.forward.is_forward() && raw.method.is_none() => {
                        found = Some(self.resolve_ref(raw, name.owner.as_deref(), 0)?);
                    }
                    _ => return found,
                },
                _ => return found,
            }
        }
        None
    }

    /// The NgModule the top-level `const` `decl` holds a
    /// `ModuleWithProviders` of: `Class.method(...)` or `{ ngModule: T }`.
    fn mwp_const_module(&self, decl: &ClassRef) -> Option<ClassRef> {
        let file = &decl.decl.file;
        let (raw, method) = self.parsed_file(file)?.with(|_, program, _| {
            match module_with_providers_init(top_level_const_init(program, &decl.decl.name)?)? {
                MwpInit::Call { namespace, class, method } => Some((
                    RawRef {
                        file: file.clone(),
                        namespace: namespace.map(Into::into),
                        name: class.into(),
                        ..RawRef::default()
                    },
                    Some(method.to_string()),
                )),
                MwpInit::Module(value) => Some((value_ref(value, file)?, None)),
            }
        })?;
        let class = self.resolve_ref(&raw, decl.owner.as_deref(), 1)?;
        match method {
            Some(method) => self.mwp_read(&class, Some(&method), 1).known(),
            None => Some(class),
        }
    }

    /// The classes of the `const` list `list` (its `items`), flattened, each
    /// `ModuleWithProviders` as its NgModule. `forward_ref` is set when a
    /// list writes a `forwardRef`.
    fn flatten_list(
        &self,
        list: &ClassRef,
        items: &[RawRef],
        out: &mut Vec<ClassRef>,
        forward_ref: &mut bool,
        depth: u16,
    ) -> Option<()> {
        if depth > MAX_EXPORT_CHAIN || !self.scope.flattening.borrow_mut().insert(list.decl.clone())
        {
            return None;
        }
        *forward_ref |= items.iter().any(|raw| raw.forward.is_forward());
        let read = items.iter().try_for_each(|raw| {
            let class = self.resolve_ref(raw, list.owner.as_deref(), 0)?;
            match &*self.declared(&class.decl)? {
                // A declaration file writes a list as a tuple type, which
                // ngtsc's evaluator reads too.
                Declared::List { refs: items, .. } | Declared::TypeList(items)
                    if raw.method.is_none() =>
                {
                    self.flatten_list(&class, items, out, forward_ref, depth + 1)
                }
                Declared::NgModule { .. } => {
                    out.push(class);
                    Some(())
                }
                Declared::TypeList(_) => None,
                _ if raw.method.is_some() => None,
                _ => {
                    out.push(class);
                    Some(())
                }
            }
        });
        self.scope.flattening.borrow_mut().remove(&list.decl);
        read
    }

    /// What the declaration `decl` is to a module scope.
    fn declared(&self, decl: &Decl) -> Option<Arc<Declared>> {
        self.declared_by(decl, || {
            self.parsed_file(&decl.file)?
                .with(|_, program, consts| read_declared(program, consts, decl))
        })
    }

    /// [`Self::declared`], from what `read` gives when it isn't known.
    fn declared_by(
        &self,
        decl: &Decl,
        read: impl FnOnce() -> Option<Declared>,
    ) -> Option<Arc<Declared>> {
        if let Some(declared) = self.scope.declared.borrow().get(decl) {
            return declared.clone();
        }
        let file = self.modules.id(&decl.file);
        let on_disk =
            |known: &Arc<ReadDeclaration>| self.is_on_disk(file, &known.values, &known.read);
        let known = self.modules.declaration_of(file, &decl.name).filter(on_disk);
        let declaration = known.unwrap_or_else(|| {
            let (declared, values, read) = self.recorded(read);
            let declaration =
                Arc::new(ReadDeclaration { declared: declared.map(Arc::new), values, read });
            // A file that nests too deep for this thread was not read.
            if on_disk(&declaration) && !crate::parser::is_depth_limit_reached() {
                self.modules.add_declaration(file, &decl.name, &declaration);
            }
            declaration
        });
        self.value_dependencies.borrow_mut().extend(&declaration.values);
        self.resolved_files.borrow_mut().extend(&declaration.read);
        let declared = declaration.declared.clone();
        self.scope.declared.borrow_mut().insert(decl.clone(), declared.clone());
        declared
    }

    /// What `find` gives, and the files read for it.
    pub(super) fn recorded<T>(&self, find: impl FnOnce() -> T) -> (T, FileSet, FileSet) {
        let values = self.value_dependencies.take();
        let read = self.resolved_files.take();
        let found = find();
        (found, self.value_dependencies.replace(values), self.resolved_files.replace(read))
    }

    /// Whether what was read of `file`, with the files `values` and `read`, was read without the
    /// text of the file being compiled, which can differ from what is on disk.
    pub(super) fn is_on_disk(&self, file: FileId, values: &FileSet, read: &FileSet) -> bool {
        self.scope.compiled.borrow().as_ref().is_none_or(|compiled| {
            compiled.file != file
                && !read.contains(compiled.file)
                && !values.contains(compiled.file)
        })
    }

    /// How the decorator of the `component` writes `imports`.
    fn imports_text(&self, component: &Decl) -> Option<String> {
        self.parsed_file(&component.file)?.with(|_, program, consts| {
            let class = find_class(program, &component.name)?;
            let (config, _) = angular_decorator_config(class, consts)?;
            let imports = config_property(config?, "imports")?;
            Some(imports.span().source_text(program.source_text).to_string())
        })
    }

    /// The names a template knows the inputs and outputs of the directive `decl` by.
    fn bindings(&self, decl: &Decl) -> Arc<DirectiveBindings> {
        let file = self.modules.id(&decl.file);
        let on_disk = |known: &Arc<ReadBindings>| self.is_on_disk(file, &known.values, &known.read);
        let known = self.modules.bindings_of(file, &decl.name).filter(on_disk);
        let found = known.unwrap_or_else(|| {
            let (bindings, values, read) = self.recorded(|| {
                self.parsed_file(&decl.file)?.with(|allocator, program, consts| {
                    read_bindings(allocator, program, consts, &decl.name)
                })
            });
            let bindings = Arc::new(bindings.unwrap_or_default());
            let found = Arc::new(ReadBindings { bindings, values, read });
            if on_disk(&found) && !crate::parser::is_depth_limit_reached() {
                self.modules.add_bindings(file, &decl.name, &found);
            }
            found
        });
        self.value_dependencies.borrow_mut().extend(&found.values);
        self.resolved_files.borrow_mut().extend(&found.read);
        Arc::clone(&found.bindings)
    }

    /// The classes `refs` name, with `const` lists flattened, each with the reference that names
    /// it. `through` is what `refs` are read through.
    fn flatten(
        &self,
        refs: &[RawRef],
        owner: Option<&str>,
        depth: u16,
        through: &Through,
    ) -> Option<Vec<Flat>> {
        if depth > MAX_EXPORT_CHAIN {
            return None;
        }
        let mut out = Vec::new();
        for raw in refs {
            let class = self.resolve_ref(raw, owner, 0)?;
            let declared = self.declared(&class.decl)?;
            let forward = through.forward.max(raw.forward);
            // What has the value of a `forwardRef` is no name of the class at runtime.
            let aliases = if raw.forward.is_forward() { &[][..] } else { &through.aliases };
            let Some((items, is_array)) = declared.list() else {
                out.push(Flat {
                    raw: raw.clone(),
                    class,
                    declared,
                    is_mwp: raw.is_mwp || raw.method.is_some(),
                    forward,
                    aliases: aliases.to_vec(),
                });
                continue;
            };
            if !self.scope.flattening.borrow_mut().insert(class.decl.clone()) {
                return None;
            }
            let aliases = if is_array {
                Vec::new()
            } else {
                std::iter::once(raw).chain(aliases).cloned().collect()
            };
            let forward = if is_array { forward.in_list() } else { forward };
            let through = Through { forward, aliases };
            let items = self.flatten(items, class.owner.as_deref(), depth + 1, &through);
            self.scope.flattening.borrow_mut().remove(&class.decl);
            out.extend(items?);
        }
        Some(out)
    }

    /// Whether the class may bring providers into an NgModule's injector,
    /// like ngtsc's `mayExportProviders`: whether it reaches an NgModule
    /// with providers through the `imports` of standalone components and
    /// NgModules. A component's own providers don't count, and the
    /// providers of a `ModuleWithProviders` an NgModule imports aren't read
    /// either: its NgModule is. `None` when a class it reaches can't be
    /// read and none is known to bring in providers.
    fn may_export_providers(&self, class: &ClassRef) -> Option<bool> {
        // ngtsc stops at a class it is already looking at, so from the top
        // this is whether such a class can be reached.
        let mut seen = FxHashSet::default();
        let mut pending = vec![class.clone()];
        let mut unknown = false;
        while let Some(class) = pending.pop() {
            if !seen.insert(class.decl.clone()) {
                continue;
            }
            let Some(declared) = self.declared(&class.decl) else {
                unknown = true;
                continue;
            };
            let imports = match &*declared {
                Declared::Directive { is_component: false, .. } | Declared::Pipe { .. } => continue,
                Declared::Directive { imports: CmpImports::Read(imports), .. }
                | Declared::NgModule { may_declare_providers: false, imports, .. } => imports,
                Declared::Directive { imports: CmpImports::Providers, .. }
                | Declared::NgModule { .. } => return Some(true),
                Declared::Directive { imports: CmpImports::Unknown, .. }
                | Declared::List { .. }
                | Declared::TypeList(_) => {
                    unknown = true;
                    continue;
                }
            };
            let Some(flat) = self.flatten(imports, class.owner.as_deref(), 0, &Through::default())
            else {
                unknown = true;
                continue;
            };
            pending.extend(flat.into_iter().map(|flat| flat.class));
        }
        (!unknown).then_some(false)
    }

    /// How the compiled `file` writes the class `flat` names, by itself,
    /// like ngtsc's `ReferenceEmitter`: the identifier `file` wrote for it,
    /// else its name when `file` declares it, else an import of it.
    fn injector_name(&self, flat: &Flat, file: &str) -> Option<ImportedName> {
        if let Some(WrittenName { namespace: None, name, .. }) = flat.written(file) {
            return Some(ImportedName::Local(name));
        }
        let class = &flat.class;
        // A class reached through a package is imported from it, or not at
        // all (ngtsc: "Unable to import class").
        if let Some(specifier) = class.owner.as_ref().filter(|_| class.decl.file != file) {
            let entry = self.resolve_types(file, specifier)?;
            let name = self.export_name(&entry, &class.decl)?;
            return Some(ImportedName::Module { specifier: specifier.clone(), name });
        }
        self.output_name(class, file)
    }

    /// [`Self::imported_name`] for a reference this file's output adds:
    /// `None` for a relative path into `node_modules`. ngtsc writes one for a
    /// package class reached through a relative `export *`, but it may not
    /// resolve (a package's typings and code sit in different files) and,
    /// under a dev server, loads a second copy of the package.
    fn output_name(&self, class: &ClassRef, file: &str) -> Option<ImportedName> {
        let name = self.imported_name(class, file)?;
        let into_package = matches!(&name, ImportedName::Module { specifier, .. }
            if is_relative(specifier) && in_node_modules(&class.decl.file));
        (!into_package).then_some(name)
    }

    /// The compilation scope of the NgModule `module` of the compiled file: what the NgModules it
    /// imports export, the standalone classes it imports, then its declarations (ngtsc's
    /// `LocalModuleScopeRegistry`). `None` when part of it can't be read statically.
    fn compilation_scope(&self, module: &Decl) -> Option<Rc<CompilationScope>> {
        if let Some(scope) = self.scope.compilation.borrow().get(module) {
            return scope.clone();
        }
        let scope = (|| {
            let declared = self.declared(module)?;
            let Declared::NgModule { declarations, imports, .. } = &*declared else { return None };
            let mut items = Vec::new();
            for flat in self.flatten(imports, None, 0, &Through::default())? {
                match &*flat.declared {
                    Declared::NgModule { exports, .. } => {
                        items.extend(self.exported_scope(&flat.class, exports)?.iter().cloned());
                    }
                    _ => {
                        let mut item = flat.to_item(&module.file)?;
                        // ngtsc has the reference to a class that it compiles from the class
                        // itself, not from `imports`.
                        if !is_declaration_file(Path::new(&item.class.decl.file)) {
                            item.written = None;
                        }
                        items.push(item);
                    }
                }
            }
            let mut components = Vec::new();
            for flat in self.flatten(declarations, None, 0, &Through::default())? {
                let item = flat.to_item(&module.file)?;
                if matches!(item.kind, ScopeKind::Directive { is_component: true, .. }) {
                    components.push(item.class.clone());
                }
                items.push(item);
            }
            Some(Rc::new(CompilationScope { items: by_kind(items), components }))
        })();
        self.scope.compilation.borrow_mut().insert(module.clone(), scope.clone());
        scope
    }

    /// The NgModule of the compiled file that declares the `component` of it.
    fn declaring_module(&self, component: &Decl) -> Option<Decl> {
        let file = &component.file;
        let mut modules = self.scope.declaring_modules.borrow_mut();
        let modules = modules.get_or_insert_with(|| {
            let names = self.parsed_file(file).map_or_else(Vec::new, |parsed| {
                parsed.with(|_, program, consts| {
                    top_level_classes(program)
                        .filter(|class| {
                            find_angular_class_decorator(&class.decorators, "NgModule", consts)
                                .is_some()
                        })
                        .filter_map(|class| Some(class.id.as_ref()?.name.to_string()))
                        .collect()
                })
            });
            let mut declaring = FxHashMap::default();
            for name in names {
                let module = Decl { file: file.clone(), name };
                let Some(scope) = self.compilation_scope(&module) else { continue };
                for component in &scope.components {
                    declaring.entry(component.decl.clone()).or_insert_with(|| module.clone());
                }
            }
            declaring
        });
        modules.get(component).cloned()
    }

    /// The directives and pipes the NgModule `module` exports, with those of
    /// the modules it exports.
    fn exported_scope(&self, module: &ClassRef, exports: &[RawRef]) -> Option<Rc<[ScopeItem]>> {
        let key = (module.decl.clone(), module.owner.clone());
        if let Some(scope) = self.scope.exported.borrow().get(&key) {
            return scope.clone();
        }
        if !self.scope.visiting.borrow_mut().insert(module.decl.clone()) {
            return None;
        }
        let compiled = self.compiled_file();
        let scope = self.within_stack(|| {
            // ngtsc has the reference to a class from the `declarations` or `imports` that list
            // it.
            let listed = (module.decl.file == compiled)
                .then(|| self.compilation_scope(&module.decl))
                .flatten();
            let mut scope = Vec::new();
            for flat in self.flatten(exports, module.owner.as_deref(), 0, &Through::default())? {
                match &*flat.declared {
                    Declared::NgModule { exports, .. } => {
                        scope.extend(self.exported_scope(&flat.class, exports)?.iter().cloned());
                    }
                    _ => {
                        let mut item = flat.to_item(&compiled)?;
                        if let Some(listed) = &listed
                            && let Some(listed) = listed.find(&item.class.decl)
                        {
                            item.written.clone_from(&listed.written);
                        }
                        scope.push(item);
                    }
                }
            }
            let in_order = if is_declaration_file(Path::new(&module.decl.file)) {
                once_each(scope)
            } else {
                by_kind(scope)
            };
            Some(Rc::from(in_order))
        });
        self.scope.visiting.borrow_mut().remove(&module.decl);
        self.scope.exported.borrow_mut().insert(key, scope.clone());
        scope
    }

    /// The path of the file being compiled, once a query named it.
    fn compiled_file(&self) -> String {
        let compiled = self.scope.compiled.borrow();
        compiled.as_ref().map_or_else(String::new, |compiled| self.modules.path(compiled.file))
    }

    /// `items` named for the compiled `file`.
    fn named_entries(&self, items: &[ScopeItem], file: &str) -> Option<Vec<ScopeEntry>> {
        items
            .iter()
            .map(|item| {
                let name = self.imported_name(&item.class, file)?;
                Some(ScopeEntry { name, kind: item.kind.clone() })
            })
            .collect()
    }

    /// [`Self::imported_name`] of the class `target`, for the file `from`
    /// whose text is `source`.
    pub(super) fn foreign_name(
        &self,
        target: &ForeignRef,
        from: &Path,
        source: &str,
    ) -> Option<ImportedName> {
        let file = self.set_compiled_source(from, source);
        self.imported_name(&self.foreign_class(target)?, &file)
    }

    /// The class `target` is.
    fn foreign_class(&self, target: &ForeignRef) -> Option<ClassRef> {
        let [name] = target.path.as_slice() else { return None };
        // As the file being compiled is written here, and with it what that imports: the resolver
        // keeps the spelling of the directory it starts from (a Windows 8.3 short name, another
        // case), and the evaluator starts from the path the caller passed.
        let file = self.modules.real_path(&target.file);
        let decl = match name.as_str() {
            "default" => self.find_export(&file, name)?,
            _ => Decl { file, name: name.clone() },
        };
        Some(ClassRef { decl, owner: target.owner.clone() })
    }

    /// How the compiled `file` names `class`: by its name when `file`
    /// declares it, else by its export from the module it was imported
    /// through, or from its own file by a relative path (ngtsc's
    /// `AbsoluteModuleStrategy` and `RelativePathStrategy`).
    fn imported_name(&self, class: &ClassRef, file: &str) -> Option<ImportedName> {
        if class.decl.file == file {
            return (class.decl.name != "default")
                .then(|| ImportedName::Local(class.decl.name.clone()));
        }
        if let Some(specifier) = &class.owner {
            let name = self
                .resolve_types(file, specifier)
                .and_then(|entry| self.export_name(&entry, &class.decl));
            if let Some(name) = name {
                return Some(ImportedName::Module { specifier: specifier.clone(), name });
            }
            // A workspace library's source, by path, when its entry point
            // doesn't export the class.
            if in_node_modules(&class.decl.file) {
                return None;
            }
        }
        let name = self.export_name(&class.decl.file, &class.decl)?;
        // The file's own import of that file, as it's written
        // (`./dep.js`), else a relative path like ngtsc's.
        let imported = self
            .file_exports(file)?
            .import_specs
            .iter()
            .find(|spec| {
                is_relative(spec)
                    && self.resolve_types(file, spec).as_ref() == Some(&class.decl.file)
            })
            .cloned();
        if let Some(specifier) = imported {
            return Some(ImportedName::Module { specifier, name });
        }
        let from_dir = Path::new(file).parent()?;
        let specifier = self.make_relative_path(from_dir, Path::new(&class.decl.file))?;
        // The JavaScript file TypeScript writes for it: `./a.mts` is loaded
        // as `./a.mjs`.
        let specifier = [
            (".d.mts", ".mjs"),
            (".mts", ".mjs"),
            (".d.cts", ".cjs"),
            (".cts", ".cjs"),
            (".d", ""),
        ]
        .iter()
        .find_map(|(ts, js)| specifier.strip_suffix(ts).map(|path| format!("{path}{js}")))
        .unwrap_or(specifier);
        Some(ImportedName::Module { specifier, name })
    }

    /// The name the module `file` exports `decl` by, preferring the
    /// declaration's own name, like ngtsc's `AbsoluteModuleStrategy`.
    fn export_name(&self, file: &str, decl: &Decl) -> Option<String> {
        // Its own name, mostly, for which the other exports needn't be read.
        if self.find_export(file, &decl.name).as_ref() == Some(decl) {
            return Some(decl.name.clone());
        }
        let id = self.modules.id(file);
        let cached = self.scope.export_names.borrow().get(&id).cloned();
        if let Some(found) = cached {
            return found.names.get(decl).cloned();
        }
        // The modules know those of the files on disk.
        let on_disk = self.modules.export_names(id);
        let found = if self.compiled_as_on_disk(&on_disk.read, id) {
            self.resolved_files.borrow_mut().extend(&on_disk.read);
            on_disk
        } else {
            Arc::new(ExportNames { names: self.read_export_names(file), ..ExportNames::default() })
        };
        let name = found.names.get(decl).cloned();
        self.scope.export_names.borrow_mut().insert(id, found);
        name
    }

    /// Whether the file being compiled is none of `files` and not `file`, or
    /// has the same exports and top-level bindings as on disk.
    fn compiled_as_on_disk(&self, files: &FileSet, file: FileId) -> bool {
        let compiled = self.scope.compiled.borrow();
        let Some(compiled) = &*compiled else { return true };
        if compiled.file != file && !files.contains(compiled.file) {
            return true;
        }
        *compiled.as_on_disk.get_or_init(|| {
            let on_disk = self.modules.facts(compiled.file);
            on_disk.is_some_and(|facts| facts.bindings == *compiled.bindings)
        })
    }

    /// The name `file` exports each declaration by.
    fn read_export_names(&self, file: &str) -> FxHashMap<Decl, String> {
        let mut all = Vec::new();
        self.all_export_names(file, &mut FxHashSet::default(), &mut all, 0);
        let mut names: FxHashMap<Decl, String> = FxHashMap::default();
        for name in all {
            let Some(found) = self.find_export(file, &name) else { continue };
            let found = self.aliased(&found).unwrap_or(found);
            if found.name == name || !names.contains_key(&found) {
                names.insert(found, name);
            }
        }
        names
    }

    /// The declaration that `decl` stands for when it is an alias (`import X = ns.A`), else itself,
    /// as TypeScript has it in the exports of a module. `None` when the alias can't be followed.
    fn aliased(&self, decl: &Decl) -> Option<Decl> {
        let (mut file, mut path) = (decl.file.clone(), vec![decl.name.clone()]);
        for _ in 0..=MAX_EXPORT_CHAIN {
            let exports = self.file_exports(&file)?;
            let name = path.first()?;
            if let Some(alias) = exports.aliases.get(name) {
                path.splice(..1, alias.iter().cloned());
                continue;
            }
            let (spec, imported) = match exports.locals.get(name)? {
                Local::Import { spec, imported } => (spec, imported),
                Local::Declared if path.len() == 1 => {
                    return Some(Decl { file, name: path.remove(0) });
                }
                // `NS.A` of a namespace of the file
                Local::Declared => return None,
            };
            path.splice(..1, imported.iter().cloned());
            if path.is_empty() {
                // A whole module, which is no class
                return Some(decl.clone());
            }
            let (found, name) = self.find_export_path(&self.resolve_types(&file, spec)?, &path)?;
            (file, path) = (found, vec![name]);
        }
        None
    }

    /// [`ExportNames`] of `file` as it is on disk.
    pub(super) fn export_names_on_disk(&self, file: &str) -> ExportNames {
        ExportNames { names: self.read_export_names(file), read: self.resolved_files.take() }
    }

    /// Every name `file` exports, with those of its `export *` modules.
    fn all_export_names(
        &self,
        file: &str,
        visited: &mut FxHashSet<String>,
        out: &mut Vec<String>,
        depth: u16,
    ) {
        if depth > MAX_EXPORT_CHAIN || !visited.insert(file.to_string()) {
            return;
        }
        let Some(exports) = self.file_exports(file) else { return };
        out.extend(exports.names.iter().cloned());
        for spec in &exports.stars {
            if let Some(target) = self.resolve_types(file, spec) {
                let start = out.len();
                self.all_export_names(&target, visited, out, depth + 1);
                // `export *` leaves out `default`.
                let mut index = start;
                while index < out.len() {
                    if out[index] == "default" {
                        out.remove(index);
                    } else {
                        index += 1;
                    }
                }
            }
        }
    }
}

/// The exports and top-level bindings of `program`. Type-only ones are left
/// out: no scope names an interface.
pub(super) fn collect_file_exports(program: &Program<'_>) -> FileExports {
    let exports_all = crate::util::exports_every_declaration(program);
    let mut exports = FileExports::default();
    let export = |exports: &mut FileExports, name: &str, how: Export| {
        if !exports.named.contains_key(name) {
            exports.names.push(name.to_string());
            exports.named.insert(name.to_string(), how);
        }
    };
    let declare = |exports: &mut FileExports, declaration: &Declaration<'_>| -> Vec<String> {
        let mut names = Vec::new();
        match declaration {
            Declaration::ClassDeclaration(class) => {
                if let Some(id) = &class.id {
                    names.push(id.name.into_string());
                }
            }
            Declaration::VariableDeclaration(vars) => {
                for var in &vars.declarations {
                    for id in var.id.get_binding_identifiers() {
                        names.push(id.name.into_string());
                    }
                }
            }
            Declaration::FunctionDeclaration(function) => {
                names.extend(function.id.as_ref().map(|id| id.name.into_string()));
            }
            // `import X = ns.A`
            Declaration::TSImportEqualsDeclaration(alias)
                if !alias.import_kind.is_type() && !alias.module_reference.is_external() =>
            {
                let name = alias.id.name.into_string();
                if let Some(path) = alias_path(alias) {
                    exports.aliases.insert(name.clone(), path);
                }
                names.push(name);
            }
            _ => {}
        }
        for name in &names {
            exports.locals.insert(name.clone(), Local::Declared);
        }
        names
    };
    for stmt in &program.body {
        match stmt {
            Statement::ImportDeclaration(import) => {
                let Some(spec) = import.source.value.as_str() else { continue };
                exports.import_specs.push(spec.to_string());
                // `import { type A }` is erased; `import {} from` and
                // `import 'x'` load the module.
                let is_empty = import.specifiers.as_ref().is_some_and(|names| names.is_empty());
                let types_only = import.import_kind.is_type()
                    || !is_empty
                        && import.specifiers.as_ref().is_some_and(|specifiers| {
                            specifiers.iter().all(|specifier| {
                                matches!(specifier, ImportDeclarationSpecifier::ImportSpecifier(s)
                                    if s.import_kind.is_type())
                            })
                        });
                if !types_only {
                    exports.loads.push(Load {
                        spec: spec.to_string(),
                        is_run: true,
                        is_in_graph: !is_empty,
                    });
                }
                for specifier in import.specifiers.iter().flatten() {
                    let (local, imported) = match specifier {
                        ImportDeclarationSpecifier::ImportSpecifier(s) => {
                            (s.local.name.into_string(), Some(s.imported.name().into_string()))
                        }
                        ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                            (s.local.name.into_string(), Some("default".to_string()))
                        }
                        ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                            (s.local.name.into_string(), None)
                        }
                    };
                    exports
                        .locals
                        .insert(local, Local::Import { spec: spec.to_string(), imported });
                }
            }
            Statement::ExportDeclaration(decl) => {
                for name in declare(&mut exports, &decl.declaration) {
                    export(&mut exports, &name, Export::Local(name.clone()));
                }
            }
            Statement::ExportNamedDeclaration(decl) if !decl.export_kind.is_type() => {
                for spec in decl.specifiers.iter().filter(|spec| !spec.export_kind.is_type()) {
                    let local = spec.local.name().into_string();
                    export(&mut exports, &spec.exported.name(), Export::Local(local));
                }
            }
            Statement::ExportFromDeclaration(decl) => {
                let Some(source) = decl.source.value.as_str() else { continue };
                let types_only = decl.export_kind.is_type();
                let is_run = !types_only
                    && (decl.specifiers.is_empty()
                        || decl.specifiers.iter().any(|spec| !spec.export_kind.is_type()));
                exports.loads.push(Load { spec: source.to_string(), is_run, is_in_graph: true });
                if types_only {
                    continue;
                }
                for spec in decl.specifiers.iter().filter(|spec| !spec.export_kind.is_type()) {
                    let how = Export::From {
                        spec: source.to_string(),
                        name: spec.local.name().into_string(),
                    };
                    export(&mut exports, &spec.exported.name(), how);
                }
            }
            Statement::ExportAllDeclaration(decl) => {
                if let Some(source) = decl.source.value.as_str() {
                    let is_run = !decl.export_kind.is_type();
                    exports.loads.push(Load {
                        spec: source.to_string(),
                        is_run,
                        is_in_graph: true,
                    });
                    if !is_run {
                        continue;
                    }
                    // `export * as ns` names a namespace, which no scope
                    // reads a class through (the NG2016 walk does).
                    match &decl.exported {
                        None => exports.stars.push(source.to_string()),
                        Some(name) => {
                            exports
                                .namespaces
                                .entry(name.name().into_string())
                                .or_insert_with(|| source.to_string());
                        }
                    }
                }
            }
            Statement::ExportDefaultDeclaration(decl) => match &decl.declaration {
                ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                    let name =
                        class.id.as_ref().map_or("default".to_string(), |id| id.name.into_string());
                    exports.locals.insert(name.clone(), Local::Declared);
                    export(&mut exports, "default", Export::Local(name));
                }
                ExportDefaultDeclarationKind::Identifier(id) => {
                    export(&mut exports, "default", Export::Local(id.name.into_string()));
                }
                ExportDefaultDeclarationKind::TSInterfaceDeclaration(_) => {}
                declaration => {
                    // An expression has no other name: `export default [A, B]`.
                    let id = match declaration {
                        ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                            function.id.as_ref()
                        }
                        _ => None,
                    };
                    let name = id.map_or("default".to_string(), |id| id.name.into_string());
                    exports.locals.insert(name.clone(), Local::Declared);
                    export(&mut exports, "default", Export::Local(name));
                }
            },
            _ => {
                if let Some(declaration) = stmt.as_declaration() {
                    let names = declare(&mut exports, declaration);
                    for name in names.iter().filter(|_| exports_all) {
                        export(&mut exports, name, Export::Local(name.clone()));
                    }
                }
            }
        }
    }
    exports
}

/// The top-level class `program` declares as `name` (`"default"` for an
/// anonymous `export default class`).
pub(super) fn find_class<'p, 'a>(program: &'p Program<'a>, name: &str) -> Option<&'p Class<'a>> {
    top_level_classes(program).find(|class| match &class.id {
        Some(id) => id.name == name,
        None => name == "default",
    })
}

/// The classes `program` declares at the top level.
pub(super) fn top_level_classes<'p, 'a>(
    program: &'p Program<'a>,
) -> impl Iterator<Item = &'p Class<'a>> {
    program.body.iter().filter_map(|stmt| match stmt {
        Statement::ClassDeclaration(class) => Some(&**class),
        Statement::ExportDeclaration(decl) => match &decl.declaration {
            Declaration::ClassDeclaration(class) => Some(&**class),
            _ => None,
        },
        Statement::ExportDefaultDeclaration(decl) => match &decl.declaration {
            ExportDefaultDeclarationKind::ClassDeclaration(class) => Some(&**class),
            _ => None,
        },
        _ => None,
    })
}

/// The initializer of the variable `name` of `program`, or the expression that it exports by
/// default for `"default"`.
fn initializer<'a>(
    program: &'a Program<'a>,
    consts: &StringConsts<'a>,
    name: &str,
) -> Option<&'a Expression<'a>> {
    if name == "default" {
        return top_level_const_init(program, name);
    }
    consts.scope().initializer(name)
}

/// What the declaration `decl` of `program` is to a module scope: a class
/// by its decorator, or by the `ɵcmp`/`ɵdir`/`ɵpipe`/`ɵmod` type a
/// declaration file gives it, or a variable with a list of references.
fn read_declared<'a>(
    program: &'a Program<'a>,
    consts: &StringConsts<'a>,
    decl: &Decl,
) -> Option<Declared> {
    if let Some(class) = find_class(program, &decl.name) {
        return read_declaration_type(class, &decl.file)
            .or_else(|| read_decorator(class, consts, &decl.file));
    }
    // `const LIST = [...]`, `let X = A`, `const [X] = [A]`, `export default [...]`
    if let Some(init) = initializer(program, consts, &decl.name) {
        let refs = list_refs(init, consts, &decl.file)?;
        let is_array = matches!(evaluated(init), Expression::ArrayExpression(_))
            || matches!(Evaluator::new(consts).evaluate(init), Value::Array(_));
        return Some(Declared::List { refs, is_array });
    }
    // `export import X = ns.A`
    if let Some(AliasTarget::Entity(path)) = consts.scope().alias(&decl.name) {
        let refs = named_refs(&path, consts, &decl.file)?;
        return Some(Declared::List { refs, is_array: false });
    }
    // `declare const X: readonly [typeof A, typeof B]`, as a declaration file
    // writes a list.
    program.body.iter().find_map(|stmt| {
        let declaration = match stmt {
            Statement::ExportDeclaration(decl) => &decl.declaration,
            _ => stmt.as_declaration()?,
        };
        let Declaration::VariableDeclaration(vars) = declaration else { return None };
        if !vars.declare {
            return None;
        }
        let var = vars.declarations.iter().find(|var| {
            var.id.get_binding_identifier().is_some_and(|id| id.name == decl.name.as_str())
        })?;
        let mut ty = &var.type_annotation.as_ref()?.type_annotation;
        if let TSType::TSTypeOperatorType(operator) = ty
            && operator.operator == TSTypeOperatorOperator::Readonly
        {
            ty = &operator.type_annotation;
        }
        let mut refs = Vec::new();
        const_type_list(ty, &decl.file, &mut refs)?;
        Some(match ty {
            TSType::TSTupleType(_) => Declared::TypeList(refs),
            // `declare const X: typeof A`
            _ => Declared::List { refs, is_array: false },
        })
    })
}

/// The bindings of the directive `name` of `program`: from its `ɵcmp` or `ɵdir` type in a
/// declaration file (`DtsMetadataReader`), or from its decorator and members.
fn read_bindings<'a>(
    allocator: &'a Allocator,
    program: &'a Program<'a>,
    consts: &StringConsts<'a>,
    name: &str,
) -> Option<DirectiveBindings> {
    let class = find_class(program, name)?;
    if let Some(arguments) = class.body.body.iter().find_map(|element| {
        declaration_type(element).filter(|(key, _)| matches!(*key, "ɵcmp" | "ɵdir"))
    }) {
        let arguments = arguments.1;
        let export_as = match arguments.get(2) {
            Some(TSType::TSTupleType(names)) => names
                .element_types
                .iter()
                .filter_map(|name| type_string(name.as_ts_type()?))
                .collect(),
            _ => Vec::new(),
        };
        return Some(DirectiveBindings {
            inputs: typed_bindings(arguments.get(3)),
            outputs: typed_bindings(arguments.get(4)),
            export_as,
        });
    }
    let (inputs, outputs) = declared_bindings(allocator, class, program.source_text, consts)?;
    let export_as = angular_decorator_config(class, consts)
        .and_then(|(config, _)| config_property(config?, "exportAs"))
        .and_then(|value| evaluate_string_value(allocator, value, consts));
    Some(DirectiveBindings {
        inputs: once(inputs.iter().map(|(_, name, _)| name)),
        outputs: once(outputs.iter().map(|(_, name)| name)),
        // `foo, bar`; an empty part is a name too.
        export_as: export_as.map_or_else(Vec::new, |names| {
            names.split(',').map(|name| js_trim(name).to_string()).collect()
        }),
    })
}

/// `names`, each once.
fn once<T: ToString>(names: impl IntoIterator<Item = T>) -> Vec<String> {
    let mut once: Vec<String> = Vec::new();
    for name in names {
        let name = name.to_string();
        if !once.contains(&name) {
            once.push(name);
        }
    }
    once
}

/// The names templates know the inputs or outputs of `ty` by, the `{ 'field': 'name' }` or
/// `{ 'field': { alias: 'name', ... } }` of a declaration file.
fn typed_bindings(ty: Option<&TSType<'_>>) -> Vec<String> {
    let Some(TSType::TSTypeLiteral(fields)) = ty else { return Vec::new() };
    let field_type = |member: &TSSignature<'_>| -> Option<(String, Option<String>)> {
        let TSSignature::TSPropertySignature(field) = member else { return None };
        let key = field.key.static_name()?.into_cow_str()?.into_owned();
        let ty = &field.type_annotation.as_ref()?.type_annotation;
        let alias = type_string(ty).or_else(|| {
            let TSType::TSTypeLiteral(options) = ty else { return None };
            options.members.iter().find_map(|option| {
                let TSSignature::TSPropertySignature(option) = option else { return None };
                let ty = &option.type_annotation.as_ref()?.type_annotation;
                option.key.static_name().filter(|key| key == "alias").and_then(|_| type_string(ty))
            })
        });
        Some((key, alias))
    };
    once(fields.members.iter().filter_map(field_type).map(|(key, alias)| alias.unwrap_or(key)))
}

/// The string of a string literal type.
fn type_string(ty: &TSType<'_>) -> Option<String> {
    let TSType::TSLiteralType(literal) = ty else { return None };
    let TSLiteral::StringLiteral(string) = &literal.literal else { return None };
    string.value.as_str().map(Into::into)
}

/// The name and the type arguments of a `static ɵcmp: i0.ɵɵComponentDeclaration<...>`.
fn declaration_type<'c, 'a>(element: &'c ClassElement<'a>) -> Option<(&'c str, &'c [TSType<'a>])> {
    let (name, ty) = static_field(element)?;
    let TSType::TSTypeReference(reference) = ty? else { return None };
    Some((name, &reference.type_arguments.as_ref()?.params))
}

/// The name and the type of a static field.
fn static_field<'c, 'a>(
    element: &'c ClassElement<'a>,
) -> Option<(&'c str, Option<&'c TSType<'a>>)> {
    let ClassElement::PropertyDefinition(property) = element else { return None };
    let PropertyKey::StaticIdentifier(key) = &property.key else { return None };
    let ty = property.type_annotation.as_ref().map(|ty| &ty.type_annotation);
    property.r#static.then_some((key.name.as_str(), ty))
}

/// The scope a declaration file's `static ɵcmp`/`ɵdir`/`ɵpipe`/`ɵmod`
/// type gives `class`.
fn read_declaration_type(class: &Class<'_>, file: &str) -> Option<Declared> {
    class.body.body.iter().find_map(|element| {
        let (key, arguments) = declaration_type(element)?;
        let string_at = |index: usize| type_string(arguments.get(index)?);
        // Not standalone without one, as for ngtsc's `DtsMetadataReader`.
        let standalone_at = |index: usize| {
            Standalone::Is(matches!(arguments.get(index), Some(TSType::TSLiteralType(literal))
                if matches!(&literal.literal, TSLiteral::BooleanLiteral(value) if value.value)))
        };
        match key {
            // ngtsc takes a component of a declaration file to bring in
            // providers.
            "ɵcmp" => Some(Declared::Directive {
                selector: string_at(1).map_or(DirectiveSelector::Missing, DirectiveSelector::Is),
                is_component: true,
                standalone: standalone_at(7),
                imports: CmpImports::Providers,
            }),
            "ɵdir" => Some(Declared::Directive {
                selector: string_at(1).map_or(DirectiveSelector::Missing, DirectiveSelector::Is),
                is_component: false,
                standalone: standalone_at(7),
                imports: CmpImports::Unknown,
            }),
            "ɵpipe" => Some(Declared::Pipe { name: string_at(1), standalone: standalone_at(2) }),
            "ɵmod" => {
                let list = |index: usize| type_list(arguments.get(index)?, file);
                Some(Declared::NgModule {
                    declarations: list(1)?,
                    imports: list(2)?,
                    exports: list(3)?,
                    may_declare_providers: true,
                })
            }
            _ => None,
        }
    })
}

/// The classes a declared `const`'s tuple type names, nested tuples
/// flattened, read like ngtsc's evaluator (`visitType`): `typeof A`, a
/// tuple, a `readonly` one, or a named member (`name: typeof A`).
fn const_type_list(ty: &TSType<'_>, file: &str, out: &mut Vec<RawRef>) -> Option<()> {
    const MAX_NESTING: u8 = 8;
    fn read(ty: &TSType<'_>, file: &str, out: &mut Vec<RawRef>, depth: u8) -> Option<()> {
        if depth > MAX_NESTING {
            return None;
        }
        match ty {
            TSType::TSTypeQuery(query) => {
                out.push(type_name_ref(file, query.expr_name.as_ts_type_name()?)?);
                Some(())
            }
            TSType::TSTupleType(tuple) => tuple
                .element_types
                .iter()
                .try_for_each(|element| read_element(element, file, out, depth)),
            TSType::TSTypeOperatorType(operator)
                if operator.operator == TSTypeOperatorOperator::Readonly =>
            {
                read(&operator.type_annotation, file, out, depth + 1)
            }
            _ => None,
        }
    }
    fn read_element(
        element: &TSTupleElement<'_>,
        file: &str,
        out: &mut Vec<RawRef>,
        depth: u8,
    ) -> Option<()> {
        match element {
            TSTupleElement::TSNamedTupleMember(member) => {
                read_element(&member.element_type, file, out, depth + 1)
            }
            _ => read(element.as_ts_type()?, file, out, depth + 1),
        }
    }
    read(ty, file, out, 0)
}

/// The classes a `[typeof A, typeof i1.B]` tuple type names; `never` names
/// none.
fn type_list(ty: &TSType<'_>, file: &str) -> Option<Vec<RawRef>> {
    match ty {
        TSType::TSNeverKeyword(_) => Some(Vec::new()),
        TSType::TSTupleType(tuple) => tuple
            .element_types
            .iter()
            .map(|element| {
                let TSTupleElement::TSTypeQuery(query) = element else { return None };
                type_name_ref(file, query.expr_name.as_ts_type_name()?)
            })
            .collect(),
        _ => None,
    }
}

/// The class a type name refers to: `A`, or `i1.A` of a namespace import.
fn type_name_ref(file: &str, name: &TSTypeName<'_>) -> Option<RawRef> {
    let (namespace, name) = match name {
        TSTypeName::IdentifierReference(id) => (None, id.name.to_string()),
        TSTypeName::QualifiedName(qualified) => match &qualified.left {
            TSTypeName::IdentifierReference(ns) => {
                (Some(ns.name.to_string()), qualified.right.name.to_string())
            }
            _ => return None,
        },
        TSTypeName::ThisExpression(_) => return None,
    };
    Some(RawRef { file: file.into(), namespace, name, ..RawRef::default() })
}

/// The class a value names: `A` or `ns.A`.
fn value_ref(value: &Expression<'_>, file: &str) -> Option<RawRef> {
    let (namespace, name) = match value.get_inner_expression() {
        Expression::Identifier(id) => (None, id.name.to_string()),
        Expression::StaticMemberExpression(member) => {
            let Expression::Identifier(ns) = member.object.get_inner_expression() else {
                return None;
            };
            (Some(ns.name.to_string()), member.property.name.to_string())
        }
        _ => return None,
    };
    Some(RawRef { file: file.into(), namespace, name, ..RawRef::default() })
}

/// The scope the Angular decorator of a source `class` gives it.
fn read_decorator<'a>(
    class: &'a Class<'a>,
    consts: &StringConsts<'a>,
    file: &str,
) -> Option<Declared> {
    let (decorator, kind) =
        ["Component", "Directive", "Pipe", "NgModule"].iter().find_map(|kind| {
            find_angular_class_decorator(&class.decorators, kind, consts).map(|d| (d, *kind))
        })?;
    let Expression::CallExpression(call) = &decorator.expression else { return None };
    let object = match call.arguments.first() {
        None => None,
        Some(argument) => match argument.as_expression()?.get_inner_expression() {
            Expression::ObjectExpression(object) => Some(object),
            _ => return None,
        },
    };
    // Like for ngtsc's `reflectObjectLiteral`, a method is not a field, and a spread or a computed
    // key sets none.
    let mut fields: Vec<(std::borrow::Cow<'_, str>, &Expression<'a>)> = Vec::new();
    for property in object.iter().flat_map(|object| &object.properties) {
        if let ObjectPropertyKind::ObjectProperty(property) = property
            && !property.key.is_computed()
            && let Some(key) = property.key.static_name().and_then(|key| key.into_cow_str())
        {
            fields.push((key, &property.value));
        }
    }
    let field = |key: &str| fields.iter().rev().find(|(name, _)| name == key).map(|(_, v)| *v);
    let evaluator = Evaluator::new(consts);
    let string = |key: &str| {
        field(key).and_then(|value| evaluator.evaluate(value).as_str().map(ToString::to_string))
    };
    let standalone = || match field("standalone").map(|value| evaluator.evaluate(value)) {
        _ if field("jit").is_some() => Standalone::Unknown,
        None => Standalone::Default,
        Some(Value::Bool(standalone)) => Standalone::Is(standalone),
        Some(_) => Standalone::Unknown,
    };
    let selector = || match (field("selector").map(|_| string("selector")), kind) {
        (Some(None), _) => DirectiveSelector::Unknown,
        (Some(Some(selector)), _) if !selector.is_empty() => DirectiveSelector::Is(selector),
        // An empty one is none.
        (_, "Component") => DirectiveSelector::Is("ng-component".into()),
        _ => DirectiveSelector::Missing,
    };
    match kind {
        "Component" => {
            // A component that is not standalone is an error in `imports`:
            // it is kept.
            let standalone = standalone();
            let imports = match standalone.known(true) {
                Some(true) => match field("imports") {
                    Some(value) => {
                        list_refs(value, consts, file).map_or(CmpImports::Unknown, CmpImports::Read)
                    }
                    None => CmpImports::Read(Vec::new()),
                },
                Some(false) => CmpImports::Providers,
                None => CmpImports::Unknown,
            };
            Some(Declared::Directive {
                selector: selector(),
                is_component: true,
                standalone,
                imports,
            })
        }
        "Directive" => Some(Declared::Directive {
            selector: selector(),
            is_component: false,
            standalone: standalone(),
            imports: CmpImports::Unknown,
        }),
        "Pipe" => Some(Declared::Pipe { name: string("name"), standalone: standalone() }),
        _ => {
            let list = |key: &str| -> Option<Vec<RawRef>> {
                field(key).map_or(Some(Vec::new()), |value| list_refs(value, consts, file))
            };
            Some(Declared::NgModule {
                declarations: list("declarations")?,
                imports: list("imports")?,
                exports: list("exports")?,
                may_declare_providers: field("providers").is_some(),
            })
        }
    }
}

/// The references `expr` lists (see [`collect_refs`]).
fn list_refs<'a>(
    expr: &'a Expression<'a>,
    consts: &StringConsts<'a>,
    file: &str,
) -> Option<Vec<RawRef>> {
    let mut refs = Vec::new();
    collect_refs(expr, consts, file, &mut refs, 0, Around::default())?;
    Some(refs)
}

/// What a reference of a list is inside of.
#[derive(Clone, Copy, Default)]
struct Around {
    /// See [`RawRef::is_mwp`].
    is_mwp: bool,
    forward: Forward,
}

/// The references the value of `expr`, which is inside of `around`, or its member `path` (`a.b`),
/// holds.
///
/// An import is listed by its name where the value holds it: resolving that
/// also reads what only a type tells (the `ModuleWithProviders` of a package).
/// The other files are evaluated when the value depends on one.
fn evaluated_refs<'a>(
    expr: &'a Expression<'a>,
    path: &[&str],
    consts: &StringConsts<'a>,
    file: &str,
    around: Around,
) -> Option<Vec<RawRef>> {
    let pos = expr.span().start;
    evaluators(consts).find_map(|evaluator| {
        let value = evaluator.evaluate(expr);
        let mut value = &value;
        for key in path {
            value = &value.prop(key)?.value;
        }
        known_refs(value, consts, file, pos, around)
    })
}

/// The evaluators that read a list, one after the other: ngtsc's with its resolvers for a
/// `forwardRef` and a `ModuleWithProviders`.
fn evaluators<'s, 'a>(
    consts: &'s StringConsts<'a>,
) -> impl Iterator<Item = Evaluator<'s, 'a>> + use<'s, 'a> {
    [Evaluator::this_file, Evaluator::with_forward_refs]
        .into_iter()
        .map(move |evaluator| evaluator(consts).reads_modules())
}

/// [`evaluated_refs`] of `path`, a name and its members.
fn named_refs<'a>(path: &[&'a str], consts: &StringConsts<'a>, file: &str) -> Option<Vec<RawRef>> {
    let (name, members) = path.split_first()?;
    evaluators(consts).find_map(|evaluator| {
        let value = evaluator.follow(evaluator.evaluate_name(name), members.iter().copied());
        known_refs(&value, consts, file, 0, Around::default())
    })
}

/// The references `value`, of an expression at `pos` inside of `around`, holds, when each is one to
/// a class.
fn known_refs(
    value: &Value<'_>,
    consts: &StringConsts<'_>,
    file: &str,
    pos: u32,
    around: Around,
) -> Option<Vec<RawRef>> {
    let mut refs = Vec::new();
    value_refs(value, file, pos, around, &mut refs)?;
    // `X.a`, a member of an import that may be an object, is no reference to a class.
    let is_known = |raw: &RawRef| {
        raw.namespace.as_ref().is_none_or(|object| {
            consts.scope().import(object).is_some_and(|import| import.imported.is_none())
        })
    };
    refs.iter().all(is_known).then_some(refs)
}

/// Collect the references `value`, of an expression at `pos` inside of `around`, holds into `out`,
/// like [`collect_refs`].
fn value_refs(
    value: &Value<'_>,
    file: &str,
    pos: u32,
    around: Around,
    out: &mut Vec<RawRef>,
) -> Option<()> {
    let mut rest = vec![(value, around)];
    while let Some((value, Around { is_mwp, forward })) = rest.pop() {
        let (namespace, name, target) = match value {
            Value::Array(items) => {
                let around = Around { is_mwp, forward: forward.in_list() };
                rest.extend(items.iter().rev().map(|item| (item, around)));
                continue;
            }
            Value::Object(_) => {
                rest.push((&value.prop("ngModule")?.value, Around { is_mwp: true, forward }));
                continue;
            }
            Value::Forward(target) => {
                rest.push((target, Around { is_mwp, forward: forward.forwarded() }));
                continue;
            }
            Value::Reference { kind: RefKind::TypedModule(Some(module)), .. } => {
                rest.push((module, Around { is_mwp: true, forward }));
                continue;
            }
            Value::Reference { name, kind: RefKind::Class(_) } => (None, name.as_str(), None),
            Value::Reference { name, kind: RefKind::Import { local, namespace, target, .. } } => {
                match (namespace, local, target) {
                    (Some(namespace), ..) => (Some(*namespace), name.as_str(), None),
                    (None, Some(local), _) => (None, *local, None),
                    (None, None, target) => {
                        // Not the shared one: another thread may read the declaration.
                        (None, name.as_str(), Some(Box::new((**target.as_ref()?).clone())))
                    }
                }
            }
            _ => return None,
        };
        out.push(RawRef {
            file: file.into(),
            namespace: namespace.map(Into::into),
            name: name.into(),
            is_mwp,
            forward,
            target,
            pos,
            ..RawRef::default()
        });
    }
    Some(())
}

/// Collect the references `expr`, which is inside of `around`, lists into `out`: a class (`A`,
/// `ns.A`, `forwardRef(() => A)`), a `ModuleWithProviders` (`A.forRoot()`, `{ ngModule: A }`), or an
/// array of those, spread or nested. What has another shape is read from the value ngtsc's
/// evaluator gives for it (`flag ? [A] : []`, `[A].concat(LIST)`, `OBJ.list`). `None` when that has
/// anything else.
fn collect_refs<'a>(
    expr: &'a Expression<'a>,
    consts: &StringConsts<'a>,
    file: &str,
    out: &mut Vec<RawRef>,
    depth: u16,
    around: Around,
) -> Option<()> {
    if depth > MAX_EXPORT_CHAIN {
        return None;
    }
    let Around { is_mwp, forward } = around;
    if let Some(target) = try_unwrap_forward_ref(expr, Some(consts)) {
        let around = Around { is_mwp, forward: forward.forwarded() };
        return collect_refs(target, consts, file, out, depth + 1, around);
    }
    let evaluated = || evaluated_refs(expr, &[], consts, file, around);
    let refs = match expr.get_inner_expression() {
        Expression::ArrayExpression(array) => {
            let around = Around { is_mwp, forward: forward.in_list() };
            for element in &array.elements {
                let element = match element {
                    ArrayExpressionElement::SpreadElement(spread) => &spread.argument,
                    ArrayExpressionElement::Elision(_) => return None,
                    _ => element.as_expression()?,
                };
                collect_refs(element, consts, file, out, depth + 1, around)?;
            }
            return Some(());
        }
        // The value of a call can come from the arguments, and be a list (`Lists.get()`).
        Expression::CallExpression(_) => match evaluated() {
            Some(refs) => refs,
            None => vec![written_ref(expr, consts, file, around)?],
        },
        _ => match written_ref(expr, consts, file, around) {
            Some(raw) => vec![raw],
            None => evaluated()?,
        },
    };
    out.extend(refs);
    Some(())
}

/// The class that `expr` names (`A`, `ns.A`), or the NgModule of the `ModuleWithProviders` that the
/// static method it calls gives (`A.forRoot()`, `ns.A.forRoot()`).
fn written_ref<'a>(
    expr: &'a Expression<'a>,
    consts: &StringConsts<'a>,
    file: &str,
    around: Around,
) -> Option<RawRef> {
    let expr = expr.get_inner_expression();
    let is_namespace =
        |name: &str| consts.scope().import(name).is_some_and(|import| import.imported.is_none());
    let (class, method) = match expr {
        Expression::CallExpression(call) => {
            let Expression::StaticMemberExpression(member) = call.callee.get_inner_expression()
            else {
                return None;
            };
            let method = member.property.name.as_str();
            // Those of an array
            if matches!(method, "concat" | "slice") {
                return None;
            }
            (member.object.get_inner_expression(), Some(method))
        }
        _ => (expr, None),
    };
    let (namespace, name) = match class {
        // `ns.f()` calls a function of the other file.
        Expression::Identifier(class) if method.is_some() && is_namespace(&class.name) => {
            return None;
        }
        Expression::Identifier(class) => (None, class.name.as_str()),
        // `ns.A`, not a member of an object.
        Expression::StaticMemberExpression(class) => {
            let Expression::Identifier(ns) = class.object.get_inner_expression() else {
                return None;
            };
            if !is_namespace(&ns.name) {
                return None;
            }
            (Some(ns.name.as_str()), class.property.name.as_str())
        }
        _ => return None,
    };
    Some(RawRef {
        file: file.into(),
        namespace: namespace.map(Into::into),
        name: name.into(),
        method: method.map(Into::into),
        is_mwp: around.is_mwp,
        forward: around.forward,
        target: None,
        pos: expr.span().start,
    })
}
