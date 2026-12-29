//! Makes the check files of a project of any size, and measures the time.
//!
//! ```text
//! cargo run --release -p oxc_angular_tcb --example check_files -- \
//!     <tsconfig> <directory>... [--runs <count>] [--out <directory>]
//! ```
//!
//! The source files are the `.ts` files in the directories, without specs and `node_modules`.
//! `--out` writes the check files, each with the number of its source for a name.

#![expect(clippy::print_stdout, reason = "it is a program for the terminal")]

use std::fs;
use std::path::{Path, PathBuf};
use std::time::Instant;

use oxc_angular_project::host::FileSystemHost;
use oxc_angular_project::options::Options;
use oxc_angular_project::project::Project;
use oxc_angular_project::registry::Registry;
use oxc_angular_project::scope::TypeCheckScopes;
use oxc_angular_tcb::api::TypeCheckingConfig;
use oxc_angular_tcb::ngtsc::context::InliningMode;
use oxc_angular_tcb::ngtsc::project::{CheckFiles, CheckOptions};

fn collect(directory: &Path, sources: &mut Vec<String>) {
    let mut entries: Vec<_> = fs::read_dir(directory).into_iter().flatten().flatten().collect();
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        let mut parts = name.rsplit('.');
        if path.is_dir() {
            if !name.starts_with('.') && name != "node_modules" && name != "dist" {
                collect(&path, sources);
            }
        } else if parts.next() == Some("ts") && !matches!(parts.next(), Some("d" | "spec")) {
            sources.push(path.to_string_lossy().into_owned());
        }
    }
}

/// Takes an option and its value from the arguments.
fn take(arguments: &mut Vec<String>, name: &str) -> Option<String> {
    let at = arguments.iter().position(|argument| argument == name)?;
    let value = arguments.get(at + 1).cloned();
    arguments.drain(at..arguments.len().min(at + 2));
    value
}

fn main() {
    let mut arguments: Vec<String> = std::env::args().skip(1).collect();
    let runs = take(&mut arguments, "--runs").and_then(|runs| runs.parse().ok()).unwrap_or(5);
    let out = take(&mut arguments, "--out").map(PathBuf::from);
    let [tsconfig, directories @ ..] = arguments.as_slice() else {
        println!("check_files <tsconfig> <directory>... [--runs <count>] [--out <directory>]");
        return;
    };
    let mut sources = Vec::new();
    for directory in directories {
        collect(Path::new(directory), &mut sources);
    }
    println!("{} source files, {} threads", sources.len(), rayon::current_num_threads());

    // That of `strictTemplates`. A constructor in a source file is of no use to a copy of it.
    let config = TypeCheckingConfig {
        apply_template_context_guards: true,
        check_template_bodies: true,
        always_check_schema_in_template_bodies: true,
        check_type_of_input_bindings: true,
        check_control_flow_bodies: true,
        strict_null_input_bindings: true,
        check_type_of_attributes: true,
        check_type_of_output_events: true,
        check_type_of_animation_events: true,
        check_type_of_dom_events: true,
        check_type_of_dom_references: true,
        check_type_of_non_dom_references: true,
        check_type_of_pipes: true,
        strict_safe_navigation_types: true,
        use_context_generic_type: true,
        strict_literal_types: true,
        allow_signals_in_two_way_bindings: true,
        allow_dom_event_assertion: true,
        ..TypeCheckingConfig::default()
    };
    for run in 1..=runs {
        let start = Instant::now();
        let host = FileSystemHost::new(Some(tsconfig), &sources);
        let project = Project::open(Box::new(host), Options::default(), &sources);
        let read = start.elapsed();

        let start = Instant::now();
        let registry = Registry::new(&project);
        let scopes = TypeCheckScopes::new(&registry);
        let options = CheckOptions {
            config: &config,
            inlining: InliningMode::CopySourceToTcb,
            type_check_host_bindings: true,
            doc_page_base_url: "https://angular.dev",
            failed: None,
        };
        let made = CheckFiles::new(&registry, &scopes, options).all(project.sources(), |_| ());
        let first = start.elapsed();
        let start = Instant::now();
        let again = CheckFiles::new(&registry, &scopes, options).all(project.sources(), |_| ());
        println!(
            "run {run}: read {read:.1?}, check files {first:.1?}, again {:.1?}",
            start.elapsed()
        );
        assert_eq!(made.len(), again.len());

        if run == 1 {
            let files = || made.iter().filter_map(|made| made.check_file.as_ref());
            println!(
                "{} check files with {} blocks and {} kB, {} with a copy of the source, {} findings, \
                 {} components with an import error, {} classes that cannot be bound, {} fatal errors",
                files().count(),
                files().map(|file| file.blocks.len()).sum::<usize>(),
                files().map(|file| file.text.len()).sum::<usize>() / 1000,
                files().filter(|file| file.has_copied_source).count(),
                files().map(|file| file.genesis.len()).sum::<usize>(),
                made.iter().map(|made| made.template_errors.len()).sum::<usize>(),
                made.iter().map(|made| made.bind_errors.len()).sum::<usize>(),
                files().filter(|file| file.error.is_some()).count(),
            );
            if let Some(out) = &out {
                for file in files() {
                    let path = out.join(format!("{}.ts", file.source.0));
                    let text = format!("// {}\n{}", file.path, file.text);
                    fs::write(&path, text).unwrap_or_else(|e| panic!("{}: {e}", path.display()));
                }
            }
        }
    }
}
