//! Compares what the records of the source files have besides the metadata: the bindings of the
//! host, the template and the styles, with where they are, and every error of a class.
//!
//! The recordings are those of `golden`; these are in `resources` of a class.

use std::path::Path;

use oxc_angular_project::diagnostics::Diagnostic;
use oxc_angular_project::ids::ClassId;
use oxc_angular_project::options::Options;
use oxc_angular_project::project::Project;
use oxc_angular_project::record::{
    DirectiveRecord, HostNode, HostNodeKind, Place, StyleSource, TemplateSource,
};
use oxc_angular_project::registry::Registry;
use oxc_span::Span;
use serde_json::{Value, json};

use crate::support::compare::{Comparer, Files};
use crate::support::describe::Describer;
use crate::support::golden::Golden;

const PROJECTS: [&str; 9] = [
    "errors",
    "inheritance",
    "modules",
    "references",
    "resources",
    "selectorless",
    "selectorless_errors",
    "standalone",
    "typings",
];

fn open(name: &str) -> (Golden, Project) {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    let golden = Golden::read(&tests.join(format!("golden/{name}.json")), &tests.join("fixtures"));
    let sources: Vec<_> = golden.sources().map(|source| golden.path(source)).collect();
    let options =
        Options { enable_selectorless: name.starts_with("selectorless"), ..Options::default() };
    let project = Project::open(Box::new(golden.host()), options, &sources);
    (golden, project)
}

/// The class of an entry of a recording: `<file>#<name>`, with `@<start>` if there are more.
fn class(golden: &Golden, project: &Project, key: &str, entry: &Value) -> ClassId {
    let file = key.split_once('#').expect("the key of a class").0;
    let file = project.file(&golden.path(file));
    let start = entry["span"][0].as_u64();
    let is_it =
        |class: &ClassId| Some(u64::from(project.class(*class).place.0.class.start)) == start;
    project.classes(file).find(is_it).unwrap_or_else(|| panic!("there is no {key}"))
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
                    assert_eq!(*start as usize, self.offset(text.start));
                    styles.push(&self.0[text.start as usize..text.end as usize]);
                }
                StyleSource::Indirect { text, .. } => styles.push(text),
                StyleSource::External { url, place } => {
                    urls.push(json!([url.as_str(), range(*place)]));
                }
            }
        }
        let template = directive.component.as_deref().and_then(|component| {
            Some(match component.template.0.as_ref()? {
                TemplateSource::Inline { text, start } => {
                    assert_eq!(*start as usize, self.offset(text.start));
                    // The recording has the literal.
                    json!({ "kind": "direct", "span": self.span(text.expand(1)) })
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

#[test]
fn the_host_template_and_styles_are_where_ngtsc_has_them() {
    for name in PROJECTS {
        let (golden, project) = open(name);
        for (key, entry) in golden.part("classes") {
            let Some(mut expected) = entry.get("resources").cloned() else { continue };
            let class = class(&golden, &project, key, entry);
            let directive = project.class(class).directive.as_deref();
            let directive = directive.unwrap_or_else(|| panic!("{key} is no directive"));
            let text = project.host().read(project.path(class.file)).expect("a source file");
            let mut actual = Text(&text).resources(directive);
            if entry["directive"]["isPoisoned"] == true {
                // Upstream makes a template then, of which nothing is checked.
                expected["template"] = Value::Null;
                actual["template"] = Value::Null;
            }
            assert_eq!(actual, expected, "{key}");
        }
    }
}

/// An error of the recording without what this crate does not have.
///
/// The nodes that explain why a value is dynamic (`traceDynamicValue`) are not ported.
fn without_trace(mut error: Value) -> Value {
    let message = error["message"].as_str().unwrap_or_default();
    if message.ends_with("Value could not be determined statically.") {
        error["related"] = json!([]);
    }
    error
}

/// An error as the recording has it.
fn error(golden: &Golden, project: &Project, error: &Diagnostic) -> Value {
    let file = |file| project.path(file).trim_start_matches(golden.root.as_str());
    let related = error.related.iter().map(|related| {
        json!({
            "file": file(related.file),
            "start": related.range.start,
            "length": related.range.end - related.range.start,
            "message": related.message.replace(&golden.root, ""),
        })
    });
    json!({
        "code": -990_000 - i64::from(error.code),
        "category": 1,
        "file": file(error.file),
        "start": error.range.start,
        "length": error.range.end - error.range.start,
        "message": error.message.replace(&golden.root, ""),
        "related": related.collect::<Vec<_>>(),
    })
}

#[test]
fn a_class_has_the_errors_of_ngtsc() {
    /// The warnings of the extended checks, which need the template.
    const EXTENDED: i64 = -998_014;
    // In `references` a class cannot be imported, for which `golden` has a test.
    let mut report = String::new();
    for name in PROJECTS.into_iter().filter(|name| *name != "references") {
        let (golden, project) = open(name);
        let registry = Registry::new(&project);
        let expected = golden.list("structuralDiagnostics").iter();
        let expected = expected.filter(|error| error["code"] != EXTENDED);
        let expected: Vec<_> =
            expected.map(|error| without_trace(error.clone()).to_string()).collect();
        let sources = golden.sources().map(|source| project.file(&golden.path(source)));
        let actual = sources.flat_map(|file| registry.diagnostics(file));
        let actual = actual.map(|found| error(&golden, &project, &found).to_string());
        let actual: Vec<_> = actual.collect();
        let missing = expected.iter().filter(|error| !actual.contains(error));
        let added = actual.iter().filter(|error| !expected.contains(error));
        let differences = missing.map(|error| format!("- {error}\n"));
        let differences = differences.chain(added.map(|error| format!("+ {error}\n")));
        let before = report.len();
        report.extend(differences);
        if report.len() == before && actual != expected {
            report += &format!("{name}: they have another order\n");
        }
    }
    assert!(report.is_empty(), "\n{report}");
}

#[test]
fn a_class_with_an_error_has_the_metadata_of_ngtsc() {
    for name in ["resources", "selectorless_errors"] {
        let (golden, project) = open(name);
        let registry = Registry::new(&project);
        let describer = Describer::new(&registry, &golden.root);
        let comparer =
            Comparer { golden: &golden, describer, project: &project, is_from_recording: false };
        for comparison in [
            comparer.declarations(Files::Sources),
            comparer.directives(Files::Sources),
            comparer.pipes(Files::Sources),
            comparer.lists(),
            comparer.flattened(),
            comparer.no_other_classes(),
            comparer.component_scopes(),
        ] {
            assert!(comparison.differences.is_empty(), "{}", comparison.differences.join("\n"));
        }
    }
}
