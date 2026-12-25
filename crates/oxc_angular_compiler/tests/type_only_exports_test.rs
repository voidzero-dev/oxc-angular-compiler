//! An export that names no runtime value is left out, with the import it names, as
//! TypeScript's emit does: kept, the module does not link ("does not provide an export
//! named 'I'"). The project's `isolatedModules` and `verbatimModuleSyntax` decide which
//! imports stay. Every expected statement is ngtsc 22.3.0's (TypeScript 6.0.3).

#![cfg(feature = "cross_file_elision")]

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, transform_angular_file};
use tempfile::TempDir;

const TYPES: &str = "export interface I { a: number }
export type T = string;
export class V {}
export declare const enum DCE { A = 4 }
export const enum CE { A = 1, B = 'x' }
export enum E { A = 1 }
export namespace TN { export type X = 1 }
export default interface D {}
export const val = 1;
";

const RE_EXPORTS: &str = "export { I, V } from './t';
export * from './t';
export type { V as VT } from './t';
import { V as Vx } from './t';
export { Vx };
import type { V as Vy } from './t';
export { Vy };
export type * as all from './t';
";

/// The import and export statements of the output, without `@angular/core`'s, and the
/// whole output, for `source` next to `t.ts`.
fn compile(source: &str, tsconfig: Option<&str>, jit: bool) -> (Vec<String>, String) {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("t.ts"), TYPES).unwrap();
    std::fs::write(dir.path().join("re.ts"), RE_EXPORTS).unwrap();
    std::fs::write(dir.path().join("re-types.ts"), "export type * from './t';\n").unwrap();
    let source = format!("import {{ Component }} from '@angular/core';\n{source}\n");
    let path = dir.path().join("a.ts");
    std::fs::write(&path, &source).unwrap();
    let tsconfig_path = tsconfig.map(|options| {
        let path = dir.path().join("tsconfig.json");
        std::fs::write(&path, format!("{{ \"compilerOptions\": {options} }}")).unwrap();
        path
    });
    let options = TransformOptions {
        resolve_imported_values: true,
        tsconfig_path,
        jit,
        ..Default::default()
    };
    let allocator = Allocator::default();
    let result =
        transform_angular_file(&allocator, path.to_str().unwrap(), &source, Some(&options), None);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    let statements = result
        .code
        .lines()
        .filter(|line| line.starts_with("import ") || line.starts_with("export "))
        .filter(|line| !line.contains("@angular/core") && !line.contains("tslib"))
        .filter(|line| !line.contains("class A") && !line.contains("{ A }"))
        .map(|line| line.trim_end_matches(';').replace('"', "'"))
        .collect();
    (statements, result.code)
}

const CLASS: &str = "@Component({ selector: 'a', template: '' }) export class A {}";

#[test]
fn exports_of_imported_types_are_dropped() {
    for (source, expected) in [
        (
            "import { I, T, V, DCE, TN } from './t';\nimport D from './t';\nexport { I, T as T2, V, DCE, D, TN };",
            &["import { V } from './t'", "export { V }"][..],
        ),
        ("import { I } from './t';\nexport { I };", &[]),
        ("import { I } from './t';\nexport default I;", &[]),
        (
            "import { V } from './t';\nexport default V;",
            &["import { V } from './t'", "export default V"],
        ),
        (
            "import * as ns from './t';\nimport { I } from './t';\nexport { ns, I as default };",
            &["import * as ns from './t'", "export { ns }"],
        ),
    ] {
        for jit in [false, true] {
            let (statements, code) = compile(&format!("{source}\n{CLASS}"), None, jit);
            assert_eq!(statements, expected, "jit {jit}: {source}\n{code}");
        }
    }
}

#[test]
fn re_exports_of_types_are_dropped() {
    let source = "export { I, T as T2, V, DCE, TN, default as D } from './t';
export { V as W, I as J } from './t';
export { I as I3 } from './t';
export * from './t';
export * as all from './t';";
    let expected = [
        "export { V } from './t'",
        "export { V as W } from './t'",
        "export * from './t'",
        "export * as all from './t'",
    ];
    for jit in [false, true] {
        let (statements, code) = compile(&format!("{source}\n{CLASS}"), None, jit);
        assert_eq!(statements, expected, "jit {jit}\n{code}");
    }
}

/// A class that a module on the way exports or imports with `type` is no value of it.
#[test]
fn exports_through_a_type_only_export_are_dropped() {
    let source = "import { I, V, T, val, VT, Vx, Vy, all } from './re';
import { V as W, E } from './re-types';
export { I, V, T, val, VT, Vx, Vy, all, W };
export { E, I as J } from './re-types';";
    let expected = ["import { V, val, Vx } from './re'", "export { V, val, Vx }"];
    for jit in [false, true] {
        let (statements, code) = compile(&format!("{source}\n{CLASS}"), None, jit);
        assert_eq!(statements, expected, "jit {jit}\n{code}");
    }
}

/// What the reads and the type uses of imports leave of them under each option.
#[test]
fn the_tsconfig_decides_which_imports_stay() {
    let source = "import { CE, E, V, val } from './t';
import * as ns from './t';
import D from './t';
@Component({ selector: 'a', template: '' }) export class A {
  v: V | ns.V | D | undefined;
  a = [CE.A, CE.B, E.A];
  b = (x: typeof val) => x;
}";
    let inlined = "[1 /* CE.A */, \"x\" /* CE.B */, E.A]";
    let read = "[CE.A, CE.B, E.A]";
    let all =
        ["import { CE, E, V, val } from './t'", "import * as ns from './t'", "import D from './t'"];
    for (tsconfig, imports, reads) in [
        (None, &["import { E } from './t'"][..], inlined),
        (Some("{ \"isolatedModules\": false }"), &["import { E } from './t'"], inlined),
        (Some("{ \"isolatedModules\": true }"), &["import { CE, E } from './t'"], read),
        // TypeScript also reports TS1484 for `D`, which names a type.
        (Some("{ \"verbatimModuleSyntax\": true }"), &all, read),
    ] {
        let (statements, code) = compile(source, tsconfig, false);
        assert_eq!(statements, imports, "{tsconfig:?}\n{code}");
        assert!(
            code.contains(&format!("a = {reads};")),
            "{tsconfig:?}: expected {reads} in\n{code}"
        );
        // The JIT output reads the same.
        let (_, code) = compile(source, tsconfig, true);
        let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        let reads = if reads == inlined { "a=[1,\"x\",E.A];" } else { "a=[CE.A,CE.B,E.A];" };
        assert!(code.contains(reads), "{tsconfig:?}: expected {reads} in\n{code}");
    }
}

/// An ambient `const enum` has no object to read. TypeScript rejects such a read under
/// both options (TS2748); Oxc still inlines it.
#[test]
fn an_ambient_const_enum_is_inlined_under_isolated_modules() {
    let source = "import { DCE } from './t';
@Component({ selector: 'a', template: '' }) export class A { a = DCE.A; }";
    for tsconfig in ["{ \"isolatedModules\": true }", "{ \"verbatimModuleSyntax\": true }"] {
        let (statements, code) = compile(source, Some(tsconfig), false);
        assert!(statements.is_empty() && code.contains("a = 4 /* DCE.A */;"), "{tsconfig}\n{code}");
    }
}

/// `emitDecoratorMetadata` writes the types of decorated members and of their parameters as
/// values (`__metadata("design:type", V)`), so TypeScript keeps their imports, also those that
/// only Angular's decorators would name.
#[test]
fn emit_decorator_metadata_keeps_the_types_of_decorated_members() {
    let strict = "{ \"emitDecoratorMetadata\": true, \"strict\": true }";
    let loose = "{ \"emitDecoratorMetadata\": true, \"strict\": false }";
    let class = |members: &str| {
        format!(
            "import {{ I, T, V, CE, DCE, E, TN }} from './t';
declare function P(...args: any[]): any;
export class A<TN> {{ {members} }}"
        )
    };
    for (tsconfig, members, kept) in [
        // The type a member or parameter is written with.
        (strict, "@P() a: V;", "V"),
        (strict, "@P() a: (V & V); b: E", "V"),
        (strict, "@P() a: V | never;", "V"),
        (strict, "@P() a: 1 extends 2 ? V : V;", "V"),
        (strict, "@P() a: V | null;", ""),
        (strict, "@P() a: V | undefined;", ""),
        (loose, "@P() a: V | null; @P() b: undefined | E;", "V, E"),
        (
            "{ \"emitDecoratorMetadata\": true, \"strictNullChecks\": false }",
            "@P() a: V | null;",
            "V",
        ),
        (strict, "@P() a: V | E;", ""),
        (strict, "@P() a: V[]; @P() b: Promise<E>; @P() c: typeof V; @P() d: () => E;", ""),
        // Only names with a value.
        (strict, "@P() a: E; @P() b: I; @P() c: T; @P() d: CE; @P() e: DCE;", "E"),
        // A type parameter of the class.
        (strict, "@P() a: TN;", ""),
        // Methods and accessors.
        (strict, "@P() m(a: V): E { return null!; }", "V, E"),
        (strict, "@P() m(...a: V[]) {} @P() n(...a: Array<E>) {}", "V, E"),
        (strict, "m(@P() a: string, b: V): E { return null!; }", "V, E"),
        (strict, "m(a: V): E { return null!; }", ""),
        (strict, "@P() get a(): V { return null!; } set a(b: E) {}", "V"),
        (strict, "@P() get a() { return null!; } set a(b: E) {}", "E"),
        (strict, "get a(): V { return null!; } @P() set a(b) {}", "V"),
        (strict, "constructor(@P() a: string, private b: V) {}", "V"),
        (strict, "constructor(a: V) {}", ""),
        ("{ \"emitDecoratorMetadata\": false }", "@P() a: V;", ""),
        ("{}", "@P() a: V;", ""),
    ] {
        let (statements, code) = compile(&class(members), Some(tsconfig), false);
        let expected: Vec<_> = (!kept.is_empty())
            .then(|| format!("import {{ {kept} }} from './t'"))
            .into_iter()
            .collect();
        assert_eq!(statements, expected, "{tsconfig}: {members}\n{code}");
    }

    let source = "import D, * as ns from './t';
import type { V } from './t';
import { type E, V as W } from './t';
import { Missing } from './missing';
import * as angular from '@angular/core';
declare function P(...args: any[]): any;
@Component({ selector: 'a', template: '' })
export class A {
  @P() a: D;
  @P() b: ns.V;
  @P() c: V;
  @P() d: E;
  @angular.Input() e: W;
  @P() f: Missing;
}";
    let (statements, code) = compile(source, Some(strict), false);
    let expected = [
        "import * as ns from './t'",
        "import type { V } from './t'",
        "import { V as W } from './t'",
        "import { Missing } from './missing'",
    ];
    assert_eq!(statements, expected, "{code}");
}
