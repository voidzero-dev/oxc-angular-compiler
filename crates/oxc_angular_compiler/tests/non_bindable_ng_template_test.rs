//! Inside an `ngNonBindable` element, Angular's `NonBindableVisitor` builds every
//! child as a plain element: `<ng-template>` is not an embedded view and
//! `<ng-content>` is not a projection slot. Their attributes stay as text.
//!
//! The expected output was verified against @angular/compiler@22.3.0 (and the same
//! shapes on 19.2.15, 20.3.15, 21.2.0, 22.0.8 and 22.1.8), in this emitter's
//! spelling. `standalone: false` gives the full instructions (`ɵɵelementStart`);
//! a standalone component without dependencies gets the DOM-only ones.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, transform_angular_file};

/// The whitespace-free output for a component with `template`.
fn compile(template: &str, standalone: bool) -> String {
    let source = format!(
        "import {{ Component }} from '@angular/core';\n\
         @Component({{ selector: 'x', standalone: {standalone}, template: `{template}` }})\n\
         export class X {{ x = true; f() {{}} }}\n"
    );
    let allocator = Allocator::default();
    let result = transform_angular_file(
        &allocator,
        "/x/a.ts",
        &source,
        Some(&TransformOptions::default()),
        None,
    );
    assert!(result.diagnostics.is_empty(), "`{template}`: {:?}", result.diagnostics);
    result.code.chars().filter(|c| !c.is_whitespace()).collect()
}

#[track_caller]
fn assert_output(template: &str, standalone: bool, expected: &[&str], absent: &[&str]) {
    let code = compile(template, standalone);
    for part in expected {
        assert!(code.contains(part), "`{template}` should contain `{part}`:\n{code}");
    }
    for part in absent {
        assert!(!code.contains(part), "`{template}` should not contain `{part}`:\n{code}");
    }
}

/// verified against @angular/compiler@22.3.0
#[test]
fn ng_template_child_is_a_plain_element() {
    assert_output(
        "<div ngNonBindable><ng-template><span>{{a}}</span></ng-template></div>",
        false,
        &[
            "decls:4,vars:0,template:",
            r#"i0.ɵɵelementStart(0,"div");i0.ɵɵdisableBindings();i0.ɵɵelementStart(1,"ng-template")(2,"span");i0.ɵɵtext(3,"{{a}}");i0.ɵɵelementEnd()();i0.ɵɵenableBindings();i0.ɵɵelementEnd();"#,
        ],
        &["ɵɵtemplate(", "X_ng_template_", "consts:"],
    );
}

/// verified against @angular/compiler@22.3.0
#[test]
fn ng_template_child_keeps_bindings_as_text() {
    assert_output(
        r#"<div ngNonBindable><ng-template [ngIf]="x" (click)="f()" title="t">{{b}}</ng-template></div>"#,
        false,
        &[
            r#"decls:3,vars:0,consts:[["[ngIf]","x","(click)","f()","title","t"]],"#,
            r#"i0.ɵɵelementStart(0,"div");i0.ɵɵdisableBindings();i0.ɵɵelementStart(1,"ng-template",0);i0.ɵɵtext(2,"{{b}}");i0.ɵɵelementEnd();i0.ɵɵenableBindings();i0.ɵɵelementEnd();"#,
        ],
        &["ɵɵtemplate(", "ɵɵlistener("],
    );
}

/// verified against @angular/compiler@22.3.0
#[test]
fn nested_ng_template_with_reference_and_variable() {
    assert_output(
        "<div ngNonBindable><p><b><ng-template #r let-i>{{c}}</ng-template></b></p></div>",
        false,
        &[
            r##"decls:5,vars:0,consts:[["#r","","let-i",""]],"##,
            r#"i0.ɵɵdisableBindings();i0.ɵɵelementStart(1,"p")(2,"b")(3,"ng-template",0);i0.ɵɵtext(4,"{{c}}");i0.ɵɵelementEnd()()();i0.ɵɵenableBindings();"#,
        ],
        &["ɵɵtemplate("],
    );
}

/// verified against @angular/compiler@22.3.0
#[test]
fn ng_template_child_with_structural_attribute() {
    assert_output(
        r#"<div ngNonBindable><ng-template *ngIf="x">{{y}}</ng-template></div>"#,
        false,
        &[
            r#"decls:3,vars:0,consts:[["*ngIf","x"]],"#,
            r#"i0.ɵɵdisableBindings();i0.ɵɵelementStart(1,"ng-template",0);i0.ɵɵtext(2,"{{y}}");i0.ɵɵelementEnd();i0.ɵɵenableBindings();"#,
        ],
        &["ɵɵtemplate("],
    );
}

/// `ngNonBindable` on the `<ng-template>` itself keeps that template, but an
/// `<ng-template>` inside it is an element.
/// verified against @angular/compiler@22.3.0
#[test]
fn ng_template_inside_non_bindable_ng_template() {
    assert_output(
        "<ng-template ngNonBindable><span>{{h}}</span><ng-template>{{z}}</ng-template></ng-template>",
        false,
        &[
            r#"i0.ɵɵelementStart(0,"span");i0.ɵɵtext(1,"{{h}}");i0.ɵɵelementEnd();i0.ɵɵelementStart(2,"ng-template");i0.ɵɵtext(3,"{{z}}");i0.ɵɵelementEnd();"#,
            r#"i0.ɵɵtemplate(0,X_ng_template_0_Template,4,0,"ng-template");"#,
        ],
        &["X_ng_template_0_ng_template_"],
    );
}

/// verified against @angular/compiler@22.3.0
#[test]
fn ng_template_child_in_svg() {
    assert_output(
        "<div ngNonBindable><svg><ng-template><circle></circle></ng-template></svg></div>",
        false,
        &[
            "decls:4,vars:0,",
            r#"i0.ɵɵdisableBindings();i0.ɵɵnamespaceSVG();i0.ɵɵelementStart(1,"svg")(2,"ng-template");i0.ɵɵelement(3,"circle");i0.ɵɵelementEnd()();i0.ɵɵenableBindings();"#,
        ],
        &["ɵɵtemplate("],
    );
    assert_output(
        "<div ngNonBindable><svg:ng-template>x</svg:ng-template><NG-TEMPLATE>y</NG-TEMPLATE></div>",
        false,
        &[
            "decls:5,vars:0,",
            r#"i0.ɵɵdisableBindings();i0.ɵɵnamespaceSVG();i0.ɵɵelementStart(1,"ng-template");i0.ɵɵtext(2,"x");i0.ɵɵelementEnd();i0.ɵɵnamespaceHTML();i0.ɵɵelementStart(3,"NG-TEMPLATE");i0.ɵɵtext(4,"y");i0.ɵɵelementEnd();i0.ɵɵenableBindings();"#,
        ],
        &["ɵɵtemplate("],
    );
}

/// verified against @angular/compiler@22.3.0
#[test]
fn ng_content_child_is_a_plain_element() {
    assert_output(
        r#"<div ngNonBindable><ng-content select="a"></ng-content></div>"#,
        false,
        &[
            r#"decls:2,vars:0,consts:[["select","a"]],"#,
            r#"i0.ɵɵelementStart(0,"div");i0.ɵɵdisableBindings();i0.ɵɵelement(1,"ng-content",0);i0.ɵɵenableBindings();i0.ɵɵelementEnd();"#,
        ],
        &["ɵɵprojection", "ngContentSelectors"],
    );
}

/// Only the `<ng-content>` outside `ngNonBindable` is a slot.
/// verified against @angular/compiler@22.3.0
#[test]
fn ng_content_child_next_to_a_real_slot() {
    assert_output(
        r#"<div ngNonBindable><ng-content *ngIf="x"></ng-content><ng-content></ng-content></div><ng-content select="b"></ng-content>"#,
        false,
        &[
            r#"const_c0=[[["b"]]];const_c1=["b"];"#,
            r#"ngContentSelectors:_c1,decls:4,vars:0,consts:[["*ngIf","x"]],"#,
            r#"i0.ɵɵprojectionDef(_c0);i0.ɵɵelementStart(0,"div");i0.ɵɵdisableBindings();i0.ɵɵelement(1,"ng-content",0)(2,"ng-content");i0.ɵɵenableBindings();i0.ɵɵelementEnd();i0.ɵɵprojection(3);"#,
        ],
        &[],
    );
}

/// DOM-only mode (standalone, no dependencies).
/// verified against @angular/compiler@22.3.0 with `hasDirectiveDependencies: false`
#[test]
fn dom_only_mode() {
    assert_output(
        "<div ngNonBindable><ng-template><span>{{a}}</span></ng-template></div>",
        true,
        &[
            "decls:4,vars:0,template:",
            r#"i0.ɵɵdomElementStart(0,"div");i0.ɵɵdisableBindings();i0.ɵɵdomElementStart(1,"ng-template")(2,"span");i0.ɵɵtext(3,"{{a}}");i0.ɵɵdomElementEnd()();i0.ɵɵenableBindings();i0.ɵɵdomElementEnd();"#,
        ],
        &["ɵɵdomTemplate("],
    );
    assert_output(
        r#"<div ngNonBindable><ng-template [ngIf]="x" (click)="f()" title="t">{{b}}</ng-template></div>"#,
        true,
        &[
            r#"decls:3,vars:0,consts:[["[ngIf]","x","(click)","f()","title","t"]],"#,
            r#"i0.ɵɵdomElementStart(0,"div");i0.ɵɵdisableBindings();i0.ɵɵdomElementStart(1,"ng-template",0);i0.ɵɵtext(2,"{{b}}");i0.ɵɵdomElementEnd();i0.ɵɵenableBindings();i0.ɵɵdomElementEnd();"#,
        ],
        &["ɵɵdomTemplate("],
    );
    assert_output(
        r#"<div ngNonBindable><ng-content select="a"></ng-content><ng-container>c</ng-container></div>"#,
        true,
        &[
            r#"decls:4,vars:0,consts:[["select","a"]],"#,
            r#"i0.ɵɵdomElementStart(0,"div");i0.ɵɵdisableBindings();i0.ɵɵdomElement(1,"ng-content",0);i0.ɵɵdomElementContainerStart(2);i0.ɵɵtext(3,"c");i0.ɵɵdomElementContainerEnd();i0.ɵɵenableBindings();i0.ɵɵdomElementEnd();"#,
        ],
        &["ɵɵprojection"],
    );
    assert_output(
        "<ng-template ngNonBindable><ng-template>{{z}}</ng-template></ng-template>",
        true,
        &[
            r#"i0.ɵɵdomElementStart(0,"ng-template");i0.ɵɵtext(1,"{{z}}");i0.ɵɵdomElementEnd();"#,
            r#"i0.ɵɵdomTemplate(0,X_ng_template_0_Template,2,0,"ng-template");"#,
        ],
        &[],
    );
}

/// A nested `ngNonBindable` keeps its value as text, so an interpolation in it
/// never runs; the element still gets its own disable/enable pair.
/// verified against @angular/compiler@22.3.0
#[test]
fn nested_non_bindable_value_stays_text() {
    assert_output(
        r#"<div ngNonBindable><span ngNonBindable="{{probe()}}">{{a}}</span><b mark></b></div>"#,
        false,
        &[
            r#"decls:4,vars:0,consts:[["mark",""]],"#,
            r#"i0.ɵɵelementStart(0,"div");i0.ɵɵdisableBindings();i0.ɵɵelementStart(1,"span");i0.ɵɵdisableBindings();i0.ɵɵtext(2,"{{a}}");i0.ɵɵenableBindings();i0.ɵɵelementEnd();i0.ɵɵelement(3,"b",0);i0.ɵɵenableBindings();i0.ɵɵelementEnd();"#,
        ],
        &["ctx.probe", "ɵɵproperty("],
    );
    assert_output(
        r#"<div ngNonBindable><ng-content ngNonBindable="{{probe()}}"></ng-content></div>"#,
        false,
        &[
            "decls:2,vars:0,template:",
            r#"i0.ɵɵelementStart(0,"div");i0.ɵɵdisableBindings();i0.ɵɵelement(1,"ng-content");i0.ɵɵenableBindings();i0.ɵɵelementEnd();"#,
        ],
        &["ctx.probe", "ɵɵproperty(", "consts:"],
    );
    assert_output(
        r#"<div ngNonBindable><span [ngNonBindable]="x">{{a}}</span></div>"#,
        false,
        &[
            r#"decls:3,vars:0,consts:[["[ngNonBindable]","x"]],"#,
            r#"i0.ɵɵelementStart(0,"div");i0.ɵɵdisableBindings();i0.ɵɵelementStart(1,"span",0);i0.ɵɵtext(2,"{{a}}");i0.ɵɵelementEnd();i0.ɵɵenableBindings();i0.ɵɵelementEnd();"#,
        ],
        &["ɵɵproperty("],
    );
}
