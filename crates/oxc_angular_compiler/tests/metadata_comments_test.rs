//! The comments between the properties of an object that ngtsc copies from a decorator. TypeScript
//! prints them with the object; what is expected here was compared with ngtsc 22.3.3.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{CompilationMode, TransformOptions, transform_angular_file};

fn compile(source: &str, mode: CompilationMode) -> String {
    let allocator = Allocator::default();
    let options = TransformOptions { compilation_mode: mode, ..Default::default() };
    let result = transform_angular_file(&allocator, "test.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    result.code
}

#[test]
fn keeps_the_comments_between_properties() {
    for (object, expected) in [
        ("{ selector: 'x' }", "{selector:\"x\"}"),
        // On a line of their own, or after a property.
        ("{\n  // a\n  selector: 'x', // b\n}", "{// a\nselector:\"x\"// b\n}"),
        ("{\r\n  // a\r\n  selector: 'x'\r\n}", "{// a\nselector:\"x\"}"),
        (
            "{\n  /**\n   * a\n   */\n  selector: 'x', // b\n  /* c */ exportAs: 'y' /* d */ }",
            "{/**\n   * a\n   */ selector:\"x\",// b\n/* c */ exportAs:\"y\"/* d */ }",
        ),
        // Before the comma: it comes after it here.
        ("{ selector: 'x' /* a */, exportAs: 'y' }", "{selector:\"x\",/* a */ exportAs:\"y\"}"),
        // After the brace, only with a property on the same line.
        ("{ /* a */ selector: 'x' }", "{/* a */ selector:\"x\"}"),
        ("{ // a\n  selector: 'x' }", "{selector:\"x\"}"),
        ("{ /* a */ // b\n  // c\n  selector: 'x' }", "{// c\nselector:\"x\"}"),
        ("{ /* a\n */ selector: 'x' }", "{selector:\"x\"}"),
        // A comment that looks like something else.
        ("{\n  // a: 'b', /* c\n  selector: 'x' }", "{// a: 'b', /* c\nselector:\"x\"}"),
        ("{ /* // */ selector: 'x' }", "{/* // */ selector:\"x\"}"),
        // At any depth.
        (
            "{ providers: [{\n  // a\n  provide: 'x', /* b */ useValue: 1 }] }",
            "{providers:[{// a\nprovide:\"x\",/* b */ useValue:1}]}",
        ),
        ("{ // a\n ...{ /* b */ selector: 'x' } }", "{...{/* b */ selector:\"x\"}}"),
        ("{ /* a */ 'selector': 'x' }", "{/* a */ \"selector\":\"x\"}"),
    ] {
        for mode in [CompilationMode::Full, CompilationMode::Partial] {
            let code = compile(
                &format!(
                    "import {{ Directive }} from '@angular/core';\n@Directive({object})\n\
                     export class D {{}}"
                ),
                mode,
            );
            assert!(code.contains(&format!("args:[{expected}]")), "expected {expected} in\n{code}");
        }
    }
}

/// ngtsc copies a provider into the definition, too.
#[test]
fn keeps_the_comments_of_a_definition() {
    let source = "import { NgModule } from '@angular/core';
@NgModule({ providers: [{ provide: 'a', /* why */ useValue: 1 }] })
export class M {}";
    for mode in [CompilationMode::Full, CompilationMode::Partial] {
        let code = compile(source, mode);
        assert_eq!(code.matches("/* why */ useValue:1").count(), 2, "{code}");
    }
}

/// With a template or styles to inline, ngtsc makes a new object of the values.
#[test]
fn leaves_out_the_comments_where_ngtsc_makes_new_properties() {
    let code = compile(
        "import { Component } from '@angular/core';
@Component({
  // a
  selector: 'x',
  // b
  template: '', styles: ['a {}'],
  providers: [{ /* c */ provide: 'y', useValue: 1 }] })
export class C {}",
        CompilationMode::Partial,
    );
    let metadata = &code[code.find("ɵɵngDeclareClassMetadata").unwrap()..];
    assert!(!metadata.contains("// a") && !metadata.contains("// b"), "{code}");
    assert!(metadata.contains("{/* c */ provide:\"y\""), "{code}");
}
