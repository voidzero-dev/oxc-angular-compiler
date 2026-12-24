//! Ported from `@angular/compiler`, `src/typecheck/ops/bindings.ts`.

use oxc_angular_binder::changes::Change;
use oxc_angular_binder::directive_matching::{self, CssSelector};
use oxc_angular_binder::offsets::SourceRange;
use oxc_angular_binder::t2_api::{DirectiveOwner, ElementOrTemplate, MatchSource};
use oxc_angular_compiler::AngularExpression;
use oxc_angular_compiler::ast::expression::BindingType;
use oxc_angular_compiler::ast::r3::{
    R3BoundAttribute, R3BoundEvent, R3Template, R3TemplateAttr, R3TextAttribute,
};
use oxc_angular_compiler::parser::html::split_ns_name;

use super::codegen::{Comments, push_quoted};
use super::context::{Context, TcbBindingConsumer, TcbDirectives};
use super::expression::push_tcb_expression;
use super::scope::Scope;
use super::signal_forms::SyntheticFieldValue;
use crate::api::TcbDirectiveMetadata;
use crate::expression::Operand;
use crate::oob::TwoWayBindingConsumer;

/// The value of an attribute.
#[derive(Clone, Copy)]
pub(crate) enum TcbBoundValue<'t, 'a> {
    /// The value of a text attribute.
    Text(&'t str),
    /// The expression of a binding.
    Expression(&'t AngularExpression<'a>),
    /// The value that a `[formField]` binding gives to an input.
    Field(SyntheticFieldValue<'t, 'a>),
}

/// An attribute that sets inputs of a directive.
pub(crate) struct TcbBoundAttribute<'t, 'a> {
    pub(crate) value: TcbBoundValue<'t, 'a>,
    pub(crate) source_span: SourceRange,
    pub(crate) key_span: Option<SourceRange>,
    /// The name of the inputs. `directive.inputs.get_by_binding_property_name` has them.
    pub(crate) input_name: &'t str,
    pub(crate) is_two_way_binding: bool,
}

/// The names of the inputs and outputs of the directives on an element. Upstream collects them in
/// sets, `claimedInputs` and `claimedOutputs`.
#[derive(Clone)]
pub(crate) struct Claimed<'t>(pub(crate) Option<TcbDirectives<'t>>);

impl Claimed<'_> {
    pub(crate) fn has_input(&self, name: &str) -> bool {
        self.directives().any(|directive| directive.inputs.has_binding_property_name(name))
    }

    pub(crate) fn has_output(&self, name: &str) -> bool {
        self.directives().any(|directive| directive.outputs.has_binding_property_name(name))
    }

    /// Whether the selector of a directive has an attribute of that name.
    pub(crate) fn has_selector_attribute(&self, name: &str) -> bool {
        self.directives()
            .filter(|directive| directive.match_source == MatchSource::Selector)
            .filter_map(|directive| directive.selector)
            .flat_map(CssSelector::parse)
            // Names and values take turns.
            .any(|selector| selector.attrs.iter().step_by(2).any(|attribute| attribute == name))
    }

    fn directives(&self) -> impl Iterator<Item = &TcbDirectiveMetadata<'_>> {
        self.0.iter().flat_map(|directives| directives.iter().copied())
    }
}

/// The bindings of a node (`node.inputs`, or `node.bindings` of a host element).
pub(crate) fn inputs_of<'t, 'a>(node: DirectiveOwner<'t, 'a>) -> &'t [R3BoundAttribute<'a>] {
    match node {
        DirectiveOwner::Element(node) => &node.inputs,
        DirectiveOwner::Template(node) => &node.inputs,
        DirectiveOwner::Component(node) => &node.inputs,
        DirectiveOwner::Directive(node) => &node.inputs,
        DirectiveOwner::HostElement(node) => &node.bindings,
    }
}

/// The text attributes of a node. A host element has none.
pub(crate) fn attributes_of<'t, 'a>(node: DirectiveOwner<'t, 'a>) -> &'t [R3TextAttribute<'a>] {
    match node {
        DirectiveOwner::Element(node) => &node.attributes,
        DirectiveOwner::Template(node) => &node.attributes,
        DirectiveOwner::Component(node) => &node.attributes,
        DirectiveOwner::Directive(node) => &node.attributes,
        DirectiveOwner::HostElement(_) => &[],
    }
}

/// The events of a node (`node.outputs`, or `node.listeners` of a host element).
pub(crate) fn outputs_of<'t, 'a>(node: DirectiveOwner<'t, 'a>) -> &'t [R3BoundEvent<'a>] {
    match node {
        DirectiveOwner::Element(node) => &node.outputs,
        DirectiveOwner::Template(node) => &node.outputs,
        DirectiveOwner::Component(node) => &node.outputs,
        DirectiveOwner::Directive(node) => &node.outputs,
        DirectiveOwner::HostElement(node) => &node.listeners,
    }
}

/// `isNgTemplate` of `ml_parser/tags.ts`.
pub(crate) fn is_ng_template(tag_name: &str) -> bool {
    split_ns_name(tag_name).1 == "ng-template"
}

/// Whether a template is an explicitly written `<ng-template>` element (as opposed to a structural
/// directive's microsyntax which also gets converted into a template).
pub(crate) fn is_explicit_ng_template(template: &R3Template<'_>) -> bool {
    template.tag_name.as_deref().is_some_and(is_ng_template)
}

pub(crate) fn get_bound_attributes<'t, 'a>(
    tcb: &Context<'_, 't, 'a>,
    directive: &TcbDirectiveMetadata<'_>,
    node: DirectiveOwner<'t, 'a>,
) -> Vec<TcbBoundAttribute<'t, 'a>> {
    let offsets = tcb.offsets;
    // The attributes of a `*directive` have spans that are made from those of expressions.
    let map = |span, is_moved| if is_moved { offsets.moved_span(span) } else { offsets.span(span) };

    let bound = |attr: &'t R3BoundAttribute<'a>, is_moved: bool| {
        // Skip non-property bindings, and the attribute if the directive does not have an input
        // for it.
        if !matches!(attr.binding_type, BindingType::Property | BindingType::TwoWay)
            || !directive.inputs.has_binding_property_name(&attr.name)
        {
            return None;
        }
        Some(TcbBoundAttribute {
            value: TcbBoundValue::Expression(&attr.value),
            source_span: map(attr.source_span, is_moved),
            key_span: Some(map(attr.key_span, is_moved)),
            input_name: &attr.name,
            is_two_way_binding: attr.binding_type == BindingType::TwoWay,
        })
    };
    let text = |attr: &'t R3TextAttribute<'a>, is_moved: bool| {
        if !directive.inputs.has_binding_property_name(&attr.name) {
            return None;
        }
        Some(TcbBoundAttribute {
            value: TcbBoundValue::Text(&attr.value),
            source_span: map(attr.source_span, is_moved),
            key_span: attr.key_span.map(|span| map(span, is_moved)),
            input_name: &attr.name,
            is_two_way_binding: false,
        })
    };

    let mut bound_inputs = Vec::new();
    let template = match node {
        DirectiveOwner::Template(template) => Some(template),
        _ => None,
    };
    // The inputs and attributes of a `*directive` are those of the element that has it.
    let has_only_microsyntax = tcb.config.changes.has(Change::OnlyMicrosyntaxInputs);
    let has_own_bindings = template.is_none_or(|template| {
        let tag_name = template.tag_name.as_deref();
        directive_matching::is_explicit_ng_template(tag_name, tcb.config.changes)
    });
    if !has_only_microsyntax || has_own_bindings {
        bound_inputs.extend(inputs_of(node).iter().filter_map(|attr| bound(attr, false)));
        bound_inputs.extend(attributes_of(node).iter().filter_map(|attr| text(attr, false)));
    }
    for attr in template.iter().flat_map(|node| &node.template_attrs) {
        bound_inputs.extend(match attr {
            R3TemplateAttr::Bound(attr) => bound(attr, true),
            R3TemplateAttr::Text(attr) => text(attr, true),
        });
    }
    bound_inputs
}

/// Whether an event is one side of a two-way binding whose other side is an input of another
/// target, which it reports.
pub(crate) fn check_split_two_way_binding<'t, 'a>(
    input_name: &str,
    output: &'t R3BoundEvent<'a>,
    inputs: &'t [R3BoundAttribute<'a>],
    tcb: &mut Context<'_, 't, 'a>,
) -> bool {
    // Upstream compares the span objects, which the two sides of a binding share.
    let Some(input) = inputs
        .iter()
        .find(|input| input.name == input_name)
        .filter(|input| input.source_span == output.source_span)
    else {
        return false;
    };
    // Input consumer should be a directive because it's claimed
    let input_consumer = tcb.get_consumer_of_binding(input.into());
    let output_consumer = tcb.get_consumer_of_binding(output.into());
    let Some(TcbBindingConsumer::Directive(input_consumer)) = input_consumer else { return false };
    let output_consumer = match output_consumer {
        None | Some(TcbBindingConsumer::Node(ElementOrTemplate::Template(_))) => return false,
        Some(TcbBindingConsumer::Node(ElementOrTemplate::Element(element))) => {
            TwoWayBindingConsumer::Element(element)
        }
        Some(TcbBindingConsumer::Directive(directive)) => {
            if directive.reference.key == input_consumer.reference.key {
                return false;
            }
            TwoWayBindingConsumer::Directive(directive)
        }
    };
    tcb.oob_recorder.split_two_way_binding(tcb.id, input, output, input_consumer, output_consumer);
    true
}

/// Appends the translation of the value of an attribute to `out`, with its type potentially
/// widened according to the type-checking configuration (`translateInput` and `widenBinding`).
///
/// If strict null checks are disabled, upstream does not wrap object and array literals. But it
/// tests the value of the binding, which is the `ASTWithSource` around the literal: so it does
/// wrap them.
pub(crate) fn push_widened_value<'t, 'a>(
    value: TcbBoundValue<'t, 'a>,
    out: &mut String,
    tcb: &mut Context<'_, 't, 'a>,
    scope: Scope,
) -> Comments {
    let changes = tcb.config.changes;
    let (start, end) = if !tcb.config.check_type_of_input_bindings {
        // If checking the type of bindings is disabled, cast the resulting expression to 'any'
        // before the assignment.
        ("((", ") as any)")
    } else if !tcb.config.strict_null_input_bindings {
        // If strict null checks are disabled, erase `null` and `undefined` from the type by
        // wrapping the expression in a non-null assertion.
        let needs_parentheses = match value {
            TcbBoundValue::Expression(value) => {
                Operand::of(value, changes) != Operand::LeftHandSide
            }
            TcbBoundValue::Text(_) | TcbBoundValue::Field(_) => false,
        };
        if changes.has(Change::OperandsAsText) || needs_parentheses {
            ("(", ")!")
        } else {
            ("", "!")
        }
    } else {
        // No widening is requested, use the expression as is.
        return push_value(value, out, tcb, scope);
    };
    out.push_str(start);
    push_value(value, out, tcb, scope).push_to(out);
    out.push_str(end);
    Comments::NONE
}

fn push_value<'t, 'a>(
    value: TcbBoundValue<'t, 'a>,
    out: &mut String,
    tcb: &mut Context<'_, 't, 'a>,
    scope: Scope,
) -> Comments {
    match value {
        // For regular attributes with a static string value, use the represented string literal.
        TcbBoundValue::Text(value) => {
            push_quoted(out, value);
            Comments::NONE
        }
        // Produce an expression representing the value of the binding.
        TcbBoundValue::Expression(value) => push_tcb_expression(value, out, tcb, scope),
        TcbBoundValue::Field(value) => value.push_to(out, tcb, scope),
    }
}
