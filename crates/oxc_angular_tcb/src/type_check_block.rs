//! Ported from `@angular/compiler`, `src/typecheck/type_check_block.ts`.

use oxc_angular_binder::changes::Change;
use oxc_angular_binder::nodes::NodeKey;
use oxc_angular_binder::t2_api::DirectiveId;
use rustc_hash::FxHashSet;

use crate::api::{TcbComponentMetadata, TcbEnvironment, TcbTypeCheckBlockMetadata};
use crate::host_bindings::create_host_bindings_block_guard;
use crate::oob::OutOfBandDiagnosticRecorder;
use crate::ops::codegen::push_statements_block;
use crate::ops::context::Context;
use crate::ops::scope::Scope;
use crate::schema::DomSchemaChecker;

/// Directives of nodes that a type-check block has a variable for.
pub type DeclaredDirectives = FxHashSet<(NodeKey, DirectiveId)>;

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
///
/// Returns the directives that the block has a variable for, if the version of Angular looks for
/// these in it.
pub fn generate_type_check_block<'t>(
    env: &mut dyn TcbEnvironment<'t>,
    component: &TcbComponentMetadata<'t>,
    name: &str,
    meta: &TcbTypeCheckBlockMetadata<'t, '_>,
    dom_schema_checker: &mut dyn DomSchemaChecker,
    oob_recorder: &mut dyn OutOfBandDiagnosticRecorder,
    out: &mut String,
) -> DeclaredDirectives {
    let tcb = &mut Context::new(env, dom_schema_checker, oob_recorder, meta);
    let ctx_raw_type = tcb.env.reference_tcb_value(&component.reference);

    out.push_str("/*");
    out.push_str(meta.id.0);
    out.push_str("*/\nfunction ");
    out.push_str(name);
    if tcb.config.use_context_generic_type {
        let parameters = component.type_parameters.iter().flatten();
        push_type_list(out, parameters.map(|parameter| parameter.representation));
    }
    out.push_str("(this: ");
    ctx_raw_type.print_to(out);
    push_type_list(out, component.type_arguments.iter().flatten().copied());
    out.push_str(") {\n");

    let target = &meta.bound_target.target;

    // Add the template type checking code.
    if let Some(template) = target.template {
        let template_scope = Scope::for_nodes(tcb, None, None, template, None);
        push_block_statements(tcb, template_scope, "true", out);
        out.push('\n');
    }

    // Add the host bindings type checking code.
    if let Some(host) = &target.host {
        tcb.offsets = tcb.host_offsets;
        let host_scope = Scope::for_nodes(tcb, None, Some(host.node.into()), &[], None);
        push_block_statements(tcb, host_scope, &create_host_bindings_block_guard(), out);
        out.push('\n');
    }

    if target.template.is_none() && target.host.is_none() {
        out.push('\n');
    }
    out.push('}');
    if tcb.config.changes.has(Change::DirectivesOfTemplates) {
        return DeclaredDirectives::default();
    }
    Scope::declared_directives(tcb)
}

/// Appends type parameters or arguments in angle brackets, if there are any.
fn push_type_list<'t>(out: &mut String, types: impl Iterator<Item = &'t str>) {
    let mut separator = "<";
    for ty in types {
        out.push_str(separator);
        out.push_str(ty);
        separator = ", ";
    }
    if separator != "<" {
        out.push('>');
    }
}

fn push_block_statements(
    tcb: &mut Context<'_, '_, '_>,
    scope: Scope,
    wrapper_expression: &str,
    out: &mut String,
) {
    // Note: this needs to be called first so that it can populate the prelude statements.
    let scope_statements = scope.render(tcb);

    // Wrap the body in an if statement. This serves two purposes:
    // 1. It allows us to distinguish between the sections of the block (e.g. host or template).
    // 2. It allows the `ts.Printer` to produce better-looking output.
    out.push_str("if (");
    out.push_str(wrapper_expression);
    out.push_str(") {\n");
    push_statements_block(out, &tcb.env.get_prelude_statements(), false);
    push_statements_block(out, &scope_statements, false);
    out.push_str("\n}");
}
