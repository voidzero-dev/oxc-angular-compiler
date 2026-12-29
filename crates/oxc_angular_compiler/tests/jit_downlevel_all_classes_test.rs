//! Whole-file JIT mode lowers every class declaration ngtsc's downlevel
//! decorator transform changes (`downlevel_decorators_transform.ts`), not only
//! the top-level Angular-decorated ones. Its `decoratorDownlevelVisitor` walks
//! the file with `ts.visitEachChild`, so a class nested in a function, block,
//! method, static block or constructor is lowered too. Each class gets
//! `static propDecorators` for its Angular member decorators, and
//! `static ctorParameters` when its constructor has a body and a class or
//! parameter decorator is Angular's. A class expression isn't transformed.
//!
//! The expected text was checked against ngtsc's JIT output
//! (`angularJitApplicationTransform` plus TypeScript's decorator emit).

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, transform_angular_file};

fn transform_jit(source: &str) -> String {
    let allocator = Allocator::default();
    let options = TransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result = transform_angular_file(&allocator, "test.ts", source, Some(&options), None);
    assert!(result.diagnostics.is_empty(), "unexpected diagnostics: {:?}", result.diagnostics);
    result.code
}

/// Like [`transform_jit`], for a source that also gets a diagnostic.
fn transform_jit_with_diagnostics(source: &str) -> (String, usize) {
    let allocator = Allocator::default();
    let options = TransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result = transform_angular_file(&allocator, "test.ts", source, Some(&options), None);
    (compact(&result.code), result.diagnostics.len())
}

fn compact(code: &str) -> String {
    code.chars().filter(|c| !c.is_whitespace()).collect()
}

const PRELUDE: &str = r"
import {Injectable, Inject, Input, Output, Directive, Component, InjectionToken, input} from '@angular/core';
const T = new InjectionToken<string>('t');
function Foo(): any { return () => {}; }
class Dep {}
";

fn jit(body: &str) -> String {
    compact(&transform_jit(&format!("{PRELUDE}{body}")))
}

#[test]
fn class_nested_in_a_function_is_lowered() {
    let code = jit(r"
export function f() {
  @Injectable() class Inner { constructor(@Inject(T) t: Dep) {} }
  return Inner;
}
");
    assert!(
        code.contains(
            "exportfunctionf(){letInner=classInner{constructor(t){}\
             staticctorParameters=()=>[{type:Dep,decorators:[{type:Inject,args:[T]}]}];};\
             Inner=__decorate([Injectable()],Inner);returnInner;}"
        ),
        "{code}"
    );
}

#[test]
fn non_angular_class_decorator_with_angular_member_and_param_decorators() {
    let code = jit(r"
@Foo() export class NotAngular {
  @Input() x: string;
  constructor(@Inject(T) t: Dep) {}
}
");
    assert!(
        code.contains(
            "letNotAngular=classNotAngular{x;constructor(t){}\
             staticctorParameters=()=>[{type:Dep,decorators:[{type:Inject,args:[T]}]}];\
             staticpropDecorators={x:[{type:Input}]};};\
             NotAngular=__decorate([Foo()],NotAngular);export{NotAngular};"
        ),
        "{code}"
    );
}

/// No decorator is left on the class, so it stays a declaration.
#[test]
fn undecorated_class_with_angular_param_decorator_gets_ctor_parameters() {
    let code = jit(r"
export class PlainParam { constructor(@Inject(T) t: Dep, d: Dep) {} }
");
    assert!(
        code.contains(
            "exportclassPlainParam{constructor(t,d){}\
             staticctorParameters=()=>[{type:Dep,decorators:[{type:Inject,args:[T]}]},{type:Dep}];}"
        ),
        "{code}"
    );
    assert!(!code.contains("__decorate(["), "{code}");
}

/// Without an Angular class or parameter decorator, the constructor isn't
/// listed; nor is a signal input given an `@Input` (ngtsc's initializer API
/// transform only rewrites an `@Component`/`@Directive` class). NG8110 for the
/// `input()` call comes from ngtsc's type check, not from its JIT transform.
#[test]
fn undecorated_class_with_angular_member_decorators_gets_only_prop_decorators() {
    let (code, diagnostics) = transform_jit_with_diagnostics(&format!(
        "{PRELUDE}class PlainMember {{ @Input() a: string; @Output() b: any; s = input(0); constructor(d: Dep) {{}} }}\n"
    ));
    assert_eq!(diagnostics, 0, "{code}");
    assert!(
        code.contains(
            "classPlainMember{a;b;s=input(0);constructor(d){}\
             staticpropDecorators={a:[{type:Input}],b:[{type:Output}]};}"
        ),
        "{code}"
    );
    assert!(!code.contains("ctorParameters"), "{code}");
}

/// ngtsc leaves a class without Angular decorators unchanged; so do we.
#[test]
fn class_without_angular_decorators_is_left_alone() {
    let source = format!(
        "{PRELUDE}class PlainCtor {{ constructor(d: Dep) {{}} }}\n@Foo() class ForeignOnly {{ constructor(d: Dep) {{}} }}\n"
    );
    assert_eq!(transform_jit(&source), source);
}

#[test]
fn mixed_angular_and_non_angular_member_and_param_decorators() {
    let code = jit(r"
@Foo() class Mixed {
  @Foo() @Input() m: string;
  @Foo() meth() {}
  constructor(@Foo() @Inject(T) t: Dep) {}
}
");
    assert!(
        code.contains(
            "letMixed=classMixed{m;meth(){}constructor(t){}\
             staticctorParameters=()=>[{type:Dep,decorators:[{type:Inject,args:[T]}]}];\
             staticpropDecorators={m:[{type:Input}]};};\
             __decorate([Foo()],Mixed.prototype,\"m\",void0);\
             __decorate([Foo()],Mixed.prototype,\"meth\",null);\
             Mixed=__decorate([Foo(),__param(0,Foo())],Mixed);"
        ),
        "{code}"
    );
}

/// Only a non-Angular parameter decorator is left for the class: it still
/// becomes `let X = class X` for its `__param`.
#[test]
fn non_angular_param_decorator_with_angular_member_decorator() {
    let code = jit(r"
export class OnlyForeignParam { @Input() a: string; constructor(@Foo() d: Dep) {} }
");
    assert!(
        code.contains(
            "letOnlyForeignParam=classOnlyForeignParam{a;constructor(d){}\
             staticpropDecorators={a:[{type:Input}]};};\
             OnlyForeignParam=__decorate([__param(0,Foo())],OnlyForeignParam);\
             export{OnlyForeignParam};"
        ),
        "{code}"
    );
}

#[test]
fn non_angular_member_decorators_without_class_decorator() {
    let code = jit(r"
export class ForeignMember { @Input() a: string; @Foo() b: string; @Foo() static c() {} }
");
    assert!(
        code.contains(
            "exportclassForeignMember{a;b;staticc(){}staticpropDecorators={a:[{type:Input}]};}\
             __decorate([Foo()],ForeignMember.prototype,\"b\",void0);\
             __decorate([Foo()],ForeignMember,\"c\",null);"
        ),
        "{code}"
    );
}

/// Any `@angular/core` class decorator counts for `ctorParameters`
/// (ngtsc's `isAngularDecorator` checks only the import).
#[test]
fn any_angular_core_class_decorator_lists_the_constructor() {
    let code = jit(r"
@Input() class CoreDecorated { constructor(d: Dep) {} }
");
    assert!(
        code.contains(
            "letCoreDecorated=classCoreDecorated{constructor(d){}\
             staticctorParameters=()=>[{type:Dep}];};\
             CoreDecorated=__decorate([Input()],CoreDecorated);"
        ),
        "{code}"
    );
}

#[test]
fn undecorated_abstract_class_stays_a_declaration() {
    let code = jit(r"
export abstract class Abs { @Input() a: string; constructor(@Inject(T) t: Dep) {} }
");
    assert!(
        code.contains(
            "exportclassAbs{a;constructor(t){}\
             staticctorParameters=()=>[{type:Dep,decorators:[{type:Inject,args:[T]}]}];\
             staticpropDecorators={a:[{type:Input}]};}"
        ),
        "{code}"
    );
}

#[test]
fn classes_nested_inside_an_angular_class_are_lowered() {
    let code = jit(r"
@Component({selector: 'x', template: ''})
export class Outer {
  method() { @Injectable() class InMethod { constructor(d: Dep) {} } return InMethod; }
  static { @Injectable() class InStatic { constructor(d: Dep) {} } }
  constructor(d: Dep) {
    @Injectable() class InCtor { constructor(d: Dep) {} }
  }
}
");
    for name in ["InMethod", "InStatic", "InCtor"] {
        assert!(
            code.contains(&format!(
                "let{name}=class{name}{{constructor(d){{}}staticctorParameters=()=>[{{type:Dep}}];}};\
                 {name}=__decorate([Injectable()],{name});"
            )),
            "{name}: {code}"
        );
    }
    assert!(
        code.contains(
            "staticctorParameters=()=>[{type:Dep}];};\
             Outer=__decorate([Component({selector:\"x\",template:\"\"})],Outer);export{Outer};"
        ),
        "{code}"
    );
}

#[test]
fn classes_nested_in_arrow_bodies_and_blocks_are_lowered() {
    let code = jit(r"
const arrow = () => { @Injectable() class InArrow { constructor(d: Dep) {} } return InArrow; };
{ @Injectable() class InBlock { constructor(d: Dep) {} } }
");
    assert!(
        code.contains(
            "constarrow=()=>{letInArrow=classInArrow{constructor(d){}staticctorParameters=()=>[{type:Dep}];};\
             InArrow=__decorate([Injectable()],InArrow);returnInArrow;};"
        ),
        "{code}"
    );
    assert!(
        code.contains(
            "{letInBlock=classInBlock{constructor(d){}staticctorParameters=()=>[{type:Dep}];};\
             InBlock=__decorate([Injectable()],InBlock);}"
        ),
        "{code}"
    );
}

/// A nested Angular class inside a lowered non-Angular class: both are
/// lowered, and the nested `@Directive` gets its signal input's `@Input`.
#[test]
fn nested_angular_class_inside_a_lowered_class() {
    let code = jit(r"
@Foo() export class Host {
  @Input() a: string;
  make() {
    @Directive({selector: '[d]'}) class Nested { @Input() n: string; s2 = input(1); constructor(@Inject(T) t: Dep) {} }
    return Nested;
  }
}
");
    assert!(
        code.contains(
            "letNested=classNested{n;s2=input(1);constructor(t){}\
             staticctorParameters=()=>[{type:Dep,decorators:[{type:Inject,args:[T]}]}];\
             staticpropDecorators={n:[{type:Input}],s2:[{type:i0.Input,args:[{isSignal:true,alias:\"s2\",required:false}"
        ),
        "{code}"
    );
    assert!(
        code.contains("Nested=__decorate([Directive({selector:\"[d]\"})],Nested);returnNested;}"),
        "{code}"
    );
    assert!(
        code.contains(
            "staticpropDecorators={a:[{type:Input}]};};Host=__decorate([Foo()],Host);export{Host};"
        ),
        "{code}"
    );
}

/// ngtsc only transforms class declarations: a class expression keeps its
/// constructor unlisted, but a class declared inside its body is lowered.
#[test]
fn class_expression_is_not_transformed_but_its_body_is_walked() {
    let code = jit(r"
export const E = class {
  m() { @Injectable() class InExpr { constructor(d: Dep) {} } return InExpr; }
};
export const Expr = class { constructor(t: Dep) {} };
");
    assert!(
        code.contains(
            "exportconstE=class{m(){letInExpr=classInExpr{constructor(d){}staticctorParameters=()=>[{type:Dep}];};\
             InExpr=__decorate([Injectable()],InExpr);returnInExpr;}};"
        ),
        "{code}"
    );
    assert_eq!(code.matches("ctorParameters").count(), 1, "{code}");
}

#[test]
fn classes_in_a_namespace_are_lowered() {
    let code = jit(r"
namespace NS {
  @Injectable() class InNs { constructor(d: Dep) {} }
  export class Plain { @Input() p: string; }
}
");
    assert!(
        code.contains(
            "letInNs=classInNs{constructor(d){}staticctorParameters=()=>[{type:Dep}];};\
             InNs=__decorate([Injectable()],InNs);"
        ),
        "{code}"
    );
    assert!(code.contains("classPlain{p;staticpropDecorators={p:[{type:Input}]};}"), "{code}");
}

/// A nameless default export needs a name for its member `__decorate`.
#[test]
fn anonymous_default_export_with_member_decorators() {
    let code = jit(r"
export default class { @Input() a: string; @Foo() b: string; }
");
    assert!(
        code.contains(
            "letdefault_1=class{a;b;staticpropDecorators={a:[{type:Input}]};};\
             __decorate([Foo()],default_1.prototype,\"b\",void0);exportdefaultdefault_1;"
        ),
        "{code}"
    );
}

/// ngtsc resolves a decorator or initializer API through the type checker: a
/// parameter or local declaration shadowing the import isn't Angular's, so it
/// stays a decorator of its own (`__decorate`, `__param`).
#[test]
fn shadowed_angular_names_in_a_nested_scope_are_not_angular() {
    let code = jit(r"
export function f(Input: any) {
  @Injectable() class C { @Input() x: string; constructor(d: Dep) {} }
  return C;
}
export function g(input: any) {
  @Directive({selector: '[d]'}) class D { s = input(0); }
  return D;
}
export function h(Inject: any) {
  function Component(x: any): any { return () => {}; }
  @Component({selector: 'x', template: ''}) class E { @Input() y: string; constructor(@Inject(T) t: Dep) {} }
  return E;
}
");
    assert!(
        code.contains(
            "exportfunctionf(Input){letC=classC{x;constructor(d){}staticctorParameters=()=>[{type:Dep}];};\
             __decorate([Input()],C.prototype,\"x\",void0);C=__decorate([Injectable()],C);returnC;}"
        ),
        "{code}"
    );
    assert!(
        code.contains(
            "exportfunctiong(input){letD=classD{s=input(0);};\
             D=__decorate([Directive({selector:\"[d]\"})],D);returnD;}"
        ),
        "{code}"
    );
    assert!(
        code.contains(
            "letE=classE{y;constructor(t){}staticpropDecorators={y:[{type:Input}]};};\
             E=__decorate([Component({selector:\"x\",template:\"\"}),__param(0,Inject(T))],E);returnE;}"
        ),
        "{code}"
    );
}

/// Only shadowed names on the class: nothing for ngtsc's downlevel transform.
#[test]
fn class_with_only_shadowed_angular_decorators_gets_no_statics() {
    let code = jit(r"
export function f(Input: any) {
  function Inject(x: any): any { return () => {}; }
  class C { @Input() x: string; constructor(@Inject(T) t: Dep) {} }
  return C;
}
export function g() {
  const Component = Foo;
  @Component({selector: 'x', template: ''}) class X { constructor(d: Dep) {} }
  return X;
}
");
    assert!(!code.contains("ctorParameters"), "{code}");
    assert!(!code.contains("propDecorators"), "{code}");
}

/// `transformClassDeclaration` keeps a class declaration's `extends` clause
/// unvisited; a class expression's is walked.
#[test]
fn class_in_an_extends_clause_is_visited_only_for_a_class_expression() {
    let code = jit(r"
export class A extends (() => { @Injectable() class B { constructor(d: Dep) {} } return B; })() {}
export const E = class extends (() => { @Injectable() class InExpr { constructor(d: Dep) {} } return InExpr; })() {};
");
    assert!(
        code.contains(
            "exportconstE=classextends(()=>{letInExpr=classInExpr{constructor(d){}\
             staticctorParameters=()=>[{type:Dep}];};\
             InExpr=__decorate([Injectable()],InExpr);returnInExpr;})(){};"
        ),
        "{code}"
    );
    assert_eq!(code.matches("ctorParameters").count(), 1, "{code}");
}

/// ngtsc's initializer API transform doesn't visit the classes inside a class
/// it rewrote, but does inside one it left alone.
#[test]
fn initializer_apis_of_a_class_inside_a_rewritten_class_are_left_alone() {
    let code = jit(r"
@Directive({selector: '[o]'}) export class Outer {
  s = input(0);
  make() { @Directive({selector: '[n]'}) class Nested { t = input(1); } return Nested; }
}
@Directive({selector: '[p]'}) export class Plain {
  make() { @Directive({selector: '[q]'}) class Inner { u = input(2); } return Inner; }
}
");
    assert!(
        code.contains(
            "make(){letNested=classNested{t=input(1);};\
             Nested=__decorate([Directive({selector:\"[n]\"})],Nested);returnNested;}\
             staticpropDecorators={s:[{type:i0.Input,"
        ),
        "{code}"
    );
    assert!(
        code.contains(
            "make(){letInner=classInner{u=input(2);\
             staticpropDecorators={u:[{type:i0.Input,args:[{isSignal:true,alias:\"u\",required:false}]}]};};\
             Inner=__decorate([Directive({selector:\"[q]\"})],Inner);returnInner;}"
        ),
        "{code}"
    );
}

/// A class exported from a namespace becomes `let X = class X` with an
/// `NS.X = X`, the innermost namespace's, as in TypeScript's namespace emit.
#[test]
fn exported_classes_in_a_namespace_are_lowered() {
    let code = jit(r"
namespace NS {
  @Injectable() export class S { constructor(d: Dep) {} }
  @Foo() export class F { constructor(@Inject(T) t: Dep) {} }
  export class P { @Input() p: string; }
}
namespace A.B {
  @Injectable() export class AB { constructor(d: Dep) {} }
}
namespace C {
  export namespace D { @Injectable() export class CD { constructor(d: Dep) {} } }
}
");
    assert!(
        code.contains(
            "letS=classS{constructor(d){}staticctorParameters=()=>[{type:Dep}];};\
             S=__decorate([Injectable()],S);NS.S=S;\
             letF=classF{constructor(t){}staticctorParameters=()=>[{type:Dep,decorators:[{type:Inject,args:[T]}]}];};\
             F=__decorate([Foo()],F);NS.F=F;\
             classP{p;staticpropDecorators={p:[{type:Input}]};}"
        ),
        "{code}"
    );
    assert!(
        code.contains(
            "letAB=classAB{constructor(d){}staticctorParameters=()=>[{type:Dep}];};\
             AB=__decorate([Injectable()],AB);B.AB=AB;"
        ),
        "{code}"
    );
    assert!(
        code.contains(
            "letCD=classCD{constructor(d){}staticctorParameters=()=>[{type:Dep}];};\
             CD=__decorate([Injectable()],CD);D.CD=CD;"
        ),
        "{code}"
    );
}

/// A class lowered inside a member or constructor parameter decorator moves
/// with the decorator's text, into `propDecorators`, `ctorParameters` or the
/// member's `__decorate`.
#[test]
fn classes_in_member_and_parameter_decorators_are_lowered() {
    let code = jit(r"
export class A {
  @Foo((() => { @Injectable() class InForeign { constructor(d: Dep) {} } return 1; })()) b: string;
  @Input((() => { class Mid { @Input((() => { @Injectable() class Deep { constructor(d: Dep) {} } return 'x'; })()) m: string; } return 'y'; })()) a: string;
  constructor(@Inject((() => { @Injectable() class InParam { constructor(d: Dep) {} } return T; })()) t: Dep) {}
}
");
    assert!(
        code.contains(
            "exportclassA{b;a;constructor(t){}\
             staticctorParameters=()=>[{type:Dep,decorators:[{type:Inject,args:[(()=>{\
             letInParam=classInParam{constructor(d){}staticctorParameters=()=>[{type:Dep}];};\
             InParam=__decorate([Injectable()],InParam);returnT;})()]}]}];\
             staticpropDecorators={a:[{type:Input,args:[(()=>{classMid{m;\
             staticpropDecorators={m:[{type:Input,args:[(()=>{\
             letDeep=classDeep{constructor(d){}staticctorParameters=()=>[{type:Dep}];};\
             Deep=__decorate([Injectable()],Deep);return\"x\";})()]}]};}return\"y\";})()]}]};}\
             __decorate([Foo((()=>{letInForeign=classInForeign{constructor(d){}staticctorParameters=()=>[{type:Dep}];};\
             InForeign=__decorate([Injectable()],InForeign);return1;})())],A.prototype,\"b\",void0);"
        ),
        "{code}"
    );
}

/// ngtsc's `transformClassElement` can't name a member with a computed or
/// numeric key, so it leaves all of the member's decorators, Angular's too,
/// to TypeScript's own `__decorate` emit. TypeScript evaluates a computed key
/// once into a temporary (`[_a = key]`), skipping the names the file uses,
/// and writes a numeric key as is.
#[test]
fn members_with_computed_or_numeric_keys_keep_their_decorators() {
    let code = jit(r"
const _a = 'taken';
const key = 'k';
function getKey() { return 'g'; }
function Register(t: any, k: any, d?: any): any {}
export class Plain {
  @Input() value: string;
  @Register [key]() {}
  @Register static [getKey()]: number;
  @Input() 1: string;
}
@Component({selector: 'x', template: ''})
export class Cmp {
  @Input() @Register [getKey()]: number;
}
function f() {
  class Inner {
    @Input() v: string;
    @Register [key]() {}
  }
  return Inner;
}
");
    assert!(
        code.contains(
            "exportclassPlain{value;[_b=key](){}static[_c=getKey()];1;\
             staticpropDecorators={value:[{type:Input}]};}\
             var_b,_c;\
             __decorate([Register],Plain.prototype,_b,null);\
             __decorate([Input()],Plain.prototype,1,void0);\
             __decorate([Register],Plain,_c,void0);"
        ),
        "{code}"
    );
    assert!(
        code.contains(
            "letCmp=classCmp{[_d=getKey()];};var_d;\
             __decorate([Input(),Register],Cmp.prototype,_d,void0);\
             Cmp=__decorate([Component({selector:\"x\",template:\"\"})],Cmp);"
        ),
        "{code}"
    );
    assert!(
        code.contains(
            "functionf(){classInner{v;[_e=key](){}staticpropDecorators={v:[{type:Input}]};}\
             var_e;__decorate([Register],Inner.prototype,_e,null);returnInner;}"
        ),
        "{code}"
    );
}

/// ngtsc's reflection host only reads a decorator that is a name or
/// `ns.name`. `transformClassElement` drops any other one from a member whose
/// Angular decorators it lowers, and leaves it to TypeScript's `__decorate`
/// on a member it doesn't lower.
#[test]
fn decorators_ngtsc_cannot_read_are_kept_unless_the_member_is_lowered() {
    let code = jit(r"
function Register(t: any, k: any, d?: any): any {}
export class Plain {
  @Input() value: string;
  @(Register as any) a: string;
  @Input() @(Register as any) c: string;
}
");
    assert!(
        code.contains(
            "exportclassPlain{value;a;c;\
             staticpropDecorators={value:[{type:Input}],c:[{type:Input}]};}\
             __decorate([Register],Plain.prototype,\"a\",void0);"
        ),
        "{code}"
    );
    assert!(!code.contains("\"c\",void0"), "{code}");
}

/// `transformConstructor` gives every parameter of a constructor the
/// decorators that the reflection host reads, so any other one is dropped, in a
/// class without Angular's decorators too.
#[test]
fn decorators_ngtsc_cannot_read_are_dropped_from_the_parameters_of_a_constructor() {
    let code = jit(r"
const ns: any = { Foo, inner: { Foo } };
@Injectable()
export class A {
  constructor(
    @(Inject(T)) a: Dep,
    @(Foo()) @ns.Foo() b: Dep,
    @ns.inner.Foo() @Foo() c: Dep,
    @Inject(T) @(Foo as any) d: Dep,
    @(ns['Foo']()) e: Dep,
  ) {}
  @Input() @ns.inner.Foo() @ns.Foo() f: string;
}
export class Plain { constructor(@(Inject(T)) a: Dep, @(Foo()) private b: Dep) {} }
export class Method { m(@(Foo()) a: Dep) {} }
");
    assert!(
        code.contains(
            "staticctorParameters=()=>[{type:Dep},{type:Dep},{type:Dep},\
             {type:Dep,decorators:[{type:Inject,args:[T]}]},{type:Dep}];\
             staticpropDecorators={f:[{type:Input}]};};\
             __decorate([ns.Foo()],A.prototype,\"f\",void0);\
             A=__decorate([Injectable(),__param(1,ns.Foo()),__param(2,Foo())],A);"
        ),
        "{code}"
    );
    assert!(code.contains("exportclassPlain{b;constructor(a,b){this.b=b;}}"), "{code}");
    assert!(code.contains("__decorate([__param(0,Foo())],Method.prototype,\"m\",null);"), "{code}");

    let code = jit("export class Alone { constructor(@(Foo()) a: Dep) {} }");
    assert!(code.contains("exportclassAlone{constructor(a){}}"), "{code}");
}

/// Oxc's code generator writes `<\/script` for `</script` so that the code can
/// stand in an HTML page. The tag of a template can see that, and TypeScript
/// doesn't do it.
#[test]
fn the_text_of_a_tagged_template_stays_as_written() {
    let code = transform_jit(
        r"
import { Injectable } from '@angular/core';
export const a = String.raw`<script></script>\u{61}<\/script>`;
export const b = String.raw`</SCRIPT>${String.raw`</script>`}<\/script></script>`;
export const c = `</script>`;
export const d = '<\uE000script>';
enum E { A = String.raw`</script>`.length }
@Injectable()
export class A {}
",
    );
    assert!(code.contains(r"String.raw`<script></script>\u{61}<\/script>`;"), "{code}");
    assert!(
        code.contains(r"String.raw`</SCRIPT>${String.raw`</script>`}<\/script></script>`;"),
        "{code}"
    );
    assert!(code.contains(r"const c = `<\/script>`;"), "{code}");
    assert!(code.contains("const d = \"<\u{E000}script>\";"), "{code}");
    assert!(code.contains("= String.raw`</script>`.length"), "{code}");
}

/// TypeScript strips a `declare` or `abstract` property and an `abstract
/// accessor` from the class body, so a temporary assigned in its computed key
/// would never be set: its `__decorate` names the key as written. TypeScript
/// makes the member a `declare` property, dropping `static` too, so the call
/// targets the prototype with `void 0`.
#[test]
fn stripped_members_with_computed_keys_name_the_key_as_written() {
    let code = jit(r"
function Register(t: any, k: any, d?: any): any {}
const key = 'k';
export abstract class A {
  @Input() z: string;
  @Register declare [key + 'a']: string;
  @Register abstract [key + 'b']: string;
  @Register abstract accessor [key + 'e']: string;
  @Register static declare [key + 'f']: string;
  @Register declare [key]: string;
  @Register [key + 'g']: string;
  @Register static declare i: string;
  @Register abstract 1: string;
}
");
    assert!(
        code.contains(
            "exportclassA{z;[_a=key+\"g\"];staticpropDecorators={z:[{type:Input}]};}\
             var_a;\
             __decorate([Register],A.prototype,key+\"a\",void0);\
             __decorate([Register],A.prototype,key+\"b\",void0);\
             __decorate([Register],A.prototype,key+\"e\",void0);\
             __decorate([Register],A.prototype,key+\"f\",void0);\
             __decorate([Register],A.prototype,key,void0);\
             __decorate([Register],A.prototype,_a,void0);\
             __decorate([Register],A.prototype,\"i\",void0);\
             __decorate([Register],A.prototype,1,void0);"
        ),
        "{code}"
    );
}

/// A `static declare` property that ngtsc lowers an Angular decorator of is
/// rebuilt by `transformClassElement`, and TypeScript keeps its `static`: the
/// other decorators target the class. Without one, they target the prototype.
#[test]
fn static_declare_member_with_a_lowered_angular_decorator_targets_the_class() {
    let code = jit(r"
function Register(t: any, k: any, d?: any): any {}
export class A {
  @Input() @Register static declare named: string;
  @Register static declare named2: string;
}
");
    assert!(code.contains("__decorate([Register],A,\"named\",void0);"), "{code}");
    assert!(code.contains("__decorate([Register],A.prototype,\"named2\",void0);"), "{code}");
}

/// TypeScript drops the decorators of a method or accessor with no body (an
/// abstract one or an overload, which oxc reports), so no temporary is made
/// for its computed key. The implementation's own decorators are kept.
#[test]
fn bodyless_methods_with_computed_keys_drop_their_decorators() {
    let (code, diagnostics) = transform_jit_with_diagnostics(&format!(
        "{PRELUDE}{}",
        r"
function Register(t: any, k: any, d?: any): any {}
const key = 'k';
export abstract class A {
  @Input() z: string;
  @Register abstract [key + 'c'](): void;
  @Register abstract get [key + 'd'](): string;
  @Register abstract set [key + 's'](v: string);
  @Register abstract h(): void;
  @Register [key + 'i'](): void;
  @Register [key + 'i'](x?: any): void {}
}
"
    ));
    assert!(diagnostics > 0);
    assert!(
        code.contains(
            "exportclassA{z;[_a=key+\"i\"](x){}staticpropDecorators={z:[{type:Input}]};}\
             var_a;\
             __decorate([Register],A.prototype,_a,null);"
        ),
        "{code}"
    );
    assert_eq!(code.matches("__decorate(").count(), 1, "{code}");
}

/// An ordinary parameter typed by something with no runtime value gets
/// `type: undefined`, like ngtsc's `entityNameToExpression`: an interface, a
/// type alias, a `declare const enum`, a class type parameter, a namespace's
/// interface, a name from a type-only import. A class or a namespace's class
/// keeps its name. Naming the others would throw a `ReferenceError` when
/// Angular reads `ctorParameters`.
#[test]
fn plain_params_typed_with_no_runtime_value_are_undefined() {
    let code = jit(r"
import type {ExtIface, ExtAlias} from './types';
import type * as NS from './types';
interface Options { x: number }
type Alias = { y: string };
declare const enum CE { A }
namespace N { export interface I {} export class C {} }
export class Plain<P> {
  constructor(@Inject(T) o: Options, @Inject(T) a: Alias, @Inject(T) ce: CE, @Inject(T) p: P,
              @Inject(T) ni: N.I, @Inject(T) nc: N.C, @Inject(T) d: Dep | null, @Inject(T) u: Options | null,
              @Inject(T) i: ExtIface, @Inject(T) al: ExtAlias, @Inject(T) ns: NS.ExtIface) {}
}
@Injectable()
export class Svc {
  constructor(o: Options, a: Alias | null, d: Dep) {}
}
");
    let inject = "decorators:[{type:Inject,args:[T]}]";
    let types = [
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
        "N.C",
        "Dep",
        "undefined",
        "undefined",
        "undefined",
        "undefined",
    ];
    let params: Vec<String> = types.iter().map(|t| format!("{{type:{t},{inject}}}")).collect();
    assert!(code.contains(&format!("staticctorParameters=()=>[{}];", params.join(","))), "{code}");
    assert!(
        code.contains("staticctorParameters=()=>[{type:undefined},{type:undefined},{type:Dep}];"),
        "{code}"
    );
}

/// In a nested class, a local class shadowing a top-level interface or a
/// type-only import keeps its name, and a local interface, type alias or
/// type parameter is `undefined`, as ngtsc's type checker resolves them.
#[test]
fn nested_plain_params_resolve_their_types_through_local_scopes() {
    let code = jit(r"
import type {ExtClass} from './types';
interface Options { x: number }
export function f() {
  class Options {}
  class ExtClass {}
  interface Local {}
  type LA = {};
  class Inner<U> {
    constructor(@Inject(T) o: Options, @Inject(T) e: ExtClass, @Inject(T) l: Local, @Inject(T) la: LA, @Inject(T) u: U) {}
  }
  return Inner;
}
");
    let inject = "decorators:[{type:Inject,args:[T]}]";
    let params: Vec<String> = ["Options", "ExtClass", "undefined", "undefined", "undefined"]
        .iter()
        .map(|t| format!("{{type:{t},{inject}}}"))
        .collect();
    assert!(code.contains(&format!("staticctorParameters=()=>[{}];", params.join(","))), "{code}");
}

/// The resource URLs fold against the file's top-level `const`s by name. A
/// URL that reads a binding of the function or block around a nested class
/// isn't the top-level one, so it stays as written, like any URL the folding
/// can't read (the Angular CLI's JIT resource transform rewrites only string
/// literals).
#[test]
fn resource_urls_reading_a_shadowing_local_binding_are_not_folded() {
    let code = compact(&transform_jit(
        r"
import {Component} from '@angular/core';
const URL = './outer.html';
const CSS = './outer.css';
export function make() {
  const URL = './inner.html';
  const CSS = './inner.css';
  @Component({selector: 'c', templateUrl: URL, styleUrl: CSS}) class C {}
  return C;
}
export function list(CSS: string) {
  @Component({selector: 'l', template: '', styleUrls: [CSS, `${CSS}`, './x' + CSS, 'a.css']}) class L {}
  return L;
}
{
  const URL = './block.html';
  @Component({selector: 'b', templateUrl: `${URL}`}) class B {}
}
",
    ));
    // `a.css` is the only resource import.
    assert!(
        code.contains(
            "import{__decorate}from\"tslib\";\
             import__NG_CLI_RESOURCE__0from\"angular:jit:style:file;a.css\";constURL="
        ),
        "{code}"
    );
    assert!(!code.contains("__NG_CLI_RESOURCE__1"), "{code}");
    assert!(
        code.contains(
            "C=__decorate([Component({selector:\"c\",templateUrl:URL,styleUrl:CSS})],C);"
        ),
        "{code}"
    );
    assert!(
        code.contains(
            "L=__decorate([Component({selector:\"l\",template:\"\",\
             styles:[CSS,`${CSS}`,\"./x\"+CSS,__NG_CLI_RESOURCE__0]})],L);"
        ),
        "{code}"
    );
    assert!(
        code.contains("B=__decorate([Component({selector:\"b\",templateUrl:`${URL}`})],B);"),
        "{code}"
    );
}

/// A nested class whose URL reads a top-level `const` (nothing shadows it)
/// still folds, and so does a top-level class next to a shadowing function.
/// A local type in a type position (`URL as S`) reads no value, so the
/// top-level `URL` still folds.
#[test]
fn resource_url_cast_to_a_local_type_still_folds() {
    let code = compact(&transform_jit(
        r"
import {Component} from '@angular/core';
const URL = './outer.html';
export function make() {
  type S = string;
  @Component({selector: 'c', templateUrl: URL as S}) class C {}
  return C;
}
",
    ));
    assert!(
        code.contains("import__NG_CLI_RESOURCE__0from\"angular:jit:template:file;./outer.html\";"),
        "{code}"
    );
    assert!(code.contains("template:__NG_CLI_RESOURCE__0"), "{code}");
}

#[test]
fn resource_urls_reading_a_top_level_const_still_fold() {
    let code = compact(&transform_jit(
        r"
import {Component} from '@angular/core';
const URL = './outer.html';
const CSS = './outer.css';
export function make() {
  @Component({selector: 'c', templateUrl: URL, styleUrls: [`${CSS}`]}) class C {}
  return C;
}
export function shadow() { const URL = './inner.html'; return URL; }
@Component({selector: 'd', templateUrl: URL, styleUrl: CSS}) export class D {}
",
    ));
    assert!(
        code.contains(
            "import{__decorate}from\"tslib\";\
             import__NG_CLI_RESOURCE__0from\"angular:jit:template:file;./outer.html\";\
             import__NG_CLI_RESOURCE__1from\"angular:jit:style:file;./outer.css\";\
             import__NG_CLI_RESOURCE__2from\"angular:jit:template:file;./outer.html\";\
             import__NG_CLI_RESOURCE__3from\"angular:jit:style:file;./outer.css\";"
        ),
        "{code}"
    );
    assert!(
        code.contains(
            "C=__decorate([Component({selector:\"c\",template:__NG_CLI_RESOURCE__0,styles:[__NG_CLI_RESOURCE__1]})],C);"
        ),
        "{code}"
    );
    assert!(
        code.contains(
            "D=__decorate([Component({selector:\"d\",template:__NG_CLI_RESOURCE__2,styles:[__NG_CLI_RESOURCE__3]})],D);"
        ),
        "{code}"
    );
}

// An `enum` in a file whose classes are lowered goes through the same
// TypeScript strip. TypeScript writes `var E; (function (E) {...})(E || (E = {}));`;
// oxc writes the same member assignments as `var E = function(E) {...; return E;}(E || {})`.

#[test]
fn top_level_enum_is_lowered_next_to_a_lowered_class() {
    let code = jit(r"
enum Color { Red, Green, Blue = 5, Next }
@Injectable() export class S { constructor(@Inject(T) t: Dep) {} c = Color.Green; }
");
    assert!(
        code.contains(
            "varColor=/*@__PURE__*/function(Color){\
             Color[Color[\"Red\"]=0]=\"Red\";Color[Color[\"Green\"]=1]=\"Green\";\
             Color[Color[\"Blue\"]=5]=\"Blue\";Color[Color[\"Next\"]=6]=\"Next\";\
             returnColor;}(Color||{});"
        ),
        "{code}"
    );
    assert!(
        code.contains(
            "letS=classS{constructor(t){}c=Color.Green;\
             staticctorParameters=()=>[{type:Dep,decorators:[{type:Inject,args:[T]}]}];};\
             S=__decorate([Injectable()],S);"
        ),
        "{code}"
    );
}

/// TypeScript declares a function-scoped enum with `let`, as oxc does.
#[test]
fn enum_in_a_function_next_to_a_nested_lowered_class() {
    let code = jit(r"
export function f() {
  enum Mode { A, B }
  @Injectable() class Inner { constructor(@Inject(T) t: Dep) {} m = Mode.B; }
  return Inner;
}
");
    assert!(
        code.contains(
            "exportfunctionf(){letMode=/*@__PURE__*/function(Mode){\
             Mode[Mode[\"A\"]=0]=\"A\";Mode[Mode[\"B\"]=1]=\"B\";returnMode;}({});\
             letInner=classInner{constructor(t){}m=Mode.B;\
             staticctorParameters=()=>[{type:Dep,decorators:[{type:Inject,args:[T]}]}];};\
             Inner=__decorate([Injectable()],Inner);returnInner;}"
        ),
        "{code}"
    );
}

/// A string member gets no reverse mapping. TypeScript folds the computed
/// members it can evaluate (`X = 20`, `Z = 21`, `W = 22`); oxc keeps the
/// expressions, which give the same values at runtime.
#[test]
fn string_and_computed_member_enums() {
    let code = jit(r"
const base = 10;
enum Str { A = 'a', B = 'b' }
enum Comp { X = base * 2, Y = 'abc'.length, Z = X | 1, W }
@Injectable() export class S { constructor(@Inject(T) t: Dep) {} }
");
    assert!(
        code.contains(
            "varStr=/*@__PURE__*/function(Str){Str[\"A\"]=\"a\";Str[\"B\"]=\"b\";returnStr;}(Str||{});"
        ),
        "{code}"
    );
    assert!(
        code.contains(
            "varComp=/*@__PURE__*/function(Comp){\
             Comp[Comp[\"X\"]=base*2]=\"X\";Comp[Comp[\"Y\"]=\"abc\".length]=\"Y\";\
             Comp[Comp[\"Z\"]=Comp.X|1]=\"Z\";Comp[Comp[\"W\"]=1+Comp[\"Z\"]]=\"W\";\
             returnComp;}(Comp||{});"
        ),
        "{code}"
    );
    assert!(code.contains("S=__decorate([Injectable()],S);"), "{code}");
}

/// TypeScript writes `export var Dir;` before the IIFE.
#[test]
fn exported_enum() {
    let code = jit(r"
export enum Dir { Up = 1, Down }
@Injectable() export class S { constructor(@Inject(T) t: Dep) {} d = Dir.Down; }
");
    assert!(
        code.contains(
            "exportletDir=/*@__PURE__*/function(Dir){\
             Dir[Dir[\"Up\"]=1]=\"Up\";Dir[Dir[\"Down\"]=2]=\"Down\";returnDir;}({});"
        ),
        "{code}"
    );
    assert!(code.contains("d=Dir.Down;"), "{code}");
}

/// The namespace adds to the enum's object, as in TypeScript's
/// `(function (Kind) { Kind.extra = 1; })(Kind || (Kind = {}));`.
#[test]
fn enum_merged_with_a_namespace() {
    let code = jit(r"
enum Kind { A, B }
namespace Kind { export const extra = 1; }
@Injectable() export class S { constructor(@Inject(T) t: Dep) {} k = Kind.extra; }
");
    assert!(
        code.contains(
            "varKind=/*@__PURE__*/function(Kind){\
             Kind[Kind[\"A\"]=0]=\"A\";Kind[Kind[\"B\"]=1]=\"B\";returnKind;}(Kind||{});\
             (function(_Kind){constextra=_Kind.extra=1;})(Kind||(Kind={}));"
        ),
        "{code}"
    );
    assert!(code.contains("k=Kind.extra;"), "{code}");
}

/// An ambient enum has no output; its uses stay as written, as in TypeScript.
#[test]
fn declare_enum_is_dropped() {
    let code = jit(r"
declare enum Ambient { A, B }
@Injectable() export class S { constructor(@Inject(T) t: Dep) {} a = Ambient.B; }
");
    assert!(!code.contains("enum"), "{code}");
    assert!(!code.contains("varAmbient"), "{code}");
    assert!(code.contains("letS=classS{constructor(t){}a=Ambient.B;"), "{code}");
}

/// TypeScript (without `isolatedModules`) inlines a `const enum`'s uses
/// (`v = 2 /* CE.B */`) and drops it. The file is compiled alone here, as
/// with `isolatedModules`, so it is kept as a regular enum and read at runtime.
#[test]
fn const_enum_is_emitted_as_a_regular_enum() {
    let code = jit(r"
const enum CE { A = 1, B = 2 }
@Injectable() export class S { constructor(@Inject(T) t: Dep) {} v = CE.B; }
");
    assert!(
        code.contains(
            "varCE=/*@__PURE__*/function(CE){CE[CE[\"A\"]=1]=\"A\";CE[CE[\"B\"]=2]=\"B\";returnCE;}(CE||{});"
        ),
        "{code}"
    );
    assert!(code.contains("v=CE.B;"), "{code}");
}

#[test]
fn enum_member_in_a_decorator_argument() {
    let code = jit(r"
enum Strategy { OnPush = 0, Default = 1 }
@Component({selector: 'c', template: '', changeDetection: Strategy.OnPush})
export class C { constructor(@Inject(T) t: Dep) {} }
");
    assert!(
        code.contains(
            "varStrategy=/*@__PURE__*/function(Strategy){\
             Strategy[Strategy[\"OnPush\"]=0]=\"OnPush\";Strategy[Strategy[\"Default\"]=1]=\"Default\";\
             returnStrategy;}(Strategy||{});"
        ),
        "{code}"
    );
    assert!(
        code.contains(
            "C=__decorate([Component({selector:\"c\",template:\"\",changeDetection:Strategy.OnPush})],C);"
        ),
        "{code}"
    );
}

// TypeScript's `importHelpers` imports `__decorate` / `__param` under a name
// no identifier of the file has (`__decorate as __decorate_1`), so the calls
// never resolve to a local binding such as a function parameter.

/// The `import ... from "tslib"` line of `code`, compacted.
fn tslib_import(code: &str) -> String {
    let line = code.lines().find(|line| line.contains("from \"tslib\"")).expect("a tslib import");
    compact(line)
}

#[test]
fn helper_names_shadowed_by_a_nested_class_scope_are_renamed() {
    let code = transform_jit(
        r"
import {Injectable, Inject, InjectionToken} from '@angular/core';
export const T = new InjectionToken<string>('t');
function Foo(): ParameterDecorator { return () => {}; }
class Dep {}
export function make(__decorate: any, __param: any) {
  @Injectable() class C { constructor(@Foo() @Inject(T) t: Dep) {} }
  return C;
}
",
    );
    assert_eq!(
        tslib_import(&code),
        "import{__decorateas__decorate_1,__paramas__param_1}from\"tslib\";",
        "{code}"
    );
    assert!(
        compact(&code).contains(
            "exportfunctionmake(__decorate,__param){letC=classC{constructor(t){}\
             staticctorParameters=()=>[{type:Dep,decorators:[{type:Inject,args:[T]}]}];};\
             C=__decorate_1([Injectable(),__param_1(0,Foo())],C);returnC;}"
        ),
        "{code}"
    );
}

#[test]
fn helper_name_used_anywhere_in_the_file_is_renamed() {
    let code = transform_jit(
        r"
import {Injectable} from '@angular/core';
@Injectable() export class Top {}
export function unrelated(__decorate: any) { return __decorate; }
",
    );
    assert_eq!(tslib_import(&code), "import{__decorateas__decorate_1}from\"tslib\";", "{code}");
    assert!(compact(&code).contains("Top=__decorate_1([Injectable()],Top);"), "{code}");
}

#[test]
fn helper_name_skips_suffixes_the_file_uses() {
    let code = transform_jit(
        r"
import {Injectable} from '@angular/core';
@Injectable() export class Top {}
export function usesName() { return typeof __decorate_1; }
export function unrelated(__decorate: any) { return __decorate; }
",
    );
    assert_eq!(tslib_import(&code), "import{__decorateas__decorate_2}from\"tslib\";", "{code}");
    assert!(compact(&code).contains("Top=__decorate_2([Injectable()],Top);"), "{code}");
}

#[test]
fn helper_name_in_a_string_or_comment_does_not_count() {
    let code = transform_jit(
        r"
import {Injectable} from '@angular/core';
@Injectable() export class Top {}
// __decorate in a comment
export const s = '__decorate';
export const t = `${1} __decorate`;
",
    );
    assert_eq!(tslib_import(&code), "import{__decorate}from\"tslib\";", "{code}");
    assert!(compact(&code).contains("Top=__decorate([Injectable()],Top);"), "{code}");
}

#[test]
fn helper_name_as_a_property_or_type_name_counts() {
    let code = transform_jit(
        r"
import {Injectable} from '@angular/core';
function Foo(): PropertyDecorator { return () => {}; }
type __decorate = number;
@Injectable() export class Top { @Foo() x: __decorate = 1; }
export const o = { __decorate: 1 }; export const p = (o as any).__param;
",
    );
    // `__param` is used too, but no class needs it.
    assert_eq!(tslib_import(&code), "import{__decorateas__decorate_1}from\"tslib\";", "{code}");
    assert!(
        compact(&code).contains(
            "__decorate_1([Foo()],Top.prototype,\"x\",void0);Top=__decorate_1([Injectable()],Top);"
        ),
        "{code}"
    );
}

#[test]
fn param_helper_is_renamed_on_its_own() {
    let code = transform_jit(
        r"
import {Injectable, Inject, InjectionToken} from '@angular/core';
export const T = new InjectionToken<string>('t');
function Foo(): ParameterDecorator { return () => {}; }
class Dep {}
@Injectable() export class C { constructor(@Foo() @Inject(T) t: Dep) {} }
export function g(__param: any) { return __param; }
",
    );
    assert_eq!(
        tslib_import(&code),
        "import{__decorate,__paramas__param_1}from\"tslib\";",
        "{code}"
    );
    assert!(
        compact(&code).contains("C=__decorate([Injectable(),__param_1(0,Foo())],C);"),
        "{code}"
    );
}

#[test]
fn helper_imported_by_the_file_gets_its_own_name() {
    let code = transform_jit(
        r"
import {Injectable} from '@angular/core';
import {__decorate} from 'tslib';
@Injectable() export class C {}
export const k = __decorate;
",
    );
    assert!(
        compact(&code).contains(
            "import{__decorate}from\"tslib\";import{__decorateas__decorate_1}from\"tslib\";"
        ),
        "{code}"
    );
    assert!(compact(&code).contains("C=__decorate_1([Injectable()],C);"), "{code}");
}

#[test]
fn aot_jit_opt_out_class_renames_shadowed_helpers() {
    let allocator = Allocator::default();
    let source = r"
import {Component, Inject, InjectionToken} from '@angular/core';
export const T = new InjectionToken<string>('t');
function Foo(): ParameterDecorator { return () => {}; }
class Dep {}
@Component({ jit: true, selector: 'c', template: '' })
export class C { constructor(@Foo() @Inject(T) t: Dep) {} }
export function g(__decorate: any, __param: any) { return [__decorate, __param]; }
";
    let options = TransformOptions { import_helpers: Some(true), ..Default::default() };
    let result = transform_angular_file(&allocator, "c.component.ts", source, Some(&options), None);
    assert!(result.diagnostics.is_empty(), "unexpected diagnostics: {:?}", result.diagnostics);
    let code = result.code;
    assert_eq!(
        tslib_import(&code),
        "import{__decorateas__decorate_1,__paramas__param_1}from\"tslib\";",
        "{code}"
    );
    assert!(
        compact(&code).contains(
            "C=__decorate_1([Component({jit:true,selector:'c',template:''}),__param_1(0,Foo())],C);"
        ),
        "{code}"
    );
    assert!(
        compact(&code)
            .contains("exportfunctiong(__decorate:any,__param:any){return[__decorate,__param];}"),
        "{code}"
    );
}

/// Inside `class A {}`, `A` is the undecorated class. TypeScript reads the
/// decorated one through `A_1`, which matters when a decorator returns another
/// class. Checked against TypeScript's emit after ngtsc's JIT transform.
#[test]
fn a_class_with_a_custom_decorator_reads_itself_through_an_alias() {
    let code = jit("const A_1 = 1;
@Foo() @Component({template: '', providers: [forwardRef(() => A)]}) export class A {
  static one = new A(null!); static make(): A { return new A(null!); }
  @Input() x = A.one; o = {A}; t?: typeof A;
  @Foo(A) m() { const A = 1; return A; }
  constructor(@Inject(forwardRef(() => A)) p: A) {}
}");
    let expected = "letA=classA{static{A_2=this;}staticone=newA_2(null);\
         staticmake(){returnnewA_2(null);}x=A_2.one;o={A};t;m(){constA=1;returnA;}constructor(p){}\
         staticctorParameters=()=>[{type:A,decorators:[{type:Inject,args:[forwardRef(()=>A)]}]}];\
         staticpropDecorators={x:[{type:Input}]};};\
         varA_2;\
         __decorate([Foo(A)],A.prototype,\"m\",null);\
         A=A_2=__decorate([Foo(),Component({template:\"\",providers:[forwardRef(()=>A)]})],A);\
         export{A};";
    assert!(code.contains(expected), "{code}");

    // No static initializer runs before the assignment. A class in the body
    // reads the outer class the same way.
    let code =
        jit("@Foo() @Injectable() class B { m() { class C { @Input() x = B; } return C; } }");
    let expected = "letB=B_1=classB{m(){classC{x=B_1;staticpropDecorators={x:[{type:Input}]};}\
         returnC;}};varB_1;B=B_1=__decorate([Foo(),Injectable()],B);";
    assert!(code.contains(expected), "{code}");

    // Angular's decorators return the class itself, so its own name will do.
    let code = jit("@Injectable() class D { m() { return D; } }");
    assert!(code.contains("letD=classD{m(){returnD;}};D=__decorate([Injectable()],D);"), "{code}");
}

/// The same in an AOT file, for a class with `jit: true`.
#[test]
fn a_jit_forced_class_reads_itself_through_an_alias() {
    let allocator = Allocator::default();
    let result = transform_angular_file(
        &allocator,
        "test.ts",
        &format!(
            "{PRELUDE}@Foo() @Component({{jit: true, template: ''}}) class A {{ m() {{ return A; }} }}"
        ),
        Some(&TransformOptions::default()),
        None,
    );
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let code = compact(&result.code);
    assert!(code.contains("letA=A_1=classA{m(){returnA_1;}};varA_1;A=A_1=__decorate(["), "{code}");
}

/// ngtsc leaves the decorators of a quoted member to TypeScript, which calls
/// `__decorate`. Angular then ignores them if the class has `propDecorators`
/// (`ReflectionCapabilities._ownPropMetadata`), so they go there with the others.
#[test]
fn quoted_members_are_listed_with_the_other_prop_decorators() {
    let code = jit("@Directive({}) class A { @Input() x: any; @Input('q') 'a-b': any; }");
    assert!(
        code.contains(
            "staticpropDecorators={x:[{type:Input}],\"a-b\":[{type:Input,args:[\"q\"]}]};"
        ),
        "{code}"
    );
}

/// ngtsc leaves a class without Angular decorators to TypeScript, which lowers
/// its decorators. The output is JavaScript, so Oxc does that too.
#[test]
fn a_class_without_angular_decorators_is_lowered_next_to_one_with() {
    let code = jit(r"
@Injectable() export class A {}
@Foo() export class B { @Foo() x = 1; constructor(@Foo() a: Dep) {} }
class C { @Foo() m() {} }
");
    for expected in [
        "letB=classB{x=1;constructor(a){}};",
        "__decorate([Foo()],B.prototype,\"x\",void0);",
        "B=__decorate([Foo(),__param(0,Foo())],B);",
        "__decorate([Foo()],C.prototype,\"m\",null);",
    ] {
        assert!(code.contains(expected), "missing `{expected}`:\n{code}");
    }
}

/// A file without Angular classes is returned as it is written.
#[test]
fn a_file_without_angular_classes_is_left_alone() {
    let source = "function Foo(): any {}\n@Foo() export class B { @Foo() x: number = 1; }\n";
    assert_eq!(transform_jit(source), source);
}

/// Angular doesn't read the decorators of a method's parameters, Angular's own
/// included: TypeScript lowers them. It drops those of a setter that has no
/// other decorator, and of an overload.
#[test]
fn method_parameter_decorators_are_lowered() {
    let code = jit(r"
@Injectable() export class A {
  m(@Foo() a: number, @Inject(T) @Foo() ...b: any[]) {}
  @Foo() n(@Foo() a) {}
  static s(@Foo() a) {}
  set x(@Foo() v) {}
  @Foo() set y(@Foo() v) {}
  ['l'](@Foo() a) {}
  o(a); o(@Foo() a, b?) {}
}
");
    assert!(
        code.contains(
            "__decorate([__param(0,Foo()),__param(1,Inject(T)),__param(1,Foo())],A.prototype,\"m\",null);\
             __decorate([Foo(),__param(0,Foo())],A.prototype,\"n\",null);\
             __decorate([Foo(),__param(0,Foo())],A.prototype,\"y\",null);\
             __decorate([__param(0,Foo())],A.prototype,\"l\",null);\
             __decorate([__param(0,Foo())],A.prototype,\"o\",null);\
             __decorate([__param(0,Foo())],A,\"s\",null);"
        ),
        "{code}"
    );
    assert!(!code.contains("@Foo"), "{code}");
}

/// TypeScript refuses them, too (TS1206).
#[test]
fn parameter_decorators_of_overloads_and_class_expressions_are_errors() {
    for source in [
        "@Injectable() export class A { o(@Foo() a); o(a, b?) {} }",
        "@Injectable() export class A {} export const E = class { constructor(@Foo() a) {} };",
    ] {
        assert_eq!(transform_jit_with_diagnostics(&format!("{PRELUDE}{source}")).1, 1, "{source}");
    }
}
