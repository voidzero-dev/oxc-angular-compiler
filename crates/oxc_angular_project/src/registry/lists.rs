//! The classes that a decorator lists.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`, `src/ngtsc/annotations/ng_module/src/handler.ts`
//! (`resolveTypeList`), `annotations/component/src/util.ts`
//! (`validateAndFlattenComponentImports`) and `annotations/directive/src/shared.ts`
//! (`extractHostDirectives`), with the part of `partial_evaluator` that goes on in other files.
//! `metadata/src/util.ts` (`extraReferenceFromTypeQuery`) for the lists of declaration files: a class
//! that such a file declares, or imports by a relative specifier, has [`Owner::Parent`] there.
//!
//! [`Owner::Parent`]: crate::reference::Owner::Parent

use oxc_angular_binder::changes::Change;
use oxc_angular_binder::offsets::SourceRange;

use super::errors::{
    COMPONENT_UNKNOWN_IMPORT, NGMODULE_INVALID_DECLARATION, Origin, VALUE_HAS_WRONG_TYPE,
};
use super::explained;
use super::{HostDirective, Registry, ResolvedBase};
use crate::diagnostics::{Diagnostic, RelatedInformation, UNKNOWN_ERROR_CODE};
use crate::evaluator::{Evaluator, ModulesWithProviders, Resolved};
use crate::ids::{ClassId, FileId};
use crate::project::{Project, SymbolKind};
use crate::record::{BaseClass, Constructor, DeferredImports, Expression, Local, Root, Value};
use crate::reference::{Owner, Reference};
use crate::sources::explain::Resolver;
use crate::sources::lacks_core;

/// The classes of a list.
#[derive(Clone, Debug, Default)]
pub struct ClassList<'p> {
    /// The classes in their order. Nested lists are flat, and a class can be there twice.
    pub references: Vec<Reference<'p>>,
    /// Whether something in it is no class.
    ///
    /// In a source file that is an error. A component with such `imports` or `deferredImports` is
    /// poisoned, and an NgModule with such a list is none, see [`Registry::ng_module`]. In a
    /// declaration file an NgModule is poisoned if this is so for its `exports`; the other two
    /// lists only lack the class.
    pub has_errors: bool,
    /// The errors of a list in a source file. An NgModule has the first one.
    pub errors: Vec<Diagnostic>,
    /// The files that were looked into, sorted.
    pub files: Vec<FileId>,
}

/// The lists of a directive or component.
#[derive(Clone, Debug, Default)]
pub struct DirectiveLists<'p> {
    /// `imports`, unless there are none, or the component is not standalone, which is an error.
    /// Without the foreign components.
    pub imports: Option<ClassList<'p>>,
    /// All classes of `deferredImports`.
    pub deferred_imports: Option<ClassList<'p>>,
    /// `deferredImports`, if it is given for each block: the name of the block, and the places of
    /// its classes in `deferred_imports`.
    pub deferred_imports_by_block: Option<Vec<(&'p str, Vec<u32>)>>,
    /// `hostDirectives`, unless there are none. Not those of its base classes.
    pub host_directives: Option<Vec<HostDirective<'p>>>,
    /// Whether `hostDirectives` has something that is no directive.
    ///
    /// In a source file that is an error, and the class is no directive, see
    /// [`Registry::own_directive`]. In a declaration file the directive is poisoned, unless
    /// none of its host directives is found: then it has none, and this is `false`.
    pub has_host_directive_errors: bool,
    /// The error in the `hostDirectives` of a source file, if there is one.
    pub host_directive_error: Option<Diagnostic>,
    /// The files that were looked into for the `hostDirectives`, sorted.
    pub host_directive_files: Vec<FileId>,
    /// The classes in `providers` that need a decorator, because their constructor has parameters.
    pub providers: Vec<Reference<'p>>,
    /// Those in `viewProviders`.
    pub view_providers: Vec<Reference<'p>>,
    /// The files that were looked into for the providers.
    pub provider_files: Vec<FileId>,
    /// The error if `extends`, `providers` or `viewProviders` need their own value.
    pub circular_error: Option<Diagnostic>,
}

/// The lists of an NgModule.
#[derive(Clone, Debug, Default)]
pub struct NgModuleLists<'p> {
    /// `declarations`.
    pub declarations: ClassList<'p>,
    /// `imports`.
    pub imports: ClassList<'p>,
    /// `exports`.
    pub exports: ClassList<'p>,
    /// `bootstrap`. That of a declaration file is not known.
    pub bootstrap: ClassList<'p>,
    /// The classes in `providers` that need a decorator, because their constructor has parameters.
    pub providers: Vec<Reference<'p>>,
    /// The error if the metadata cannot refer to one of the classes.
    pub reference_error: Option<Diagnostic>,
}

impl<'p> NgModuleLists<'p> {
    /// The lists in the order in which upstream reads them.
    pub fn all(&self) -> [&ClassList<'p>; 4] {
        [&self.declarations, &self.imports, &self.exports, &self.bootstrap]
    }
}

/// The base class of a class (`readBaseClass`).
pub(super) fn base_class<'p>(
    registry: &Registry<'p>,
    class: ClassId,
) -> (ResolvedBase<'p>, Box<[FileId]>) {
    let BaseClass::Extends(value) = &registry.class(class).base else {
        return (ResolvedBase::None, Box::default());
    };
    let project = registry.project();
    // A variable of another file. One of the same file is no value in its record.
    let is_variable = || match value {
        Value::Reference(referenced) => {
            let symbol = project.resolve(class.file, &referenced.symbol);
            symbol.is_some_and(|symbol| matches!(symbol.kind, SymbolKind::Declaration(_)))
        }
        _ => false,
    };
    let is_dynamic = registry.is_in_declaration_file(class)
        && !project.options().changes.has(Change::BaseClassesInVariables)
        && is_variable();
    let mut evaluator = Evaluator::strict(project);
    let base = match evaluator.evaluate(class.file, value, Owner::None) {
        Resolved::Class(base) if !is_dynamic => ResolvedBase::Class(base),
        value @ Resolved::Circular => {
            let name = registry.class(class).place.0.name;
            let origin = Origin { project, file: class.file, place: Local(name) };
            ResolvedBase::Circular(Box::new(origin.wrong_type(name, &value, "")))
        }
        _ => ResolvedBase::Dynamic,
    };
    (base, evaluator.into_files(class.file).into())
}

/// Resolves the lists of a directive or component.
pub(super) fn directive_lists<'p>(registry: &Registry<'p>, class: ClassId) -> DirectiveLists<'p> {
    let mut lists = DirectiveLists::default();
    let Some(directive) = registry.class(class).directive.as_deref() else { return lists };
    if let Some(expression) = &directive.host_directives {
        host_directives(registry, class, expression, &mut lists);
    }
    if !registry.is_in_declaration_file(class) {
        let files = &mut lists.provider_files;
        let mut errors = match registry.base_class(class) {
            ResolvedBase::Circular(error) => vec![(**error).clone()],
            _ => Vec::new(),
        };
        let mut provided = |providers: Option<&'p Expression>| {
            let classes = |it| provided_classes(registry, class, it, files, &mut errors);
            providers.map(classes).unwrap_or_default()
        };
        lists.providers = provided(directive.providers.as_ref());
        let component = directive.component.as_deref();
        lists.view_providers = provided(component.and_then(|it| it.view_providers.as_ref()));
        files.sort_unstable();
        files.dedup();
        lists.circular_error = errors.into_iter().next();
    }
    let Some(component) = directive.component.as_deref() else { return lists };
    if !directive.is_standalone {
        return lists;
    }
    let project = registry.project();
    let origin =
        |expression: &Expression| Origin { project, file: class.file, place: expression.place };
    // A list with an error is read again, to say where it is and why. Without `@angular/core` a
    // `forwardRef` is an error too.
    let lacks_core = lacks_core(project, class.file);
    let explained_of = |mut list: ClassList<'p>, place, block: Option<&str>, message: &str| {
        if list.errors.iter().any(|error| error.code == UNKNOWN_ERROR_CODE) {
            return list;
        }
        if list.has_errors || lacks_core {
            let errors = explained::component_imports(project, class, place, block, message);
            if !errors.is_empty() {
                list.has_errors = true;
                list.errors = errors;
            }
        }
        list
    };
    let explained = |list, expression: &Expression, message: &str| {
        explained_of(list, expression.place, None, message)
    };
    lists.imports = component.imports.as_ref().map(|expression| {
        let mut list = ComponentImports::new(origin(expression), IMPORTS);
        list.add(&expression.value);
        explained(list.finish(), expression, IMPORTS)
    });
    // It was an array, and nothing else, before it was given for each block.
    let version = project.options().angular_version;
    let by_block = version.is_none_or(|it| it.requires_named_deferred_imports());
    match &component.deferred_imports {
        None => {}
        Some(DeferredImports::List { list: expression, .. }) if !by_block => {
            let mut list = ComponentImports::new(origin(expression), DEFERRED_IMPORT_LIST);
            list.add(&expression.value);
            let list = explained(list.finish(), expression, DEFERRED_IMPORT_LIST);
            lists.deferred_imports = Some(list);
        }
        Some(DeferredImports::List { list: expression, blocks: places }) => {
            let mut list = ComponentImports::new(origin(expression), DEFERRED_IMPORTS);
            let value = list.evaluator.evaluate(class.file, &expression.value, Owner::None);
            if let Resolved::Object(blocks) = value {
                let mut all = ClassList { files: list.finish().files, ..ClassList::default() };
                let blocks = blocks.into_iter().map(|(block, value)| {
                    let place = places.0.iter().find(|(name, _)| *name == block);
                    let place = place.map(|(_, place)| *place);
                    // Without an assignment the error is at the whole object.
                    let in_object = place.is_none().then_some(block.as_str());
                    let place = place.unwrap_or(expression.place);
                    let origin = Origin { project, file: class.file, place };
                    let mut list = ComponentImports::new(origin, IMPORTS);
                    list.add_resolved(value);
                    let list = explained_of(list.finish(), place, in_object, IMPORTS);
                    (project.keep(&block), add_block(&mut all, list))
                });
                lists.deferred_imports_by_block = Some(blocks.collect());
                lists.deferred_imports = Some(all);
                return lists;
            }
            list.wrong_type(expression.place.0, &value);
            let mut list = list.finish();
            let is_circular = matches!(value, Resolved::Circular);
            let explain =
                || explained::wrong_type(project, class, expression.place, DEFERRED_IMPORTS);
            if let Some(error) = (!is_circular).then(explain).flatten() {
                list.errors = vec![error];
            }
            lists.deferred_imports = Some(list);
        }
        Some(DeferredImports::ByBlock { place, .. }) if !by_block => {
            let error = explained::wrong_type(project, class, *place, DEFERRED_IMPORT_LIST);
            lists.deferred_imports = Some(ClassList {
                has_errors: error.is_some(),
                errors: error.into_iter().collect(),
                ..ClassList::default()
            });
        }
        Some(DeferredImports::ByBlock { blocks, place }) => {
            let mut all = ClassList::default();
            let blocks = blocks.iter().map(|(block, expression)| {
                let mut list = ComponentImports::new(origin(expression), IMPORTS);
                list.add(&expression.value);
                let in_object = (expression.place.0 == place.0).then_some(block.as_str());
                let list = explained_of(list.finish(), expression.place, in_object, IMPORTS);
                (block.as_str(), add_block(&mut all, list))
            });
            lists.deferred_imports_by_block = Some(blocks.collect());
            lists.deferred_imports = Some(all);
        }
    }
    lists
}

/// Adds the classes of a block to those of all, and returns their places there.
fn add_block<'p>(all: &mut ClassList<'p>, mut list: ClassList<'p>) -> Vec<u32> {
    let places = list.references.drain(..).map(|reference| {
        let known = all.references.iter().position(|known| known.class == reference.class);
        let place = known.unwrap_or(all.references.len());
        if place == all.references.len() {
            all.references.push(reference);
        }
        u32::try_from(place).expect("a list has fewer than 2^32 classes")
    });
    let places = places.collect();
    all.has_errors |= list.has_errors;
    all.errors.append(&mut list.errors);
    merge_files(&mut all.files, &list.files);
    places
}

/// Adds files to a sorted list.
pub(crate) fn merge_files(files: &mut Vec<FileId>, more: &[FileId]) {
    if files.is_empty() {
        files.extend_from_slice(more);
        return;
    }
    let known = files.len();
    for file in more {
        if files[..known].binary_search(file).is_err() {
            files.push(*file);
        }
    }
    if files.len() > known {
        files.sort_unstable();
        files.dedup();
    }
}

const IMPORTS: &str = "'imports' must be an array of components, directives, pipes, or NgModules.";
const DEFERRED_IMPORT_LIST: &str =
    "'deferredImports' must be an array of components, directives, or pipes.";
const DEFERRED_IMPORTS: &str =
    "'deferredImports' must be an object mapping block names to dependency arrays.";

/// The `imports` or `deferredImports` of a component
/// (`validateAndFlattenComponentImports`).
struct ComponentImports<'p> {
    origin: Origin<'p>,
    message: &'static str,
    evaluator: Evaluator<'p>,
    list: ClassList<'p>,
}

impl<'p> ComponentImports<'p> {
    fn new(origin: Origin<'p>, message: &'static str) -> Self {
        let mut evaluator = Evaluator::new(origin.project);
        evaluator.modules_with_providers = ModulesWithProviders::Known;
        Self { origin, message, evaluator, list: ClassList::default() }
    }

    fn finish(mut self) -> ClassList<'p> {
        self.list.has_errors = !self.list.errors.is_empty();
        self.list.files = self.evaluator.into_files(self.origin.file);
        self.list
    }

    /// Adds the classes of the expression.
    fn add(&mut self, value: &Value) {
        let value = self.evaluator.evaluate(self.origin.file, value, Owner::None);
        self.add_resolved(value);
    }

    fn add_resolved(&mut self, value: Resolved<'p>) {
        match value {
            Resolved::List(values) => self.flatten(values),
            value => self.wrong_type(self.origin.place.0, &value),
        }
    }

    fn wrong_type(&mut self, range: SourceRange, value: &Resolved<'p>) {
        self.list.errors.push(self.origin.wrong_type(range, value, self.message));
    }

    fn flatten(&mut self, values: Vec<Resolved<'p>>) {
        for value in values {
            match value {
                Resolved::List(values) => self.flatten(values),
                Resolved::Class(class) => self.list.references.push(class),
                Resolved::ModuleWithProviders(_, call) => self.reject_module(call),
                Resolved::Object(entries) if entries.iter().any(|(name, _)| name == "ngModule") => {
                    self.reject_module(None);
                }
                Resolved::Dynamic(place) => {
                    let range = self.origin.of(place);
                    self.wrong_type(range, &value);
                }
                value => self.wrong_type(self.origin.place.0, &value),
            }
        }
    }

    fn reject_module(&mut self, call: Option<(FileId, SourceRange)>) {
        let message = "Component imports contains a ModuleWithProviders value, likely the result \
            of a 'Module.forRoot()'-style call. These calls are not used to configure components \
            and are not valid in standalone component imports - consider importing them in the \
            application bootstrap instead.";
        let range = self.origin.of(call);
        let error = self.origin.error(COMPONENT_UNKNOWN_IMPORT, range, message.to_owned());
        self.list.errors.push(error);
    }
}

/// Resolves the `hostDirectives` (`extractHostDirectives`, `readHostDirectivesType`).
fn host_directives<'p>(
    registry: &Registry<'p>,
    class: ClassId,
    expression: &'p Expression,
    lists: &mut DirectiveLists<'p>,
) {
    let project = registry.project();
    if registry.is_in_declaration_file(class) {
        let Value::Array(values) = &expression.value else { return };
        let mut files = vec![class.file];
        let mut visit = |file| files.push(file);
        let mut is_incomplete = false;
        let mut found = Vec::with_capacity(values.len());
        for value in values {
            match typed_host_directive(project, class.file, value, &mut visit) {
                Some(host_directive) => found.push(host_directive),
                None => is_incomplete = true,
            }
        }
        files.sort_unstable();
        files.dedup();
        lists.host_directive_files = files;
        if !found.is_empty() {
            lists.host_directives = Some(found);
            lists.has_host_directive_errors = is_incomplete;
        }
        return;
    }
    let origin = Origin { project, file: class.file, place: expression.place };
    let mut evaluator = Evaluator::new(project);
    let value = evaluator.evaluate(class.file, &expression.value, Owner::None);
    lists.host_directive_files = evaluator.into_files(class.file);
    let found = match value {
        Resolved::List(values) => {
            values.into_iter().map(|value| host_directive(&origin, value)).collect()
        }
        value => Err(origin.wrong_type(origin.place.0, &value, "hostDirectives must be an array")),
    };
    // `toHostDirectiveMetadata`: the error is at the host directive itself.
    let found = found.and_then(|found: Vec<HostDirective<'p>>| {
        let mut errors = found.iter().filter_map(|host| {
            let declared = host.directive.class;
            let origin = (declared.file, registry.class(declared).place.0.class);
            registry.reference_error(class, &host.directive, origin)
        });
        match errors.next() {
            Some(error) => Err(error),
            None => Ok(found),
        }
    });
    let found = found.and_then(|found| {
        let lacks_core = lacks_core(project, class.file);
        let error =
            lacks_core.then(|| explained::host_directives(project, class, expression.place));
        error.flatten().map_or(Ok(found), Err)
    });
    match found {
        Ok(found) => lists.host_directives = Some(found),
        Err(error) => {
            lists.has_host_directive_errors = true;
            let explained = (error.code == VALUE_HAS_WRONG_TYPE)
                .then(|| explained::host_directives(project, class, expression.place));
            lists.host_directive_error = Some(explained.flatten().unwrap_or(error));
        }
    }
}

/// An entry of `hostDirectives`.
fn host_directive<'p>(
    origin: &Origin<'p>,
    value: Resolved<'p>,
) -> Result<HostDirective<'p>, Diagnostic> {
    let wrong_type =
        |value: &_, message: &str| Err(origin.wrong_type(origin.place.0, value, message));
    let (directive, entries) = match value {
        Resolved::Object(mut entries) => {
            let place = entries.iter().position(|(name, _)| name == "directive");
            let directive = place.map(|place| entries.swap_remove(place).1);
            (directive.unwrap_or(Resolved::Undefined), entries)
        }
        value => (value, Vec::new()),
    };
    let directive = match directive {
        Resolved::Class(directive) => directive,
        value @ Resolved::Declaration(_) => {
            return wrong_type(&value, "Host directive reference must be a class");
        }
        value => return wrong_type(&value, "Host directive must be a reference"),
    };
    // `parseHostDirectivesMapping`
    let mapping = |field: &str, kind: &str| {
        let Some((_, Resolved::List(values))) = entries.iter().find(|(name, _)| name == field)
        else {
            return Ok(None);
        };
        let mut mapping: Vec<(&'p str, &'p str)> = Vec::with_capacity(values.len());
        for (at, value) in values.iter().enumerate() {
            let Resolved::String(text) = value else {
                let name = &origin.project.incomplete_class(directive.class).name;
                let name = format!("@Directive.hostDirectives.{name}.{kind}");
                let message = format!("Failed to resolve {name} at position {at} to a string");
                return Err(origin.wrong_type(origin.place.0, value, &message));
            };
            let (name, alias) = binding(text);
            let project = origin.project;
            add_binding(&mut mapping, (project.keep(name), project.keep(alias)));
        }
        Ok(Some(mapping))
    };
    let (inputs, outputs) = (mapping("inputs", "input")?, mapping("outputs", "output")?);
    Ok(HostDirective { is_forward_reference: directive.is_synthetic, directive, inputs, outputs })
}

/// An entry of the host directives of a declaration file. `None` if the class is not found.
fn typed_host_directive<'p>(
    project: &'p Project,
    file: FileId,
    value: &'p Value,
    visit: &mut dyn FnMut(FileId),
) -> Option<HostDirective<'p>> {
    let Value::Object(entries) = value else { return None };
    let entry =
        |field: &str| entries.iter().rfind(|(name, _)| name == field).map(|(_, value)| value);
    let Some(Value::Reference(directive)) = entry("directive") else { return None };
    let (symbol, []) = project.resolve_with(file, &directive.symbol, visit)? else { return None };
    let SymbolKind::Class(class) = symbol.kind else { return None };
    // `extraReferenceFromTypeQuery`: a name that is imported by itself is known by the module of the
    // directive, whatever it is imported from.
    let is_by_itself =
        directive.symbol.path.is_empty() && matches!(directive.symbol.root, Root::Import(_));
    let owner = match symbol.owner {
        owner @ Owner::Module { .. } if !is_by_itself => owner,
        _ => Owner::Parent,
    };
    let mapping = |field: &str| {
        let mut mapping = Vec::new();
        match entry(field) {
            Some(Value::Object(entries)) => {
                for (name, value) in entries {
                    if let Value::String(alias) = value {
                        add_binding(&mut mapping, (name.as_str(), alias.as_str()));
                    }
                }
            }
            Some(Value::Array(values)) => {
                for value in values {
                    if let Value::String(text) = value {
                        add_binding(&mut mapping, binding(text));
                    }
                }
            }
            _ => {}
        }
        Some(mapping)
    };
    Some(HostDirective {
        directive: Reference { owner, ..Reference::to(class) },
        is_forward_reference: false,
        inputs: mapping("inputs"),
        outputs: mapping("outputs"),
    })
}

/// The name of a binding and its alias in `name: alias` or `name` (`parseMappingString`).
fn binding(text: &str) -> (&str, &str) {
    let mut parts = text.split(':').map(str::trim);
    let name = parts.next().unwrap_or(text);
    (name, parts.next().unwrap_or(name))
}

/// Adds a binding like a property of an object: one that is there keeps its place.
fn add_binding<'p>(mapping: &mut Vec<(&'p str, &'p str)>, (name, alias): (&'p str, &'p str)) {
    match mapping.iter_mut().find(|(known, _)| *known == name) {
        Some((_, known)) => *known = alias,
        None => mapping.push((name, alias)),
    }
}

/// Resolves the lists of an NgModule.
pub(super) fn ng_module_lists<'p>(registry: &Registry<'p>, class: ClassId) -> NgModuleLists<'p> {
    let record = registry.class(class);
    let Some(ng_module) = record.ng_module.as_deref() else { return NgModuleLists::default() };
    let project = registry.project();
    let list = |expression: Option<&'p Expression>, name: &str| {
        let Some(expression) = expression else { return ClassList::default() };
        if registry.is_in_declaration_file(class) {
            return typed_list(project, class.file, &expression.value);
        }
        let origin = Origin { project, file: class.file, place: expression.place };
        let mut evaluator = Evaluator::new(project);
        let has_modules = matches!(name, "imports" | "exports");
        if has_modules {
            evaluator.modules_with_providers = ModulesWithProviders::Known;
        }
        let value = evaluator.evaluate(class.file, &expression.value, Owner::None);
        let mut list = ClassList::default();
        let of = format!("the NgModule.{name} of {}", record.name);
        let result = match value {
            Resolved::List(values) => type_list(&origin, &of, 0, values, &mut list.references),
            // `allowUnresolvedReferences`
            _ if project.options().is_local => Ok(()),
            value => {
                let message = format!("Expected array when reading {of}");
                Err(Box::new(origin.wrong_type(origin.place.0, &value, &message)))
            }
        };
        if result.is_err() || lacks_core(project, class.file) {
            let resolver =
                if has_modules { Resolver::ModuleWithProviders } else { Resolver::ForwardRef };
            let place = expression.place;
            let error = result.err().map(|error| *error);
            let is_circular = error.as_ref().is_some_and(|it| it.code == UNKNOWN_ERROR_CODE);
            let explain = || explained::ng_module_list(project, class, place, &of, resolver);
            let explained = (!is_circular).then(explain).flatten();
            list.errors.extend(explained.or(error));
        }
        if name == "declarations" && list.errors.is_empty() {
            for reference in &list.references {
                if registry.is_in_declaration_file(reference.class) {
                    list.errors.push(foreign_declaration(&origin, reference));
                }
            }
        }
        list.has_errors = !list.errors.is_empty();
        list.files = evaluator.into_files(class.file);
        list
    };
    let mut lists = NgModuleLists {
        declarations: list(ng_module.declarations.as_ref(), "declarations"),
        imports: list(ng_module.imports.as_ref(), "imports"),
        exports: list(ng_module.exports.as_ref(), "exports"),
        bootstrap: list(ng_module.bootstrap.as_ref(), "bootstrap"),
        providers: Vec::new(),
        reference_error: None,
    };
    if !registry.is_in_declaration_file(class) && !lists.all().iter().any(|list| list.has_errors) {
        let fields = [
            (&lists.bootstrap, &ng_module.bootstrap),
            (&lists.declarations, &ng_module.declarations),
            (&lists.imports, &ng_module.imports),
            (&lists.exports, &ng_module.exports),
        ];
        let mut errors = fields.into_iter().flat_map(|(list, expression)| {
            list.references.iter().filter_map(move |reference| {
                let place = expression.as_ref()?.place;
                let origin = Origin { project, file: class.file, place };
                let range = origin.part(reference.place).unwrap_or(record.place.0.name);
                registry.reference_error(class, reference, (class.file, range))
            })
        });
        lists.reference_error = errors.next();
        if let Some(providers) = &ng_module.providers {
            let (mut files, mut errors) = (Vec::new(), Vec::new());
            lists.providers = provided_classes(registry, class, providers, &mut files, &mut errors);
            if !errors.is_empty() {
                lists.reference_error = errors.pop();
            }
        }
    }
    lists
}

/// The classes in providers that are created by themselves, but need something injected
/// (`resolveProvidersRequiringFactory`). The only error is that they need their own value.
fn provided_classes<'p>(
    registry: &Registry<'p>,
    class: ClassId,
    providers: &'p Expression,
    files: &mut Vec<FileId>,
    errors: &mut Vec<Diagnostic>,
) -> Vec<Reference<'p>> {
    let mut evaluator = Evaluator::strict(registry.project());
    let mut classes = Vec::new();
    let mut rest = match evaluator.evaluate(class.file, &providers.value, Owner::None) {
        Resolved::List(providers) => providers,
        value @ Resolved::Circular => {
            let origin =
                Origin { project: registry.project(), file: class.file, place: providers.place };
            errors.push(origin.wrong_type(providers.place.0, &value, ""));
            Vec::new()
        }
        _ => Vec::new(),
    };
    rest.reverse();
    while let Some(provider) = rest.pop() {
        let provided = match provider {
            Resolved::List(providers) => {
                rest.extend(providers.into_iter().rev());
                continue;
            }
            Resolved::Object(mut entries) => {
                let place = entries.iter().position(|(name, _)| name == "useClass");
                let has_deps = entries.iter().any(|(name, _)| name == "deps");
                match place.filter(|_| !has_deps) {
                    Some(place) => entries.swap_remove(place).1,
                    None => continue,
                }
            }
            provider => provider,
        };
        if let Resolved::Class(provided) = provided
            && !registry.is_in_declaration_file(provided.class)
        {
            files.push(provided.class.file);
            if registry.class(provided.class).constructor == Constructor::WithParameters {
                classes.push(provided);
            }
        }
    }
    files.extend(evaluator.into_files(class.file));
    classes
}

/// `resolveTypeList`
fn type_list<'p>(
    origin: &Origin<'p>,
    of: &str,
    mut place: usize,
    values: Vec<Resolved<'p>>,
    references: &mut Vec<Reference<'p>>,
) -> Result<(), Box<Diagnostic>> {
    for value in values {
        let value = match value {
            Resolved::ModuleWithProviders(ng_module, _) => *ng_module,
            Resolved::Object(mut entries) => {
                match entries.iter().position(|(name, _)| name == "ngModule") {
                    Some(place) => entries.swap_remove(place).1,
                    None => Resolved::Object(entries),
                }
            }
            value => value,
        };
        match value {
            Resolved::List(values) => {
                let known = references.len();
                type_list(origin, of, place, values, references)?;
                place += references.len() - known;
            }
            Resolved::Class(class) => {
                references.push(class);
                place += 1;
            }
            // `allowUnresolvedReferences`
            Resolved::Dynamic(_) if origin.project.options().is_local => {}
            value => {
                let is_reference = matches!(value, Resolved::Declaration(_));
                let what = if is_reference { "a class" } else { "a reference" };
                let message = format!("Value at position {place} in {of} is not {what}");
                return Err(Box::new(origin.wrong_type(origin.place.0, &value, &message)));
            }
        }
    }
    Ok(())
}

/// A declaration that is not of a source file.
fn foreign_declaration(origin: &Origin<'_>, reference: &Reference<'_>) -> Diagnostic {
    let class = origin.project.incomplete_class(reference.class);
    let name = &class.name;
    let message = format!(
        "Cannot declare '{name}' in an NgModule as it's not a part of the current compilation."
    );
    Diagnostic {
        related: vec![RelatedInformation {
            file: reference.class.file,
            range: class.place.0.name,
            message: format!("'{name}' is declared here."),
        }],
        ..origin.error(NGMODULE_INVALID_DECLARATION, origin.of(reference.place), message)
    }
}

/// A list of an NgModule in a declaration file (`extractReferencesFromResolvedValue`). It is not
/// flattened.
fn typed_list<'p>(project: &'p Project, file: FileId, value: &'p Value) -> ClassList<'p> {
    let mut evaluator = Evaluator::new(project);
    evaluator.modules_with_providers = ModulesWithProviders::Type;
    let mut list = ClassList::default();
    let values = match evaluator.evaluate(file, value, Owner::Parent) {
        Resolved::List(values) => values,
        value => vec![value],
    };
    for value in values {
        match value {
            Resolved::Class(class) => list.references.push(class),
            _ => list.has_errors = true,
        }
    }
    list.files = evaluator.into_files(file);
    list
}
