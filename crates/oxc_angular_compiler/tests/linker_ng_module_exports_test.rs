//! The NgModules of a library that ngtsc compiled in full mode.
//!
//! ngtsc sets their scope only if `ngJitMode` isn't `false`. The linker keeps their `exports`, which
//! a component compiled by Oxc reads at run time.

use oxc_allocator::Allocator;
use oxc_angular_compiler::linker::{LinkOptions, link_with_options};

const NO_JIT: LinkOptions = LinkOptions {
    angular_version: None,
    sourcemap: false,
    linker_jit_mode: false,
    omit_ng_module_scope: false,
    unknown_declaration_version_handling:
        oxc_angular_compiler::linker::UnknownDeclarationVersionHandling::Error,
};

/// The code that the linker makes of `code`, `None` if it leaves it as it is.
fn link(code: &str, options: &LinkOptions) -> Option<String> {
    let result = link_with_options(&Allocator::default(), code, "lib.mjs", options);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert!(result.linked || result.code == code, "{}", result.code);
    result.linked.then_some(result.code)
}

/// `code` with each `from` replaced by its `to`, once.
#[track_caller]
fn edited(code: &str, edits: &[(&str, &str)]) -> String {
    edits.iter().fold(code.to_string(), |code, (from, to)| {
        assert_eq!(code.matches(from).count(), 1, "{from} in {code}");
        code.replace(from, to)
    })
}

/// The output of ngtsc 22.3, for ES2022.
const LIBRARY: &str = r#"
import { Component, NgModule } from '@angular/core';
import { CommonModule } from '@angular/common';
import * as i0 from "@angular/core";
export class Badge {}
export class BadgeModule {
    static ɵfac = function BadgeModule_Factory(__ngFactoryType__) { return new (__ngFactoryType__ || BadgeModule)(); };
    static ɵmod = /*@__PURE__*/ i0.ɵɵdefineNgModule({ type: BadgeModule });
    static ɵinj = /*@__PURE__*/ i0.ɵɵdefineInjector({ imports: [CommonModule] });
}
(() => { (typeof ngDevMode === "undefined" || ngDevMode) && i0.ɵsetClassMetadata(BadgeModule, [{
        type: NgModule,
        args: [{ declarations: [Badge], imports: [CommonModule], exports: [Badge, CommonModule] }]
    }], null, null); })();
(function () { (typeof ngJitMode === "undefined" || ngJitMode) && i0.ɵɵsetNgModuleScope(BadgeModule, { declarations: [Badge], imports: [CommonModule], exports: [Badge, CommonModule] }); })();
export class LazyModule {
    static ɵmod = /*@__PURE__*/ i0.ɵɵdefineNgModule({ type: LazyModule, id: 'lazy' });
}
(function () { (typeof ngJitMode === "undefined" || ngJitMode) && i0.ɵɵsetNgModuleScope(LazyModule, { declarations: () => [Late], exports: () => [Late] }); })();
i0.ɵɵregisterNgModuleType(LazyModule, 'lazy');
export class Late {}
"#;

#[test]
fn keeps_the_exports_in_the_definition() {
    let expected = edited(
        LIBRARY,
        &[
            (
                "{ type: BadgeModule }",
                "{ exports: () => [Badge, CommonModule], type: BadgeModule }",
            ),
            ("{ type: LazyModule,", "{ exports: () => [Late], type: LazyModule,"),
        ],
    );
    assert_eq!(link(LIBRARY, &NO_JIT), Some(expected));
}

#[test]
fn leaves_a_library_for_jit_as_it_is() {
    let jit = LinkOptions { linker_jit_mode: true, ..NO_JIT };
    assert_eq!(link(LIBRARY, &jit), None);
}

/// ngtsc 14 for ES2015, and a bundler that writes escapes.
#[test]
fn reads_static_members_after_the_class() {
    let code = r#"
class M {}
M.ɵmod = /*@__PURE__*/ i0.ɵɵdefineNgModule({ type: M });
(function () { (typeof ngJitMode === "undefined" || ngJitMode) && i0.ɵɵsetNgModuleScope(M, { declarations: function () { return [A]; }, exports: function () { return [A]; } }); })();
class A {}
"#;
    for code in [code.to_string(), code.replace('ɵ', r"\u0275")] {
        let exports = "{ exports: function () { return [A]; }, type: M }";
        assert_eq!(link(&code, &NO_JIT), Some(edited(&code, &[("{ type: M }", exports)])));
    }
}

/// The class of a minified library has another name inside, the guard another form, and the call can
/// be in the middle of a statement. A module without a scope has only the definition.
#[test]
fn finds_the_definition_in_minified_code() {
    let code = "var a=class{},b=class{},d=class t{static ɵmod=e.ɵɵdefineNgModule({type:t})};\
                f(d,null),(function(){(typeof ngJitMode>`u`||ngJitMode)&&e.ɵɵsetNgModuleScope(d,{exports:[a]})})();\
                var g=class t{static ɵmod=e.ɵɵdefineNgModule({type:t,id:`g`})};\
                class h{static\"ɵmod\"=e.ɵɵdefineNgModule({type:h,bootstrap:[a]})}\
                f(h,null),(\"undefined\"==typeof ngJitMode||ngJitMode)&&e.ɵɵsetNgModuleScope(h,{exports:[b,d]});";
    let expected = edited(
        code,
        &[
            ("{type:t}", "{ exports: () => [a],type:t}"),
            ("{type:h,", "{ exports: () => [b,d],type:h,"),
        ],
    );
    assert_eq!(link(code, &NO_JIT), Some(expected));
}

/// `t` is the module itself in its class. A scope with no definition before it has no other place.
#[test]
fn sets_the_scope_where_the_exports_mean_something_else() {
    for code in [
        "var t=class{},d=class t{static ɵmod=e.ɵɵdefineNgModule({type:t})};\
         (function(){(typeof ngJitMode>`u`||ngJitMode)&&e.ɵɵsetNgModuleScope(d,{exports:[t]})})();",
        "(typeof ngJitMode>`u`||ngJitMode)&&e.ɵɵsetNgModuleScope(d,{exports:[d]});var d;",
    ] {
        let expected = edited(code, &[("(typeof ngJitMode>`u`||ngJitMode)", "true")]);
        assert_eq!(link(code, &NO_JIT), Some(expected));
    }
}

/// With `keepNames`, esbuild puts a call around the function that ngtsc writes for forward references.
/// The code doesn't tell what the others give, either.
#[test]
fn sets_the_scope_where_the_exports_are_no_list_or_function() {
    for scope in [
        "{ declarations: /* @__PURE__ */ __name(() => [A], \"declarations\"), exports: /* @__PURE__ */ __name(() => [A], \"exports\") }",
        "{exports:n(function(){return[A]},\"exports\")}",
        "{ exports: LIST }",
        "{ exports() { return [A]; } }",
        "{ ...SCOPE }",
        "SCOPE",
    ] {
        let code = format!(
            "class M {{ static ɵmod = i0.ɵɵdefineNgModule({{ type: M }}); }}\n(function () {{ (typeof ngJitMode === \"undefined\" || ngJitMode) && i0.ɵɵsetNgModuleScope(M, {scope}); }})();\nclass A {{}}\n"
        );
        let expected =
            edited(&code, &[("(typeof ngJitMode === \"undefined\" || ngJitMode)", "true")]);
        assert_eq!(link(&code, &NO_JIT), Some(expected));
    }
}

#[test]
fn leaves_other_scopes_as_they_are() {
    for scope in [
        // No component gets anything from this module
        "(typeof ngJitMode === 'undefined' || ngJitMode) && i0.ɵɵsetNgModuleScope(M, { declarations: [A] })",
        // Oxc writes no guard
        "i0.ɵɵsetNgModuleScope(M, { exports: [A] })",
        "x && i0.ɵɵsetNgModuleScope(M, { exports: [A] })",
        "(typeof ngJitMode === 'undefined' || ngJitMode) || i0.ɵɵsetNgModuleScope(M, { exports: [A] })",
    ] {
        let code = format!(
            "class A {{}}\nclass M {{ static ɵmod = i0.ɵɵdefineNgModule({{ type: M }}); }}\n(function () {{ {scope}; }})();\n"
        );
        assert_eq!(link(&code, &NO_JIT), None);
    }
}
