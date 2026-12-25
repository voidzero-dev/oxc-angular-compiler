//! The global target of an event listener (`(window:resize)`), checked against ngtsc.
//!
//! Every expected instruction and message is what `@angular/compiler-cli` 22.3.3 gives for the
//! same source.

use oxc_allocator::Allocator;
use oxc_angular_compiler::linker::link;
use oxc_angular_compiler::{
    CompilationMode, TransformOptions, TransformResult, transform_angular_file,
};

fn transform(source: &str, compilation_mode: CompilationMode) -> TransformResult {
    let allocator = Allocator::default();
    let options = TransformOptions { compilation_mode, ..TransformOptions::default() };
    transform_angular_file(&allocator, "x.ts", source, Some(&options), None)
}

fn messages(source: &str, compilation_mode: CompilationMode) -> Vec<String> {
    let diagnostics = transform(source, compilation_mode).diagnostics;
    diagnostics.iter().map(|d| d.message.to_string()).collect()
}

fn component(template: &str) -> String {
    format!(
        "import {{ Component }} from '@angular/core';\n\
         @Component({{ selector: 'x', template: `{template}` }})\nexport class X {{ q: any; f() {{}} }}\n"
    )
}

fn unknown_target(target: &str, event: &str) -> String {
    format!(
        "Unexpected global target '{target}' defined for '{event}' event. Supported list of global targets: window,document,body."
    )
}

/// Only `window`, `document` and `body` are targets. ngtsc throws for the first listener on
/// another one when it emits the component, and emits nothing.
#[test]
fn an_unknown_target_in_a_template() {
    for (template, target, event) in [
        ("<b (windows:resize)='f()'></b>", "windows", "resize"),
        ("<b (WINDOW:resize)='f()'></b>", "WINDOW", "resize"),
        ("<b (a:b:c)='f()'></b>", "a", "b:c"),
        ("<b on-w:x='f()'></b>", "w", "x"),
        ("<b (x:y)='f()'></b><b (z:y)='f()'></b>", "x", "y"),
        ("@if (q) {<b (windows:x)='f()'></b>}", "windows", "x"),
        ("<ng-template (windows:x)='f()'></ng-template>", "windows", "x"),
    ] {
        let source = component(template);
        let result = transform(&source, CompilationMode::Full);
        let [error] = result.diagnostics.as_slice() else {
            panic!("{template}: {:?}", result.diagnostics)
        };
        assert_eq!(error.message, unknown_target(target, event), "{template}");
        // ngtsc has no position for it. We report the attribute.
        let label = error.labels.first().expect("a label");
        let label = &source[label.offset() as usize..(label.offset() + label.len()) as usize];
        assert!(
            label.contains(&format!("{target}:{event}")) && label.ends_with("='f()'"),
            "{label}"
        );
    }
}

/// The name is split at the first `:`, and an empty target is none.
#[test]
fn targets_in_a_template() {
    for (template, listeners) in [
        (
            "<b (window:resize)='f()'></b>",
            r#"("resize", function X_Template_b_resize_0_listener() { return ctx.f(); }, i0.ɵɵresolveWindow)"#,
        ),
        (
            "<b (:resize)='f()'></b>",
            r#"("resize", function X_Template_b_resize_0_listener() { return ctx.f(); })"#,
        ),
        (
            "<b (body:a:b)='f()'></b>",
            r#"("a:b", function X_Template_b_a_b_0_listener() { return ctx.f(); }, i0.ɵɵresolveBody)"#,
        ),
    ] {
        let result = transform(&component(template), CompilationMode::Full);
        assert!(result.diagnostics.is_empty(), "{template}: {:?}", result.diagnostics);
        let compact = |code: &str| code.split_whitespace().collect::<String>();
        assert!(
            compact(&result.code).contains(&compact(&format!("i0.ɵɵdomListener{listeners}"))),
            "{template}: {}",
            result.code
        );
    }
}

/// `[(a:b)]` binds the property `a:b`, and listens to `bChange`: the event is split at the `:`
/// like any other, and a two-way listener has no target.
#[test]
fn a_two_way_binding_drops_the_target() {
    let result = transform(&component("<b [(a:b)]='q'></b>"), CompilationMode::Full);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(result.code.contains(r#"ɵɵtwoWayListener("bChange","#), "{}", result.code);
    assert!(result.code.contains(r#"ɵɵtwoWayProperty("a:b",ctx.q)"#), "{}", result.code);
}

const HOST: &str = "import { Component, Directive, HostListener } from '@angular/core';
@Component({ selector: 'x-a', template: '', host: { '(windows:resize)': 'f()' } })
export class A { f() {} }
@Directive({ selector: '[b]' })
export class B { @HostListener('document :click') f() {} @HostListener('docs: click') g() {} }
@Directive({ selector: '[c]', host: { '(:scroll)': 'f()', '(animate.enter:x)': 'f()' } })
export class C { f() {} }
";

/// The target and the event are trimmed. ngtsc throws for a host listener too, but not in a partial declaration, which keeps the
/// name as it is: the linker throws when it reads one.
#[test]
fn an_unknown_target_in_host_metadata() {
    let errors = [unknown_target("windows", "resize"), unknown_target("docs", "click")];
    assert_eq!(messages(HOST, CompilationMode::Full), errors);

    let partial = transform(HOST, CompilationMode::Partial);
    assert!(partial.diagnostics.is_empty(), "{:?}", partial.diagnostics);
    let allocator = Allocator::default();
    let linked = link(&allocator, &partial.code, "x.mjs");
    let linked: Vec<&str> = linked.errors.iter().map(|e| e.message.as_ref()).collect();
    assert_eq!(linked, errors);
}
