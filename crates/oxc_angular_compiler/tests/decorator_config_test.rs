//! How a class decorator's argument is read. ngtsc unwraps parentheses and `as`
//! (`unwrapExpression`), collects the fields by their written name
//! (`reflectObjectLiteral`) and evaluates the values. Each expectation is the
//! output of `@angular/compiler-cli` 22.3.3.

// The expected output has object literals like `{type:A}`.
#![expect(clippy::literal_string_with_formatting_args)]

use oxc_allocator::Allocator;
use oxc_angular_compiler::{ResolvedResources, TransformOptions, transform_angular_file};

const HEADER: &str = "import { ChangeDetectionStrategy, Component, Directive, NgModule, Pipe, \
     ViewEncapsulation } from '@angular/core';\n";

/// The compiled `body` without whitespace, and its errors.
fn transform(body: &str) -> (String, Vec<String>) {
    let source = format!("{HEADER}{body}");
    let allocator = Allocator::default();
    let options = TransformOptions::default();
    let resources = ResolvedResources::default();
    let result =
        transform_angular_file(&allocator, "test.ts", &source, Some(&options), Some(&resources));
    let errors = result.diagnostics.iter().map(|d| format!("{} {}", d.code, d.message)).collect();
    (result.code.chars().filter(|c| !c.is_whitespace()).collect(), errors)
}

fn compile(body: &str) -> String {
    let (code, errors) = transform(body);
    assert_eq!(errors, Vec::<String>::new(), "for {body}");
    code
}

#[track_caller]
fn assert_contains(code: &str, expected: &str) {
    assert!(code.contains(expected), "Expected `{expected}` in:\n{code}");
}

#[test]
fn enum_fields_are_evaluated() {
    let code = compile(
        "const NONE = ViewEncapsulation.None;
const OPTS = { cd: ChangeDetectionStrategy.Eager };
@Component({ selector: 'a-a', template: '', styles: 'b{}', encapsulation: NONE, changeDetection: OPTS.cd }) export class A {}
@Component({ selector: 'b-b', template: '', styles: 'b{}', encapsulation: ViewEncapsulation['ShadowDom'] }) export class B {}
@Component({ selector: 'c-c', template: '', styles: 'b{}', encapsulation: true ? ViewEncapsulation.None : ViewEncapsulation.Emulated }) export class C {}
@Component({ selector: 'd-d', template: '', styles: 'b{}', encapsulation: ViewEncapsulation.None as any }) export class D {}",
    );
    assert_contains(
        &code,
        r#"A_Template(rf,ctx){},styles:["b{}"],encapsulation:2,changeDetection:1}"#,
    );
    assert_contains(&code, r#"B_Template(rf,ctx){},styles:["b{}"],encapsulation:3}"#);
    assert_contains(&code, r#"C_Template(rf,ctx){},styles:["b{}"],encapsulation:2}"#);
    assert_contains(&code, r#"D_Template(rf,ctx){},styles:["b{}"],encapsulation:2}"#);
}

#[test]
fn boolean_fields_are_evaluated() {
    let code = compile(
        "const NO = false;
@Component({ selector: 'a-a', template: ' <b>  x  </b> ', standalone: NO, preserveWhitespaces: !NO }) export class A {}
@Directive({ selector: '[b]', standalone: !!0 }) export class B {}",
    );
    assert_contains(&code, r#"type:A,selectors:[["a-a"]],standalone:false,decls:4,"#);
    assert_contains(&code, r#"type:B,selectors:[["","b",""]],standalone:false}"#);
}

/// `x` tagged with `String.raw` used to leave the component without `ɵcmp` and
/// without an error.
#[test]
fn values_of_another_type_are_errors() {
    for (fields, expected) in [
        (
            "template: '', encapsulation: 2",
            "NG1010 encapsulation must be a member of ViewEncapsulation enum from @angular/core \
             Value is of type 'number'.",
        ),
        (
            "template: '', changeDetection: 1",
            "NG1010 changeDetection must be a member of ChangeDetectionStrategy enum from \
             @angular/core Value is of type 'number'.",
        ),
        (
            "template: '', standalone: 'no' as any",
            "NG1010 standalone flag must be a boolean Value is of type 'string'.",
        ),
        (
            "template: '', preserveWhitespaces: 1 as any",
            "NG1010 preserveWhitespaces must be a boolean Value is of type 'number'.",
        ),
        (
            "template: String.raw`<b>`",
            "NG1010 template must be a string Value could not be determined statically.",
        ),
        (
            "template: '', exportAs: 1 as any",
            "NG1010 exportAs must be a string Value is of type 'number'.",
        ),
        (
            "template: '', styleUrl: './e.css', styleUrls: ['./f.css']",
            "NG2021 @Component cannot define both `styleUrl` and `styleUrls`. Use `styleUrl` if \
             the component has one stylesheet, or `styleUrls` if it has multiple",
        ),
    ] {
        let (_, errors) =
            transform(&format!("@Component({{ selector: 'a-a', {fields} }}) export class A {{}}"));
        assert_eq!(errors, [expected], "for {fields}");
    }
}

#[test]
fn argument_in_parentheses_or_with_a_type_assertion() {
    let code = compile(
        "@Component(({ selector: 'a-a', template: '' })) export class A {}
@Component({ selector: 'b-b', template: '' } as Component) export class B {}
@Directive(({ selector: '[c]' }) as any) export class C {}
@Pipe(({ name: 'p' })) export class P { transform() {} }
@NgModule({ providers: [A] } as any) export class M {}
@Component({ selector: 'j-j', template: '', jit: true } as any) export class J {}",
    );
    assert_contains(&code, r#"defineComponent({type:A,selectors:[["a-a"]],"#);
    assert_contains(&code, r#"defineComponent({type:B,selectors:[["b-b"]],"#);
    assert_contains(&code, r#"defineDirective({type:C,selectors:[["","c",""]]})"#);
    assert_contains(&code, r#"definePipe({name:"p",type:P,pure:true})"#);
    assert_contains(&code, "defineNgModule({type:M})");
    assert_contains(&code, "defineInjector({providers:[A]})");
    assert_contains(
        &code,
        "J=__decorate([Component({selector:'j-j',template:'',jit:true}asany)],J);",
    );
    assert!(!code.contains("type:J"), "{code}");
}

/// A decorator reference without a call has no argument to read.
#[test]
fn decorator_without_arguments() {
    let code = compile(
        "@Directive export class A {}
@NgModule() export class M {}",
    );
    assert_contains(&code, "defineDirective({type:A})");
    assert_contains(&code, "defineNgModule({type:M})");
    assert_contains(&code, "defineInjector({})");
}

/// Only an identifier or a string literal is a field name: a computed key names
/// nothing, whatever its value. The last of two equal names counts.
#[test]
fn field_names() {
    let code = compile(
        "const K = 'selector';
@Component({ selector: 'a-a', template: '', ['styles']: ['b{}'], 5: 1, [`exportAs`]: 'x' } as any) export class A {}
@Directive({ [K]: '[b]' }) export class B {}
@Directive({ selector: '[c]', ...{ exportAs: 'c' }, selector: '[d]' } as any) export class C {}",
    );
    assert_contains(
        &code,
        r#"type:A,selectors:[["a-a"]],decls:0,vars:0,template:functionA_Template(rf,ctx){},encapsulation:2}"#,
    );
    assert_contains(&code, "defineDirective({type:B})");
    assert_contains(&code, r#"defineDirective({type:C,selectors:[["","d",""]]})"#);
}

/// `split(',').map(part => part.trim())`.
#[test]
fn export_as_keeps_empty_names() {
    let code = compile("@Directive({ selector: '[e]', exportAs: 'a,, b ,' }) export class E {}");
    assert_contains(&code, r#"exportAs:["a","","b",""]"#);
}
