//! `emitDecoratorMetadata` in classes lowered for JIT: the `__metadata` calls
//! TypeScript adds to the decorators of a class and its members.
//!
//! The expected code is what ngtsc's JIT transform followed by TypeScript's emit
//! gives (compiler-cli 22.3.4, 21.2.28 and 19.2.17), except where a test says so.
#![cfg(feature = "cross_file_elision")]

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, transform_angular_file};

const DEP: &str = "export class Svc {}
export interface Iface { a: 1 }
export type Alias = string;
export enum Num { A }
export const enum Const { A = 1 }
export declare const enum Ambient { A = 'a' }
export namespace NS { export class Inner {} export interface I { a: 1 } }
export function dec(...args: unknown[]): any { return () => {}; }
";

const LOCAL: &str = "import { Component, HostListener, Injectable, Input } from '@angular/core';
import { Ambient, Const, dec, Iface, Num, NS, Svc } from './dep';
import * as dep from './dep';
import type { Svc as TypeSvc } from './dep';
class Local {}
enum Numbers { A, B = 2 }
enum Strings { A = 'a', B = A }
enum Mixed { A, B = 'b' }
type Text = string | undefined;
type Callback = () => void;
type Create = new () => Local;
type Same = Local;
type Loop = Loop[];
interface Shape { a: 1 }
";

fn transform(source: &str, compiler_options: &str, options: TransformOptions) -> String {
    let dir = tempfile::TempDir::new().unwrap();
    let tsconfig = dir.path().join("tsconfig.json");
    let path = dir.path().join("a.ts");
    std::fs::write(&tsconfig, format!("{{ \"compilerOptions\": {compiler_options} }}")).unwrap();
    std::fs::write(dir.path().join("dep.ts"), DEP).unwrap();
    std::fs::write(&path, source).unwrap();
    let options = TransformOptions {
        import_helpers: Some(true),
        resolve_imported_values: true,
        base_dir: Some(dir.path().to_path_buf()),
        tsconfig_path: Some(tsconfig),
        ..options
    };
    let allocator = Allocator::default();
    let path = path.to_string_lossy();
    let result = transform_angular_file(&allocator, &path, source, Some(&options), None);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    result.code
}

fn jit(source: &str, compiler_options: &str) -> String {
    let options = TransformOptions { jit: true, ..Default::default() };
    transform(source, compiler_options, options)
}

// TypeScript has no `emitDecoratorMetadata` without `experimentalDecorators` (TS5052).
const STRICT: &str =
    "{ \"experimentalDecorators\": true, \"emitDecoratorMetadata\": true, \"strict\": true }";
const LOOSE: &str =
    "{ \"experimentalDecorators\": true, \"emitDecoratorMetadata\": true, \"strict\": false }";

/// The type written for a decorated field of each type.
fn design_types(types: &[&str], compiler_options: &str) -> Vec<String> {
    let fields: String =
        types.iter().enumerate().map(|(i, ty)| format!("  @dec() f{i}: {ty};\n")).collect();
    let source =
        format!("{LOCAL}@Component({{ selector: 'a-a', template: '' }})\nclass A {{\n{fields}}}\n");
    let code = jit(&source, compiler_options);
    code.lines()
        .filter_map(|line| {
            line.trim()
                .trim_start_matches("__decorate([dec(), ")
                .strip_prefix("__metadata(\"design:type\", ")
        })
        .map(|rest| rest[..rest.rfind(')').unwrap()].to_string())
        .map(|text| text.split(")], A.prototype").next().unwrap().to_string())
        .collect()
}

#[test]
fn types_are_described_by_their_runtime_value() {
    let cases = [
        ("void", "void 0"),
        ("null", "void 0"),
        ("any", "Object"),
        ("{ a: 1 }", "Object"),
        ("() => void", "Function"),
        ("new () => Local", "Function"),
        ("readonly string[]", "Array"),
        ("[1, 2]", "Array"),
        ("ReadonlyArray<string>", "Array"),
        ("`a${string}`", "String"),
        ("'a' | 'b'", "String"),
        ("'a' | 1", "Object"),
        ("-1", "Number"),
        ("1n", "BigInt"),
        ("symbol", "Symbol"),
        ("Symbol", "Object"),
        ("true", "Boolean"),
        ("unknown & string", "String"),
        ("string & never", "void 0"),
        ("string extends 'a' ? Local : Local", "Local"),
        ("(Local)", "Local"),
        ("Local | Local", "Local"),
        ("Promise<string>", "Promise"),
        ("Map<string, number>", "Map"),
        ("Partial<Local>", "Object"),
        ("Numbers", "Number"),
        ("Strings", "String"),
        ("Mixed", "Object"),
        ("Text", "Object"),
        ("Callback", "Function"),
        ("Create", "Object"),
        ("Same", "Object"),
        ("Loop", "Array"),
        ("Shape", "Object"),
        ("Svc", "Svc"),
        ("dep.Svc", "dep.Svc"),
        ("NS.Inner", "NS.Inner"),
        ("NS.I", "Object"),
        ("Iface", "Object"),
        ("dep.Iface", "Object"),
        ("Const", "Number"),
        ("Ambient", "String"),
        ("TypeSvc", "Function"),
    ];
    let types = cases.map(|(ty, _)| ty);
    assert_eq!(design_types(&types, STRICT), cases.map(|(_, expected)| expected));
}

#[test]
fn null_and_undefined_count_with_strict_null_checks() {
    let types = ["string | undefined", "Svc | null", "Text", "null | undefined"];
    assert_eq!(design_types(&types, STRICT), ["Object", "Object", "Object", "void 0"]);
    assert_eq!(design_types(&types, LOOSE), ["String", "Svc", "String", "void 0"]);
}

/// TypeScript writes `HTMLElement`, which does not exist on a server.
#[test]
fn a_type_that_is_not_known_is_described_by_its_name() {
    assert_eq!(
        design_types(&["HTMLElement"], STRICT),
        ["typeof HTMLElement === \"undefined\" ? Object : HTMLElement"]
    );
}

/// Types to describe, the declarations of which [`design_types_of`] writes to
/// `types.ts` or the compiled file.
const TYPES: &str = "import { Text as Far } from './far';
import type { Strings as FarStrings } from './far';
export class Svc {}
export type Alias = string;
export type Literal = 'a' | 'b';
export type MixedLiteral = 'a' | 1;
export type Callback = () => void;
export type Callable = { (): void };
export type Create = new () => Svc;
export type SvcAlias = Svc;
export type List = readonly Alias[];
export type Tuple = [string, number];
export type Maybe<T> = T | null;
export type Loop = Loop[];
export type Circle = Circle2; type Circle2 = Circle3; type Circle3 = Circle;
export type Deep = Far;
export type ToEnum = FarStrings;
export type Union = Alias | Far;
export type Optional = string | undefined;
export type Nullish = null | undefined;
export type Branded = string & { readonly brand: 'Id' };
export type BrandedEnum = Num & { b: 1 };
export type Impossible = string & number;
export type Shapes = { a: 1 } & { b: 1 };
export type Callbacks = (() => void) | (() => string);
export type Lists = string[] | number[];
export type Never = never;
type Hidden = number;
export type { Hidden as Shown };
export interface Shape { a: 1 }
export interface Fn { (): void }
export enum Num { A, B = 'x'.length }
export enum Str { A = 'a', B = A }
export enum Mixed { A, B = 'b' }
export namespace NS {
  export type Alias = number;
  export type Outer = Shown2;
  type Shown2 = Alias;
  export enum E { A = 's' }
  export class Inner {}
  export namespace In { export type Alias = boolean }
}
export namespace P.Q { export type R = string }
export type Mixin = InstanceType<typeof Mixin>;
export const Mixin = class {};
export type Both = string;
export const Both = 1;
export { Num as default };
";

/// Types that are merged with a value, and what TypeScript 6.0 writes for them.
const MERGED: [(&str, &str); 28] = [
    ("interface Token { a: 1 } export const Token = new InjectionToken<Token>('t');", "Object"),
    ("interface TypedToken { a: 1 } export const TypedToken: InjectionToken<1> = t;", "Object"),
    ("interface Instance { a: 1 } export const Instance = new Svc();", "Object"),
    ("interface Made { a: 1 } export const Made = mixin(Svc);", "Made"),
    ("interface Proxied { a: 1 } export const Proxied = new Proxy(Svc, {});", "Proxied"),
    ("interface Same { a: 1 } export const Same = Svc;", "Same"),
    ("interface Cls { a: 1 } export const Cls = class {};", "Cls"),
    ("interface Ctor { a: 1 } export const Ctor: new () => Ctor = c;", "Ctor"),
    ("interface Dom { a: 1 } export declare const Dom: { new (): Dom };", "Dom"),
    ("interface Typed { a: 1 } export const Typed: { a: 1 } = { a: 1 };", "Object"),
    ("interface Cast { a: 1 } export const Cast = {} as typeof Svc;", "Cast"),
    ("interface Obj { a: 1 } export const Obj = { a: 1 } as const;", "Object"),
    ("interface Arrow { a: 1 } export const Arrow = () => 1;", "Object"),
    ("interface Key { a: 1 } export const Key = Symbol('key');", "Object"),
    ("interface Func { a: 1 } export function Func() {}", "Object"),
    ("interface Names { a: 1 } export namespace Names { export const a = 1 }", "Object"),
    ("interface Merged { a: 1 } export class Merged {}", "Merged"),
    (
        "const Kind = { A: 'a', B: 'b' } as const; export type Kind = (typeof Kind)[keyof typeof Kind];",
        "String",
    ),
    (
        "const Level = { A: 1, B: -1 }; export type Level = (typeof Level)[keyof typeof Level];",
        "Number",
    ),
    (
        "const Mix = { A: 'a', B: 1 } as const; export type Mix = (typeof Mix)[keyof typeof Mix];",
        "Object",
    ),
    (
        "const Frozen = Object.freeze({ A: 'a' }); export type Frozen = (typeof Frozen)[keyof typeof Frozen];",
        "String",
    ),
    ("const Keys = { A: 'a', 'b-c': 1 }; export type Keys = keyof typeof Keys;", "String"),
    ("const LIST = ['a', `b`] as const; export type Entry = (typeof LIST)[number];", "String"),
    ("const MIXED = ['a', 1] as const; export type MixedEntry = (typeof MIXED)[number];", "Object"),
    ("const Self = { a: 1 }; export type Self = typeof Self;", "Object"),
    ("interface Any { a: 1 } export let Any: any = Svc;", "Object"),
    ("const Store = store(); export type Store = InstanceType<typeof Store>;", "Store"),
    (
        "interface Nested { a: 1 } export namespace Group { export interface Nested {} export const Nested = 1 }",
        "Object",
    ),
];

/// What TypeScript 5.8 and 6.0 write for them, except `Circle`: they report an
/// error for that one.
const DESCRIBED: [(&str, &str); 45] = [
    ("Alias", "String"),
    ("Literal", "String"),
    ("MixedLiteral", "Object"),
    ("Callback", "Function"),
    ("Callable", "Function"),
    ("Create", "Object"),
    ("SvcAlias", "Object"),
    ("List", "Array"),
    ("Tuple", "Array"),
    ("Maybe<string>", "Object"),
    ("Loop", "Array"),
    ("Circle", "Object"),
    ("Deep", "String"),
    ("ToEnum", "String"),
    ("Union", "String"),
    ("Optional", "Object"),
    ("Nullish", "Object"),
    ("Branded", "String"),
    ("BrandedEnum", "Number"),
    ("Impossible", "void 0"),
    ("Shapes", "Object"),
    ("Callbacks", "Object"),
    ("Lists", "Object"),
    ("Never", "void 0"),
    ("Shape", "Object"),
    ("Fn", "Function"),
    ("Num", "Number"),
    ("Num.A", "Number"),
    ("Num | undefined", "Object"),
    ("Str", "String"),
    ("Str.B", "String"),
    ("Mixed", "Object"),
    ("NS.Alias", "Number"),
    ("NS.Outer", "Number"),
    ("NS.E", "String"),
    ("NS.Inner", "NS.Inner"),
    ("NS.In.Alias", "Boolean"),
    ("P.Q.R", "String"),
    ("Mixin", "Mixin"),
    ("Both", "String"),
    ("Alias | 'x'", "String"),
    ("Alias & { a: 1 }", "Object"),
    ("Local", "String"),
    ("LocalUnion", "Number"),
    ("LocalBrand", "String"),
];

/// The type written for a field of each type, in a file with `head`.
fn design_types_of(head: &str, types: &[&str], compiler_options: &str) -> Vec<String> {
    let dir = tempfile::TempDir::new().unwrap();
    let write = |name: &str, text: &str| {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    };
    write("tsconfig.json", &format!("{{ \"compilerOptions\": {compiler_options} }}"));
    write("types.ts", TYPES);
    write("far.ts", "export type Text = string; export enum Strings { A = 'a' }");
    write("barrel.ts", "export * from './types'; export * as types from './types';");
    let package = "node_modules/pkg";
    write(&format!("{package}/package.json"), "{ \"name\": \"pkg\", \"types\": \"./index.d.ts\" }");
    write(&format!("{package}/index.d.ts"), "export * from './types';");
    write(
        &format!("{package}/types.d.ts"),
        "export type Text = string; export declare enum Kind { A = 0 } export declare class Svc {}",
    );
    let fields: String =
        types.iter().enumerate().map(|(i, ty)| format!("  @dec() f{i}: {ty};\n")).collect();
    let source = format!(
        "import {{ Component }} from '@angular/core';\n{head}\ndeclare const dec: any;\n\
         @Component({{ selector: 'a-a', template: '' }})\nclass A {{\n{fields}}}\n"
    );
    let options = TransformOptions {
        jit: true,
        import_helpers: Some(true),
        resolve_imported_values: true,
        tsconfig_path: Some(dir.path().join("tsconfig.json")),
        ..Default::default()
    };
    let path = dir.path().join("a.ts").to_string_lossy().into_owned();
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, &path, &source, Some(&options), None);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let written = result.code.lines().filter_map(|line| {
        let (_, rest) = line.split_once("__metadata(\"design:type\", ")?;
        rest.split(")], A.prototype").next().map(ToString::to_string)
    });
    written.collect()
}

const LOCAL_TYPES: &str = "type Local = Alias;
type LocalUnion = NS.Alias | Num;
type LocalBrand = Branded & { b: 1 };";

fn assert_described(head: &str, prefix: &str) {
    let named = |ty: &str| {
        let is_local = ty.starts_with("Local");
        let head = ty.split(['.', '<', ' ']).next().unwrap();
        let is_name = head.chars().next().is_some_and(|c| c.is_ascii_uppercase());
        if is_local || !is_name { ty.to_string() } else { format!("{prefix}{ty}") }
    };
    let types: Vec<String> = DESCRIBED.iter().map(|(ty, _)| named(ty)).collect();
    let types: Vec<&str> = types.iter().map(String::as_str).collect();
    let written = design_types_of(head, &types, STRICT);
    // How a value that is no class is written, which is the same here.
    let written = written.iter().map(|ty| match ty.split_once(" ? Object : ") {
        Some((test, value)) if test == format!("typeof {value} === \"undefined\"") => value,
        _ => ty,
    });
    let written: Vec<&str> = written.collect();
    let expected: Vec<String> = DESCRIBED
        .iter()
        .map(
            |(ty, expected)| {
                if ty.starts_with(expected) { named(expected) } else { (*expected).to_string() }
            },
        )
        .collect();
    for ((ty, written), expected) in types.iter().zip(&written).zip(&expected) {
        assert_eq!(written, expected, "{ty}");
    }
    assert_eq!(written.len(), types.len());
}

#[test]
fn a_type_merged_with_a_value_is_described_unless_that_is_a_class() {
    let name = |text: &'static str| match text {
        _ if text.contains("LIST") => "Entry",
        _ if text.contains("MIXED") => "MixedEntry",
        _ if text.contains("Group") => "Group.Nested",
        _ => text.split(' ').nth(1).unwrap(),
    };
    let types = MERGED.map(|(text, _)| name(text));
    let declared: String = MERGED.iter().map(|(text, _)| format!("export {text}\n")).collect();
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(dir.path().join("merged.ts"), &declared).unwrap();
    let merged = dir.path().join("merged");
    let merged = merged.to_string_lossy().replace('\\', "/");
    let imports: Vec<&str> = types.iter().map(|ty| ty.split('.').next().unwrap()).collect();
    for head in [format!("import {{ {} }} from '{merged}';", imports.join(", ")), declared] {
        let written = design_types_of(&head, &types, STRICT);
        for ((ty, written), (_, expected)) in types.iter().zip(&written).zip(MERGED) {
            // How a value of this file that may be no class is written.
            let guarded = format!("typeof {ty} === \"undefined\" ? Object : {ty}");
            assert!(
                written == expected || expected == *ty && *written == guarded,
                "{ty}: {written}"
            );
        }
        assert_eq!(written.len(), types.len());
    }
}

#[test]
fn types_of_this_file_are_described_by_their_declarations() {
    let types = TYPES.replace("export { Num as default };\n", "");
    assert_described(&format!("{types}{LOCAL_TYPES}"), "");
}

#[test]
fn types_of_another_file_are_described_by_their_declarations() {
    let names = "Alias, Literal, MixedLiteral, Callback, Callable, Create, SvcAlias, List, Tuple, \
                 Maybe, Loop, Circle, Deep, ToEnum, Union, Optional, Nullish, Branded, BrandedEnum, \
                 Impossible, Shapes, Callbacks, Lists, Never, Shape, Fn, Num, Str, Mixed, NS, P, \
                 Mixin, Both";
    for module in ["types", "barrel"] {
        let head = format!("import {{ {names} }} from './{module}';\n{LOCAL_TYPES}");
        assert_described(&head, "");
        let imports = "import { Alias, Branded, NS, Num } from './types';";
        let head = format!("import * as t from './{module}';\n{imports}\n{LOCAL_TYPES}");
        assert_described(&head, "t.");
    }
    let imports = "import { types } from './barrel';
import { Alias, Branded, NS, Num } from './types';";
    assert_described(&format!("{imports}\n{LOCAL_TYPES}"), "types.");
}

#[test]
fn types_of_other_files_are_described_for_each_kind_of_import() {
    let head = "import type { Num, Alias, Svc } from './types';
import { type Str, Shown } from './types';
import DefaultNum from './types';
import { Kind, Text, Svc as PackageSvc } from 'pkg';";
    let cases = [
        ("Num", "Number"),
        ("Alias", "String"),
        ("Svc", "Function"),
        ("Str", "String"),
        ("Shown", "Number"),
        ("DefaultNum", "Number"),
        ("Kind", "Number"),
        ("Text", "String"),
        ("PackageSvc", "PackageSvc"),
    ];
    let types = cases.map(|(ty, _)| ty);
    assert_eq!(design_types_of(head, &types, STRICT), cases.map(|(_, expected)| expected));
    let head = "import { Nullish, Optional, Num } from './types';";
    let types = ["Nullish", "Optional", "Num | undefined"];
    assert_eq!(design_types_of(head, &types, LOOSE), ["void 0", "String", "Number"]);
}

/// TypeScript writes the names of `Later` and `Inner`, and the file then throws
/// "Cannot access 'Later' before initialization" when it is loaded.
#[test]
fn a_class_declared_later_is_not_read() {
    let code = jit(
        "import { forwardRef, Inject, Injectable } from '@angular/core';
@Injectable() export class A { constructor(@Inject(forwardRef(() => Later)) l: Later, a: A) {} }
export class Later {}
export function f() {
  @Injectable() class B { constructor(a: A, inner: Inner, last: Last) {} }
  class Inner {}
  return B;
}
class Last {}
",
        STRICT,
    );
    assert!(code.contains("__metadata(\"design:paramtypes\", [Object, A])"), "{code}");
    assert!(
        code.contains("__metadata(\"design:paramtypes\", [\n\t\tA,\n\t\tObject,\n\t\tLast\n\t])"),
        "{code}"
    );
}

/// An import runs before all statements of the file, wherever it stands.
#[test]
fn an_import_below_the_class_is_read() {
    let class = "import { Injectable } from '@angular/core';
@Injectable() export class A { constructor(a: TYPE) {} }
";
    for (import, ty) in [
        ("import { Svc } from './dep';", "Svc"),
        ("import { Svc as Service } from './dep';", "Service"),
        ("import Svc from './dep';", "Svc"),
        ("import * as dep from './dep';", "dep.Svc"),
        ("import { Later } from './not-there';", "Later"),
    ] {
        let class = class.replace("TYPE", ty);
        let types = |source: &str| {
            let code = jit(source, STRICT);
            let (_, types) = code.split_once("__metadata(\"design:paramtypes\", ").unwrap();
            types.split_once(")]").unwrap().0.to_string()
        };
        let below = types(&format!("{class}{import}\n"));
        assert_eq!(below, types(&format!("{import}\n{class}")), "{import}");
        assert!(below.contains(ty), "{import}: {below}");
    }
}

/// The caller compiles the file again when a type it describes changes.
#[test]
fn the_files_of_the_types_are_dependencies() {
    let dir = tempfile::TempDir::new().unwrap();
    let tsconfig = dir.path().join("tsconfig.json");
    std::fs::write(&tsconfig, format!("{{ \"compilerOptions\": {STRICT} }}")).unwrap();
    std::fs::write(dir.path().join("dep.ts"), DEP).unwrap();
    std::fs::write(dir.path().join("types.ts"), "export * from './dep';").unwrap();
    let source = "import { Injectable } from '@angular/core';
import { dec, Iface } from './types';
@Injectable() export class A { @dec() a: Iface; }
";
    let options = TransformOptions {
        jit: true,
        resolve_imported_values: true,
        tsconfig_path: Some(tsconfig),
        ..Default::default()
    };
    let path = dir.path().join("a.ts").to_string_lossy().into_owned();
    let allocator = Allocator::default();
    let mut read =
        transform_angular_file(&allocator, &path, source, Some(&options), None).dependencies;
    read.sort();
    let names: Vec<_> = read.iter().filter_map(|file| file.rsplit(['/', '\\']).next()).collect();
    assert_eq!(names, ["dep.ts", "types.ts"]);
}

const MEMBERS: &str = "  @dec() untyped = 1;
  @dec() method(a: string, b, ...rest: Svc[]): number { return 1; }
  @dec() async wait() {}
  @dec() async *each() {}
  parameter(@dec() a: Date) {}
  @dec() static fixed() {}
  @dec() get pair() { return ''; }
  set pair(value: number) {}
  @Input() input: Svc;
  @Input() @dec() both: Svc;
  @HostListener('click') onClick(a: Svc) {}
  constructor(a: Svc, @dec() b: Iface, private c?: string) {}
}
";

fn decorate_calls(code: &str) -> Vec<String> {
    let start = code.find("__decorate([").unwrap();
    let code = code[start..].split_whitespace().collect::<Vec<_>>().join(" ");
    let code = code.replace("[ ", "[").replace(" ]", "]");
    code.split_inclusive(';')
        .filter(|statement| statement.contains("__decorate(["))
        .map(|statement| statement.trim().to_string())
        .collect()
}

#[test]
fn members_and_classes_get_metadata() {
    let source = format!(
        "{LOCAL}@Component({{ selector: 'a-a', template: '' }})\nclass A {{\n{MEMBERS}
@Injectable() class NoCtor {{}}
@Injectable() class Empty {{ constructor() {{}} }}
class Plain {{ @dec() a: Svc; constructor(b: Svc) {{}} }}
"
    );
    let method = |params: &str, returned: &str| {
        format!(
            "__metadata(\"design:type\", Function), __metadata(\"design:paramtypes\", [{params}]), \
             __metadata(\"design:returntype\", {returned})"
        )
    };
    assert_eq!(
        decorate_calls(&jit(&source, STRICT)),
        [
            "__decorate([dec(), __metadata(\"design:type\", Object)], A.prototype, \"untyped\", void 0);",
            &format!(
                "__decorate([dec(), {}], A.prototype, \"method\", null);",
                method("String, Object, Svc", "Number")
            ),
            &format!(
                "__decorate([dec(), {}], A.prototype, \"wait\", null);",
                method("", "Promise")
            ),
            &format!("__decorate([dec(), {}], A.prototype, \"each\", null);", method("", "void 0")),
            &format!(
                "__decorate([__param(0, dec()), {}], A.prototype, \"parameter\", null);",
                method("Date", "void 0")
            ),
            "__decorate([dec(), __metadata(\"design:type\", Number), \
             __metadata(\"design:paramtypes\", [Number])], A.prototype, \"pair\", null);",
            "__decorate([dec(), __metadata(\"design:type\", Svc)], A.prototype, \"both\", void 0);",
            &format!("__decorate([dec(), {}], A, \"fixed\", null);", method("", "void 0")),
            "A = __decorate([Component({ selector: \"a-a\", template: \"\" }), __param(1, dec()), \
             __metadata(\"design:paramtypes\", [Svc, Object, String])], A);",
            "NoCtor = __decorate([Injectable()], NoCtor);",
            "Empty = __decorate([Injectable(), __metadata(\"design:paramtypes\", [])], Empty);",
            "class Plain { constructor(b) {} } \
             __decorate([dec(), __metadata(\"design:type\", Svc)], Plain.prototype, \"a\", void 0);",
        ]
    );
}

#[test]
fn a_jit_component_in_an_aot_file_gets_metadata() {
    let source = format!(
        "{LOCAL}@Component({{ selector: 'a-a', template: '', jit: true }})\nclass A {{\n{MEMBERS}"
    );
    let aot = transform(&source, STRICT, TransformOptions::default());
    let expected = decorate_calls(&jit(&source, STRICT));
    let normalized = |calls: Vec<String>| -> Vec<String> {
        calls.into_iter().map(|call| call.replace('\'', "\"").replace(' ', "")).collect()
    };
    assert_eq!(normalized(decorate_calls(&aot)), normalized(expected));
    assert!(aot.contains("import { __decorate, __param, __metadata } from \"tslib\";"), "{aot}");
}

#[test]
fn without_the_option_there_is_no_metadata() {
    let source = format!("{LOCAL}@Component({{ template: '' }})\nclass A {{\n{MEMBERS}");
    for options in [
        "{ \"experimentalDecorators\": true }",
        "{ \"experimentalDecorators\": true, \"emitDecoratorMetadata\": false }",
    ] {
        let code = jit(&source, options);
        assert!(!code.contains("__metadata"), "{code}");
        assert!(code.contains("__decorate([dec()], A.prototype, \"untyped\", void 0)"), "{code}");
    }
}

/// Like the other helpers, it gets a name the file doesn't use.
#[test]
fn the_helper_is_declared_without_import_helpers() {
    let source = "import { Injectable } from '@angular/core';
@Injectable() export class A { constructor(a: string) {} }
const __metadata = 1;
";
    let dir = tempfile::TempDir::new().unwrap();
    let tsconfig = dir.path().join("tsconfig.json");
    std::fs::write(&tsconfig, format!("{{ \"compilerOptions\": {STRICT} }}")).unwrap();
    let options = TransformOptions {
        jit: true,
        resolve_imported_values: true,
        tsconfig_path: Some(tsconfig),
        ..Default::default()
    };
    let path = dir.path().join("a.ts").to_string_lossy().into_owned();
    let allocator = Allocator::default();
    let code = transform_angular_file(&allocator, &path, source, Some(&options), None).code;
    assert!(
        code.contains("var __metadata_1 = (this && this.__metadata) || function (k, v) {"),
        "{code}"
    );
    assert!(code.contains("return Reflect.metadata(k, v);"), "{code}");
    assert!(code.contains("__metadata_1(\"design:paramtypes\", [String])"), "{code}");
}
