//! CSS custom property namespacing (Angular v22.1.0-next.5+, `angular/angular#68846`).
//!
//! Component styles, template `[style.--x]` bindings and host `[style.--x]`
//! bindings rename `--x` to `--%NS%x`; a `--global--` prefix opts out. Matches
//! the compliance goldens under
//! `r3_view_compiler_styling/{style_bindings,host_bindings}/css_custom_properties.js`.

use oxc_allocator::Allocator;
use oxc_angular_compiler::linker::{LinkOptions, link_with_options};
use oxc_angular_compiler::{
    AngularVersion, CompilationMode, TransformOptions, transform_angular_file,
};

const COMPONENT: &str = r#"import {Component, ViewEncapsulation} from '@angular/core';
@Component({
  selector: 'my-cmp',
  template: `<div [style.--camelCase]="value" [style.--kebab-case]="value" [style.--global--g.px]="value" style.--interp="{{value}}" [style.color]="value"></div>`,
  host: {'[style.--host-var]': 'value', '[style.--global--host-g]': 'value'},
  styles: [`.a { --x: 1px; width: var(--x); --global--y: 0; }`],
  encapsulation: ViewEncapsulation.None,
})
export class MyCmp { value = 1; }
"#;

fn compile(source: &str, version: Option<&str>) -> String {
    let allocator = Allocator::default();
    let options = TransformOptions {
        compilation_mode: CompilationMode::Full,
        angular_version: version.and_then(AngularVersion::parse),
        ..Default::default()
    };
    let result = transform_angular_file(&allocator, "test.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "unexpected errors: {:?}", result.diagnostics);
    squash(&result.code)
}

/// Drops whitespace, which the emitter places differently from the needles.
fn squash(code: &str) -> String {
    code.chars().filter(|c| !c.is_whitespace()).collect()
}

fn has(code: &str, needle: &str) -> bool {
    code.contains(&squash(needle))
}

#[test]
fn namespaces_styles_and_bindings_by_default() {
    let code = compile(COMPONENT, None);
    assert!(
        has(
            &code,
            r#"i0.ɵɵstyleProp("--%NS%camelCase", ctx.value)("--%NS%kebab-case", ctx.value)("--g", ctx.value, "px")"#
        ),
        "template style bindings:\n{code}"
    );
    assert!(has(&code, r#""--%NS%interp""#), "interpolated style binding:\n{code}");
    assert!(has(&code, r#"("color", ctx.value)"#), "plain style binding:\n{code}");
    assert!(
        has(&code, r#"i0.ɵɵstyleProp("--%NS%host-var", ctx.value)("--host-g", ctx.value)"#),
        "host style bindings:\n{code}"
    );
    assert!(
        has(&code, ".a { --%NS%x: 1px; width: var(--%NS%x); --y: 0; }"),
        "component styles:\n{code}"
    );
}

#[test]
fn directive_host_bindings_are_namespaced() {
    let code = compile(
        "import {Directive} from '@angular/core';
@Directive({selector: '[d]', host: {'[style.--w.px]': 'w'}})
export class D { w = 1; }
",
        None,
    );
    assert!(has(&code, r#"i0.ɵɵstyleProp("--%NS%w", ctx.w, "px")"#), "got:\n{code}");
}

#[test]
fn versions_before_22_1_next_5_keep_names() {
    for version in ["22.0.6", "22.1.0-next.4"] {
        let code = compile(COMPONENT, Some(version));
        assert!(!code.contains("%NS%"), "{version}:\n{code}");
        assert!(has(&code, r#"("--global--g", ctx.value, "px")"#), "{version}:\n{code}");
        assert!(
            has(&code, ".a { --x: 1px; width: var(--x); --global--y: 0; }"),
            "{version}:\n{code}"
        );
    }
    let code = compile(COMPONENT, Some("22.1.0-next.5"));
    assert!(has(&code, r#""--%NS%camelCase""#), "22.1.0-next.5:\n{code}");
}

#[test]
fn emulated_styles_are_namespaced_before_scoping() {
    let code = compile(
        "import {Component} from '@angular/core';
@Component({selector: 'c', template: '', styles: [':host { --x: red; } p { color: var(--x); }']})
export class C {}
",
        None,
    );
    assert!(
        has(
            &code,
            "[_nghost-%COMP%] { --%NS%x: red; } p[_ngcontent-%COMP%] { color: var(--%NS%x); }"
        ),
        "got:\n{code}"
    );
}

#[test]
fn linker_namespaces_styles_and_bindings() {
    let source = r#"import * as i0 from "@angular/core";
export class MyCmp {}
MyCmp.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "22.1.0", type: MyCmp, isStandalone: true, selector: "my-cmp", ngImport: i0, template: '<div [style.--a]="v"></div>', host: { properties: { "style.--b": "v" } }, styles: [".a { --x: 1px; }"] });"#;
    let link = |version: Option<&str>| {
        let allocator = Allocator::default();
        let options = LinkOptions {
            angular_version: version.and_then(AngularVersion::parse),
            ..LinkOptions::default()
        };
        squash(&link_with_options(&allocator, source, "test.mjs", &options).code)
    };

    let code = link(None);
    assert!(has(&code, r#"ɵɵstyleProp("--%NS%a", ctx.v)"#), "template:\n{code}");
    assert!(has(&code, r#"ɵɵstyleProp("--%NS%b", ctx.v)"#), "host:\n{code}");
    assert!(has(&code, ".a[_ngcontent-%COMP%] { --%NS%x: 1px; }"), "styles:\n{code}");

    let code = link(Some("22.0.0"));
    assert!(!code.contains("%NS%"), "22.0.0:\n{code}");
}

#[test]
fn hmr_template_updates_follow_the_angular_version() {
    let source = "import {Component} from '@angular/core';
@Component({selector: 'c', template: '<div [style.--x]=\"v\"></div>'})
export class C { v = 1; }
";
    for (version, expected) in [(Some("22.0.5"), "\"--x\""), (None, "\"--%NS%x\"")] {
        let allocator = Allocator::default();
        let options = TransformOptions {
            compilation_mode: CompilationMode::Full,
            hmr: true,
            angular_version: version.and_then(AngularVersion::parse),
            ..Default::default()
        };
        let result = transform_angular_file(&allocator, "test.ts", source, Some(&options), None);
        assert!(!result.has_errors(), "unexpected errors: {:?}", result.diagnostics);
        let update = &result.template_updates["test.ts@C"];
        assert!(update.contains(expected), "{version:?}:\n{update}");
    }
}

/// An explicit `legacyOptionalChaining` reaches the HMR update too, so on v22
/// it emits the same `== null ? null` form as the ɵcmp.
#[test]
fn hmr_template_updates_follow_legacy_optional_chaining() {
    let source = "import {Component} from '@angular/core';
@Component({selector: 'c', template: '<span>{{a?.b}}</span>'})
export class C { a: any; }
";
    for (legacy, expected) in [(Some(true), "((ctx.a == null)? null: ctx.a.b)"), (None, "ctx.a?.b")]
    {
        let allocator = Allocator::default();
        let options = TransformOptions {
            compilation_mode: CompilationMode::Full,
            hmr: true,
            angular_version: AngularVersion::parse("22.3.0"),
            legacy_optional_chaining: legacy,
            ..Default::default()
        };
        let result = transform_angular_file(&allocator, "test.ts", source, Some(&options), None);
        assert!(!result.has_errors(), "unexpected errors: {:?}", result.diagnostics);
        assert!(result.code.contains(expected), "{legacy:?} ɵcmp:\n{}", result.code);
        let update = &result.template_updates["test.ts@C"];
        assert!(update.contains(expected), "{legacy:?} update:\n{update}");
    }
}

/// `bind-x` is `[x]`, so `bind-style.*` / `bind-class.*` / `bind-attr.*` are
/// split like their bracket forms (and CSS variables are namespaced).
#[test]
fn bind_prefix_splits_style_class_and_attr() {
    let code = compile(
        r#"import {Component} from '@angular/core';
@Component({selector: 'c', template: '<div bind-style.--a="v" bind-style.width.px="v" bind-class.on="v" bind-attr.role="v"></div>'})
export class C { v = 1; }
"#,
        None,
    );
    assert!(
        has(&code, r#"i0.ɵɵstyleProp("--%NS%a", ctx.v)("width", ctx.v, "px")"#),
        "style:\n{code}"
    );
    assert!(has(&code, r#"i0.ɵɵclassProp("on", ctx.v)"#), "class:\n{code}");
    assert!(has(&code, r#"i0.ɵɵattribute("role", ctx.v)"#), "attr:\n{code}");
    assert!(!code.contains("domProperty"), "no DOM property:\n{code}");
}
