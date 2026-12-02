//! `@for` `let` parameters and `@if` `as` aliases are checked the way Angular checks
//! them. Every expected message, `line:column` and labelled text below is what
//! `parseTemplate` from `@angular/compiler` 22.3.0 gives for the same template (and,
//! for the inline-template case, what `ngc` reports for the component file).

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, compile_template_to_js, transform_angular_file};

const BAD_LET_NAME: &str = "\"let\" parameter must be a valid JavaScript identifier";
const BAD_LET_PATTERN: &str = "Invalid @for loop \"let\" parameter. Parameter should match the \
                               pattern \"<name> = <variable name>\"";
const BAD_AS_NAME: &str = "\"as\" expression must be a valid JavaScript identifier";

/// Each error `template` gives through `compile_template_to_js`, as
/// `(message, line:column, labelled text)`.
fn errors(template: &str) -> Vec<(String, String, String)> {
    let allocator = Allocator::default();
    let Err(diagnostics) = compile_template_to_js(&allocator, template, "Cut", "/x/cut.html")
    else {
        return Vec::new();
    };
    diagnostics
        .iter()
        .map(|d| {
            let [label] = d.labels.as_slice() else {
                panic!("expected one label: {d:?}");
            };
            let start = label.offset() as usize;
            let end = start + label.len() as usize;
            let at = d.help.as_deref().unwrap_or_default().trim_start_matches("/x/cut.html:");
            (d.message.to_string(), at.to_string(), template[start..end].to_string())
        })
        .collect()
}

fn expect(template: &str, expected: &[(&str, &str, &str)]) {
    let expected: Vec<(String, String, String)> = expected
        .iter()
        .map(|(m, at, text)| (m.to_string(), at.to_string(), text.to_string()))
        .collect();
    assert_eq!(errors(template), expected, "template: {template:?}");
}

#[test]
fn for_let_name_must_be_an_identifier() {
    expect(
        "<p>a</p>\n@for (item of items; track item; let 1a = $index) { x }",
        &[(BAD_LET_NAME, "2:34", "let 1a = $index")],
    );
    expect(
        "@for (item of items; track item; let a-b = $index) { x }",
        &[(BAD_LET_NAME, "1:34", "let a-b = $index")],
    );
    expect(
        "@for (item of items; track item; let a b = $index) { x }",
        &[(BAD_LET_NAME, "1:34", "let a b = $index")],
    );
    expect(
        "@for (item of items; track item; let ä = $index) { x }",
        &[(BAD_LET_NAME, "1:34", "let ä = $index")],
    );
}

/// Angular checks the name before the variable, and reports each bad name.
#[test]
fn for_let_name_is_checked_first_and_per_assignment() {
    expect(
        "@for (item of items; track item; let 1a = $foo) { x }",
        &[(BAD_LET_NAME, "1:34", "let 1a = $foo")],
    );
    expect(
        "@for (item of items; track item; let 1a = $index, 2b = $odd) { x }",
        &[
            (BAD_LET_NAME, "1:34", "let 1a = $index, 2b = $odd"),
            (BAD_LET_NAME, "1:34", "let 1a = $index, 2b = $odd"),
        ],
    );
}

/// An empty assignment between commas has no name, so it breaks the pattern.
#[test]
fn for_let_empty_assignment_is_an_error() {
    expect(
        "@for (item of items; track item; let i = $index,) { x }",
        &[(BAD_LET_PATTERN, "1:34", "let i = $index,")],
    );
    expect(
        "@for (item of items; track item; let , i = $index) { x }",
        &[(BAD_LET_PATTERN, "1:34", "let , i = $index")],
    );
    expect(
        "@for (item of items; track item; let i = $index,, j = $odd) { x }",
        &[(BAD_LET_PATTERN, "1:34", "let i = $index,, j = $odd")],
    );
}

/// A name whose variable is unknown is still declared, so reusing it is a duplicate.
#[test]
fn for_let_name_with_unknown_variable_still_counts_for_duplicates() {
    let text = "let a = $foo, a = $index";
    expect(
        "@for (item of items; track item; let a = $foo, a = $index) { x }",
        &[
            (
                "Unknown \"let\" parameter variable \"$foo\". The allowed variables are: \
                 $index, $first, $last, $even, $odd, $count",
                "1:34",
                text,
            ),
            ("Duplicate \"let\" parameter variable \"$index\"", "1:34", text),
        ],
    );
}

#[test]
fn for_let_name_error_in_an_inline_template() {
    let source = "import { Component } from '@angular/core';
@Component({ selector: 'x-cut', template: `<p>a</p>
@for (item of items; track item; let 1a = $index) { x }` })
export class Cut { items = [1]; }
";
    let allocator = Allocator::default();
    let options = TransformOptions::default();
    let diagnostics =
        transform_angular_file(&allocator, "/x/cut.ts", source, Some(&options), None).diagnostics;
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one diagnostic, got {diagnostics:?}");
    };
    assert_eq!(diagnostic.message, BAD_LET_NAME);
    assert_eq!(diagnostic.help.as_deref(), Some("/x/cut.ts:3:34"));
}

#[test]
fn if_alias_error_has_angular_message() {
    expect("@if (cond; as 1a) { x }", &[(BAD_AS_NAME, "1:12", "as 1a")]);
    expect("@if (cond; as a-b) { x }", &[(BAD_AS_NAME, "1:12", "as a-b")]);
    expect("@if (cond; as a b) { x }", &[(BAD_AS_NAME, "1:12", "as a b")]);
    expect("@if (a) { y } @else if (b; as 1c) { x }", &[(BAD_AS_NAME, "1:28", "as 1c")]);
}

#[test]
fn if_unrecognized_parameter_has_angular_message() {
    expect(
        "@if (cond; foo) { x }",
        &[("Unrecognized conditional parameter \"foo\"", "1:12", "foo")],
    );
}

/// Angular's alias pattern `/^(as\s+)(.*)/` stops at a line break, so the alias is
/// `a` and the rest of the parameter is ignored.
#[test]
fn if_alias_stops_at_a_line_break() {
    expect("@if (cond; as a\nb) { {{ a }} }", &[]);
}

#[test]
fn valid_let_and_alias_still_compile() {
    expect(
        "@for (item of items; track item; let i = $index, $odd_1 = $odd, _e = $even) { x }",
        &[],
    );
    expect("@if (cond; as $a_1) { {{ $a_1 }} }", &[]);
}
