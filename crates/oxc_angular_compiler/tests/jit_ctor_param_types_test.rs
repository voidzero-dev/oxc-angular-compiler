//! JIT `ctorParameters` `type` values, as ngtsc's downlevel decorator
//! transform writes them (`typeReferenceToExpression` in
//! `downlevel_decorators_transform.ts`, unchanged from 19.2.15 to 22.3.0):
//! keyword, literal, array, tuple and function types map to a runtime value
//! (`String`, `Number`, `Boolean`, `Object`, `Array`, `Function`), a union
//! is read after dropping only `null`, and any other annotation is
//! `{ type: undefined }`. A bare `null` entry is only for a parameter with no
//! annotation and no Angular decorator.
//!
//! A global type from TypeScript's lib or `@types/node` with no runtime value
//! (`Partial<T>`, `Record<K, V>`, `Intl.DateTimeFormatOptions`,
//! `NodeJS.Timeout`) is `undefined` too, since ngtsc's checker finds no value
//! for it; a lib class (`Promise`, `Map`, `HTMLElement`) keeps its name. The
//! AOT `ɵsetClassMetadata` ctor parameters drop such a name the same way.
//!
//! Every expectation is the output of `constructorParametersDownlevelTransform`
//! from @angular/compiler-cli@22.3.0 (TypeScript 6.0.3, target ES2022), and of
//! ngtsc full compilation for the `jit: true` component.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, transform_angular_file};

fn transform_with(source: &str, options: &TransformOptions) -> String {
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "test.ts", source, Some(options), None);
    assert!(result.diagnostics.is_empty(), "unexpected diagnostics: {:?}", result.diagnostics);
    result.code.chars().filter(|c| !c.is_whitespace()).collect()
}

fn jit(source: &str) -> String {
    transform_with(source, &TransformOptions { jit: true, ..Default::default() })
}

fn aot(source: &str) -> String {
    transform_with(source, &TransformOptions::default())
}

/// The `type` of each entry, in order (`null` for a bare `null` entry).
fn ctor_types(code: &str) -> Vec<String> {
    let start = code.find("staticctorParameters=()=>[").expect(code) + 26;
    entry_types(code, start, code[start..].find("];").expect(code))
}

/// The `type` of each entry of the `ɵsetClassMetadata` ctor parameters.
fn metadata_types(code: &str) -> Vec<String> {
    let call = code.find("setClassMetadata(").expect(code);
    let start = call + code[call..].find("()=>[").expect(code) + 5;
    entry_types(code, start, code[start..].find("],null)").expect(code))
}

fn entry_types(code: &str, start: usize, len: usize) -> Vec<String> {
    let end = start + len;
    let mut types = Vec::new();
    let mut rest = &code[start..end];
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("null") {
            types.push("null".to_string());
            rest = after;
        } else {
            let after = rest.strip_prefix("{type:").expect(rest);
            let len = after.find([',', '}']).unwrap();
            types.push(after[..len].to_string());
            // Skip to the end of this entry.
            let mut depth = 1;
            let mut i = 0;
            for (index, c) in after.char_indices() {
                match c {
                    '{' | '[' => depth += 1,
                    '}' | ']' => depth -= 1,
                    _ => {}
                }
                if depth == 0 {
                    i = index + 1;
                    break;
                }
            }
            rest = &after[i..];
        }
        rest = rest.strip_prefix(',').unwrap_or(rest);
    }
    types
}

/// Verified against @angular/compiler-cli@22.3.0's JIT transform.
#[test]
fn keyword_literal_array_and_function_types() {
    let code = jit(r"
import { Injectable, Inject } from '@angular/core';
class Dep {}
@Injectable()
export class S {
  constructor(
    a: string, b: number, c: boolean, d: object, e: Dep[], f: [Dep, string], g: () => void, h: new () => Dep,
    i: 'lit', j: 42, k: true, l: false, m: -1, n: 1n, o: `tpl`, p: any, q: unknown, r: void, s: never,
    t: symbol, u: bigint, v: null, w: undefined, x: { a: 1 }, y: readonly Dep[], z: keyof Dep, aa: typeof Dep,
    ab: Dep['x'], ac: this, ad: (string), ae: Dep & Dep,
    an,
    @Inject('t') ao: string,
  ) {}
}
");
    let expected = [
        "String",
        "Number",
        "Boolean",
        "Object",
        "Array",
        "Array",
        "Function",
        "Function",
        "String",
        "Number",
        "Boolean",
        "Boolean",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "null",
        "String",
    ];
    assert_eq!(ctor_types(&code), expected, "{code}");
    // ngtsc prints `args: ['t',]`, the same value.
    assert!(code.contains(r#"{type:String,decorators:[{type:Inject,args:["t"]}]}"#), "{code}");
}

/// A union drops only `null`; `undefined` stays a member.
/// Verified against @angular/compiler-cli@22.3.0's JIT transform.
#[test]
fn union_types() {
    let code = jit(r"
import { Injectable } from '@angular/core';
class Dep {}
@Injectable()
export class S {
  constructor(
    af: string | null, ag: null | number, ah: string | undefined, ai: (Dep | null),
    aj: Dep | null | undefined, ak: 'a' | 'b', al: true | null, am: string[] | null,
    an: null | Dep, ao: (() => void) | null,
  ) {}
}
");
    let expected = [
        "String",
        "Number",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "Boolean",
        "Array",
        "Dep",
        "undefined",
    ];
    assert_eq!(ctor_types(&code), expected, "{code}");
}

/// A rest parameter's annotation goes through the same mapping.
/// Verified against @angular/compiler-cli@22.3.0's JIT transform.
#[test]
fn rest_parameter_types() {
    let code = jit(r"
import { Injectable } from '@angular/core';
@Injectable()
export class S { constructor(a: number, ...rest: string[]) {} }
@Injectable()
export class T { constructor(...rest: Partial<S>[] | null) {} }
@Injectable()
export class U { constructor(...rest: Partial<S>) {} }
");
    assert!(code.contains("ctorParameters=()=>[{type:Number},{type:Array}]"), "{code}");
    assert!(code.contains("ctorParameters=()=>[{type:Array}]"), "{code}");
    assert!(code.contains("ctorParameters=()=>[{type:undefined}]"), "{code}");
}

/// Verified against @angular/compiler-cli@22.3.0's JIT transform.
#[test]
fn lib_types_without_a_value_are_undefined() {
    let code = jit(r"
import { Injectable } from '@angular/core';
class Dep {}
@Injectable()
export class S {
  constructor(
    a: Partial<Dep>, b: Record<string, Dep>, c: Readonly<Dep>, d: Pick<Dep, never>, e: Omit<Dep, never>,
    f: ReturnType<() => Dep>, g: ReadonlyArray<Dep>, h: PromiseLike<Dep>, i: Iterable<Dep>, j: Required<Dep>,
    k: Intl.DateTimeFormatOptions, l: PropertyKey, m: Console, n: Partial<Dep> | null,
    o: Promise<Dep>, p: Map<string, Dep>, q: HTMLElement, r: Date, s: Window, t: Event, u: Intl.DateTimeFormat,
    v: Array<Dep>, w: Set<Dep>, x: Error, y: Function, z: Object,
  ) {}
}
");
    let expected = [
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "Promise",
        "Map",
        "HTMLElement",
        "Date",
        "Window",
        "Event",
        "Intl.DateTimeFormat",
        "Array",
        "Set",
        "Error",
        "Function",
        "Object",
    ];
    assert_eq!(ctor_types(&code), expected, "{code}");
}

/// A file binding named like a lib type is that binding: an import, a
/// top-level class, or a class declared in an enclosing function.
/// Verified against @angular/compiler-cli@22.3.0's JIT transform, with
/// `./partial` exporting `class Partial<T>`.
#[test]
fn file_bindings_shadow_lib_types() {
    let code = jit(r"
import { Injectable } from '@angular/core';
import { Partial } from './partial';
class Record {}
@Injectable()
export class S {
  constructor(a: Partial<number>, b: Record, c: Readonly<number>) {}
}
export function f() {
  class Readonly {}
  @Injectable()
  class Inner { constructor(c: Readonly, d: Pick<Inner, never>) {} }
  return Inner;
}
");
    assert!(
        code.contains("ctorParameters=()=>[{type:Partial},{type:Record},{type:undefined}]"),
        "{code}"
    );
    assert!(code.contains("ctorParameters=()=>[{type:Readonly},{type:undefined}]"), "{code}");
}

/// A `jit: true` component in an AOT build is lowered the same way.
/// Verified against @angular/compiler-cli@22.3.0 ngtsc full compilation.
#[test]
fn jit_forced_component() {
    let code = aot(r"
import { Component } from '@angular/core';
class Dep {}
@Component({ selector: 'x-y', template: '', jit: true })
export class C {
  constructor(a: string, b: Partial<Dep>, c: Dep[], d: Dep, e: 'x' | 'y') {}
}
");
    assert_eq!(ctor_types(&code), ["String", "undefined", "Array", "Dep", "undefined"], "{code}");
}

/// The `jit: true` path reads only top-level classes: the file's imports and
/// top-level declarations shadow lib types.
/// Verified against @angular/compiler-cli@22.3.0 ngtsc full compilation, with
/// `./partial` exporting `class Partial<T>`.
#[test]
fn jit_forced_component_shadowed_lib_types() {
    let code = aot(r"
import { Component } from '@angular/core';
import { Partial } from './partial';
class Record {}
@Component({ selector: 'x-y', template: '', jit: true })
export class C {
  constructor(a: Partial<number>, b: Record, c: Readonly<number>, d: Intl.DateTimeFormatOptions, e: Intl.DateTimeFormat) {}
}
");
    assert_eq!(
        ctor_types(&code),
        ["Partial", "Record", "undefined", "undefined", "Intl.DateTimeFormat"],
        "{code}"
    );
}

/// In a type, a value-only top-level binding doesn't shadow the lib type.
/// Verified against @angular/compiler-cli@22.3.0 ngtsc full compilation.
#[test]
fn jit_forced_component_value_bindings_do_not_shadow() {
    let code = aot(r"
import { Component } from '@angular/core';
class Dep {}
const Record = 1;
function Readonly(x?: any) { return x; }
let Pick = 2;
@Component({ selector: 'x-y', template: '', jit: true })
export class C { constructor(a: Record<string, Dep>, b: Readonly<Dep>, c: Pick<Dep, never>) {} }
");
    assert_eq!(ctor_types(&code), ["undefined", "undefined", "undefined"], "{code}");
}

/// Type-only globals of `@types/node`; `Buffer` has a value.
/// Verified against @angular/compiler-cli@22.3.0's JIT transform and ngtsc
/// full compilation, with `types: ["node"]` (@types/node 24.1.0).
#[test]
fn node_types_without_a_value_are_undefined() {
    let source = r"
import { Injectable } from '@angular/core';
@Injectable()
export class T {
  constructor(a: NodeJS.Timeout, b: NodeJS.ProcessEnv, c: BufferEncoding, d: NodeRequire, e: Buffer) {}
}
";
    let expected = ["undefined", "undefined", "undefined", "undefined", "Buffer"];
    let code = jit(source);
    assert_eq!(ctor_types(&code), expected, "{code}");
    let code = aot(source);
    assert_eq!(metadata_types(&code), expected, "{code}");
}

/// A `declare global` interface only merges with the lib type; a `var`
/// there gives the name a value. `Iterator` has no value in the ES2022 lib,
/// `StyleMedia` is only in TypeScript 5.x, `GPUError` is a lib class.
/// Verified against @angular/compiler-cli@22.3.0's JIT transform and ngtsc
/// full compilation, with `./partial` exporting `class Partial<T>` and
/// `types: ["node"]`.
#[test]
fn declare_global_and_shadowing() {
    let source = r"
import { Injectable } from '@angular/core';
import { Partial } from './partial';
class Dep {}
class Record {}
const Readonly = 1;
declare global {
  interface ArrayLike<T> { extra?: 1 }
  var PromiseLike: any;
  namespace NodeJS { interface ProcessEnv { FOO?: string } }
}
@Injectable()
export class F {
  constructor(
    a: Partial<Dep>, b: Record, c: Readonly<Dep>, d: ArrayLike<Dep>, e: PromiseLike<Dep>,
    f: NodeJS.ProcessEnv, g: Iterator<Dep>, h: StyleMedia, i: GPUError,
  ) {}
}
";
    let code = jit(source);
    assert_eq!(
        ctor_types(&code),
        [
            "Partial",
            "Record",
            "undefined",
            "undefined",
            "PromiseLike",
            "undefined",
            "undefined",
            "undefined",
            "GPUError"
        ],
        "{code}"
    );
    let code = aot(source);
    // The import is read through its module (`i1.Partial`) in AOT.
    assert_eq!(
        metadata_types(&code)[1..],
        [
            "Record",
            "undefined",
            "undefined",
            "PromiseLike",
            "undefined",
            "undefined",
            "undefined",
            "GPUError"
        ],
        "{code}"
    );
}

/// The AOT `ɵsetClassMetadata` ctor parameters: keyword and array types are
/// already `undefined` there; a lib type with no value is `undefined` too.
/// Verified against @angular/compiler-cli@22.3.0 ngtsc full compilation.
#[test]
fn aot_class_metadata_lib_types() {
    let code = aot(r"
import { Injectable } from '@angular/core';
class Dep {}
@Injectable()
export class F {
  constructor(
    a: string, b: Partial<Dep>, c: Dep[], d: Dep | null, e: ArrayLike<Dep>,
    f: Intl.DateTimeFormatOptions, g: Promise<Dep>,
  ) {}
}
");
    assert_eq!(
        metadata_types(&code),
        ["undefined", "undefined", "undefined", "Dep", "undefined", "undefined", "Promise"],
        "{code}"
    );
}

/// A value in a `declare global` namespace only counts for that member:
/// `NodeJS.Timeout` stays a lib interface next to `var marker`, and is a
/// value once the block declares `var Timeout`.
/// Verified against @angular/compiler-cli@22.3.0's JIT transform and ngtsc
/// full compilation, with `types: ["node"]`.
#[test]
fn declare_global_namespace_members() {
    let source = r"
import { Injectable } from '@angular/core';
declare global {
  namespace NodeJS { var marker: number; interface ProcessEnv { FOO?: string } }
}
@Injectable()
export class S {
  constructor(a: NodeJS.Timeout, b: NodeJS.ProcessEnv) {}
}
";
    assert_eq!(ctor_types(&jit(source)), ["undefined", "undefined"]);
    assert_eq!(metadata_types(&aot(source)), ["undefined", "undefined"]);

    let source = r"
import { Injectable } from '@angular/core';
declare global {
  namespace NodeJS { var Timeout: any; interface ProcessEnv { FOO?: string } }
}
@Injectable()
export class S {
  constructor(a: NodeJS.Timeout, b: NodeJS.ProcessEnv, c: NodeJS.Immediate) {}
}
";
    let expected = ["NodeJS.Timeout", "undefined", "undefined"];
    assert_eq!(ctor_types(&jit(source)), expected);
    assert_eq!(metadata_types(&aot(source)), expected);
}

/// In a type, a namespace (or a function merged with one) doesn't shadow a
/// lib type, and a class doesn't shadow the namespace of `Intl.X`; an
/// interface merged with a namespace does shadow it.
/// Verified against @angular/compiler-cli@22.3.0's JIT transform and ngtsc
/// full compilation.
#[test]
fn namespaces_do_not_shadow_lib_types() {
    let source = r"
import { Injectable } from '@angular/core';
class Dep {}
namespace Partial { export const x = 1; }
declare namespace Readonly { interface X {} }
class Intl {}
module Pick { export const y = 2; }
@Injectable()
export class S {
  constructor(a: Partial<Dep>, b: Readonly<Dep>, c: Intl.DateTimeFormatOptions, d: Pick<Dep, never>, f: Intl) {}
}
";
    let expected = ["undefined", "undefined", "undefined", "undefined", "Intl"];
    assert_eq!(ctor_types(&jit(source)), expected);
    assert_eq!(metadata_types(&aot(source)), expected);

    let code = jit(r"
import { Injectable } from '@angular/core';
class Dep {}
export function f() {
  namespace Partial { export const x = 1; }
  class Readonly<T> {}
  @Injectable()
  class Inner { constructor(a: Partial<Inner>, b: Readonly<Inner>, c: Required<Inner>) {} }
  return Inner;
}
export function g(Partial: any, Record: any) {
  const Readonly = 1;
  function Pick() {}
  namespace Omit { export const z = 1; }
  @Injectable()
  class Inner2 { constructor(a: Partial<Dep>, b: Record<string, Dep>, c: Readonly<Dep>, d: Pick<Dep, never>, e: Omit<Dep, never>) {} }
  return Inner2;
}
export function h() {
  function Pick() {}
  namespace Pick { export const a = 1; }
  class Intl {}
  namespace Readonly { export const b = 1; }
  interface Readonly<T> { z: T }
  @Injectable()
  class Inner3 { constructor(a: Pick<Dep, never>, b: Intl.DateTimeFormatOptions, c: Readonly<Dep>, d: Partial<Dep>) {} }
  return Inner3;
}
");
    assert!(
        code.contains("ctorParameters=()=>[{type:undefined},{type:Readonly},{type:undefined}]"),
        "{code}"
    );
    assert!(
        code.contains(
            "ctorParameters=()=>[{type:undefined},{type:undefined},{type:undefined},{type:undefined},{type:undefined}]"
        ),
        "{code}"
    );
    assert!(
        code.contains(
            "ctorParameters=()=>[{type:undefined},{type:undefined},{type:Readonly},{type:undefined}]"
        ),
        "{code}"
    );
}

/// The JIT transform finds no declaration for `globalThis`, so any
/// `globalThis.X` is `undefined`. AOT keeps `globalThis.X` unless `X` is a
/// lib type with no value.
/// Verified against @angular/compiler-cli@22.3.0's JIT transform and ngtsc
/// full compilation, with `types: ["node"]`.
#[test]
fn global_this_types() {
    let source = r"
import { Injectable } from '@angular/core';
class Dep {}
declare global { var Readonly: any; }
@Injectable()
export class S {
  constructor(a: globalThis.Partial<Dep>, b: globalThis.Promise<Dep>, c: globalThis.Intl.DateTimeFormatOptions, d: globalThis.NodeJS.Timeout, e: globalThis.Readonly<Dep>, f: globalThis.HTMLElement) {}
}
";
    assert_eq!(ctor_types(&jit(source)), ["undefined"; 6]);
    assert_eq!(
        metadata_types(&aot(source)),
        [
            "undefined",
            "globalThis.Promise",
            "undefined",
            "undefined",
            "globalThis.Readonly",
            "globalThis.HTMLElement"
        ]
    );

    let code = aot(r"
import { Component } from '@angular/core';
class Dep {}
declare global { var Readonly: any; }
@Component({ selector: 'x-y', template: '', jit: true })
export class C {
  constructor(a: globalThis.Partial<Dep>, b: globalThis.Promise<Dep>, c: globalThis.Intl.DateTimeFormatOptions, e: globalThis.Readonly<Dep>, f: globalThis.HTMLElement, g: Promise<Dep>) {}
}
");
    assert_eq!(
        ctor_types(&code),
        ["undefined", "undefined", "undefined", "undefined", "undefined", "Promise"],
        "{code}"
    );
}
