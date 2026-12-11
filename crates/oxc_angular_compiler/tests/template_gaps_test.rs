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
            r#"constMSG_EXTERNAL_7440718924492475745$$_X_A_TS_0=goog.getMsg("t");"#,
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
            r#"constMSG_EXTERNAL_cid$$_X_A_TS_0=goog.getMsg("t");"#,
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
            r#"constMSG_EXTERNAL_8825970302962523199$$_X_A_TS_1=goog.getMsg("u");"#,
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
            r#"constMSG_EXTERNAL_7440718924492475745$$_X_A_TS_0=goog.getMsg("t");"#,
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
            r#"constMSG_EXTERNAL_7440718924492475745$$_X_A_TS_0=goog.getMsg("t");"#,
            r#"return[["title",i18n_0]];"#,
            r#"i0.ɵɵelementStart(1,"span",0);i0.ɵɵtext(2,"hi");i0.ɵɵelementEnd();"#,
        ],
        &["ɵɵi18n"],
    );
}
