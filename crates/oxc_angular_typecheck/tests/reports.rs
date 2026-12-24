//! Compares what the specs of some version of Angular report with what this crate reports as that
//! version. The recordings are large and not in the repository:
//!
//! ```text
//! ANGULAR_SOURCES=<checkout> ANGULAR_PACKAGES=<directory> node tools/oracle/main.cjs reports --out <directory>
//! ANGULAR_PACKAGES=<directory> node tools/oracle/main.cjs installed --out <directory>
//! ORACLE_REPORTS=<directory> cargo test -p oxc_angular_typecheck -- --ignored reports
//! ```

#![expect(clippy::print_stdout, reason = "the counts are for who runs it")]

use std::path::Path;

use oxc_angular_compiler::AngularVersion;
use oxc_angular_typecheck::compile::Stage;
use oxc_angular_typecheck::driver::DriverOptions;

use crate::cases::{self, Expected, File, Programs, Report};
use crate::driver::compare_installed;
use crate::support::golden;

#[test]
#[ignore = "needs a recording"]
fn reports() {
    let directories = std::env::var("ORACLE_REPORTS").expect("the directories of recordings");
    for directory in directories.split(':') {
        compare(Path::new(directory));
    }
}

/// The projects of the tests, of which a version reports something else in some. Writes the
/// differences to `installed.diff` in the directory of the recording.
#[test]
#[ignore = "needs a recording"]
fn installed() {
    let directories = std::env::var("ORACLE_REPORTS").expect("the directories of recordings");
    for directory in directories.split(':').map(Path::new) {
        let file: File = golden::read(&directory.join("installed.json"));
        let mut report = Report::default();
        compare_installed(&file, &mut report);
        let (cases, differences) = report.differences();
        let version = file.angular.as_deref().unwrap_or_default();
        println!("{version}: {} stages of {cases} differ", differences.len());
        let differences: String = differences.iter().map(String::as_str).collect();
        std::fs::write(directory.join("installed.diff"), differences).unwrap();
    }
}

/// Writes the differences to `ours.diff` in the directory of the recording.
fn compare(directory: &Path) {
    let file: File = golden::read(&directory.join("reports.json"));
    let version = file.angular.clone().expect("a recording of `reports`");
    let options =
        DriverOptions { angular_version: AngularVersion::parse(&version), ..cases::one_checker() };
    let typings = Box::leak(Box::new(cases::read_typings(&directory.join("typings.json"))));
    let mut programs = Programs::with(typings, options);
    let mut reports = [(); 4].map(|()| Report::default());
    let filter = std::env::var("ORACLE_CASE").ok();
    let mut diagnostics = 0;
    for case in &file.cases {
        if case.stages.is_null() || filter.as_ref().is_some_and(|it| !case.name.contains(it)) {
            continue;
        }
        let config = case.config(&file, &mut programs);
        if !config.errors.is_empty() {
            reports[0].compare_text(&case.name, "", &format!("{:?}\n", config.errors));
            continue;
        }
        let program = programs.compile(config);
        let names = ["options", "syntactic", "semantic", "angular"];
        for ((name, stage), report) in names.iter().zip(Stage::ALL).zip(&mut reports) {
            let expected = case.stages.get(name).cloned().unwrap_or_else(|| serde_json::json!([]));
            let expected: Vec<Expected> = serde_json::from_value(expected).unwrap();
            diagnostics += expected.len();
            let expected: String = expected.iter().map(Expected::lines).collect();
            let actual: String = program.stages().run(stage).iter().map(cases::lines).collect();
            report.compare_text(&format!("{} ({name})", case.name), &expected, &actual);
        }
    }
    let count: usize = reports.iter().map(|report| report.differences().1.len()).sum();
    let (cases, _) = reports[0].differences();
    println!("{version}: {count} stages differ in {cases} cases with {diagnostics} diagnostics");
    let differences: String =
        reports.iter().flat_map(|report| report.differences().1).map(String::as_str).collect();
    std::fs::write(directory.join("ours.diff"), differences).unwrap();
}
