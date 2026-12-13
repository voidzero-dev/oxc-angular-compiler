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
