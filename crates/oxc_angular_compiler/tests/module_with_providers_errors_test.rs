//! The errors ngtsc has for a call in `imports` and other lists of classes: a
//! `ModuleWithProviders` a component can't import (NG2012), one without a type argument (NG6005),
//! and a call of a function without a body that gives anything else (NG1010). The functions are
//! in this file, a source file and a declaration file. Expected errors are ngtsc's, of 19.0.0 to
//! 22.3.4; it reports NG6005 at the type, for which the call stands when that is in another file.
#![cfg(feature = "cross_file_elision")]

use oxc_allocator::Allocator;
use oxc_angular_compiler::{AngularVersion, TransformOptions, transform_angular_file};
use tempfile::TempDir;

const SOURCE: &str = "import {NgModule, ModuleWithProviders} from '@angular/core';
@NgModule({}) export class M {
  static forRoot() { return {ngModule: M, providers: []}; }
  static multi(a: boolean): ModuleWithProviders<M> { if (a) return {ngModule: M}; return {ngModule: M}; }
  static typed(a: any): ModuleWithProviders<M> { return a; }
  static complex(a: boolean) { if (a) return {ngModule: M}; return {ngModule: M}; }
}
export function make() { return M.forRoot(); }
";

const COMPILED: &str = "import * as i0 from '@angular/core';
import {ModuleWithProviders} from '@angular/core';
import {ModuleWithProviders as Other} from './other';
export declare class Router { static forRoot(r?: any[]): i0.ModuleWithProviders<Router>; static bad(): string; static other(): Other<Router>; static ɵmod: i0.ɵɵNgModuleDeclaration<Router, never, never, never>; }
export declare function fn(): i0.ModuleWithProviders<Router>;
export declare function bad(): string;
export declare function both(): ModuleWithProviders<Router> & {extra: string};
export declare function literal(): ModuleWithProviders & {ngModule: Router};
export declare class NoGen { static m(): ModuleWithProviders; static q(): i0.ModuleWithProviders; static ɵmod: i0.ɵɵNgModuleDeclaration<NoGen, never, never, never>; }
export declare class Un {}
export declare class Holder { static un(): ModuleWithProviders<Un>; }
";

fn errors(source: &str) -> Vec<String> {
    errors_of(source, None)
}

fn errors_of(source: &str, version: Option<&str>) -> Vec<String> {
    traced_errors(source, version).into_iter().map(|(error, _)| error).collect()
}

/// The errors, each with the places it is related to.
fn traced_errors(source: &str, version: Option<&str>) -> Vec<(String, Vec<String>)> {
    let dir = TempDir::new().unwrap();
    for (name, text) in [
        ("a.ts", SOURCE),
        ("lib.d.ts", "export * from './chunk';\n"),
        ("chunk.d.ts", COMPILED),
        ("broken.d.ts", "export {fn} from './missing';\n"),
    ] {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    let source = format!(
        "import {{Component, NgModule, ModuleWithProviders}} from '@angular/core';\n\
         import {{Router, fn, bad, both, literal, NoGen, Holder}} from './lib';\nimport * as lib from './lib';\n\
         import {{M, make}} from './a';\n{source}"
    );
    let path = dir.path().join("app.ts");
    std::fs::write(&path, &source).unwrap();
    let options = TransformOptions {
        cross_file_elision: true,
        resolve_imported_values: true,
        base_dir: Some(dir.path().to_path_buf()),
        angular_version: version.and_then(AngularVersion::parse),
        ..Default::default()
    };
    let allocator = Allocator::default();
    let path = path.to_string_lossy();
    let result = transform_angular_file(&allocator, &path, &source, Some(&options), None);
    let errors = result.diagnostics.iter().map(|error| {
        let mut labels = error.labels.iter().map(|label| {
            let marked = &source[label.offset() as usize..][..label.len() as usize];
            (marked, format!("{marked}: {}", label.label().unwrap_or_default()))
        });
        let marked = labels.next().map_or("", |(marked, _)| marked);
        let code = error.code.number.as_deref().unwrap_or_default();
        let text = error.message.lines().next().unwrap_or_default();
        (format!("{code} {marked}: {text}"), labels.map(|(_, label)| label).collect())
    });
    errors.collect()
}

fn component(imports: &str) -> Vec<String> {
    errors(&format!("@Component({{template: '', imports: {imports}}}) export class App {{}}\n"))
}

fn module(list: &str, value: &str) -> Vec<String> {
    errors(&format!("@NgModule({{{list}: {value}}}) export class App {{}}\n"))
}

fn no_providers(marked: &str) -> String {
    format!(
        "NG2012 {marked}: Component imports contains a ModuleWithProviders value, likely the \
         result of a 'Module.forRoot()'-style call. These calls are not used to configure \
         components and are not valid in standalone component imports - consider importing them in \
         the application bootstrap instead."
    )
}

fn no_type_argument(marked: &str, function: &str) -> String {
    format!(
        "NG6005 {marked}: {function} returns a ModuleWithProviders type without a generic type \
         argument. Please add a generic type argument to the ModuleWithProviders type. If this \
         occurrence is in library code you don't control, please contact the library authors."
    )
}

fn unknown(marked: &str) -> String {
    format!(
        "NG1010 {marked}: 'imports' must be an array of components, directives, pipes, or \
         NgModules. Value could not be determined statically."
    )
}

fn no_reference(marked: &str, position: u8, list: &str) -> String {
    format!(
        "NG1010 {marked}: Value at position {position} in the NgModule.{list} of App is not a \
         reference Value could not be determined statically."
    )
}

#[test]
fn component_cannot_import_a_module_with_providers() {
    for call in ["Router.forRoot([])", "lib.Router.forRoot()", "fn()", "lib.fn()", "M.multi(true)"]
    {
        assert_eq!(component(&format!("[Router, {call}]")), [no_providers(call)]);
    }
    // ngtsc evaluates these to the object, of which it doesn't know where it is.
    for call in ["M.forRoot()", "make()"] {
        let list = format!("[Router, {call}]");
        assert_eq!(component(&list), [no_providers(&list)]);
    }
}

#[test]
fn module_with_providers_of_a_variable_is_reported_at_the_list() {
    let source = "const LIST = [Router.forRoot()];\n\
                  @Component({template: '', imports: LIST}) export class App {}\n\
                  @Component({template: '', imports: [LIST]}) export class Other {}\n";
    assert_eq!(errors(source), [no_providers("LIST"), no_providers("LIST")]);
}

#[test]
fn declared_function_of_this_file_counts() {
    let source = "declare function mwp(): ModuleWithProviders<M>;\n\
                  declare function other(): string;\n\
                  @Component({template: '', imports: [mwp()]}) export class App {}\n\
                  @Component({template: '', imports: [other()]}) export class Other {}\n\
                  @NgModule({imports: [mwp()]}) export class Module {}\n";
    assert_eq!(errors(source), [no_providers("mwp()"), unknown("other()")]);
}

#[test]
fn component_cannot_import_the_result_of_an_external_function() {
    for call in ["bad()", "lib.bad()", "Router.bad()", "Router.other()"] {
        assert_eq!(component(&format!("[{call}]")), [unknown(call)]);
        assert_eq!(component(call), [unknown(call)]);
    }
}

#[test]
fn older_versions_report_at_the_outermost_list() {
    let source = "const LIST = [Router.forRoot()];\n\
                  @Component({template: '', imports: [M, LIST]}) export class A {}\n\
                  @Component({template: '', imports: [bad(), 5]}) export class B {}\n\
                  @Component({template: '', imports: [[6], M]}) export class C {}\n";
    let number = |marked: &str, value: &str| {
        format!(
            "NG1010 {marked}: 'imports' must be an array of components, directives, pipes, or \
             NgModules. Value is of type '{value}'."
        )
    };
    for version in ["19.0.0", "19.2.0"] {
        let list = number("[bad(), 5]", "[(not statically analyzable), number]");
        let expected =
            [no_providers("[M, LIST]"), list.clone(), list, number("[[6], M]", "[number]")];
        assert_eq!(errors_of(source, Some(version)), expected);
    }
    for version in ["19.2.3", "20.0.0", "21.0.6"] {
        let expected = [
            no_providers("[M, LIST]"),
            unknown("bad()"),
            number("5", "number"),
            number("[[6], M]", "[number]"),
        ];
        assert_eq!(errors_of(source, Some(version)), expected);
    }
    for version in ["21.0.7", "22.3.4"] {
        let expected =
            [no_providers("LIST"), unknown("bad()"), number("5", "number"), number("6", "number")];
        assert_eq!(errors_of(source, Some(version)), expected);
    }
}

#[test]
fn entry_that_cannot_be_told_is_reported_where_it_is_written() {
    // ngtsc names the entry since v19.2.3, and only one in the field itself since v21.0.7.
    const FIRST: [&str; 2] = ["19.0.0", "19.2.2"];
    const ANYWHERE: [&str; 3] = ["19.2.3", "20.3.36", "21.0.6"];
    const IN_FIELD: [&str; 3] = ["21.0.7", "21.1.0", "22.3.4"];
    let of_type = |marked: &str, value: &str| {
        format!(
            "NG1010 {marked}: 'imports' must be an array of components, directives, pipes, or \
             NgModules. Value is of type '{value}'."
        )
    };
    // The list, the value ngtsc gives for all of it, and what is marked by the last versions when
    // that is only a part.
    let cases = [
        ("[M, ...bad()]", "[M, (not statically analyzable)]", Some("...bad()")),
        ("[[...bad()]]", "[(not statically analyzable)]", Some("...bad()")),
        ("[M, [M, ...bad()]]", "[M, (not statically analyzable)]", Some("...bad()")),
        ("[...[M, bad()]]", "[M, (not statically analyzable)]", Some("bad()")),
        ("[M, (bad())]", "[M, (not statically analyzable)]", Some("(bad())")),
        ("[...LIST, M]", "[M, (not statically analyzable), M]", None),
        ("LIST", "[M, (not statically analyzable)]", None),
    ];
    for (list, value, part) in cases {
        let source = format!(
            "const LIST = [M, bad()];\n@Component({{template: '', imports: {list}}}) export class A {{}}\n"
        );
        let check = |versions: &[&str], expected: String| {
            for version in versions {
                let errors = errors_of(&source, Some(version));
                assert_eq!(errors, [expected.as_str()], "{list} {version}");
            }
        };
        check(&FIRST, of_type(list, value));
        check(&ANYWHERE, unknown(part.unwrap_or("bad()")));
        check(&IN_FIELD, part.map_or_else(|| of_type(list, value), unknown));
    }
    let source = "const LIST = [M, bad()];\n\
                  @Component({template: '', imports: [LIST, M]}) export class A {}\n";
    assert_eq!(errors_of(source, Some("21.0.6")), [unknown("bad()")]);
    let expected = of_type("LIST", "[M, (not statically analyzable)]");
    assert_eq!(errors_of(source, Some("21.0.7")), [expected]);
}

#[test]
fn list_cannot_be_a_module_with_providers() {
    let expected = "NG1010 Router.forRoot(): 'imports' must be an array of components, \
                    directives, pipes, or NgModules. Value is of type 'unknown'.";
    assert_eq!(component("Router.forRoot()"), [expected]);
    let expected = "NG1010 Router.forRoot(): Expected array when reading the NgModule.imports of \
                    App Value is of type 'unknown'.";
    assert_eq!(module("imports", "Router.forRoot()"), [expected]);
}

#[test]
fn list_cannot_be_a_class_of_another_file() {
    for (value, class) in [("M", "M"), ("Router", "Router"), ("lib.Router", "Router")] {
        for list in ["imports", "exports", "declarations", "bootstrap"] {
            let expected = format!(
                "NG1010 {value}: Expected array when reading the NgModule.{list} of App Value is \
                 a reference to '{class}'."
            );
            assert_eq!(module(list, value), [expected]);
        }
    }
}

#[test]
fn module_with_providers_needs_a_type_argument() {
    for (call, function) in
        [("NoGen.m()", "NoGen.m"), ("lib.NoGen.m()", "NoGen.m"), ("NoGen.q()", "NoGen.q")]
    {
        assert_eq!(module("imports", &format!("[{call}]")), [no_type_argument(call, function)]);
        assert_eq!(module("exports", &format!("[M, {call}]")), [no_type_argument(call, function)]);
        assert_eq!(component(&format!("[{call}]")), [no_type_argument(call, function)]);
    }
    let source = "declare function mwp(): ModuleWithProviders;\n\
                  @NgModule({imports: [mwp()]}) export class App {}\n";
    assert_eq!(errors(source), [no_type_argument("ModuleWithProviders", "mwp")]);
}

#[test]
fn ng_module_cannot_list_the_result_of_an_external_function() {
    assert_eq!(module("imports", "[M, bad()]"), [no_reference("[M, bad()]", 1, "imports")]);
    assert_eq!(module("imports", "[both()]"), [no_reference("[both()]", 0, "imports")]);
    assert_eq!(module("exports", "[Router.bad()]"), [no_reference("[Router.bad()]", 0, "exports")]);
    // ngtsc looks for a `ModuleWithProviders` in `imports` and `exports` only.
    for list in ["declarations", "bootstrap"] {
        assert_eq!(
            module(list, "[Router.forRoot()]"),
            [no_reference("[Router.forRoot()]", 0, list)]
        );
        assert_eq!(module(list, "[NoGen.m()]"), [no_reference("[NoGen.m()]", 0, list)]);
    }
}

#[test]
fn module_of_a_call_is_checked_like_a_listed_one() {
    let expected = "NG6002 [Holder.un()]: 'Un' does not appear to be an NgModule class.";
    assert_eq!(module("imports", "[Holder.un()]"), [expected]);
}

#[test]
fn calls_ngtsc_takes_have_no_error() {
    let source = "import {fn as broken} from './broken';\nimport {gone} from './gone';\n\
                  declare function mwp(): ModuleWithProviders<M>;\nconst ONE = Router.forRoot();\n\
                  @NgModule({imports: [Router.forRoot([]), fn(), lib.fn(), literal(), M.forRoot(), make(), \
                  mwp(), M.typed(M.forRoot()), M.multi(true), ONE, broken(), gone(), \
                  gone.forRoot()], \
                  exports: [Router, M]}) export class App {}\n\
                  @Component({template: '', imports: [broken(), gone(), gone.forRoot()]})\n\
                  export class Unreadable {}\n";
    assert_eq!(errors(source), [String::new(); 0]);
}

/// ngtsc reads the body before the type.
#[test]
fn a_function_that_returns_its_argument_gives_the_argument() {
    let expected = "NG1010 [M.typed(null)]: Value at position 0 in the NgModule.imports of App is \
                    not a reference Value is of type 'null'.";
    assert_eq!(module("imports", "[M.typed(null)]"), [expected]);
}

/// The line for an expression around the one that ngtsc has no value for. It has one for each
/// statement, and none where the error itself is.
fn around(marked: &str) -> String {
    format!("{marked}: Unable to evaluate this expression statically.")
}

#[test]
fn part_of_a_result_that_ngtsc_has_no_value_for_is_an_error() {
    let external = |marked: &str| {
        let bad = "bad: A value for 'bad' cannot be determined statically, as it is an external \
                   declaration.";
        vec![around(marked), bad.into()]
    };
    let complex = "M.complex(true): Unable to evaluate function call of complex function. A \
                   function must have exactly one return statement.";
    let typed = "M.multi(true).ngModule: Unable to evaluate this expression further.";
    let spread = "...make(): Unable to evaluate an invalid expression.";
    let of_complex = around("M.complex(true).ngModule");
    // The first line that only the NgModule has, whose error is at the list.
    for (entry, first, trace) in [
        ("...bad()", None, external("bad()")),
        ("bad()[0]", None, external("bad()")),
        ("M.complex(true).ngModule", Some(of_complex), vec![complex.into()]),
        ("M.multi(true).ngModule", None, vec![typed.into()]),
        ("...make()", None, vec![spread.into()]),
    ] {
        let list = format!("[M, {entry}]");
        let source = format!("@NgModule({{imports: {list}}}) export class App {{}}\n");
        let expected = first.into_iter().chain(trace.clone()).collect();
        assert_eq!(traced_errors(&source, None), [(no_reference(&list, 1, "imports"), expected)]);
        let source =
            format!("@Component({{template: '', imports: {list}}}) export class App {{}}\n");
        assert_eq!(traced_errors(&source, None), [(unknown(entry), trace)]);
    }
}

#[test]
fn list_of_a_result_that_ngtsc_has_no_value_for_is_an_error() {
    let expected = "NG1010 bad().list: Expected array when reading the NgModule.imports of App \
                    Value could not be determined statically.";
    assert_eq!(module("imports", "bad().list"), [expected]);
    assert_eq!(component("bad().list"), [unknown("bad().list")]);
}

#[test]
fn part_of_a_result_that_ngtsc_evaluates_has_no_error() {
    let list = "[Router, M.forRoot().ngModule, make().ngModule]";
    assert_eq!(module("imports", list), [""; 0]);
    assert_eq!(component(list), [""; 0]);
}
