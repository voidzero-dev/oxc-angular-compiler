//! Two parts:
//!
//! 1. i18n of repeated attributes. Angular's `I18nMetaVisitor` builds one
//!    message per attribute that has an `i18n-<name>` marker and a value
//!    (`<span i18n-title title="t" title="u">` has two messages); the last
//!    `i18n-<name>` gives the meaning. A bound property (`[title]`, `bind-title`,
//!    `title="{{x}}"`) reads the message of the last attribute whose raw name is
//!    the property name (`prepareAttributes` / `categorizePropertyAttributes`).
//!    Expected consts and messages are the output of `@angular/compiler` 22.3.0
//!    (JIT facade). 19.2.25, 20.0.0, 20.3.36, 21.0.0, 21.2.27, 22.0.0 and
//!    22.4.0-next.1 give the same output for the base cases.
//! 2. Template diagnostics share one source file: the errors of a template point
//!    at the same `Arc<ParseSourceFile>` instead of one copy of the template per
//!    error endpoint.

#[path = "utils/parser_error.rs"]
mod parser_error;

use std::sync::Arc;

use oxc_allocator::Allocator;
use oxc_angular_compiler::parser::html::HtmlParser;
use oxc_angular_compiler::transform::html_to_r3::{
    HtmlToR3Transform, TransformOptions as R3Options,
};
use oxc_angular_compiler::{TransformOptions, transform_angular_file};
use parser_error::without_parser_position;

fn compile(template: &str) -> String {
    let (diagnostics, code) = compile_with_errors(template);
    assert!(diagnostics.is_empty(), "{template}: {diagnostics:?}");
    code
}

fn compile_with_errors(template: &str) -> (Vec<String>, String) {
    let source = format!(
        "import {{ Component }} from '@angular/core';\n@Component({{ selector: 'c', template: {} }})\nexport class C {{ x = 1; y = 2; a = 3; c = true; }}\n",
        serde_json::to_string(template).unwrap()
    );
    let allocator = Allocator::default();
    let result = transform_angular_file(
        &allocator,
        "/x/c.ts",
        &source,
        Some(&TransformOptions::default()),
        None,
    );
    (result.diagnostics.iter().map(|d| d.message.to_string()).collect(), result.code)
}

/// The `return [...]` of the consts function, without spaces and with `"` quotes.
fn consts(code: &str) -> String {
    let start = code.find("consts:").expect("consts");
    let ret = code[start..].find("return ").expect("return") + start + "return ".len();
    let end = code[ret..].find(";\n").unwrap() + ret;
    code[ret..end].replace(['\n', ' '], "")
}

/// The first argument of every `goog.getMsg`, in order.
fn messages(code: &str) -> Vec<String> {
    code.match_indices("goog.getMsg(\"")
        .map(|(i, m)| {
            let rest = &code[i + m.len()..];
            rest[..rest.find('"').unwrap()].to_string()
        })
        .collect()
}

fn check(template: &str, expected_consts: &str, expected_messages: &[&str]) -> String {
    let code = compile(template);
    assert_eq!(consts(&code), expected_consts, "consts of {template}\n{code}");
    assert_eq!(messages(&code), expected_messages, "messages of {template}\n{code}");
    code
}

#[test]
fn each_repeated_attribute_has_its_own_message() {
    let code = check(
        r#"<span i18n-title="m|d" title="t" title="u"></span>"#,
        r#"[["title",i18n_0,"title",i18n_1]]"#,
        &["t", "u"],
    );
    assert!(code.contains("$localize `:m|d:t`"), "{code}");
    assert!(code.contains("$localize `:m|d:u`"), "{code}");
}

#[test]
fn repeated_attribute_inside_ng_non_bindable() {
    check(
        r#"<div ngNonBindable><span i18n-title="m|d" title="t" title="u"></span></div>"#,
        r#"[["title",i18n_0,"title",i18n_1]]"#,
        &["t", "u"],
    );
}

#[test]
fn repeated_attribute_on_ng_template() {
    check(
        r#"<ng-template i18n-title title="t" title="u"></ng-template>"#,
        r#"[["title",i18n_0,"title",i18n_1]]"#,
        &["t", "u"],
    );
}

#[test]
fn repeated_attribute_with_icu_text() {
    check(
        r#"<span i18n-title title="{count, plural, =0 {none} other {many}}" title="{n, select, a {A} other {B}}"></span>"#,
        r#"[["title",i18n_0,"title",i18n_1]]"#,
        &["{count, plural, =0 {none} other {many}}", "{n, select, a {A} other {B}}"],
    );
}

#[test]
fn last_marker_gives_the_meaning() {
    let code = check(
        r#"<span i18n-title="a" i18n-title="b" title="t" title="u"></span>"#,
        r#"[["title",i18n_0,"title",i18n_1]]"#,
        &["t", "u"],
    );
    assert!(code.contains("$localize `:b:t`"), "{code}");
    assert!(code.contains("$localize `:b:u`"), "{code}");
}

#[test]
fn empty_repeated_attribute_has_no_message() {
    check(
        r#"<span i18n-title title="" title="u"></span>"#,
        r#"[["title","","title",i18n_0]]"#,
        &["u"],
    );
}

#[test]
fn repeated_attribute_inside_i18n_block() {
    check(
        r#"<div i18n><span i18n-title title="t" title="u"></span></div>"#,
        r#"[i18n_2,["title",i18n_0,"title",i18n_1]]"#,
        &["t", "u", "{$startTagSpan}{$closeTagSpan}"],
    );
}

#[test]
fn repeated_attribute_before_and_after_the_marker() {
    check(
        r#"<span title="t" i18n-title title="u"></span>"#,
        r#"[["title",i18n_0,"title",i18n_1]]"#,
        &["t", "u"],
    );
}

#[test]
fn repeated_attribute_with_structural_directive() {
    check(
        r#"<span *ngIf="c" i18n-title title="t" title="u"></span>"#,
        r#"[["title",i18n_0,"title",i18n_1,4,"ngIf"],["title",i18n_0,"title",i18n_1]]"#,
        &["t", "u"],
    );
}

#[test]
fn repeated_attribute_between_other_translated_attributes() {
    check(
        r#"<span i18n-title i18n-alt title="t" alt="a" title="u"></span>"#,
        r#"[["title",i18n_0,"alt",i18n_1,"title",i18n_2]]"#,
        &["t", "a", "u"],
    );
}

/// `[title]` and `bind-title` read the message of the plain `title`. The binding
/// stays a property binding (`ɵɵdomProperty` here: the component has no
/// dependencies).
#[test]
fn property_binding_reads_the_attribute_message() {
    for template in [
        r#"<span i18n-title title="t" [title]="x"></span>"#,
        r#"<span i18n-title [title]="x" title="t"></span>"#,
        r#"<span i18n-title title="t" bind-title="x"></span>"#,
    ] {
        let code = check(template, r#"[["title",i18n_0,6,"title"]]"#, &["t"]);
        assert!(code.contains(r#"ɵɵdomProperty("title",ctx.x)"#), "{code}");
    }
}

/// `[attr.title]` looks up `attr.title`, which no attribute has.
#[test]
fn attr_binding_does_not_take_the_attribute_message() {
    let code = check(
        r#"<span i18n-title [attr.title]="x" title="t"></span>"#,
        r#"[["title",i18n_0]]"#,
        &["t"],
    );
    assert!(code.contains(r#"ɵɵattribute("title",ctx.x)"#), "{code}");
}

#[test]
fn interpolated_attribute_and_property_binding() {
    let code = check(
        r#"<span i18n-title title="{{a}}" [title]="x"></span>"#,
        r#"[["title",i18n_0],[6,"title"]]"#,
        &["{$interpolation}"],
    );
    assert!(code.contains(r#"ɵɵdomProperty("title",ctx.x)"#), "{code}");
}

/// Both interpolations read the last message: one i18n attribute with two values.
#[test]
fn repeated_interpolated_attribute_shares_the_last_message() {
    let code = check(
        r#"<span i18n-title title="a {{x}}" title="b {{y}}"></span>"#,
        r#"[["title",i18n_0],[6,"title"]]"#,
        &["b {$interpolation}"],
    );
    assert!(code.contains("ɵɵi18nExp(ctx.x)(ctx.y)"), "{code}");
    assert!(code.contains("ɵɵi18nPostprocess(i18n_0)"), "{code}");
}

#[test]
fn static_then_interpolated_repeated_attribute() {
    let code = check(
        r#"<span i18n-title title="t" title="b {{y}}"></span>"#,
        r#"[["title",i18n_1],["title",i18n_0,6,"title"]]"#,
        &["t", "b {$interpolation}"],
    );
    assert!(code.contains("ɵɵi18nExp(ctx.y)"), "{code}");
}

#[test]
fn repeated_interpolated_attribute_on_ng_template() {
    check(
        r#"<ng-template i18n-title title="a {{x}}" title="b {{y}}"></ng-template>"#,
        r#"[["title",i18n_0],[3,"title"]]"#,
        &["b {$interpolation}"],
    );
}

#[test]
fn repeated_interpolated_attribute_with_structural_directive() {
    check(
        r#"<span *ngIf="c" i18n-title title="a {{x}}" title="b {{y}}"></span>"#,
        r#"[["title",i18n_0],[3,"title",4,"ngIf"],[6,"title"]]"#,
        &["b {$interpolation}"],
    );
}

/// The interpolation reads the last `title` message, `u`, which has no
/// placeholder: ngtsc 22.3.0 throws in `convertI18nBindings`.
#[test]
fn interpolation_reading_a_message_without_placeholders_is_an_error() {
    let (errors, _) = compile_with_errors(r#"<span i18n-title title="a {{x}}" title="u"></span>"#);
    assert_eq!(
        errors,
        [
            "AssertionError: An i18n attribute binding instruction requires the same number of expressions and placeholders, but found 0 placeholders and 1 expressions"
        ]
    );
}

/// When the message has placeholders but not one per expression, Angular's
/// `ir.Interpolation` constructor throws at ingest, before `convertI18nBindings`,
/// and only once. Errors from `@angular/compiler` 22.3.0 (JIT facade); 19.2.25,
/// 20.0.0, 21.0.0, 22.0.0 and 22.4.0-next.1 give the same.
#[test]
fn interpolation_with_other_placeholder_count_is_an_ingest_error() {
    let expected_2_got_1 =
        "Expected 2 placeholders to match interpolation expression count, but got 1";
    for (template, expected) in [
        (r#"<span i18n-title title="{{x}} {{x}}"></span>"#, expected_2_got_1),
        (r#"<ng-template i18n-title title="{{x}} {{x}}"></ng-template>"#, expected_2_got_1),
        (r#"<div i18n-title title="{{x}} {{x}}" ngNonBindable></div>"#, expected_2_got_1),
        (
            r#"<span i18n-title title="{{x}}" title="{{x}} {{y}}"></span>"#,
            "Expected 1 placeholders to match interpolation expression count, but got 2",
        ),
        // Both bindings fail; Angular reports the first.
        (r#"<span i18n-title title="{{x}} {{y}}" title="{{x}} {{x}}"></span>"#, expected_2_got_1),
        (
            r#"<span i18n-title title="{{x}} {{x}}"></span><b i18n-title title="{{y}} {{y}} {{y}}"></b>"#,
            expected_2_got_1,
        ),
        // The ingest error wins over a 0-placeholder binding that comes first.
        (
            r#"<span i18n-title title="a {{y}}" title="b" i18n-alt alt="{{x}} {{x}}"></span>"#,
            expected_2_got_1,
        ),
    ] {
        let (errors, _) = compile_with_errors(template);
        assert_eq!(errors, [expected], "{template}");
    }
}

/// The 0-placeholder check fires once even when several bindings fail it.
#[test]
fn zero_placeholder_error_is_reported_once() {
    let (errors, _) = compile_with_errors(
        r#"<span i18n-title title="a {{x}}" title="u" i18n-alt alt="b {{y}}" alt="v"></span>"#,
    );
    assert_eq!(
        errors,
        [
            "AssertionError: An i18n attribute binding instruction requires the same number of expressions and placeholders, but found 0 placeholders and 1 expressions"
        ]
    );
}

// ---------------------------------------------------------------------------
// Diagnostics share one source file
// ---------------------------------------------------------------------------

/// Template errors from the R3 transform (expression errors, template binding
/// errors and warnings) all point at one shared source file, and their messages
/// and offsets do not change.
const UNIT: &str = r##"<div [a]="x)" *ngIf="let" (b)="#"></div>"##;

#[test]
fn template_errors_share_one_source_file() {
    let count = 2000;
    let mut template = String::new();
    for _ in 0..count {
        template.push_str(UNIT);
    }
    let allocator = Allocator::default();
    let parsed = HtmlParser::new(&allocator, &template, "test.html").parse();
    let transformer = HtmlToR3Transform::new(&allocator, &template, R3Options::default());
    let result = transformer.transform(&parsed.nodes);

    assert!(result.errors.len() >= count * 3, "{}", result.errors.len());
    let first = &result.errors[0].span.start.file;
    for error in &result.errors {
        assert!(Arc::ptr_eq(&error.span.start.file, first), "{}", error.msg);
        assert!(Arc::ptr_eq(&error.span.end.file, first), "{}", error.msg);
        assert!(Arc::ptr_eq(&error.span.full_start.file, first), "{}", error.msg);
    }
    assert_eq!(&*first.content, template.as_str());
    assert_eq!(&*first.url, "template");

    // Messages, offsets and order as ngtsc's (the errors of the first two elements).
    let unit = u32::try_from(UNIT.len()).unwrap();
    let first_errors: Vec<(String, u32, u32)> = result
        .errors
        .iter()
        .filter(|e| e.span.start.offset < unit)
        .map(|e| (without_parser_position(&e.msg), e.span.start.offset, e.span.end.offset))
        .collect();
    let second_errors: Vec<(String, u32, u32)> = result
        .errors
        .iter()
        .filter(|e| (unit..2 * unit).contains(&e.span.start.offset))
        .map(|e| {
            (without_parser_position(&e.msg), e.span.start.offset - unit, e.span.end.offset - unit)
        })
        .collect();
    let lexer =
        "Lexer Error: Invalid character [#] at column 0 in expression [#] at column 1 in [#]";
    let expected = vec![
        ("Unexpected token ')' at column 2 in [x)]".to_string(), 10, 12),
        (
            "Unexpected end of input, expected identifier, keyword, or string at the end of the expression [let]"
                .to_string(),
            14,
            25,
        ),
        (format!("Unexpected token {lexer}"), 31, 32),
        (lexer.to_string(), 31, 32),
        ("Empty expressions are not allowed".to_string(), 31, 32),
    ];
    assert_eq!(first_errors, expected);
    assert_eq!(second_errors, expected);
}
