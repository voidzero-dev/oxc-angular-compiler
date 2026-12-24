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

/// TypeScript writes `Number`, `String` and `HTMLElement`: here the first two
/// are not known, and the last does not exist on a server.
#[test]
fn a_type_that_is_not_known_is_described_by_its_name() {
    assert_eq!(
        design_types(&["Num", "dep.Alias", "HTMLElement"], STRICT),
        ["Num", "Object", "typeof HTMLElement === \"undefined\" ? Object : HTMLElement"]
    );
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
        code.contains("var __metadata_1 = this && this.__metadata || function(k, v) {"),
        "{code}"
    );
    assert!(code.contains("return Reflect.metadata(k, v);"), "{code}");
    assert!(code.contains("__metadata_1(\"design:paramtypes\", [String])"), "{code}");
}
