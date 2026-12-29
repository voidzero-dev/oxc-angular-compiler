//! Measures the time to read all source files of a project: their records, those of the declaration
//! files that they lead to, and the classes that values of other files decide.
//!
//! ```text
//! RAYON_NUM_THREADS=1 cargo run --release -p oxc_angular_project --example index -- \
//!     <tsconfig> <directory>... [--runs <count>] [--specs]
//! ```
//!
//! The source files are the `.ts` files in the directories, without `node_modules`, and without
//! specs if not `--specs`. The files are read once before, so that the system has them in memory.

#![expect(clippy::print_stdout, reason = "it is a program for the terminal")]

use std::fs;
use std::path::Path;
use std::time::{Duration, Instant};

use oxc_angular_project::host::FileSystemHost;
use oxc_angular_project::options::Options;
use oxc_angular_project::project::Project;
use rayon::prelude::*;

fn collect(directory: &Path, has_specs: bool, sources: &mut Vec<String>) {
    let mut entries: Vec<_> = fs::read_dir(directory).into_iter().flatten().flatten().collect();
    entries.sort_by_key(fs::DirEntry::file_name);
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if path.is_dir() {
            if !name.starts_with('.') && name != "node_modules" && name != "dist" {
                collect(&path, has_specs, sources);
            }
            continue;
        }
        let mut parts = name.rsplit('.');
        let is_source = match (parts.next(), parts.next()) {
            (Some("ts"), Some("d")) => false,
            (Some("ts"), Some("spec")) => has_specs,
            (extension, _) => extension == Some("ts"),
        };
        if is_source {
            sources.push(path.to_string_lossy().into_owned());
        }
    }
}

/// The time that all threads of this process were running, in steps of 10 ms.
fn cpu() -> Duration {
    let stat = fs::read_to_string("/proc/self/stat").unwrap_or_default();
    // The name of the program can have spaces.
    let fields = stat.rsplit(')').next().unwrap_or_default().split_ascii_whitespace();
    let ticks: u64 = fields.skip(11).take(2).filter_map(|ticks| ticks.parse::<u64>().ok()).sum();
    Duration::from_millis(ticks * 10)
}

fn main() {
    let mut arguments: Vec<String> = std::env::args().skip(1).collect();
    let mut runs = 5;
    if let Some(at) = arguments.iter().position(|argument| argument == "--runs") {
        runs = arguments.get(at + 1).and_then(|count| count.parse().ok()).unwrap_or(runs);
        arguments.drain(at..arguments.len().min(at + 2));
    }
    let has_specs = arguments.iter().any(|argument| argument == "--specs");
    arguments.retain(|argument| argument != "--specs");
    let [tsconfig, directories @ ..] = arguments.as_slice() else {
        println!("index <tsconfig> <directory>... [--runs <count>] [--specs]");
        return;
    };
    let mut sources = Vec::new();
    for directory in directories {
        collect(Path::new(directory), has_specs, &mut sources);
    }
    let bytes: usize = sources.iter().filter_map(|path| Some(fs::read(path).ok()?.len())).sum();
    println!(
        "{} source files, {} kB, {} threads",
        sources.len(),
        bytes / 1000,
        rayon::current_num_threads()
    );
    for run in 1..=runs {
        let (start, before) = (Instant::now(), cpu());
        let host = FileSystemHost::new(Some(tsconfig), &sources);
        let project = Project::open(Box::new(host), Options::default(), &sources);
        let (read, read_cpu) = (start.elapsed(), cpu().saturating_sub(before));
        let count = |&file| {
            project
                .classes(file)
                .filter(|class| {
                    let class = project.class(*class);
                    class.directive.is_some() || class.pipe.is_some() || class.ng_module.is_some()
                })
                .count()
        };
        let classes: usize = project.sources().par_iter().map(count).sum();
        println!(
            "run {run}: read in {read:?} (CPU {read_cpu:?}), with all classes in {:?} (CPU {:?}): \
             {classes} classes with metadata",
            start.elapsed(),
            cpu().saturating_sub(before)
        );
    }
}
