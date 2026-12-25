//! Ported from `@angular/compiler`, `src/typecheck/ops/inputs.ts`.

use oxc_angular_binder::dom_element_schema::DomElementSchemaRegistry;
use oxc_angular_binder::property_mapping::InputOrOutput;
use oxc_angular_binder::t2_api::DirectiveOwner;
use oxc_angular_compiler::ast::expression::BindingType;
use oxc_angular_compiler::ast::r3::R3BoundAttribute;

use super::base::TcbOp;
use super::bindings::{Claimed, TcbBoundValue, get_bound_attributes, push_widened_value};
use super::codegen::{
    Comments, TcbExpr, TcbIdentifier, declare_variable, push_quoted, statement_buffer,
};
use super::context::Context;
use super::expression::{ANGULAR_CORE, unwrap_writable_signal};
use super::scope::Scope;
use super::signal_forms::{
    CustomFormControlType, check_unsupported_field_bindings, expand_bound_attributes_for_field,
    is_custom_form_control_banned_input_field,
};
use crate::api::{TcbDirectiveMetadata, TcbInputMapping};

/// The symbol of the type that an `InputSignal` accepts (`R3Identifiers.InputSignalBrandWriteType`).
const INPUT_SIGNAL_BRAND_WRITE_TYPE: &str = "ɵINPUT_SIGNAL_BRAND_WRITE_TYPE";

/// Whether an object key has to be written as a string (`isUnsafeObjectKey` of
/// `render3/view/util.ts`).
pub(crate) fn is_unsafe_object_key(key: &str) -> bool {
    key.contains(['-', '.'])
}

/// A `TcbOp` which generates code to check input bindings on an element that correspond with the
/// members of a directive.
///
/// Executing this operation returns nothing.
pub(crate) struct TcbDirectiveInputsOp<'t, 'a> {
    pub(crate) node: DirectiveOwner<'t, 'a>,
    pub(crate) dir: &'t TcbDirectiveMetadata<'t>,
    pub(crate) is_form_control: bool,
    pub(crate) custom_form_control_type: Option<CustomFormControlType>,
}

impl<'t, 'a> TcbOp<'t, 'a> for TcbDirectiveInputsOp<'t, 'a> {
    const OPTIONAL: bool = false;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, scope: Scope) -> Option<TcbIdentifier> {
        let mut dir_id = None;

        // TODO(joost): report duplicate properties
        let mut seen_required_inputs = Vec::new();
        let mut bound_attrs = get_bound_attributes(tcb, self.dir, self.node);

        if self.custom_form_control_type.is_some() {
            check_unsupported_field_bindings(
                self.node,
                tcb,
                is_custom_form_control_banned_input_field,
            );
        }

        if self.custom_form_control_type.is_some() || self.is_form_control {
            expand_bound_attributes_for_field(
                tcb,
                self.dir,
                self.node,
                self.custom_form_control_type,
                &mut bound_attrs,
            );
        }

        for attr in bound_attrs {
            // For bound inputs, the property is assigned the binding expression.
            let mut assignment = String::from("(");
            let comments = push_widened_value(attr.value, &mut assignment, tcb, scope);
            comments.push_to(&mut assignment);
            assignment.push(')');
            tcb.wrapped(comments);

            for input in self.dir.inputs.get_by_binding_property_name(attr.input_name) {
                let field_name = input.binding.class_property_name;
                if input.required {
                    seen_required_inputs.push(field_name);
                }

                // The assignment is extended by assigning it into the target expression.
                let Some(mut target) =
                    self.push_target(tcb, scope, input, attr.key_span, &mut dir_id)
                else {
                    continue;
                };

                // For signal inputs, we unwrap the target `InputSignal`. Note that
                // we intentionally do the following things:
                //   1. keep the direct access to `dir.[field]` so that modifiers are honored.
                //   2. follow the existing pattern where multiple targets assign a single
                //      expression. This is a significant requirement for language service
                //      auto-completion.
                if input.binding.is_signal {
                    let input_signal_brand_write_symbol = tcb
                        .env
                        .reference_external_symbol(ANGULAR_CORE, INPUT_SIGNAL_BRAND_WRITE_TYPE);
                    target.push('[');
                    input_signal_brand_write_symbol.print_to(&mut target);
                    target.push(']');
                }

                if let Some(key_span) = attr.key_span {
                    Comments::of_span(key_span).push_to(&mut target);
                }
                target.push_str(" = ");

                // Two-way bindings accept `T | WritableSignal<T>` so we have to unwrap the value.
                if attr.is_two_way_binding && tcb.config.allow_signals_in_two_way_bindings {
                    assignment =
                        unwrap_writable_signal(&TcbExpr::new(assignment), tcb).into_string();
                }
                target.push_str(&assignment);
                assignment = target;
            }

            let mut comments = Comments::of_span(attr.source_span);
            // Ignore diagnostics for text attributes if configured to do so.
            comments.ignores_diagnostics = !tcb.config.check_type_of_attributes
                && matches!(attr.value, TcbBoundValue::Text(_));
            scope.add_statement(tcb, TcbExpr::with_comments(assignment, comments));
        }

        self.check_required_inputs(tcb, &seen_required_inputs);
        None
    }
}

impl<'t, 'a> TcbDirectiveInputsOp<'t, 'a> {
    /// The expression that a field of the directive is set through. `None` if there is none.
    fn push_target(
        &self,
        tcb: &mut Context<'_, 't, 'a>,
        scope: Scope,
        input: &TcbInputMapping<'t>,
        key_span: Option<oxc_angular_binder::offsets::SourceRange>,
        dir_id: &mut Option<TcbIdentifier>,
    ) -> Option<String> {
        let field_name = input.binding.class_property_name;
        let is_string_literal = self.dir.string_literal_input_fields.contains(&field_name);

        // Note: There is no special logic for transforms/coercion with signal inputs.
        // For signal inputs, a `transform_type` will never be set as we do not capture
        // the transform in the compiler metadata. Signal inputs incorporate their
        // transform write type into their member type, and we extract it below when
        // setting the `WriteT` of such `InputSignalWithTransform<_, WriteT>`.

        if self.dir.coerced_input_fields.contains(&field_name) {
            let ty = if let Some(transform_type) = input.transform_type {
                transform_type.to_string()
            } else {
                // The input has a coercion declaration which should be used instead of assigning
                // the expression into the input field directly. To achieve this, a variable is
                // declared with a type of `typeof Directive.ngAcceptInputType_fieldName` which is
                // then used as target of the assignment.
                let mut ty = String::from("typeof ");
                tcb.env.reference_tcb_value(&self.dir.reference).print_to(&mut ty);
                if is_unsafe_object_key(field_name) {
                    ty.push('[');
                    push_quoted(&mut ty, &format!("ngAcceptInputType_{field_name}"));
                    ty.push(']');
                } else {
                    ty.push_str(".ngAcceptInputType_");
                    ty.push_str(field_name);
                }
                ty
            };
            let id = TcbExpr::from(tcb.allocate_id());
            scope.add_statement(tcb, declare_variable(&id, TcbExpr::new(ty)));
            return Some(id.into_string());
        }

        if self.dir.undeclared_input_fields.contains(&field_name) {
            // If no coercion declaration is present nor is the field declared (i.e. the input is
            // declared in a `@Directive` or `@Component` decorator's `inputs` property) there is no
            // assignment target available, so this field is skipped.
            return None;
        }

        let dir_id =
            *dir_id.get_or_insert_with(|| Scope::resolve_directive(tcb, self.node, self.dir));
        let mut target = statement_buffer();

        if !tcb.config.honor_access_modifiers_for_input_bindings
            && self.dir.restricted_input_fields.contains(&field_name)
        {
            // If strict checking of access modifiers is disabled and the field is restricted
            // (i.e. private/protected/readonly), generate an assignment into a temporary variable
            // that has the type of the field. This achieves type-checking but circumvents the
            // access modifiers.
            let id = TcbExpr::from(tcb.allocate_id());
            // Note: the indexed access type is used rather than a type query with a qualified name
            // (`typeof _t1.fieldName`) because, unlike the latter, it widens fresh literal types of
            // `readonly` fields (e.g. `@Input() readonly showBadge = false;` must still accept a
            // `true` binding).
            target.push_str("(typeof ");
            dir_id.push_to(&mut target);
            target.push_str(")[");
            push_quoted(&mut target, field_name);
            target.push(']');
            scope.add_statement(tcb, declare_variable(&id, TcbExpr::new(target)));

            if let Some(key_span) = key_span.filter(|_| !is_string_literal) {
                // TypeScript does not treat the string literal in the indexed access type as a
                // reference to the class member, so emit a separate type query with a qualified
                // name that keeps a TypeScript-visible reference to the input's class member. The
                // language service relies on it e.g. to find references to a `readonly` input.
                // Reading the field is an error if it is private/protected, so diagnostics are
                // ignored for this statement; the assignment into the temporary variable remains
                // fully type-checked. Non-identifier field names cannot be expressed as a type
                // query and are skipped.
                let mut query = String::from("null! as typeof ");
                dir_id.push_to(&mut query);
                query.push('.');
                query.push_str(field_name);
                let query =
                    TcbExpr::new(query).mark_ignore_diagnostics().add_parse_span_info(key_span);
                scope.add_statement(tcb, query);
            }
            return Some(id.into_string());
        }

        // To get errors assign directly to the fields on the instance, using property access
        // when possible. String literal fields may not be valid JS identifiers so we use
        // literal element access instead for those cases.
        dir_id.push_to(&mut target);
        if is_string_literal {
            target.push('[');
            push_quoted(&mut target, field_name);
            target.push(']');
        } else {
            target.push('.');
            target.push_str(field_name);
        }
        Some(target)
    }

    fn check_required_inputs(&self, tcb: &mut Context<'_, 't, 'a>, seen_required_inputs: &[&str]) {
        let missing: Vec<_> = self
            .dir
            .inputs
            .iter()
            .filter(|input| input.required)
            .filter(|input| !seen_required_inputs.contains(&input.class_property_name()))
            .map(InputOrOutput::binding_property_name)
            .collect();
        if !missing.is_empty() {
            tcb.oob_recorder.missing_required_inputs(
                tcb.id,
                self.node,
                self.dir.name,
                self.dir.is_component,
                &missing,
            );
        }
    }
}

/// A `TcbOp` which generates code to check "unclaimed inputs" - bindings on an element which were
/// not attributed to any directive or component, and are instead processed against the HTML element
/// itself.
///
/// Currently, only the expressions of these bindings are checked. The targets of the bindings are
/// checked against the DOM schema via a `TcbDomSchemaCheckerOp`.
///
/// Executing this operation returns nothing.
pub(crate) struct TcbUnclaimedInputsOp<'t, 'a> {
    pub(crate) inputs: &'t [R3BoundAttribute<'a>],
    pub(crate) target: DirectiveOwner<'t, 'a>,
    pub(crate) claimed: Claimed<'t>,
}

impl<'t, 'a> TcbOp<'t, 'a> for TcbUnclaimedInputsOp<'t, 'a> {
    const OPTIONAL: bool = false;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, scope: Scope) -> Option<TcbIdentifier> {
        // `self.inputs` contains only those bindings not matched by any directive. These bindings
        // go to the element itself.
        let mut el_id = None;

        for binding in self.inputs {
            let is_property_binding =
                matches!(binding.binding_type, BindingType::Property | BindingType::TwoWay);
            if is_property_binding && self.claimed.has_input(&binding.name) {
                // Skip this binding as it was claimed by a directive.
                continue;
            }

            let mut source = statement_buffer();
            let comments = push_widened_value(
                TcbBoundValue::Expression(&binding.value),
                &mut source,
                tcb,
                scope,
            );
            let mut expr = TcbExpr::with_comments(source, comments);

            // Otherwise it is a binding to an animation, attribute, class or style. For now, only
            // validate the right-hand side of the expression.
            // TODO: properly check class and style bindings.
            if tcb.config.check_type_of_dom_bindings
                && is_property_binding
                && !matches!(binding.name.as_str(), "style" | "class")
            {
                let el_id = *el_id.get_or_insert_with(|| Scope::resolve_node(tcb, self.target));
                // A direct binding to a property.
                let property_name = DomElementSchemaRegistry::new(tcb.config.changes)
                    .get_mapped_prop_name(&binding.name);
                let mut statement = statement_buffer();
                el_id.push_to(&mut statement);
                statement.push('[');
                push_quoted(&mut statement, property_name);
                statement.push_str("] = (");
                expr.print_to(&mut statement);
                statement.push(')');
                tcb.wrapped(expr.comments());
                let comments = Comments::of_span(tcb.offsets.span(binding.source_span));
                expr = TcbExpr::with_comments(statement, comments);
            }
            scope.add_statement(tcb, expr);
        }
        None
    }
}
