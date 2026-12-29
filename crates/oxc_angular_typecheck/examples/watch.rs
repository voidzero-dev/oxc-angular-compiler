//! How long a program takes to follow an edit, and what many edits do to the memory.
//!
//! ```text
//! cargo run --release -p oxc_angular_typecheck --example watch -- -p <tsconfig> --edits <file> [options]
//! ```
//!
//! The file has a JSON array of `{ "label", "path", "from", "to" }`. Each edit is made in memory and
//! taken back again, so the files on the disk stay as they are. Options:
//!
//! ```text
//! --count <n>         how often each edit is made (5)
//! --checkers <count>  the number of type checkers
//! --lenient           take stylesheets that are not there as empty ones
//! --memory            print the memory after each 100 edits, and not the time of the steps
//! ```

#![expect(clippy::print_stdout, reason = "it is a program for the terminal")]

use std::fs;
use std::sync::Arc;
use std::time::{Duration, Instant};

use oxc_angular_typecheck::compile::Stage;
use oxc_angular_typecheck::driver::{DriverOptions, NgProgram, read_configuration};
use oxc_angular_typecheck::{Changes, Overlay};

#[global_allocator]
static ALLOCATOR: mimalloc_safe::MiMalloc = mimalloc_safe::MiMalloc;

#[derive(serde::Deserialize)]
struct Edit {
    label: String,
    path: String,
    from: String,
    to: String,
}

/// A line of `/proc/self/status`, in MB.
fn memory(field: &str) -> u64 {
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find_map(|line| line.strip_prefix(field)?.strip_prefix(':'));
    let kilobytes = line.and_then(|it| it.trim().trim_end_matches(" kB").parse::<u64>().ok());
    kilobytes.map_or(0, |kilobytes| kilobytes / 1024)
}

/// The steps that are measured: the program, and each stage.
const STEPS: [&str; 5] = ["update", "options", "syntax", "sources", "templates"];

/// Runs all stages, whether or not one has errors.
fn run_stages(program: &NgProgram, times: &mut [Duration; 5]) -> usize {
    let mut count = 0;
    for (stage, time) in Stage::ALL.into_iter().zip(&mut times[1..]) {
        let started = Instant::now();
        count += program.stages().run(stage).len();
        *time = started.elapsed();
    }
    count
}

fn milliseconds(time: Duration) -> f64 {
    time.as_secs_f64() * 1e3
}

fn main() {
    #[cfg(target_os = "linux")]
    tsrs_core::allocator::init_mimalloc();
    let mut arguments: Vec<String> = std::env::args().skip(1).collect();
    let mut flag = |name: &str| {
        let found = arguments.iter().position(|argument| argument == name);
        found.inspect(|&index| drop(arguments.remove(index))).is_some()
    };
    let (allow_missing_styles, is_memory) = (flag("--lenient"), flag("--memory"));
    let value = |name: &str| {
        let index = arguments.iter().position(|argument| argument == name)?;
        arguments.get(index + 1).cloned()
    };
    let project = value("-p").expect("there is a -p <tsconfig>");
    let edits = fs::read_to_string(value("--edits").expect("there is an --edits <file>"));
    let edits: Vec<Edit> = serde_json::from_str(&edits.expect("the file can be read"))
        .expect("the file has a JSON array of edits");
    let count = value("--count").map_or(5, |it| it.parse().expect("a number"));
    let checkers = value("--checkers").map(|it| it.parse().expect("a number"));
    let options = DriverOptions { checkers, allow_missing_styles, ..DriverOptions::default() };

    let overlay = Overlay::on_disk();
    let mut times = [Duration::ZERO; 5];
    let started = Instant::now();
    let config = read_configuration(&project, "/", &overlay);
    assert!(config.errors.is_empty(), "the tsconfig has errors");
    let mut program = NgProgram::open(config, &overlay, options);
    times[0] = started.elapsed();
    let found = run_stages(&program, &mut times);
    let print = |label: &str, times: &[Duration; 5]| {
        let steps: Vec<String> = STEPS
            .iter()
            .zip(times)
            .map(|(step, &time)| format!("{step} {:.1}", milliseconds(time)))
            .collect();
        let all = milliseconds(times.iter().sum());
        println!("{all:>8.1} ms  {label} ({})", steps.join(", "));
    };
    print("first check", &times);
    println!("{found} diagnostics, {} MB", memory("VmRSS"));

    let originals: Vec<String> = edits
        .iter()
        .map(|edit| overlay.read(&edit.path).unwrap_or_else(|| panic!("no file {}", edit.path)))
        .collect();
    let mut made = 0;
    for (edit, original) in edits.iter().zip(&originals) {
        let Edit { label, path, from, to } = edit;
        assert!(original.contains(from.as_str()), "{label}: {path} has no {from}");
        let edited: Arc<str> = original.replacen(from.as_str(), to, 1).into();
        let original: Arc<str> = original.as_str().into();
        let mut all: Vec<[Duration; 5]> = Vec::new();
        let mut counts = [0; 2];
        for _ in 0..count {
            for (text, count) in [&edited, &original].into_iter().zip(&mut counts) {
                let texts = vec![(path.clone(), Some(Arc::clone(text)))];
                let mut times = [Duration::ZERO; 5];
                let started = Instant::now();
                program = program.update(&Changes { texts, ..Changes::default() });
                times[0] = started.elapsed();
                *count = run_stages(&program, &mut times);
                all.push(times);
                made += 1;
                if is_memory && made % 100 == 0 {
                    println!("{made:>6} edits: {} MB", memory("VmRSS"));
                }
            }
        }
        if !is_memory {
            all.sort_by_key(|times| times.iter().sum::<Duration>());
            print(label, &all[all.len() / 2]);
            println!("            {} and {} diagnostics", counts[0], counts[1]);
        }
    }
    println!("{} MB now, {} MB at most", memory("VmRSS"), memory("VmHWM"));
    // As when a process ends, the system gets the memory back.
    std::mem::forget(program);
}
