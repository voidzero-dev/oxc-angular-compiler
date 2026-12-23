//! Small emit-shape differences from ngtsc (issue #623), each checked against
//! `@angular/compiler-cli` 22.2.3 output:
//!
//! - a constructor parameter without a usable token makes the whole factory
//!   `ɵɵinvalidFactory()` (full) / `deps: "invalid"` (partial), never
//!   `ɵɵinvalidFactoryDep(n)`
//! - a parameter typed by an interface or type alias declared in the file has
//!   no token (#653); a name that is also a value keeps it
//! - `ɵmod` never lists `schemas` (the NgModule handler passes `schemas: []`)
//! - a directive's query predicates are pooled (`const _c0 = [...]`)
//! - a default-imported DI token stays `Foo`, not `i1.default`; its import is
//!   dropped when `@Inject` / `@Attribute` override it and no metadata is emitted
//! - an `@Inject(TOKEN)` token stays as written, not `i1.TOKEN`

// The expected output has object literals like `{token:Foo}`.
#![expect(clippy::literal_string_with_formatting_args)]

use oxc_allocator::Allocator;
use oxc_angular_compiler::{CompilationMode, TransformOptions, transform_angular_file};

/// The compiled `source`, without whitespace.
fn compile_with(source: &str, options: &TransformOptions) -> String {
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "test.ts", source, Some(options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    result.code.chars().filter(|c| !c.is_whitespace()).collect()
}

fn compile(source: &str) -> String {
    compile_with(source, &TransformOptions::default())
}

/// Like [`compile_with`], but allows NG2003 ("No suitable injection token"),
/// which ngtsc reports for a component, a directive with a selector, a pipe
/// or an NgModule here (see ng2003_missing_token_test.rs).
fn compile_invalid_deps(source: &str, mode: CompilationMode) -> String {
    let allocator = Allocator::default();
    let options = TransformOptions { compilation_mode: mode, ..Default::default() };
    let result = transform_angular_file(&allocator, "test.ts", source, Some(&options), None);
    assert!(
        result.diagnostics.iter().all(|d| d.message.starts_with("No suitable injection token")),
        "Should not have other errors: {:?}",
        result.diagnostics
    );
    result.code.chars().filter(|c| !c.is_whitespace()).collect()
}

fn compile_partial(source: &str) -> String {
    compile_with(
        source,
        &TransformOptions { compilation_mode: CompilationMode::Partial, ..Default::default() },
    )
}

fn compile_without_metadata(source: &str, mode: CompilationMode) -> String {
    compile_with(
        source,
        &TransformOptions {
            compilation_mode: mode,
            emit_class_metadata: false,
            ..Default::default()
        },
    )
}

fn assert_contains(code: &str, expected: &str) {
    assert!(code.contains(expected), "Expected `{expected}` in:\n{code}");
}

fn assert_not_contains(code: &str, unexpected: &str) {
    assert!(!code.contains(unexpected), "Did not expect `{unexpected}` in:\n{code}");
}

const INVALID_DEP_CASES: &[(&str, &str)] = &[
    (
        "string param",
        "import { Injectable } from '@angular/core';
@Injectable()
export class S { constructor(s: string) {} }",
    ),
    (
        "untyped param",
        "import { Injectable } from '@angular/core';
@Injectable()
export class S { constructor(s) {} }",
    ),
    (
        "second param invalid",
        "import { Injectable } from '@angular/core';
class Ok {}
@Injectable()
export class S { constructor(o: Ok, s: string) {} }",
    ),
    (
        "directive without selector",
        "import { Directive } from '@angular/core';
@Directive()
export class D { constructor(s: string) {} }",
    ),
    (
        "component",
        "import { Component } from '@angular/core';
@Component({ selector: 'c', template: '' })
export class C { constructor(s: string) {} }",
    ),
    // A type declared in the file has no value to inject (#653).
    (
        "same-file interface",
        "import { Injectable } from '@angular/core';
interface Foo { a: number }
@Injectable()
export class S { constructor(f: Foo) {} }",
    ),
    (
        "same-file type alias",
        "import { Injectable } from '@angular/core';
type Foo = { a: number };
@Injectable()
export class S { constructor(f: Foo) {} }",
    ),
    (
        "exported interface",
        "import { Injectable } from '@angular/core';
export interface Foo { a: number }
@Injectable()
export class S { constructor(f: Foo) {} }",
    ),
    (
        "interface in a namespace",
        "import { Injectable } from '@angular/core';
namespace ns { export interface Foo { a: number } }
@Injectable()
export class S { constructor(f: ns.Foo) {} }",
    ),
    (
        "same-file interface on a directive",
        "import { Directive } from '@angular/core';
interface Foo { a: number }
@Directive({ selector: '[d]' })
export class D { constructor(f: Foo) {} }",
    ),
    (
        "same-file interface on a pipe",
        "import { Pipe } from '@angular/core';
interface Foo { a: number }
@Pipe({ name: 'p' })
export class P { constructor(f: Foo) {} transform() {} }",
    ),
    (
        "same-file interface on an NgModule",
        "import { NgModule } from '@angular/core';
interface Foo { a: number }
@NgModule({})
export class M { constructor(f: Foo) {} }",
    ),
    (
        "same-file interface on a component",
        "import { Component } from '@angular/core';
interface Foo { a: number }
@Component({ selector: 'c', template: '' })
export class C { constructor(f: Foo) {} }",
    ),
];

/// A name that is a value as well as a type stays the token, as in ngtsc:
/// declarations put before a class whose constructor takes `f: Foo`.
const LOCAL_VALUE_TOKEN_CASES: &[(&str, &str)] = &[
    ("interface merged with a class", "interface Foo { a: number }\nclass Foo {}"),
    ("enum", "enum Foo { A }"),
    (
        "interface merged with a namespace holding a value",
        "interface Foo { a: number }\nnamespace Foo { export const x = 1; }",
    ),
    // A `var` binds in the enclosing scope, also from a block or a loop.
    (
        "interface merged with a var in a block",
        "interface Foo { a: number }\n{ var Foo = class {}; }",
    ),
    (
        "interface merged with a loop var",
        "interface Foo { a: number }\nfor (var Foo = class {}; false; ) {}",
    ),
];

#[test]
fn local_value_ctor_dep_stays_the_token() {
    for (name, decls) in LOCAL_VALUE_TOKEN_CASES {
        let source = format!(
            "import {{ Injectable }} from '@angular/core';
{decls}
@Injectable()
export class S {{ constructor(f: Foo) {{}} }}"
        );
        let code = compile(&source);
        assert!(code.contains("new(__ngFactoryType__||S)(i0.ɵɵinject(Foo))"), "{name}:\n{code}");
        assert!(code.contains("()=>[{type:Foo}]"), "{name} (metadata):\n{code}");
        let code = compile_partial(&source);
        assert!(code.contains("deps:[{token:Foo}]"), "{name}:\n{code}");

        let source = format!(
            "import {{ Component }} from '@angular/core';
{decls}
@Component({{ selector: 'c', template: '' }})
export class C {{ constructor(f: Foo) {{}} }}"
        );
        let code = compile(&source);
        assert!(
            code.contains("new(__ngFactoryType__||C)(i0.ɵɵdirectiveInject(Foo))"),
            "{name} (component):\n{code}"
        );
        let code = compile_partial(&source);
        assert!(code.contains("deps:[{token:Foo}]"), "{name} (component):\n{code}");
    }
}

/// A `declare global` interface merges with the lib's value of the same name,
/// so ngtsc keeps the token.
#[test]
fn global_interface_ctor_dep_stays_the_token() {
    let code = compile(
        "import { Injectable } from '@angular/core';
declare global { interface Window { a: number } }
@Injectable()
export class S { constructor(w: Window) {} }",
    );
    assert_contains(&code, "new(__ngFactoryType__||S)(i0.ɵɵinject(Window))");
    let code = compile_partial(
        "import { Component } from '@angular/core';
declare global { interface HTMLElement { a: number } }
@Component({ selector: 'c', template: '' })
export class C { constructor(e: HTMLElement) {} }",
    );
    assert_contains(&code, "deps:[{token:HTMLElement}]");
}

/// A nested class named like a top-level interface: its parameter type reads
/// the class.
#[test]
fn nested_class_named_like_an_interface_is_its_own_token() {
    let source = "import { Injectable, Optional, SkipSelf } from '@angular/core';
interface Foo { a: number }
export function make() {
  @Injectable()
  class Foo { constructor(@Optional() @SkipSelf() parent: Foo) {} }
  return Foo;
}";
    assert_contains(&compile(source), "i0.ɵɵinject(Foo,12)");
    assert_contains(&compile_partial(source), "deps:[{token:Foo,optional:true,skipSelf:true}]");
}

/// `NS.Foo` is a class's static when `NS` is a class merged with a namespace.
#[test]
fn class_static_merged_with_a_namespace_interface_is_the_token() {
    for (decorator, inject) in [
        ("Injectable()", "ɵɵinject"),
        ("Component({ selector: 'c', template: '' })", "ɵɵdirectiveInject"),
    ] {
        let name = decorator.split('(').next().unwrap();
        let source = format!(
            "import {{ {name} }} from '@angular/core';
export class NS {{ static Foo = class {{}}; }}
export namespace NS {{ export interface Foo {{}} }}
@{decorator}
export class S {{ constructor(f: NS.Foo) {{}} }}"
        );
        assert_contains(&compile(&source), &format!("i0.{inject}(NS.Foo)"));
        assert_contains(&compile_partial(&source), "deps:[{token:NS.Foo}]");
    }
}

/// An `@Inject` token is used as written, whatever the parameter's type.
#[test]
fn inject_token_on_a_local_interface_param_stays_the_token() {
    for decorator in ["Injectable()", "Component({ selector: 'c', template: '' })"] {
        let name = decorator.split('(').next().unwrap();
        let source = format!(
            "import {{ {name}, Inject, InjectionToken }} from '@angular/core';
interface Foo {{ a: number }}
const FOO = new InjectionToken<Foo>('foo');
@{decorator}
export class S {{ constructor(@Inject(FOO) f: Foo) {{}} }}"
        );
        let code = compile(&source);
        assert_contains(&code, "(FOO))");
        assert_not_contains(&code, "ɵɵinvalidFactory");
        let code = compile_partial(&source);
        assert_contains(&code, "deps:[{token:FOO}]");
    }
}

#[test]
fn invalid_ctor_dep_makes_the_full_factory_invalid() {
    for (name, source) in INVALID_DEP_CASES {
        let code = compile_invalid_deps(source, CompilationMode::Full);
        assert!(
            code.contains("_Factory(__ngFactoryType__){i0.ɵɵinvalidFactory();}"),
            "{name}:\n{code}"
        );
        assert!(!code.contains("ɵɵinvalidFactoryDep"), "{name}:\n{code}");
    }
}

#[test]
fn invalid_ctor_dep_makes_the_partial_deps_invalid() {
    for (name, source) in INVALID_DEP_CASES {
        let code = compile_invalid_deps(source, CompilationMode::Partial);
        assert!(code.contains("deps:\"invalid\""), "{name}:\n{code}");
        assert!(!code.contains("token:null"), "{name}:\n{code}");
    }
}

const SCHEMAS_MODULE: &str = "
import { NgModule, NO_ERRORS_SCHEMA, CUSTOM_ELEMENTS_SCHEMA } from '@angular/core';
@NgModule({ schemas: [NO_ERRORS_SCHEMA, CUSTOM_ELEMENTS_SCHEMA] })
export class M {}
";

#[test]
fn ng_module_schemas_are_left_out_of_the_full_definition() {
    let code = compile(SCHEMAS_MODULE);
    assert_contains(&code, "i0.ɵɵdefineNgModule({type:M})");
    // The class metadata still lists them.
    assert_contains(&code, "args:[{schemas:[NO_ERRORS_SCHEMA,CUSTOM_ELEMENTS_SCHEMA]}]");
}

#[test]
fn ng_module_schemas_are_left_out_of_the_partial_declaration() {
    let code = compile_partial(SCHEMAS_MODULE);
    assert_contains(
        &code,
        "ɵɵngDeclareNgModule({minVersion:\"14.0.0\",version:\"22.2.3\",ngImport:i0,type:M})",
    );
    assert_contains(&code, "args:[{schemas:[NO_ERRORS_SCHEMA,CUSTOM_ELEMENTS_SCHEMA]}]");
}

#[test]
fn directive_query_predicates_are_pooled_before_host_binding_constants() {
    let code = compile(
        "
import { Directive, ViewChild, ContentChild } from '@angular/core';
@Directive({ selector: '[d]', host: { '[style]': '{color: c, width: w}', '[class]': '[c, w]' } })
export class D {
  c = 'red'; w = 1;
  @ViewChild('test1') a: any;
  @ContentChild('c1') c1: any;
}
",
    );
    // Content queries first, then view queries, then the host pure functions.
    assert_contains(
        &code,
        "const_c0=[\"c1\"];const_c1=[\"test1\"];const_c2=(a0,a1)=>({color:a0,width:a1});const_c3=(a0,a1)=>[a0,a1];",
    );
    assert_contains(&code, "i0.ɵɵcontentQuery(dirIndex,_c0,5)");
    assert_contains(&code, "i0.ɵɵviewQuery(_c1,5)");
    assert_contains(&code, "i0.ɵɵpureFunction2(4,_c2,ctx.c,ctx.w)");
    assert_contains(&code, "i0.ɵɵpureFunction2(7,_c3,ctx.c,ctx.w)");
}

#[test]
fn directive_query_predicates_continue_the_file_numbering() {
    let code = compile(
        "
import { Directive, ViewChild, ViewChildren, ContentChildren } from '@angular/core';
@Directive({ selector: '[d1]', host: { '[style]': '{color: c}' } })
export class D1 {
  c = 'red';
  @ViewChild('v1') a: any;
  @ContentChildren('k1,k2') b: any;
}
@Directive({ selector: '[d2]' })
export class D2 {
  @ViewChildren('v2') a: any;
}
",
    );
    assert_contains(
        &code,
        "const_c0=[\"k1\",\"k2\"];const_c1=[\"v1\"];const_c2=(a0)=>({color:a0});",
    );
    assert_contains(&code, "const_c3=[\"v2\"];");
    assert_contains(&code, "i0.ɵɵcontentQuery(dirIndex,_c0,4)");
    assert_contains(&code, "i0.ɵɵviewQuery(_c1,5)");
    assert_contains(&code, "i0.ɵɵviewQuery(_c3,5)");
}

const DEFAULT_IMPORT: &str = "
import { Injectable, Component, Inject } from '@angular/core';
import Foo from './foo';
@Injectable()
export class S { constructor(f: Foo, @Inject(Foo) g: Foo) {} }
@Component({ selector: 'c', template: '' })
export class C { constructor(f: Foo) {} }
";

#[test]
fn default_imported_token_keeps_its_local_name() {
    for mode in [CompilationMode::Full, CompilationMode::Partial] {
        for code in [
            compile_with(
                DEFAULT_IMPORT,
                &TransformOptions { compilation_mode: mode, ..Default::default() },
            ),
            compile_without_metadata(DEFAULT_IMPORT, mode),
        ] {
            assert_contains(&code, "importFoofrom'./foo';");
            assert_not_contains(&code, "i1.default");
            assert_not_contains(&code, "import*asi1");
            if mode == CompilationMode::Full {
                assert_contains(&code, "(i0.ɵɵinject(Foo),i0.ɵɵinject(Foo))");
                assert_contains(&code, "(i0.ɵɵdirectiveInject(Foo))");
            } else {
                assert_contains(&code, "type:S,deps:[{token:Foo},{token:Foo}]");
                assert_contains(&code, "type:C,deps:[{token:Foo}]");
            }
        }
    }
}

const DEFAULT_IMPORT_OVERRIDDEN: &str = "
import { Injectable, Directive, Component, Inject, Attribute, Optional } from '@angular/core';
import Foo from './foo';
import Bar from './bar';
import { TOKEN } from './tok';
@Injectable()
export class S { constructor(@Inject(TOKEN) f: Foo, @Optional() b: Bar) {} }
@Directive({ selector: '[x]' })
export class D { constructor(@Attribute('x') f: Foo) {} }
@Component({ selector: 'c', template: '' })
export class C { constructor(@Optional() @Inject(TOKEN) f: Foo) {} }
";

#[test]
fn default_import_overridden_by_inject_or_attribute_is_elided_without_metadata() {
    // `@Inject` / `@Attribute` replace the type as the factory's token, so
    // without class metadata nothing names `Foo` and ngtsc drops its import.
    // `@Optional()` keeps the type as the token.
    for mode in [CompilationMode::Full, CompilationMode::Partial] {
        let code = compile_without_metadata(DEFAULT_IMPORT_OVERRIDDEN, mode);
        assert_not_contains(&code, "importFoofrom");
        assert_contains(&code, "importBarfrom'./bar';");
        assert_contains(&code, "import{TOKEN}from'./tok';");
        if mode == CompilationMode::Full {
            assert_contains(&code, "(i0.ɵɵinject(TOKEN),i0.ɵɵinject(Bar,8))");
            assert_contains(&code, "(i0.ɵɵinjectAttribute(\"x\"))");
        } else {
            assert_contains(&code, "type:S,deps:[{token:TOKEN},{token:Bar,optional:true}]");
        }

        // The metadata's `ctorParameters` still names it (`type: Foo`).
        let code = compile_with(
            DEFAULT_IMPORT_OVERRIDDEN,
            &TransformOptions { compilation_mode: mode, ..Default::default() },
        );
        assert_contains(&code, "importFoofrom'./foo';");
    }
}

const INJECT_TOKENS: &str = "
import { Injectable, Component, Inject, Optional, DOCUMENT } from '@angular/core';
import { TOKEN, Svc } from './tok';
import { TOKEN as TK } from './tok';
import * as t from './tok';
@Injectable()
export class S {
  constructor(@Inject(TOKEN) a: string, @Inject(DOCUMENT) b: Document, c: Svc, @Optional() @Inject(TK) d: any, @Inject(t.TOKEN) e: any) {}
}
@Component({ selector: 'c', template: '' })
export class C { constructor(@Inject(TOKEN) a: string, @Inject(DOCUMENT) b: any) {} }
";

#[test]
fn inject_token_is_kept_as_written() {
    for mode in [CompilationMode::Full, CompilationMode::Partial] {
        for code in [
            compile_with(
                INJECT_TOKENS,
                &TransformOptions { compilation_mode: mode, ..Default::default() },
            ),
            compile_without_metadata(INJECT_TOKENS, mode),
        ] {
            // The imports the factory names stay; only the type token is namespaced.
            assert_contains(&code, "import{TOKEN}from");
            assert_contains(&code, "import{TOKENasTK}from'./tok';");
            assert_contains(&code, "import*astfrom'./tok';");
            assert_contains(&code, "DOCUMENT}from");
            assert_not_contains(&code, "i1.TOKEN");
            assert_not_contains(&code, "i0.DOCUMENT");
            if mode == CompilationMode::Full {
                assert_contains(
                    &code,
                    "(i0.ɵɵinject(TOKEN),i0.ɵɵinject(DOCUMENT),i0.ɵɵinject(i1.Svc),i0.ɵɵinject(TK,8),i0.ɵɵinject(t.TOKEN))",
                );
                assert_contains(
                    &code,
                    "(i0.ɵɵdirectiveInject(TOKEN),i0.ɵɵdirectiveInject(DOCUMENT))",
                );
            } else {
                assert_contains(
                    &code,
                    "deps:[{token:TOKEN},{token:DOCUMENT},{token:i1.Svc},{token:TK,optional:true},{token:t.TOKEN}]",
                );
                assert_contains(&code, "type:C,deps:[{token:TOKEN},{token:DOCUMENT}]");
            }
        }
    }
}

/// `ViewEncapsulation.ExperimentalIsolatedShadowDom` (4), in every mode.
#[test]
fn isolated_shadow_dom() {
    let source = "import { Component, ViewEncapsulation } from '@angular/core';
@Component({ selector: 'a-a', template: '<b></b>', styles: 'b{}', encapsulation: ViewEncapsulation.ExperimentalIsolatedShadowDom }) export class A { }";
    let linked = r#"styles:["b{}"],encapsulation:4}"#;
    assert_contains(&compile(source), linked);
    let partial = compile_partial(source);
    assert_contains(
        &partial,
        r#"isInline:true,styles:["b{}"],encapsulation:i0.ViewEncapsulation.ExperimentalIsolatedShadowDom}"#,
    );
    let allocator = Allocator::default();
    let options =
        TransformOptions { compilation_mode: CompilationMode::Partial, ..Default::default() };
    let library = transform_angular_file(&allocator, "test.ts", source, Some(&options), None).code;
    let result = oxc_angular_compiler::linker::link(&allocator, &library, "test.mjs");
    let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    assert_contains(&code, linked);
}

/// `extractControlDirectiveDefinition`: a class with a method `ɵngControlCreate`
/// gets `ɵɵControlFeature`, after `ɵɵNgOnChangesFeature`, with the name in an
/// `Array<'name'>` type of its first parameter. A static method or a property
/// doesn't count.
#[test]
fn control_feature() {
    let source = "import { Component, Directive } from '@angular/core';
@Directive({ selector: '[a]' }) export class A { ɵngControlCreate(host: any) {} }
@Component({ selector: 'b-b', template: '' }) export class B { ngOnChanges() {} ɵngControlCreate(host: Array<'formField'>) {} }
@Directive({ selector: '[c]' }) export class C { 'ɵngControlCreate'(host?: Array<'x'>) {} }
@Directive({ selector: '[d]' }) export class D { static ɵngControlCreate(host: any) {} }
@Directive({ selector: '[e]' }) export class E { ɵngControlCreate = (host: any) => {}; }
@Directive({ selector: '[f]' }) export class F { ɵngControlCreate() {} }
@Directive({ selector: '[g]' }) export class G { ɵngControlCreate(host: Map<'x', 'y'>) {} }";
    let code = compile(source);
    for expected in [
        r#"type:A,selectors:[["","a",""]],features:[i0.ɵɵControlFeature(null)]}"#,
        r#"features:[i0.ɵɵNgOnChangesFeature,i0.ɵɵControlFeature("formField")],decls:0"#,
        r#"type:C,selectors:[["","c",""]],features:[i0.ɵɵControlFeature("x")]}"#,
        r#"type:D,selectors:[["","d",""]]}"#,
        r#"type:E,selectors:[["","e",""]]}"#,
        r#"type:F,selectors:[["","f",""]],features:[i0.ɵɵControlFeature(null)]}"#,
        r#"type:G,selectors:[["","g",""]],features:[i0.ɵɵControlFeature(null)]}"#,
    ] {
        assert_contains(&code, expected);
    }
}

/// A computed name names no member to ngtsc's reflection host, whatever its value.
#[test]
fn on_changes_feature_needs_a_named_method() {
    let code = compile(
        "import { Directive } from '@angular/core';
@Directive({ selector: '[a]' }) export class A { ['ngOnChanges']() {} }
@Directive({ selector: '[b]' }) export class B { 'ngOnChanges'() {} }
@Directive({ selector: '[c]' }) export class C { static ngOnChanges() {} }
@Directive({ selector: '[d]' }) export class D { get ngOnChanges() { return () => {}; } }",
    );
    assert_contains(&code, r#"type:A,selectors:[["","a",""]]}"#);
    assert_contains(&code, r#"type:B,selectors:[["","b",""]],features:[i0.ɵɵNgOnChangesFeature]}"#);
    assert_contains(&code, r#"type:C,selectors:[["","c",""]]}"#);
    assert_contains(&code, r#"type:D,selectors:[["","d",""]]}"#);
}

/// An `accessor` field declares inputs and outputs like a property.
#[test]
fn signal_inputs_and_outputs_on_accessors() {
    let code = compile(
        "import { Directive, input, model, output } from '@angular/core';
@Directive({ selector: '[a]' }) export class A { accessor x = input(1); accessor y = model(2); accessor z = output(); }",
    );
    assert_contains(&code, r#"inputs:{x:[1,"x"],y:[1,"y"]},outputs:{y:"yChange",z:"z"}"#);
    assert_contains(
        &code,
        r#"null,{x:[{type:i0.Input,args:[{isSignal:true,alias:"x",required:false}]}],y:[{type:i0.Input,args:[{isSignal:true,alias:"y",required:false}]},{type:i0.Output,args:["yChange"]}],z:[{type:i0.Output,args:["z"]}]}"#,
    );
}

/// `input?.(1)` is a call like `input(1)`.
#[test]
fn optional_calls_of_initializer_functions() {
    let code = compile(
        "import { Directive, contentChild, input, model, output } from '@angular/core';
@Directive({ selector: '[a]' }) export class A { x = input?.(1); y = output?.(); z = contentChild?.('q'); m = model?.<number>(); }",
    );
    assert_contains(&code, "i0.ɵɵcontentQuerySignal(dirIndex,ctx.z,_c0,5);");
    assert_contains(&code, r#"inputs:{x:[1,"x"],m:[1,"m"]},outputs:{y:"y",m:"mChange"}"#);
    assert_contains(&code, r#"x=input?.(1,/*@ts-ignore*/...(ngDevMode?[{debugName:"x"}]:"#);
}

/// A template literal without substitutions is a selector list like a string.
/// Behind `forwardRef` it stays an expression.
#[test]
fn template_literals_as_query_selectors() {
    let code = compile(
        "import { Component, contentChildren, forwardRef, viewChild } from '@angular/core';
@Component({ selector: 'a-a', template: '' }) export class A { a = viewChild(`a`); b = contentChildren(`b,c`); c = viewChild(`a${1}`); d = viewChild(forwardRef(() => `b` as any)); }",
    );
    assert_contains(&code, r#"const_c0=["b","c"];const_c1=["a"];"#);
    assert_contains(&code, "i0.ɵɵcontentQuerySignal(dirIndex,ctx.b,_c0,4);");
    assert_contains(&code, "i0.ɵɵviewQuerySignal(ctx.a,_c1,5)(ctx.c,`a${1}`,5)(ctx.d,`b`,5);");
}

/// `temporaryAllocator` declares `_t` where it is first needed, after the
/// `ɵɵqueryAdvance` of leading signal queries.
#[test]
fn query_temporary_is_declared_at_its_first_use() {
    let code = compile(
        "import { Component, ViewChild, ViewChildren, viewChild } from '@angular/core';
@Component({ selector: 'a-a', template: '' }) export class A { s = viewChild('x'); t = viewChild('x'); @ViewChild('x') x: any; @ViewChildren('x') y: any; }",
    );
    assert_contains(
        &code,
        "if((rf&2)){i0.ɵɵqueryAdvance(2);let_t;(i0.ɵɵqueryRefresh((_t=i0.ɵɵloadQuery()))&&(ctx.x=_t.first));",
    );
}

/// Metadata expressions are emitted as written, whatever their syntax: one that
/// the output AST has no node for used to drop the whole value it was part of.
#[test]
fn metadata_expressions_of_any_syntax() {
    let code = compile(
        "import { Component, Directive, Injectable, InjectionToken, NgModule, ViewChild } from '@angular/core';
const T = new InjectionToken<any>('t'); let n = 0; declare const o: any;
@Component({ selector: 'a-a', template: '', providers: [{ provide: T, useValue: /ab+c/gi }, { provide: T, useValue: 10n }], viewProviders: [{ provide: T, useValue: import.meta.url }], animations: [{ x: ~5 }] }) export class A {}
@Directive({ selector: '[b]', providers: [{ provide: T, useValue: n++ }, { provide: T, useFactory: () => { o.x = 1; return delete o.a; } }] }) export class B { @ViewChild('v', { read: o.r ??= 1 }) v: any }
@NgModule({ providers: [{ provide: T, useValue: import(\"./x\") }] }) export class M {}
@Injectable({ providedIn: 'root', useValue: /x/ as any }) export class I {}",
    );
    for expected in [
        "features:[i0.ɵɵProvidersFeature([{provide:T,useValue:/ab+c/gi},{provide:T,useValue:10n}],[{provide:T,useValue:import.meta.url}])]",
        "data:{animation:[{x:~5}]}",
        "features:[i0.ɵɵProvidersFeature([{provide:T,useValue:n++},{provide:T,useFactory:()=>{o.x=1;returndeleteo.a;}}])]",
        "i0.ɵɵviewQuery(_c0,5,o.r??=1);",
        "defineInjector({providers:[{provide:T,useValue:import(\"./x\")}]})",
        "(__ngConditionalFactory__=/x/);",
        // `setClassMetadata` shows the same arguments.
        "args:[{selector:\"a-a\",template:\"\",providers:[{provide:T,useValue:/ab+c/gi},{provide:T,useValue:10n}],viewProviders:[{provide:T,useValue:import.meta.url}],animations:[{x:~5}]}]",
        "args:[\"v\",{read:o.r??=1}]",
    ] {
        assert_contains(&code, expected);
    }
}

/// A deliberate difference (#132, #158 of the ngtsc comparison): ngtsc writes
/// `ɵprov` before the `ɵfac` it reads, and injecting the class then throws
/// "record.factory is not a function".
#[test]
fn injectable_ng_module_reads_its_factory_after_it_is_set() {
    let code = compile(
        "
import { Injectable, NgModule } from '@angular/core';
@NgModule({}) @Injectable({ providedIn: 'root' }) export class M {}
",
    );
    let position = |field: &str| {
        code.find(&format!("staticɵ{field}=")).unwrap_or_else(|| panic!("no ɵ{field}: {code}"))
    };
    assert!(position("fac") < position("prov"), "{code}");
    assert_contains(&code, "ɵɵdefineInjectable({token:M,factory:M.ɵfac,providedIn:\"root\"})");
}
