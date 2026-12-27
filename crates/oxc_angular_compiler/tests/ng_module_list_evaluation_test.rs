//! The lists of an NgModule can have any expression that ngtsc's evaluator
//! gives a list or a class for: a condition that it can tell, `concat`, a
//! member of an object, a call. One of them, in another file, is what a
//! component or an NgModule gets its directives from (#809).
//!
//! What is expected is what `@angular/compiler-cli` 22.3.3 writes for the same
//! files. Where it has an error, there is a warning here: the file with the
//! error can be another one than the one that is compiled.

#![cfg(feature = "cross_file_elision")]

use oxc_allocator::Allocator;
use oxc_angular_compiler::{CompilationMode, TransformOptions, transform_angular_file};
use tempfile::TempDir;

const FILES: [(&str, &str); 5] = [
    ("env.ts", "export const env = { production: false, name: 'dev', none: undefined as any };\n"),
    // A package: only the types tell which NgModule a call gives.
    (
        "ui.d.ts",
        r#"import * as i0 from '@angular/core';
export declare class UiDir { static ɵdir: i0.ɵɵDirectiveDeclaration<UiDir, "[ui]", never, {}, {}, never, never, false, never>; }
export declare class Ui {
  static forRoot(): i0.ModuleWithProviders<Ui>;
  static untyped(): any;
  static ɵmod: i0.ɵɵNgModuleDeclaration<Ui, [typeof UiDir], never, [typeof UiDir]>;
}
export declare function provideUi(): i0.ModuleWithProviders<Ui>;
"#,
    ),
    (
        "small.ts",
        r"import { Directive, NgModule } from '@angular/core';
@Directive({ selector: '[small]', standalone: false }) export class SmallDir {}
@NgModule({ declarations: [SmallDir], exports: [SmallDir] }) export class Small {}
",
    ),
    (
        "calls.ts",
        r"import { ModuleWithProviders } from '@angular/core';
import { Ui } from './ui';
import { Small } from './small';
import { env } from './env';
export class Calls {
  static list() { return [Small, Ui.forRoot()]; }
  static typed(): ModuleWithProviders<Small> { const providers = []; return { ngModule: Small, providers }; }
  static intersection(): ModuleWithProviders<any> & { ngModule: typeof Small } { const x = 1; return x as any; }
  static literal(): ModuleWithProviders<any> & { ngModule: Small } { const x = 1; return x as any; }
  static chosen() { return env.production ? Calls.typed() : Ui.forRoot(); }
  static unknown(): any { const x = 1; return x; }
}
",
    ),
    (
        "lists.ts",
        r"import { Ui } from './ui';
import { Small } from './small';
import { env } from './env';
import { Calls } from './calls';
export const LISTS = { a: [Ui.forRoot()] };
export function list() { return [Ui.forRoot(), Small]; }
export function listFor(on: boolean) { return on ? Calls.typed() : []; }
export const EXTRA = env.production ? [] : [Ui.forRoot()];
export const Alias = Ui;
export const UI = Ui.forRoot();
",
    ),
];

const IMPORTS: &str = "import { Component, Directive, forwardRef, ModuleWithProviders, NgModule } from '@angular/core';
import { Ui, provideUi } from './ui';
import * as ui from './ui';
import { Small } from './small';
import { Calls } from './calls';
import { env } from './env';
import { Alias, EXTRA, LISTS, UI, list, listFor } from './lists';
import * as lists from './lists';
";

struct Project(TempDir);

impl Project {
    /// With `core.ts`, whose `CoreModule` exports the directive `Big` and `entry`. `before` is what
    /// the file has ahead of the NgModule.
    fn new(before: &str, entry: &str) -> Self {
        let dir = TempDir::new().unwrap();
        for (name, text) in FILES {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        let core = format!(
            "{IMPORTS}{before}\n@Directive({{ selector: '[big]' }}) export class Big {{}}\n@NgModule({{ imports: [Big, {entry}], exports: [Big, {entry}] }}) export class CoreModule {{}}\n"
        );
        std::fs::write(dir.path().join("core.ts"), core).unwrap();
        Self(dir)
    }

    /// The names in the list `field` of the partial declaration of `class` in the file `name`, and
    /// the diagnostics. The file has `source`, or its own text.
    fn list(
        &self,
        name: &str,
        source: Option<&str>,
        class: &str,
        field: &str,
    ) -> (String, Vec<String>) {
        let path = self.0.path().join(name);
        let source = source.map_or_else(|| std::fs::read_to_string(&path).unwrap(), str::to_string);
        let options = TransformOptions {
            compilation_mode: CompilationMode::Partial,
            resolve_imported_values: true,
            ..TransformOptions::default()
        };
        let allocator = Allocator::default();
        let result = transform_angular_file(
            &allocator,
            path.to_str().unwrap(),
            &source,
            Some(&options),
            None,
        );
        let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
        let list = code
            .split("ɵɵngDeclare")
            .find(|part| {
                (part.starts_with("NgModule(") || part.starts_with("Component("))
                    && part.contains(&format!("type:{class},"))
            })
            .and_then(|part| part.split_once(&format!(",{field}:[")))
            .map_or("", |(_, list)| list);
        let names: Vec<_> = if field == "dependencies" {
            let types = list.split("type:").skip(1);
            types.map(|item| item.split([',', '}']).next().unwrap()).collect()
        } else {
            list.split(']').next().unwrap().split(',').collect()
        };
        let names = names.into_iter().map(|name| name.rsplit('.').next().unwrap());
        let messages = result.diagnostics.iter().map(ToString::to_string).collect();
        (names.collect::<Vec<_>>().join(" "), messages)
    }

    /// What a standalone component gets from `CoreModule`.
    fn standalone(&self) -> (String, Vec<String>) {
        let source = "import { Component } from '@angular/core';
import { CoreModule } from './core';
@Component({ selector: 'a-a', imports: [CoreModule], template: '<p big ui small></p>' }) export class A {}
";
        self.list("a.ts", Some(source), "A", "dependencies")
    }

    /// The same of one that an NgModule declares.
    fn declared(&self) -> (String, Vec<String>) {
        let source = "import { Component, NgModule } from '@angular/core';
import { CoreModule } from './core';
@Component({ selector: 'a-b', standalone: false, template: '<p big ui small></p>' }) export class B {}
@NgModule({ declarations: [B], imports: [CoreModule] }) export class BModule {}
";
        self.list("b.ts", Some(source), "B", "dependencies")
    }

    fn module(&self) -> (String, Vec<String>) {
        self.list("core.ts", None, "CoreModule", "imports")
    }
}

/// `entry` gives the NgModules `modules`.
#[track_caller]
fn check(before: &str, entry: &str, modules: &str) {
    let project = Project::new(before, entry);
    let directives: String = modules
        .split(' ')
        .filter(|module| !module.is_empty())
        .map(|module| format!(" {module}Dir"))
        .collect();
    let gives = |names: String| (names, Vec::<String>::new());
    assert_eq!(
        project.standalone(),
        gives(format!("CoreModule Big{directives}")),
        "{entry}, standalone"
    );
    assert_eq!(project.declared(), gives(format!("Big{directives}")), "{entry}, declared");
    let list = format!("Big {modules}");
    assert_eq!(project.module(), gives(list.trim_end().to_string()), "{entry}, NgModule");
}

#[test]
fn a_condition_that_can_be_told() {
    for (entry, modules) in [
        ("env.production ? [] : Ui.forRoot()", "Ui"),
        ("env.production ? Ui.forRoot() : []", ""),
        ("env.name === 'dev' ? Ui.forRoot() : Small", "Ui"),
        ("env.name !== 'dev' ? Ui.forRoot() : Small", "Small"),
        ("!env.production && Ui.forRoot()", "Ui"),
        ("env.production || Ui.forRoot()", "Ui"),
        ("`${env.name}` == 'dev' ? [Ui.forRoot()] : []", "Ui"),
        ("[env.production ? [] : [[Ui.forRoot()]], Small]", "Ui Small"),
        ("...(env.production ? [] : [Ui.forRoot()])", "Ui"),
        ("env.production ? [] : forwardRef(() => Small)", "Small"),
        ("true ? ui.Ui.forRoot() : []", "Ui"),
        ("true ? ui.provideUi() : []", "Ui"),
        ("env.production ? Small : { ngModule: Ui }", "Ui"),
    ] {
        check("", entry, modules);
    }
    let before = "const flag = env.production;\nconst CHOSEN = flag ? [] : [Ui.forRoot()];";
    check(before, "flag ? [] : Ui.forRoot()", "Ui");
    check(before, "CHOSEN", "Ui");
    check(before, "...CHOSEN", "Ui");
}

#[test]
fn an_array_method_a_member_or_a_call() {
    let before = "\
const LIST = [Ui.forRoot(), Small] as const;
const OBJECT = { list: [Ui.forRoot()], base: { ngModule: Ui } };
class Fields { static list = [Ui.forRoot()]; }
function made() { return [Ui.forRoot(), Small]; }
function pick(entry: any) { return [entry, Small]; }
function typed(): ModuleWithProviders<Small> { const providers = []; return { ngModule: Small, providers }; }
function intersection(): ModuleWithProviders<any> & { ngModule: typeof Small } { const x = 1; return x as any; }
";
    for (entry, modules) in [
        ("[Ui.forRoot() as any].concat(Small)", "Ui Small"),
        ("LIST.slice()", "Ui Small"),
        ("LIST[0]", "Ui"),
        ("OBJECT.list", "Ui"),
        ("OBJECT['list']", "Ui"),
        ("{ ...OBJECT.base }", "Ui"),
        ("Fields.list", "Ui"),
        ("made()", "Ui Small"),
        ("...made()", "Ui Small"),
        ("pick(Ui.forRoot())", "Ui Small"),
        ("[typed()].slice()", "Small"),
        ("[intersection()].slice()", "Small"),
        ("Calls.list()", "Small Ui"),
        ("Calls.chosen()", "Ui"),
        ("Calls.intersection()", "Small"),
        ("Calls.literal()", "Small"),
        ("list()", "Ui Small"),
        ("lists.list()", "Ui Small"),
        ("listFor(true)", "Small"),
        ("listFor(env.production)", ""),
        ("LISTS.a", "Ui"),
        ("lists.LISTS.a", "Ui"),
        ("EXTRA", "Ui"),
        ("...EXTRA", "Ui"),
        ("Alias.forRoot()", "Ui"),
        ("[UI].slice()", "Ui"),
    ] {
        check(before, entry, modules);
    }
}

/// ngtsc has no field for a spread or a computed key of a decorator.
#[test]
fn a_spread_in_the_decorator_sets_nothing() {
    let project = Project::new("", "[]");
    let core = format!(
        "{IMPORTS}const META = {{ exports: [Small], providers: [] }};\nconst KEY = 'imports';\n@Directive({{ selector: '[big]' }}) export class Big {{}}\n@NgModule({{ exports: [Big, Ui], ...META, [KEY]: [Small] }} as any) export class CoreModule {{}}\n"
    );
    std::fs::write(project.0.path().join("core.ts"), core).unwrap();
    assert_eq!(project.standalone(), ("CoreModule Big UiDir".into(), vec![]));
    assert_eq!(project.declared(), ("Big UiDir".into(), vec![]));
}

/// ngtsc's evaluator has no value for `??`, `satisfies` or a call of what has
/// no body and no type that tells, nor for a condition with one of them.
#[test]
fn a_list_that_cannot_be_read_is_a_warning() {
    // Some are names or calls until the other file is read. The NgModule is known then.
    for (entry, what) in [
        ("env.none ?? Ui.forRoot()", "is"),
        ("Ui.untyped()", "exports"),
        ("Ui.untyped() ? [] : Small", "is"),
        ("Calls.unknown()", "exports"),
        ("unknown", "exports"),
    ] {
        let project = Project::new("declare const unknown: any;", entry);
        let warning = |list: &str, class: &str| {
            format!("Could not read what 'CoreModule' in '{list}' of '{class}' {what}.")
        };
        let (names, warnings) = project.standalone();
        assert_eq!(names, "CoreModule", "{entry}");
        assert_eq!(warnings, [warning("@Component.imports", "A")], "{entry}");
        let (names, warnings) = project.declared();
        assert_eq!(names, "", "{entry}");
        assert_eq!(warnings, [warning("@NgModule.imports", "BModule")], "{entry}");
    }
}

/// The same one NgModule further away: what is listed is not all there is.
#[test]
fn an_export_that_cannot_be_read_is_a_warning() {
    let project = Project::new("", "Ui.untyped()");
    let through = "import { Directive, NgModule } from '@angular/core';
import { CoreModule } from './core';
@Directive({ selector: '[big]' }) export class Big {}
@NgModule({ imports: [Big], exports: [Big, CoreModule] }) export class Through {}
@NgModule({ imports: [Through] }) export class NoComponents {}
";
    std::fs::write(project.0.path().join("through.ts"), through).unwrap();
    let source = "import { Component, NgModule } from '@angular/core';
import { Through } from './through';
@Component({ selector: 'a-a', imports: [Through], template: '<p big ui></p>' }) export class A {}
@Component({ selector: 'a-b', standalone: false, template: '<p big ui></p>' }) export class B {}
@NgModule({ declarations: [B], imports: [Through] }) export class BModule {}
@NgModule({ imports: [Through] }) export class NoComponents {}
";
    let warnings = [
        "Could not read what 'Through' in '@Component.imports' of 'A' exports.",
        "Could not read what 'Through' in '@NgModule.imports' of 'BModule' exports.",
    ];
    let (names, messages) = project.list("a.ts", Some(source), "A", "dependencies");
    assert_eq!((names.as_str(), messages), ("Through", warnings.map(String::from).to_vec()));
}
