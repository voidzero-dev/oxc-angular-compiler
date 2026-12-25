//! The Angular decorators of a class member: ngtsc removes them from every class
//! it compiles, whatever its class decorator is (`_stripAngularDecorators` in
//! `transform/src/transform.ts`), and lists them under the member's name in the
//! class metadata. Every expected value is ngtsc 22.3.3's.

use oxc_allocator::Allocator;
use oxc_angular_compiler::transform_angular_file;

fn compile(source: &str) -> String {
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "a.ts", source, None, None);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    result.code.chars().filter(|c| !c.is_whitespace()).collect()
}

#[test]
fn they_are_removed_from_every_kind_of_class() {
    for class_decorator in [
        "@Component({selector: 'a', template: ''})",
        "@Directive({selector: 'a'})",
        "@Injectable()",
        "@Pipe({name: 'a'})",
        "@NgModule()",
        "@Service()",
    ] {
        let source = format!(
            "import {{Component, Directive, Injectable, Pipe, NgModule, Service, Input, HostListener, ViewChild}} from '@angular/core';
import {{custom}} from './custom';
{class_decorator} export class A {{
  @Input() x: any;
  @ViewChild('q') q: any;
  @HostListener('click') m() {{}}
  @custom() z: any;
}}"
        );
        let code = compile(&source);
        for decorator in ["@Input", "@ViewChild", "@HostListener"] {
            assert!(!code.contains(decorator), "{class_decorator}: {decorator} stays in\n{code}");
        }
        // Another package's decorator stays, and the metadata lists the rest.
        assert!(code.contains("@custom()z:any;"), "{class_decorator}:\n{code}");
        let metadata = r#"{x:[{type:Input}],q:[{type:ViewChild,args:["q"]}],m:[{type:HostListener,args:["click"]}],"#;
        assert!(code.contains(metadata), "{class_decorator}: expected {metadata} in\n{code}");
    }
}

#[test]
fn a_computed_member_name_is_not_in_the_metadata() {
    // `reflectClassMember` has a name only for an identifier, a string and `#x`.
    let code = compile(
        "import {Injectable, Input} from '@angular/core';
@Injectable() export class A {
  @Input() ['comp']: any;
  @Input() [`tpl`]: any;
  @Input() 12: any;
  @Input() 'quo-ted': any;
  @Input() plain: any;
}",
    );
    let metadata = r#"null,{"quo-ted":[{type:Input}],plain:[{type:Input}]}"#;
    assert!(code.contains(metadata), "expected {metadata} in\n{code}");
}

#[test]
fn a_directive_decorator_without_a_call_is_one_without_arguments() {
    // ngtsc's `extractDirectiveMetadata`: `decorator.args === null || decorator.args.length === 0`.
    let code = compile(
        "import {Directive, Input} from '@angular/core';
@Directive export class A { @Input() x: any; }",
    );
    assert!(!code.contains("@Directive"), "{code}");
    let definition = r#"ɵdir=/*@__PURE__*/i0.ɵɵdefineDirective({type:A,inputs:{x:"x"}})"#;
    assert!(code.contains(definition), "expected {definition} in\n{code}");
    let metadata = "i0.ɵsetClassMetadata(A,[{type:Directive}],null,{x:[{type:Input}]})";
    assert!(code.contains(metadata), "expected {metadata} in\n{code}");
}
