//! How a bound property name like `style.width.px` or `class.a.b` is split.
//!
//! Every expectation is the output of the published `@angular/compiler`
//! (JIT facade) for the version named in the test; "latest" is 22.3.0.
//!
//! - Templates (`createBoundElementProperty`): `style.` takes `parts[1]` as
//!   the name and only `parts[2]` as the unit. Two-way `[(style.x)]`,
//!   `[(class.x)]` and `[(attr.x)]` go through the same split.
//! - Host bindings (`parseHostStyleProperties`): `!important` is stripped and
//!   the unit is what follows the last `.`.
//! - `class.a.b` binds `a.b` from 22.2.3 / 22.3.0-next.2, and `a` before.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    AngularVersion, CompilationMode, TransformOptions, transform_angular_file,
};

fn compile(source: &str, version: Option<&str>) -> String {
    let allocator = Allocator::default();
    let options = TransformOptions {
        compilation_mode: CompilationMode::Full,
        angular_version: version.map(|v| AngularVersion::parse(v).expect("version")),
        ..Default::default()
    };
    let result = transform_angular_file(&allocator, "test.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "unexpected errors: {:?}", result.diagnostics);
    squash(&result.code)
}

fn template(tpl: &str, version: Option<&str>) -> String {
    let source = format!(
        "import {{Component}} from '@angular/core';
@Component({{selector: 'c', template: `{tpl}`}})
export class C {{ w: any; t: any; }}
"
    );
    compile(&source, version)
}

fn host(key: &str, version: Option<&str>) -> String {
    let source = format!(
        "import {{Component}} from '@angular/core';
@Component({{selector: 'c', template: '', host: {{'[{key}]': 'v'}}}})
export class C {{ v: any; }}
"
    );
    compile(&source, version)
}

fn host_binding(name: &str, version: Option<&str>) -> String {
    let source = format!(
        "import {{Directive, HostBinding}} from '@angular/core';
@Directive({{selector: '[d]'}})
export class D {{ @HostBinding('{name}') p: any; }}
"
    );
    compile(&source, version)
}

/// Drops whitespace, which the emitter places differently from the needles.
fn squash(code: &str) -> String {
    code.chars().filter(|c| !c.is_whitespace()).collect()
}

#[track_caller]
fn assert_has(code: &str, needle: &str) {
    assert!(code.contains(&squash(needle)), "missing `{needle}` in:\n{code}");
}

// ---- 1. Two-way style / class / attr (Angular 19.2.15 to 22.3) ----

#[test]
fn two_way_style_css_variable() {
    let code = template(r#"<div [(style.--x)]="w"></div>"#, None);
    assert_has(&code, r#"i0.ɵɵtwoWayListener("style.--xChange""#);
    assert_has(&code, r#"i0.ɵɵstyleProp("--%NS%x", ctx.w)"#);
    assert_has(&code, r#"consts: [[3, "style.--xChange"]]"#);
    assert!(!code.contains("twoWayProperty"), "{code}");

    // Not namespaced before 22.1.0-next.5 (checked on 22.0.8).
    let code = template(r#"<div [(style.--x)]="w"></div>"#, Some("22.0.8"));
    assert_has(&code, r#"i0.ɵɵstyleProp("--x", ctx.w)"#);
}

#[test]
fn two_way_bindon_style_and_attr() {
    let code = template(r#"<div bindon-style.width="w"></div>"#, None);
    assert_has(&code, r#"i0.ɵɵstyleProp("width", ctx.w)"#);
    assert_has(&code, r#"consts: [[3, "style.widthChange"]]"#);

    let code = template(r#"<div bindon-attr.title="t"></div>"#, None);
    assert_has(&code, r#"i0.ɵɵattribute("title", ctx.t)"#);
    assert_has(&code, r#"consts: [[3, "attr.titleChange"]]"#);
}

#[test]
fn two_way_class_and_style_unit() {
    let code = template(r#"<div [(class.a)]="w"></div>"#, None);
    assert_has(&code, r#"i0.ɵɵclassProp("a", ctx.w)"#);
    assert_has(&code, r#"consts: [[3, "class.aChange"]]"#);

    let code = template(r#"<div [(style.width.px)]="w"></div>"#, None);
    assert_has(&code, r#"i0.ɵɵstyleProp("width", ctx.w, "px")"#);
    assert_has(&code, r#"consts: [[3, "style.width.pxChange"]]"#);

    let code = template(r#"<div [(class.a.b)]="w"></div>"#, None);
    assert_has(&code, r#"i0.ɵɵclassProp("a.b", ctx.w)"#);
    let code = template(r#"<div [(class.a.b)]="w"></div>"#, Some("22.2.2"));
    assert_has(&code, r#"i0.ɵɵclassProp("a", ctx.w)"#);
}

#[test]
fn two_way_style_on_ng_template() {
    // 22.3.0: the template attribute keeps the namespaced name.
    let code = template(r#"<ng-template [(style.--x)]="w"></ng-template>"#, None);
    assert_has(&code, r#"consts: [[3, "style.--xChange", "--%NS%x"]]"#);
}

// ---- 2. Style unit: only `parts[2]` in templates, last `.` in host ----

#[test]
fn template_style_unit_is_third_part() {
    for tpl in [
        r#"<div [style.width.px.em]="w"></div>"#,
        r#"<div bind-style.width.px.em="w"></div>"#,
        r#"<div style.width.px.em="{{w}}"></div>"#,
    ] {
        let code = template(tpl, None);
        assert_has(&code, r#"i0.ɵɵstyleProp("width", ctx.w, "px")"#);
    }
    let code = template(r#"<div [style.--a.b.c]="w"></div>"#, None);
    assert_has(&code, r#"i0.ɵɵstyleProp("--%NS%a", ctx.w, "b")"#);

    let code = template(r#"<ng-template [style.width.px.em]="w"></ng-template>"#, None);
    assert_has(&code, r#"consts: [[3, "width"]]"#);
}

#[test]
fn host_style_unit_is_after_last_dot() {
    let code = host("style.--a.b.c", None);
    assert_has(&code, r#"i0.ɵɵstyleProp("--%NS%a.b", ctx.v, "c")"#);
    let code = host("style.w.b.c", None);
    assert_has(&code, r#"i0.ɵɵstyleProp("w.b", ctx.v, "c")"#);
    let code = host("style.width.px.em", None);
    assert_has(&code, r#"i0.ɵɵstyleProp("width.px", ctx.v, "em")"#);
    let code = host("style.fontSize.px", None);
    assert_has(&code, r#"i0.ɵɵstyleProp("font-size", ctx.v, "px")"#);

    let code = host_binding("style.--a.b.c", None);
    assert_has(&code, r#"i0.ɵɵstyleProp("--%NS%a.b", ctx.p, "c")"#);

    // 22.0.8: same split, no namespace.
    let code = host("style.--a.b.c", Some("22.0.8"));
    assert_has(&code, r#"i0.ɵɵstyleProp("--a.b", ctx.v, "c")"#);
}

// ---- 3. `class.a.b`: whole rest from 22.2.3 / 22.3.0-next.2 ----

#[test]
fn class_name_with_dots_latest() {
    for tpl in [r#"<div [class.a.b]="w"></div>"#, r#"<div bind-class.a.b="w"></div>"#] {
        assert_has(&template(tpl, None), r#"i0.ɵɵclassProp("a.b", ctx.w)"#);
    }
    assert_has(&template(r#"<div [class.a.b.c]="w"></div>"#, None), r#"("a.b.c", ctx.w)"#);
    let code = template(r#"<ng-template [class.a.b]="w"></ng-template>"#, None);
    assert_has(&code, r#"consts: [[3, "a.b"]]"#);
    assert_has(&code, r#"i0.ɵɵdomProperty("a.b", ctx.w)"#);

    assert_has(&host("class.a.b.c", None), r#"i0.ɵɵclassProp("a.b.c", ctx.v)"#);
    assert_has(&host_binding("class.a.b", None), r#"i0.ɵɵclassProp("a.b", ctx.p)"#);
}

#[test]
fn class_name_with_dots_before_the_change() {
    for version in ["21.2.27", "22.1.8", "22.2.2", "22.3.0-next.1"] {
        let v = Some(version);
        for tpl in [r#"<div [class.a.b]="w"></div>"#, r#"<div bind-class.a.b="w"></div>"#] {
            assert_has(&template(tpl, v), r#"i0.ɵɵclassProp("a", ctx.w)"#);
        }
        assert_has(&template(r#"<div [class.a.b.c]="w"></div>"#, v), r#"("a", ctx.w)"#);
        let code = template(r#"<ng-template [class.a.b]="w"></ng-template>"#, v);
        assert_has(&code, r#"consts: [[3, "a"]]"#);
        assert_has(&code, r#"i0.ɵɵdomProperty("a", ctx.w)"#);

        // Host bindings drop what follows the last `.` instead.
        assert_has(&host("class.a.b", v), r#"i0.ɵɵclassProp("a", ctx.v)"#);
        assert_has(&host("class.a.b.c", v), r#"i0.ɵɵclassProp("a.b", ctx.v)"#);
        assert_has(&host_binding("class.a.b", v), r#"i0.ɵɵclassProp("a", ctx.p)"#);
    }
    for version in ["22.2.3", "22.3.0-next.2"] {
        let v = Some(version);
        assert_has(&template(r#"<div [class.a.b]="w"></div>"#, v), r#"("a.b", ctx.w)"#);
        assert_has(&host("class.a.b", v), r#"i0.ɵɵclassProp("a.b", ctx.v)"#);
    }
}

// ---- 4. `!important` ----

#[test]
fn host_important_is_stripped() {
    assert_has(&host("style.--x!important", None), r#"i0.ɵɵstyleProp("--%NS%x", ctx.v)"#);
    assert_has(&host("style.width!important", None), r#"i0.ɵɵstyleProp("width", ctx.v)"#);
    assert_has(&host("style.--u.px!important", None), r#"i0.ɵɵstyleProp("--%NS%u", ctx.v, "px")"#);
    assert_has(&host("style.width.px!important", None), r#"i0.ɵɵstyleProp("width", ctx.v, "px")"#);
    assert_has(&host("style.width!importantfoo", None), r#"i0.ɵɵstyleProp("width", ctx.v)"#);
    assert_has(&host("class.a!important", None), r#"i0.ɵɵclassProp("a", ctx.v)"#);
    assert_has(&host("class.a.b!important", None), r#"i0.ɵɵclassProp("a.b", ctx.v)"#);
    assert_has(&host("class.a!importantfoo", None), r#"i0.ɵɵclassProp("a", ctx.v)"#);
    // `attr.` is not a style binding: the name is kept.
    assert_has(&host("attr.title!important", None), r#"i0.ɵɵattribute("title!important", ctx.v)"#);

    assert_has(&host_binding("style.--k!important", None), r#"i0.ɵɵstyleProp("--%NS%k", ctx.p)"#);

    // 22.0.8 and 21.2.27: same, without the namespace.
    for version in ["21.2.27", "22.0.8"] {
        let v = Some(version);
        assert_has(&host("style.--x!important", v), r#"i0.ɵɵstyleProp("--x", ctx.v)"#);
        assert_has(&host("style.--u.px!important", v), r#"i0.ɵɵstyleProp("--u", ctx.v, "px")"#);
        assert_has(&host("class.a.b!important", v), r#"i0.ɵɵclassProp("a", ctx.v)"#);
    }
}

/// ngtsc 19.2.17 to 22.3.0 read `[style!x]` as `[style]` and `[class!x]` as `[class.x]`, and drop a
/// trailing `!important` of any name. 22.3.2 and 22.4.0-next.0 do so after `style.` and `class.`
/// only (there is no 22.3.1).
#[test]
fn host_names_with_a_bang_by_version() {
    for version in ["19.2.17", "22.3.0-rc.0", "22.3.0"] {
        let v = Some(version);
        assert_has(&host("style!important", v), r#"i0.ɵɵstyleMap(ctx.v)"#);
        assert_has(&host("class!important", v), r#"i0.ɵɵclassMap(ctx.v)"#);
        assert_has(&host("style!x", v), r#"i0.ɵɵstyleProp("style", ctx.v)"#);
        assert_has(&host("class!a", v), r#"hostVars: 2"#);
        assert_has(&host("class!a", v), r#"i0.ɵɵclassProp("a", ctx.v)"#);
        assert_has(&host("title!important", v), r#"roperty("title", ctx.v)"#);
        assert_has(&host_binding("class!q", v), r#"i0.ɵɵclassProp("q", ctx.p)"#);
    }
    for version in [Some("22.3.2"), Some("22.3.4"), Some("22.4.0-next.0"), None] {
        for name in ["style!important", "class!important", "style!x", "class!a", "title!important"]
        {
            let code = host(name, version);
            assert_has(&code, "hostVars: 1");
            assert_has(&code, &format!(r#"i0.ɵɵdomProperty("{name}", ctx.v)"#));
        }
        assert_has(&host_binding("class!q", version), r#"i0.ɵɵdomProperty("class!q", ctx.p)"#);
    }

    // Such a name is tested for an event like any other since then.
    let errors = |version: &str| {
        let source = "import {Directive, HostBinding} from '@angular/core';
@Directive({selector: '[a]', host: {'[class!a:onclick]': 'x'}}) export class A { x: any; }
@Directive({selector: '[b]'}) export class B { @HostBinding('style!a:onclick') x: any; }";
        let options = TransformOptions {
            angular_version: AngularVersion::parse(version),
            ..Default::default()
        };
        let allocator = Allocator::default();
        let result = transform_angular_file(&allocator, "test.ts", source, Some(&options), None);
        let first_line = |text: &str| text.lines().next().unwrap().to_string();
        result.diagnostics.iter().map(|d| first_line(&d.message)).collect::<Vec<_>>()
    };
    assert_eq!(errors("22.3.0"), [""; 0]);
    let error = |name: &str| {
        format!(
            "Binding to event property '{name}' is disallowed for security reasons, please use (click)=..."
        )
    };
    assert_eq!(errors("22.3.2"), [error("class!a:onclick"), error("style!a:onclick")]);
}

#[test]
fn template_important() {
    let cases = [
        (r#"<div [style.width!important]="w"></div>"#, r#"("width", ctx.w)"#),
        (r#"<div [style.--x!important]="w"></div>"#, r#"("--%NS%x", ctx.w)"#),
        // The unit is `parts[2]`, `!important` included.
        (r#"<div [style.--u.px!important]="w"></div>"#, r#"("--%NS%u", ctx.w, "px!important")"#),
        (r#"<div [style.width.px!important]="w"></div>"#, r#"("width", ctx.w, "px!important")"#),
        (r#"<div [style.width!importantfoo]="w"></div>"#, r#"("width", ctx.w)"#),
        (r#"<div [class.a!important]="w"></div>"#, r#"i0.ɵɵclassProp("a", ctx.w)"#),
        (r#"<div [class.a!importantfoo]="w"></div>"#, r#"i0.ɵɵclassProp("a", ctx.w)"#),
        (r#"<div [class.a.b!important]="w"></div>"#, r#"i0.ɵɵclassProp("a.b", ctx.w)"#),
    ];
    for (tpl, needle) in cases {
        assert_has(&template(tpl, None), needle);
    }
    let code = template(r#"<div [class.a.b!important]="w"></div>"#, Some("22.2.2"));
    assert_has(&code, r#"i0.ɵɵclassProp("a", ctx.w)"#);
}

// ---- 5. Structural keys: split as `[x]`, then `createTemplateBinding` ----
//
// The structural template keeps a `style.` / `class.` key as a style or class
// binding on the template (no consts entry) and drops an `attr.` or
// `animate.` one. Same in ngtsc 22.3.2 (full mode).

#[test]
fn structural_style_and_class_keys() {
    let code = template(r#"<div *style.width.px="w"></div>"#, None);
    assert_has(&code, r#"i0.ɵɵdomTemplate(0, C_div_0_Template, 1, 0, "div");"#);
    assert_has(&code, r#"if ((rf & 2)) { i0.ɵɵstyleProp("width", ctx.w, "px"); }"#);
    assert!(!code.contains("consts"), "{code}");
    assert!(!code.contains("Property("), "{code}");

    let code = template(r#"<div *style.--x="w"></div>"#, None);
    assert_has(&code, r#"i0.ɵɵstyleProp("--%NS%x", ctx.w);"#);
    assert!(!code.contains("consts"), "{code}");

    let code = template(r#"<div *class.foo="w"></div>"#, None);
    assert_has(&code, r#"i0.ɵɵclassProp("foo", ctx.w);"#);
    assert!(!code.contains("consts"), "{code}");

    let code = template(r#"<div *class.a.b="w"></div>"#, None);
    assert_has(&code, r#"i0.ɵɵclassProp("a.b", ctx.w);"#);

    // On an `<ng-template>`, the binding is on the outer template.
    let code = template(r#"<ng-template *style.width="w"></ng-template>"#, None);
    assert_has(&code, r#"if ((rf & 2)) { i0.ɵɵstyleProp("width", ctx.w); }"#);
    assert!(!code.contains("consts"), "{code}");

    // 19.2.25, 21.2.27, 22.2.2: same, `class.a.b` binds `a`, no namespace.
    for version in ["19.2.25", "21.2.27", "22.2.2"] {
        let v = Some(version);
        let code = template(r#"<div *style.width.px="w"></div>"#, v);
        assert_has(&code, r#"("width", ctx.w, "px")"#);
        assert!(!code.contains("consts"), "{code}");
        assert_has(&template(r#"<div *class.a.b="w"></div>"#, v), r#"Prop("a", ctx.w)"#);
    }
    let code = template(r#"<div *style.--x="w"></div>"#, Some("21.2.27"));
    assert_has(&code, r#"i0.ɵɵstyleProp("--x", ctx.w);"#);
    // 22.2.3: `class.a.b` binds `a.b`.
    assert_has(&template(r#"<div *class.a.b="w"></div>"#, Some("22.2.3")), r#"("a.b", ctx.w)"#);
}

#[test]
fn structural_attr_and_animate_keys_are_dropped() {
    for tpl in [
        r#"<div *attr.title="w"></div>"#,
        r#"<div *attr.x="a; b: w"></div>"#,
        r#"<div *animate.x="w"></div>"#,
    ] {
        let code = template(tpl, None);
        assert!(!code.contains("rf&2"), "{tpl}: {code}");
        assert!(!code.contains("consts"), "{tpl}: {code}");
    }
    let code = template(r#"<div *attr.title="w" title="t"></div>"#, None);
    assert_has(&code, r#"consts: [["title", "t"]]"#);
    assert!(!code.contains("rf&2"), "{code}");

    // Before 20.2 (checked on 19.2.25 and 20.1.8), `animate.x` is a property.
    for version in ["19.2.25", "20.1.8"] {
        let code = template(r#"<div *animate.x="w"></div>"#, Some(version));
        assert_has(&code, r#"consts: [[4, "animate.x"]]"#);
        assert_has(&code, r#"("animate.x", ctx.w)"#);
        let code = template(r#"<div *attr.title="w"></div>"#, Some(version));
        assert!(!code.contains("rf&2"), "{code}");
    }
}

// ---- 6. A name is split once: `[class.class.x]` binds `class.x` ----
//
// Templates: `@angular/compiler` 22.3.0 (JIT facade) and ngtsc 22.3.2. Host
// bindings: the JIT facade of 19.2.25, 21.2.27, 22.2.2 and 22.3.3, and ngtsc
// 22.3.2 for `@HostBinding`.

#[test]
fn template_name_is_split_once() {
    let code = template(r#"<div [class.class.x]="w"></div>"#, None);
    assert_has(&code, r#"i0.ɵɵclassProp("class.x", ctx.w)"#);
    let code = template(r#"<div [(class.class.y)]="w"></div>"#, None);
    assert_has(&code, r#"i0.ɵɵclassProp("class.y", ctx.w)"#);
    assert_has(&code, r#"consts: [[3, "class.class.yChange"]]"#);
    let code = template(r#"<div *class.class.x="w"></div>"#, None);
    assert_has(&code, r#"i0.ɵɵclassProp("class.x", ctx.w)"#);
    let code = template(r#"<div [style.style.w]="w"></div>"#, None);
    assert_has(&code, r#"i0.ɵɵstyleProp("style", ctx.w, "w")"#);

    // Every version from 19.2.25: the first `attr.` only.
    for version in [None, Some("19.2.25"), Some("21.2.27"), Some("22.2.2")] {
        let code = template(r#"<div [attr.attr.x]="w"></div>"#, version);
        assert_has(&code, r#"i0.ɵɵattribute("attr.x", ctx.w)"#);
        let code = template(r#"<div attr.attr.z="{{w}}"></div>"#, version);
        assert_has(&code, r#""attr.z""#);
        assert!(!code.contains(r#""z""#), "{code}");
    }

    // Before 22.2.3 / 22.3.0-next.2, `class.class.x` binds `class`.
    let code = template(r#"<div [class.class.x]="w"></div>"#, Some("22.2.2"));
    assert_has(&code, r#"i0.ɵɵclassProp("class", ctx.w)"#);
}

#[test]
fn host_name_is_split_once() {
    for version in [None, Some("19.2.25"), Some("21.2.27"), Some("22.2.2")] {
        assert_has(&host("attr.attr.h", version), r#"i0.ɵɵattribute("attr.h", ctx.v)"#);
        assert_has(&host("attr.attr.attr.h", version), r#"i0.ɵɵattribute("attr.attr.h", ctx.v)"#);
        assert_has(&host("style.style.a.b", version), r#"i0.ɵɵstyleProp("style.a", ctx.v, "b")"#);
        // The legacy trigger keeps its name without `attr.`.
        assert_has(&host("@attr.trig", version), r#"i0.ɵɵsyntheticHostProperty("@trig", ctx.v)"#);
        assert_has(&host_binding("attr.attr.hb", version), r#"i0.ɵɵattribute("attr.hb", ctx.p)"#);
    }
    assert_has(&host("class.class.h", None), r#"i0.ɵɵclassProp("class.h", ctx.v)"#);
    assert_has(&host("class.class.a.b", None), r#"i0.ɵɵclassProp("class.a.b", ctx.v)"#);
    assert_has(&host("class!class.zz", Some("22.3.0")), r#"i0.ɵɵclassProp("class.zz", ctx.v)"#);
    assert_has(&host_binding("class.class.hc", None), r#"i0.ɵɵclassProp("class.hc", ctx.p)"#);
    for version in ["19.2.25", "21.2.27", "22.2.2"] {
        let v = Some(version);
        assert_has(&host("class.class.h", v), r#"i0.ɵɵclassProp("class", ctx.v)"#);
        assert_has(&host("class.class.a.b", v), r#"i0.ɵɵclassProp("class.a", ctx.v)"#);
    }
}

/// `hyphenate` puts a dash only between a small and a capital letter, and then makes the whole
/// name small. Same output from 19.0.0 to 22.3.4.
#[test]
fn host_style_name_is_hyphenated_like_a_template_one() {
    for (name, expected) in [
        ("style.Color", r#"ɵɵstyleProp("color",ctx.v)"#),
        ("style.WebkitTransition", r#"ɵɵstyleProp("webkit-transition",ctx.v)"#),
        ("style.innerHTML", r#"ɵɵstyleProp("inner-html",ctx.v)"#),
        ("style.MozX.PX", r#"ɵɵstyleProp("moz-x",ctx.v,"px")"#),
        ("style.backgroundColor", r#"ɵɵstyleProp("background-color",ctx.v)"#),
    ] {
        for version in [Some("19.0.0"), None] {
            assert_has(&host(name, version), expected);
            assert_has(&host_binding(name, version), &expected.replace("ctx.v", "ctx.p"));
        }
    }
}
