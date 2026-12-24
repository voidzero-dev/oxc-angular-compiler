//! Whole-file JIT output strips TypeScript itself, so two TypeScript lowerings
//! have to come out right:
//!
//! - A `declare const enum` has no runtime object: TypeScript inlines its
//!   member reads (`E.A` -> `1 /* E.A */`). A `const enum` with a body keeps
//!   its object and its reads, as TypeScript emits it under `isolatedModules`.
//! - A class exported from a namespace becomes `let X = class X` plus an
//!   export onto the namespace object. When the body declares a value named
//!   like the namespace, TypeScript renames the namespace's parameter
//!   (`(function (N_1) { ... N_1.X = X; })`) and exports through it. oxc's
//!   namespace lowering names that parameter `_N`.
//!
//! Expected output was checked against TypeScript's emit with ngtsc's JIT
//! transform (`constructorParametersDownlevelTransform`, @angular/compiler-cli
//! 22.3.0, the transform the Angular CLI uses for JIT), and the namespace
//! objects were compared at runtime. The `/* E.A */` comments and the
//! parameter names are TypeScript's own and differ here.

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

/// The class `C` with a `Dep` constructor, lowered.
fn lowered(name: &str) -> String {
    format!(
        "let{name}=class{name}{{constructor(d){{}}staticctorParameters=()=>[{{type:Dep}}];}};\
         {name}=__decorate([Injectable()],{name});"
    )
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

/// TypeScript inlines a key written as a plain template too:
/// `q = 1 /* DE["A"] */ + 1 /* DE[`A`] */`, `x = 1`, `o = "b"`. Other
/// objects keep the template: `obj[`a`]`.
#[test]
fn declare_const_enum_template_keys_are_inlined() {
    let code = jit(r#"
declare const enum DE { A = 1, B = 'b' }
const obj = {a: 1};
export const q = DE["A"] + DE[`A`];
export const s = obj[`a`];
@Injectable()
export class C { x = DE[`A`]; o = DE?.[`B`]; constructor(d: Dep) {} }
"#);
    assert!(code.contains("exportconstq=1+1;exportconsts=obj[`a`];"), "{code}");
    assert!(code.contains("letC=classC{x=1;o=\"b\";constructor(d){}"), "{code}");
    assert!(!code.contains("DE"), "{code}");
}

/// TypeScript inlines a read whose enum name sits in parens, `!`,
/// `satisfies` or a cast to `typeof DE`: `a = 1 /* (DE).A */`, `k = "b" /*
/// (DE)[`B`] */`, `x = 1`, `y = "b"`, Inject `args: [1]`. It does not inline
/// through a cast to another type or a parenthesized key: `h = DE.A`, `q =
/// DE.B`, `j = DE[("A")]`.
#[test]
fn declare_const_enum_reads_through_wrappers_are_inlined() {
    let code = jit(r#"
declare const enum DE { A = 1, B = 'b' }
export const a = (DE).A, b = DE!.A, c = (DE!).A, d = (DE)?.A, e = (DE)["A"], f = DE![`A`], g = ((DE)).A, i = (DE satisfies any).A, k = (DE)[`B`];
export const l = (DE as typeof DE).A, m = (<typeof DE>DE).B, n = (DE!)!.A, o = DE!?.[`B`], p = (DE satisfies typeof DE)!.A;
export const h = (<any>DE).A, q = (DE as any).B, j = DE[("A")];
@Injectable() export class ZZ { x = (DE).A; y = DE!.B; constructor(@Inject((DE).A) d: Dep) {} }
"#);
    assert!(code.contains("exportconsta=1,b=1,c=1,d=1,e=1,f=1,g=1,i=1,k=\"b\";"), "{code}");
    assert!(code.contains("exportconstl=1,m=\"b\",n=1,o=\"b\",p=1;"), "{code}");
    assert!(code.contains("exportconsth=DE.A,q=DE.B,j=DE[\"A\"];"), "{code}");
    assert!(code.contains("letZZ=classZZ{x=1;y=\"b\";constructor(d){}"), "{code}");
    assert!(code.contains("{type:Dep,decorators:[{type:Inject,args:[1]}]}"), "{code}");
}

/// TypeScript evaluates a template key in a member initializer like a string
/// key, but not a read through parens or `!`: `a = [1 /* DE.B */, 2, DE.D,
/// DE.E, 1, 3, "x", 1, 1]`. In a plain enum the initializer is emitted, so it
/// is inlined there: `RE[RE["X"] = 1 /* (DE).A */] = "X"`.
#[test]
fn declare_const_enum_template_keys_in_initializers_are_evaluated() {
    let code = jit(r#"
declare const enum DE { A = 1, B = DE[`A`], C = DE["A"] + 1, D = (DE).A, E = DE!.A, F = (A), G = DE[`B`] + DE[`C`], H = `x`, I = DE[`H`] }
declare const enum DF { A = 1, B = DF?.A, C = DF?.[`A`] }
enum RE { X = (DE).A, Y = DE![`B`] }
export const a = [DE.B, DE.C, DE.D, DE.E, DE.F, DE.G, DE.I, DF.B, DF.C];
@Injectable() export class ZZ { r = RE.X; constructor(d: Dep) {} }
"#);
    assert!(code.contains("exportconsta=[1,2,DE.D,DE.E,1,3,\"x\",1,1];"), "{code}");
    assert!(code.contains("RE[RE[\"X\"]=1]=\"X\";RE[RE[\"Y\"]=1]=\"Y\";"), "{code}");
    assert!(code.contains("r=RE.X;"), "{code}");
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

// ---------------------------------------------------------------------------
// Namespaces whose body declares the namespace's name
// ---------------------------------------------------------------------------

/// TypeScript: `(function (N_1) { let N = class N {...}; N = __decorate(...);
/// N_1.N = N; })(N || (N = {}))`. oxc used to leave the class unlowered.
#[test]
fn class_named_like_its_namespace() {
    let code = jit(r"
namespace N { @Injectable() export class N { constructor(d: Dep) {} } }
export const r = N;
");
    assert!(
        code.contains(&format!("letN;(function(_N){{{}_N.N=N;}})(N||(N={{}}));", lowered("N"))),
        "{code}"
    );
}

/// TypeScript: `(function (N_1) { const N = 1; let C = ...; N_1.C = C; })`.
#[test]
fn value_named_like_its_namespace() {
    let code = jit(r#"
namespace N { const N = 1; @Component({selector: "c", template: ""}) export class C { constructor(d: Dep) {} } }
export const r = N;
"#);
    assert!(
        code.contains(
            "(function(_N){constN=1;letC=classC{constructor(d){}staticctorParameters=()=>[{type:Dep}];};\
             C=__decorate([Component({selector:\"c\",template:\"\"})],C);_N.C=C;})(N||(N={}));"
        ),
        "{code}"
    );
}

/// TypeScript exports `Y` through the outer parameter (`NS_1.Y = Y`) and `X`
/// through the inner one (`NS.X = X`). oxc used to export `Y` onto the inner
/// namespace (`NS.Y = Y` with the inner `let NS`).
#[test]
fn nested_namespace_named_like_its_parent() {
    let code = jit(r"
export namespace NS {
  export namespace NS { @Injectable() export class X { constructor(d: Dep) {} } }
  @Injectable() export class Y { constructor(d: Dep) {} }
}
");
    assert!(
        code.contains(&format!(
            "exportletNS;(function(_NS){{letNS;(function(_NS2){{{}NS.X=X;}})(NS||(NS=_NS.NS||(_NS.NS={{}})));\
             {}_NS.Y=Y;}})(NS||(NS={{}}));",
            lowered("X"),
            lowered("Y")
        )),
        "{code}"
    );
}

/// Three levels named `N`: TypeScript exports through `N`, `N_2` and `N_1`.
#[test]
fn three_namespaces_with_one_name() {
    let code = jit(r"
export namespace N {
  export namespace N {
    export namespace N { @Injectable() export class C { constructor(d: Dep) {} } }
    @Injectable() export class D { constructor(d: Dep) {} }
  }
  @Injectable() export class E { constructor(d: Dep) {} }
}
");
    assert!(
        code.contains(&format!(
            "(function(_N3){{{}N.C=C;}})(N||(N=_N2.N||(_N2.N={{}})));{}_N2.D=D;}})(N||(N=_N.N||(_N.N={{}})));\
             {}_N.E=E;}})(N||(N={{}}));",
            lowered("C"),
            lowered("D"),
            lowered("E")
        )),
        "{code}"
    );
}

/// Every runtime value named `N` in the body makes TypeScript use `N_1`: an
/// enum, a function, a `var` in a block (it is function-scoped), an import
/// alias, an exported `const`. In a merged namespace, only the declaration
/// whose body has one.
#[test]
fn other_values_named_like_the_namespace() {
    let class = lowered("C");
    for (body, kept) in [
        (
            "export enum N { A }",
            "letN=/*@__PURE__*/function(N){N[N[\"A\"]=0]=\"A\";returnN;}(_N.N||{});_N.N=N;",
        ),
        ("function N() {}", "functionN(){}"),
        ("if (Math.random()) { var N = 1; }", "if(Math.random()){varN=1;}"),
        ("import N = Other; export const z = N.z;", "varN=Other;constz=_N.z=N.z;"),
        // TypeScript writes no alias without a use, but still `N_1`.
        ("import N = Other;", ""),
        ("export const N = 1;", "constN=_N.N=1;"),
        ("const enum N { A }", "letN=/*@__PURE__*/function(N){N[N[\"A\"]=0]=\"A\";returnN;}({});"),
    ] {
        let code = jit(&format!(
            "namespace Other {{ export const z = 1; }}\n\
             namespace N {{ {body} @Injectable() export class C {{ constructor(d: Dep) {{}} }} }}\n\
             export const r = N;"
        ));
        assert!(
            code.contains(&format!("(function(_N){{{kept}{class}_N.C=C;}})(N||(N={{}}));")),
            "{body}: {code}"
        );
    }

    let code = jit(r"
namespace N { @Injectable() export class C { constructor(d: Dep) {} } }
namespace N { const N = 1; @Injectable() export class D { constructor(d: Dep) {} } }
export const r = N;
");
    assert!(
        code.contains(&format!(
            "(function(_N){{{}N.C=C;}})(N||(N={{}}));(function(_N2){{constN=1;{}_N2.D=D;}})(N||(N={{}}));",
            lowered("C"),
            lowered("D")
        )),
        "{code}"
    );
}

/// A runtime value merged with an ambient declaration of the same name still
/// shadows the namespace: TypeScript exports through `N_1` for each of these
/// and the namespace object ends up as `{C}` (`{C, N: {w}}` for the inner
/// namespace). oxc used to export onto the local value (`N.C = C`).
#[test]
fn values_merged_with_ambient_declarations_named_like_the_namespace() {
    let class = lowered("C");
    for (body, kept) in [
        (
            "class N { static z = 1; } declare namespace N { const q: number; }",
            "classN{staticz=1;}",
        ),
        (
            "function N() { return 1; } declare namespace N { const q: number; }",
            "functionN(){return1;}",
        ),
        (
            "enum N { A } declare namespace N { const q: number; }",
            "letN=/*@__PURE__*/function(N){N[N[\"A\"]=0]=\"A\";returnN;}({});",
        ),
        ("declare var N: number; var N = 1;", "varN=1;"),
        (
            "export namespace N { export const w = 2; } export declare namespace N { const q: number; }",
            "letN;(function(_N2){constw=_N2.w=2;})(N||(N=_N.N||(_N.N={})));",
        ),
    ] {
        let code = jit(&format!(
            "namespace N {{ {body} @Injectable() export class C {{ constructor(d: Dep) {{}} }} }}\nexport const r = N;"
        ));
        assert!(
            code.contains(&format!("(function(_N){{{kept}{class}_N.C=C;}})(N||(N={{}}));")),
            "{body}: {code}"
        );
    }

    // TypeScript: `let N; (function (N) { N[N["B"] = 1] = "B"; })(N || (N = {}));
    // ... N_1.C = C;`. oxc's enum lowering drops the `let N` here (a separate
    // issue), so only the export is checked.
    let code = jit(&format!(
        "namespace N {{ declare enum N {{ A }} enum N {{ B = 1 }} @Injectable() export class C {{ constructor(d: Dep) {{}} }} }}\nexport const r = N;"
    ));
    assert!(code.contains(&format!("{class}_N.C=C;}})(N||(N={{}}));")), "{code}");
}

/// A type or an ambient declaration named `N` leaves no binding, so `N` is
/// still the namespace: TypeScript emits `N.C = C` for an interface, a type
/// alias and a namespace of types (for the ambient ones it renames to `N_1`,
/// the same object). Each of these used to leave the class unlowered.
#[test]
fn types_and_ambient_declarations_named_like_the_namespace() {
    let class = lowered("C");
    for body in [
        "export interface N {}",
        "type N = string;",
        "export namespace N { export interface I {} }",
        "export declare namespace N { const q: number; }",
        "declare const N: number;",
        "export declare class N {}",
    ] {
        let code = jit(&format!(
            "namespace N {{ {body} @Injectable() export class C {{ constructor(d: Dep) {{}} }} }}\nexport const r = N;"
        ));
        assert!(
            code.contains(&format!("(function(_N){{{class}N.C=C;}})(N||(N={{}}));")),
            "{body}: {code}"
        );
    }

    // TypeScript: `x = 1 /* N.A */`.
    let code = jit(r"
namespace N { declare const enum N { A = 1 } @Injectable() export class C { x = N.A; constructor(d: Dep) {} } }
export const r = N;
");
    assert!(code.contains("letC=classC{x=1;constructor(d){}"), "{code}");
    assert!(code.contains("N.C=C;})(N||(N={}));"), "{code}");
}

/// No same-name value in the body: the export goes through the namespace's
/// name as before, for a name used only deeper down, a class, enum or
/// function merged with the namespace, merged namespaces and `A.B`.
#[test]
fn namespaces_without_a_shadow_keep_their_name() {
    let class = lowered("C");
    for (before, body) in [
        ("", "export namespace M { export const N = 1; }"),
        ("", "{ const N = 2; }"),
        ("enum N { A }", ""),
        ("function N() {}", ""),
        ("class N { static z = 1; }", ""),
        ("namespace N { export const a = 1; }", ""),
    ] {
        let code = jit(&format!(
            "{before}\nnamespace N {{ {body} @Injectable() export class C {{ constructor(d: Dep) {{}} }} }}\nexport const r = N;"
        ));
        assert!(
            code.contains(&format!("{class}N.C=C;}})(N||(N={{}}));")),
            "{before}{body}: {code}"
        );
    }

    let code = jit(r"
namespace A.B { export const q = 1; }
namespace A.B { @Injectable() export class W { constructor(d: Dep) {} } }
namespace N.N { @Injectable() export class C { constructor(d: Dep) {} } }
");
    assert!(
        code.contains(&format!(
            "(function(_B2){{{}B.W=W;}})(B||(B=_A2.B||(_A2.B={{}})));",
            lowered("W")
        )),
        "{code}"
    );
    assert!(
        code.contains(&format!("(function(_N2){{{class}N.C=C;}})(N||(N=_N.N||(_N.N={{}})));")),
        "{code}"
    );
}

/// The source map path prints the same code.
#[test]
fn shadowed_namespace_with_a_source_map() {
    let body = r"
namespace N { @Injectable() export class N { constructor(d: Dep) {} } }
export const r = N;
";
    assert_eq!(transform(body, true), transform(body, false));
}

/// TypeScript reads and writes such a variable as `Counter.count`. oxc's
/// transformer doesn't, so `Counter.count` would stay 0. In AOT mode the build
/// fails with the same error, from Vite's transform.
#[test]
fn a_variable_a_namespace_exports_is_an_error() {
    let source = r"import { Injectable } from '@angular/core';
@Injectable() export class A { a = [Counter.next(), Counter.count]; }
export namespace Counter {
  export let count = 0;
  export const step = 1;
  export function next() { return (count += step); }
}
@Injectable() export class B {}
declare namespace Ambient { export let count: number; }
";
    for sourcemap in [false, true] {
        let allocator = Allocator::default();
        let options = TransformOptions { jit: true, sourcemap, ..Default::default() };
        let result = transform_angular_file(&allocator, "test.ts", source, Some(&options), None);
        assert!(result.has_errors());
        let [error] = result.diagnostics.as_slice() else { panic!("{:?}", result.diagnostics) };
        assert!(error.message.starts_with("Namespaces exporting non-const"), "{error:?}");
        let [label] = error.labels.as_slice() else { panic!("{error:?}") };
        let span = label.span();
        assert_eq!(&source[span.start as usize..span.end as usize], "count = 0");
    }
}
