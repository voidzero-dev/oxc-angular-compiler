//! Static NgModule scopes for partial compilation (#655).
//!
//! A partial declaration of a component an NgModule declares carries no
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
use std::path::Path;
use std::rc::Rc;
use std::sync::Arc;

use oxc_ast::ast::{
    ArrayExpressionElement, Class, ClassElement, Declaration, ExportDefaultDeclarationKind,
    Expression, ImportDeclarationSpecifier, ObjectPropertyKind, Program, PropertyKey, Statement,
    TSLiteral, TSTupleElement, TSType, TSTypeName, TSTypeOperatorOperator,
};
use oxc_span::GetSpan;
use rustc_hash::{FxHashMap, FxHashSet};

use super::const_enums::exports_every_declaration;
use super::modules::{FileFacts, FileId, FileSet, Loading, Searched};
use super::{CrossFileAnalyzer, Inner, MAX_EXPORT_CHAIN};
use crate::component::metadata::{ComponentScope, ImportedName, ScopeEntry, ScopeKind};
use crate::directive::{
    Evaluator, ForeignRef, RefKind, StringConsts, Value, find_angular_class_decorator,
    try_unwrap_forward_ref,
};
use crate::ng_module::module_with_providers::{
    Answer, MwpInit, MwpModule, MwpRead, MwpType, NamedClass, OutsideCall, Question, Use,
    evaluated, function_ng_module, module_with_providers_init, static_method,
    static_method_ng_module, top_level_const_init, top_level_function,
};
use crate::ng_module::{
    EntryPlan, InjectorEntry, InjectorPlans, ResolvedRef, exports_plan, imports_plan,
};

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
#[derive(Debug, Clone, Default)]
struct RawRef {
    file: String,
    namespace: Option<String>,
    name: String,
    method: Option<String>,
    /// The `ngModule` of a `{ ngModule: X }` literal.
    is_mwp: bool,
    /// Written in a `forwardRef`.
    forward: bool,
    /// The class itself, when the evaluator found it in another file.
    target: Option<Box<ForeignRef>>,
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
    forward: bool,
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
        selector: Option<String>,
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
    /// A `const` list of references, spread or named in a module's lists.
    List(Vec<RawRef>),
    /// A `declare const X: readonly [typeof A, typeof B]` list, by its type.
    TypeList(Vec<RawRef>),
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
    values: FxHashSet<String>,
    read: FileSet,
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
    stars: Vec<String>,
    /// `export * as ns from 'spec'`: `ns` -> `spec`.
    namespaces: FxHashMap<String, String>,
    locals: FxHashMap<String, Local>,
    /// The specifiers of its imports, in source order.
    import_specs: Vec<String>,
    /// The specifiers of the imports and re-exports that load a module at
    /// runtime: not those of types only.
    pub(super) loads: Vec<String>,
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

/// The file being compiled, as the scope queries read it.
struct Compiled {
    file: FileId,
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

/// Memoized reads of [`Inner`]'s scope queries.
#[derive(Default)]
pub(super) struct ScopeState {
    /// The file being compiled, once a query named it, by the key it is
    /// read by: its text can differ from what is on disk.
    compiled: RefCell<Option<Compiled>>,
    declared: RefCell<FxHashMap<Decl, Option<Arc<Declared>>>>,
    exported: RefCell<ExportedScopes>,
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
}

impl CrossFileAnalyzer {
    /// The compilation scope of each component the `@NgModule` class
    /// `class_name` of `file` declares: the directives and pipes the
    /// module's imports export, then its own declarations (ngtsc's
    /// `LocalModuleScopeRegistry`). `source` is the text of `file` being
    /// compiled. `None` when part of it can't be read statically.
    pub(crate) fn ng_module_component_scopes(
        &self,
        file: &Path,
        source: &str,
        class_name: &str,
    ) -> Option<Vec<ComponentScope>> {
        let file = self.inner.set_compiled_source(file, source);
        let module =
            ClassRef { decl: Decl { file: file.clone(), name: class_name.into() }, owner: None };
        let declared = self.inner.declared(&module.decl)?;
        let Declared::NgModule { declarations, imports, .. } = &*declared else { return None };
        let inner = &self.inner;

        let mut scope = Vec::new();
        for (class, declared) in inner.resolve_refs(imports, None, 0)? {
            match &*declared {
                Declared::NgModule { exports, .. } => {
                    scope.extend(inner.exported_scope(&class, exports)?.iter().cloned());
                }
                // A standalone class imported directly.
                _ => scope.push(ScopeItem { kind: scope_kind(&declared)?, class }),
            }
        }
        let mut components = Vec::new();
        for (class, declared) in inner.resolve_refs(declarations, None, 0)? {
            let kind = scope_kind(&declared)?;
            if matches!(kind, ScopeKind::Directive { is_component: true, .. }) {
                components.push(class.clone());
            }
            scope.push(ScopeItem { class, kind });
        }
        let entries = inner.named_entries(dedupe(scope), &file)?;
        let mut scopes = Vec::new();
        for class in &components {
            let component = inner.imported_name(class, &file)?;
            // The call reads the component class when this file runs.
            if inner.loads_back(&file, &component, &class.decl) {
                continue;
            }
            scopes.push(ComponentScope { component, entries: entries.clone() });
        }
        Some(scopes)
    }

    /// For each of the `imports` (`namespace.name` or `name` in `file`) of the
    /// standalone `component`, the directives and pipes it adds when it's an
    /// NgModule, or `None` when it's none or its scope can't be read
    /// statically. A class is listed once: an NgModule leaves out what
    /// another import already is, or an earlier NgModule exports.
    pub(crate) fn standalone_import_scopes(
        &self,
        file: &Path,
        source: &str,
        component: &str,
        imports: &[(Option<&str>, &str)],
    ) -> Vec<Option<Vec<ScopeEntry>>> {
        let file = self.inner.set_compiled_source(file, source);
        // The classes of the file declared after the component, which its
        // definition can't read when it's created.
        let declared_later: FxHashSet<String> = self
            .inner
            .parsed_file(&file)
            .map(|parsed| {
                parsed.with(|_, program, _| {
                    let start = find_class(program, component).map_or(u32::MAX, |c| c.span.start);
                    program
                        .body
                        .iter()
                        .filter(|stmt| stmt.span().start > start)
                        .filter_map(|stmt| match stmt {
                            Statement::ClassDeclaration(class) => class.id.as_ref(),
                            Statement::ExportDeclaration(decl) => match &decl.declaration {
                                Declaration::ClassDeclaration(class) => class.id.as_ref(),
                                _ => None,
                            },
                            Statement::ExportDefaultDeclaration(decl) => match &decl.declaration {
                                ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                                    class.id.as_ref()
                                }
                                _ => None,
                            },
                            _ => None,
                        })
                        .map(|id| id.name.to_string())
                        .collect()
                })
            })
            .unwrap_or_default();
        let resolved: Vec<_> = imports
            .iter()
            .map(|(namespace, name)| {
                let raw = RawRef {
                    file: file.clone(),
                    namespace: namespace.map(Into::into),
                    name: (*name).into(),
                    ..RawRef::default()
                };
                let class = self.inner.resolve_ref(&raw, None, 0)?;
                let declared = self.inner.declared(&class.decl)?;
                Some((class, declared))
            })
            .collect();
        let mut listed: FxHashSet<Decl> =
            resolved.iter().flatten().map(|(class, _)| class.decl.clone()).collect();
        resolved
            .into_iter()
            .map(|import| {
                let (class, declared) = import?;
                let Declared::NgModule { exports, .. } = &*declared else { return None };
                let scope = self.inner.exported_scope(&class, exports)?;
                let added: Vec<_> = scope
                    .iter()
                    .filter(|item| !listed.contains(&item.class.decl))
                    .cloned()
                    .collect();
                let mut entries = self.inner.named_entries(added.clone(), &file)?;
                // The component's definition reads them when it's created.
                for (entry, item) in entries.iter_mut().zip(&added) {
                    entry.is_forward_reference = match &entry.name {
                        ImportedName::Local(name) => declared_later.contains(name),
                        ImportedName::Module { .. } => {
                            self.inner.loads_back(&file, &entry.name, &item.class.decl)
                        }
                    };
                }
                // A pipe the linker can't match without a name.
                if entries.iter().any(|entry| matches!(entry.kind, ScopeKind::Pipe { name: None }))
                {
                    return None;
                }
                listed.extend(added.into_iter().map(|item| item.class.decl));
                Some(entries)
            })
            .collect()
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
                .flatten(&raws, None, 0, false, true)?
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
                    Declared::List(_) | Declared::TypeList(_) => None,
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
                        .map(|scope| !scope.contains(&flat.class.decl)),
                    Declared::NgModule { .. } => Some(true),
                    Declared::List(_) | Declared::TypeList(_) => None,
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
        let list = |items: &[RawRef]| {
            let mut classes = Vec::new();
            let mut forward_ref = false;
            inner.flatten_list(&holder, items, &mut classes, &mut forward_ref, 0)?;
            let unready = classes.iter().any(unready);
            let classes = classes.iter().map(named).collect::<Option<_>>()?;
            Some(Answer::Classes { classes, unready, forward_ref })
        };
        match question.r#use {
            Use::Method(method) => {
                return ng_module(inner.mwp_read(&holder, Some(method), 1).known()?);
            }
            Use::Call => return ng_module(inner.mwp_read(&holder, None, 1).known()?),
            Use::Member(path) => return list(&inner.member_refs(&holder.decl, path)?),
            Use::Name | Use::Spread | Use::Class(_) => {}
        }
        match inner.declared(&holder.decl).as_deref() {
            // A spread must be of an array (`read_declared` also gives a
            // list for `const X = A` or `const X = A.forRoot()`). A
            // declaration file's `declare const X: [typeof A, typeof B]` is
            // read by its type, like ngtsc's evaluator does.
            Some(Declared::List(items)) if inner.is_const_array(&holder) => list(items),
            Some(Declared::TypeList(items)) => list(items),
            _ if matches!(question.r#use, Use::Spread) => None,
            // A constant holding a `ModuleWithProviders`, not another name
            // for a class: that one is listed as written.
            Some(Declared::List(items)) => match inner.mwp_const_module(&holder) {
                Some(module) => ng_module(module),
                None if items.iter().any(|item| item.is_mwp) => list(items),
                None => None,
            },
            None => ng_module(inner.mwp_const_module(&holder)?),
            // A class.
            Some(_) => {
                let unready = unready(&holder);
                Some(match question.namespace {
                    // Read through the binding, so the file it is imported
                    // from (a barrel, say) must not load this one back.
                    None => Answer::AsWritten {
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

/// `items` with each class once, where it first appears.
fn dedupe(items: Vec<ScopeItem>) -> Vec<ScopeItem> {
    let mut seen = FxHashSet::default();
    items.into_iter().filter(|item| seen.insert(item.class.decl.clone())).collect()
}

/// The scope kind of a directive or pipe.
fn scope_kind(declared: &Declared) -> Option<ScopeKind> {
    match declared {
        Declared::Directive { selector, is_component, .. } => {
            Some(ScopeKind::Directive { selector: selector.clone(), is_component: *is_component })
        }
        Declared::Pipe { name, .. } => Some(ScopeKind::Pipe { name: name.clone() }),
        Declared::NgModule { .. } | Declared::List(_) | Declared::TypeList(_) => None,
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
    /// Parse `source` as the text of `file`, the file being compiled, in
    /// place of what's on disk. Returns the key it's read by.
    fn set_compiled_source(&self, file: &Path, source: &str) -> String {
        let key = self.modules.real_path(&file.to_string_lossy());
        let current = self
            .parsed
            .borrow()
            .get(&key)
            .map(|parsed| parsed.with(|_, p, _| p.source_text == source));
        if current != Some(true) {
            let parsed = Rc::new(self.parse_file(&key, source));
            let bindings =
                Arc::new(parsed.with(|_, program, _| collect_file_exports(program, false)));
            self.parsed.borrow_mut().insert(key.clone(), parsed);
            *self.scope.compiled.borrow_mut() = Some(Compiled {
                file: self.modules.id(&key),
                bindings,
                loads: OnceCell::new(),
                as_on_disk: OnceCell::new(),
            });
            self.scope.loading.take();
        }
        key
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

    /// The exports and top-level bindings of `file`.
    fn file_exports(&self, file: &str) -> Option<Bindings> {
        self.exports_of(self.modules.id(file))
    }

    /// [`Self::file_exports`] by the id of the file.
    fn exports_of(&self, file: FileId) -> Option<Bindings> {
        if let Some(compiled) = &*self.scope.compiled.borrow()
            && compiled.file == file
        {
            return Some(Bindings::Compiled(Arc::clone(&compiled.bindings)));
        }
        self.modules.facts(file).map(Bindings::OnDisk)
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
        let exports = self.exports_of(file)?;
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
            None => MwpRead::Unknown,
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
    fn member_refs(&self, decl: &Decl, path: &[&str]) -> Option<Vec<RawRef>> {
        self.parsed_file(&decl.file)?.with(|_, program, consts| {
            evaluated_refs(top_level_const_init(program, &decl.name)?, path, consts, &decl.file)
        })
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

    /// Whether `decl` is a `const` whose value is an array.
    fn is_const_array(&self, decl: &ClassRef) -> bool {
        self.parsed_file(&decl.decl.file).is_some_and(|parsed| {
            parsed.with(|_, program, consts| {
                top_level_const_init(program, &decl.decl.name).is_some_and(|init| {
                    matches!(evaluated(init), Expression::ArrayExpression(_))
                        || matches!(Evaluator::new(consts).evaluate(init), Value::Array(_))
                })
            })
        })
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
        *forward_ref |= self.parsed_file(&list.decl.file).is_some_and(|parsed| {
            parsed.with(|_, program, consts| {
                top_level_const_init(program, &list.decl.name)
                    .is_some_and(|init| writes_forward_ref(init, consts))
            })
        });
        let read = items.iter().try_for_each(|raw| {
            let class = self.resolve_ref(raw, list.owner.as_deref(), 0)?;
            match &*self.declared(&class.decl)? {
                // A declaration file writes a list as a tuple type, which
                // ngtsc's evaluator reads too.
                Declared::List(items) | Declared::TypeList(items) if raw.method.is_none() => {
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
        if let Some(declared) = self.scope.declared.borrow().get(decl) {
            return declared.clone();
        }
        let file = self.modules.id(&decl.file);
        let known = self.modules.declaration_of(file, &decl.name);
        let declaration = known.filter(|known| self.is_on_disk(file, known)).unwrap_or_else(|| {
            let declaration = Arc::new(self.read_declaration(decl));
            // A file that nests too deep for this thread was not read.
            if self.is_on_disk(file, &declaration) && !crate::parser::is_depth_limit_reached() {
                self.modules.add_declaration(file, &decl.name, &declaration);
            }
            declaration
        });
        self.value_dependencies.borrow_mut().extend(declaration.values.iter().cloned());
        self.resolved_files.borrow_mut().extend(&declaration.read);
        let declared = declaration.declared.clone();
        self.scope.declared.borrow_mut().insert(decl.clone(), declared.clone());
        declared
    }

    /// Read `decl` from its file, with the files that takes.
    fn read_declaration(&self, decl: &Decl) -> ReadDeclaration {
        // Of this one only: a value read before is known without its files.
        let values = self.value_dependencies.take();
        let read = self.resolved_files.take();
        let memo = self.value_memo.take();
        let declared = self.parsed_file(&decl.file).and_then(|parsed| {
            parsed.with(|_, program, consts| read_declared(program, consts, decl)).map(Arc::new)
        });
        self.value_memo.replace(memo);
        ReadDeclaration {
            declared,
            values: self.value_dependencies.replace(values),
            read: self.resolved_files.replace(read),
        }
    }

    /// Whether `declaration`, of `file`, was read without the text of the
    /// file being compiled, which can differ from what is on disk.
    fn is_on_disk(&self, file: FileId, declaration: &ReadDeclaration) -> bool {
        self.scope.compiled.borrow().as_ref().is_none_or(|compiled| {
            compiled.file != file
                && !declaration.read.contains(compiled.file)
                && !declaration.values.contains(&self.modules.path(compiled.file))
        })
    }

    /// The classes `refs` name, with `const` lists flattened.
    fn resolve_refs(
        &self,
        refs: &[RawRef],
        owner: Option<&str>,
        depth: u16,
    ) -> Option<Vec<(ClassRef, Arc<Declared>)>> {
        let flat = self.flatten(refs, owner, depth, false, false)?;
        Some(flat.into_iter().map(|flat| (flat.class, flat.declared)).collect())
    }

    /// The classes `refs` name, with `const` lists flattened, each with the
    /// reference that names it. `forward`: `refs` are read through a
    /// `forwardRef`. `types`: read [`Declared::TypeList`]s too.
    fn flatten(
        &self,
        refs: &[RawRef],
        owner: Option<&str>,
        depth: u16,
        forward: bool,
        types: bool,
    ) -> Option<Vec<Flat>> {
        if depth > MAX_EXPORT_CHAIN {
            return None;
        }
        let mut out = Vec::new();
        for raw in refs {
            let class = self.resolve_ref(raw, owner, 0)?;
            let declared = self.declared(&class.decl)?;
            let forward = forward || raw.forward;
            let items = match &*declared {
                Declared::List(items) => Some(items),
                Declared::TypeList(items) if types => Some(items),
                Declared::TypeList(_) => return None,
                _ => None,
            };
            if let Some(items) = items {
                if !self.scope.flattening.borrow_mut().insert(class.decl.clone()) {
                    return None;
                }
                let items = self.flatten(items, class.owner.as_deref(), depth + 1, forward, types);
                self.scope.flattening.borrow_mut().remove(&class.decl);
                out.extend(items?);
            } else {
                let is_mwp = raw.is_mwp || raw.method.is_some();
                out.push(Flat { raw: raw.clone(), class, declared, is_mwp, forward });
            }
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
                | Declared::List(_)
                | Declared::TypeList(_) => {
                    unknown = true;
                    continue;
                }
            };
            let Some(flat) = self.flatten(imports, class.owner.as_deref(), 0, false, true) else {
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
        let raw = &flat.raw;
        if raw.file == file
            && raw.namespace.is_none()
            && raw.method.is_none()
            && raw.target.is_none()
            && !raw.is_mwp
        {
            return Some(ImportedName::Local(raw.name.clone()));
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

    /// The classes of the compilation scope of the NgModule `module`: its
    /// declarations, the standalone classes it imports, and what the
    /// NgModules it imports export (ngtsc's `LocalModuleScopeRegistry`).
    fn compilation_scope(&self, module: &Decl) -> Option<FxHashSet<Decl>> {
        let declared = self.declared(module)?;
        let Declared::NgModule { declarations, imports, .. } = &*declared else { return None };
        let mut scope = FxHashSet::default();
        for (class, _) in self.resolve_refs(declarations, None, 0)? {
            scope.insert(class.decl);
        }
        for (class, declared) in self.resolve_refs(imports, None, 0)? {
            match &*declared {
                Declared::NgModule { exports, .. } => scope.extend(
                    self.exported_scope(&class, exports)?
                        .iter()
                        .map(|item| item.class.decl.clone()),
                ),
                _ => {
                    scope.insert(class.decl);
                }
            }
        }
        Some(scope)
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
        let scope = (|| {
            let mut scope = Vec::new();
            for (class, declared) in self.resolve_refs(exports, module.owner.as_deref(), 0)? {
                match &*declared {
                    Declared::NgModule { exports, .. } => {
                        scope.extend(self.exported_scope(&class, exports)?.iter().cloned());
                    }
                    _ => scope.push(ScopeItem { kind: scope_kind(&declared)?, class }),
                }
            }
            Some(Rc::from(dedupe(scope)))
        })();
        self.scope.visiting.borrow_mut().remove(&module.decl);
        self.scope.exported.borrow_mut().insert(key, scope.clone());
        scope
    }

    /// `items` named for the compiled `file`.
    fn named_entries(&self, items: Vec<ScopeItem>, file: &str) -> Option<Vec<ScopeEntry>> {
        items
            .into_iter()
            .map(|item| {
                Some(ScopeEntry {
                    name: self.imported_name(&item.class, file)?,
                    kind: item.kind,
                    is_forward_reference: false,
                })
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
        let decl = match name.as_str() {
            "default" => self.find_export(&target.file, name)?,
            _ => Decl { file: target.file.clone(), name: name.clone() },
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
            if found.name == name || !names.contains_key(&found) {
                names.insert(found, name);
            }
        }
        names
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
pub(super) fn collect_file_exports(program: &Program<'_>, declaration_file: bool) -> FileExports {
    let exports_all = declaration_file && exports_every_declaration(program);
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
                let types_only = import.import_kind.is_type()
                    || import.specifiers.as_ref().is_some_and(|specifiers| {
                        !specifiers.is_empty()
                            && specifiers.iter().all(|specifier| {
                                matches!(specifier, ImportDeclarationSpecifier::ImportSpecifier(s)
                                    if s.import_kind.is_type())
                            })
                    });
                if !types_only {
                    exports.loads.push(spec.to_string());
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
            Statement::ExportFromDeclaration(decl) if !decl.export_kind.is_type() => {
                let Some(source) = decl.source.value.as_str() else { continue };
                if decl.specifiers.is_empty()
                    || decl.specifiers.iter().any(|spec| !spec.export_kind.is_type())
                {
                    exports.loads.push(source.to_string());
                }
                for spec in decl.specifiers.iter().filter(|spec| !spec.export_kind.is_type()) {
                    let how = Export::From {
                        spec: source.to_string(),
                        name: spec.local.name().into_string(),
                    };
                    export(&mut exports, &spec.exported.name(), how);
                }
            }
            Statement::ExportAllDeclaration(decl) if !decl.export_kind.is_type() => {
                if let Some(source) = decl.source.value.as_str() {
                    exports.loads.push(source.to_string());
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
                _ => {}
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
    program.body.iter().find_map(|stmt| {
        let class = match stmt {
            Statement::ClassDeclaration(class) => class,
            Statement::ExportDeclaration(decl) => match &decl.declaration {
                Declaration::ClassDeclaration(class) => class,
                _ => return None,
            },
            Statement::ExportDefaultDeclaration(decl) => match &decl.declaration {
                ExportDefaultDeclarationKind::ClassDeclaration(class) => class,
                _ => return None,
            },
            _ => return None,
        };
        let matches = match &class.id {
            Some(id) => id.name == name,
            None => name == "default",
        };
        matches.then_some(&**class)
    })
}

/// What the declaration `decl` of `program` is to a module scope: a class
/// by its decorator, or by the `ɵcmp`/`ɵdir`/`ɵpipe`/`ɵmod` type a
/// declaration file gives it, or a `const` list of references.
fn read_declared<'a>(
    program: &'a Program<'a>,
    consts: &StringConsts<'a>,
    decl: &Decl,
) -> Option<Declared> {
    if let Some(class) = find_class(program, &decl.name) {
        return read_declaration_type(class, &decl.file)
            .or_else(|| read_decorator(class, consts, &decl.file));
    }
    // `const LIST = [...]`
    program.body.iter().find_map(|stmt| {
        let declaration = match stmt {
            Statement::ExportDeclaration(decl) => &decl.declaration,
            _ => stmt.as_declaration()?,
        };
        let Declaration::VariableDeclaration(vars) = declaration else { return None };
        let var = vars.declarations.iter().find(|var| {
            var.id.get_binding_identifier().is_some_and(|id| id.name == decl.name.as_str())
        })?;
        if !vars.kind.is_const() {
            return None;
        }
        let Some(init) = &var.init else {
            // `declare const X: readonly [typeof A, typeof B]`, as a
            // declaration file writes a list.
            if !vars.declare {
                return None;
            }
            let mut ty = &var.type_annotation.as_ref()?.type_annotation;
            if let TSType::TSTypeOperatorType(operator) = ty
                && operator.operator == TSTypeOperatorOperator::Readonly
            {
                ty = &operator.type_annotation;
            }
            let TSType::TSTupleType(_) = ty else { return None };
            let mut refs = Vec::new();
            const_type_list(ty, &decl.file, &mut refs)?;
            return Some(Declared::TypeList(refs));
        };
        list_refs(init, consts, &decl.file).map(Declared::List)
    })
}

/// The scope a declaration file's `static ɵcmp`/`ɵdir`/`ɵpipe`/`ɵmod`
/// type gives `class`.
fn read_declaration_type(class: &Class<'_>, file: &str) -> Option<Declared> {
    class.body.body.iter().find_map(|element| {
        let ClassElement::PropertyDefinition(property) = element else { return None };
        if !property.r#static {
            return None;
        }
        let PropertyKey::StaticIdentifier(key) = &property.key else { return None };
        let TSType::TSTypeReference(reference) =
            &property.type_annotation.as_ref()?.type_annotation
        else {
            return None;
        };
        let arguments = &reference.type_arguments.as_ref()?.params;
        let string_at = |index: usize| match arguments.get(index) {
            Some(TSType::TSLiteralType(literal)) => match &literal.literal {
                TSLiteral::StringLiteral(s) => s.value.as_str().map(Into::into),
                _ => None,
            },
            _ => None,
        };
        // Not standalone without one, as for ngtsc's `DtsMetadataReader`.
        let standalone_at = |index: usize| {
            Standalone::Is(matches!(arguments.get(index), Some(TSType::TSLiteralType(literal))
                if matches!(&literal.literal, TSLiteral::BooleanLiteral(value) if value.value)))
        };
        match key.name.as_str() {
            // ngtsc takes a component of a declaration file to bring in
            // providers.
            "ɵcmp" => Some(Declared::Directive {
                selector: string_at(1),
                is_component: true,
                standalone: standalone_at(7),
                imports: CmpImports::Providers,
            }),
            "ɵdir" => Some(Declared::Directive {
                selector: string_at(1),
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
    // A spread or a computed key can set any field.
    let mut fields: Vec<(std::borrow::Cow<'_, str>, &Expression<'a>)> = Vec::new();
    for property in object.iter().flat_map(|object| &object.properties) {
        let property = match property {
            ObjectPropertyKind::ObjectProperty(property) => property,
            // Like ngtsc's `reflectObjectLiteral`, a method is not a field.
            ObjectPropertyKind::MethodProperty(_) => continue,
            ObjectPropertyKind::SpreadProperty(_) => return None,
        };
        fields.push((property.key.static_name()?.into_cow_str()?, &property.value));
    }
    let field = |key: &str| fields.iter().rev().find(|(name, _)| name == key).map(|(_, v)| *v);
    let string = |key: &str| {
        field(key).and_then(|value| Evaluator::new(consts).evaluate(value).as_str().map(Into::into))
    };
    let standalone = || match field("standalone").map(|v| Evaluator::new(consts).evaluate(v)) {
        _ if field("jit").is_some() => Standalone::Unknown,
        None => Standalone::Default,
        Some(Value::Bool(standalone)) => Standalone::Is(standalone),
        Some(_) => Standalone::Unknown,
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
                selector: string("selector"),
                is_component: true,
                standalone,
                imports,
            })
        }
        "Directive" => Some(Declared::Directive {
            selector: string("selector"),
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

/// Whether a list writes `forwardRef(...)`, in it or in an array it holds.
fn writes_forward_ref(expr: &Expression<'_>, consts: &StringConsts<'_>) -> bool {
    match expr.get_inner_expression() {
        Expression::ArrayExpression(array) => array.elements.iter().any(|element| match element {
            ArrayExpressionElement::SpreadElement(spread) => {
                writes_forward_ref(&spread.argument, consts)
            }
            _ => element.as_expression().is_some_and(|entry| writes_forward_ref(entry, consts)),
        }),
        expr => try_unwrap_forward_ref(expr, Some(consts)).is_some(),
    }
}

/// The references `expr` lists: read by its shape (see [`collect_refs`]), or
/// from the value ngtsc's evaluator gives for it (`flag ? [A] : []`,
/// `[A].concat(LIST)`, `OBJ.list`).
fn list_refs<'a>(
    expr: &'a Expression<'a>,
    consts: &StringConsts<'a>,
    file: &str,
) -> Option<Vec<RawRef>> {
    let mut refs = Vec::new();
    if collect_refs(expr, consts, file, &mut refs, 0, false, false).is_some() {
        return Some(refs);
    }
    evaluated_refs(expr, &[], consts, file)
}

/// The references the value of `expr`, or its member `path` (`a.b`), holds.
///
/// An import is listed by its name where the value holds it: resolving that
/// also reads what only a type tells (the `ModuleWithProviders` of a package).
/// The other files are evaluated when the value depends on one.
fn evaluated_refs<'a>(
    expr: &'a Expression<'a>,
    path: &[&str],
    consts: &StringConsts<'a>,
    file: &str,
) -> Option<Vec<RawRef>> {
    [Evaluator::this_file(consts), Evaluator::with_forward_refs(consts)].iter().find_map(
        |evaluator| {
            let value = evaluator.evaluate(expr);
            let mut value = &value;
            for key in path {
                value = &value.prop(key)?.value;
            }
            let mut refs = Vec::new();
            value_refs(value, file, &mut refs, false, false)?;
            Some(refs)
        },
    )
}

/// Collect the references `value` holds into `out`, like [`collect_refs`].
fn value_refs(
    value: &Value<'_>,
    file: &str,
    out: &mut Vec<RawRef>,
    is_mwp: bool,
    forward: bool,
) -> Option<()> {
    let (namespace, name, target) = match value {
        Value::Array(items) => {
            return items.iter().try_for_each(|item| value_refs(item, file, out, is_mwp, forward));
        }
        Value::Object(_) => {
            return value_refs(&value.prop("ngModule")?.value, file, out, true, forward);
        }
        Value::Forward(target) => return value_refs(target, file, out, is_mwp, true),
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
        ..RawRef::default()
    });
    Some(())
}

/// Collect the references `expr` lists into `out`: a class (`A`, `ns.A`,
/// `forwardRef(() => A)`), a `ModuleWithProviders` (`A.forRoot()`,
/// `{ ngModule: A }`), or an array of those, spread or nested. `None` for
/// anything else. `is_mwp` and `forward` mark what `expr` is inside of.
fn collect_refs(
    expr: &Expression<'_>,
    consts: &StringConsts<'_>,
    file: &str,
    out: &mut Vec<RawRef>,
    depth: u16,
    is_mwp: bool,
    forward: bool,
) -> Option<()> {
    if depth > MAX_EXPORT_CHAIN {
        return None;
    }
    let raw = |namespace: Option<&str>, name: &str, method: Option<&str>| RawRef {
        file: file.into(),
        namespace: namespace.map(Into::into),
        name: name.into(),
        method: method.map(Into::into),
        is_mwp,
        forward,
        target: None,
    };
    if let Some(target) = try_unwrap_forward_ref(expr, Some(consts)) {
        return collect_refs(target, consts, file, out, depth + 1, is_mwp, true);
    }
    match expr.get_inner_expression() {
        Expression::ArrayExpression(array) => {
            for element in &array.elements {
                match element {
                    ArrayExpressionElement::SpreadElement(spread) => {
                        collect_refs(
                            &spread.argument,
                            consts,
                            file,
                            out,
                            depth + 1,
                            is_mwp,
                            forward,
                        )?;
                    }
                    ArrayExpressionElement::Elision(_) => return None,
                    _ => collect_refs(
                        element.as_expression()?,
                        consts,
                        file,
                        out,
                        depth + 1,
                        is_mwp,
                        forward,
                    )?,
                }
            }
        }
        Expression::Identifier(id) => out.push(raw(None, &id.name, None)),
        Expression::StaticMemberExpression(member) => {
            let Expression::Identifier(object) = member.object.get_inner_expression() else {
                return None;
            };
            // `ns.A`, not a member of an object.
            if consts.scope().import(&object.name)?.imported.is_some() {
                return None;
            }
            out.push(raw(Some(&object.name), &member.property.name, None));
        }
        Expression::CallExpression(call) => match call.callee.get_inner_expression() {
            // `A.forRoot()`, `ns.A.forRoot()`
            Expression::StaticMemberExpression(member) => {
                let method = member.property.name.as_str();
                match member.object.get_inner_expression() {
                    Expression::Identifier(class) => out.push(raw(None, &class.name, Some(method))),
                    Expression::StaticMemberExpression(class) => {
                        let Expression::Identifier(ns) = class.object.get_inner_expression() else {
                            return None;
                        };
                        out.push(raw(Some(&ns.name), &class.property.name, Some(method)));
                    }
                    _ => return None,
                }
            }
            _ => return None,
        },
        Expression::ObjectExpression(object) => {
            let module = object.properties.iter().find_map(|property| match property {
                ObjectPropertyKind::ObjectProperty(p)
                    if p.key.static_name().is_some_and(|key| key == "ngModule") =>
                {
                    Some(&p.value)
                }
                _ => None,
            })?;
            collect_refs(module, consts, file, out, depth + 1, true, forward)?;
        }
        _ => return None,
    }
    Some(())
}
