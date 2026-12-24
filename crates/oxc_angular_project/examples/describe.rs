//! Compares this crate with a recording of the oracle for a project of any size, or writes what it
//! knows in the form of such a recording.
//!
//! ```text
//! cargo run -p oxc_angular_project --example describe -- <recording> <directory> [options]
//! ```
//!
//! The recording is what `tools/oracle/main.cjs project <directory>/tsconfig.json --out <recording>`
//! wrote. Options:
//!
//! - `--records`: make the records from the recording, and not from the files
//! - `--host`: resolve modules with the tsconfig of the directory, and not as recorded. A recording
//!   has few files of `node_modules`, so a project that uses packages needs it
//! - `--differences <count>`: how many differences of a part to show, 0 if not given
//! - `--out <file>`: write what this crate knows

#![expect(clippy::print_stdout, reason = "it is a program for the terminal")]

use std::path::Path;
use std::time::Instant;

use oxc_angular_project::host::{FileSystemHost, Host};
use oxc_angular_project::ids::{ClassId, FileId};
use oxc_angular_project::options::Options;
use oxc_angular_project::project::Project;
use oxc_angular_project::registry::Registry;

use serde_json::{Map, Value, json};

use support::compare::{Comparer, Comparison, Files};
use support::describe::Describer;
use support::golden::Golden;
use support::records;

#[path = "../tests/support/mod.rs"]
mod support;

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let has = |name: &str| arguments.iter().any(|argument| argument == name);
    let value = |name: &str| {
        let place = arguments.iter().position(|argument| argument == name)?;
        arguments.get(place + 1)
    };
    let [recording, directory, ..] = arguments.as_slice() else {
        println!(
            "describe <recording> <directory> [--records] [--host] [--differences <count>] [--out <file>]"
        );
        return;
    };
    let golden = Golden::read(Path::new(recording), Path::new(directory));
    let options = Options::default();

    let start = Instant::now();
    let project = if has("--records") {
        records::project(&golden, options)
    } else {
        let host: Box<dyn Host> = if has("--host") {
            Box::new(FileSystemHost { tsconfig: Some(golden.path("tsconfig.json")) })
        } else {
            Box::new(golden.host())
        };
        let sources: Vec<_> = golden.sources().map(|source| golden.path(source)).collect();
        Project::open(host, options, &sources)
    };
    println!("{} source files in {:?}", project.sources().len(), start.elapsed());

    let registry = Registry::new(&project);
    if let Some(file) = value("--out") {
        let text = known(&Describer::new(&registry, &golden.root), &project).to_string();
        std::fs::write(file, text).expect("the file can be written");
    }
    let shown = value("--differences").map_or(0, |count| count.parse().expect("a number"));
    let describer = Describer::new(&registry, &golden.root);
    let is_from_recording = has("--records");
    let comparer = Comparer { golden: &golden, describer, project: &project, is_from_recording };
    for (name, comparison) in compare(&comparer) {
        let same = comparison.entries - comparison.differences.len();
        println!("{name}: {same} of {} are equal", comparison.entries);
        for difference in comparison.differences.iter().take(shown) {
            println!("{difference}");
        }
    }
}

/// All parts. The records are equal if they were made from the recording, with their names.
fn compare(comparer: &Comparer<'_>) -> Vec<(&'static str, Comparison)> {
    vec![
        ("declarations of sources", comparer.declarations(Files::Sources)),
        ("directives of sources", comparer.directives(Files::Sources)),
        ("pipes of sources", comparer.pipes(Files::Sources)),
        ("NgModules of sources", comparer.ng_modules(Files::Sources)),
        ("declarations of declaration files", comparer.declarations(Files::Declarations)),
        ("directives of declaration files", comparer.directives(Files::Declarations)),
        ("pipes of declaration files", comparer.pipes(Files::Declarations)),
        ("NgModules of declaration files", comparer.ng_modules(Files::Declarations)),
        ("records", comparer.records()),
        ("exports", comparer.exports()),
        ("lists", comparer.lists()),
        ("no other classes", comparer.no_other_classes()),
        ("flattened directives", comparer.flattened()),
        ("host directives", comparer.host_directives()),
        ("scopes of NgModules", comparer.ng_module_scopes()),
        ("scopes of directives", comparer.component_scopes()),
        ("references", comparer.references()),
        ("diagnostics", comparer.diagnostics()),
    ]
}

/// All of a class.
fn entry(describer: &Describer<'_>, class: ClassId) -> Value {
    let mut entry = describer.declaration(class);
    let parts = [
        ("directive", describer.directive(class)),
        ("flattened", describer.flattened(class)),
        ("resolvedHostDirectives", describer.resolved_host_directives(class)),
        ("pipe", describer.pipe(class)),
        ("ngModule", describer.ng_module(class)),
        ("scope", describer.ng_module_scope(class)),
    ];
    for (name, part) in parts {
        if let Some(part) = part {
            entry[name] = part;
        }
    }
    entry
}

/// A recording like that of the oracle, with the parts that this crate knows. `flattened` has
/// all fields.
fn known(describer: &Describer<'_>, project: &Project) -> Value {
    let is_directive = |&class: &ClassId| project.class(class).directive.is_some();
    let sources = project.sources();
    let directives = sources.iter().flat_map(|&file| project.classes(file)).filter(is_directive);
    let by_name = |describe: &dyn Fn(FileId) -> Value| -> Map<String, Value> {
        sources.iter().map(|&file| (describer.relative(file).to_owned(), describe(file))).collect()
    };
    json!({
        "files": by_name(&|file| describer.file(file)),
        "classes": describer
            .reachable()
            .iter()
            .map(|&class| (describer.key(class), entry(describer, class)))
            .collect::<Map<_, _>>(),
        "scopes": directives
            .map(|class| (describer.key(class), describer.component_scope(class)))
            .collect::<Map<_, _>>(),
        "references": by_name(&|file| describer.references(file).into()),
        "structuralDiagnostics":
            sources.iter().flat_map(|&file| describer.diagnostics(file)).collect::<Vec<_>>(),
    })
}
