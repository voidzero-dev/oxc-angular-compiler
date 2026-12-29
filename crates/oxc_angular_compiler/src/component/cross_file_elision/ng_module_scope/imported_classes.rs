//! What the entries of a component's `imports` and `deferredImports` are, wherever they are
//! declared, as ngtsc's metadata readers tell it.

use super::*;
use crate::component::cross_file_elision::{is_declaration_file, real_path};
use crate::component::decorator_errors::{
    ForeignEntry, ForeignFault, ForeignFaultKind, ForeignFile, ListEntry,
};
use crate::component::forwarded_lists::{forwarded_lists, forwarded_lists_of};

/// A class that an entry of `imports` or `deferredImports` names.
#[derive(Debug, Clone)]
pub(crate) struct ImportedClass {
    /// The file that declares it. Together with `name`, tells it apart from other classes.
    pub file: String,
    /// Its name there, or `default` for a class without one.
    pub name: String,
    pub kind: ImportedKind,
}

#[derive(Debug, Clone)]
pub(crate) enum ImportedKind {
    Directive {
        is_component: bool,
        selector: DirectiveSelector,
        /// `None` when it can't be read.
        standalone: Option<bool>,
    },
    Pipe {
        name: Option<String>,
        standalone: Option<bool>,
    },
    /// With the directives and pipes it exports, by file and name. Those are empty when one of
    /// them can't be read.
    NgModule {
        exports: Vec<(String, String)>,
    },
    /// A class without an Angular decorator.
    Undecorated,
}

impl CrossFileAnalyzer {
    /// The classes that `entry` names in `file`, whose text is `source`: one, or those of a list.
    /// One that can't be read is left out.
    pub(crate) fn imported_classes(
        &self,
        file: &Path,
        source: &str,
        entry: &Value<'_>,
        implicit_standalone: bool,
    ) -> Vec<ImportedClass> {
        let file = self.inner.set_compiled_source(file, source);
        let mut refs = Vec::new();
        let mut classes = Vec::new();
        if value_refs(entry, &file, 0, Around::default(), &mut refs).is_some() {
            let read = &mut FxHashSet::default();
            self.inner.collect_imported(&refs, None, implicit_standalone, &mut classes, read, 0);
        }
        classes
    }

    /// What the `entry` of another file of the list `list` of an NgModule of `file` is there, whose text
    /// is `source`. The classes that Angular compiles are only counted, unless `list` is
    /// `declarations`, where a declaration file can't have them.
    pub(crate) fn module_entry(
        &self,
        file: &Path,
        source: &str,
        entry: ListEntry<'_, '_>,
        list: &'static str,
        implicit_standalone: bool,
    ) -> Option<ForeignEntry> {
        let file = self.inner.set_compiled_source(file, source);
        let mut refs = Vec::new();
        match entry {
            ListEntry::Value(value) => value_refs(value, &file, 0, Around::default(), &mut refs)?,
            ListEntry::Call(call) => refs.push(call_ref(call, &file)?),
        }
        let mut entry = ForeignEntry { count: 0, is_list: false, faults: Vec::new() };
        let list = ModuleField { name: list, implicit_standalone, file: &file };
        self.inner.collect_faults(&refs, None, list, true, &mut entry, 0)?;
        Some(entry)
    }

    /// The key [`ImportedClass::file`] has for `file`.
    pub(crate) fn file_key(&self, file: &Path) -> String {
        self.inner.modules.real_path(&file.to_string_lossy())
    }
}

impl Inner {
    /// See [`ImportValueResolver::module_call`].
    pub(in crate::component::cross_file_elision) fn module_call(
        &self,
        from_file: &Path,
        module: &str,
        path: &[&str],
        modules: bool,
    ) -> Option<OutsideCall> {
        let (export, method) = match path {
            [export] => (export, None),
            [export, method] => (export, Some(*method)),
            _ => return None,
        };
        let from_file = self.modules.real_path(&from_file.to_string_lossy());
        let decl = self.find_export(&self.resolve_types(&from_file, module)?, export)?;
        match self.outside_call(&decl, method, modules, 0)? {
            OutsideCall::MissingGeneric { function, .. } => {
                Some(OutsideCall::MissingGeneric { function, r#type: None })
            }
            call => Some(call),
        }
    }

    /// What `module` exports as `path`, a name and its members: a declaration, and the member of it.
    fn named(
        &self,
        from_file: &Path,
        module: &str,
        path: &[&str],
    ) -> Option<(Decl, Option<String>)> {
        let from_file = self.modules.real_path(&from_file.to_string_lossy());
        let mut file = self.resolve_types(&from_file, module)?;
        for (at, name) in path.iter().enumerate() {
            // Not [`Self::find_export`]: what it has found before comes without the files.
            let file_id = self.modules.id(&file);
            if let Some(decl) = self.search_export(file_id, name, 0, &mut Searched::default()) {
                return Some((decl, path.get(at + 1).map(ToString::to_string)));
            }
            // `export * as ns`
            file = self.namespace_export(&file, name, 0, &mut FxHashSet::default())?;
        }
        None
    }

    /// See [`ImportValueResolver::forwarded_lists`].
    pub(in crate::component::cross_file_elision) fn forwarded_lists(
        &self,
        from_file: &Path,
        module: &str,
        path: &[&str],
    ) -> u8 {
        let (key, values, read) = self.recorded(|| self.named(from_file, module, path));
        // The component doesn't depend on the file of a class, nor on what can have no `forwardRef`.
        if let Some((decl, member)) = &key
            && (self.modules.is_declaration(self.modules.id(&decl.file))
                || member.is_none() && self.declares_class(decl))
        {
            return 0;
        }
        self.value_dependencies.borrow_mut().extend(&values);
        self.resolved_files.borrow_mut().extend(&read);
        let Some(key) = key else { return 0 };
        if let Some(known) = self.scope.forwarded_lists.borrow().get(&key) {
            return *known;
        }
        // For a list that names itself
        self.scope.forwarded_lists.borrow_mut().insert(key.clone(), 0);
        let lists = self.within_stack(|| {
            let (decl, member) = &key;
            Some(self.parsed_file(&decl.file)?.with(
                |_, program, consts| match top_level_const_init(program, &decl.name) {
                    Some(init) => forwarded_lists(init, consts),
                    None => forwarded_lists_of(&decl.name, member.as_deref(), consts),
                },
            ))
        });
        let lists = lists.unwrap_or_default();
        self.scope.forwarded_lists.borrow_mut().insert(key, lists);
        lists
    }

    /// Whether `decl` is a class.
    fn declares_class(&self, decl: &Decl) -> bool {
        self.parsed_file(&decl.file).is_some_and(|file| {
            file.with(|_, program, _| find_class(program, &decl.name).is_some())
        })
    }

    /// See [`ImportValueResolver::import_failure`].
    pub(in crate::component::cross_file_elision) fn import_failure(
        &self,
        target: &ForeignRef,
        from_file: &Path,
    ) -> Option<(String, String)> {
        let class = self.foreign_class(target)?;
        let file = self.modules.real_path(&from_file.to_string_lossy());
        let reason = self.unimportable(&class, &file)?;
        Some((class.decl.name, reason))
    }

    fn outside_call(
        &self,
        decl: &Decl,
        method: Option<&str>,
        modules: bool,
        depth: u16,
    ) -> Option<OutsideCall> {
        if depth > MAX_EXPORT_CHAIN {
            return None;
        }
        let returned = self.parsed_file(&decl.file)?.with(|_, program, consts| {
            let name = decl.name.as_str();
            let (function, class) = match method {
                Some(method) => (static_method(find_class(program, name)?, method)?, Some(name)),
                None => (top_level_function(program, name)?, None),
            };
            Some(
                OutsideCall::of(function, class, method.unwrap_or(name), modules, consts)
                    .ok_or_else(|| {
                        // `return A.forRoot()`: the value is not of this call then.
                        let Some(MwpModule::Call { namespace, class, method, .. }) = (match method {
                            Some(method) => {
                                static_method_ng_module(find_class(program, name)?, method)
                            }
                            None => function_ng_module(function),
                        }) else {
                            return None;
                        };
                        let holder = RawRef {
                            file: decl.file.clone(),
                            namespace: namespace.map(Into::into),
                            name: class.into(),
                            ..RawRef::default()
                        };
                        Some((holder, method.to_string()))
                    }),
            )
        })?;
        match returned {
            Ok(call) => Some(call),
            Err(next) => {
                let (holder, method) = next?;
                let holder = self.resolve_ref(&holder, None, 0)?;
                match self.outside_call(&holder.decl, Some(&method), modules, depth + 1)? {
                    OutsideCall::Module { .. } => Some(OutsideCall::Module { is_typed: false }),
                    call @ OutsideCall::MissingGeneric { .. } => Some(call),
                    OutsideCall::External { .. } | OutsideCall::Complex => None,
                }
            }
        }
    }

    /// Adds what `refs` are to `entry`. `None` when that can't be told. `is_named`: the entry is
    /// another name for the class that they name.
    fn collect_faults(
        &self,
        refs: &[RawRef],
        owner: Option<&str>,
        list: ModuleField<'_>,
        is_named: bool,
        entry: &mut ForeignEntry,
        depth: u16,
    ) -> Option<()> {
        if depth > MAX_EXPORT_CHAIN {
            return None;
        }
        for raw in refs {
            let class = self.resolve_ref(raw, owner, 0)?;
            let declared = self.declared(&class.decl);
            // ngtsc finds no identifier for the NgModule of `A.forRoot()`.
            let is_named = is_named && raw.method.is_none();
            if let Some((items, is_array)) = declared.as_deref().and_then(Declared::list) {
                let owner = class.owner.as_deref();
                entry.is_list |= depth == 0 && is_array;
                self.collect_faults(items, owner, list, is_named && !is_array, entry, depth + 1)?;
                continue;
            }
            let is_declaration = is_declaration_file(Path::new(&class.decl.file));
            let kind = match declared.as_deref() {
                Some(declared) => fault_of(declared, list, is_declaration),
                None => Some(match self.undeclared(&class)? {
                    Undeclared::NoClass => ForeignFaultKind::NoClass,
                    Undeclared::Undecorated | Undeclared::Compiled
                        if list.name == "declarations" && is_declaration =>
                    {
                        ForeignFaultKind::Compiled
                    }
                    Undeclared::Undecorated => ForeignFaultKind::Undecorated(if !is_declaration {
                        ForeignFile::Source
                    } else if class.decl.file.contains("node_modules") {
                        ForeignFile::Library(class.owner.clone())
                    } else {
                        ForeignFile::Dependency(class.owner.clone())
                    }),
                    Undeclared::Compiled => {
                        self.exports_no_module(&class).filter(|is_poisoned| *is_poisoned)?;
                        ForeignFaultKind::Poisoned
                    }
                }),
            };
            // ngtsc knows only the classes of the files it analyzed before this one: with a cycle,
            // the rest of the program tells whether it did.
            let kind = kind.filter(|kind| {
                !matches!(kind, ForeignFaultKind::StandaloneBootstrap)
                    || !self.refers_to_file(&class.decl.file, list.file)
            });
            entry.count += 1;
            // The module that the file imports it from exports it.
            let is_imported = depth == 0 && is_named && class.owner.is_some();
            let unimportable =
                if is_imported { None } else { self.unimportable(&class, list.file) };
            let unimportable = unimportable.map(ForeignFaultKind::Unimportable);
            for kind in [kind, unimportable].into_iter().flatten() {
                let name = class.decl.name.clone();
                entry.faults.push(ForeignFault { name, kind, is_named });
            }
        }
        Some(())
    }

    /// ngtsc's reason why `file` can't import `class`, which the output has to name through a new
    /// import: a package that doesn't export it (`AbsoluteModuleStrategy`), or a relative path to a
    /// file that doesn't, or that is outside of the `rootDirs` of the tsconfig
    /// (`LogicalProjectStrategy`). `None` as well when that can't be told.
    pub(super) fn unimportable(&self, class: &ClassRef, file: &str) -> Option<String> {
        let decl = &class.decl;
        // ngtsc has another error for a class without a name.
        if decl.name == "default" || decl.file == file {
            return None;
        }
        let Some(module) = &class.owner else {
            if self.is_outside_root_dirs(&decl.file) {
                let path = self.diagnostic_path(&decl.file);
                return Some(format!("The file {path} is outside of the configured 'rootDir'."));
            }
            if self.export_name(&decl.file, decl).is_some() || !self.exports_are_known(&decl.file) {
                return None;
            }
            let path = self.diagnostic_path(&decl.file);
            return Some(format!("The symbol is not exported from {path}."));
        };
        // The module is one that `file` names: another file can resolve it to another package.
        if !self.file_exports(file)?.import_specs.contains(module) {
            return None;
        }
        let entry = self.resolve_types(file, module)?;
        if self.export_name(&entry, decl).is_some() || !self.exports_are_known(&entry) {
            return None;
        }
        let entry = self.diagnostic_path(&entry);
        Some(format!("The symbol is not exported from {entry} (module '{module}')."))
    }

    fn is_outside_root_dirs(&self, file: &str) -> bool {
        let roots = self.modules.tsconfig();
        let Some(roots) = roots.and_then(|config| config.compiler_options.root_dirs.as_deref())
        else {
            return false;
        };
        let path = self.modules.real_path(file);
        let is_inside = |root: &Path| {
            // No path in a `node_modules` directory below it is.
            Path::new(&path).strip_prefix(root).is_ok_and(|inner| {
                inner.components().all(|part| part.as_os_str() != "node_modules")
            })
        };
        !roots.is_empty()
            && !roots.iter().any(|root| is_inside(root) || is_inside(Path::new(&real_path(root))))
    }

    /// `file` as TypeScript writes it.
    fn diagnostic_path(&self, file: &str) -> String {
        self.modules.real_path(file).replace('\\', "/")
    }

    /// Whether `from` imports `target`, also for types only, directly or through other files.
    fn refers_to_file(&self, from: &str, target: &str) -> bool {
        let mut seen = FxHashSet::default();
        let mut pending = vec![from.to_string()];
        while let Some(file) = pending.pop() {
            if self.modules.real_path(&file) == target {
                return true;
            }
            if is_declaration_file(Path::new(&file)) || !seen.insert(file.clone()) {
                continue;
            }
            let Some(exports) = self.file_exports(&file) else { continue };
            let loads = exports.loads.iter().map(|load| &load.spec);
            let specs = exports.import_specs.iter().chain(loads);
            pending.extend(specs.filter_map(|spec| self.resolve_types(&file, spec)));
        }
        false
    }

    /// Whether every name `file` exports could be followed to its declaration.
    fn exports_are_known(&self, file: &str) -> bool {
        let mut names = Vec::new();
        self.all_export_names(file, &mut FxHashSet::default(), &mut names, 0);
        let id = self.modules.id(file);
        // No module exports this one: it looks for an `export *` that leads nowhere.
        self.exports_name(id, "*") == Some(false)
            && names.iter().all(|name| match self.find_export(file, name) {
                Some(decl) => self.aliased(&decl).is_some(),
                None => {
                    self.exports_name(id, name) == Some(true)
                        || self.namespace_export(file, name, 0, &mut FxHashSet::default()).is_some()
                }
            })
    }

    /// Whether `exports` of the NgModule `class` of a declaration file has a
    /// `ReturnType<typeof X.method>`, as Angular writes `X.method()` there for isolated
    /// declarations, that is no `ModuleWithProviders`. `None` when that can't be told.
    fn exports_no_module(&self, class: &ClassRef) -> Option<bool> {
        enum Callee {
            Method(RawRef, String),
            Name(RawRef),
        }
        let file = &class.decl.file;
        let callees = self.parsed_file(file)?.with(|_, program, consts| {
            let class = find_class(program, &class.decl.name)?;
            let mut types = class.body.body.iter().filter_map(declaration_type);
            let (_, [_, _, _, TSType::TSTupleType(exports)]) =
                types.find(|(field, _)| *field == "ɵmod")?
            else {
                return None;
            };
            let mut callees = Vec::new();
            for export in &exports.element_types {
                let export = match export {
                    TSTupleElement::TSTypeQuery(_) => continue,
                    TSTupleElement::TSTypeReference(reference) => reference,
                    _ => return None,
                };
                let [TSType::TSTypeQuery(callee)] =
                    export.type_arguments.as_ref()?.params.as_slice()
                else {
                    return None;
                };
                if !matches!(&export.type_name, TSTypeName::IdentifierReference(name)
                    if name.name == "ReturnType")
                {
                    return None;
                }
                callees.push(match callee.expr_name.as_ts_type_name()? {
                    TSTypeName::QualifiedName(name)
                        if !matches!(&name.left, TSTypeName::IdentifierReference(left)
                            if consts.scope().import(&left.name)
                                .is_some_and(|import| import.imported.is_none())) =>
                    {
                        Callee::Method(
                            type_name_ref(file, &name.left)?,
                            name.right.name.to_string(),
                        )
                    }
                    name => Callee::Name(type_name_ref(file, name)?),
                });
            }
            Some(callees)
        })?;
        let owner = class.owner.as_deref();
        for callee in &callees {
            let read = match callee {
                Callee::Method(class, method) => {
                    self.mwp_read(&self.resolve_ref(class, owner, 0)?, Some(method), 0)
                }
                Callee::Name(name) => {
                    let callee = self.resolve_ref(name, owner, 0)?;
                    let is_value = self.parsed_file(&callee.decl.file)?.with(|_, program, _| {
                        is_opaque_value(program, &callee.decl.name)
                            || find_class(program, &callee.decl.name).is_some()
                    });
                    if is_value { MwpRead::Dynamic } else { self.mwp_read(&callee, None, 0) }
                }
            };
            match read {
                MwpRead::Known(_) => {}
                MwpRead::Dynamic => return Some(true),
                MwpRead::Unknown => return None,
            }
        }
        Some(false)
    }

    /// Whether `class` is a class that Angular doesn't compile.
    pub(super) fn is_undecorated(&self, class: &ClassRef) -> bool {
        matches!(self.undeclared(class), Some(Undeclared::Undecorated))
    }

    /// What `class` is, for which [`Self::declared`] has nothing. `None` when that can't be told.
    fn undeclared(&self, class: &ClassRef) -> Option<Undeclared> {
        let decl = &class.decl;
        let path = Path::new(&decl.file);
        // JavaScript has the static fields of a compiled class in many forms.
        let is_typescript = path
            .extension()
            .is_some_and(|extension| ["ts", "tsx", "mts", "cts"].iter().any(|ts| extension == *ts));
        if !is_typescript {
            return None;
        }
        self.parsed_file(&decl.file)?.with(|_, program, consts| {
            if decl.name == "default" {
                return has_nameless_default_class(program).then_some(Undeclared::NoClass);
            }
            let Some(class) = find_class(program, &decl.name) else {
                return is_opaque_value(program, &decl.name).then_some(Undeclared::NoClass);
            };
            if is_declaration_file(path) {
                let is_compiled = class.body.body.iter().any(|element| {
                    static_field(element).is_some_and(|(field, _)| {
                        ["ɵcmp", "ɵdir", "ɵpipe", "ɵmod"].contains(&field)
                    })
                });
                return Some(if is_compiled {
                    Undeclared::Compiled
                } else {
                    Undeclared::Undecorated
                });
            }
            let is_decorated = ["Component", "Directive", "Pipe", "NgModule"].iter().any(|kind| {
                find_angular_class_decorator(&class.decorators, kind, consts).is_some()
            });
            (!is_decorated).then_some(Undeclared::Undecorated)
        })
    }

    /// Adds what `refs` name to `classes`. A list that is in `read` has been read: another time, it
    /// has the same classes, and it can lead back to itself.
    fn collect_imported(
        &self,
        refs: &[RawRef],
        owner: Option<&str>,
        implicit_standalone: bool,
        classes: &mut Vec<ImportedClass>,
        read: &mut FxHashSet<Decl>,
        depth: u16,
    ) {
        if depth > MAX_EXPORT_CHAIN {
            return;
        }
        for raw in refs {
            // A `ModuleWithProviders` is no entry of either field.
            let Some(class) = self.resolve_ref(raw, owner, 0).filter(|_| raw.method.is_none())
            else {
                continue;
            };
            let declared = self.declared(&class.decl);
            if let Some((items, _)) = declared.as_deref().and_then(Declared::list) {
                if read.insert(class.decl) {
                    let (owner, depth) = (class.owner.as_deref(), depth + 1);
                    self.collect_imported(items, owner, implicit_standalone, classes, read, depth);
                }
                continue;
            }
            let kind = match declared.as_deref() {
                Some(Declared::Directive { is_component, selector, standalone, .. }) => {
                    ImportedKind::Directive {
                        is_component: *is_component,
                        selector: selector.clone(),
                        standalone: standalone.known(implicit_standalone),
                    }
                }
                Some(Declared::Pipe { name, standalone }) => ImportedKind::Pipe {
                    name: name.clone(),
                    standalone: standalone.known(implicit_standalone),
                },
                Some(Declared::NgModule { exports, .. }) => {
                    let exports = self.exported_scope(&class, exports);
                    let exports = exports.iter().flat_map(|exports| exports.iter());
                    ImportedKind::NgModule {
                        exports: exports
                            .map(|item| {
                                (item.class.decl.file.clone(), item.class.decl.name.clone())
                            })
                            .collect(),
                    }
                }
                Some(Declared::List { .. } | Declared::TypeList(_)) => continue,
                None => match self.undeclared(&class) {
                    Some(Undeclared::Undecorated) => ImportedKind::Undecorated,
                    _ => continue,
                },
            };
            let Decl { file, name } = class.decl;
            classes.push(ImportedClass { file, name, kind });
        }
    }
}

/// Whether `program` has an `export default class {}`, which ngtsc takes for no class.
fn has_nameless_default_class(program: &Program<'_>) -> bool {
    program.body.iter().any(|statement| {
        matches!(statement, Statement::ExportDefaultDeclaration(decl)
            if matches!(&decl.declaration, ExportDefaultDeclarationKind::ClassDeclaration(class)
                if class.id.is_none()))
    })
}

/// A declaration that has no scope to read.
enum Undeclared {
    /// A class without a name, or a variable with neither a value nor a type that tells one.
    NoClass,
    /// A class without an Angular decorator, or a field of a compiled one.
    Undecorated,
    /// A class of a declaration file with such a field, in a form that isn't read.
    Compiled,
}

/// A list of an NgModule.
#[derive(Clone, Copy)]
struct ModuleField<'f> {
    name: &'static str,
    implicit_standalone: bool,
    /// The file of the NgModule.
    file: &'f str,
}

/// What ngtsc has against a class that Angular compiles in `list`, as far as the class alone tells.
/// Where one that isn't standalone comes from this program, the NgModule that declares it is part
/// of the error.
fn fault_of(
    declared: &Declared,
    list: ModuleField<'_>,
    is_declaration: bool,
) -> Option<ForeignFaultKind> {
    if list.name == "declarations" && is_declaration {
        return Some(ForeignFaultKind::Compiled);
    }
    let (kind, standalone) = match declared {
        Declared::Directive { is_component: true, standalone, .. } => ("component", standalone),
        Declared::Directive { standalone, .. } => ("directive", standalone),
        Declared::Pipe { standalone, .. } => ("pipe", standalone),
        Declared::NgModule { .. } => {
            return (list.name == "declarations").then_some(ForeignFaultKind::NgModule);
        }
        Declared::List { .. } | Declared::TypeList(_) => return None,
    };
    match (list.name, standalone.known(list.implicit_standalone)?) {
        ("declarations", true) => Some(ForeignFaultKind::Standalone(kind)),
        ("bootstrap", true) if kind != "pipe" => Some(ForeignFaultKind::StandaloneBootstrap),
        ("imports", false) if is_declaration => Some(ForeignFaultKind::NotStandalone(kind)),
        _ => None,
    }
}

/// Whether `name` is a variable or function of `program` that ngtsc's evaluator only refers to: one
/// that is declared without a value, whose type tells none either (`visitType`).
fn is_opaque_value(program: &Program<'_>, name: &str) -> bool {
    program.body.iter().any(|statement| {
        let declaration = match statement {
            Statement::ExportDeclaration(export) => &export.declaration,
            statement => match statement.as_declaration() {
                Some(declaration) => declaration,
                None => return false,
            },
        };
        let Declaration::VariableDeclaration(variables) = declaration else { return false };
        variables.declare
            && variables.declarations.iter().any(|variable| {
                variable.init.is_none()
                    && variable.id.get_binding_identifier().is_some_and(|id| id.name == name)
                    && variable.type_annotation.as_ref().is_none_or(|ty| {
                        !matches!(
                            ty.type_annotation,
                            TSType::TSLiteralType(_)
                                | TSType::TSTupleType(_)
                                | TSType::TSNamedTupleMember(_)
                                | TSType::TSTypeOperatorType(_)
                                | TSType::TSTypeQuery(_)
                        )
                    })
            })
    })
}

/// The class whose NgModule the `call` gives: `A` of `A.forRoot()`, and its method.
fn call_ref(call: &Expression<'_>, file: &str) -> Option<RawRef> {
    let Expression::CallExpression(call) = evaluated(call) else { return None };
    let Expression::StaticMemberExpression(member) = evaluated(&call.callee) else { return None };
    let class = value_ref(evaluated(&member.object), file)?;
    Some(RawRef { method: Some(member.property.name.to_string()), ..class })
}
