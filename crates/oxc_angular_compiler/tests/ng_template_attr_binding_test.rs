//! `[attr.x]`, `[class.x]` and `[style.x]` bindings on a plain `<ng-template>`.
//!
//! Angular's `createTemplateBinding` turns them into property bindings, so they
//! emit `ɵɵproperty` (or `ɵɵariaProperty` / `ɵɵdomProperty`) and are listed in
//! the template's consts after the bindings marker (3).
//!
//! Every expectation is verified against @angular/compiler@22.3.0 (Full mode
//! with `imports`, DomOnly mode without) unless the test says otherwise. 22.0.8,
//! 21.2.0, 20.3.0 and 19.2.0 give the same instructions and consts, apart from
//! the version gates the tests below name.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{AngularVersion, TransformOptions, transform_angular_file};

fn compact(code: &str) -> String {
    code.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Compiles `template` in a standalone component. With `imports` the template
/// is compiled in Full mode, without it in DomOnly mode.
fn compile(template: &str, imports: bool, angular_version: Option<AngularVersion>) -> String {
    let allocator = Allocator::default();
    let imports = if imports { "imports: [Foo]," } else { "" };
    let source = format!(
        "import {{ Component }} from '@angular/core';
import {{ Foo }} from './foo';
@Component({{ selector: 'c', {imports} template: `{template}` }})
export class C {{}}"
    );
    let options = TransformOptions { angular_version, ..Default::default() };
    let result = transform_angular_file(&allocator, "/x/c.ts", &source, Some(&options), None);
    assert!(result.diagnostics.is_empty(), "unexpected diagnostics: {:?}", result.diagnostics);
    compact(&result.code)
}

fn full(template: &str) -> String {
    compile(template, true, None)
}

fn dom_only(template: &str) -> String {
    compile(template, false, None)
}

/// The root template function's body.
fn root_template(code: &str) -> &str {
    let start = code.find("template:functionC_Template(rf,ctx){").expect("root template");
    let end =
        code[start..].find("},dependencies").or_else(|| code[start..].find("},encapsulation"));
    &code[start..start + end.expect("end of root template")]
}

#[track_caller]
fn assert_has(code: &str, needle: &str) {
    assert!(code.contains(needle), "missing `{needle}` in:\n{code}");
}

#[test]
fn attr_aria_binding_is_an_aria_property() {
    let code = full(r#"<ng-template [attr.aria-label]="x"></ng-template>"#);
    assert_has(&code, r#"vars:1,consts:[[3,"aria-label"]]"#);
    let tpl = root_template(&code);
    assert_has(tpl, r#"i0.ɵɵtemplate(0,C_ng_template_0_Template,0,0,"ng-template",0);"#);
    assert_has(tpl, r#"if((rf&2)){i0.ɵɵariaProperty("aria-label",ctx.x);}"#);
}

#[test]
fn attr_binding_is_a_property_in_source_order() {
    let code = full(r#"<ng-template attr.title="s" [attr.x]="y" [foo]="z"></ng-template>"#);
    assert_has(&code, r#"vars:2,consts:[["attr.title","s",3,"x","foo"]]"#);
    assert_has(root_template(&code), r#"if((rf&2)){i0.ɵɵproperty("x",ctx.y)("foo",ctx.z);}"#);
}

#[test]
fn interpolated_attr_binding_is_a_property() {
    let code = full(r#"<ng-template attr.x="a{{y}}"></ng-template>"#);
    assert_has(&code, r#"vars:2,consts:[[3,"x"]]"#);
    assert_has(
        root_template(&code),
        r#"if((rf&2)){i0.ɵɵproperty("x",i0.ɵɵinterpolate1("a",ctx.y));}"#,
    );
}

/// The namespace stays in the property name.
#[test]
fn namespaced_attr_binding_keeps_its_full_name() {
    let code = full(r#"<ng-template [attr.xlink:href]="y"></ng-template>"#);
    assert_has(&code, r#"consts:[[3,":xlink:href"]]"#);
    assert_has(root_template(&code), r#"if((rf&2)){i0.ɵɵproperty(":xlink:href",ctx.y);}"#);
}

/// `ngNonBindable` and `animate.*` get no special handling once they are properties.
#[test]
fn non_bindable_and_animate_attr_bindings_are_properties() {
    let code = full(r#"<ng-template [attr.x]="y" [attr.ngNonBindable]="z"></ng-template>"#);
    assert_has(&code, r#"vars:2,consts:[[3,"x","ngNonBindable"]]"#);
    assert_has(
        root_template(&code),
        r#"if((rf&2)){i0.ɵɵproperty("x",ctx.y)("ngNonBindable",ctx.z);}"#,
    );

    let code = full(r#"<ng-template [attr.animate.enter]="y"></ng-template>"#);
    assert_has(&code, r#"consts:[[3,"animate.enter"]]"#);
    assert_has(root_template(&code), r#"if((rf&2)){i0.ɵɵproperty("animate.enter",ctx.y);}"#);
}

#[test]
fn class_and_style_bindings_are_properties() {
    let code = full(
        r#"<ng-template [class.a]="x" [style.width]="w" [style.height.px]="h"></ng-template>"#,
    );
    assert_has(&code, r#"vars:3,consts:[[3,"a","width","height"]]"#);
    assert_has(
        root_template(&code),
        r#"if((rf&2)){i0.ɵɵproperty("a",ctx.x)("width",ctx.w,i0.ɵɵsanitizeStyle)("height",ctx.h,i0.ɵɵsanitizeStyle);}"#,
    );
}

/// Sanitizers follow the binding parser's security contexts: STYLE for a style
/// binding, NONE for a class binding, the schema's for an attribute.
#[test]
fn property_bindings_get_sanitizers() {
    let code =
        full(r#"<ng-template [attr.href]="u" [attr.src]="s" [attr.innerHTML]="h"></ng-template>"#);
    assert_has(&code, r#"vars:3,consts:[[3,"href","src","innerHTML"]]"#);
    assert_has(
        root_template(&code),
        r#"if((rf&2)){i0.ɵɵproperty("href",ctx.u)("src",ctx.s)("innerHTML",ctx.h,i0.ɵɵsanitizeHtml);}"#,
    );

    let code = full(r#"<ng-template [style.background-image]="u"></ng-template>"#);
    assert_has(&code, r#"consts:[[3,"background-image"]]"#);
    assert_has(
        root_template(&code),
        r#"if((rf&2)){i0.ɵɵproperty("background-image",ctx.u,i0.ɵɵsanitizeStyle);}"#,
    );

    let code = full(r#"<ng-template [class.href]="u"></ng-template>"#);
    assert_has(&code, r#"consts:[[3,"href"]]"#);
    assert_has(root_template(&code), r#"if((rf&2)){i0.ɵɵproperty("href",ctx.u);}"#);
}

/// `[class]` and `[style]` are property bindings already and stay maps.
#[test]
fn class_and_style_maps_are_unchanged() {
    let code = full(r#"<ng-template [class]="x" [style]="y"></ng-template>"#);
    let tpl = root_template(&code);
    assert_has(tpl, r#"i0.ɵɵtemplate(0,C_ng_template_0_Template,0,0,"ng-template");"#);
    assert_has(tpl, r#"if((rf&2)){i0.ɵɵstyleMap(ctx.y);i0.ɵɵclassMap(ctx.x);}"#);
}

/// A property named `class` or `style` becomes a map, so these do too.
#[test]
fn bindings_named_class_or_style_become_maps() {
    let code = full(r#"<ng-template [attr.class]="x" [attr.style]="y"></ng-template>"#);
    assert!(!code.contains("consts:"), "{code}");
    assert_has(&code, "vars:4,");
    let tpl = root_template(&code);
    assert_has(tpl, r#"i0.ɵɵtemplate(0,C_ng_template_0_Template,0,0,"ng-template");"#);
    assert_has(tpl, r#"if((rf&2)){i0.ɵɵstyleMap(ctx.y);i0.ɵɵclassMap(ctx.x);}"#);

    let code = full(r#"<ng-template [class.style]="x"></ng-template>"#);
    assert_has(&code, "vars:2,");
    assert_has(root_template(&code), r#"if((rf&2)){i0.ɵɵstyleMap(ctx.x);}"#);

    let code = full(r#"<ng-template attr.style="a{{y}}" class.x="{{z}}"></ng-template>"#);
    assert_has(&code, r#"vars:5,consts:[[3,"x"]]"#);
    assert_has(
        root_template(&code),
        r#"if((rf&2)){i0.ɵɵstyleMap(i0.ɵɵinterpolate1("a",ctx.y));i0.ɵɵproperty("x",i0.ɵɵinterpolate(ctx.z));}"#,
    );
}

#[test]
fn i18n_attr_binding_is_a_property() {
    let code = full(r#"<ng-template [attr.title]="t" i18n-attr.title></ng-template>"#);
    assert_has(&code, r#"consts:[[3,"title"]]"#);
    assert_has(root_template(&code), r#"if((rf&2)){i0.ɵɵproperty("title",ctx.t);}"#);
}

/// Same output as `title="a{{t}}" i18n-title`.
#[test]
fn i18n_interpolated_attr_binding_uses_i18n_attributes() {
    let code = full(r#"<ng-template attr.title="a{{t}}" i18n-attr.title></ng-template>"#);
    assert_has(&code, r#"return[["title",i18n_0],[3,"title"]];"#);
    let tpl = root_template(&code);
    assert_has(
        tpl,
        r#"if((rf&1)){i0.ɵɵtemplate(0,C_ng_template_0_Template,0,0,"ng-template",1);i0.ɵɵi18nAttributes(1,0);}"#,
    );
    assert_has(tpl, r#"if((rf&2)){i0.ɵɵi18nExp(ctx.t);i0.ɵɵi18nApply(1);}"#);
}

/// On a structural template the binding stays an attribute on the inner element.
#[test]
fn attr_binding_with_structural_directive_stays_on_the_element() {
    let code = full(r#"<div *ngIf="c" [attr.x]="y"></div>"#);
    assert_has(&code, r#"consts:[[4,"ngIf"]]"#);
    assert_has(&code, r#"i0.ɵɵattribute("x",ctx_r0.y);"#);
    assert_has(root_template(&code), r#"if((rf&2)){i0.ɵɵproperty("ngIf",ctx.c);}"#);
}

#[test]
fn dom_only_attr_binding_is_a_dom_property() {
    let code = dom_only(r#"<ng-template attr.title="s" [attr.x]="y" [foo]="z"></ng-template>"#);
    assert_has(&code, r#"vars:2,consts:[["attr.title","s",3,"x","foo"]]"#);
    let tpl = root_template(&code);
    assert_has(tpl, r#"i0.ɵɵdomTemplate(0,C_ng_template_0_Template,0,0,"ng-template",0);"#);
    assert_has(tpl, r#"if((rf&2)){i0.ɵɵdomProperty("x",ctx.y)("foo",ctx.z);}"#);
}

/// DomOnly turns an aria property into an attribute, which is not in consts.
#[test]
fn dom_only_attr_aria_binding_is_an_attribute() {
    let code = dom_only(r#"<ng-template [attr.aria-label]="x"></ng-template>"#);
    assert!(!code.contains("consts:"), "{code}");
    let tpl = root_template(&code);
    assert_has(tpl, r#"i0.ɵɵdomTemplate(0,C_ng_template_0_Template,0,0,"ng-template");"#);
    assert_has(tpl, r#"if((rf&2)){i0.ɵɵattribute("aria-label",ctx.x);}"#);
}

/// Verified against @angular/compiler@19.2.0.
#[test]
fn v19_attr_binding_is_a_property() {
    let v19 = Some(AngularVersion::new(19, 2, 0));
    let code = compile(r#"<ng-template [attr.x]="y" [style.width]="w"></ng-template>"#, true, v19);
    assert_has(&code, r#"vars:2,consts:[[3,"x","width"]]"#);
    assert_has(
        root_template(&code),
        r#"if((rf&2)){i0.ɵɵproperty("x",ctx.y)("width",ctx.w,i0.ɵɵsanitizeStyle);}"#,
    );
}
