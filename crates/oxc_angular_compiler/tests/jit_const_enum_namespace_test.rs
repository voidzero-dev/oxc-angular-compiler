//! Whole-file JIT output strips TypeScript itself, so TypeScript's lowerings
//! have to come out right:
//!
//! - A `declare const enum` has no runtime object: TypeScript inlines its
//!   member reads (`E.A` -> `1 /* E.A */`). A `const enum` with a body keeps
//!   its object and its reads, as TypeScript emits it under `isolatedModules`.
//!
//! Expected output was checked against TypeScript's emit with ngtsc's JIT
//! transform (`constructorParametersDownlevelTransform`, @angular/compiler-cli
//! 22.3.0, the transform the Angular CLI uses for JIT), and the namespace
//! objects were compared at runtime. The `/* E.A */` comments are
//! TypeScript's own and differ here.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, transform_angular_file};

const PRELUDE: &str = r"
import {Injectable, Inject, Input, Component, InjectionToken} from '@angular/core';
const T = new InjectionToken<string>('t');
class Dep {}
";

fn compact(code: &str) -> String {
    code.chars().filter(|c| !c.is_whitespace()).collect()
}

fn transform(body: &str, sourcemap: bool) -> String {
    let allocator = Allocator::default();
    let options = TransformOptions { jit: true, sourcemap, ..Default::default() };
    let source = format!("{PRELUDE}{body}");
    let result = transform_angular_file(&allocator, "test.ts", &source, Some(&options), None);
    assert!(result.diagnostics.is_empty(), "unexpected diagnostics: {:?}", result.diagnostics);
    result.code
}

fn jit(body: &str) -> String {
    compact(&transform(body, false))
}

// ---------------------------------------------------------------------------
// `declare const enum`
// ---------------------------------------------------------------------------

/// TypeScript (no `isolatedModules`) emits `a = 1 /* DE.A */`, `p = [0, 1,
/// 10, 11]`, `z = [3, 11]`, `host: {'[x]': `${1}`}`, `v = "b"`, `o = 1`,
/// `t = 1 + "b"`, and drops the declarations. oxc used to leave `DE.A`, a
/// `ReferenceError` since nothing defines `DE`.
#[test]
fn declare_const_enum_reads_are_inlined() {
    let code = jit(r"
declare const enum DE { A = 1, B = 'b', D = A << 3, N = -1 }
declare const enum Auto { P, Q, R = 10, S }
declare const enum DE { M = 7 }
declare const enum Ref { Z = Auto.Q + 2, W = Auto.S }
@Component({selector: 'c', template: '', host: {'[x]': `${DE.A}`}})
export class C {
  a = DE.A;
  b = DE.B;
  d = DE.D;
  n = DE.N;
  m = DE.M;
  p = [Auto.P, Auto.Q, Auto.R, Auto.S];
  z = [Ref.Z, Ref.W];
  o = DE?.A;
  constructor(@Inject(T) t: Dep) {}
}
export const v = DE['B'];
export const t = (DE.A as number) + DE.B!;
");
    assert!(
        code.contains(
            "letC=classC{a=1;b=\"b\";d=8;n=-1;m=7;p=[0,1,10,11];z=[3,11];o=1;constructor(t){}"
        ),
        "{code}"
    );
    assert!(code.contains("host:{\"[x]\":`${1}`}"), "{code}");
    assert!(code.contains("exportconstv=\"b\";exportconstt=1+\"b\";"), "{code}");
    assert!(!code.contains("DE") && !code.contains("Auto") && !code.contains("Ref."), "{code}");
}

/// Inside a namespace the enum is read by its own name: TypeScript emits
/// `NS.k = 5 /* E.K */`.
#[test]
fn declare_const_enum_in_a_namespace_is_inlined() {
    let code = jit(r"
namespace NS {
  export declare const enum E { K = 5 }
  export const k = E.K;
  @Injectable() export class C { constructor(d: Dep) {} }
}
");
    assert!(code.contains("constk=_NS.k=5;"), "{code}");
    assert!(!code.contains("E.K"), "{code}");
}

/// A `const enum` with a body, or a plain `enum`, keeps its object, and a
/// `declare enum` its reads, as TypeScript emits them under `isolatedModules`:
/// `var CE; (function (CE) { ... })(CE || (CE = {}))` and `x = CE.X`.
#[test]
fn const_enum_with_a_body_keeps_its_object() {
    let code = jit(r"
const enum CE { X = 2, Y = 'y' }
enum RE { R = 3 }
declare enum Amb { G = 4 }
@Injectable()
export class C { x = CE.X; r = RE.R; g = Amb.G; constructor(d: Dep) {} }
");
    assert!(
        code.contains("varCE=/*@__PURE__*/function(CE){CE[CE[\"X\"]=2]=\"X\";CE[\"Y\"]=\"y\";returnCE;}(CE||{});"),
        "{code}"
    );
    assert!(code.contains("x=CE.X;r=RE.R;g=Amb.G;"), "{code}");
}
