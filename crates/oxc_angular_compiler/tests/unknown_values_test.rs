//! Metadata that is computed from what other files have. ngtsc reads the whole program, and has an
//! error for a value of a wrong type and for one that it can't tell. One file doesn't show what an
//! import is, and what a function, spread or condition makes of it: an error is only right here when
//! ngtsc has it whatever the other files are. The programs without an error are those of ngtsc
//! 19.2.17, 20.3.0, 21.2.0 and 22.3.4.
#![cfg(feature = "cross_file_elision")]

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    AngularVersion, CompilationMode, TransformOptions, TransformResult, transform_angular_file,
};
use oxc_diagnostics::Severity;
use tempfile::TempDir;

const ANGULAR: &str = "import {Component, Directive, HostBinding, HostListener, Input, NgModule, \
                       Pipe, ViewChild, forwardRef} from '@angular/core';\n";

const DEP: &str = "import {Directive, NgModule, forwardRef} from '@angular/core';
@Directive({selector: '[d]'}) export class Dep {}
@Directive({selector: '[o]'}) export class Other {}
@NgModule({}) export class Mod { static forRoot(): any { return {ngModule: Mod, providers: []}; } }
@NgModule({}) export class Plain {}
export const LIST = [Dep, Other], MODS = [Mod, Plain], NAMES = ['x', 'y'], NAME = 'x', ON = true;
export const OBJ = {list: LIST, dep: Dep, mods: {all: MODS}, name: NAME, names: NAMES};
export const LAZY = forwardRef(() => Dep), HOST = {title: 'x'};
export function num(value: string): number { return Number(value); }
export enum Text { A = 'x', B = 'y' }
export class Base { static list = LIST; static mods() { return MODS; } static names = NAMES; }
export function id(value: any): any { return value; }
export function list() { return LIST; }
export function listOf(...values: any[]): any[] { return [...values]; }
export function pick(which: boolean, a: any, b: any = Other): any { return which ? a : b; }
";

const NAMES_IN_DEP: &str = "Dep, Other, Mod, Plain, LIST, MODS, NAMES, NAME, ON, OBJ, LAZY, HOST, \
                            num, Text, Base, id, list, listOf, pick";

/// Classes with a selector, for `imports: $` of a component and `declarations: $` of a module.
const CLASSES: [(&str, &str); 39] = [
    ("", "LIST"),
    ("", "[LIST, Dep]"),
    ("", "[...LIST, Dep]"),
    ("", "[...LIST, ...[Dep, [...LIST]]]"),
    ("", "OBJ.list"),
    ("", "OBJ['list']"),
    ("", "[OBJ.dep, LIST[1]]"),
    ("", "[...OBJ.list]"),
    ("", "Base.list"),
    ("", "[...Base.list]"),
    ("", "list()"),
    ("", "[list()]"),
    ("", "[...list(), Dep]"),
    ("", "id(LIST)"),
    ("", "[id(Dep), ...id([Other])]"),
    ("", "[id(id)(Dep)]"),
    ("", "listOf(Dep, ...LIST)"),
    ("", "[pick(true, Dep), pick(false, Dep)]"),
    ("", "ON ? LIST : []"),
    ("", "ON && LIST"),
    ("", "[ON ? Dep : Other]"),
    ("", "[...(ON ? LIST : [Dep])]"),
    ("", "[...(ON && LIST)]"),
    ("", "[LAZY]"),
    ("", "[forwardRef(() => OBJ.dep)]"),
    ("", "[...{...OBJ}.list]"),
    ("", "LIST.slice()"),
    ("", "LIST.concat(OBJ.list)"),
    ("", "[...LIST.concat([Dep])]"),
    ("", "(LIST as any)!"),
    ("const L = [Dep, ...LIST];", "[L, ...L]"),
    ("const L = {...OBJ, more: LIST};", "[...L.list, L.more]"),
    ("const {list: L, dep} = OBJ;", "[...L, dep]"),
    ("const [first, ...rest] = [LIST, Dep];", "[first]"),
    ("function f(): any { return LIST; }", "[f(), ...f()]"),
    ("function f(l: any = LIST): any { return [...l, Dep]; }", "[...f(), ...f([Dep])]"),
    ("function f(...l: any[]): any { return ON ? [...l, id(l)] : LIST; }", "f(Dep, Other)"),
    ("class K { static l = [...LIST]; static m() { return K.l; } }", "[K.l, ...K.m()]"),
    ("enum E { A = 1 }", "E.A === 1 ? [...LIST] : [Dep]"),
];

/// NgModules, for `imports: $` and `exports: $` of a module.
const MODULES: [(&str, &str); 12] = [
    ("", "MODS"),
    ("", "[...MODS]"),
    ("", "[Mod.forRoot(), Plain]"),
    ("", "[id(Mod.forRoot())]"),
    ("", "[id(Mod).forRoot()]"),
    ("", "[...Base.mods()]"),
    ("", "[OBJ.mods.all]"),
    ("", "[{ngModule: Mod}, {...{ngModule: Plain}}]"),
    ("", "[{ngModule: id(Mod)}]"),
    ("", "[ON ? Mod.forRoot() : Plain]"),
    ("function f(): any { return Mod.forRoot(); }", "[f()]"),
    ("function f(m: any): any { return {ngModule: m, providers: []}; }", "[f(Mod), f(id(Plain))]"),
];

/// A string.
const STRINGS: [(&str, &str); 12] = [
    ("", "NAME"),
    ("", "`${NAME}-y`"),
    ("", "NAME + 'y'"),
    ("", "NAMES[0]"),
    ("", "OBJ.name"),
    ("", "Text.A + Text.B"),
    ("", "id(NAME)"),
    ("", "id({n: `${NAME}`}).n"),
    ("", "ON ? NAME : 'y'"),
    ("", "ON && NAME"),
    (
        "function f(n = NAME): string { return `${n}${f2(NAME)}`; }\nfunction f2(n: any) { return n; }",
        "f()",
    ),
    ("class K { static n = NAME; }", "K.n"),
];

/// Names of inputs, for `inputs: $`.
const LISTS_OF_NAMES: [(&str, &str); 10] = [
    ("", "NAMES"),
    ("", "[...NAMES]"),
    ("", "[NAME, `${NAMES[1]}`]"),
    ("", "[{name: NAME, transform: num}, {name: 'y', alias: id('z')}]"),
    ("", "[{...{name: 'x'}, required: ON}]"),
    ("", "OBJ.names"),
    ("", "listOf(...NAMES)"),
    ("", "Base.names.concat(id(['z']))"),
    ("function f(): any { return [...NAMES]; }", "f()"),
    ("const L = ON ? NAMES : [];", "[...L]"),
];

/// Every field with every value for it: the source after the imports.
fn programs() -> Vec<String> {
    let mut programs = Vec::new();
    let mut add = |values: &[(&str, &str)], fields: &[&str]| {
        for (declarations, value) in values {
            for field in fields {
                programs.push(format!("{declarations}\n{}\n", field.replace('$', value)));
            }
        }
    };
    add(
        &CLASSES,
        &[
            "@Component({selector: 'a', template: '<i d></i>', imports: $}) export class A {}",
            "@Component({selector: 'a', template: '', providers: $}) export class A {}",
        ],
    );
    add(
        &MODULES,
        &["@NgModule({imports: $}) export class A {}", "@NgModule({exports: $}) export class A {}"],
    );
    add(
        &STRINGS,
        &[
            "@Directive({selector: $, exportAs: $}) export class A {}",
            "@Component({selector: 'a', template: $, styles: [$]}) export class A {}",
            "@Directive({selector: 'a', host: {title: $, [$]: 'z'}}) export class A {}",
            "@Pipe({name: $}) export class A { transform() {} }",
            "@Directive({selector: 'a'}) export class A { @Input($) a: any; @HostBinding($) b: any; }",
            "@Directive({selector: 'a'}) export class A { @HostListener($, [$]) a() {} @ViewChild($) b: any; }",
        ],
    );
    add(
        &LISTS_OF_NAMES,
        &["@Directive({selector: 'a', inputs: $}) export class A { x: any; y: any; z: any; }"],
    );
    programs
}

/// The result for `source` as `a.ts`, next to `files`, with the names that `dep.ts` exports.
fn transform(files: &[(&str, &str)], source: &str, options: &TransformOptions) -> TransformResult {
    let dir = TempDir::new().unwrap();
    for (name, text) in files {
        let file = dir.path().join(name);
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(file, text).unwrap();
    }
    let source = format!("{ANGULAR}import {{{NAMES_IN_DEP}}} from './dep';\n{source}");
    let path = dir.path().join("a.ts");
    let allocator = Allocator::default();
    transform_angular_file(&allocator, path.to_str().unwrap(), &source, Some(options), None)
}

fn modes() -> [TransformOptions; 2] {
    [CompilationMode::Full, CompilationMode::Partial].map(|compilation_mode| TransformOptions {
        compilation_mode,
        resolve_imported_values: true,
        ..Default::default()
    })
}

#[test]
fn what_is_computed_from_other_files_is_read() {
    for source in programs() {
        for options in modes() {
            let result = transform(&[("dep.ts", DEP)], &source, &options);
            // A partial declaration can miss what a class is.
            let is_fine = match options.compilation_mode {
                CompilationMode::Full => result.diagnostics.is_empty(),
                CompilationMode::Partial => !result.has_errors(),
            };
            assert!(is_fine, "{source}{:?}", result.diagnostics);
        }
    }
}

/// The same when the file isn't found, for example since only ngtsc is told where it is.
#[test]
fn what_is_computed_from_a_file_that_is_not_found_is_no_error() {
    for source in programs() {
        for options in modes() {
            let result = transform(&[], &source, &options);
            assert!(!result.has_errors(), "{source}{:?}", result.diagnostics);
        }
    }
}

const MORE: &str = "export const arrow = (): any => 1;
export function two(): any { const a = 1; return a; }
export namespace Space { export const list = [1]; }
export declare const typed: string;
export interface Shape {}
";

/// Values that ngtsc 22.3.4 has these errors for: a class with `$`, and for each value the error,
/// without what is the same for all.
const INVALID: [(&str, &str, &[(&str, &str)]); 4] = [
    (
        "@Component({selector: 'a', template: '', imports: $}) export class A {}",
        "'imports' must be an array of components, directives, pipes, or NgModules. Value ",
        &[
            ("two()", "could not be determined statically."),
            ("[two()]", "could not be determined statically."),
            ("[...two()]", "could not be determined statically."),
            ("[arrow()]", "could not be determined statically."),
            ("gone", "could not be determined statically."),
            ("[OBJ.gone]", "is of type 'undefined'."),
            ("[id(NAME)]", "is of type 'string'."),
            ("[id(1)]", "is of type 'number'."),
            ("LIST.length", "is of type 'number'."),
            ("data", "could not be determined statically."),
            ("[Space.list]", "could not be determined statically."),
            ("[ON ? NAME : Dep]", "is of type 'string'."),
            ("pick(false, LIST)", "is a reference to 'Other'."),
            ("Dep", "is a reference to 'Dep'."),
            ("Base.gone", "is of type 'undefined'."),
            ("[LIST[2]]", "is of type 'undefined'."),
        ],
    ),
    (
        "@NgModule({imports: $}) export class A {}",
        "",
        &[
            (
                "two()",
                "Expected array when reading the NgModule.imports of A Value could not be determined statically.",
            ),
            (
                "[id(NAME)]",
                "Value at position 0 in the NgModule.imports of A is not a reference Value is of type 'string'.",
            ),
            (
                "[pick(true, NAME)]",
                "Value at position 0 in the NgModule.imports of A is not a reference Value is of type 'string'.",
            ),
            (
                "gone",
                "Expected array when reading the NgModule.imports of A Value could not be determined statically.",
            ),
            (
                "[Space.list]",
                "Value at position 0 in the NgModule.imports of A is not a reference Value could not be determined statically.",
            ),
            (
                "OBJ.mods",
                "Expected array when reading the NgModule.imports of A Value is of type '{ all: Array }'.",
            ),
        ],
    ),
    (
        "@Directive({selector: $}) export class A {}",
        "selector must be a string Value ",
        &[
            ("NAMES", "is of type '[string, string]'."),
            ("id(Dep)", "is a reference to 'Dep'."),
            ("two()", "could not be determined statically."),
            ("`${two()}`", "could not be determined statically."),
            ("`${LIST}`", "could not be determined statically."),
            ("NAME + OBJ", "could not be determined statically."),
            ("gone", "could not be determined statically."),
            ("more.gone", "is of type 'undefined'."),
            ("goneToo", "could not be determined statically."),
            ("typed", "is a reference to 'typed'."),
            ("Text.A || arrow()", "could not be determined statically."),
            ("ON", "is of type 'boolean'."),
            ("data.x", "could not be determined statically."),
            ("Text", "is of type '{ A: Text; B: Text }'."),
        ],
    ),
    (
        "@Directive({selector: 'a', inputs: $}) export class A { x: any; }",
        "",
        &[
            (
                "two()",
                "Failed to resolve @Directive.inputs to an array Value could not be determined statically.",
            ),
            (
                "[...NAME]",
                "@Directive.inputs array can only contain strings or object literals Value could not be determined statically.",
            ),
            (
                "[{name: 1}]",
                "Value at position 0 of @Directive.inputs array must have a \"name\" property Value is of type 'number'.",
            ),
            (
                "[{name: NAME, transform: arrow}]",
                "Input transform must be a function Value could not be determined statically.",
            ),
            (
                "[{name: NAME, transform: OBJ.gone}]",
                "Transform of value at position 0 of @Directive.inputs array must be a function Value is of type 'undefined'.",
            ),
            (
                "[Dep]",
                "@Directive.inputs array can only contain strings or object literals Value is a reference to 'Dep'.",
            ),
            (
                "[...two()]",
                "@Directive.inputs array can only contain strings or object literals Value could not be determined statically.",
            ),
            (
                "gone",
                "Failed to resolve @Directive.inputs to an array Value could not be determined statically.",
            ),
            ("NAME", "Failed to resolve @Directive.inputs to an array Value is of type 'string'."),
            (
                "[LIST]",
                "@Directive.inputs array can only contain strings or object literals Value is of type '[Dep, Other]'.",
            ),
            (
                "Space.list",
                "Failed to resolve @Directive.inputs to an array Value could not be determined statically.",
            ),
            (
                "[typed]",
                "@Directive.inputs array can only contain strings or object literals Value is a reference to 'typed'.",
            ),
        ],
    ),
];

#[test]
fn a_value_that_ngtsc_has_an_error_for_is_an_error() {
    let files = [("dep.ts", DEP), ("more.ts", MORE), ("data.json", r#"{"x": "y"}"#)];
    for (class, prefix, values) in INVALID {
        for (value, error) in values {
            let source = format!(
                "import {{arrow, two, Space, typed, gone, Shape}} from './more';\n\
                 import * as more from './more';\nimport goneToo = more.goneToo;\n\
                 import data from './data.json';\n{}\n",
                class.replace('$', value)
            );
            for options in modes() {
                let result = transform(&files, &source, &options);
                let [found] = &result.diagnostics[..] else {
                    panic!("{source}{:?}", result.diagnostics)
                };
                assert_eq!(found.severity, Severity::Error, "{source}");
                assert_eq!(found.message, format!("{prefix}{error}"), "{source}");
            }
        }
    }
}

/// The ways to a value of `b.ts`: what it has, the import, and an expression for the value `'z'`
/// of ngtsc 22.3.4, with `esModuleInterop`.
const WAYS: [(&str, &str, &str); 24] = [
    ("const o = {a: 'z'}; export = o;", "import * as b from './b';", "b.a"),
    ("const o = {a: 'z'}; export = o;", "import * as b from './b';", "{...b}.a"),
    ("const o = {a: 'z'}; export = o;", "import b from './b';", "b.a"),
    ("const o = {a: 'z'}; export = o;", "import b = require('./b');", "b.a"),
    ("const s = 'z'; export = s;", "import * as b from './b';", "b"),
    ("const s = 'z'; export = s;", "import * as b from './b';", "`${b}`"),
    ("const s = 'z'; export = s;", "import b = require('./b'); const c = {d: b};", "c.d"),
    ("const l = ['z']; export = l;", "import b = require('./b');", "b[0]"),
    ("const l = ['z']; export = l;", "import * as b from './b';", "[...b][0]"),
    ("function f(a: any) { return a; } export = f;", "import * as b from './b';", "b('z')"),
    ("class N { static a = 'z'; } export = N;", "import * as b from './b';", "b.a"),
    ("enum N { A = 'z' } export = N;", "import * as b from './b';", "`${b.A}`"),
    ("export const a = 'z';", "import b = require('./b');", "b.a"),
    ("export const o = {a: 'z'};", "import b = require('./b');", "{...b}.o.a"),
    ("export const a = 'z';", "import * as b from './b'; import a = b.a;", "a"),
    ("export const a = 'z';", "import b = require('./b'); import a = b.a;", "a"),
    ("export class K { static a = 'z'; }", "import * as b from './b'; import K = b.K;", "K.a"),
    (
        "export function f(a: any) { return a; }",
        "import * as b from './b'; import f = b.f;",
        "f('z')",
    ),
    ("export * as b from './b'; export const a = 'z';", "import {b} from './b';", "b.a"),
    (
        "export * as b from './b'; export const a = 'z';",
        "import * as c from './b'; import a = c.b.a;",
        "a",
    ),
    ("namespace N { export const c = 'z'; } export import a = N.c;", "import {a} from './b';", "a"),
    ("export const a = () => 'z', o = {a: 'z', f: a};", "import {o} from './b';", "o.a"),
    ("export const l = ['z', () => 1];", "import {l} from './b';", "[...l][0]"),
    ("const a = 'z'; export {a as default};", "import {default as b} from './b';", "b"),
];

#[test]
fn a_value_is_read_however_its_module_is_written() {
    for (module, import, value) in WAYS {
        let source = format!("{import}\n@Directive({{exportAs: {value}}}) export class A {{}}\n");
        for options in modes() {
            let result = transform(&[("b.ts", module), ("dep.ts", DEP)], &source, &options);
            assert!(result.diagnostics.is_empty(), "{module}\n{source}{:?}", result.diagnostics);
            let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
            assert!(code.contains(r#"exportAs:["z"]"#), "{module}\n{source}{code}");
        }
        // One that isn't found.
        for options in modes() {
            let result = transform(&[], &source, &options);
            assert!(!result.has_errors(), "{module}\n{source}{:?}", result.diagnostics);
        }
    }
}

/// A function of another file returns what this one passes: its classes keep their names.
#[test]
fn a_class_that_another_file_returns_has_its_name() {
    let source = "@Directive({selector: '[l]'}) export class Local {}\n\
                  @Directive({selector: '[h]', hostDirectives: [id(Local), ...listOf(Dep)]}) \
                  export class Host {}\n\
                  @Component({selector: 'a', template: '<i l></i>', imports: [id(Local), \
                  listOf([Local])]}) export class A {}\n\
                  @NgModule({imports: listOf(id(Local), A), exports: [id(A)]}) export class M {}\n";
    for options in modes() {
        let result = transform(&[("dep.ts", DEP)], source, &options);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
        let expected = match options.compilation_mode {
            CompilationMode::Full => [
                "ɵɵHostDirectivesFeature([Local,Dep])",
                "dependencies:i0.ɵɵgetComponentDepsFactory(A,[id(Local),listOf([Local])])",
                "ɵɵdefineInjector({})",
                "{imports:[Local,A],exports:[A]}",
            ],
            CompilationMode::Partial => [
                "hostDirectives:[{directive:Local},{directive:Dep}]",
                "dependencies:[{kind:\"directive\",type:Local,selector:\"[l]\"}]",
                "ngImport:i0,type:M});}",
                "type:M,imports:[Local,A],exports:[A]",
            ],
        };
        for expected in expected {
            assert!(code.contains(expected), "{expected}\n{code}");
        }
    }
}

/// ngtsc writes the function that the value is, and not the expression.
#[test]
fn a_transform_that_another_file_returns_is_written() {
    let more = "export function num(v: string): number { return 1; }\n\
                export function input(transform: any): any { return [{name: 'p', transform}]; }\n\
                export function first(x: any): any { return [{name: 'p', transform: x[0]}]; }";
    let header = "import * as more from './more';\n\
                  import {booleanAttribute} from '@angular/core';\n\
                  export function here(v: string): number { return 1; }\n\
                  class K { static make(v: string): number { return 1; } }\n";
    let transform = |inputs: &str, member: &str, options: &TransformOptions| {
        let class = format!("@Directive({{inputs: {inputs}}}) export class A {{ {member} }}\n");
        let files = [("dep.ts", DEP), ("more.ts", more)];
        transform(&files, &format!("{header}{class}"), options)
    };
    for options in modes() {
        for (name, written) in [
            ("more.num", "more.num"),
            ("here", "here"),
            ("K.make", "K.make"),
            ("booleanAttribute", "booleanAttribute"),
        ] {
            let list = format!("[{{name: 'p', transform: {name}}}]");
            for (inputs, member) in [
                (list.clone(), String::new()),
                (format!("id({list})"), String::new()),
                (format!("['q', ...id({list})]"), String::new()),
                (format!("more.input({name})"), String::new()),
                ("[]".to_string(), format!("@Input(id({{transform: {name}}})) p: any;")),
            ] {
                let result = transform(&inputs, &member, &options);
                assert!(
                    result.diagnostics.is_empty(),
                    "{inputs}{member}: {:?}",
                    result.diagnostics
                );
                let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
                let expected = [
                    format!("[2,\"p\",\"p\",{written}]"),
                    format!("transformFunction:{written}"),
                    format!("[\"p\",\"p\",{written}]"),
                ];
                assert!(expected.iter().any(|text| code.contains(text)), "{written}\n{code}");
            }
        }
        // Nothing says here how this one is written.
        let result = transform("more.first([K.make])", "", &options);
        let messages: Vec<_> =
            result.diagnostics.iter().map(|d| (d.severity, d.message.as_ref())).collect();
        let message = "@Directive.inputs has a value that OXC can't evaluate.";
        assert_eq!(messages, [(Severity::Warning, message)]);
    }
}

/// The other file calls a function of this one, whose name for the transform is its parameter.
#[test]
fn a_transform_that_a_function_of_this_file_returns_is_no_error() {
    let more = "export function num(v: string): number { return 1; }\n\
                export function apply(x: any): any { return x.f(x.v); }";
    let names = "export * as names from './more';";
    let source = "import {apply} from './more';\n\
                  import {names} from './names';\n\
                  export function same(x: any): any { return x; }\n\
                  @Directive({}) export class A {\n\
                  @Input({transform: apply({f: same, v: names.num})}) p: any; }\n";
    for options in modes() {
        let files = [("dep.ts", DEP), ("more.ts", more), ("names.ts", names)];
        let result = transform(&files, source, &options);
        assert!(!result.has_errors(), "{:?}", result.diagnostics);
    }
}

/// Ways to compute a value from `EXTRA`, a name of another script, where `V` and `W` are values of
/// the field.
const EXPRESSIONS: [&str; 23] = [
    "!EXTRA",
    "!!EXTRA",
    "EXTRA && V",
    "!EXTRA && V",
    "EXTRA || V",
    "!EXTRA || V",
    "EXTRA ? V : W",
    "EXTRA ? W : V",
    "!EXTRA ? V : W",
    "(EXTRA && V) || W",
    "EXTRA === 1 ? V : W",
    "EXTRA != null ? V : W",
    "EXTRA > 1 && V",
    "`${EXTRA}`",
    "EXTRA + 'x'",
    "EXTRA.x",
    "EXTRA['x']",
    "EXTRA()",
    "EXTRA.x()",
    "pick(EXTRA, V, W)",
    "[V, W][EXTRA ? 0 : 1]",
    "[...(EXTRA ? [V] : [])][0]",
    "({a: V, ...(EXTRA ? {a: W} : {})}).a",
];

/// A class with the field `$`, the values `V` and `W` for it and how the warning calls it. The
/// class without the field is the one without what is between the `~`.
const FIELDS: [(&str, &str, &str, &str); 37] = [
    (
        "@Component({template: '', ~selector: $~}) export class A {}",
        "'x'",
        "'y'",
        "@Component.selector",
    ),
    (
        "@Component({template: '<a></a>  <b></b>', ~preserveWhitespaces: $~}) export class A {}",
        "true",
        "false",
        "@Component.preserveWhitespaces",
    ),
    (
        "@Component({template: '', ~styles: $~}) export class A {}",
        "'x{y:z}'",
        "'y{y:z}'",
        "@Component.styles",
    ),
    (
        "@Component({template: '<a></a>', ~encapsulation: $~}) export class A {}",
        "ViewEncapsulation.None",
        "ViewEncapsulation.ShadowDom",
        "@Component.encapsulation",
    ),
    (
        "@Component({template: '', ~changeDetection: $~}) export class A {}",
        "ChangeDetectionStrategy.OnPush",
        "ChangeDetectionStrategy.Default",
        "@Component.changeDetection",
    ),
    (
        "@Component({template: '', ~standalone: $~}) export class A {}",
        "true",
        "false",
        "@Component.standalone",
    ),
    (
        "@Component({template: '@defer {<i d></i>}', ~deferredImports: $~}) export class A {}",
        "[Dep]",
        "[]",
        "@Component.deferredImports",
    ),
    ("@Directive({~selector: $~}) export class A {}", "'x'", "'y'", "@Directive.selector"),
    ("@Directive({~standalone: $~}) export class A {}", "true", "false", "@Directive.standalone"),
    ("@Directive({~exportAs: $~}) export class A {}", "'x'", "'y'", "@Directive.exportAs"),
    ("@Directive({~inputs: $~}) export class A {}", "['x']", "['y']", "@Directive.inputs"),
    ("@Directive({~outputs: $~}) export class A {}", "['x']", "['y']", "@Directive.outputs"),
    ("@Directive({~host: $~}) export class A {}", "{x: 'y'}", "{'[y]': 'x'}", "@Directive.host"),
    (
        "@Directive({~hostDirectives: $~}) export class A {}",
        "[Dep]",
        "[]",
        "@Directive.hostDirectives",
    ),
    (
        "@Directive({inputs: [{name: 'x', ~required: $~}]}) export class A {}",
        "true",
        "false",
        "@Directive.inputs",
    ),
    (
        "@Directive({inputs: [{name: 'x', ~alias: $~}]}) export class A {}",
        "'y'",
        "'z'",
        "@Directive.inputs",
    ),
    (
        "@Directive({inputs: [{name: 'x', ~transform: $~}]}) export class A {}",
        "booleanAttribute",
        "numberAttribute",
        "@Directive.inputs",
    ),
    (
        "@Pipe({name: 'x', ~pure: $~}) export class A { transform() {} }",
        "true",
        "false",
        "@Pipe.pure",
    ),
    (
        "@Pipe({name: 'x', ~standalone: $~}) export class A { transform() {} }",
        "true",
        "false",
        "@Pipe.standalone",
    ),
    ("@Directive({}) export class A { @Input(~$~) x: any; }", "'y'", "'z'", "@Input"),
    ("@Directive({}) export class A { @Input({~alias: $~}) x: any; }", "'y'", "'z'", "@Input"),
    (
        "@Directive({}) export class A { @Input({~required: $~}) x: any; }",
        "true",
        "false",
        "@Input",
    ),
    (
        "@Directive({}) export class A { @Input({~transform: $~}) x: any; }",
        "booleanAttribute",
        "numberAttribute",
        "@Input",
    ),
    ("@Directive({}) export class A { @Output(~$~) x: any; }", "'y'", "'z'", "@Output"),
    ("@Directive({}) export class A { ~@HostBinding($)~ x: any; }", "'y'", "'z'", "@HostBinding"),
    (
        "@Directive({}) export class A { ~@HostListener('x', $)~ x() {} }",
        "['y']",
        "[]",
        "@HostListener",
    ),
    (
        "@Directive({}) export class A { @ViewChild('x', {~static: $~}) x: any; }",
        "true",
        "false",
        "@ViewChild options.static",
    ),
    (
        "@Directive({}) export class A { @ContentChild('x', {~static: $~}) x: any; }",
        "true",
        "false",
        "@ContentChild options.static",
    ),
    (
        "@Directive({}) export class A { @ContentChild('x', {~descendants: $~}) x: any; }",
        "true",
        "false",
        "@ContentChild options.descendants",
    ),
    (
        "@Directive({}) export class A { @ContentChildren('x', {~descendants: $~}) x: any; }",
        "true",
        "false",
        "@ContentChildren options.descendants",
    ),
    (
        "@Directive({}) export class A { @ViewChildren('x', {~emitDistinctChangesOnly: $~}) x: any; }",
        "true",
        "false",
        "@ViewChildren options.emitDistinctChangesOnly",
    ),
    (
        "@Directive({}) export class A { ~@ViewChild($)~ x: any; }",
        "'y'",
        "'z'",
        "@ViewChild predicate",
    ),
    (
        "@Directive({}) export class A { ~@ContentChildren(['x', $])~ x: any; }",
        "'y'",
        "'z'",
        "@ContentChildren predicate",
    ),
    (
        "@Directive({queries: {~x: new ViewChild($)~}}) export class A {}",
        "'y'",
        "'z'",
        "@ViewChild predicate",
    ),
    (
        "@Directive({queries: {x: new ViewChild('x', {~static: $~})}}) export class A {}",
        "true",
        "false",
        "@ViewChild options.static",
    ),
    (
        "@Component({template: ''}) export class A { ~@HostBinding($)~ x: any; }",
        "'y'",
        "'z'",
        "@HostBinding",
    ),
    (
        "@Component({template: '', inputs: [{name: 'x', ~required: $~}]}) export class A {}",
        "true",
        "false",
        "@Directive.inputs",
    ),
];

/// The code of the definitions in the class, without `ɵsetClassMetadata`, which has the decorators
/// as they are written.
fn definitions(result: &TransformResult) -> &str {
    let class = result.code.split_once("export class A {").expect("the class").1;
    class.split_once("\n}\n").expect("its end").0.trim_start()
}

/// Another script can declare the name with any value (`declare const EXTRA: false`): ngtsc knows
/// it, and here nothing that is computed from it is known. The field is left out, with a warning.
#[test]
fn what_is_computed_from_a_name_of_another_script_is_left_out() {
    let core = "import {ChangeDetectionStrategy, ContentChild, ContentChildren, Output, \
                ViewChildren, ViewEncapsulation, booleanAttribute, numberAttribute} from \
                '@angular/core';\n\
                function pick(c: any, a: any, b: any) { return c ? a : b; }\n";
    let compile = |consts: &str, class: &str, options: &TransformOptions| {
        let helpers = "export function choose(a: any, b: any) { return EXTRA ? a : b; }\n\
                       export const extra = !EXTRA;\n";
        let source = format!("{core}import {{choose, extra}} from './helpers';\n{consts}{class}\n");
        transform(&[("dep.ts", DEP), ("helpers.ts", helpers)], &source, options)
    };
    let mut wrong = Vec::new();
    for (class, v, w, field) in FIELDS {
        let [before, written, after] = class.split('~').collect::<Vec<_>>()[..] else {
            panic!("{class}");
        };
        let with = |value: &str| format!("{before}{}{after}", written.replace('$', value));
        let without = format!("{before}{after}");
        for options in modes() {
            let expected = compile("", &without, &options);
            assert!(!expected.has_errors(), "{without}{:?}", expected.diagnostics);
            let expected = definitions(&expected).to_string();
            for expression in EXPRESSIONS {
                // See `a_member_of_a_name_of_another_script_is_what_a_query_looks_for`.
                let is_member = matches!(expression, "EXTRA.x" | "EXTRA['x']");
                if is_member && (class.contains("@ViewChild($)") || class.contains("ViewChild($)~"))
                {
                    continue;
                }
                let value = expression.replace('V', v).replace('W', w);
                for (consts, class) in [
                    (String::new(), with(&value)),
                    (format!("const VALUE = {value};\n"), with("VALUE")),
                ] {
                    let result = compile(&consts, &class, &options);
                    let found: Vec<_> = result
                        .diagnostics
                        .iter()
                        .map(|d| (d.severity, d.message.to_string()))
                        .collect();
                    let message = format!(
                        "{field} depends on 'EXTRA', which is declared outside of the file."
                    );
                    if found != [(Severity::Warning, message)] || definitions(&result) != expected {
                        wrong.push(format!("{consts}{class}\n{found:?}\n{}", definitions(&result)));
                    }
                }
            }
            // What another file gives a query can be a class, which is written as it is.
            if field.ends_with(" predicate") {
                continue;
            }
            // The same for what another file computes from one.
            for value in [format!("choose({v}, {w})"), format!("(extra ? {v} : {w})")] {
                let class = with(&value);
                let result = compile("", &class, &options);
                let severities: Vec<_> = result.diagnostics.iter().map(|d| d.severity).collect();
                if severities != [Severity::Warning] || definitions(&result) != expected {
                    let found = &result.diagnostics;
                    wrong.push(format!("{class}\n{found:?}\n{}", definitions(&result)));
                }
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n\n"));
}

/// A query for a member of such a name looks for the class that it is: ngtsc has no string for a
/// member, and writes it as it writes the name.
#[test]
fn a_member_of_a_name_of_another_script_is_what_a_query_looks_for() {
    let members = [
        "EXTRA.X",
        "EXTRA.a.b.X",
        "EXTRA[\"X\"]",
        "EXTRA[0].X",
        "window.EXTRA.X",
        "globalThis.EXTRA",
    ];
    for field in [
        "@Directive({}) export class A { @ViewChild($) x: any; }",
        "@Directive({}) export class A { @ContentChildren(forwardRef(() => $)) x: any; }",
        "@Directive({queries: {x: new ViewChild($)}}) export class A {}",
        "@Component({template: '', queries: {x: new ViewChild($, {static: true})}}) export class A {}",
    ] {
        let imports = "import {Component, ContentChildren, Directive, ViewChild, forwardRef} from \
                       '@angular/core';\n";
        for options in modes() {
            let compile = |before: &str, value: &str| {
                let source = format!("{imports}{before}{}\n", field.replace('$', value));
                let result = transform(&[], &source, &options);
                assert!(result.diagnostics.is_empty(), "{source}{:?}", result.diagnostics);
                // Long lines are broken.
                definitions(&result).split_whitespace().collect::<String>()
            };
            let of_name = compile("", "EXTRA");
            assert!(of_name.contains("EXTRA"), "{of_name}");
            for member in members {
                assert_eq!(compile("", member), of_name.replace("EXTRA", member), "{field}");
                // A name of this file for the member is another reference to it.
                let of_name = of_name.replace("EXTRA", "Named");
                assert_eq!(compile(&format!("const Named = {member};\n"), "Named"), of_name);
            }
            let of_name = of_name.replace("EXTRA", "Named");
            for alias in [
                "import Named = EXTRA.a.X;\n",
                "import Other = EXTRA.a;\nimport Named = Other.X;\n",
                "const {X: Named} = EXTRA;\n",
            ] {
                assert_eq!(compile(alias, "Named"), of_name, "{alias}");
            }
        }
    }
}

/// The name in a `forwardRef` is what isn't known, and not what the function of `@angular/core`
/// gives, whose types can be read.
#[test]
fn a_name_of_another_script_in_a_forward_ref_is_no_error() {
    let core = "export declare function forwardRef(forwardRefFn: () => any): any;\n";
    let more = "export declare function given(): any;\n";
    let files = [
        ("dep.ts", DEP),
        ("node_modules/@angular/core/index.d.ts", core),
        ("node_modules/more/index.d.ts", more),
    ];
    for (entry, is_error) in [
        ("EXTRA", false),
        ("forwardRef(() => EXTRA)", false),
        ("forwardRef(() => [EXTRA])", false),
        ("forwardRef(() => EXTRA.member)", false),
        ("given()", true),
        ("forwardRef(() => given())", true),
    ] {
        for class in [
            "@Component({template: '', imports: [$]}) export class A {}",
            "@NgModule({imports: [$]}) export class A {}",
            "@NgModule({exports: [$]}) export class A {}",
        ] {
            let class = class.replace('$', entry);
            let source = format!("import {{given}} from 'more';\n{ANGULAR}{class}\n");
            for options in modes() {
                let result = transform(&files, &source, &options);
                let is_found = result.diagnostics.iter().any(|d| d.severity == Severity::Error);
                assert_eq!(is_found, is_error, "{class}: {:?}", result.diagnostics);
            }
        }
    }
}

/// Without its template ngtsc has no component.
#[test]
fn a_template_of_a_condition_is_a_warning() {
    for (class, field, message) in [
        (
            "@Component({templateUrl: `${EXTRA ? null : './a.'}html`}) export class A {}",
            "@Component.templateUrl",
            "Could not find template file 'nullhtml'.",
        ),
        (
            "@Component({template: EXTRA ? '</i>' : ''}) export class A {}",
            "@Component.template",
            "Unexpected closing tag \"i\"",
        ),
        (
            "@Directive({selector: EXTRA ? '' : 'a'}) export class A {}",
            "@Directive.selector",
            "Directive A has no selector",
        ),
    ] {
        let warning = format!("{field} depends on 'EXTRA', which is declared outside of the file.");
        for options in modes() {
            let files = [("dep.ts", DEP), ("a.html", "")];
            let certain = class.replace("EXTRA", "ON");
            for (class, severity, message) in
                [(class, Severity::Warning, &*warning), (&certain, Severity::Error, message)]
            {
                let result = transform(&files, &format!("{class}\n"), &options);
                let found: Vec<_> =
                    result.diagnostics.iter().map(|d| (d.severity, &d.message)).collect();
                assert!(
                    matches!(&found[..], [(found, text)]
                        if *found == severity && text.contains(message)),
                    "{class}: {found:?}"
                );
                if severity == Severity::Warning {
                    let help = result.diagnostics[0].help.as_deref().unwrap();
                    let is_compiled = help == "The class is compiled as if it was not there.";
                    assert!(is_compiled || help == "The class is not compiled.", "{class}: {help}");
                    assert_eq!(result.code.contains("ɵfac"), is_compiled, "{class}");
                }
            }
        }
    }
}

/// Whether a class is standalone, its selector, inputs and outputs can depend on such a name too.
/// What another class does with them is no error then.
#[test]
fn a_class_with_a_condition_is_no_error_elsewhere() {
    let extra = "import {Directive, Input, Output} from '@angular/core';\n";
    for (declared, used) in [
        (
            "@Directive({selector: '[u]', standalone: !EXTRA}) export class Used {}",
            "@Component({template: '', imports: [Used]}) export class A {}",
        ),
        (
            "@Directive({selector: '[u]', standalone: EXTRA ? true : false}) export class Used {}",
            "@NgModule({declarations: [Used]}) export class A {}",
        ),
        (
            "@Directive({selector: '[u]', standalone: !EXTRA}) export class Used {}",
            "@Directive({hostDirectives: [Used]}) export class A {}",
        ),
        (
            "@Directive({inputs: [EXTRA ? 'x' : 'y']}) export class Used { x: any; y: any; }",
            "@Directive({hostDirectives: [{directive: Used, inputs: ['y']}]}) export class A {}",
        ),
        (
            "@Directive({}) export class Used { @Output(EXTRA ? 'x' : 'y') a: any; }",
            "@Directive({hostDirectives: [{directive: Used, outputs: ['y']}]}) export class A {}",
        ),
        (
            "@Directive({}) export class Used { @Input({required: EXTRA ? true : false}) a: any; }",
            "@Directive({hostDirectives: [Used]}) export class A {}",
        ),
        (
            "@Directive({selector: EXTRA ? '[u]' : '[v]'}) export class Used {}",
            "@Component({template: '<i u></i>@defer {<i v></i>}', deferredImports: [Used]}) \
             export class A {}",
        ),
        (
            "",
            "@Directive({}) export class A { @Input(EXTRA ? 'x' : 'y') a: any; @Input('x') b: any; }",
        ),
        (
            "",
            "@Component({selector: 'a', template: '', encapsulation: EXTRA ? \
             ViewEncapsulation.ShadowDom : ViewEncapsulation.None}) export class A {}",
        ),
        ("", "@Component({template: '', standalone: !EXTRA, imports: [Dep]}) export class A {}"),
    ] {
        let core = "import {Output, ViewEncapsulation} from '@angular/core';\n";
        let used_here = format!("{core}{declared}\n{used}\n");
        let imported = format!("{core}import {{Used}} from './used';\n{used}\n");
        let declared = format!("{extra}{declared}\n");
        for options in modes() {
            let version = Some(AngularVersion::new(21, 2, 0));
            let options = TransformOptions { angular_version: version, ..options };
            for source in [&used_here, &imported] {
                let result =
                    transform(&[("dep.ts", DEP), ("used.ts", &declared)], source, &options);
                assert!(!result.has_errors(), "{source}{:?}", result.diagnostics);
            }
        }
    }
}

/// Whether an import of `deferredImports` is used elsewhere in the file depends on the templates of
/// its components, and on the selector of the class.
#[test]
fn an_import_that_another_component_may_defer_is_no_error() {
    let in_use = "This import contains symbols that are used both inside and outside of";
    for (selector, other, is_error) in [
        ("'[u]'", "template: '<i u></i>', imports: [Used]", true),
        ("'[u]'", "template: '@defer {<i u></i>}', imports: [Used]", false),
        ("'[u]'", "template: EXTRA ? '<i u></i>' : '@defer {<i u></i>}', imports: [Used]", false),
        ("'[u]'", "template: '@defer {<i u></i>}', standalone: !EXTRA, imports: [Used]", false),
        ("'[u]'", "template: '', standalone: !EXTRA, deferredImports: [Used]", false),
        ("EXTRA ? '[v]' : '[u]'", "template: '<i u></i>', imports: [Used]", true),
        ("EXTRA ? '[v]' : '[u]'", "template: '@defer {<i u></i>}', imports: [Used]", false),
    ] {
        let used = format!(
            "import {{Directive}} from '@angular/core';\n\
             @Directive({{selector: {selector}}}) export class Used {{}}\n"
        );
        let source = format!(
            "import {{Used}} from './used';\n\
             @Component({{{other}}}) export class Other {{}}\n\
             @Component({{template: '@defer {{<i u></i>}}', deferredImports: [Used]}}) \
             export class A {{}}\n"
        );
        for options in modes() {
            let version = Some(AngularVersion::new(21, 2, 0));
            let options = TransformOptions { angular_version: version, ..options };
            for reads_files in [true, false] {
                let options =
                    TransformOptions { resolve_imported_values: reads_files, ..options.clone() };
                let result = transform(&[("dep.ts", DEP), ("used.ts", &used)], &source, &options);
                let errors = result.diagnostics.iter().filter(|d| d.severity == Severity::Error);
                let found: Vec<_> = errors.map(|d| d.message.starts_with(in_use)).collect();
                let expected = if is_error { &[true][..] } else { &[] };
                assert_eq!(found, expected, "{source}{:?}", result.diagnostics);
            }
        }
    }
}

/// The same for what `@defer (name x)` needs of `deferredImports`, and for the type of that field.
#[test]
fn deferred_blocks_of_a_condition_are_no_error() {
    for (component, message) in [
        (
            "{template: EXTRA ? '@defer (name b) {}' : ''}",
            "The 'name' parameter can only be used when '@Component.deferredImports' is defined.",
        ),
        (
            "{template: EXTRA ? '@defer {}' : '', deferredImports: {b: [Dep]}}",
            "@defer block must specify a 'name' parameter",
        ),
        (
            "{template: EXTRA ? '@defer (name c) {}' : '', deferredImports: {b: [Dep]}}",
            "The 'name' parameter references block 'c' which is missing from",
        ),
        (
            "{template: '', deferredImports: EXTRA ? [Dep] : {b: [Dep]}}",
            "'deferredImports' must be an object mapping block names to dependency arrays.",
        ),
    ] {
        for options in modes() {
            let version = Some(AngularVersion::new(22, 3, 4));
            let options = TransformOptions { angular_version: version, ..options };
            let certain = component.replace("EXTRA", "ON");
            let field = if component.contains("deferredImports: EXTRA") {
                "deferredImports"
            } else {
                "template"
            };
            let warning = format!(
                "@Component.{field} depends on 'EXTRA', which is declared outside of the file."
            );
            for (component, severity, message) in
                [(component, Severity::Warning, &*warning), (&certain, Severity::Error, message)]
            {
                let source = format!(
                    "import {{Dep as First}} from './more';\n\
                     @Component({}) export class A {{}}\n",
                    component.replace("Dep", "First")
                );
                let result = transform(&[("dep.ts", DEP), ("more.ts", DEP)], &source, &options);
                let found: Vec<_> =
                    result.diagnostics.iter().map(|d| (d.severity, &d.message)).collect();
                assert!(
                    matches!(&found[..], [(found, text)]
                        if *found == severity && text.starts_with(message)),
                    "{source}{found:?}"
                );
            }
        }
    }
}

/// What is wrong whatever the name stands for is an error still.
#[test]
fn an_error_next_to_a_condition_is_an_error() {
    let error = |code, message| (Severity::Error, code, message);
    let left_out = |message| (Severity::Warning, "", message);
    let not_standalone = error("NG2014", "Host directive Used must be standalone");
    let unread_hosts =
        "@Directive.hostDirectives depends on 'EXTRA', which is declared outside of the file.";
    let no_input = "Directive Used does not have an input with a public name of y.";
    for (used, class, expected) in [
        (
            "@Directive({standalone: false}) export class Used { x: any; }",
            "@Directive({hostDirectives: [Used, ...(EXTRA ? [Dep] : [])]}) export class A {}",
            &[not_standalone, left_out(unread_hosts)][..],
        ),
        (
            "@Directive({standalone: false}) export class Used { x: any; }",
            "@Directive({hostDirectives: EXTRA ? [Used] : []}) export class A {}",
            &[left_out(unread_hosts)],
        ),
        (
            "@Directive({}) export class Used { x: any; }",
            "@Directive({hostDirectives: [{directive: Used, inputs: ['y']}, \
             ...(EXTRA ? [Dep] : [])]}) export class A {}",
            &[error("NG2017", no_input), left_out(unread_hosts)],
        ),
        (
            "@Directive({}) export class Used { x: any; }",
            "@Directive({hostDirectives: [{directive: Used, inputs: [EXTRA ? 'y' : 'x']}]}) \
             export class A {}",
            &[left_out(
                "@Directive.hostDirectives.Used.input depends on 'EXTRA', which is declared \
                 outside of the file.",
            )],
        ),
        (
            "@Component({template: '', standalone: EXTRA ? true : false}) export class Used {}",
            "@Directive({hostDirectives: [Used]}) export class A {}",
            &[
                error("NG2015", "Host directive Used cannot be a component"),
                left_out(
                    "@Component.standalone depends on 'EXTRA', which is declared outside of the \
                     file.",
                ),
            ],
        ),
        (
            "@Directive({standalone: false}) export class Used { x: any; }",
            "@Component({template: '', imports: EXTRA ? [Dep] : [], standalone: false}) \
             export class A {}",
            &[error("NG2010", "'imports' is only valid on a component that is standalone.")],
        ),
    ] {
        for options in modes() {
            let result = transform(&[("dep.ts", DEP)], &format!("{used}\n{class}\n"), &options);
            let found: Vec<_> = result
                .diagnostics
                .iter()
                .map(|d| (d.severity, d.code.number.as_deref().unwrap_or(""), d.message.as_ref()))
                .collect();
            assert_eq!(found, expected, "{class}");
        }
    }
}

/// The classes of `deferredImports` that don't depend on the name are loaded.
#[test]
fn deferred_classes_next_to_a_condition_are_known() {
    let load = |class: &str| format!("()=>[import(\"./dep\").then((m)=>m.{class})]");
    for (listed, loaded) in [
        ("EXTRA && [First, Other]", None),
        ("[...(EXTRA ? [Other] : [])]", None),
        ("[EXTRA && First]", None),
        ("[First, ...(EXTRA ? [Other] : [])]", Some(load("Dep"))),
        ("[EXTRA ? Other : [], First]", Some(load("Dep"))),
    ] {
        let source = format!(
            "import {{Dep as First}} from './dep';\n\
             @Component({{template: '@defer {{<i d></i>}}', deferredImports: {listed}}}) \
             export class A {{}}"
        );
        let options = TransformOptions {
            angular_version: Some(AngularVersion::new(21, 2, 0)),
            ..modes()[0].clone()
        };
        let result = transform(&[("dep.ts", DEP)], &source, &options);
        let found: Vec<_> =
            result.diagnostics.iter().map(|d| (d.severity, d.message.as_ref())).collect();
        let message = "@Component.deferredImports depends on 'EXTRA', which is declared outside \
                       of the file.";
        assert_eq!(found, [(Severity::Warning, message)], "{source}");
        let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
        match loaded {
            Some(loaded) => assert!(code.contains(&loaded), "{loaded}\n{code}"),
            None => assert!(!code.contains("DepsFn"), "{code}"),
        }
    }
}

/// For a class in `deferredImports` that isn't standalone ngtsc has an error. One that a name of
/// another script decides is loaded.
#[test]
fn a_deferred_class_with_a_condition_is_loaded() {
    let options = TransformOptions {
        angular_version: Some(AngularVersion::new(21, 2, 0)),
        ..modes()[0].clone()
    };
    for standalone in ["true", "FLAG", "(FLAG ? true : false) || true", "!FLAG"] {
        let source = format!(
            "@Directive({{selector: '[d]', standalone: {standalone}}}) export class D {{}}
@Component({{template: '@defer {{<i d></i>}}', deferredImports: [D]}}) export class A {{}}
"
        );
        let result = transform(&[], &source, &options);
        assert!(!result.has_errors(), "{source}: {:?}", result.diagnostics);
        let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(code.contains("DepsFn=()=>[D];"), "{code}");
    }
}

/// A name that this file doesn't declare can be a variable of another script, with any value.
#[test]
fn a_name_of_another_script_is_no_error() {
    for (class, field) in [
        ("@Component({selector: 'a', template: '', imports: EXPR}) export class A {}", None),
        ("@NgModule({imports: EXPR, declarations: EXPR, schemas: EXPR}) export class A {}", None),
        (
            "@Directive({selector: 'a', hostDirectives: EXPR}) export class A {}",
            Some("@Directive.hostDirectives"),
        ),
        ("@Directive({selector: 'a', inputs: EXPR}) export class A {}", Some("@Directive.inputs")),
        (
            "@Directive({selector: 'a', outputs: EXPR}) export class A {}",
            Some("@Directive.outputs"),
        ),
        ("@Directive({selector: 'a', host: {...EXPR}}) export class A {}", Some("@Directive.host")),
        ("@Directive({selector: `${EXPR}`}) export class A {}", Some("@Directive.selector")),
        ("@Component({template: EXPR.t}) export class A {}", Some("@Component.template")),
        (
            "@Component({template: '', styles: [EXPR()]}) export class A {}",
            Some("@Component.styles"),
        ),
        (
            "@Component({template: '', encapsulation: EXPR.x}) export class A {}",
            Some("@Component.encapsulation"),
        ),
        ("@Pipe({name: EXPR + 'x'}) export class A { transform() {} }", Some("@Pipe.name")),
        ("@Directive({}) export class A { @Input(EXPR) a: any; }", Some("@Input")),
        ("@Directive({}) export class A { @HostBinding(EXPR.x) a: any; }", Some("@HostBinding")),
        ("@Directive({}) export class A { @HostListener(EXPR()) a() {} }", Some("@HostListener")),
    ] {
        let source = format!("{}\n", class.replace("EXPR", "EXTRA"));
        for options in modes() {
            let result = transform(&[("dep.ts", DEP)], &source, &options);
            // A partial declaration tells what a class is.
            let found = result.diagnostics.iter().map(|d| (d.severity, d.message.to_string()));
            let found: Vec<_> = found
                .filter(|(severity, message)| {
                    options.compilation_mode == CompilationMode::Full
                        || *severity == Severity::Error
                        || !message.starts_with("Could not read what ")
                })
                .collect();
            let expected = field.map(|field| {
                let message =
                    format!("{field} depends on 'EXTRA', which is declared outside of the file.");
                (Severity::Warning, message)
            });
            assert_eq!(found, Vec::from_iter(expected), "{source}");
        }
    }
}

/// Without a resolver only the class with a name of another file has an error, and it is a
/// directive for the others, as for ngtsc.
#[test]
fn a_class_that_needs_other_files_is_a_directive() {
    let options = TransformOptions {
        angular_version: Some(AngularVersion::new(21, 2, 0)),
        ..Default::default()
    };
    for (field, member) in [
        ("inputs: [NAME]", "x: any;"),
        ("outputs: NAMES", "x: any; y: any;"),
        ("host: {[NAME]: 'x'}", ""),
        ("", "@Input({alias: NAME}) x: any;"),
        ("", "@HostBinding(NAME) x: any;"),
    ] {
        let source = format!(
            "@Directive({{selector: '[u]', {field}}}) export class U {{ {member} }}
@Directive({{selector: '[v]', hostDirectives: [U]}}) export class V {{}}
@Component({{selector: 'c', template: '@defer {{<i u></i>}}', deferredImports: [U]}})
export class C {{}}
@Component({{selector: 'e', template: '<i u></i>', imports: [U]}}) export class E {{}}
@NgModule({{imports: [U], exports: [U]}}) export class M {{}}
"
        );
        let result = transform(&[("dep.ts", DEP)], &source, &options);
        let found: Vec<_> = result.diagnostics.iter().map(|d| d.message.to_string()).collect();
        assert!(
            matches!(&found[..], [only] if only.ends_with("only with `resolveImportedValues`.")),
            "{source}{found:#?}"
        );
    }
    let source = "@Directive({selector: 1 as any}) export class U {}
@Directive({selector: '[v]', hostDirectives: [U]}) export class V {}
";
    let result = transform(&[("dep.ts", DEP)], source, &options);
    let found = result.diagnostics.iter().map(|d| d.message.to_string()).collect::<Vec<_>>();
    let of_ngtsc = [
        "selector must be a string Value is of type 'number'.",
        "U must be a standalone directive to be used as a host directive",
    ];
    assert_eq!(found, of_ngtsc);
}

/// The same for a class with an error that the value of a name of another script decides. ngtsc
/// compiles all of it with `declare const FLAG: false`.
#[test]
fn a_class_with_an_error_of_a_condition_is_a_directive() {
    for field in [
        "host: {'(click)': FLAG ? '1 +' : 'x()'}",
        "host: {'[a]': FLAG ? 'a b' : 'x'}",
        "selector: FLAG ? ':not(:not(a))' : '[u]'",
        "selector: FLAG ? '' : '[u]'",
    ] {
        let source = format!(
            "@Directive({{{field}}}) export class U {{ x: any; }}
@Directive({{selector: '[v]', hostDirectives: [U]}}) export class V {{}}
@Component({{selector: 'e', template: '<i u></i>', imports: [U]}}) export class E {{}}
@NgModule({{imports: [U], exports: [U]}}) export class M {{}}
"
        );
        for options in modes() {
            let result = transform(&[], &source, &options);
            let errors: Vec<_> = result.diagnostics.iter().map(|d| d.message.to_string()).collect();
            assert!(!result.has_errors(), "{source}{errors:#?}");
            assert_eq!(errors.len(), 1, "{source}{errors:#?}");
        }
    }
}
