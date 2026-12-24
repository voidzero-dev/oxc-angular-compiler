//! `ngc --noEmit` in Rust: for the comparison of projects with ngtsc, and for measurements.
//!
//! ```text
//! cargo run --release -p oxc_angular_typecheck --example ngc -- -p <tsconfig> [options]
//! ```
//!
//! It prints what `ngc` prints, and exits as `ngc` does. Options:
//!
//! ```text
//! --angular <version> check as this version of Angular does, not as the newest
//! --checkers <count>  the number of type checkers
//! --lenient           take stylesheets that are not there as empty ones
//! --all               go on after a stage with errors, where `ngc` stops
//! --stages <file>     write what each stage finds as JSON, with `--all`
//! --shims <dir>       write the type-check files into a directory
//! --times             print how long each step took, and the memory
//! --quiet             do not print the diagnostics
//! ```
//!
//! `RAYON_NUM_THREADS` is the number of threads that read files and make type-check files.

#![expect(clippy::print_stdout, clippy::print_stderr, reason = "it is a program for the terminal")]

use std::fs;
use std::path::Path;
use std::process::ExitCode;
use std::time::{Duration, Instant};

use oxc_angular_compiler::AngularVersion;
use oxc_angular_typecheck::Overlay;
use oxc_angular_typecheck::compile::Stage;
use oxc_angular_typecheck::diagnostic::{Category, Diagnostic, Location, MessageChain, code_text};
use oxc_angular_typecheck::driver::{DriverOptions, NgProgram, read_configuration};
use oxc_angular_typecheck::format::{
    FormatHost, exit_code, format_diagnostics_with_color_and_context,
};
use serde_json::{Value, json};

#[global_allocator]
static ALLOCATOR: mimalloc_safe::MiMalloc = mimalloc_safe::MiMalloc;

struct Arguments(Vec<String>);

impl Arguments {
    fn flag(&mut self, name: &str) -> bool {
        let found = self.0.iter().position(|argument| argument == name);
        found.inspect(|&index| drop(self.0.remove(index))).is_some()
    }

    fn value(&mut self, name: &str) -> Option<String> {
        let index = self.0.iter().position(|argument| argument == name)?;
        self.0.remove(index);
        (index < self.0.len()).then(|| self.0.remove(index))
    }
}

/// A line of `/proc/self/status`, in MB.
fn memory(field: &str) -> u64 {
    let status = fs::read_to_string("/proc/self/status").unwrap_or_default();
    let line = status.lines().find_map(|line| line.strip_prefix(field)?.strip_prefix(':'));
    let kilobytes = line.and_then(|it| it.trim().trim_end_matches(" kB").parse::<u64>().ok());
    kilobytes.map_or(0, |kilobytes| kilobytes / 1024)
}

/// A diagnostic as `tools/oracle/describe.cjs` writes it.
fn describe(diagnostic: &Diagnostic, root: &str) -> Value {
    let describe = |code: i32, category, location: Option<&Location>, message: &MessageChain| {
        let code = code_text(code);
        let code = match code.strip_prefix("TS").and_then(|code| code.parse::<u32>().ok()) {
            Some(code) => json!(code),
            None => json!(code),
        };
        let relative = |name: &str| name.strip_prefix(root).unwrap_or(name).to_string();
        json!({
            "code": code,
            "category": match category {
                Category::Warning => "Warning",
                Category::Error => "Error",
                Category::Suggestion => "Suggestion",
                Category::Message => "Message",
            },
            "file": location.map(|location| relative(&location.file.name)),
            "span": location.map(|location| [location.start, location.length]),
            "message": message.flatten("\n").replace(root, ""),
        })
    };
    let Diagnostic { code, category, location, message, related, .. } = diagnostic;
    let mut value = describe(*code, *category, location.as_ref(), message);
    let related = related.iter().map(|related| {
        describe(related.code, related.category, related.location.as_ref(), &related.message)
    });
    value["related"] = related.collect();
    value
}

fn main() -> ExitCode {
    #[cfg(target_os = "linux")]
    tsrs_core::allocator::init_mimalloc();
    let mut arguments = Arguments(std::env::args().skip(1).collect());
    let options = DriverOptions {
        checkers: arguments.value("--checkers").and_then(|count| count.parse().ok()),
        angular_version: arguments.value("--angular").and_then(|it| AngularVersion::parse(&it)),
        allow_missing_styles: arguments.flag("--lenient"),
        ..DriverOptions::default()
    };
    let stages_file = arguments.value("--stages");
    let shims_directory = arguments.value("--shims");
    let runs_all = arguments.flag("--all") || stages_file.is_some();
    let (has_times, is_quiet) = (arguments.flag("--times"), arguments.flag("--quiet"));
    let project = arguments.value("-p").or_else(|| arguments.0.pop()).unwrap_or_else(|| ".".into());
    let current_directory = std::env::current_dir().unwrap_or_default();
    let current_directory = current_directory.to_string_lossy().replace('\\', "/");

    let started = Instant::now();
    let mut steps: Vec<(&str, Duration)> = Vec::new();
    let files = Overlay::on_disk();
    let config = read_configuration(&project, &current_directory, &files);
    steps.push(("read the tsconfig", started.elapsed()));
    if !config.errors.is_empty() {
        let host = FormatHost::without_options(&current_directory);
        eprint!("{}", format_diagnostics_with_color_and_context(&config.errors, &host));
        return ExitCode::from(u8::try_from(exit_code(&config.errors)).unwrap_or(1));
    }
    let host = FormatHost::new(&config);
    let root = format!("{}/", config.base_path());

    let program = NgProgram::open(config, &files, options);
    let times = program.times();
    steps.extend([
        ("make the program", times.program),
        ("read the classes", times.index),
        ("make the type-check files", times.check_files),
        ("add them to the program", times.check_program),
    ]);
    if let Some(directory) = shims_directory {
        for file in &program.compilation().check_files {
            let name = file.path.strip_prefix(&root).unwrap_or(&file.path);
            let path = Path::new(&directory).join(name);
            path.parent().map(fs::create_dir_all);
            fs::write(&path, &file.text).expect("the directory can be written");
        }
    }

    let mut found = Vec::new();
    for stage in Stage::ALL {
        let (name, step) = match stage {
            Stage::Options => ("options", "check the options"),
            Stage::Syntactic => ("syntactic", "collect the syntax errors"),
            Stage::Semantic => ("semantic", "check the sources"),
            Stage::Angular => ("angular", "check the templates"),
        };
        let lap = Instant::now();
        found.push((name, program.stages().run(stage)));
        steps.push((step, lap.elapsed()));
        if !runs_all && found.iter().any(|(_, found)| found.iter().any(Diagnostic::is_error)) {
            break;
        }
    }
    if let Some(file) = stages_file {
        let describe = |diagnostics: &Vec<Diagnostic>| -> Value {
            diagnostics.iter().map(|diagnostic| describe(diagnostic, &root)).collect()
        };
        let stages = found.iter().map(|(name, stage)| ((*name).to_string(), describe(stage)));
        let stages = Value::Object(stages.collect());
        fs::write(file, format!("{stages:#}\n")).expect("the file can be written");
    }

    // Without `--all` nothing is there after a stage with an error.
    let diagnostics: Vec<Diagnostic> = found.into_iter().flat_map(|(_, stage)| stage).collect();
    let mut text = format_diagnostics_with_color_and_context(&diagnostics, &host);
    if is_quiet {
        text.clear();
    }
    eprint!("{text}");
    if has_times {
        for (step, time) in steps {
            println!("{:>8.1} ms  {step}", time.as_secs_f64() * 1e3);
        }
        println!("{:>8.1} ms  in all", started.elapsed().as_secs_f64() * 1e3);
        println!("{:>8} MB  now, {} MB at most", memory("VmRSS"), memory("VmHWM"));
        println!(
            "{} files, {} type-check files, {} diagnostics",
            program.session().program().get_source_files().len(),
            program.compilation().check_files.len(),
            diagnostics.len()
        );
    }
    // As a process of `ngc` does, it leaves the memory to the system.
    std::mem::forget(program);
    ExitCode::from(u8::try_from(exit_code(&diagnostics)).unwrap_or(1))
}
