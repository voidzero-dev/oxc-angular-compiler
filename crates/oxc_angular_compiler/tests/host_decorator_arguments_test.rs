//! The arguments of `@HostBinding` and `@HostListener`, which ngtsc evaluates.
//! Each expectation is the output of `@angular/compiler-cli` 22.3.3.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, transform_angular_file};

/// The compiled `member` of a directive without whitespace, and the errors.
fn transform(member: &str) -> (String, Vec<String>) {
    let source = format!(
        "import {{ Directive, HostBinding, HostListener }} from '@angular/core';
const ID = 'id';
const EV = 'click';
const ARGS = ['$event'];
@Directive({{ selector: '[a]' }}) export class A {{ {member} }}"
    );
    let allocator = Allocator::default();
    let options = TransformOptions::default();
    let result = transform_angular_file(&allocator, "test.ts", &source, Some(&options), None);
    let errors = result.diagnostics.iter().map(|d| format!("{} {}", d.code, d.message)).collect();
    (result.code.chars().filter(|c| !c.is_whitespace()).collect(), errors)
}

#[test]
fn arguments_are_evaluated() {
    for (member, expected) in [
        ("@HostBinding(ID) x: any;", r#"i0.ɵɵdomProperty("id",ctx.x);"#),
        ("@HostBinding('class.' + ID) x: any;", r#"i0.ɵɵclassProp("id",ctx.x);"#),
        ("@HostBinding() title: any;", r#"i0.ɵɵdomProperty("title",ctx.title);"#),
        (
            "@HostListener(EV, ARGS) on(e: any) {}",
            r#"i0.ɵɵlistener("click",functionA_click_HostBindingHandler($event){returnctx.on($event);});"#,
        ),
        // Without an event name the method's own is used.
        (
            "@HostListener() blur() {}",
            r#"i0.ɵɵlistener("blur",functionA_blur_HostBindingHandler(){returnctx.blur();});"#,
        ),
    ] {
        let (code, errors) = transform(member);
        assert_eq!(errors, Vec::<String>::new(), "for {member}");
        assert!(code.contains(expected), "Expected `{expected}` in:\n{code}");
    }
}

#[test]
fn arguments_ngtsc_rejects() {
    for (member, expected) in [
        (
            "@HostBinding(1 as any) x: any;",
            "NG1010 @HostBinding's argument must be a string Value is of type 'number'.",
        ),
        (
            "@HostBinding('a', 'b') x: any;",
            "NG1002 @HostBinding can have at most one argument, got 2 argument(s)",
        ),
        (
            "@HostListener('a', 'b' as any) x() {}",
            "NG1010 @HostListener's second argument must be a string array Value is of type 'string'.",
        ),
        (
            "@HostListener('a', [1 as any]) x() {}",
            "NG1010 Failed to resolve @HostListener.args at position 0 to a string Value is of type 'number'.",
        ),
        ("@HostListener('a', [], 1) x() {}", "NG1002 @HostListener can have at most two arguments"),
    ] {
        assert_eq!(transform(member).1, [expected], "for {member}");
    }
}
