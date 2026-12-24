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
use oxc_angular_project::options::Options;
use oxc_angular_project::project::Project;
use oxc_angular_project::registry::Registry;

use support::compare::{Comparer, Comparison, Files};
use support::describe::Describer;
use support::golden::Golden;
use support::records;
use support::resources;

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
        let sources: Vec<_> = golden.sources().map(|source| golden.path(source)).collect();
        let host: Box<dyn Host> = if has("--host") {
            Box::new(FileSystemHost::new(Some(&golden.path("tsconfig.json")), &sources))
        } else {
            Box::new(golden.host())
        };
        Project::open(host, options, &sources)
    };
    println!("{} source files in {:?}", project.sources().len(), start.elapsed());

    let registry = Registry::new(&project);
    if let Some(file) = value("--out") {
        let text = Describer::new(&registry, &golden.root).all().to_string();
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
        (
            "hosts, templates and styles of sources",
            resources::compare(comparer.golden, comparer.project),
        ),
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
