//! Template pipeline output for each Angular version, compared with ngtsc.
//!
//! Every expected output is what `@angular/compiler-cli` of the named version prints for
//! the same source, without whitespace (and with the quotes of our printer).

// The expected output has object literals like `{k:ctx.a}`.
#![expect(clippy::literal_string_with_formatting_args)]

use oxc_allocator::Allocator;
use oxc_angular_compiler::{AngularVersion, TransformOptions, transform_angular_file};

/// The newest minor version the expected outputs were taken from.
const LATEST: &str = "22.3.0";

/// The output without whitespace, or the messages of the errors.
fn compile_source(version: &str, source: &str) -> Result<String, Vec<String>> {
    let allocator = Allocator::default();
    let options = TransformOptions {
        angular_version: AngularVersion::parse(version),
        emit_class_metadata: false,
        ..Default::default()
    };
    let result = transform_angular_file(&allocator, "x.ts", source, Some(&options), None);
    if result.has_errors() {
        return Err(result.diagnostics.iter().map(|d| d.message.to_string()).collect());
    }
    Ok(result.code.chars().filter(|c| !c.is_whitespace()).collect())
}

/// Compiles a component with the given template and further metadata.
fn compile(version: &str, template: &str, metadata: &str) -> Result<String, Vec<String>> {
    compile_source(
        version,
        &format!(
            "import {{Component, Directive, Pipe}} from '@angular/core';
@Directive({{selector: '[d]'}}) export class D {{}}
@Pipe({{name: 'p'}}) export class P {{ transform(x: any) {{ return x; }} }}
@Component({{selector: 'app-x', template: {template:?}, {metadata}}})
export class X {{ [k: string]: any; }}
"
        ),
    )
}

#[track_caller]
fn assert_contains(result: Result<String, Vec<String>>, input: &str, expected: &[&str]) {
    let code = result.unwrap_or_else(|errors| panic!("`{input}` has errors: {errors:?}"));
    for part in expected {
        assert!(code.contains(part), "`{input}`: missing `{part}` in:\n{code}");
    }
}

/// Checks a template of a component without dependencies.
#[track_caller]
fn check(version: &str, template: &str, expected: &[&str]) {
    assert_contains(compile(version, template, ""), template, expected);
}

/// Checks a template that uses the directive `[d]` or the pipe `p`.
#[track_caller]
fn check_with_deps(version: &str, template: &str, expected: &[&str]) {
    assert_contains(compile(version, template, "imports: [D, P]"), template, expected);
}

/// Checks the `host` metadata of a component.
#[track_caller]
fn check_host(version: &str, host: &str, expected: &[&str]) {
    assert_contains(compile(version, "x", &format!("host: {host}")), host, expected);
}

#[test]
fn event_is_a_component_property_outside_of_a_listener() {
    check(
        LATEST,
        r#"{{ $event }}@if (a) {<b [title]="$event.x" (click)="f($event)"></b>}"#,
        &[
            "ɵɵtextInterpolate(ctx.$event)",
            r#"ɵɵdomProperty("title",ctx_r1.$event.x)"#,
            r#"_listener($event){i0.ɵɵrestoreView(_r1);constctx_r1=i0.ɵɵnextContext();returni0.ɵɵresetView(ctx_r1.f($event));}"#,
        ],
    );
    check_host(
        LATEST,
        "{'[title]': '$event', '(click)': 'f($event)'}",
        &[
            r#"ɵɵdomProperty("title",ctx.$event)"#,
            "X_click_HostBindingHandler($event){returnctx.f($event);}",
        ],
    );
}

#[test]
fn event_in_an_arrow_function_of_a_listener_is_the_event() {
    check(
        LATEST,
        r#"<b (click)="a = $event; b = () => $event"></b>"#,
        &["_listener($event){(ctx.a=$event);return(ctx.b=()=>$event);}"],
    );
}
