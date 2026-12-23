//! Template gaps against Angular's compiler:
//!
//! - an `i18n-*` attribute inside `ngNonBindable` keeps its message
//!   (`NonBindableVisitor.visitAttribute` passes `attribute.i18n` on);
//! - `<ng-template>` inside `<svg>`/`<math>` (`:svg:ng-template`) is a plain
//!   template: `isPlainTemplate` and `isNgTemplate` strip the namespace.
//!
//! Expected output comes from @angular/compiler@22.3.0 (JIT facade, full mode),
//! in this emitter's spelling. The same code is in every published version
//! checked (19.2.0 to 22.1.8), so there is no version gate.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, transform_angular_file};

/// The whitespace-free output for a non-standalone component with `template`.
fn compile(template: &str) -> String {
    let source = format!(
        "import {{ Component }} from '@angular/core';\n\
         @Component({{ selector: 'x', standalone: false, template: `{template}` }})\n\
         export class X {{ x = true; y() {{}} }}\n"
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
fn assert_output(template: &str, expected: &[&str], absent: &[&str]) {
    let code = compile(template);
    for part in expected {
        assert!(code.contains(part), "`{template}` should contain `{part}`:\n{code}");
    }
    for part in absent {
        assert!(!code.contains(part), "`{template}` should not contain `{part}`:\n{code}");
    }
}

// ---------------------------------------------------------------------------
// i18n-* attributes inside ngNonBindable
// ---------------------------------------------------------------------------

/// verified against @angular/compiler@22.3.0, 21.2.0 and 20.3.0:
/// `goog.getMsg('t')` as `MSG_EXTERNAL_7440718924492475745$$_0`,
/// `return [['title', i18n_0]]`.
#[test]
fn non_bindable_child_keeps_i18n_attribute() {
    assert_output(
        r#"<div ngNonBindable><span i18n-title title="t"></span></div>"#,
        &[
            r#"constMSG_EXTERNAL_7440718924492475745$$_X_A_TS_0=/*@ts-ignore*/goog.getMsg("t");"#,
            "(i18n_0=$localize`t`);",
            r#"return[["title",i18n_0]];"#,
            r#"i0.ɵɵelementStart(0,"div");i0.ɵɵdisableBindings();i0.ɵɵelement(1,"span",0);i0.ɵɵenableBindings();i0.ɵɵelementEnd();"#,
        ],
        &[r#"consts:[["title","t"]]"#],
    );
}

/// verified against @angular/compiler@22.3.0, 21.2.0 and 20.3.0:
/// `MSG_EXTERNAL_cid$$_0 = goog.getMsg('t')`, `$localize` of `:m|d@@cid:t`,
/// `return [['title', i18n_0, 'other', 'o']]`.
#[test]
fn non_bindable_child_keeps_i18n_attribute_meaning_and_id() {
    assert_output(
        r#"<div ngNonBindable><span i18n-title="m|d@@cid" title="t" other="o"></span></div>"#,
        &[
            r#"constMSG_EXTERNAL_cid$$_X_A_TS_0=/*@ts-ignore*/goog.getMsg("t");"#,
            "(i18n_0=$localize`:m|d@@cid:t`);",
            r#"return[["title",i18n_0,"other","o"]];"#,
        ],
        &[],
    );
}

/// verified against @angular/compiler@22.3.0: both elements get a message,
/// `return [['title', i18n_0], ['title', i18n_1]]`, the child's from `u`.
#[test]
fn non_bindable_host_and_child_both_keep_i18n_attributes() {
    assert_output(
        r#"<div ngNonBindable i18n-title title="t"><span i18n-title title="u"></span></div>"#,
        &[
            r#"goog.getMsg("t");"#,
            r#"constMSG_EXTERNAL_8825970302962523199$$_X_A_TS_1=/*@ts-ignore*/goog.getMsg("u");"#,
            "(i18n_1=$localize`u`);",
            r#"return[["title",i18n_0],["title",i18n_1]];"#,
            r#"i0.ɵɵelementStart(0,"div",0);i0.ɵɵdisableBindings();i0.ɵɵelement(1,"span",1);"#,
        ],
        &[],
    );
}

/// verified against @angular/compiler@22.3.0: an empty value gets no message,
/// `consts: [['title', '']]`.
#[test]
fn non_bindable_child_empty_i18n_attribute_has_no_message() {
    assert_output(
        r#"<div ngNonBindable><span i18n-title title=""></span></div>"#,
        &[r#"consts:[["title",""]]"#],
        &["goog.getMsg", "$localize"],
    );
}

/// verified against @angular/compiler@22.3.0: an `<ng-template>` child is a
/// plain element (`ɵɵelement(1,'ng-template',0)`) and keeps the message.
#[test]
fn non_bindable_ng_template_child_keeps_i18n_attribute() {
    assert_output(
        r#"<div ngNonBindable><ng-template i18n-title title="t"></ng-template></div>"#,
        &[
            r#"constMSG_EXTERNAL_7440718924492475745$$_X_A_TS_0=/*@ts-ignore*/goog.getMsg("t");"#,
            r#"return[["title",i18n_0]];"#,
            r#"i0.ɵɵelement(1,"ng-template",0);"#,
        ],
        &["ɵɵtemplate("],
    );
}

/// verified against @angular/compiler@22.3.0: the element's own `i18n` is
/// dropped (plain `ɵɵtext(2,'hi')`), the attribute message stays.
#[test]
fn non_bindable_child_drops_element_i18n_but_keeps_attribute_message() {
    assert_output(
        r#"<div ngNonBindable><span i18n i18n-title title="t">hi</span></div>"#,
        &[
            r#"constMSG_EXTERNAL_7440718924492475745$$_X_A_TS_0=/*@ts-ignore*/goog.getMsg("t");"#,
            r#"return[["title",i18n_0]];"#,
            r#"i0.ɵɵelementStart(1,"span",0);i0.ɵɵtext(2,"hi");i0.ɵɵelementEnd();"#,
        ],
        &["ɵɵi18n"],
    );
}

/// i18n mixed with ngNonBindable leaves placeholders with no value: an
/// interpolated `i18n-*` attribute inside ngNonBindable, or `i18n` on or
/// around the ngNonBindable element. Angular fails on all of them:
/// @angular/compiler@22.3.0 (JIT facade) throws "Cannot read properties of
/// undefined (reading 'visitExpression')", as do 20.3.0 and 19.2.15 for the
/// attribute cases. So oxc reports an error, and the text names ngNonBindable.
#[test]
fn non_bindable_i18n_placeholder_is_an_error() {
    for (template, placeholder) in [
        (r#"<div ngNonBindable><span i18n-title title="{{x}}"></span></div>"#, "INTERPOLATION"),
        (r#"<div ngNonBindable><span i18n-title title="a {{x}} b"></span></div>"#, "INTERPOLATION"),
        (r#"<div ngNonBindable i18n>x {{y}}</div>"#, "INTERPOLATION"),
        (r#"<div i18n><b ngNonBindable>x {{y}}</b></div>"#, "INTERPOLATION"),
        (r#"<div ngNonBindable i18n><span>x</span></div>"#, "START_TAG_SPAN"),
    ] {
        let source = format!(
            "import {{ Component }} from '@angular/core';\n\
             @Component({{ selector: 'x', standalone: false, template: `{template}` }})\n\
             export class X {{ x = true; }}\n"
        );
        let allocator = Allocator::default();
        let result = transform_angular_file(
            &allocator,
            "/x/a.ts",
            &source,
            Some(&TransformOptions::default()),
            None,
        );
        let messages: Vec<String> = result.diagnostics.iter().map(ToString::to_string).collect();
        assert!(
            messages.iter().any(|m| m.contains(&format!("\"{placeholder}\" has no value"))
                && m.contains("i18n meets ngNonBindable")),
            "`{template}`: {messages:?}"
        );
    }
}

// ---------------------------------------------------------------------------
// <ng-template> inside <svg> / <math>
// ---------------------------------------------------------------------------

/// verified against @angular/compiler@22.3.0 and 20.3.0:
/// `template(1,C__svg_ng_template_1_Template,0,0,'ng-template',0)`,
/// `advance(); property('foo',ctx.x)`, `consts: [[3,'foo']]`, `vars: 1`.
#[test]
fn svg_ng_template_keeps_property_binding() {
    assert_output(
        r#"<svg><ng-template [foo]="x"></ng-template></svg>"#,
        &[
            r#"decls:2,vars:1,consts:[[3,"foo"]],"#,
            r#"i0.ɵɵnamespaceSVG();i0.ɵɵelementStart(0,"svg");i0.ɵɵtemplate(1,X__svg_ng_template_1_Template,0,0,"ng-template",0);i0.ɵɵelementEnd();"#,
            r#"if((rf&2)){i0.ɵɵadvance();i0.ɵɵproperty("foo",ctx.x);}"#,
        ],
        &[],
    );
}

/// verified against @angular/compiler@22.3.0 and 20.3.0:
/// `consts: [['attr','a',3,'bar','foo','z']]`, `vars: 2`, a `bar` listener
/// after the template, `property('foo',ctx.x)('z',ctx.x)`.
#[test]
fn svg_ng_template_keeps_listener_and_attr_binding() {
    assert_output(
        r#"<svg><ng-template [foo]="x" (bar)="y()" attr="a" [attr.z]="x" let-item><g></g></ng-template></svg>"#,
        &[
            r#"decls:2,vars:2,consts:[["attr","a",3,"bar","foo","z"]],"#,
            r#"i0.ɵɵtemplate(1,X__svg_ng_template_1_Template,1,0,"ng-template",0);i0.ɵɵlistener("bar",functionX_Template_ng_template_bar_1_listener(){returnctx.y();});i0.ɵɵelementEnd();"#,
            r#"i0.ɵɵadvance();i0.ɵɵproperty("foo",ctx.x)("z",ctx.x);"#,
            r#"functionX__svg_ng_template_1_Template(rf,ctx){if((rf&1)){i0.ɵɵnamespaceSVG();i0.ɵɵelement(0,"g");}}"#,
        ],
        &[],
    );
}

/// verified against @angular/compiler@22.3.0:
/// `template(1,C__math_ng_template_1_Template,0,0,'ng-template',0)`,
/// `property('foo',ctx.x)`, `vars: 1`.
#[test]
fn math_ng_template_keeps_property_binding() {
    assert_output(
        r#"<math><ng-template [foo]="x"></ng-template></math>"#,
        &[
            r#"decls:2,vars:1,consts:[[3,"foo"]],"#,
            r#"i0.ɵɵnamespaceMathML();i0.ɵɵelementStart(0,"math");i0.ɵɵtemplate(1,X__math_ng_template_1_Template,0,0,"ng-template",0);"#,
            r#"i0.ɵɵadvance();i0.ɵɵproperty("foo",ctx.x);"#,
        ],
        &[],
    );
}

/// verified against @angular/compiler@22.3.0: with `*ngIf` the inner
/// svg template is plain and binds `foo` from the outer context:
/// `C_1__svg_ng_template_0_Template`, `property('foo',ctx_r0.x)`,
/// `consts: [[4,'ngIf'],[3,'foo']]`.
#[test]
fn svg_ng_template_with_structural_directive() {
    assert_output(
        r#"<svg><ng-template *ngIf="x" [foo]="x"></ng-template></svg>"#,
        &[
            r#"consts:[[4,"ngIf"],[3,"foo"]],"#,
            r#"i0.ɵɵtemplate(0,X_1__svg_ng_template_0_Template,0,0,"ng-template",1);"#,
            r#"constctx_r0=i0.ɵɵnextContext();i0.ɵɵproperty("foo",ctx_r0.x);"#,
            r#"i0.ɵɵtemplate(1,X_1_Template,1,1,null,0);"#,
        ],
        &[],
    );
}

/// verified against @angular/compiler@22.3.0: `i18n` on an svg template
/// opens an i18n block in its view (`i18n(0,0)`), `consts: [i18n_0]`.
#[test]
fn svg_ng_template_with_i18n_content() {
    assert_output(
        r#"<svg><ng-template i18n>hello</ng-template></svg>"#,
        &[
            r#"functionX__svg_ng_template_1_Template(rf,ctx){if((rf&1)){i0.ɵɵi18n(0,0);}}"#,
            r#"constMSG_EXTERNAL_3964919876711037238$$_X_A_TS_0=/*@ts-ignore*/goog.getMsg("hello");"#,
            "return[i18n_0];",
            r#"i0.ɵɵtemplate(1,X__svg_ng_template_1_Template,1,0,"ng-template");"#,
        ],
        &[],
    );
}

// ---------------------------------------------------------------------------
// @defer dependency matching sees an svg <ng-template> like a plain one
// ---------------------------------------------------------------------------

#[cfg(feature = "cross_file_elision")]
mod defer_matching {
    use oxc_allocator::Allocator;
    use oxc_angular_compiler::{TransformOptions, transform_angular_file};
    use tempfile::TempDir;

    fn compile(template: &str) -> String {
        let dir = TempDir::new().unwrap();
        let app = dir.path().join("app");
        std::fs::create_dir_all(&app).unwrap();
        std::fs::write(
            app.join("dep.ts"),
            "import { Directive } from '@angular/core';\n\
             @Directive({ selector: '[appDep]' })\n\
             export class Dep {}\n",
        )
        .unwrap();
        let source = format!(
            "import {{ Component }} from '@angular/core';\n\
             import {{ Dep }} from './dep';\n\
             @Component({{ selector: 'app-parent', imports: [Dep], template: `{template}` }})\n\
             export class Parent {{}}\n"
        );
        let path = app.join("parent.component.ts");
        std::fs::write(&path, &source).unwrap();
        let allocator = Allocator::default();
        let options = TransformOptions { resolve_imported_values: true, ..Default::default() };
        let result = transform_angular_file(
            &allocator,
            path.to_str().unwrap(),
            &source,
            Some(&options),
            None,
        );
        assert!(!result.has_errors(), "{:?}", result.diagnostics);
        result.code
    }

    /// verified against @angular/compiler-cli@22.3.0 (ngtsc full): the svg
    /// template matches `[appDep]`, so `Dep` stays eager:
    /// `Parent_Defer_3_DepsFn = () => [Dep]`, `dependencies: [Dep]`.
    #[test]
    fn svg_ng_template_used_eagerly_keeps_dependency_eager() {
        let code = compile(
            "<svg><ng-template appDep></ng-template></svg> @defer { <ng-template appDep></ng-template> }",
        );
        assert!(!code.contains("import(\"./dep\")"), "`./dep` must stay eager:\n{code}");
    }

    /// verified against @angular/compiler-cli@22.3.0 (ngtsc full): used only
    /// inside `@defer`, `Dep` is lazy: `import("./dep").then(m => m.Dep)`.
    #[test]
    fn svg_ng_template_used_only_inside_defer_is_lazy_loaded() {
        let code = compile("@defer { <svg><ng-template appDep></ng-template></svg> }");
        let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(
            compact.contains("import(\"./dep\").then((m)=>m.Dep)")
                || compact.contains("import(\"./dep\").then(m=>m.Dep)"),
            "`Dep` must be lazy:\n{code}"
        );
    }
}
