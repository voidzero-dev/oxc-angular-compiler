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

#[test]
fn a_regular_expression_is_shared_wherever_it_is_used() {
    check(
        LATEST,
        r#"{{ /a/i.test(x) }}@if (y) {<b [title]="/a/i.test(z) || /b/.test(z)"></b>}"#,
        &[
            "const_c0=/a/i;const_c1=/b/;function",
            "ɵɵtextInterpolate(_c0.test(ctx.x))",
            r#"ɵɵdomProperty("title",(_c0.test(ctx_r0.z)||_c1.test(ctx_r0.z)))"#,
        ],
    );
    check(
        LATEST,
        r#"<b (click)="f(/a/.test(x))"></b>"#,
        &["const_c0=/a/;", "returnctx.f(_c0.test(ctx.x));"],
    );
    check_host(LATEST, "{'[title]': '/a/.test(x)'}", &["const_c0=/a/;", "_c0.test(ctx.x)"]);
}

#[test]
fn a_regular_expression_with_state_is_not_shared() {
    check(
        LATEST,
        "{{ /a/g.test(x) }}{{ /a/y.test(x) }}",
        &[r#"ɵɵtextInterpolate2("",/a/g.test(ctx.x),"",/a/y.test(ctx.x))"#],
    );
    // Inside of a pure function it is a part of the body, and a shared one is a parameter.
    check(
        LATEST,
        r#"<b [title]="[/a/g, /a/]" [id]="{a: /a/g, b: x}"></b>"#,
        &[
            "const_c0=/a/;const_c1=(a0)=>[/a/g,a0];const_c2=(a0)=>({a:/a/g,b:a0});",
            r#"("title",i0.ɵɵpureFunction1(2,_c1,_c0))("id",i0.ɵɵpureFunction1(4,_c2,ctx.x))"#,
        ],
    );
}

#[test]
fn the_sticky_flag_was_shared_before_22_0_1() {
    let template = "{{ /a/y.test(x) }}{{ /a/g.test(x) }}";
    check(
        "21.2.0",
        template,
        &["const_c0=/a/y;", r#"ɵɵtextInterpolate2("",_c0.test(ctx.x),"",/a/g.test(ctx.x))"#],
    );
}
