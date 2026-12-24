//! Ported from `@angular/compiler`, `src/typecheck/ops/events.ts`.

use oxc_angular_binder::changes::Change;
use oxc_angular_binder::property_mapping::InputOrOutput;
use oxc_angular_binder::t2_api::DirectiveOwner;
use oxc_angular_compiler::ast::expression::ParsedEventType;
use oxc_angular_compiler::ast::r3::{R3BoundAttribute, R3BoundEvent};

use super::base::TcbOp;
use super::bindings::{Claimed, check_split_two_way_binding};
use super::codegen::{Comments, TcbExpr, TcbIdentifier, push_quoted, push_span, statement_buffer};
use super::context::Context;
use super::expression::{ANGULAR_CORE, EVENT_PARAMETER, ExpressionPlace, TcbExpressionTranslator};
use super::scope::Scope;
use crate::api::TcbDirectiveMetadata;
use crate::comments::ExpressionIdentifier;
use crate::expression::wrap_literal_map;

/// The type of `$event`.
#[derive(Clone, Copy)]
enum EventParamType<'e> {
    /// Generates code to infer the type of `$event` based on how the listener is registered.
    Infer,
    /// Declares the type of the `$event` parameter as `any`.
    Any,
    /// Declares this type.
    Type(&'e TcbExpr),
}

/// The name of the input whose changes an event reports, for one side of a two-way binding.
fn two_way_input_name<'n>(
    tcb: &Context<'_, '_, '_>,
    output: &'n R3BoundEvent<'_>,
) -> Option<&'n str> {
    output.name.strip_suffix("Change").filter(|_| tcb.config.check_type_of_output_events)
}

/// A `TcbOp` which generates code to check event bindings on an element that correspond with the
/// outputs of a directive.
///
/// Executing this operation returns nothing.
pub(crate) struct TcbDirectiveOutputsOp<'t, 'a> {
    pub(crate) node: DirectiveOwner<'t, 'a>,
    pub(crate) inputs: Option<&'t [R3BoundAttribute<'a>]>,
    pub(crate) outputs: &'t [R3BoundEvent<'a>],
    pub(crate) dir: &'t TcbDirectiveMetadata<'t>,
}

impl<'t, 'a> TcbOp<'t, 'a> for TcbDirectiveOutputsOp<'t, 'a> {
    const OPTIONAL: bool = false;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, scope: Scope) -> Option<TcbIdentifier> {
        let mut dir_id = None;

        for output in self.outputs {
            if output.event_type == ParsedEventType::LegacyAnimation {
                continue;
            }
            // TODO(alxhub): consider supporting multiple fields with the same property name for
            // outputs.
            let Some(field) = self.dir.outputs.get_by_binding_property_name(&output.name).next()
            else {
                continue;
            };

            if let (Some(input_name), Some(inputs)) = (two_way_input_name(tcb, output), self.inputs)
            {
                check_split_two_way_binding(input_name, output, inputs, tcb);
            }

            let dir_id =
                *dir_id.get_or_insert_with(|| Scope::resolve_directive(tcb, self.node, self.dir));
            let mut source = statement_buffer();
            dir_id.push_to(&mut source);
            source.push('[');
            push_quoted(&mut source, field.class_property_name());
            source.push(']');
            let output_field = Comments::of_span(tcb.offsets.span(output.key_span));

            if tcb.config.check_type_of_output_events {
                // For strict checking of directive events, generate a call to the `subscribe`
                // method on the directive's output field to let type information flow into the
                // handler function's `$event` parameter.
                output_field.push_to(&mut source);
                source.push_str(".subscribe(");
                push_event_handler(output, tcb, scope, EventParamType::Infer, None, &mut source);
                source.push(')');
                let comments = Comments::of_span(tcb.offsets.span(output.source_span));
                scope.add_statement(tcb, TcbExpr::with_comments(source, comments));
            } else {
                // If strict checking of directive events is disabled:
                //
                // * We still generate the access to the output field as a statement in the TCB so
                //   consumers of the `TemplateTypeChecker` can still find the node for the class
                //   member for the output.
                // * Emit a handler function where the `$event` parameter has an explicit `any`
                //   type.
                scope.add_statement(tcb, TcbExpr::with_comments(source, output_field));
                add_event_handler(output, tcb, scope, EventParamType::Any);
            }
        }
        None
    }
}

/// A `TcbOp` which generates code to check "unclaimed outputs" - event bindings on an element which
/// were not attributed to any directive or component, and are instead processed against the HTML
/// element itself.
///
/// Executing this operation returns nothing.
pub(crate) struct TcbUnclaimedOutputsOp<'t, 'a> {
    pub(crate) target: DirectiveOwner<'t, 'a>,
    pub(crate) outputs: &'t [R3BoundEvent<'a>],
    pub(crate) inputs: Option<&'t [R3BoundAttribute<'a>]>,
    pub(crate) claimed: Claimed<'t>,
    pub(crate) has_directives: bool,
    pub(crate) has_component: bool,
}

impl<'t, 'a> TcbOp<'t, 'a> for TcbUnclaimedOutputsOp<'t, 'a> {
    const OPTIONAL: bool = false;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, scope: Scope) -> Option<TcbIdentifier> {
        let mut el_id = None;
        let element = match self.target {
            DirectiveOwner::Element(element) => Some(element),
            _ => None,
        };

        for output in self.outputs {
            if self.claimed.has_output(&output.name) {
                // Skip this event handler as it was claimed by a directive.
                continue;
            }

            if let (Some(input_name), Some(inputs)) = (two_way_input_name(tcb, output), self.inputs)
                && check_split_two_way_binding(input_name, output, inputs, tcb)
            {
                // Skip this event handler as the error was already handled.
                continue;
            }

            if let Some(element) = element
                && tcb.config.check_unclaimed_event_names
                && self.has_directives
                && output.event_type == ParsedEventType::Regular
                && output.target.is_none()
            {
                tcb.dom_schema_checker.check_template_element_event(
                    tcb.id,
                    &element.name,
                    &output.name,
                    tcb.offsets.span(output.key_span),
                    tcb.schemas,
                    self.has_component,
                );
            }

            if output.event_type == ParsedEventType::LegacyAnimation {
                // Animation output bindings always have an `$event` parameter of type
                // `AnimationEvent`.
                if tcb.config.check_type_of_animation_events {
                    let ty =
                        tcb.env.reference_external_symbol("@angular/animations", "AnimationEvent");
                    add_event_handler(output, tcb, scope, EventParamType::Type(&ty));
                } else {
                    add_event_handler(output, tcb, scope, EventParamType::Any);
                }
            } else if output.event_type == ParsedEventType::Animation {
                let ty = tcb.env.reference_external_symbol(ANGULAR_CORE, "AnimationCallbackEvent");
                add_event_handler(output, tcb, scope, EventParamType::Type(&ty));
            } else if tcb.config.check_type_of_dom_events {
                // If strict checking of DOM events is enabled, generate a call to
                // `addEventListener` on the element instance so that TypeScript's type inference
                // for `HTMLElement.addEventListener` using `HTMLElementEventMap` to infer an
                // accurate type for `$event` depending on the event name. For unknown event names,
                // TypeScript resorts to the base `Event` type.
                let mut source = statement_buffer();
                // Only check for `window` and `document` since in theory any target can be passed.
                match output.target.as_deref() {
                    Some(target @ ("window" | "document")) => source.push_str(target),
                    _ => el_id
                        .get_or_insert_with(|| Scope::resolve_node(tcb, self.target))
                        .push_to(&mut source),
                }

                // By default the target of an event is `EventTarget | null`, because of bubbling
                // and custom events. This can be inconvenient in some common cases like `input`
                // elements since we don't have the ability to type cast in templates. We can
                // improve the type checking for some of these cases by inferring the target based
                // on the element it was bound to. We can only do this safely if the element is a
                // void element (e.g. `input` or `img`), because we know that it couldn't have
                // bubbled from a child. The event handler with the assertion would look as follows:
                //
                // ```
                // const _t1 = document.createElement('input');
                //
                // _t1.addEventListener('input', ($event) => {
                //   ɵassertType<typeof _t1>($event.target);
                //   handler($event.target);
                // });
                // ```
                let dom_event_assertion = (element.is_some_and(|element| element.is_void)
                    && tcb.config.allow_dom_event_assertion
                    && tcb.config.changes.has(Change::TargetsOfVoidElements))
                .then(|| {
                    let assert = tcb.env.reference_external_symbol(ANGULAR_CORE, "ɵassertType");
                    format!("{}<typeof {source}>({EVENT_PARAMETER}.target)", assert.print())
                });

                source.push_str(".addEventListener");
                push_span(&mut source, tcb.offsets.span(output.key_span));
                source.push('(');
                push_quoted(&mut source, &output.name);
                source.push_str(", ");
                push_event_handler(
                    output,
                    tcb,
                    scope,
                    EventParamType::Infer,
                    dom_event_assertion.as_deref(),
                    &mut source,
                );
                source.push(')');
                let comments = Comments::of_span(tcb.offsets.span(output.source_span));
                scope.add_statement(tcb, TcbExpr::with_comments(source, comments));
            } else {
                // If strict checking of DOM inputs is disabled, emit a handler function where the
                // `$event` parameter has an explicit `any` type.
                add_event_handler(output, tcb, scope, EventParamType::Any);
            }
        }
        None
    }
}

/// Adds the handler of an event as a statement.
fn add_event_handler<'t, 'a>(
    event: &'t R3BoundEvent<'a>,
    tcb: &mut Context<'_, 't, 'a>,
    scope: Scope,
    event_type: EventParamType<'_>,
) {
    let mut source = statement_buffer();
    push_event_handler(event, tcb, scope, event_type, None, &mut source);
    scope.add_statement(tcb, TcbExpr::new(source));
}

/// Creates an arrow function to be used as handler function for event bindings. The handler
/// function has a single parameter `$event` and the bound event's handler `AST` represented as a
/// TypeScript expression as its body (`tcbCreateEventHandler`).
///
/// When `event_type` is set to `Infer`, the `$event` parameter will not have an explicit type. This
/// allows for the created handler function to have its `$event` parameter's type inferred when it's
/// used as an argument to a contextually typed parameter.
fn push_event_handler<'t, 'a>(
    event: &'t R3BoundEvent<'a>,
    tcb: &mut Context<'_, 't, 'a>,
    scope: Scope,
    event_type: EventParamType<'_>,
    assertion_expression: Option<&str>,
    out: &mut String,
) {
    // An arrow function instead of a function expression preserves the `this` context.
    out.push('(');
    out.push_str(EVENT_PARAMETER);
    match event_type {
        EventParamType::Infer => {}
        EventParamType::Any => out.push_str(": any"),
        EventParamType::Type(ty) => {
            out.push_str(": ");
            ty.print_to(out);
        }
    }
    let identifier = Some((ExpressionIdentifier::EventParameter, None));
    Comments { identifier, ..Comments::NONE }.push_to(out);
    out.push_str("): any => ");

    // Obtain all guards that have been applied to the scope and its parents, as they have to be
    // repeated within the handler function for their narrowing to be in effect within the handler.
    // They wrap the body in an `if` statement.
    let start = out.len();
    out.push_str("{ if (");
    let has_guards = scope.push_guards(tcb, out);
    if has_guards {
        out.push_str(") ");
    } else {
        out.truncate(start);
    }

    out.push_str("{\n");
    if let Some(assertion_expression) = assertion_expression {
        out.push_str(assertion_expression);
        out.push_str(";\n");
    }
    // The handler can refer to `$event`.
    let start = out.len();
    TcbExpressionTranslator::new(tcb, scope, ExpressionPlace::EventHandler)
        .translate(&event.handler, out)
        .push_to(out);
    wrap_literal_map(out, start);
    out.push_str(";\n }");
    if has_guards {
        out.push_str(" }");
    }
}
