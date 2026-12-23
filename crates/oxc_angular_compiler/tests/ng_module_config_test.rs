//! The `@NgModule({...})` config, read like ngtsc's `NgModuleDecoratorHandler`
//! (`annotations/ng_module/src/handler.ts`): `bootstrap` goes through the list
//! resolver of `declarations`, `imports` and `exports` (`resolveTypeList`), `id`
//! is kept as written, and an empty `providers` array is left out. Every expected
//! value is ngtsc 22.3.3's.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{CompilationMode, TransformOptions, transform_angular_file};

const PRELUDE: &str =
    "import {NgModule, Component, forwardRef} from '@angular/core'; import * as core from '@angular/core';
declare const module: any; declare function foo(): string; declare function pick(): any;
@Component({selector: 'a', template: '', standalone: false}) export class A {}
@Component({selector: 'b', template: '', standalone: false}) export class B {}
@NgModule({}) export class L { static forRoot() { return {ngModule: L, providers: []}; } }
@NgModule({}) export class K {}
function mwp() { return {ngModule: L, providers: []}; }
const ID = 'lid'; const flag = true; const BOOT = [A];
const obj = {A, both: [A, B], M: L, list: [L, K]};
";

struct Out {
    code: String,
    dts: String,
}

/// `@NgModule(argument) class M` after [`PRELUDE`], before `Later` and `LaterModule`.
fn compile(argument: &str, mode: CompilationMode) -> Out {
    let allocator = Allocator::default();
    let source = format!(
        "{PRELUDE}@NgModule({argument}) export class M {{}}
@Component({{selector: 'later', template: '', standalone: false}}) export class Later {{}}
@NgModule({{}}) export class LaterModule {{}}
"
    );
    let options = TransformOptions {
        compilation_mode: mode,
        emit_class_metadata: false,
        ..Default::default()
    };
    let result = transform_angular_file(&allocator, "m.ts", &source, Some(&options), None);
    assert!(!result.has_errors(), "{argument}: {:?}", result.diagnostics);
    let dts = result
        .dts_declarations
        .iter()
        .find(|d| d.class_name == "M")
        .unwrap_or_else(|| panic!("{argument}: M is not compiled"));
    Out { code: squeeze(&result.code), dts: squeeze(&dts.members) }
}

fn squeeze(code: &str) -> String {
    code.chars().filter(|c| !c.is_whitespace()).map(|c| if c == '\'' { '"' } else { c }).collect()
}

/// Checks the fields of `M`'s `ɵmod` after its `type`, the full and the partial one.
fn check_module(argument: &str, fields: &str) {
    let full = compile(argument, CompilationMode::Full).code;
    let expected = format!("ɵɵdefineNgModule({{type:M{fields}}})");
    assert!(full.contains(&expected), "{argument}: expected {expected} in\n{full}");
    let partial = compile(argument, CompilationMode::Partial).code;
    let expected = format!("ngImport:i0,type:M{fields}}})");
    assert!(partial.contains(&expected), "{argument}: expected {expected} in\n{partial}");
}

#[test]
fn a_missing_or_wrapped_config_is_compiled() {
    for argument in ["", "({})", "{} as any"] {
        check_module(argument, "");
        let full = compile(argument, CompilationMode::Full).code;
        assert!(full.contains("ɵinj=/*@__PURE__*/i0.ɵɵdefineInjector({})"), "{argument}:\n{full}");
    }
}

#[test]
fn bootstrap_is_resolved_like_the_other_lists() {
    for (bootstrap, expected) in [
        ("BOOT", "[A]"),
        ("[...BOOT, B]", "[A,B]"),
        ("[BOOT, [B]]", "[A,B]"),
        ("[obj.A]", "[A]"),
        ("obj.both", "[A,B]"),
        ("[A as any, (B)]", "[A,B]"),
        ("flag ? [A] : [B]", "[A]"),
        ("[forwardRef(() => Later)]", "()=>[Later]"),
        ("[forwardRef(() => { return Later; })]", "()=>[Later]"),
        ("[core.forwardRef(() => Later)]", "()=>[Later]"),
    ] {
        check_module(&format!("{{bootstrap: {bootstrap}}}"), &format!(",bootstrap:{expected}"));
    }
}

#[test]
fn an_unresolved_bootstrap_entry_is_kept_as_written() {
    // ngtsc reports NG1010 for it. Without an error the class must not vanish.
    check_module("{bootstrap: [A, pick()]}", ",bootstrap:[A,pick()]");
}

#[test]
fn the_id_is_kept_as_written() {
    for id in ["ID", "`tpl${ID}`", "`tpl`", "('a' + 'b')", "foo()", "module['id']", "(module.id)"] {
        let written = squeeze(id);
        let full = compile(&format!("{{id: {id}}}"), CompilationMode::Full).code;
        let definition = format!("ɵɵdefineNgModule({{type:M,id:{written}}})");
        assert!(full.contains(&definition), "{id}: expected {definition} in\n{full}");
        let registration = format!("i0.ɵɵregisterNgModuleType(M,{written})");
        assert!(full.contains(&registration), "{id}: expected {registration} in\n{full}");
        let partial = compile(&format!("{{id: {id}}}"), CompilationMode::Partial).code;
        assert!(partial.contains(&format!("type:M,id:{written}}})")), "{id}:\n{partial}");
    }
    check_module("{id: 'x' as string}", ",id:\"x\"");
}

#[test]
fn a_bare_module_id_is_ignored() {
    check_module("{id: module.id}", "");
    let full = compile("{id: module.id}", CompilationMode::Full).code;
    assert!(!full.contains("ɵɵregisterNgModuleType"), "{full}");
}

#[test]
fn only_a_literal_without_elements_is_no_providers() {
    // `providers.elements.length > 0` in ngtsc, with no unwrapping.
    for (providers, injector) in [("[]", ""), ("([])", "providers:([])"), ("ID", "providers:ID")] {
        let argument = format!("{{providers: {providers}}}");
        let full = compile(&argument, CompilationMode::Full).code;
        let expected = format!(
            "classM{{staticɵfac=functionM_Factory(__ngFactoryType__){{returnnew(__ngFactoryType__||M)();}};staticɵmod=/*@__PURE__*/i0.ɵɵdefineNgModule({{type:M}});staticɵinj=/*@__PURE__*/i0.ɵɵdefineInjector({{{injector}}});}}"
        );
        assert!(full.contains(&expected), "{providers}: expected {expected} in\n{full}");
        let partial = compile(&argument, CompilationMode::Partial).code;
        let separator = if injector.is_empty() { "" } else { "," };
        let expected = format!("ngImport:i0,type:M{separator}{injector}}});}}");
        assert!(partial.contains(&expected), "{providers}: expected {expected} in\n{partial}");
    }
}

#[test]
fn a_computed_key_is_no_field_and_the_last_duplicate_counts() {
    check_module("{['id']: 'x'}", "");
    check_module("{id: 'x', id: 'y'}", ",id:\"y\"");
    check_module("{bootstrap: [A], ['bootstrap']: [B]}", ",bootstrap:[A]");
}

#[test]
fn the_scope_lists_name_every_class_the_evaluator_finds() {
    // The names go into the partial `ɵmod` and the `.d.ts`, which have no
    // other source for the scope of a published module.
    for (imports, classes) in [
        ("[mwp()]", "[L]"),
        ("[obj.M, obj.list]", "[L,L,K]"),
        ("[...obj.list]", "[L,K]"),
        ("[core.forwardRef(() => LaterModule)]", "()=>[LaterModule]"),
        ("[flag ? L : K]", "[L]"),
        ("[flag && L]", "[L]"),
        ("[...(flag ? [L] : [])]", "[L]"),
        ("[L].concat([K])", "[L,K]"),
        ("[L, K].slice()", "[L,K]"),
    ] {
        let out = compile(&format!("{{imports: {imports}}}"), CompilationMode::Partial);
        let expected = format!("type:M,imports:{classes}}})");
        assert!(out.code.contains(&expected), "{imports}: expected {expected} in\n{}", out.code);
        let types = classes
            .trim_start_matches("()=>")
            .trim_matches(['[', ']'])
            .split(',')
            .map(|class| format!("typeof{class}"))
            .collect::<Vec<_>>()
            .join(",");
        let expected = format!("ɵɵNgModuleDeclaration<M,never,[{types}],never>");
        assert!(out.dts.contains(&expected), "{imports}: expected {expected} in\n{}", out.dts);
    }
}
