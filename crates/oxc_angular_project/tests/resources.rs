//! Compares what the records of the source files have besides the metadata: the bindings of the
//! host, the template and the styles, with where they are, and every error of a class.
//!
//! The recordings are those of `golden`; these are in `resources` of a class.

use std::path::Path;

use oxc_angular_project::diagnostics::Diagnostic;
use oxc_angular_project::options::Options;
use oxc_angular_project::project::Project;
use oxc_angular_project::registry::Registry;
use serde_json::{Value, json};

use crate::support::compare::{Comparer, Comparison, Files};
use crate::support::describe::Describer;
use crate::support::golden::Golden;
use crate::support::resources;

const PROJECTS: [&str; 10] = [
    "errors",
    "inheritance",
    "injection",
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

#[test]
fn the_host_template_and_styles_are_where_ngtsc_has_them() {
    for name in PROJECTS {
        let (golden, project) = open(name);
        let Comparison { entries, differences } = resources::compare(&golden, &project);
        assert!(entries > 0, "{name} has no directives");
        assert!(differences.is_empty(), "{name}: {}", differences.join("\n"));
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
            report.push_str(name);
            report.push_str(": they have another order\n");
        }
    }
    assert!(report.is_empty(), "\n{report}");
}

#[test]
fn a_class_with_an_error_has_the_metadata_of_ngtsc() {
    for name in ["injection", "resources", "selectorless_errors"] {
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
