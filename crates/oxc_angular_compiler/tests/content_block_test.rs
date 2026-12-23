//! `@content` blocks, which are only valid in foreign components, and `foreignImports`.
//!
//! Expected errors are ngtsc 22.3's.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    AngularVersion, CompilationMode, TransformOptions, transform_angular_file,
};

const MISPLACED: &str = "@content blocks are only valid as direct children of foreign components.";

/// The code and message of each error, with the source text at its label.
fn errors_of(source: &str, compilation_mode: CompilationMode) -> Vec<(String, String, String)> {
    let allocator = Allocator::default();
    let options = TransformOptions { compilation_mode, ..Default::default() };
    let result = transform_angular_file(&allocator, "app.ts", source, Some(&options), None);
    let label = |diagnostic: &oxc_diagnostics::OxcDiagnostic| {
        let label = diagnostic.labels.first().expect("a label");
        let start = label.offset() as usize;
        source[start..start + label.len() as usize].to_string()
    };
    result
        .diagnostics
        .iter()
        .map(|d| (d.code.to_string(), d.message.to_string(), label(d)))
        .collect()
}

fn component(template: &str) -> String {
    format!(
        "import {{ Component }} from '@angular/core';
@Component({{ selector: 'app', template: `{template}` }})
export class App {{}}"
    )
}

#[track_caller]
fn assert_errors(template: &str, code: &str, expected: &[(&str, &str)]) {
    for mode in [CompilationMode::Full, CompilationMode::Partial] {
        let errors = errors_of(&component(template), mode);
        let errors: Vec<_> =
            errors.iter().map(|(code, msg, text)| (&**code, &**msg, &**text)).collect();
        let expected: Vec<_> = expected.iter().map(|&(msg, text)| (code, msg, text)).collect();
        assert_eq!(errors, expected, "{template}");
    }
}

#[test]
fn reports_each_misplaced_content_block() {
    assert_errors(
        "<b>@content (a) {x @content (b; let c, d) {y}}</b>",
        "NG8026",
        &[
            (MISPLACED, "@content (a) {x @content (b; let c, d) {y}}"),
            (MISPLACED, "@content (b; let c, d) {y}"),
        ],
    );
    assert_errors(
        "@defer {@content (a) {x}} @placeholder {@content (b) {y}}",
        "NG8026",
        &[(MISPLACED, "@content (a) {x}"), (MISPLACED, "@content (b) {y}")],
    );
    // ngtsc does not type-check the component then, which would report the other errors.
    assert_errors("@content (a) {{{ a a }}}", "NG8026", &[(MISPLACED, "@content (a) {{{ a a }}}")]);
    assert_errors(
        "@content (a; let b = 1, , c-d, e, e) {x}",
        "NG8026",
        &[(MISPLACED, "@content (a; let b = 1, , c-d, e, e) {x}")],
    );
}

#[test]
fn reports_invalid_parameters_of_content_blocks() {
    let count = r#"@content block must have one or two parameters, e.g. "@content(header)" or "@content(items; let item, index)""#;
    assert_errors("@content {x}", "NG5002", &[(count, "@content {")]);
    assert_errors(
        "@content (a; let b; let c) {x}",
        "NG5002",
        &[(count, "@content (a; let b; let c) {")],
    );
    assert_errors(
        "@content (a, b) {x}",
        "NG5002",
        &[("@content block must have exactly one name parameter", "@content (a, b) {")],
    );
    assert_errors(
        "@content (a-b) {x}",
        "NG5002",
        &[("@content name must be a valid JavaScript identifier", "a-b")],
    );
    assert_errors(
        "@content (a; b) {x}",
        "NG5002",
        &[(r#"@content block variables must start with "let", e.g. "let item, index""#, "b")],
    );
}

/// `ngNonBindable` makes the block text.
#[test]
fn content_block_in_ng_non_bindable_is_text() {
    assert_errors("<b ngNonBindable>@content (a) {x}</b>", "", &[]);
}

/// Public types of `@angular/core` do not have `foreignImports`, so ngtsc reports TS2353.
/// Oxc does not check types: it would compile a foreign component to a plain element.
#[test]
fn foreign_imports_are_not_supported() {
    let source = |imports: &str| {
        format!(
            "import {{ Component }} from '@angular/core';
@Component({{ selector: 'app', template: `<b></b>@content (a) {{x}}`, foreignImports: {imports} }})
export class App {{}}"
        )
    };
    let errors = errors_of(&source("[f(X)]"), CompilationMode::Full);
    let error = ("'foreignImports' is not supported.", "foreignImports: [f(X)]");
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!((&*errors[0].1, &*errors[0].2), error);

    // Without foreign components, as without the property.
    let errors = errors_of(&source("[]"), CompilationMode::Full);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].0, "NG8026");
}

#[test]
fn foreign_imports_are_ignored_before_22_1() {
    let allocator = Allocator::default();
    let source = "import { Component } from '@angular/core';
@Component({ selector: 'app', template: `<b></b>`, foreignImports: [f(X)] })
export class App {}";
    let options = TransformOptions {
        angular_version: Some(AngularVersion::new(22, 0, 0)),
        ..Default::default()
    };
    let result = transform_angular_file(&allocator, "app.ts", source, Some(&options), None);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
}
