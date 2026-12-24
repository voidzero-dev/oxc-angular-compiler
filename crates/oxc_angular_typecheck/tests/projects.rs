//! Compares whole projects outside of the repository with recordings of them.
//!
//! ```sh
//! node crates/oxc_angular_typecheck/tools/oracle/main.cjs project <tsconfig> --out <file>
//! ORACLE_PROJECTS=<tsconfig>=<file>[,<tsconfig>=<file>...] \
//!   cargo test --release -p oxc_angular_typecheck --test main -- --ignored --nocapture projects
//! ```
//!
//! With `UPDATES=<count>`, some files are changed one after another, for the times and the memory.
//! With `OWN_CHECK_FILES=1`, the type-check files are made from the project, and are not those of
//! ngtsc.

#![expect(clippy::print_stdout, reason = "the counts and times are for who runs it")]

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use oxc_angular_project::host::Host;
use oxc_angular_typecheck::compile::{Compilation, Stages};
use oxc_angular_typecheck::extended::ExtendedTemplateChecker;
use oxc_angular_typecheck::host::ProgramHost;
use oxc_angular_typecheck::{Changes, Config, Diagnostic, Overlay, Session};
use rustc_hash::FxHashMap;
use serde_json::Value;
use tsrs_core::{CompilerOptions, Tristate};

use crate::cases::{self, Case, Expected, File};
use crate::sessions::resident_memory;

/// The recording of a project, with the texts of its files.
fn read(recording: &str, root: &str) -> File {
    let text = std::fs::read_to_string(recording).unwrap();
    let mut file: File = serde_json::from_str(&text).unwrap();
    let mut case = file.cases.pop().unwrap();
    let absolute = |name: &mut String| {
        if !name.starts_with('/') {
            *name = format!("{root}/{name}");
        }
    };
    for (name, _) in &mut case.shims {
        absolute(name);
    }
    for source in &mut case.sources {
        absolute(&mut source.file);
        absolute(&mut source.shim);
        case.files.push((source.file.clone(), file.texts.len()));
        file.texts.push(std::fs::read_to_string(&source.file).unwrap());
        for class in &mut source.classes {
            if let Some(template) = &mut class.template {
                absolute(&mut template.url);
            }
        }
    }
    file.cases.push(case);
    file
}

/// What a diagnostic is about, and its text.
fn split(line: &str) -> (&str, &str) {
    line.split_once(": ").unwrap()
}

/// Prints what differs between two lists of diagnostics, and how often each kind does. Returns the
/// number of differences.
fn compare(stage: &str, root: &str, expected: &[Expected], actual: &[Diagnostic]) -> usize {
    // tsrs has the libraries of TypeScript in itself.
    let normalize = |text: String| {
        let text = text.replace(&format!("{root}/"), "").replace("bundled:///libs/", "lib/");
        let text = cases::with_documentation(&text);
        match text.rfind("typescript/lib/") {
            Some(_) => regex_lib(&text),
            None => text,
        }
    };
    let expected: Vec<String> = expected.iter().map(|it| normalize(it.lines())).collect();
    let actual: Vec<String> = actual.iter().map(|it| normalize(cases::lines(it))).collect();
    let mut by_place: FxHashMap<&str, Vec<&str>> = FxHashMap::default();
    for line in &actual {
        let (place, text) = split(line);
        by_place.entry(place).or_default().push(text);
    }
    let mut kinds: BTreeMap<String, usize> = BTreeMap::new();
    let mut show = |kind: &str, code: &str, text: String| {
        println!("{stage}: {kind}: {text}");
        *kinds.entry(format!("{kind} {code}")).or_default() += 1;
    };
    let code = |place: &str| place.split(' ').nth(1).unwrap_or_default().to_string();
    let mut same = 0;
    for line in &expected {
        let (place, text) = split(line);
        let Some(texts) = by_place.get_mut(place).filter(|texts| !texts.is_empty()) else {
            show("missing", &code(place), line.clone());
            continue;
        };
        if let Some(index) = texts.iter().position(|other| *other == text) {
            texts.remove(index);
            same += 1;
        } else {
            let other = texts.remove(0);
            show("text", &code(place), format!("{line}  => {other}"));
        }
    }
    for line in &actual {
        let (place, text) = split(line);
        let Some(texts) = by_place.get_mut(place) else { continue };
        if let Some(index) = texts.iter().position(|other| *other == text) {
            texts.remove(index);
            show("extra", &code(place), line.clone());
        }
    }
    println!("{stage}: {} of ngtsc, {} of ours, {same} the same", expected.len(), actual.len());
    let mut places = expected.iter().zip(&actual).map(|(a, b)| (split(a).0, split(b).0));
    if let Some((expected, actual)) = places.find(|(expected, actual)| expected != actual) {
        println!("{stage}: another order: {expected} => {actual}");
    }
    for (kind, count) in &kinds {
        println!("{stage}:   {count} {kind}");
    }
    kinds.values().sum()
}

/// `node_modules/typescript/lib/lib.dom.d.ts` in place of the path of an installation.
fn regex_lib(text: &str) -> String {
    text.split(' ')
        .map(|word| match word.find("typescript/lib/lib.") {
            Some(at) => format!("lib/{}", &word[at + "typescript/lib/".len()..]),
            None => word.to_string(),
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// The oracle does not look at styles either: a project can have a build that makes them.
struct WithStyles(ProgramHost);

impl Host for WithStyles {
    fn read(&self, path: &str) -> Option<Cow<'_, str>> {
        let is_style = [".css", ".scss"].iter().any(|extension| path.ends_with(extension));
        if is_style { Some(Cow::Borrowed("")) } else { self.0.read(path) }
    }

    fn resolve_module(&self, specifier: &str, from: &str) -> Option<String> {
        self.0.resolve_module(specifier, from)
    }
}

#[test]
#[ignore = "needs projects outside of the repository"]
fn projects() {
    let projects = std::env::var("ORACLE_PROJECTS").expect("the projects to compare");
    let mut differences = 0;
    for project in projects.split(',') {
        let (tsconfig, recording) = project.split_once('=').expect("<tsconfig>=<recording>");
        println!("## {tsconfig}");
        let started = Instant::now();
        let mut lap = started;
        let mut time = |what: &str| {
            println!("{what}: {:?}", lap.elapsed());
            lap = Instant::now();
        };
        let overlay = Overlay::on_disk();
        // `ngc --noEmit`
        let options = CompilerOptions { no_emit: Tristate::True, ..CompilerOptions::default() };
        let config = Config::read(tsconfig, "/", Some(&options), &overlay);
        assert!(config.errors.is_empty(), "{:?}", config.errors);
        let root = config.base_path();
        let file = read(recording, &root);
        time("read the recording");
        let case: &Case = &file.cases[0];
        let Value::Object(stages) = &case.stages else { panic!("no stages") };
        let expected = |stage: &str| -> Vec<Expected> {
            stages.get(stage).map_or_default(|it| serde_json::from_value(it.clone()).unwrap())
        };

        let mut compilation = Compilation::new(&config);
        let extended =
            ExtendedTemplateChecker::new(&config.angular, config.compiler_options().into());
        let is_own = std::env::var_os("OWN_CHECK_FILES").is_some();
        let project_config = cases::ProjectConfig::new(&config);
        if !is_own {
            compilation.check_files = case.check_files(&file);
            case.check_templates(&file, &mut compilation.check_files, &extended);
            time("bind and check the templates");
        }
        let angular = config.angular.clone();
        let removed_options = config.removed_options.clone();
        let is_inline = |file: &cases::Source| file.has_inlines && !case.copies;
        let mut session = Session::open(config, Arc::clone(&overlay), None);
        time("open the program");
        if is_own {
            let host = WithStyles(session.host());
            cases::make_check_files(&session, host, &project_config, &extended, &mut compilation);
            time("make the check files");
        }
        let has_inlines = !is_own && case.sources.iter().any(is_inline);
        if !has_inlines {
            session.set_check_files(&compilation.check_files);
            time("add the check files");
        }
        let stages = Stages::new(&session, &angular, &removed_options, &compilation);
        let [options, syntactic, semantic] =
            [stages.options(), stages.syntactic(), stages.semantic()];
        time("check the sources");
        if has_inlines {
            session.set_check_files(&compilation.check_files);
            time("add the check files");
        }
        let stages = Stages::new(&session, &angular, &removed_options, &compilation);
        let templates = stages.angular();
        time("check the templates");
        for (stage, actual) in [
            ("options", options),
            ("syntactic", syntactic),
            ("semantic", semantic),
            ("angular", templates),
        ] {
            differences += compare(stage, &root, &expected(stage), &actual);
        }
        let updates = std::env::var("UPDATES").map_or(0, |count| count.parse().unwrap());
        for index in 0..updates {
            // A source and its type-check file change, as they do when someone writes in an editor.
            let file = &compilation.check_files[index * 7 % compilation.check_files.len()];
            let source = format!("{}\n// {index}\n", overlay.read(&file.source.name).unwrap());
            overlay.set(&file.source.name, source);
            let text = format!("{}\n// {index}\n", file.text);
            let stats = session.update(Changes {
                changed: &[&file.source.name],
                check_files: &[(&file.path, &text)],
                ..Changes::default()
            });
            time(&format!("update {index} {stats:?}"));
            let stages = Stages::new(&session, &angular, &removed_options, &compilation);
            let found = stages.semantic().len() + stages.angular().len();
            println!("{found} diagnostics, {} MB", resident_memory());
            time("check everything again");
        }
        drop(session);
        time("give the memory back");
        println!("all: {:?}", started.elapsed());
    }
    assert_eq!(differences, 0, "differences");
}
