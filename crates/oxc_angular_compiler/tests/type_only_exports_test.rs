//! An export that names no runtime value is left out, with the import it names, as
//! TypeScript's emit does: kept, the module does not link ("does not provide an export
//! named 'I'"). Every expected statement is ngtsc 22.3.0's (TypeScript 6.0.3).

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

/// The import and export statements of the output, without `@angular/core`'s, and the
/// whole output, for `source` next to `t.ts`.
fn compile(source: &str, tsconfig: Option<&str>, jit: bool) -> (Vec<String>, String) {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("t.ts"), TYPES).unwrap();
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
