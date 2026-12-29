//! What ngtsc knows of the projects in `fixtures`, and what this crate does.
//!
//! `golden/<project>.json` is written by `tools/oracle/main.cjs` and never by hand. Its parts:
//!
//! | part                    | entry                                                             |
//! | ----------------------- | ----------------------------------------------------------------- |
//! | `options`               | the strictness options of the tsconfig                            |
//! | `sources`               | the source files in the order of the program                      |
//! | `files`                 | the modules that a file imports, and all of its exports. A file in `node_modules` is only there if a source file imports it |
//! | `classes`               | a class: where it is, its `directive`, `pipe` or `ngModule`, `scope` of the NgModule, `resolvedHostDirectives`, and in `flattened` what its base classes change |
//! | `scopes`                | what the template and host of a component or directive are checked in |
//! | `references`            | how the check file of a file refers to the classes of its scopes  |
//! | `checkFiles`            | the generated files and the sources with inline code, for `oxc_angular_tcb` |
//! | `copiedCheckFiles`      | those that are different if the source is copied instead          |
//! | `genesisDiagnostics`    | the errors that the generation of these found                     |
//! | `structuralDiagnostics` | the errors that are not in a template                             |
//!
//! `tools/oracle/describe.cjs` has the form of the entries, and `support/describe.rs` writes it
//! from the records of this crate.
//!
//! The tests of a project are in four modules. The owner of what they need first:
//!
//! - `sources`: what is read of the classes of the source files (sources);
//! - `typings`: what is read of the classes of the declaration files (graph);
//! - `from_records`: what is computed from records that are made from the recording itself, so these
//!   do not need the first two (graph; `flattened` is of sources). `records` tests that the records
//!   have what the recording has;
//! - `from_files`: the same from the files, and the errors. These need everything.

use std::fmt::Write;
use std::path::Path;

use oxc_angular_project::host::{FileSystemHost, Host};
use oxc_angular_project::options::Options;
use oxc_angular_project::project::Project;
use oxc_angular_project::registry::Registry;

use crate::support::compare::{Comparer, Comparison};
use crate::support::describe::Describer;
use crate::support::golden::Golden;
use crate::support::records;

fn options(name: &str) -> Options {
    Options { enable_selectorless: name == "selectorless", ..Options::default() }
}

/// The recording of a project in `fixtures`.
fn fixture(name: &str) -> Golden {
    let tests = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests");
    Golden::read(&tests.join(format!("golden/{name}.json")), &tests.join("fixtures"))
}

/// Where the records come from.
#[derive(Clone, Copy)]
enum From {
    Files,
    Recording,
}

/// Compares a part of a project.
fn check(name: &str, from: From, compare: impl FnOnce(&Comparer<'_>) -> Comparison) {
    let golden = fixture(name);
    let project = match from {
        From::Files => {
            let sources: Vec<_> = golden.sources().map(|source| golden.path(source)).collect();
            Project::open(Box::new(golden.host()), options(name), &sources)
        }
        From::Recording => records::project(&golden, options(name)),
    };
    let registry = Registry::new(&project);
    let describer = Describer::new(&registry, &golden.root);
    let is_from_recording = matches!(from, From::Recording);
    let comparer = Comparer { golden: &golden, describer, project: &project, is_from_recording };
    let Comparison { entries, differences } = compare(&comparer);
    let shown: Vec<_> = differences.iter().take(5).map(String::as_str).collect();
    assert!(
        differences.is_empty(),
        "{} of {entries} entries are not what ngtsc has:
{}",
        differences.len(),
        shown.join(
            "
"
        )
    );
}

macro_rules! tests {
    ($from:expr, $project:ident: $($name:ident $(($files:expr))?),*) => {
        $(#[test]
        fn $name() {
            check(stringify!($project), $from, |comparer| comparer.$name($($files)?));
        })*
    };
}

macro_rules! projects {
    ($($project:ident)*) => {
        $(mod $project {
            mod sources {
                use super::super::{check, From};
                use crate::support::compare::Files;

                tests!(From::Files, $project: declarations(Files::Sources),
                    directives(Files::Sources), pipes(Files::Sources), ng_modules(Files::Sources));
            }

            mod typings {
                use super::super::{check, From};
                use crate::support::compare::Files;

                tests!(From::Files, $project: declarations(Files::Declarations),
                    directives(Files::Declarations), pipes(Files::Declarations),
                    ng_modules(Files::Declarations));
            }

            mod from_records {
                use super::super::{check, From};

                tests!(From::Recording, $project: records, exports, lists, flattened, host_directives,
                    ng_module_scopes, component_scopes, references);
            }

            mod from_files {
                use super::super::{check, From};

                tests!(From::Files, $project: exports, lists, flattened, host_directives,
                    ng_module_scopes, component_scopes, references, diagnostics,
                    no_other_classes);
            }
        })*
    };
}

projects! {
    aliases defaults entities errors foreign inheritance modules order owners references scripts
    selectorless standalone typings values
}

/// The files that TypeScript finds for the specifiers of the projects.
#[test]
fn resolves_modules() {
    let mut differences = String::new();
    for name in [
        "aliases",
        "defaults",
        "entities",
        "errors",
        "foreign",
        "inheritance",
        "modules",
        "order",
        "references",
        "scripts",
        "selectorless",
        "standalone",
        "typings",
        "values",
    ] {
        let golden = fixture(name);
        let sources: Vec<_> = golden.sources().map(|source| golden.path(source)).collect();
        let tsconfig = golden.path(&format!("{name}/tsconfig.json"));
        let host = FileSystemHost::new(Some(&tsconfig), &sources);
        for (file, entry) in golden.part("files") {
            for (specifier, target) in entry["imports"].as_object().into_iter().flatten() {
                let expected = target.as_str().map(|target| golden.path(target));
                let resolved = host.resolve_module(specifier, &golden.path(file));
                if resolved != expected {
                    _ = writeln!(differences, "{specifier} of {file}: {resolved:?}");
                }
            }
        }
    }
    assert!(differences.is_empty(), "{differences}");
}
