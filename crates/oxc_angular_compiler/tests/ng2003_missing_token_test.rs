//! NG2003: a constructor parameter with no usable DI token.
//!
//! ngtsc's `getConstructorDependencies` (annotations/common/src/di.ts) gives a
//! parameter no token when it has no `@Inject()` / `@Attribute()` and its type
//! has no value (`typeToValue`). `validateConstructorDependencies` then throws
//! "No suitable injection token for parameter ..." for:
//! - `@Component` (always: it has a default selector),
//! - `@Directive` with a `selector`,
//! - `@Pipe` and `@NgModule`.
//!
//! An abstract `@Directive()` (no selector) and `@Injectable` (unless
//! `strictInjectionParameters`, see `strict_injection_parameters_test`) keep
//! `ɵɵinvalidFactory()` instead. JIT never checks tokens.
//!
//! Every expectation was checked against @angular/compiler-cli 22.3.0
//! (`NgtscProgram` semantic diagnostics, full and partial mode). The same
//! checks and messages are in @angular/compiler-cli 19.2.0.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{CompilationMode, TransformOptions, transform_angular_file};

const PRELUDE: &str = "\
import {Component, Directive, Pipe, NgModule, Injectable, Inject, Optional, Attribute} from '@angular/core';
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
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "test.ts", source, Some(options), None);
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

fn full(body: &str) -> (Vec<Ng2003>, Vec<String>, String) {
    diagnostics(&format!("{PRELUDE}{body}"), &TransformOptions::default())
}

const INJECT_HELP: &str = "Consider using the @Inject decorator to specify an injection token.";
const TYPE_ONLY_HELP: &str = "Consider changing the type-only import to a regular import, or use the @Inject decorator to specify an injection token.";
const MISSING_TYPE_HELP: &str = "Consider adding a type to the parameter or use the @Inject decorator to specify an injection token.";
const UNSUPPORTED: &str = "This type is not supported as injection token.";
const NO_VALUE: &str = "This type does not have a value, so it cannot be used as injection token.";
const TYPE_ONLY: &str = "This type is imported using a type-only import, which prevents it from being usable as an injection token.";

fn expected(
    param: &str,
    class: &str,
    name_text: &str,
    help: &str,
    type_label: Option<(&str, &str)>,
) -> Ng2003 {
    let mut labels = vec![(name_text.to_string(), None)];
    if let Some((text, message)) = type_label {
        labels.push((text.to_string(), Some(message.to_string())));
    }
    Ng2003 {
        message: format!(
            "No suitable injection token for parameter '{param}' of class '{class}'. \
             Find more at https://angular.dev/errors/NG2003"
        ),
        help: help.to_string(),
        labels,
    }
}

impl Ng2003 {
    /// Adds ngtsc's second hint: the declaration or the type-only import.
    fn and(mut self, text: &str, message: &str) -> Self {
        self.labels.push((text.to_string(), Some(message.to_string())));
        self
    }
}

const DECLARED: &str = "The type is declared here.";
const IMPORTED: &str = "The type-only import occurs here.";

/// Unsupported types: keywords, unions of two types, arrays, parentheses.
/// ngtsc: `UNSUPPORTED` with the hint on the type node.
#[test]
fn unsupported_types() {
    for (ty, label) in [
        ("string", "string"),
        ("any", "any"),
        ("null", "null"),
        ("Svc | undefined", "Svc | undefined"),
        ("Svc | Other", "Svc | Other"),
        ("Svc[]", "Svc[]"),
        // ngtsc does not look through parentheses.
        ("(Svc)", "(Svc)"),
        ("Svc | (null)", "Svc | (null)"),
        // `T | null` narrows to `T`, which is reported.
        ("number | null", "number"),
    ] {
        let (diags, other, _) = full(&format!(
            "import {{Svc, Other}} from './svc';\n\
             @Component({{selector: 'c', template: ''}}) export class Cmp {{ constructor(x: {ty}) {{}} }}"
        ));
        assert_eq!(
            diags,
            vec![expected("x", "Cmp", "x", INJECT_HELP, Some((label, UNSUPPORTED)))],
            "{ty}"
        );
        assert!(other.is_empty(), "{ty}: {other:?}");
    }
}

/// No type at all. ngtsc: `MISSING_TYPE`, no hint.
#[test]
fn missing_type() {
    let (diags, _, _) =
        full("@Component({selector: 'c', template: ''}) export class Cmp { constructor(x) {} }");
    assert_eq!(diags, vec![expected("x", "Cmp", "x", MISSING_TYPE_HELP, None)]);
    let (diags, _, _) = full(
        "@Component({selector: 'c', template: ''}) export class Cmp { constructor(x = 1) {} }",
    );
    assert_eq!(diags, vec![expected("x", "Cmp", "x", MISSING_TYPE_HELP, None)]);
}

/// Types with no value declared in this file: an interface, a type alias, a
/// `const enum`, an interface in a namespace, a class type parameter.
/// ngtsc: `NO_VALUE_DECLARATION`, with a second hint on the declaration.
#[test]
fn types_without_value() {
    for (ty, cls, decl) in [
        ("Local", "Cmp", "interface Local {}"),
        ("Alias", "Cmp", "type Alias = {a: number};"),
        ("CE", "Cmp", "const enum CE { A }"),
        ("NS.I", "Cmp", "export interface I {}"),
        ("T", "Cmp<T>", "T"),
    ] {
        let (diags, _, _) = full(&format!(
            "interface Local {{}}\ntype Alias = {{a: number}};\nconst enum CE {{ A }}\n\
             namespace NS {{ export interface I {{}} }}\n\
             @Component({{selector: 'c', template: ''}}) export class {cls} {{ constructor(x: {ty}) {{}} }}"
        ));
        assert_eq!(
            diags,
            vec![expected("x", "Cmp", "x", INJECT_HELP, Some((ty, NO_VALUE))).and(decl, DECLARED)],
            "{ty}"
        );
    }
}

/// Type-only imports of every kind. ngtsc: `TYPE_ONLY_IMPORT`, with a
/// second hint on the import clause, or on the specifier of `{type X}`.
#[test]
fn type_only_imports() {
    for (ty, import) in [
        ("A", "type {A}"),
        ("B", "type Svc as B"),
        ("Def", "type Def"),
        ("tns.Svc", "type * as tns"),
        ("D", "type   {  C ,  D  }"),
        ("Y", "type Y"),
    ] {
        let (diags, _, _) = full(&format!(
            "import type {{A}} from './a';\nimport {{type Svc as B}} from './a';\n\
             import type Def from './def';\nimport type * as tns from './a';\n\
             import   type   {{  C ,  D  }}   from './a';\nimport {{X, type Y}} from './a';\n\
             @Component({{selector: 'c', template: ''}}) export class Cmp {{ constructor(x: {ty}) {{}} }}"
        ));
        assert_eq!(
            diags,
            vec![
                expected("x", "Cmp", "x", TYPE_ONLY_HELP, Some((ty, TYPE_ONLY)))
                    .and(import, IMPORTED)
            ],
            "{ty}"
        );
    }
}

/// A type called like a namespace import is the class the module has as
/// `export =`.
#[test]
fn namespace_imports() {
    let (errors, others, _) = full(
        "import * as Foo from 'foo';
import def, * as Bar from 'foo';
@Component({template: ''}) export class A { constructor(foo: Foo) {} }
@Component({template: ''}) export class B { constructor(foo: Bar | null) {} }
@Component({template: ''}) export class C { constructor(foo: Foo.Inner, @Inject(T) bar: Bar) {} }",
    );
    assert_eq!(others, Vec::<String>::new());
    let namespace =
        "This type corresponds with a namespace, which cannot be used as injection token.";
    let import = "The namespace import occurs here.";
    assert_eq!(
        errors,
        [
            expected("foo", "A", "foo", INJECT_HELP, Some(("Foo", namespace)))
                .and("* as Foo", import),
            expected("foo", "B", "foo", INJECT_HELP, Some(("Bar", namespace)))
                .and("def, * as Bar", import),
        ]
    );
}

/// A destructured parameter is named by its index and the error points at
/// the pattern; a rest parameter and a parameter property by their name.
#[test]
fn parameter_names() {
    let (diags, _, _) = full(
        "interface I {}\n\
         @Component({selector: 'c', template: ''}) export class C11 { constructor({a}: I) {} }\n\
         @Component({selector: 'd', template: ''}) export class C12 { constructor(private y: Date, [b]: I) {} }\n\
         @Component({selector: 'e', template: ''}) export class C14 { constructor(...xs: Date[]) {} }\n\
         @Component({selector: 'f', template: ''}) export class C13 { constructor(@Optional() private z?: number) {} }",
    );
    assert_eq!(
        diags,
        vec![
            expected("0", "C11", "{a}", INJECT_HELP, Some(("I", NO_VALUE)))
                .and("interface I {}", DECLARED),
            expected("1", "C12", "[b]", INJECT_HELP, Some(("I", NO_VALUE)))
                .and("interface I {}", DECLARED),
            expected("xs", "C14", "xs", INJECT_HELP, Some(("Date[]", UNSUPPORTED))),
            expected("z", "C13", "z", INJECT_HELP, Some(("number", UNSUPPORTED))),
        ]
    );
}

/// Only the first parameter without a token is reported.
#[test]
fn first_bad_parameter_only() {
    let (diags, _, _) = full(
        "interface I {}\n\
         @Component({selector: 'c', template: ''}) export class Cmp { constructor(x: I, y: string) {} }",
    );
    assert_eq!(
        diags,
        vec![
            expected("x", "Cmp", "x", INJECT_HELP, Some(("I", NO_VALUE)))
                .and("interface I {}", DECLARED)
        ]
    );
}

/// Parameters ngtsc gives a token: any `@Inject(expr)` / `@Attribute(expr)`
/// argument, `T | null`, generic and global classes, imports it can't see
/// into, local classes.
#[test]
fn parameters_with_a_token() {
    let (diags, other, code) = full(
        "import {Svc} from './svc';\nimport * as ns from './svc';\nimport Def from './def';\n\
         declare function foo(): any;\nclass Local {}\nenum E { A }\n\
         @Component({selector: 'c', template: ''}) export class Cmp {\n\
           constructor(@Inject(foo()) a: string, @Attribute('a') b: number, @Attribute(ns.x) c: number,\n\
             d: Svc | null, e: HTMLElement, f: Array<Svc>, g: Svc<string>, h: ns.Svc, i: Def,\n\
             j: Local, k: E, @Inject(Svc) l: string) {}\n\
         }",
    );
    assert!(diags.is_empty(), "{diags:?}");
    assert!(other.is_empty(), "{other:?}");
    assert!(code.contains("Cmp_Factory"), "{code}");
}

/// Which classes are checked. ngtsc reports a component (with or without a
/// selector, abstract or not), a directive with a selector, a pipe and an
/// NgModule; not a directive without a selector or an injectable.
#[test]
fn checked_class_kinds() {
    let (diags, other, code) = full(
        "@Component({template: ''}) export class C1 { constructor(x: string) {} }\n\
         @Component({selector: 'c', template: ''}) export abstract class C2 { constructor(x: string) {} }\n\
         @Directive({selector: '[d]'}) export class D1 { constructor(x: string) {} }\n\
         @Directive() export class D2 { constructor(x: string) {} }\n\
         @Directive({}) export class D3 { constructor(x: string) {} }\n\
         @Pipe({name: 'p'}) export class P1 { constructor(x: string) {} transform() {} }\n\
         @NgModule({}) export class M1 { constructor(x: string) {} }\n\
         @Injectable() export class I1 { constructor(x: string) {} }\n\
         @Injectable({providedIn: 'root'}) export class I2 { constructor(x: string) {} }\n\
         @Injectable({providedIn: 'root', useValue: 1}) export class I3 { constructor(x: string) {} }\n\
         @Injectable() export abstract class I4 { constructor(x: string) {} }\n\
         @Component({selector: 'c3', template: ''}) @Injectable() export class C3 { constructor(x: string) {} }\n\
         @Directive() @Injectable({providedIn: 'root'}) export class D4 { constructor(x: string) {} }",
    );
    let classes: Vec<&str> = diags
        .iter()
        .map(|d| d.message.rsplit("of class '").next().unwrap().split_once("'. ").unwrap().0)
        .collect();
    assert_eq!(classes, ["C1", "C2", "D1", "P1", "M1", "C3"]);
    assert!(other.is_empty(), "{other:?}");
    // The classes ngtsc accepts keep `ɵɵinvalidFactory()`.
    for class in ["D2", "D3", "I1", "I2", "I3", "I4", "D4"] {
        assert!(
            code.contains(&format!(
                "function {class}_Factory(__ngFactoryType__) {{\n  i0.ɵɵinvalidFactory();"
            )),
            "{class}:\n{code}"
        );
    }
}

/// Partial compilation reports the same error.
#[test]
fn partial_mode() {
    let options =
        TransformOptions { compilation_mode: CompilationMode::Partial, ..Default::default() };
    let (diags, _, _) = diagnostics(
        &format!(
            "{PRELUDE}@Pipe({{name: 'p'}}) export class P1 {{ constructor(x: string) {{}} transform() {{}} }}"
        ),
        &options,
    );
    assert_eq!(diags, vec![expected("x", "P1", "x", INJECT_HELP, Some(("string", UNSUPPORTED)))]);
}

/// JIT mode never checks tokens.
#[test]
fn jit_mode_is_unchecked() {
    let options = TransformOptions { jit: true, ..Default::default() };
    let (diags, other, _) = diagnostics(
        &format!(
            "{PRELUDE}@Component({{selector: 'c', template: ''}}) export class Cmp {{ constructor(x: string) {{}} }}"
        ),
        &options,
    );
    assert!(diags.is_empty(), "{diags:?}");
    assert!(other.is_empty(), "{other:?}");
}

/// A wrong `@Inject()` arity is thrown while the parameters are read, so it
/// wins over NG2003, even for a later parameter. NG2003 comes before the
/// component's `styles` error.
#[test]
fn order_with_other_errors() {
    let (diags, other, _) = full(
        "@Component({selector: 'c', template: ''}) export class C4 { constructor(x: string, @Inject() y: string) {} }",
    );
    assert!(diags.is_empty(), "{diags:?}");
    assert_eq!(other, ["Unexpected number of arguments to @Inject()."]);

    let (diags, other, _) = full(
        "@Component({selector: 'c', template: '', styles: [1 as any]}) export class C2 { constructor(x: string) {} }",
    );
    assert_eq!(diags, vec![expected("x", "C2", "x", INJECT_HELP, Some(("string", UNSUPPORTED)))]);
    assert!(other.is_empty(), "{other:?}");
}

/// ngtsc does not compile an anonymous class, so it reports nothing for it.
#[test]
fn anonymous_class_is_not_reported() {
    let (diags, _, _) = full(
        "@Component({selector: 'c', template: ''}) export default class { constructor(x: string) {} }",
    );
    assert!(diags.is_empty(), "{diags:?}");
}

/// A `@Directive` config in parentheses or behind `as` still has its
/// selector read: ngtsc's `unwrapExpression` strips only those two. A
/// `satisfies`, `<T>` or `!` wrapper is NG1001 in ngtsc, not NG2003.
/// Verified against @angular/compiler-cli 22.3.0, full and partial mode.
#[test]
fn directive_config_in_parens_or_as() {
    let (diags, _, _) = full(
        "@Directive(({selector: '[d4]'})) export class D4 { constructor(x: string) {} }\n\
         @Directive({selector: '[d5]'} as any) export class D5 { constructor(x: string) {} }\n\
         @Directive((({selector: '[d6]'}) as any)) export class D6 { constructor(x: string) {} }\n\
         @Directive({selector: '[d7]'} satisfies any) export class D7 { constructor(x: string) {} }\n\
         @Directive(<any>{selector: '[d8]'}) export class D8 { constructor(x: string) {} }\n\
         @Directive({selector: '[d9]'}!) export class D9 { constructor(x: string) {} }",
    );
    assert_eq!(
        diags,
        ["D4", "D5", "D6"].map(|class| expected(
            "x",
            class,
            "x",
            INJECT_HELP,
            Some(("string", UNSUPPORTED))
        ))
    );
}

/// Where "The type is declared here." points: the symbol's first
/// declaration, with its `export` / `declare` modifiers, a type parameter
/// with its modifiers, constraint and default, and a namespace merged
/// before a `const enum`.
/// Verified against @angular/compiler-cli 22.3.0, full and partial mode.
#[test]
fn declaration_hints() {
    let (diags, other, _) = full(
        "import {Svc} from './svc';\n\
         declare const enum DCE { A }\n\
         export interface EI {}\n\
         interface Twice { a: 1 }\ninterface Twice { b: 2 }\n\
         namespace AB.C { export interface I {} }\n\
         namespace Q { interface Hidden {} }\nnamespace Q { export interface I {} }\n\
         namespace M { export interface I {} }\nconst enum M { A }\n\
         export const enum ECE { A }\n\
         type AliasSvc = Svc;\n\
         @Component({selector: 'h6', template: ''}) export class H6 { constructor(x: DCE) {} }\n\
         @Component({selector: 'h7', template: ''}) export class H7 { constructor(x: EI) {} }\n\
         @Component({selector: 'h8', template: ''}) export class H8 { constructor(x: Twice) {} }\n\
         @Component({selector: 'h9', template: ''}) export class H9 { constructor(x: AB.C.I) {} }\n\
         @Component({selector: 'h10', template: ''}) export class H10 { constructor(x: Q.I) {} }\n\
         @Component({selector: 'h11', template: ''}) export class H11 { constructor(x: M) {} }\n\
         @Component({selector: 'h12', template: ''}) export class H12 { constructor(x: ECE) {} }\n\
         @Component({selector: 'h13', template: ''}) export class H13<const T extends Svc = Svc> { constructor(x: T | null) {} }\n\
         @Component({selector: 'h14', template: ''}) export class H14 { constructor(x: AliasSvc) {} }",
    );
    assert!(other.is_empty(), "{other:?}");
    let no_value = |class: &str, ty: &str, decl: &str| {
        expected("x", class, "x", INJECT_HELP, Some((ty, NO_VALUE))).and(decl, DECLARED)
    };
    assert_eq!(
        diags,
        vec![
            no_value("H6", "DCE", "declare const enum DCE { A }"),
            no_value("H7", "EI", "export interface EI {}"),
            no_value("H8", "Twice", "interface Twice { a: 1 }"),
            no_value("H9", "AB.C.I", "export interface I {}"),
            no_value("H10", "Q.I", "export interface I {}"),
            no_value("H11", "M", "namespace M { export interface I {} }"),
            no_value("H12", "ECE", "export const enum ECE { A }"),
            no_value("H13", "T", "const T extends Svc = Svc"),
            no_value("H14", "AliasSvc", "type AliasSvc = Svc;"),
        ]
    );
}

/// A `jit` key in a config wrapped in `(...)` or `as` still forces JIT:
/// ngtsc reads `has('jit')` after `unwrapExpression`, so it never checks
/// the deps of a component, directive or NgModule. A pipe has no `jit`
/// option, and a computed `['jit']` key is not read, so those are reported.
/// Verified against @angular/compiler-cli 22.3.0, full and partial mode.
#[test]
fn wrapped_jit_config_is_unchecked() {
    let (diags, other, _) = full(
        "@Component(({selector: 's1', template: '', jit: true})) export class S1 { constructor(x: string) {} }\n\
         @Directive(({selector: '[s2]', jit: true})) export class S2 { constructor(x: string) {} }\n\
         @Directive({selector: '[s3]', jit: true} as any) export class S3 { constructor(x: string) {} }\n\
         @NgModule(({jit: true})) export class S4 { constructor(x: string) {} }\n\
         @Component({selector: 'j5', template: '', jit: true} as any) export class J5 { constructor(x: string) {} }\n\
         @Pipe(({name: 'j1', jit: true} as any)) export class J1 { constructor(x: string) {} transform() {} }\n\
         @NgModule(({['jit']: true})) export class J4 { constructor(x: string) {} }",
    );
    assert!(other.is_empty(), "{other:?}");
    assert_eq!(
        diags,
        ["J1", "J4"].map(|class| expected(
            "x",
            class,
            "x",
            INJECT_HELP,
            Some(("string", UNSUPPORTED))
        ))
    );
}
