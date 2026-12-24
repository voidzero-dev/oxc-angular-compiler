//! Ported from `@angular/compiler`, `src/typecheck/ops/signal_forms.ts`.

use oxc_angular_binder::changes::{Change, Changes};
use oxc_angular_binder::t2_api::DirectiveOwner;
use oxc_angular_compiler::AngularExpression;
use oxc_angular_compiler::ast::expression::BindingType;
use oxc_angular_compiler::ast::r3::{R3BoundAttribute, R3Element};

use super::base::TcbOp;
use super::bindings::{TcbBoundAttribute, TcbBoundValue, attributes_of, inputs_of};
use super::codegen::{Comments, TcbExpr, TcbIdentifier, declare_variable};
use super::context::Context;
use super::expression::{push_tcb_expression, tcb_expression};
use super::scope::Scope;
use crate::api::TcbDirectiveMetadata;

/// The kind of a custom form control.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum CustomFormControlType {
    /// It has a model `value`.
    Value,
    /// It has a model `checked`.
    Checkbox,
}

/// Names of the input fields on custom controls.
///
/// Should be kept in sync with the `FormUiControl` bindings,
/// defined in `packages/forms/signals/src/api/control.ts`.
const FORM_CONTROL_INPUT_FIELDS: [&str; 16] = [
    "errors",
    "dirty",
    "disabled",
    "disabledReasons",
    "hidden",
    "invalid",
    "name",
    "pending",
    "readonly",
    "touched",
    "max",
    "maxLength",
    "min",
    "minLength",
    "pattern",
    "required",
];

/// Names of input fields to which users aren't allowed to bind when using a `field` directive.
pub(crate) fn is_custom_form_control_banned_input_field(name: &str) -> bool {
    FORM_CONTROL_INPUT_FIELDS.contains(&name) || matches!(name, "value" | "checked")
}

/// Names of the fields that are optional on a control.
///
/// Should be kept in sync with the `FormUiControl` bindings,
/// defined in `packages/forms/signals/src/api/control.ts`.
fn is_form_control_optional_field(name: &str) -> bool {
    matches!(name, "max" | "maxLength" | "min" | "minLength")
}

/// The binding `[formField]` of a node, which was `[field]` before.
fn field_binding<'t, 'a>(
    tcb: &Context<'_, 't, 'a>,
    node: DirectiveOwner<'t, 'a>,
) -> Option<&'t R3BoundAttribute<'a>> {
    let changes = tcb.config.changes;
    inputs_of(node).iter().find(|input| {
        input.binding_type == BindingType::Property && is_field_input(&input.name, changes)
    })
}

/// Whether the directive of signal forms has the input `name`.
fn is_field_input(name: &str, changes: Changes) -> bool {
    match name {
        "formField" => changes.has(Change::FormFieldDirective),
        "field" => changes.has(Change::SignalForms) && !changes.has(Change::NoFieldDirective),
        _ => false,
    }
}

/// A `TcbOp` which constructs an instance of the signal forms `FormField` directive on a native
/// element.
pub(crate) struct TcbNativeFieldOp<'t, 'a> {
    pub(crate) node: &'t R3Element<'a>,
    pub(crate) input_type: Option<&'t str>,
}

impl TcbNativeFieldOp<'_, '_> {
    /// Whether the host element has a dynamic `type` binding, meaning we cannot
    /// statically determine the input type.
    fn has_dynamic_type(&self) -> bool {
        self.input_type.is_none()
            && self.node.inputs.iter().any(|input| {
                matches!(input.binding_type, BindingType::Property | BindingType::Attribute)
                    && input.name == "type"
            })
    }

    /// Bindings that aren't supported on signal form fields.
    fn is_unsupported_binding_field(
        &self,
        name: &str,
        has_dynamic_type: bool,
        changes: Changes,
    ) -> bool {
        let is_possibly_date_or_time = has_dynamic_type
            || matches!(
                self.input_type,
                Some("date" | "time" | "month" | "week" | "datetime-local")
            );
        match name {
            "min" | "max" if changes.has(Change::LimitsOfDateInputs) => !is_possibly_date_or_time,
            "value" => self.input_type != Some("radio"),
            "checked" | "maxlength" | "minlength" => true,
            _ => FORM_CONTROL_INPUT_FIELDS.contains(&name),
        }
    }

    /// The type that the value of the field must have. `None` signals the invariant check for
    /// text-like inputs.
    fn get_expected_type_from_dom_node(
        &self,
        has_dynamic_type: bool,
        changes: Changes,
    ) -> Option<&'static str> {
        match self.node.name.as_str() {
            // `<textarea>` and `<select>` are always strings.
            "textarea" | "select" => return Some("string"),
            "input" => {}
            _ => return Some("never"),
        }
        match self.input_type {
            Some("checkbox") => Some("boolean"),
            Some("radio") => Some("string"),
            Some("number" | "range" | "datetime-local") => {
                Some(if changes.has(Change::NullInNumberInputs) {
                    "string | number | null"
                } else {
                    "string | number"
                })
            }
            Some("date" | "month" | "time" | "week") => Some("string | number | Date | null"),
            // If the type is dynamic, check it as if it can be any of the types above.
            _ if has_dynamic_type => Some("string | number | boolean | Date | null"),
            Some("text") | None if changes.has(Change::NumbersInTextInputs) => None,
            _ => Some("string"),
        }
    }
}

impl<'t, 'a> TcbOp<'t, 'a> for TcbNativeFieldOp<'t, 'a> {
    const OPTIONAL: bool = false;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, scope: Scope) -> Option<TcbIdentifier> {
        let node = DirectiveOwner::Element(self.node);
        // There is no binding only if there's something like `<input formField="static"/>`
        // which will be caught by the input type checking of the `FormField` directive.
        let field_binding = field_binding(tcb, node)?;

        let has_dynamic_type = self.has_dynamic_type();
        let changes = tcb.config.changes;
        check_unsupported_field_bindings(node, tcb, |name| {
            self.is_unsupported_binding_field(name, has_dynamic_type, changes)
        });

        let expected_type =
            self.get_expected_type_from_dom_node(has_dynamic_type, tcb.config.changes);

        // Create a variable with the expected type and check that the field value is assignable,
        // e.g. `var t1 = null! as string | number; t1 = f().value()`.
        //
        // For text-like <input> elements, use an invariant check on the value signal.
        // WritableSignal<T> is invariant in T, so assigning it to a union of structural types
        // gives us exact type matching: only Field<string> or Field<number|null> are accepted.
        let mut value = String::from(" = ");
        push_field_value_signal(&field_binding.value, &mut value, tcb, scope);
        let ty = match expected_type {
            Some(ty) => {
                value.push_str("()");
                ty
            }
            None => {
                "{ (): string; set: (v: string) => void; } | \
                 { (): number | null; set: (v: number | null) => void; }"
            }
        };
        let span = field_binding.value_span.unwrap_or(field_binding.source_span);
        push_assignment(&value, ty, Comments::of_span(tcb.offsets.span(span)), tcb, scope);
        None
    }
}

/// Declares a variable with a type and assigns a value to it. `value` starts with ` = `.
fn push_assignment(
    value: &str,
    ty: &str,
    comments: Comments,
    tcb: &mut Context<'_, '_, '_>,
    scope: Scope,
) {
    let id = TcbExpr::from(tcb.allocate_id());
    let assignment = TcbExpr::with_comments(id.print() + value, comments);
    scope.add_statement(tcb, declare_variable(&id, TcbExpr::new(ty)));
    scope.add_statement(tcb, assignment);
}

/// A variation of the `TcbNativeFieldOp` with specific logic for radio buttons.
pub(crate) struct TcbNativeRadioButtonFieldOp<'t, 'a> {
    pub(crate) node: &'t R3Element<'a>,
}

impl<'t, 'a> TcbOp<'t, 'a> for TcbNativeRadioButtonFieldOp<'t, 'a> {
    const OPTIONAL: bool = false;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, scope: Scope) -> Option<TcbIdentifier> {
        TcbNativeFieldOp { node: self.node, input_type: Some("radio") }.execute(tcb, scope);

        let value_binding = self
            .node
            .inputs
            .iter()
            .find(|attr| attr.binding_type == BindingType::Property && attr.name == "value")?;

        // Include an additional expression to check that the `value` is a string.
        let id = TcbExpr::from(tcb.allocate_id());
        let mut assignment = id.print();
        assignment.push_str(" = ");
        tcb_expression(&value_binding.value, tcb, scope).print_to(&mut assignment);
        let comments = Comments::of_span(tcb.offsets.span(value_binding.source_span));
        scope.add_statement(tcb, declare_variable(&id, TcbExpr::new("string")));
        scope.add_statement(tcb, TcbExpr::with_comments(assignment, comments));
        None
    }
}

/// Expands the set of bound inputs with the ones from custom field directives.
pub(crate) fn expand_bound_attributes_for_field<'t, 'a>(
    tcb: &Context<'_, 't, 'a>,
    directive: &TcbDirectiveMetadata<'_>,
    node: DirectiveOwner<'t, 'a>,
    custom_form_control_type: Option<CustomFormControlType>,
    bound_attributes: &mut Vec<TcbBoundAttribute<'t, 'a>>,
) {
    let Some(field_binding) = field_binding(tcb, node) else { return };
    let primary_input = match custom_form_control_type {
        Some(CustomFormControlType::Value) => Some("value"),
        Some(CustomFormControlType::Checkbox) => Some("checked"),
        None => None,
    };
    let inputs = primary_input.map(|name| (name, "value", FieldAccess::Read)).into_iter().chain(
        FORM_CONTROL_INPUT_FIELDS.map(|name| {
            // Some fields can be optional so we need to invoke them using a `SafeCall`.
            let is_optional = is_form_control_optional_field(name);
            (name, name, if is_optional { FieldAccess::SafeCall } else { FieldAccess::Call })
        }),
    );
    for (input_name, property, access) in inputs {
        if !directive.inputs.has_binding_property_name(input_name) {
            continue;
        }
        let value = SyntheticFieldValue { binding: field_binding, property, access };
        bound_attributes.push(TcbBoundAttribute {
            value: TcbBoundValue::Field(value),
            source_span: tcb.offsets.span(field_binding.source_span),
            key_span: Some(tcb.offsets.span(field_binding.key_span)),
            input_name,
            is_two_way_binding: access == FieldAccess::Read,
        });
    }
}

/// How the property of a field is read.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FieldAccess {
    /// `field().name`, for the primary input.
    Read,
    /// `field().name()`.
    Call,
    /// `field().name?.()`.
    SafeCall,
}

/// The value that a `[formField]` binding gives to an input of a custom control: the expression of
/// the binding, called, and a property of the result.
///
/// Upstream makes AST nodes for it, all with the span of the binding's value, and translates them.
/// This writes the text of their translation.
#[derive(Clone, Copy)]
pub(crate) struct SyntheticFieldValue<'t, 'a> {
    binding: &'t R3BoundAttribute<'a>,
    property: &'static str,
    access: FieldAccess,
}

impl<'t, 'a> SyntheticFieldValue<'t, 'a> {
    /// Appends the expression to `out`, and returns its comments.
    pub(crate) fn push_to(
        self,
        out: &mut String,
        tcb: &mut Context<'_, 't, 'a>,
        scope: Scope,
    ) -> Comments {
        let comments = Comments::of_span(tcb.offsets.value_text_span(self.binding));
        let is_strict = tcb.config.strict_safe_navigation_types;
        out.push_str(match self.access {
            FieldAccess::Call => "(",
            FieldAccess::Read => "((",
            FieldAccess::SafeCall if is_strict => "(((",
            FieldAccess::SafeCall => "((((",
        });
        push_tcb_expression(&self.binding.value, out, tcb, scope).push_to(out);
        out.push_str("()");
        comments.push_to(out);
        out.push_str(").");
        out.push_str(self.property);
        comments.push_to(out);
        match self.access {
            FieldAccess::Read => out.push(')'),
            FieldAccess::Call => out.push_str("()"),
            FieldAccess::SafeCall => {
                out.push(')');
                comments.push_to(out);
                out.push_str(if is_strict { ")?.()" } else { ")!() as any)" });
            }
        }
        comments
    }
}

fn is_field_directive(meta: &TcbDirectiveMetadata<'_>, changes: Changes) -> bool {
    // Fast path, relevant for all external users, and a slightly slower, but more accurate path.
    // Fallback for internal / local compilation where we don't have the exact module.
    let is_field = match meta.name {
        "FormField" => changes.has(Change::FormFieldDirective),
        "Field" => changes.has(Change::SignalForms) && !changes.has(Change::NoFieldDirective),
        _ => false,
    };
    is_field
        && (meta.reference.module_name == Some("@angular/forms/signals")
            || meta.has_ng_field_directive)
}

/// Determines if a directive is a custom field and its type.
pub(crate) fn get_custom_field_directive_type(
    meta: &TcbDirectiveMetadata<'_>,
) -> Option<CustomFormControlType> {
    if has_model_input("value", "valueChange", meta) {
        Some(CustomFormControlType::Value)
    } else if has_model_input("checked", "checkedChange", meta) {
        Some(CustomFormControlType::Checkbox)
    } else {
        None
    }
}

/// The element if a directive usage is on a native field (`isNativeField`).
pub(crate) fn native_field<'t, 'a>(
    dir: &TcbDirectiveMetadata<'_>,
    node: DirectiveOwner<'t, 'a>,
    all_directive_matches: &[&TcbDirectiveMetadata<'_>],
    changes: Changes,
) -> Option<&'t R3Element<'a>> {
    // Only applies to the `FormField` directive.
    if !is_field_directive(dir, changes) {
        return None;
    }

    // Only applies to input, select and textarea elements.
    let DirectiveOwner::Element(element) = node else { return None };
    if !matches!(element.name.as_str(), "input" | "select" | "textarea") {
        return None;
    }

    // Only applies if there are no custom fields or ControlValueAccessors.
    let is_native = |meta: &&TcbDirectiveMetadata<'_>| {
        get_custom_field_directive_type(meta).is_none() && !is_control_value_accessor_like(meta)
    };
    all_directive_matches.iter().all(is_native).then_some(element)
}

/// Determines if a directive is shaped like a `ControlValueAccessor`. Note that this isn't
/// 100% reliable, because we don't know if the directive was actually provided at runtime.
fn is_control_value_accessor_like(meta: &TcbDirectiveMetadata<'_>) -> bool {
    ["writeValue", "registerOnChange", "registerOnTouched"]
        .iter()
        .all(|method| meta.public_methods.contains(method))
}

/// Checks whether a node has bindings that aren't supported on fields.
pub(crate) fn check_unsupported_field_bindings<'t, 'a>(
    node: DirectiveOwner<'t, 'a>,
    tcb: &mut Context<'_, 't, 'a>,
    is_unsupported: impl Fn(&str) -> bool,
) {
    for input in inputs_of(node) {
        let is_unsupported = match input.binding_type {
            BindingType::Property => is_unsupported(&input.name),
            BindingType::TwoWay => {
                tcb.config.changes.has(Change::TwoWayBindingsOfFormFields)
                    && is_unsupported(&input.name)
            }
            BindingType::Attribute => is_unsupported(&input.name.to_lowercase()),
            _ => false,
        };
        if is_unsupported {
            tcb.oob_recorder.form_field_unsupported_binding(tcb.id, input.into());
        }
    }
    for attribute in attributes_of(node) {
        if is_unsupported(&attribute.name.to_lowercase()) {
            tcb.oob_recorder.form_field_unsupported_binding(tcb.id, attribute.into());
        }
    }
}

/// Appends an expression that extracts the value signal of a field binding (without calling it).
fn push_field_value_signal<'t, 'a>(
    expression: &'t AngularExpression<'a>,
    out: &mut String,
    tcb: &mut Context<'_, 't, 'a>,
    scope: Scope,
) {
    // Unwraps the field, e.g. `[field]="f"` turns into `f()`.
    push_tcb_expression(expression, out, tcb, scope).push_to(out);
    out.push_str("()");
    // Note: we ignore diagnostics on this call, because it might not be callable
    // (e.g. `undefined` is passed in). Whether the value conforms to `FieldTree` is
    // checked using the common inputs op.
    Comments { ignores_diagnostics: true, ..Comments::NONE }.push_to(out);

    // Extract the value signal from the field, e.g. `f().value` (not called).
    out.push_str(".value");
}

/// Checks whether a directive has a model-like input with a specific name.
fn has_model_input(name: &str, event_name: &str, meta: &TcbDirectiveMetadata<'_>) -> bool {
    meta.inputs.has_binding_property_name(name)
        && meta.outputs.has_binding_property_name(event_name)
}

/// Determines whether a node is a form control based on its matching directives.
///
/// A node is a form control if it has a matching `FormField` directive, and no other directives
/// match the `field` input.
pub(crate) fn is_form_control(
    all_directive_matches: &[&TcbDirectiveMetadata<'_>],
    changes: Changes,
) -> bool {
    let input = if changes.has(Change::FormFieldDirective) { "formField" } else { "field" };
    let mut matches = all_directive_matches
        .iter()
        .filter(|meta| meta.inputs.has_binding_property_name(input))
        .peekable();
    matches.peek().is_some() && matches.all(|meta| is_field_directive(meta, changes))
}
