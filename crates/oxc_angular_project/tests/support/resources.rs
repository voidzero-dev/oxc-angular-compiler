//! Compares the bindings of the host, the template and the styles of the directives of the source
//! files, with where they are. A recording has these in `resources` of a class.

use oxc_angular_project::ids::ClassId;
use oxc_angular_project::project::Project;
use oxc_angular_project::record::{
    DirectiveRecord, HostNode, HostNodeKind, Place, StyleSource, TemplateSource,
};
use oxc_span::Span;
use serde_json::{Value, json};

use super::compare::Comparison;
use super::golden::Golden;

pub fn compare(golden: &Golden, project: &Project) -> Comparison {
    let mut comparison = Comparison::default();
    for (key, entry) in golden.part("classes") {
        let Some(mut expected) = entry.get("resources").cloned() else { continue };
        comparison.entries += 1;
        let class = class(golden, project, key, entry);
        let record = class.and_then(|class| project.class(class).directive.as_deref());
        let text = class.and_then(|class| project.host().read(project.path(class.file)));
        let (Some(directive), Some(text)) = (record, text) else {
            comparison.differences.push(format!("{key} is no directive"));
            continue;
        };
        let mut actual = Text(&text).resources(directive);
        if entry["directive"]["isPoisoned"] == true {
            // Upstream makes a template then, of which nothing is checked.
            expected["template"] = Value::Null;
            actual["template"] = Value::Null;
        }
        if actual != expected {
            comparison.differences.push(format!("{key}\n  {actual}\n  is not {expected}"));
        }
    }
    comparison
}

/// The class of an entry of a recording: `<file>#<name>`, with `@<start>` if there are more.
fn class(golden: &Golden, project: &Project, key: &str, entry: &Value) -> Option<ClassId> {
    let file = key.split_once('#')?.0;
    let file = project.file(&golden.path(file));
    let start = entry["span"][0].as_u64();
    let is_it =
        |class: &ClassId| Some(u64::from(project.class(*class).place.0.class.start)) == start;
    project.classes(file).find(is_it)
}

/// Writes offsets as upstream has them.
struct Text<'t>(&'t str);

impl Text<'_> {
    fn offset(&self, offset: u32) -> usize {
        self.0[..offset as usize].encode_utf16().count()
    }

    fn span(&self, span: Span) -> Value {
        json!([self.offset(span.start), self.offset(span.end)])
    }

    /// The value, if the two forms of its start agree.
    fn at_start(&self, text: Span, start: u32, value: Value) -> Value {
        let expected = self.offset(text.start);
        if start as usize == expected { value } else { json!([start, "is not", expected]) }
    }

    fn node(&self, node: &HostNode) -> Value {
        match &node.kind {
            HostNodeKind::String(text) => {
                json!(["string", text.as_str(), self.span(node.span.shrink(1))])
            }
            HostNodeKind::Identifier(name) => {
                json!(["identifier", name.as_str(), self.span(node.span)])
            }
            HostNodeKind::Other => json!(["unspecified", self.span(node.span)]),
        }
    }

    fn nodes(&self, nodes: &[HostNode]) -> Value {
        nodes.iter().map(|node| self.node(node)).collect()
    }

    fn resources(&self, directive: &DirectiveRecord) -> Value {
        let host = directive.host.0.as_deref();
        let literal = host.into_iter().flat_map(|host| &host.literal).map(|binding| {
            json!({
                "key": self.node(&binding.key),
                "value": self.node(&binding.value),
                "span": self.span(binding.span),
            })
        });
        let bindings = host.into_iter().flat_map(|host| &host.bindings).map(|binding| {
            json!({
                "member": self.node(&binding.member_name),
                "memberSpan": self.span(binding.member_span),
                "arguments": self.nodes(&binding.arguments),
                "decorator": self.span(binding.decorator_span),
            })
        });
        let listeners = host.into_iter().flat_map(|host| &host.listeners).map(|listener| {
            json!({
                "event": listener.event_name.as_ref().map(|event| self.node(event)),
                "member": self.node(&listener.member_name),
                "memberSpan": self.span(listener.member_span),
                "arguments": self.nodes(&listener.arguments),
                "decorator": self.span(listener.decorator_span),
            })
        });
        let mut urls = Vec::new();
        let mut styles = Vec::new();
        for style in &directive.styles.0 {
            match style {
                StyleSource::Inline { text, start } => {
                    let written = &self.0[text.start as usize..text.end as usize];
                    styles.push(self.at_start(*text, *start, json!(written)));
                }
                StyleSource::Indirect { text, .. } => styles.push(json!(text)),
                StyleSource::External { url, place } | StyleSource::Linked { url, place } => {
                    urls.push(json!([url.as_str(), range(*place)]));
                }
            }
        }
        let template = directive.component.as_deref().and_then(|component| {
            Some(match component.template.0.as_ref()? {
                TemplateSource::Inline { text, start } => {
                    // The recording has the literal.
                    let literal = json!({ "kind": "direct", "span": self.span(text.expand(1)) });
                    self.at_start(*text, *start, literal)
                }
                TemplateSource::Indirect { text, place } => {
                    json!({ "kind": "indirect", "span": range(*place), "content": text })
                }
                TemplateSource::External { url, place } => {
                    json!({ "kind": "external", "span": range(*place), "url": url.as_str() })
                }
            })
        });
        json!({
            "literal": literal.collect::<Vec<_>>(),
            "bindings": bindings.collect::<Vec<_>>(),
            "listeners": listeners.collect::<Vec<_>>(),
            "template": template,
            "styleUrls": urls,
            "styles": styles,
        })
    }
}

fn range(place: Place) -> Value {
    json!([place.0.start, place.0.end])
}
