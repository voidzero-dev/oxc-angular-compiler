//! Ported from `@angular/compiler`, `src/typecheck/type_check_block.ts`.

use crate::api::{TcbComponentMetadata, TcbEnvironment, TcbTypeCheckBlockMetadata};
use crate::oob::OutOfBandDiagnosticRecorder;
use crate::schema::DomSchemaChecker;

/// Given a component and metadata, compose a "type check block" function, and append it to `out`.
///
/// * `env` - an environment into which type-checking code will be generated.
/// * `component` - metadata about the component class.
/// * `name` - Name of the generated function.
/// * `meta` - metadata about the component's template and the function being generated.
/// * `dom_schema_checker` - used to check and record errors regarding improper usage of DOM
///   elements and bindings.
/// * `oob_recorder` - used to record errors regarding template elements which could not be
///   correctly translated into types during TCB generation.
///
/// ngtsc converts the directives of a host element (`target.host.directives`) before it calls
/// this, in `adaptTypeCheckBlockMetadata`. The caller has to do that with
/// [`TcbEnvironment::directive`], since it can add imports.
#[expect(clippy::ptr_arg, clippy::todo, unused_variables, reason = "not ported yet")]
pub fn generate_type_check_block<'t>(
    env: &mut dyn TcbEnvironment<'t>,
    component: &TcbComponentMetadata<'t>,
    name: &str,
    meta: &TcbTypeCheckBlockMetadata<'t, '_>,
    dom_schema_checker: &mut dyn DomSchemaChecker,
    oob_recorder: &mut dyn OutOfBandDiagnosticRecorder,
    out: &mut String,
) {
    todo!("port generateTypeCheckBlock")
}
