//! Ensures Signals are invoked when used in template interpolations.

use oxc_angular_binder::changes::{Change, Changes};
use oxc_angular_binder::directive_matching::is_explicit_ng_template;
use oxc_angular_binder::t2_api::{DirectiveId, DirectiveOwner};
use oxc_angular_compiler::ast::expression::{AbsoluteSourceSpan, AngularExpression, BindingType};
use oxc_angular_compiler::ast::r3::R3TemplateAttr;

use crate::extended::api::{Attribute, TemplateContext, VisitedNode, as_property_read};
use crate::probe::{Candidate, Question};

/// `ast instanceof PrefixNot ? ast.expression : ast`.
fn without_not<'t, 'a>(
    node: &'t AngularExpression<'a>,
    changes: Changes,
) -> &'t AngularExpression<'a> {
    match node {
        AngularExpression::PrefixNot(node) if changes.has(Change::NegatedSignals) => {
            &node.expression
        }
        _ => node,
    }
}

pub fn visit_node<'a>(ctx: &mut TemplateContext<'_, '_, 'a>, visited: VisitedNode<'_, 'a>) {
    let bound = ctx.template.bound;
    let changes = ctx.changes;
    match visited {
        // Interpolations like `{{ mySignal }}`.
        VisitedNode::Expression(AngularExpression::Interpolation(node)) => {
            for item in &node.expressions {
                build_diagnostic_for_signal(ctx, without_not(ctx.parsed(item), changes));
            }
        }
        // Skip the check if any directive of the template has an input with the name.
        VisitedNode::BoundAttribute(attribute)
            if !changes.has(Change::SignalsOfInputsWithSameName) =>
        {
            check_bound_attribute(ctx, Some(bound.get_used_directives()), attribute);
        }
        VisitedNode::Element(_) | VisitedNode::Template(_)
            if !changes.has(Change::SignalsOfInputsWithSameName) => {}
        // Check bound inputs like `[prop]="mySignal"` on an element or inline template.
        VisitedNode::Element(node) if !node.inputs.is_empty() => {
            // Allow signals to be passed directly to foreign components, without invocation.
            if bound.get_foreign_component(node).is_some() {
                return;
            }
            let directives = bound.get_directives_of_node(DirectiveOwner::Element(node));
            for node in &node.inputs {
                let attribute = Attribute { node, is_template_attr: false };
                check_bound_attribute(ctx, directives, attribute);
            }
        }
        VisitedNode::Template(node)
            if is_explicit_ng_template(node.tag_name.as_deref(), ctx.template.changes) =>
        {
            let directives = bound.get_directives_of_node(DirectiveOwner::Template(node));
            let inputs = node.inputs.iter().map(|node| Attribute { node, is_template_attr: false });
            let template_attrs = node.template_attrs.iter().filter_map(|attr| match attr {
                R3TemplateAttr::Bound(node) => Some(Attribute { node, is_template_attr: true }),
                R3TemplateAttr::Text(_) => None,
            });
            for attribute in inputs.chain(template_attrs) {
                check_bound_attribute(ctx, directives, attribute);
            }
        }
        // If blocks like `@if(mySignal) { ... }`.
        VisitedNode::IfBlock(node) if changes.has(Change::SignalsInControlFlow) => {
            for expression in node.branches.iter().filter_map(|branch| branch.expression.as_ref()) {
                build_diagnostic_for_signal(ctx, without_not(expression, changes));
            }
        }
        // Switch blocks like `@switch(mySignal) { ... }`.
        VisitedNode::SwitchBlock(node) if changes.has(Change::SignalsInControlFlow) => {
            build_diagnostic_for_signal(ctx, without_not(&node.expression, changes));
        }
        _ => {}
    }
}

fn check_bound_attribute<'a>(
    ctx: &mut TemplateContext<'_, '_, 'a>,
    directives: Option<&[DirectiveId]>,
    attribute: Attribute<'_, oxc_angular_compiler::ast::r3::R3BoundAttribute<'a>>,
) {
    let node = attribute.node;
    // We skip the check if the node is an input binding.
    let bound = ctx.template.bound;
    if directives
        .into_iter()
        .flatten()
        .any(|&id| bound.directive(id).inputs.has_binding_property_name(&node.name))
    {
        return;
    }
    // Otherwise, we check if the node is a bound property like `[prop]="mySignal"`, or a class,
    // style, attribute or animation binding.
    if node.binding_type != BindingType::TwoWay {
        check_property_reads(ctx, &node.value);
    }
}

/// `getPropertyReads`, and a check for each.
fn check_property_reads<'a>(ctx: &mut TemplateContext<'_, '_, 'a>, node: &AngularExpression<'a>) {
    let has_nested = ctx.changes.has(Change::SignalsInNestedExpressions);
    match ctx.parsed(node) {
        // Handle unary negation, such as `!mySignal`.
        node @ AngularExpression::PrefixNot(_) => {
            build_diagnostic_for_signal(ctx, without_not(node, ctx.changes));
        }
        // Handle direct reads, such as `mySignal`.
        node @ AngularExpression::PropertyRead(_) => build_diagnostic_for_signal(ctx, node),
        // Handle ternary expressions, such as `flag ? mySignal : otherSignal`.
        AngularExpression::Conditional(node) if has_nested => {
            check_property_reads(ctx, &node.condition);
            check_property_reads(ctx, &node.true_exp);
            check_property_reads(ctx, &node.false_exp);
        }
        // Handle parenthesized expressions, such as `(mySignal)`.
        AngularExpression::ParenthesizedExpression(node) if has_nested => {
            check_property_reads(ctx, &node.expression);
        }
        // Handle non-null assertions, such as `mySignal!`.
        AngularExpression::NonNullAssert(node) if has_nested => {
            check_property_reads(ctx, &node.expression);
        }
        _ => {}
    }
}

fn build_diagnostic_for_signal<'a>(
    ctx: &mut TemplateContext<'_, '_, 'a>,
    node: &AngularExpression<'a>,
) {
    let Some(read) = as_property_read(node) else { return };
    let name = read.name.as_str();

    // Check for `{{ mySignal.name }}` or `{{ mySignal.length }}` or `{{ mySignal.prototype }}`
    // as these are the names of instance properties of Function, the compiler does _not_ throw an
    // error.
    // We also check for `{{ mySignal.set }}` or `{{ mySignal.update }}` or
    // `{{ mySignal.asReadonly }}` as these are the names of instance properties of Signal.
    // If the receiver is not a PropertyRead, it means it's not a simple property access
    // (e.g., it could be a MethodCall like `mySignal().set`). In that case, we assume
    // it was invoked and skip the warning.
    let of_receiver =
        matches!(name, "name" | "length" | "prototype" | "set" | "update" | "asReadonly")
            .then(|| ctx.parsed(&read.receiver))
            .and_then(|receiver| {
                let (name, span, question) = match receiver {
                    AngularExpression::PropertyRead(read) => {
                        (read.name.as_str(), read.name_span, Question::IsSignal)
                    }
                    _ if ctx.changes.has(Change::NamesOfOtherReceivers) => return None,
                    AngularExpression::SafePropertyRead(read) => {
                        (read.name.as_str(), read.name_span, Question::IsSignalExpression)
                    }
                    // What JavaScript says for the name of an expression that has none.
                    _ => ("undefined", receiver.source_span(), Question::IsSignalExpression),
                };
                let message = format!("{name} is a function and should be invoked: {name}()");
                candidate(ctx, (receiver, question), span, &message, None)
            });

    // The brace too much is upstream's.
    let end = if ctx.changes.has(Change::ExtendedDiagnosticLinks) { "}" } else { "" };
    let message = format!("{name} is a function and should be invoked: {name}(){end}");
    let found = match candidate(
        ctx,
        (node, Question::IsSignal),
        read.name_span,
        &message,
        of_receiver.clone(),
    ) {
        Some(candidate) => Some(candidate),
        None => of_receiver,
    };
    ctx.found.extend(found);
}

/// A diagnostic if `node` is a signal.
fn candidate<'a>(
    ctx: &TemplateContext<'_, '_, 'a>,
    (node, question): (&AngularExpression<'a>, Question),
    name_span: AbsoluteSourceSpan,
    message: &str,
    otherwise: Option<Candidate>,
) -> Option<Candidate> {
    let template = ctx.template;
    let span = template.offsets.absolute_span(name_span);
    let (symbol, place) = if let Some(target) = template.bound.get_expression_target(node) {
        if !ctx.changes.has(Change::SignalAliases) {
            return None;
        }
        (template.local_symbol(target)?, None)
    } else {
        let symbol = template.expression_symbol(node)?;
        (symbol, Some(symbol))
    };
    Some(ctx.candidate((symbol, question), (span, place), message, otherwise))
}
