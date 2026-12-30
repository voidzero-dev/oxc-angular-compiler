//! The computed key of a member of a type (`type T = { [K]: string }`) is an
//! expression for TypeScript: the import that it names has a use as a value,
//! so that it stays though the type goes (#809). In something `declare`d it
//! has none.
//!
//! Each verdict is what TypeScript 5.6, 5.9 and 6.0 do, with and without
//! `isolatedModules`.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{CompilationMode, TransformOptions, transform_angular_file};

const COMPONENT: &str = "import { Component } from '@angular/core';
@Component({ selector: 'a-a', template: '' }) export class Cmp {}
";

fn modes() -> [(&'static str, TransformOptions); 3] {
    let partial = CompilationMode::Partial;
    [
        ("full", TransformOptions::default()),
        ("partial", TransformOptions { compilation_mode: partial, ..TransformOptions::default() }),
        ("jit", TransformOptions { jit: true, ..TransformOptions::default() }),
    ]
}

/// Whether the output for `file` still imports `./k`.
fn keeps(file: &str, source: &str, options: &TransformOptions) -> bool {
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, file, source, Some(options), None);
    assert!(!result.has_errors(), "{source}: {:?}", result.diagnostics);
    let mut imports = result.code.lines().filter(|line| line.starts_with("import "));
    imports.any(|line| line.contains("'./k'") || line.contains("\"./k\""))
}

#[track_caller]
fn check(import: &str, bodies: &[&str], kept: bool) {
    for body in bodies {
        let source = format!("{import}\n{COMPONENT}{body}\n");
        for (mode, options) in modes() {
            assert_eq!(keeps("a.ts", &source, &options), kept, "{mode}: {import} {body}");
        }
    }
}

#[test]
fn a_key_of_a_type_keeps_its_import() {
    let bodies = [
        "export type T = { [K]: string };",
        "type T = { [K]: string };",
        "export type T = { [K]?: string };",
        "export type T = { [K](): string };",
        "export type T = { get [K](): string };",
        "export type T = { [K.a.b]: string };",
        "export type T = { [K['a']]: string };",
        "export type T = { [(K)]: string };",
        "export type T = { [K!]: string };",
        "export type T = { [/* [ */ K]: string };",
        "export type T = { [ // K]\n ( /* ( */ K)]: string };",
        r"export type T = { [\u004b]: string };",
        "export type T = { a: { [K]: string } };",
        "export type T = [{ [K]: string }, ...string[]];",
        "export type T = keyof { [K]: string };",
        "export type T = { [K]: string }['k'];",
        "export type T = (x: { [K]: string }) => void;",
        "export type T<X> = X extends { [K]: string } ? 1 : 2;",
        "export type T<X = { [K]: string }> = X;",
        "export interface U { [K]: string }",
        "interface U { [K](): string }",
        "export interface U extends Record<string, { [K]: 1 }> {}",
        "export class A { a?: { [K]: string } }",
        "export class A { [k: string]: { [K]: string } }",
        "export class A { a(x: { [K]: string }): void {} }",
        "export class A { a(): { [K]: string } | undefined { return undefined; } }",
        "export class A { constructor(x: { [K]: string }) {} }",
        "export class A implements Partial<{ [K]: string }> {}",
        "export class A extends Map<string, { [K]: string }> {}",
        "export abstract class A { abstract [K]: string; }",
        "export abstract class A { abstract [K](): void; }",
        "export abstract class A { abstract get [K](): string; }",
        "export abstract class A { abstract a: { [K]: string }; }",
        "export abstract class A { abstract accessor [K]: string; }",
        "export default abstract class { abstract [K]: string }",
        "export namespace N { export abstract class A { abstract [K]: string } }",
        "export class A { a = () => { abstract class B { abstract [K]: string } return B; } }",
        "export class A { [K]?(): string; }",
        "export class A { static [K]?(): string; }",
        "export function f(x: { [K]: string }) {}",
        "enum E { A = (null as any as { [K]: 1 }, 1) }",
        "export enum E { A = (null as any as { a: { [K](): 1 } }, 1) }",
        "export const enum E { A = ((x: { [K]: 1 }) => 1).length }",
        "namespace N { export enum E { A = (null as any as { [K]: 1 }, 1) } }",
        "export function g() { enum E { A = (null as any as { [K]: 1 }, 1) } return E; }",
        "export function f(x: { [K]: string }): void; export function f(x: any) {}",
        "export function f(x: any): x is { [K]: string } { return true; }",
        "export function f<K>(x: { [K]: string }) {}",
        "export let v: { [K]: string };",
        "export function f() { let v: { [K]: string } | undefined; return v; }",
        "export const v = {} as { [K]: string };",
        "export const v = {} satisfies { [K]?: string };",
        "export const v = new Map<string, { [K]: string }>();",
        "export namespace N { export type T = { [K]: string }; }",
    ];
    check("import { K } from './k';", &bodies, true);
    check("import { a as K } from './k';", &bodies[..1], true);
    check("import K from './k';", &bodies[..1], true);
    check("import * as K from './k';", &["export type T = { [K.K]: string };"], true);
}

#[test]
fn a_declared_one_does_not() {
    let bodies = [
        "export declare type T = { [K]: string };",
        "export declare interface U { [K]: string }",
        "export declare let v: { [K]: string };",
        "export declare function f(x: { [K]: string }): void;",
        "export declare class A { [K]: string }",
        "export declare class A { a: { [K]: string } }",
        "export declare namespace N { type T = { [K]: string }; }",
        "export declare namespace N { interface T { [K]: string } }",
        "declare global { interface X { [K]: string } }",
        "declare enum E { A = (null as any as { [K]: 1 }, 1) }",
        "declare namespace N { enum E { A = (null as any as { [K]: 1 }, 1) } }",
        "export class A { declare [K]?: string }",
        "export class A { declare a: { [K]: string } }",
        "export declare class A { [K]?(): string }",
    ];
    check("import { K } from './k';", &bodies, false);
}

#[test]
fn a_name_that_is_no_key_does_not() {
    let bodies = [
        "export type T = typeof K;",
        "export type T = { [k: string]: typeof K };",
        "export type T = { [P in keyof typeof K]: string };",
        "export type T = { K: string };",
        "export namespace N { const K = 'k'; export type T = { [K]: string }; }",
    ];
    check("import { K } from './k';", &bodies, false);
    check("import { type K } from './k';", &["export type T = { [K]: string };"], false);
}

/// ngtsc looks for other uses of the class of a `@defer` block everywhere but in
/// types. The members of an interface and of a class are not in one.
#[cfg(feature = "cross_file_elision")]
#[test]
fn a_deferred_class_stays_deferred() {
    let dir = tempfile::TempDir::new().unwrap();
    let deferred = "import { Component } from '@angular/core';
@Component({ selector: 'k-k', template: '' }) export class K { static readonly key = 'k'; }
";
    std::fs::write(dir.path().join("k.ts"), deferred).unwrap();
    for (body, is_deferred) in [
        ("", true),
        ("export type T = { [K.key]: string };", true),
        ("export class A { a?: { [K.key]: string } }", true),
        ("export interface T { a: { [K.key]: string } }", true),
        ("export interface T { [K.key]: string }", false),
        ("export abstract class A { abstract [K.key]: string }", false),
        // Also when it is `declare`d.
        ("export class A { declare [K.key]?: string }", false),
        ("export declare class A { [K.key]?: string }", false),
        ("export declare namespace N { interface A { [K.key]: string } }", false),
        ("export interface A extends Record<string, { [K.key]: string }> {}", true),
    ] {
        let source = format!(
            "import {{ Component }} from '@angular/core';
import {{ K }} from './k';
@Component({{ selector: 'a-a', template: '@defer {{ <k-k/> }}', imports: [K] }}) export class Cmp {{}}
{body}
"
        );
        let file = dir.path().join("a.ts");
        std::fs::write(&file, &source).unwrap();
        let options =
            TransformOptions { resolve_imported_values: true, ..TransformOptions::default() };
        assert_eq!(keeps(file.to_str().unwrap(), &source, &options), !is_deferred, "{body}");
    }
}

/// TypeScript inlines the members of a `const enum`, so that a key has no use of
/// its import. That of a `declare`d one would name what the module doesn't export.
#[cfg(feature = "cross_file_elision")]
#[test]
fn the_member_of_a_const_enum_is_no_use() {
    for (declaration, compiler_options, kept) in [
        ("export declare const enum K { a = 'a' }", "", false),
        ("export const enum K { a = 'a' }", "", false),
        ("export const enum K { a = 'a' }", "\"isolatedModules\": true", true),
        ("export enum K { a = 'a' }", "", true),
    ] {
        let dir = tempfile::TempDir::new().unwrap();
        let tsconfig = dir.path().join("tsconfig.json");
        let config = format!("{{ \"compilerOptions\": {{ {compiler_options} }} }}");
        std::fs::write(&tsconfig, config).unwrap();
        std::fs::write(dir.path().join("k.ts"), declaration).unwrap();
        for body in
            ["export type T = { [K.a]: string };", "export interface U { [K['a']]: string }"]
        {
            let source = format!("import {{ K }} from './k';\n{COMPONENT}{body}\n");
            let file = dir.path().join("a.ts");
            std::fs::write(&file, &source).unwrap();
            for (mode, options) in modes() {
                let options = TransformOptions {
                    resolve_imported_values: true,
                    tsconfig_path: Some(tsconfig.clone()),
                    ..options
                };
                let keeps = keeps(file.to_str().unwrap(), &source, &options);
                assert_eq!(keeps, kept, "{mode}: {declaration} {compiler_options} {body}");
            }
        }
    }
}
