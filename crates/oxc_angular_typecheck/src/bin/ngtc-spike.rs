//! Command line around the spike crate, for comparing with ngtsc and for measurements.
//!
//! ```text
//! ngtc-spike <tsconfig> --overlay <overlay.json> [--checkers N] [--fast] [--json <file>] [--queries <queries.json>] [--facts]
//!            [--edits N --edit <path>] [--edit-imports] [--sessions N] [--quiet]
//! ```
#![expect(clippy::print_stdout, clippy::print_stderr, reason = "a measurement tool")]

use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::time::{Duration, Instant};

use oxc_angular_typecheck::{Overlay, Session, Settings, configure, query, translate};
use serde_json::{Value, json};
use tsrs_ast::SourceFile;
use tsrs_core::P;

#[global_allocator]
static ALLOCATOR: mimalloc_safe::MiMalloc = mimalloc_safe::MiMalloc;

struct Args(Vec<String>);

impl Args {
    fn flag(&mut self, name: &str) -> bool {
        let found = self.0.iter().position(|arg| arg == name);
        found.inspect(|&index| drop(self.0.remove(index))).is_some()
    }
    fn value(&mut self, name: &str) -> Option<String> {
        let index = self.0.iter().position(|arg| arg == name)?;
        self.0.remove(index);
        Some(self.0.remove(index))
    }
}

/// `VmRSS` / `VmHWM` in MiB.
fn memory(field: &str) -> u64 {
    let status = std::fs::read_to_string("/proc/self/status").unwrap_or_default();
    status
        .lines()
        .find_map(|line| line.strip_prefix(field)?.strip_prefix(':'))
        .and_then(|rest| rest.trim().trim_end_matches(" kB").parse::<u64>().ok())
        .map_or(0, |kib| kib / 1024)
}

fn is_shim(file: P<SourceFile>) -> bool {
    file.file_name().ends_with(".ngtypecheck.ts")
}

fn diagnostics_json(session: &Session, files: &[P<SourceFile>]) -> Vec<Value> {
    session
        .diagnostics(files)
        .iter()
        .filter_map(|diagnostic| {
            let shim = diagnostic.file().is_some_and(is_shim);
            let location = translate::translate(diagnostic);
            // A shim diagnostic without a template position is not reported; neither is one of generated inline code.
            if shim && location.is_none() {
                return None;
            }
            let file = diagnostic.file().map(|file| file.file_name().to_string());
            Some(json!({
                "code": format!("TS{}", diagnostic.code()),
                "cat": diagnostic.category() as i32,
                "file": file,
                "tcb": location.map(|location| location.id),
                "start": location.map_or(diagnostic.pos(), |location| Some(location.start)),
                "length": location.map_or(diagnostic.len(), |l| Some(l.end - l.start)),
                "message": translate::message_text(diagnostic),
                "related": diagnostic.related_information().iter().map(|related| json!({
                    "file": related.file().map(|file| file.file_name().to_string()),
                    "start": related.pos(),
                    "length": related.len(),
                    "message": translate::message_text(related),
                })).collect::<Vec<_>>(),
            }))
        })
        .collect()
}

fn run_queries(session: &Session, file: &str) {
    let queries: Value = serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
    let ctx = tsrs_compiler::Context::default();
    for query in queries.as_array().unwrap() {
        let name = query["file"].as_str().unwrap();
        let file = session.program().get_source_file(name).expect("the queried file is loaded");
        let mut checker = session.program().get_type_checker_for_file_exclusive(&ctx, file);
        if let Some(span) = query["span"].as_array() {
            let span = (span[0].as_u64().unwrap() as u32, span[1].as_u64().unwrap() as u32);
            match query::node_with_span(file, span) {
                Some(node) => println!(
                    "{span:?} {} {:?}",
                    query::type_text(&mut checker, node),
                    query::type_facts(&mut checker, node)
                ),
                None => println!("{span:?} no node"),
            }
        } else {
            for identifier in query::decorator_import_identifiers(file) {
                println!(
                    "{} -> {:?}",
                    identifier.text(),
                    query::declaration_of(&mut checker, identifier)
                );
            }
        }
    }
}

/// The facts of every property access in every shim: the shape of the queries of the extended template checks.
/// Runs on the checkers that already checked the files.
fn query_every_read(session: &Session) {
    let start = Instant::now();
    let reads = AtomicUsize::new(0);
    let nullable = AtomicUsize::new(0);
    let files: Vec<_> = session.source_files().into_iter().filter(|&file| is_shim(file)).collect();
    let ctx = tsrs_compiler::Context::default();
    session.program().for_each_checker_group(&ctx, &files, |checker, _, file| {
        for node in query::property_reads(file) {
            reads.fetch_add(1, Ordering::Relaxed);
            let facts = query::type_facts(checker, node);
            nullable.fetch_add(usize::from(facts.is_nullable), Ordering::Relaxed);
        }
    });
    eprintln!(
        "facts of {} property reads in {} shims: {:.1?} ({} nullable)",
        reads.into_inner(),
        files.len(),
        start.elapsed(),
        nullable.into_inner(),
    );
}

fn main() {
    tsrs_core::allocator::init_mimalloc();
    let mut args = Args(std::env::args().skip(1).collect());
    let quiet = args.flag("--quiet");
    let settings = Settings {
        checkers: args.value("--checkers").map(|n| n.parse().unwrap()),
        fast: args.flag("--fast"),
    };
    let overlay_file = args.value("--overlay");
    let json_file = args.value("--json");
    let queries = args.value("--queries");
    let all_facts = args.flag("--facts");
    let edits: usize = args.value("--edits").map_or(0, |n| n.parse().unwrap());
    let edit = args.value("--edit");
    let edit_imports = args.flag("--edit-imports");
    let sessions: usize = args.value("--sessions").map_or(1, |n| n.parse().unwrap());
    let tsconfig = args.0.first().expect("a tsconfig").clone();
    configure(settings);

    let load_overlay = || {
        let overlay = Overlay::default();
        if let Some(file) = &overlay_file {
            let files: Value =
                serde_json::from_str(&std::fs::read_to_string(file).unwrap()).unwrap();
            for (path, text) in files.as_object().unwrap() {
                overlay.set(path, text.as_str().unwrap());
            }
        }
        Arc::new(overlay)
    };

    // Several sessions one after another in one process: what does not go back when a session ends shows in the RSS.
    for round in 1..sessions {
        let session = Session::open(&tsconfig, load_overlay(), settings).unwrap();
        let files = session.source_files();
        let count = session.diagnostics(&files).len();
        session.close();
        eprintln!("session {round}: {count} diagnostics, rss {} MiB", memory("VmRSS"));
    }

    let overlay = load_overlay();
    let start = Instant::now();
    let mut session = Session::open(&tsconfig, overlay, settings).unwrap();
    let loaded = start.elapsed();
    let files = session.source_files();
    let diagnostics = diagnostics_json(&session, &files);
    let checked = start.elapsed();
    if !quiet {
        for diagnostic in &diagnostics {
            let name = diagnostic["file"].as_str().unwrap_or("").rsplit('/').next().unwrap();
            println!(
                "{} {} {name} {} {}+{} {}",
                diagnostic["code"].as_str().unwrap(),
                diagnostic["cat"],
                diagnostic["tcb"].as_str().unwrap_or("-"),
                diagnostic["start"],
                diagnostic["length"],
                diagnostic["message"].as_str().unwrap()
            );
        }
    }
    if let Some(file) = json_file {
        std::fs::write(file, serde_json::to_string_pretty(&diagnostics).unwrap()).unwrap();
    }
    eprintln!(
        "files {} ({} checked), load {:.0?}, check {:.0?}, total {:.0?}, {} diagnostics, rss {} MiB, peak {} MiB",
        session.program().get_source_files().len(),
        files.len(),
        loaded,
        checked.saturating_sub(loaded),
        checked,
        diagnostics.len(),
        memory("VmRSS"),
        memory("VmHWM"),
    );
    if let Some(file) = queries {
        run_queries(&session, &file);
    }

    if all_facts {
        query_every_read(&session);
    }

    let Some(edit) = edit else { return };
    let original = tsrs_vfs::osvfs::fs().read_file(&edit);
    let shim_name = edit.replace(".ts", ".ngtypecheck.ts");
    let shim = session.program().get_source_file(&shim_name).map(|file| file.text().to_string());
    let mut times: Vec<(Duration, Duration)> = Vec::new();
    for round in 0..edits {
        // The edit of a watch cycle: a source file and, with it, its regenerated shim.
        let import = if edit_imports {
            format!("import * as added{round} from 'rxjs';\n")
        } else {
            String::new()
        };
        let mut changed = Vec::new();
        if let Some(original) = &original {
            session
                .overlay()
                .set(&edit, &format!("{import}{original}\nexport const edit = {round};\n"));
            changed.push(edit.as_str());
        }
        if let Some(shim) = &shim {
            session.overlay().set(&shim_name, &format!("{shim}\nconst edit = {round};\n"));
            changed.push(shim_name.as_str());
        }
        let start = Instant::now();
        let stats = session.update(&changed);
        let updated = start.elapsed();
        let files: Vec<_> =
            changed.iter().filter_map(|name| session.program().get_source_file(name)).collect();
        let count = diagnostics_json(&session, &files).len();
        let checked = start.elapsed();
        times.push((updated, checked.saturating_sub(updated)));
        if round < 5 || round % 50 == 0 || round + 1 == edits {
            eprintln!(
                "edit {round}: {stats:?}, update {updated:.1?}, check of {} files {:.1?}, {count} diagnostics, rss {} MiB",
                files.len(),
                checked.saturating_sub(updated),
                memory("VmRSS"),
            );
        }
    }
    if edits > 0 {
        let median = |mut all: Vec<Duration>| {
            all.sort_unstable();
            all[all.len() / 2]
        };
        eprintln!(
            "median of {edits} edits: update {:.1?}, check {:.1?}",
            median(times.iter().map(|time| time.0).collect()),
            median(times.iter().map(|time| time.1).collect()),
        );
        let start = Instant::now();
        let files = session.source_files();
        let count = diagnostics_json(&session, &files).len();
        eprintln!("whole program after the edits: {count} diagnostics in {:.0?}", start.elapsed());
    }
}
