//! Tests for the Angular linker: key quoting and version-dependent emit.

use oxc_allocator::Allocator;
use oxc_angular_compiler::linker::{LinkOptions, link, link_with_options};
use oxc_angular_compiler::{AngularVersion, Prerelease};
use oxc_parser::Parser;
use oxc_span::SourceType;

/// Helper to build a ɵɵngDeclareDirective source with a given inputs block.
fn make_directive_source(inputs_block: &str) -> String {
    format!(
        r#"import * as i0 from "@angular/core";
export class MyDir {{}}
MyDir.ɵdir = i0.ɵɵngDeclareDirective({{ minVersion: "14.0.0", version: "17.0.0", ngImport: i0, type: MyDir, selector: "[myDir]", inputs: {{ {inputs_block} }} }});"#
    )
}

/// Helper to build a ɵɵngDeclareDirective source with a given outputs block.
fn make_directive_source_with_outputs(outputs_block: &str) -> String {
    format!(
        r#"import * as i0 from "@angular/core";
export class MyDir {{}}
MyDir.ɵdir = i0.ɵɵngDeclareDirective({{ minVersion: "14.0.0", version: "17.0.0", ngImport: i0, type: MyDir, selector: "[myDir]", outputs: {{ {outputs_block} }} }});"#
    )
}

#[test]
fn test_link_inputs_dotted_key() {
    let allocator = Allocator::default();
    let code = make_directive_source(r#""fxFlexAlign.xs": "fxFlexAlignXs""#);
    let result = link(&allocator, &code, "test.mjs");
    insta::assert_snapshot!(result.code);
}

#[test]
fn test_link_inputs_hyphenated_key() {
    let allocator = Allocator::default();
    let code = make_directive_source(r#""fxFlexAlign.lt-sm": "fxFlexAlignLtSm""#);
    let result = link(&allocator, &code, "test.mjs");
    insta::assert_snapshot!(result.code);
}

#[test]
fn test_link_inputs_simple_identifier() {
    let allocator = Allocator::default();
    let code = make_directive_source(r#"fxFlexAlign: "fxFlexAlign""#);
    let result = link(&allocator, &code, "test.mjs");
    insta::assert_snapshot!(result.code);
}

#[test]
fn test_link_inputs_object_format_dotted_key() {
    let allocator = Allocator::default();
    let code = make_directive_source(
        r#""fxFlexAlign.xs": { classPropertyName: "fxFlexAlignXs", publicName: "fxFlexAlign.xs", isRequired: false, isSignal: false, transformFunction: null }"#,
    );
    let result = link(&allocator, &code, "test.mjs");
    insta::assert_snapshot!(result.code);
}

#[test]
fn test_link_inputs_array_format_dotted_key() {
    let allocator = Allocator::default();
    let code = make_directive_source(r#""fxFlexAlign.xs": ["fxFlexAlign.xs", "fxFlexAlignXs"]"#);
    let result = link(&allocator, &code, "test.mjs");
    insta::assert_snapshot!(result.code);
}

#[test]
fn test_link_outputs_dotted_key() {
    let allocator = Allocator::default();
    let code = make_directive_source_with_outputs(r#""activate.xs": "activateXs""#);
    let result = link(&allocator, &code, "test.mjs");
    insta::assert_snapshot!(result.code);
}

#[test]
fn test_link_outputs_hyphenated_key() {
    let allocator = Allocator::default();
    let code = make_directive_source_with_outputs(r#""activate.lt-sm": "activateLtSm""#);
    let result = link(&allocator, &code, "test.mjs");
    insta::assert_snapshot!(result.code);
}

#[test]
fn test_link_outputs_simple_identifier() {
    let allocator = Allocator::default();
    let code = make_directive_source_with_outputs(r#"activate: "activate""#);
    let result = link(&allocator, &code, "test.mjs");
    insta::assert_snapshot!(result.code);
}

#[test]
fn test_link_inputs_array_format_with_transform_function() {
    let allocator = Allocator::default();
    let code =
        make_directive_source(r#"push: ["cdkConnectedOverlayPush", "push", i0.booleanAttribute]"#);
    let result = link(&allocator, &code, "test.mjs");
    insta::assert_snapshot!(result.code);
}

/// Regression: signal form FormField directive declares
/// `controlCreate: { passThroughInput: "formField" }` in its partial metadata.
/// The linker must emit `ɵɵControlFeature("formField")` in the features array,
/// otherwise `DirectiveDef.controlDef` is never set and the runtime
/// `ɵɵcontrolCreate()` / `ɵɵcontrol()` instructions become no-ops.
/// See voidzero-dev/oxc-angular-compiler#229.
#[test]
fn test_link_control_feature_pass_through_input() {
    let allocator = Allocator::default();
    let code = r#"import * as i0 from "@angular/core";
export class FormField {}
FormField.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "21.2.8", ngImport: i0, type: FormField, selector: "[formField]", inputs: { field: { classPropertyName: "field", publicName: "formField", isRequired: true, isSignal: true, transformFunction: null } }, controlCreate: { passThroughInput: "formField" }, isStandalone: true, isSignal: true });"#;
    let result = link(&allocator, code, "test.mjs");
    insta::assert_snapshot!(result.code);
}

#[test]
fn test_link_control_feature_null_pass_through_input() {
    let allocator = Allocator::default();
    let code = r#"import * as i0 from "@angular/core";
export class MyControl {}
MyControl.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "21.2.8", ngImport: i0, type: MyControl, selector: "[myControl]", controlCreate: { passThroughInput: null }, isStandalone: true, isSignal: true });"#;
    let result = link(&allocator, code, "test.mjs");
    insta::assert_snapshot!(result.code);
}

/// Helper to build a ɵɵngDeclareComponent source with a given `styles` array.
fn make_component_source_with_styles(styles: &str) -> String {
    format!(
        r#"import * as i0 from "@angular/core";
export class MyCmp {{}}
MyCmp.ɵcmp = i0.ɵɵngDeclareComponent({{ minVersion: "14.0.0", version: "17.0.0", ngImport: i0, type: MyCmp, selector: "my-cmp", template: "<div></div>", styles: [{styles}] }});"#
    )
}

#[test]
fn test_link_styles_template_literal_matches_string_literal() {
    for (template_styles, string_styles) in [
        ("`.a { color: red }`", r#"".a { color: red }""#),
        (r#"`.a { content: "\\f101\n" }`"#, r#"".a { content: \"\\f101\n\" }""#),
    ] {
        let allocator = Allocator::default();
        let template =
            link(&allocator, &make_component_source_with_styles(template_styles), "test.mjs");
        let string =
            link(&allocator, &make_component_source_with_styles(string_styles), "test.mjs");
        assert!(template.code.contains("styles: ["), "styles dropped:\n{}", template.code);
        assert_eq!(template.code, string.code);
    }
}

#[test]
fn test_link_host_bindings_template_literal_matches_string_literal() {
    let make = |prop: &str, listener: &str| {
        format!(
            r#"import * as i0 from "@angular/core";
export class MyDir {{}}
MyDir.ɵdir = i0.ɵɵngDeclareDirective({{ minVersion: "14.0.0", version: "17.0.0", ngImport: i0, type: MyDir, selector: "[myDir]", host: {{ properties: {{ "id": {prop} }}, listeners: {{ "click": {listener} }} }} }});"#
        )
    };
    let allocator = Allocator::default();
    let template = link(&allocator, &make("`this.dirId`", "`onClick($event)`"), "test.mjs");
    let string = link(&allocator, &make(r#""this.dirId""#, r#""onClick($event)""#), "test.mjs");
    assert!(template.code.contains("dirId"), "host property dropped:\n{}", template.code);
    assert!(template.code.contains("onClick"), "host listener dropped:\n{}", template.code);
    assert_eq!(template.code, string.code);
}

/// Static `host.attributes` values rewritten as template literals keep their
/// cooked value and emit byte-identical hostAttrs to the quoted form.
#[test]
fn test_link_host_attributes_template_literal_matches_string_literal() {
    let make = |value: &str| {
        format!(
            r#"import * as i0 from "@angular/core";
export class MyDir {{}}
MyDir.ɵdir = i0.ɵɵngDeclareDirective({{ minVersion: "14.0.0", version: "17.0.0", ngImport: i0, type: MyDir, selector: "[myDir]", host: {{ attributes: {{ "aria-label": {value} }} }} }});"#
        )
    };
    let allocator = Allocator::default();
    let template = link(&allocator, &make(r#"`say "hi"`"#), "test.mjs");
    let string = link(&allocator, &make(r#""say \"hi\"""#), "test.mjs");
    assert!(
        template.code.contains(r#"hostAttrs: ["aria-label", "say \"hi\""]"#),
        "host attribute dropped or unescaped:\n{}",
        template.code
    );
    assert_eq!(template.code, string.code);
}

/// `inputs` values rewritten as template literals are treated like string
/// literals. For the aliased array form `[publicName, classPropertyName]` this
/// preserves the declaration-format detection — otherwise the array would be
/// passed through verbatim and the runtime would read the public name as
/// `InputFlags`. The names are printed as new string literals, as Angular's
/// linker reads them (`getString()`), so every form is byte-identical.
#[test]
fn test_link_inputs_template_literal_matches_string_literal() {
    // Simple value form: same emitted output either way.
    let allocator = Allocator::default();
    let template = link(&allocator, &make_directive_source(r#"prop: `publicProp`"#), "test.mjs");
    let string = link(&allocator, &make_directive_source(r#"prop: "publicProp""#), "test.mjs");
    assert_eq!(template.code, string.code);

    // Aliased array form: the first template-literal element must be recognised
    // as a string so the [0, ...] flags element is inserted.
    let allocator = Allocator::default();
    let template =
        link(&allocator, &make_directive_source(r#"prop: [`publicProp`, `prop`]"#), "test.mjs");
    assert!(
        template.code.contains(r#"prop: [0, "publicProp", "prop"]"#),
        "aliased input lost its InputFlags element:\n{}",
        template.code
    );
    let string =
        link(&allocator, &make_directive_source(r#"prop: ["publicProp", "prop"]"#), "test.mjs");
    assert!(
        string.code.contains(r#"prop: [0, "publicProp", "prop"]"#),
        "quoted input changed behaviour:\n{}",
        string.code
    );
    assert_eq!(template.code, string.code);

    // Object format: publicName/classPropertyName may also be template literals.
    let allocator = Allocator::default();
    let template = link(
        &allocator,
        &make_directive_source(
            r#"prop: { classPropertyName: `prop`, publicName: `publicProp`, isRequired: false, isSignal: false, transformFunction: null }"#,
        ),
        "test.mjs",
    );
    let string = link(
        &allocator,
        &make_directive_source(
            r#"prop: { classPropertyName: "prop", publicName: "publicProp", isRequired: false, isSignal: false, transformFunction: null }"#,
        ),
        "test.mjs",
    );
    assert_eq!(template.code, string.code);
}

/// `deps: "invalid"` rewritten as a template literal still selects the
/// ɵɵinvalidFactory path instead of falling through to `new Type()`.
#[test]
fn test_link_factory_invalid_deps_template_literal() {
    let allocator = Allocator::default();
    let code = r#"
import * as i0 from "@angular/core";
class MyService {
}
MyService.ɵfac = i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, deps: `invalid`, target: i0.ɵɵFactoryTarget.Injectable });
"#;
    let result = link(&allocator, code, "test.mjs");
    assert!(result.linked);
    assert!(result.code.contains("ɵɵinvalidFactory"), "deps not invalid:\n{}", result.code);
}

/// A component with `[src]` bindings on `img`, `video` and `a` (control), plus a safe read.
const SRC_BINDINGS_COMPONENT: &str = r#"
import * as i0 from "@angular/core";
class Media {
}
Media.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "21.0.0", type: Media, isStandalone: true, selector: "x-media", ngImport: i0, template: '<img [src]="url"><video [src]="url"></video><a [href]="url">{{ item?.label }}</a>' });
"#;

/// A directive binding `src` on its `img` host element.
const SRC_HOST_DIRECTIVE: &str = r#"
import * as i0 from "@angular/core";
class ImgSrc {
}
ImgSrc.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "21.0.0", type: ImgSrc, isStandalone: true, selector: "img[imgSrc]", host: { properties: { "src": "url" } }, ngImport: i0 });
"#;

/// A component whose host binding and template both read `item?.label`.
const SAFE_NAV_HOST_COMPONENT: &str = r#"
import * as i0 from "@angular/core";
class Item {
}
Item.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "21.0.0", type: Item, isStandalone: true, selector: "x-item", host: { properties: { "title": "item?.label" } }, ngImport: i0, template: '<span>{{ item?.label }}</span>' });
"#;

/// A component whose `@if` block has a single namespaced root element.
const SVG_BLOCK_ROOT_COMPONENT: &str = r#"
import * as i0 from "@angular/core";
class Shape {
}
Shape.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "21.0.0", type: Shape, isStandalone: true, selector: "x-shape", ngImport: i0, template: '@if (show) { <svg:rect></svg:rect> }' });
"#;

fn link_for_version(code: &str, version: Option<AngularVersion>) -> String {
    let allocator = Allocator::default();
    let options = LinkOptions { angular_version: version, ..LinkOptions::default() };
    let result = link_with_options(&allocator, code, "test.mjs", &options);
    assert!(result.linked);
    result.code
}

/// Angular before 22.2.2 sanitizes `img|src` and `video|src` as URLs, and its runtime relies
/// on that sanitizer to unwrap `SafeUrl`s. The linker must honor the application's version.
#[test]
fn test_link_sanitizes_img_video_src_before_22_2_2() {
    for version in [AngularVersion::new(21, 2, 0), AngularVersion::new(22, 2, 1)] {
        let code = link_for_version(SRC_BINDINGS_COMPONENT, Some(version));
        assert_eq!(
            code.matches(r#"ɵɵdomProperty("src",ctx.url,i0.ɵɵsanitizeUrl)"#).count(),
            2,
            "{version:?}: img and video src must be sanitized:\n{code}"
        );
        assert!(code.contains(r#"ɵɵdomProperty("href",ctx.url,i0.ɵɵsanitizeUrl)"#), "{code}");
    }
}

/// Angular 22.2.2 removed `img|src` and `video|src` from the URL security context
/// (angular/angular@439ff1bdf4). An unset version keeps assuming the latest Angular.
#[test]
fn test_link_does_not_sanitize_img_video_src_from_22_2_2() {
    for version in [Some(AngularVersion::new(22, 2, 2)), None] {
        let code = link_for_version(SRC_BINDINGS_COMPONENT, version);
        assert_eq!(
            code.matches(r#"ɵɵdomProperty("src",ctx.url)"#).count(),
            2,
            "{version:?}: img and video src must not be sanitized:\n{code}"
        );
        assert!(code.contains(r#"ɵɵdomProperty("href",ctx.url,i0.ɵɵsanitizeUrl)"#), "{code}");
    }

    let allocator = Allocator::default();
    let default_link = link(&allocator, SRC_BINDINGS_COMPONENT, "test.mjs").code;
    assert_eq!(default_link, link_for_version(SRC_BINDINGS_COMPONENT, None));
}

/// Checks that the application's version reaches the directive host path. 22.0.8 still
/// picks the sanitizer from the `img` selector (`img|src` is a URL there); from 22.1.0 the
/// binding is checked against every concrete host (angular/angular@d06e3748b7), so `src`
/// defers the URL / resource URL choice to runtime.
#[test]
fn test_link_host_src_binding_respects_angular_version() {
    let code = link_for_version(SRC_HOST_DIRECTIVE, Some(AngularVersion::new(22, 0, 8)));
    assert!(
        code.contains(r#"ɵɵdomProperty("src",ctx.url,i0.ɵɵsanitizeUrl)"#),
        "22.0.8 must sanitize `img|src` from the selector:\n{code}"
    );
    for version in [Some(AngularVersion::new(22, 2, 1)), None] {
        let code = link_for_version(SRC_HOST_DIRECTIVE, version);
        assert!(
            code.contains(r#"ɵɵdomProperty("src",ctx.url,i0.ɵɵsanitizeUrlOrResourceUrl)"#),
            "{version:?} must sanitize `src` for any concrete host:\n{code}"
        );
    }
}

/// Component host bindings follow the application's version (`ɵɵhostProperty` before 20,
/// `ɵɵdomProperty` from 20) but keep legacy `?.`, matching Angular's linker on a 21.0.0
/// declaration with `@angular/compiler` 19.2.0 and 22.2.1.
#[test]
fn test_link_component_host_respects_angular_version() {
    let v19 = link_for_version(SAFE_NAV_HOST_COMPONENT, Some(AngularVersion::new(19, 2, 0)));
    assert!(
        v19.contains(r#"ɵɵhostProperty("title",((ctx.item == null)? null: ctx.item.label))"#),
        "19.2.0: component host must use ɵɵhostProperty with legacy `?.`:\n{v19}"
    );
    let v22 = link_for_version(SAFE_NAV_HOST_COMPONENT, Some(AngularVersion::new(22, 2, 1)));
    assert!(
        v22.contains(r#"ɵɵdomProperty("title",((ctx.item == null)? null: ctx.item.label))"#),
        "22.2.1: component host must use ɵɵdomProperty with legacy `?.`:\n{v22}"
    );
}

/// The application's version reaches template ingest: Angular 22.2.2 strips the namespace
/// from a control-flow block's root tag (angular/angular@0244a1cb3), earlier versions keep it.
#[test]
fn test_link_block_root_tag_respects_angular_version() {
    let before = link_for_version(SVG_BLOCK_ROOT_COMPONENT, Some(AngularVersion::new(22, 2, 1)));
    assert!(
        before.contains(r#"ɵɵconditionalCreate(0,Shape_Conditional_0_Template,1,0,":svg:rect")"#),
        "22.2.1: block root tag must keep its namespace:\n{before}"
    );
    let after = link_for_version(SVG_BLOCK_ROOT_COMPONENT, Some(AngularVersion::new(22, 2, 2)));
    assert!(
        after.contains(r#"ɵɵconditionalCreate(0,Shape_Conditional_0_Template,1,0,"rect")"#),
        "22.2.2: block root tag must drop its namespace:\n{after}"
    );
}

/// Angular's linker derives `?.` semantics from the declaration's own `version`, so passing the
/// application's version must not switch linked templates to native optional chaining.
#[test]
fn test_link_angular_version_keeps_legacy_safe_navigation() {
    for version in [Some(AngularVersion::new(22, 2, 1)), None] {
        let code = link_for_version(SRC_BINDINGS_COMPONENT, version);
        assert!(code.contains("== null)? null: ctx.item.label"), "{version:?}:\n{code}");
        assert!(!code.contains("ctx.item?.label"), "{version:?}:\n{code}");
    }
}

/// Keys and values with a lone surrogate (`'\uD800'`) have no `&str`: they are
/// written with the escape, not with a lossy rendering.
#[test]
fn test_link_keeps_lone_surrogates() {
    let allocator = Allocator::default();
    let code = r#"import * as i0 from "@angular/core";
export class MyDir {}
MyDir.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "17.0.0", ngImport: i0, type: MyDir, selector: "[myDir]", inputs: { '\uD800': "pub", ok: '\uDC00', '\uD801': ["pub", "priv"], '\uD802': { classPropertyName: '\uD802', publicName: "p", isRequired: false, isSignal: true, transformFunction: null }, named: { classPropertyName: "named", publicName: '\uDC01', isRequired: false, isSignal: false, transformFunction: null } }, host: { attributes: { '\uD800': "v", title: '\uDBFF' } } });"#;
    let result = link(&allocator, code, "test.mjs");
    assert!(
        result.code.contains(
            r#"inputs: { "\uD800": [0, "pub", "\uD800"], ok: [0, "\uDC00", "ok"], "\uD801": [0, "pub", "priv"], "\uD802": [1, "p", "\uD802"], named: [0, "\uDC01", "named"] }"#
        ),
        "inputs changed:\n{}",
        result.code
    );
    assert!(
        result.code.contains(r#"hostAttrs: ["\uD800", "v", "title", '\uDBFF']"#),
        "hostAttrs changed:\n{}",
        result.code
    );
}

/// Babel's linker links every declaration call; Deepkit's runtime types keep a copy of each static initializer in a
/// `__type` array, whose declarations must not stay unlinked (their `ngImport: i0` keeps all of @angular/core)
#[test]
fn test_link_declarations_nested_in_arrays_and_objects() {
    let allocator = Allocator::default();
    let code = r#"import * as i0 from "@angular/core";
class Cmp {
    static { this.ɵfac = i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "20.0.4", ngImport: i0, type: Cmp, deps: [], target: i0.ɵɵFactoryTarget.Component }); }
    static { this.__type = ['ɵfac', function () { return i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "20.0.4", ngImport: i0, type: Cmp, deps: [], target: i0.ɵɵFactoryTarget.Component }); }]; }
}
const table = { factory: () => i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "20.0.4", ngImport: i0, type: Cmp, deps: [], target: i0.ɵɵFactoryTarget.Component }) };
"#;
    let result = link(&allocator, code, "test.mjs");
    assert!(result.linked);
    assert!(!result.code.contains("ɵɵngDeclare"), "every declaration links:\n{}", result.code);
    assert!(!result.code.contains("ngImport"), "{}", result.code);
}

/// Like Babel's linker, every call is visited, whatever expression or statement holds it.
#[test]
fn test_link_declarations_in_any_position() {
    let d = r#"i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "22.0.0", ngImport: i0, type: Svc, providedIn: "root" })"#;
    let positions = [
        format!("(function () {{ Svc.ɵprov = {d}; }})();"),
        format!("(() => {{ Svc.ɵprov = {d}; }})();"),
        format!("f(...[{d}]);"),
        format!("if ({d}) {{}}"),
        format!("for (let x = {d}; {d}; {d}) break;"),
        format!("for (const x of [{d}]);"),
        format!("switch ({d}) {{ case {d}: break; }}"),
        format!("class A extends ({d}, Object) {{ [{d}] = 1; static accessor p = {d}; }}"),
        format!("({{ [{d}]: 1 }});"),
        format!("tag`${{{d}}}`;"),
        format!("f?.({d}); a?.[{d}];"),
        format!("function* g(a = {d}) {{ yield {d}; }}"),
        format!("const {{ a = {d} }} = {{}}; x[{d}] = 1;"),
    ];
    for position in positions {
        let allocator = Allocator::default();
        let code = format!("import * as i0 from \"@angular/core\";\nclass Svc {{}}\n{position}\n");
        let result = link(&allocator, &code, "test.mjs");
        assert!(!result.code.contains("ɵɵngDeclare"), "every declaration links:\n{}", result.code);
    }
}

/// A linked factory is a `function` expression, so where it starts a longer statement it gets parentheses, like
/// Babel's output: `function X_Factory() {}.x;` would not parse, and `export default function … + ""` would
/// export the function
#[test]
fn test_link_factory_starting_a_statement_keeps_its_meaning() {
    let d = r#"i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "20.0.4", ngImport: i0, type: X, deps: [], target: i0.ɵɵFactoryTarget.Injectable })"#;
    for (position, expected) in [
        (format!("let y = 1\n{d}.x;"), "let y = 1\n;(function X_Factory("),
        (format!("{d} + 1;"), "\n;(function X_Factory("),
        (format!("{d}.call(null);"), "\n;(function X_Factory("),
        (format!("export default {d} + \"\";"), "export default (function X_Factory("),
        // a bare body gets no `;`, which would become the body itself
        (format!("if (c) {d}.x;"), "if (c) (function X_Factory("),
        (format!("if (c) {{}} else {d}.x;"), "else (function X_Factory("),
        (format!("l: {d}.x;"), "l: (function X_Factory("),
        (format!("switch (c) {{ case 1: {d}.x; }}"), "case 1: ;(function X_Factory("),
        (format!("const f = () => {d}.x;"), "const f = () => function X_Factory("),
        // nor does `@function …`
        (format!("@{d} class Y {{}}"), "@(function X_Factory("),
        // the whole statement, or not its start: as before
        (format!("{d};"), "\nfunction X_Factory("),
        (format!("const z = {d}.x;"), "const z = function X_Factory("),
    ] {
        let allocator = Allocator::default();
        let code = format!("import * as i0 from \"@angular/core\";\nclass X {{}}\n{position}\n");
        let result = link(&allocator, &code, "test.mjs");
        assert!(result.code.contains(expected), "expected `{expected}`:\n{}", result.code);
        let reparsed = Parser::new(&allocator, &result.code, SourceType::mjs()).parse();
        assert!(reparsed.diagnostics.is_empty(), "{}", result.code);
    }
}

/// Every `ɵɵdefine*` call carries `/*@__PURE__*/`, like the output of Angular's
/// babel linker (`@angular/compiler-cli/linker/babel` 22.2.3) on these declarations.
/// Factories (function expressions) and `ɵsetClassMetadata` get no annotation.
#[test]
fn test_link_define_calls_are_pure() {
    let allocator = Allocator::default();
    let code = r#"import * as i0 from "@angular/core";
class Svc {
  static ɵfac = i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "21.0.0", ngImport: i0, type: Svc, deps: [], target: i0.ɵɵFactoryTarget.Injectable });
  static ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "21.0.0", ngImport: i0, type: Svc, providedIn: "root" });
}
class Auto {
  static ɵprov = i0.ɵɵngDeclareService({ minVersion: "21.0.0", version: "21.0.0", ngImport: i0, type: Auto });
}
class Mod {
  static ɵmod = i0.ɵɵngDeclareNgModule({ minVersion: "14.0.0", version: "21.0.0", ngImport: i0, type: Mod, id: "foo" });
  static ɵinj = i0.ɵɵngDeclareInjector({ minVersion: "12.0.0", version: "21.0.0", ngImport: i0, type: Mod });
}
class P {
  static ɵpipe = i0.ɵɵngDeclarePipe({ minVersion: "14.0.0", version: "21.0.0", ngImport: i0, type: P, isStandalone: true, name: "p" });
}
class D {
  static ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "21.0.0", type: D, isStandalone: true, selector: "[d]", ngImport: i0 });
}
class C {
  static ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "21.0.0", type: C, isStandalone: true, selector: "c", ngImport: i0, template: "<b>{{x}}</b>" });
}
i0.ɵɵngDeclareClassMetadata({ minVersion: "12.0.0", version: "21.0.0", ngImport: i0, type: C, decorators: [{ type: i0.Component, args: [{ selector: "c" }] }] });
"#;
    let result = link(&allocator, code, "test.mjs");
    for define in [
        "defineInjectable",
        "defineService",
        "defineNgModule",
        "defineInjector",
        "definePipe",
        "defineDirective",
        "defineComponent",
    ] {
        let pure = format!("/*@__PURE__*/ i0.ɵɵ{define}(");
        assert!(result.code.contains(&pure), "missing `{pure}`:\n{}", result.code);
        assert_eq!(
            result.code.matches(&format!("ɵɵ{define}(")).count(),
            1,
            "unexpected `{define}` calls:\n{}",
            result.code
        );
    }
    // `registerNgModuleType` is a side effect: only the define call inside the IIFE is pure.
    assert!(
        result.code.contains(
            r#"(function () { i0.ɵɵregisterNgModuleType(Mod, "foo"); return /*@__PURE__*/ i0.ɵɵdefineNgModule("#
        ),
        "{}",
        result.code
    );
    assert!(result.code.contains("static ɵfac = function Svc_Factory("), "{}", result.code);
    assert!(result.code.contains("ngDevMode) && i0.ɵsetClassMetadata(C,"), "{}", result.code);
}

/// When the linker wraps a define call in an IIFE to declare template or host
/// binding functions and pooled constants (where `ngImport` is bound in an arrow
/// function, which cannot hold shared constants), the IIFE itself is annotated:
/// an unannotated IIFE would keep unused classes alive.
#[test]
fn test_link_declaration_iife_is_pure() {
    let allocator = Allocator::default();
    let code = r#"((i0) => {
class C {
  static ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "21.0.0", type: C, isStandalone: true, selector: "c", ngImport: i0, template: "<b>{{x}}</b><ng-template><i>{{y}}</i></ng-template>" });
}
class D {
  static ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "21.0.0", type: D, isStandalone: true, selector: "[d]", ngImport: i0, host: { properties: { "style": "{ width: w }" } } });
}
})(core);
"#;
    let result = link(&allocator, code, "test.mjs");
    assert!(result.code.contains("static ɵcmp = /*@__PURE__*/ (function () {"), "{}", result.code);
    assert!(result.code.contains("static ɵdir = /*@__PURE__*/ (function () {"), "{}", result.code);
    assert!(result.code.contains("return /*@__PURE__*/ i0.ɵɵdefineComponent("), "{}", result.code);
    assert!(result.code.contains("return /*@__PURE__*/ i0.ɵɵdefineDirective("), "{}", result.code);
}

/// `styleAttribute` is parsed like Angular's `parse_extracted_styles` phase: `;` and `:`
/// inside quotes or parentheses do not split, and property names are hyphenated. The
/// expected `hostAttrs` are Angular 22.2.3's babel linker output for the same declaration.
#[test]
fn test_link_host_style_attribute_respects_quotes_and_parens() {
    let allocator = Allocator::default();
    let code = r#"import * as i0 from "@angular/core";
class D {
  static ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "21.0.0", type: D, isStandalone: true, selector: "[d]", host: { styleAttribute: "background: url('a;b'); font-family: \"Foo;Bar\", serif; backgroundColor: blue" }, ngImport: i0 });
}
"#;
    let result = link(&allocator, code, "test.mjs");
    assert!(
        result.code.contains(
            r#"hostAttrs: [2, "background", "url('a;b')", "font-family", "\"Foo;Bar\", serif", "background-color", "blue"]"#
        ),
        "{}",
        result.code
    );
}

/// Zero-based line of the first line starting with `prefix`.
fn line_starting_with(text: &str, prefix: &str) -> u32 {
    text.lines().position(|line| line.starts_with(prefix)).unwrap() as u32
}

/// With `sourcemap`, the linker returns a map from the linked code back to the
/// input; code after a replaced declaration maps to its original line even when
/// the replacement spans more lines than the declaration.
#[test]
fn test_link_sourcemap() {
    let code = r#"import * as i0 from "@angular/core";
class P {
  static ɵfac = i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "21.0.0", ngImport: i0, type: P, deps: [], target: i0.ɵɵFactoryTarget.Pipe });
  static ɵpipe = i0.ɵɵngDeclarePipe({ minVersion: "14.0.0", version: "21.0.0", ngImport: i0, type: P, isStandalone: true, name: "p" });
}
export { P };
"#;
    let allocator = Allocator::default();
    assert!(link(&allocator, code, "p.mjs").map.is_none(), "no map unless requested");

    let options = LinkOptions { sourcemap: true, ..LinkOptions::default() };
    let result = link_with_options(&allocator, code, "p.mjs", &options);
    assert!(result.linked);
    let map = result.map.expect("sourcemap requested");
    let map = oxc_sourcemap::SourceMap::from_json_string(&map).unwrap();
    assert_eq!(map.get_sources().collect::<Vec<_>>(), [Some("p.mjs")]);

    let src_line = line_starting_with(code, "export");
    let out_line = line_starting_with(&result.code, "export");
    assert_ne!(src_line, out_line, "the factory should add lines:\n{}", result.code);
    assert!(
        map.get_tokens().any(|t| t.get_dst_line() == out_line
            && t.get_dst_col() == 0
            && t.get_src_line() == src_line
            && t.get_src_col() == 0),
        "`export` line {out_line} should map to source line {src_line}:\n{}",
        result.code
    );
}

#[test]
fn test_link_escapes_metadata_strings() {
    let code = r#"import * as i0 from "@angular/core";
export class P {}
P.ɵpipe = i0.ɵɵngDeclarePipe({ minVersion: "14.0.0", version: "21.0.0", ngImport: i0, type: P, isStandalone: true, name: 'a"+x+"' });
export class D {}
D.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "21.0.0", ngImport: i0, type: D, isStandalone: true, selector: "[t='a\\b']", inputs: { 'a.b"c': "c" }, host: { classAttribute: 'k"+x+"' }, controlCreate: { passThroughInput: 'f"+x+"' } });
"#;
    let allocator = Allocator::default();
    let result = link(&allocator, code, "test.mjs");
    assert!(result.linked);
    for expected in [
        r#"name: "a\"+x+\"""#,
        r#"selectors: [["", "t", "a\\b"]]"#,
        r#"inputs: { "a.b\"c": [0, "c", "a.b\"c"] }"#,
        r#"hostAttrs: [1, "k\"+x+\""]"#,
        r#"ɵɵControlFeature("f\"+x+\"")"#,
    ] {
        assert!(result.code.contains(expected), "missing `{expected}` in\n{}", result.code);
    }
}

#[test]
fn test_link_defer_block_dependencies() {
    // `deferBlockDependencies` follows the binder's block order: the outer
    // block, the block nested in it, the block in its placeholder, then the
    // next top-level block.
    let code = r#"import * as i0 from "@angular/core";
export class C {}
C.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "17.0.0", version: "22.2.2", ngImport: i0, type: C, isStandalone: true, selector: "c", template: "@defer { <lazy-cmp/> @defer { <b-b></b-b> } } @placeholder { @defer { <i-i></i-i> } } @defer (on idle) { <x-y/> }", deferBlockDependencies: [() => [import("./lazy").then(m => m.LazyCmp)], null, () => [import("./b").then(m => m.B)], () => [import("./x").then(m => m.X), import("./y").then(m => m.Y)]] });
"#;
    let allocator = Allocator::default();
    let result = link(&allocator, code, "test.mjs");
    assert!(result.linked);
    let linked: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    // Fragments of the TS linker's output.
    for expected in [
        r#"constC_Defer_2_DepsFn=()=>[import("./lazy").then(m=>m.LazyCmp)];"#,
        r#"constC_Defer_5_DepsFn=()=>[import("./x").then(m=>m.X),import("./y").then(m=>m.Y)];"#,
        r#"constC_DeferPlaceholder_1_Defer_1_DepsFn=()=>[import("./b").then(m=>m.B)];"#,
        "i0.ɵɵdefer(2,1);",
        "i0.ɵɵdefer(1,0,C_DeferPlaceholder_1_Defer_1_DepsFn);",
        "i0.ɵɵdefer(2,0,C_Defer_2_DepsFn,null,1);",
        "i0.ɵɵdefer(5,4,C_Defer_5_DepsFn);",
    ] {
        assert!(linked.contains(expected), "missing `{expected}` in\n{}", result.code);
    }
}

#[test]
fn test_link_defer_block_dependencies_in_parentheses() {
    // Babel's AST has no parentheses: `(null)` is a null entry, and an entry is
    // emitted without the parentheses around it, as the TS linker does.
    let code = r#"import * as i0 from "@angular/core";
export class C {}
C.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "17.0.0", version: "22.2.2", ngImport: i0, type: C, isStandalone: true, selector: "c", template: "@defer { m1 } @defer { m2 }", deferBlockDependencies: [(() => [import("./a")]), (null)] });
"#;
    let allocator = Allocator::default();
    let result = link(&allocator, code, "test.mjs");
    assert!(result.linked);
    let linked: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    // Fragments of the TS linker's output.
    for expected in [
        r#"constC_Defer_1_DepsFn=()=>[import("./a")];"#,
        "i0.ɵɵdefer(1,0,C_Defer_1_DepsFn);",
        "i0.ɵɵdefer(4,3);",
    ] {
        assert!(linked.contains(expected), "missing `{expected}` in\n{}", result.code);
    }
    assert!(!linked.contains("C_Defer_4_DepsFn"), "{}", result.code);
}

#[test]
fn test_link_query_predicate_splits_refs() {
    // Angular's `getQueryPredicate` splits each string of the predicate on `,`
    // and trims each part, keeping the empty ones, as ngtsc 22.2.3 partial
    // output linked by Angular 22.2.3's linker shows.
    let code = r#"import * as i0 from "@angular/core";
export class C {}
C.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "22.2.2", ngImport: i0, type: C, isStandalone: true, selector: "c", queries: [{ propertyName: "a", predicate: ["y, z"] }], viewQueries: [{ propertyName: "b", first: true, predicate: ["x, "], descendants: true }], template: "" });
"#;
    let allocator = Allocator::default();
    let result = link(&allocator, code, "test.mjs");
    assert!(result.linked);
    let linked: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(linked.contains(r#"const_c0=["y","z"];const_c1=["x",""];"#), "{}", result.code);
    assert!(linked.contains("ɵɵcontentQuery(dirIndex,_c0,4)"), "{}", result.code);
    assert!(linked.contains("ɵɵviewQuery(_c1,5)"), "{}", result.code);
}

#[test]
fn test_link_component_pools_query_predicates() {
    // Angular's linker pools string predicates like ngtsc, with the
    // component's one pool: content queries, then view queries, then the host
    // bindings' constants, then the template's, which reuses `["*"]`.
    let code = r#"import * as i0 from "@angular/core";
export class C {}
C.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "17.2.0", version: "22.2.2", type: C, isStandalone: true, selector: "c", host: { properties: { "attr.a": "[1, 2]" } }, queries: [{ propertyName: "c", first: true, predicate: ["y"], descendants: true }], viewQueries: [{ propertyName: "s", first: true, predicate: ["z"], descendants: true, isSignal: true }, { propertyName: "q", first: true, predicate: ["*"], descendants: true }, { propertyName: "t", first: true, predicate: TemplateRef, descendants: true }, { propertyName: "r", first: true, predicate: ["z"], descendants: true }], ngImport: i0, template: '<ng-content></ng-content>', isInline: true });
"#;
    let allocator = Allocator::default();
    let result = link(&allocator, code, "test.mjs");
    assert!(result.linked);
    let linked: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    // Fragments of the TS linker's output.
    for expected in [
        r#"const_c0=["y"];const_c1=["z"];const_c2=["*"];const_c3=()=>[1,2];"#,
        "i0.ɵɵcontentQuery(dirIndex,_c0,5);",
        "i0.ɵɵviewQuerySignal(ctx.s,_c1,5);",
        "i0.ɵɵviewQuery(_c2,5)(TemplateRef,5)(_c1,5);",
        "i0.ɵɵattribute(\"a\",i0.ɵɵpureFunction0(1,_c3));",
        "ngContentSelectors:_c2,",
    ] {
        assert!(linked.contains(expected), "missing `{expected}` in\n{}", result.code);
    }
}

#[test]
fn test_link_directive_pools_query_predicates() {
    // As in a component, the predicates are pooled before the host bindings'
    // constants.
    let code = r#"import * as i0 from "@angular/core";
export class D {}
D.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "22.2.2", type: D, isStandalone: true, selector: "[d]", host: { properties: { "attr.a": "[1, 2]" } }, queries: [{ propertyName: "c", first: true, predicate: ["y"], descendants: true }, { propertyName: "cs", predicate: ["y, z"] }], viewQueries: [{ propertyName: "q", first: true, predicate: ["y"], descendants: true }], ngImport: i0 });
"#;
    let allocator = Allocator::default();
    let result = link(&allocator, code, "test.mjs");
    assert!(result.linked);
    let linked: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    // Fragments of the TS linker's output.
    for expected in [
        r#"const_c0=["y"];const_c1=["y","z"];const_c2=()=>[1,2];"#,
        "i0.ɵɵcontentQuery(dirIndex,_c0,5)(dirIndex,_c1,4);",
        "i0.ɵɵviewQuery(_c0,5);",
        "i0.ɵɵattribute(\"a\",i0.ɵɵpureFunction0(1,_c2));",
    ] {
        assert!(linked.contains(expected), "missing `{expected}` in\n{}", result.code);
    }
}

#[test]
fn test_link_query_predicate_pools_lone_surrogates() {
    // A predicate with a lone surrogate is split and pooled like any other, as
    // Angular 22.2.3's linker shows, so the later constants keep their names.
    let code = r#"import * as i0 from "@angular/core";
export class C {}
C.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "22.2.2", type: C, isStandalone: true, selector: "c", host: { properties: { "attr.a": "[1, 2]" } }, viewQueries: [{ propertyName: "q", first: true, predicate: ["\uD800"], descendants: true }, { propertyName: "r", first: true, predicate: ["y"], descendants: true }, { propertyName: "s", first: true, predicate: ["\uD800, z"], descendants: true }], ngImport: i0, template: "", isInline: true });
"#;
    let allocator = Allocator::default();
    let result = link(&allocator, code, "test.mjs");
    assert!(result.linked);
    let linked: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    for expected in [
        r#"const_c0=["\uD800"];const_c1=["y"];const_c2=["\uD800","z"];const_c3=()=>[1,2];"#,
        "i0.ɵɵviewQuery(_c0,5)(_c1,5)(_c2,5);",
        "i0.ɵɵattribute(\"a\",i0.ɵɵpureFunction0(1,_c3));",
    ] {
        assert!(linked.contains(expected), "missing `{expected}` in\n{}", result.code);
    }
}

#[test]
fn test_link_query_predicate_trims_like_js() {
    // The parts are trimmed with `String.prototype.trim`, which strips U+FEFF
    // but not U+0085, as Angular 22.2.3's linker shows.
    let code = r#"import * as i0 from "@angular/core";
export class C {}
C.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "22.2.2", ngImport: i0, type: C, isStandalone: true, selector: "c", viewQueries: [{ propertyName: "q", first: true, predicate: ["\uFEFFx"], descendants: true }, { propertyName: "r", first: true, predicate: ["y\u0085"], descendants: true }], template: "" });
"#;
    let allocator = Allocator::default();
    let result = link(&allocator, code, "test.mjs");
    assert!(result.linked);
    assert!(result.code.contains(r#"["x"]"#), "{}", result.code);
    assert!(result.code.contains("[\"y\u{85}\"]"), "{}", result.code);
}

/// A component (standalone by default at version 22) with the given extra metadata.
fn dom_only_component(extra: &str) -> String {
    format!(
        r#"import * as i0 from "@angular/core";
export class A {{}}
A.ɵcmp = i0.ɵɵngDeclareComponent({{ minVersion: "14.0.0", version: "22.2.2", type: A, selector: "a", ngImport: i0, template: '<div [title]="t" (click)="go()"></div>@defer {{<i></i>}}', isInline: true{extra} }});
"#
    )
}

/// Angular's linker compiles a standalone template in DomOnly mode unless it has a
/// directive, component or NgModule dependency, or a `@defer` block with dependencies,
/// as Angular 22.2.3's linker shows. DomOnly needs Angular 20.1.
#[test]
fn test_link_dom_only_template() {
    let dom_only = [
        r#"ɵɵdomElementStart(0,"div",0);"#,
        r#"ɵɵdomListener("click",functionA_Template_div_click_0_listener()"#,
        r#"ɵɵdomProperty("title",ctx.t);"#,
        r#"ɵɵdomElement(0,"i");"#,
    ];
    let full = [
        r#"ɵɵelementStart(0,"div",0);"#,
        r#"ɵɵlistener("click",functionA_Template_div_click_0_listener()"#,
        r#"ɵɵproperty("title",ctx.t);"#,
        r#"ɵɵelement(0,"i");"#,
    ];
    let cases = [
        ("", None, &dom_only),
        (r#", dependencies: [{ kind: "pipe", type: P, name: "p" }]"#, None, &dom_only),
        (", deferBlockDependencies: [null]", None, &dom_only),
        ("", Some(AngularVersion::new(20, 1, 0)), &dom_only),
        (r#", dependencies: [{ kind: "directive", type: D, selector: "d" }]"#, None, &full),
        (r#", dependencies: [{ kind: "component", type: D, selector: "d" }]"#, None, &full),
        (r#", dependencies: [{ kind: "ngmodule", type: M }]"#, None, &full),
        (r#", deferBlockDependencies: [() => [import("./x").then(m => m.X)]]"#, None, &full),
        (", isStandalone: false", None, &full),
        ("", Some(AngularVersion::new(20, 0, 0)), &full),
    ];
    for (extra, version, expected) in cases {
        let code = link_for_version(&dom_only_component(extra), version);
        let linked: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        for expected in expected {
            assert!(
                linked.contains(expected),
                "{extra} {version:?}: missing `{expected}` in\n{code}"
            );
        }
    }
}

/// Partial declarations of three classes with equal constants, as ngtsc 22.2.3 emits them.
const SHARED_CONSTANTS_FILE: &str = r#"import * as i0 from "@angular/core";
export class A {}
A.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "22.2.2", type: A, isStandalone: true, selector: "a", viewQueries: [{ propertyName: "f", first: true, predicate: ["foo"], descendants: true }, { propertyName: "b", first: true, predicate: ["bar"], descendants: true }], ngImport: i0, template: '<p i18n>Hi {{n}}</p><i [attr.x]="[1,2]"></i>@for (x of xs; track x.id) {<b>{{x}}</b>}', isInline: true });
export class B {}
B.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "22.2.2", type: B, isStandalone: true, selector: "b", viewQueries: [{ propertyName: "f", first: true, predicate: ["foo"], descendants: true }, { propertyName: "q", first: true, predicate: ["qux"], descendants: true }], ngImport: i0, template: '<p i18n>Bye {{n}}</p><i [attr.x]="[1,2]"></i>@for (x of xs; track x.id) {<u>{{x}}</u>}', isInline: true });
export class D {}
D.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "22.2.2", type: D, isStandalone: true, selector: "[d]", host: { properties: { "attr.y": "[1,2]" } }, ngImport: i0 });
"#;

/// Like Angular's linker, the declarations of a module share one constant pool: the names
/// go on across the file, equal constants are declared once, and the constants and child
/// template functions go after the imports, in the order Angular 22.2.3's linker emits them,
/// with the main template function inline.
#[test]
fn test_link_shares_constants_across_a_module() {
    let allocator = Allocator::default();
    let result = link(&allocator, SHARED_CONSTANTS_FILE, "/x/cases/main.js");
    assert!(result.linked);
    let code = &result.code;
    let linked: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    let mut last = 0;
    for expected in [
        r#"import*asi0from"@angular/core";const_c0=["foo"];const_c1=["bar"];const_c2=()=>[1,2];const_forTrack0=($index,$item)=>$item.id;functionA_For_4_Template(rf,ctx){"#,
        r#"const_c3=["qux"];functionB_For_4_Template(rf,ctx){"#,
        "exportclassA{}A.ɵcmp=/*@__PURE__*/i0.ɵɵdefineComponent({type:A,",
        "i0.ɵɵviewQuery(_c0,5)(_c1,5);",
        "i18n_0=MSG__X_CASES_MAIN_JS_0",
        "template:functionA_Template(rf,ctx){",
        r#"i0.ɵɵrepeaterCreate(3,A_For_4_Template,2,1,"b",null,_forTrack0);"#,
        r#"i0.ɵɵattribute("x",i0.ɵɵpureFunction0(2,_c2));"#,
        "exportclassB{}B.ɵcmp=/*@__PURE__*/i0.ɵɵdefineComponent({type:B,",
        "i0.ɵɵviewQuery(_c0,5)(_c3,5);",
        "i18n_1=MSG__X_CASES_MAIN_JS_1",
        r#"i0.ɵɵrepeaterCreate(3,B_For_4_Template,2,1,"u",null,_forTrack0);"#,
        r#"i0.ɵɵattribute("x",i0.ɵɵpureFunction0(2,_c2));"#,
        "exportclassD{}D.ɵdir=/*@__PURE__*/i0.ɵɵdefineDirective({type:D,",
        r#"i0.ɵɵattribute("y",i0.ɵɵpureFunction0(1,_c2));"#,
    ] {
        let Some(at) = linked[last..].find(expected) else {
            panic!("missing `{expected}` after byte {last} in\n{code}");
        };
        last += at + expected.len();
    }
    assert!(!code.contains("(function ()"), "no IIFE:\n{code}");
}

/// A long style is inline on its first use and shared from its second, across the
/// declarations of a module: as in Angular 22.2.3's linker output, a first use in an
/// earlier declaration stays inline, and the constants go after the imports.
#[test]
fn test_link_shares_long_styles_across_a_module() {
    let a = ".a { color: red; background: blue; border: 1px solid green; padding: 4px; }";
    let b = ".b { color: red; background: blue; border: 1px solid green; padding: 4px; }";
    let component = |name: &str, styles: &[&str]| {
        let styles: Vec<String> = styles.iter().map(|style| format!("{style:?}")).collect();
        format!(
            r#"export class {name} {{}}
{name}.ɵcmp = i0.ɵɵngDeclareComponent({{ minVersion: "14.0.0", version: "22.2.2", type: {name}, isStandalone: true, selector: "{name}", ngImport: i0, template: "<p></p>", isInline: true, styles: [{}] }});
"#,
            styles.join(", ")
        )
    };
    let code = format!(
        "import * as i0 from \"@angular/core\";\n// comment\n{}{}{}",
        component("A", &[a, b]),
        component("B", &[b, b, a]),
        component("C", &[a])
    );
    let allocator = Allocator::default();
    let result = link(&allocator, &code, "test.mjs");
    assert!(result.linked);
    let scoped_a = r#"".a[_ngcontent-%COMP%] { color: red; background: blue; border: 1px solid green; padding: 4px; }""#;
    let scoped_b = r#"".b[_ngcontent-%COMP%] { color: red; background: blue; border: 1px solid green; padding: 4px; }""#;
    let expected = format!(
        "import * as i0 from \"@angular/core\";\n// comment\nconst _c0 = {scoped_b};\nconst _c1 = {scoped_a};\nexport class A {{}}"
    );
    assert!(result.code.starts_with(&expected), "{}", result.code);
    for expected in [
        format!("styles: [{scoped_a}, {scoped_b}]"),
        "styles: [_c0, _c0, _c1]".to_string(),
        "styles: [_c1]".to_string(),
    ] {
        assert!(result.code.contains(&expected), "missing `{expected}` in\n{}", result.code);
    }
}

/// Angular's linker shares the constants of the declarations whose `ngImport` is bound in
/// a function declaration or expression, at the start of its body (after the directives
/// and the comments after them), and keeps the others' local in an IIFE: an arrow
/// function or a method cannot hold them. As Angular 22.2.3's linker shows for a UMD bundle.
#[test]
fn test_link_constant_scopes() {
    let component = |name: &str| {
        format!(
            r#"class {name} {{}} {name}.ɵcmp = i0.ɵɵngDeclareComponent({{ minVersion: "14.0.0", version: "22.2.2", type: {name}, isStandalone: true, selector: "{name}", ngImport: i0, template: "<i [attr.y]=\"[1,2]\"></i>", isInline: true }});"#
        )
    };
    let code = format!(
        r#"(function (global, factory) {{ factory(exports, require("@angular/core")); }})(this, (function (exports, i0) {{ 'use strict';
  /** c */
  {}
  {}
  const f = function (i0) {{ {} }};
  const g = (i0) => {{ {} }};
  class E {{ m(i0) {{ {} }} }}
}}));
"#,
        component("A"),
        component("B"),
        component("F"),
        component("G"),
        component("M")
    );
    let allocator = Allocator::default();
    let result = link(&allocator, &code, "test.js");
    assert!(result.linked);
    let code = &result.code;
    let linked: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    let mut last = 0;
    for expected in [
        "(function(exports,i0){'usestrict';/**c*/const_c0=()=>[1,2];classA{}A.ɵcmp=/*@__PURE__*/i0.ɵɵdefineComponent(",
        "i0.ɵɵpureFunction0(1,_c0)",
        "classB{}B.ɵcmp=/*@__PURE__*/i0.ɵɵdefineComponent(",
        "i0.ɵɵpureFunction0(1,_c0)",
        "constf=function(i0){const_c0=()=>[1,2];classF{}F.ɵcmp=/*@__PURE__*/i0.ɵɵdefineComponent(",
        "constg=(i0)=>{classG{}G.ɵcmp=/*@__PURE__*/(function(){const_c0=()=>[1,2];",
        "classE{m(i0){classM{}M.ɵcmp=/*@__PURE__*/(function(){const_c0=()=>[1,2];",
    ] {
        let Some(at) = linked[last..].find(expected) else {
            panic!("missing `{expected}` after byte {last} in\n{code}");
        };
        last += at + expected.len();
    }
}

/// The host binding functions are named with the scope's pool, like the template
/// functions: as Angular 22.2.3's linker shows, a second class `A` of the module gets
/// `A_HostBindings1`.
#[test]
fn test_link_names_host_bindings_across_a_module() {
    let code = r#"import * as i0 from "@angular/core";
export function f1() { class A {} A.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "17.0.0", version: "22.2.2", type: A, isStandalone: true, selector: "cmp-a", ngImport: i0, template: '@if (x) {<p>one</p>}', isInline: true, host: { listeners: { click: "go()" } } }); return A; }
export function f2() { class A {} A.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "17.0.0", version: "22.2.2", type: A, isStandalone: true, selector: "cmp-a2", ngImport: i0, template: '@if (x) {<p>two</p>}', isInline: true, host: { listeners: { click: "go()" } } }); return A; }
export function f3() { class A {} A.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "17.0.0", version: "22.2.2", type: A, isStandalone: true, selector: "[d]", ngImport: i0, host: { properties: { title: "t" } } }); return A; }
"#;
    let allocator = Allocator::default();
    let result = link(&allocator, code, "/x/main.js");
    assert!(result.linked);
    let code = &result.code;
    let linked: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    let mut last = 0;
    for expected in [
        "hostBindings:functionA_HostBindings(rf,ctx){",
        "template:functionA_Template(rf,ctx){",
        "hostBindings:functionA_HostBindings1(rf,ctx){",
        "template:functionA_Template1(rf,ctx){",
        "hostBindings:functionA_HostBindings2(rf,ctx){",
    ] {
        let Some(at) = linked[last..].find(expected) else {
            panic!("missing `{expected}` after byte {last} in\n{code}");
        };
        last += at + expected.len();
    }
}

/// A `@defer` dependency function that uses a class of the function declaring the
/// component stays local with the declaration's other constants, as the base linker kept
/// it: Angular 22.2.3's linker moves it after the imports, where the class is not defined.
#[test]
fn test_link_keeps_defer_deps_with_inner_bindings_local() {
    let code = r#"import * as i0 from "@angular/core";
export function make() {
  class Child {}
  class A {}
  A.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "17.0.0", version: "22.2.2", type: A, isStandalone: true, selector: "cmp-a", ngImport: i0, template: '@defer { <child/> } @placeholder { <p>x</p> }', isInline: true, deferBlockDependencies: [() => [Child]] });
  return A;
}
export class B {}
B.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "17.0.0", version: "22.2.2", type: B, isStandalone: true, selector: "cmp-b", ngImport: i0, template: '@defer { <child/> }', isInline: true, deferBlockDependencies: [() => [import("./c").then(m => m.C)]] });
"#;
    let allocator = Allocator::default();
    let result = link(&allocator, code, "/x/main.js");
    assert!(result.linked);
    let code = &result.code;
    let linked: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    let mut last = 0;
    for expected in [
        r#"import*asi0from"@angular/core";constB_Defer_1_DepsFn=()=>[import("./c").then(m=>m.C)];"#,
        "exportfunctionmake(){classChild{}classA{}A.ɵcmp=/*@__PURE__*/(function(){constA_Defer_2_DepsFn=()=>[Child];",
        "i0.ɵɵdefer(2,0,A_Defer_2_DepsFn,null,1);",
        "exportclassB{}B.ɵcmp=/*@__PURE__*/i0.ɵɵdefineComponent(",
        "i0.ɵɵdefer(1,0,B_Defer_1_DepsFn);",
    ] {
        let Some(at) = linked[last..].find(expected) else {
            panic!("missing `{expected}` after byte {last} in\n{code}");
        };
        last += at + expected.len();
    }
}

/// Angular's linker names Closure messages after the linked file's path, without external
/// ids even for a custom id, as Angular 22.2.3's linker shows for `/x/lib/a.component.mjs`.
#[test]
fn test_link_i18n_closure_names_use_file_path() {
    let code = r#"import * as i0 from "@angular/core";
export class A {}
A.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "22.2.2", type: A, selector: "a", ngImport: i0, template: '<p i18n>Hello</p><p i18n="@@custom">Bye</p>', isInline: true });
"#;
    let allocator = Allocator::default();
    let result = link(&allocator, code, "/x/lib/a.component.mjs");
    assert!(result.linked);
    let linked: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    for expected in [
        r#"constMSG__X_LIB_A_COMPONENT_MJS_0=/*@ts-ignore*/goog.getMsg("Hello");"#,
        "i18n_0=MSG__X_LIB_A_COMPONENT_MJS_0",
        r#"constMSG__X_LIB_A_COMPONENT_MJS_1=/*@ts-ignore*/goog.getMsg("Bye");"#,
        "i18n_1=MSG__X_LIB_A_COMPONENT_MJS_1",
    ] {
        assert!(linked.contains(expected), "missing `{expected}` in\n{}", result.code);
    }
}

/// `ɵɵngDeclareDirective` of ngtsc 22.2.3 for two signal and two decorator
/// view queries, and one signal and two decorator content queries.
const CHAINED_QUERIES_DIRECTIVE: &str = r#"import * as i0 from "@angular/core";
export class D {}
D.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "17.2.0", version: "22.2.2", type: D, isStandalone: true, selector: "[d]", queries: [{ propertyName: "cs", predicate: ["a"], isSignal: true }, { propertyName: "b", predicate: ["b"] }, { propertyName: "c", predicate: ["c"] }], viewQueries: [{ propertyName: "s", first: true, predicate: ["s"], descendants: true, isSignal: true }, { propertyName: "r", first: true, predicate: ["r"], descendants: true, isSignal: true }, { propertyName: "q", first: true, predicate: ["q"], descendants: true }, { propertyName: "p", first: true, predicate: ["p"], descendants: true }], ngImport: i0 });
"#;

/// Consecutive query creation calls of one instruction are chained, as Angular
/// 22.2.3's linker does, except for runtimes before v21.0.4, whose query
/// instructions return nothing. Consecutive signal queries advance once.
#[test]
fn test_link_chains_query_creation() {
    for version in [None, Some(AngularVersion::new(21, 0, 4))] {
        let code = link_for_version(CHAINED_QUERIES_DIRECTIVE, version);
        let linked: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        for expected in [
            "{i0.ɵɵcontentQuerySignal(dirIndex,ctx.cs,_c0,4);i0.ɵɵcontentQuery(dirIndex,_c1,4)(dirIndex,_c2,4);}",
            "{i0.ɵɵviewQuerySignal(ctx.s,_c3,5)(ctx.r,_c4,5);i0.ɵɵviewQuery(_c5,5)(_c6,5);}",
            "{i0.ɵɵqueryAdvance();let_t;i0.ɵɵqueryRefresh(_t=i0.ɵɵloadQuery())&&(ctx.b=_t);",
            "{i0.ɵɵqueryAdvance(2);let_t;i0.ɵɵqueryRefresh(_t=i0.ɵɵloadQuery())&&(ctx.q=_t.first);",
        ] {
            assert!(linked.contains(expected), "{version:?}: missing `{expected}` in\n{code}");
        }
    }

    let code = link_for_version(CHAINED_QUERIES_DIRECTIVE, Some(AngularVersion::new(21, 0, 3)));
    let linked: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(linked.contains("i0.ɵɵviewQuery(_c5,5);i0.ɵɵviewQuery(_c6,5);"), "{code}");
    assert!(!linked.contains(",4)(") && !linked.contains(",5)("), "{code}");
}

/// `ɵɵngDeclareComponent` of ngtsc 21.2.25 for
/// `@Component({ selector: 'span[bitBadge]', template: '<ng-content></ng-content>' })`.
const BADGE_COMPONENT: &str = r#"import * as i0 from "@angular/core";
export class BadgeComponent {}
BadgeComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "21.2.25", type: BadgeComponent, isStandalone: true, selector: "span[bitBadge]", ngImport: i0, template: '<ng-content></ng-content>', isInline: true });
"#;

/// Angular before v22.0.0-next.4 sets `attrs` to the first selector's
/// attributes, pooled after the host bindings' constants and before the
/// template's, as Angular 21.2.25's linker does.
#[test]
fn test_link_selector_attrs_before_v22() {
    let code = link_for_version(BADGE_COMPONENT, Some(AngularVersion::new(21, 2, 25)));
    let linked: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(linked.contains(r#"const_c0=["bitBadge",""];const_c1=["*"];"#), "{code}");
    assert!(linked.contains("attrs:_c0,ngContentSelectors:_c1,"), "{code}");

    for version in [Some(AngularVersion::new(22, 0, 0)), None] {
        let code = link_for_version(BADGE_COMPONENT, version);
        assert!(!code.contains("attrs:"), "{version:?}:\n{code}");
        assert!(code.contains(r#"const _c0 = ["*"];"#), "{version:?}:\n{code}");
    }

    // After the query predicates and the host bindings' constants.
    let code = r#"import * as i0 from "@angular/core";
export class C {}
C.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "21.2.25", type: C, isStandalone: true, selector: "span[bitBadge]", host: { properties: { "attr.a": "[1, 2]" } }, viewQueries: [{ propertyName: "q", first: true, predicate: ["x"], descendants: true }], ngImport: i0, template: '<ng-content></ng-content>', isInline: true });
"#;
    let code = link_for_version(code, Some(AngularVersion::new(21, 2, 25)));
    let linked: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        linked.contains(
            r#"const_c0=["x"];const_c1=()=>[1,2];const_c2=["bitBadge",""];const_c3=["*"];"#
        ),
        "{code}"
    );
    assert!(linked.contains("attrs:_c2,ngContentSelectors:_c3,"), "{code}");

    // Shared with an equal predicate.
    let code = r#"import * as i0 from "@angular/core";
export class D {}
D.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "21.2.25", type: D, isStandalone: true, selector: "[x]", viewQueries: [{ propertyName: "q", first: true, predicate: ["x, "], descendants: true }], ngImport: i0, template: '', isInline: true });
"#;
    let code = link_for_version(code, Some(AngularVersion::new(21, 2, 25)));
    let linked: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    assert_eq!(linked.matches("const_c").count(), 1, "{code}");
    assert!(linked.contains(r#"const_c0=["x",""];"#), "{code}");
    assert!(linked.contains("ɵɵviewQuery(_c0,5)"), "{code}");
    assert!(linked.contains("},attrs:_c0,decls:0,"), "{code}");
}

/// Angular's linker compiles with `i18nUseExternalIds: false`, so a Closure message is named
/// `MSG_<suffix><n>`, never after its message id (`MSG_EXTERNAL_<id>$$...`).
#[test]
fn test_link_i18n_closure_names_do_not_use_message_ids() {
    let code = link_for_version(
        r#"
import * as i0 from "@angular/core";
class Greet {
}
Greet.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "21.0.0", type: Greet, isStandalone: true, selector: "x-greet", ngImport: i0, template: '<p i18n>Hello</p>' });
"#,
        None,
    );
    assert!(!code.contains("MSG_EXTERNAL_"), "{code}");
    assert!(code.contains("const MSG_"), "{code}");
}

/// A component (template and host) and a directive (host) reading `item?.label`,
/// declared at `version`.
fn safe_nav_declarations(version: &str) -> String {
    format!(
        r#"
import * as i0 from "@angular/core";
class Item {{
}}
Item.ɵcmp = i0.ɵɵngDeclareComponent({{ minVersion: "14.0.0", version: "{version}", type: Item, isStandalone: true, selector: "x-item", host: {{ properties: {{ "title": "item?.label" }} }}, ngImport: i0, template: '<span>{{{{ item?.label }}}}</span>' }});
class Tip {{
}}
Tip.ɵdir = i0.ɵɵngDeclareDirective({{ minVersion: "14.0.0", version: "{version}", type: Tip, isStandalone: true, selector: "[tip]", host: {{ properties: {{ "title": "item?.[key]" }} }}, ngImport: i0 }});
"#
    )
}

/// Like Angular's linker, `?.` in a declaration of v22 or later links natively
/// (`undefined`), also a prerelease's; one before v22 the legacy way (`null`).
/// The placeholder means the latest.
#[test]
fn test_link_safe_navigation_follows_declaration_version() {
    for version in ["22.0.0", "22.2.3", "22.0.0-next.1", "23.0.0", "0.0.0-PLACEHOLDER"] {
        let code = link_for_version(&safe_nav_declarations(version), None);
        assert!(code.contains("ɵɵtextInterpolate(ctx.item?.label)"), "{version}:\n{code}");
        assert!(code.contains(r#"ɵɵdomProperty("title",ctx.item?.label)"#), "{version}:\n{code}");
        assert!(
            code.contains(r#"ɵɵdomProperty("title",ctx.item?.[ctx.key])"#),
            "{version}:\n{code}"
        );
        assert!(!code.contains("== null"), "{version}:\n{code}");
    }
    for version in ["21.2.0", "19.0.0", "14.0.0"] {
        let code = link_for_version(&safe_nav_declarations(version), None);
        assert!(!code.contains("?."), "{version}:\n{code}");
        assert_eq!(code.matches("== null)? null:").count(), 3, "{version}:\n{code}");
    }
}

/// A linker before v22.0.0-next.10 has no `legacyOptionalChaining`: it links `?.` the
/// legacy way whatever the declaration's version.
#[test]
fn test_link_safe_navigation_before_the_linker_option() {
    let code = safe_nav_declarations("22.2.3");
    for app in ["21.2.0", "22.0.0-next.9"] {
        let linked = link_for_version(&code, AngularVersion::parse(app));
        assert!(!linked.contains("?."), "{app}:\n{linked}");
        assert_eq!(linked.matches("== null)? null:").count(), 3, "{app}:\n{linked}");
    }
    for app in ["22.0.0-next.10", "22.0.0-rc.0", "22.0.0", "22.2.3"] {
        let linked = link_for_version(&code, AngularVersion::parse(app));
        assert_eq!(linked.matches("?.").count(), 3, "{app}:\n{linked}");
    }
}

/// An optional chain can't tag a template literal: `(ctx.a?.b)`t``, as Angular's
/// linker (Babel) prints it.
#[test]
fn test_link_native_safe_navigation_tag_is_parenthesized() {
    let code = r#"
import * as i0 from "@angular/core";
class Tag {
}
Tag.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "22.2.3", type: Tag, isStandalone: true, selector: "x-tag", host: { properties: { "title": "a?.b`t`" } }, ngImport: i0, template: '{{ a?.b`t` }}{{ a?.b?.[0]`x${y}` }}{{ (a?.b).c`t` }}' });
"#;
    let linked = link_for_version(code, None);
    assert!(linked.contains("(ctx.a?.b)`t`"), "{linked}");
    assert!(linked.contains("(ctx.a?.b?.[0])`x${ctx.y}`"), "{linked}");
    assert!(linked.contains(r#"ɵɵdomProperty("title",(ctx.a?.b)`t`)"#), "{linked}");
    assert!(!linked.contains("((ctx.a?.b).c)"), "{linked}");
    let allocator = Allocator::default();
    let parsed = Parser::new(&allocator, &linked, SourceType::mjs()).parse();
    assert!(parsed.diagnostics.is_empty(), "does not parse:\n{linked}");
}

/// The declaration's version is read like Angular's linker reads it, with npm's `semver`:
/// a quoted key, surrounding spaces and a leading `v` too.
#[test]
fn test_link_safe_navigation_version_read_like_npm_semver() {
    for (version, legacy) in [("v21.0.0", true), (" 21.0.0 ", true), ("v22.0.0", false)] {
        let linked = link_for_version(&safe_nav_declarations(version), None);
        assert_eq!(linked.contains("== null)? null:"), legacy, "{version:?}:\n{linked}");
    }
    let quoted = safe_nav_declarations("21.0.0").replace("version:", "\"version\":");
    let linked = link_for_version(&quoted, None);
    assert_eq!(linked.matches("== null)? null:").count(), 3, "{linked}");
}

/// Angular's linker reads `host.attributes` / `listeners` / `properties` with
/// `AstObject.toLiteral`, which assigns into a plain `{}`: a `__proto__` key is
/// lost, quoted or not (#687).
#[test]
fn test_link_host_proto_keys_are_dropped() {
    let hosts = [
        r#"{ attributes: { __proto__: "x", role: "r" }, listeners: { __proto__: "pp()", click: "a()" }, properties: { __proto__: "q", title: "t" } }"#,
        r#"{ attributes: { "__proto__": "x", "role": "r" }, listeners: { "__proto__": "pp()", "click": "a()" }, properties: { "__proto__": "q", "title": "t" } }"#,
    ];
    for host in hosts {
        let directive = format!(
            r#"import * as i0 from "@angular/core";
class D {{}}
D.ɵdir = i0.ɵɵngDeclareDirective({{ minVersion: "14.0.0", version: "22.2.2", type: D, isStandalone: true, selector: "[d]", host: {host}, ngImport: i0 }});"#
        );
        let component = format!(
            r#"import * as i0 from "@angular/core";
class C {{}}
C.ɵcmp = i0.ɵɵngDeclareComponent({{ minVersion: "14.0.0", version: "22.2.2", type: C, isStandalone: true, selector: "c", host: {host}, ngImport: i0, template: "" }});"#
        );
        for code in [directive, component] {
            let linked = link_for_version(&code, None);
            assert!(linked.contains(r#"hostAttrs: ["role", "r"]"#), "{linked}");
            assert!(linked.contains("hostVars: 1,"), "{linked}");
            assert!(linked.contains(r#"ɵɵlistener("click""#), "{linked}");
            assert!(linked.contains(r#"ɵɵdomProperty("title",ctx.t)"#), "{linked}");
            assert!(!linked.contains("ctx.pp("), "{linked}");
            assert!(!linked.contains(r#""__proto__""#), "{linked}");
        }
    }
}

/// ngtsc keys a `@HostBinding` member by `this.member` / `this['member']`
/// (`getSafePropertyAccessString`), which links to `ctx.member` /
/// `ctx["member"]` (#690).
#[test]
fn test_link_host_binding_member_access() {
    let code = r#"import * as i0 from "@angular/core";
class M {}
M.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "22.2.2", type: M, isStandalone: true, selector: "[m]", host: { properties: { "id": "this['my-prop']", "title": "this.m", "attr.v": "this['it\\'s']" } }, ngImport: i0 });"#;
    let linked = link_for_version(code, None);
    assert!(linked.contains(r#"ɵɵdomProperty("id",ctx["my-prop"])("title",ctx.m)"#), "{linked}");
    assert!(linked.contains(r#"ɵɵattribute("v",ctx["it's"])"#), "{linked}");
}

/// #688: a linked `@trigger` host property sorts with the DOM properties, as
/// Angular's linker does.
#[test]
fn test_link_host_legacy_trigger_order() {
    let code = r#"
import * as i0 from "@angular/core";
class D {
}
D.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "22.2.3", type: D, isStandalone: true, selector: "d", host: { properties: { "id": "x", "attr.aria-label": "y", "style.height.px": "h", "@fade": "s", "class.active": "a" } }, ngImport: i0 });
"#;
    let linked: String = link_for_version(code, None).split_whitespace().collect();
    let parts = [
        r#"ɵɵdomProperty("id",ctx.x)"#,
        r#"ɵɵsyntheticHostProperty("@fade",ctx.s)"#,
        r#"ɵɵattribute("aria-label",ctx.y)"#,
        r#"ɵɵstyleProp("height",ctx.h,"px")"#,
        r#"ɵɵclassProp("active",ctx.a)"#,
    ];
    let positions: Vec<_> = parts.iter().map(|p| linked.find(p)).collect();
    assert!(positions.iter().all(Option::is_some), "{linked}");
    assert!(positions.windows(2).all(|w| w[0] < w[1]), "{linked}");
    assert!(linked.contains("hostVars:7"), "{linked}");
}

/// #704: before 22.3.0-rc.0, Angular's linker never reads the binding parser's
/// errors, so an empty host property or listener name links (Angular 22.2.4's
/// `compileDirectiveDeclaration` gives the same output). From 22.3.0-rc.0 it is
/// an error (`test_link_reports_host_binding_errors`).
#[test]
fn test_link_host_empty_binding_names() {
    let code = r#"
import * as i0 from "@angular/core";
class D {
}
D.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "22.2.4", type: D, isStandalone: true, selector: "[d]", host: { properties: { "": "a" }, listeners: { "": "b()" } }, ngImport: i0 });
"#;
    let linked: String =
        link_for_version(code, Some(AngularVersion::new(22, 2, 4))).split_whitespace().collect();
    assert!(
        linked.contains(r#"i0.ɵɵlistener("",functionD__HostBindingHandler(){returnctx.b();})"#),
        "{linked}"
    );
    assert!(linked.contains(r#"i0.ɵɵdomProperty("",ctx.a)"#), "{linked}");
}

/// #689: a linked `animate.enter` host property is a create-mode callback.
#[test]
fn test_link_host_animate_property() {
    let code = r#"
import * as i0 from "@angular/core";
class D {
}
D.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "22.2.3", type: D, isStandalone: true, selector: "d", host: { properties: { "animate.enter": "x" } }, ngImport: i0 });
"#;
    let linked: String = link_for_version(code, None).split_whitespace().collect();
    assert!(
        linked.contains(
            "if((rf&1)){i0.ɵɵanimateEnter(functionD_HostBindings_animateenter_cb(){returnctx.x;});}"
        ),
        "{linked}"
    );
    assert!(!linked.contains("domProperty"), "{linked}");
    assert!(!linked.contains("hostVars"), "{linked}");
}

/// Partial declarations of a directive and a component with this `host`.
fn host_declarations(host: &str) -> [String; 2] {
    [
        format!(
            r#"import * as i0 from "@angular/core";
class D {{}}
D.ɵdir = i0.ɵɵngDeclareDirective({{ minVersion: "14.0.0", version: "22.2.3", type: D, isStandalone: true, selector: "d", host: {host}, ngImport: i0 }});"#
        ),
        format!(
            r#"import * as i0 from "@angular/core";
class D {{}}
D.ɵcmp = i0.ɵɵngDeclareComponent({{ minVersion: "14.0.0", version: "22.2.3", type: D, isStandalone: true, selector: "d", host: {host}, ngImport: i0, template: "" }});"#
        ),
    ]
}

/// #689: a static `animate.*` host attribute links to `ɵɵanimateEnter` /
/// `ɵɵanimateLeave("value")`, not to `hostAttrs`, as Angular's linker does.
#[test]
fn test_link_host_animate_attribute() {
    for code in host_declarations(r#"{ attributes: { "animate.leave": "out" } }"#) {
        let linked: String = link_for_version(&code, None).split_whitespace().collect();
        assert!(
            linked.contains(
                r#"selectors:[["d"]],hostBindings:functionD_HostBindings(rf,ctx){if((rf&1)){i0.ɵɵanimateLeave("out");}}"#
            ),
            "{linked}"
        );
        assert!(!linked.contains("hostAttrs"), "{linked}");
    }

    // Properties, then attributes, then listeners, as Angular ingests them;
    // the animate ops follow the listeners in the create block.
    let host = r#"{ attributes: { "role": "r", "animate.enter": "a" }, listeners: { "click": "c()" }, properties: { "animate.leave": "x", "@t": "y" } }"#;
    for code in host_declarations(host) {
        let linked: String = link_for_version(&code, None).split_whitespace().collect();
        assert!(
            linked.contains(
                r#"hostAttrs:["role","r"],hostVars:1,hostBindings:functionD_HostBindings(rf,ctx){if((rf&1)){i0.ɵɵlistener("click",functionD_click_HostBindingHandler(){returnctx.c();});i0.ɵɵanimateLeave(functionD_HostBindings_animateleave_cb(){returnctx.x;});i0.ɵɵanimateEnter("a");}if((rf&2)){i0.ɵɵsyntheticHostProperty("@t",ctx.y);}}"#
            ),
            "{linked}"
        );
    }
}

/// #689: Angular 20.2.0 to 20.3.0 needs `ɵɵAnimationsFeature()` for a host
/// `animate.leave` (attribute, property or listener), as its linker adds it.
#[test]
fn test_link_host_animate_leave_feature() {
    let hosts = [
        r#"{ attributes: { "animate.leave": "out" } }"#,
        r#"{ properties: { "animate.leave": "x" } }"#,
        r#"{ listeners: { "animate.leave": "g($event)" } }"#,
    ];
    let cases = [
        (Some(AngularVersion::new(20, 2, 0)), true),
        (Some(AngularVersion::new(20, 3, 0)), true),
        (Some(AngularVersion::new(20, 3, 1)), false),
        (Some(AngularVersion::new(20, 1, 8)), false),
        (Some(AngularVersion::new(22, 2, 3)), false),
        (None, false),
    ];
    for host in hosts {
        for code in host_declarations(host) {
            for (version, feature) in cases {
                let linked: String = link_for_version(&code, version).split_whitespace().collect();
                assert_eq!(
                    linked.contains("features:[i0.ɵɵAnimationsFeature()]"),
                    feature,
                    "{version:?} {linked}"
                );
            }
        }
    }
    // `animate.enter` alone needs no feature.
    for code in host_declarations(r#"{ properties: { "animate.enter": "x" } }"#) {
        let linked = link_for_version(&code, Some(AngularVersion::new(20, 2, 0)));
        assert!(!linked.contains("AnimationsFeature"), "{linked}");
    }
}

/// #689: Angular before 20.2 has no `ɵɵanimateEnter` / `ɵɵanimateLeave`: its
/// linker keeps `animate.*` attributes in `hostAttrs` and binds `animate.*`
/// properties as DOM properties.
#[test]
fn test_link_host_animate_before_20_2() {
    let host =
        r#"{ attributes: { "animate.leave": "out" }, properties: { "animate.enter": "x" } }"#;
    let cases = [
        (AngularVersion::new(20, 1, 8), "ɵɵdomProperty"),
        (AngularVersion::new(19, 2, 15), "ɵɵhostProperty"),
    ];
    for code in host_declarations(host) {
        for (version, instruction) in cases {
            let linked: String =
                link_for_version(&code, Some(version)).split_whitespace().collect();
            assert!(
                linked.contains(&format!(
                    r#"hostAttrs:["animate.leave","out"],hostVars:1,hostBindings:functionD_HostBindings(rf,ctx){{if((rf&2)){{i0.{instruction}("animate.enter",ctx.x);}}}}"#
                )),
                "{linked}"
            );
            assert!(!linked.contains("ɵɵanimate"), "{linked}");
        }

        let linked: String = link_for_version(&code, Some(AngularVersion::new(20, 2, 0)))
            .split_whitespace()
            .collect();
        assert!(linked.contains(r#"i0.ɵɵanimateLeave("out")"#), "{linked}");
        assert!(
            linked.contains("i0.ɵɵanimateEnter(functionD_HostBindings_animateenter_cb()"),
            "{linked}"
        );
        assert!(!linked.contains("hostAttrs"), "{linked}");
    }
}

/// #701: the partial declaration ngtsc 20.2.0 emits for the issue's template.
const ANIMATE_701_COMPONENT: &str = r#"
import * as i0 from "@angular/core";
class T_issue {
}
T_issue.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "20.2.0", type: T_issue, isStandalone: true, selector: "t-issue", ngImport: i0, template: "<p animate.leave=\"out\" [animate.enter]=\"e\" (animate.leave)=\"g($event)\"></p>", isInline: true });
"#;

/// #701: before 20.2 the linker keeps template `animate.*` as a plain
/// attribute, property and listener, as Angular's 20.1.8 linker does.
#[test]
fn test_link_template_animate_before_20_2() {
    let linked: String =
        link_for_version(ANIMATE_701_COMPONENT, Some(AngularVersion::new(20, 1, 8)))
            .split_whitespace()
            .collect();
    assert!(
        linked.contains(r#"decls:1,vars:1,consts:[["animate.leave","out",3,"animate.leave","animate.enter"]],template:functionT_issue_Template(rf,ctx){if((rf&1)){i0.ɵɵdomElementStart(0,"p",0);i0.ɵɵdomListener("animate.leave",functionT_issue_Template_p_animate_leave_0_listener($event){returnctx.g($event);});i0.ɵɵdomElementEnd();}if((rf&2)){i0.ɵɵdomProperty("animate.enter",ctx.e);}}"#),
        "{linked}"
    );
    assert!(!linked.contains("ɵɵanimate"), "{linked}");
}

/// #701: Angular's 20.2.0 to 20.3.0 linker adds `ɵɵAnimationsFeature()` for a
/// template `animate.leave`, after the host fields and before `decls`, and
/// orders the animate ops like ngtsc.
#[test]
fn test_link_template_animate_leave_feature() {
    let linked: String =
        link_for_version(ANIMATE_701_COMPONENT, Some(AngularVersion::new(20, 2, 0)))
            .split_whitespace()
            .collect();
    assert!(
        linked.contains(r#"selectors:[["t-issue"]],features:[i0.ɵɵAnimationsFeature()],decls:1,vars:0,template:functionT_issue_Template(rf,ctx){if((rf&1)){i0.ɵɵdomElementStart(0,"p");i0.ɵɵanimateEnter(functionT_issue_Template_animateenter_cb(){returnctx.e;});i0.ɵɵanimateLeave("out");i0.ɵɵanimateLeaveListener(functionT_issue_Template_p_animateleave_0_listener($event){returnctx.g($event);});i0.ɵɵdomElementEnd();}}"#),
        "{linked}"
    );

    let cases = [
        (Some(AngularVersion::new(20, 3, 0)), true),
        (Some(AngularVersion::new(20, 3, 1)), false),
        (Some(AngularVersion::new(22, 2, 4)), false),
        (None, false),
    ];
    for (version, feature) in cases {
        let linked = link_for_version(ANIMATE_701_COMPONENT, version);
        assert_eq!(linked.contains("ɵɵAnimationsFeature()"), feature, "{version:?}\n{linked}");
    }

    // `animate.enter` alone needs no feature.
    let enter_only = ANIMATE_701_COMPONENT.replace(
        r#"template: "<p animate.leave=\"out\" [animate.enter]=\"e\" (animate.leave)=\"g($event)\"></p>""#,
        r#"template: "<p animate.enter=\"a\"></p>""#,
    );
    assert!(enter_only.contains("animate.enter"));
    let linked = link_for_version(&enter_only, Some(AngularVersion::new(20, 2, 0)));
    assert!(!linked.contains("AnimationsFeature"), "{linked}");
}

/// #701: before 20.2 a host `animate.*` listener links to a plain `ɵɵlistener`.
#[test]
fn test_link_host_animate_listener_before_20_2() {
    for code in host_declarations(r#"{ listeners: { "animate.enter": "g($event)" } }"#) {
        let linked: String = link_for_version(&code, Some(AngularVersion::new(20, 1, 8)))
            .split_whitespace()
            .collect();
        assert!(
            linked.contains(r#"i0.ɵɵlistener("animate.enter",functionD_animate_enter_HostBindingHandler($event){returnctx.g($event);});"#),
            "{linked}"
        );
        assert!(!linked.contains("ɵɵanimate"), "{linked}");

        let linked: String = link_for_version(&code, Some(AngularVersion::new(20, 2, 0)))
            .split_whitespace()
            .collect();
        assert!(linked.contains("i0.ɵɵanimateEnterListener("), "{linked}");
    }
}

/// `hostDirectives` is rebuilt like Angular's linker (`toHostDirectivesMetadata`
/// then `createHostDirectivesFeatureArg`), not copied: a forward reference is
/// unwrapped and wraps the whole list in a function, so the classes are read
/// after they are defined (#702). Expected text is what the
/// `@angular/compiler-cli` 22.2.4 babel linker writes for the same input; the
/// first four inputs are ngtsc's own partial output.
#[test]
fn test_link_host_directives_like_angular_linker() {
    let cases = [
        ("[{ directive: i1.H }, { directive: i1.H }]", Some("[i1.H, i1.H]")),
        ("[{ directive: i0.forwardRef(() => L) }]", Some("function () { return [L]; }")),
        (
            r#"[{ directive: i0.forwardRef(() => L), inputs: ["color", "c"] }]"#,
            Some(r#"function () { return [{ directive: L, inputs: ["color", "c"] }]; }"#),
        ),
        (
            "[{ directive: i1.H }, { directive: i0.forwardRef(() => L) }]",
            Some("function () { return [i1.H, L]; }"),
        ),
        // Oxc's own partial output.
        (
            r#"[{ directive: i0.forwardRef(function () { return L; }), inputs: ["color", "c"], outputs: ["changed", "ch"] }]"#,
            Some(
                r#"function () { return [{ directive: L, inputs: ["color", "c"], outputs: ["changed", "ch"] }]; }"#,
            ),
        ),
        // Hand-written: no feature for an empty list, empty mappings give the
        // bare class, and the pairs are read into an object (a trailing odd
        // element dropped, the last alias kept, index keys first).
        ("[]", None),
        ("[{ directive: L, inputs: [], outputs: [] }]", Some("[L]")),
        (
            r#"[{ directive: L, inputs: ["color", "a", "color", "b", "1", "one", "x"], outputs: ["changed"] }]"#,
            Some(r#"[{ directive: L, inputs: ["1", "one", "color", "b"] }]"#),
        ),
        // Quoted keys are read like plain names.
        (r#"[{ "directive": i0.forwardRef(() => L) }]"#, Some("function () { return [L]; }")),
        (
            r#"[{ "directive": L, "inputs": ["a", "b"] }]"#,
            Some(r#"[{ directive: L, inputs: ["a", "b"] }]"#),
        ),
    ];
    for (host_directives, expected) in cases {
        let code = format!(
            r#"import * as i0 from "@angular/core";
import * as i1 from "./dep";
export class Dir {{}}
Dir.ɵdir = i0.ɵɵngDeclareDirective({{ minVersion: "14.0.0", version: "22.2.2", type: Dir, isStandalone: true, selector: "[d]", hostDirectives: {host_directives}, ngImport: i0 }});
export class L {{}}
"#
        );
        let allocator = Allocator::default();
        let linked: String = link(&allocator, &code, "test.mjs").code.split_whitespace().collect();
        match expected {
            Some(arg) => {
                let arg: String = arg.split_whitespace().collect();
                assert!(
                    linked.contains(&format!("features:[i0.ɵɵHostDirectivesFeature({arg})]")),
                    "{host_directives}:\n{linked}"
                );
            }
            None => assert!(!linked.contains("HostDirectivesFeature"), "{linked}"),
        }
        assert!(!linked.contains("hostDirectives"), "{linked}");
    }
}

/// A key that isn't an identifier stays quoted, so the linked code parses.
#[test]
fn test_link_keys_that_are_not_identifiers_stay_quoted() {
    for (code, expected) in [
        (
            make_directive_source_with_outputs(r#""some event": "changed""#),
            r#""some event": "changed""#,
        ),
        (
            make_directive_source(r#""some input": "someInput""#),
            r#""some input": [0, "someInput", "some input"]"#,
        ),
        (make_directive_source_with_outputs(r#""1": "one""#), r#""1": "one""#),
    ] {
        let allocator = Allocator::default();
        let linked = link(&allocator, &code, "test.mjs").code;
        assert!(linked.contains(expected), "{expected}:\n{linked}");
        let parsed = Parser::new(&allocator, &linked, SourceType::mjs()).parse();
        assert!(parsed.diagnostics.is_empty(), "does not parse:\n{linked}");
    }
}

/// A partial component whose template ngc 20.1.3 accepts and 20.1.4 rejects.
fn two_way_safe_read_component(type_name: &str, template: &str) -> String {
    format!(
        r#"{type_name}.ɵcmp = i0.ɵɵngDeclareComponent({{ minVersion: "14.0.0", version: "20.1.3", type: {type_name}, isStandalone: true, selector: "x-{type_name}", ngImport: i0, template: '{template}' }});
"#
    )
}

/// A template error keeps the component from linking and is reported, as Angular's linker
/// throws `Errors found in the template:` for it.
#[test]
fn test_link_reports_a_template_error() {
    let code = format!(
        "import * as i0 from \"@angular/core\";\nclass Bad {{\n}}\n{}",
        two_way_safe_read_component("Bad", r#"<input [(x)]="a?.b.c">"#)
    );
    let link_for = |version| {
        let allocator = Allocator::default();
        let options = LinkOptions { angular_version: Some(version), ..LinkOptions::default() };
        let result = link_with_options(&allocator, &code, "lib.mjs", &options);
        let errors: Vec<_> = result
            .errors
            .iter()
            .map(|e| (e.message.to_string(), e.help.as_deref().map(str::to_string)))
            .collect();
        (result.linked, result.code, errors)
    };

    let (linked, _, errors) = link_for(AngularVersion::new(20, 1, 3));
    assert!(linked);
    assert_eq!(errors, []);

    let (linked, linked_code, errors) = link_for(AngularVersion::new(20, 1, 4));
    assert!(!linked);
    assert_eq!(linked_code, code, "the declaration stays as it is");
    // In characters: the line has `ɵ`s before it.
    let line = code.lines().nth(3).unwrap();
    let template_column = line[..line.find("'<input").unwrap()].chars().count() + 1;
    assert_eq!(
        errors,
        [(
            format!(
                "Errors found in the template:\nUnsupported expression in a two-way binding \
                 (lib.mjs:4:{})",
                template_column + 8
            ),
            Some(format!("lib.mjs:4:{template_column}")),
        )]
    );
}

/// The position of the template counts columns in UTF-16 code units and ends lines at
/// CR too, like Babel, which runs Angular's linker: for these files the 22.3.0 linker's
/// error frame points at `4:151`, `4:152` (`😀` takes two columns) and `4:151`.
#[test]
fn test_link_template_error_position_counts_like_babel() {
    let declaration = |selector: &str, newline: &str| {
        format!(
            "import * as i0 from \"@angular/core\";{newline}class Bad {{{newline}}}{newline}Bad.ɵcmp = i0.ɵɵngDeclareComponent({{ minVersion: \"14.0.0\", version: \"20.1.4\", type: Bad, isStandalone: true, selector: \"{selector}\", ngImport: i0, template: '<input [(x)]=\"a?.b.c\">' }});\n"
        )
    };
    for (code, expected) in [
        (declaration("x-a", "\n"), "lib.mjs:4:151"),
        (declaration("x-\u{1F600}", "\n"), "lib.mjs:4:152"),
        (declaration("x-a", "\r"), "lib.mjs:4:151"),
    ] {
        let allocator = Allocator::default();
        let options = LinkOptions {
            angular_version: Some(AngularVersion::new(20, 1, 4)),
            ..LinkOptions::default()
        };
        let result = link_with_options(&allocator, &code, "lib.mjs", &options);
        let helps: Vec<_> = result.errors.iter().map(|e| e.help.as_deref()).collect();
        assert_eq!(helps, [Some(expected)], "{code:?}");
    }
}

/// A leading BOM takes no column: the Angular CLI decodes the file with `TextDecoder`,
/// which drops it, before Babel runs the linker. For these one-line files the 22.3.0
/// linker's error frame points at `1:201` (template) and `1:177` (host), BOM or not.
#[test]
fn test_link_error_position_skips_a_leading_bom() {
    let template = "import * as i0 from \"@angular/core\"; class Bad {} Bad.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: \"14.0.0\", version: \"22.3.0\", type: Bad, isStandalone: true, selector: \"x-a\", ngImport: i0, template: '<input [(x)]=\"a?.b.c\">' });\n";
    let host = "import * as i0 from \"@angular/core\"; class X {} X.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: \"14.0.0\", version: \"22.3.0\", type: X, isStandalone: true, selector: \"[x]\", host: { properties: { \"\": \"v\" } }, ngImport: i0 });\n";
    for (code, expected) in [(template, "lib.mjs:1:201"), (host, "lib.mjs:1:177")] {
        for bom in ["", "\u{FEFF}"] {
            let code = format!("{bom}{code}");
            let allocator = Allocator::default();
            let result = link(&allocator, &code, "lib.mjs");
            let helps: Vec<_> = result.errors.iter().map(|e| e.help.as_deref()).collect();
            assert_eq!(helps, [Some(expected)], "{code:?}");
        }
    }
}

/// The other declarations of the file still link.
#[test]
fn test_link_reports_a_template_error_and_links_the_rest() {
    let code = format!(
        "import * as i0 from \"@angular/core\";\nclass Bad {{\n}}\nclass Good {{\n}}\n{}{}",
        two_way_safe_read_component("Bad", r#"<input [(x)]="a?.b.c">"#),
        two_way_safe_read_component("Good", r#"<input [(x)]="a.b.c">"#),
    );
    let allocator = Allocator::default();
    let result = link(&allocator, &code, "lib.mjs");
    assert!(result.linked);
    assert_eq!(result.errors.len(), 1, "{:?}", result.errors);
    assert!(result.code.contains("Bad.ɵcmp = i0.ɵɵngDeclareComponent("), "{}", result.code);
    assert!(!result.code.contains("Good.ɵcmp = i0.ɵɵngDeclareComponent("), "{}", result.code);
    // A template parse error is reported the same way.
    let code = code.replace(r#"<input [(x)]="a?.b.c">"#, "<div></span>");
    let result = link(&allocator, &code, "lib.mjs");
    assert_eq!(result.errors.len(), 1, "{:?}", result.errors);
    assert!(
        result.errors[0]
            .message
            .starts_with("Errors found in the template:\nUnexpected closing tag"),
        "{:?}",
        result.errors
    );
    // An expression error is reported once, at its `{{ }}`.
    let code = code.replace("<div></span>", "<p>\\n{{ a + }}</p>");
    let result = link(&allocator, &code, "lib.mjs");
    assert_eq!(result.errors.len(), 1, "{:?}", result.errors);
    let (line, text) = code.lines().enumerate().find(|(_, line)| line.contains("{{")).unwrap();
    let column = text[..text.find("{{").unwrap()].chars().count();
    assert_eq!(
        result.errors[0].message,
        format!(
            "Errors found in the template:\nParser Error: Unexpected end of expression:  a +  at \
             the end of the expression [ a + ] in lib.mjs@{line}:{column} (lib.mjs:{}:{})",
            line + 1,
            column + 1
        )
    );
}

/// Like Angular's `toR3DirectiveMeta`, a partial `host` with errors keeps the
/// declaration from linking (`FatalLinkerError` at `host`). The listeners include
/// `@HostListener` names, so `@HostListener('@fade')` fails to link too. Messages
/// checked against the Angular 22.3.0 linker (`verifyHostBindings`).
#[test]
fn test_link_reports_host_binding_errors() {
    const MISSING: &str = "The animation trigger output event (@fade) is missing its phase value \
                           name (start or done are currently supported)";
    let declare = |kind: &str, host: &str| {
        let extra = if kind == "Component" { r#"template: "", "# } else { "" };
        format!(
            "import * as i0 from \"@angular/core\";\nclass X {{\n}}\nX.ɵ{} = i0.ɵɵngDeclare{kind}({{ minVersion: \"14.0.0\", version: \"22.3.0\", type: X, isStandalone: true, selector: \"[x]\", {extra}host: {host}, ngImport: i0 }});\n",
            if kind == "Component" { "cmp" } else { "dir" }
        )
    };
    for kind in ["Directive", "Component"] {
        for (host, expected) in [
            (r#"{ listeners: { "@fade": "go()" } }"#, MISSING.to_string()),
            (
                r#"{ listeners: { "@fade.end": "go()", "@.done": "go()" }, properties: { "@": "v" } }"#,
                "The provided animation output phase value \"end\" for \"@fade\" is not supported \
                 (use start or done)\nAnimation event name is missing in binding\nAnimation \
                 trigger is missing"
                    .to_string(),
            ),
            (r#"{ properties: { "": "v" } }"#, "Property name is missing in binding".to_string()),
            (
                r#"{ listeners: { "click": "$any()" } }"#,
                "The $any builtin function expects exactly one argument.".to_string(),
            ),
            (
                r#"{ properties: { id: "a | b", "@t": "a | b" }, listeners: { x: "", y: "a b" } }"#,
                "Empty expressions are not allowed\nParser Error: Unexpected token 'b' at column 3 \
                 in [a b] in lib.mjs@3:{column}\nParser Error: Host binding expression cannot \
                 contain pipes[a | b] in lib.mjs@3:{column}"
                    .to_string(),
            ),
        ] {
            let code = declare(kind, host);
            let allocator = Allocator::default();
            let result = link(&allocator, &code, "lib.mjs");
            let messages: Vec<String> =
                result.errors.iter().map(|e| e.message.to_string()).collect();
            let line = code.lines().nth(3).unwrap();
            let column = line[..line.find("host: ").unwrap()].chars().count() + 7;
            let expected = expected.replace("{column}", &(column - 1).to_string());
            assert_eq!(messages, [expected], "{kind} {host}");
            let help = result.errors[0].help.as_deref().unwrap_or_default();
            assert_eq!(help, format!("lib.mjs:4:{column}"), "{kind} {host}");
            assert!(result.code.contains(&format!("ɵɵngDeclare{kind}")), "{kind} {host}: not kept");
        }
        // Before 22.3.0-rc.0 the linker does not check the host.
        for version in [
            AngularVersion::new(22, 2, 7),
            AngularVersion::new(22, 3, 0).with_prerelease(Prerelease::Next(5)),
        ] {
            let code = declare(kind, r#"{ listeners: { "@fade": "go()" } }"#);
            let allocator = Allocator::default();
            let options = LinkOptions { angular_version: Some(version), ..LinkOptions::default() };
            let result = link_with_options(&allocator, &code, "lib.mjs", &options);
            assert!(result.errors.is_empty(), "{kind} {version:?}: {:?}", result.errors);
        }
        // Valid names link.
        let code = declare(
            kind,
            r#"{ listeners: { "@fade.done": "go()", "window:@fade": "go()" }, properties: { "@fade": "v" } }"#,
        );
        let allocator = Allocator::default();
        let result = link(&allocator, &code, "lib.mjs");
        assert!(result.errors.is_empty(), "{kind}: {:?}", result.errors);
        assert!(!result.code.contains("ɵɵngDeclare"), "{kind}: not linked");
    }
}

/// `parseInterpolationConfig` of Angular's linker, which 21.0.0-next.6 dropped. Compared with the
/// linkers of 20.3.36 and 22.3.0.
#[test]
fn links_custom_interpolation_markers_before_21() {
    let link_with = |interpolation: &str, template: &str, version: AngularVersion| {
        let code = format!(
            r#"import * as i0 from "@angular/core";
class C {{}}
C.ɵcmp = i0.ɵɵngDeclareComponent({{ minVersion: "14.0.0", version: "19.0.0", type: C, selector: "c", ngImport: i0, template: "{template}", isInline: true, interpolation: {interpolation} }});"#
        );
        let allocator = Allocator::default();
        let options = LinkOptions { angular_version: Some(version), ..LinkOptions::default() };
        let result = link_with_options(&allocator, &code, "lib.mjs", &options);
        let errors: Vec<String> = result.errors.iter().map(|e| e.message.to_string()).collect();
        (result.code, errors.join("\n"))
    };
    let next = |patch| AngularVersion::new(21, 0, 0).with_prerelease(Prerelease::Next(patch));
    for (version, expected) in [
        (AngularVersion::new(19, 0, 0), r#"i0.ɵɵtextInterpolate1("a ",ctx.a,"")"#),
        (AngularVersion::new(20, 3, 0), r#"i0.ɵɵtextInterpolate1("a ",ctx.a)"#),
        (next(5), r#"i0.ɵɵtextInterpolate1("a ",ctx.a)"#),
        (next(6), r#"i0.ɵɵtext(0,"a [[a]]")"#),
        (AngularVersion::new(22, 3, 0), r#"i0.ɵɵtext(0,"a [[a]]")"#),
    ] {
        let (code, errors) = link_with(r#"["[[", "]]"]"#, "a [[a]]", version);
        assert_eq!(errors, "", "{version:?}");
        assert!(code.contains(expected), "{version:?}: {code}");
    }
    for (interpolation, message) in [
        (
            r#"["[["]"#,
            "Unsupported interpolation config, expected an array containing exactly two strings",
        ),
        (r#"[1, "]]"]"#, "Unsupported syntax, expected a string literal."),
        (r#""x""#, "Unsupported syntax, expected an array literal."),
        (r#"["<", ">"]"#, "['<', '>'] contains unusable interpolation symbol."),
        (r#"["", ""]"#, "['', ''] contains unusable interpolation symbol."),
        (r#"["{", "}"]"#, "['{', '}'] contains unusable interpolation symbol."),
        (r#"["&amp", "&"]"#, "['&amp', '&'] contains unusable interpolation symbol."),
    ] {
        let (_, errors) = link_with(interpolation, "a", AngularVersion::new(20, 3, 0));
        assert_eq!(errors, message, "{interpolation}");
        assert_eq!(link_with(interpolation, "a", AngularVersion::new(21, 0, 0)).1, "");
    }
}

/// Angular's plugin visits the code it puts in, so it links the declarations the arguments of
/// another one have. Compared with the linker of 22.3.0.
#[test]
fn links_declarations_nested_in_another_one() {
    let declare = |kind: &str, fields: &str| {
        format!(
            r#"i0.ɵɵngDeclare{kind}({{ minVersion: "12.0.0", version: "19.0.0", ngImport: i0, {fields} }})"#
        )
    };
    let factory = declare("Factory", "type: C, deps: [], target: i0.ɵɵFactoryTarget.Component");
    let injector = declare("Injector", "type: C, providers: [1]");
    let nested = declare("Injectable", &format!("type: C, useFactory: () => {injector}"));
    // Not in the linked code, so its error isn't one.
    let dropped = declare("Pipe", "type: C");
    let component = declare(
        "Component",
        &format!(
            r#"type: C, selector: "c", template: "", unknown: {dropped}, viewProviders: [{{ provide: C, useValue: {factory} }}]"#
        ),
    );
    let metadata = declare(
        "ClassMetadata",
        &format!(
            "type: C, decorators: [{{ type: C, args: [{injector}, {nested}, () => {{ {factory}.name; }}] }}]"
        ),
    );
    let code =
        format!("import * as i0 from '@angular/core';\nclass C {{}}\n{component};\n{metadata};\n");
    let allocator = Allocator::default();
    let result = link(&allocator, &code, "lib.mjs");
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert!(!result.code.contains("ngDeclare"), "{}", result.code);
    for expected in [
        "useValue: function C_Factory(__ngFactoryType__) {",
        "factory: () => (() => /*@__PURE__*/ i0.ɵɵdefineInjector({ providers: [1] }))()",
        "args: [/*@__PURE__*/ i0.ɵɵdefineInjector({ providers: [1] }), /*@__PURE__*/ i0.ɵɵdefineInjectable(",
        "() => { ;(function C_Factory(__ngFactoryType__) {",
    ] {
        assert!(result.code.contains(expected), "missing `{expected}` in:\n{}", result.code);
    }
    let parsed = Parser::new(&allocator, &result.code, SourceType::mjs()).parse();
    assert!(parsed.diagnostics.is_empty(), "{:?}\n{}", parsed.diagnostics, result.code);
}
