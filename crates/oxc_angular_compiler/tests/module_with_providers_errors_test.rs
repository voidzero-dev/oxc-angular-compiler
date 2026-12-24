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
        let label = error.labels.first();
        let marked =
            label.map_or("", |label| &source[label.offset() as usize..][..label.len() as usize]);
        let code = error.code.number.as_deref().unwrap_or_default();
        format!("{code} {marked}: {}", error.message.lines().next().unwrap_or_default())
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
    for version in ["20.0.0", "21.0.0"] {
        let expected = [
            no_providers("[M, LIST]"),
            unknown("bad()"),
            number("5", "number"),
            number("[[6], M]", "[number]"),
        ];
        assert_eq!(errors_of(source, Some(version)), expected);
    }
    for version in ["21.1.0", "22.3.4"] {
        let expected =
            [no_providers("LIST"), unknown("bad()"), number("5", "number"), number("6", "number")];
        assert_eq!(errors_of(source, Some(version)), expected);
    }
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
                  mwp(), M.typed(null), M.multi(true), ONE, broken(), gone(), gone.forRoot()], \
                  exports: [Router, M]}) export class App {}\n\
                  @Component({template: '', imports: [broken(), gone(), gone.forRoot()]})\n\
                  export class Unreadable {}\n";
    assert_eq!(errors(source), [String::new(); 0]);
}
