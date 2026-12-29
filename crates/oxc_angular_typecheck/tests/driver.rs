//! Checks the projects in the tests of `oxc_angular_project` and `oxc_angular_tcb`, from their
//! tsconfigs to what `ngc` prints.

use std::path::Path;

use oxc_angular_compiler::AngularVersion;
use oxc_angular_typecheck::Overlay;
use oxc_angular_typecheck::command_line::CommandLine;
use oxc_angular_typecheck::compile::{Stage, gather_diagnostics};
use oxc_angular_typecheck::config::Config;
use oxc_angular_typecheck::driver::{
    DriverOptions, NgProgram, perform_compilation, read_configuration,
};
use oxc_angular_typecheck::format::{FormatHost, exit_code};

use crate::cases::{self, Case, Expected, File, Report};

/// The root of the repository, which the recording has no name for.
fn repository() -> String {
    cases::real_path(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../.."))
}

/// What is expected of a stage.
fn expected(case: &Case, stage: &str) -> String {
    let found = case.stages.get(stage).cloned().unwrap_or_else(|| serde_json::json!([]));
    let found: Vec<Expected> = serde_json::from_value(found).unwrap();
    cases::with_documentation(&found.iter().map(Expected::lines).collect::<String>())
}

#[test]
fn fixtures() {
    let file = cases::read("fixtures.json");
    let repository = repository();
    let overlay = Overlay::on_disk();
    let mut report = Report::default();
    let mut last = None;
    for case in &file.cases {
        let project = format!("{repository}/{}", case.directory);
        let normalize =
            |text: String| text.replace("bundled:///libs/", "lib/").replace(&repository, "");
        let config = read_configuration(&project, "/", &overlay);
        assert!(config.errors.is_empty(), "{}: {:?}", case.name, config.errors);
        let host = FormatHost::new(&config);
        let program = match last.take() {
            Some(program) => NgProgram::reconfigure(program, config),
            None => NgProgram::open(config, &overlay, cases::one_checker()),
        };
        let stages = program.stages();
        let names = ["options", "syntactic", "semantic", "angular"];
        let found = names.iter().zip(Stage::ALL).map(|(name, stage)| (name, stages.run(stage)));
        let found: Vec<_> = found.collect();
        for (stage, found) in &found {
            let actual = normalize(found.iter().map(cases::lines).collect());
            report.compare_text(
                &format!("{} ({stage})", case.name),
                &expected(case, stage),
                &actual,
            );
        }

        let gathered = gather_diagnostics(found.into_iter().map(|(_, found)| found));
        report.compare_text(
            &format!("{} (exit code)", case.name),
            &case.exit_code.unwrap_or_default().to_string(),
            &exit_code(&gathered).to_string(),
        );
        let printed = normalize(cases::printed(&gathered, &host));
        let output = cases::with_documentation(&case.output);
        report.compare_text(&format!("{} (output)", case.name), &output, &printed);
        last = Some(program);
    }
    report.finish("fixtures");
}

/// The published version finds something else than the submodule in some of the fixtures.
#[test]
fn fixtures_of_the_published_version() {
    let mut report = Report::default();
    compare_installed(&cases::read("installed.json"), &mut report);
    report.finish("installed");
}

/// Compares what a published version finds in the fixtures.
pub fn compare_installed(file: &File, report: &mut Report) {
    let version = AngularVersion::parse(file.angular.as_deref().unwrap());
    let repository = repository();
    let overlay = Overlay::on_disk();
    let mut last = None;
    for case in &file.cases {
        let config = read_configuration(&format!("{repository}/{}", case.directory), "/", &overlay);
        assert!(config.errors.is_empty(), "{}: {:?}", case.name, config.errors);
        let options = DriverOptions { angular_version: version, ..cases::one_checker() };
        let program = match last.take() {
            Some(program) => NgProgram::reconfigure(program, config),
            None => NgProgram::open(config, &overlay, options),
        };
        for (name, stage) in ["options", "syntactic", "semantic", "angular"].iter().zip(Stage::ALL)
        {
            let found: String = program.stages().run(stage).iter().map(cases::lines).collect();
            let actual = found.replace("bundled:///libs/", "lib/").replace(&repository, "");
            let expected = expected(case, name);
            report.compare_text(&format!("{} ({name})", case.name), &expected, &actual);
        }
        last = Some(program);
    }
}

/// The path of a project can be that of its directory, and it can be relative.
#[test]
fn finds_the_project() {
    let overlay = Overlay::in_memory();
    overlay.set("/project/tsconfig.json", r#"{ "compilerOptions": { "lib": ["es2022"] } }"#);
    overlay.set("/project/main.ts", "export const main: string = 1;\n");
    for (project, directory) in [("project", "/"), ("tsconfig.json", "/project"), (".", "/project")]
    {
        let compiled = perform_compilation(project, directory, &overlay, cases::one_checker());
        let found: String = compiled.diagnostics.iter().map(cases::lines).collect();
        let expected = "Error TS2322 at /project/main.ts:13+4: Type 'number' is not assignable to type 'string'.\n";
        assert_eq!((found.as_str(), compiled.exit_code()), (expected, 1), "{project}");
    }
    let compiled = perform_compilation("nowhere.json", "/", &overlay, cases::one_checker());
    let found: String = compiled.diagnostics.iter().map(cases::lines).collect();
    assert_eq!(
        found,
        "Error TS500 at : Error: ENOENT: no such file or directory, lstat '/nowhere.json'\n"
    );
}

/// ngc prints what its compiler throws, and ends as for an error in the project.
#[test]
fn a_crash_of_ngtsc() {
    let overlay = Overlay::in_memory();
    overlay.set(
        "/tsconfig.json",
        r#"{ "files": ["main.ts"], "compilerOptions": { "lib": ["es2022"], "experimentalDecorators": true } }"#,
    );
    overlay.set(
        "/node_modules/@angular/core/index.d.ts",
        "export declare function Component(options: object): (type: Function) => void;\n",
    );
    overlay.set(
        "/main.ts",
        "import { Component } from '@angular/core';
        @Component({ selector: 'a-a', template: '<div [:x]=\"1\"></div>' }) export class A {}\n",
    );
    let compiled = perform_compilation("/", "/", &overlay, cases::one_checker());
    let found: String = compiled.diagnostics.iter().map(cases::lines).collect();
    let message = r#"Unsupported format ":x" expecting ":namespace:name""#;
    assert_eq!(found, format!("Error TS500 at : Error: {message}\n"));
    assert_eq!(compiled.exit_code(), 1);
}

/// What is found in some files, with an `@angular/core` that has only what they import. ngc prints
/// it with the exit code 1.
fn errors_of(files: &[(&str, &str)]) -> String {
    let overlay = Overlay::in_memory();
    overlay.set(
        "/tsconfig.json",
        r#"{ "include": ["*.ts"], "compilerOptions": { "lib": ["es2022"], "experimentalDecorators": true } }"#,
    );
    overlay.set(
        "/node_modules/@angular/core/index.d.ts",
        "export declare function Component(options: object): (type: Function) => void;\n",
    );
    for (name, text) in files {
        overlay.set(&format!("/{name}"), *text);
    }
    let compiled = perform_compilation("/", "/", &overlay, cases::one_checker());
    let found: String = compiled.diagnostics.iter().map(cases::lines).collect();
    assert_eq!(compiled.exit_code(), i32::from(!found.is_empty()), "{found}");
    found
}

/// ngc runs out of stack and prints only that. Here the class has the error, with the code that ngc
/// has for it, and the others are checked. TypeScript finds most of these circles itself.
#[test]
fn a_value_that_needs_itself() {
    let main = "// @ts-nocheck
import { Component } from '@angular/core';
const own: string = own + 'x';
@Component({ selector: own, template: '' }) export class A {}
@Component({ selector: 1, template: '' }) export class B {}\n";
    assert_eq!(
        errors_of(&[("main.ts", main)]),
        "Error TS500 at /main.ts:112+3: RangeError: Maximum call stack size exceeded\n\
         Error NG1010 at /main.ts:174+1: selector must be a string\n  Value is of type 'number'.\n"
    );
}

/// TypeScript finds some errors in the syntax only when it checks a file, which a comment can
/// suppress. ngc goes on then. The parser here has nothing of such a file, and says so.
#[test]
fn a_file_that_only_typescript_can_parse() {
    let main = |first: &str, code: &str| {
        format!(
            "{first}import {{ Component }} from '@angular/core';
declare const a: any, b: any;
// @ts-ignore
{code}
@Component({{ selector: 1, template: '' }}) export class A {{}}\n"
        )
    };
    let nocheck = "// @ts-nocheck\n";
    for (first, code, marked, why) in [
        (nocheck, "export const x = { [a, b]: 1 };", ",", "Expected `]` but found `,`"),
        ("", "if (a) class B {}", "class B ", "Invalid class declaration"),
        (nocheck, "@a function f() {}", "function", "Unexpected token"),
        (nocheck, "try {} catch (e = 1) {}", "=", "Expected `)` but found `=`"),
    ] {
        let text = main(first, code);
        let start = text.find(code).unwrap() + code.find(marked).unwrap();
        assert_eq!(
            errors_of(&[("main.ts", &text), ("other.ts", "import { A } from './main';\nA;\n")]),
            format!(
                "Error TS500 at /main.ts:{start}+{}: Oxc cannot parse this file, so Angular's part \
                 of it is not checked. {why}\n",
                marked.len()
            ),
            "{code}"
        );
    }
    // ngc runs out of stack for one that nests too deep.
    let deep = format!("export const x = {}1{};", "[".repeat(6000), "]".repeat(6000));
    assert_eq!(
        errors_of(&[("main.ts", &main(nocheck, &deep))]),
        "Error TS500 at /main.ts:0+0: RangeError: Maximum call stack size exceeded\n"
    );
    // What TypeScript reports is all, as in ngc.
    let checked = main("", "export const c = 1;\nexport const x = { [a(), b]: 1 };");
    let start = checked.find("a(), b]").unwrap();
    let message = "A comma expression is not allowed in a computed property name.";
    assert_eq!(
        errors_of(&[("main.ts", &checked)]),
        format!("Error TS1171 at /main.ts:{start}+6: {message}\n")
    );
}

/// Only the `@defer` blocks of a component can need what it `imports`. ngtsc then no longer counts
/// the use, for the components after it.
#[test]
fn a_component_defers_what_a_later_one_defers_explicitly() {
    let classes = "import { Component } from '@angular/core';
@Component({ selector: 'a-a', template: '' }) export class A {}
@Component({ selector: 'b-b', template: '' }) export class B {}\n";
    let imports = "import { Component } from '@angular/core';\nimport { A, B } from './classes';\n";
    let first = |template: &str| {
        format!("@Component({{ template: '{template}', imports: [A] }}) export class First {{}}\n")
    };
    let second = "@Component({ template: '@defer (name b) {<b-b/>}', deferredImports: { b: [B] } })
export class Second {}\n";
    let deferred = first("@defer {<a-a/>}");
    for (text, is_kept) in [
        (format!("{deferred}{second}"), false),
        (format!("{second}{deferred}"), true),
        (format!("{}{second}", first("@defer {<a-a/>} <a-a/>")), true),
        (format!("{}{second}", first("@defer {} @loading {<a-a/>}")), true),
        (format!("{deferred}{second}export const other = [A];\n"), true),
    ] {
        let main = format!("{imports}{text}");
        let found = errors_of(&[("classes.ts", classes), ("main.ts", &main)]);
        let found: Vec<_> = found.lines().map(|line| &line[..line.len().min(60)]).collect();
        let kept = "Error NG8014 at /main.ts:43+33: This import contains symbols";
        assert_eq!(found, Vec::from_iter(is_kept.then_some(kept)), "{text}");
    }
}

/// `module: nodenext` implies `resolveJsonModule` since TypeScript 5.9.
#[test]
fn modules_of_json_with_the_installed_typescript() {
    let overlay = Overlay::in_memory();
    let options = r#"{ "lib": ["es2022"], "module": "nodenext", "types": [] }"#;
    overlay.set(
        "/tsconfig.json",
        format!(r#"{{ "files": ["main.ts"], "compilerOptions": {options} }}"#),
    );
    overlay.set("/data.json", "1");
    overlay.set("/main.ts", "import data from './data.json';\nexport const text: string = data;\n");
    for (version, codes) in [("5.8.3", &["2732"][..]), ("5.9.3", &["2322"]), ("6.0.3", &["2322"])] {
        let manifest = format!(r#"{{ "name": "typescript", "version": "{version}" }}"#);
        overlay.set("/node_modules/typescript/package.json", manifest);
        let compiled = perform_compilation("/", "/", &overlay, cases::one_checker());
        let found: Vec<_> = compiled.diagnostics.iter().map(|it| it.code.to_string()).collect();
        assert_eq!(found, codes, "{version}");
    }
}

/// The checker has some libraries by the names of TypeScript 7, and those before 5.6 with more type
/// parameters. Errors show what is on the disk.
#[test]
fn libraries_of_the_installed_typescript_in_errors() {
    let overlay = Overlay::in_memory();
    let set =
        |name: &str, text: &str| overlay.set(&format!("/node_modules/typescript/{name}"), text);
    set("package.json", r#"{ "name": "typescript", "version": "5.5.4" }"#);
    set("lib/lib.d.ts", "");
    set(
        "lib/lib.es5.d.ts",
        "interface Array<T> { length: number; [index: number]: T; }
interface Boolean {} interface CallableFunction {} interface Function {} interface IArguments {}
interface NewableFunction {} interface Number {} interface Object {} interface RegExp {}
interface String {} interface Symbol {}
interface SymbolConstructor { readonly iterator: unique symbol; }
declare var Symbol: SymbolConstructor;
",
    );
    set(
        "lib/lib.es2015.iterable.d.ts",
        "interface IteratorResult<T, TReturn> { value: T; }
interface Iterator<T, TReturn = any, TNext = undefined> {
    next(...args: [] | [TNext]): IteratorResult<T, TReturn>;
}
interface Iterable<T> {
    [Symbol.iterator](): Iterator<T>;
}
interface IterableIterator<T> extends Iterator<T> {
    [Symbol.iterator](): IterableIterator<T>;
}
",
    );
    set(
        "lib/lib.esnext.array.d.ts",
        "interface ArrayConstructor { fromAsync<T>(items: Iterable<T>): T; }
declare var Array: ArrayConstructor;
",
    );
    overlay.set(
        "/tsconfig.json",
        r#"{ "files": ["main.ts"], "compilerOptions": {
            "lib": ["es5", "es2015.iterable", "esnext.array"], "types": [], "strict": true } }"#,
    );
    overlay.set(
        "/main.ts",
        "export const list: Iterable<1> = {};\nexport const next: 1 = Array.fromAsync();\n",
    );
    let compiled = perform_compilation("/", "/", &overlay, cases::one_checker());
    let related = compiled.diagnostics.iter().flat_map(|it| &it.related);
    let related = related.map(|it| {
        let place = it.location.as_ref().unwrap();
        let (line, character) = place.file.line_and_character(place.start);
        let text = place.file.slice(place.start, place.start + place.length);
        let name = place.file.name.rsplit_once('/').unwrap().1;
        format!("{name}:{}:{} {text}", line + 1, character + 1)
    });
    assert_eq!(
        related.collect::<Vec<_>>(),
        [
            "lib.es2015.iterable.d.ts:6:5 [Symbol.iterator](): Iterator<T>;",
            "lib.esnext.array.d.ts:1:43 items: Iterable<T>",
        ]
    );
}

/// An error names it as the arguments have it.
#[test]
fn root_directory_of_the_arguments() {
    let overlay = Overlay::in_memory();
    overlay.set(
        "/work/tsconfig.json",
        r#"{ "files": ["src/a.ts", "lib/b.ts"], "compilerOptions": { "lib": ["es2022"], "types": [] } }"#,
    );
    overlay.set("/work/src/a.ts", "export const a = 1;\n");
    overlay.set("/work/lib/b.ts", "export const b = 1;\n");
    let errors = |root: &str| {
        let arguments = ["--rootDir", root].map(String::from);
        let command_line = CommandLine::parse(&arguments, "/work", &overlay).options;
        let config = Config::read("/work", "/work", Some(&command_line), &overlay);
        let options = DriverOptions { command_line, ..cases::one_checker() };
        let program = NgProgram::open(config, &overlay, options);
        let found = Stage::ALL.into_iter().flat_map(|stage| program.stages().run(stage));
        found.map(|it| it.message.text).collect::<Vec<_>>()
    };
    for root in ["lib", "./lib/", "../work//lib", "lib/../lib", "/work/lib", ".\\lib"] {
        // The type-check file of the source is there too.
        let errors_of = |name: &str| {
            format!(
                "File '/work/src/{name}.ts' is not under 'rootDir' '{root}'. 'rootDir' is expected \
                 to contain all source files."
            )
        };
        assert_eq!(errors(root), ["a", "a.ngtypecheck"].map(errors_of));
    }
    for root in [".", "./src/..", "/work"] {
        assert_eq!(errors(root), [""; 0], "{root}");
    }
}
