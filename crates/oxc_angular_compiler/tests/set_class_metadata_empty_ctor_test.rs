//! An explicit constructor without parameters gives `() => []` ctor params,
//! like ngtsc: `getConstructorParameters` returns `[]` for it, and `null` only
//! when the class has no constructor. That holds for `ɵsetClassMetadata`, the
//! partial `ɵɵngDeclareClassMetadata(Async)` declarations, and JIT's
//! `static ctorParameters` (ngtsc's downlevel decorator transform emits it for
//! any constructor with a body).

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
fn constructor_overloads_without_implementation_params() {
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
    // A declared class's overload signature alone has no body, so ngtsc's
    // downlevel transform skips it: no `ctorParameters`.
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
