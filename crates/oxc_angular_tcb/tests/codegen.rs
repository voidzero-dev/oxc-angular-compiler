//! `ops/codegen.ts` has no spec upstream: these are its rules, and the texts are what Node prints.

use oxc_angular_binder::offsets::SourceRange;
use oxc_angular_tcb::comments::ExpressionIdentifier;
use oxc_angular_tcb::ops::codegen::{TcbExpr, declare_variable, push_statements_block};

const SPAN: SourceRange = SourceRange { start: 3, end: 7 };

#[test]
fn writes_the_comments_in_a_fixed_order() {
    let expression = TcbExpr::new("a")
        .add_parse_span_info(SPAN)
        .mark_ignore_diagnostics()
        .add_expression_identifier(ExpressionIdentifier::Directive, Some(2));
    assert_eq!(expression.source(), "a");
    assert_eq!(expression.print(), "a /*T:DIR:2*/ /*D:ignore*/ /*3,7*/");
    assert_eq!(expression.clone().into_string(), expression.print());

    let wrapped = expression.wrap_for_type_checker();
    assert_eq!(wrapped.print(), "(a /*T:DIR:2*/ /*D:ignore*/ /*3,7*/)");
    let again = wrapped.add_parse_span_info(SourceRange { start: 0, end: 9 });
    assert_eq!(again.print(), "(a /*T:DIR:2*/ /*D:ignore*/ /*3,7*/) /*0,9*/");
}

#[test]
fn quotes_like_json_stringify() {
    let quote = TcbExpr::quote_and_escape;
    assert_eq!(quote("it's \"é\" \\ 😀"), r#""it's \"é\" \\ 😀""#);
    assert_eq!(
        quote("\u{8}\u{c}\n\r\t\0\u{1f}\u{7f}\u{2028}"),
        "\"\\b\\f\\n\\r\\t\\u0000\\u001f\u{7f}\u{2028}\""
    );
    // `'\ud83d'` in the template literal, as `cook_literal` stores it.
    let (lone, _) = oxc_angular_compiler::component::cook_literal(r"\ud83d", 0, false).unwrap();
    assert_eq!(quote(&lone), r#""\ud83d""#);
}

#[test]
fn declares_variables_and_writes_blocks() {
    let variable =
        declare_variable(&TcbExpr::new("_t1").add_parse_span_info(SPAN), TcbExpr::new("i0.Dir"));
    assert_eq!(variable.print(), "var _t1 /*3,7*/ = null! as i0.Dir /*T:VAE*/");
    let statements = [variable, TcbExpr::new("_t1")];
    for (is_single_line, end) in [(false, "\n"), (true, " ")] {
        let mut out = String::new();
        push_statements_block(&mut out, &statements, is_single_line);
        assert_eq!(out, format!("var _t1 /*3,7*/ = null! as i0.Dir /*T:VAE*/;{end}_t1;{end}"));
    }
}
