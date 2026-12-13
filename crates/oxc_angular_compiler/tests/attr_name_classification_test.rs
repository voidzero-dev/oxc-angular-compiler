//! How a template attribute is classified: its name (a `data-` prefix) and its
//! value (an interpolation written with HTML entities).
//!
//! Every expectation is what the published `@angular/compiler` packages produce
//! (JIT `compileComponent` for the code, `parseTemplate` for the R3 AST and errors):
//!
//! - `data-` prefix: up to 21.x, `normalizeAttributeName` drops a case-insensitive
//!   `data-` before the binding syntax is read (21.2.0, 21.2.13 and 21.2.27), so
//!   `data-[title]="x"` is `[title]="x"`. 22.0.0-next.0 removed it: from then on
//!   `data-[title]` is a plain attribute.
//! - Encoded interpolation: the interpolation is found in the decoded value, so
//!   `title="&#123;&#123;x&#125;&#125;"` binds `title` (same in 20.3.19, 20.3.20,
//!   21.2.0, 21.2.13 and 22.3.0).

use oxc_allocator::Allocator;
use oxc_angular_compiler::ast::r3::{
    R3BoundAttribute, R3BoundEvent, R3Directive, R3Reference, R3TemplateAttr, R3TextAttribute,
    R3Variable,
};
use oxc_angular_compiler::parser::html::HtmlParser;
use oxc_angular_compiler::transform::html_to_r3::{
    HtmlToR3Transform, TransformOptions as R3Options,
};
use oxc_angular_compiler::{AngularVersion, R3Node, TransformOptions, transform_angular_file};

const PREFIX: &str =
    "import { Component } from '@angular/core';\n@Component({ selector: 'x-cut', template: `";

fn version(v: &str) -> Option<AngularVersion> {
    Some(AngularVersion::parse(v).expect("version"))
}

/// `(message, labelled text, start offset in the template)`.
type Error = (String, String, usize);

/// Compiles `template` in a component (no imports, so DOM-only instructions);
/// returns its errors and the emitted code.
fn compile(template: &str, angular_version: Option<AngularVersion>) -> (Vec<Error>, String) {
    let source =
        format!("{PREFIX}{template}` }})\nexport class Cut {{ x = 1; y = 2; c = true; }}\n");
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

/// The error messages of `template`. Angular's pipeline throws these as plain
/// errors, with no span, so oxc reports them without a label too.
fn pipeline_errors(template: &str, angular_version: Option<AngularVersion>) -> Vec<String> {
    let source =
        format!("{PREFIX}{template}` }})\nexport class Cut {{ x = 1; y = 2; c = true; }}\n");
    let allocator = Allocator::default();
    let options = TransformOptions { angular_version, ..Default::default() };
    let result = transform_angular_file(&allocator, "/x/cut.ts", &source, Some(&options), None);
    result.diagnostics.iter().map(|d| d.message.to_string()).collect()
}

/// Asserts that `template` compiles without errors to code with every `want`
/// and none of `not`.
fn assert_code(template: &str, v: Option<AngularVersion>, want: &[&str], not: &[&str]) {
    let (errors, code) = compile(template, v);
    assert!(errors.is_empty(), "{template} ({v:?}): unexpected errors {errors:?}");
    // The emitter wraps long lines; join them back.
    let code = code.lines().map(str::trim_start).collect::<Vec<_>>().join("");
    for w in want {
        assert!(code.contains(w), "{template} ({v:?}): missing `{w}` in\n{code}");
    }
    for n in not {
        assert!(!code.contains(n), "{template} ({v:?}): unexpected `{n}` in\n{code}");
    }
}

fn err(msg: &str, text: &str, start: usize) -> Error {
    (msg.to_string(), text.to_string(), start)
}

fn onclick(text: &str, start: usize) -> Error {
    err(
        "Binding to event attribute 'onclick' is disallowed for security reasons, please use (click)=...",
        text,
        start,
    )
}

// ---------------------------------------------------------------------------
// `data-` prefix: generated code
// ---------------------------------------------------------------------------

/// The versions that strip `data-`, and the ones that do not.
const STRIPS: &[&str] = &["21.2.0", "21.2.27", "20.3.36"];
const KEEPS: &[&str] = &["22.0.0-next.0", "22.0.0", "22.3.0"];

fn keeps() -> Vec<Option<AngularVersion>> {
    KEEPS.iter().map(|v| version(v)).chain([None]).collect()
}

/// `(template, code before 22, code from 22.0.0-next.0)`.
const DATA_CASES: &[(&str, &[&str], &[&str])] = &[
    (
        r#"<div data-bind-title="x"></div>"#,
        &[r#"("title",ctx.x)"#],
        &[r#"["data-bind-title","x"]"#],
    ),
    (r#"<div data-[title]="x"></div>"#, &[r#"("title",ctx.x)"#], &[r#"["data-[title]","x"]"#]),
    (r#"<div DATA-[title]="x"></div>"#, &[r#"("title",ctx.x)"#], &[r#"["DATA-[title]","x"]"#]),
    (
        r#"<div data-(click)="c = !c"></div>"#,
        &[r#"ɵɵdomListener("click","#],
        &[r#"["data-(click)","c = !c"]"#],
    ),
    (
        r#"<div data-on-click="c = !c"></div>"#,
        &[r#"ɵɵdomListener("click","#],
        &[r#"["data-on-click","c = !c"]"#],
    ),
    (
        r#"<div data-[(v)]="x"></div>"#,
        &[r#"ɵɵtwoWayListener("vChange","#, r#"ɵɵtwoWayProperty("v",ctx.x)"#],
        &[r#"["data-[(v)]","x"]"#],
    ),
    (
        r#"<div data-bindon-v="x"></div>"#,
        &[r#"ɵɵtwoWayListener("vChange","#, r#"ɵɵtwoWayProperty("v",ctx.x)"#],
        &[r#"["data-bindon-v","x"]"#],
    ),
    (r#"<div data-#r></div>{{r}}"#, &[r#"["r",""]"#, "ɵɵreference(1)"], &[r#"["data-#r",""]"#]),
    (
        r#"<div data-ref-r></div>{{r}}"#,
        &[r#"["r",""]"#, "ɵɵreference(1)"],
        &[r#"["data-ref-r",""]"#],
    ),
    (
        r#"<div data-*ngIf="x"></div>"#,
        &["ɵɵdomTemplate(0,", r#"[4,"ngIf"]"#, r#"("ngIf",ctx.x)"#],
        &[r#"["data-*ngIf","x"]"#],
    ),
    (
        r#"<ng-template data-let-v="y">{{v}}</ng-template>"#,
        &["const v_r1 = ctx.y;"],
        &[r#"["data-let-v","y"]"#],
    ),
    (
        r#"<div data-title="{{x}}"></div>"#,
        &[r#"ɵɵdomProperty("title",i0.ɵɵinterpolate(ctx.x))"#],
        &[r#"ɵɵdomProperty("data-title",i0.ɵɵinterpolate(ctx.x))"#],
    ),
    (r#"<div data-[class.a]="x"></div>"#, &[r#"ɵɵclassProp("a",ctx.x)"#], &[r#""data-[class.a]""#]),
    (r#"<div data-@fade></div>"#, &[r#"ɵɵproperty("@fade",undefined)"#], &[r#""data-@fade""#]),
    (r#"<div data-[@fade]="x"></div>"#, &[r#"ɵɵproperty("@fade",ctx.x)"#], &[r#""data-[@fade]""#]),
    (
        r#"<div data-="{{x}}"></div>"#,
        &[r#"ɵɵdomProperty("",i0.ɵɵinterpolate(ctx.x))"#],
        &[r#"ɵɵdomProperty("data-",i0.ɵɵinterpolate(ctx.x))"#],
    ),
];

#[test]
fn data_prefix_is_stripped_before_22() {
    for (template, before, _) in DATA_CASES {
        for v in STRIPS {
            assert_code(template, version(v), before, &[]);
        }
    }
}

#[test]
fn data_prefix_is_kept_from_22_0_0_next_0() {
    for (template, _, after) in DATA_CASES {
        for v in keeps() {
            assert_code(template, v, after, &[]);
        }
    }
}

/// Only the binding syntax is read without `data-`: a text attribute keeps its
/// name, `data-i18n*` is no i18n marker, and an i18n marker names the raw name.
#[test]
fn data_prefix_leaves_text_attributes_and_i18n_markers() {
    let all = STRIPS.iter().map(|v| version(v)).chain(keeps());
    for v in all {
        assert_code(r#"<div data-title="a"></div>"#, v, &[r#"["data-title","a"]"#], &[]);
        assert_code(
            r#"<div data-i18n-title="m" title="t"></div>"#,
            v,
            &[r#"["data-i18n-title","m","title","t"]"#],
            &["$localize"],
        );
        assert_code(r#"<div data-i18n="m"></div>"#, v, &[r#"["data-i18n","m"]"#], &["$localize"]);
        assert_code(
            r#"<div i18n-data-title="m" data-title="t"></div>"#,
            v,
            &[r#"["data-title",i18n_0]"#, "$localize `:m:t`"],
            &[],
        );
        assert_code(
            r#"<div data-ngNonBindable>{{x}}</div>"#,
            v,
            &[r#"["data-ngNonBindable",""]"#, "ɵɵtextInterpolate(ctx.x)"],
            &["ɵɵdisableBindings"],
        );
        assert_code(
            r#"<div ngNonBindable><span data-[title]="x"></span></div>"#,
            v,
            &[r#"["data-[title]","x"]"#, "ɵɵdisableBindings"],
            &[],
        );
        assert_code(
            r#"<div data-data-[title]="x"></div>"#,
            v,
            &[r#"["data-data-[title]","x"]"#],
            &["ɵɵdomProperty"],
        );
    }
}

/// Before 22 the i18n meta of `data-x` is keyed by the raw name and looked up by
/// the bound name, so a bound `data-title` loses it.
#[test]
fn data_prefix_binding_drops_its_raw_name_i18n_meta() {
    for v in STRIPS {
        assert_code(
            r#"<div data-title="{{x}}" i18n-data-title="m"></div>"#,
            version(v),
            &[r#"ɵɵdomProperty("title",i0.ɵɵinterpolate(ctx.x))"#],
            &["$localize", "ɵɵi18nAttributes"],
        );
        assert_code(
            r#"<div data-[title]="x" i18n-data-[title]="m"></div>"#,
            version(v),
            &[r#"ɵɵdomProperty("title",ctx.x)"#],
            &["$localize"],
        );
    }
    for v in keeps() {
        assert_code(
            r#"<div data-title="{{x}}" i18n-data-title="m"></div>"#,
            v,
            &["ɵɵi18nAttributes(1,0)", "ɵɵi18nExp(ctx.x)", r#"[6,"data-title"]"#],
            &[],
        );
        assert_code(
            r#"<div data-[title]="x" i18n-data-[title]="m"></div>"#,
            v,
            &[r#"["data-[title]",i18n_0]"#, "$localize `:m:x`"],
            &[],
        );
    }
}

// ---------------------------------------------------------------------------
// `data-` prefix: errors
// ---------------------------------------------------------------------------

#[test]
fn data_prefix_bindings_report_like_their_bare_form() {
    // 21.2.13 / 20.3.20 add the event attribute check; 21.2.12 / 20.3.19 have none.
    let event_attr = [
        (r#"<div data-[attr.onclick]="x"></div>"#, onclick(r#"data-[attr.onclick]="x""#, 5)),
        (
            r#"<div DATA-bind-attr.on="x"></div>"#,
            err(
                "Binding to event attribute 'on' is disallowed for security reasons, please use ()=...",
                r#"DATA-bind-attr.on="x""#,
                5,
            ),
        ),
        (r#"<div data-attr.onclick="{{x}}"></div>"#, onclick(r#"data-attr.onclick="{{x}}""#, 5)),
        // The template key span starts 1 past the attribute (`absoluteKeyOffset`).
        (r#"<div data-*attr.onclick="x"></div>"#, onclick(r#"ata-*attr.onclick="x"#, 6)),
    ];
    for (template, error) in &event_attr {
        for v in ["21.2.13", "21.2.27", "20.3.20"] {
            assert_eq!(compile(template, version(v)).0, vec![error.clone()], "{template} {v}");
        }
        for v in ["21.2.12", "21.2.0", "20.3.19"] {
            assert_eq!(compile(template, version(v)).0, vec![], "{template} {v}");
        }
        for v in keeps() {
            assert_eq!(compile(template, v).0, vec![], "{template} {v:?}");
        }
    }
    assert_code(
        r#"<div data-[attr.onclick]="x"></div>"#,
        version("21.2.0"),
        &[r#"ɵɵattribute("onclick",ctx.x)"#],
        &[],
    );

    let others = [
        (
            r#"<div data-let-v="y"></div>"#,
            err(r#""let-" is only supported on ng-template elements."#, r#"data-let-v="y""#, 5),
        ),
        (
            r#"<div data-bind-="x"></div>"#,
            err("Property name is missing in binding", r#"data-bind-="x""#, 5),
        ),
    ];
    for (template, error) in &others {
        for v in STRIPS {
            assert_eq!(compile(template, version(v)).0, vec![error.clone()], "{template} {v}");
        }
        for v in keeps() {
            assert_eq!(compile(template, v).0, vec![], "{template} {v:?}");
        }
    }
}

// ---------------------------------------------------------------------------
// `data-` prefix: R3 AST, key spans and selectorless directives
// ---------------------------------------------------------------------------

fn span(s: oxc_span::Span) -> String {
    format!("{}-{}", s.start, s.end)
}

fn text_attr(a: &R3TextAttribute<'_>) -> String {
    let key = a.key_span.map_or("-".to_string(), span);
    let i18n = if a.i18n.is_some() { " i18n" } else { "" };
    format!("T:{}={:?} key={key}{i18n}", a.name, a.value.as_str())
}

fn input(a: &R3BoundAttribute<'_>) -> String {
    format!("I:{}(t{}) key={}", a.name, a.binding_type as u8, span(a.key_span))
}

fn output(a: &R3BoundEvent<'_>) -> String {
    format!("O:{} key={}", a.name, span(a.key_span))
}

fn reference(a: &R3Reference<'_>) -> String {
    format!("R:{} key={}", a.name, span(a.key_span))
}

fn variable(a: &R3Variable<'_>) -> String {
    format!("V:{}={} key={}", a.name, a.value, span(a.key_span))
}

fn directive(d: &R3Directive<'_>) -> String {
    let mut parts: Vec<String> = d.attributes.iter().map(text_attr).collect();
    parts.extend(d.inputs.iter().map(input));
    parts.extend(d.outputs.iter().map(output));
    parts.extend(d.references.iter().map(reference));
    format!("D:{}[{}]", d.name, parts.join("; "))
}

/// The same summary as a `parseTemplate` dump: attributes, inputs, outputs,
/// references, variables, template attributes, directives.
fn dump(nodes: &[R3Node<'_>], depth: usize, out: &mut Vec<String>) {
    for node in nodes {
        let (head, mut parts, children): (String, Vec<String>, &[R3Node<'_>]) = match node {
            R3Node::Element(e) => {
                let mut parts: Vec<String> = e.attributes.iter().map(text_attr).collect();
                parts.extend(e.inputs.iter().map(input));
                parts.extend(e.outputs.iter().map(output));
                parts.extend(e.references.iter().map(reference));
                parts.extend(e.directives.iter().map(directive));
                (format!("Element {}", e.name), parts, &e.children)
            }
            R3Node::Component(c) => {
                let mut parts: Vec<String> = c.attributes.iter().map(text_attr).collect();
                parts.extend(c.inputs.iter().map(input));
                parts.extend(c.outputs.iter().map(output));
                parts.extend(c.references.iter().map(reference));
                parts.extend(c.directives.iter().map(directive));
                (format!("Component {}", c.component_name), parts, &c.children)
            }
            R3Node::Template(t) => {
                let mut parts: Vec<String> = t.attributes.iter().map(text_attr).collect();
                parts.extend(t.inputs.iter().map(input));
                parts.extend(t.outputs.iter().map(output));
                parts.extend(t.references.iter().map(reference));
                parts.extend(t.variables.iter().map(variable));
                parts.extend(t.template_attrs.iter().map(|a| match a {
                    R3TemplateAttr::Bound(b) => format!("TA:{} key={}", b.name, span(b.key_span)),
                    R3TemplateAttr::Text(t) => {
                        format!("TA:{} key={}", t.name, t.key_span.map_or("-".into(), span))
                    }
                }));
                parts.extend(t.directives.iter().map(directive));
                ("Template".to_string(), parts, &t.children)
            }
            _ => continue,
        };
        parts.retain(|p| !p.is_empty());
        out.push(format!("{}{head} {}", "  ".repeat(depth), parts.join("; ")).trim_end().into());
        dump(children, depth + 1, out);
    }
}

/// The R3 summary and errors (`message @ text`) of a selectorless template.
fn r3(html: &str, v: &str) -> (Vec<String>, Vec<String>) {
    let allocator = Allocator::default();
    let html_result = HtmlParser::with_selectorless(&allocator, html, "test.html").parse();
    let options = R3Options { angular_version: version(v), ..Default::default() };
    let result = HtmlToR3Transform::new(&allocator, html, options).transform(&html_result.nodes);
    let mut out = Vec::new();
    dump(&result.nodes, 0, &mut out);
    let errors = result
        .errors
        .iter()
        .map(|e| {
            let text = &html[e.span.start.offset as usize..e.span.end.offset as usize];
            format!("{} @ {text}", e.msg)
        })
        .collect();
    (out, errors)
}

/// `(template, summary on 21.2.0 and 21.2.13, summary on 22.0.0-next.0)`, from
/// `parseTemplate(..., {enableSelectorless: true})`.
const R3_CASES: &[(&str, &[&str], &[&str])] = &[
    (
        r#"<div data-[title]="x"></div>"#,
        &["Element div I:title(t0) key=11-16"],
        &[r#"Element div T:data-[title]="x" key=5-17"#],
    ),
    (
        r#"<div data-bind-title="x"></div>"#,
        &["Element div I:title(t0) key=15-20"],
        &[r#"Element div T:data-bind-title="x" key=5-20"#],
    ),
    (
        r#"<div DATA-(click)="f()"></div>"#,
        &["Element div O:click key=11-16"],
        &[r#"Element div T:DATA-(click)="f()" key=5-17"#],
    ),
    (
        r#"<div data-on-click="f()"></div>"#,
        &["Element div O:click key=13-18"],
        &[r#"Element div T:data-on-click="f()" key=5-18"#],
    ),
    (
        r#"<div data-[(v)]="x"></div>"#,
        &["Element div I:v(t5) key=12-13; O:vChange key=12-13"],
        &[r#"Element div T:data-[(v)]="x" key=5-15"#],
    ),
    (
        r#"<div data-bindon-v="x"></div>"#,
        &["Element div I:v(t5) key=17-18; O:vChange key=17-18"],
        &[r#"Element div T:data-bindon-v="x" key=5-18"#],
    ),
    (
        r#"<div data-#r></div>"#,
        &["Element div R:r key=11-12"],
        &[r#"Element div T:data-#r="" key=5-12"#],
    ),
    (
        r#"<div data-ref-r></div>"#,
        &["Element div R:r key=14-15"],
        &[r#"Element div T:data-ref-r="" key=5-15"#],
    ),
    (
        r#"<div data-@fade></div>"#,
        &["Element div I:fade(t4) key=11-15"],
        &[r#"Element div T:data-@fade="" key=5-15"#],
    ),
    (
        r#"<div data-[@fade]="x"></div>"#,
        &["Element div I:fade(t4) key=12-16"],
        &[r#"Element div T:data-[@fade]="x" key=5-17"#],
    ),
    (
        r#"<div data-title="{{x}}"></div>"#,
        &["Element div I:title(t0) key=10-15"],
        &["Element div I:data-title(t0) key=5-15"],
    ),
    (
        r#"<div data-*ngIf="x"></div>"#,
        &["Template TA:ngIf key=6-10", "  Element div"],
        &[r#"Element div T:data-*ngIf="x" key=5-15"#],
    ),
    (
        r#"<div data-*ngFor="let a of b"></div>"#,
        &[
            "Template V:a=$implicit key=22-23; TA:ngFor key=6-11; TA:ngForOf key=24-26",
            "  Element div",
        ],
        &[r#"Element div T:data-*ngFor="let a of b" key=5-16"#],
    ),
    (
        r#"<ng-template data-let-x="y"></ng-template>"#,
        &["Template V:x=y key=22-23"],
        &[r#"Template T:data-let-x="y" key=13-23"#],
    ),
    (
        r#"<div i18n-data-title="m" data-title="t"></div>"#,
        &[r#"Element div T:data-title="t" key=25-35 i18n"#],
        &[r#"Element div T:data-title="t" key=25-35 i18n"#],
    ),
    (
        r#"<Cmp data-[x]="y" data-#r/>"#,
        &["Component Cmp I:x(t0) key=11-12; R:r key=24-25"],
        &[r#"Component Cmp T:data-[x]="y" key=5-13; T:data-#r="" key=18-25"#],
    ),
    (
        r#"<div @Dir(data-[x]="y")></div>"#,
        &["Element div D:Dir[I:x(t0) key=16-17]"],
        &[r#"Element div D:Dir[T:data-[x]="y" key=10-18]"#],
    ),
    (
        r#"<div @Dir(data-#r)></div>"#,
        &["Element div D:Dir[R:r key=16-17]"],
        &[r#"Element div D:Dir[T:data-#r="" key=10-17]"#],
    ),
    (
        r#"<div @Dir(data-ref-r)></div>"#,
        &["Element div D:Dir[R:r key=19-20]"],
        &[r#"Element div D:Dir[T:data-ref-r="" key=10-20]"#],
    ),
    (
        r#"<div @Dir(data-*ngIf="y")></div>"#,
        &["Element div D:Dir[]"],
        &[r#"Element div D:Dir[T:data-*ngIf="y" key=10-20]"#],
    ),
    (
        r#"<div @Dir(data-bind-x="y" data-on-e="f()" data-[(t)]="z")></div>"#,
        &[
            "Element div D:Dir[I:x(t0) key=20-21; I:t(t5) key=49-50; O:e key=34-35; O:tChange key=49-50]",
        ],
        &[
            r#"Element div D:Dir[T:data-bind-x="y" key=10-21; T:data-on-e="f()" key=26-35; T:data-[(t)]="z" key=42-52]"#,
        ],
    ),
    (
        r#"<div @Dir(data-i18n-x="m")></div>"#,
        &[r#"Element div D:Dir[T:data-i18n-x="m" key=10-21]"#],
        &[r#"Element div D:Dir[T:data-i18n-x="m" key=10-21]"#],
    ),
];

#[test]
fn data_prefix_r3_ast_and_key_spans() {
    for (template, before, after) in R3_CASES {
        for v in ["21.2.0", "21.2.13"] {
            let (nodes, errors) = r3(template, v);
            assert_eq!(errors, Vec::<String>::new(), "{template} {v}");
            assert_eq!(nodes, *before, "{template} {v}");
        }
        let (nodes, errors) = r3(template, "22.0.0-next.0");
        assert_eq!(errors, Vec::<String>::new(), "{template} 22.0.0-next.0");
        assert_eq!(nodes, *after, "{template} 22.0.0-next.0");
    }
}

#[test]
fn data_prefix_selectorless_directive_errors() {
    let not_supported = "Binding is not supported in a directive context";
    let event = "Binding to event attribute 'onclick' is disallowed for security reasons, please use (click)=...";
    let t = r#"<div @Dir(data-[attr.onclick]="x")></div>"#;
    let text = r#"data-[attr.onclick]="x""#;
    assert_eq!(
        r3(t, "21.2.0"),
        (vec!["Element div".into()], vec![format!("{not_supported} @ {text}")])
    );
    assert_eq!(
        r3(t, "21.2.13"),
        (
            vec!["Element div".into()],
            vec![format!("{event} @ {text}"), format!("{not_supported} @ {text}")]
        )
    );
    assert_eq!(
        r3(t, "22.0.0-next.0"),
        (vec![format!(r#"Element div D:Dir[T:{text} key=10-29]"#)], vec![])
    );

    // `data-*x` is parsed as an inline template, then dropped: only its errors
    // are left (21.2.0 and 21.2.27 `parseTemplate`).
    let multiple = "Can't have multiple template bindings on one element. Use only one attribute prefixed with *";
    let cases: &[(&str, &[&str])] = &[
        (
            r#"<div @Dir(data-*ngIf="x +")></div>"#,
            &[
                r#"Unexpected end of expression: x + at the end of the expression [x +] @ data-*ngIf="x +""#,
            ],
        ),
        (r#"<div @Dir(data-*ngIf="y" data-*ngIf="z")></div>"#, &[r#"{multiple} @ data-*ngIf="z""#]),
        (
            r#"<div @Dir(data-*ngIf="y" data-*ngFor="let a of b")></div>"#,
            &[r#"{multiple} @ data-*ngFor="let a of b""#],
        ),
        (r#"<div @Dir(data-*ngIf="y") @Dir2(data-*ngIf="z")></div>"#, &[]),
        (r#"<div @Dir(data-*ngIf)></div>"#, &[]),
        (r#"<div ngNonBindable><span @Dir(data-*ngIf="x +")></span></div>"#, &[]),
    ];
    for (t, want) in cases {
        let want: Vec<String> = want.iter().map(|w| w.replace("{multiple}", multiple)).collect();
        for v in ["21.2.0", "21.2.27"] {
            assert_eq!(r3(t, v).1, want, "{t} {v}");
        }
        assert_eq!(r3(t, "22.0.0-next.0").1, Vec::<String>::new(), "{t} 22.0.0-next.0");
    }
    assert_eq!(r3(r#"<div @Dir(data-*ngIf="x +")></div>"#, "21.2.27").0, ["Element div D:Dir[]"]);

    let t = r#"<div @Dir(data-@fade)></div>"#;
    assert_eq!(
        r3(t, "21.2.0"),
        (vec!["Element div".into()], vec![format!("{not_supported} @ data-@fade")])
    );
}

// ---------------------------------------------------------------------------
// Interpolation written with HTML entities
// ---------------------------------------------------------------------------

/// The versions checked: the interpolation is found in the decoded value in all.
fn entity_versions() -> Vec<Option<AngularVersion>> {
    vec![version("20.3.19"), version("21.2.0"), version("22.3.0"), None]
}

#[test]
fn entity_encoded_interpolation_binds_the_attribute() {
    let one = r#"ɵɵdomProperty("title",i0.ɵɵinterpolate(ctx.x))"#;
    let cases: &[(&str, &[&str])] = &[
        (r#"<div title="&#123;&#123;x&#125;&#125;"></div>"#, &[one, r#"[3,"title"]"#]),
        (r#"<div title="&#123;{x}&#125;"></div>"#, &[one]),
        (r#"<div title="{&#123;x}&#125;"></div>"#, &[one]),
        (r#"<div title="&#123;&#123;x}}"></div>"#, &[one]),
        (r#"<div title="{{x&#125;&#125;"></div>"#, &[one]),
        (r#"<div title="&lbrace;&lbrace;x&rbrace;&rbrace;"></div>"#, &[one]),
        (r#"<div title="&#x7B;&#x7B;x&#x7D;&#x7D;"></div>"#, &[one]),
        (
            r#"<div title="a &amp; &#123;&#123;x&#125;&#125; b {{y}}"></div>"#,
            &[r#"ɵɵdomProperty("title",i0.ɵɵinterpolate2("a & ",ctx.x," b ",ctx.y))"#],
        ),
        (
            r#"<div title="{{y}} &#123;&#123;x&#125;&#125;"></div>"#,
            &[r#"ɵɵdomProperty("title",i0.ɵɵinterpolate2("",ctx.y," ",ctx.x))"#],
        ),
        (
            r#"<div attr.title="&#123;&#123;x&#125;&#125;"></div>"#,
            &[r#"ɵɵattribute("title",ctx.x)"#],
        ),
        (
            r#"<ng-template title="&#123;&#123;x&#125;&#125;"></ng-template>"#,
            &[
                r#"ɵɵdomTemplate(0,Cut_ng_template_0_Template,0,0,"ng-template",0)"#,
                one,
                r#"[3,"title"]"#,
            ],
        ),
        (
            r#"<div *ngIf="c" title="&#123;&#123;x&#125;&#125;"></div>"#,
            &[
                r#"ɵɵdomProperty("title",i0.ɵɵinterpolate(ctx_r0.x))"#,
                r#"[[3,"title",4,"ngIf"],[3,"title"]]"#,
            ],
        ),
        // `ngNonBindable` keeps the bindings of its own element.
        (r#"<div ngNonBindable title="&#123;&#123;x&#125;&#125;"></div>"#, &[one]),
        // An attribute value keeps U+E500 (`&ngsp;`); only a text replaces it.
        (
            "<div title=\"\u{E500} &amp; {{x}}\"></div>",
            &[r#"ɵɵdomProperty("title",i0.ɵɵinterpolate1("\uE500 & ",ctx.x))"#],
        ),
        (
            r#"<div title="&ngsp;&#123;&#123;x&#125;&#125;"></div>"#,
            &[r#"ɵɵdomProperty("title",i0.ɵɵinterpolate1("\uE500",ctx.x))"#],
        ),
    ];
    for (template, want) in cases {
        for v in entity_versions() {
            assert_code(template, v, want, &[]);
        }
    }
}

/// A text node already finds them (`_visitTextWithInterpolation` decodes too).
#[test]
fn entity_encoded_interpolation_in_text() {
    for v in entity_versions() {
        assert_code(
            r#"<div>&#123;&#123;x&#125;&#125;</div>"#,
            v,
            &["ɵɵtextInterpolate(ctx.x)"],
            &[],
        );
        assert_code(
            r#"<div>a &amp; &#123;&#123;x&#125;&#125; {{y}}</div>"#,
            v,
            &[r#"ɵɵtextInterpolate2("a & ",ctx.x," ",ctx.y)"#],
            &[],
        );
    }
}

#[test]
fn entity_encoded_interpolation_errors() {
    let template = r#"<div attr.onclick="&#123;&#123;x&#125;&#125;"></div>"#;
    let error = onclick(r#"attr.onclick="&#123;&#123;x&#125;&#125;""#, 5);
    for v in [version("20.3.20"), version("21.2.13"), version("22.3.0"), None] {
        assert_eq!(compile(template, v).0, vec![error.clone()], "{v:?}");
    }
    assert_code(template, version("20.3.19"), &[r#"ɵɵattribute("onclick",ctx.x)"#], &[]);

    for v in entity_versions() {
        // Reported at the whole value.
        assert_eq!(
            compile(r#"<div title="&#123;&#123;&#125;&#125;"></div>"#, v).0,
            vec![err(
                "Blank expressions are not allowed in interpolated strings at column 0 in [{{}}]",
                "&#123;&#123;&#125;&#125;",
                12,
            )],
        );
        // Reported at token 1, the first `&#123;`.
        assert_eq!(
            compile(r#"<div title="&#123;&#123;x +&#125;&#125;"></div>"#, v).0,
            vec![err(
                "Unexpected end of expression: x + at the end of the expression [x +]",
                "&#123;",
                12,
            )],
        );
    }
}

// ---------------------------------------------------------------------------
// i18n attribute whose interpolation does not match its message
// ---------------------------------------------------------------------------

const MORE_EXPRESSIONS: &str = "placeholders to match interpolation expression count, but got";
const NO_PLACEHOLDERS: &str = "AssertionError: An i18n attribute binding instruction requires the same number of expressions and placeholders, but found 0 placeholders and 1 expressions";

/// The message is built from the value's tokens, where `&#123;&#123;y&#125;&#125;`
/// is text, so it has fewer placeholders than the binding has expressions. Angular
/// throws (20.3.19, 21.2.0, 21.2.27, 22.0.0-next.0, 22.3.0).
#[test]
fn entity_encoded_interpolation_in_i18n_attribute_is_rejected() {
    let expected = |n: usize, got: usize| format!("Expected {n} {MORE_EXPRESSIONS} {got}");
    let cases: &[(&str, &str, String)] = &[
        (
            r#"<div i18n-title title="{{x}} &#123;&#123;y&#125;&#125;"></div>"#,
            r#"title="{{x}} &#123;&#123;y&#125;&#125;""#,
            expected(2, 1),
        ),
        (
            r#"<div i18n-title title="{{x}}{{x}} &#123;&#123;y&#125;&#125;"></div>"#,
            r#"title="{{x}}{{x}} &#123;&#123;y&#125;&#125;""#,
            expected(3, 1),
        ),
        (
            r#"<div i18n-title title="&#123;&#123;x&#125;&#125;"></div>"#,
            r#"title="&#123;&#123;x&#125;&#125;""#,
            NO_PLACEHOLDERS.into(),
        ),
        (
            r#"<div i18n-title title="&#123;{x}&#125;"></div>"#,
            r#"title="&#123;{x}&#125;""#,
            NO_PLACEHOLDERS.into(),
        ),
        (
            r#"<ng-template i18n-title title="&#123;&#123;x&#125;&#125;"></ng-template>"#,
            r#"title="&#123;&#123;x&#125;&#125;""#,
            NO_PLACEHOLDERS.into(),
        ),
        (
            r#"<div *ngIf="c" i18n-title title="&#123;&#123;x&#125;&#125;"></div>"#,
            r#"title="&#123;&#123;x&#125;&#125;""#,
            NO_PLACEHOLDERS.into(),
        ),
        (
            r#"<div ngNonBindable i18n-title title="&#123;&#123;x&#125;&#125;"></div>"#,
            r#"title="&#123;&#123;x&#125;&#125;""#,
            NO_PLACEHOLDERS.into(),
        ),
        (
            r#"<div i18n-attr.title attr.title="a&#123;&#123;x&#125;&#125;"></div>"#,
            r#"attr.title="a&#123;&#123;x&#125;&#125;""#,
            NO_PLACEHOLDERS.into(),
        ),
        (
            r#"<div i18n-style.width style.width="{{y}} &#123;&#123;x&#125;&#125;"></div>"#,
            r#"style.width="{{y}} &#123;&#123;x&#125;&#125;""#,
            expected(2, 1),
        ),
    ];
    for v in entity_versions() {
        for (template, _, msg) in cases {
            assert_eq!(pipeline_errors(template, v), vec![msg.clone()], "{template} {v:?}");
        }
        // A collapsed `attr.x` or a style binding with no placeholders is not
        // checked: Angular compiles them.
        assert_code(
            r#"<div i18n-attr.title attr.title="&#123;&#123;x&#125;&#125;"></div>"#,
            v,
            &[r#"ɵɵattribute("title",ctx.x)"#],
            &[],
        );
        assert_code(
            r#"<div i18n-style.width style.width="a&#123;&#123;x&#125;&#125;"></div>"#,
            v,
            &[r#"ɵɵstyleProp("width",i0.ɵɵinterpolate1("a",ctx.x))"#],
            &[],
        );
        // An entity that is no interpolation keeps the message in line.
        assert_code(
            r#"<div i18n-title title="{{x}} &amp; y"></div>"#,
            v,
            &["ɵɵi18nAttributes(1,0)", "ɵɵi18nExp(ctx.x)"],
            &[],
        );
    }
}

/// Before 22 a `data-title` binding gets the message of a plain `title`, built
/// from another value (21.2.0, 21.2.27 and 20.3.19 throw). From 22.0.0-next.0 the
/// names differ and all compile.
#[test]
fn data_prefix_binding_with_another_attributes_message_is_rejected() {
    let cases: &[(&str, &str, String)] = &[
        (
            r#"<div data-title="{{y}}" title="x" i18n-title="m"></div>"#,
            r#"data-title="{{y}}""#,
            NO_PLACEHOLDERS.into(),
        ),
        (
            r#"<div title="x" data-title="{{y}}" i18n-title="m"></div>"#,
            r#"data-title="{{y}}""#,
            NO_PLACEHOLDERS.into(),
        ),
        (
            r#"<div data-title="{{y}} {{x}}" title="{{x}}" i18n-title="m"></div>"#,
            r#"data-title="{{y}} {{x}}""#,
            format!("Expected 2 {MORE_EXPRESSIONS} 1"),
        ),
        (
            r#"<div data-attr.title="a{{y}}" attr.title="x" i18n-attr.title="m"></div>"#,
            r#"data-attr.title="a{{y}}""#,
            NO_PLACEHOLDERS.into(),
        ),
    ];
    for v in ["20.3.19", "21.2.0", "21.2.27"] {
        for (template, _, msg) in cases {
            assert_eq!(pipeline_errors(template, version(v)), vec![msg.clone()], "{template} {v}");
        }
        assert_code(
            r#"<div data-attr.title="{{y}}" attr.title="x" i18n-attr.title="m"></div>"#,
            version(v),
            &[r#"ɵɵattribute("title",ctx.y)"#],
            &[],
        );
        assert_code(
            r#"<div data-title="{{y}}" i18n-title="m"></div>"#,
            version(v),
            &[r#"ɵɵdomProperty("title",i0.ɵɵinterpolate(ctx.y))"#],
            &["$localize"],
        );
    }
    for v in keeps() {
        for (template, _, _) in cases {
            assert_eq!(compile(template, v).0, vec![], "{template} {v:?}");
        }
    }
}
