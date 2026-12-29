//! Parentheses and dots that `ts.factory` and the TypeScript printer add when ngtsc
//! prints its output. The emitter prints text directly, so it must add the same ones.
//!
//! Every expected output is what @angular/compiler-cli 22.3.0 prints.

// The expected output has object literals like `{k:ctx.a}`.
#![expect(clippy::literal_string_with_formatting_args)]

use oxc_allocator::Allocator;
use oxc_angular_compiler::{AngularVersion, TransformOptions, transform_angular_file};

/// The compiled component, without whitespace and without the parentheses that the
/// emitter always prints around a returned binary operator.
fn compile(template: &str) -> String {
    let allocator = Allocator::default();
    let source = format!(
        "import {{Component}} from '@angular/core';
@Component({{selector: 'app-x', template: {template:?}}})
export class X {{ [k: string]: any; }}
"
    );
    let options = TransformOptions {
        angular_version: AngularVersion::parse("22.3.0"),
        emit_class_metadata: false,
        ..Default::default()
    };
    let result = transform_angular_file(&allocator, "x.ts", &source, Some(&options), None);
    assert!(!result.has_errors(), "should not have errors, got: {:?}", result.diagnostics);
    result.code.chars().filter(|c| !c.is_whitespace()).collect()
}

#[track_caller]
fn check(template: &str, expected: &str) {
    let code = compile(template);
    assert!(code.contains(expected), "`{template}`: missing `{expected}` in:\n{code}");
}

#[test]
fn unary_like_receivers_keep_their_parentheses() {
    check("{{(typeof x)?.length}}", "textInterpolate((typeofctx.x)?.length)");
    check("{{(typeof x)[0]}}", "textInterpolate((typeofctx.x)[0])");
    check("{{(typeof x)()}}", "textInterpolate((typeofctx.x)())");
    check("{{(typeof x)`a`}}", "textInterpolate((typeofctx.x)`a`)");
    check("{{(void x)?.a}}", "textInterpolate((voidctx.x)?.a)");
    check("{{(!x).a}}", "textInterpolate((!ctx.x).a)");
    check("{{(!x)()}}", "textInterpolate((!ctx.x)())");
    check(r#"<b (click)="(!a).b()"></b>"#, "return(!ctx.a).b();");
    check("{{$any(typeof a).b}}", "textInterpolate((typeofctx.a).b)");
}

#[test]
fn an_integer_receiver_gets_a_second_dot() {
    check("{{(1).a}}", "textInterpolate(1..a)");
    check("{{$any(1).a}}", "textInterpolate(1..a)");
    check("{{1 .a}}", "textInterpolate(1..a)");
    check("{{(1e3).a}}", "textInterpolate(1000..a)");
    check(r#"<b [title]="1!.toFixed()"></b>"#, r#"domProperty("title",1..toFixed())"#);
    // No second dot when the number has one, or when no plain dot follows.
    check("{{(1.5).a}}", "textInterpolate(1.5.a)");
    check("{{1[0]}}", "textInterpolate(1[0])");
    check("{{1?.a}}", "textInterpolate(1?.a)");
}

#[test]
fn arrow_function_operands_are_parenthesized() {
    check(r#"<b (click)="((x) => x) || y"></b>"#, "return(((x)=>x)||ctx.y);");
    check(r#"<b (click)="a && (x => x)"></b>"#, "return(ctx.a&&((x)=>x));");
    check(r#"<b (click)="!((x) => x)"></b>"#, "return!((x)=>x);");
    check(r#"<b (click)="typeof ((x) => x)"></b>"#, "returntypeof((x)=>x);");
    // Not on the right of an assignment, nor in a ternary.
    check(r#"<b (click)="a = (x) => x"></b>"#, "return(ctx.a=(x)=>x);");
    check(r#"<b (click)="a ? (x) => x : b"></b>"#, "return(ctx.a?(x)=>x:ctx.b);");
    check(r#"<b (click)="((x) => x) ? a : b"></b>"#, "return((x)=>x?ctx.a:ctx.b);");
}

#[test]
fn arrow_function_receivers_are_parenthesized() {
    check(r#"<b (click)="((x) => x).a"></b>"#, "return((x)=>x).a;");
    check(r#"<b (click)="((x) => x)[0]"></b>"#, "return((x)=>x)[0];");
    check(r#"<b (click)="((x) => x)`a`"></b>"#, "return((x)=>x)`a`;");
    // The same text without parentheses is valid, but reads `.length` of the string.
    check("{{f((x) => ((p, q) => 's').length)}}", r#"(x)=>((p,q)=>"s").length"#);
}

#[test]
fn an_object_literal_does_not_start_a_statement() {
    check(r#"<b (click)="{k: a, s: b}; f(a)"></b>"#, "({k:ctx.a,s:ctx.b});returnctx.f(ctx.a);");
    check(r#"<b (click)="{k: a}.k; f(a)"></b>"#, "({k:ctx.a}.k);returnctx.f(ctx.a);");
}
