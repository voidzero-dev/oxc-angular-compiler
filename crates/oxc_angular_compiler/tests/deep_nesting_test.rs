//! Deeply nested templates and expressions.
//!
//! The compiler recurses over templates and expressions, so a deep enough one used
//! to overflow the stack and abort the process. Now a template or expression nested
//! deeper than `MAX_TEMPLATE_DEPTH` / `MAX_EXPRESSION_DEPTH` is reported with the
//! error ngc reports when its own stack overflows (`RangeError: Maximum call stack
//! size exceeded`), and everything below the limits compiles, which covers all that
//! ngc compiles (ngc overflows below 1000 levels).
//!
//! The TypeScript source itself is limited too (`MAX_SOURCE_DEPTH`): `oxc_parser` recurses
//! without a limit.
//!
//! Compiling near the limits needs a large stack (unoptimized test builds use very
//! large frames), so those tests run on a thread with one, as the NAPI binding does.

#[path = "utils/parser_error.rs"]
mod parser_error;

use std::collections::HashMap;
use std::fmt::Write;

use oxc_allocator::Allocator;
use oxc_angular_compiler::parser::expression::{BindingParser, Lexer};
use oxc_angular_compiler::parser::html::HtmlParser;
use oxc_angular_compiler::parser::{
    DepthLimits, MAX_CALL_STACK_ERROR, MAX_EXPRESSION_DEPTH, MAX_SOURCE_DEPTH, MAX_TEMPLATE_DEPTH,
    with_depth_limits,
};
use oxc_angular_compiler::{
    AngularExpression, DtsInjectDeclaration, OptimizeOptions, ResolvedResources, TransformOptions,
    component_hmr_fingerprint, extract_component_resource_urls, inject_dts_declarations, link,
    optimize, transform_angular_file,
};
use oxc_span::Span;
use parser_error::without_parser_position;

/// Runs `f` on a thread with a stack of `size` bytes.
fn on_stack<T: Send>(size: usize, f: impl FnOnce() -> T + Send) -> T {
    std::thread::scope(|scope| {
        std::thread::Builder::new()
            .stack_size(size)
            .spawn_scoped(scope, f)
            .expect("thread starts")
            .join()
            .unwrap_or_else(|panic| std::panic::resume_unwind(panic))
    })
}

/// The NAPI binding's stack size for unoptimized builds.
const LARGE_STACK: usize = 1 << 30;

/// A Rust thread's default stack size.
const DEFAULT_STACK: usize = 2 << 20;

/// `(message, labelled text)` of each diagnostic of a component with `template`
/// inline, and the output code.
fn compile_inline(template: &str) -> (Vec<(String, Vec<String>)>, String) {
    let source = format!(
        "import {{ Component }} from '@angular/core';\n\
         @Component({{ selector: 'x-cut', template: `{template}` }})\n\
         export class Cut {{ a: any; b: any; f(x: any) {{ return x; }} }}\n"
    );
    let allocator = Allocator::default();
    let options = TransformOptions::default();
    let result = transform_angular_file(&allocator, "/x/cut.ts", &source, Some(&options), None);
    let diagnostics = result
        .diagnostics
        .iter()
        .map(|d| {
            let labels = d
                .labels
                .iter()
                .map(|label| {
                    let start = label.offset() as usize;
                    source[start..start + label.len() as usize].to_string()
                })
                .collect();
            (without_parser_position(&d.message), labels)
        })
        .collect();
    (diagnostics, result.code)
}

/// The messages of the diagnostics of a component with `template` in a
/// `templateUrl` file.
fn compile_url(template: &str) -> Vec<String> {
    let source = "import { Component } from '@angular/core';\n\
                  @Component({ selector: 'x-cut', templateUrl: './cut.html' })\n\
                  export class Cut { a: any; b: any; f(x: any) { return x; } }\n";
    let resources = ResolvedResources {
        templates: HashMap::from([("./cut.html".to_string(), template.to_string())]),
        styles: HashMap::new(),
    };
    let allocator = Allocator::default();
    let options = TransformOptions::default();
    transform_angular_file(&allocator, "/x/cut.ts", source, Some(&options), Some(&resources))
        .diagnostics
        .iter()
        .map(|d| without_parser_position(&d.message))
        .collect()
}

/// `@switch (a) { @case (0) {x} … }` with `n` cases.
fn switch(n: usize) -> String {
    let mut template = "@switch (a) {".to_string();
    for i in 0..n {
        write!(template, "@case ({i}) {{x}}").expect("writes to a string");
    }
    template + "}"
}

fn len(s: &str) -> u32 {
    u32::try_from(s.len()).expect("a short text")
}

fn parens(n: usize) -> String {
    format!("{}a{}", "(".repeat(n), ")".repeat(n))
}

fn chain(n: usize, term: &str, op: &str) -> String {
    vec![term; n].join(op)
}

fn nested(n: usize, open: &str, inner: &str, close: &str) -> String {
    format!("{}{inner}{}", open.repeat(n), close.repeat(n))
}

/// The binding that used to abort the process (500 terms), and nested templates and
/// expressions as deep as ngc compiles (each a little deeper than ngc's limit on
/// Node's default stack).
#[test]
fn templates_ngc_compiles_compile() {
    let templates = [
        format!(r#"<p [title]="{}"></p>"#, chain(500, "a.b", " + ")),
        format!(r#"<p [title]="{}"></p>"#, chain(1000, "a", " || ")),
        format!("<p>{{{{ {} }}}}</p>", chain(700, "a", " ?? ")),
        format!(r#"<p [title]="{}c"></p>"#, "a ? b : ".repeat(500)),
        format!(r#"<p [title]="{}"></p>"#, parens(450)),
        format!(r#"<p [title]="a{}"></p>"#, ".b".repeat(1000)),
        format!(r#"<p [title]="a{}"></p>"#, "?.b".repeat(400)),
        format!(r#"<p [title]="a{}"></p>"#, "[0]".repeat(1000)),
        format!(r#"<p [title]="{}"></p>"#, nested(400, "[", "a", "]")),
        format!(r#"<p [title]="{}"></p>"#, nested(400, "{k: ", "a", "}")),
        format!(r#"<p [title]="{}"></p>"#, nested(400, "f(", "a", ")")),
        format!(r#"<p [title]="{}a"></p>"#, "!".repeat(700)),
        format!(r#"<p (click)="x = {}"></p>"#, chain(700, "a", " + ")),
        nested(950, "<div>", "x", "</div>"),
        nested(800, "@if (a) {", "x", "}"),
        nested(800, r#"<div *ngIf="a">"#, "x", "</div>"),
        nested(700, "{a, select, x {", "y", "}}"),
        format!("@if (a) {{x}}{}", " @else if (b) {x}".repeat(1500)),
        switch(1500),
    ];
    on_stack(LARGE_STACK, || {
        for template in &templates {
            let errors = compile_url(template);
            assert!(errors.is_empty(), "{}...: {errors:?}", &template[..40]);
        }
    });
}

/// At the limits, a template or expression compiles; one level deeper, it is
/// reported.
#[test]
fn limits_are_exact() {
    // `(…(a)…)`: the parentheses, the read of `a` and its implicit receiver.
    let expression = |depth: usize| format!(r#"<p [title]="{}"></p>"#, parens(depth - 2));
    let elements = |depth: usize| nested(depth, "<div>", "", "</div>");
    on_stack(LARGE_STACK, || {
        assert_eq!(compile_url(&expression(MAX_EXPRESSION_DEPTH)), Vec::<String>::new());
        assert_eq!(compile_url(&expression(MAX_EXPRESSION_DEPTH + 1)), [MAX_CALL_STACK_ERROR]);
        assert_eq!(compile_url(&elements(MAX_TEMPLATE_DEPTH)), Vec::<String>::new());
        assert_eq!(compile_url(&elements(MAX_TEMPLATE_DEPTH + 1)), [MAX_CALL_STACK_ERROR]);
        let branches = |n: usize| format!("@if (a) {{x}}{}", " @else if (b) {x}".repeat(n - 1));
        assert_eq!(compile_url(&branches(MAX_TEMPLATE_DEPTH)), Vec::<String>::new());
        assert_eq!(compile_url(&branches(MAX_TEMPLATE_DEPTH + 1)), [MAX_CALL_STACK_ERROR]);
        assert_eq!(compile_url(&switch(MAX_TEMPLATE_DEPTH)), Vec::<String>::new());
        assert_eq!(compile_url(&switch(MAX_TEMPLATE_DEPTH + 1)), [MAX_CALL_STACK_ERROR]);
    });
}

/// Too deep an expression is reported as ngc's binding parser reports a parse that
/// overflows its stack: only `RangeError: …` (no error of the parse itself), where
/// that binding's parse errors go. Other bindings keep their errors. ngc 22.3.0
/// reports the same for these templates.
#[test]
fn too_deep_expressions_are_reported_at_their_binding() {
    let deep = parens(3000);
    on_stack(LARGE_STACK, || {
        // ngc: `cut.html` 12 (length 6001), the value.
        let (errors, code) = compile_inline(&format!(r#"<p [title]="{deep}"></p>"#));
        assert_eq!(errors, [(MAX_CALL_STACK_ERROR.to_string(), vec![deep.clone()])]);
        assert!(!code.contains("ɵɵdefineComponent"), "not compiled");
        // ngc: 14 (6001), past the leading spaces.
        let (errors, _) = compile_inline(&format!(r#"<p [title]="  {deep}"></p>"#));
        assert_eq!(errors, [(MAX_CALL_STACK_ERROR.to_string(), vec![deep.clone()])]);
        // ngc: 12 (6001).
        let (errors, _) = compile_inline(&format!(r#"<p (click)="{deep}"></p>"#));
        assert_eq!(errors, [(MAX_CALL_STACK_ERROR.to_string(), vec![deep.clone()])]);
        // ngc: 3 (6009), the attribute.
        let (errors, _) = compile_inline(&format!(r#"<p *ngIf="{deep}"></p>"#));
        assert_eq!(
            errors,
            [(MAX_CALL_STACK_ERROR.to_string(), vec![format!(r#"*ngIf="{deep}""#)])]
        );
        // ngc: 14 (6001), twice: the property and the event.
        let (errors, _) = compile_inline(&format!(r#"<p [(title)]="{deep}"></p>"#));
        let error = (MAX_CALL_STACK_ERROR.to_string(), vec![deep.clone()]);
        assert_eq!(errors, [error.clone(), error.clone()]);
        // ngc: 12 (6001), then the other binding's error.
        let (errors, _) = compile_inline(&format!(r#"<p [title]="{deep}" [id]="a b"></p>"#));
        assert_eq!(
            errors,
            [error, ("Unexpected token 'b' at column 3 in [a b]".to_string(), vec!["a b".into()])]
        );
    });
}

/// A long chain is parsed by a loop, but nests as deep: `a + a + a` is
/// `(a + a) + a`. Too long a chain is reported without walking the deep tree it
/// parses to, so it is reported even on a default stack.
#[test]
fn too_long_chains_are_reported_on_a_default_stack() {
    let templates = [
        format!(r#"<p [title]="{}"></p>"#, chain(50_000, "a.b", " + ")),
        format!("<p>{{{{ {} }}}}</p>", chain(50_000, "a", " || ")),
        format!(r#"<p [title]="a{}"></p>"#, ".b".repeat(50_000)),
        format!(r#"<p [title]="a{}"></p>"#, " | json".repeat(50_000)),
    ];
    on_stack(DEFAULT_STACK, || {
        for template in &templates {
            assert_eq!(compile_url(template), [MAX_CALL_STACK_ERROR], "{}...", &template[..40]);
        }
    });
}

/// The template parser keeps its open elements and blocks in a list, not on the
/// call stack, so too deep a template is reported even on a default stack, at the
/// first node too deep (ngc throws, with no position). (ICUs are parsed
/// recursively: see `icu_cases_count_as_levels`.)
#[test]
fn too_deep_templates_are_reported_on_a_default_stack() {
    on_stack(DEFAULT_STACK, || {
        let allocator = Allocator::default();
        let template = nested(100_000, "<div>", "x", "</div>");
        let result = HtmlParser::new(&allocator, &template, "cut.html").parse();
        let messages: Vec<_> = result.errors.iter().map(|e| e.msg.as_str()).collect();
        assert_eq!(messages, [MAX_CALL_STACK_ERROR]);
        assert_eq!(
            result.errors[0].span.start.offset,
            5 * u32::try_from(MAX_TEMPLATE_DEPTH).unwrap()
        );

        for template in [
            nested(50_000, "<div>", "x", "</div>"),
            nested(50_000, "@if (a) {", "x", "}"),
            nested(50_000, "<ng-template>", "x", "</ng-template>"),
            format!("<div i18n>{}</div>", nested(50_000, "<b>", "y", "</b>")),
            format!("@if (a) {{x}}{}", " @else if (b) {x}".repeat(50_000)),
            switch(50_000),
        ] {
            assert_eq!(compile_url(&template), [MAX_CALL_STACK_ERROR], "{}...", &template[..40]);
        }
    });
}

/// The template's other errors are reported instead (ngc 22.3.0 reports the same):
/// ngc parses the whole template (its tree builder keeps the open elements in a list
/// too) and stops at its errors, before the step that overflows on a deep template.
#[test]
fn errors_of_deep_templates_are_reported() {
    // `Unexpected closing tag "{tag}". It may happen when the tag has already been
    // closed by another tag. …`, and nothing else.
    let assert_unexpected = |template: &str, tag: &str| {
        let errors = compile_url(template);
        let start = format!("Unexpected closing tag \"{tag}\". It may happen when the tag");
        assert!(
            errors.len() == 1 && errors[0].starts_with(&start),
            "{}...: {errors:?}",
            &template[..40]
        );
    };
    on_stack(DEFAULT_STACK, || {
        for n in [2_100, 50_000] {
            // Before, inside and after the deep part.
            for template in [
                format!("<p></span></p>{}", nested(n, "<div>", "x", "</div>")),
                format!("<p></span></p>{}", nested(n, "@if (a) {", "x", "}")),
                nested(n, "<div>", "</span>x", "</div>"),
                format!("{}<p></span></p>", nested(n, "<div>", "x", "</div>")),
            ] {
                assert_unexpected(&template, "span");
            }
        }
        assert_unexpected(&nested(2_100, "<div>", "<b>", "</div>"), "div");
    });
    // Before too deep ICUs (they are parsed recursively, and the rest is skipped).
    on_stack(LARGE_STACK, || {
        let icus = nested(1_100, "{a, select, x {", "y", "}}");
        assert_unexpected(&format!("<p></span></p>{icus}"), "span");
        let icus = nested(50_000, "{a, select, x {", "y", "}}");
        assert_unexpected(&format!("<p></span></p>@if (a) {{{icus}"), "span");
    });
}

/// A `@switch` with too many cases is reported only for a template without other
/// errors (ngc overflows only when it prints the compiled output): the errors in
/// its cases and around it are reported instead, as ngc 22.3.0 reports them.
#[test]
fn errors_around_too_many_cases_are_reported() {
    let cases = |n: usize| {
        (1..=n).fold(String::new(), |mut cases, i| {
            write!(cases, "@case ({i}) {{x}}").expect("writes to a string");
            cases
        })
    };
    let error = "Unexpected token 'b' at column 4 in [ a b ]";
    on_stack(LARGE_STACK, || {
        // ngc: `cut.html:1:25`.
        let template = format!("@switch (a) {{@case (0) {{{{{{ a b }}}}}}{}}}", cases(2_100));
        assert_eq!(compile_url(&template), [error]);
        // ngc: `1:32511`.
        assert_eq!(compile_url(&format!("{}<p>{{{{ a b }}}}</p>", switch(2_100))), [error]);
        // ngc: `1:4`.
        assert_eq!(compile_url(&format!("<p>{{{{ a b }}}}</p>{}", switch(2_100))), [error]);
    });
}

/// The parser's recursion is bounded on every path: a conditional's branches and
/// the right side of `**` nest without an operand around them.
#[test]
fn too_deep_conditionals_and_powers_are_reported() {
    let templates = [
        format!(r#"<p [title]="{}c"></p>"#, "a ? b : ".repeat(300_000)),
        format!(r#"<p [title]="{}b{}"></p>"#, "a ? ".repeat(300_000), " : c".repeat(300_000)),
        format!("<p>{{{{ {}c }}}}</p>", "a ? b : ".repeat(300_000)),
        format!("@if ({}c) {{x}}", "a ? b : ".repeat(300_000)),
        format!(r#"<p [title]="{}"></p>"#, chain(1_000_000, "a", " ** ")),
    ];
    on_stack(LARGE_STACK, || {
        for template in &templates {
            assert_eq!(compile_url(template), [MAX_CALL_STACK_ERROR], "{}...", &template[..40]);
        }
        // As deep as ngc compiles them, and more.
        let conditionals =
            format!(r#"<p [title]="{}b{}"></p>"#, "a ? ".repeat(900), " : c".repeat(900));
        assert_eq!(compile_url(&conditionals), Vec::<String>::new());
        let powers = format!(r#"<p [title]="{}"></p>"#, chain(1_500, "a", " ** "));
        assert_eq!(compile_url(&powers), Vec::<String>::new());
    });
}

/// The expression lexer keeps the template literals nested in substitutions in a
/// list, not on the call stack, so any number of them, or of substitutions, is
/// lexed even on a default stack.
#[test]
fn template_literals_are_lexed_on_a_default_stack() {
    let nested = format!("`{}a{}`", "${`".repeat(100_000), "`}".repeat(100_000));
    let flat = format!("`{}`", "${a}".repeat(100_000));
    on_stack(DEFAULT_STACK, || {
        let allocator = Allocator::default();
        // A head and `${` per level, the innermost template (`a`), then a `}` and a
        // tail per level.
        assert_eq!(Lexer::new(&allocator, &nested).tokenize().len(), 4 * 100_000 + 1);
        // A head, then `${`, `a`, `}` and a middle (or the tail) per substitution.
        assert_eq!(Lexer::new(&allocator, &flat).tokenize().len(), 4 * 100_000 + 1);
    });
    on_stack(LARGE_STACK, || {
        let template = format!(r#"<p [title]="{nested}"></p>"#);
        assert_eq!(compile_url(&template), [MAX_CALL_STACK_ERROR]);
    });
}

/// With lower limits (as the NAPI binding first compiles), a compilation needs a
/// small stack: one that nests deeper is cut short and told apart, whatever its
/// shape, and one that does not is compiled as without them.
#[test]
fn lower_limits_need_a_small_stack() {
    // The NAPI binding's limits for unoptimized builds (very large stack frames).
    let (t, e) = (8, 8);
    let limits = DepthLimits { template: t, expression: e, ..DepthLimits::MAX };
    let deep = [
        nested(t + 1, "<div>", "x", "</div>"),
        nested(t / 2 + 1, "{a, select, x {", "y", "}}"),
        format!("@if (a) {{x}}{}", " @else if (b) {x}".repeat(t)),
        switch(t + 1),
        // `e + 1` deep.
        format!(r#"<p [title]="{}"></p>"#, parens(e - 1)),
        format!(r#"<p [title]="{}"></p>"#, chain(e, "a", " + ")),
        format!(r#"<p [title]="{}c"></p>"#, "a ? b : ".repeat(e - 1)),
        format!(r#"<p [title]="{}b{}"></p>"#, "a ? ".repeat(e - 1), " : c".repeat(e - 1)),
        format!(r#"<p [title]="{}"></p>"#, chain(e, "a", " ** ")),
        // The parse is cut short: the errors after are not found.
        format!("<p></span></p>{}", nested(t / 2 + 1, "{a, select, x {", "y", "}}")),
        // Too deep even without the lower limits.
        nested(100_000, "<div>", "x", "</div>"),
        format!(r#"<p [title]="{}c"></p>"#, "a ? b : ".repeat(300_000)),
        format!(r#"<p [title]="{}"></p>"#, parens(100_000)),
        format!(r#"<p [title]="{}"></p>"#, chain(100_000, "a.b", " + ")),
    ];
    let shallow = [
        nested(t, "<div>", "x", "</div>"),
        nested(t / 2, "{a, select, x {", "y", "}}"),
        format!("@if (a) {{x}}{}", " @else if (b) {x}".repeat(t - 1)),
        switch(t),
        format!(r#"<p [title]="{}"></p>"#, parens(e - 2)),
        format!(r#"<p [title]="{}"></p>"#, chain(e - 1, "a", " + ")),
        format!(r#"<p [title]="{}c"></p>"#, "a ? b : ".repeat(e - 2)),
        format!(r#"<p [title]="{}"></p>"#, chain(e - 1, "a", " ** ")),
        "<p></span></p>".to_string(),
        // The errors are all found, and nothing compiles the deep part.
        format!("<p></span></p>{}", nested(t + 1, "<div>", "x", "</div>")),
        format!("{}</span>", nested(10 * t, "@if (a) {", "x", "}")),
    ];
    on_stack(DEFAULT_STACK, || {
        for template in &deep {
            let result = with_depth_limits(limits, || compile_url(template));
            assert!(result.is_err(), "{}...: {result:?}", &template[..30]);
        }
        for template in &shallow {
            let result = with_depth_limits(limits, || compile_url(template));
            assert_eq!(result, Ok(compile_url(template)), "{}...", &template[..30]);
        }
        // The limits apply only inside.
        assert_eq!(compile_url(&deep[0]), Vec::<String>::new());
    });
}

/// The queries of a class are created by one chain of calls (`ɵɵviewQuery(…)(…)…`),
/// a call inside the other for each query. The chain is built and printed in a loop:
/// any number of queries compiles on a default stack.
#[test]
fn many_queries_compile_on_a_default_stack() {
    let count = 5_000;
    let field = |i: usize| match i % 4 {
        0 => format!("@ViewChild('r{i}') q{i};\n"),
        1 => format!("q{i} = viewChildren('r{i}');\n"),
        2 => format!("@ContentChild('r{i}') q{i};\n"),
        _ => format!("q{i} = contentChildren('r{i}');\n"),
    };
    let source = format!(
        "import {{ Component, ContentChild, ViewChild, contentChildren, viewChildren }} from \
         '@angular/core';\n\
         @Component({{ selector: 'x-a', template: '' }})\nexport class A {{\n{}}}\n",
        (0..4 * count).map(field).collect::<String>()
    );
    on_stack(DEFAULT_STACK, || {
        let allocator = Allocator::default();
        let result = transform_angular_file(&allocator, "/x/a.ts", &source, None, None);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        for name in ["ɵɵviewQuery", "ɵɵviewQuerySignal", "ɵɵcontentQuery", "ɵɵcontentQuerySignal"]
        {
            let chain = result.code.split(&format!("i0.{name}(")).nth(1).expect(name);
            let chain = chain.split(";\n").next().expect(name);
            assert_eq!(chain.matches(")(").count(), count - 1, "{name}");
        }
    });
}

/// An ICU and each of its cases are a level each.
#[test]
fn icu_cases_count_as_levels() {
    let icus = |n: usize| nested(n, "{a, select, x {", "y", "}}");
    on_stack(LARGE_STACK, || {
        assert_eq!(compile_url(&icus(MAX_TEMPLATE_DEPTH / 2)), Vec::<String>::new());
        assert_eq!(compile_url(&icus(MAX_TEMPLATE_DEPTH / 2 + 1)), [MAX_CALL_STACK_ERROR]);
        assert_eq!(compile_url(&icus(50_000)), [MAX_CALL_STACK_ERROR]);
    });
}

/// The expression parser gives Angular's result for a parse that overflows: an
/// `'ERROR'` literal, and only the error; microsyntax gives no bindings.
#[test]
fn too_deep_parse_results() {
    on_stack(LARGE_STACK, || {
        let allocator = Allocator::default();
        let parser = BindingParser::new(&allocator);
        let deep = parens(MAX_EXPRESSION_DEPTH);

        let result = parser.parse_binding(&deep, Span::new(0, len(&deep)));
        let messages: Vec<_> = result.errors.iter().map(|e| e.msg.as_str()).collect();
        assert_eq!(messages, [MAX_CALL_STACK_ERROR]);
        assert!(matches!(&result.ast, AngularExpression::LiteralPrimitive(_)));

        let result = parser.parse_event(&deep, Span::new(0, len(&deep)));
        let messages: Vec<_> = result.errors.iter().map(|e| e.msg.as_str()).collect();
        assert_eq!(messages, [MAX_CALL_STACK_ERROR]);

        // The blank interpolation's error is not reported either.
        let text = format!("{{{{ }}}} {{{{ {deep} }}}}");
        let result = parser
            .parse_default_interpolation(&text, Span::new(0, len(&text)), vec![])
            .expect("an interpolation");
        let messages: Vec<_> = result.errors.iter().map(|e| e.msg.as_str()).collect();
        assert_eq!(messages, [MAX_CALL_STACK_ERROR]);

        let span = Span::new(0, len(&deep));
        let result = parser.parse_template_bindings("ngIf", &deep, Span::new(0, 4), span);
        assert!(result.bindings.is_empty());
        assert_eq!(result.errors, [MAX_CALL_STACK_ERROR]);
    });
}

/// Statements that nest `n` levels deep each.
fn deep_statements(n: usize) -> [String; 13] {
    [
        format!("x = {};", nested(n, "[", "", "]")),
        format!("x = {};", nested(n, "{ a: ", "1", " }")),
        format!("x = {};", nested(n, "(", "a", ")")),
        format!("x = {}1;", "() => ".repeat(n)),
        format!("x = {}c;", "a ? b : ".repeat(n)),
        format!("x = {};", nested(n, "`${", "a", "}`")),
        format!("let x: {};", nested(n, "A<", "B", ">")),
        format!("{}{{}}", "if (a) {} else ".repeat(n)),
        nested(n, "{", "", "}"),
        nested(n, "function f() {", "", "}"),
        nested(n, "namespace N { export ", "const a = 1;", "}"),
        format!("x = {}a;", "a.b + ".repeat(8 * n)),
        format!("{}a();", "if (a) ".repeat(4 * n)),
    ]
}

/// A source that nests too deep for the parser is reported by every function that has a
/// place for an error, and left as it is by the others. They all need a small stack for that.
#[test]
fn too_deep_sources_are_reported_on_a_default_stack() {
    let component = "import { Component } from '@angular/core';\n\
                     @Component({ selector: 'x-a', templateUrl: './a.html' })\n\
                     export class A {}\n";
    let declaration = "import * as i0 from '@angular/core';\nexport class A {}\n\
                       A.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: '12.0.0', \
                       version: '22.3.0', ngImport: i0, type: A });\n";
    on_stack(DEFAULT_STACK, || {
        for deep in deep_statements(20_000) {
            let name = &deep[..20];
            let source = format!("{component}{deep}\n");
            for jit in [false, true] {
                let allocator = Allocator::default();
                let options = TransformOptions { jit, ..TransformOptions::default() };
                let result =
                    transform_angular_file(&allocator, "/x/a.ts", &source, Some(&options), None);
                let messages: Vec<_> = result.diagnostics.iter().map(|d| &*d.message).collect();
                assert_eq!(messages, [MAX_CALL_STACK_ERROR], "{name}");
                assert_eq!(result.code, "", "{name}");
            }

            // The compilation of the same source reports the error.
            let allocator = Allocator::default();
            let urls = extract_component_resource_urls(&allocator, "/x/a.ts", &source, None);
            assert!(urls.template_urls.is_empty(), "{name}");
            let fingerprint = component_hmr_fingerprint(&allocator, "/x/a.ts", &source, &["A"]);
            assert!(fingerprint.components.is_empty(), "{name}");

            let code = format!("{declaration}{deep}\n");
            let linked = link(&allocator, &code, "/x/a.mjs");
            let messages: Vec<_> = linked.errors.iter().map(|d| &*d.message).collect();
            assert_eq!(messages, [MAX_CALL_STACK_ERROR], "{name}");
            assert!(!linked.linked && linked.code == code, "{name}");

            let optimized = optimize(&allocator, &code, "/x/a.mjs", OptimizeOptions::default());
            assert_eq!(optimized.code, code, "{name}");

            let dts = format!("export declare class A {{}}\ndeclare {deep}\n");
            let members = DtsInjectDeclaration {
                class_name: "A".to_string(),
                members: "static ɵprov: unknown;".to_string(),
                namespace_imports: HashMap::default(),
                source_file: None,
            };
            assert_eq!(inject_dts_declarations(&dts, &[members]), dts, "{name}");
        }
    });
}

/// Sources nested a little less than the limit compile, and so does any other source: what
/// is not nested has no limit.
#[test]
fn sources_within_the_limit_compile() {
    let component = "import { Component } from '@angular/core';\n\
                     @Component({ selector: 'x-a', template: '' })\nexport class A {}\n";
    let compile = |statements: &str| {
        let allocator = Allocator::default();
        let source = format!("{component}{statements}\n");
        let result = transform_angular_file(&allocator, "/x/a.ts", &source, None, None);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        assert!(result.code.contains("static ɵcmp ="));
    };
    on_stack(LARGE_STACK, || {
        for deep in deep_statements(MAX_SOURCE_DEPTH - 10) {
            compile(&deep);
        }
    });
    on_stack(DEFAULT_STACK, || {
        for shallow in deep_statements(1) {
            compile(&(shallow + "\n").repeat(MAX_SOURCE_DEPTH + 10));
        }
        // Large tables, which `<`s and regular expressions don't make deep
        for item in [
            "1 << 1",
            "a < 0",
            "a < b",
            "a<b.c",
            "a <= 0",
            "(n) => n < 0",
            "a ? b < 0 : c",
            "new Map<string, number>()",
        ] {
            compile(&format!("const x = [{}];", format!("{item}, ").repeat(MAX_SOURCE_DEPTH + 10)));
        }
        let members: String =
            (0..MAX_SOURCE_DEPTH + 10).map(|i| format!("E{i} = 1 << 1, ")).collect();
        compile(&format!("enum E {{ {members} }}"));
        compile(&"if (a) /\\(\\(/.test(b);\n".repeat(MAX_SOURCE_DEPTH + 10));
    });
}
