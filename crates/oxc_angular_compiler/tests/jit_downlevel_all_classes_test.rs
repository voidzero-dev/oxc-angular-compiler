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
    let options = TransformOptions { jit: true, ..Default::default() };
    let result = transform_angular_file(&allocator, "test.ts", source, Some(&options), None);
    assert!(result.diagnostics.is_empty(), "unexpected diagnostics: {:?}", result.diagnostics);
    result.code
}

/// Like [`transform_jit`], for a source that also gets a diagnostic.
fn transform_jit_with_diagnostics(source: &str) -> (String, usize) {
    let allocator = Allocator::default();
    let options = TransformOptions { jit: true, ..Default::default() };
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
/// transform only rewrites an `@Component`/`@Directive` class, and its
/// validation reports the `input()` call, as ngtsc does).
#[test]
fn undecorated_class_with_angular_member_decorators_gets_only_prop_decorators() {
    let (code, diagnostics) = transform_jit_with_diagnostics(&format!(
        "{PRELUDE}class PlainMember {{ @Input() a: string; @Output() b: any; s = input(0); constructor(d: Dep) {{}} }}\n"
    ));
    assert_eq!(diagnostics, 1, "{code}");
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
             staticpropDecorators={n:[{type:Input}],s2:[{type:i0.Input,args:[{isSignal:true,alias:\"s2\",required:false,"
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
export const Expr = class { constructor(@Inject(T) t: Dep) {} };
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
