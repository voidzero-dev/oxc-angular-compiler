//! Checks the nodes made from host bindings.

use oxc_allocator::Allocator;
use oxc_angular_binder::offsets::{OffsetMap, value_text_span};
use oxc_angular_compiler::ast::r3::{R3BoundAttribute, R3HostElement};
use oxc_angular_tcb::host_bindings::{
    HostBindingDecorator, HostClassKind, HostListenerDecorator, HostObjectLiteralBinding,
    SourceNode, StaticSourceKind, StaticSourceNode, create_host_element,
};
use oxc_span::Span;

use crate::golden::GOLDEN;
use crate::support::compare::Comparison;
use crate::support::{describe, golden};

fn span((start, end): (u32, u32)) -> Span {
    Span::new(start, end)
}

fn source(node: &golden::SourceNode) -> SourceNode<'_> {
    match node.kind.as_str() {
        "unspecified" => SourceNode::Unspecified { source_span: span(node.span) },
        _ => SourceNode::Static(static_source(node)),
    }
}

fn sources(nodes: &[golden::SourceNode]) -> Vec<SourceNode<'_>> {
    nodes.iter().map(source).collect()
}

fn static_source(node: &golden::SourceNode) -> StaticSourceNode<'_> {
    let kind = match node.kind.as_str() {
        "string" => StaticSourceKind::String,
        "identifier" => StaticSourceKind::Identifier,
        kind => panic!("{kind} is not static"),
    };
    StaticSourceNode { kind, source: &node.source, text: &node.text, source_span: span(node.span) }
}

/// Makes the element from the recorded arguments of `createHostElement`.
///
/// The spans are ngtsc's and not bytes of the file, so the map of the file is
/// `OffsetMap::default()`.
pub fn host_element<'a>(host: &golden::Host, allocator: &'a Allocator) -> R3HostElement<'a> {
    let literals: Vec<_> = host
        .literals
        .iter()
        .map(|binding| HostObjectLiteralBinding {
            key: source(&binding.key),
            value: source(&binding.value),
            source_span: span(binding.span),
        })
        .collect();
    let bindings: Vec<_> = host
        .bindings
        .iter()
        .map(|binding| HostBindingDecorator {
            member_name: static_source(&binding.member_name),
            member_span: span(binding.member_span),
            arguments: sources(&binding.arguments),
            decorator_span: span(binding.decorator_span),
        })
        .collect();
    let listeners: Vec<_> = host
        .listeners
        .iter()
        .map(|listener| HostListenerDecorator {
            event_name: listener.event_name.as_ref().map(source),
            member_name: static_source(&listener.member_name),
            member_span: span(listener.member_span),
            arguments: sources(&listener.arguments),
            decorator_span: span(listener.decorator_span),
        })
        .collect();
    let kind = match host.r#type.as_str() {
        "component" => HostClassKind::Component,
        "directive" => HostClassKind::Directive,
        kind => panic!("{kind} has no host element"),
    };
    let selector = host.selector.as_deref();
    let name_span = span(host.name_span);
    create_host_element(allocator, kind, selector, name_span, &literals, &bindings, &listeners)
        .expect("upstream made an element")
}

/// The span of a value (`value.sourceSpan` in upstream), which the AST here does not have. No block
/// depends on it for a host element. The printer takes the span of the text in the file.
fn value_source_span(host: &golden::Host, binding: &R3BoundAttribute<'_>) -> Span {
    let mut literals = host.literals.iter();
    if let Some(literal) = literals.find(|literal| span(literal.span) == binding.source_span) {
        // It is as long as the text without escape characters.
        let start = literal.value.span.0;
        let length = literal.value.text.encode_utf16().count();
        return Span::new(start, start + u32::try_from(length).unwrap());
    }
    // The value of a decorator is not parsed, so it is a node with the span of a name.
    let span = binding.value.source_span();
    Span::new(span.start, span.end)
}

#[test]
fn makes_the_nodes_of_upstream() {
    let mut comparison = Comparison::default();
    let mut allocator = Allocator::default();
    for (file, golden) in GOLDEN.iter() {
        for case in &golden.cases {
            let Some(host) = &case.target.host else { continue };
            allocator.reset();
            comparison.case(file, &case.name, &case.host_tree.join("\n"), || {
                let element = host_element(host, &allocator);
                let mut tree = describe::tree(&[], Some(&element), &OffsetMap::default()).0;
                for (line, binding) in tree.iter_mut().skip(1).zip(&element.bindings) {
                    let printed = value_text_span(binding);
                    let expected = value_source_span(host, binding);
                    *line = line.replacen(
                        &format!("<{}-{}>", printed.start, printed.end),
                        &format!("<{}-{}>", expected.start, expected.end),
                        1,
                    );
                }
                tree.join("\n")
            });
        }
    }
    comparison.finish("host elements");
}
