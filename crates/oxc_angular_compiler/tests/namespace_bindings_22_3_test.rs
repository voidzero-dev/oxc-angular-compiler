//! Angular 22.3.0-rc.0 namespace changes (not backported: 22.3.0-next.4, 22.2.7,
//! 21.2.27 and 20.3.36 don't have them).
//!
//! 1. A template binding to `[:ns:name]` is an attribute binding:
//!    `[:xlink:href]="x"` is `ɵɵattribute('href', ctx.x, null, 'xlink')` with no
//!    consts entry. Before, it was `ɵɵproperty(':xlink:href', ctx.x)` with
//!    `[3, ':xlink:href']` in the consts.
//! 2. The host binding check (`verifyHostBindings`) reads the local name after the
//!    last `:` (`[attr.xlink:onclick]`), rejects a name that starts with a colon
//!    (`[attr.:foo]`, `[:foo]`), and ngtsc also runs it for each `@HostBinding`.
//!
//! Expected template output: `@angular/compiler` 22.3.0-rc.0 (same in 22.3.0,
//! 22.3.3, 22.4.0-next.1) and 22.3.0-next.4 for the old output, through the JIT
//! facade. Expected host errors: ngtsc (`@angular/compiler-cli` 22.3.2 with
//! `@angular/compiler` 22.3.0) diagnostics, message and node.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{AngularVersion, TransformOptions, transform_angular_file};

fn version(v: &str) -> Option<AngularVersion> {
    Some(AngularVersion::parse(v).expect("version"))
}

/// `(message, labelled text)` of each diagnostic, and the emitted code.
fn compile_source(
    source: &str,
    angular_version: Option<AngularVersion>,
) -> (Vec<(String, String)>, String) {
    let allocator = Allocator::default();
    let options = TransformOptions { angular_version, ..Default::default() };
    let result = transform_angular_file(&allocator, "/x/cut.ts", source, Some(&options), None);
    let errors = result
        .diagnostics
        .iter()
        .map(|d| {
            let text = d.labels.first().map_or(String::new(), |label| {
                let start = label.offset() as usize;
                source[start..start + label.len() as usize].to_string()
            });
            (d.message.to_string(), text)
        })
        .collect();
    (errors, result.code)
}

/// Compiles `template` in a standalone component with no imports (DOM-only).
fn compile_template(template: &str, angular_version: Option<AngularVersion>) -> String {
    let source = format!(
        "import {{ Component }} from '@angular/core';\n\
         @Component({{ selector: 'x-cut', template: `{template}` }})\n\
         export class Cut {{ x = 1; y = 2; c = true; }}\n"
    );
    let (errors, code) = compile_source(&source, angular_version);
    assert!(errors.is_empty(), "{template}: {errors:?}");
    code
}

fn assert_has(code: &str, template: &str, snippets: &[&str]) {
    for snippet in snippets {
        assert!(code.contains(snippet), "{template}: expected `{snippet}` in\n{code}");
    }
}

fn assert_lacks(code: &str, template: &str, snippets: &[&str]) {
    for snippet in snippets {
        assert!(!code.contains(snippet), "{template}: unexpected `{snippet}` in\n{code}");
    }
}

/// `(template, snippets of the 22.3.0-rc.0 output)`. None of these has a consts
/// entry for the binding.
fn attribute_cases() -> Vec<(&'static str, Vec<&'static str>)> {
    vec![
        (r#"<div [:xlink:href]="x"></div>"#, vec![r#"i0.ɵɵattribute("href",ctx.x,null,"xlink")"#]),
        (
            r#"<svg><use [:xlink:href]="x"></use></svg>"#,
            vec![r#"i0.ɵɵattribute("href",ctx.x,null,"xlink")"#],
        ),
        // Same security context as `[attr.xlink:href]`.
        (
            r#"<a [:xlink:href]="x"></a>"#,
            vec![r#"i0.ɵɵattribute("href",ctx.x,i0.ɵɵsanitizeUrl,"xlink")"#],
        ),
        (
            r#"<a [:xlink:HREF]="x"></a>"#,
            vec![r#"i0.ɵɵattribute("HREF",ctx.x,i0.ɵɵsanitizeUrl,"xlink")"#],
        ),
        (
            r#"<math [:xlink:href]="x"></math>"#,
            vec![r#"i0.ɵɵattribute("href",ctx.x,i0.ɵɵsanitizeUrl,"xlink")"#],
        ),
        (r#"<a [:svg:href]="x"></a>"#, vec![r#"i0.ɵɵattribute("href",ctx.x,null,"svg")"#]),
        // Any namespace, and only the first one is split off.
        (r#"<div [:foo:bar]="x"></div>"#, vec![r#"i0.ɵɵattribute("bar",ctx.x,null,"foo")"#]),
        (r#"<div [:a:b:c]="x"></div>"#, vec![r#"i0.ɵɵattribute("b:c",ctx.x,null,"a")"#]),
        // The name is not mapped (`for` stays `for`).
        (
            r#"<label [:xlink:for]="x"></label>"#,
            vec![r#"i0.ɵɵattribute("for",ctx.x,null,"xlink")"#],
        ),
        (
            r#"<div bind-:xlink:href="x"></div>"#,
            vec![r#"i0.ɵɵattribute("href",ctx.x,null,"xlink")"#],
        ),
        (
            r#"<div [:xlink:class]="x"></div>"#,
            vec![r#"i0.ɵɵattribute("class",ctx.x,null,"xlink")"#],
        ),
        (
            r#"<div [:xlink:style]="x"></div>"#,
            vec![r#"i0.ɵɵattribute("style",ctx.x,null,"xlink")"#],
        ),
        (r#"<div [:xlink:]="x"></div>"#, vec![r#"i0.ɵɵattribute("",ctx.x,null,"xlink")"#]),
        // An element inside a structural template.
        (
            r#"<div *ngIf="c" [:xlink:href]="x"></div>"#,
            vec![r#"i0.ɵɵattribute("href",ctx_r0.x,null,"xlink")"#, r#"consts:[[4,"ngIf"]]"#],
        ),
        (
            r#"<div [:xlink:href]="x" [title]="y"></div>"#,
            vec![
                r#"consts:[[3,"title"]]"#,
                r#"i0.ɵɵdomProperty("title",ctx.y);"#,
                r#"i0.ɵɵattribute("href",ctx.x,null,"xlink")"#,
            ],
        ),
    ]
}

#[test]
fn namespaced_binding_is_an_attribute() {
    for v in [None, version("22.3.0-rc.0"), version("22.3.0"), version("22.4.0-next.1")] {
        for (template, snippets) in attribute_cases() {
            let code = compile_template(template, v);
            assert_has(&code, template, &snippets);
            assert_lacks(&code, template, &["ɵɵdomProperty(\":", "\":xlink:", "\":foo:", "\":a:"]);
        }
    }
}

/// Up to 22.3.0-next.4 (and in 22.2.7, 21.2.27, 20.3.36) it is a property binding.
#[test]
fn namespaced_binding_is_a_property_before_22_3_rc() {
    let cases = [
        (
            r#"<div [:xlink:href]="x"></div>"#,
            r#"i0.ɵɵdomProperty(":xlink:href",ctx.x)"#,
            r#"consts:[[3,":xlink:href"]]"#,
        ),
        (
            r#"<a [:xlink:href]="x"></a>"#,
            r#"i0.ɵɵdomProperty(":xlink:href",ctx.x)"#,
            r#"consts:[[3,":xlink:href"]]"#,
        ),
        (
            r#"<div [:a:b:c]="x"></div>"#,
            r#"i0.ɵɵdomProperty(":a:b:c",ctx.x)"#,
            r#"consts:[[3,":a:b:c"]]"#,
        ),
    ];
    for v in ["22.3.0-next.4", "22.2.7", "21.2.27", "20.3.36"] {
        for (template, update, consts) in cases {
            let code = compile_template(template, version(v));
            assert_has(&code, template, &[update, consts]);
            assert_lacks(&code, template, &["ɵɵattribute("]);
        }
    }
}

/// `[(:xlink:href)]`: the property side is an attribute binding (22.3.0-next.4 has
/// `ɵɵtwoWayProperty(':xlink:href')`). The listener name is not checked here:
/// Angular names it `xlink:hrefChange` in every version, oxc `:xlink:hrefChange`.
#[test]
fn two_way_namespaced_binding() {
    let template = r#"<div [(:xlink:href)]="x"></div>"#;
    let code = compile_template(template, None);
    assert_has(&code, template, &[r#"i0.ɵɵattribute("href",ctx.x,null,"xlink")"#]);
    assert_lacks(&code, template, &["ɵɵtwoWayProperty", r#"":xlink:href""#]);

    let code = compile_template(template, version("22.3.0-next.4"));
    assert_has(&code, template, &[r#"i0.ɵɵtwoWayProperty(":xlink:href",ctx.x)"#]);
}

/// On a plain `<ng-template>` an attribute binding is a property binding, with its
/// `:ns:name` name, in every version.
#[test]
fn ng_template_keeps_the_property() {
    let template = r#"<ng-template [:xlink:href]="x"></ng-template>"#;
    for v in [None, version("22.3.0-next.4")] {
        let code = compile_template(template, v);
        assert_has(
            &code,
            template,
            &[r#"consts:[[3,":xlink:href"]]"#, r#"i0.ɵɵdomProperty(":xlink:href",ctx.x)"#],
        );
    }
    let template = r#"<ng-template [:foo:bar]="x" [title]="y"></ng-template>"#;
    let code = compile_template(template, None);
    assert_has(
        &code,
        template,
        &[
            r#"consts:[[3,":foo:bar","title"]]"#,
            r#"i0.ɵɵdomProperty(":foo:bar",ctx.x)("title",ctx.y)"#,
        ],
    );
}

/// `*:xlink:href="x"` is an attribute binding of the structural template, which
/// Angular drops. 22.3.0-next.4 has `ɵɵproperty(':xlink:href')` and `[4, ':xlink:href']`.
#[test]
fn structural_namespaced_binding_is_dropped() {
    let template = r#"<div *:xlink:href="x"></div>"#;
    let code = compile_template(template, None);
    assert_lacks(&code, template, &["consts:", "ɵɵdomProperty", "ɵɵattribute"]);
    assert_has(&code, template, &[r#"i0.ɵɵdomTemplate(0,Cut_div_0_Template,1,0,"div")"#]);

    let code = compile_template(template, version("22.3.0-next.4"));
    assert_has(
        &code,
        template,
        &[r#"consts:[[4,":xlink:href"]]"#, r#"i0.ɵɵdomProperty(":xlink:href",ctx.x)"#],
    );
}

/// An interpolated namespaced attribute (`xlink:href="{{x}}"`, named `:xlink:href`)
/// is an attribute binding too: `parsePropertyInterpolation` goes through
/// `createBoundElementProperty`. `@angular/compiler` 22.3.0-rc.0, JIT facade.
#[test]
fn interpolated_namespaced_attribute() {
    let cases = [
        (
            r#"<svg><use xlink:href="{{x}}"></use></svg>"#,
            vec![r#"i0.ɵɵattribute("href",ctx.x,null,"xlink")"#],
        ),
        (
            r#"<div xlink:href="a{{x}}"></div>"#,
            vec![r#"i0.ɵɵattribute("href",i0.ɵɵinterpolate1("a",ctx.x),null,"xlink")"#],
        ),
        (
            r#"<a xlink:href="{{x}}"></a>"#,
            vec![r#"i0.ɵɵattribute("href",ctx.x,i0.ɵɵsanitizeUrl,"xlink")"#],
        ),
        (
            r#"<math xlink:href="{{x}}"></math>"#,
            vec![r#"i0.ɵɵattribute("href",ctx.x,i0.ɵɵsanitizeUrl,"xlink")"#],
        ),
        (r#"<div foo:bar="{{x}}"></div>"#, vec![r#"i0.ɵɵattribute("bar",ctx.x,null,"foo")"#]),
        (
            r#"<div *ngIf="c" xlink:href="{{x}}"></div>"#,
            vec![r#"i0.ɵɵattribute("href",ctx_r0.x,null,"xlink")"#, r#"consts:[[4,"ngIf"]]"#],
        ),
        (
            r#"<div *ngIf="c" xlink:href="{{x}}" title="{{y}}"></div>"#,
            vec![
                r#"i0.ɵɵattribute("href",ctx_r0.x,null,"xlink")"#,
                r#"consts:[[3,"title",4,"ngIf"],[3,"title"]]"#,
            ],
        ),
        // `i18n-xlink:title` is the attribute `:i18n-xlink:title`, not i18n metadata.
        (
            r#"<div xlink:title="hi {{x}}" i18n-xlink:title></div>"#,
            vec![r#"i0.ɵɵattribute("title",i0.ɵɵinterpolate1("hi ",ctx.x),null,"xlink")"#],
        ),
    ];
    for v in [None, version("22.3.0-rc.0")] {
        for (template, snippets) in &cases {
            let code = compile_template(template, v);
            assert_has(&code, template, snippets);
            assert_lacks(&code, template, &["\":xlink:", "\":foo:", "ɵɵi18n"]);
        }
    }
    // 22.3.0-next.4 still binds the property.
    let template = r#"<svg><use xlink:href="{{x}}"></use></svg>"#;
    let code = compile_template(template, version("22.3.0-next.4"));
    assert_has(
        &code,
        template,
        &[
            r#"consts:[[3,":xlink:href"]]"#,
            r#"i0.ɵɵdomProperty(":xlink:href",i0.ɵɵinterpolate(ctx.x))"#,
        ],
    );
    // On a plain `<ng-template>` it is a property in every version.
    let template = r#"<ng-template xlink:href="{{x}}"></ng-template>"#;
    let code = compile_template(template, None);
    assert_has(
        &code,
        template,
        &[
            r#"consts:[[3,":xlink:href"]]"#,
            r#"i0.ɵɵdomProperty(":xlink:href",i0.ɵɵinterpolate(ctx.x))"#,
        ],
    );
}

/// "Attribute bindings are not supported on ng-container", as for `[attr.x]`.
#[test]
fn ng_container_rejects_namespaced_binding() {
    let source = "import { Component } from '@angular/core';\n\
                  @Component({ selector: 'x-cut', template: `<ng-container [:xlink:href]=\"x\"></ng-container>` })\n\
                  export class Cut { x = 1; }\n";
    let (errors, _) = compile_source(source, None);
    assert_eq!(
        errors,
        vec![(
            "Attribute bindings are not supported on ng-container. Use property bindings instead."
                .to_string(),
            r#"[:xlink:href]="x""#.to_string()
        )]
    );
    let (errors, _) = compile_source(source, version("22.3.0-next.4"));
    assert!(errors.is_empty(), "{errors:?}");
}

/// Full mode (the component has a directive dependency).
#[test]
fn namespaced_binding_full_mode() {
    let source = "import { Component, Directive } from '@angular/core';\n\
                  @Directive({ selector: '[dir]' })\nexport class Dir {}\n\
                  @Component({ selector: 'x-cut', imports: [Dir], template: `<svg><use [:xlink:href]=\"x\"></use></svg>` })\n\
                  export class Cut { x = 1; }\n";
    let (errors, code) = compile_source(source, None);
    assert!(errors.is_empty(), "{errors:?}");
    assert_has(
        &code,
        "full",
        &[r#"i0.ɵɵelement(1,"use")"#, r#"i0.ɵɵattribute("href",ctx.x,null,"xlink")"#],
    );
    let (_, code) = compile_source(source, version("22.3.0-next.4"));
    assert_has(
        &code,
        "full",
        &[r#"i0.ɵɵelement(1,"use",0)"#, r#"i0.ɵɵproperty(":xlink:href",ctx.x)"#],
    );
}

/// A local name that starts with `attr.` keeps it: the name is split once.
/// `@angular/compiler` 22.3.0-rc.0 and 22.3.3 (JIT facade); 22.3.0-next.4 for
/// the property; `[attr.xlink:attr.y]` is the same from 19.2.25 to 22.3.3.
#[test]
fn namespaced_name_with_attr_prefix() {
    for v in [None, version("22.3.0-rc.0")] {
        for template in [
            r#"<div [:xlink:attr.y]="x"></div>"#,
            r#"<div xlink:attr.y="{{x}}"></div>"#,
            r#"<div [attr.xlink:attr.y]="x"></div>"#,
            r#"<div attr.xlink:attr.y="{{x}}"></div>"#,
        ] {
            let code = compile_template(template, v);
            assert_has(&code, template, &[r#"i0.ɵɵattribute("attr.y",ctx.x,null,"xlink")"#]);
            assert_lacks(&code, template, &["consts:"]);
        }
    }
    let template = r#"<div [:xlink:attr.y]="x"></div>"#;
    let code = compile_template(template, version("22.3.0-next.4"));
    assert_has(
        &code,
        template,
        &[r#"consts:[[3,":xlink:attr.y"]]"#, r#"i0.ɵɵdomProperty(":xlink:attr.y",ctx.x)"#],
    );
    for v in ["22.3.0-next.4", "21.2.27", "19.2.25"] {
        let template = r#"<div [attr.xlink:attr.y]="x"></div>"#;
        let code = compile_template(template, version(v));
        assert_has(&code, template, &[r#"i0.ɵɵattribute("attr.y",ctx.x,null,"xlink")"#]);
    }
}

// ---------------------------------------------------------------------------
// Host bindings
// ---------------------------------------------------------------------------

const HOST_IMPORTS: &str = "import { Component, Directive, HostBinding } from '@angular/core';\n";

fn host_errors(class: &str, angular_version: Option<AngularVersion>) -> Vec<(String, String)> {
    compile_source(&format!("{HOST_IMPORTS}{class}"), angular_version).0
}

fn event(kind: &str, name: &str, event: &str, text: &str) -> (String, String) {
    let mut msg = format!(
        "Binding to event {kind} '{name}' is disallowed for security reasons, please use ({event})=..."
    );
    if kind == "property" {
        msg.push_str(&format!(
            "\nIf '{name}' is a directive input, make sure the directive is imported by the current module."
        ));
    }
    (msg, text.to_string())
}

fn colon(kind: &str, name: &str, text: &str) -> (String, String) {
    let title = if kind == "attribute" { "Attribute" } else { "Property" };
    (
        format!("Invalid {kind} name '{name}'. {title} names cannot start with a colon."),
        text.to_string(),
    )
}

/// `(class source, 22.3 errors, 22.3.0-next.4 errors)`.
fn host_cases() -> Vec<(&'static str, Vec<(String, String)>, Vec<(String, String)>)> {
    vec![
        (
            "@Directive({selector: '[d]', host: {'[attr.xlink:onclick]': 'x'}})\nexport class D { x = 1; }\n",
            vec![event("attribute", "xlink:onclick", "click", "{'[attr.xlink:onclick]': 'x'}")],
            vec![],
        ),
        (
            "@Directive({selector: '[d]', host: {'[:xlink:onclick]': 'x'}})\nexport class D { x = 1; }\n",
            vec![colon("property", ":xlink:onclick", "{'[:xlink:onclick]': 'x'}")],
            vec![],
        ),
        (
            "@Directive({selector: '[d]', host: {'[:xlink:href]': 'x'}})\nexport class D { x = 1; }\n",
            vec![colon("property", ":xlink:href", "{'[:xlink:href]': 'x'}")],
            vec![],
        ),
        (
            "@Directive({selector: '[d]', host: {'[xlink:onclick]': 'x'}})\nexport class D { x = 1; }\n",
            vec![event("property", "xlink:onclick", "click", "{'[xlink:onclick]': 'x'}")],
            vec![],
        ),
        // Every error, joined in one diagnostic.
        (
            "@Directive({selector: '[d]', host: {'[attr.:foo]': 'x', '[attr.a:onload]': 'y'}})\nexport class D { x = 1; y = 2; }\n",
            vec![(
                format!(
                    "{}\n{}",
                    colon("attribute", ":foo", "").0,
                    event("attribute", "a:onload", "load", "").0
                ),
                "{'[attr.:foo]': 'x', '[attr.a:onload]': 'y'}".to_string(),
            )],
            vec![],
        ),
        // `class.` and `style.` names are not checked.
        (
            "@Directive({selector: '[d]', host: {'[class.a:onfoo]': 'x', '[style.a:onfoo]': 'x', '[class.:a]': 'x'}})\nexport class D { x = 1; }\n",
            vec![],
            vec![],
        ),
        (
            "@Directive({selector: '[d]', host: {'[attr.onclick]': 'x'}})\nexport class D { x = 1; }\n",
            vec![event("attribute", "onclick", "click", "{'[attr.onclick]': 'x'}")],
            vec![event("attribute", "onclick", "click", "{'[attr.onclick]': 'x'}")],
        ),
        // `@HostBinding`: ngtsc checks each one, at the decorator, from 22.3.0-rc.0.
        (
            "@Directive({selector: '[d]'})\nexport class D { @HostBinding('attr.foo:onload') x = 1; }\n",
            vec![event("attribute", "foo:onload", "load", "@HostBinding('attr.foo:onload')")],
            vec![],
        ),
        (
            "@Directive({selector: '[d]'})\nexport class D { @HostBinding(':xlink:href') x = 1; }\n",
            vec![colon("property", ":xlink:href", "@HostBinding(':xlink:href')")],
            vec![],
        ),
        (
            "@Directive({selector: '[d]'})\nexport class D { @HostBinding('attr.:foo') x = 1; }\n",
            vec![colon("attribute", ":foo", "@HostBinding('attr.:foo')")],
            vec![],
        ),
        (
            "@Directive({selector: '[d]'})\nexport class D { @HostBinding('attr.onclick') x = 1; }\n",
            vec![event("attribute", "onclick", "click", "@HostBinding('attr.onclick')")],
            vec![],
        ),
        // No argument: the member name.
        (
            "@Directive({selector: '[d]'})\nexport class D { @HostBinding() onclick = 1; }\n",
            vec![event("property", "onclick", "click", "@HostBinding()")],
            vec![],
        ),
        (
            "@Directive({selector: '[d]'})\nexport class D { @HostBinding('') x = 1; }\n",
            vec![(
                "Property name is missing in binding".to_string(),
                "@HostBinding('')".to_string(),
            )],
            vec![],
        ),
        (
            "@Directive({selector: '[d]'})\nexport class D { @HostBinding('@') x = 1; }\n",
            vec![("Animation trigger is missing".to_string(), "@HostBinding('@')".to_string())],
            vec![],
        ),
        (
            "@Directive({selector: '[d]'})\nexport class D { @HostBinding('xlink:onclick') get x() { return 1; } }\n",
            vec![event("property", "xlink:onclick", "click", "@HostBinding('xlink:onclick')")],
            vec![],
        ),
        (
            "@Directive({selector: '[d]'})\nexport class D { @HostBinding('animate.a:onx') a = 1; }\n",
            vec![event("property", "animate.a:onx", "x", "@HostBinding('animate.a:onx')")],
            vec![],
        ),
        (
            "@Directive({selector: '[d]'})\nexport class D { @HostBinding('ONclick') a = 1; }\n",
            vec![event("property", "ONclick", "click", "@HostBinding('ONclick')")],
            vec![],
        ),
        // Only the first failing `@HostBinding` is reported.
        (
            "@Directive({selector: '[d]'})\nexport class D { @HostBinding('attr.a:onx') a = 1; @HostBinding('attr.b:onx') b = 1; }\n",
            vec![event("attribute", "a:onx", "x", "@HostBinding('attr.a:onx')")],
            vec![],
        ),
        // The `host` error comes first.
        (
            "@Directive({selector: '[d]', host: {'[attr.onx]': 'a'}})\nexport class D { @HostBinding('attr.b:onx') b = 1; }\n",
            vec![event("attribute", "onx", "x", "{'[attr.onx]': 'a'}")],
            vec![event("attribute", "onx", "x", "{'[attr.onx]': 'a'}")],
        ),
        // Valid ones, and a static member (not a host binding).
        (
            "@Component({selector: 'c', template: ''})\nexport class C { @HostBinding('class.a:onx') a = 1; @HostBinding('style.a:onx') b = 1; @HostBinding('attr.xlink:href') c = 1; @HostBinding('attr.onclick') static s = 1; }\n",
            vec![],
            vec![],
        ),
    ]
}

#[test]
fn host_binding_checks() {
    for (class, latest, old) in host_cases() {
        for v in [None, version("22.3.0-rc.0")] {
            assert_eq!(host_errors(class, v), latest, "{v:?}: {class}");
        }
        for v in ["22.3.0-next.4", "22.2.7"] {
            assert_eq!(host_errors(class, version(v)), old, "{v}: {class}");
        }
    }
}

/// The `@HostBinding` name ngtsc checks is its argument as the partial evaluator
/// reads it, or the member name when there is no argument; members with a
/// computed key are dropped. ngtsc diagnostics (`@angular/compiler-cli` 22.3.2).
/// 22.3.0-next.4 reports none of these.
#[test]
fn host_binding_argument_is_evaluated() {
    let directive = |members: &str, before: &str| {
        format!("{before}@Directive({{selector: '[a]'}})\nexport class A {{ {members} }}\n")
    };
    let onx = |text: &str| vec![event("property", "onx", "x", text)];
    let cases: Vec<(String, Vec<(String, String)>)> = vec![
        // Argument that is not a literal: its value is checked, not the member name.
        (directive("@HostBinding(T) onx = 1;", "const T = 'title';\n"), vec![]),
        (directive("static readonly T = 'title'; @HostBinding(A.T) onx = 1;", ""), vec![]),
        (directive("@HostBinding('ti' + 'tle') onx = 1;", ""), vec![]),
        (directive("@HostBinding(`ti${'tle'}`) onx = 1;", ""), vec![]),
        (directive("@HostBinding(T) title = 1;", "const T = 'onx';\n"), onx("@HostBinding(T)")),
        (directive("@HostBinding('on' + 'x') title = 1;", ""), onx("@HostBinding('on' + 'x')")),
        (
            directive("@HostBinding(N) title = 1;", "const N = 'attr.xlink:onclick';\n"),
            vec![event("attribute", "xlink:onclick", "click", "@HostBinding(N)")],
        ),
        // No argument: the member name.
        (directive("@HostBinding() onx = 1;", ""), onx("@HostBinding()")),
        (directive("@HostBinding() 'onx' = 1;", ""), onx("@HostBinding()")),
        (
            directive("@HostBinding() 'on-x' = 1;", ""),
            vec![event("property", "on-x", "-x", "@HostBinding()")],
        ),
        // A computed key: not a host binding for ngtsc.
        (directive("@HostBinding() ['onbar'] = 1;", ""), vec![]),
        (directive("@HostBinding('onx') ['title'] = 1;", ""), vec![]),
    ];
    for (class, latest) in &cases {
        for v in [None, version("22.3.0-rc.0")] {
            assert_eq!(&host_errors(class, v), latest, "{v:?}: {class}");
        }
        assert_eq!(host_errors(class, version("22.3.0-next.4")), vec![], "{class}");
    }
    // ngtsc reports NG1010 "@HostBinding's argument must be a string" (not ported);
    // it is not an event binding error.
    let class = directive("@HostBinding(undefined) onq = 1;", "");
    let errors = host_errors(&class, None);
    assert!(errors.iter().all(|(msg, _)| !msg.contains("event")), "{errors:?}");
}

/// Before 22.3.0-rc.0 the namespaced attribute compiles. A host binding keeps the prefix
/// in the name (ngtsc 22.2.4 prints the same), unlike a template binding.
#[test]
fn namespaced_host_attribute_compiles_before_22_3_rc() {
    let source = format!(
        "{HOST_IMPORTS}@Directive({{selector: '[d]', host: {{'[attr.xlink:onclick]': 'x'}}}})\nexport class D {{ x = 1; }}\n"
    );
    let (errors, code) = compile_source(&source, version("22.3.0-next.4"));
    assert!(errors.is_empty(), "{errors:?}");
    assert!(code.contains(r#"i0.ɵɵattribute("xlink:onclick",ctx.x)"#), "{code}");
}
