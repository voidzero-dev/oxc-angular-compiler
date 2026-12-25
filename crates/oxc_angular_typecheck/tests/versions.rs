//! Reports what the installed version of Angular reports.

use oxc_angular_binder::changes::{Change, Changes};
use oxc_angular_compiler::AngularVersion;
use oxc_angular_typecheck::Overlay;
use oxc_angular_typecheck::driver::{Compiled, DriverOptions, NgProgram, read_configuration};
use oxc_angular_typecheck::format::{FormatHost, format_diagnostics_with_color_and_context};
use serde::Deserialize;

use crate::cases::{self, Expected, Report};
use crate::support::golden;

/// What `main.cjs versions` recorded.
#[derive(Deserialize)]
struct File {
    /// Those of Angular, each with that of its TypeScript.
    versions: Vec<(String, String)>,
    library: Vec<(String, String)>,
    cases: Vec<Case>,
}

/// A project that shows what has changed between the versions.
#[derive(Deserialize)]
struct Case {
    name: String,
    changes: Vec<String>,
    /// Where the tsconfig is.
    #[serde(default = "project")]
    project: String,
    /// Whether the TypeScript of the version is there. Its version is that of Angular otherwise.
    #[serde(default, rename = "hasTypeScript")]
    has_typescript: bool,
    /// Whether the last item of a report is what is printed.
    #[serde(default, rename = "isPrinted")]
    is_printed: bool,
    tsconfig: String,
    files: Vec<(String, String)>,
    reports: Vec<Reported>,
}

fn project() -> String {
    "tsconfig.json".to_string()
}

/// What the versions between two of them report.
#[derive(Deserialize)]
struct Reported {
    from: String,
    to: String,
    /// Nothing if they crash.
    diagnostics: Option<Vec<Item>>,
}

#[derive(Deserialize)]
#[serde(untagged)]
enum Item {
    Diagnostic(Expected),
    Printed(String),
}

impl Item {
    fn lines(&self) -> String {
        match self {
            Self::Diagnostic(diagnostic) => diagnostic.lines(),
            Self::Printed(text) => text.clone(),
        }
    }
}

impl File {
    /// What a version reports for a case, optionally with one change that it does not have, or
    /// without one that it has.
    fn report(&self, case: &Case, version: &str, toggled: Option<Change>) -> String {
        let overlay = Overlay::in_memory();
        let tsconfig = (case.project.clone(), case.tsconfig.clone());
        for (name, text) in self.library.iter().chain(&case.files).chain([&tsconfig]) {
            overlay.set(&format!("/{name}"), text.as_str());
        }
        if case.has_typescript {
            let known = self.versions.iter().find(|(angular, _)| angular == version);
            let manifest = format!(r#"{{ "version": "{}" }}"#, known.unwrap().1);
            overlay.set("/node_modules/typescript/package.json", manifest);
        }
        let mut config = read_configuration(&case.project, "/", &overlay);
        if let Some(change) = toggled {
            config.toggle_change(change);
        }
        let options = DriverOptions {
            angular_version: AngularVersion::parse(version),
            ..cases::one_checker()
        };
        let program = NgProgram::open(config, &overlay, options);
        let Compiled { diagnostics, format_host } = program.compile();
        let mut report: String = diagnostics.iter().map(cases::lines).collect();
        if case.is_printed {
            let host = FormatHost { new_line: "\n", ..format_host };
            report.push_str(&format_diagnostics_with_color_and_context(&diagnostics, &host));
        }
        report
    }
}

fn read() -> File {
    let path = golden::directory(env!("CARGO_MANIFEST_DIR"), "typecheck").join("versions.json");
    golden::read(&path)
}

#[test]
fn versions() {
    let file = read();
    let mut report = Report::default();
    for case in &file.cases {
        let mut reports = case.reports.iter();
        let mut reported = reports.next().unwrap();
        for (version, _) in &file.versions {
            if *version != reported.from
                && reports.as_slice().first().is_some_and(|it| it.from == *version)
            {
                reported = reports.next().unwrap();
            }
            let Some(diagnostics) = &reported.diagnostics else { continue };
            let expected: String = diagnostics.iter().map(Item::lines).collect();
            let actual = file.report(case, version, None);
            report.compare_text(&format!("{} ({version})", case.name), &expected, &actual);
        }
        assert_eq!(reported.to, file.versions.last().unwrap().0);
    }
    report.finish("versions");
}

/// A change that no case shows could be lost: neither what a version has nor what it does not have
/// yet may be the same with and without the change.
#[test]
fn cases_show_each_change() {
    let file = read();
    let mut shown: Vec<(Change, [bool; 2])> =
        Change::ALL.iter().map(|&change| (change, [false; 2])).collect();
    let mut unseen = Vec::new();
    for case in &file.cases {
        for name in &case.changes {
            let known = shown.iter_mut().find(|(change, _)| format!("{change:?}") == *name);
            let (change, all) = known.unwrap_or_else(|| panic!("no change is called {name}"));
            let mut shows = [false; 2];
            for (version, _) in &file.versions {
                let has_change = Changes::of(AngularVersion::parse(version)).has(*change);
                let shows = &mut shows[usize::from(has_change)];
                *shows = *shows
                    || file.report(case, version, None)
                        != file.report(case, version, Some(*change));
            }
            if shows == [false; 2] {
                unseen.push(format!("{}: {name}", case.name));
            }
            *all = [all[0] || shows[0], all[1] || shows[1]];
        }
    }
    assert!(unseen.is_empty(), "the cases do not depend on these changes: {unseen:#?}");
    shown.retain(|(_, shows)| *shows != [true; 2]);
    assert!(shown.is_empty(), "no case has these changes (before them, since them): {shown:#?}");
}
