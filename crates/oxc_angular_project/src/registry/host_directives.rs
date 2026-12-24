//! The host directives of a directive.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`,
//! `src/ngtsc/metadata/src/host_directives_resolver.ts`.

use oxc_angular_binder::property_mapping::{Binding, ClassPropertyMapping};

use super::Registry;
use crate::ids::ClassId;
use crate::inheritance::FlatInput;
use crate::reference::Reference;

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
///
/// Not ported yet: there are none.
pub(super) fn resolve<'p>(
    _registry: &Registry<'p>,
    _class: ClassId,
) -> Vec<MatchedHostDirective<'p>> {
    Vec::new()
}
