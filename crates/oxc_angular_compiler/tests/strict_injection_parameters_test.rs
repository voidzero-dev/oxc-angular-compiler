//! `strictInjectionParameters`: NG2003 for an `@Injectable`.
//!
//! With the option on, ngtsc's `extractInjectableCtorDeps`
//! (annotations/src/injectable.ts) validates a concrete `@Injectable`'s
//! constructor: always for `@Injectable()`, and for `@Injectable({...})`
//! unless the object has a `useValue`, `useExisting`, `useClass` or
//! `useFactory` key. Off (ngtsc's default), the factory stays
//! `ɵɵinvalidFactory()`. A class's own constructor in a component, a
//! directive with a selector, a pipe or an NgModule is checked the same
//! either way (the option's NG2016 for an inherited constructor is in
//! `ng2016_inherited_ctor_test.rs`).
//! JIT never checks.
//!
//! Every expectation was checked against @angular/compiler-cli 22.3.0
//! (`NgtscProgram` with `strictInjectionParameters: true`, semantic
//! diagnostics, full and partial mode). The same logic is in 17.0.0 and
//! 19.2.0.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{CompilationMode, TransformOptions, transform_angular_file};

const PRELUDE: &str = "\
import {Component, Directive, Pipe, NgModule, Injectable, Inject, Optional, Self, InjectionToken} from '@angular/core';
";

/// One NG2003 diagnostic, flattened for comparison.
#[derive(Debug, PartialEq)]
struct Ng2003 {
    message: String,
    help: String,
    /// Source text under each label, with the label's message.
    labels: Vec<(String, Option<String>)>,
}

fn diagnostics(source: &str, options: &TransformOptions) -> (Vec<Ng2003>, Vec<String>, String) {
    diagnostics_at("test.ts", source, options)
}

fn diagnostics_at(
    path: &str,
    source: &str,
    options: &TransformOptions,
) -> (Vec<Ng2003>, Vec<String>, String) {
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, path, source, Some(options), None);
    let mut ng2003 = Vec::new();
    let mut other = Vec::new();
    for d in &result.diagnostics {
        if d.message.starts_with("No suitable injection token") {
            let labels = d
                .labels
                .as_slice()
                .iter()
                .map(|l| {
                    (
                        source[l.offset() as usize..(l.offset() + l.len()) as usize].to_string(),
                        l.label().map(str::to_string),
                    )
                })
                .collect();
            ng2003.push(Ng2003 {
                message: d.message.to_string(),
                help: d.help.as_deref().unwrap_or_default().to_string(),
                labels,
            });
        } else {
            other.push(d.message.to_string());
        }
    }
    (ng2003, other, result.code)
}

fn strict() -> TransformOptions {
    TransformOptions { strict_injection_parameters: true, ..Default::default() }
}

fn run(body: &str, options: &TransformOptions) -> (Vec<Ng2003>, Vec<String>, String) {
    diagnostics(&format!("{PRELUDE}{body}"), options)
}

/// The class names of the NG2003 diagnostics, in order.
fn classes(diags: &[Ng2003]) -> Vec<&str> {
    diags
        .iter()
        .map(|d| d.message.rsplit("of class '").next().unwrap().split_once("'. ").unwrap().0)
        .collect()
}

const INJECT_HELP: &str = "Consider using the @Inject decorator to specify an injection token.";
const MISSING_TYPE_HELP: &str = "Consider adding a type to the parameter or use the @Inject decorator to specify an injection token.";
const TYPE_ONLY_HELP: &str = "Consider changing the type-only import to a regular import, or use the @Inject decorator to specify an injection token.";
const UNSUPPORTED: &str = "This type is not supported as injection token.";
const NO_VALUE: &str = "This type does not have a value, so it cannot be used as injection token.";
const TYPE_ONLY: &str = "This type is imported using a type-only import, which prevents it from being usable as an injection token.";

fn ng2003(param: &str, class: &str, help: &str, labels: &[(&str, Option<&str>)]) -> Ng2003 {
    Ng2003 {
        message: format!(
            "No suitable injection token for parameter '{param}' of class '{class}'. \
             Find more at https://angular.dev/errors/NG2003"
        ),
        help: help.to_string(),
        labels: labels.iter().map(|(t, m)| (t.to_string(), m.map(str::to_string))).collect(),
    }
}

/// Every `providedIn` form and the empty object are checked.
const PROVIDED_IN: &str = "\
@Injectable() export class A1 { constructor(x: string) {} }
@Injectable({providedIn: 'root'}) export class A2 { constructor(x: string) {} }
@Injectable({providedIn: 'any'}) export class A3 { constructor(x: string) {} }
@Injectable({providedIn: 'platform'}) export class A4 { constructor(x: string) {} }
@Injectable({providedIn: null}) export class A5 { constructor(x: string) {} }
@Injectable({}) export class A6 { constructor(x: string) {} }
";

#[test]
fn off_by_default() {
    let (diags, other, code) = run(PROVIDED_IN, &TransformOptions::default());
    assert!(diags.is_empty(), "{diags:?}");
    assert!(other.is_empty(), "{other:?}");
    for class in ["A1", "A2", "A3", "A4", "A5", "A6"] {
        assert!(
            code.contains(&format!(
                "function {class}_Factory(__ngFactoryType__) {{\n  i0.ɵɵinvalidFactory();"
            )),
            "{class}:\n{code}"
        );
    }
}

#[test]
fn provided_in_forms() {
    let (diags, other, _) = run(PROVIDED_IN, &strict());
    assert_eq!(classes(&diags), ["A1", "A2", "A3", "A4", "A5", "A6"]);
    assert_eq!(
        diags[0],
        ng2003("x", "A1", INJECT_HELP, &[("x", None), ("string", Some(UNSUPPORTED))])
    );
    assert!(other.is_empty(), "{other:?}");
}

/// Partial compilation reports the same error.
#[test]
fn partial_mode() {
    let options = TransformOptions {
        compilation_mode: CompilationMode::Partial,
        strict_injection_parameters: true,
        ..Default::default()
    };
    let (diags, other, _) = run(
        "@Injectable({providedIn: 'root'}) export class A2 { constructor(x: string) {} }",
        &options,
    );
    assert_eq!(
        diags,
        [ng2003("x", "A2", INJECT_HELP, &[("x", None), ("string", Some(UNSUPPORTED))])]
    );
    assert!(other.is_empty(), "{other:?}");
}

/// JIT mode never checks tokens.
#[test]
fn jit_mode_is_unchecked() {
    let options =
        TransformOptions { jit: true, strict_injection_parameters: true, ..Default::default() };
    let (diags, other, _) = run(PROVIDED_IN, &options);
    assert!(diags.is_empty(), "{diags:?}");
    assert!(other.is_empty(), "{other:?}");
}

/// A `use*` key (any value, even `undefined`), an abstract class and a class
/// without a constructor are not checked.
#[test]
fn unchecked_shapes() {
    let (diags, other, code) = run(
        "class Dep {}
@Injectable({providedIn: 'root', useValue: 1}) export class U1 { constructor(x: string) {} }
@Injectable({providedIn: 'root', useFactory: () => 1}) export class U2 { constructor(x: string) {} }
@Injectable({providedIn: 'root', useClass: Dep}) export class U3 { constructor(x: string) {} }
@Injectable({providedIn: 'root', useExisting: Dep}) export class U4 { constructor(x: string) {} }
@Injectable({providedIn: 'root', useValue: undefined}) export class U5 { constructor(x: string) {} }
@Injectable() export abstract class Ab1 { constructor(x: string) {} }
@Injectable({providedIn: 'root'}) export abstract class Ab2 { constructor(x: string) {} }
@Injectable() export class N1 {}
export default @Injectable() class { constructor(x: string) {} }
",
        &strict(),
    );
    assert!(diags.is_empty(), "{diags:?}");
    assert!(other.is_empty(), "{other:?}");
    assert!(
        code.contains("function Ab1_Factory(__ngFactoryType__) {\n  i0.ɵɵinvalidFactory();"),
        "{code}"
    );
}

/// The parameter shapes, as for a component (see `ng2003_missing_token_test`).
#[test]
fn parameter_shapes() {
    let (diags, other, _) = run(
        "import type {Dep} from './dep';
import {Svc} from './svc';
interface Iface { a: number }
const TOKEN = new InjectionToken<string>('t');
@Injectable() export class P1 { constructor(@Inject(TOKEN) x: string, @Optional() d: Svc, @Self() e: Svc) {} }
@Injectable() export class P2 { constructor(@Optional() x: string) {} }
@Injectable() export class P3 { constructor(x) {} }
@Injectable() export class P4 { constructor(x: Iface) {} }
@Injectable() export class P5 { constructor(x: Dep) {} }
@Injectable() export class P6 { constructor(d: Svc, x: string, y: number) {} }
@Injectable() export class P7 { constructor({a}: Svc) {} }
@Injectable() export class P8 { constructor(x: Svc | null) {} }
@Injectable() export class P9 { constructor(private x: string) {} }
@Injectable() export class P10<T> { constructor(x: T) {} }
",
        &strict(),
    );
    assert_eq!(
        diags,
        [
            ng2003("x", "P2", INJECT_HELP, &[("x", None), ("string", Some(UNSUPPORTED))]),
            ng2003("x", "P3", MISSING_TYPE_HELP, &[("x", None)]),
            ng2003(
                "x",
                "P4",
                INJECT_HELP,
                &[
                    ("x", None),
                    ("Iface", Some(NO_VALUE)),
                    ("interface Iface { a: number }", Some("The type is declared here.")),
                ]
            ),
            ng2003(
                "x",
                "P5",
                TYPE_ONLY_HELP,
                &[
                    ("x", None),
                    ("Dep", Some(TYPE_ONLY)),
                    ("type {Dep}", Some("The type-only import occurs here.")),
                ]
            ),
            ng2003("x", "P6", INJECT_HELP, &[("x", None), ("string", Some(UNSUPPORTED))]),
            ng2003("x", "P9", INJECT_HELP, &[("x", None), ("string", Some(UNSUPPORTED))]),
            ng2003(
                "x",
                "P10",
                INJECT_HELP,
                &[("x", None), ("T", Some(NO_VALUE)), ("T", Some("The type is declared here."))]
            ),
        ]
    );
    assert!(other.is_empty(), "{other:?}");
}

/// The keys ngtsc's `reflectObjectLiteral` reads: plain, quoted and
/// shorthand properties. A method, an accessor, a computed key or a spread
/// is not a `use*` key, so the class is checked.
#[test]
fn use_key_forms() {
    let (diags, other, _) = run(
        "const useValue = 1;
@Injectable({providedIn: 'root', useFactory() { return 1; }}) export class K1 { constructor(x: string) {} }
@Injectable({providedIn: 'root', get useValue() { return 1; }}) export class K2 { constructor(x: string) {} }
@Injectable({providedIn: 'root', useValue}) export class K3 { constructor(x: string) {} }
@Injectable({providedIn: 'root', \"useExisting\": K3}) export class K4 { constructor(x: string) {} }
@Injectable({providedIn: 'root', [`useValue`]: 1}) export class K5 { constructor(x: string) {} }
@Injectable({providedIn: 'root', ['useValue']: 1}) export class K6 { constructor(x: string) {} }
@Injectable({providedIn: 'root', ...{useValue: 1}}) export class K7 { constructor(x: string) {} }
",
        &strict(),
    );
    assert_eq!(classes(&diags), ["K1", "K2", "K5", "K6", "K7"]);
    assert!(other.is_empty(), "{other:?}");
}

/// An argument that is not an object literal is ngtsc's NG1001 ("@Injectable
/// argument must be an object literal"), thrown before the constructor is read.
#[test]
fn non_literal_argument_is_not_checked() {
    let (diags, _, _) = run(
        "const opts = {providedIn: 'root' as const};
@Injectable(opts) export class C1 { constructor(x: string) {} }
@Injectable({providedIn: 'root'} as any) export class C2 { constructor(x: string) {} }
@Injectable(({providedIn: 'root'})) export class C3 { constructor(x: string) {} }
",
        &strict(),
    );
    assert!(diags.is_empty(), "{diags:?}");
}

/// A wrong `@Inject()` arity is thrown while the parameters are read, so it
/// wins over NG2003.
#[test]
fn param_decorator_error_wins() {
    let (diags, other, _) =
        run("@Injectable() export class K8 { constructor(@Inject(1, 2) x: string) {} }", &strict());
    assert!(diags.is_empty(), "{diags:?}");
    assert_eq!(other, ["Unexpected number of arguments to @Inject()."]);
}

/// With another Angular decorator, each handler checks on its own: a pipe or
/// component with `@Injectable()` gets NG2003 twice, a directive without a
/// selector once (from `@Injectable`), and a jit-forced component's
/// `@Injectable` is still checked. A directive's own error does not stop the
/// injectable's.
#[test]
fn with_other_decorators() {
    let (diags, other, _) = run(
        "@Pipe({name: 'p'}) @Injectable() export class C1 { constructor(x: string) {} transform() {} }
@Directive() @Injectable() export class C2 { constructor(x: string) {} }
@Component({selector: 'c', template: '', jit: true}) @Injectable() export class C3 { constructor(x: string) {} }
@Directive({selector: '[d]'}) @Injectable({providedIn: 'root', useValue: 1}) export class C4 { constructor(x: string) {} }
@Component({selector: 'c', template: ''}) @Injectable() export class E1 { constructor(x: string) {} }
@Injectable() @Component({selector: 'c', template: ''}) export class E4 { constructor(x: string) {} }
@Directive({selector: '[d]', inputs: [1 as any]}) @Injectable() export class E2 { constructor(x: string) {} }
",
        &strict(),
    );
    assert_eq!(classes(&diags), ["C1", "C1", "C2", "C3", "C4", "E1", "E1", "E4", "E4", "E2"]);
    assert_eq!(other.len(), 1, "{other:?}");
    assert!(
        other[0].starts_with("@Directive.inputs array can only contain strings or object literals"),
        "{other:?}"
    );
}

/// The option leaves NG2003 for a component's, directive's, pipe's or
/// NgModule's own constructor as it is: still none for a directive without
/// a selector (22.3.0).
#[test]
fn own_ctor_of_other_decorators_unchanged() {
    let body = "@Component({template: ''}) export class C1 { constructor(x: string) {} }
@Directive({selector: '[d]'}) export class D1 { constructor(x: string) {} }
@Directive() export class D2 { constructor(x: string) {} }
@Pipe({name: 'p'}) export class P1 { constructor(x: string) {} transform() {} }
@NgModule({}) export class M1 { constructor(x: string) {} }
";
    let (off, _, _) = run(body, &TransformOptions::default());
    let (on, _, _) = run(body, &strict());
    assert_eq!(classes(&off), ["C1", "D1", "P1", "M1"]);
    assert_eq!(off, on);
}

/// A class that is both `@Service` and `@Injectable` fails with the conflict
/// error, and ngtsc's `@Injectable` handler still adds NG2003 under the
/// option (22.3.0, full and partial). Off: only the conflict error.
#[test]
fn service_conflict() {
    let source = "import {Injectable, Service} from '@angular/core';
@Service() @Injectable() export class S1 { constructor(x: string) {} }
@Injectable() @Service() export class S2 { constructor(x: string) {} }
";
    let (diags, other, _) = diagnostics(source, &strict());
    assert_eq!(classes(&diags), ["S1", "S2"]);
    assert_eq!(other.len(), 2, "{other:?}");
    assert!(other.iter().all(|m| m.starts_with("Cannot apply more than one Angular decorator")));
    let (off, other_off, _) = diagnostics(source, &TransformOptions::default());
    assert!(off.is_empty(), "{off:?}");
    assert_eq!(other, other_off);
}

/// A nested class keeps its decorators when it is `jit: true`; ngtsc still
/// checks its `@Injectable` (22.3.0, full and partial: NG2003 for N1, N2,
/// which reads a binding of the enclosing function, and N3).
#[test]
fn nested_classes() {
    let body = "export function f() {
  const tok = 'root' as const;
  @Injectable() class N1 { constructor(x: string) {} }
  @Injectable({providedIn: tok}) class N2 { constructor(x: string) {} }
  @Component({selector: 'n3', template: '', jit: true}) @Injectable() class N3 { constructor(x: string) {} }
  return [N1, N2, N3];
}
";
    let (diags, other, _) = run(body, &strict());
    assert_eq!(classes(&diags), ["N1", "N2", "N3"]);
    assert_eq!(
        diags[1],
        ng2003("x", "N2", INJECT_HELP, &[("x", None), ("string", Some(UNSUPPORTED))])
    );
    assert!(other.is_empty(), "{other:?}");
    let (off, other_off, _) = run(body, &TransformOptions::default());
    assert!(off.is_empty(), "{off:?}");
    assert!(other_off.is_empty(), "{other_off:?}");
}

/// A global with no runtime value (`Partial`, `Record`,
/// `Intl.DateTimeFormatOptions`, `globalThis.Partial`) is not a DI token:
/// NG2003 with the type and no declaration label (ngtsc points at the lib
/// file). The name is resolved where it is written: a local class named
/// `Partial` is a value, while a local `const` or a parameter named
/// `Partial` has no type meaning, so the lib type still applies. Not an
/// `@Inject` token, an imported name, or `globalThis.HTMLElement` (a value).
/// Checked against @angular/compiler-cli 22.3.0 (lib es2022 + dom), with a
/// `./r` that exports `class Record<K, V> {}` (G5: an imported value; ngtsc
/// reports G5 too when `./r` doesn't resolve). `Report` / `ReportBody` are
/// never reported: they have a value on TypeScript 5.9.
#[test]
fn lib_type_globals() {
    let body = "import {Record as R} from './r';
@Injectable() export class S1 { constructor(opts: Partial<{name: string}>) {} }
@Injectable() export class S2 { constructor(opts: Record<string, string>) {} }
@Injectable() export class S3 { constructor(opts: Intl.DateTimeFormatOptions) {} }
@Injectable() export class S4 { constructor(@Inject('x') opts: Partial<{name: string}>) {} }
@Injectable() export class G1 { constructor(opts: globalThis.HTMLElement) {} }
@Injectable() export class G2 { constructor(opts: globalThis.Partial<{a: 1}>) {} }
@Injectable() export class G5 { constructor(opts: R<string, string>) {} }
@Injectable() export class G6 { constructor(opts: Report, b: ReportBody) {} }
@Injectable() export class S6 { constructor(opts: HTMLElement) {} }
@Injectable({providedIn: 'root', useValue: 1}) export class G6 { constructor(opts: Partial<{a: 1}>) {} }
export function f() {
  class Partial {}
  @Injectable() class S5 { constructor(opts: Partial) {} }
  return S5;
}
export function g() {
  const Partial = 1;
  @Injectable() class L1 { constructor(opts: Partial<{a: 1}>) {} }
  return L1;
}
export function h(Partial: any) {
  @Injectable() class L3 { constructor(opts: Partial<{a: 1}>) {} }
  return L3;
}
";
    let (diags, other, _) = run(body, &strict());
    assert_eq!(classes(&diags), ["S1", "S2", "S3", "G2", "L1", "L3"]);
    assert_eq!(
        diags[0],
        ng2003(
            "opts",
            "S1",
            INJECT_HELP,
            &[("opts", None), ("Partial<{name: string}>", Some(NO_VALUE))]
        )
    );
    assert_eq!(
        diags[2],
        ng2003(
            "opts",
            "S3",
            INJECT_HELP,
            &[("opts", None), ("Intl.DateTimeFormatOptions", Some(NO_VALUE))]
        )
    );
    assert!(other.is_empty(), "{other:?}");
    // Off: no diagnostic, as before.
    let (off, other_off, _) = run(body, &TransformOptions::default());
    assert!(off.is_empty(), "{off:?}");
    assert!(other_off.is_empty(), "{other_off:?}");
}

/// The type's name is resolved where it is written (22.3.0, lib es2022 +
/// dom). A local class named like a top-level interface is a value (S1). In
/// a namespace declared in two blocks, TypeScript reads the other block's
/// exports: `Foo`, `Partial` and `Intl` there are its classes (M1 to M4).
/// A local `const` has no type meaning, so the top-level type alias still
/// applies (C1), and a namespace in one block still reads the lib type
/// (N1).
#[test]
fn names_resolved_where_written() {
    let body = "type Foo = {a: 1};
interface Bar {}
export function g() {
  class Bar {}
  @Injectable() class S1 { constructor(x: Bar) {} }
  return S1;
}
export namespace NS { export class Foo {} }
export namespace NS { @Injectable() export class M1 { constructor(x: Foo) {} } }
export namespace NP { export class Partial {} }
export namespace NP { @Injectable() export class M2 { constructor(p: Partial) {} } }
export namespace NT { export namespace Intl { export class DateTimeFormatOptions {} } }
export namespace NT { @Injectable() export class M3 { constructor(p: Intl.DateTimeFormatOptions) {} } }
export namespace NQ.Inner { export class Partial {} }
export namespace NQ { export namespace Inner { @Injectable() export class M4 { constructor(x: Partial) {} } } }
export namespace NM { @Injectable() export class N1 { constructor(x: Partial<{a: 1}>) {} } }
export function k() {
  const Foo = 1;
  @Injectable() class C1 { constructor(x: Foo) {} }
  return C1;
}
";
    let (diags, other, _) = run(body, &strict());
    assert_eq!(classes(&diags), ["N1", "C1"]);
    assert!(other.is_empty(), "{other:?}");
    let (off, other_off, _) = run(body, &TransformOptions::default());
    assert!(off.is_empty(), "{off:?}");
    assert!(other_off.is_empty(), "{other_off:?}");
}

/// `Iterator` has a value under the `esnext` and `es2025` libs (22.3.0,
/// TypeScript 6.0.3: no NG2003 with lib esnext + dom, NG2003 with es2022 +
/// dom). Without a tsconfig read, the lib is not known: nothing is reported.
#[test]
fn iterator_without_a_tsconfig() {
    let body = "@Injectable() export class IT { constructor(opts: Iterator<number>) {} }\n";
    let (diags, other, _) = run(body, &strict());
    assert!(diags.is_empty(), "{diags:?}");
    assert!(other.is_empty(), "{other:?}");
}

/// With `resolve_imported_values` and a tsconfig, its `lib` decides.
#[cfg(feature = "cross_file_elision")]
#[test]
fn iterator_with_a_tsconfig() {
    let body = format!(
        "{PRELUDE}@Injectable() export class IT {{ constructor(opts: Iterator<number>) {{}} }}\n"
    );
    let ng2003_classes = |lib: &str| {
        let dir = tempfile::TempDir::new().unwrap();
        let tsconfig = dir.path().join("tsconfig.json");
        std::fs::write(&tsconfig, format!(r#"{{"compilerOptions":{{"lib":{lib}}}}}"#)).unwrap();
        let options = TransformOptions {
            resolve_imported_values: true,
            tsconfig_path: Some(tsconfig),
            ..strict()
        };
        let path = dir.path().join("a.ts").to_string_lossy().into_owned();
        std::fs::write(&path, &body).unwrap();
        let (diags, other, _) = diagnostics_at(&path, &body, &options);
        assert!(other.is_empty(), "{other:?}");
        classes(&diags).into_iter().map(str::to_string).collect::<Vec<_>>()
    };
    assert_eq!(ng2003_classes(r#"["es2022","dom"]"#), ["IT"]);
    assert!(ng2003_classes(r#"["esnext","dom"]"#).is_empty());
}
