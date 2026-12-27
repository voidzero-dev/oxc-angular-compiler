//! What oxc learns from other files with `resolve_imported_values` (and
//! `tsconfig_path`), where ngtsc's type checker sees the whole program.
//! Each expectation was checked against @angular/compiler-cli 22.3.0 (full,
//! partial, and the JIT `constructorParametersDownlevelTransform`, TypeScript
//! 6.0.3, no `isolatedModules`).
//!
//! 1. A constructor parameter typed by an interface or type alias imported
//!    with a plain `import`: `type: undefined` in the class metadata and in
//!    JIT `ctorParameters`, no DI token (`ɵɵinvalidFactory`, NG2003 "This type
//!    does not have a value"), and the import goes.
//! 2. A read of another file's `const enum` is inlined (`5 /* D.X */`), and
//!    its import goes when nothing else uses it. An ambient one (`declare
//!    const enum`, or one in a `.d.ts` file) has no runtime `D` at all. In
//!    JIT output, the file's own qualified reads (`NS.E.K`, a `declare
//!    global` one) are inlined too (AOT: `ambient_const_enum_reads_test.rs`).
//! 3. `Iterator` has a value under the `es2025` and `esnext` libs (also
//!    `esnext.iterator`): read from the tsconfig's `lib` and `target`, only
//!    with `resolve_imported_values` (or `cross_file_elision`).
//!
//! Without the options, the output stays as before.

#![cfg(feature = "cross_file_elision")]

use std::collections::HashMap;

use oxc_allocator::Allocator;
use oxc_angular_compiler::parser::{DepthLimits, with_depth_limits};
use oxc_angular_compiler::{CompilationMode, ModuleCache, TransformOptions, TransformResult};
use tempfile::TempDir;

const MODES: [CompilationMode; 2] = [CompilationMode::Full, CompilationMode::Partial];

fn write(dir: &TempDir, name: &str, content: &str) -> String {
    let path = dir.path().join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, content).unwrap();
    path.to_string_lossy().into_owned()
}

/// Write `files` to a new directory and compile its `a.ts`.
fn transform(files: &[(&str, &str)], options: &TransformOptions) -> TransformResult {
    let dir = TempDir::new().unwrap();
    for (name, content) in files {
        write(&dir, name, content);
    }
    let (_, source) = files.iter().find(|(name, _)| *name == "a.ts").unwrap();
    let allocator = Allocator::default();
    let path = dir.path().join("a.ts").to_string_lossy().into_owned();
    oxc_angular_compiler::transform_angular_file(&allocator, &path, source, Some(options), None)
}

/// The compiled `a.ts`, without whitespace.
fn compile(files: &[(&str, &str)], options: &TransformOptions) -> String {
    let result = transform(files, options);
    assert!(!result.has_errors(), "unexpected errors: {:?}", result.diagnostics);
    result.code.chars().filter(|c| !c.is_whitespace()).collect()
}

fn aot(mode: CompilationMode, values: bool) -> TransformOptions {
    TransformOptions {
        compilation_mode: mode,
        resolve_imported_values: values,
        ..Default::default()
    }
}

fn jit(values: bool) -> TransformOptions {
    TransformOptions { jit: true, resolve_imported_values: values, ..Default::default() }
}

/// The `ctorParameters` arrow body of the first class in `code`.
fn ctor_params(code: &str) -> &str {
    let start = code.find("()=>[{type:").expect("ctor parameters") + "()=>".len();
    let mut depth = 0;
    for (i, c) in code[start..].char_indices() {
        match c {
            '[' | '{' | '(' => depth += 1,
            ']' | '}' | ')' => {
                depth -= 1;
                if depth == 0 {
                    return &code[start..=start + i];
                }
            }
            _ => {}
        }
    }
    &code[start..]
}

/// The `type:` values of `ctorParameters`, in order.
fn param_types(code: &str) -> Vec<&str> {
    let params = ctor_params(code);
    let mut types = Vec::new();
    let mut depth = 0;
    let mut rest = params;
    while let Some(i) = rest.find(['{', '}', '[', ']']) {
        let after = &rest[i..];
        match after.as_bytes()[0] {
            b'{' | b'[' => {
                depth += 1;
                if depth == 2 && after.starts_with("{type:") {
                    let value = &after["{type:".len()..];
                    let end = value.find([',', '}']).unwrap();
                    types.push(&value[..end]);
                }
            }
            _ => depth -= 1,
        }
        rest = &after[1..];
    }
    types
}

fn assert_contains(code: &str, expected: &str) {
    assert!(code.contains(expected), "Expected `{expected}` in:\n{code}");
}

fn assert_not_contains(code: &str, unexpected: &str) {
    assert!(!code.contains(unexpected), "Did not expect `{unexpected}` in:\n{code}");
}

// ---------------------------------------------------------------------------
// 1. Imported interfaces and type aliases
// ---------------------------------------------------------------------------

const TYPES: &str = "export interface Foo { a: number }
export type Bar = { b: string };
export interface Merged { m: number }
export const Merged = 1;
export enum En { A = 1 }
export class Klass {}
export declare class DKlass {}
export default interface DefIface { x: number }
export interface NsMerged { a: number }
export namespace NsMerged { export type T = number }
export interface NsMergedV { a: number }
export namespace NsMergedV { export const v = 1 }
export namespace Types { export interface Inner { a: number } }
";

const BARREL: &str = "export { Foo as ReFoo, Klass as ReKlass } from './types';
export * from './types';
";

const DTS: &str = "export interface DtsIface { a: number }
export declare class DtsClass {}
";

const SVC: &str = "import { Injectable, Inject } from '@angular/core';
import { Foo, Bar, Merged, En, Klass, DKlass, NsMerged, NsMergedV, Types } from './types';
import DefIface from './types';
import { ReFoo, ReKlass } from './barrel';
import * as ns from './types';
import { DtsIface, DtsClass } from './dts';
@Injectable()
export class Svc {
  constructor(@Inject('a') a: Foo, @Inject('b') b: Bar, @Inject('m') m: Merged, e: En, k: Klass,
    dk: DKlass, @Inject('d') d: DefIface, @Inject('r') r: ReFoo, rk: ReKlass, @Inject('n') n: ns.Foo,
    nk: ns.Klass, @Inject('di') di: DtsIface, dc: DtsClass, @Inject('nm') nm: NsMerged,
    @Inject('nv') nv: NsMergedV, @Inject('t') t: Types.Inner) {}
}";

fn svc_files() -> [(&'static str, &'static str); 4] {
    [("types.ts", TYPES), ("barrel.ts", BARREL), ("dts.d.ts", DTS), ("a.ts", SVC)]
}

/// ngtsc 22.3.0 (full and partial): `undefined` for each interface or type
/// alias, wherever it is declared and however it is imported (named,
/// default, re-exported, `ns.Foo`, a `.d.ts`, `Types.Inner`), and for one
/// merged with a namespace that holds only types; the name for a class,
/// `declare class`, enum, and an interface merged with a value. The default
/// import goes with its use.
#[test]
fn imported_interface_param_has_no_type() {
    for mode in MODES {
        let code = compile(&svc_files(), &aot(mode, true));
        assert_eq!(
            param_types(&code),
            [
                "undefined",
                "undefined",
                "i1.Merged",
                "i1.En",
                "i1.Klass",
                "i1.DKlass",
                "undefined",
                "undefined",
                "i2.ReKlass",
                "undefined",
                "i1.Klass",
                "undefined",
                "i3.DtsClass",
                "undefined",
                "i1.NsMergedV",
                "undefined",
            ],
            "{mode:?}"
        );
        assert_not_contains(&code, "importDefIface");
    }
}

/// Without `resolve_imported_values`, one file can't tell: the names stay.
#[test]
fn imported_interface_param_keeps_its_type_without_the_option() {
    let code = compile(&svc_files(), &aot(CompilationMode::Partial, false));
    let types = param_types(&code);
    assert_eq!(types[0], "i1.Foo");
    assert_eq!(types[6], "DefIface");
    assert_contains(&code, "importDefIfacefrom'./types';");
}

const INJECTABLES: &str = "import { Injectable } from '@angular/core';
import { Foo, En } from './types';
import * as ns from './types';
import DefIface from './types';
@Injectable()
export class Svc { constructor(a: Foo, e: En) {} }
@Injectable()
export class Svc2 { constructor(a: ns.Foo) {} }
@Injectable()
export class Svc3 { constructor(a: DefIface) {} }
";

/// ngtsc: `deps: "invalid"` (partial) / `ɵɵinvalidFactory()` (full) for each,
/// `ctorParameters: () => [{ type: undefined }, { type: En }]`.
#[test]
fn imported_interface_token_makes_the_factory_invalid() {
    let files = [("types.ts", TYPES), ("a.ts", INJECTABLES)];
    let partial = compile(&files, &aot(CompilationMode::Partial, true));
    assert_eq!(partial.matches("deps:\"invalid\"").count(), 3, "{partial}");
    assert_eq!(ctor_params(&partial), "[{type:undefined},{type:i1.En}]");
    let full = compile(&files, &aot(CompilationMode::Full, true));
    assert_eq!(full.matches("ɵɵinvalidFactory()").count(), 3, "{full}");
    // Without the option, the tokens stay.
    let before = compile(&files, &aot(CompilationMode::Partial, false));
    assert_contains(&before, "deps:[{token:i1.Foo},{token:i1.En}]");
}

const DECLARATIONS: &str = "import { Component, Directive, Pipe, NgModule } from '@angular/core';
import { Foo } from './types';
@Component({selector: 'c', template: ''})
export class Cmp { constructor(a: Foo) {} }
@Directive({selector: '[d]'})
export class Dir { constructor(a: Foo) {} }
@Pipe({name: 'p'})
export class P { constructor(a: Foo) {} transform() {} }
@NgModule({})
export class M { constructor(a: Foo) {} }
";

/// ngtsc reports NG2003 for each class: "No suitable injection token for
/// parameter 'a' of class 'Cmp'." with "This type does not have a value, so
/// it cannot be used as injection token." on the type (and "The type is
/// declared here." in the other file, which oxc's diagnostics can't point
/// at).
#[test]
fn imported_interface_token_reports_ng2003() {
    let files = [("types.ts", TYPES), ("a.ts", DECLARATIONS)];
    let result = transform(&files, &aot(CompilationMode::Full, true));
    let messages: Vec<String> = result.diagnostics.iter().map(ToString::to_string).collect();
    for class in ["Cmp", "Dir", "P", "M"] {
        let expected = format!(
            "No suitable injection token for parameter 'a' of class '{class}'. \
             Find more at https://angular.dev/errors/NG2003"
        );
        assert!(messages.contains(&expected), "{expected} not in {messages:?}");
    }
    assert!(
        result.diagnostics.iter().all(|d| format!("{d:?}")
            .contains("This type does not have a value, so it cannot be used as injection token."))
    );
    // Without the option: no error.
    let before = transform(&files, &aot(CompilationMode::Full, false));
    assert!(!before.has_errors(), "{:?}", before.diagnostics);
}

/// JIT: `type: undefined` for the same names (also an imported `const enum`,
/// for which `symbolIsRuntimeValue` is false), and TypeScript elides their
/// imports: `import { Merged, En, Klass, DKlass } from './types'`,
/// `import { ReKlass } from './barrel'`, `import { DtsClass } from './dts'`.
#[test]
fn jit_imported_interface_param_has_no_type() {
    let code = compile(&svc_files(), &jit(true));
    assert_eq!(
        param_types(&code),
        [
            "undefined",
            "undefined",
            "Merged",
            "En",
            "Klass",
            "DKlass",
            "undefined",
            "undefined",
            "ReKlass",
            "undefined",
            "ns.Klass",
            "undefined",
            "DtsClass",
            "undefined",
            "NsMergedV",
            "undefined",
        ]
    );
    assert_contains(&code, "import{Merged,En,Klass,DKlass,NsMergedV}from\"./types\";");
    assert_contains(&code, "import{ReKlass}from\"./barrel\";");
    assert_contains(&code, "import{DtsClass}from\"./dts\";");
    assert_not_contains(&code, "DefIface");
    // Without the option: the names and imports stay.
    let before = compile(&svc_files(), &jit(false));
    assert_eq!(param_types(&before)[0], "Foo");
    assert_contains(&before, "importDefIfacefrom\"./types\";");
}

const ENUMS: &str = "export const enum E { A = 1, B = 'b', C = A << 3 }
export declare const enum D { X = 5, Y = 'y' }
export enum R { Z = 2 }
";

/// ngtsc JIT: `{ type: undefined }` for `E` and `D`, `{ type: R }`.
#[test]
fn jit_imported_const_enum_param_has_no_type() {
    let files = [
        ("e.ts", ENUMS),
        (
            "a.ts",
            "import { Injectable, Inject } from '@angular/core';
import { E, D, R } from './e';
import * as ens from './e';
@Injectable()
export class Svc { constructor(@Inject('a') a: E, @Inject('b') b: D, r: R, @Inject('n') n: ens.E) {} }",
        ),
    ];
    let code = compile(&files, &jit(true));
    assert_eq!(param_types(&code), ["undefined", "undefined", "R", "undefined"]);
}

// ---------------------------------------------------------------------------
// 2. `const enum` reads
// ---------------------------------------------------------------------------

const ENUM_READS: &str = "import { Component, Input, HostBinding } from '@angular/core';
import { E, D, R } from './e';
import { RE } from './barrel';
import * as ns from './e';
@Component({
  selector: 'c',
  template: '{{ v }}',
  providers: [{ provide: 'x', useValue: E.A }, { provide: 'y', useValue: D.X }, { provide: 'z', useValue: R.Z }],
})
export class Cmp {
  v = E.C;
  w = D.Y;
  r = RE.B;
  n = ns.D.X;
  m = ns.E['B'];
  @Input() i: number = E.A;
  @HostBinding('attr.d') d = D.X;
  f() { return [E.A, D.X, E[`B`]]; }
}";

fn enum_read_files() -> [(&'static str, &'static str); 3] {
    [
        ("e.ts", ENUMS),
        ("barrel.ts", "export * from './e';\nexport { E as RE } from './e';\n"),
        ("a.ts", ENUM_READS),
    ]
}

/// TypeScript writes `w = "y" /* D.Y */`, `n = 5 /* ns.D.X */`, `d = 5 /* D.X */`,
/// `[1 /* E.A */, 5 /* D.X */, ...]` and `useValue: 5 /* D.X */` in the
/// providers of `ɵcmp` and the class metadata. A `const enum` with a body
/// (`E`) is inlined too in this file (`v = 8 /* E.C */`, `r = "b" /* RE.B */`,
/// `m = "b" /* ns.E['B'] */`), though oxc keeps its object in its own file,
/// as under `isolatedModules`. Only `import { R } from './e'` is left.
#[test]
fn const_enum_reads_are_inlined() {
    for mode in MODES {
        let code = compile(&enum_read_files(), &aot(mode, true));
        assert_contains(&code, "v=8/*E.C*/;w=\"y\"/*D.Y*/;r=\"b\"/*RE.B*/;");
        assert_contains(&code, "n=5/*ns.D.X*/;m=\"b\"/*ns.E['B']*/;");
        assert_contains(&code, "i:number=1/*E.A*/;");
        assert_contains(&code, "d=5/*D.X*/;");
        assert_contains(&code, "return[1/*E.A*/,5/*D.X*/,\"b\"/*E[`B`]*/];");
        assert_contains(&code, "{provide:\"x\",useValue:1},{provide:\"y\",useValue:5}");
        assert_not_contains(&code, "useValue:D.X");
        assert_contains(&code, "import{R}from\"./e\";");
        assert_not_contains(&code, "./barrel");
        assert_not_contains(&code, "*asns");
    }
}

#[test]
fn ambient_const_enum_reads_stay_without_the_option() {
    let code = compile(&enum_read_files(), &aot(CompilationMode::Full, false));
    assert_contains(&code, "w=D.Y;");
    assert_contains(&code, "useValue:D.X");
    let code = compile(&enum_read_files(), &jit(false));
    assert_contains(&code, "w=D.Y;");
}

/// JIT: the same reads inlined (oxc's printer leaves out the comments), and
/// only `import { R } from './e'` left.
#[test]
fn jit_const_enum_reads_are_inlined() {
    let code = compile(&enum_read_files(), &jit(true));
    assert_contains(&code, "v=8;w=\"y\";r=\"b\";n=5;m=\"b\";i=1;d=5;");
    assert_contains(&code, "return[1,5,\"b\"];");
    assert_contains(&code, "provide:\"x\",useValue:1");
    assert_contains(&code, "provide:\"y\",useValue:5");
    assert_contains(&code, "import{R}from\"./e\";");
    assert_not_contains(&code, "./barrel");
    assert_not_contains(&code, "*asns");
}

/// Every `const enum` of a `.d.ts` file is ambient. TypeScript:
/// `a = 4 /* K.B */`, `b = -9 /* N.M.Z */`, and no import is left.
#[test]
fn declaration_file_const_enum_reads_are_inlined() {
    let files = [
        (
            "lib.d.ts",
            "export const enum K { A = 3, B = A + 1 }\nexport declare namespace N { const enum M { Z = -9 } }\n",
        ),
        (
            "a.ts",
            "import { Injectable } from '@angular/core';
import { K, N } from './lib';
@Injectable()
export class Svc { a = K.B; b = N.M.Z; }",
        ),
    ];
    for mode in MODES {
        let code = compile(&files, &aot(mode, true));
        assert_contains(&code, "a=4/*K.B*/;b=-9/*N.M.Z*/;");
        assert_not_contains(&code, "./lib");
    }
    let code = compile(&files, &jit(true));
    assert_contains(&code, "a=4;b=-9;");
    assert_not_contains(&code, "./lib");
}

/// TypeScript (JIT, no other file involved): `a = 5 /* NS.E.K */`,
/// `b = 6 /* DN.E2.L */`, `c = 1 /* G.A */`, `d = 7 /* DN2.Inner.E3.M */`,
/// `f = 5 /* NS.E['K'] */`; `e = 3 /* NS2.F.Q */` too, which oxc keeps as a
/// read of the object a `const enum` with a body keeps.
#[test]
fn jit_qualified_ambient_const_enum_reads_are_inlined() {
    let source = "import { Injectable } from '@angular/core';
namespace NS { export declare const enum E { K = 5 } }
declare namespace DN { const enum E2 { L = 6 } }
declare namespace DN2 { export namespace Inner { const enum E3 { M = 7 } } }
declare global { const enum G { A = 1 } }
namespace NS2 { export const enum F { Q = 3 } }
@Injectable()
export class C {
  a = NS.E.K;
  b = DN.E2.L;
  c = G.A;
  d = DN2.Inner.E3.M;
  e = NS2.F.Q;
  f = NS.E['K'];
}";
    let allocator = Allocator::default();
    let options = TransformOptions { jit: true, ..Default::default() };
    let result = oxc_angular_compiler::transform_angular_file(
        &allocator,
        "a.ts",
        source,
        Some(&options),
        None,
    );
    let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    assert_contains(&code, "a=5;b=6;c=1;d=7;e=NS2.F.Q;f=5;");
}

/// A local binding that shadows the namespace keeps its read.
#[test]
fn jit_shadowed_namespace_read_is_kept() {
    let source = "import { Injectable } from '@angular/core';
namespace NS { export declare const enum E { K = 5 } }
@Injectable()
export class C {
  f() { const NS = { E: { K: 1 } }; return NS.E.K; }
}";
    let allocator = Allocator::default();
    let options = TransformOptions { jit: true, ..Default::default() };
    let result = oxc_angular_compiler::transform_angular_file(
        &allocator,
        "a.ts",
        source,
        Some(&options),
        None,
    );
    let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    assert_contains(&code, "returnNS.E.K;");
}

// ---------------------------------------------------------------------------
// 3. `Iterator` and the project's lib
// ---------------------------------------------------------------------------

const ITERATOR: &str = "import { Injectable, Inject } from '@angular/core';
@Injectable()
export class Svc { constructor(@Inject('i') it: Iterator<number>) {} }";

fn iterator_types(tsconfig: Option<&str>) -> Vec<String> {
    iterator_types_with(tsconfig, true)
}

/// The `type:` of the first `Iterator` parameter in full, partial and JIT
/// output, with `resolve_imported_values` set to `values`.
fn iterator_types_with(tsconfig: Option<&str>, values: bool) -> Vec<String> {
    let dir = TempDir::new().unwrap();
    let path = write(&dir, "a.ts", ITERATOR);
    let tsconfig_path = tsconfig.map(|text| write(&dir, "tsconfig.json", text).into());
    let mut types = Vec::new();
    for (mode, jit) in [
        (CompilationMode::Full, false),
        (CompilationMode::Partial, false),
        (CompilationMode::Full, true),
    ] {
        let options = TransformOptions {
            compilation_mode: mode,
            jit,
            resolve_imported_values: values,
            tsconfig_path: tsconfig_path.clone(),
            ..Default::default()
        };
        let allocator = Allocator::default();
        let result = oxc_angular_compiler::transform_angular_file(
            &allocator,
            &path,
            ITERATOR,
            Some(&options),
            None,
        );
        let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
        types.push(param_types(&code)[0].to_string());
    }
    types
}

/// ngtsc: `type: Iterator` with `lib: ["esnext"]`, `["es2025.iterator"]`,
/// or `target: "ESNext"` / `"ES2025"` without `lib`; `undefined` with
/// `lib: ["es2022"]` and without a tsconfig (the Angular CLI's ES2022).
#[test]
fn iterator_has_a_value_under_newer_libs() {
    let value = ["Iterator", "Iterator", "Iterator"];
    let none = ["undefined", "undefined", "undefined"];
    assert_eq!(iterator_types(None), none);
    assert_eq!(iterator_types(Some(r#"{"compilerOptions":{"lib":["ESNext","dom"]}}"#)), value);
    assert_eq!(iterator_types(Some(r#"{"compilerOptions":{"lib":["es2025.iterator"]}}"#)), value);
    assert_eq!(iterator_types(Some(r#"{"compilerOptions":{"target":"ES2025"}}"#)), value);
    assert_eq!(
        iterator_types(Some(r#"{"compilerOptions":{"target":"ESNext","lib":["es2022","dom"]}}"#)),
        none
    );
    // The Angular CLI raises a missing `target` to ES2022.
    assert_eq!(iterator_types(Some("{}")), none);
}

/// TypeScript 6.0.3 maps the `esnext.iterator` lib to
/// `lib.es2025.iterator.d.ts`: ngtsc 22.3.0 writes `type: Iterator`.
#[test]
fn iterator_has_a_value_under_the_esnext_iterator_lib() {
    let tsconfig =
        r#"{"compilerOptions":{"target":"ES2022","lib":["es2022","dom","esnext.iterator"]}}"#;
    assert_eq!(iterator_types(Some(tsconfig)), ["Iterator", "Iterator", "Iterator"]);
}

/// The tsconfig's `lib` is read only where oxc reads other files: with
/// `tsconfig_path` alone, the output stays as before.
#[test]
fn iterator_lib_is_not_read_without_the_option() {
    let tsconfig = r#"{"compilerOptions":{"lib":["esnext","dom"]}}"#;
    assert_eq!(iterator_types_with(Some(tsconfig), false), ["undefined", "undefined", "undefined"]);
}

// ---------------------------------------------------------------------------
// More reads of other files' ambient `const enum`s
// ---------------------------------------------------------------------------

const MORE_ENUMS: &str =
    "export declare const enum D { X = 5, N = -1, H = 1 / 0, M = -1 / 0, Q = 0 / 0 }\n";

const MORE_READS: &str = "import { Component } from '@angular/core';
import { D } from './e';
@Component({ selector: 'c', template: '', providers: [{ provide: 'n', useValue: D.N.toFixed() }] })
export class Cmp {
  s = D.X.toFixed(1);
  w = D.N['toFixed']();
  o = D.N?.toFixed();
  a = 3-D.N;
  inf = [D.H, D.M, D.Q];
  m() { return D.N.toFixed(); }
}";

fn more_read_files() -> [(&'static str, &'static str); 2] {
    [("e.ts", MORE_ENUMS), ("a.ts", MORE_READS)]
}

/// A read used as an object (`D.N.toFixed()`) is inlined, and `D` goes from
/// the import. ngtsc 22.3.0 (TypeScript 6.0.3): `5 /* D.X */.toFixed(1)`,
/// `(-1 /* D.N */)['toFixed']()`, `(-1 /* D.N */)?.toFixed()`,
/// `(-1 /* D.N */).toFixed()`, `useValue: (-1 /* D.N */).toFixed()`.
#[test]
fn enum_read_used_as_an_object_is_inlined() {
    for mode in MODES {
        let code = compile(&more_read_files(), &aot(mode, true));
        assert_contains(&code, "s=5/*D.X*/.toFixed(1);");
        assert_contains(&code, "w=(-1/*D.N*/)['toFixed']();");
        assert_contains(&code, "o=(-1/*D.N*/)?.toFixed();");
        assert_contains(&code, "return(-1/*D.N*/).toFixed();");
        assert_contains(&code, "useValue:(-1).toFixed()");
        for read in ["D.N.", "D.N[", "D.N?", "D.X."] {
            assert_not_contains(&code, read);
        }
        assert_not_contains(&code, "./e");
    }
    let code = compile(&more_read_files(), &jit(true));
    assert_contains(&code, "s=5.toFixed(1);");
    assert_contains(&code, "w=(-1)[\"toFixed\"]();");
    assert_contains(&code, "o=(-1)?.toFixed();");
    assert_contains(&code, "return(-1).toFixed();");
    assert_contains(&code, "useValue:(-1).toFixed()");
    assert_not_contains(&code, "D.N");
    assert_not_contains(&code, "./e");
}

/// ngtsc 22.3.0: `[Infinity /* D.H */, -Infinity /* D.M */, NaN /* D.Q */]`,
/// with the import dropped.
#[test]
fn non_finite_enum_members_are_inlined() {
    for mode in MODES {
        let code = compile(&more_read_files(), &aot(mode, true));
        assert_contains(&code, "inf=[Infinity/*D.H*/,-Infinity/*D.M*/,NaN/*D.Q*/];");
    }
    let code = compile(&more_read_files(), &jit(true));
    assert_contains(&code, "inf=[Infinity,-Infinity,NaN];");
}

/// ngtsc 22.3.0: `a = 3 - -1 /* D.N */`. The AOT output keeps the source's
/// spacing, so it needs a space of its own: `3--1` would not parse.
#[test]
fn negative_member_after_a_minus_keeps_a_space() {
    let result = transform(&more_read_files(), &aot(CompilationMode::Full, true));
    assert!(result.code.contains("a = 3- -1 /* D.N */;"), "{}", result.code);
    let result = transform(&more_read_files(), &jit(true));
    assert!(result.code.contains("a = 3 - -1;"), "{}", result.code);
}

// ---------------------------------------------------------------------------
// More imported types with no value
// ---------------------------------------------------------------------------

/// ngtsc 22.3.0 checks for a value declaration before the import clause, so
/// an `import type` (or `import { type X }`) of an interface or type alias
/// reports "This type does not have a value", not the type-only import
/// message.
#[test]
fn type_only_import_of_an_interface_reports_no_value() {
    let source = "import { Directive } from '@angular/core';
import type { Foo } from './types';
import { type Bar } from './types';
@Directive({ selector: '[d]' })
export class Dir { constructor(a: Foo) {} }
@Directive({ selector: '[e]' })
export class Dir2 { constructor(a: Bar) {} }";
    let files = [("types.ts", TYPES), ("a.ts", source)];
    let result = transform(&files, &aot(CompilationMode::Full, true));
    assert_eq!(result.diagnostics.len(), 2, "{:?}", result.diagnostics);
    for d in &result.diagnostics {
        let d = format!("{d:?}");
        assert!(d.contains("This type does not have a value"), "{d}");
        assert!(!d.contains("type-only import"), "{d}");
    }
    // Without the option, oxc can't tell: the type-only import message.
    let result = transform(&files, &aot(CompilationMode::Full, false));
    assert!(result.diagnostics.iter().all(|d| format!("{d:?}").contains("type-only import")));
}

const ALIASES: &str = "export namespace Q {
  export import Z = Types.Inner;
  export import C = Types.Cls;
}
export namespace R { export import Z = Types.Inner; }
export import Top = Types.Inner;
export namespace Types { export interface Inner { a: number } export class Cls {} }
";

const ALIAS_USES: &str = "import { Directive, Inject } from '@angular/core';
import { Q, R, Top } from './types';
@Directive({ selector: '[d]' })
export class Dir {
  constructor(@Inject('q') q: Q.Z, @Inject('r') r: R.Z, @Inject('t') t: Top, c: Q.C) {}
}";

/// `export import Z = Types.Inner` aliases an interface: ngtsc 22.3.0 (full,
/// partial and JIT) writes `type: undefined` and drops the import of a
/// name used only so. An alias of a class (`Q.C`) keeps its type.
#[test]
fn alias_of_an_interface_has_no_type() {
    let files = [("types.ts", ALIASES), ("a.ts", ALIAS_USES)];
    for mode in MODES {
        let code = compile(&files, &aot(mode, true));
        assert_eq!(param_types(&code), ["undefined", "undefined", "undefined", "i1.Q.C"]);
    }
    let code = compile(&files, &jit(true));
    assert_eq!(param_types(&code), ["undefined", "undefined", "undefined", "Q.C"]);
    assert_contains(&code, "import{Q}from\"./types\";");
    // Without the option: the names as written.
    let code = compile(&files, &aot(CompilationMode::Full, false));
    assert_eq!(param_types(&code), ["i1.Q.Z", "i1.R.Z", "i1.Top", "i1.Q.C"]);
}

// ---------------------------------------------------------------------------
// Merged namespaces, `jit: true` classes, namespace imports
// ---------------------------------------------------------------------------

const MERGED: &str = "export namespace Lib2 { export declare const enum E { A = 1 } export class Thing {} }
export namespace P2 { namespace Lib2 { export declare const enum E { A = 2 } export interface Thing {} } export const k = 1; }
export namespace P2 { export import H = Lib2.E; export import T = Lib2.Thing; }
export namespace Lib3 { export interface Thing {} }
export namespace P3 { namespace Lib3 { export class Thing {} } export const k = Lib3.Thing; }
export namespace P3 { export import H = Lib3.Thing; }
export namespace Q { namespace Lib2 { export interface Thing {} } export import Same = Lib2.Thing; }
";

const MERGED_USES: &str = "import { Directive, Inject } from '@angular/core';
import { P2, P3, Q } from './types';
@Directive({ selector: '[d]' })
export class Dir {
  a = P2.H.A;
  constructor(t: P2.T, @Inject('x') h: P3.H, @Inject('y') s: Q.Same) {}
}";

/// A name another block of a merged namespace declares without exporting it
/// is not seen by an alias in this block: `Lib2` is the top-level one.
/// ngtsc 22.3.0 (TypeScript 6.0.3): `a = 1 /* P2.H.A */`, `type: P2.T` with
/// `ɵɵdirectiveInject(P2.T)`, `type: undefined` for `P3.H` (the top-level
/// interface) and for `Q.Same` (a hidden name of the same block), and
/// `import { P2 } from './types'` kept for `P2.T`.
#[test]
fn alias_skips_hidden_names_of_other_blocks() {
    let files = [("types.ts", MERGED), ("a.ts", MERGED_USES)];
    for mode in MODES {
        let code = compile(&files, &aot(mode, true));
        assert_contains(&code, "a=1/*P2.H.A*/;");
        assert_eq!(param_types(&code), ["i1.P2.T", "undefined", "undefined"]);
        assert_not_contains(&code, "invalidFactory");
    }
    let code = compile(&files, &jit(true));
    assert_contains(&code, "a=1;");
    assert_eq!(param_types(&code), ["P2.T", "undefined", "undefined"]);
    assert_contains(&code, "import{P2}from\"./types\";");
}

/// ngtsc 22.3.0 (full and partial): a `jit: true` class keeps
/// `useValue: 1 /* D.A */` and `type: undefined` for the interface `I1`, and
/// only `import { Svc } from './types'` is left of the two imports.
#[test]
fn jit_true_class_drops_inlined_and_valueless_imports() {
    let files = [
        ("e.ts", "export declare const enum D { A = 1 }\n"),
        ("types.ts", "export interface I1 {}\nexport class Svc {}\n"),
        (
            "a.ts",
            "import { Component } from '@angular/core';
import { D } from './e';
import { I1, Svc } from './types';
@Component({ jit: true, selector: 'j', template: '', providers: [{ provide: 'k', useValue: D.A }] })
export class J { constructor(a: I1, b: Svc) {} }",
        ),
    ];
    for mode in MODES {
        let code = compile(&files, &aot(mode, true));
        assert_contains(&code, "useValue:1/*D.A*/");
        assert_eq!(param_types(&code), ["undefined", "Svc"]);
        assert_contains(&code, "import{Svc}from\"./types\";");
        assert_not_contains(&code, "./e");
    }
}

/// ngtsc 22.3.0 (full, partial and JIT): `import * as t` goes when its only
/// uses are constructor parameter types with no value (`type: undefined`);
/// `u` stays for `type: u.Svc`.
#[test]
fn namespace_import_of_valueless_param_types_goes() {
    let files = [
        ("types.ts", "export interface I1 {}\nexport class Svc {}\n"),
        (
            "a.ts",
            "import { Injectable } from '@angular/core';
import * as t from './types';
import * as u from './types';
@Injectable()
export class S { constructor(a: t.I1, b: u.I1, c: u.Svc) {} }",
        ),
    ];
    let code = compile(&files, &jit(true));
    assert_eq!(param_types(&code), ["undefined", "undefined", "u.Svc"]);
    assert_not_contains(&code, "*ast");
    assert_contains(&code, "import*asufrom\"./types\";");
    // Without the option: kept, with the names as written.
    let code = compile(&files, &jit(false));
    assert_contains(&code, "import*astfrom\"./types\";");
}

// ---------------------------------------------------------------------------
// Inlined reads as operands, and numeric `@Inject` tokens
// ---------------------------------------------------------------------------

/// The compiled `a.ts`, asserting it parses (as TypeScript: the AOT output
/// keeps the source's types).
fn compile_parsed(files: &[(&str, &str)], options: &TransformOptions) -> String {
    let result = transform(files, options);
    assert!(!result.has_errors(), "unexpected errors: {:?}", result.diagnostics);
    let allocator = Allocator::default();
    let parsed =
        oxc_parser::Parser::new(&allocator, &result.code, oxc_span::SourceType::ts()).parse();
    assert!(
        parsed.diagnostics.is_empty(),
        "output does not parse ({:?}):\n{}",
        parsed.diagnostics,
        result.code
    );
    result.code
}

const OPERAND_ENUMS: &str = "export const enum D { N = -2, P = 3 }
export declare const enum AD { N = -4 }
";

const OPERAND_READS: &str = "import { Component } from '@angular/core';
import { D, AD } from './d';
@Component({
  selector: 'c',
  template: '',
  providers: [{ provide: 'a', useValue: D.N ** 2 }, { provide: 'b', useValue: -AD.N }],
})
export class C {
  a = D.N ** 2;
  b = 1 - D.N;
  c = -AD.N;
  d = D.N!.toFixed();
  i = D.P.toFixed();
}";

/// ngtsc 22.3.0 (full and partial) writes `a = -2 /* D.N */ ** 2` and
/// `c = --4 /* AD.N */`, which do not parse, and `d = -2 /* D.N */.toFixed()`;
/// oxc wraps them. The rest as ngtsc: `b = 1 - -2 /* D.N */`,
/// `i = 3 /* D.P */.toFixed()`, and the import goes. A cross-file read used
/// as a callee (`D.N()`) is not looked up, so it is not inlined (calling a
/// number throws anyway); the same-file tests cover those shapes.
#[test]
fn imported_negative_members_are_inlined_where_they_parse() {
    let files = [("d.ts", OPERAND_ENUMS), ("a.ts", OPERAND_READS)];
    for mode in MODES {
        let code = compile_parsed(&files, &aot(mode, true));
        for expected in [
            "a = (-2 /* D.N */) ** 2;",
            "b = 1 - -2 /* D.N */;",
            "c = - -4 /* AD.N */;",
            "d = (-2 /* D.N */)!.toFixed();",
            "i = 3 /* D.P */.toFixed();",
        ] {
            assert_contains(&code, expected);
        }
        let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        assert_contains(
            &compact,
            "{provide:\"a\",useValue:((-2)**2)},{provide:\"b\",useValue:--4}",
        );
        assert_not_contains(&compact, "./d");
    }
    let code = compile_parsed(&files, &jit(true));
    let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    assert_contains(&compact, "a=(-2)**2;b=1--2;c=--4;d=(-2).toFixed();");
    assert_contains(&compact, "useValue:(-2)**2");
    assert_not_contains(&compact, "./d");
}

const NUMERIC_TOKENS: &str = "import { Component, Directive, Inject, Optional } from '@angular/core';
import { D, AD } from './d';
@Component({ selector: 'c', template: '' })
export class C { constructor(@Inject(D.X) a: number, @Optional() @Inject(AD.Y) b: number, @Inject(D.NEG) c: number) {} }
@Directive({ selector: '[d]' })
export class Dir { constructor(@Inject(D.X) a: number) {} }";

/// A numeric `@Inject` token read from another file's `const enum` is the
/// number, and the import goes. ngtsc 22.3.0: full
/// `ɵɵdirectiveInject(5 /* D.X */), ɵɵdirectiveInject(6 /* AD.Y */, 8),
/// ɵɵdirectiveInject(-1 /* D.NEG */)`, partial `deps: [{ token: 5 /* D.X */ },
/// { token: 6 /* AD.Y */, optional: true }, { token: -1 /* D.NEG */ }]`
/// (oxc leaves out the comments, as for a string token).
#[test]
fn imported_numeric_inject_token_is_inlined() {
    let files = [
        (
            "d.ts",
            "export const enum D { X = 5, NEG = -1 }\nexport declare const enum AD { Y = 6 }\n",
        ),
        ("a.ts", NUMERIC_TOKENS),
    ];
    let code = compile_parsed(&files, &aot(CompilationMode::Full, true));
    let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    assert_contains(
        &compact,
        "(i0.ɵɵdirectiveInject(5),i0.ɵɵdirectiveInject(6,8),i0.ɵɵdirectiveInject(-1))",
    );
    assert_contains(&compact, "(__ngFactoryType__||Dir)(i0.ɵɵdirectiveInject(5))");
    assert_not_contains(&compact, "./d");
    let code = compile_parsed(&files, &aot(CompilationMode::Partial, true));
    let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    assert_contains(&compact, "deps:[{token:5},{token:6,optional:true},{token:-1}]");
    assert_contains(&compact, "type:Dir,deps:[{token:5}]");
    assert_not_contains(&compact, "./d");
    // Without the option: the reads and the import stay.
    let code = compile(&files, &aot(CompilationMode::Full, false));
    assert_contains(&code, "i0.ɵɵdirectiveInject(D.X)");
    assert_contains(&code, "from'./d'");
}

const STATEMENT_READS: &str = "import { Component } from '@angular/core';
import { D } from './d';
declare function f(...a: any[]): any;
@Component({ selector: 'c', template: '' })
export class C {
  m() {
    const a = f()
    D.N.toFixed()
    const b = f();
    D.N.toFixed()
  }
}
class K extends D.N {}";

/// An imported negative member as an `extends` clause is wrapped, and one
/// starting a statement after one with no `;` gets one. ngtsc 22.3.0 (full
/// and partial): `const a = f(); (-2 /* D.N */).toFixed(); const b = f();
/// (-2 /* D.N */).toFixed();`, `class K extends (-2 /* D.N */) {`.
#[test]
fn imported_negative_member_at_statement_start_and_in_extends() {
    let files = [("d.ts", OPERAND_ENUMS), ("a.ts", STATEMENT_READS)];
    for mode in MODES {
        let code = compile_parsed(&files, &aot(mode, true));
        let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        assert_contains(
            &compact,
            "consta=f();(-2/*D.N*/).toFixed()constb=f();;(-2/*D.N*/).toFixed()",
        );
        assert_contains(&compact, "classKextends(-2/*D.N*/){}");
        assert_not_contains(&compact, "./d");
    }
}

// ---------------------------------------------------------------------------
// What other files are read, and reading them again once they change
// ---------------------------------------------------------------------------

const TYPE_AND_STATIC: &str = "export interface M1 { a: number }
export class U { static x() { return 1; } }
";

const TYPE_AND_STATIC_USES: &str = "import { Component } from '@angular/core';
import { M1, U } from './m';
@Component({ selector: 'b', template: '' })
export class B { f?: M1; g = U.x(); }";

/// ngtsc 22.3.2 (full, partial and JIT): `import { U } from './m'`. A name
/// used only in a type is elided whatever it names, and `U.x()` is a call,
/// never a `const enum` read: `m.ts` can't change the output, so it is not
/// read and not reported as a dependency.
#[test]
fn imports_that_cannot_change_the_output_are_not_read() {
    let files = [("m.ts", TYPE_AND_STATIC), ("a.ts", TYPE_AND_STATIC_USES)];
    for options in MODES.map(|mode| aot(mode, true)).into_iter().chain([jit(true)]) {
        let result = transform(&files, &options);
        assert!(!result.has_errors(), "{:?}", result.diagnostics);
        assert!(result.dependencies.is_empty(), "{:?}", result.dependencies);
        let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
        assert_contains(&code, "import{U}from\"./m\";");
        assert_contains(&code, "g=U.x();");
    }
}

/// A constructor of a class with no decorator, on the class or a parameter,
/// is not read by ngtsc (22.3.2 output is the same whether `m.ts` exports
/// `interface M1` or `class M1`, and the import goes), so `m.ts` is not read.
#[test]
fn undecorated_class_ctor_types_are_not_read() {
    let files = [
        ("m.ts", "export interface M1 { a: number }\n"),
        (
            "a.ts",
            "import { Component } from '@angular/core';
import { M1 } from './m';
export class Plain { constructor(a: M1) {} }
@Component({ selector: 'b', template: '' })
export class B {}",
        ),
    ];
    for options in MODES.map(|mode| aot(mode, true)).into_iter().chain([jit(true)]) {
        let result = transform(&files, &options);
        assert!(!result.has_errors(), "{:?}", result.diagnostics);
        assert!(result.dependencies.is_empty(), "{:?}", result.dependencies);
        assert_not_contains(&result.code, "./m");
    }
}

/// The module of a call is known from the return type in the declaration file,
/// which has no body for the routes and their components. A class of `imports`
/// in the full mode is written as it is named, whatever it is.
#[test]
fn imports_of_a_routing_module_are_not_read() {
    let router = "import * as i0 from '@angular/core';
export declare class RouterModule {
  static forChild(routes: object[]): i0.ModuleWithProviders<RouterModule>;
  static ɵmod: i0.ɵɵNgModuleDeclaration<RouterModule, never, never, never>;
}\n";
    let page = "import { Component } from '@angular/core';
@Component({ selector: 'p', template: '' }) export class Page {}
@Component({ selector: 'f', template: '' }) export class _Field {}\n";
    let module = "import { NgModule } from '@angular/core';
import { RouterModule } from './router';
import { Page } from './page';
const routes = [{ path: '', component: Page }];
@NgModule({ imports: [RouterModule.forChild(routes)] }) export class M {}";
    let component = "import { Component } from '@angular/core';
import { Page, _Field } from './page';
@Component({ selector: 'c', template: '', imports: [Page, _Field] }) export class C {}";
    for (source, reads_router) in [(module, true), (component, false)] {
        let files = [("router.d.ts", router), ("page.ts", page), ("a.ts", source)];
        let result = transform(&files, &aot(CompilationMode::Full, true));
        assert!(!result.has_errors(), "{:?}", result.diagnostics);
        let reads = |name: &str| result.dependencies.iter().any(|file| file.ends_with(name));
        assert_eq!(reads("router.d.ts"), reads_router, "{:?}", result.dependencies);
        assert!(!reads("page.ts"), "{:?}", result.dependencies);
    }
}

/// A `const enum` read is inlined from the file as it is now: an edit to
/// `e.ts` between two transforms in one process is seen (also one that
/// keeps its size), and `e.ts` is reported each time.
#[test]
fn edited_const_enum_file_is_read_again() {
    let dir = TempDir::new().unwrap();
    let e = write(&dir, "e.ts", "export const enum E { A = 1 }\n");
    let source = "import { Component } from '@angular/core';
import { E } from './e';
@Component({ selector: 'c', template: '' })
export class Cmp { v = E.A; }";
    let path = write(&dir, "a.ts", source);
    let compile_now = || {
        let allocator = Allocator::default();
        let options = aot(CompilationMode::Full, true);
        let result = oxc_angular_compiler::transform_angular_file(
            &allocator,
            &path,
            source,
            Some(&options),
            None,
        );
        assert!(result.dependencies.iter().any(|dep| dep.ends_with("e.ts")), "{result:?}");
        result.code.chars().filter(|c| !c.is_whitespace()).collect::<String>()
    };
    assert_contains(&compile_now(), "v=1/*E.A*/;");
    // A longer file.
    write(&dir, "e.ts", "export const enum E { A = 22 }\n");
    assert_contains(&compile_now(), "v=22/*E.A*/;");
    // Same size, later modification time.
    write(&dir, "e.ts", "export const enum E { A = 33 }\n");
    let later = std::time::SystemTime::now() + std::time::Duration::from_secs(10);
    std::fs::File::options().write(true).open(&e).unwrap().set_modified(later).unwrap();
    assert_contains(&compile_now(), "v=33/*E.A*/;");
}

/// Files compiled with one `ModuleCache` share what they read, so a change on
/// disk shows only after `clear`. Without one, it shows at once.
#[test]
fn module_cache_is_believed_until_cleared() {
    const SOURCE: &str = "import { Component } from '@angular/core';\n\
         import { E } from './e';\n\
         @Component({ template: '' }) export class A { v = E.A; }\n";
    let dir = TempDir::new().unwrap();
    let paths = [write(&dir, "a.ts", SOURCE), write(&dir, "b.ts", SOURCE)];
    let other = write(&dir, "other.ts", "export const enum E { A = 9 }\n");
    let e = dir.path().join("e.ts");
    let cache = ModuleCache::default();
    let compile = |path: &str, cache: Option<&ModuleCache>, replaced: bool| {
        let options = TransformOptions {
            resolve_imported_values: true,
            module_cache: cache.cloned(),
            file_replacements: replaced
                .then(|| HashMap::from([(e.clone(), std::path::PathBuf::from(&other))])),
            ..Default::default()
        };
        let allocator = Allocator::default();
        let result = oxc_angular_compiler::transform_angular_file(
            &allocator,
            path,
            SOURCE,
            Some(&options),
            None,
        );
        assert!(!result.has_errors(), "{:?}", result.diagnostics);
        result.code.chars().filter(|c| !c.is_whitespace()).collect::<String>()
    };
    let [a, b] = &paths;
    // Not there yet: the import stays as written.
    assert_contains(&compile(a, Some(&cache), false), "v=E.A;");
    write(&dir, "e.ts", "export const enum E { A = 1 }\n");
    assert_contains(&compile(a, None, false), "v=1/*E.A*/;");
    assert_contains(&compile(b, Some(&cache), false), "v=E.A;");
    cache.clear();
    assert_contains(&compile(b, Some(&cache), false), "v=1/*E.A*/;");
    write(&dir, "e.ts", "export const enum E { A = 22 }\n");
    assert_contains(&compile(a, None, false), "v=22/*E.A*/;");
    assert_contains(&compile(a, Some(&cache), false), "v=1/*E.A*/;");
    // Other `file_replacements` are looked up apart.
    assert_contains(&compile(a, Some(&cache), true), "v=9/*E.A*/;");
    assert_contains(&compile(a, Some(&cache), false), "v=1/*E.A*/;");
    cache.clear();
    assert_contains(&compile(a, Some(&cache), false), "v=22/*E.A*/;");
}

/// The files read come in one order, whichever way the compiler is called and
/// wherever the project is.
#[test]
fn dependencies_are_sorted() {
    let names = ["v2", "v0", "v5", "v3", "v1", "v4"];
    let imports: String =
        names.iter().map(|name| format!("import {{ {name} }} from './{name}';\n")).collect();
    let main = format!(
        "import {{ Component, Input }} from '@angular/core';\n{imports}\
         @Component({{ selector: v0 + v1 + v2, template: v3 + v4 + v5 }}) export class A {{}}\n"
    );
    let contents = names.map(|name| format!("export const {name} = '{name}';\n"));
    let paths = names.map(|name| format!("{name}.ts"));
    let mut files = vec![("a.ts", main.as_str())];
    files.extend(paths.iter().map(String::as_str).zip(contents.iter().map(String::as_str)));
    for jit in [false, true] {
        for module_cache in [None, Some(ModuleCache::default())] {
            let options = TransformOptions { module_cache, ..aot(CompilationMode::Full, true) };
            let result = transform(&files, &TransformOptions { jit, ..options });
            let read: Vec<_> = result
                .dependencies
                .iter()
                .map(|path| std::path::Path::new(path).file_name().unwrap().to_str().unwrap())
                .collect();
            if !jit {
                assert_eq!(read, ["v0.ts", "v1.ts", "v2.ts", "v3.ts", "v4.ts", "v5.ts"]);
            }
            assert!(read.is_sorted(), "{read:?}");
        }
    }
}

/// A tool can write a file with another content of the same size and set the
/// modification time back.
#[test]
fn a_change_that_keeps_size_and_time_is_seen() {
    const SOURCE: &str = "import { Component } from '@angular/core';\n\
         import { E } from './e';\n\
         @Component({ template: '' }) export class A { v = E.A; }\n";
    let dir = TempDir::new().unwrap();
    let main = write(&dir, "a.ts", SOURCE);
    let cache = ModuleCache::default();
    let compile = |cache: Option<&ModuleCache>| {
        let options = TransformOptions {
            resolve_imported_values: true,
            module_cache: cache.cloned(),
            ..Default::default()
        };
        let allocator = Allocator::default();
        oxc_angular_compiler::transform_angular_file(
            &allocator,
            &main,
            SOURCE,
            Some(&options),
            None,
        )
        .code
    };
    let time = std::time::SystemTime::UNIX_EPOCH + std::time::Duration::from_secs(1_700_000_000);
    let write_at_time = |value: u32| {
        let path = write(&dir, "e.ts", &format!("export const enum E {{ A = {value} }}\n"));
        std::fs::File::options().write(true).open(path).unwrap().set_modified(time).unwrap();
    };
    write_at_time(1);
    assert_contains(&compile(Some(&cache)), "v = 1");
    write_at_time(2);
    // The change time of the file tells it, where there is one.
    #[cfg(unix)]
    assert_contains(&compile(None), "v = 2");
    // A caller that knows says so.
    cache.clear();
    assert_contains(&compile(Some(&cache)), "v = 2");
}

/// A caller first compiles with low depth limits, on a small stack, and only when
/// something nests deeper again without them (as the NAPI binding does). When an
/// imported file is what nests deeper, the first try must not leave it unread in
/// the `ModuleCache`.
#[test]
fn a_deep_imported_file_is_read_without_the_lower_limits() {
    let deep = format!("export const deep = {}{};\n", "[".repeat(40), "]".repeat(40));
    let dep = format!(
        "{deep}import {{ Component, Injectable }} from '@angular/core';\n\
         export const NAME = 'x-dep';\n\
         export const enum E {{ A = 7 }}\n\
         @Injectable() export class Base {{ constructor(b: B) {{}} }}\nclass B {{}}\n\
         @Component({{ selector: 'x-d', template: '' }}) export class D {{}}\n"
    );
    let main = "import { Component, NgModule } from '@angular/core';\n\
                import { Base, D, E, NAME } from './dep';\n\
                @Component({ selector: NAME, template: '' })\n\
                export class A extends Base { v = E.A; }\n\
                @NgModule({ imports: [D] }) export class N {}\n";
    let dir = TempDir::new().unwrap();
    write(&dir, "dep.ts", &dep);
    let path = write(&dir, "a.ts", main);
    let compile = |cache: &ModuleCache| {
        let options = TransformOptions {
            module_cache: Some(cache.clone()),
            ..aot(CompilationMode::Full, true)
        };
        let allocator = Allocator::default();
        let result = oxc_angular_compiler::transform_angular_file(
            &allocator,
            &path,
            main,
            Some(&options),
            None,
        );
        (result.diagnostics.iter().map(ToString::to_string).collect::<Vec<_>>(), result.code)
    };
    let expected = compile(&ModuleCache::default());
    assert_eq!(expected.0, Vec::<String>::new());
    for read in ["\"x-dep\"", "ɵɵInheritDefinitionFeature", "v = 7", "defineInjector({})"] {
        assert_contains(&expected.1, read);
    }
    let limits = DepthLimits { source: 32, ..DepthLimits::MAX };
    let cache = ModuleCache::default();
    assert!(with_depth_limits(limits, || compile(&cache)).is_err());
    assert_eq!(compile(&cache), expected);
}

/// The tsconfig's `lib` is read through its `extends` chain each time a
/// file of the chain changes: editing only the base config, in the same
/// process, turns `type: undefined` (ES2022) into `type: Iterator` (ESNext),
/// as a new ngtsc program would.
#[test]
fn edited_tsconfig_base_is_read_again() {
    let dir = TempDir::new().unwrap();
    let path = write(&dir, "a.ts", ITERATOR);
    write(&dir, "base.json", r#"{ "compilerOptions": { "lib": ["es2022"] } }"#);
    let tsconfig = write(
        &dir,
        "tsconfig.json",
        r#"{ "extends": "./base.json", "compilerOptions": { "target": "ES2022" } }"#,
    );
    let first_type = || {
        let options = TransformOptions {
            resolve_imported_values: true,
            tsconfig_path: Some(tsconfig.clone().into()),
            ..Default::default()
        };
        let allocator = Allocator::default();
        let result = oxc_angular_compiler::transform_angular_file(
            &allocator,
            &path,
            ITERATOR,
            Some(&options),
            None,
        );
        let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
        param_types(&code)[0].to_string()
    };
    assert_eq!(first_type(), "undefined");
    write(&dir, "base.json", r#"{ "compilerOptions": { "lib": ["esnext"] } }"#);
    assert_eq!(first_type(), "Iterator");
}

/// An import that has only `type` names left once the interface is dropped goes
/// as a whole, like the one with an interface alone.
#[test]
fn an_import_with_only_types_left_is_removed_in_jit_mode() {
    let source = "import { Component } from '@angular/core';
import { type Dep, Api } from './dep';
import { type Dep as Other, Used } from './used';
@Component({ selector: 'a', template: '' })
export class A { constructor(dep: Dep, api: Api, other: Other, used: Used) {} }";
    let code = compile(
        &[
            ("dep.ts", "export class Dep {} export interface Api {}"),
            ("used.ts", "export class Dep {} export class Used {}"),
            ("a.ts", source),
        ],
        &jit(true),
    );
    assert_eq!(param_types(&code), ["undefined", "undefined", "undefined", "Used"]);
    assert!(!code.contains("./dep"), "{code}");
    assert!(code.contains("import{Used}from\"./used\";"), "{code}");
}
