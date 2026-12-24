//! Everything that a compilation reports, and how it is printed.

use std::sync::Arc;

use oxc_angular_typecheck::check_file::TemplateMapping;
use oxc_angular_typecheck::compile::{Compilation, Stages, gather_diagnostics};
use oxc_angular_typecheck::extended::ExtendedTemplateChecker;
use oxc_angular_typecheck::format::{
    FormatHost, exit_code, format_diagnostics_with_color_and_context,
};
use oxc_angular_typecheck::source_text::SourceText;
use rustc_hash::FxHashMap;

use crate::cases::{self, Case, Expected, File, Programs, Report};

/// The files that a diagnostic of the recording can point to.
fn texts(
    case: &Case,
    file: &File,
    compilation: &Compilation,
) -> FxHashMap<String, Arc<SourceText>> {
    let mut texts: FxHashMap<String, Arc<SourceText>> = case
        .files
        .iter()
        .map(|&(ref name, text)| {
            (name.clone(), Arc::new(SourceText::new(name.as_str(), file.texts[text].as_str())))
        })
        .collect();
    for class in compilation.check_files.iter().flat_map(|file| &file.classes) {
        if let Some(TemplateMapping::Indirect(template) | TemplateMapping::External(template)) =
            &class.template
        {
            texts.insert(template.text.name.clone(), Arc::clone(&template.text));
        }
    }
    texts
}

fn compare_compilations(name: &str) {
    let file = cases::read(&format!("{name}.json"));
    let mut report = Report::default();
    let mut programs = Programs::new();
    for case in file.cases.iter().filter(|case| case.exit_code.is_some()) {
        let config = case.config(&file, &mut programs);
        assert!(config.errors.is_empty(), "{}: {:?}", case.name, config.errors);

        let mut compilation = Compilation::new(&config);
        compilation.check_files = case.check_files(&file);
        let texts = texts(case, &file, &compilation);
        let diagnostics = |expected: &[Expected]| {
            expected.iter().map(|expected| expected.diagnostic(&texts)).collect::<Vec<_>>()
        };
        compilation.non_template_diagnostics = diagnostics(&case.structural);
        compilation.fatal_error = case.fatal.as_ref().map(|error| error.diagnostic(&texts));
        for diagnostic in diagnostics(&case.validation) {
            let file = diagnostic.location.as_ref().unwrap().file.name.clone();
            compilation.validation.entry(file).or_default().push(diagnostic);
        }
        let extended =
            ExtendedTemplateChecker::new(&config.angular, config.compiler_options().into());
        case.check_templates(&file, &mut compilation.check_files, &extended);

        let host = FormatHost::new(&config);
        let angular = config.angular.clone();
        let removed_options = config.removed_options.clone();
        let session = programs.open(config);
        let is_inline = |file: &cases::Source| file.has_inlines && !case.copies;
        let actual = if case.sources.iter().any(is_inline) {
            // ngtsc has another program for the sources with blocks in them.
            let stages = Stages::new(session, &angular, &removed_options, &compilation);
            let before = [stages.options(), stages.syntactic(), stages.semantic()];
            session.set_check_files(&compilation.check_files);
            let stages = Stages::new(session, &angular, &removed_options, &compilation);
            gather_diagnostics(before.into_iter().chain(std::iter::once_with(|| stages.angular())))
        } else {
            session.set_check_files(&compilation.check_files);
            Stages::new(session, &angular, &removed_options, &compilation).gather()
        };

        let output = cases::with_documentation(&case.output);
        let printed = format_diagnostics_with_color_and_context(&actual, &host);
        let same = report.compare_text(
            &format!("{} (exit code)", case.name),
            &case.exit_code.unwrap_or_default().to_string(),
            &exit_code(&actual).to_string(),
        );
        if report.compare(&case.name, &case.all, actual) && same {
            report.compare_text(&format!("{} (output)", case.name), &output, &printed);
        }
    }
    report.finish(name);
}

/// Everything is made from the files of the case, and nothing comes from the recording. The rules of
/// `ngtsc/validation` have to find the same. Of the rest, what is different is only printed:
/// `oxc_angular_project` and `oxc_angular_tcb` have tests of their own.
#[test]
#[expect(clippy::print_stdout, reason = "the differences are for who runs it")]
fn own_compilations() {
    let (mut same, mut different) = (0, 0);
    let mut rules = Report::default();
    for name in ["template_typecheck", "authoring"] {
        let file = cases::read(&format!("{name}.json"));
        let mut programs = Programs::new();
        for case in file.cases.iter().filter(|case| case.exit_code.is_some()) {
            let config = case.config(&file, &mut programs);
            let mut compilation = Compilation::new(&config);
            let extended =
                ExtendedTemplateChecker::new(&config.angular, config.compiler_options().into());
            let project = cases::ProjectConfig::new(&config);
            let angular = config.angular.clone();
            let removed_options = config.removed_options.clone();
            let session = programs.open(config);
            cases::make_check_files(session, session.host(), &project, &extended, &mut compilation);
            session.set_check_files(&compilation.check_files);
            let validation: Vec<_> = session
                .source_files()
                .filter_map(|file| compilation.validation.get(file))
                .flatten()
                .cloned()
                .collect();
            rules.compare(&case.name, &case.validation, validation);
            let actual = Stages::new(session, &angular, &removed_options, &compilation).gather();
            let mut report = Report::default();
            if report.compare(&case.name, &case.all, actual) {
                same += 1;
            } else {
                different += 1;
                println!("{}", report.differences());
            }
        }
    }
    println!("{same} compilations are the same, {different} are not");
    rules.finish("validation");
}

#[test]
fn compilations_with_templates() {
    compare_compilations("template_typecheck");
}

#[test]
fn compilations_with_authoring_functions() {
    compare_compilations("authoring");
}
