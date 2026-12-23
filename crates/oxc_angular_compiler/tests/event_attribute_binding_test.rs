//! A template binding to an event attribute (`[attr.onclick]`, `bind-attr.onclick`,
//! `attr.onclick="{{x}}"`, `*attr.onclick="x"`) is an error: "Binding to event
//! attribute 'onclick' is disallowed for security reasons, please use (click)=...".
//!
//! Every expected message, span and order below is what `parseTemplate` reports in
//! the published `@angular/compiler` packages (JIT and ngtsc share it):
//!
//! - latest: 22.3.0 (same in 22.3.0-rc.0 and 22.4.0-next.1). The check reads the
//!   local name after the last `:` and rejects a name that starts with a colon.
//! - stage 1: 22.2.7 (same in 20.3.20, 20.3.36, 21.2.13, 21.2.27, 22.0.0-next.12,
//!   22.0.0-rc.0, 22.0.0, 22.1.0 and 22.3.0-next.4). Only `attr.on*` names.
//! - before: 20.3.19 (same in 21.0.0, 21.1.0, 21.2.12 and 22.0.0-next.11). No check.
//!
//! An error is a template parse error: the component is not compiled, as ngtsc
//! emits nothing for it.

use oxc_allocator::Allocator;
use oxc_angular_compiler::parser::html::HtmlParser;
use oxc_angular_compiler::transform::html_to_r3::{
    HtmlToR3Transform, TransformOptions as R3Options,
};
use oxc_angular_compiler::{AngularVersion, TransformOptions, transform_angular_file};

const PREFIX: &str =
    "import { Component } from '@angular/core';\n@Component({ selector: 'x-cut', template: `";

fn source(template: &str) -> String {
    format!("{PREFIX}{template}` }})\nexport class Cut {{ x = 1; y = 2; c = true; }}\n")
}

/// `(message, labelled text, start offset in the template)`.
type Error = (String, String, usize);

fn version(v: &str) -> Option<AngularVersion> {
    Some(AngularVersion::parse(v).expect("version"))
}

/// Compiles `template` in a component; returns its errors and the emitted code.
fn compile(template: &str, angular_version: Option<AngularVersion>) -> (Vec<Error>, String) {
    let source = source(template);
    let allocator = Allocator::default();
    let options = TransformOptions { angular_version, ..Default::default() };
    let result = transform_angular_file(&allocator, "/x/cut.ts", &source, Some(&options), None);
    let errors = result
        .diagnostics
        .iter()
        .map(|d| {
            let label = d.labels.first().unwrap_or_else(|| panic!("label: {d:?}"));
            let start = label.offset() as usize;
            let text = source[start..start + label.len() as usize].to_string();
            (d.message.to_string(), text, start - PREFIX.len())
        })
        .collect();
    (errors, result.code)
}

fn errors(template: &str, angular_version: Option<AngularVersion>) -> Vec<Error> {
    compile(template, angular_version).0
}

fn ev(name: &str, event: &str, text: &str, start: usize) -> Error {
    (
        format!(
            "Binding to event attribute '{name}' is disallowed for security reasons, please use ({event})=..."
        ),
        text.to_string(),
        start,
    )
}

fn colon(kind: &str, name: &str, text: &str, start: usize) -> Error {
    let title = if kind == "attribute" { "Attribute" } else { "Property" };
    (
        format!("Invalid {kind} name '{name}'. {title} names cannot start with a colon."),
        text.to_string(),
        start,
    )
}

/// `splitNsName` throws it, in every version before 22.3.0-rc.0.
fn no_local_name(name: &str, text: &str, start: usize) -> Error {
    (
        format!("Unsupported format \"{name}\" expecting \":namespace:name\""),
        text.to_string(),
        start,
    )
}

fn other(msg: &str, text: &str, start: usize) -> Error {
    (msg.to_string(), text.to_string(), start)
}

/// Stage 1's errors, when they differ from the latest ones.
enum Stage1 {
    Same,
    Stage1(Vec<Error>),
}
use Stage1::{Same, Stage1 as Differs};

struct Case {
    template: &'static str,
    latest: Vec<Error>,
    stage1: Vec<Error>,
    before: Vec<Error>,
}

fn case(template: &'static str, latest: Vec<Error>, stage1: Stage1, before: Vec<Error>) -> Case {
    let stage1 = match stage1 {
        Same => latest.clone(),
        Differs(errors) => errors,
    };
    Case { template, latest, stage1, before }
}

fn cases() -> Vec<Case> {
    vec![
        case(
            r#"<div [attr.onclick]="x"></div>"#,
            vec![ev("onclick", "click", r#"[attr.onclick]="x""#, 5)],
            Same,
            vec![],
        ),
        case(
            r#"<div bind-attr.onclick="x"></div>"#,
            vec![ev("onclick", "click", r#"bind-attr.onclick="x""#, 5)],
            Same,
            vec![],
        ),
        case(
            r#"<div attr.onclick="{{x}}"></div>"#,
            vec![ev("onclick", "click", r#"attr.onclick="{{x}}""#, 5)],
            Same,
            vec![],
        ),
        case(
            r#"<div [attr.ONCLICK]="x"></div>"#,
            vec![ev("ONCLICK", "CLICK", r#"[attr.ONCLICK]="x""#, 5)],
            Same,
            vec![],
        ),
        case(r#"<div [ATTR.onclick]="x"></div>"#, vec![], Same, vec![]),
        case(r#"<div [onclick]="x"></div>"#, vec![], Same, vec![]),
        case(
            r#"<div [attr.on]="x"></div>"#,
            vec![ev("on", "", r#"[attr.on]="x""#, 5)],
            Same,
            vec![],
        ),
        case(
            r#"<svg><a [attr.xlink:onclick]="x"></a></svg>"#,
            vec![ev("xlink:onclick", "click", r#"[attr.xlink:onclick]="x""#, 8)],
            Differs(vec![]),
            vec![],
        ),
        case(
            r#"<ng-template [attr.onclick]="x"></ng-template>"#,
            vec![ev("onclick", "click", r#"[attr.onclick]="x""#, 13)],
            Same,
            vec![],
        ),
        case(
            r#"<div *ngIf="c" [attr.onclick]="x"></div>"#,
            vec![ev("onclick", "click", r#"[attr.onclick]="x""#, 15)],
            Same,
            vec![],
        ),
        case(
            r#"<div i18n-title [attr.onclick]="x"></div>"#,
            vec![ev("onclick", "click", r#"[attr.onclick]="x""#, 16)],
            Same,
            vec![],
        ),
        case(r#"<div ngNonBindable><span [attr.onclick]="x"></span></div>"#, vec![], Same, vec![]),
        case(
            r#"<div ngNonBindable [attr.onclick]="x"></div>"#,
            vec![ev("onclick", "click", r#"[attr.onclick]="x""#, 19)],
            Same,
            vec![],
        ),
        case(
            r#"<svg><a [:xlink:onclick]="x"></a></svg>"#,
            vec![ev("xlink:onclick", "click", r#"[:xlink:onclick]="x""#, 8)],
            Differs(vec![]),
            vec![],
        ),
        case(r#"<div [:xlink:href]="x"></div>"#, vec![], Same, vec![]),
        case(
            r#"<div [attr.:foo]="x"></div>"#,
            vec![colon("attribute", ":foo", r#"[attr.:foo]="x""#, 5)],
            Differs(vec![]),
            vec![],
        ),
        case(
            r#"<div [:foo]="x"></div>"#,
            vec![colon("property", ":foo", r#"[:foo]="x""#, 5)],
            Differs(vec![no_local_name(":foo", r#"[:foo]="x""#, 5)]),
            vec![no_local_name(":foo", r#"[:foo]="x""#, 5)],
        ),
        case(
            r#"<div [attr.:onclick]="x"></div>"#,
            vec![colon("attribute", ":onclick", r#"[attr.:onclick]="x""#, 5)],
            Differs(vec![]),
            vec![],
        ),
        case(r#"<div [attr.xlink:href]="x"></div>"#, vec![], Same, vec![]),
        case(
            r#"<div [attr.foo:onclick]="x"></div>"#,
            vec![ev("foo:onclick", "click", r#"[attr.foo:onclick]="x""#, 5)],
            Differs(vec![]),
            vec![],
        ),
        case(
            r#"<div [attr.a:b:onclick]="x"></div>"#,
            vec![ev("a:b:onclick", "click", r#"[attr.a:b:onclick]="x""#, 5)],
            Differs(vec![]),
            vec![],
        ),
        case(
            r#"<div [attr.onclick]="x" [attr.onload]="y"></div>"#,
            vec![
                ev("onclick", "click", r#"[attr.onclick]="x""#, 5),
                ev("onload", "load", r#"[attr.onload]="y""#, 24),
            ],
            Same,
            vec![],
        ),
        case(
            r#"<div [(attr.onclick)]="x"></div>"#,
            vec![ev("onclick", "click", r#"[(attr.onclick)]="x""#, 5)],
            Same,
            vec![],
        ),
        case(
            r#"<div bindon-attr.onclick="x"></div>"#,
            vec![ev("onclick", "click", r#"bindon-attr.onclick="x""#, 5)],
            Same,
            vec![],
        ),
        case(
            r#"<div [attr.onclick.px]="x"></div>"#,
            vec![ev("onclick.px", "click.px", r#"[attr.onclick.px]="x""#, 5)],
            Same,
            vec![],
        ),
        case(
            r#"<div [attr.on-click]="x"></div>"#,
            vec![ev("on-click", "-click", r#"[attr.on-click]="x""#, 5)],
            Same,
            vec![],
        ),
        case(
            r#"<div [:onclick]="x"></div>"#,
            vec![colon("property", ":onclick", r#"[:onclick]="x""#, 5)],
            Differs(vec![no_local_name(":onclick", r#"[:onclick]="x""#, 5)]),
            vec![no_local_name(":onclick", r#"[:onclick]="x""#, 5)],
        ),
        case(r#"<div [@attr.onclick]="x"></div>"#, vec![], Same, vec![]),
        case(r#"<div bind-animate-attr.onclick="x"></div>"#, vec![], Same, vec![]),
        case(r#"<div attr.onclick="x"></div>"#, vec![], Same, vec![]),
        case(r#"<ng-content [attr.onclick]="x"></ng-content>"#, vec![], Same, vec![]),
        case(r#"<ng-content attr.onclick="{{x}}"></ng-content>"#, vec![], Same, vec![]),
        case(
            r#"<ng-content *attr.onclick="x"></ng-content>"#,
            vec![ev("onclick", "click", r#"attr.onclick="x"#, 13)],
            Same,
            vec![],
        ),
        case(
            r#"<div *attr.onclick="x"></div>"#,
            vec![ev("onclick", "click", r#"attr.onclick="x"#, 6)],
            Same,
            vec![],
        ),
        case(
            r#"<div *attr.onclick="x; foo: y"></div>"#,
            vec![
                ev("onclick", "click", r#"attr.onclick="x; "#, 6),
                ev("onclickFoo", "clickFoo", "foo: y", 23),
            ],
            Same,
            vec![],
        ),
        case(
            r#"<ng-container [attr.onclick]="x"></ng-container>"#,
            vec![
                ev("onclick", "click", r#"[attr.onclick]="x""#, 14),
                other(
                    "Attribute bindings are not supported on ng-container. Use property bindings instead.",
                    r#"[attr.onclick]="x""#,
                    14,
                ),
            ],
            Same,
            vec![other(
                "Attribute bindings are not supported on ng-container. Use property bindings instead.",
                r#"[attr.onclick]="x""#,
                14,
            )],
        ),
        case(
            r#"<div [attr.onclick]="x"><span [attr.onload]="y"></span></div>"#,
            vec![
                ev("onload", "load", r#"[attr.onload]="y""#, 30),
                ev("onclick", "click", r#"[attr.onclick]="x""#, 5),
            ],
            Same,
            vec![],
        ),
        case(
            r#"@if (c) {<div [attr.onclick]="x"></div>}"#,
            vec![ev("onclick", "click", r#"[attr.onclick]="x""#, 14)],
            Same,
            vec![],
        ),
        case(
            r#"@defer {<div [attr.onclick]="x"></div>}"#,
            vec![ev("onclick", "click", r#"[attr.onclick]="x""#, 13)],
            Same,
            vec![],
        ),
        case("<div *attr.onclick></div>", vec![], Same, vec![]),
        case(r#"<div [class.onclick]="x" [style.onclick]="x"></div>"#, vec![], Same, vec![]),
        case(r#"<div [:a:b:onclick]="x"></div>"#, vec![], Same, vec![]),
        case(
            r#"<div [attr.one]="x"></div>"#,
            vec![ev("one", "e", r#"[attr.one]="x""#, 5)],
            Same,
            vec![],
        ),
        case(r#"<div [attr.title]="x"></div>"#, vec![], Same, vec![]),
        case(
            r#"<ng-template *ngIf="c" [attr.onclick]="x"></ng-template>"#,
            vec![ev("onclick", "click", r#"[attr.onclick]="x""#, 23)],
            Same,
            vec![],
        ),
        case(
            r#"<div [(:xlink:onclick)]="x"></div>"#,
            vec![ev("xlink:onclick", "click", r#"[(:xlink:onclick)]="x""#, 5)],
            Differs(vec![]),
            vec![],
        ),
        case(
            r#"<div attr.xlink:onclick="{{x}}"></div>"#,
            vec![ev("xlink:onclick", "click", r#"attr.xlink:onclick="{{x}}""#, 5)],
            Differs(vec![]),
            vec![],
        ),
        case(
            r#"<div [attr.onclick]="x" *ngIf="c"><b [attr.onload]="y"></b></div>"#,
            vec![
                ev("onload", "load", r#"[attr.onload]="y""#, 37),
                ev("onclick", "click", r#"[attr.onclick]="x""#, 5),
            ],
            Same,
            vec![],
        ),
        case(r#"<div *ngIf="c; else attr.onclick"></div>"#, vec![], Same, vec![]),
    ]
}

#[track_caller]
fn check(versions: &[Option<AngularVersion>], expected: impl Fn(&Case) -> &Vec<Error>) {
    for v in versions {
        for case in cases() {
            assert_eq!(&errors(case.template, *v), expected(&case), "{} at {v:?}", case.template);
        }
    }
}

#[test]
fn latest_checks_namespaced_names() {
    check(&[None, version("22.3.0"), version("22.3.0-rc.0"), version("22.4.0-next.1")], |c| {
        &c.latest
    });
}

#[test]
fn stage1_checks_attr_on_names() {
    check(
        &[
            version("20.3.20"),
            version("20.3.36"),
            version("21.2.13"),
            version("21.2.27"),
            version("22.0.0-next.12"),
            version("22.0.0-rc.0"),
            version("22.0.0"),
            version("22.1.0"),
            version("22.2.7"),
            version("22.3.0-next.4"),
        ],
        |c| &c.stage1,
    );
}

#[test]
fn before_the_fix_nothing_is_checked() {
    check(
        &[
            version("20.3.19"),
            version("21.0.0"),
            version("21.1.0"),
            version("21.2.12"),
            version("22.0.0-next.11"),
        ],
        |c| &c.before,
    );
}

/// 19.2.25 and 20.2.0 have no check either (they also lack the ng-container check,
/// which is not part of this table).
#[test]
fn older_lines_have_no_check() {
    for v in [version("19.2.25"), version("20.2.0")] {
        for case in cases() {
            let found = errors(case.template, v);
            assert!(
                found.iter().all(|(msg, ..)| !msg.contains("is disallowed for security reasons")
                    && !msg.contains("cannot start with a colon")),
                "{} at {v:?}: {found:?}",
                case.template
            );
        }
    }
}

/// The error stops the component like any other template parse error; without
/// the check the binding is an `ɵɵattribute` call.
#[test]
fn an_error_stops_the_component() {
    let (errors, code) = compile(r#"<div [attr.onclick]="x"></div>"#, None);
    assert_eq!(errors.len(), 1);
    assert!(!code.contains("ɵɵdefineComponent"), "{code}");
    assert!(!code.contains("ɵɵattribute"), "{code}");

    let (errors, code) = compile(r#"<div [attr.onclick]="x"></div>"#, version("20.3.19"));
    assert_eq!(errors, []);
    assert!(code.contains("ɵɵdefineComponent"), "{code}");
    assert!(code.contains(r#"ɵɵattribute("onclick",ctx.x)"#), "{code}");

    let (errors, code) = compile(r#"<div [attr.title]="x"></div>"#, None);
    assert_eq!(errors, []);
    assert!(code.contains(r#"ɵɵattribute("title",ctx.x)"#), "{code}");
}

/// A parse error of an earlier binding is reported first (22.3.0, 22.2.7).
#[test]
fn expression_errors_come_first() {
    for v in [None, version("22.2.7")] {
        let found = errors(r#"<div [attr.onclick]="x" [y]="a +"></div>"#, v);
        assert_eq!(found.len(), 2, "{found:?}");
        assert!(found[0].0.contains("Unexpected end of expression: a +"), "{found:?}");
        assert_eq!((found[0].1.as_str(), found[0].2), ("a +", 29));
        assert_eq!(found[1], ev("onclick", "click", r#"[attr.onclick]="x""#, 5));
    }
}

/// Errors of a template parsed with selectorless syntax (`@Dir(...)`, `<MyComp>`),
/// as `(message, labelled text)`.
fn selectorless_errors(
    html: &str,
    angular_version: Option<AngularVersion>,
) -> Vec<(String, String)> {
    let allocator = Allocator::default();
    let html_result = HtmlParser::with_selectorless(&allocator, html, "test.html").parse();
    let options = R3Options { angular_version, ..Default::default() };
    let r3_result = HtmlToR3Transform::new(&allocator, html, options).transform(&html_result.nodes);
    r3_result
        .errors
        .iter()
        .map(|e| {
            (
                e.msg.clone(),
                html[e.span.start.offset as usize..e.span.end.offset as usize].to_string(),
            )
        })
        .collect()
}

/// Selectorless components and directives, checked against 22.2.7 (selectorless
/// is gone from 22.3; the same in 20.3.20 and 21.2.13) and 20.3.19 with
/// `enableSelectorless`.
#[test]
fn selectorless_components_and_directives() {
    const NOT_SUPPORTED: &str = "Binding is not supported in a directive context";
    let ev = |name: &str, event: &str, text: &str| {
        let (msg, text, _) = ev(name, event, text, 0);
        (msg, text)
    };
    let ns = |text: &str| (NOT_SUPPORTED.to_string(), text.to_string());
    let cases: Vec<(&str, Vec<(String, String)>, Vec<(String, String)>)> = vec![
        (
            r#"<div @Dir([attr.onclick]="x")></div>"#,
            vec![ev("onclick", "click", r#"[attr.onclick]="x""#), ns(r#"[attr.onclick]="x""#)],
            vec![ns(r#"[attr.onclick]="x""#)],
        ),
        (
            r#"<div @Dir(bind-attr.onclick="x")></div>"#,
            vec![
                ev("onclick", "click", r#"bind-attr.onclick="x""#),
                ns(r#"bind-attr.onclick="x""#),
            ],
            vec![ns(r#"bind-attr.onclick="x""#)],
        ),
        (r#"<div @Dir([onclick]="x")></div>"#, vec![], vec![]),
        (
            r#"<div @Dir([attr.title]="x")></div>"#,
            vec![ns(r#"[attr.title]="x""#)],
            vec![ns(r#"[attr.title]="x""#)],
        ),
        (
            r#"<MyComp [attr.onclick]="x"/>"#,
            vec![ev("onclick", "click", r#"[attr.onclick]="x""#)],
            vec![],
        ),
        (
            r#"<MyComp *attr.onclick="x"/>"#,
            vec![ev("onclick", "click", r#"attr.onclick="x"#)],
            vec![],
        ),
        (
            r#"<MyComp [attr.onclick]="x"><b [attr.onload]="y"></b></MyComp>"#,
            vec![
                ev("onload", "load", r#"[attr.onload]="y""#),
                ev("onclick", "click", r#"[attr.onclick]="x""#),
            ],
            vec![],
        ),
        // `extractDirectives` runs before the children are visited, and
        // `categorizePropertyAttributes` after them; the "not supported" errors of
        // Angular's transformer come after those of its binding parser.
        (
            r#"<div [attr.onfoo]="y" @Dir([attr.onclick]="x")><b [attr.onbar]="z"></b></div>"#,
            vec![
                ev("onclick", "click", r#"[attr.onclick]="x""#),
                ev("onbar", "bar", r#"[attr.onbar]="z""#),
                ev("onfoo", "foo", r#"[attr.onfoo]="y""#),
                ns(r#"[attr.onclick]="x""#),
            ],
            vec![ns(r#"[attr.onclick]="x""#)],
        ),
        (
            r#"<MyComp [attr.onclick]="x" @Dir([attr.onfoo]="y")><b [attr.onbar]="z"></b></MyComp>"#,
            vec![
                ev("onfoo", "foo", r#"[attr.onfoo]="y""#),
                ev("onbar", "bar", r#"[attr.onbar]="z""#),
                ev("onclick", "click", r#"[attr.onclick]="x""#),
                ns(r#"[attr.onfoo]="y""#),
            ],
            vec![ns(r#"[attr.onfoo]="y""#)],
        ),
        (
            r#"<div @Dir([attr.onclick]="x" [attr.onfoo]="y") @Other([attr.onq]="q")><b [attr.onbar]="z"></b></div>"#,
            vec![
                ev("onclick", "click", r#"[attr.onclick]="x""#),
                ev("onfoo", "foo", r#"[attr.onfoo]="y""#),
                ev("onq", "q", r#"[attr.onq]="q""#),
                ev("onbar", "bar", r#"[attr.onbar]="z""#),
                ns(r#"[attr.onclick]="x""#),
                ns(r#"[attr.onfoo]="y""#),
                ns(r#"[attr.onq]="q""#),
            ],
            vec![ns(r#"[attr.onclick]="x""#), ns(r#"[attr.onfoo]="y""#), ns(r#"[attr.onq]="q""#)],
        ),
        (
            r#"<MyComp ngNonBindable @Dir([attr.onfoo]="y")><b [attr.onbar]="z"></b></MyComp>"#,
            vec![ev("onfoo", "foo", r#"[attr.onfoo]="y""#), ns(r#"[attr.onfoo]="y""#)],
            vec![ns(r#"[attr.onfoo]="y""#)],
        ),
    ];
    for (html, stage1, before) in cases {
        assert_eq!(selectorless_errors(html, version("22.2.7")), stage1, "{html}");
        assert_eq!(selectorless_errors(html, version("20.3.19")), before, "{html}");
    }
}

/// Inside ngNonBindable, Angular's `NonBindableVisitor` builds elements with no
/// directives, so a nested directive's event attribute is not checked.
#[test]
fn selectorless_directive_inside_non_bindable_is_not_checked() {
    for html in [
        r#"<div ngNonBindable><span @Dir(attr.onclick="{{x}}")></span></div>"#,
        r#"<div ngNonBindable><span @Dir([attr.onclick]="x")></span></div>"#,
        r#"<div ngNonBindable><MyComp @Dir(bind-attr.onclick="x")/></div>"#,
    ] {
        for v in ["22.2.7", "20.3.20"] {
            let errors = selectorless_errors(html, version(v));
            assert!(
                !errors.iter().any(|e| e.0.contains("disallowed for security reasons")),
                "{html} {v}: {errors:?}"
            );
        }
    }
}

/// A selectorless directive's attribute with an interpolation is a bound property
/// (`parsePropertyInterpolation`), so its name is checked (22.2.7, 21.2.13 and
/// 20.3.20 with `enableSelectorless`; 20.3.19 has no check). Only the event attribute
/// errors are compared here: Angular also reports "Binding is not supported in a
/// directive context" for an interpolation, which oxc does not.
#[test]
fn selectorless_directive_interpolations() {
    let event_errors = |html: &str, v: &str| -> Vec<(String, String)> {
        selectorless_errors(html, version(v))
            .into_iter()
            .filter(|(msg, _)| msg.starts_with("Binding to event attribute"))
            .collect()
    };
    let ev = |name: &str, event: &str, text: &str| {
        let (msg, text, _) = ev(name, event, text, 0);
        (msg, text)
    };
    let cases: Vec<(&str, Vec<(String, String)>)> = vec![
        (
            r#"<div @Dir(attr.onclick="{{x}}")></div>"#,
            vec![ev("onclick", "click", r#"attr.onclick="{{x}}""#)],
        ),
        (
            r#"<div @Dir(attr.onclick="a{{x}}")></div>"#,
            vec![ev("onclick", "click", r#"attr.onclick="a{{x}}""#)],
        ),
        (
            r#"<MyComp @Dir(attr.onclick="{{x}}")/>"#,
            vec![ev("onclick", "click", r#"attr.onclick="{{x}}""#)],
        ),
        (r#"<div @Dir(attr.onclick="x")></div>"#, vec![]),
        (r#"<div @Dir(attr.onclick="{{x")></div>"#, vec![]),
        (r#"<div @Dir(onclick="{{x}}")></div>"#, vec![]),
        (r#"<div @Dir(attr.title="{{x}}")></div>"#, vec![]),
        (
            r#"<div @Dir(attr.onclick="{{x}}")><b [attr.onbar]="z"></b></div>"#,
            vec![
                ev("onclick", "click", r#"attr.onclick="{{x}}""#),
                ev("onbar", "bar", r#"[attr.onbar]="z""#),
            ],
        ),
        (
            r#"<div [attr.onfoo]="y" @Dir(attr.onclick="{{x}}" [attr.onq]="q")></div>"#,
            vec![
                ev("onclick", "click", r#"attr.onclick="{{x}}""#),
                ev("onq", "q", r#"[attr.onq]="q""#),
                ev("onfoo", "foo", r#"[attr.onfoo]="y""#),
            ],
        ),
    ];
    for (html, expected) in cases {
        for v in ["22.2.7", "21.2.13", "20.3.20"] {
            assert_eq!(event_errors(html, v), expected, "{html} at {v}");
        }
        assert_eq!(event_errors(html, "20.3.19"), vec![], "{html} at 20.3.19");
    }
}

/// A template binding is reported at Angular's `binding.sourceSpan`: up to the next
/// token after the value and its `;` / `,`, or to the end of the last token
/// (22.3.0, 22.2.7 and 20.3.20).
#[test]
fn template_binding_spans() {
    let onclick = |text: &str, start| ev("onclick", "click", text, start);
    let foo = |text: &str, start| ev("onclickFoo", "clickFoo", text, start);
    let cases = [
        (
            r#"<div *attr.onclick="x ; foo: y"></div>"#,
            vec![onclick(r#"attr.onclick="x ; "#, 6), foo("foo: y", 24)],
        ),
        (
            r#"<div *attr.onclick="x as y; foo: z"></div>"#,
            vec![onclick(r#"attr.onclick="x "#, 6), foo("foo: z", 28)],
        ),
        (r#"<div *attr.onclick="x "></div>"#, vec![onclick(r#"attr.onclick="x"#, 6)]),
        (r#"<div *attr.onclick=" x"></div>"#, vec![onclick(r#"attr.onclick=" x"#, 6)]),
        (
            r#"<div *attr.onclick="x, foo: y"></div>"#,
            vec![onclick(r#"attr.onclick="x, "#, 6), foo("foo: y", 23)],
        ),
        (
            r#"<div *attr.onclick="x;foo:y;"></div>"#,
            vec![onclick(r#"attr.onclick="x;"#, 6), foo("foo:y;", 22)],
        ),
        (r#"<div *attr.onclick=x></div>"#, vec![onclick("attr.onclick=x", 6)]),
        (r#"<div *attr.onclick="x;  "></div>"#, vec![onclick(r#"attr.onclick="x;"#, 6)]),
        (
            "<div *attr.onclick=\"x\n; foo: y\"></div>",
            vec![onclick("attr.onclick=\"x\n; ", 6), foo("foo: y", 24)],
        ),
        // The tokens are those of the decoded value, at the value's start plus their
        // index in it, so an entity moves the end away from the token in the source.
        (
            r#"<div *attr.onclick="a &amp;&amp; b; foo: y"></div>"#,
            vec![onclick(r#"attr.onclick="a &amp;&"#, 6), foo("amp; b", 28)],
        ),
        (
            r#"<div *attr.onclick="x;&#32;foo: y"></div>"#,
            vec![onclick(r#"attr.onclick="x;&"#, 6), foo("#32;fo", 23)],
        ),
        (
            r#"<div *attr.onclick="x&#59; foo: y"></div>"#,
            vec![onclick(r#"attr.onclick="x&#"#, 6), foo("59; fo", 23)],
        ),
        (
            r#"<div *attr.onclick="x; foo: y &amp;&amp; z"></div>"#,
            vec![onclick(r#"attr.onclick="x; "#, 6), foo("foo: y &amp", 23)],
        ),
        (
            r#"<div *attr.onclick="'&lt;' ; foo: y"></div>"#,
            vec![onclick(r#"attr.onclick="'&lt;'"#, 6), foo(" ; foo", 26)],
        ),
        // The index counts UTF-16 units, as Angular's does; the start offsets here are
        // in bytes (Angular's count UTF-16 units: 28 and 26 for the last two).
        (
            r#"<div *attr.onclick="'&nbsp;' ; foo: y"></div>"#,
            vec![onclick(r#"attr.onclick="'&nbsp"#, 6), foo(";' ; f", 26)],
        ),
        (
            r#"<div *attr.onclick="x &nbsp; ; foo: y"></div>"#,
            vec![onclick(r#"attr.onclick="x &nbs"#, 6), foo("p; ; f", 26)],
        ),
        (
            r#"<div *attr.onclick="x; foo: '&lt;€'"></div>"#,
            vec![onclick(r#"attr.onclick="x; "#, 6), foo("foo: '&lt", 23)],
        ),
        (
            r#"<div *attr.onclick="x; foo: '€&lt;'"></div>"#,
            vec![onclick(r#"attr.onclick="x; "#, 6), foo("foo: '€&l", 23)],
        ),
        (
            r#"<div *attr.onclick="a &lt; b; foo: '😀😀'"></div>"#,
            vec![onclick(r#"attr.onclick="a &lt; "#, 6), foo("b; foo: '😀", 27)],
        ),
        (
            r#"<div *attr.onclick="'😀&lt;' ; foo: y"></div>"#,
            vec![onclick(r#"attr.onclick="'😀&lt;'"#, 6), foo(" ; foo", 30)],
        ),
        (
            r#"<div *attr.onclick="'é' ; foo: y"></div>"#,
            vec![onclick(r#"attr.onclick="'é' ; "#, 6), foo("foo: y", 27)],
        ),
        // Angular's offset falls between the two UTF-16 units of 😀 (the labels are
        // "attr.onclick=\"'&lt;\u{d83d}" and "\u{de00}';fo"); here it stops before 😀.
        (
            r#"<div *attr.onclick="'&lt;😀';foo:y"></div>"#,
            vec![onclick(r#"attr.onclick="'&lt;"#, 6), foo("😀';fo", 25)],
        ),
    ];
    for v in [None, version("22.2.7"), version("20.3.20")] {
        for (template, expected) in &cases {
            assert_eq!(&errors(template, v), expected, "{template} at {v:?}");
        }
    }
}

/// `i18n-attr.onclick` only adds i18n metadata: the interpolated attribute is still
/// rejected (22.3.0, 22.2.7, 20.3.20).
#[test]
fn i18n_metadata_does_not_hide_the_binding() {
    for v in [None, version("22.2.7"), version("20.3.20")] {
        assert_eq!(
            errors(r#"<div i18n-attr.onclick attr.onclick="{{x}}"></div>"#, v),
            [ev("onclick", "click", r#"attr.onclick="{{x}}""#, 23)],
            "{v:?}"
        );
    }
}
