//! The `@Service({...})` config, read like ngtsc's `extractServiceMetadata`
//! (`annotations/src/service.ts`) with `reflectObjectLiteral`, and the `ɵprov`
//! that `compileService` (`service_compiler.ts`) builds from it. Every expected
//! value is ngtsc 22.3.3's.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, transform_angular_file};

fn check(config: &str, fields: &str) {
    let allocator = Allocator::default();
    let source = format!(
        "import {{Service}} from '@angular/core';
const factory = () => 1; const autoProvided = false;
@Service({config}) export class A {{}}"
    );
    let options = TransformOptions { emit_class_metadata: false, ..Default::default() };
    let result = transform_angular_file(&allocator, "a.ts", &source, Some(&options), None);
    assert!(!result.has_errors(), "{config}: {:?}", result.diagnostics);
    let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    let expected = format!("i0.ɵɵdefineService({{token:A,{fields}}})");
    assert!(code.contains(&expected), "{config}: expected {expected} in\n{code}");
}

#[test]
fn a_custom_factory_is_called_in_an_arrow() {
    // `o.arrowFn([], meta.factory.callFn([]))`
    check("{factory: () => new A()}", "factory:()=>(()=>newA())()");
    check("{factory}", "factory:()=>factory()");
    check(
        "{'factory': factory, 'autoProvided': false}",
        "factory:()=>factory(),autoProvided:false",
    );
}

#[test]
fn a_computed_key_is_no_field_and_the_last_duplicate_counts() {
    check("{['autoProvided']: false, ['factory']: factory}", "factory:A.ɵfac");
    check(
        "{factory: () => 1, factory: () => 2, autoProvided: false, autoProvided: true}",
        "factory:()=>(()=>2)()",
    );
    // A method is no property assignment to `reflectObjectLiteral`.
    check("{factory() { return 1; }}", "factory:A.ɵfac");
}
