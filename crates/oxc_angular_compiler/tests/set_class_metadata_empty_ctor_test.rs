//! An explicit constructor without parameters gives `() => []` ctor params,
//! like ngtsc: `getConstructorParameters` returns `[]` for it, and `null` only
//! when the class has no constructor. That holds for `ɵsetClassMetadata`, the
//! partial `ɵɵngDeclareClassMetadata(Async)` declarations, and JIT's
//! `static ctorParameters` (ngtsc's downlevel decorator transform emits it for
//! an Angular-decorated class's constructor with a body).
//!
//! A constructor whose only parameter is a rest parameter lists that one.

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

const EMPTY_CTOR: &str = r"
import {Component} from '@angular/core';

@Component({selector: 'app-root', template: ''})
export class AppComponent {
  title = 'app';
  constructor() {
    console.log('hi');
  }
}
";

const NO_CTOR: &str = r"
import {Component} from '@angular/core';

@Component({selector: 'app-root', template: ''})
export class AppComponent {}
";

#[test]
fn explicit_empty_constructor_gives_empty_ctor_params() {
    let code = transform(EMPTY_CTOR);
    assert!(code.contains("}],()=>[],null));"), "{code}");
}

#[test]
fn no_constructor_gives_null_ctor_params() {
    let code = transform(NO_CTOR);
    assert!(code.contains("}],null,null));"), "{code}");
}

#[test]
fn constructor_overload_with_empty_implementation_gives_empty_ctor_params() {
    let code = transform(
        r"
import {Injectable} from '@angular/core';

@Injectable()
export class Service {
  constructor();
  constructor() {}
}
",
    );
    assert!(code.contains("}],()=>[],null));"), "{code}");
}

#[test]
fn constructor_overload_without_implementation_gives_null_ctor_params() {
    // Only a constructor with a body counts, like ngtsc's
    // `getConstructorParameters`: an overload signature alone gives `null`.
    let code = transform(
        r"
import {Injectable} from '@angular/core';

@Injectable()
export abstract class Service {
  constructor();
}
",
    );
    assert!(code.contains("}],null,null));"), "{code}");
}

#[test]
fn partial_explicit_empty_constructor_gives_empty_ctor_params() {
    let code = transform_partial(EMPTY_CTOR);
    assert!(code.contains("ɵɵngDeclareClassMetadata("), "{code}");
    assert!(code.contains("ctorParameters:()=>[]"), "{code}");
}

#[test]
fn partial_no_constructor_has_no_ctor_params() {
    let code = transform_partial(NO_CTOR);
    assert!(code.contains("ɵɵngDeclareClassMetadata("), "{code}");
    assert!(!code.contains("ctorParameters"), "{code}");
}

#[test]
fn partial_async_explicit_empty_constructor_gives_empty_ctor_params() {
    let code = transform_partial(
        r"
import {Component} from '@angular/core';
import {A} from './a';

@Component({selector: 'app', deferredImports: {blk: [A]}, template: '@defer (name blk) { <cmp-a /> }'})
export class App {
  constructor() {}
}
",
    );
    assert!(code.contains("ɵɵngDeclareClassMetadataAsync("), "{code}");
    assert!(code.contains("ctorParameters:()=>[]"), "{code}");
}

#[test]
fn jit_explicit_empty_constructor_gives_empty_ctor_parameters() {
    let code = transform_jit(EMPTY_CTOR);
    assert!(code.contains("staticctorParameters=()=>[];"), "{code}");
}

#[test]
fn jit_no_constructor_has_no_ctor_parameters() {
    let code = transform_jit(NO_CTOR);
    assert!(!code.contains("ctorParameters"), "{code}");
}

#[test]
fn jit_constructor_overload_without_implementation_has_no_ctor_parameters() {
    // An overload signature alone has no body, so ngtsc's downlevel
    // transform skips it: no `ctorParameters`.
    let code = transform_jit(
        r"
import {Injectable} from '@angular/core';

@Injectable()
export abstract class Service {
  constructor();
}
",
    );
    assert!(!code.contains("ctorParameters"), "{code}");
}

#[test]
fn derived_class_constructor_calling_super_gives_empty_ctor_params() {
    // Upstream GOLDEN_PARTIAL `DerivedInjectableWithCtor`.
    let source = r"
import {Injectable} from '@angular/core';

@Injectable()
export class Base {
  constructor(readonly name: string) {}
}

@Injectable()
export class Derived extends Base {
  constructor() {
    super('derived');
  }
}
";
    assert!(
        transform(source).contains("ɵsetClassMetadata(Derived,[{type:Injectable}],()=>[],null)")
    );
    let partial = transform_partial(source);
    assert!(
        partial.contains("type:Derived,decorators:[{type:Injectable}],ctorParameters:()=>[]"),
        "{partial}"
    );
    let jit = transform_jit(source);
    assert!(jit.contains("super(\"derived\");}staticctorParameters=()=>[];"), "{jit}");
}

#[test]
fn aot_jit_opt_out_explicit_empty_constructor_gives_empty_ctor_parameters() {
    // `jit: true` on the decorator lowers just this class like the JIT
    // transform, inside an AOT build.
    let code = transform(
        r"
import {Component} from '@angular/core';

@Component({selector: 'app', template: '', jit: true})
export class App {
  constructor() {}
}
",
    );
    assert!(code.contains("staticctorParameters=()=>[];"), "{code}");
}

const REST_ONLY_CTOR: &str = r"
import {Inject, Injectable, InjectionToken} from '@angular/core';

export const T = new InjectionToken<string>('T');

@Injectable()
export class Service {
  constructor(@Inject(T) ...args: string[]) {}
}
";

#[test]
fn rest_only_constructor_lists_the_rest_param() {
    // ngtsc: `() => [{ type: undefined, decorators: [{ type: Inject, args: [T] }] }]`.
    let code = transform(REST_ONLY_CTOR);
    assert!(
        code.contains(
            "ɵsetClassMetadata(Service,[{type:Injectable}],()=>[{type:undefined,decorators:[{type:Inject,args:[T]}]}],null)"
        ),
        "{code}"
    );
}

#[test]
fn partial_rest_only_constructor_lists_the_rest_param() {
    let code = transform_partial(REST_ONLY_CTOR);
    assert!(
        code.contains("ctorParameters:()=>[{type:undefined,decorators:[{type:Inject,args:[T]}]}]"),
        "{code}"
    );
}

#[test]
fn jit_rest_only_constructor_lists_the_rest_param() {
    // ngtsc's downlevel transform: `{ type: Array, decorators: [...] }`, and
    // `@Inject(T)` is gone from the constructor.
    let code = transform_jit(REST_ONLY_CTOR);
    assert!(
        code.contains(
            "staticctorParameters=()=>[{type:Array,decorators:[{type:Inject,args:[T]}]}];"
        ),
        "{code}"
    );
    assert!(code.contains("constructor(...args){}"), "{code}");
}
