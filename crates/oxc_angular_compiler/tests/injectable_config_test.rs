//! The `@Injectable({...})` config, read like ngtsc's `extractInjectableMetadata`
//! (`annotations/src/injectable.ts`): the last field of a name counts and a
//! computed key is none (`reflectObjectLiteral`), and `providedIn`, `useClass`,
//! `useExisting` and `useValue` lose the `forwardRef` of `@angular/core`, however
//! it is written (`tryUnwrapForwardRef`). Every expected value is ngtsc 22.3.3's.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{CompilationMode, TransformOptions, link, transform_angular_file};

/// The compiled code for `source`, without whitespace and with `'` as `"`.
fn compile_with(source: &str, options: &TransformOptions) -> String {
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "test.ts", source, Some(options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    squeeze(&result.code)
}

fn squeeze(code: &str) -> String {
    code.chars().filter(|c| !c.is_whitespace()).map(|c| if c == '\'' { '"' } else { c }).collect()
}

/// The `ɵprov` of class `A`, declared as `@Injectable({config}) class A` after `X`'s
/// imports, in full or partial mode.
fn prov(config: &str, mode: CompilationMode) -> String {
    let source = format!(
        "import {{Injectable, InjectionToken, forwardRef, forwardRef as fr}} from '@angular/core';
import * as core from '@angular/core';
const T = new InjectionToken<string>('T');
const ts = [T];
@Injectable({{{config}}})
export class A {{}}
@Injectable()
export class X {{}}
"
    );
    let options = TransformOptions {
        compilation_mode: mode,
        emit_class_metadata: false,
        ..Default::default()
    };
    let code = compile_with(&source, &options);
    let start = code.find("staticɵprov=").expect("a ɵprov");
    let end = code[start..].find("});").map(|at| start + at + 2).expect("the end of ɵprov");
    code[start + "staticɵprov=".len()..end].to_string()
}

fn full(config: &str) -> String {
    prov(config, CompilationMode::Full)
}

fn partial(config: &str) -> String {
    prov(config, CompilationMode::Partial)
}

fn assert_contains(code: &str, expected: &str) {
    assert!(code.contains(expected), "Expected `{expected}` in:\n{code}");
}

#[test]
fn forward_ref_is_unwrapped_in_every_form() {
    for written in [
        "forwardRef(() => X)",
        "fr(() => X)",
        "core.forwardRef(() => X)",
        "forwardRef(() => { return X; })",
        "forwardRef(function() { return X; })",
        "(forwardRef(() => X))",
        "forwardRef((() => X))",
        "forwardRef(() => X) as any",
    ] {
        assert_contains(
            &full(&format!("useClass: {written}")),
            "factory:(__ngFactoryType__)=>X.ɵfac(__ngFactoryType__)",
        );
        assert_contains(
            &full(&format!("useExisting: {written}")),
            "__ngConditionalFactory__=i0.ɵɵinject(X));}",
        );
        assert_contains(&full(&format!("useValue: {written}")), "__ngConditionalFactory__=X);}");
    }
}

#[test]
fn a_forward_ref_of_another_origin_is_kept() {
    let code = compile_with(
        r"
import {Injectable} from '@angular/core';
function forwardRef(x: any) { return x; }
@Injectable({providedIn: 'root', useClass: forwardRef(() => X)}) export class A {}
@Injectable({providedIn: 'root', useExisting: forwardRef(() => X)}) export class B {}
@Injectable() export class X {}
",
        &TransformOptions::default(),
    );
    assert_contains(
        &code,
        "factory:(__ngFactoryType__)=>forwardRef(()=>X).ɵfac(__ngFactoryType__)",
    );
    assert_contains(&code, "__ngConditionalFactory__=i0.ɵɵinject(forwardRef(()=>X)));}");
}

/// `ɵprov` is a static field, so `X` does not exist yet when it is evaluated.
#[test]
fn provided_in_stays_in_a_forward_ref() {
    for written in ["forwardRef(() => X)", "fr(() => X)", "core.forwardRef(() => { return X; })"] {
        let config = format!("providedIn: {written}");
        assert_contains(&full(&config), "providedIn:i0.forwardRef(()=>X)})");
        assert_contains(&partial(&config), "providedIn:i0.forwardRef(()=>X)})");
    }
}

#[test]
fn partial_mode_keeps_the_forward_ref_of_the_provider() {
    for field in ["useClass", "useExisting", "useValue"] {
        assert_contains(
            &partial(&format!("{field}: fr(() => X)")),
            &format!("{field}:i0.forwardRef(()=>X)}})"),
        );
    }
}

#[test]
fn a_linked_provided_in_stays_in_a_forward_ref() {
    let allocator = Allocator::default();
    let code = format!(
        "import * as i0 from '@angular/core';\nclass A {{ static ɵprov = {} }}",
        partial("providedIn: forwardRef(() => X)")
    );
    let linked = link(&allocator, allocator.alloc_str(&code), "a.mjs");
    assert_contains(
        &squeeze(&linked.code),
        "ɵɵdefineInjectable({token:A,factory:A.ɵfac,providedIn:i0.forwardRef(()=>X)})",
    );
}

#[test]
fn a_provided_in_of_any_other_form_is_kept() {
    for (written, expected) in
        [("'bar'", "\"bar\""), ("null", "null"), ("'root' as const", "\"root\""), ("X", "X")]
    {
        assert_contains(
            &full(&format!("providedIn: {written}")),
            &format!("factory:A.ɵfac,providedIn:{expected}}})"),
        );
    }
}

#[test]
fn a_computed_key_is_no_field_and_the_last_duplicate_wins() {
    assert_eq!(
        full("['providedIn']: 'root', ['useValue']: 1"),
        "/*@__PURE__*/i0.ɵɵdefineInjectable({token:A,factory:A.ɵfac})"
    );
    assert_contains(&full("providedIn: 'root', providedIn: 'any'"), "providedIn:\"any\"})");
    assert_contains(&full("useValue: 1, useValue: 2"), "__ngConditionalFactory__=2);}");
}

/// Every element of `deps` gives one argument, so the others keep their position.
#[test]
fn deps_keep_a_spread_and_a_hole() {
    let factory = |deps: &str| full(&format!("useFactory: (a: any) => a, deps: {deps}"));
    assert_contains(&factory("[...ts]"), "((a)=>a)(i0.ɵɵinject(...ts)));}");
    assert_contains(&factory("[[...ts]]"), "((a)=>a)(i0.ɵɵinject(...ts)));}");
    assert_contains(&factory("[, T]"), "((a)=>a)(i0.ɵɵinject(),i0.ɵɵinject(T)));}");
}
