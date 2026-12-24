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

use std::sync::{Arc, OnceLock};

use oxc_angular_binder::directive_matching::SelectorlessMatcher;
use oxc_angular_binder::dom_element_schema::SchemaMetadata;
use oxc_angular_binder::property_mapping::{Binding, ClassPropertyMapping};
use oxc_angular_binder::t2_api::{DirectiveId, DirectiveMeta, ForeignComponentMeta, MatchSource};
use oxc_angular_binder::t2_binder::DirectiveMatcher;
use rustc_hash::FxHashMap;

use crate::ids::{ClassId, FileId};
use crate::inheritance::{FlatDirective, FlatInput};
use crate::project::publish;
use crate::reference::Reference;
use crate::registry::{ComponentScope, Deferral, Dependency, Registry};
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
    /// the class that is asked for first: the first component in the order of the sources, or
    /// the first component or directive if host bindings are checked, without those that are
    /// poisoned.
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

    /// Makes the scope of a class.
    ///
    /// Not ported yet: it is empty. For an NgModule it must not depend on the class; see
    /// [`TypeCheckScope::directives_on_host`].
    #[expect(clippy::unused_self, reason = "the registry has what it is made of")]
    fn make(&self, _class: ClassId) -> TypeCheckScope<'r> {
        TypeCheckScope::default()
    }
}
