//! A constructor's rest parameter (`...args`) is a constructor parameter like
//! any other, as in ngtsc's `getConstructorParameters`: it gets a factory dep,
//! a class metadata entry and a JIT `ctorParameters` entry, and its Angular
//! decorators are removed from the emitted constructor. oxc keeps it apart in
//! `FormalParameters.rest`. Every expectation below is ngtsc's output.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{CompilationMode, TransformOptions, transform_angular_file};

fn transform_with(source: &str, options: &TransformOptions) -> String {
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "test.ts", source, Some(options), None);
    assert!(result.diagnostics.is_empty(), "unexpected diagnostics: {:?}", result.diagnostics);
    result.code.chars().filter(|c| !c.is_whitespace()).collect()
}

fn transform(source: &str) -> String {
    transform_with(source, &TransformOptions::default())
}

fn transform_partial(source: &str) -> String {
    transform_with(
        source,
        &TransformOptions { compilation_mode: CompilationMode::Partial, ..Default::default() },
    )
}

fn transform_jit(source: &str) -> String {
    transform_with(source, &TransformOptions { jit: true, ..Default::default() })
}

fn diagnostics(source: &str) -> Vec<String> {
    let allocator = Allocator::default();
    let result = transform_angular_file(
        &allocator,
        "test.ts",
        source,
        Some(&TransformOptions::default()),
        None,
    );
    result.diagnostics.iter().map(|d| d.message.to_string()).collect()
}

const INJECTABLES: &str = r"
import {Injectable, Inject, InjectionToken, Optional, Attribute} from '@angular/core';
export const T = new InjectionToken<string>('T');
export class A {}
export class Foo {}
@Injectable() export class RestOnly { constructor(...args: any[]) {} }
@Injectable() export class RestInject { constructor(@Inject(T) ...args: any[]) {} }
@Injectable() export class MixedRest { constructor(a: A, @Inject(T) ...rest: string[]) {} }
@Injectable() export class RestArrFoo { constructor(...args: Array<Foo>) {} }
@Injectable() export class RestNone { constructor(...args) {} }
@Injectable() export class RestOpt { constructor(@Optional() ...args: Foo[]) {} }
@Injectable() export class RestAttr { constructor(@Attribute('x') ...rest: string[]) {} }
";

#[test]
fn full_factory_injects_the_rest_param() {
    let code = transform(INJECTABLES);
    // No token for `any[]` / no annotation / `Foo[]`: the whole factory is invalid.
    assert!(
        code.contains("functionRestOnly_Factory(__ngFactoryType__){i0.ɵɵinvalidFactory();}"),
        "{code}"
    );
    assert!(
        code.contains("functionRestNone_Factory(__ngFactoryType__){i0.ɵɵinvalidFactory();}"),
        "{code}"
    );
    assert!(
        code.contains("functionRestOpt_Factory(__ngFactoryType__){i0.ɵɵinvalidFactory();}"),
        "{code}"
    );
    assert!(code.contains("returnnew(__ngFactoryType__||RestInject)(i0.ɵɵinject(T));"), "{code}");
    assert!(
        code.contains("returnnew(__ngFactoryType__||MixedRest)(i0.ɵɵinject(A),i0.ɵɵinject(T));"),
        "{code}"
    );
    assert!(
        code.contains("returnnew(__ngFactoryType__||RestArrFoo)(i0.ɵɵinject(Array));"),
        "{code}"
    );
    assert!(
        code.contains("returnnew(__ngFactoryType__||RestAttr)(i0.ɵɵinjectAttribute(\"x\"));"),
        "{code}"
    );
}

#[test]
fn full_class_metadata_lists_the_rest_param() {
    let code = transform(INJECTABLES);
    assert!(
        code.contains(
            "ɵsetClassMetadata(RestOnly,[{type:Injectable}],()=>[{type:undefined}],null)"
        ),
        "{code}"
    );
    assert!(
        code.contains(
            "ɵsetClassMetadata(RestInject,[{type:Injectable}],()=>[{type:undefined,decorators:[{type:Inject,args:[T]}]}],null)"
        ),
        "{code}"
    );
    assert!(
        code.contains(
            "ɵsetClassMetadata(MixedRest,[{type:Injectable}],()=>[{type:A},{type:undefined,decorators:[{type:Inject,args:[T]}]}],null)"
        ),
        "{code}"
    );
    assert!(
        code.contains("ɵsetClassMetadata(RestArrFoo,[{type:Injectable}],()=>[{type:Array}],null)"),
        "{code}"
    );
    assert!(
        code.contains(
            "ɵsetClassMetadata(RestOpt,[{type:Injectable}],()=>[{type:undefined,decorators:[{type:Optional}]}],null)"
        ),
        "{code}"
    );
}

#[test]
fn full_output_drops_angular_decorators_from_the_rest_param() {
    let code = transform(INJECTABLES);
    assert!(code.contains("classRestInject{constructor(...args:any[]){}"), "{code}");
    assert!(code.contains("classMixedRest{constructor(a:A,...rest:string[]){}"), "{code}");
    assert!(code.contains("classRestOpt{constructor(...args:Foo[]){}"), "{code}");
    assert!(code.contains("classRestAttr{constructor(...rest:string[]){}"), "{code}");
}

#[test]
fn partial_factory_deps_and_ctor_params_list_the_rest_param() {
    let code = transform_partial(INJECTABLES);
    assert!(code.contains("type:RestOnly,deps:\"invalid\""), "{code}");
    assert!(code.contains("type:RestNone,deps:\"invalid\""), "{code}");
    assert!(code.contains("type:RestInject,deps:[{token:T}]"), "{code}");
    assert!(code.contains("type:MixedRest,deps:[{token:A},{token:T}]"), "{code}");
    assert!(code.contains("type:RestArrFoo,deps:[{token:Array}]"), "{code}");
    assert!(code.contains("type:RestAttr,deps:[{token:\"x\",attribute:true}]"), "{code}");
    assert!(
        code.contains(
            "type:RestOnly,decorators:[{type:Injectable}],ctorParameters:()=>[{type:undefined}]"
        ),
        "{code}"
    );
    assert!(
        code.contains(
            "type:MixedRest,decorators:[{type:Injectable}],ctorParameters:()=>[{type:A},{type:undefined,decorators:[{type:Inject,args:[T]}]}]"
        ),
        "{code}"
    );
}

#[test]
fn every_decorator_kind_injects_the_rest_param() {
    let source = r"
import {Component, Pipe, NgModule, Inject, InjectionToken, Optional} from '@angular/core';
export const T = new InjectionToken<string>('T');
@Component({selector: 'c', template: ''}) export class Cmp { constructor(@Inject(T) ...args: any[]) {} }
@Pipe({name: 'p'}) export class P { constructor(@Inject(T) ...args: any[]) {} transform(v: any) { return v; } }
@NgModule({}) export class M { constructor(@Optional() @Inject(T) ...args: any[]) {} }
";
    let code = transform(source);
    assert!(code.contains("returnnew(__ngFactoryType__||Cmp)(i0.ɵɵdirectiveInject(T));"), "{code}");
    assert!(
        code.contains("returnnew(__ngFactoryType__||P)(i0.ɵɵdirectiveInject(T,16));"),
        "{code}"
    );
    assert!(code.contains("returnnew(__ngFactoryType__||M)(i0.ɵɵinject(T,8));"), "{code}");
    assert!(
        code.contains("()=>[{type:undefined,decorators:[{type:Optional},{type:Inject,args:[T]}]}]"),
        "{code}"
    );
    let partial = transform_partial(source);
    assert!(partial.contains("type:Cmp,deps:[{token:T}]"), "{partial}");
    assert!(partial.contains("type:P,deps:[{token:T}]"), "{partial}");
    assert!(partial.contains("type:M,deps:[{token:T,optional:true}]"), "{partial}");
}

#[test]
fn jit_ctor_parameters_list_the_rest_param() {
    let code = transform_jit(INJECTABLES);
    // TypeScript's serialization of the rest annotation: an array type is
    // `Array`, `Array<Foo>` is `Array`, no annotation is a bare `null`.
    assert!(
        code.contains(
            "classRestOnly{constructor(...args){}staticctorParameters=()=>[{type:Array}];"
        ),
        "{code}"
    );
    assert!(
        code.contains(
            "classRestInject{constructor(...args){}staticctorParameters=()=>[{type:Array,decorators:[{type:Inject,args:[T]}]}];"
        ),
        "{code}"
    );
    assert!(
        code.contains(
            "classMixedRest{constructor(a,...rest){}staticctorParameters=()=>[{type:A},{type:Array,decorators:[{type:Inject,args:[T]}]}];"
        ),
        "{code}"
    );
    assert!(
        code.contains(
            "classRestArrFoo{constructor(...args){}staticctorParameters=()=>[{type:Array}];"
        ),
        "{code}"
    );
    assert!(
        code.contains("classRestNone{constructor(...args){}staticctorParameters=()=>[null];"),
        "{code}"
    );
    assert!(
        code.contains(
            "classRestOpt{constructor(...args){}staticctorParameters=()=>[{type:Array,decorators:[{type:Optional}]}];"
        ),
        "{code}"
    );
}

#[test]
fn jit_rest_param_types() {
    let code = transform_jit(
        r"
import {Injectable} from '@angular/core';
export class A {}
@Injectable() export class NullU { constructor(...rest: string[] | null) {} }
@Injectable() export class Tup { constructor(...rest: [A]) {} }
@Injectable() export class Destr { constructor(...[a, b]: [A, A]) {} }
",
    );
    assert!(
        code.contains("classNullU{constructor(...rest){}staticctorParameters=()=>[{type:Array}];"),
        "{code}"
    );
    assert!(
        code.contains("classTup{constructor(...rest){}staticctorParameters=()=>[{type:Array}];"),
        "{code}"
    );
    assert!(
        code.contains("classDestr{constructor(...[a,b]){}staticctorParameters=()=>[{type:Array}];"),
        "{code}"
    );
}

#[test]
fn jit_lowers_a_foreign_rest_decorator_with_the_rest_index() {
    let code = transform_jit(
        r"
import {Injectable, Inject, InjectionToken} from '@angular/core';
export const T = new InjectionToken<string>('T');
export class A {}
function Dec(x: any): any { return () => {}; }
@Injectable() export class NonNg { constructor(a: A, @Dec(1) @Inject(T) ...rest: any[]) {} }
",
    );
    assert!(code.contains("classNonNg{constructor(a,...rest){}"), "{code}");
    assert!(
        code.contains(
            "staticctorParameters=()=>[{type:A},{type:Array,decorators:[{type:Inject,args:[T]}]}];"
        ),
        "{code}"
    );
    assert!(code.contains("NonNg=__decorate([Injectable(),__param(1,Dec(1))],NonNg);"), "{code}");
}

#[test]
fn destructured_rest_param_and_parameter_property() {
    let source = r"
import {Injectable, Inject, InjectionToken} from '@angular/core';
export const T = new InjectionToken<string>('T');
export class A {}
@Injectable() export class Destr { constructor(...[a, b]: [A, A]) {} }
@Injectable() export class DestrInj { constructor(@Inject(T) ...[a, b]: any[]) {} }
@Injectable() export class PropMix { constructor(private a: A, @Inject(T) ...rest: any[]) {} }
";
    let code = transform(source);
    assert!(
        code.contains("functionDestr_Factory(__ngFactoryType__){i0.ɵɵinvalidFactory();}"),
        "{code}"
    );
    assert!(
        code.contains("ɵsetClassMetadata(Destr,[{type:Injectable}],()=>[{type:undefined}],null)"),
        "{code}"
    );
    assert!(code.contains("returnnew(__ngFactoryType__||DestrInj)(i0.ɵɵinject(T));"), "{code}");
    assert!(
        code.contains("returnnew(__ngFactoryType__||PropMix)(i0.ɵɵinject(A),i0.ɵɵinject(T));"),
        "{code}"
    );
    assert!(
        code.contains(
            "ɵsetClassMetadata(PropMix,[{type:Injectable}],()=>[{type:A},{type:undefined,decorators:[{type:Inject,args:[T]}]}],null)"
        ),
        "{code}"
    );
    let jit = transform_jit(source);
    assert!(
        jit.contains(
            "classDestrInj{constructor(...[a,b]){}staticctorParameters=()=>[{type:Array,decorators:[{type:Inject,args:[T]}]}];"
        ),
        "{jit}"
    );
    assert!(
        jit.contains(
            "staticctorParameters=()=>[{type:A},{type:Array,decorators:[{type:Inject,args:[T]}]}];"
        ),
        "{jit}"
    );
}

#[test]
fn inject_without_a_token_on_the_rest_param_is_an_error() {
    let errors = diagnostics(
        r"
import {Injectable, Inject} from '@angular/core';
@Injectable() export class BadArity { constructor(@Inject() ...args: any[]) {} }
",
    );
    assert_eq!(errors, ["Unexpected number of arguments to @Inject()."]);
}

#[test]
fn service_with_only_a_rest_param_is_an_error() {
    let errors = diagnostics(
        r"
import {Service} from '@angular/core';
@Service() export class S { constructor(...args: any[]) {} }
",
    );
    assert_eq!(
        errors,
        [
            "@Service class cannot use constructor dependency injection. Use the `inject` function instead."
        ]
    );
}

const TYPE_PARAMS: &str = r"
import {Injectable, Inject, InjectionToken} from '@angular/core';
export const T = new InjectionToken<string>('T');
export class Foo {}
@Injectable() export class Gen<P extends any[]> { constructor(...args: P) {} }
@Injectable() export class Shadow<Foo extends any[]> { constructor(...args: Foo) {} }
@Injectable() export class GenInject<P extends any[]> { constructor(@Inject(T) ...args: P) {} }
@Injectable() export class GenMixed<P extends any[]> { constructor(a: Foo, @Inject(T) ...args: P) {} }
@Injectable() export class GenNR<P> { constructor(x: P) {} }
";

#[test]
fn rest_param_typed_with_a_class_type_parameter_has_no_token() {
    // A type parameter has no value (`typeToValue`), also one named like a
    // class of the file; a plain parameter typed with one too (`GenNR`).
    let code = transform(TYPE_PARAMS);
    for class in ["Gen", "Shadow", "GenNR"] {
        assert!(
            code.contains(&format!(
                "function{class}_Factory(__ngFactoryType__){{i0.ɵɵinvalidFactory();}}"
            )),
            "{code}"
        );
        assert!(
            code.contains(&format!(
                "ɵsetClassMetadata({class},[{{type:Injectable}}],()=>[{{type:undefined}}],null)"
            )),
            "{code}"
        );
    }
    assert!(code.contains("returnnew(__ngFactoryType__||GenInject)(i0.ɵɵinject(T));"), "{code}");
    assert!(
        code.contains("returnnew(__ngFactoryType__||GenMixed)(i0.ɵɵinject(Foo),i0.ɵɵinject(T));"),
        "{code}"
    );

    let partial = transform_partial(TYPE_PARAMS);
    assert!(partial.contains("type:Gen,deps:\"invalid\""), "{partial}");
    assert!(partial.contains("type:Shadow,deps:\"invalid\""), "{partial}");
    assert!(partial.contains("type:GenNR,deps:\"invalid\""), "{partial}");
    assert!(partial.contains("type:GenInject,deps:[{token:T}]"), "{partial}");
    assert!(partial.contains("type:GenMixed,deps:[{token:Foo},{token:T}]"), "{partial}");

    let jit = transform_jit(TYPE_PARAMS);
    assert!(
        jit.contains("classGen{constructor(...args){}staticctorParameters=()=>[{type:undefined}];"),
        "{jit}"
    );
    assert!(
        jit.contains(
            "classShadow{constructor(...args){}staticctorParameters=()=>[{type:undefined}];"
        ),
        "{jit}"
    );
    assert!(
        jit.contains(
            "classGenInject{constructor(...args){}staticctorParameters=()=>[{type:undefined,decorators:[{type:Inject,args:[T]}]}];"
        ),
        "{jit}"
    );
    assert!(
        jit.contains(
            "classGenMixed{constructor(a,...args){}staticctorParameters=()=>[{type:Foo},{type:undefined,decorators:[{type:Inject,args:[T]}]}];"
        ),
        "{jit}"
    );
}

#[test]
fn component_rest_param_typed_with_a_class_type_parameter_has_no_token() {
    // ngtsc rejects this class (NG2003, no suitable injection token), as it
    // does `x: string`; we write the invalid factory for both, never `P`.
    let source = r"
import {Component} from '@angular/core';
@Component({selector: 'c', template: ''}) export class GenCmp<P extends any[]> { constructor(...args: P) {} }
";
    let compile = |mode| {
        let allocator = Allocator::default();
        let options = TransformOptions { compilation_mode: mode, ..Default::default() };
        let result = transform_angular_file(&allocator, "test.ts", source, Some(&options), None);
        let messages: Vec<String> =
            result.diagnostics.iter().map(|d| d.message.to_string()).collect();
        assert_eq!(
            messages,
            ["No suitable injection token for parameter 'args' of class 'GenCmp'. \
              Find more at https://angular.dev/errors/NG2003"]
        );
        result.code.chars().filter(|c| !c.is_whitespace()).collect::<String>()
    };
    let code = compile(CompilationMode::Full);
    assert!(
        code.contains("functionGenCmp_Factory(__ngFactoryType__){i0.ɵɵinvalidFactory();}"),
        "{code}"
    );
    let partial = compile(CompilationMode::Partial);
    assert!(partial.contains("type:GenCmp,deps:\"invalid\""), "{partial}");
}

#[test]
fn jit_rest_param_typed_with_a_local_type_alias() {
    let code = transform_jit(
        r"
import {Injectable} from '@angular/core';
export class Foo {}
type Args = Foo[];
@Injectable() export class Alias { constructor(...args: Args) {} }
",
    );
    assert!(
        code.contains(
            "classAlias{constructor(...args){}staticctorParameters=()=>[{type:undefined}];"
        ),
        "{code}"
    );
}

#[test]
fn jit_rest_annotation_it_cannot_serialize_is_type_undefined() {
    // `null` is only for a parameter with no annotation and no decorators.
    let code = transform_jit(
        r"
import {Injectable} from '@angular/core';
export class Foo {}
@Injectable() export class RoArr { constructor(...args: readonly Foo[]) {} }
@Injectable() export class UndefU { constructor(...args: Foo[] | undefined) {} }
@Injectable() export class Paren { constructor(...args: (Foo[])) {} }
",
    );
    for class in ["RoArr", "UndefU", "Paren"] {
        assert!(
            code.contains(&format!(
                "class{class}{{constructor(...args){{}}staticctorParameters=()=>[{{type:undefined}}];"
            )),
            "{code}"
        );
    }
}

#[test]
fn jit_rest_param_typed_with_a_type_only_import() {
    // A type-only import is erased, so its name would throw when Angular
    // reads `ctorParameters`. ngtsc gives `undefined` for these types
    // (`args.ts` exports `type Args = [string, number]`,
    // `interface IArr extends Array<string>` and a default `type D = string[]`).
    let code = transform_jit(
        r"
import {Injectable, Inject, InjectionToken} from '@angular/core';
import type {Args} from './args';
import {type IArr} from './args';
import type * as ns from './args';
import type Def from './args';
export const TOKEN = new InjectionToken<any>('t');
@Injectable() export class R1 { constructor(@Inject(TOKEN) ...args: Args) {} }
@Injectable() export class R2 { constructor(@Inject(TOKEN) ...args: IArr) {} }
@Injectable() export class R3 { constructor(@Inject(TOKEN) ...args: ns.Args) {} }
@Injectable() export class R4 { constructor(@Inject(TOKEN) ...args: Def) {} }
@Injectable() export class R5 { constructor(@Inject(TOKEN) ...args: Args | null) {} }
",
    );
    for class in ["R1", "R2", "R3", "R4", "R5"] {
        assert!(
            code.contains(&format!(
                "class{class}{{constructor(...args){{}}staticctorParameters=()=>[{{type:undefined,decorators:[{{type:Inject,args:[TOKEN]}}]}}];"
            )),
            "{code}"
        );
    }
}

#[test]
fn aot_rest_param_typed_with_a_type_only_import() {
    // Already `type: undefined` in the class metadata, with the explicit
    // token in the factory, like ngtsc.
    let source = r"
import {Injectable, Inject, InjectionToken} from '@angular/core';
import type {Args} from './args';
export const TOKEN = new InjectionToken<any>('t');
@Injectable() export class R1 { constructor(@Inject(TOKEN) ...args: Args) {} }
";
    let full = transform(source);
    assert!(full.contains("i0.ɵɵinject(TOKEN)"), "{full}");
    assert!(
        full.contains("()=>[{type:undefined,decorators:[{type:Inject,args:[TOKEN]}]}]"),
        "{full}"
    );
    let partial = transform_partial(source);
    assert!(partial.contains("deps:[{token:TOKEN}]"), "{partial}");
    assert!(
        partial.contains(
            "ctorParameters:()=>[{type:undefined,decorators:[{type:Inject,args:[TOKEN]}]}]"
        ),
        "{partial}"
    );
}

#[test]
fn jit_rest_param_type_resolves_through_local_scopes() {
    // A nested class's rest type names whatever binds it there, like ngtsc's
    // type checker: a local class that shadows the type-only import keeps its
    // name; a local type alias, interface or the function's type parameter
    // has no value (`undefined`), and so does the import itself.
    let code = transform_jit(
        r"
import {Injectable, Inject, InjectionToken} from '@angular/core';
import type {Args} from './args';
export const TOKEN = new InjectionToken<any>('t');
export function make() {
  class Args extends Array<string> {}
  @Injectable() class Inner { constructor(@Inject(TOKEN) ...args: Args) {} }
  return [Inner, Args];
}
export function make2() {
  type Args = string[];
  @Injectable() class Inner2 { constructor(@Inject(TOKEN) ...args: Args) {} }
  return [Inner2];
}
export function make3() {
  interface Args extends Array<string> {}
  @Injectable() class Inner3 { constructor(@Inject(TOKEN) ...args: Args) {} }
  return [Inner3];
}
export function make4() {
  @Injectable() class Inner4 { constructor(@Inject(TOKEN) ...args: Args) {} }
  return [Inner4];
}
export function make5<Args extends any[]>() {
  @Injectable() class Inner5 { constructor(@Inject(TOKEN) ...args: Args) {} }
  return [Inner5];
}
",
    );
    for (class, ty) in [
        ("Inner", "Args"),
        ("Inner2", "undefined"),
        ("Inner3", "undefined"),
        ("Inner4", "undefined"),
        ("Inner5", "undefined"),
    ] {
        assert!(
            code.contains(&format!(
                "class{class}{{constructor(...args){{}}staticctorParameters=()=>[{{type:{ty},decorators:[{{type:Inject,args:[TOKEN]}}]}}];"
            )),
            "{class}: {code}"
        );
    }
}
