//! AOT output inlines reads of the file's own ambient `const enum`s, as
//! TypeScript (without `isolatedModules`) does: nothing defines them at
//! runtime, and a bundler's TypeScript strip (Vite 8's `transformWithOxc`)
//! leaves `NS.E.K` and `T.A` as they are. No option is needed: the file
//! holds everything. Expectations from @angular/compiler-cli 22.3.0 (full
//! and partial, TypeScript 6.0.3).

use oxc_allocator::Allocator;
use oxc_angular_compiler::{CompilationMode, TransformOptions};

const SOURCE: &str = "import { Component, Inject } from '@angular/core';
declare const enum T { A = 1, B = -2 }
export namespace NS { export declare const enum E { K = 5, S = 'tok' } export const x = E.K; }
declare namespace DN { const enum E2 { L = 6 } namespace Deep { const enum E3 { M = 7 } } }
declare global { const enum G { A = 1 } }
namespace NS2.Sub { export declare const enum E4 { Q = 9 } }
@Component({
  selector: 'c',
  template: '',
  providers: [{ provide: 'k', useValue: NS.E.K }, { provide: 'b', useValue: T.B.toFixed() }],
})
export class Cmp {
  a = NS.E.K;
  b = DN.E2.L;
  c = G.A;
  d = DN.Deep.E3.M;
  e = NS2.Sub.E4.Q;
  f = NS.E['K'];
  t = T.A;
  n = T.B.toString();
  s() { const NS = { E: { K: 1 } }; return NS.E.K; }
  constructor(@Inject(NS.E.S) tok: string) {}
}";

fn compile(mode: CompilationMode) -> String {
    let options = TransformOptions { compilation_mode: mode, ..Default::default() };
    let allocator = Allocator::default();
    let result = oxc_angular_compiler::transform_angular_file(
        &allocator,
        "a.ts",
        SOURCE,
        Some(&options),
        None,
    );
    assert!(!result.has_errors(), "unexpected errors: {:?}", result.diagnostics);
    result.code
}

fn assert_contains(code: &str, expected: &str) {
    assert!(code.contains(expected), "Expected `{expected}` in:\n{code}");
}

/// ngtsc: `a = 5 /* NS.E.K */; b = 6 /* DN.E2.L */; c = 1 /* G.A */;
/// d = 7 /* DN.Deep.E3.M */; e = 9 /* NS2.Sub.E4.Q */; f = 5 /* NS.E['K'] */;
/// t = 1 /* T.A */; n = (-2 /* T.B */).toString();`, `NS.x = 5 /* E.K */`
/// inside the namespace, and `useValue: 5 /* NS.E.K */`,
/// `useValue: (-2 /* T.B */).toFixed()` in the providers. A local `NS`
/// shadowing the namespace keeps its read. The `@Inject(NS.E.S)` token is
/// the string: `ɵɵdirectiveInject("tok" /* NS.E.S */)`, `args: ["tok"]`.
#[test]
fn own_ambient_const_enum_reads_are_inlined() {
    for mode in [CompilationMode::Full, CompilationMode::Partial] {
        let code = compile(mode);
        for expected in [
            "a = 5 /* NS.E.K */;",
            "b = 6 /* DN.E2.L */;",
            "c = 1 /* G.A */;",
            "d = 7 /* DN.Deep.E3.M */;",
            "e = 9 /* NS2.Sub.E4.Q */;",
            "f = 5 /* NS.E['K'] */;",
            "t = 1 /* T.A */;",
            "n = (-2 /* T.B */).toString();",
            "export const x = 5 /* E.K */;",
            "return NS.E.K;",
        ] {
            assert_contains(&code, expected);
        }
        let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        assert_contains(&compact, "{provide:\"k\",useValue:5}");
        assert_contains(&compact, "{provide:\"b\",useValue:(-2).toFixed()}");
        assert_contains(&compact, "args:[\"tok\"]");
        assert!(!compact.contains("Inject(NS.E.S)"), "{code}");
        if mode == CompilationMode::Full {
            assert_contains(&compact, "i0.ɵɵdirectiveInject(\"tok\")");
        } else {
            assert_contains(&compact, "deps:[{token:\"tok\"}]");
        }
    }
}

const ALIASES: &str = "import { Injectable } from '@angular/core';
export namespace NS { export declare const enum E { K = 5 } export const z = 1; }
declare const enum T { A = 7 }
import N2 = NS;
import E3 = NS.E;
import N4 = N2;
import T2 = T;
import Z = NS;
@Injectable()
export class S { a = N2.E.K; b = E3.K; c = N4.E['K']; d = T2.A; z = Z.z; e = Z.E.K; }";

fn compile_source(source: &str, options: &TransformOptions) -> String {
    let allocator = Allocator::default();
    let result = oxc_angular_compiler::transform_angular_file(
        &allocator,
        "a.ts",
        source,
        Some(options),
        None,
    );
    assert!(!result.has_errors(), "unexpected errors: {:?}", result.diagnostics);
    result.code.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Reads through `import X = NS.E` aliases are inlined, and an alias left
/// with no read goes: `var T2 = T` would throw, `T` being ambient. ngtsc
/// 22.3.0 (full, partial and JIT): `a = 5 /* N2.E.K */`, `b = 5 /* E3.K */`,
/// `c = 5 /* N4.E['K'] */`, `d = 7 /* T2.A */`, `e = 5 /* Z.E.K */`; only
/// `var Z = NS` stays, for `z = Z.z`.
#[test]
fn reads_through_aliases_are_inlined() {
    for mode in [CompilationMode::Full, CompilationMode::Partial] {
        let options = TransformOptions { compilation_mode: mode, ..Default::default() };
        let code = compile_source(ALIASES, &options);
        assert_contains(
            &code,
            "a=5/*N2.E.K*/;b=5/*E3.K*/;c=5/*N4.E['K']*/;d=7/*T2.A*/;z=Z.z;e=5/*Z.E.K*/;",
        );
        assert_contains(&code, "importZ=NS;");
        for alias in ["importN2", "importE3", "importN4", "importT2"] {
            assert!(!code.contains(alias), "{alias} in:\n{code}");
        }
    }
    let code = compile_source(ALIASES, &TransformOptions { jit: true, ..Default::default() });
    assert_contains(&code, "a=5;b=5;c=5;d=7;z=Z.z;e=5;");
    assert_contains(&code, "varZ=NS;");
    for alias in ["varN2", "varE3", "varN4", "varT2"] {
        assert!(!code.contains(alias), "{alias} in:\n{code}");
    }
}

/// An alias still named by a constructor parameter type stays: the class
/// metadata and `ctorParameters` print the type. (ngtsc 22.3.0 writes
/// `type: undefined` for it and drops the alias; oxc keeps both, which runs.)
#[test]
fn alias_used_as_a_param_type_stays() {
    let source = "import { Injectable, Inject } from '@angular/core';
export namespace NS { export declare const enum E { K = 5 } export const z = 1; }
import E3 = NS.E;
@Injectable()
export class S { b = E3.K; constructor(@Inject('x') a: E3) {} }";
    let options = TransformOptions::default();
    let code = compile_source(source, &options);
    assert_contains(&code, "b=5/*E3.K*/;");
    assert_contains(&code, "importE3=NS.E;");
    let code = compile_source(source, &TransformOptions { jit: true, ..Default::default() });
    assert_contains(&code, "b=5;");
    assert_contains(&code, "varE3=NS.E;");
}

/// Compiles `source` as `a.ts` and asserts the output parses (as
/// TypeScript: the AOT output keeps the source's types).
fn compile_parsed(source: &str, options: &TransformOptions) -> String {
    let allocator = Allocator::default();
    let result = oxc_angular_compiler::transform_angular_file(
        &allocator,
        "a.ts",
        source,
        Some(options),
        None,
    );
    assert!(!result.has_errors(), "unexpected errors: {:?}", result.diagnostics);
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

/// `code` without its `/* ... */` comments.
fn without_comments(code: &str) -> String {
    let mut out = String::new();
    let mut rest = code;
    while let Some(start) = rest.find("/*") {
        out.push_str(&rest[..start]);
        rest = rest[start..].find("*/").map_or("", |end| &rest[start + end + 2..]);
    }
    out.push_str(rest);
    out
}

const OPERANDS: &str = "import { Component, Input } from '@angular/core';
declare const enum E { N = -2, P = 3 }
@Component({
  selector: 'c',
  template: '',
  providers: [
    { provide: 'a', useValue: E.N ** 2 },
    { provide: 'b', useValue: -E.N },
    { provide: 'c', useValue: E.N!.toFixed() },
    { provide: 'd', useValue: E.N?.toFixed() },
    { provide: 'e', useValue: E.P.toFixed() },
    { provide: 'f', useFactory: () => E.N ** 2 },
  ],
})
export class C {
  @Input({ transform: (v: number) => v ** E.N + E.N ** 2 }) x = 0;
  a = E.N ** 2;
  b = 1 - E.N;
  c = -E.N;
  d = typeof E.N;
  e = E.N.toFixed();
  f = E.P.toFixed();
  g = E.N?.toFixed();
  h = E.N`x`;
  i = new E.N();
  j = E.N!.toFixed();
  l = E.N[0];
  m = E.N();
  n = E.N?.();
  q = 2 ** E.N;
  s = E.P ** 2;
  x2 = - -E.N;
  y = E.N?.[0];
}";

/// A negative member's inlined value is wrapped where a unary `-` would not
/// parse or would bind differently. ngtsc 22.3.0 (full and partial) writes
/// `a = -2 /* E.N */ ** 2` (a SyntaxError), `c = --2 /* E.N */` (also), and
/// `j = -2 /* E.N */.toFixed()` (which reads `-(2).toFixed()`); oxc writes
/// `(-2 /* E.N */) ** 2`, `- -2 /* E.N */` and `(-2 /* E.N */)!.toFixed()`.
/// The other reads are as ngtsc writes them: `b = 1 - -2 /* E.N */`,
/// `d = typeof -2 /* E.N */`, `e = (-2 /* E.N */).toFixed()`,
/// `f = 3 /* E.P */.toFixed()`, `g = (-2 /* E.N */)?.toFixed()`,
/// `h = (-2 /* E.N */) `x``, `i = new (-2 /* E.N */)()`,
/// `l = (-2 /* E.N */)[0]`, `m = (-2 /* E.N */)()`, `q = 2 ** -2 /* E.N */`,
/// `s = 3 /* E.P */ ** 2`, `y = (-2 /* E.N */)?.[0]`. The decorator
/// arguments printed from the AST (`ɵcmp`, the class metadata) take the
/// same parentheses, without the comments.
#[test]
fn negative_members_are_inlined_where_they_parse() {
    for mode in [CompilationMode::Full, CompilationMode::Partial] {
        let options = TransformOptions { compilation_mode: mode, ..Default::default() };
        let code = compile_parsed(OPERANDS, &options);
        for expected in [
            "a = (-2 /* E.N */) ** 2;",
            "b = 1 - -2 /* E.N */;",
            "c = - -2 /* E.N */;",
            "d = typeof -2 /* E.N */;",
            "e = (-2 /* E.N */).toFixed();",
            "f = 3 /* E.P */.toFixed();",
            "g = (-2 /* E.N */)?.toFixed();",
            "h = (-2 /* E.N */)`x`;",
            "i = new (-2 /* E.N */)();",
            "j = (-2 /* E.N */)!.toFixed();",
            "l = (-2 /* E.N */)[0];",
            "m = (-2 /* E.N */)();",
            "n = (-2 /* E.N */)?.();",
            "q = 2 ** -2 /* E.N */;",
            "s = 3 /* E.P */ ** 2;",
            "x2 = - - -2 /* E.N */;",
            "y = (-2 /* E.N */)?.[0];",
        ] {
            assert_contains(&code, expected);
        }
        let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        for expected in [
            "{provide:\"a\",useValue:((-2)**2)}",
            "{provide:\"b\",useValue:--2}",
            "{provide:\"c\",useValue:(-2).toFixed()}",
            "{provide:\"d\",useValue:(-2)?.toFixed()}",
            "{provide:\"e\",useValue:(3).toFixed()}",
            "{provide:\"f\",useFactory:()=>((-2)**2)}",
            "(v)=>((v**-2)+((-2)**2))",
        ] {
            assert_contains(&compact, expected);
        }
        assert!(!without_comments(&compact).contains("E.N"), "{code}");
    }
    let code = compile_parsed(OPERANDS, &TransformOptions { jit: true, ..Default::default() });
    let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    for expected in [
        "a=(-2)**2;",
        "b=1--2;",
        "c=--2;",
        "e=(-2).toFixed();",
        "h=(-2)`x`;",
        "i=new(-2)();",
        "j=(-2).toFixed();",
        "m=(-2)();",
        "useValue:(-2)**2",
        "(v)=>v**-2+(-2)**2",
    ] {
        assert_contains(&compact, expected);
    }
    assert!(!compact.contains("E.N"), "{code}");
}

/// A numeric `@Inject` token read from the file's own `declare const enum`
/// is the number. ngtsc 22.3.0: full `ɵɵdirectiveInject(3 /* T.N */, 8)`,
/// `ɵɵdirectiveInject((-1 /* T.M */))`, partial `deps: [{ token: "tok" /* T.A */ },
/// { token: 3 /* T.N */, optional: true }, { token: (-1 /* T.M */) }]`. oxc
/// leaves out the comments and parentheses, as for the string token.
#[test]
fn numeric_inject_token_of_a_declare_const_enum_is_inlined() {
    let source = "import { Component, Inject, Optional } from '@angular/core';
declare const enum T { A = 'tok', N = 3, M = -1 }
@Component({ selector: 'c', template: '' })
export class C {
  constructor(@Inject(T.A) e: string, @Optional() @Inject(T.N) g: any, @Inject((T.M)) h: any) {}
}";
    let code = compile_source(
        source,
        &TransformOptions { compilation_mode: CompilationMode::Full, ..Default::default() },
    );
    assert_contains(
        &code,
        "i0.ɵɵdirectiveInject(\"tok\"),i0.ɵɵdirectiveInject(3,8),i0.ɵɵdirectiveInject(-1)",
    );
    assert!(!code.contains("Inject(T."), "{code}");
    let code = compile_source(
        source,
        &TransformOptions { compilation_mode: CompilationMode::Partial, ..Default::default() },
    );
    assert_contains(&code, "deps:[{token:\"tok\"},{token:3,optional:true},{token:-1}]");
}

/// Merged `declare const enum` blocks: the members of each are inlined.
/// ngtsc 22.3.0 (full and partial): `a = 1 /* E.A */; b = 2 /* E.B */;`.
#[test]
fn merged_declare_const_enum_members_are_all_inlined() {
    let source = "import { Component } from '@angular/core';
declare const enum E { A = 1 }
declare const enum E { B = A + 1 }
@Component({ selector: 'c', template: '' })
export class C { a = E.A; b = E.B; }";
    for mode in [CompilationMode::Full, CompilationMode::Partial] {
        let options = TransformOptions { compilation_mode: mode, ..Default::default() };
        assert_contains(&compile_source(source, &options), "a=1/*E.A*/;b=2/*E.B*/;");
    }
}

/// A string member is written as TypeScript's printer writes the string it
/// creates. ngtsc 22.3.0 (full and partial):
/// `a = "a\tb\0c\u0001d<DEL>e f\u0085g\x001" /* E.A */`,
/// `b = "q\"'`\\\v\f\b\r\n" /* E.B */`, `c = "é😀" /* E.C */`.
#[test]
fn string_members_are_escaped_like_typescript() {
    let source = "import { Component } from '@angular/core';
declare const enum E { A = 'a\\tb\\0c\\x01d\\x7fe\\u2028f\\u0085g\\0' + '1', B = 'q\"\\'`\\\\\\v\\f\\b\\r\\n', C = 'é😀' }
@Component({ selector: 'c', template: '' })
export class C { a = E.A; b = E.B; c = E.C; }";
    for mode in [CompilationMode::Full, CompilationMode::Partial] {
        let options = TransformOptions { compilation_mode: mode, ..Default::default() };
        let code = compile_parsed(source, &options);
        assert_contains(&code, "a = \"a\\tb\\0c\\u0001d\x7fe\\u2028f\\u0085g\\x001\" /* E.A */;");
        assert_contains(&code, "b = \"q\\\"'`\\\\\\v\\f\\b\\r\\n\" /* E.B */;");
        assert_contains(&code, "c = \"\\u00E9\\uD83D\\uDE00\" /* E.C */;");
    }
}

/// A negative member as a class's `extends` clause is wrapped. ngtsc
/// 22.3.0 (full and partial): `class K extends (-2 /* E.N */) {`,
/// `class K3 extends 3 /* E.P */ {`; for the class expression it writes
/// `class extends -2 /* E.N */ {`, which does not parse, and oxc wraps it
/// too. The JIT output (oxc's transformer) wraps both as well.
#[test]
fn negative_member_in_extends_is_wrapped() {
    let source = "import { Component } from '@angular/core';
declare const enum E { N = -2, P = 3 }
@Component({ selector: 'c', template: '' })
export class C {}
class K extends E.N {}
const K2 = class extends E.N! {};
class K3 extends E.P {}";
    for mode in [CompilationMode::Full, CompilationMode::Partial] {
        let options = TransformOptions { compilation_mode: mode, ..Default::default() };
        let code = compile_parsed(source, &options);
        assert_contains(&code, "class K extends (-2 /* E.N */) {}");
        assert_contains(&code, "class extends (-2 /* E.N */)! {}");
        assert_contains(&code, "class K3 extends 3 /* E.P */ {}");
    }
    let code = compile_parsed(source, &TransformOptions { jit: true, ..Default::default() });
    let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    assert_contains(&compact, "classKextends(-2){}");
    assert_contains(&compact, "classextends(-2){}");
    assert!(!compact.contains("E.N"), "{code}");
}

/// The AOT edit keeps the source's missing semicolons, so a wrapped or
/// negative read starting a statement after one with no `;` gets one: it
/// would call `f()` otherwise. ngtsc 22.3.0 (full and partial) prints every
/// `;`: `const a = f(); (-2 /* E.N */).toFixed(); const b = f();
/// -2 /* E.N */(); const c = g; (-2 /* E.N */) `x`; const e = f();
/// 3 /* E.P */.toFixed();`. A read after a statement that has a `;` gets one
/// too (only an empty statement): the edit may remove that statement. A read
/// after a `{` or a non-wrapped one gets none, and `let h = 1` then `-E.N`
/// stays one statement, as in the source. After a directive with no `;` it
/// gets one too.
#[test]
fn read_starting_a_statement_does_not_continue_the_previous_one() {
    let source = "import { Component } from '@angular/core';
declare const enum E { N = -2, P = 3 }
declare function f(...a: any[]): any;
declare const g: any;
@Component({ selector: 'c', template: '' })
export class C {
  m() {
    const a = f()
    E.N.toFixed()
    const b = f()
    E.N!()
    const c = g
    E.N`x`
    const d = f()
    E.N ** 2
    const e = f()
    E.P.toFixed()
    const k = f();
    E.N.toFixed()
    let h = 1
    -E.N
    { E.N.toFixed() }
  }
  s() {
    'use strict'
    E.N.toFixed()
  }
}";
    for mode in [CompilationMode::Full, CompilationMode::Partial] {
        let options = TransformOptions { compilation_mode: mode, ..Default::default() };
        let code = compile_parsed(source, &options);
        let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        for expected in [
            "consta=f();(-2/*E.N*/).toFixed()",
            "constb=f();(-2/*E.N*/)!()",
            "constc=g;(-2/*E.N*/)`x`",
            "constd=f();(-2/*E.N*/)**2",
            "conste=f()3/*E.P*/.toFixed()",
            "constk=f();;(-2/*E.N*/).toFixed()",
            "leth=1--2/*E.N*/{(-2/*E.N*/).toFixed()}",
            "'usestrict';(-2/*E.N*/).toFixed()",
        ] {
            assert_contains(&compact, expected);
        }
    }
    let code = compile_parsed(source, &TransformOptions { jit: true, ..Default::default() });
    let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    assert_contains(&compact, "consta=f();(-2).toFixed();constb=f();(-2)();");
}

/// The statement before the read can be removed by the same edit: here the
/// inlined `import T2 = T;` goes, and without its own `;` the read would call
/// `f()`. ngtsc 22.3.0 (full and partial): `f();\n(-2 /* T2.N */).toFixed();`.
#[test]
fn read_after_a_removed_statement_does_not_continue_the_one_before() {
    let source = "import { Component } from '@angular/core';
declare const enum T { N = -2 }
declare function f(...a: any[]): any;
@Component({ selector: 'c', template: '' })
export class C {}
f()
import T2 = T;
T2.N.toFixed()";
    for mode in [CompilationMode::Full, CompilationMode::Partial] {
        let options = TransformOptions { compilation_mode: mode, ..Default::default() };
        let code = compile_parsed(source, &options);
        let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
        assert_contains(&compact, "f();(-2/*T2.N*/).toFixed()");
        assert!(!compact.contains("importT2"), "{code}");
    }
}
