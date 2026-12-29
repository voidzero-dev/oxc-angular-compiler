//! `static ngAcceptInputType_<input>: T;` for a transform imported from
//! another file: with `resolve_imported_values` oxc reads the type of its
//! first parameter there, as ngtsc does. The expected types and imports are
//! those `@angular/compiler-cli` 22.3.3 wrote for these files.

#![cfg(feature = "cross_file_elision")]

use oxc_allocator::Allocator;
use oxc_angular_compiler::{CompilationMode, TransformOptions, transform_angular_file};
use tempfile::TempDir;

const FILES: &[(&str, &str)] = &[
    ("src/lib/index.ts", "export * from './fns';\n"),
    (
        "src/lib/fns.ts",
        r#"import {ElementRef, Signal as Sig} from '@angular/core';
import type {Bar as Baz} from '../types';
import * as types from '../types';
import {PkgType} from 'pkg';
import Dflt from '../types';
export interface Opts { a: 1 }
export type Local = Opts | null;
export enum E { A }
export function toNum(v: string | number | null): number { return Number(v); }
export function toOpts(v: Opts | Array<Local>) { return v; }
export function toBar(v: Baz | { a: types.Bar }) { return v; }
export function toLocal(v: Local /* c */) { return v; }
export function toDefault(v: Dflt) { return v; }
export function toElement(v: ElementRef<HTMLElement> | Sig<Baz>) { return v; }
export function toEnum(v: E) { return v; }
export function toPkg(v: PkgType) { return v; }
export function toNested(this: void, v: 'x' | "y", w?: Opts) { return v; }
"#,
    ),
    ("src/types.ts", "export * from './types2';\nexport default class DfltClass {}\n"),
    ("src/types2.ts", "export interface Bar { b: 1 }\n"),
    ("node_modules/pkg/package.json", r#"{"name":"pkg","version":"1.0.0","types":"index.d.ts"}"#),
    (
        "node_modules/pkg/index.d.ts",
        "export {Inner} from './sub/inner';
import {Inner as I2} from './sub/inner';
export interface PkgType { p: 1 }
export declare function fromPkg(v: string | PkgType): PkgType;
export declare function fromPkgInner(v: I2): PkgType;
",
    ),
    ("node_modules/pkg/sub/inner.d.ts", "export interface Inner { i: 1 }\n"),
];

/// The type and the namespace imports `transform`, written in `src/a.ts`,
/// gives its input.
fn accept_type(transform: &str, mode: CompilationMode, resolve: bool) -> (String, Vec<String>) {
    accept_type_with(transform, &options(mode, resolve))
}

fn options(mode: CompilationMode, resolve: bool) -> TransformOptions {
    TransformOptions {
        compilation_mode: mode,
        resolve_imported_values: resolve,
        ..TransformOptions::default()
    }
}

fn accept_type_with(transform: &str, options: &TransformOptions) -> (String, Vec<String>) {
    let dir = TempDir::new().unwrap();
    for (name, content) in FILES {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, content).unwrap();
    }
    let source = format!(
        "import {{Directive, Input, booleanAttribute}} from '@angular/core';
import {{toNum, toOpts as opts, toBar, toLocal, toDefault, toElement, toEnum, toPkg, toNested}} from './lib/index';
import * as fns from './lib/fns';
import {{fromPkg, fromPkgInner}} from 'pkg';
@Directive({{selector: '[a]'}}) export class A {{ @Input({{transform: {transform}}}) a: any; }}
"
    );
    let path = dir.path().join("src/a.ts");
    let allocator = Allocator::default();
    let result =
        transform_angular_file(&allocator, path.to_str().unwrap(), &source, Some(options), None);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    let declaration = &result.dts_declarations[0];
    let (_, ty) = declaration.members.split_once("ngAcceptInputType_a: ").unwrap();
    let mut imports: Vec<String> = declaration
        .namespace_imports
        .iter()
        .filter(|(alias, _)| *alias != "i0")
        .map(|(alias, module)| format!("{alias} {module}"))
        .collect();
    imports.sort_unstable();
    (ty.trim_end_matches(';').to_string(), imports)
}

#[test]
fn imported_transforms_are_typed() {
    for (transform, ty, imports) in [
        ("toNum", "string | number | null", &[][..]),
        ("fns.toNum", "string | number | null", &[]),
        ("opts", "i1.Opts | Array<i1.Local>", &["i1 ./lib/fns"]),
        ("toBar", "i1.Bar | { a: i1.Bar; }", &["i1 ./types2"]),
        ("toLocal", "i1.Local", &["i1 ./lib/fns"]),
        ("toDefault", "i1.default", &["i1 ./types"]),
        ("toElement", "i0.ElementRef<HTMLElement> | i0.Signal<i1.Bar>", &["i1 ./types2"]),
        ("toEnum", "i1.E", &["i1 ./lib/fns"]),
        ("toPkg", "i1.PkgType", &["i1 pkg"]),
        ("toNested", "\"x\" | \"y\"", &[]),
        ("fromPkg", "string | i1.PkgType", &["i1 pkg"]),
        ("fromPkgInner", "i1.Inner", &["i1 pkg"]),
        ("booleanAttribute", "unknown", &[]),
    ] {
        let expected = (ty.to_string(), imports.iter().map(ToString::to_string).collect());
        assert_eq!(accept_type(transform, CompilationMode::Partial, true), expected, "{transform}");
    }
}

/// An application has no use for its declarations, so the typings of packages
/// aren't read for them, unless `declaration` says that they are written. Without `resolve_imported_values` no other file is,
/// as in ngtsc's local compilation.
#[test]
fn files_that_are_not_read_give_unknown() {
    let unknown = ("unknown".to_string(), Vec::new());
    let from_pkg = ("string | i1.PkgType".to_string(), vec!["i1 pkg".to_string()]);
    let declaration =
        TransformOptions { declaration: true, ..options(CompilationMode::Full, true) };
    assert_eq!(accept_type_with("fromPkg", &declaration), from_pkg);
    assert_eq!(accept_type("fromPkg", CompilationMode::Full, true), unknown);
    assert_eq!(accept_type("opts", CompilationMode::Partial, false).0, "unknown");
    assert_eq!(accept_type("toNum", CompilationMode::Partial, false), unknown);
    assert_eq!(accept_type("toNum", CompilationMode::Full, true).0, "string | number | null");
}
