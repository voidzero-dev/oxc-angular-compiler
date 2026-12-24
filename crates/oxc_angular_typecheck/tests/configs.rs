//! What is reported for tsconfigs, and how it is printed.

use oxc_angular_typecheck::driver::NgProgram;
use oxc_angular_typecheck::format::{
    FormatHost, exit_code, format_diagnostics_with_color_and_context,
};
use oxc_angular_typecheck::{Config, Overlay};

use crate::cases::{self, Report};

#[test]
fn configs() {
    let file = cases::read("configs.json");
    let mut report = Report::default();
    let overlay = Overlay::in_memory();
    let mut program = None;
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
            let compiled = match program.take() {
                Some(program) => NgProgram::reconfigure(program, config),
                None => NgProgram::open(config, &overlay, cases::one_checker()),
            };
            (program.insert(compiled).stages().gather(), host)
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
