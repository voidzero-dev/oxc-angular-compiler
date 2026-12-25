//! What is bound to the host of a directive.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`, `src/ngtsc/annotations/directive/src/shared.ts`
//! (`extractHostBindings`, `sourceNodeFromTs`): the nodes that type checking needs. What of them is
//! an error is found by `oxc_angular_compiler`.

use oxc_ast::ast::{
    Argument, ArrayExpressionElement, Class, ClassElement, Decorator, Expression,
    MethodDefinitionKind, ObjectPropertyKind, PropertyKey,
};
use oxc_span::{GetSpan, Span};
use oxc_str::JSStr;

use super::members::core_decorator;
use super::names::{Names, ScopeId};
use crate::record::{
    HostBindingMember, HostBindings, HostListenerMember, HostLiteralBinding, HostNode,
    HostNodeKind, Name,
};

/// Reads the `host` of the decorator, which is `host` here, and the decorators of the members.
/// `None` if there is nothing to check.
pub fn read_host_bindings(
    names: &Names<'_, '_>,
    scope: ScopeId,
    class: &Class<'_>,
    host: Option<&Expression<'_>>,
) -> Option<Box<HostBindings>> {
    let literal = match host {
        Some(Expression::ObjectExpression(host)) => host
            .properties
            .iter()
            .filter_map(|property| match property {
                ObjectPropertyKind::ObjectProperty(property) if !property.shorthand => {
                    Some(HostLiteralBinding {
                        key: computed_name(names.file.text, property.span, &property.key)
                            .map_or_else(|| key(&property.key), other),
                        value: value(&property.value),
                        span: property.span,
                    })
                }
                _ => None,
            })
            .collect(),
        _ => Vec::new(),
    };
    let mut bindings = Vec::new();
    let mut listeners = Vec::new();
    for element in &class.body.body {
        let (decorators, name, span) = match element {
            ClassElement::PropertyDefinition(p) if !p.r#static => (&p.decorators, &p.key, p.span),
            ClassElement::AccessorProperty(p) if !p.r#static => (&p.decorators, &p.key, p.span),
            ClassElement::MethodDefinition(m)
                if !m.r#static && m.kind == MethodDefinitionKind::Method =>
            {
                (&m.decorators, &m.key, m.span)
            }
            _ => continue,
        };
        if decorators.is_empty()
            || !matches!(
                name,
                PropertyKey::StaticIdentifier(_) | PropertyKey::StaticStringLiteral(_)
            )
        {
            continue;
        }
        let is_method = matches!(element, ClassElement::MethodDefinition(_));
        let expected = if is_method { "HostListener" } else { "HostBinding" };
        for decorator in decorators {
            if core_decorator(names, scope, &decorator.expression) != Some(expected) {
                continue;
            }
            let arguments = arguments(decorator);
            let member_name = key(name);
            if is_method {
                listeners.push(HostListenerMember {
                    event_name: arguments.first().map(argument),
                    member_name,
                    member_span: span,
                    arguments: match arguments.get(1) {
                        Some(Argument::ArrayExpression(array)) => {
                            array.elements.iter().map(element_node).collect()
                        }
                        _ => Box::default(),
                    },
                    decorator_span: decorator.span,
                });
            } else {
                bindings.push(HostBindingMember {
                    member_name,
                    member_span: span,
                    arguments: arguments.iter().map(argument).collect(),
                    decorator_span: decorator.span,
                });
            }
        }
    }
    if literal.is_empty() && bindings.is_empty() && listeners.is_empty() {
        return None;
    }
    Some(Box::new(HostBindings {
        literal: literal.into_boxed_slice(),
        bindings: bindings.into_boxed_slice(),
        listeners: listeners.into_boxed_slice(),
    }))
}

/// The arguments of a decorator, if it is called.
fn arguments<'d, 'a>(decorator: &'d Decorator<'a>) -> &'d [Argument<'a>] {
    match &decorator.expression {
        Expression::CallExpression(call) => &call.arguments,
        _ => &[],
    }
}

fn other(span: Span) -> HostNode {
    HostNode { kind: HostNodeKind::Other, span }
}

fn string(text: Option<&str>, span: Span) -> HostNode {
    text.map_or_else(
        || other(span),
        |text| HostNode { kind: HostNodeKind::String(Name::from(text)), span },
    )
}

fn identifier(name: &str, span: Span) -> HostNode {
    HostNode { kind: HostNodeKind::Identifier(Name::from(name)), span }
}

/// The node of a property name (`sourceNodeFromTs`).
fn key(key: &PropertyKey<'_>) -> HostNode {
    match key {
        PropertyKey::StaticIdentifier(id) => identifier(&id.name, id.span),
        PropertyKey::StaticStringLiteral(literal) => string(literal.value.as_str(), literal.span),
        key => other(key.span()),
    }
}

/// The place of a property name in brackets, with them.
pub(super) fn computed_name(text: &str, property: Span, key: &PropertyKey<'_>) -> Option<Span> {
    let end = key.span().end;
    if property.start == key.span().start {
        return None;
    }
    let bracket = text[end as usize..].find(']');
    let bracket = bracket.and_then(|bracket| u32::try_from(bracket).ok());
    Some(Span::new(property.start, bracket.map_or(end, |bracket| end + bracket + 1)))
}

/// The node of an expression (`sourceNodeFromTs`).
fn value(value: &Expression<'_>) -> HostNode {
    match value {
        Expression::StringLiteral(literal) => string(literal.value.as_str(), literal.span),
        Expression::TemplateLiteral(template) => match template.quasis.as_slice() {
            [quasi] => string(quasi.value.cooked.and_then(JSStr::as_str), template.span),
            _ => other(template.span),
        },
        Expression::Identifier(id) => identifier(&id.name, id.span),
        value => other(value.span()),
    }
}

fn argument(argument: &Argument<'_>) -> HostNode {
    argument.as_expression().map_or_else(|| other(argument.span()), value)
}

fn element_node(element: &ArrayExpressionElement<'_>) -> HostNode {
    element.as_expression().map_or_else(|| other(element.span()), value)
}
