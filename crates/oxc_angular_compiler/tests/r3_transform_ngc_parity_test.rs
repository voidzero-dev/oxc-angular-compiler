//! The R3 transform like Angular 22.3.0's `r3_template_transform`:
//!
//! - A text with an HTML entity parses its interpolations from the text's value, with
//!   whitespace folded (unless it is preserved), as Angular's `parseInterpolation`
//!   does. Before, they came from the raw tokens: `&amp;{{ a   + }}` printed `[ a   + ]`
//!   where Angular prints `[ a + ]`, `&amp;{{ <U+3000>// c }}` gave 'Unexpected token'
//!   where Angular says the expression is only a comment, and `&amp; {{ "a   b" }}`
//!   compiled to `"a   b"` where ngc emits `"a b"`.
//! - An ICU inside ngNonBindable is dropped (`NonBindableVisitor.visitExpansion`), and an
//!   element inside ngNonBindable has no i18n. An ngNonBindable element with `i18n` keeps
//!   its message (built from its HTML children) even when its ICU child is dropped.
//!   Before, the ICU still got an i18n message, `ɵɵi18nExp` and `ɵɵi18nPostprocess`.
//! - A microsyntax key with no value (`else` in `*ngIf="c; else"`) is a literal template
//!   attribute, which Angular lists before the bound ones in the template's consts:
//!   `[4, "ngIfElse", "ngIf"]`. Before, it was a bound one, in source order.
//!
//! The expected values are what ngc (`NgtscProgram`) and `parseTemplate` of Angular
//! 22.3.0 give for these templates.

use std::collections::HashMap;

use oxc_allocator::Allocator;
use oxc_angular_compiler::{ResolvedResources, TransformOptions, transform_angular_file};

/// Templates, and each error `parseTemplate` reports for them: its message (without the
/// `Parser Error: ` prefix and the ` in file@line:col` suffix) and its `line:column`.
const ERROR_CASES: &[(&str, &[(&str, &str)])] = &[
    (
        "&amp;{{ a   + }}",
        &[("Unexpected end of expression:  a +  at the end of the expression [ a + ]", "1:1")],
    ),
    (
        "&amp;{{ \u{3000}// c }}",
        &[(
            "Interpolation expression cannot only contain a comment at column 1 in [&{{ // c }}]",
            "1:1",
        )],
    ),
    (
        "&amp;{{ \u{feff}// c }}",
        &[(
            "Interpolation expression cannot only contain a comment at column 1 in [&{{ // c }}]",
            "1:1",
        )],
    ),
    ("&amp;{{ a \u{3000}+ b }}", &[]),
    (
        "&amp;{{ a   + b }} {{ c + }}",
        &[("Unexpected end of expression:  c +  at the end of the expression [ c + ]", "1:6")],
    ),
    (
        "&amp;{{ a   + b }}   {{   }} {{ // x }}",
        &[
            (
                "Blank expressions are not allowed in interpolated strings at column 13 in [&{{ a + b }} {{ }} {{ // x }}]",
                "1:1",
            ),
            (
                "Interpolation expression cannot only contain a comment at column 19 in [&{{ a + b }} {{ }} {{ // x }}]",
                "1:1",
            ),
        ],
    ),
    (
        "  &amp;   {{  a   +  }}  ",
        &[("Unexpected end of expression:  a +  at the end of the expression [ a + ]", "1:3")],
    ),
    (
        "<pre>&amp;{{ a   + }}</pre>",
        &[("Unexpected end of expression:  a   +  at the end of the expression [ a   + ]", "1:6")],
    ),
    (
        "<div ngPreserveWhitespaces>&amp;{{ a   + }}</div>",
        &[("Unexpected end of expression:  a   +  at the end of the expression [ a   + ]", "1:28")],
    ),
    (
        "&amp;{{ \"a   b\" + }}",
        &[(
            "Unexpected end of expression:  \"a b\" +  at the end of the expression [ \"a b\" + ]",
            "1:1",
        )],
    ),
    (
        "&amp;{{a}}{{ b   + }}&lt;{{ c  .  + }}",
        &[
            ("Unexpected end of expression:  b +  at the end of the expression [ b + ]", "1:6"),
            ("Unexpected token +, expected identifier or keyword at column 6 in [ c . + ]", "1:11"),
            (
                "Expected identifier for property access at the end of the expression [ c . + ]",
                "1:11",
            ),
        ],
    ),
    (
        "a &ngsp; &amp;{{ b  + }}",
        &[("Unexpected end of expression:  b +  at the end of the expression [ b + ]", "1:3")],
    ),
    (
        "&#123;&#123; a  + &#125;&#125;",
        &[("Unexpected end of expression:  a +  at the end of the expression [ a + ]", "1:1")],
    ),
    ("<div ngNonBindable>{a +, plural, =0 {x {{b +}}}}</div>", &[]),
    ("<div ngNonBindable><span>{a, select, x {<b [t]=\"q +\">{{q +}}</b>}}</span></div>", &[]),
    ("<div ngNonBindable i18n>{a +, plural, =0 {x}}</div>", &[]),
    ("<div *ngIf=\"cond; else\"></div>", &[]),
    ("<li *ngFor=\"let x of xs; as\">{{x}}</li>", &[]),
];

/// Templates, and ngc's `ɵɵdefineComponent` fields from `decls` to the template function
/// (comments dropped, i18n message names written `MSG`), compared after [`normalize`].
const OUTPUT_CASES: &[(&str, &str)] = &[
    (
        "&amp; {{ \"a   b\" }}",
        r#"decls: 1, vars: 1, template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵtext(0);
        } if (rf & 2) {
            i0.ɵɵtextInterpolate1("& ", "a b");
        } }"#,
    ),
    (
        "<p>&amp;{{ x   ? \"a   b\" : c }} and   {{ d }}</p>",
        r#"decls: 2, vars: 2, template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomElementStart(0, "p");
            i0.ɵɵtext(1);
            i0.ɵɵdomElementEnd();
        } if (rf & 2) {
            i0.ɵɵadvance();
            i0.ɵɵtextInterpolate2("&", ctx.x ? "a b" : ctx.c, " and ", ctx.d);
        } }"#,
    ),
    (
        "&ngsp;&amp;{{ \"a  b\" }}&ngsp;",
        r#"decls: 1, vars: 1, template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵtext(0);
        } if (rf & 2) {
            i0.ɵɵtextInterpolate1(" &", "a b", " ");
        } }"#,
    ),
    (
        "<pre>&amp; {{ \"a   b\" }}</pre>",
        r#"decls: 2, vars: 1, template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomElementStart(0, "pre");
            i0.ɵɵtext(1);
            i0.ɵɵdomElementEnd();
        } if (rf & 2) {
            i0.ɵɵadvance();
            i0.ɵɵtextInterpolate1("& ", "a   b");
        } }"#,
    ),
    (
        "<span i18n>&amp; {{ \"a   b\" }}</span>",
        r#"decls: 2, vars: 1, consts: () => { let i18n_0; if (typeof ngI18nClosureMode !== "undefined" && ngI18nClosureMode) {
            const MSG =
            goog.getMsg("& {$interpolation}", { "interpolation": "\uFFFD0\uFFFD" }, { original_code: { "interpolation": "{{ \"a   b\" }}" } });
            i18n_0 = MSG;
        }
        else {
            i18n_0 = $localize `& ${"\uFFFD0\uFFFD"}:INTERPOLATION:`;
        } return [i18n_0]; }, template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomElementStart(0, "span");
            i0.ɵɵi18n(1, 0);
            i0.ɵɵdomElementEnd();
        } if (rf & 2) {
            i0.ɵɵadvance();
            i0.ɵɵi18nExp("a b");
            i0.ɵɵi18nApply(1);
        } }"#,
    ),
    (
        "<div ngNonBindable>{a, plural, =0 {x}}</div>",
        r#"decls: 1, vars: 0, template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomElement(0, "div");
        } }"#,
    ),
    (
        "<div ngNonBindable i18n>{a, plural, =0 {x}}</div>",
        r#"decls: 2, vars: 0, consts: () => { let i18n_0; if (typeof ngI18nClosureMode !== "undefined" && ngI18nClosureMode) {
            const MSG =
            goog.getMsg("{VAR_PLURAL, plural, =0 {x}}");
            i18n_0 = MSG;
        }
        else {
            i18n_0 = $localize `{VAR_PLURAL, plural, =0 {x}}`;
        } return [i18n_0]; }, template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomElementStart(0, "div");
            i0.ɵɵdisableBindings();
            i0.ɵɵi18n(1, 0);
            i0.ɵɵenableBindings();
            i0.ɵɵdomElementEnd();
        } }"#,
    ),
    (
        "<div ngNonBindable><span>{a, plural, =0 {x}}</span></div>",
        r#"decls: 2, vars: 0, template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomElementStart(0, "div");
            i0.ɵɵdisableBindings();
            i0.ɵɵdomElement(1, "span");
            i0.ɵɵenableBindings();
            i0.ɵɵdomElementEnd();
        } }"#,
    ),
    (
        "<div ngNonBindable><span i18n>{a, plural, =0 {x}}</span></div>",
        r#"decls: 2, vars: 0, template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomElementStart(0, "div");
            i0.ɵɵdisableBindings();
            i0.ɵɵdomElement(1, "span");
            i0.ɵɵenableBindings();
            i0.ɵɵdomElementEnd();
        } }"#,
    ),
    (
        "<div ngNonBindable>{a, plural, =0 {x {{b}}} other {y}}</div>",
        r#"decls: 1, vars: 0, template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomElement(0, "div");
        } }"#,
    ),
    (
        "<div ngNonBindable>{a +, plural, =0 {x {{b +}}}}</div>",
        r#"decls: 1, vars: 0, template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomElement(0, "div");
        } }"#,
    ),
    (
        "<div ngNonBindable>{a, select, x {<b>{{q}}</b>}}</div>",
        r#"decls: 1, vars: 0, template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomElement(0, "div");
        } }"#,
    ),
    (
        "<div ngNonBindable>a{x, plural, =0 {y}}b</div>",
        r#"decls: 3, vars: 0, template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomElementStart(0, "div");
            i0.ɵɵdisableBindings();
            i0.ɵɵtext(1, "a");
            i0.ɵɵtext(2, "b");
            i0.ɵɵenableBindings();
            i0.ɵɵdomElementEnd();
        } }"#,
    ),
    (
        "<div ngNonBindable><span i18n>hello</span></div>",
        r#"decls: 3, vars: 0, template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomElementStart(0, "div");
            i0.ɵɵdisableBindings();
            i0.ɵɵdomElementStart(1, "span");
            i0.ɵɵtext(2, "hello");
            i0.ɵɵdomElementEnd();
            i0.ɵɵenableBindings();
            i0.ɵɵdomElementEnd();
        } }"#,
    ),
    (
        "<ng-container ngNonBindable i18n>{a, plural, =0 {x}}</ng-container>",
        r#"decls: 2, vars: 0, consts: () => { let i18n_0; if (typeof ngI18nClosureMode !== "undefined" && ngI18nClosureMode) {
            const MSG =
            goog.getMsg("{VAR_PLURAL, plural, =0 {x}}");
            i18n_0 = MSG;
        }
        else {
            i18n_0 = $localize `{VAR_PLURAL, plural, =0 {x}}`;
        } return [i18n_0]; }, template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomElementContainerStart(0);
            i0.ɵɵdisableBindings();
            i0.ɵɵi18n(1, 0);
            i0.ɵɵenableBindings();
            i0.ɵɵdomElementContainerEnd();
        } }"#,
    ),
    (
        "<ng-template ngNonBindable i18n>{a, plural, =0 {x}}</ng-template>",
        r#"decls: 1, vars: 0, consts: () => { let i18n_0; if (typeof ngI18nClosureMode !== "undefined" && ngI18nClosureMode) {
            const MSG =
            goog.getMsg("{VAR_PLURAL, plural, =0 {x}}");
            i18n_0 = MSG;
        }
        else {
            i18n_0 = $localize `{VAR_PLURAL, plural, =0 {x}}`;
        } return [i18n_0]; }, template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomTemplate(0, Cut_ng_template_0_Template, 1, 0, "ng-template");
        } }"#,
    ),
    (
        "<div i18n></div>",
        r#"decls: 1, vars: 0, template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomElement(0, "div");
        } }"#,
    ),
    (
        "<div i18n><!-- c --></div>",
        r#"decls: 1, vars: 0, template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomElement(0, "div");
        } }"#,
    ),
    (
        "<div *ngIf=\"cond; else\"></div>",
        r#"decls: 1, vars: 1, consts: [[4, "ngIfElse", "ngIf"]], template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomTemplate(0, Cut_div_0_Template, 1, 0, "div", 0);
        } if (rf & 2) {
            i0.ɵɵdomProperty("ngIf", ctx.cond);
        } }"#,
    ),
    (
        "<li *ngFor=\"let x of xs; as\">{{x}}</li>",
        r#"decls: 1, vars: 1, consts: [[4, "ngFor", "ngForAs", "ngForOf"]], template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomTemplate(0, Cut_li_0_Template, 2, 1, "li", 0);
        } if (rf & 2) {
            i0.ɵɵdomProperty("ngForOf", ctx.xs);
        } }"#,
    ),
    (
        "<div *dir=\"b; c\"></div>",
        r#"decls: 1, vars: 1, consts: [[4, "dirC", "dir"]], template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomTemplate(0, Cut_div_0_Template, 1, 0, "div", 0);
        } if (rf & 2) {
            i0.ɵɵdomProperty("dir", ctx.b);
        } }"#,
    ),
    (
        "<ng-template *dir=\"a; b\" title=\"t\"></ng-template>",
        r#"decls: 1, vars: 1, consts: [[4, "dirB", "dir"], ["title", "t"]], template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomTemplate(0, Cut_0_Template, 1, 0, null, 0);
        } if (rf & 2) {
            i0.ɵɵdomProperty("dir", ctx.a);
        } }"#,
    ),
    (
        "<div *dir=\"a; b c; d\"></div>",
        r#"decls: 1, vars: 2, consts: [[4, "dirD", "dir", "dirB"]], template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomTemplate(0, Cut_div_0_Template, 1, 0, "div", 0);
        } if (rf & 2) {
            i0.ɵɵdomProperty("dir", ctx.a)("dirB", ctx.c);
        } }"#,
    ),
    (
        "<div *dir=\"a as b; c\"></div>",
        r#"decls: 1, vars: 1, consts: [[4, "dirC", "dir"]], template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomTemplate(0, Cut_div_0_Template, 1, 0, "div", 0);
        } if (rf & 2) {
            i0.ɵɵdomProperty("dir", ctx.a);
        } }"#,
    ),
    (
        "<div *dir=\"let x; b\"></div>",
        r#"decls: 1, vars: 0, consts: [[4, "dir", "dirB"]], template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomTemplate(0, Cut_div_0_Template, 1, 0, "div", 0);
        } }"#,
    ),
    (
        "<div *dir=\"a; b\" i18n-title title=\"hello\" class=\"k\" [id]=\"q\" (click)=\"f()\" #ref></div>",
        r#"decls: 1, vars: 1, consts: () => { let i18n_0; if (typeof ngI18nClosureMode !== "undefined" && ngI18nClosureMode) {
            const MSG =
            goog.getMsg("hello");
            i18n_0 = MSG;
        }
        else {
            i18n_0 = $localize `hello`;
        } return [["ref", ""], ["title", i18n_0, "class", "k", 3, "id", "click", 4, "dirB", "dir"], ["title", i18n_0, 1, "k", 3, "click", "id"]]; }, template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomTemplate(0, Cut_div_0_Template, 2, 1, "div", 1);
        } if (rf & 2) {
            i0.ɵɵdomProperty("dir", ctx.a);
        } }"#,
    ),
    (
        "<div *ngIf=\"a; else\"><span *ngIf=\"b; then\"></span></div>",
        r#"decls: 1, vars: 1, consts: [[4, "ngIfElse", "ngIf"], [4, "ngIfThen", "ngIf"]], template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomTemplate(0, Cut_div_0_Template, 2, 1, "div", 0);
        } if (rf & 2) {
            i0.ɵɵdomProperty("ngIf", ctx.a);
        } }"#,
    ),
    (
        "<div *ngIf=\"cond; then t; else e\"></div><ng-template #t></ng-template><ng-template #e></ng-template>",
        r#"decls: 5, vars: 3, consts: [["t", ""], ["e", ""], [4, "ngIf", "ngIfThen", "ngIfElse"]], template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomTemplate(0, Cut_div_0_Template, 1, 0, "div", 2)(1, Cut_ng_template_1_Template, 0, 0, "ng-template", null, 0, i0.ɵɵtemplateRefExtractor)(3, Cut_ng_template_3_Template, 0, 0, "ng-template", null, 1, i0.ɵɵtemplateRefExtractor);
        } if (rf & 2) {
            const t_r1 = i0.ɵɵreference(2);
            const e_r2 = i0.ɵɵreference(4);
            i0.ɵɵdomProperty("ngIf", ctx.cond)("ngIfThen", t_r1)("ngIfElse", e_r2);
        } }"#,
    ),
    (
        "<li *ngFor=\"let x of xs; index as i; trackBy: tb\">{{x}}</li>",
        r#"decls: 1, vars: 2, consts: [[4, "ngFor", "ngForOf", "ngForTrackBy"]], template: function Cut_Template(rf, ctx) { if (rf & 1) {
            i0.ɵɵdomTemplate(0, Cut_li_0_Template, 2, 1, "li", 0);
        } if (rf & 2) {
            i0.ɵɵdomProperty("ngForOf", ctx.xs)("ngForTrackBy", ctx.tb);
        } }"#,
    ),
];

fn compile(template: &str) -> (String, Vec<(String, String)>) {
    let source = "import { Component } from '@angular/core';
@Component({ selector: 'x-cut', templateUrl: './cut.html' })
export class Cut {}
";
    let mut templates = HashMap::new();
    templates.insert("./cut.html".to_string(), template.to_string());
    let resources = ResolvedResources { templates, styles: HashMap::new() };
    let allocator = Allocator::default();
    let options = TransformOptions::default();
    let result =
        transform_angular_file(&allocator, "/x/cut.ts", source, Some(&options), Some(&resources));
    let errors = result
        .diagnostics
        .iter()
        .map(|diagnostic| {
            let message = diagnostic.message.to_string();
            let message = message.strip_prefix("Parser Error: ").unwrap_or(&message);
            let message = message.rsplit_once(" in /x/cut.html@").map_or(message, |(m, _)| m);
            let help = diagnostic.help.as_deref().unwrap_or_default();
            let position = help.strip_prefix("./cut.html:").unwrap_or(help);
            (message.to_string(), position.to_string())
        })
        .collect();
    (result.code, errors)
}

/// The `ɵɵdefineComponent` fields from `decls` up to the first field after the template
/// function.
fn component_fields(code: &str) -> &str {
    let code = code.find("ɵɵdefineComponent(").map_or(code, |at| &code[at..]);
    let code = code.find("decls:").map_or(code, |at| &code[at..]);
    let end =
        ["encapsulation:", "dependencies:", "styles:", "changeDetection:", "ɵsetClassMetadata"]
            .iter()
            .filter_map(|key| code.find(key))
            .min()
            .unwrap_or(code.len());
    &code[..end]
}

/// Drops what only differs in formatting: comments, `i0.`, the i18n message names,
/// whitespace and parentheses outside string literals, the quote style of string
/// literals and trailing separators.
fn normalize(code: &str) -> String {
    let mut text = String::new();
    let mut rest = code;
    while let Some(start) = rest.find("/*") {
        text.push_str(&rest[..start]);
        rest = rest[start..].find("*/").map_or("", |end| &rest[start + end + 2..]);
    }
    text.push_str(rest);
    let text = text.replace("i0.", "");
    let mut no_names = String::new();
    let mut rest = text.as_str();
    while let Some(start) = rest.find("MSG_") {
        no_names.push_str(&rest[..start]);
        no_names.push_str("MSG");
        let name = &rest[start + 4..];
        let len = name
            .find(|c: char| !(c.is_ascii_alphanumeric() || c == '_' || c == '$'))
            .unwrap_or(name.len());
        rest = &name[len..];
    }
    no_names.push_str(rest);

    let mut out = String::new();
    let mut chars = no_names.chars();
    while let Some(c) = chars.next() {
        if matches!(c, '"' | '\'' | '`') {
            let mut literal = String::new();
            while let Some(next) = chars.next() {
                if next == '\\' {
                    let escaped = chars.next().unwrap_or_default();
                    if escaped == '"' {
                        literal.push('"');
                    } else {
                        literal.push('\\');
                        literal.push(escaped);
                    }
                } else if next == c {
                    break;
                } else if next == '\'' {
                    literal.push_str("\\'");
                } else {
                    literal.push(next);
                }
            }
            out.push('\'');
            out.push_str(&literal);
            out.push('\'');
        } else if !c.is_whitespace() && c != '(' && c != ')' {
            out.push(c);
        }
    }
    let out = out.trim_end_matches([',', ';', '}']);
    out.replace(",]", "]").replace(",}", "}").replace(";}", "}")
}

#[test]
fn errors_are_angulars() {
    let mut mismatches = Vec::new();
    for (template, expected) in ERROR_CASES {
        let expected: Vec<(String, String)> =
            expected.iter().map(|(m, p)| ((*m).to_string(), (*p).to_string())).collect();
        let (_, actual) = compile(template);
        if actual != expected {
            mismatches
                .push(format!("{template:?}\n  expected: {expected:?}\n  actual:   {actual:?}"));
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

#[test]
fn output_is_ngcs() {
    let mut mismatches = Vec::new();
    for (template, expected) in OUTPUT_CASES {
        let (code, errors) = compile(template);
        let actual = normalize(component_fields(&code));
        let expected = normalize(expected);
        if !errors.is_empty() || actual != expected {
            mismatches.push(format!(
                "{template:?}\n  expected: {expected}\n  actual:   {actual}\n  errors:   {errors:?}"
            ));
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

/// Only an ngNonBindable element starts an i18n block when its R3 children are empty.
/// An `i18n` element whose only HTML children are dropped from the R3 children
/// (`<script>`, `<style>`, `<link rel="stylesheet">`) compiles with no errors, as before,
/// and so does an `i18n` element with only `@let` children.
/// (Angular's `parseTemplate` gives 0 errors for these; ngc crashes on the first three.)
#[test]
fn i18n_element_with_only_dropped_children_compiles() {
    let source = "import { Component } from '@angular/core';
@Component({ selector: 'x-cut', templateUrl: './cut.html' })
export class Cut {}
";
    for template in [
        "<div i18n><script>x</script></div>",
        "<div i18n><style>a{}</style></div>",
        "<div i18n><link rel=\"stylesheet\" href=\"a.css\"></div>",
        "<div i18n>@let x = 1;</div>",
        "<ng-container i18n>@let y = 2;</ng-container>",
    ] {
        let mut templates = HashMap::new();
        templates.insert("./cut.html".to_string(), template.to_string());
        let mut styles = HashMap::new();
        styles.insert("a.css".to_string(), vec!["x{}".to_string()]);
        let resources = ResolvedResources { templates, styles };
        let allocator = Allocator::default();
        let options = TransformOptions::default();
        let result = transform_angular_file(
            &allocator,
            "/x/cut.ts",
            source,
            Some(&options),
            Some(&resources),
        );
        let errors: Vec<String> =
            result.diagnostics.iter().map(|diagnostic| diagnostic.message.to_string()).collect();
        assert!(errors.is_empty(), "{template:?}: {errors:?}");
        assert!(result.code.contains("ɵɵdefineComponent("), "{template:?}: {}", result.code);
        if template.contains("@let") {
            // The message has no content, so there is no i18n block.
            assert!(!result.code.contains("ɵɵi18n"), "{template:?}: {}", result.code);
            // Nothing reads the declaration, so ngtsc only evaluates its value.
            assert!(!result.code.contains("ɵɵdeclareLet("), "{template:?}: {}", result.code);
        }
    }
}
