//! The scope that a template is checked in, with the tables of the binder.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`, `src/ngtsc/scope/src/typecheck.ts`.
//!
//! This is what the writer of a check file asks for:
//!
//! ```ignore
//! let scopes = TypeCheckScopes::new(&registry);
//! let scope = scopes.of(component);
//! let binder = R3TargetBinder {
//!     directives: &scope.metas,
//!     directive_matcher: scope.matcher.as_ref(),
//!     foreign_component_matcher: scope.foreign_matcher.as_ref(),
//! };
//! let bound = binder.bind(target)?;
//! // Each `DirectiveId` of an answer is a place in `scope.metas` and `scope.directives`.
//! ```
//!
//! Upstream has the metadata of a directive once for the program (`flattenedDirectiveMetaCache`), with
//! the reference of the scope that was made first. So if two components import the same directive
//! from two modules, its check files import it from one of them, and those made here from both. That is
//! the same type.

use std::collections::hash_map::Entry;
use std::sync::{Arc, OnceLock};

use oxc_angular_binder::directive_matching::{SelectorMatcher, SelectorlessMatcher};
use oxc_angular_binder::dom_element_schema::SchemaMetadata;
use oxc_angular_binder::property_mapping::{Binding, ClassPropertyMapping};
use oxc_angular_binder::t2_api::{
    DirectiveId, DirectiveMeta, ForeignComponentMeta, LegacyAnimationTriggerNames, MatchSource,
};
use oxc_angular_binder::t2_binder::DirectiveMatcher;
use rustc_hash::FxHashMap;

use crate::ids::{ClassId, FileId};
use crate::inheritance::{FlatDirective, FlatInput};
use crate::project::publish;
use crate::record::Name;
use crate::reference::Reference;
use crate::registry::{
    ComponentScope, Deferral, Dependency, DependencyKind, Registry, SelectorlessScope,
    TemplateErrors,
};
use crate::slots::Slots;

/// The scope of a component or directive (`TypeCheckScope`).
#[derive(Debug, Default)]
pub struct TypeCheckScope<'r> {
    /// The directives as the binder has them. A directive that is the host directive of several
    /// others is there for each of them, and so is one that is deferred for some.
    pub metas: Vec<DirectiveMeta<'r>>,
    /// What else a block needs of them; same places as in `metas`.
    pub directives: Vec<ScopeDirective<'r>>,
    /// Finds the directives of a node; `None` if the class has no scope. The groups are added in
    /// upstream's order, each with the host directives first.
    pub matcher: Option<DirectiveMatcher>,
    /// The groups of the matcher in the order in which they were added, with the name for a
    /// selectorless scope. A test compares them, and nothing else needs them.
    pub groups: Vec<(Option<&'r str>, Vec<DirectiveId>)>,
    /// Finds the components of another framework.
    pub foreign_matcher: Option<SelectorlessMatcher<ForeignComponentMeta<'r>>>,
    /// The directives of the scope without host directives, also those without a selector, with the
    /// references of the lists (`directives`).
    pub in_scope: Vec<&'r Dependency<'r>>,
    /// The pipes in the order of upstream's map. Of two pipes with a name, the last one is there,
    /// in the place of the first.
    pub pipes: Vec<ScopePipe<'r>>,
    /// The places of the pipes by their name.
    pub pipes_by_name: FxHashMap<&'r str, u32>,
    /// The schemas.
    pub schemas: &'r [SchemaMetadata],
    /// Whether the scope has an error. ngtsc does not check a template then.
    pub is_poisoned: bool,
    /// The class itself with its host directives, for its host bindings; `None` if it is no
    /// directive.
    ///
    /// Upstream keeps one scope for all classes that an NgModule declares, so for these it is that of
    /// the class that is asked for first: the first component or directive in the order of the
    /// sources that [is checked](Registry::is_checked). Here it is also that one if
    /// `typeCheckHostBindings` is off, when nothing uses it, and if it is a component that cannot
    /// import what its template uses.
    pub directives_on_host: Option<Vec<DirectiveId>>,
    /// The files whose records this was made from, sorted. With the templates of the class these
    /// are the [`Dependencies`](crate::project::Dependencies) of the check file.
    pub files: Vec<FileId>,
}

/// A directive of a scope.
#[derive(Clone, Debug)]
pub struct ScopeDirective<'r> {
    /// The directive (`ref`), as a check file has to name it: [`Reference::to`] one of a source
    /// file, and the reference that it was found by for one of a declaration file.
    ///
    /// Upstream keeps the metadata of a directive of a declaration file with the reference by which
    /// the first scope of the project found it. Here each scope has its own.
    pub reference: Reference<'r>,
    /// Its metadata. Use the inputs and outputs below: a host directive does not expose all.
    pub directive: &'r FlatDirective<'r>,
    /// The inputs.
    pub inputs: &'r ClassPropertyMapping<FlatInput<'r>>,
    /// The outputs.
    pub outputs: &'r ClassPropertyMapping<Binding<'r>>,
    /// Whether it is only for `@defer` blocks.
    pub deferral: &'r Deferral<'r>,
    /// Whether it is there by itself or as a host directive.
    pub match_source: MatchSource,
}

/// A pipe of a scope.
#[derive(Clone, Debug)]
pub struct ScopePipe<'r> {
    /// The name in templates. In a selectorless scope, that of the class.
    pub name: &'r str,
    /// The pipe (`ref`).
    pub reference: &'r Reference<'r>,
    /// Whether it is only for `@defer` blocks.
    pub deferral: &'r Deferral<'r>,
}

/// The scopes of the NgModules of a file.
type NgModuleSlots<'r> = Box<[OnceLock<Arc<TypeCheckScope<'r>>>]>;

/// Makes the scopes of a project.
///
/// The scope of an NgModule is made once and shared by the components that it declares. That of a
/// standalone component is not kept, because nobody else asks for it.
pub struct TypeCheckScopes<'r> {
    registry: &'r Registry<'r>,
    ng_modules: Slots<OnceLock<NgModuleSlots<'r>>>,
}

impl<'r> TypeCheckScopes<'r> {
    /// The scopes of the classes of a registry.
    pub fn new(registry: &'r Registry<'r>) -> Self {
        Self { registry, ng_modules: Slots::default() }
    }

    /// The scope of a component or directive of a source file (`getTypeCheckScope`).
    pub fn of(&self, class: ClassId) -> Arc<TypeCheckScope<'r>> {
        let Some(&ComponentScope::NgModule(ng_module)) = self.registry.component_scope(class)
        else {
            return Arc::new(self.make(class));
        };
        let slots = self.ng_modules.get(ng_module.file.0).get_or_init(|| {
            let classes = self.registry.project().classes(ng_module.file);
            classes.map(|_| OnceLock::new()).collect()
        });
        let slot = &slots[ng_module.index as usize];
        Arc::clone(publish(slot, || Arc::new(self.make(class))))
    }

    /// Makes the scope of a class. For an NgModule it does not depend on which of its classes that
    /// is; see [`TypeCheckScope::directives_on_host`].
    fn make(&self, class: ClassId) -> TypeCheckScope<'r> {
        let registry = self.registry;
        let mut scope = ScopeBuilder::new(registry, class);
        match registry.component_scope(class) {
            None => scope.add_host(class),
            Some(&ComponentScope::NgModule(ng_module)) => {
                scope.add_first_host(ng_module, class);
                scope.add_ng_module(ng_module);
            }
            Some(ComponentScope::Standalone(standalone)) => {
                scope.add_host(class);
                let deferred = &standalone.deferred_dependencies;
                scope.add_dependencies(standalone.dependencies.iter().chain(deferred));
                scope.scope.schemas = standalone.schemas;
                scope.scope.is_poisoned = standalone.is_poisoned;
                scope.scope.files.extend_from_slice(&standalone.files);
            }
            Some(ComponentScope::Selectorless(selectorless)) => {
                scope.add_host(class);
                scope.add_names(selectorless);
                scope.scope.schemas = selectorless.schemas;
                scope.scope.is_poisoned = selectorless.is_poisoned;
                scope.scope.files.extend_from_slice(&selectorless.files);
            }
        }
        scope.finish()
    }
}

/// A scope while it is made (`TypeCheckScopeRegistry.getTypeCheckScope`).
struct ScopeBuilder<'r> {
    registry: &'r Registry<'r>,
    /// The class whose scope it is.
    class: ClassId,
    scope: TypeCheckScope<'r>,
}

impl<'r> ScopeBuilder<'r> {
    fn new(registry: &'r Registry<'r>, class: ClassId) -> Self {
        Self { registry, class, scope: TypeCheckScope::default() }
    }

    /// Adds the class itself with its host directives.
    fn add_host(&mut self, class: ClassId) {
        self.scope.directives_on_host = self.add_directive(Reference::to(class), &Deferral::None);
        self.scope.files.push(class.file);
    }

    /// Adds the component or directive of an NgModule that upstream asks for first. `class` is one
    /// that the NgModule declares.
    fn add_first_host(&mut self, ng_module: ClassId, class: ClassId) {
        let registry = self.registry;
        let declarations = &registry.ng_module_lists(ng_module).declarations.references;
        let classes = declarations.iter().map(|reference| reference.class);
        let mut classes: Vec<_> = classes
            .filter(|&class| {
                registry.own_directive(class).is_some()
                    && registry.declaring_ng_module(class) == Some(ng_module)
            })
            .collect();
        classes.sort_unstable_by_key(|class| {
            (registry.project().source_place(class.file), class.index)
        });
        let mut first = None;
        for &class in &classes {
            // These also decide whether the class has an error.
            self.scope.files.extend_from_slice(registry.directive_files(class));
            self.scope.files.extend_from_slice(registry.base_class_files(class));
            if registry.is_checked(class, TemplateErrors::default()) {
                first = Some(class);
                break;
            }
        }
        self.add_host(first.or_else(|| classes.first().copied()).unwrap_or(class));
    }

    /// What an NgModule declares and imports.
    fn add_ng_module(&mut self, ng_module: ClassId) {
        let Some(ng_module) = self.registry.ng_module_scope(ng_module) else { return };
        let Some(compilation) = &ng_module.compilation else { return };
        self.add_dependencies(compilation.dependencies.iter());
        self.scope.schemas = ng_module.schemas;
        self.scope.is_poisoned = compilation.is_poisoned || ng_module.exported.is_poisoned;
        self.scope.files.extend_from_slice(&ng_module.files);
    }

    /// Adds the directives and pipes of a scope (`getSelectorMatcher`).
    fn add_dependencies(&mut self, dependencies: impl Iterator<Item = &'r Dependency<'r>>) {
        let mut matcher = SelectorMatcher::new();
        for dependency in dependencies {
            let class = dependency.reference.class;
            match dependency.kind {
                DependencyKind::Directive => {
                    self.scope.in_scope.push(dependency);
                    let own = self.registry.own_directive(class);
                    if own.is_none_or(|own| own.selector.is_none()) {
                        continue;
                    }
                    let reference = self.registry.by_itself(&dependency.reference);
                    if let Some(group) = self.add_directive(reference, &dependency.deferral) {
                        let selector = Arc::clone(self.registry.selector(class));
                        matcher.add_selectables(selector, group.clone());
                        self.scope.groups.push((None, group));
                    }
                }
                DependencyKind::Pipe => {
                    let pipe = self.registry.pipe(class);
                    if let Some(name) = pipe.and_then(|pipe| pipe.name.as_deref()) {
                        self.add_pipe(name, dependency);
                    }
                }
                DependencyKind::NgModule => {}
            }
        }
        self.scope.matcher = Some(DirectiveMatcher::Selector(matcher));
    }

    /// Adds the names that a selectorless template can use (`getSelectorlessMatcher`).
    fn add_names(&mut self, selectorless: &'r SelectorlessScope<'r>) {
        let mut names = Vec::new();
        for (name, dependency) in &selectorless.dependencies {
            match dependency.kind {
                DependencyKind::Directive => {
                    self.scope.in_scope.push(dependency);
                    let reference = self.registry.by_itself(&dependency.reference);
                    if let Some(group) = self.add_directive(reference, &dependency.deferral) {
                        // The binder has the directive before its host directives.
                        let mut directives = group.clone();
                        directives.rotate_right(1);
                        names.push(((*name).to_owned(), directives));
                        self.scope.groups.push((Some(name), group));
                    }
                }
                DependencyKind::Pipe => self.add_pipe(name, dependency),
                DependencyKind::NgModule => {}
            }
        }
        self.scope.matcher = Some(DirectiveMatcher::Selectorless(SelectorlessMatcher::new(names)));
    }

    /// Adds a pipe. Of two with a name, the last one is used.
    fn add_pipe(&mut self, name: &'r str, dependency: &'r Dependency<'r>) {
        let pipe =
            ScopePipe { name, reference: &dependency.reference, deferral: &dependency.deferral };
        match self.scope.pipes_by_name.entry(name) {
            Entry::Occupied(place) => self.scope.pipes[*place.get() as usize] = pipe,
            Entry::Vacant(place) => {
                place.insert(to_u32(self.scope.pipes.len()));
                self.scope.pipes.push(pipe);
            }
        }
    }

    /// Adds a directive after its host directives (`combineWithHostDirectives`). `None` if the class
    /// is no directive.
    fn add_directive(
        &mut self,
        reference: Reference<'r>,
        deferral: &'r Deferral<'r>,
    ) -> Option<Vec<DirectiveId>> {
        let registry = self.registry;
        let directive = registry.directive(reference.class)?;
        let host_directives = registry.host_directives(reference.class);
        let mut group = Vec::with_capacity(host_directives.len() + 1);
        for host_directive in host_directives {
            let class = host_directive.directive.class;
            let Some(directive) = registry.directive(class) else { continue };
            group.push(self.add(ScopeDirective {
                reference: host_directive.directive.known_through(reference.owner),
                directive,
                inputs: &host_directive.inputs,
                outputs: &host_directive.outputs,
                deferral: &Deferral::None,
                match_source: MatchSource::HostDirective,
            }));
        }
        group.push(self.add(ScopeDirective {
            reference,
            directive,
            inputs: &directive.inputs,
            outputs: &directive.outputs,
            deferral,
            match_source: MatchSource::Selector,
        }));
        Some(group)
    }

    fn add(&mut self, directive: ScopeDirective<'r>) -> DirectiveId {
        let id = DirectiveId(to_u32(self.scope.directives.len()));
        self.scope.metas.push(self.meta(&directive));
        let files = self.registry.directive_files(directive.directive.class);
        self.scope.files.extend_from_slice(files);
        self.scope.directives.push(directive);
        id
    }

    /// A directive as the binder has it.
    fn meta(&self, directive: &ScopeDirective<'r>) -> DirectiveMeta<'r> {
        let meta = directive.directive;
        let own = meta.own;
        let component = own.component.as_deref();
        let names = |names: &'r [Name]| names.iter().map(Name::as_str).collect::<Vec<_>>();
        let triggers = component.and_then(|component| component.animation_trigger_names.as_ref());
        let content = self.registry.project().ng_content_selectors(meta.class);
        DirectiveMeta {
            name: &meta.record.name,
            ref_key: self.registry.class_key(meta.class),
            selector: own.selector.as_deref(),
            is_component: component.is_some(),
            inputs: ClassPropertyMapping::new(directive.inputs.iter().map(FlatInput::binding)),
            outputs: directive.outputs.clone(),
            export_as: own.export_as.as_deref().map(names),
            is_structural: meta.is_structural,
            ng_content_selectors: content.map(names),
            preserve_whitespaces: component.is_some_and(|component| component.preserve_whitespaces),
            animation_trigger_names: triggers.map(|triggers| LegacyAnimationTriggerNames {
                includes_dynamic_animations: triggers.includes_dynamic_animations,
                static_trigger_names: names(&triggers.static_trigger_names),
            }),
            match_source: directive.match_source,
        }
    }

    fn finish(mut self) -> TypeCheckScope<'r> {
        if self.scope.matcher.is_some() {
            let component = self.registry.own_directive(self.class);
            let component = component.and_then(|directive| directive.component.as_deref());
            let foreign = component.and_then(|component| component.foreign_imports.as_deref());
            self.scope.foreign_matcher = foreign.map(|names| {
                let names = names.iter().map(|name| {
                    (name.to_string(), vec![ForeignComponentMeta { name: name.as_str() }])
                });
                SelectorlessMatcher::new(names)
            });
        }
        self.scope.files.sort_unstable();
        self.scope.files.dedup();
        self.scope
    }
}

/// A place in a list of a scope.
fn to_u32(place: usize) -> u32 {
    u32::try_from(place).expect("a scope has fewer than 2^32 directives")
}
