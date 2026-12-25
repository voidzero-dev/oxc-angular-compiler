//! The errors ngtsc has for the classes of other files in the lists of an NgModule, as far as the
//! class alone tells: one without an Angular decorator (NG6001, NG6002, NG6003), one of a
//! declaration file or a standalone one in `declarations` (NG6001, NG6008), a standalone one in
//! `bootstrap` (NG6009), one that isn't standalone in `imports` (NG2011) and a value that is no
//! class (NG1010). Expected errors are ngtsc's, of 19.0.0 to 22.3.4.
#![cfg(feature = "cross_file_elision")]

use oxc_allocator::Allocator;
use oxc_angular_compiler::{AngularVersion, TransformOptions, transform_angular_file};
use tempfile::TempDir;

const SOURCE: &str =
    "import {NgModule, Injectable, Component, Directive, Pipe} from '@angular/core';
export class X {}
@Injectable() export class Service {}
@Component({selector: 'c', template: ''}) export class C {}
@Directive({selector: 'd', standalone: true}) export class D {}
@Pipe({name: 'p'}) export class P {transform(x: any) {return x}}
@Component({selector: 'o', template: '', standalone: false}) export class Old {}
@NgModule({}) export class M {static forRoot() {return {ngModule: M, providers: []}}}
export const LIST = [M, X];
export const FINE = [M, [C, P], M.forRoot()];
export default class Def {}
";

const COMPILED: &str = "import * as i0 from '@angular/core';
export declare class X {}
export declare class NgIf { static ɵdir: i0.ɵɵDirectiveDeclaration<NgIf, '[ngIf]', never, {}, {}, never, never, true, never>; }
export declare class Old { static ɵdir: i0.ɵɵDirectiveDeclaration<Old, '[old]', never, {}, {}, never, never>; }
export declare class OldPipe { static ɵpipe: i0.ɵɵPipeDeclaration<OldPipe, 'p'>; }
export declare class M { static ɵmod: i0.ɵɵNgModuleDeclaration<M, never, never, never>; static ɵinj: i0.ɵɵInjectorDeclaration<M>; }
export declare const LIST: readonly [typeof M, typeof Old];
export declare let value: Function;
export declare const alias: typeof M;
";

/// What Angular writes for isolated declarations, as in `exports: [A.forRoot()]`.
const ISOLATED: &str = "import * as i0 from '@angular/core';
import {M, value} from './dep';
import * as dep from './dep';
export declare class Lib { static bad(): string; static forRoot(): i0.ModuleWithProviders<M>; }
export declare function bad(): string;
export declare function good(): i0.ModuleWithProviders<M>;
export declare class A { static ɵmod: i0.ɵɵNgModuleDeclaration<A, never, never, [typeof M, ReturnType<typeof Lib.bad>]>; }
export declare class B { static ɵmod: i0.ɵɵNgModuleDeclaration<B, never, never, [ReturnType<typeof bad>]>; }
export declare class C { static ɵmod: i0.ɵɵNgModuleDeclaration<C, never, never, [ReturnType<typeof dep.value>]>; }
export declare class D { static ɵmod: i0.ɵɵNgModuleDeclaration<D, never, never, [ReturnType<typeof Lib.forRoot>, ReturnType<typeof good>]>; }
export declare class E { static ɵmod: i0.ɵɵNgModuleDeclaration<E, never, [ReturnType<typeof bad>], never>; }
";

struct Error {
    text: String,
    help: Option<String>,
}

fn compile(source: &str, version: Option<&str>) -> Vec<Error> {
    let dir = TempDir::new().unwrap();
    for (name, text) in [
        ("a.ts", SOURCE),
        ("b.ts", "export {X as Renamed} from './a';\n"),
        ("dep.d.ts", COMPILED),
        ("isolated.d.ts", ISOLATED),
        ("ambient.d.ts", "declare class X {}\nexport declare class Y {}\n"),
        ("explicit.d.ts", "declare class X {}\nexport {};\n"),
        (
            "cycle.ts",
            "import {Component} from '@angular/core';\nimport type {App} from './app';\n\
             @Component({selector: 'y', template: ''}) export class Cycle {app?: App}\n",
        ),
        ("broken.ts", "export {X} from './missing';\n"),
        ("nameless.ts", "export default class {}\n"),
        ("renamed.ts", "export {default as X} from './nameless';\n"),
        ("nameless.d.ts", "export default class {}\n"),
        ("function.ts", "export default function () {}\n"),
        ("script.js", "export class X {}\n"),
        ("node_modules/lib/package.json", r#"{"name": "lib", "types": "./index.d.ts"}"#),
        ("node_modules/lib/index.d.ts", COMPILED),
    ] {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let source =
        format!("import {{Component, Directive, NgModule}} from '@angular/core';\n{source}");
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
        Error {
            text: format!("{code} {marked}: {}", error.message.lines().next().unwrap_or_default()),
            help: error.help.as_ref().map(ToString::to_string),
        }
    });
    errors.collect()
}

fn errors(source: &str) -> Vec<String> {
    compile(source, None).into_iter().map(|error| error.text).collect()
}

fn no_module(marked: &str, name: &str) -> String {
    format!("NG6002 {marked}: '{name}' does not appear to be an NgModule class.")
}

fn no_export(marked: &str, name: &str) -> String {
    format!(
        "NG6003 {marked}: '{name}' does not appear to be an NgModule, Component, Directive, or \
         Pipe class."
    )
}

fn no_declaration(marked: &str, name: &str) -> String {
    format!(
        "NG6001 {marked}: The class '{name}' is listed in the declarations of the NgModule 'App', \
         but is not a directive, a component, or a pipe. Either remove it from the NgModule's \
         declarations, or add an appropriate Angular decorator."
    )
}

fn compiled_declaration(marked: &str, name: &str) -> String {
    format!(
        "NG6001 {marked}: Cannot declare '{name}' in an NgModule as it's not a part of the current \
         compilation."
    )
}

fn standalone_bootstrap(marked: &str, name: &str) -> String {
    format!(
        "NG6009 {marked}: The `{name}` class is a standalone component, which can not be used in \
         the `@NgModule.bootstrap` array. Use the `bootstrapApplication` function for bootstrap \
         instead."
    )
}

fn standalone(marked: &str, kind: &str, name: &str) -> String {
    format!(
        "NG6008 {marked}: {kind} {name} is standalone, and cannot be declared in an NgModule. Did \
         you mean to import it instead?"
    )
}

fn not_standalone(marked: &str, kind: &str, name: &str) -> String {
    format!(
        "NG2011 {marked}: The {kind} '{name}' appears in 'imports', but is not standalone and \
         cannot be imported directly. It must be imported via an NgModule."
    )
}

#[test]
fn undecorated_class_in_imports_is_an_error() {
    let list = "[X, Y, ns.X, [X], LIST, R, D, Service, {ngModule: X}]";
    let source = format!(
        "import {{X, X as Y, LIST, Service}} from './a';\nimport * as ns from './a';\n\
         import {{Renamed as R}} from './b';\nimport D from './a';\n\
         @NgModule({{imports: {list}}}) export class App {{}}\n"
    );
    // The entry has no place of its own where no identifier names the class.
    let expected = [
        no_module("X", "X"),
        no_module("Y", "X"),
        no_module(list, "X"),
        no_module("X", "X"),
        no_module(list, "X"),
        no_module("R", "X"),
        no_module("D", "Def"),
        no_module("Service", "Service"),
        no_module("X", "X"),
    ];
    assert_eq!(errors(&source), expected);
}

#[test]
fn undecorated_class_in_exports_is_an_error() {
    let source =
        "import {X, LIST} from './a';\n@NgModule({exports: [X, LIST]}) export class App {}\n";
    assert_eq!(errors(source), [no_export("X", "X"), no_export("[X, LIST]", "X")]);
    let source = "import {LIST} from './a';\n@NgModule({exports: LIST}) export class App {}\n";
    assert_eq!(errors(source), [no_export("LIST", "X")]);
}

#[test]
fn errors_follow_the_order_of_the_list() {
    let source = "import {X} from './a';\nclass Local {}\n\
                  @NgModule({imports: [Local, X, Local]}) export class App {}\n";
    let expected = [no_module("Local", "Local"), no_module("X", "X"), no_module("Local", "Local")];
    assert_eq!(errors(source), expected);
}

#[test]
fn spread_list_is_read_like_the_list() {
    let source = "import {LIST, FINE, X} from './a';\nimport * as a from './a';\n\
                  const HERE = [...LIST];\n@NgModule({imports: [...FINE, ...[X, ...a.LIST]]})\n\
                  export class App {}\n@NgModule({imports: [[...LIST]], exports: HERE})\n\
                  export class Other {}\n@NgModule({imports: [...X]}) export class NoList {}\n";
    let expected = [
        no_module("X", "X"),
        no_module("[...FINE, ...[X, ...a.LIST]]", "X"),
        no_module("[[...LIST]]", "X"),
        no_export("HERE", "X"),
    ];
    assert_eq!(errors(source), expected);
}

#[test]
fn advice_tells_where_the_class_comes_from() {
    let help = |import: &str, field: &str| {
        let source = format!(
            "import {{X}} from '{import}';\n@NgModule({{{field}: [X]}}) export class App {{}}\n"
        );
        compile(&source, None).pop().unwrap().help.unwrap()
    };
    assert_eq!(help("./a", "imports"), "Is it missing an @NgModule annotation?");
    assert_eq!(help("./a", "exports"), "Is it missing an Angular annotation?");
    let library = "This likely means that the library (lib) which declares X is not compatible \
                   with Angular Ivy. Check if a newer version of the library is available, and \
                   update if so. Also consider checking with the library's authors to see if the \
                   library is expected to be compatible with Ivy.";
    assert_eq!(help("lib", "imports"), library);
    assert_eq!(help("lib", "exports"), library);
    let dependency = "This likely means that the dependency which declares X is not compatible \
                      with Angular Ivy.";
    assert_eq!(help("./dep", "imports"), dependency);
}

#[test]
fn undecorated_class_in_declarations_is_an_error() {
    let source = "import {X, Service, M} from './a';\n\
                  @NgModule({declarations: [X, Service, M]}) export class App {}\n";
    let expected =
        [no_declaration("X", "X"), no_declaration("Service", "Service"), no_declaration("M", "M")];
    assert_eq!(errors(source), expected);
}

#[test]
fn class_of_a_declaration_file_cannot_be_declared() {
    let source = "import {NgIf, X, M} from './dep';\nimport {LIST} from 'lib';\n\
                  class Local {}\n\
                  @NgModule({declarations: [NgIf, X, M, LIST, Local], imports: [Local]})\n\
                  export class App {}\n";
    // ngtsc reads no other list then.
    let expected = [
        compiled_declaration("NgIf", "NgIf"),
        compiled_declaration("X", "X"),
        compiled_declaration("M", "M"),
        compiled_declaration("[NgIf, X, M, LIST, Local]", "M"),
        compiled_declaration("[NgIf, X, M, LIST, Local]", "Old"),
    ];
    assert_eq!(errors(source), expected);
}

#[test]
fn standalone_class_cannot_be_declared() {
    let source = "import {C, D, P, Old} from './a';\n\
                  @NgModule({declarations: [C, D, P, Old]}) export class App {}\n";
    let all = [
        standalone("C", "Component", "C"),
        standalone("D", "Directive", "D"),
        standalone("P", "Pipe", "P"),
    ];
    assert_eq!(errors(source), all);
    // The default is `standalone: false` there.
    let texts: Vec<_> =
        compile(source, Some("18.2.0")).into_iter().map(|error| error.text).collect();
    assert_eq!(texts, all[1..2]);
}

#[test]
fn standalone_component_cannot_be_bootstrapped() {
    let source = "import {C, D, P, Old, M, X} from './a';\nimport * as a from './a';\n\
                  import {NgIf, Old as Lib} from 'lib';\nconst LIST = [C, Old];\n\
                  @NgModule({bootstrap: [C, D, P, Old, M, X, a.C, NgIf, Lib, LIST]})\n\
                  export class App {}\n";
    let list = "[C, D, P, Old, M, X, a.C, NgIf, Lib, LIST]";
    let all = [("C", "C"), ("D", "D"), (list, "C"), ("NgIf", "NgIf"), (list, "C")];
    let expected = all.map(|(marked, name)| standalone_bootstrap(marked, name));
    assert_eq!(errors(source), expected);
    let declared = "import {C} from './a';\n\
                    @NgModule({declarations: [C], bootstrap: [C]}) export class App {}\n";
    assert_eq!(
        errors(declared),
        [standalone_bootstrap("C", "C"), standalone("C", "Component", "C")]
    );
}

/// ngtsc knows only what it analyzed before the NgModule. Which file of a cycle comes first is up
/// to the program.
#[test]
fn bootstrapped_component_of_a_file_that_imports_the_module_has_no_error() {
    let source = "import {Cycle} from './cycle';\n\
                  @NgModule({bootstrap: [Cycle]}) export class App {}\n";
    assert_eq!(errors(source), [""; 0]);
}

#[test]
fn library_class_that_is_not_standalone_cannot_be_imported() {
    let source = "import {NgIf, Old, OldPipe, M, LIST} from 'lib';\n\
                  @NgModule({imports: [NgIf, Old, OldPipe, M, LIST]}) export class App {}\n";
    let expected = [
        not_standalone("Old", "directive", "Old"),
        not_standalone("OldPipe", "pipe", "OldPipe"),
        not_standalone("[NgIf, Old, OldPipe, M, LIST]", "directive", "Old"),
    ];
    assert_eq!(errors(source), expected);
}

#[test]
fn value_that_is_no_class_is_an_error() {
    let error = |position: u8, field: &str| {
        format!(
            "NG1010 value: Value at position {position} in the NgModule.{field} of App is not a \
             class Value is a reference to 'value'."
        )
    };
    let source = "import {value, LIST} from 'lib';\n\
                  @NgModule({imports: [LIST, value]}) export class App {}\n";
    assert_eq!(errors(source), [error(2, "imports")]);
    let source = "import {value} from './dep';\n\
                  @NgModule({declarations: [value]}) export class App {}\n";
    assert_eq!(errors(source), [error(0, "declarations")]);
}

#[test]
fn class_without_a_name_is_no_class() {
    let module = |marked: &str, field: &str| {
        format!(
            "NG1010 {marked}: Value at position 0 in the NgModule.{field} of App is not a class \
             Value is a reference to an anonymous declaration."
        )
    };
    let component = |marked: &str| {
        format!(
            "NG1010 {marked}: 'imports' must be an array of components, directives, pipes, or \
             NgModules. Value is a reference to an anonymous declaration."
        )
    };
    let host = |marked: &str| {
        format!(
            "NG1010 {marked}: Host directive reference must be a class Value is a reference to an \
             anonymous declaration."
        )
    };
    for (import, name) in [
        ("import X from './nameless';", "X"),
        ("import * as ns from './nameless';", "ns.default"),
        ("import X from './nameless.d';", "X"),
    ] {
        let list = format!("[{name}]");
        // As in ngtsc, a member of a namespace has no place of its own.
        let marked = if name == "X" { name } else { &list };
        for field in ["imports", "exports", "declarations"] {
            let source =
                format!("{import}\n@NgModule({{{field}: [{name}]}}) export class App {{}}\n");

            assert_eq!(errors(&source), [module(marked, field)], "{source}");
        }
        let source = format!(
            "{import}\n@Component({{template: '', imports: [{name}]}}) export class App {{}}\n"
        );
        assert_eq!(errors(&source), [component(marked)], "{source}");
        let source =
            format!("{import}\n@Directive({{hostDirectives: {list}}}) export class App {{}}\n");
        assert_eq!(errors(&source), [host(&list)], "{source}");
    }
    let source = "import {X} from './renamed';\n@NgModule({imports: [X]}) export class App {}\n";
    assert_eq!(errors(source), [module("X", "imports")]);
    let source = "import X from './function';\n@Component({template: '', imports: [X]}) export class App {}\n";
    assert_eq!(errors(source), [component("X")]);
    let source =
        "import Def from './a';\n@Component({template: '', imports: [Def]}) export class App {}\n";
    assert_eq!(errors(source), Vec::<String>::new());
}

#[test]
fn declaration_file_exports_all_without_an_export_list() {
    // TypeScript's rule for ambient modules: `export {}` turns it off.
    let source = "import {X} from './ambient';\nimport {X as Hidden} from './explicit';\n\
                  @NgModule({imports: [X, Hidden]}) export class App {}\n";
    assert_eq!(errors(source), [no_module("X", "X")]);
}

#[test]
fn library_module_that_exports_no_module_has_errors() {
    let source = "import {A, B, C, D, E} from './isolated';\n\
                  @NgModule({imports: [A, B, C, D, E], exports: [A, D]}) export class App {}\n";
    let error = |code: &str, name: &str, list: &str| {
        format!(
            "{code} {name}: This {list} contains errors, which may affect components that depend \
             on this NgModule."
        )
    };
    let expected = [
        error("NG6002", "A", "import"),
        error("NG6002", "B", "import"),
        error("NG6002", "C", "import"),
        error("NG6003", "A", "export"),
    ];
    assert_eq!(errors(source), expected);
}

#[test]
fn error_poisons_the_module_for_its_importers() {
    let source = "import {X} from './a';\n@NgModule({imports: [X]}) export class App {}\n\
                  @NgModule({imports: [App]}) export class Other {}\n";
    let expected = [
        no_module("X", "X"),
        "NG6002 App: This import contains errors, which may affect components that depend on this \
         NgModule."
            .to_string(),
    ];
    assert_eq!(errors(source), expected);
}

#[test]
fn classes_ngtsc_takes_have_no_error() {
    let source = "import {forwardRef} from '@angular/core';\n\
                  import {C, D, P, M, FINE, Old} from './a';\nimport * as a from './a';\n\
                  import {NgIf, M as LibM, alias} from 'lib';\n\
                  @NgModule({declarations: [Old], imports: [C, D, P, M, M.forRoot(), FINE, a.FINE, \
                  NgIf, LibM, alias, forwardRef(() => a.C)], exports: [Old, C, M, LibM]})\n\
                  export class App {}\n";
    assert_eq!(errors(source), [String::new(); 0]);
}

#[test]
fn unreadable_entry_has_no_error() {
    // `missing` and `gone` don't exist, and JavaScript declares static fields in many forms.
    let source = "import {A} from './missing';\nimport {B} from 'gone';\nimport {X} from './broken';\n\
                  import {X as J} from './script.js';\nimport {Nothing} from './a';\n\
                  @NgModule({declarations: [A], imports: [A, B, X, J, Nothing], exports: [A, B]})\n\
                  export class App {}\n";
    assert_eq!(errors(source), [String::new(); 0]);
}
