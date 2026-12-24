//! What is reported for tsconfigs, and how it is printed.

use std::sync::Arc;

use oxc_angular_typecheck::compile::{Compilation, Stages};
use oxc_angular_typecheck::extended::ExtendedTemplateChecker;
use oxc_angular_typecheck::format::{
    FormatHost, exit_code, format_diagnostics_with_color_and_context,
};
use oxc_angular_typecheck::{Config, Overlay, Session};

use crate::cases::{self, Report};

#[test]
fn configs() {
    let file = cases::read("configs.json");
    let mut report = Report::default();
    let overlay = Overlay::in_memory();
    let mut session: Option<Session> = None;
    let mut old: &[(String, usize)] = &[];
    for case in &file.cases {
        for (name, _) in old {
            overlay.remove(name);
        }
        for &(ref name, text) in &case.files {
            overlay.set(name, file.texts[text].as_str());
        }
        old = &case.files;

        // `ngc -p tsconfig.json` in the directory of the project.
        let config = Config::read("tsconfig.json", &case.directory, None, &overlay);
        let (actual, host) = if config.errors.is_empty() {
            report.compare_text(
                &format!("{} (files)", case.name),
                &case.roots.join("\n"),
                &config.file_names().join("\n"),
            );
            let host = FormatHost::new(&config);
            let mut compilation = Compilation::new(&config);
            let extended =
                ExtendedTemplateChecker::new(&config.angular, config.compiler_options().into());
            let project = cases::ProjectConfig::new(&config);
            let angular = config.angular.clone();
            let removed_options = config.removed_options.clone();
            let session = match &mut session {
                Some(session) => {
                    session.reconfigure(config);
                    session
                }
                session => session.insert(Session::open(config, Arc::clone(&overlay), Some(1))),
            };
            cases::make_check_files(session, session.host(), &project, &extended, &mut compilation);
            session.set_check_files(&compilation.check_files);
            let stages = Stages::new(session, &angular, &removed_options, &compilation);
            (stages.gather(), host)
        } else {
            (config.errors, FormatHost::without_options(&case.directory))
        };
        let printed = format_diagnostics_with_color_and_context(&actual, &host);
        let same = report.compare_text(
            &format!("{} (exit code)", case.name),
            &case.exit_code.unwrap_or_default().to_string(),
            &exit_code(&actual).to_string(),
        );
        if report.compare(&case.name, &case.all, actual) && same {
            let output = cases::with_documentation(&case.output);
            report.compare_text(&format!("{} (output)", case.name), &output, &printed);
        }
    }
    report.finish("configs");
}
