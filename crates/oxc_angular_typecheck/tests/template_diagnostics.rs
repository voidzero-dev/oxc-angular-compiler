//! What the type checker and the checks of templates say about them.

use oxc_angular_binder::changes::Changes;
use oxc_angular_typecheck::checker::TemplateDiagnostics;
use oxc_angular_typecheck::config::{ExtendedDiagnosticsOptions, NgCompilerOptions};
use oxc_angular_typecheck::extended::{ExtendedTemplateChecker, TypeScriptOptions};
use serde_json::Value;

use crate::cases::{self, Programs, Report, Run};

/// The checks of a [`Run`].
fn checker_of(run: &Run) -> ExtendedTemplateChecker {
    let extended_diagnostics = run.options.get("extendedDiagnostics").map(|options| {
        let checks = options["checks"].as_object().into_iter().flatten();
        ExtendedDiagnosticsOptions {
            default_category: None,
            checks: checks
                .map(|(name, category)| (name.clone(), category.as_str().unwrap().to_string()))
                .collect(),
        }
    });
    let angular = NgCompilerOptions {
        version: cases::submodule_version(),
        changes: Changes::of(cases::submodule_version()),
        extended_diagnostics,
        ..NgCompilerOptions::default()
    };
    let typescript = TypeScriptOptions {
        strict_null_checks: run.options.get("strictNullChecks") == Some(&Value::Bool(true)),
        no_unchecked_indexed_access: false,
    };
    ExtendedTemplateChecker::with_checks(&angular, typescript, |name| {
        run.checks.iter().any(|check| check == name)
    })
}

fn compare_programs(name: &str) {
    let file = cases::read(&format!("{name}.json"));
    let mut report = Report::default();
    let mut programs = Programs::new();
    for case in &file.cases {
        let config = case.config(&file, &mut programs);
        let extended =
            ExtendedTemplateChecker::new(&config.angular, config.compiler_options().into());
        let mut check_files = case.check_files(&file);
        case.check_templates(&file, &mut check_files, &extended);
        let session = programs.open(config);
        session.set_check_files(&check_files);
        let mut all = TemplateDiagnostics::default();
        for TemplateDiagnostics { type_checks, semantics, extended } in
            session.template_diagnostics(&check_files)
        {
            all.type_checks.extend(type_checks);
            all.semantics.extend(semantics);
            all.extended.extend(extended);
        }
        report.compare(&case.name, &case.template, all.type_checks);
        report.compare(&format!("{} (semantics)", case.name), &case.semantics, all.semantics);
        report.compare(&format!("{} (extended)", case.name), &case.extended, all.extended);
        for run in &case.runs {
            case.check_templates(&file, &mut check_files, &checker_of(run));
            let actual = session.template_diagnostics(&check_files);
            report.compare(
                &format!("{} (extended: {})", case.name, run.checks.join(", ")),
                &run.diagnostics,
                actual.into_iter().flat_map(|diagnostics| diagnostics.extended),
            );
        }
    }
    report.finish(name);
}

#[test]
fn diagnostics_of_templates() {
    compare_programs("diagnostics");
}

#[test]
fn diagnostics_of_extended_checks() {
    compare_programs("extended");
}
