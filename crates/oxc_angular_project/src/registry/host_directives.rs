//! The host directives of a directive.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`,
//! `src/ngtsc/metadata/src/host_directives_resolver.ts`.

use oxc_angular_binder::property_mapping::{Binding, ClassPropertyMapping, InputOrOutput};

use super::Registry;
use crate::ids::ClassId;
use crate::inheritance::FlatInput;
use crate::reference::{Owner, Reference};

/// An entry of `hostDirectives` (`HostDirectiveMeta`).
#[derive(Clone, Debug)]
pub struct HostDirective<'p> {
    /// The directive.
    pub directive: Reference<'p>,
    /// Whether it is in a `forwardRef`.
    pub is_forward_reference: bool,
    /// The inputs that are exposed, as pairs of the name of the host directive and the name here.
    pub inputs: Option<Vec<(&'p str, &'p str)>>,
    /// The outputs, like the inputs.
    pub outputs: Option<Vec<(&'p str, &'p str)>>,
}

/// A host directive as it applies to an element: only with the inputs and outputs that its host
/// exposes, and by the names it gives them.
///
/// The rest of its metadata is [`Registry::directive`] of the class.
#[derive(Clone, Debug)]
pub struct MatchedHostDirective<'p> {
    /// The directive: [`Reference::to`] one of a source file. Below a directive of a declaration
    /// file it can have [`Owner::Parent`](crate::reference::Owner::Parent), the owner of that one.
    pub directive: Reference<'p>,
    /// The inputs that the host exposes.
    pub inputs: ClassPropertyMapping<FlatInput<'p>>,
    /// The outputs that the host exposes.
    pub outputs: ClassPropertyMapping<Binding<'p>>,
}

/// Finds all host directives that apply to a directive. Those of a host directive come before it.
pub(super) fn resolve<'p>(
    registry: &Registry<'p>,
    class: ClassId,
) -> Vec<MatchedHostDirective<'p>> {
    let mut results = Vec::new();
    if let Some(directive) = registry.directive(class) {
        let hosts = directive.host_directives.as_deref().unwrap_or_default();
        walk(registry, hosts, Owner::Parent, &mut vec![class], &mut results);
    }
    results
}

/// Whether the host directives of a directive lead to one that is its own, directly or through
/// others. `path` has the directives that lead here.
pub(super) fn is_circular(
    registry: &Registry<'_>,
    class: ClassId,
    path: &mut Vec<ClassId>,
) -> bool {
    let hosts = registry.directive(class).and_then(|meta| meta.host_directives.as_deref());
    let Some(hosts) = hosts.filter(|hosts| !hosts.is_empty()) else { return false };
    if path.contains(&class) {
        return true;
    }
    path.push(class);
    let is_circular = hosts.iter().any(|host| is_circular(registry, host.directive.class, path));
    path.pop();
    is_circular
}

/// `walkHostDirectives`. `path` has the directives that lead here. One that is its own host
/// directive is left out the second time; upstream does not end.
fn walk<'p>(
    registry: &Registry<'p>,
    host_directives: &[HostDirective<'p>],
    owner: Owner<'p>,
    path: &mut Vec<ClassId>,
    results: &mut Vec<MatchedHostDirective<'p>>,
) {
    for current in host_directives {
        let class = current.directive.class;
        // One that is no directive was reported.
        let Some(meta) = registry.directive(class) else { continue };
        if path.contains(&class) {
            continue;
        }
        let directive = registry.by_itself(&current.directive.known_through(owner));
        path.push(class);
        walk(
            registry,
            meta.host_directives.as_deref().unwrap_or_default(),
            directive.owner,
            path,
            results,
        );
        path.pop();
        let inputs = filter(&meta.inputs, current.inputs.as_deref(), |input, name| FlatInput {
            binding_property_name: name,
            ..*input
        });
        let outputs = filter(&meta.outputs, current.outputs.as_deref(), |output, name| Binding {
            binding_property_name: name,
            ..*output
        });
        results.push(MatchedHostDirective { directive, inputs, outputs });
    }
}

/// The bindings that a host exposes, by the names it gives them (`filterMappings`).
fn filter<'p, T: InputOrOutput>(
    source: &ClassPropertyMapping<T>,
    allowed: Option<&[(&'p str, &'p str)]>,
    rename: impl Fn(&T, &'p str) -> T,
) -> ClassPropertyMapping<T> {
    let mut bindings = Vec::new();
    for (public_name, name) in allowed.unwrap_or_default() {
        let known = source.get_by_binding_property_name(public_name);
        bindings.extend(known.map(|binding| rename(binding, name)));
    }
    ClassPropertyMapping::new(bindings)
}
