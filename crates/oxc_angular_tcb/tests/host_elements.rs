//! Checks the nodes made from host bindings.

use std::path::{Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_angular_binder::changes::Changes;
use oxc_angular_binder::offsets::{OffsetMap, SourceRange};
use oxc_angular_compiler::ast::r3::{R3BoundAttribute, R3HostElement};
use oxc_angular_tcb::host_bindings::{
    HostBindingDecorator, HostClassKind, HostListenerDecorator, HostObjectLiteralBinding,
    SourceNode, StaticSourceKind, StaticSourceNode, create_host_element,
};
use oxc_span::Span;
use serde::Deserialize;

use crate::golden::GOLDEN;
use crate::support::compare::{self, Comparison};
use crate::support::{describe, golden};

/// The file of a class with host bindings, of which only the recorded strings and names are known.
///
/// The recorded spans are UTF-16 offsets, and those that `create_host_element` gets are bytes.
pub struct HostFile {
    /// The offset in bytes of each UTF-16 unit and of the end.
    bytes: Vec<u32>,
    /// The offsets of the file.
    pub offsets: OffsetMap,
}

impl HostFile {
    pub fn new(host: &golden::Host) -> Self {
        let mut nodes = Vec::new();
        for binding in &host.literals {
            nodes.extend([&binding.key, &binding.value]);
        }
        for binding in &host.bindings {
            nodes.push(&binding.member_name);
            nodes.extend(&binding.arguments);
        }
        for listener in &host.listeners {
            nodes.push(&listener.member_name);
            nodes.extend(listener.event_name.iter().chain(&listener.arguments));
        }

        let spans = nodes.iter().map(|node| node.span);
        let spans = spans
            .chain(host.literals.iter().map(|binding| binding.span))
            .chain(host.bindings.iter().flat_map(|it| [it.member_span, it.decorator_span]))
            .chain(host.listeners.iter().flat_map(|it| [it.member_span, it.decorator_span]))
            .chain([host.name_span]);
        let end = spans.map(|(_, end)| end).max().unwrap_or_default();
        // Some more, as the node for an empty handler ends behind it.
        let mut units = vec![u16::from(b' '); end as usize + "ERROR".len()];
        for node in nodes {
            // The span of a string is without its quotes.
            let source = match node.kind.as_str() {
                "string" => &node.source[1..node.source.len() - 1],
                _ => &node.source,
            };
            let source: Vec<u16> = source.encode_utf16().collect();
            let place = &mut units[node.span.0 as usize..node.span.1 as usize];
            if place.len() == source.len() {
                place.copy_from_slice(&source);
            }
        }

        let text = String::from_utf16(&units).unwrap();
        let mut bytes = Vec::with_capacity(units.len() + 1);
        for (at, c) in text.char_indices() {
            bytes.extend(std::iter::repeat_n(u32::try_from(at).unwrap(), c.len_utf16()));
        }
        bytes.push(u32::try_from(text.len()).unwrap());
        Self { bytes, offsets: OffsetMap::new(&text, 0) }
    }

    fn span(&self, (start, end): (u32, u32)) -> Span {
        Span::new(self.bytes[start as usize], self.bytes[end as usize])
    }

    fn source<'n>(&self, node: &'n golden::SourceNode) -> SourceNode<'n> {
        match node.kind.as_str() {
            "unspecified" => SourceNode::Unspecified { source_span: self.span(node.span) },
            _ => SourceNode::Static(self.static_source(node)),
        }
    }

    fn sources<'n>(&self, nodes: &'n [golden::SourceNode]) -> Vec<SourceNode<'n>> {
        nodes.iter().map(|node| self.source(node)).collect()
    }

    fn static_source<'n>(&self, node: &'n golden::SourceNode) -> StaticSourceNode<'n> {
        let kind = match node.kind.as_str() {
            "string" => StaticSourceKind::String,
            "identifier" => StaticSourceKind::Identifier,
            kind => panic!("{kind} is not static"),
        };
        let source_span = self.span(node.span);
        StaticSourceNode { kind, source: &node.source, text: &node.text, source_span }
    }

    /// Makes the element from the recorded arguments of `createHostElement`.
    pub fn element<'a>(
        &self,
        host: &golden::Host,
        allocator: &'a Allocator,
    ) -> Option<R3HostElement<'a>> {
        let literals: Vec<_> = host
            .literals
            .iter()
            .map(|binding| HostObjectLiteralBinding {
                key: self.source(&binding.key),
                value: self.source(&binding.value),
                source_span: self.span(binding.span),
            })
            .collect();
        let bindings: Vec<_> = host
            .bindings
            .iter()
            .map(|binding| HostBindingDecorator {
                member_name: self.static_source(&binding.member_name),
                member_span: self.span(binding.member_span),
                arguments: self.sources(&binding.arguments),
                decorator_span: self.span(binding.decorator_span),
            })
            .collect();
        let listeners: Vec<_> = host
            .listeners
            .iter()
            .map(|listener| HostListenerDecorator {
                event_name: listener.event_name.as_ref().map(|name| self.source(name)),
                member_name: self.static_source(&listener.member_name),
                member_span: self.span(listener.member_span),
                arguments: self.sources(&listener.arguments),
                decorator_span: self.span(listener.decorator_span),
            })
            .collect();
        let kind = match host.r#type.as_str() {
            "component" => HostClassKind::Component,
            "directive" => HostClassKind::Directive,
            kind => panic!("{kind} has no host element"),
        };
        let selector = host.selector.as_deref();
        let name_span = self.span(host.name_span);
        create_host_element(
            allocator,
            kind,
            selector,
            name_span,
            &literals,
            &bindings,
            &listeners,
            Changes::default(),
        )
    }

    /// The span of a value (`value.sourceSpan` in upstream), which the AST here does not have. No
    /// block depends on it for a host element. The printer takes the span of the text in the file.
    fn value_source_span(
        &self,
        host: &golden::Host,
        binding: &R3BoundAttribute<'_>,
    ) -> SourceRange {
        let mut literals = host.literals.iter();
        if let Some(literal) =
            literals.find(|literal| self.span(literal.span) == binding.source_span)
        {
            // It is as long as the text without escape characters.
            let start = literal.value.span.0;
            let length = literal.value.text.encode_utf16().count();
            return SourceRange { start, end: start + u32::try_from(length).unwrap() };
        }
        // The value of a decorator is not parsed, so it is a node with the span of a name.
        self.offsets.absolute_span(binding.value.source_span())
    }
}

/// The nodes of the element for a host. There are none if there is no element.
fn tree(host: &golden::Host, allocator: &Allocator) -> String {
    let host_file = HostFile::new(host);
    let Some(element) = host_file.element(host, allocator) else { return String::new() };
    let mut tree = describe::tree(&[], Some(&element), &host_file.offsets).0;
    for (line, binding) in tree.iter_mut().skip(1).zip(&element.bindings) {
        let printed = host_file.offsets.value_text_span(binding);
        let expected = host_file.value_source_span(host, binding);
        *line = line.replacen(
            &format!("<{}-{}>", printed.start, printed.end),
            &format!("<{}-{}>", expected.start, expected.end),
            1,
        );
    }
    tree.join("\n")
}

#[test]
fn makes_the_nodes_of_upstream() {
    let mut comparison = Comparison::default();
    let mut allocator = Allocator::default();
    for (file, golden) in GOLDEN.iter() {
        for case in &golden.cases {
            let Some(host) = &case.target.host else { continue };
            allocator.reset();
            comparison
                .case(file, &case.name, &case.host_tree.join("\n"), || tree(host, &allocator));
        }
    }
    comparison.finish("host elements");
}

/// The golden file of `main.cjs hosts`: classes that no compilation makes an element for.
#[derive(Deserialize)]
struct HostsFile {
    count: usize,
    cases: Vec<HostCase>,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct HostCase {
    name: String,
    host: golden::Host,
    #[serde(default)]
    host_tree: Vec<String>,
}

#[test]
fn makes_the_nodes_of_upstream_from_any_binding() {
    // `ORACLE_HOSTS` is another file of them.
    let other = std::env::var_os("ORACLE_HOSTS").map(PathBuf::from);
    let expected = if other.is_some() { None } else { Some(23) };
    let path = other.unwrap_or_else(|| {
        Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/upstream/hosts.json")
    });
    let file: HostsFile = golden::read(&path);
    compare::check_count("hosts", expected, file.count, file.cases.len());
    let mut comparison = Comparison::default();
    let mut allocator = Allocator::default();
    for case in &file.cases {
        allocator.reset();
        comparison
            .case("hosts", &case.name, &case.host_tree.join("\n"), || tree(&case.host, &allocator));
    }
    comparison.finish("hosts");
}
