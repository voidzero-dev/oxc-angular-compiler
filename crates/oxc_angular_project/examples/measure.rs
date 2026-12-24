//! Measures the index of a project of any size: the time and memory of reading its files, of all
//! scopes, references and errors, and of an edit.
//!
//! ```text
//! cargo run --release -p oxc_angular_project --example measure -- <tsconfig> <directory>...
//! ```
//!
//! The source files are the `.ts` files in the directories, without specs and `node_modules`.

#![expect(clippy::print_stdout, reason = "it is a program for the terminal")]

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::sync::{Mutex, PoisonError};
use std::time::Instant;

use oxc_angular_project::diagnostics::Diagnostic;
use oxc_angular_project::host::{FileSystemHost, Host};
use oxc_angular_project::ids::FileId;
use oxc_angular_project::options::Options;
use oxc_angular_project::project::{Dependencies, Project};
use oxc_angular_project::registry::{EmitInto, ImportFlags, Registry};
use oxc_angular_project::scope::TypeCheckScopes;
use rayon::prelude::*;

/// The files on the disk, of which one can have an edit.
struct Edited {
    host: FileSystemHost,
    edit: &'static Mutex<Option<(String, String)>>,
}

impl Host for Edited {
    fn read(&self, path: &str) -> Option<Cow<'_, str>> {
        let edit = self.edit.lock().unwrap_or_else(PoisonError::into_inner);
        match edit.as_ref() {
            Some((edited, text)) if edited == path => Some(Cow::Owned(text.clone())),
            _ => {
                drop(edit);
                self.host.read(path)
            }
        }
    }

    fn resolve_module(&self, specifier: &str, from: &str) -> Option<String> {
        self.host.resolve_module(specifier, from)
    }

    fn files_changed(&self) {
        self.host.files_changed();
    }
}

fn collect(directory: &Path, sources: &mut Vec<String>) {
    let mut entries: Vec<_> = fs::read_dir(directory).into_iter().flatten().flatten().collect();
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if path.is_dir() {
            if !name.starts_with('.') && name != "node_modules" && name != "dist" {
                collect(&path, sources);
            }
        } else if path.extension().is_some_and(|extension| extension == "ts")
            && ![".d.ts", ".spec.ts"].iter().any(|end| name.ends_with(end))
        {
            sources.push(path.to_string_lossy().into_owned());
        }
    }
}

/// The memory of this process in MB, now and at most.
fn memory() -> String {
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let field = |name: &str| -> usize {
        let line = status.lines().find_map(|line| line.strip_prefix(name));
        let kilobytes = line.and_then(|line| line.trim().split(' ').next()?.parse().ok());
        kilobytes.unwrap_or(0_usize) / 1024
    };
    format!("{} MB, at most {} MB", field("VmRSS:"), field("VmHWM:"))
}

/// What there is to do for the check files of some source files.
#[derive(Default)]
struct Counts {
    scopes: usize,
    directives: usize,
    errors: usize,
}

fn check(project: &Project, files: &[FileId], has_errors: bool) -> Counts {
    let registry = Registry::new(project);
    let scopes = TypeCheckScopes::new(&registry);
    let count = |&file: &FileId| {
        let mut counts = Counts::default();
        let mut dependencies = Dependencies::default();
        let mut records = vec![file];
        let mut templates = Vec::new();
        let into = EmitInto::CheckFile(file);
        for class in project.classes(file) {
            if registry.own_directive(class).is_none() {
                continue;
            }
            let scope = scopes.of(class);
            counts.scopes += 1;
            counts.directives += scope.directives.len();
            for directive in &scope.directives {
                counts.errors += usize::from(
                    registry.emit_class(&directive.reference, into, ImportFlags::VALUE).is_err(),
                );
            }
            records.extend_from_slice(&scope.files);
            templates.extend(project.template_file(class));
        }
        records.sort_unstable();
        records.dedup();
        dependencies.records = records.into();
        dependencies.templates = templates.into();
        project.set_dependencies(file, dependencies);
        if has_errors {
            counts.errors += registry.diagnostics(file).len();
        }
        counts
    };
    files.par_iter().map(count).reduce(Counts::default, |one, other| Counts {
        scopes: one.scopes + other.scopes,
        directives: one.directives + other.directives,
        errors: one.errors + other.errors,
    })
}

fn main() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    let [tsconfig, directories @ ..] = arguments.as_slice() else {
        println!("measure <tsconfig> <directory>...");
        return;
    };
    let mut sources = Vec::new();
    for directory in directories {
        collect(Path::new(directory), &mut sources);
    }
    let bytes: u64 = sources.iter().filter_map(|path| Some(fs::metadata(path).ok()?.len())).sum();
    println!("{} source files, {} MB", sources.len(), bytes / 1_000_000);

    let edit: &'static Mutex<Option<(String, String)>> = Box::leak(Box::default());
    let start = Instant::now();
    let host = Edited { host: FileSystemHost::new(Some(tsconfig), &sources), edit };
    let mut project = Project::open(Box::new(host), Options::default(), &sources);
    println!("read in {:?}; {}", start.elapsed(), memory());

    let all = project.sources().to_vec();
    for (what, has_errors) in [("scopes and references", false), ("the same with errors", true)] {
        let start = Instant::now();
        let Counts { scopes, directives, errors } = check(&project, &all, has_errors);
        println!(
            "{what} in {:?}: {scopes} scopes, {directives} directives, {errors} errors; {}",
            start.elapsed(),
            memory()
        );
    }

    // The kinds of errors, to see that they are those of the project.
    let registry = Registry::new(&project);
    let mut codes: BTreeMap<u32, Vec<Diagnostic>> = BTreeMap::new();
    for diagnostic in all.iter().flat_map(|&file| registry.diagnostics(file)) {
        codes.entry(diagnostic.code).or_default().push(diagnostic);
    }
    for (code, errors) in &codes {
        println!("{} errors NG{code}, such as", errors.len());
        for error in errors.iter().take(3) {
            let message = error.message.replace('\n', " ");
            println!("    {}@{}: {message}", project.path(error.file), error.range.start);
        }
    }
    // Most files have nothing that another one could use.
    let has_classes = |file: &&FileId| {
        project.classes(**file).any(|class| {
            registry.own_directive(class).is_some() || registry.ng_module(class).is_some()
        })
    };
    let edited: Vec<_> =
        all.iter().filter(has_classes).map(|&file| project.path(file).to_owned()).collect();
    drop(registry);

    // Edits of some files: one that only moves the positions, one that changes the selectors and
    // names of the pipes, and one that takes these back.
    let mut times = [Vec::new(), Vec::new()];
    let mut affected = Vec::new();
    let set = |path: &str, text: Option<String>| {
        let value = text.map(|text| (path.to_owned(), text));
        *edit.lock().unwrap_or_else(PoisonError::into_inner) = value;
    };
    for path in edited.iter().step_by((edited.len() / 200).max(1)) {
        let Ok(text) = fs::read_to_string(path) else { continue };
        let mut selectors = text.clone();
        for name in ["selector: '", "selector: \"", "name: '", "name: \""] {
            selectors = selectors.replace(name, &format!("{name}edited"));
        }
        for text in [Some(format!("// An edit.\n{text}")), Some(selectors), None] {
            set(path, text);
            let start = Instant::now();
            let update = project.update(&[path]);
            times[0].push(start.elapsed());
            let start = Instant::now();
            check(&project, &update.affected, true);
            times[1].push(start.elapsed());
            affected.push(update.affected.len());
        }
    }
    for (what, mut times) in ["an update", "what it affects"].into_iter().zip(times) {
        times.sort_unstable();
        if let (Some(median), Some(last)) = (times.get(times.len() / 2), times.last()) {
            println!("{what}: {median:?} (median of {}), at most {last:?}", times.len());
        }
    }
    affected.sort_unstable();
    println!(
        "affected files: {} (median), at most {}; {}",
        affected.get(affected.len() / 2).unwrap_or(&0),
        affected.last().unwrap_or(&0),
        memory()
    );
}
