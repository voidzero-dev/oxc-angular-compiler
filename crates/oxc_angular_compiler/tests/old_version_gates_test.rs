//! Template output for Angular 19 and 20, where older compilers differ from
//! the latest one.
//!
//! Every expectation comes from the published `@angular/compiler` named in
//! each test (JIT facade, Full mode with `imports`, DomOnly mode without).
//! 19.2.0, 19.2.15 and 19.2.25 give the same output for every v19 template here.

#[path = "utils/parser_error.rs"]
mod parser_error;

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    AngularVersion, CompilationMode, TransformOptions, transform_angular_file,
};
use parser_error::without_parser_position;

fn compact(code: &str) -> String {
    code.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Compiles `template` in a standalone component. With `imports` the template
/// is compiled in Full mode, without it in DomOnly mode (v20.1+).
fn compile(template: &str, imports: bool, version: &str) -> String {
    let allocator = Allocator::default();
    let imports = if imports { "imports: [Foo]," } else { "" };
    let source = format!(
        "import {{ Component }} from '@angular/core';
import {{ Foo }} from './foo';
@Component({{ selector: 'c', {imports} template: `{template}` }})
export class C {{}}"
    );
    let options =
        TransformOptions { angular_version: AngularVersion::parse(version), ..Default::default() };
    let result = transform_angular_file(&allocator, "/x/c.ts", &source, Some(&options), None);
    assert!(result.diagnostics.is_empty(), "unexpected diagnostics: {:?}", result.diagnostics);
    compact(&result.code)
}

fn full(template: &str, version: &str) -> String {
    compile(template, true, version)
}

fn dom_only(template: &str, version: &str) -> String {
    compile(template, false, version)
}

#[track_caller]
fn assert_has(code: &str, needle: &str) {
    assert!(code.contains(needle), "missing `{needle}` in:\n{code}");
}

#[track_caller]
fn assert_lacks(code: &str, needle: &str) {
    assert!(!code.contains(needle), "unexpected `{needle}` in:\n{code}");
}

// ---------------------------------------------------------------------------
// ɵɵariaProperty (20.2.0-next.2+)
// ---------------------------------------------------------------------------

/// Verified against @angular/compiler@19.2.15, 20.1.8 and 20.2.0-next.1:
/// no `ɵɵariaProperty` yet.
#[test]
fn aria_binding_is_a_plain_property_before_20_2() {
    for version in ["19.2.15", "20.1.8", "20.2.0-next.1"] {
        let code = full(r#"<div [aria-label]="x"></div>"#, version);
        assert_has(&code, r#"i0.ɵɵproperty("aria-label",ctx.x);"#);
        assert_lacks(&code, "ariaProperty");

        let code = full(r#"<ng-template [aria-label]="x"></ng-template>"#, version);
        assert_has(&code, r#"i0.ɵɵproperty("aria-label",ctx.x);"#);
        assert_lacks(&code, "ariaProperty");
    }
}

/// Verified against @angular/compiler@19.2.15.
#[test]
fn ng_template_aria_bindings_19() {
    let code = full(
        r#"<ng-template [attr.aria-label]="x" [aria-describedby]="d" attr.aria-hidden="{{h}}"></ng-template>"#,
        "19.2.15",
    );
    assert_has(&code, r#"vars:3,consts:[[3,"aria-label","aria-describedby","aria-hidden"]]"#);
    assert_has(
        &code,
        r#"if((rf&2)){i0.ɵɵpropertyInterpolate("aria-hidden",ctx.h);i0.ɵɵproperty("aria-label",ctx.x)("aria-describedby",ctx.d);}"#,
    );
}

/// From 20.2.0-next.2 to 20.3.2 and 21.0.0-next.0 to 21.0.0-next.4 every
/// name that starts with `aria` (and is longer) is an ARIA property, so
/// `[ariaLabel]` and `[aria-]` use `ɵɵariaProperty` too. Verified against
/// @angular/compiler@20.2.0-next.2, 20.3.2 and 21.0.0-next.4.
#[test]
fn aria_prefixed_names_are_aria_properties_in_20_2_to_20_3_2() {
    for version in ["20.2.0-next.2", "20.3.0", "20.3.2", "21.0.0-next.4"] {
        let code =
            full(r#"<div [aria-label]="x" [ariaLabel]="y" [aria]="z" [aria-]="w"></div>"#, version);
        assert_has(
            &code,
            r#"if((rf&2)){i0.ɵɵariaProperty("aria-label",ctx.x)("ariaLabel",ctx.y);i0.ɵɵproperty("aria",ctx.z);i0.ɵɵariaProperty("aria-",ctx.w);}"#,
        );

        let code = full(r#"<div *ngIf="c" [ariaDescribedBy]="x"></div>"#, version);
        assert_has(&code, r#"i0.ɵɵariaProperty("ariaDescribedBy",ctx_r0.x);"#);
    }
}

/// Verified against @angular/compiler@20.3.3 and 21.0.0-next.5: only
/// `aria-*` names use `ɵɵariaProperty`.
#[test]
fn only_aria_dash_names_are_aria_properties_from_20_3_3() {
    for version in ["20.3.3", "21.0.0-next.5"] {
        let code =
            full(r#"<div [aria-label]="x" [ariaLabel]="y" [aria]="z" [aria-]="w"></div>"#, version);
        assert_has(
            &code,
            r#"if((rf&2)){i0.ɵɵariaProperty("aria-label",ctx.x);i0.ɵɵproperty("ariaLabel",ctx.y)("aria",ctx.z)("aria-",ctx.w);}"#,
        );
    }
}

/// DomOnly mode before 20.2.0-next.2 writes every property with
/// `ɵɵdomProperty` and keeps it in the consts. Verified against
/// @angular/compiler@20.1.8 and 20.2.0-next.1.
#[test]
fn dom_only_aria_binding_is_a_dom_property_before_20_2() {
    for version in ["20.1.8", "20.2.0-next.1"] {
        let code = dom_only(r#"<ng-template [aria-label]="x"></ng-template>"#, version);
        assert_has(&code, r#"vars:1,consts:[[3,"aria-label"]]"#);
        assert_has(
            &code,
            r#"i0.ɵɵdomTemplate(0,C_ng_template_0_Template,0,0,"ng-template",0);}if((rf&2)){i0.ɵɵdomProperty("aria-label",ctx.x);}"#,
        );

        let code = dom_only(r#"<div aria-label="{{x}}"></div>"#, version);
        assert_has(&code, r#"vars:2,consts:[[3,"aria-label"]]"#);
        assert_has(&code, r#"i0.ɵɵdomProperty("aria-label",i0.ɵɵinterpolate(ctx.x));"#);
    }
}

/// From 20.2.0-next.2 to 20.3.2 and 21.0.0-next.0 to 21.0.0-next.4, DomOnly
/// mode keeps an ARIA binding as a property (so it stays in the consts) and
/// writes it as `ɵɵattribute(ariaAttrName(name), ...)` in its own place.
/// Verified against @angular/compiler@20.2.0-next.2, 20.3.0, 20.3.2 and
/// 21.0.0-next.4.
#[test]
fn dom_only_aria_binding_is_a_reified_attribute_in_20_2_to_20_3_2() {
    for version in ["20.2.0-next.2", "20.3.0", "20.3.2", "21.0.0-next.4"] {
        let code = dom_only(r#"<ng-template [aria-label]="x"></ng-template>"#, version);
        assert_has(&code, r#"vars:1,consts:[[3,"aria-label"]]"#);
        assert_has(
            &code,
            r#"i0.ɵɵdomTemplate(0,C_ng_template_0_Template,0,0,"ng-template",0);}if((rf&2)){i0.ɵɵattribute("aria-label",ctx.x);}"#,
        );

        let code = dom_only(r#"<div aria-label="{{x}}"></div>"#, version);
        assert_has(&code, r#"vars:2,consts:[[3,"aria-label"]]"#);
        assert_has(&code, r#"i0.ɵɵattribute("aria-label",i0.ɵɵinterpolate(ctx.x));"#);

        let code = dom_only(
            r#"<div [aria-label]="x" [ariaLabel]="y" [aria]="z" [aria-]="w"></div>"#,
            version,
        );
        assert_has(&code, r#"consts:[[3,"aria-label","ariaLabel","aria","aria-"]]"#);
        assert_has(
            &code,
            r#"if((rf&2)){i0.ɵɵattribute("aria-label",ctx.x)("aria-label",ctx.y);i0.ɵɵdomProperty("aria",ctx.z);i0.ɵɵattribute("aria-",ctx.w);}"#,
        );

        let code = dom_only(r#"<div *ngIf="c" [ariaDescribedBy]="x"></div>"#, version);
        assert_has(&code, r#"i0.ɵɵattribute("aria-describedby",ctx_r0.x);"#);
    }
}

/// Verified against @angular/compiler@20.3.3 and 21.0.0-next.5: the
/// binding becomes an attribute binding and leaves the consts.
#[test]
fn dom_only_aria_binding_is_an_attribute_binding_from_20_3_3() {
    for version in ["20.3.3", "21.0.0-next.5"] {
        let code = dom_only(r#"<ng-template [aria-label]="x"></ng-template>"#, version);
        assert_lacks(&code, "consts:");
        assert_has(
            &code,
            r#"i0.ɵɵdomTemplate(0,C_ng_template_0_Template,0,0,"ng-template");}if((rf&2)){i0.ɵɵattribute("aria-label",ctx.x);}"#,
        );

        let code = dom_only(
            r#"<div [aria-label]="x" [ariaLabel]="y" [aria]="z" [aria-]="w"></div>"#,
            version,
        );
        assert_has(&code, r#"consts:[[3,"ariaLabel","aria","aria-"]]"#);
        assert_has(
            &code,
            r#"if((rf&2)){i0.ɵɵdomProperty("ariaLabel",ctx.y)("aria",ctx.z)("aria-",ctx.w);i0.ɵɵattribute("aria-label",ctx.x);}"#,
        );
    }
}

// ---------------------------------------------------------------------------
// Interpolation arguments (trailing "" kept before 20.0.0-next.2)
// ---------------------------------------------------------------------------

/// Verified against @angular/compiler@19.2.15.
#[test]
fn combined_interpolations_keep_trailing_empty_string_19() {
    let code = full(r#"<div title="a{{y}}"></div>"#, "19.2.15");
    assert_has(&code, r#"i0.ɵɵpropertyInterpolate1("title","a",ctx.y,"");"#);

    let code = full(r#"<span>a{{y}}</span>"#, "19.2.15");
    assert_has(&code, r#"i0.ɵɵtextInterpolate1("a",ctx.y,"");"#);

    let code = full(r#"<div style="a{{y}}" class="b{{z}}"></div>"#, "19.2.15");
    assert_has(&code, "vars:6");
    assert_has(
        &code,
        r#"i0.ɵɵstyleMapInterpolate1("a",ctx.y,"");i0.ɵɵclassMapInterpolate1("b",ctx.z,"");"#,
    );

    let code = full(r#"<div attr.x="a{{y}}" style.width="b{{z}}"></div>"#, "19.2.15");
    assert_has(&code, "vars:5");
    assert_has(
        &code,
        r#"i0.ɵɵstylePropInterpolate1("width","b",ctx.z,"");i0.ɵɵattributeInterpolate1("x","a",ctx.y,"");"#,
    );

    let code = full(r#"<a href="a{{y}}"></a>"#, "19.2.15");
    assert_has(&code, r#"i0.ɵɵpropertyInterpolate1("href","a",ctx.y,"",i0.ɵɵsanitizeUrl);"#);
}

/// `ɵɵattributeInterpolate*` takes no namespace in v19. Verified against
/// @angular/compiler@19.2.15.
#[test]
fn attribute_interpolation_has_no_namespace_19() {
    let code = full(r#"<div attr.xlink:href="a{{y}}"></div>"#, "19.2.15");
    assert_has(&code, r#"if((rf&2)){i0.ɵɵattributeInterpolate1("href","a",ctx.y,"");}"#);
}

/// Only `ɵɵstylePropInterpolate*` chains in v19. Verified against
/// @angular/compiler@19.2.15.
#[test]
fn combined_interpolations_do_not_chain_19() {
    let code = full(r#"<div title="{{y}}" foo="{{w}}"></div>"#, "19.2.15");
    assert_has(
        &code,
        r#"if((rf&2)){i0.ɵɵpropertyInterpolate("title",ctx.y);i0.ɵɵpropertyInterpolate("foo",ctx.w);}"#,
    );

    let code = full(
        r#"<div title="a{{y}}" foo="b{{z}}" attr.u="c{{v}}" attr.w="d{{x}}"></div>"#,
        "19.2.15",
    );
    assert_has(&code, "vars:8");
    assert_has(
        &code,
        r#"if((rf&2)){i0.ɵɵattributeInterpolate1("u","c",ctx.v,"");i0.ɵɵattributeInterpolate1("w","d",ctx.x,"");i0.ɵɵpropertyInterpolate1("title","a",ctx.y,"");i0.ɵɵpropertyInterpolate1("foo","b",ctx.z,"");}"#,
    );

    let code = full(r#"<div style.width="a{{y}}" style.height="b{{z}}"></div>"#, "19.2.15");
    assert_has(
        &code,
        r#"if((rf&2)){i0.ɵɵstylePropInterpolate1("width","a",ctx.y,"")("height","b",ctx.z,"");}"#,
    );
}

/// The trailing "" went away in 20.0.0-next.2, before the standalone
/// `ɵɵinterpolate*` instructions. Verified against
/// @angular/compiler@20.0.0-next.1 and 20.0.0-next.2.
#[test]
fn text_interpolation_drops_trailing_empty_string_from_20_0_0_next_2() {
    let code = full(r#"<span>a{{y}}</span>"#, "20.0.0-next.1");
    assert_has(&code, r#"i0.ɵɵtextInterpolate1("a",ctx.y,"");"#);

    let code = full(r#"<span>a{{y}}</span>"#, "20.0.0-next.2");
    assert_has(&code, r#"i0.ɵɵtextInterpolate1("a",ctx.y);"#);
}

// ---------------------------------------------------------------------------
// Variable slots of singleton interpolations (v19)
// ---------------------------------------------------------------------------

/// v19 gives a singleton property interpolation one slot, and does not
/// collapse singleton style/class interpolations before counting, so they
/// take three. Verified against @angular/compiler@19.2.15.
#[test]
fn singleton_interpolation_slots_19() {
    let code = full(r#"<div title="{{y}}"></div>"#, "19.2.15");
    assert_has(&code, "vars:1");
    assert_has(&code, r#"i0.ɵɵpropertyInterpolate("title",ctx.y);"#);

    let code = full(r#"<ng-template style="a{{y}}" title="{{z}}"></ng-template>"#, "19.2.15");
    assert_has(&code, r#"vars:4,consts:[[3,"title"]]"#);
    assert_has(
        &code,
        r#"if((rf&2)){i0.ɵɵstyleMapInterpolate1("a",ctx.y,"");i0.ɵɵpropertyInterpolate("title",ctx.z);}"#,
    );

    let code = full(r#"<div style="{{y}}" class="{{z}}" style.width.px="{{w}}"></div>"#, "19.2.15");
    assert_has(&code, "vars:9");
    assert_has(
        &code,
        r#"if((rf&2)){i0.ɵɵstyleMap(ctx.y);i0.ɵɵclassMap(ctx.z);i0.ɵɵstyleProp("width",ctx.w,"px");}"#,
    );
}

/// The slot count moves the pipe's var offset. Verified against
/// @angular/compiler@19.2.15.
#[test]
fn pipe_offset_after_singleton_interpolation_19() {
    let code = full(r#"<div title="{{y | p}}"></div>"#, "19.2.15");
    assert_has(&code, "decls:2,vars:3");
    assert_has(&code, r#"i0.ɵɵpropertyInterpolate("title",i0.ɵɵpipeBind1(1,1,ctx.y));"#);

    let code = full(r#"<div style="{{y | p}}" [id]="w | q"></div>"#, "19.2.15");
    assert_has(&code, "decls:3,vars:8");
    assert_has(
        &code,
        r#"if((rf&2)){i0.ɵɵstyleMap(i0.ɵɵpipeBind1(1,4,ctx.y));i0.ɵɵproperty("id",i0.ɵɵpipeBind1(2,6,ctx.w));}"#,
    );
}

// ---------------------------------------------------------------------------
// Prereleases of 20.0.0
// ---------------------------------------------------------------------------

/// The instructions of v20 came one by one in its prereleases, and an older runtime does not
/// export them. Verified against the published @angular/compiler of each version.
#[test]
fn instructions_added_in_the_prereleases_of_20_0() {
    for version in ["19.2.25", "20.0.0-next.0", "20.0.0-next.3"] {
        assert_lacks(&full("@if (a) {b}", version), "ɵɵconditionalCreate");
        assert_has(&full("@if (a) {b}", version), "i0.ɵɵtemplate(0,C_Conditional_0_Template,1,0)");
    }
    for version in ["20.0.0-next.4", "20.0.0"] {
        assert_has(&full("@if (a) {b}", version), "i0.ɵɵconditionalCreate(0,");
    }

    let template = r#"<b title="{{ x }}" lang="a {{ y }}"></b>"#;
    for version in ["20.0.0-next.2", "20.0.0-rc.0", "20.0.0-rc.1"] {
        let code = full(template, version);
        assert_has(&code, "vars:3,");
        assert_has(&code, r#"i0.ɵɵpropertyInterpolate("title",ctx.x);"#);
        assert_has(&code, r#"i0.ɵɵpropertyInterpolate1("lang","a",ctx.y);"#);
    }
    for version in ["20.0.0-rc.3", "20.0.0"] {
        let code = full(template, version);
        assert_has(&code, "vars:4,");
        assert_has(&code, r#"i0.ɵɵproperty("title",i0.ɵɵinterpolate(ctx.x))"#);
        assert_has(&code, r#"("lang",i0.ɵɵinterpolate1("a",ctx.y));"#);
    }
}

#[test]
fn host_property_before_20_0_0_next_5() {
    let host = |version: &str| {
        let allocator = Allocator::default();
        let source = "import { Directive } from '@angular/core';
@Directive({ selector: 'd', host: { '[title]': 'x' } })
export class D {}";
        let options = TransformOptions {
            angular_version: AngularVersion::parse(version),
            ..Default::default()
        };
        let result = transform_angular_file(&allocator, "/x/d.ts", source, Some(&options), None);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        compact(&result.code)
    };
    for version in ["19.2.25", "20.0.0-next.0", "20.0.0-next.4"] {
        assert_has(&host(version), r#"i0.ɵɵhostProperty("title",ctx.x);"#);
    }
    for version in ["20.0.0-next.5", "20.0.0"] {
        assert_has(&host(version), r#"i0.ɵɵdomProperty("title",ctx.x);"#);
    }
}

// ---------------------------------------------------------------------------
// Definition features of other versions
// ---------------------------------------------------------------------------

fn definitions(source: &str, version: &str) -> String {
    let allocator = Allocator::default();
    let options =
        TransformOptions { angular_version: AngularVersion::parse(version), ..Default::default() };
    let result = transform_angular_file(&allocator, "/x/c.ts", source, Some(&options), None);
    assert!(result.diagnostics.is_empty(), "unexpected diagnostics: {:?}", result.diagnostics);
    compact(&result.code)
}

/// Up to 19.1.6 the runtime runs a decorator input's transform only with
/// `ɵɵInputTransformsFeature`. Compared with @angular/compiler-cli@19.0.0 and
/// 19.2.17; the published compilers drop it between 19.1.6 and 19.1.7, and between
/// 19.2.0-next.3 and 19.2.0-rc.0.
#[test]
fn input_transforms_feature_before_19_1_7() {
    let source = "import { Component, Directive, Input, booleanAttribute } from '@angular/core';
@Directive({ selector: '[a]' }) export class A { @Input({ transform: booleanAttribute }) b: any; }
@Component({ selector: 'b-b', template: '' }) export class B { @Input({ transform: booleanAttribute }) b: any; ngOnChanges() {} }
@Directive({ selector: '[c]' }) export class C { @Input() b: any; }";
    for version in ["19.0.0", "19.1.6", "19.2.0-next.3"] {
        let code = definitions(source, version);
        assert_has(
            &code,
            r#"inputs:{b:[2,"b","b",booleanAttribute]},features:[i0.ɵɵInputTransformsFeature]}"#,
        );
        assert_has(&code, "features:[i0.ɵɵInputTransformsFeature,i0.ɵɵNgOnChangesFeature]");
        assert_has(&code, r#"type:C,selectors:[["","c",""]],inputs:{b:"b"}}"#);
    }
    for version in ["19.1.7", "19.2.0-rc.0", "22.3.3"] {
        assert_lacks(&definitions(source, version), "InputTransformsFeature");
    }
}

/// `input(1) as any` and `(input(1))` are initializer APIs since 20.0.5. Compared with
/// @angular/compiler-cli@19.2.17, 20.0.4, 20.0.5, 20.1.0-next.2 and 20.1.0-next.3.
#[test]
fn wrapped_initializer_apis_since_20_0_5() {
    let source = "import { Directive, input, output, viewChild } from '@angular/core';
@Directive({ selector: '[a]' }) export class A { a = input(1) as any; b = (output()); q = (viewChild('q') as any); }
@Directive({ selector: '[b]' }) export class B { a = input(1); }";
    for version in ["19.2.17", "20.0.4", "20.1.0-next.2"] {
        let code = definitions(source, version);
        assert_has(&code, r#"type:A,selectors:[["","a",""]]}"#);
        assert_has(&code, r#"type:B,selectors:[["","b",""]],inputs:{a:[1,"a"]}}"#);
    }
    for version in ["20.0.5", "20.1.0-next.3", "22.3.3"] {
        let code = definitions(source, version);
        assert_has(&code, r#"ɵɵviewQuerySignal(ctx.q,_c0,5)"#);
        assert_has(&code, r#"inputs:{a:[1,"a"]},outputs:{b:"b"}}"#);
    }
}

/// The compiler stopped reading `signals: true` in 22.3.0-rc.0. Compared with
/// @angular/compiler-cli@22.2.0 and 22.3.3.
#[test]
fn signals_flag_before_22_3() {
    let source = "import { Component, Directive } from '@angular/core';
@Directive({ selector: '[a]', signals: true } as any) export class A {}
@Component({ selector: 'b-b', template: '', signals: true } as any) export class B {}";
    for version in ["19.0.0", "22.2.0", "22.3.0-next.4"] {
        let code = definitions(source, version);
        assert_has(&code, r#"type:A,selectors:[["","a",""]],signals:true}"#);
        assert_has(&code, r#"type:B,selectors:[["b-b"]],signals:true,"#);
    }
    for version in ["22.3.0-rc.0", "22.3.3"] {
        let code = definitions(source, version);
        assert_has(&code, r#"type:A,selectors:[["","a",""]]}"#);
        assert_has(&code, r#"type:B,selectors:[["b-b"]],decls:0,"#);
    }
}

/// `ɵɵControlFeature` comes with 21.2.0-next.2, after which a directive's
/// `ɵngControlCreate` is called through it.
#[test]
fn control_feature_since_21_2() {
    let source = "import { Directive } from '@angular/core';
@Directive({ selector: '[a]' }) export class A { ɵngControlCreate() {} }";
    for version in ["19.0.0", "21.1.0", "21.2.0-next.1"] {
        assert_lacks(&definitions(source, version), "ControlFeature");
    }
    for version in ["21.2.0-next.2", "21.2.0", "22.3.3"] {
        assert_has(&definitions(source, version), "features:[i0.ɵɵControlFeature(null)]");
    }
}

/// ngtsc parses the expressions of `host` with the syntax of its own version. Compared with
/// @angular/compiler-cli@19.2.14, 20.3.7, 21.2.10 and 22.3.0.
#[test]
fn host_expressions_have_the_syntax_of_the_version() {
    let transform = |expression: &str, version: &str| {
        let source = format!(
            "import {{ Directive }} from '@angular/core';
@Directive({{ selector: 'd', host: {{ '(a)': '{expression}' }} }}) export class D {{}}"
        );
        let options = TransformOptions {
            angular_version: AngularVersion::parse(version),
            ..Default::default()
        };
        let allocator = Allocator::default();
        let result = transform_angular_file(&allocator, "/x/d.ts", &source, Some(&options), None);
        let errors: Vec<_> =
            result.diagnostics.iter().map(|d| without_parser_position(&d.message)).collect();
        (compact(&result.code), errors)
    };
    for (expression, version, code) in [
        ("in", "19.2.14", "ctx.in;"),
        ("x += 1", "20.3.7", "ctx.x += 1"),
        ("x++", "22.3.0", "ctx.x++"),
    ] {
        let (output, errors) = transform(expression, version);
        assert!(errors.is_empty(), "{version} {expression}: {errors:?}");
        assert_has(&output, &compact(code));
    }
    for (expression, version, error) in [
        (
            "in",
            "22.3.0",
            "Unexpected token in at column 1 in [in]\nEmpty expressions are not allowed",
        ),
        ("x += 1", "19.2.14", "Unexpected token = at column 4 in [x += 1]"),
        ("x++", "21.2.10", "Unexpected end of expression: x++ at the end of the expression [x++]"),
        ("a in b", "19.2.14", "Unexpected token 'in' at column 3 in [a in b]"),
    ] {
        assert_eq!(transform(expression, version).1, [error], "{version} {expression}");
    }
}

/// `ɵsetClassMetadata` lists signal members since 20.3.5 and 21.0.0-next.8, and only decorated
/// members before. Compared with @angular/compiler-cli@19.0.0, 19.2.17, 20.3.0, 20.3.5, 21.0.0
/// and 22.3.4.
#[test]
fn signal_members_in_class_metadata_since_20_3_5() {
    let source =
        "import { Directive, Input, contentChild, input, model, output } from '@angular/core';
@Directive({ selector: 'a' }) export class A {
  q = contentChild('a'); i = input(1); o = output(); m = model(2);
  @Input() z: any;
}
@Directive({ selector: 'b' }) export class B { q = contentChild('a'); }";
    for version in ["19.0.0", "19.2.17", "20.3.4", "21.0.0-next.7"] {
        let code = definitions(source, version);
        assert_has(&code, r#"args:[{selector:"a"}]}],null,{z:[{type:Input}]}));"#);
        assert_has(&code, r#"args:[{selector:"b"}]}],null,null));"#);
    }
    for version in ["20.3.5", "21.0.0-next.8", "21.0.0", "22.3.4"] {
        let code = definitions(source, version);
        assert_has(&code, r#"q:[{type:i0.ContentChild,args:["a",{isSignal:true}]}],i:["#);
        assert_has(&code, r#"],z:[{type:Input}]}));"#);
        assert_has(&code, r#",null,{q:[{type:i0.ContentChild,args:["a",{isSignal:true}]}]}));"#);
    }
}

/// The errors of a file, with the `Find more at ...` links left out.
fn errors(source: &str, version: &str) -> Vec<String> {
    let allocator = Allocator::default();
    let options =
        TransformOptions { angular_version: AngularVersion::parse(version), ..Default::default() };
    let result = transform_angular_file(&allocator, "/x/c.ts", source, Some(&options), None);
    let message = |error: &str| error.split(" Find more at ").next().unwrap().to_string();
    result.diagnostics.iter().map(|d| message(&d.message)).collect()
}

/// Compared with @angular/compiler-cli@19.0.0, 20.3.0, 21.0.0 and 22.3.3; the text changed
/// between 21.0.6 and 21.0.7, and between 21.1.0-next.4 and 21.1.0-rc.0.
#[test]
fn text_for_a_missing_template() {
    let source = "import { Component } from '@angular/core';
@Component({ selector: 'a' }) export class A {}";
    for version in ["19.0.0", "21.0.6", "21.1.0-next.4"] {
        assert_eq!(errors(source, version), ["component is missing a template"], "{version}");
    }
    for version in ["21.0.7", "21.0.9", "21.1.0-rc.0", "22.3.4"] {
        assert_eq!(
            errors(source, version),
            ["@Component is missing a template. Add either a `template` or `templateUrl`"],
            "{version}"
        );
    }
}

/// Two members with one binding name are an error since 22.0.0-next.0. Before, both are listed.
/// Compared with @angular/compiler-cli@19.0.0, 20.3.36, 21.2.28, 22.0.0-next.0 and 22.3.4.
#[test]
fn members_with_the_same_binding_name_before_22() {
    let source = "import { Component, Directive, EventEmitter, Input, Output, input, model, output } from '@angular/core';
@Directive({ selector: '[a]' }) export class A { modelValue = model<any>(); @Output() modelValueChange = new EventEmitter<any>(); @Input() a = 1; @Input('a') b = 2; }
@Directive({ selector: '[b]' }) export class B { a = input(1); b = input(2, { alias: 'a' }); @Output('x') c = new EventEmitter(); d = output({ alias: 'x' }); }
@Component({ selector: 'd', template: '' }) export class D { @Output() m = new EventEmitter(); @Output('m') n = new EventEmitter(); }";
    for version in ["19.0.0", "20.3.36", "21.2.28"] {
        let code = definitions(source, version);
        assert_has(
            &code,
            r#"inputs:{modelValue:[1,"modelValue"],a:"a",b:[0,"a","b"]},outputs:{modelValue:"modelValueChange",modelValueChange:"modelValueChange"}"#,
        );
        assert_has(&code, r#"inputs:{a:[1,"a"],b:[1,"a","b"]},outputs:{c:"x",d:"x"}"#);
        assert_has(&code, r#"outputs:{m:"m",n:"m"}"#);
    }
    for version in ["22.0.0-next.0", "22.0.0", "22.3.4"] {
        assert_eq!(
            errors(source, version),
            [
                "Input 'a' is bound to both 'a' and 'b'.",
                "Input 'a' is bound to both 'a' and 'b'.",
                "Output 'm' is bound to both 'm' and 'n'.",
            ],
            "{version}"
        );
    }

    // The checks after it still run.
    let source = "import { Directive, EventEmitter, Input, Output, model } from '@angular/core';
@Directive({ selector: '[a]' }) export class A { @Input() a = 1; @Input('a') static b = 2; }
@Directive({ selector: '[b]', outputs: ['valueChange'] }) export class B { value = model(1); valueChange = model(2); }";
    assert_eq!(
        errors(source, "21.2.28"),
        [
            "Input \"b\" is incorrectly declared as static member of \"A\".",
            "Output \"valueChange\" is unexpectedly declared in @Directive as well.",
        ]
    );
}

/// `i18n-on*` is an error since 20.3.27, 21.2.19, 22.0.1 and 22.1.0-next.0. 22.0.1 and
/// 22.1.0-next.0 take `on` and `only` for event handlers, too. Compared with
/// @angular/compiler-cli of each version here.
#[test]
fn i18n_of_an_event_attribute_by_version() {
    let source = |name: &str| {
        format!(
            "import {{ Component }} from '@angular/core';
@Component({{ selector: 'a', template: '<b {name}=\"x\" i18n-{name}></b>' }}) export class A {{}}"
        )
    };
    let rejected = |name: &str, version: &str| {
        let errors = errors(&source(name), version);
        if errors.is_empty() {
            return false;
        }
        let text = format!("Translating attribute '{name}' is disallowed for security reasons.");
        assert_eq!(errors, [text], "{version}");
        true
    };
    for version in ["19.2.25", "20.3.26", "21.2.18", "22.0.0"] {
        for name in ["onclick", "one", "ONCE", "on", "only"] {
            assert!(!rejected(name, version), "{name} {version}");
        }
    }
    for version in
        ["20.3.27", "21.2.19", "22.0.1", "22.0.2", "22.1.0-next.0", "22.1.0-next.1", "22.3.4"]
    {
        for name in ["onclick", "one", "ONCE"] {
            assert!(rejected(name, version), "{name} {version}");
        }
        for name in ["on", "only"] {
            let by_prefix = matches!(version, "22.0.1" | "22.1.0-next.0");
            assert_eq!(rejected(name, version), by_prefix, "{name} {version}");
        }
    }
}

/// Compared with @angular/compiler-cli@19.0.0, 20.3.0 and 21.0.0. `@Component.interpolation` is
/// read up to 21.0.0-next.5.
#[test]
fn custom_interpolation_markers_before_21() {
    let compile = |config: &str, version: &str, mode: CompilationMode| {
        let allocator = Allocator::default();
        let options = TransformOptions {
            angular_version: AngularVersion::parse(version),
            compilation_mode: mode,
            ..Default::default()
        };
        let source = format!(
            "import {{ Component }} from '@angular/core';
@Component({{ selector: 'c', {config} }}) export class C {{ a = 1; }}"
        );
        let result = transform_angular_file(&allocator, "/x/c.ts", &source, Some(&options), None);
        let errors: Vec<_> = result.diagnostics.iter().map(|d| d.message.to_string()).collect();
        (compact(&result.code), errors.join("\n"))
    };
    let config = "template: '<p title=\"[[a]]\">b [[ a ]]&amp;[[a]]</p><b i18n>x [[a]] {a, \
                  plural, =1 {[[a]]}}</b>', interpolation: ['[[', ']]']";
    for version in ["19.0.0", "20.3.0", "21.0.0-next.5"] {
        let (code, errors) = compile(config, version, CompilationMode::Full);
        assert_eq!(errors, "", "{version}");
        assert_has(&code, r#"i0.ɵɵtextInterpolate2("b",ctx.a,"&",ctx.a"#);
        assert_has(&code, r#"[3,"title"]"#);
        assert_has(
            &code,
            r#"original_code:{"icu":"{a,plural,=1{[[a]]}}","interpolation":"[[a]]"}"#,
        );
    }
    let (code, errors) = compile(config, "21.0.0-next.6", CompilationMode::Full);
    assert_eq!(errors, "");
    assert_has(&code, r#"["title","[[a]]"]"#);

    // The declaration of a library names them, the usual ones too.
    for (markers, expected) in [
        ("['[[', ']]']", r#"interpolation:["[[","]]"]"#),
        ("['{{', '}}']", r#"interpolation:["{{","}}"]"#),
    ] {
        let config = format!("template: 'a', interpolation: {markers}");
        let (code, _) = compile(&config, "20.3.0", CompilationMode::Partial);
        assert_has(&code, expected);
        let (code, _) = compile(&config, "21.0.0", CompilationMode::Partial);
        assert_eq!(code.matches("interpolation:").count(), 1, "only in the metadata: {code}");
    }

    for (config, message) in [
        (
            "template: '<p [title]=\"[[a]]\"></p>', interpolation: ['[[', ']]']",
            "Parser Error: Got interpolation ([[]]) where expression was expected at column 0 in \
             [[[a]]] in /x/c.ts@1:51",
        ),
        (
            "template: 'a', interpolation: ['<', '>']",
            "['<', '>'] contains unusable interpolation symbol.",
        ),
    ] {
        assert_eq!(compile(config, "20.3.0", CompilationMode::Full).1, message);
    }
}

/// Before 20.0.0-rc.1 the `ɵɵi18nExp()` of a view were made before its `@let` declarations and
/// temporary variables. Verified against ngtsc 19.2.17 and 20.0.7.
#[test]
fn i18n_expressions_come_first_before_20_0_0_rc_1() {
    let template = "<p i18n>{{ a }}</p>@let b = a;{{ b }}";
    let first = "i0.ɵɵadvance();i0.ɵɵi18nExp(ctx.a);i0.ɵɵi18nApply(1);constb_r1=ctx.a;i0.ɵɵadvance(2);i0.ɵɵtextInterpolate(b_r1);";
    for version in ["19.0.0", "19.2.17", "20.0.0-rc.0"] {
        assert_has(&full(template, version), first);
    }
    let last = "constb_r1=ctx.a;i0.ɵɵadvance();i0.ɵɵi18nExp(ctx.a);i0.ɵɵi18nApply(1);i0.ɵɵadvance();i0.ɵɵtextInterpolate(b_r1);";
    for version in ["20.0.0-rc.1", "20.0.7"] {
        assert_has(&full(template, version), last);
    }

    let template = "<p i18n>{{ a() }}</p>{{ c()?.d }}";
    assert_has(&full(template, "19.2.17"), "lettmp_2_0;");
    assert_has(&full(template, "20.0.7"), "lettmp_1_0;");
}

/// Before 22.2.4 a template literal in a template could miss its end. Its last expression is not
/// printed then. Verified against ngtsc 20.3.36, 21.2.28 and 22.0.8.
#[test]
fn a_template_literal_without_an_end() {
    let template = r#"<b [title]="\`x\${a}y\${b {c}\`"></b>"#;
    for version in ["20.3.36", "21.2.28", "22.0.8"] {
        assert_has(&full(template, version), "i0.ɵɵproperty(\"title\",`x${ctx.a}y`);");
    }
}
