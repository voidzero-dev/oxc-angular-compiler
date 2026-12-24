//! Compares whole projects outside of the repository with recordings of them.
//!
//! ```sh
//! node crates/oxc_angular_typecheck/tools/oracle/main.cjs project <tsconfig> --out <file>
//! ORACLE_PROJECTS=<tsconfig>=<file>[,<tsconfig>=<file>...] \
//!   cargo test --release -p oxc_angular_typecheck --test main -- --ignored --nocapture projects
//! ```
//!
//! With `OWN_CHECK_FILES=1`, the type-check files are made from the project, and are not those of
//! ngtsc.

#![expect(clippy::print_stdout, reason = "the counts and times are for who runs it")]

use std::collections::BTreeMap;
use std::sync::Arc;
use std::time::Instant;

use oxc_angular_typecheck::compile::{Compilation, Stages};
use oxc_angular_typecheck::extended::ExtendedTemplateChecker;
use oxc_angular_typecheck::{Config, Diagnostic, Overlay, Session};
use rustc_hash::FxHashMap;
use serde_json::Value;

use crate::cases::{self, Case, Expected, File};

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
        let config = Config::read(tsconfig, "/", None, &overlay);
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
            cases::make_check_files(&session, &project_config, &extended, &mut compilation);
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
        drop(session);
        time("give the memory back");
        println!("all: {:?}", started.elapsed());
    }
    assert_eq!(differences, 0, "differences");
}
