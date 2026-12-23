//! Checks the nodes made from host bindings.

use oxc_allocator::Allocator;
use oxc_angular_binder::offsets::OffsetMap;
use oxc_angular_compiler::ast::r3::R3HostElement;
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

#[test]
#[ignore = "createHostElement is not ported yet"]
fn makes_the_nodes_of_upstream() {
    let mut comparison = Comparison::default();
    let mut allocator = Allocator::default();
    for (file, golden) in GOLDEN.iter() {
        for case in &golden.cases {
            let Some(host) = &case.target.host else { continue };
            allocator.reset();
            comparison.case(file, &case.name, &case.host_tree.join("\n"), || {
                let element = host_element(host, &allocator);
                describe::tree(&[], Some(&element), &OffsetMap::default()).0.join("\n")
            });
        }
    }
    comparison.finish("host elements");
}
