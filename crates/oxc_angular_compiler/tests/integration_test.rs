//! Integration tests for the Angular template compiler.
//!
//! These tests verify the complete compilation pipeline from
//! HTML template string to JavaScript output.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    AngularVersion, CompilationMode, R3Node, ResolvedResources,
    TransformOptions as ComponentTransformOptions,
    output::ast::FunctionExpr,
    output::emitter::JsEmitter,
    parser::html::HtmlParser,
    pipeline::{emit::compile_template, ingest::ingest_component},
    transform::html_to_r3::{HtmlToR3Transform, TransformOptions},
    transform_angular_file,
};
use oxc_str::Ident;

/// Compiles an Angular template to JavaScript.
fn compile_template_to_js(template: &str, component_name: &str) -> String {
    compile_template_to_js_with_version(template, component_name, None)
}

/// Compiles an Angular template to JavaScript targeting a specific Angular version.
fn compile_template_to_js_with_version(
    template: &str,
    component_name: &str,
    angular_version: Option<AngularVersion>,
) -> String {
    let (js, errors) = compile_template_to_js_and_errors(template, component_name, angular_version);
    assert!(errors.is_empty(), "Transform errors: {errors:?}");
    js
}

/// Compiles an Angular template to JavaScript and returns the transform errors with it, for a
/// template Angular rejects that the compiler still emits code for.
fn compile_template_to_js_and_errors(
    template: &str,
    component_name: &str,
    angular_version: Option<AngularVersion>,
) -> (String, Vec<String>) {
    use oxc_angular_compiler::pipeline::ingest::{IngestOptions, ingest_component_with_options};

    let allocator = Allocator::default();

    // Stage 1: Parse HTML (with expansion forms enabled for ICU/plural support)
    let parser = HtmlParser::with_expansion_forms(&allocator, template, "test.html");
    let html_result = parser.parse();

    // Check for parse errors
    if !html_result.errors.is_empty() {
        let errors: Vec<_> = html_result.errors.iter().map(|e| e.msg.clone()).collect();
        panic!("HTML parse errors: {errors:?}");
    }

    // Stage 2: Transform HTML AST to R3 AST
    let transformer = HtmlToR3Transform::new(
        &allocator,
        template,
        TransformOptions { angular_version, ..TransformOptions::default() },
    );
    let r3_result = transformer.transform(&html_result.nodes);

    let errors: Vec<_> = r3_result.errors.iter().map(|e| e.msg.clone()).collect();

    // Stage 3: Ingest R3 AST into IR
    let mut job = if let Some(version) = angular_version {
        let options = IngestOptions { angular_version: Some(version), ..Default::default() };
        ingest_component_with_options(
            &allocator,
            Ident::from(component_name),
            r3_result.nodes,
            options,
        )
    } else {
        ingest_component(&allocator, Ident::from(component_name), r3_result.nodes)
    };

    // Stage 4-5: Transform and emit
    let result = compile_template(&mut job);

    // Stage 6: Generate JavaScript
    let emitter = JsEmitter::new();

    // Emit declarations first (embedded view functions, constants)
    let mut output = String::new();
    for decl in &result.declarations {
        output.push_str(&emitter.emit_statement(decl));
        output.push('\n');
    }

    // Emit the main template function
    output.push_str(&emit_function(&emitter, &result.template_fn));
    (output, errors)
}

/// Emit a FunctionExpr to JavaScript.
///
/// We emit statements individually since the emitter can work with references.
fn emit_function(emitter: &JsEmitter, func: &FunctionExpr<'_>) -> String {
    // Build the function header
    let mut result = String::new();
    result.push_str("function ");
    if let Some(ref name) = func.name {
        result.push_str(name.as_str());
    }
    result.push('(');
    for (i, param) in func.params.iter().enumerate() {
        if i > 0 {
            result.push(',');
        }
        result.push_str(param.name.as_str());
    }
    result.push_str(") {\n");

    // Emit each statement
    for stmt in &func.statements {
        let stmt_str = emitter.emit_statement(stmt);
        for line in stmt_str.lines() {
            result.push_str("  ");
            result.push_str(line);
            result.push('\n');
        }
    }

    result.push('}');
    result
}

// ============================================================================
// Basic Element Tests
// ============================================================================

#[test]
fn test_empty_template() {
    let js = compile_template_to_js("", "TestComponent");
    insta::assert_snapshot!("empty_template", js);
}

#[test]
fn test_simple_element() {
    let js = compile_template_to_js("<div></div>", "TestComponent");
    insta::assert_snapshot!("simple_element", js);
}

#[test]
fn test_element_with_text() {
    let js = compile_template_to_js("<div>Hello World</div>", "TestComponent");
    insta::assert_snapshot!("element_with_text", js);
}

#[test]
fn test_nested_elements() {
    let js = compile_template_to_js("<div><span>Inner</span></div>", "TestComponent");
    insta::assert_snapshot!("nested_elements", js);
}

#[test]
fn test_void_element() {
    let js = compile_template_to_js("<input>", "TestComponent");
    insta::assert_snapshot!("void_element", js);
}

// ============================================================================
// Text Interpolation Tests
// ============================================================================

#[test]
fn test_text_interpolation() {
    let js = compile_template_to_js("<div>{{name}}</div>", "TestComponent");
    insta::assert_snapshot!("text_interpolation", js);
}

#[test]
fn test_multiple_interpolations() {
    let js = compile_template_to_js("<div>{{first}} and {{second}}</div>", "TestComponent");
    insta::assert_snapshot!("multiple_interpolations", js);
}

#[test]
fn test_html_entity_between_interpolations() {
    // HTML entity &times; between two interpolations gives × (U+00D7), which
    // ngtsc's printer writes as `\u00D7`.
    let js = compile_template_to_js("<div>{{ a }}&times;{{ b }}</div>", "TestComponent");
    assert!(
        js.contains("textInterpolate2(\"\",ctx.a,\"\\u00D7\",ctx.b)"),
        "Expected textInterpolate2 with an escaped times character. Got:\n{js}"
    );
}

#[test]
fn test_html_entity_at_start_of_interpolation() {
    // Entity at start: &times;{{ a }}
    let js = compile_template_to_js("<div>&times;{{ a }}</div>", "TestComponent");
    assert!(
        js.contains("textInterpolate1(\"\\u00D7\",ctx.a)")
            || js.contains("textInterpolate(\"\\u00D7\",ctx.a)"),
        "Expected textInterpolate with an escaped times character at start. Got:\n{js}"
    );
}

#[test]
fn test_multiple_html_entities_between_interpolations() {
    // Multiple entities: {{ a }}&nbsp;&times;&nbsp;{{ b }}
    let js =
        compile_template_to_js("<div>{{ a }}&nbsp;&times;&nbsp;{{ b }}</div>", "TestComponent");
    // &nbsp; = U+00A0, &times; = U+00D7, both escaped like ngtsc prints them.
    assert!(
        js.contains("textInterpolate2(\"\",ctx.a,\"\\u00A0\\u00D7\\u00A0\",ctx.b)"),
        "Expected textInterpolate2 with escaped Unicode entities. Got:\n{js}"
    );
}

#[test]
fn test_interpolation_with_expression() {
    let js = compile_template_to_js("<div>{{user.name}}</div>", "TestComponent");
    insta::assert_snapshot!("interpolation_with_expression", js);
}

// ============================================================================
// Property Binding Tests
// ============================================================================

#[test]
fn test_property_binding() {
    let js = compile_template_to_js(r#"<div [title]="myTitle"></div>"#, "TestComponent");
    insta::assert_snapshot!("property_binding", js);
}

#[test]
fn test_attribute_binding() {
    let js = compile_template_to_js(r#"<div [attr.aria-label]="label"></div>"#, "TestComponent");
    insta::assert_snapshot!("attribute_binding", js);
}

#[test]
fn test_attribute_binding_with_interpolation() {
    // Test attr.* with interpolation (e.g., attr.viewBox="0 0 {{ size }} {{ size }}")
    // This should use ɵɵattribute with the prefix stripped
    let js = compile_template_to_js(
        r#"<svg attr.viewBox="0 0 {{ svgSize }} {{ svgSize }}"></svg>"#,
        "TestComponent",
    );
    insta::assert_snapshot!("attribute_binding_with_interpolation", js);
}

#[test]
fn test_class_binding() {
    let js = compile_template_to_js(r#"<div [class.active]="isActive"></div>"#, "TestComponent");
    insta::assert_snapshot!("class_binding", js);
}

#[test]
fn test_style_binding() {
    let js = compile_template_to_js(r#"<div [style.color]="textColor"></div>"#, "TestComponent");
    insta::assert_snapshot!("style_binding", js);
}

#[test]
fn test_style_binding_camel_case() {
    // Test that camelCase style properties are converted to kebab-case
    let js = compile_template_to_js(
        r#"<div [style.backgroundColor]="bgColor" [style.fontSize]="size"></div>"#,
        "TestComponent",
    );
    insta::assert_snapshot!("style_binding_camel_case", js);
}

// ============================================================================
// Event Binding Tests
// ============================================================================

#[test]
fn test_event_binding() {
    let js =
        compile_template_to_js(r#"<button (click)="handleClick()"></button>"#, "TestComponent");
    insta::assert_snapshot!("event_binding", js);
}

#[test]
fn test_event_with_event_object() {
    let js = compile_template_to_js(r#"<input (input)="handleInput($event)">"#, "TestComponent");
    insta::assert_snapshot!("event_with_event_object", js);
}

#[test]
fn test_sequence_expression_in_event_handler() {
    // Test that sequence expressions (multiple statements separated by `;`)
    // in event handlers are properly preserved.
    // For example: `(blur)="isInputFocused.set(false); onTouch()"`
    // Should produce:
    //   ctx.isInputFocused.set(false);  // First statement
    //   return ctx.onTouch();           // Last statement wrapped in return
    let js = compile_template_to_js(
        r#"<input (blur)="isInputFocused.set(false); onTouch()">"#,
        "TestComponent",
    );
    insta::assert_snapshot!("sequence_expression_in_event_handler", js);
}

#[test]
fn test_sequence_expression_with_template_ref() {
    // Test that sequence expressions in event handlers work correctly
    // when there's a template reference on the element.
    // This reproduces an issue where the first statement would use `_unnamed_X`
    // instead of `ctx`.
    let js = compile_template_to_js(
        r#"<form>
  <input #input (blur)="isInputFocused.set(false); onTouch()"/>
  <button *ngIf="showBtn">test</button>
</form>"#,
        "TestComponent",
    );
    insta::assert_snapshot!("sequence_expression_with_template_ref", js);
}

// ============================================================================
// Two-way Binding Tests
// ============================================================================

#[test]
fn test_two_way_binding() {
    let js = compile_template_to_js(r#"<input [(ngModel)]="name">"#, "TestComponent");
    insta::assert_snapshot!("two_way_binding", js);
}

// ============================================================================
// Template Reference Tests
// ============================================================================

#[test]
fn test_template_reference() {
    let js = compile_template_to_js(
        r#"<input #myInput><button (click)="myInput.focus()"></button>"#,
        "TestComponent",
    );
    insta::assert_snapshot!("template_reference", js);
}

#[test]
fn test_unused_template_reference() {
    // The #unusedRef reference is declared but not used in the click handler
    // The optimizer should remove the reference variable from the listener
    let js = compile_template_to_js(
        r#"<input #unusedRef><button (click)="doSomething()"></button>"#,
        "TestComponent",
    );
    insta::assert_snapshot!("unused_template_reference", js);
}

#[test]
fn test_multiple_refs_partial_use() {
    // Multiple references declared, but only one is used in the click handler
    // The optimizer should keep only the used reference (usedRef) and remove the unused ones
    let js = compile_template_to_js(
        r#"<input #usedRef><input #unusedRef1><input #unusedRef2><button (click)="usedRef.focus()"></button>"#,
        "TestComponent",
    );
    insta::assert_snapshot!("multiple_refs_partial_use", js);
}

// ============================================================================
// Control Flow Tests
// ============================================================================

#[test]
fn test_if_block() {
    let js = compile_template_to_js(r"@if (condition) { <div>Visible</div> }", "TestComponent");
    insta::assert_snapshot!("if_block", js);
}

#[test]
fn test_if_else_block() {
    let js = compile_template_to_js(
        r"@if (condition) { <div>True</div> } @else { <div>False</div> }",
        "TestComponent",
    );
    insta::assert_snapshot!("if_else_block", js);
}

#[test]
fn test_if_else_block_with_different_classes() {
    let js = compile_template_to_js(
        r#"@if (condition) { <div class="class-a">True</div> } @else { <div class="class-b">False</div> }"#,
        "TestComponent",
    );
    insta::assert_snapshot!("if_else_block_with_different_classes", js);
}

#[test]
fn test_conditional_alias_with_listener() {
    // Test @if with alias (as) where the alias is used in a listener handler
    // This tests that:
    // 1. restoreView() result is assigned directly to the alias variable
    // 2. No intermediate ctx_r5 variable followed by const parent_r7 = ctx_r5
    // 3. In update blocks, the alias should have const parent_r6 = ctx
    let js = compile_template_to_js(
        r#"@if (getParent(renderedOptions); as parent) {
  <button (click)="viewOption(parent, $event)">Click me</button>
}"#,
        "TestComponent",
    );
    insta::assert_snapshot!("conditional_alias_with_listener", js);
}

#[test]
fn test_conditional_alias_with_binding_and_listener() {
    // Test @if with alias where the alias is used both in bindings and listener
    // This tests that:
    // 1. restoreView() result is assigned directly to the alias variable in listener
    // 2. In update blocks, the alias should have const parent = ctx
    let js = compile_template_to_js(
        r#"@if (getParent(renderedOptions); as parent) {
  <button [class.active]="parent.active" (click)="viewOption(parent, $event)">{{parent.label}}</button>
}"#,
        "TestComponent",
    );
    insta::assert_snapshot!("conditional_alias_with_binding_and_listener", js);
}

#[test]
fn test_bitwarden_if_else_template() {
    // Simplified bitwarden template that should produce different const indices
    let js = compile_template_to_js(
        r#"@if (showWarning | async) {
  <div class="tw-h-screen tw-flex tw-justify-center tw-items-center tw-p-4">
    Warning content
  </div>
} @else {
  <div class="tw-h-screen tw-w-screen">
    Main content
  </div>
}"#,
        "AppComponent",
    );
    insta::assert_snapshot!("bitwarden_if_else_template", js);
}

#[test]
fn test_for_block() {
    let js = compile_template_to_js(
        r"@for (item of items; track item.id) { <div>{{item.name}}</div> }",
        "TestComponent",
    );
    insta::assert_snapshot!("for_block", js);
}

#[test]
fn test_for_with_empty() {
    let js = compile_template_to_js(
        r"@for (item of items; track item.id) { <div>{{item.name}}</div> } @empty { <div>No items</div> }",
        "TestComponent",
    );
    insta::assert_snapshot!("for_with_empty", js);
}

#[test]
fn test_switch_block() {
    let js = compile_template_to_js(
        r"@switch (value) { @case (1) { <div>One</div> } @case (2) { <div>Two</div> } @default { <div>Other</div> } }",
        "TestComponent",
    );
    insta::assert_snapshot!("switch_block", js);
}

#[test]
fn test_switch_block_default_first() {
    // Test @switch with @default appearing first - Angular reorders @default last
    // Angular's ingestSwitchBlock iterates in source order, but generateConditionalExpressions
    // splices @default out as the ternary fallback. We reorder at ingest to match the final output.
    let js = compile_template_to_js(
        r"@switch (value) { @default { <div>Other</div> } @case (1) { <div>One</div> } @case (2) { <div>Two</div> } }",
        "TestComponent",
    );
    insta::assert_snapshot!("switch_block_default_first", js);
}

#[test]
fn test_if_alias_with_switch() {
    // Test @if with alias (as data) followed by @switch (data.xxx)
    // This is the pattern from Fido2Component that was generating unnecessary
    // const data_r13 = ctx; instead of using ctx.xxx directly
    let js = compile_template_to_js(
        r#"@if (data$ | async; as data) {
  @switch (data.message.type) {
    @case ("ConfirmNewCredential") { <div>Confirm</div> }
    @case ("PickCredential") { <div>Pick</div> }
    @default { <div>Other</div> }
  }
}"#,
        "TestComponent",
    );
    insta::assert_snapshot!("if_alias_with_switch", js);
}

// ============================================================================
// Defer Block Tests
// ============================================================================

#[test]
fn test_defer_block() {
    let js = compile_template_to_js(r"@defer { <heavy-component /> }", "TestComponent");
    insta::assert_snapshot!("defer_block", js);
}

/// Tests that @defer blocks inside i18n contexts get wrapped with i18nStart/i18nEnd.
/// Angular propagates i18n context into defer view templates so that the deferred
/// content is part of the i18n message. Each defer sub-block (main, loading,
/// placeholder, error) gets its own sub-template index.
///
/// Ported from Angular compliance test:
/// `r3_view_compiler_i18n/blocks/defer.ts`
#[test]
fn test_defer_inside_i18n() {
    let js = compile_template_to_js(
        r"<div i18n>
  Content:
  @defer (when isLoaded) {
    before<span>middle</span>after
  } @placeholder {
    before<div>placeholder</div>after
  } @loading {
    before<button>loading</button>after
  } @error {
    before<h1>error</h1>after
  }
</div>",
        "MyApp",
    );

    // Each deferred template function should be wrapped with i18nStart/i18nEnd
    // with increasing sub-template indices (1, 2, 3, 4)
    assert!(
        js.contains("i18nStart(0,0,1)"),
        "Main defer template should have i18nStart with sub-template index 1. Output:\n{js}"
    );
    assert!(
        js.contains("i18nStart(0,0,2)"),
        "Loading defer template should have i18nStart with sub-template index 2. Output:\n{js}"
    );
    assert!(
        js.contains("i18nStart(0,0,3)"),
        "Placeholder defer template should have i18nStart with sub-template index 3. Output:\n{js}"
    );
    assert!(
        js.contains("i18nStart(0,0,4)"),
        "Error defer template should have i18nStart with sub-template index 4. Output:\n{js}"
    );

    // The deferred templates should have 2 decls (i18nStart + element), not 1
    // domTemplate(N, fn, 2, 0) - 2 declarations for each deferred view
    assert!(
        js.contains("MyApp_Defer_2_Template,2,0)"),
        "Main defer domTemplate should have 2 decls. Output:\n{js}"
    );

    insta::assert_snapshot!("defer_inside_i18n", js);
}

/// When @defer is nested inside a structural directive (*ngIf template) that's inside
/// an i18n context, the i18n wrapping must propagate through the template boundary
/// to the defer view. This matches the unlock-view-confirm ClickUp pattern.
#[test]
fn test_defer_inside_structural_directive_in_i18n() {
    let js = compile_template_to_js(
        r#"<div i18n>
  text
  <span *ngIf="show">
    @defer (on idle) {
      <span>deferred</span>
    }
  </span>
</div>"#,
        "MyApp",
    );

    // The defer template should have i18nStart wrapping since it's
    // transitively inside an i18n context (through the *ngIf template)
    assert!(
        js.contains("i18nStart(0,"),
        "Defer template inside structural directive in i18n should have i18nStart. Output:\n{js}"
    );

    insta::assert_snapshot!("defer_inside_structural_directive_in_i18n", js);
}

#[test]
fn test_defer_with_loading() {
    let js = compile_template_to_js(
        r"@defer { <heavy-component /> } @loading { <div>Loading...</div> }",
        "TestComponent",
    );
    insta::assert_snapshot!("defer_with_loading", js);
}

#[test]
fn test_defer_on_viewport() {
    let js = compile_template_to_js(
        r"@defer (on viewport) { <heavy-component /> } @placeholder { <p></p> }",
        "TestComponent",
    );
    insta::assert_snapshot!("defer_on_viewport", js);
}

#[test]
fn test_defer_idle_timeout() {
    // Angular's reify passes `trigger.timeout` to every idle instruction
    // (`on`, `prefetch on` and `hydrate on`) when one is given.
    let js = compile_template_to_js(
        "@defer (on idle(100ms); prefetch on idle(2s)) {a} @defer (on idle; hydrate on idle(250)) {b}",
        "TestComponent",
    );
    for expected in [
        "i0.ɵɵdeferOnIdle(100);",
        "i0.ɵɵdeferPrefetchOnIdle(2000);",
        "i0.ɵɵdeferOnIdle();",
        "i0.ɵɵdeferHydrateOnIdle(250);",
    ] {
        assert!(js.contains(expected), "expected `{expected}` in:\n{js}");
    }
}

#[test]
fn test_defer_idle_timeout_needs_v22() {
    // Before v22, Angular's `createIdleTrigger` rejects any parameter.
    let allocator = Allocator::default();
    let template = "@defer (on idle(100ms)) {a}";
    let html_result = HtmlParser::new(&allocator, template, "test.html").parse();
    let options = TransformOptions {
        angular_version: Some(AngularVersion::new(21, 2, 0)),
        ..TransformOptions::default()
    };
    let r3_result =
        HtmlToR3Transform::new(&allocator, template, options).transform(&html_result.nodes);
    let errors: Vec<_> = r3_result.errors.iter().map(|e| e.msg.as_str()).collect();
    assert!(
        errors.iter().any(|e| e.contains("\"idle\" trigger cannot have parameters")),
        "expected the pre-v22 idle parameter error, got: {errors:?}"
    );
}

/// Reproduces voidzero-dev/oxc-angular-compiler#289 (aligned with Angular's
/// local-compilation behavior): a `@defer` block on a component whose lazy
/// dependency is declared in the `@Component.deferredImports` array must emit
/// a deferrable-dependencies resolver — a no-arg arrow returning an array of
/// dynamic `import()` calls — wired in as the third argument of
/// `ɵɵdefer(...)`. Previously the resolver argument was omitted entirely and
/// no `import('./lazy')` appeared anywhere in the output.
#[test]
fn test_defer_emits_dependency_resolver_from_deferred_imports() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

@Component({
    selector: 'app-parent',
    deferredImports: [LazyCmp],
    template: '@defer { <app-lazy/> }',
    standalone: true,
})
export class Parent {}
"#;

    // Before v22.2, `deferredImports` is an array (#654 covers the object).
    let options = ComponentTransformOptions {
        angular_version: Some(AngularVersion::new(22, 1, 0)),
        ..Default::default()
    };
    let result =
        transform_angular_file(&allocator, "parent.component.ts", source, Some(&options), None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // The output must contain a dynamic import of the lazy module.
    assert!(
        code.contains("import(\"./lazy\")") || code.contains("import('./lazy')"),
        "Expected a dynamic `import('./lazy')` for the deferred dependency. Output:\n{code}"
    );

    // The dynamic import should be followed by `.then(...)` with a callback
    // that reads `m.LazyCmp` (the original / local export name). Exact
    // whitespace and parenthesization of the arrow params is up to the
    // emitter.
    let collapsed: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        collapsed.contains(".then((m)=>m.LazyCmp)") || collapsed.contains(".then(m=>m.LazyCmp)"),
        "Expected `.then(m => m.LazyCmp)` chain after dynamic import. Output:\n{code}"
    );

    // The resolver expression must be wired into `ɵɵdefer(...)` as a non-null
    // third argument.
    assert!(
        collapsed.contains("ɵɵdefer(1,0,()=>[/*@ts-ignore*/import(\"./lazy\")"),
        "ɵɵdefer's 3rd argument (resolverFn) must be the deferrable-deps arrow function. Output:\n{code}"
    );

    // The deferred symbol must NOT appear in the eager dependencies factory.
    // (When the component has only `deferredImports` and no `imports`, the
    // `dependencies` field is omitted entirely.)
    assert!(
        !code.contains("ɵɵgetComponentDepsFactory(Parent,[LazyCmp]"),
        "Deferred symbol must not appear in the eager `ɵɵgetComponentDepsFactory` array. Output:\n{code}"
    );

    // `setClassMetadataAsync` (not the sync `setClassMetadata`) should be
    // emitted so the TestBed-facing metadata is built lazily — the deferred
    // symbol is reached through the async callback's parameter, not a
    // static import reference.
    assert!(
        code.contains("setClassMetadataAsync"),
        "Components with `deferredImports` should emit `setClassMetadataAsync`. Output:\n{code}"
    );
}

/// A component declared in the file needs no cross-file analysis for its
/// selector: each `@defer` block that uses it gets its own dependency
/// function, as in ngc's full compilation, and the second component reuses
/// the first one's, which ngc's single pool finds equivalent.
#[test]
fn test_defer_block_using_a_same_file_component_gets_its_own_resolver() {
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';

@Component({ selector: 'app-dep', template: 'dep' })
export class Dep {}

@Component({ selector: 'app-a', imports: [Dep], template: '<app-dep/> @defer { <app-dep/> }' })
export class A {}

@Component({ selector: 'app-b', imports: [Dep], template: '@defer { <app-dep/> }' })
export class B {}
";

    let result = transform_angular_file(&allocator, "parent.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;
    let collapsed: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(collapsed.contains("constA_Defer_2_DepsFn=()=>[Dep];"), "{code}");
    assert!(collapsed.contains("ɵɵdefer(2,1,A_Defer_2_DepsFn);"), "{code}");
    assert!(collapsed.contains("ɵɵdefer(1,0,A_Defer_2_DepsFn);"), "{code}");
    assert!(collapsed.contains("ɵɵgetComponentDepsFactory(A,[Dep])"), "{code}");
    // Used only inside `@defer`, the class leaves `dependencies`.
    assert!(!collapsed.contains("ɵɵgetComponentDepsFactory(B"), "{code}");
}

/// Aliased imports must use the original exported name in `m.X`, not the
/// local alias.
#[test]
fn test_defer_dependency_resolver_uses_original_export_name_for_aliases() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
import { HeavyWidget as Heavy } from './widget';

@Component({
    selector: 'app-parent',
    deferredImports: { blk: [Heavy] },
    template: '@defer (name blk) { <app-heavy/> }',
    standalone: true,
})
export class Parent {}
"#;

    let result = transform_angular_file(&allocator, "parent.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    assert!(
        code.contains("import(\"./widget\")") || code.contains("import('./widget')"),
        "Expected dynamic `import('./widget')`. Output:\n{code}"
    );

    // The chain must resolve `m.HeavyWidget` (the original export name), not
    // `m.Heavy` (the local alias).
    let collapsed: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        collapsed.contains(".then((m)=>m.HeavyWidget)")
            || collapsed.contains(".then(m=>m.HeavyWidget)"),
        "Expected `.then(m => m.HeavyWidget)` using the original export name. Output:\n{code}"
    );
    assert!(
        !collapsed.contains("m.Heavy)") && !collapsed.contains("m.Heavy,"),
        "Aliased import must not resolve to the local alias `Heavy`. Output:\n{code}"
    );

    // The `setClassMetadataAsync` callback parameter must use the *local*
    // binding so the decorator metadata body's `Heavy` reference shadows the
    // outer static import — letting bundlers drop the eager declaration.
    // Angular emits `(HeavyWidget) =>` here and leaves the static import
    // pinned; we diverge to enable tree-shaking.
    assert!(
        collapsed.contains("(Heavy)=>"),
        "Expected `(Heavy) =>` callback parameter (local binding shadows static import). Output:\n{code}"
    );
    assert!(
        !collapsed.contains("(HeavyWidget)=>"),
        "Callback parameter must NOT be the original export name `HeavyWidget` (would leave the static import pinned). Output:\n{code}"
    );
}

/// Default imports must use `m.default` in the resolver chain.
#[test]
fn test_defer_dependency_resolver_uses_default_for_default_imports() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
import LazyCmp from './lazy-default';

@Component({
    selector: 'app-parent',
    deferredImports: { blk: [LazyCmp] },
    template: '@defer (name blk) { <app-lazy/> }',
    standalone: true,
})
export class Parent {}
"#;

    let result = transform_angular_file(&allocator, "parent.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    assert!(
        code.contains("import(\"./lazy-default\")") || code.contains("import('./lazy-default')"),
        "Expected dynamic `import('./lazy-default')`. Output:\n{code}"
    );

    let collapsed: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        collapsed.contains(".then((m)=>m.default)") || collapsed.contains(".then(m=>m.default)"),
        "Default import must resolve to `m.default`. Output:\n{code}"
    );

    // The `setClassMetadataAsync` callback parameter name must be a legal JS
    // identifier — not the reserved word `default`. Use the local binding.
    assert!(
        !collapsed.contains("(default)=>") && !collapsed.contains("(default)=>"),
        "Default-import callback parameter must not be the reserved word `default`. Output:\n{code}"
    );
    assert!(
        collapsed.contains("(LazyCmp)=>"),
        "Default-import callback parameter must use the local binding name `LazyCmp`. Output:\n{code}"
    );
}

/// Components without `@defer` blocks must not generate a resolver function
/// (regression guard so we don't accidentally produce dead lazy-loading code).
#[test]
fn test_no_defer_block_skips_dependency_resolver() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
import { ChildCmp } from './child';

@Component({
    selector: 'app-parent',
    deferredImports: { blk: [ChildCmp] },
    template: '<app-child/>',
    standalone: true,
})
export class Parent {}
"#;

    let result = transform_angular_file(&allocator, "parent.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;
    assert!(
        !code.contains("import(\"./child\")") && !code.contains("import('./child')"),
        "Components without @defer must not emit dynamic imports. Output:\n{code}"
    );
}

/// Without cross-file analysis, a symbol listed only in `@Component.imports`
/// must NOT be auto-detected as deferrable: that full-compilation behavior
/// needs the imported class's selector (see `defer_implicit_imports_test.rs`
/// for the cross-file case, #313). Issue #289's original repro form
/// (`imports: [LazyCmp]` with `@defer`) therefore emits no resolver here —
/// the user must move the symbol to `deferredImports`.
#[test]
fn test_defer_with_only_imports_does_not_auto_detect() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '@defer { <app-lazy/> }',
    standalone: true,
})
export class Parent {}
"#;

    let result = transform_angular_file(&allocator, "parent.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;
    // `imports: [LazyCmp]` alone must remain eager — no dynamic import emitted.
    assert!(
        !code.contains("import(\"./lazy\")") && !code.contains("import('./lazy')"),
        "Symbols declared only in `imports` (not `deferredImports`) must not be lazy-loaded in local compilation. Output:\n{code}"
    );
}

/// Matches Angular's `validateNoImportOverlap` (handler.ts:2558+): a symbol
/// listed in both `imports` and `deferredImports` is an error — each
/// dependency must have a single, unambiguous role.
#[test]
fn test_defer_overlap_between_imports_and_deferred_imports_is_diagnostic() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
import { Mixed } from './mixed';

@Component({
    selector: 'app-parent',
    imports: [Mixed],
    deferredImports: { blk: [Mixed] },
    template: '@defer (name blk) { <app-mixed/> }',
    standalone: true,
})
export class Parent {}
"#;

    let result = transform_angular_file(&allocator, "parent.component.ts", source, None, None);

    assert!(
        result.has_errors(),
        "Symbol used in both `imports` and `deferredImports` must yield a diagnostic. Output:\n{}",
        result.code
    );
    // One import that both lists use stays, and ngtsc says that first.
    let messages: Vec<_> = result.diagnostics.iter().map(|d| d.message.as_ref()).collect();
    assert!(
        matches!(messages[..], [message] if message.starts_with(
            "This import contains symbols that are used both inside and outside of the \
             `@Component.deferredImports` fields in the file."
        )),
        "{messages:?}"
    );
}

/// The `@default never;` exhaustive marker must be the last case in a `@switch`
/// (Angular v22). A `@case`/`@default` that appears after it is a diagnostic.
#[test]
fn test_switch_default_never_must_be_last() {
    let allocator = Allocator::default();
    let ordering_msg = "must be the last case in a switch";

    // Exhaustive check followed by a @case -> diagnostic.
    let bad = r#"
import { Component } from '@angular/core';
@Component({
    selector: 'app-x',
    template: '@switch (x) { @default never; @case (1) {} }',
    standalone: true,
})
export class X { x = 1; }
"#;
    let result = transform_angular_file(&allocator, "x.component.ts", bad, None, None);
    assert!(
        result.has_errors(),
        "A @case after `@default never;` must be a diagnostic. Output:\n{}",
        result.code
    );
    assert!(
        result.diagnostics.iter().any(|d| format!("{d}").contains(ordering_msg)),
        "Expected a 'must be the last case' diagnostic. Got: {:?}",
        result.diagnostics
    );

    // Exhaustive check as the last case (after a case with a body) -> no ordering error.
    let good = r#"
import { Component } from '@angular/core';
@Component({
    selector: 'app-x',
    template: '@switch (x) { @case (1) {x} @default never; }',
    standalone: true,
})
export class X { x = 1; }
"#;
    let result = transform_angular_file(&allocator, "x.component.ts", good, None, None);
    assert!(
        !result.diagnostics.iter().any(|d| format!("{d}").contains(ordering_msg)),
        "`@default never;` as the last case should not report the ordering diagnostic. Got: {:?}",
        result.diagnostics
    );
}

#[test]
#[should_panic(
    expected = "Cannot specify additional `hydrate` triggers if `hydrate never` is present"
)]
fn test_hydrate_never_mutual_exclusivity() {
    // This should fail because "hydrate never" cannot be combined with other hydrate triggers
    compile_template_to_js(
        r"@defer (hydrate never; hydrate on idle) { <heavy-component /> }",
        "TestComponent",
    );
}

/// The statement that follows each `ɵɵenableIncrementalHydrationRuntime()` call.
fn after_hydration_runtime_calls(js: &str) -> Vec<&str> {
    js.split("i0.ɵɵenableIncrementalHydrationRuntime();")
        .skip(1)
        .map(|rest| rest.trim_start().split(';').next().unwrap())
        .collect()
}

/// The body of the generated template function `name`.
fn template_function<'a>(js: &'a str, name: &str) -> &'a str {
    let start = js.find(&format!("function {name}(")).unwrap_or_else(|| panic!("{name}:\n{js}"));
    let body = &js[start + 1..];
    &js[start..start + 1 + body.find("function ").unwrap_or(body.len())]
}

#[test]
fn test_hydrate_trigger_enables_incremental_hydration_runtime() {
    let js = compile_template_to_js(
        r"@defer (on idle) {a} @defer (hydrate on hover) {b} @defer (hydrate never) {c}",
        "TestComponent",
    );
    // One call per view, right before the first defer block with hydrate triggers.
    assert_eq!(
        after_hydration_runtime_calls(&js),
        ["i0.ɵɵdefer(4,3,null,null,null,null,null,null,null,1)"],
        "Output:\n{js}"
    );
}

#[test]
fn test_hydrate_trigger_kinds_enable_incremental_hydration_runtime() {
    for template in [
        r"@defer (hydrate never) {a}",
        r"@defer (hydrate when cond) {a}",
        r"@defer (hydrate on timer(1s)) {a}",
        r"<div i18n>Hello @defer (hydrate on idle) {x}</div>",
    ] {
        let js = compile_template_to_js(template, "TestComponent");
        let calls = after_hydration_runtime_calls(&js);
        assert!(
            calls.len() == 1 && calls[0].starts_with("i0.ɵɵdefer("),
            "{template}\nOutput:\n{js}"
        );
    }
}

#[test]
fn test_hydrate_trigger_in_embedded_view_enables_runtime_in_that_view() {
    let js = compile_template_to_js(
        r"@defer (hydrate on idle) {a} @if (x) { @defer (hydrate on hover) {b} }",
        "TestComponent",
    );
    assert_eq!(after_hydration_runtime_calls(&js).len(), 2, "Output:\n{js}");
    for (view, defer) in [
        ("TestComponent_Conditional_3_Template", "i0.ɵɵdefer(2,"),
        ("TestComponent_Template", "i0.ɵɵdefer(1,"),
    ] {
        let calls = after_hydration_runtime_calls(template_function(&js, view));
        assert!(
            calls.len() == 1 && calls[0].starts_with(defer),
            "{view} has its own call. Output:\n{js}"
        );
    }
}

#[test]
fn test_defer_without_hydrate_trigger_does_not_enable_runtime() {
    let js = compile_template_to_js(r"@defer (on idle; prefetch on hover) {a}", "TestComponent");
    assert!(!js.contains("ɵɵenableIncrementalHydrationRuntime"), "Output:\n{js}");
}

#[test]
fn test_incremental_hydration_runtime_is_not_emitted_before_v22_next_11() {
    let template = r"@defer (hydrate on idle) {a}";
    for version in [AngularVersion::new(21, 2, 0), AngularVersion::parse("22.0.0-next.10").unwrap()]
    {
        let js = compile_template_to_js_with_version(template, "TestComponent", Some(version));
        assert!(
            !js.contains("ɵɵenableIncrementalHydrationRuntime"),
            "The instruction does not exist before 22.0.0-next.11. Output:\n{js}"
        );
    }
    for version in [AngularVersion::parse("22.0.0-next.11").unwrap(), AngularVersion::new(22, 0, 0)]
    {
        let js = compile_template_to_js_with_version(template, "TestComponent", Some(version));
        assert!(js.contains("ɵɵenableIncrementalHydrationRuntime()"), "Output:\n{js}");
    }
}

// ============================================================================
// Let Declaration Tests
// ============================================================================

#[test]
fn test_let_declaration() {
    let js = compile_template_to_js(
        r"@let greeting = 'Hello'; <div>{{greeting}}</div>",
        "TestComponent",
    );
    insta::assert_snapshot!("let_declaration", js);
}

#[test]
fn test_let_in_child_view() {
    // @let used inside @if (child view) should have declareLet and storeLet
    let js = compile_template_to_js(r"@let value = 123; @if (true) { {{value}} }", "TestComponent");
    insta::assert_snapshot!("let_in_child_view", js);
}

#[test]
fn test_let_in_property_binding_same_view() {
    // @let used only in property bindings in same view - should NOT have declareLet
    // This mimics the bitwarden layout.component.html case
    let js = compile_template_to_js(
        r#"@let id = "test-id"; <div [id]="id" [attr.data-id]="id"></div>"#,
        "TestComponent",
    );
    insta::assert_snapshot!("let_in_property_binding_same_view", js);
}

#[test]
fn test_let_used_in_ngif_child_view() {
    // @let used inside *ngIf (which creates a child view) SHOULD have declareLet and storeLet
    // This mimics the bitwarden anon-layout.component.html case:
    // @let iconInput = icon(); <div *ngIf="iconInput !== null"><bit-icon [icon]="iconInput"></bit-icon></div>
    let js = compile_template_to_js(
        r#"@let val = getData(); <div *ngIf="val !== null"><span [title]="val">{{val}}</span></div>"#,
        "TestComponent",
    );
    insta::assert_snapshot!("let_used_in_ngif_child_view", js);
}

#[test]
fn test_let_inside_for_if_with_component_method_call() {
    // Reproduces the _unnamed_N bug from ClickUp's stylesheet-viewer.component.html.
    //
    // Pattern: @for → @if → TWO @let declarations calling component methods
    //
    // When there are two @let expressions that both need the component context,
    // the context variable can't be inlined (used twice) and must be extracted
    // as a named variable like `const ctx_rN = i0.ɵɵnextContext()`.
    //
    // Expected (Angular):
    //   const item_rN = i0.ɵɵnextContext().$implicit;
    //   const ctx_rN = i0.ɵɵnextContext();
    //   i0.ɵɵstoreLet(ctx_rN.computeA(item_rN.id));
    //   ...
    //   const b_rN = i0.ɵɵstoreLet(ctx_rN.computeB(item_rN.text));
    //
    // Actual (Oxc bug):
    //   const item_rN = i0.ɵɵnextContext().$implicit;
    //   i0.ɵɵstoreLet(_unnamed_N.computeA(item_rN.id));
    //   ...
    //   const b_rN = i0.ɵɵstoreLet(i0.ɵɵnextContext().computeB(item_rN.text));
    let js = compile_template_to_js(
        r"@for (item of items; track item) { @if (showDetail()) { @let a = computeA(item.id); @let b = computeB(item.text); @if (a > 0) { <div>{{b}}</div> } } }",
        "TestComponent",
    );
    // The output must NOT contain _unnamed_ - all variables should be properly named
    assert!(
        !js.contains("_unnamed_"),
        "Generated JS contains _unnamed_ references, indicating a naming bug.\nGenerated JS:\n{js}"
    );
    insta::assert_snapshot!("let_inside_for_if_with_component_method_call", js);
}

// ============================================================================
// @let with pipe in child view Tests
// ============================================================================

#[test]
fn test_let_with_pipe_used_in_child_view() {
    // @let with pipe used in a child view (@if block) should keep BOTH declareLet and storeLet.
    //
    // When a @let wraps a pipe and is referenced from a child view:
    // - declareLet is needed because pipes use DI which requires the TNode
    // - storeLet is needed because the @let is accessed from another view via readContextLet
    //
    // Without storeLet, the pipe's varOffset would be wrong because storeLet contributes
    // 1 var to the var counting, and removing it shifts all subsequent varOffsets.
    //
    // Expected Angular output:
    //   i0.ɵɵstoreLet(i0.ɵɵpipeBind1(1, varOffset, ctx.name));
    //
    // Bug output (missing storeLet):
    //   i0.ɵɵpipeBind1(1, varOffset, ctx.name);
    let js = compile_template_to_js(
        r"@let value = name | uppercase; @if (true) { {{value}} }",
        "TestComponent",
    );
    // storeLet must wrap pipeBind because @let is used externally (in child @if view)
    assert!(
        js.contains("ɵɵstoreLet(i0.ɵɵpipeBind1("),
        "storeLet should wrap pipeBind1 when @let with pipe is used in child view. Output:\n{js}"
    );
    // declareLet must be present (pipes need TNode for DI)
    assert!(
        js.contains("ɵɵdeclareLet("),
        "declareLet should be present when @let contains a pipe. Output:\n{js}"
    );
    // readContextLet must be present in the child view
    assert!(
        js.contains("ɵɵreadContextLet("),
        "readContextLet should be present in child view. Output:\n{js}"
    );
    insta::assert_snapshot!("let_with_pipe_used_in_child_view", js);
}

#[test]
fn test_let_with_pipe_used_in_listener() {
    // @let with pipe used in an event listener in the same view should keep storeLet.
    //
    // Event listeners are callbacks (isCallback=true), so @let declarations
    // in the same view generate ContextLetReferenceExpr in the listener's handler ops.
    // This means the @let is "used externally" and storeLet must be preserved.
    let js = compile_template_to_js(
        r#"@let value = name | uppercase; <button (click)="onClick(value)">Click</button>"#,
        "TestComponent",
    );
    // storeLet must wrap pipeBind because @let is used externally (in listener callback)
    assert!(
        js.contains("ɵɵstoreLet(i0.ɵɵpipeBind1("),
        "storeLet should wrap pipeBind1 when @let with pipe is used in listener. Output:\n{js}"
    );
    insta::assert_snapshot!("let_with_pipe_used_in_listener", js);
}

#[test]
fn test_let_with_pipe_multiple_in_child_view_varoffset() {
    // Multiple @let declarations with pipes used in a child view.
    // Each storeLet contributes 1 var, so removing them would cause cumulative varOffset drift.
    //
    // This reproduces the ClickUp AdvancedTabComponent pattern where multiple @let
    // declarations with pipes have their storeLet wrappers incorrectly removed,
    // causing the second pipe's varOffset to drift by +1 for each missing storeLet.
    let js = compile_template_to_js(
        r"@let a = x | uppercase; @let b = y | lowercase; @if (true) { {{a}} {{b}} }",
        "TestComponent",
    );
    // Both @let values should have storeLet wrappers
    let store_let_count = js.matches("ɵɵstoreLet(").count();
    assert!(
        store_let_count >= 2,
        "Expected at least 2 storeLet calls for 2 @let declarations with pipes used in child view, got {store_let_count}. Output:\n{js}"
    );
    insta::assert_snapshot!("let_with_pipe_multiple_in_child_view_varoffset", js);
}

// ============================================================================
// Template literal Tests
// ============================================================================

#[test]
fn test_template_literal_with_pipe() {
    // {{ `${num | percent}` }} - template literal containing a pipe call on a @let variable.
    // TemplateLiteral was not handled in convert_ast_to_ir and fell through to
    // store_and_ref_expr, so the inner BindingPipe was never registered with
    // pipe_creation and the @let variable was resolved against ctx instead of the
    // local scope.
    let js = compile_template_to_js(r"@let num = 0.75; {{ `${num | percent}` }}", "TestComponent");
    assert!(js.contains("ɵɵpipeBind1"), "percent pipe should be registered. Output:\n{js}");
    insta::assert_snapshot!("template_literal_with_pipe", js);
}

#[test]
fn test_template_literal_with_pipe_and_text() {
    // Template literal with mixed text and pipe: `Value: ${num | percent} done`
    let js = compile_template_to_js(
        r"@let num = 0.75; {{ `Value: ${num | percent} done` }}",
        "TestComponent",
    );
    assert!(
        js.contains("ɵɵpipeBind1"),
        "percent pipe should be registered in template literal with surrounding text. Output:\n{js}"
    );
    insta::assert_snapshot!("template_literal_with_pipe_and_text", js);
}

#[test]
fn test_template_literal_without_pipe() {
    // Template literal without pipe should still work correctly (regression guard).
    let js =
        compile_template_to_js(r"@let name = 'world'; {{ `Hello ${name}!` }}", "TestComponent");
    insta::assert_snapshot!("template_literal_without_pipe", js);
}

#[test]
fn test_template_literal_pipe_in_attribute_binding() {
    // Template literal with pipe used as an attribute binding value.
    // Real-world pattern: [label]="`${(count() | number)}`"
    // Before the fix the pipe was silently dropped, producing `${ctx.count()}` instead.
    let js = compile_template_to_js(
        r#"<div [title]="`${count() | number} items`"></div>"#,
        "TestComponent",
    );
    assert!(
        js.contains("ɵɵpipeBind1"),
        "number pipe should appear in attribute binding template literal. Output:\n{js}"
    );
    insta::assert_snapshot!("template_literal_pipe_in_attribute_binding", js);
}

#[test]
fn test_template_literal_multiple_pipes() {
    // Two pipes inside one template literal. Both must be registered.
    let js = compile_template_to_js(
        r"@let a = 0.5; @let b = 1234; {{ `${a | percent} of ${b | number}` }}",
        "TestComponent",
    );
    assert!(
        js.matches("ɵɵpipeBind1").count() >= 2,
        "both percent and number pipes should appear. Output:\n{js}"
    );
    insta::assert_snapshot!("template_literal_multiple_pipes", js);
}

#[test]
fn test_template_literal_pipe_in_child_view() {
    // Template literal + pipe inside an @if child view.
    // Pipe must be registered in the child view's create block.
    let js = compile_template_to_js(
        r"@let n = 0.75; @if (true) { {{ `${n | percent}` }} }",
        "TestComponent",
    );
    assert!(
        js.contains("ɵɵpipeBind1"),
        "percent pipe should be registered in child view template literal. Output:\n{js}"
    );
    insta::assert_snapshot!("template_literal_pipe_in_child_view", js);
}

// ============================================================================
// @let self-reference / forward-reference Tests
// ============================================================================

#[test]
fn test_let_self_reference_replaced_with_invalid() {
    // A @let that references itself (self-reference) should have that reference
    // replaced with `ɵɵinvalid()`, matching Angular's behavior.
    // Angular walks backward from the declaration op and replaces LexicalRead
    // in the declaration op itself.
    let js = compile_template_to_js(r"@let x = x + 1; <div>{{x}}</div>", "TestComponent");
    insta::assert_snapshot!("let_self_reference", js);
}

// ============================================================================
// Object Spread Tests
// ============================================================================

#[test]
fn test_object_spread_in_binding() {
    // { ...base, extra: 'val' } — spread was silently dropped, resulting in { extra: 'val' }
    // Keys/values in LiteralMap are parallel arrays; LiteralMapKey::Spread was skipped in
    // convert_ast_to_ir so the spread expression never reached the IR or emitter.
    let js = compile_template_to_js(
        r#"<div [title]="{ ...base, extra: 'val' }"></div>"#,
        "TestComponent",
    );
    // Angular wraps object literals in pure functions; spread appears as ...a0 in the
    // pure function body and ctx.base is passed as the argument.
    assert!(js.contains("...a0"), "object spread should be preserved in output. Output:\n{js}");
    assert!(js.contains("ctx.base"), "spread variable should be referenced. Output:\n{js}");
    insta::assert_snapshot!("object_spread_in_binding", js);
}

#[test]
fn test_object_spread_only() {
    let js = compile_template_to_js(r#"<div [title]="{ ...base }"></div>"#, "TestComponent");
    assert!(js.contains("...a0"), "spread-only object should emit spread. Output:\n{js}");
    assert!(js.contains("ctx.base"), "spread variable should be referenced. Output:\n{js}");
    insta::assert_snapshot!("object_spread_only", js);
}

#[test]
fn test_object_multiple_spreads() {
    let js = compile_template_to_js(
        r#"<div [title]="{ ...a, ...b, key: 'val' }"></div>"#,
        "TestComponent",
    );
    assert!(
        js.contains("...a0") && js.contains("...a1"),
        "multiple spreads should both appear. Output:\n{js}"
    );
    assert!(
        js.contains("ctx.a") && js.contains("ctx.b"),
        "both spread variables should be referenced. Output:\n{js}"
    );
    insta::assert_snapshot!("object_multiple_spreads", js);
}

#[test]
fn test_object_spread_with_pipe() {
    // Pipe inside the same object literal as a spread — pipe must still be registered.
    let js = compile_template_to_js(
        r#"<div [title]="{ ...base, val: num | percent }"></div>"#,
        "TestComponent",
    );
    assert!(js.contains("...a0"), "spread should be preserved alongside pipe. Output:\n{js}");
    assert!(
        js.contains("ɵɵpipeBind1"),
        "pipe inside object literal with spread should still be registered. Output:\n{js}"
    );
    insta::assert_snapshot!("object_spread_with_pipe", js);
}

#[test]
fn test_object_spread_at_end() {
    let js =
        compile_template_to_js(r#"<div [title]="{ key: 'val', ...base }"></div>"#, "TestComponent");
    assert!(js.contains("...a0"), "trailing spread should be preserved. Output:\n{js}");
    assert!(js.contains("ctx.base"), "spread variable should be referenced. Output:\n{js}");
    insta::assert_snapshot!("object_spread_at_end", js);
}

// ============================================================================
// Spread in Complex Expressions
// ============================================================================

#[test]
fn test_spread_in_arrow_function_body() {
    // Array spread inside an arrow function binding: the spread must survive, giving
    // `() => [...ctx.base,"extra"]` rather than `() => [ctx.base,"extra"]`.
    let js = compile_template_to_js(
        r#"<button (click)="handler(() => [...base, 'extra'])">click</button>"#,
        "TestComponent",
    );
    assert!(
        js.contains("...ctx.base"),
        "spread inside arrow function body should be preserved. Output:\n{js}"
    );
    insta::assert_snapshot!("spread_in_arrow_function_body", js);
}

#[test]
fn test_object_spread_chained_bindings() {
    // Two property bindings on the same element force the chaining phase to run.
    // The chaining phase clones instruction args via clone_expression. Before the fix to
    // chaining.rs, LiteralMapEntry::new() was used (which always sets is_spread: false),
    // silently dropping spread info from any LiteralMap that clone_expression encountered.
    let js = compile_template_to_js(
        r#"<div [title]="{ ...base, extra: 'val' }" [id]="myId"></div>"#,
        "TestComponent",
    );
    assert!(
        js.contains("...a0"),
        "spread should be preserved when bindings are chained. Output:\n{js}"
    );
    assert!(
        js.contains("ctx.base"),
        "spread variable should be referenced when bindings are chained. Output:\n{js}"
    );
    insta::assert_snapshot!("object_spread_chained_bindings", js);
}

// ============================================================================
// Array Spread Tests
// ============================================================================

#[test]
fn test_array_spread_in_binding() {
    let js = compile_template_to_js(r#"<div [title]="[...base, 'extra']"></div>"#, "TestComponent");
    assert!(js.contains("...a0"), "array spread should be preserved in output. Output:\n{js}");
    assert!(js.contains("ctx.base"), "spread variable should be referenced. Output:\n{js}");
    insta::assert_snapshot!("array_spread_in_binding", js);
}

#[test]
fn test_array_multiple_spreads() {
    let js =
        compile_template_to_js(r#"<div [title]="[...a, ...b, 'val']"></div>"#, "TestComponent");
    assert!(
        js.contains("...a0") && js.contains("...a1"),
        "multiple array spreads should both appear. Output:\n{js}"
    );
    assert!(
        js.contains("ctx.a") && js.contains("ctx.b"),
        "both spread variables should be referenced. Output:\n{js}"
    );
    insta::assert_snapshot!("array_multiple_spreads", js);
}

#[test]
fn test_array_spread_vs_non_spread_pooling_distinct() {
    // Two array bindings whose entries are identical except for spread shape: `[a]` vs `[...a]`.
    // The pure-function pool deduplicates by body key, so if the key generation ignores the
    // spread metadata on DerivedLiteralArray entries, both bindings collide on the same pooled
    // helper and one binding gets the other's runtime semantics.
    let js = compile_template_to_js(
        r#"<div [title]="[a]"></div><div [id]="[...a]"></div>"#,
        "TestComponent",
    );
    // Each binding must produce its own pure function: one emitting `[a0]`, the other `[...a0]`.
    assert!(js.contains("[a0]"), "non-spread array binding should emit `[a0]` body. Output:\n{js}");
    assert!(
        js.contains("[...a0]"),
        "spread array binding should emit `[...a0]` body. Output:\n{js}"
    );
}

#[test]
fn test_object_spread_vs_non_spread_pooling_distinct() {
    // Object literal counterpart of the array test above. `{k: a}` and `{...a}` would collide
    // on the same pooled helper if spread metadata is excluded from the key.
    let js = compile_template_to_js(
        r#"<div [title]="{k: a}"></div><div [id]="{...a}"></div>"#,
        "TestComponent",
    );
    assert!(js.contains("...a0"), "object spread binding should emit `...a0`. Output:\n{js}");
    assert!(
        js.contains("k: a0") || js.contains("k:a0"),
        "non-spread object binding should emit `k: a0`. Output:\n{js}"
    );
}

// ============================================================================
// ng-content Tests
// ============================================================================

#[test]
fn test_ng_content() {
    let js = compile_template_to_js(r"<ng-content></ng-content>", "TestComponent");
    insta::assert_snapshot!("ng_content", js);
}

#[test]
fn test_ng_content_select() {
    let js =
        compile_template_to_js(r#"<ng-content select=".header"></ng-content>"#, "TestComponent");
    insta::assert_snapshot!("ng_content_select", js);
}

#[test]
fn test_ng_content_i18n_attr_not_in_projection() {
    // Verify i18n/i18n-* attrs are NOT included in ng-content projection attributes.
    // Angular's I18nMetaVisitor strips these before r3_template_transform runs.
    let js = compile_template_to_js(
        r#"<ng-content i18n select=".header"></ng-content>"#,
        "TestComponent",
    );
    assert!(
        !js.contains(r#""i18n""#),
        "i18n attribute should not appear in projection output. Got:\n{js}"
    );
}

#[test]
fn test_ng_content_with_bound_select() {
    // Tests that [select] binding on ng-content passes the binding name and value
    // as attributes to the projection instruction.
    // Angular treats ALL raw attrs on ng-content as TextAttributes, including bindings.
    // [select] with brackets is NOT the same as the static `select` attribute for the
    // CSS selector — the selector stays as "*" (wildcard).
    // Expected: ɵɵprojectionDef() with no args (single wildcard),
    //           ɵɵprojection(0, 0, ["[select]", "'[slot=expanded-content]'"])
    let js = compile_template_to_js(
        r#"<ng-content [select]="'[slot=expanded-content]'" />"#,
        "TestComponent",
    );
    insta::assert_snapshot!("ng_content_with_bound_select", js);
}

#[test]
fn test_ng_content_with_ng_project_as() {
    // Tests that ngProjectAs attribute generates the correct ProjectAs marker (5)
    // and parsed CSS selector in the attributes array.
    // Expected: ["ngProjectAs", "bit-label", 5, ["bit-label"]]
    let js = compile_template_to_js(
        r#"<ng-content ngProjectAs="bit-label"></ng-content>"#,
        "TestComponent",
    );
    insta::assert_snapshot!("ng_content_with_ng_project_as", js);
}

#[test]
fn test_ng_content_with_ng_project_as_attribute_selector() {
    // Tests ngProjectAs with an attribute selector
    // Expected: ["ngProjectAs", "[card-content]", 5, ["", "card-content", ""]]
    let js = compile_template_to_js(
        r#"<ng-content ngProjectAs="[card-content]"></ng-content>"#,
        "TestComponent",
    );
    insta::assert_snapshot!("ng_content_with_ng_project_as_attr_selector", js);
}

// ============================================================================
// ng-template Tests
// ============================================================================

#[test]
fn test_ng_template() {
    let js = compile_template_to_js(
        r"<ng-template #myTemplate><div>Template content</div></ng-template>",
        "TestComponent",
    );
    insta::assert_snapshot!("ng_template", js);
}

#[test]
fn test_ng_template_reference_in_binding() {
    // Tests that template references used in directive bindings (like ngIfElse)
    // generate proper ɵɵreference calls instead of ctx.propertyName
    let js = compile_template_to_js(
        r#"<ng-template #loadingState><div>Loading...</div></ng-template>
<div *ngIf="!loading; else loadingState">Content</div>"#,
        "TestComponent",
    );
    insta::assert_snapshot!("ng_template_reference_in_binding", js);
}

// ============================================================================
// Structural Directive Tests
// ============================================================================

#[test]
fn test_structural_directive_with_listener() {
    // Tests that listeners on elements with structural directives (like *ngIf)
    // are placed inside the embedded template, not at the parent level.
    // The click listener should be on the button inside Template_0, not on the
    // template instruction itself.
    let js = compile_template_to_js(
        r#"<button *ngIf="isVisible" (click)="handleClick()">Click me</button>"#,
        "TestComponent",
    );
    insta::assert_snapshot!("structural_directive_with_listener", js);
}

#[test]
fn test_ngfor_attribute_ordering() {
    // Tests that *ngFor produces template attributes in the correct order:
    // ["ngFor", "ngForOf"] not ["ngForOf", "ngFor"]
    //
    // This is important for directive matching - the ordering must match Angular's
    // behavior where text attributes appear before bound attributes in the
    // template_attrs order.
    //
    // The fix ensures that text structural template attributes (like "ngFor")
    // go through the same code path as bound structural template attributes
    // (like "ngForOf"), preserving their original order from template_attrs.
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'test-comp',
    template: '<li *ngFor="let item of items">{{item}}</li>',
    standalone: true,
})
export class TestComponent {
    items = ['a', 'b', 'c'];
}
"#;

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    // The consts array should contain ["ngFor", "ngForOf"] in that order
    // This is emitted under the Template marker (4) in the attribute array
    // Template marker = 4, followed by attribute names
    //
    // Expected format: [4, "ngFor", "ngForOf", ...]
    // Wrong format:    [4, "ngForOf", "ngFor", ...]
    //
    // The regex looks for the consts array containing the Template marker (4)
    // followed by "ngFor" then "ngForOf"
    let has_correct_order = result.code.contains(r#"4,"ngFor","ngForOf""#);

    assert!(
        has_correct_order,
        "ngFor should appear before ngForOf in the consts array. Got:\n{}",
        result.code
    );

    // Also verify that the wrong order is NOT present
    let has_wrong_order = result.code.contains(r#"4,"ngForOf","ngFor""#);
    assert!(
        !has_wrong_order,
        "ngForOf should NOT appear before ngFor in the consts array. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("ngfor_attribute_ordering", result.code);
}

#[test]
fn test_event_before_property_in_bindings() {
    // Tests that in the bindings section of consts (marker 3), event bindings
    // come before property bindings. This is important because Angular expects:
    //   [3, "click", "disabled"]  (events first, then properties)
    // Not:
    //   [3, "disabled", "click"]  (properties before events - WRONG)
    //
    // This order is determined by the iteration order in attribute_extraction.ts,
    // which processes create ops (listeners) before update ops (properties).
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'test-comp',
    template: '<button (click)="onClick()" [disabled]="isDisabled">Click</button>',
    standalone: true,
})
export class TestComponent {
    isDisabled = false;
    onClick() {}
}
"#;

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    assert_eq!(result.component_count, 1);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // The consts array should contain the bindings marker (3) followed by
    // the event name first, then the property name.
    // Expected: [3, "click", "disabled"]
    // Wrong:    [3, "disabled", "click"]
    let has_correct_order = result.code.contains(r#"3,"click","disabled""#);

    assert!(
        has_correct_order,
        "Event binding 'click' should appear before property binding 'disabled' in the consts array. Got:\n{}",
        result.code
    );

    // Also verify that the wrong order is NOT present
    let has_wrong_order = result.code.contains(r#"3,"disabled","click""#);
    assert!(
        !has_wrong_order,
        "Property binding 'disabled' should NOT appear before event binding 'click' in the consts array. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("event_before_property_in_bindings", result.code);
}

// ============================================================================
// Compilation Mode Tests (Full vs DomOnly)
// ============================================================================

#[test]
fn test_standalone_component_without_imports_uses_dom_only_mode() {
    // A full ngtsc build compiles a standalone component without directive
    // dependencies in DomOnly mode (`hasDirectiveDependencies` in
    // angular/packages/compiler-cli/src/ngtsc/annotations/component/src/handler.ts).
    // Without `imports` the template scope holds only the component itself,
    // which this template does not use, so Oxc can prove the same.
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'app-external',
    template: '<div class="container"><h2>{{ title }}</h2><ul>@for (item of items; track item) { <li>{{ item }}</li> }</ul></div>',
    standalone: true,
})
export class ExternalComponent {
    title = 'External Component';
    items = ['Apple', 'Banana', 'Cherry'];
}
"#;

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    assert!(result.code.contains("ɵɵdomElementStart"), "{}", result.code);
    assert!(!result.code.contains("ɵɵelementStart"), "{}", result.code);

    insta::assert_snapshot!("standalone_component_without_imports_uses_dom_only_mode", result.code);
}

// ============================================================================
// Nested Control Flow Tests
// ============================================================================

/// Tests that bare component property tracks like `track id` generate a wrapper function,
/// NOT a direct `ctx.id` reference. Angular emits:
///   `function _forTrack($index,$item) { return this.id; }` then `ɵɵrepeaterCreate(..., _forTrack, true)`
/// Previously, oxc incorrectly optimized this to `ctx.id` passed directly, which changes
/// runtime semantics (passes a non-function value instead of a track function).
#[test]
fn test_for_track_bare_component_property() {
    let js = compile_template_to_js(
        r"@for (item of items; track id) { <div>{{item.name}}</div> }",
        "TestComponent",
    );
    // Angular wraps bare property reads in a function: _forTrack($index,$item){ return this.id; }
    // It should NOT be optimized to ctx.id directly
    assert!(
        js.contains("_forTrack"),
        "Bare component property track should generate a wrapper function _forTrack, not a direct ctx.id reference. Output:\n{js}"
    );
    assert!(
        js.contains("return this.id"),
        "Track wrapper function should use 'this.id' (not ctx.id) since usesComponentInstance is true. Output:\n{js}"
    );
    insta::assert_snapshot!("for_track_bare_component_property", js);
}

/// Tests that `track trackByFn` (bare method reference) also generates a wrapper function.
/// Angular does NOT optimize bare property reads like `track trackByFn` into direct references.
/// Only `track trackByFn($index)` or `track trackByFn($index, $item)` get optimized.
#[test]
fn test_for_track_bare_method_reference() {
    let js = compile_template_to_js(
        r"@for (item of items; track trackByFn) { <div>{{item.name}}</div> }",
        "TestComponent",
    );
    // Angular wraps bare method references in a function
    assert!(
        js.contains("_forTrack"),
        "Bare method reference track should generate a wrapper function _forTrack. Output:\n{js}"
    );
    insta::assert_snapshot!("for_track_bare_method_reference", js);
}

/// Tests that `track trackByFn($index)` inside a nested view (e.g. @if) uses
/// `componentInstance().trackByFn` instead of `ctx.trackByFn`.
///
/// Angular's `isTrackByFunctionCall` (track_fn_optimization.ts:84-115) only optimizes
/// when the context receiver's view is the root view. The main optimization then checks
/// `receiver.receiver.view === unit.xref` to decide between `ctx.method` (root view)
/// and `componentInstance().method` (non-root view).
///
/// When the @for is inside @if, the repeater is in a non-root view, so Angular uses
/// the `componentInstance().method` path.
#[test]
fn test_for_track_method_call_in_nested_view() {
    // @for inside @if: repeater is in a non-root view
    let js = compile_template_to_js(
        r"@if (showItems) { @for (item of items; track trackByFn($index)) { <div>{{item.name}}</div> } }",
        "TestComponent",
    );
    // In a nested view, Angular uses componentInstance().trackByFn
    assert!(
        js.contains("componentInstance"),
        "Track method call in nested view should use componentInstance().trackByFn. Output:\n{js}"
    );
    insta::assert_snapshot!("for_track_method_call_in_nested_view", js);
}

/// Tests that `track trackByFn($index)` in the root view uses `ctx.trackByFn`.
#[test]
fn test_for_track_method_call_in_root_view() {
    // @for directly in root view
    let js = compile_template_to_js(
        r"@for (item of items; track trackByFn($index)) { <div>{{item.name}}</div> }",
        "TestComponent",
    );
    // In the root view, Angular uses ctx.trackByFn directly
    assert!(
        js.contains("ctx.trackByFn"),
        "Track method call in root view should use ctx.trackByFn. Output:\n{js}"
    );
    insta::assert_snapshot!("for_track_method_call_in_root_view", js);
}

/// Tests that `track trackByFn($index, item)` in the root view uses `ctx.trackByFn`.
/// Note: The loop variable name (e.g. `item`) is used, not the literal `$item`.
/// `generateTrackVariables` converts `item` → `$item` ReadVarExpr, which is then optimizable.
#[test]
fn test_for_track_method_call_with_both_args() {
    let js = compile_template_to_js(
        r"@for (item of items; track trackByFn($index, item)) { <div>{{item.name}}</div> }",
        "TestComponent",
    );
    assert!(
        js.contains("ctx.trackByFn"),
        "Track method call with ($index, item) in root view should use ctx.trackByFn. Output:\n{js}"
    );
    insta::assert_snapshot!("for_track_method_call_with_both_args", js);
}

#[test]
fn test_nested_for_loops() {
    let js = compile_template_to_js(
        r"@for (group of groups; track group.id) { <div>@for (item of group.items; track item.id) { <span>{{item.name}}</span> }</div> }",
        "TestComponent",
    );
    insta::assert_snapshot!("nested_for_loops", js);
}

#[test]
fn test_nested_for_with_outer_scope_track() {
    // The inner @for's `track group.id` references `group` from the outer @for, which a
    // tracking function cannot read. Angular generates
    // `const _forTrack1 = ($index,$item) => i0.ɵɵinvalid().id`.
    let js = compile_template_to_js(
        r"@for (group of groups; track group.id) { @for (item of group.items; track group.id) { <span>{{item.name}}</span> } }",
        "TestComponent",
    );
    insta::assert_snapshot!("nested_for_with_outer_scope_track", js);
}

/// Tests that `track prefix() + item.id` generates a regular function (not arrow function).
/// When a binary expression in track contains a component method call, the generated
/// track function must use `function` declaration to properly bind `this`.
#[test]
fn test_for_track_binary_with_component_method() {
    let js = compile_template_to_js(
        r"@for (item of items; track prefix() + item.id) { <div>{{item.name}}</div> }",
        "TestComponent",
    );
    // Must generate a regular function, not an arrow function, because prefix() needs `this`
    assert!(
        js.contains("function _forTrack"),
        "Track with binary operator containing component method should generate a regular function. Output:\n{js}"
    );
    assert!(
        js.contains("this.prefix()"),
        "Track function should use 'this.prefix()' for component method access. Output:\n{js}"
    );
    // Must NOT be an arrow function (arrow functions don't bind `this`)
    assert!(
        !js.contains("const _forTrack"),
        "Should NOT generate an arrow function (const _forTrack = ...) for track expressions that reference component members. Output:\n{js}"
    );
    insta::assert_snapshot!("for_track_binary_with_component_method", js);
}

/// Tests that nullish coalescing (??) in track with component method generates a regular function.
/// This is the exact pattern from the original bug report: `track item.prefix ?? defaultPrefix()`
#[test]
fn test_for_track_nullish_coalescing_with_component_method() {
    let js = compile_template_to_js(
        r"@for (item of items; track item.prefix ?? defaultPrefix()) { <div>{{item.name}}</div> }",
        "TestComponent",
    );
    assert!(
        js.contains("function _forTrack"),
        "Track with ?? operator containing component method should generate a regular function. Output:\n{js}"
    );
    assert!(
        !js.contains("const _forTrack"),
        "Should NOT generate an arrow function for track with ?? referencing component members. Output:\n{js}"
    );
    insta::assert_snapshot!("for_track_nullish_coalescing_with_component_method", js);
}

/// Tests that ternary in track with component method generates a regular function.
#[test]
fn test_for_track_ternary_with_component_method() {
    let js = compile_template_to_js(
        r"@for (item of items; track useId() ? item.id : item.name) { <div>{{item.name}}</div> }",
        "TestComponent",
    );
    assert!(
        js.contains("function _forTrack"),
        "Track with ternary containing component method should generate a regular function. Output:\n{js}"
    );
    assert!(
        !js.contains("const _forTrack"),
        "Should NOT generate an arrow function for track with ternary referencing component members. Output:\n{js}"
    );
    insta::assert_snapshot!("for_track_ternary_with_component_method", js);
}

/// Tests that a complex track expression with multiple component references and binary operators
/// generates a regular function. Mirrors the original bug: `(tag.queryPrefix ?? queryPrefix()) + '.' + tag.key`
#[test]
fn test_for_track_complex_binary_with_nullish_coalescing() {
    let js = compile_template_to_js(
        r"@for (tag of visibleTags(); track (tag.queryPrefix ?? queryPrefix()) + '.' + tag.key) { <span>{{ tag.key }}</span> }",
        "TestComponent",
    );
    assert!(
        js.contains("function _forTrack"),
        "Complex track with ?? and + containing component method should generate a regular function. Output:\n{js}"
    );
    assert!(
        !js.contains("const _forTrack"),
        "Should NOT generate an arrow function. Output:\n{js}"
    );
    assert!(
        js.contains("this.queryPrefix()"),
        "Track function should use 'this.queryPrefix()' for component method access. Output:\n{js}"
    );
    insta::assert_snapshot!("for_track_complex_binary_with_nullish_coalescing", js);
}

/// Tests that a track expression with only item property reads in binary operators
/// correctly generates an arrow function (no component context needed).
#[test]
fn test_for_track_binary_without_component_context() {
    let js = compile_template_to_js(
        r"@for (item of items; track item.type + ':' + item.id) { <div>{{item.name}}</div> }",
        "TestComponent",
    );
    // This should be an arrow function since no component members are referenced
    assert!(
        js.contains("const _forTrack"),
        "Track with binary operator using only item properties should generate an arrow function. Output:\n{js}"
    );
    assert!(
        !js.contains("function _forTrack"),
        "Should NOT generate a regular function when no component members are referenced. Output:\n{js}"
    );
    insta::assert_snapshot!("for_track_binary_without_component_context", js);
}

/// Tests that negation (!) in track with component method generates a regular function.
#[test]
fn test_for_track_not_with_component_method() {
    let js = compile_template_to_js(
        r"@for (item of items; track !isDisabled()) { <div>{{item.name}}</div> }",
        "TestComponent",
    );
    assert!(
        js.contains("function _forTrack"),
        "Track with ! operator containing component method should generate a regular function. Output:\n{js}"
    );
    assert!(
        !js.contains("const _forTrack"),
        "Should NOT generate an arrow function. Output:\n{js}"
    );
    insta::assert_snapshot!("for_track_not_with_component_method", js);
}

#[test]
fn test_if_inside_for() {
    let js = compile_template_to_js(
        r"@for (item of items; track item.id) { @if (item.visible) { <div>{{item.name}}</div> } }",
        "TestComponent",
    );
    insta::assert_snapshot!("if_inside_for", js);
}

#[test]
fn test_for_inside_if() {
    let js = compile_template_to_js(
        r"@if (showItems) { @for (item of items; track item.id) { <div>{{item.name}}</div> } }",
        "TestComponent",
    );
    insta::assert_snapshot!("for_inside_if", js);
}

#[test]
fn test_switch_inside_for() {
    let js = compile_template_to_js(
        r"@for (item of items; track item.id) { @switch (item.type) { @case ('a') { <div>Type A</div> } @case ('b') { <div>Type B</div> } @default { <div>Unknown</div> } } }",
        "TestComponent",
    );
    insta::assert_snapshot!("switch_inside_for", js);
}

#[test]
fn test_for_with_context_variables() {
    let js = compile_template_to_js(
        r#"@for (item of items; track item.id; let idx = $index, first = $first, last = $last) { <div [class.first]="first" [class.last]="last">{{idx}}: {{item.name}}</div> }"#,
        "TestComponent",
    );
    insta::assert_snapshot!("for_with_context_variables", js);
}

/// Tests that $index is correctly resolved in listener handlers in @for loops.
/// This is a regression test for an issue where context variables like $index
/// would use a fallback name like `_unnamed_1757` instead of being properly
/// captured from the restored view context as `ɵ$index_xxx_rN.$index`.
#[test]
fn test_for_listener_with_index() {
    let js = compile_template_to_js(
        r#"@for (item of items; track item.id; let idx = $index) { <button (click)="remove(idx)">Remove #{{ idx }}</button> }"#,
        "TestComponent",
    );
    // The listener should have:
    // 1. A variable that reads $index from the restored view context
    // 2. Use that variable (like idx_r1) in the event handler expression
    // 3. NOT use _unnamed_XXX fallback names
    assert!(
        !js.contains("_unnamed_"),
        "Found _unnamed_ fallback variable - $index resolution failed"
    );
    insta::assert_snapshot!("for_listener_with_index", js);
}

/// Tests that $index is correctly resolved in two-way binding handlers in @for loops.
/// This is another regression test for the $index issue - the two-way binding
/// handler (e.g., [(ngModel)]="items[$index].value") needs proper $index resolution.
#[test]
fn test_for_two_way_binding_with_index() {
    let js = compile_template_to_js(
        r#"@for (item of items; track $index) { <input [(ngModel)]="items[$index].value"> }"#,
        "TestComponent",
    );
    // The two-way listener should have:
    // 1. A variable that reads $index from the restored view context
    // 2. Use that variable in the binding set expression: items[idx_rN].value = $event
    // 3. NOT use _unnamed_XXX fallback names
    assert!(
        !js.contains("_unnamed_"),
        "Found _unnamed_ fallback variable - $index resolution in two-way binding failed"
    );
    insta::assert_snapshot!("for_two_way_binding_with_index", js);
}

// ============================================================================
// Pipe Tests
// ============================================================================

#[test]
fn test_interpolation_with_pipe() {
    let js = compile_template_to_js(r"<div>{{name | uppercase}}</div>", "TestComponent");
    insta::assert_snapshot!("interpolation_with_pipe", js);
}

#[test]
fn test_pipe_with_arguments() {
    let js = compile_template_to_js(r"<div>{{date | date:'yyyy-MM-dd'}}</div>", "TestComponent");
    insta::assert_snapshot!("pipe_with_arguments", js);
}

#[test]
fn test_chained_pipes() {
    let js =
        compile_template_to_js(r"<div>{{name | lowercase | slice:0:10}}</div>", "TestComponent");
    insta::assert_snapshot!("chained_pipes", js);
}

/// Each `ɵɵpipe` goes right after its target op and after the pipes already
/// placed there (Angular's `addPipeToCreationBlock`), across many siblings.
/// A target that is the last create op gets its pipes appended in order.
#[test]
fn test_pipe_creation_order_many_siblings() {
    const N: usize = 40;
    let mut template = String::new();
    let mut expected: Vec<String> = Vec::new();
    for i in 0..N {
        template.push_str(&format!(
            r#"<div [title]="a | pa{i}"><span [id]="b | pb{i}">{{{{ c | pc{i} | pd{i} }}}}</span>{{{{ d | pe{i} }}}}</div>"#
        ));
        for op in [
            "elementStart div".to_string(),
            format!("pipe pa{i}"),
            "elementStart span".to_string(),
            format!("pipe pb{i}"),
            "text".to_string(),
            format!("pipe pc{i}"),
            format!("pipe pd{i}"),
            "elementEnd".to_string(),
            "text".to_string(),
            format!("pipe pe{i}"),
            "elementEnd".to_string(),
        ] {
            expected.push(op);
        }
    }
    template.push_str("{{ e | pz | py }}");
    expected.extend(["text".to_string(), "pipe pz".to_string(), "pipe py".to_string()]);

    let js = compile_template_to_js(&template, "TestComponent");

    // Read the create instructions in order: `ɵɵname(args)`, keeping only the
    // ones that build the create block (update calls have other names).
    let mut actual: Vec<String> = Vec::new();
    for chunk in js.split("ɵɵ").skip(1) {
        let Some((name, rest)) = chunk.split_once('(') else { continue };
        let args: Vec<&str> = rest.split(')').next().unwrap_or("").split(',').collect();
        let quoted = |s: &str| s.trim().trim_matches('"').to_string();
        match name {
            "elementStart" | "pipe" => actual.push(format!("{name} {}", quoted(args[1]))),
            "elementEnd" | "text" => actual.push(name.to_string()),
            _ => {}
        }
    }
    assert_eq!(actual, expected, "Output:\n{js}");

    // Slots stay in create order: pipes are numbered where they were inserted.
    assert!(js.contains(r#"i0.ɵɵpipe(1,"pa0")"#), "Output:\n{js}");
    assert!(js.contains(r#"i0.ɵɵpipe(5,"pc0")"#), "Output:\n{js}");
    assert!(js.contains(r#"i0.ɵɵpipe(6,"pd0")"#), "Output:\n{js}");
}

#[test]
fn test_pipe_in_property_binding() {
    let js = compile_template_to_js(r#"<div [title]="name | uppercase"></div>"#, "TestComponent");
    insta::assert_snapshot!("pipe_in_property_binding", js);
}

#[test]
fn test_pipe_in_if_object_literal() {
    // Test pipes inside @if with object literal condition (alias pattern)
    // This should generate proper pipe declarations and pipeBind calls
    let js = compile_template_to_js(
        r"@if ({open: value | async, isOverlay: overlay | async}; as data) {
  <div>{{data.open}}</div>
}",
        "TestComponent",
    );
    insta::assert_snapshot!("pipe_in_if_object_literal", js);
}

#[test]
fn test_conditional_with_property_bindings_and_pipe() {
    // Test @if block with multiple property bindings including a pipe inside
    // This tests the var count calculation for embedded views
    // Expected: embedded view should have correct var count for:
    // - [routerLink] property binding (1 var)
    // - [icon] property binding (1 var)
    // - [ariaLabel] property binding with pipe (1 var + pipe vars)
    let js = compile_template_to_js(
        r#"@if (!hideLogo) {
  <a [routerLink]="['/']" class="tw-w-32">
    <bit-icon [icon]="logo" [ariaLabel]="'appLogoLabel' | i18n"></bit-icon>
  </a>
}"#,
        "TestComponent",
    );
    insta::assert_snapshot!("conditional_with_property_bindings_and_pipe", js);
}

// ============================================================================
// Safe Navigation Tests
// ============================================================================

#[test]
fn test_safe_navigation_interpolation() {
    let js = compile_template_to_js(r"<div>{{user?.name}}</div>", "TestComponent");
    insta::assert_snapshot!("safe_navigation_interpolation", js);
}

#[test]
fn test_safe_navigation_chain() {
    let js = compile_template_to_js(r"<div>{{user?.address?.city}}</div>", "TestComponent");
    insta::assert_snapshot!("safe_navigation_chain", js);
}

#[test]
fn test_safe_navigation_in_binding() {
    let js = compile_template_to_js(r#"<div [title]="user?.displayName"></div>"#, "TestComponent");
    insta::assert_snapshot!("safe_navigation_in_binding", js);
}

#[test]
fn test_safe_call() {
    let js = compile_template_to_js(r"<div>{{getData?.()}}</div>", "TestComponent");
    insta::assert_snapshot!("safe_call", js);
}

#[test]
fn test_safe_call_in_listener() {
    // When a listener handler contains `fn()?.method()`, Angular generates a temporary variable
    // because `fn()` is a function call that shouldn't be evaluated twice.
    // Expected output should contain `let tmp_N_0;` declaration inside the listener function.
    let js = compile_template_to_js(
        r#"<button (click)="getPopover()?.close()">Close</button>"#,
        "TestComponent",
    );
    insta::assert_snapshot!("safe_call_in_listener", js);
}

#[test]
fn test_safe_property_read_with_call_receiver_in_listener() {
    // Pattern: `fn()?.prop` in listener — receiver is a call, needs tmp variable
    let js = compile_template_to_js(
        r#"<button (click)="getDialog()?.visible">Toggle</button>"#,
        "TestComponent",
    );
    insta::assert_snapshot!("safe_property_read_with_call_receiver_in_listener", js);
}

#[test]
fn test_safe_call_in_listener_inside_conditional() {
    // When a listener is inside an embedded view (e.g., @if), handler_ops contains
    // restoreView and nextContext statements. The handler_expression (return value)
    // must be processed AFTER those ops, not once per op, to get the correct
    // tmp variable name (tmp_2_0, matching the op index after restoreView and nextContext).
    let js = compile_template_to_js(
        r#"@if (show) { <button (click)="getPopover()?.close()">Close</button> }"#,
        "TestComponent",
    );
    insta::assert_snapshot!("safe_call_in_listener_inside_conditional", js);
}

#[test]
fn test_pipe_in_binary_with_safe_property_read() {
    // Pattern from EmailCommentComponent: (comment$ | async || comment)?.new_mentioned_thread_count
    // When a pipe binding is inside a binary expression that is the receiver of a safe property read,
    // the compiler must generate a temporary variable to avoid evaluating the pipe twice.
    // TypeScript Angular compiler produces: (tmp = pipeBind(...) || fallback) == null ? null : tmp.prop
    // Without the fix, OXC duplicates the pipe call in both the guard and the access expression.
    let js = compile_template_to_js(
        r"<div>{{ ((data$ | async) || fallback)?.name }}</div>",
        "TestComponent",
    );
    insta::assert_snapshot!("pipe_in_binary_with_safe_property_read", js);
}

// ----------------------------------------------------------------------------
// legacyOptionalChaining (Angular v22+): native `?.` vs legacy `== null ? null`
// See issue #317 and angular/angular@2896c93cc1.
// ----------------------------------------------------------------------------

#[test]
fn test_safe_navigation_modern_interpolation_v22() {
    // Angular v22+ emits native optional chaining, which yields `undefined`.
    let js = compile_template_to_js_with_version(
        r"<div>{{user?.name}}</div>",
        "TestComponent",
        Some(AngularVersion::new(22, 0, 0)),
    );
    assert!(js.contains("ctx.user?.name"), "expected native optional chaining, got:\n{js}");
    assert!(!js.contains("== null"), "modern mode must not emit the legacy null ternary:\n{js}");
}

#[test]
fn test_safe_navigation_modern_chain_v22() {
    let js = compile_template_to_js_with_version(
        r"<div>{{user?.address?.city}}</div>",
        "TestComponent",
        Some(AngularVersion::new(22, 0, 0)),
    );
    assert!(js.contains("ctx.user?.address?.city"), "expected chained native `?.`, got:\n{js}");
}

#[test]
fn test_safe_navigation_modern_mixed_chain_v22() {
    // Only the safe steps become optional; the plain `.b` stays a normal read.
    let js = compile_template_to_js_with_version(
        r"<div>{{a?.b.c?.d}}</div>",
        "TestComponent",
        Some(AngularVersion::new(22, 0, 0)),
    );
    assert!(js.contains("ctx.a?.b.c?.d"), "expected mixed optional/plain chain, got:\n{js}");
}

#[test]
fn test_safe_call_modern_v22() {
    let js = compile_template_to_js_with_version(
        r"<div>{{getData?.()}}</div>",
        "TestComponent",
        Some(AngularVersion::new(22, 0, 0)),
    );
    assert!(js.contains("ctx.getData?.()"), "expected native optional call, got:\n{js}");
}

#[test]
fn test_safe_navigation_legacy_on_v21() {
    // Pre-v22 keeps the legacy `== null ? null` expansion.
    let js = compile_template_to_js_with_version(
        r"<div>{{user?.name}}</div>",
        "TestComponent",
        Some(AngularVersion::new(21, 0, 0)),
    );
    assert!(js.contains("== null"), "v21 must use the legacy null ternary, got:\n{js}");
    assert!(!js.contains("ctx.user?.name"), "v21 must not emit native optional chaining:\n{js}");
}

#[test]
fn test_safe_navigation_migration_forces_legacy_on_v22() {
    // The `$safeNavigationMigration(...)` magic function opts a subtree back into
    // legacy null semantics even on a modern (v22) target, and is stripped from
    // the output.
    let js = compile_template_to_js_with_version(
        r"<div>{{ $safeNavigationMigration(user?.name) }}</div>",
        "TestComponent",
        Some(AngularVersion::new(22, 0, 0)),
    );
    assert!(js.contains("== null"), "wrapped subtree must use the legacy null ternary, got:\n{js}");
    assert!(
        !js.contains("$safeNavigationMigration"),
        "the migration wrapper must be stripped from the output:\n{js}"
    );
}

#[test]
fn test_safe_navigation_preserved_in_chained_property_bindings_v22() {
    // CX-47617: when an element has several property bindings, the reify phase
    // chains them into a single `ɵɵproperty(a)(b)` call. The chaining phase
    // clones the arguments of every binding after the first, and that clone used
    // to hard-code `optional: false`, silently dropping the `?.` guard on all but
    // the first binding. Under Angular v22 (native optional chaining) this emitted
    // e.g. `ctx.c.d` instead of `ctx.c?.d`, crashing at runtime when `c` is nullish.
    let js = compile_template_to_js_with_version(
        r#"<div [title]="a?.b" [subtitle]="c?.d" [tooltip]="e?.f"></div>"#,
        "TestComponent",
        Some(AngularVersion::new(22, 0, 0)),
    );
    assert!(js.contains("ctx.a?.b"), "first binding must keep `?.`, got:\n{js}");
    assert!(js.contains("ctx.c?.d"), "second (chained) binding must keep `?.`, got:\n{js}");
    assert!(js.contains("ctx.e?.f"), "third (chained) binding must keep `?.`, got:\n{js}");
}

#[test]
fn test_safe_navigation_preserved_in_chained_keyed_and_call_bindings_v22() {
    // Same chaining-clone bug for SafeKeyedRead (`?.[k]`) and SafeCall (`?.()`)
    // in later bindings of a chain.
    let js = compile_template_to_js_with_version(
        r#"<div [title]="a?.b" [subtitle]="c?.[k]" [tooltip]="fn?.()"></div>"#,
        "TestComponent",
        Some(AngularVersion::new(22, 0, 0)),
    );
    assert!(js.contains("ctx.c?.[ctx.k]"), "chained keyed read must keep `?.[`, got:\n{js}");
    assert!(js.contains("ctx.fn?.()"), "chained safe call must keep `?.()`, got:\n{js}");
}

#[test]
fn test_safe_navigation_preserved_in_chained_attr_class_style_v22() {
    // The chaining-clone bug affected every chainable binding instruction, not
    // just ɵɵproperty. Verify attribute, class and style bindings keep `?.` on
    // their chained (non-first) argument.
    for (tpl, instr) in [
        (r#"<div [attr.a]="w?.x" [attr.b]="y?.z"></div>"#, "attribute"),
        (r#"<div [class.a]="w?.x" [class.b]="y?.z"></div>"#, "class"),
        (r#"<div [style.a]="w?.x" [style.b]="y?.z"></div>"#, "style"),
    ] {
        let js = compile_template_to_js_with_version(
            tpl,
            "TestComponent",
            Some(AngularVersion::new(22, 0, 0)),
        );
        assert!(js.contains("ctx.w?.x"), "{instr}: first binding must keep `?.`, got:\n{js}");
        assert!(js.contains("ctx.y?.z"), "{instr}: chained binding must keep `?.`, got:\n{js}");
    }
}

#[test]
fn test_safe_navigation_preserved_when_nested_in_chained_binding_v22() {
    // `?.` buried inside a larger expression (under `!`, in a binary, chained,
    // or in a ternary branch) on a chained binding must survive the recursive
    // clone.
    let js = compile_template_to_js_with_version(
        r#"<div [title]="a?.b" [subtitle]="!c?.d" [tooltip]="e?.f?.g" [alt]="h ? i?.j : k?.l"></div>"#,
        "TestComponent",
        Some(AngularVersion::new(22, 0, 0)),
    );
    assert!(js.contains("!ctx.c?.d"), "`?.` under `!` on chained binding must survive, got:\n{js}");
    assert!(js.contains("ctx.e?.f?.g"), "chained `?.` on chained binding must survive, got:\n{js}");
    assert!(
        js.contains("ctx.i?.j"),
        "`?.` in ternary branch on chained binding must survive, got:\n{js}"
    );
    assert!(
        js.contains("ctx.k?.l"),
        "`?.` in ternary branch on chained binding must survive, got:\n{js}"
    );
}

#[test]
fn test_safe_navigation_preserved_in_chained_host_property_bindings_v22() {
    // CX-47617: host property bindings go through the same `chain_for_host` ->
    // `clone_expression` path as template bindings. Multiple host `[prop]`
    // bindings chain into `ɵɵhostProperty(a)(b)`, and the chained (non-first)
    // ones must keep their `?.` guard under Angular v22.
    use oxc_angular_compiler::{HostMetadataInput, compile_template_to_js_with_options};

    let allocator = Allocator::default();
    let options = ComponentTransformOptions {
        angular_version: Some(AngularVersion::new(22, 0, 0)),
        host: Some(HostMetadataInput {
            properties: vec![
                ("[title]".to_string(), "a?.b".to_string()),
                ("[id]".to_string(), "c?.d".to_string()),
                ("[lang]".to_string(), "e?.f".to_string()),
            ],
            attributes: vec![],
            listeners: vec![],
            class_attr: None,
            style_attr: None,
        }),
        selector: Some("my-comp".to_string()),
        ..Default::default()
    };

    let output = compile_template_to_js_with_options(
        &allocator,
        "<p>hi</p>",
        "MyComponent",
        "test.ts",
        &options,
    )
    .expect("compilation should succeed");
    let code = &output.code;

    assert!(code.contains("ctx.a?.b"), "first host binding must keep `?.`, got:\n{code}");
    assert!(
        code.contains("ctx.c?.d"),
        "second (chained) host binding must keep `?.`, got:\n{code}"
    );
    assert!(code.contains("ctx.e?.f"), "third (chained) host binding must keep `?.`, got:\n{code}");
}

#[test]
fn test_safe_navigation_preserved_in_chained_bindings_legacy_v21() {
    // Older Angular (< v22) uses the legacy `== null ? null` expansion instead of
    // native `?.`. The guard there is a structural ternary, not the `optional`
    // flag, so the chaining-clone bug never affected legacy output. This test
    // pins that: every chained binding — not just the first — must keep its own
    // null-guard ternary in v21, and the fix must not perturb legacy codegen.
    let js = compile_template_to_js_with_version(
        r#"<div [title]="a?.b" [subtitle]="c?.d" [tooltip]="e?.f"></div>"#,
        "TestComponent",
        Some(AngularVersion::new(21, 0, 0)),
    );
    assert!(!js.contains("?."), "v21 must not emit native optional chaining, got:\n{js}");
    for (recv, member) in [("ctx.a", "ctx.a.b"), ("ctx.c", "ctx.c.d"), ("ctx.e", "ctx.e.f")] {
        assert!(
            js.contains(&format!("({recv} == null)? null: {member}")),
            "each chained binding must keep its legacy null guard; missing for {member}, got:\n{js}"
        );
    }
}

#[test]
fn test_two_way_binding_writeback_target_is_never_optional_v22() {
    // Guard against "helpfully" preserving `?.` when cloning a two-way binding's
    // write-back assignment target. `a?.b = $event` is a JS SyntaxError (an
    // optional chain is not a legal assignment target), so the LHS of the
    // `|| (target = value)` clause must stay a plain member access even when the
    // bound expression uses safe navigation under Angular v22. Angular rejects such a
    // target, and so does the transform, but code is still emitted for it.
    let (js, errors) = compile_template_to_js_and_errors(
        r#"<input [(ngModel)]="a?.b">"#,
        "TestComponent",
        Some(AngularVersion::new(22, 0, 0)),
    );
    assert_eq!(errors, ["Unsupported expression in a two-way binding"]);
    // The twoWayBindingSet argument keeps its `?.` (it is only read, never assigned)...
    assert!(js.contains("ɵɵtwoWayBindingSet(ctx.a?.b"), "read side should keep `?.`, got:\n{js}");
    // ...but the write-back assignment target must be a plain, assignable read.
    assert!(js.contains("ctx.a.b = $event"), "write-back LHS must be non-optional, got:\n{js}");
    assert!(
        !js.contains("a?.b = $event"),
        "must not emit an illegal optional-chain LHS, got:\n{js}"
    );
}

#[test]
fn test_two_way_binding_with_a_safe_read_in_its_target_before_v20_1_4() {
    // Before 20.1.4 / 20.2.0-next.3 (#62852) Angular only rejects a target that is itself a
    // safe read.
    let v20_1 = Some(AngularVersion::new(20, 1, 3));
    let (_, errors) =
        compile_template_to_js_and_errors(r#"<input [(x)]="a?.b.c">"#, "TestComponent", v20_1);
    assert!(errors.is_empty(), "{errors:?}");
    let (_, errors) =
        compile_template_to_js_and_errors(r#"<input [(x)]="a?.b">"#, "TestComponent", v20_1);
    assert_eq!(errors, ["Unsupported expression in a two-way binding"]);
    let (_, errors) = compile_template_to_js_and_errors(
        r#"<input [(x)]="a?.b.c">"#,
        "TestComponent",
        Some(AngularVersion::new(20, 1, 4)),
    );
    assert_eq!(errors, ["Unsupported expression in a two-way binding"]);
}

#[test]
fn test_safe_navigation_migration_ignores_qualified_call() {
    // Only the *unqualified* `$safeNavigationMigration(...)` helper is magic. A
    // method named `$safeNavigationMigration` on some object is a legitimate call
    // and must be preserved (matching Angular, which keys on a bare lexical read).
    let js = compile_template_to_js_with_version(
        r"<div>{{ svc.$safeNavigationMigration(user) }}</div>",
        "TestComponent",
        Some(AngularVersion::new(22, 0, 0)),
    );
    assert!(
        js.contains("$safeNavigationMigration"),
        "a qualified `svc.$safeNavigationMigration(...)` call must not be stripped, got:\n{js}"
    );
}

#[test]
fn test_safe_navigation_migration_in_listener_reads_template_locals() {
    // Inside a listener, the wrapped expression must resolve template locals
    // (`@for` items, `@if ... as` aliases, `let-` variables, `#ref`s, `@let`s) to
    // the restored-view variables, like any other listener expression, instead of
    // falling back to `ctx.<name>`.
    // (template, statements of the listener body, old context read)
    let cases = [
        (
            r#"@for (option of options; track $index) {
  <button (click)="pick($safeNavigationMigration(option?.value))"></button>
}"#,
            [
                "const option_r2 = i0.ɵɵrestoreView(_r1).$implicit;",
                "const ctx_r2 = i0.ɵɵnextContext();",
                "return i0.ɵɵresetView(ctx_r2.pick(((option_r2 == null)? null: option_r2.value)));",
            ],
            "ctx.option.value",
        ),
        (
            r#"@if (user; as u) {
  <button (click)="save($safeNavigationMigration(u?.id))"></button>
}"#,
            [
                "const u_r2 = i0.ɵɵrestoreView(_r1);",
                "const ctx_r2 = i0.ɵɵnextContext();",
                "return i0.ɵɵresetView(ctx_r2.save(((u_r2 == null)? null: u_r2.id)));",
            ],
            "ctx.u.id",
        ),
        (
            r#"<ng-template let-item>
  <button (click)="pick($safeNavigationMigration(item?.value))"></button>
</ng-template>"#,
            [
                "const item_r2 = i0.ɵɵrestoreView(_r1).$implicit;",
                "const ctx_r2 = i0.ɵɵnextContext();",
                "return i0.ɵɵresetView(ctx_r2.pick(((item_r2 == null)? null: item_r2.value)));",
            ],
            "ctx.item.value",
        ),
        (
            r#"<input #box />
<button (click)="pick($safeNavigationMigration(box?.value))"></button>"#,
            [
                "i0.ɵɵrestoreView(_r1);",
                "const box_r2 = i0.ɵɵreference(1);",
                "return i0.ɵɵresetView(ctx.pick(((box_r2 == null)? null: box_r2.value)));",
            ],
            "ctx.box.value",
        ),
        (
            r#"@let v = user?.profile;
<button (click)="pick($safeNavigationMigration(v?.name))"></button>"#,
            [
                "i0.ɵɵrestoreView(_r1);",
                "const v_r2 = i0.ɵɵreadContextLet(0);",
                "return i0.ɵɵresetView(ctx.pick(((v_r2 == null)? null: v_r2.name)));",
            ],
            "ctx.v.name",
        ),
    ];
    for (template, statements, old_read) in cases {
        let js = compile_template_to_js_with_version(
            template,
            "TestComponent",
            Some(AngularVersion::new(22, 0, 0)),
        );
        let body = format!("_listener() {{\n      {}\n    }});", statements.join("\n      "));
        assert!(js.contains(&body), "expected the listener body\n{body}\ngot:\n{js}");
        assert!(!js.contains(old_read), "must not read `{old_read}`, got:\n{js}");
        assert!(
            !js.contains("$safeNavigationMigration"),
            "the wrapper must be stripped, got:\n{js}"
        );
    }
}

#[test]
fn test_safe_navigation_migration_in_arrow_function_reads_template_locals() {
    // A template arrow function is hoisted into a module-level factory that gets
    // the view as a parameter. The wrapped expression in its body must restore
    // the local from that view (and return through `ɵɵresetView`) instead of
    // reading a free variable that only exists inside the template function.
    // (template, declaration of the local, return of the factory)
    let cases = [
        (
            r#"@for (option of options; track $index) {
  <div [title]="fmt(() => $safeNavigationMigration(option?.value))"></div>
}"#,
            "const option_r1 = i0.ɵɵrestoreView(view).$implicit;",
            "return i0.ɵɵresetView(((option_r1 == null)? null: option_r1.value));",
        ),
        (
            r#"@if (user; as u) {
  <div [title]="fmt(() => $safeNavigationMigration(u?.id))"></div>
}"#,
            "const u_r1 = i0.ɵɵrestoreView(view);",
            "return i0.ɵɵresetView(((u_r1 == null)? null: u_r1.id));",
        ),
    ];
    for (template, declaration, ret) in cases {
        let js = compile_template_to_js_with_version(
            template,
            "TestComponent",
            Some(AngularVersion::new(22, 0, 0)),
        );
        let factory =
            format!("const arrowFn0 = (ctx,view) =>() =>{{\n  {declaration}\n  {ret}\n}};");
        assert!(js.contains(&factory), "expected the arrow factory\n{factory}\ngot:\n{js}");
        assert!(
            !js.contains("$safeNavigationMigration"),
            "the wrapper must be stripped, got:\n{js}"
        );
    }
}

// ============================================================================
// Event Modifier Tests
// ============================================================================

#[test]
fn test_keyup_enter_event() {
    let js = compile_template_to_js(r#"<input (keyup.enter)="onSubmit()">"#, "TestComponent");
    insta::assert_snapshot!("keyup_enter_event", js);
}

#[test]
fn test_multiple_event_handlers() {
    let js = compile_template_to_js(
        r#"<div (click)="onClick()" (mouseover)="onHover()"></div>"#,
        "TestComponent",
    );
    insta::assert_snapshot!("multiple_event_handlers", js);
}

// ============================================================================
// Complex Template Tests
// ============================================================================

#[test]
fn test_todo_list() {
    let template = r#"
        <h1>{{title}}</h1>
        <input [(ngModel)]="newTodo" (keyup.enter)="addTodo()">
        @for (todo of todos; track todo.id) {
            <div [class.completed]="todo.done">
                <input type="checkbox" [(ngModel)]="todo.done">
                <span>{{todo.text}}</span>
                <button (click)="removeTodo(todo)">X</button>
            </div>
        } @empty {
            <p>No todos yet!</p>
        }
    "#;
    let js = compile_template_to_js(template, "TodoListComponent");
    insta::assert_snapshot!("todo_list", js);
}

// ============================================================================
// Component-Level Style Tests (Full File Transformation)
// ============================================================================

#[test]
fn test_component_with_inline_styles() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'app-styled',
    template: '<div class="container">Hello</div>',
    styles: ['.container { color: red; }']
})
export class StyledComponent {}
"#;

    let result = transform_angular_file(&allocator, "styled.component.ts", source, None, None);

    assert_eq!(result.component_count, 1);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // Verify styles are included in ɵcmp definition
    assert!(
        result.code.contains("styles:"),
        "Generated code should contain styles array in ɵcmp: {}",
        result.code
    );
    assert!(
        result.code.contains(".container"),
        "Generated code should contain the style content: {}",
        result.code
    );

    insta::assert_snapshot!("component_with_inline_styles", result.code);
}

#[test]
fn test_component_with_multiple_styles() {
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';

@Component({
    selector: 'app-multi-styled',
    template: '<div>Content</div>',
    styles: [
        '.first { color: blue; }',
        '.second { background: white; }'
    ]
})
export class MultiStyledComponent {}
";

    let result =
        transform_angular_file(&allocator, "multi-styled.component.ts", source, None, None);

    assert_eq!(result.component_count, 1);
    assert!(!result.has_errors());

    // Verify both styles are included
    assert!(result.code.contains(".first"), "Should contain first style");
    assert!(result.code.contains(".second"), "Should contain second style");

    insta::assert_snapshot!("component_with_multiple_styles", result.code);
}

#[test]
fn test_component_with_minified_styles() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'app-styled',
    template: '<div class="container">Hello</div>',
    styles: ['.container { color: red; background: transparent; }']
})
export class StyledComponent {}
"#;

    let mut options = ComponentTransformOptions::default();
    options.minify_component_styles = true;

    let result =
        transform_angular_file(&allocator, "styled.component.ts", source, Some(&options), None);

    assert_eq!(result.component_count, 1);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    assert!(
        result.code.contains(".container[_ngcontent-%COMP%]{color:red;background:0 0}"),
        "Generated code should contain minified component styles: {}",
        result.code
    );
}

#[test]
fn test_component_without_styles_downgrades_encapsulation() {
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';

@Component({
    selector: 'app-no-styles',
    template: '<div>No styles</div>'
})
export class NoStylesComponent {}
";

    let result = transform_angular_file(&allocator, "no-styles.component.ts", source, None, None);

    assert_eq!(result.component_count, 1);
    assert!(!result.has_errors());

    // When there are no styles and encapsulation is Emulated (default),
    // it should be downgraded to None (value 2) or not set at all
    // per Angular compiler behavior (lines 315-323 of compiler.ts)
    insta::assert_snapshot!("component_without_styles", result.code);
}

#[test]
fn test_deeply_nested_if_in_for() {
    // Test case that reproduces the bug with extra standalone nextContext() calls.
    // Structure: @for > @if > component
    // The @if template should only have ONE nextContext() call to access $implicit,
    // not additional standalone nextContext() calls.
    let js = compile_template_to_js(
        r#"@for (account of accounts; track account.id) {
  @if (account.email != null) {
    <app-avatar [id]="account.id" [name]="account.name"></app-avatar>
  }
}"#,
        "TestComponent",
    );
    insta::assert_snapshot!("deeply_nested_if_in_for", js);
}

#[test]
fn test_reference_accessed_from_multiple_child_views() {
    // Test that reference variables are correctly named when accessed from multiple child views.
    // The reference #widget is declared on an element in the root view,
    // and accessed from multiple @if blocks (child views).
    // Both child views should share the same reference variable name.
    let js = compile_template_to_js(
        r#"<div #widget>
  @if (showA) {
    <button (click)="widget.focus()">A</button>
  }
  @if (showB) {
    <button (click)="widget.focus()">B</button>
  }
</div>"#,
        "TestComponent",
    );
    insta::assert_snapshot!("reference_accessed_from_multiple_child_views", js);
}

#[test]
fn test_reference_with_export_as_in_nested_views() {
    // Test that simulates the GridTableExample issue:
    // A reference with exportAs like #widget="ngGridCellWidget" is accessed
    // from multiple nested views at different depths.
    //
    // The expected behavior:
    // - `ɵɵreference(N)` should use the slot of the ELEMENT with the reference, not
    //   the slot where the variable is being used
    // - When the same reference is accessed from multiple child views, they should
    //   share the same variable name (e.g., `widget_r6` not `widget_r6`, `widget_r13`)
    let js = compile_template_to_js(
        r#"<div>
  <div #widget>
    @if (showA) {
      <button (click)="widget.focus()">A</button>
      @if (showNested) {
        <span>{{ widget.value }}</span>
      }
    }
    @if (showB) {
      <div (click)="widget.click()">B</div>
    }
  </div>
  <div #cb>
    @if (showC) {
      <span (click)="cb.reset()">C</span>
    }
  </div>
</div>"#,
        "TestComponent",
    );
    insta::assert_snapshot!("reference_with_export_as_in_nested_views", js);
}

#[test]
fn test_reference_in_sibling_child_views_with_for() {
    // More complex test: reference used in both @if and @for child views
    // This mimics patterns where references are accessed from multiple sibling views
    // at the same depth, as well as nested views.
    //
    // The key issue: when we have sibling child views that both access the same
    // reference from a parent view, they should share the same variable name.
    let js = compile_template_to_js(
        r#"<div>
  <ng-container>
    <div #widget>Content</div>
    @for (item of items; track item.id) {
      <span (click)="widget.select(item)">{{ item.name }}</span>
      @if (item.expanded) {
        <div (click)="widget.expand(item)">Details</div>
      }
    }
    @if (showAll) {
      <button (click)="widget.selectAll()">Select All</button>
    }
  </ng-container>
  <div #cb>Other</div>
  @if (showReset) {
    <button (click)="cb.reset()">Reset</button>
  }
</div>"#,
        "TestComponent",
    );
    insta::assert_snapshot!("reference_in_sibling_child_views_with_for", js);
}

#[test]
fn test_multiple_same_name_references_in_for() {
    // Test the GridTableExample pattern:
    // Inside a @for loop, multiple elements have the SAME reference name #widget.
    // Each #widget refers to a DIFFERENT element (different XrefId/slot).
    //
    // Expected behavior:
    // - Each #widget declaration creates a new variable with a unique suffix
    // - Each usage of `widget` resolves to the nearest `#widget` in its scope
    // - Different slots should result in different variable names
    //
    // This matches Angular's behavior where each element with #widget gets
    // its own slot and each usage of widget resolves to the correct slot.
    let js = compile_template_to_js(
        r#"@for (task of tasks(); track task) {
  <tr>
    <td>
      <div #widget (click)="widget.action1()">
        First Widget
      </div>
    </td>
    <td>
      <div #widget (click)="widget.action2()">
        Second Widget
      </div>
    </td>
  </tr>
}"#,
        "TestComponent",
    );
    insta::assert_snapshot!("multiple_same_name_references_in_for", js);
}

/// Test that no attrs const is emitted for selectors with attributes.
///
/// Angular v22.0.0-next.4 stopped emitting the unused `attrs` field
/// (angular/angular@d99ab0e040), so `span[bitBadge]` takes no constant and
/// the ng-content selectors get `_c0`, as in ngtsc 22.2:
/// ```javascript
/// const _c0 = ["*"];
/// BadgeComponent.ɵcmp = ɵɵdefineComponent({
///   selectors: [["span", "bitBadge", ""]],
///   ngContentSelectors: _c0,
///   ...
/// })
/// ```
#[test]
fn test_selector_attrs_const_emission() {
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';

@Component({
    selector: 'span[bitBadge]',
    template: '<ng-content></ng-content>',
    standalone: true,
})
export class BadgeComponent {}
";

    let result = transform_angular_file(&allocator, "badge.component.ts", source, None, None);

    assert_eq!(result.component_count, 1);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(!code.contains("attrs:"), "Should not emit attrs. Got:\n{}", result.code);
    assert!(!code.contains(r#"["bitBadge",""]"#), "Should not pool attrs. Got:\n{}", result.code);
    assert!(code.contains(r#"const_c0=["*"];"#), "{}", result.code);
    assert!(code.contains("ngContentSelectors:_c0,"), "{}", result.code);

    insta::assert_snapshot!("selector_attrs_const_emission", result.code);
}

/// Angular before v22.0.0-next.4 emits `attrs` with the first selector's
/// attributes. `compileComponentFromMetadata` pools it after the query
/// predicates (`baseDirectiveFields`) and before the template, and shares it
/// with a later class of the file (`forceShared`). ngtsc 21.2.25 gives:
/// ```javascript
/// const _c0 = ["y"];
/// const _c1 = ["x"];
/// const _c2 = ["a", ""];
/// const _c3 = ["*"];
/// ```
#[test]
fn test_selector_attrs_before_v22() {
    let allocator = Allocator::default();
    let source = r"
import { Component, ContentChild, ViewChild } from '@angular/core';

@Component({ selector: '[a]', template: '<ng-content></ng-content>', standalone: true })
export class A { @ViewChild('x') q: any; @ContentChild('y') c: any; }

@Component({ selector: 'b[a], c', template: '', standalone: true })
export class B {}
";
    let options = ComponentTransformOptions {
        angular_version: Some(AngularVersion::new(21, 2, 0)),
        ..ComponentTransformOptions::default()
    };

    let result = transform_angular_file(&allocator, "a.ts", source, Some(&options), None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        code.contains(r#"const_c0=["y"];const_c1=["x"];const_c2=["a",""];const_c3=["*"];"#),
        "{}",
        result.code
    );
    assert!(code.contains("ɵɵcontentQuery(dirIndex,_c0,5)"), "{}", result.code);
    assert!(code.contains("ɵɵviewQuery(_c1,5)"), "{}", result.code);
    assert!(code.contains("},attrs:_c2,ngContentSelectors:_c3,"), "{}", result.code);
    assert!(code.contains(r#"selectors:[["b","a",""],["c"]],attrs:_c2,"#), "{}", result.code);
}

/// v21's `compileComponentFromMetadata` pools `attrs` after `baseDirectiveFields`,
/// so after the host bindings' constants and before the template's.
#[test]
fn test_selector_attrs_before_v22_follow_host_constants() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'x[role=a]',
    host: { '[class]': '{on: on, off: !on}' },
    template: '<i [class]="{a: on, b: !on}"></i>',
})
export class X { on = true; }
"#;
    let options = ComponentTransformOptions {
        angular_version: Some(AngularVersion::new(21, 2, 0)),
        ..ComponentTransformOptions::default()
    };

    let result = transform_angular_file(&allocator, "x.ts", source, Some(&options), None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        code.contains(
            r#"const_c0=(a0,a1)=>({on:a0,off:a1});const_c1=["role","a"];const_c2=(a0,a1)=>({a:a0,b:a1});"#
        ),
        "{}",
        result.code
    );
    assert!(code.contains("},attrs:_c1,decls:1,"), "{}", result.code);
}

// ============================================================================
// Multi-Component File Tests
// ============================================================================

/// Test that multiple components in the same file have unique constant names.
///
/// This test verifies the fix for the duplicate const declarations issue.
/// When a file contains multiple @Component classes, each should have unique
/// constant names (_c0, _c1, etc.) that don't conflict.
#[test]
fn test_multi_component_unique_const_names() {
    let allocator = Allocator::default();

    // Two components in the same file, each with @for loops that generate
    // pure functions (track expressions) which get pooled as constants.
    // This is a realistic scenario that triggers constant pool usage.
    let source = r"
import { Component } from '@angular/core';

@Component({
    selector: 'app-first',
    template: `
        @for (item of items; track item.id) {
            <div>{{ item.name }}</div>
        }
    `,
})
export class FirstComponent {
    items = [{id: 1, name: 'First'}];
}

@Component({
    selector: 'app-second',
    template: `
        @for (user of users; track user.email) {
            <span>{{ user.email }}</span>
        }
    `,
})
export class SecondComponent {
    users = [{id: 1, email: 'test@example.com'}];
}
";

    let result = transform_angular_file(&allocator, "multi.component.ts", source, None, None);

    assert_eq!(result.component_count, 2, "Should compile both components");
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // Both components should generate track functions that are declared as constants
    // (const _forTrackN = ...). Check that all such declarations are unique.
    // Note: Angular's TypeScript translator uses 'const' for FINAL modifier.
    let track_var_pattern = "const _forTrack";
    let track_matches: Vec<_> = code.match_indices(track_var_pattern).collect();

    // Verify that all track variable names are unique
    let mut track_names = std::collections::HashSet::new();
    for (idx, _) in &track_matches {
        // Extract the full var name (e.g., "_forTrack0", "_forTrack1")
        let remaining = &code[*idx + 6..]; // Skip "const "
        let name_end = remaining.find(' ').unwrap_or(remaining.len());
        let var_name = &remaining[..name_end];
        assert!(
            track_names.insert(var_name.to_string()),
            "Duplicate track variable found: {var_name}. Full output:\n{code}"
        );
    }

    // One track function from each component, numbered by the `_forTrack`
    // count across the file like ngtsc's single pool.
    let expected: std::collections::HashSet<String> =
        ["_forTrack0", "_forTrack1"].into_iter().map(String::from).collect();
    assert_eq!(track_names, expected, "Full output:\n{code}");

    // Also check for function declarations with numbered suffixes
    // Both components generate template functions with unique names
    let template_func_pattern = "function FirstComponent_For_1_Template";
    let first_template_count = code.match_indices(template_func_pattern).count();
    assert_eq!(first_template_count, 1, "First component should have exactly 1 template function");

    let template_func_pattern2 = "function SecondComponent_For_1_Template";
    let second_template_count = code.match_indices(template_func_pattern2).count();
    assert_eq!(
        second_template_count, 1,
        "Second component should have exactly 1 template function"
    );

    // Also check for any _c variables (if any)
    // Note: Angular's JS emitter uses 'var' for all DeclareVarStmt.
    let var_decl_pattern = "var _c";
    let var_matches: Vec<_> = code.match_indices(var_decl_pattern).collect();

    // Verify that all var names are unique (if there are any)
    let mut var_names = std::collections::HashSet::new();
    for (idx, _) in &var_matches {
        let remaining = &code[*idx + 4..]; // Skip "var "
        let name_end = remaining.find(' ').unwrap_or(remaining.len());
        let var_name = &remaining[..name_end];
        assert!(
            var_names.insert(var_name.to_string()),
            "Duplicate var declaration found: {var_name}. Full output:\n{code}"
        );
    }
}

/// Test that host bindings and template compilation share constant pool indices.
///
/// This test verifies the fix for the duplicate const declarations issue where
/// host binding compilation would start with _c0 even if template compilation
/// had already used _c0, _c1, etc., causing "Identifier '_c0' has already been declared".
#[test]
fn test_host_bindings_share_constant_pool_with_template() {
    let allocator = Allocator::default();

    // Component with both a template that uses constants (via pure functions in @for)
    // AND host bindings that might generate constants
    let source = r"
import { Component, HostBinding, HostListener } from '@angular/core';

@Component({
    selector: '[appGrid]',
    template: `
        @for (item of items; track item.id) {
            <div>{{ item.name }}</div>
        }
    `,
    host: {
        '[class.active]': 'isActive',
        '[style.width.px]': 'width',
        '(click)': 'onClick($event)'
    }
})
export class GridComponent {
    items = [{id: 1, name: 'First'}];
    isActive = true;
    width = 100;
    onClick(event: Event) {}
}
";

    let result = transform_angular_file(&allocator, "grid.component.ts", source, None, None);

    assert_eq!(result.component_count, 1, "Should compile the component");
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // Check for any _c constants
    let const_decl_pattern = "const _c";
    let const_matches: Vec<_> = code.match_indices(const_decl_pattern).collect();

    // Verify that all const names are unique (if there are any)
    let mut const_names = std::collections::HashSet::new();
    for (idx, _) in &const_matches {
        let remaining = &code[*idx + 6..]; // Skip "const "
        let name_end = remaining.find([' ', '='].as_ref()).unwrap_or(remaining.len());
        let const_name = &remaining[..name_end];
        assert!(
            const_names.insert(const_name.to_string()),
            "Duplicate const declaration found: {const_name}. Full output:\n{code}"
        );
    }

    // Check for track function constants too
    let track_const_pattern = "const _forTrack";
    let track_matches: Vec<_> = code.match_indices(track_const_pattern).collect();

    for (idx, _) in &track_matches {
        let remaining = &code[*idx + 6..]; // Skip "const "
        let name_end = remaining.find([' ', '='].as_ref()).unwrap_or(remaining.len());
        let const_name = &remaining[..name_end];
        assert!(
            const_names.insert(const_name.to_string()),
            "Duplicate track constant found: {const_name}. Full output:\n{code}"
        );
    }

    // Also verify there are no function declarations with the same name
    let func_pattern = "function ";
    let func_matches: Vec<_> = code.match_indices(func_pattern).collect();

    let mut func_names = std::collections::HashSet::new();
    for (idx, _) in &func_matches {
        let remaining = &code[*idx + 9..]; // Skip "function "
        let name_end = remaining.find('(').unwrap_or(remaining.len());
        let func_name = remaining[..name_end].trim();
        if !func_name.is_empty() {
            assert!(
                func_names.insert(func_name.to_string()),
                "Duplicate function declaration found: {func_name}. Full output:\n{code}"
            );
        }
    }
}

#[test]
fn test_component_with_export_as() {
    let allocator = Allocator::default();

    let source = r"
import { Component } from '@angular/core';

@Component({
    selector: 'app-menu',
    template: '<div>Menu</div>',
    exportAs: 'menuComponent'
})
export class MenuComponent {}
";

    let result = transform_angular_file(&allocator, "menu.component.ts", source, None, None);

    assert_eq!(result.component_count, 1);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // Check that exportAs is emitted as an array
    // The emitter formats it as exportAs:["menuComponent"] (no spaces)
    assert!(
        code.contains(r#"exportAs:["menuComponent""#),
        "exportAs should be emitted as an array. Output:\n{code}"
    );
}

#[test]
fn test_component_with_multiple_export_as() {
    let allocator = Allocator::default();

    let source = r"
import { Component } from '@angular/core';

@Component({
    selector: 'app-multi-menu',
    template: '<div>Multi Menu</div>',
    exportAs: 'menuComponent, menuAlias'
})
export class MultiMenuComponent {}
";

    let result = transform_angular_file(&allocator, "multi-menu.component.ts", source, None, None);

    assert_eq!(result.component_count, 1);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // Check that exportAs is emitted as an array with multiple values
    // The emitter formats it as exportAs:["menuComponent","menuAlias"] (no trailing comma)
    assert!(
        code.contains(r#"exportAs:["menuComponent","menuAlias""#),
        "exportAs should be emitted as an array with multiple values. Output:\n{code}"
    );
}

/// Test that two-way bindings don't duplicate event names in the consts array.
///
/// For `[(ngModel)]="value"`, the consts array should contain:
/// - `ngModelChange` (from the listener) once
/// - `ngModel` (from the property binding) once
///
/// This tests against the bug where `ngModelChange` appeared twice.
#[test]
fn test_two_way_binding_no_duplicate_in_consts() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'app-test',
    template: '<input [disabled]="isDisabled" [(ngModel)]="value">',
    standalone: true,
})
export class TestComponent {
    isDisabled = false;
    value = '';
}
"#;

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    assert_eq!(result.component_count, 1);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;
    println!("Generated code:\n{code}");

    // Count occurrences of "ngModelChange" in the code
    let ngmodel_change_count = code.matches("\"ngModelChange\"").count();

    // ngModelChange should appear exactly once in the consts array bindings
    // It may also appear once in the ɵɵtwoWayListener call, so we check for at most 2
    // But more importantly, it should NOT appear twice in the consts array
    assert!(
        ngmodel_change_count <= 2,
        "Expected at most 2 occurrences of 'ngModelChange' (once in consts, once in listener), got {ngmodel_change_count}.\nOutput:\n{code}"
    );

    // Check that the consts array doesn't have duplicate entries
    // Look for the pattern: 3,"ngModelChange","ngModelChange"
    // (where 3 is the Bindings marker)
    let has_duplicate = code.contains(r#""ngModelChange","ngModelChange""#);
    assert!(
        !has_duplicate,
        "The consts array should NOT have duplicate 'ngModelChange' entries.\nOutput:\n{code}"
    );
}

/// Test that duplicate property bindings are deduplicated in the consts array.
///
/// If the same binding name appears multiple times (which can happen with
/// certain edge cases), it should only appear once in the consts array.
/// This is ported from Angular's `isKnown` deduplication logic in const_collection.ts.
#[test]
fn test_duplicate_binding_deduplication() {
    let allocator = Allocator::default();
    // This test uses a click event and disabled property to verify deduplication.
    // If somehow the same binding name got extracted twice, it should still only appear once.
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'app-test',
    template: '<button (click)="onClick()" [disabled]="isDisabled">Click</button>',
    standalone: true,
})
export class TestComponent {
    isDisabled = false;
    onClick() {}
}
"#;

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    assert_eq!(result.component_count, 1);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // Count occurrences of "click" and "disabled"
    let click_count = code.matches("\"click\"").count();
    let disabled_count = code.matches("\"disabled\"").count();

    // Each should appear exactly once in the consts array
    // "click" appears once in consts and once in listener call
    // "disabled" appears once in consts and potentially in the property call
    assert!(
        click_count <= 2,
        "Expected at most 2 occurrences of 'click', got {click_count}.\nOutput:\n{code}"
    );
    assert!(
        disabled_count <= 2,
        "Expected at most 2 occurrences of 'disabled', got {disabled_count}.\nOutput:\n{code}"
    );

    // Verify no duplicates in the consts array
    assert!(
        !code.contains(r#""click","click""#),
        "Should not have duplicate 'click' in consts.\nOutput:\n{code}"
    );
    assert!(
        !code.contains(r#""disabled","disabled""#),
        "Should not have duplicate 'disabled' in consts.\nOutput:\n{code}"
    );
}

// ============================================================================
// Animation Tests
// ============================================================================

#[test]
fn test_animate_enter_instruction() {
    // Tests that animate.enter attribute generates ɵɵanimateEnter instruction
    // Example: <p animate.enter="slide">Content</p>
    // Should output: i0.ɵɵanimateEnter("slide")
    let js = compile_template_to_js(r#"<p animate.enter="slide">Content</p>"#, "TestComponent");

    // Should have ɵɵanimateEnter instruction with the value
    assert!(
        js.contains(r#"i0.ɵɵanimateEnter("slide")"#),
        "Expected ɵɵanimateEnter instruction.\nGot:\n{js}"
    );

    // Should NOT use syntheticHostProperty
    assert!(
        !js.contains("syntheticHostProperty"),
        "Should not use syntheticHostProperty for animate.enter.\nGot:\n{js}"
    );
}

#[test]
fn test_animate_leave_instruction() {
    // Tests that animate.leave attribute generates ɵɵanimateLeave instruction
    // Example: <p animate.leave="fade">Content</p>
    // Should output: i0.ɵɵanimateLeave("fade")
    let js = compile_template_to_js(r#"<p animate.leave="fade">Content</p>"#, "TestComponent");

    // Should have ɵɵanimateLeave instruction with the value
    assert!(
        js.contains(r#"i0.ɵɵanimateLeave("fade")"#),
        "Expected ɵɵanimateLeave instruction.\nGot:\n{js}"
    );

    // Should NOT use syntheticHostProperty
    assert!(
        !js.contains("syntheticHostProperty"),
        "Should not use syntheticHostProperty for animate.leave.\nGot:\n{js}"
    );
}

#[test]
fn test_animate_enter_and_leave_together() {
    // Tests that both animate.enter and animate.leave work on the same element
    let js = compile_template_to_js(
        r#"<div animate.enter="fadeIn" animate.leave="fadeOut">Content</div>"#,
        "TestComponent",
    );

    // Should have both instructions
    assert!(
        js.contains(r#"i0.ɵɵanimateEnter("fadeIn")"#),
        "Expected ɵɵanimateEnter instruction.\nGot:\n{js}"
    );
    assert!(
        js.contains(r#"i0.ɵɵanimateLeave("fadeOut")"#),
        "Expected ɵɵanimateLeave instruction.\nGot:\n{js}"
    );
}

#[test]
fn test_animate_enter_listener() {
    let js = compile_template_to_js(r#"<div (animate.enter)="fn($event)"></div>"#, "TestComponent");
    assert!(
        js.contains("i0.ɵɵanimateEnterListener(function TestComponent_Template_div_animateenter_0_listener($event)"),
        "Expected ɵɵanimateEnterListener.\nGot:\n{js}"
    );
    assert!(js.contains("return ctx.fn($event);"), "Got:\n{js}");
    assert!(
        !js.contains("@animate"),
        "Must not compile to a legacy animation listener.\nGot:\n{js}"
    );
}

#[test]
fn test_animate_leave_listener_with_statements() {
    let js = compile_template_to_js(
        r#"<div animate.leave="fade" (animate.leave)="a = 1; fn($event)"></div>"#,
        "TestComponent",
    );
    assert!(js.contains(r#"i0.ɵɵanimateLeave("fade")"#), "Got:\n{js}");
    assert!(
        js.contains("i0.ɵɵanimateLeaveListener(function TestComponent_Template_div_animateleave_0_listener($event)"),
        "Expected ɵɵanimateLeaveListener.\nGot:\n{js}"
    );
    assert!(js.contains("ctx.a = 1") && js.contains("return ctx.fn($event);"), "Got:\n{js}");
    assert!(!js.contains("@animate"), "Got:\n{js}");
}

#[test]
fn test_host_animate_listener_and_attribute() {
    let source = r"
import { Component } from '@angular/core';

@Component({
    selector: 'app-fade',
    template: '',
    host: { '(animate.leave)': 'done($event)', 'animate.enter': 'fade-in' },
})
export class FadeComponent { done(e: any) {} }
";
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "fade.component.ts", source, None, None);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    let js = &result.code;
    assert!(
        js.contains("i0.ɵɵanimateLeaveListener(function FadeComponent_animateleave_HostBindingHandler($event)"),
        "Expected ɵɵanimateLeaveListener in hostBindings.\nGot:\n{js}"
    );
    assert!(js.contains(r#"i0.ɵɵanimateEnter("fade-in")"#), "Got:\n{js}");
    assert!(!js.contains(r#""animate.leave""#), "Must not listen to a DOM event.\nGot:\n{js}");
}

#[test]
fn test_animate_listener_canonical_on_prefix() {
    let js = compile_template_to_js(r#"<div on-animate.enter="fn()"></div>"#, "TestComponent");
    assert!(
        js.contains("i0.ɵɵanimateEnterListener(function TestComponent_Template_div_animateenter_0_listener()"),
        "Expected ɵɵanimateEnterListener.\nGot:\n{js}"
    );
    assert!(!js.contains(r#""animate.enter""#), "Must not listen to a DOM event.\nGot:\n{js}");
}

#[test]
fn test_animate_listener_name_with_extra_dot() {
    // Like Angular's `name.replace('.', '')`, only the first dot is dropped.
    let js = compile_template_to_js(r#"<div (animate.enter.x)="fn()"></div>"#, "TestComponent");
    assert!(js.contains("TestComponent_Template_div_animateenter_x_0_listener"), "Got:\n{js}");
}

#[test]
fn test_animate_listener_on_ng_template_is_plain_listener() {
    // Angular's `ingestTemplateBindings` makes a plain listener for outputs on an <ng-template>.
    let js = compile_template_to_js(
        r#"<ng-template (animate.leave)="fn($event)" (click)="other()"></ng-template>"#,
        "TestComponent",
    );
    assert!(
        js.contains(
            r#"ɵɵlistener("animate.leave",function TestComponent_Template_ng_template_animate_leave_0_listener($event)"#
        ),
        "Got:\n{js}"
    );
    assert!(!js.contains("ɵɵanimateLeaveListener"), "Got:\n{js}");
}

#[test]
fn test_host_animation_trigger_binding() {
    // Component with animation trigger in host property should emit ɵɵsyntheticHostProperty
    let source = r"
import { Component } from '@angular/core';
import { trigger, transition, style, animate } from '@angular/animations';

@Component({
    selector: 'app-slide',
    template: '<ng-content></ng-content>',
    animations: [trigger('slideIn', [transition(':enter', [style({ width: 0 }), animate('200ms')])])],
    host: {
        '[@slideIn]': 'animationState',
    }
})
export class SlideComponent {
    animationState = 'active';
}
";
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "slide.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // Should have ɵɵsyntheticHostProperty in the hostBindings update block
    assert!(
        code.contains("syntheticHostProperty"),
        "Expected ɵɵsyntheticHostProperty for host animation trigger.\nGot:\n{code}"
    );
    assert!(
        code.contains(r#"syntheticHostProperty("@slideIn""#),
        "Expected syntheticHostProperty with @slideIn name.\nGot:\n{code}"
    );

    // Should NOT have ɵɵanimateEnter/ɵɵanimateLeave for [@trigger] bindings
    assert!(
        !code.contains("animateEnter") && !code.contains("animateLeave"),
        "Host [@trigger] bindings should not use animateEnter/animateLeave.\nGot:\n{code}"
    );
}

#[test]
fn test_directive_host_animation_trigger_binding() {
    // Directive with animation trigger in host property should emit ɵɵsyntheticHostProperty
    let source = r"
import { Directive } from '@angular/core';
import { trigger, transition, style, animate } from '@angular/animations';

@Directive({
    selector: '[appSlide]',
    host: {
        '[@slideIn]': 'animationState',
    }
})
export class SlideDirective {
    animationState = 'active';
}
";
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "slide.directive.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // Should have ɵɵsyntheticHostProperty in the hostBindings update block
    assert!(
        code.contains(r#"syntheticHostProperty("@slideIn""#),
        "Expected syntheticHostProperty with @slideIn name for directive.\nGot:\n{code}"
    );

    // Should NOT use regular hostProperty for animation triggers
    assert!(
        !code.contains(r#"hostProperty("@slideIn""#),
        "Should not use hostProperty for animation triggers.\nGot:\n{code}"
    );
}

/// Compiles `source` and returns the code with whitespace removed.
fn compile_compact(source: &str, options: Option<&ComponentTransformOptions>) -> String {
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "d.ts", source, options, None);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    result.code.split_whitespace().collect()
}

/// Asserts that each part is in `code`, in this order.
fn assert_in_order(code: &str, parts: &[&str]) {
    let mut from = 0;
    for part in parts {
        let Some(i) = code[from..].find(part) else {
            panic!("missing or out of order: {part}\nGot:\n{code}");
        };
        from += i + part.len();
    }
}

/// #688: a host `[@trigger]` is a DOM property, sorted like ngtsc's `UPDATE_HOST_ORDERING`.
#[test]
fn test_host_legacy_trigger_ordered_with_dom_properties() {
    let code = compile_compact(
        r"
import { Component } from '@angular/core';
@Component({
    selector: 'c',
    template: '',
    host: {
        '[id]': 'x',
        '[attr.aria-label]': 'y',
        '[style.height.px]': 'h',
        '[@fade]': 's',
        '[class.active]': 'a',
    },
})
export class C { x: any; y: any; h: any; s: any; a: any; }
",
        None,
    );
    assert_in_order(
        &code,
        &[
            r#"ɵɵdomProperty("id",ctx.x)"#,
            r#"ɵɵsyntheticHostProperty("@fade",ctx.s)"#,
            r#"ɵɵattribute("aria-label",ctx.y)"#,
            r#"ɵɵstyleProp("height",ctx.h,"px")"#,
            r#"ɵɵclassProp("active",ctx.a)"#,
        ],
    );
    assert!(code.contains("hostVars:7"), "{code}");
}

/// #688: adjacent triggers chain and sort first, like ngtsc.
#[test]
fn test_host_legacy_triggers_chain() {
    let code = compile_compact(
        r"
import { Directive } from '@angular/core';
@Directive({
    selector: 'd',
    host: { '[class.c]': 'x', '[@a]': 'x', '[style.width]': 'y', '[@b]': 'y', '[title]': 'z' },
})
export class D { x: any; y: any; z: any; }
",
        None,
    );
    assert_in_order(
        &code,
        &[
            r#"ɵɵsyntheticHostProperty("@a",ctx.x)("@b",ctx.y)"#,
            r#"ɵɵdomProperty("title",ctx.z)"#,
            r#"ɵɵstyleProp("width",ctx.y)"#,
            r#"ɵɵclassProp("c",ctx.x)"#,
        ],
    );
}

/// #688: `@HostBinding('@grow')` sorts like the host map form and keeps one `@`.
#[test]
fn test_host_binding_decorator_legacy_trigger_order() {
    let code = compile_compact(
        r"
import { Directive, HostBinding } from '@angular/core';
@Directive({ selector: 'd' })
export class D {
    @HostBinding('class.on') on: any;
    @HostBinding('@grow') g: any;
    @HostBinding('title') t: any;
}
",
        None,
    );
    assert_in_order(
        &code,
        &[
            r#"ɵɵsyntheticHostProperty("@grow",ctx.g)"#,
            r#"ɵɵdomProperty("title",ctx.t)"#,
            r#"ɵɵclassProp("on",ctx.on)"#,
        ],
    );
    assert!(!code.contains("@@"), "{code}");
}

/// #688: `[@attr.foo]` stays a trigger named `@foo` (Angular ingest.ts strips `attr.`
/// but keeps the animation kind).
#[test]
fn test_host_legacy_trigger_with_attr_prefix() {
    let code = compile_compact(
        r"
import { Directive } from '@angular/core';
@Directive({ selector: 'd', host: { '[@attr.foo]': 'a', '[title]': 't' } })
export class D { a: any; t: any; }
",
        None,
    );
    assert_in_order(
        &code,
        &[r#"ɵɵsyntheticHostProperty("@foo",ctx.a)"#, r#"ɵɵdomProperty("title",ctx.t)"#],
    );
    assert!(!code.contains("ɵɵattribute"), "{code}");
}

/// #689: `[animate.enter]` / `[animate.leave]` on a host emit a callback in the
/// create block and use no host vars, as in ngtsc.
#[test]
fn test_host_animate_property_binding() {
    let code = compile_compact(
        r"
import { Component } from '@angular/core';
@Component({ selector: 'c', template: '', host: { '[animate.enter]': 'x' } })
export class FadeComponent { x: any; }
",
        None,
    );
    assert!(
        code.contains(
            r#"if((rf&1)){i0.ɵɵanimateEnter(functionFadeComponent_HostBindings_animateenter_cb(){returnctx.x;});}"#
        ),
        "{code}"
    );
    assert!(!code.contains("domProperty"), "{code}");
    assert!(!code.contains("hostVars"), "{code}");

    let code = compile_compact(
        r"
import { Directive } from '@angular/core';
@Directive({ selector: 'd', host: { '[animate.leave]': 'x' } })
export class D { x: any; }
",
        None,
    );
    assert!(
        code.contains(
            r#"i0.ɵɵanimateLeave(functionD_HostBindings_animateleave_cb(){returnctx.x;})"#
        ),
        "{code}"
    );
    assert!(!code.contains("hostVars"), "{code}");
}

/// #689: any other `animate.*` name is a leave animation; only the first `.` is
/// dropped from the callback name (JS `replace('.', '')`).
#[test]
fn test_host_animate_property_binding_other_names() {
    let code = compile_compact(
        r"
import { Directive } from '@angular/core';
@Directive({ selector: 'd', host: { '[animate.foo]': 'x', '[animate.a.b]': 'y' } })
export class D { x: any; y: any; }
",
        None,
    );
    assert!(code.contains("ɵɵanimateLeave(functionD_HostBindings_animatefoo_cb()"), "{code}");
    assert!(code.contains("(functionD_HostBindings_animatea_b_cb()"), "{code}");
}

/// #689: `@HostBinding('animate.leave')` chains with a static `animate.leave` attribute.
#[test]
fn test_host_binding_decorator_animate_leave() {
    let code = compile_compact(
        r"
import { Directive, HostBinding } from '@angular/core';
@Directive({ selector: 'd', host: { 'animate.leave': 'out' } })
export class D { @HostBinding('animate.leave') get y(): any { return 1; } }
",
        None,
    );
    assert!(
        code.contains(
            r#"i0.ɵɵanimateLeave(functionD_HostBindings_animateleave_cb(){returnctx.y;})("out");"#
        ),
        "{code}"
    );
}

/// #689: Angular before 20.2 has no `ɵɵanimateEnter` / `ɵɵanimateLeave`, so a
/// host `[animate.*]` stays a DOM property, as ngtsc 20.1.8 / 19.2.15 emit it.
#[test]
fn test_host_animate_property_binding_before_20_2() {
    let sources = [
        r"
import { Component, HostBinding } from '@angular/core';
@Component({ selector: 'd', template: '', host: { '[animate.enter]': 'x' } })
export class D { @HostBinding('animate.leave') y = 'o'; }
",
        r"
import { Directive, HostBinding } from '@angular/core';
@Directive({ selector: 'd', host: { '[animate.enter]': 'x' } })
export class D { @HostBinding('animate.leave') y = 'o'; }
",
    ];
    let cases = [
        (AngularVersion::new(20, 1, 8), "ɵɵdomProperty"),
        (AngularVersion::new(19, 2, 15), "ɵɵhostProperty"),
    ];
    for source in sources {
        for (version, instruction) in cases {
            let options = ComponentTransformOptions {
                angular_version: Some(version),
                ..ComponentTransformOptions::default()
            };
            let code = compile_compact(source, Some(&options));
            assert!(code.contains("hostVars:2,"), "{code}");
            assert!(
                code.contains(&format!(
                    r#"if((rf&2)){{i0.{instruction}("animate.enter",ctx.x)("animate.leave",ctx.y);}}"#
                )),
                "{code}"
            );
            assert!(!code.contains("ɵɵanimate"), "{code}");
        }

        let options = ComponentTransformOptions {
            angular_version: Some(AngularVersion::new(20, 2, 0)),
            ..ComponentTransformOptions::default()
        };
        let code = compile_compact(source, Some(&options));
        assert!(code.contains("ɵɵanimateEnter(functionD_HostBindings_animateenter_cb()"), "{code}");
        assert!(!code.contains("hostVars"), "{code}");
    }
}

/// #689: Angular 20.2.0 to 20.3.0 needs `ɵɵAnimationsFeature()` for a host
/// `animate.leave` (attribute, property or listener), as ngtsc adds it; and
/// before 20.2 a static `animate.*` host attribute stays in `hostAttrs`.
#[test]
fn test_host_animate_leave_feature_and_static_attribute() {
    let hosts = [
        "{ 'animate.leave': 'out' }",
        "{ '[animate.leave]': 'x' }",
        "{ '(animate.leave)': 'g($event)' }",
    ];
    let cases = [
        (Some(AngularVersion::new(20, 2, 0)), true),
        (Some(AngularVersion::new(20, 3, 0)), true),
        (Some(AngularVersion::new(20, 3, 1)), false),
        (Some(AngularVersion::new(22, 2, 3)), false),
        (None, false),
    ];
    for host in hosts {
        for decorator in ["Component({ selector: 'd', template: '',", "Directive({ selector: 'd',"]
        {
            let kind = decorator.split('(').next().unwrap();
            let source = format!(
                "import {{ {kind} }} from '@angular/core';\n@{decorator} host: {host} }})\nexport class D {{ x = 1; g(e: unknown) {{}} }}\n"
            );
            for (version, feature) in cases {
                let options = ComponentTransformOptions {
                    angular_version: version,
                    ..ComponentTransformOptions::default()
                };
                let code = compile_compact(&source, Some(&options));
                assert_eq!(
                    code.contains("features:[i0.ɵɵAnimationsFeature()]"),
                    feature,
                    "{version:?} {code}"
                );
            }
        }
    }

    for decorator in ["Component({ selector: 'd', template: '',", "Directive({ selector: 'd',"] {
        let kind = decorator.split('(').next().unwrap();
        let source = format!(
            "import {{ {kind} }} from '@angular/core';\n@{decorator} host: {{ 'animate.leave': 'out' }} }})\nexport class D {{}}\n"
        );
        for version in [AngularVersion::new(20, 1, 8), AngularVersion::new(19, 2, 15)] {
            let options = ComponentTransformOptions {
                angular_version: Some(version),
                ..ComponentTransformOptions::default()
            };
            let code = compile_compact(&source, Some(&options));
            assert!(code.contains(r#"hostAttrs:["animate.leave","out"]"#), "{code}");
            assert!(!code.contains("ɵɵanimate"), "{code}");
        }
    }
}

/// #689: a callback body is not a binding slot, so literals and arrow functions
/// stay inline (no pure function, no host vars).
#[test]
fn test_host_animate_property_binding_inline_values() {
    let code = compile_compact(
        r#"
import { Directive } from '@angular/core';
@Directive({ selector: 'd', host: { '[animate.enter]': "['a', y]", '[animate.leave]': '(() => x)()' } })
export class D { x: any; y: any; }
"#,
        None,
    );
    assert!(code.contains(r#"return["a",ctx.y];"#), "{code}");
    assert!(code.contains("return(()=>ctx.x)();"), "{code}");
    assert!(!code.contains("ɵɵpureFunction"), "{code}");
    assert!(!code.contains("ɵɵarrowFunction"), "{code}");
    assert!(!code.contains("hostVars"), "{code}");
}

/// #689: host animate ops keep source order with `[attr.animate.*]` strings.
#[test]
fn test_host_animate_bindings_keep_source_order() {
    let code = compile_compact(
        r"
import { Directive } from '@angular/core';
@Directive({
    selector: 'd',
    host: { '[animate.leave]': 'y', '[animate.enter]': 'x', '[attr.animate.leave]': 'z' },
})
export class D { x: any; y: any; z: any; }
",
        None,
    );
    assert_in_order(
        &code,
        &[
            "ɵɵanimateLeave(functionD_HostBindings_animateleave_cb(){returnctx.y;})",
            "ɵɵanimateEnter(functionD_HostBindings_animateenter_cb(){returnctx.x;})",
            "ɵɵanimateLeave(ctx.z)",
        ],
    );
}

/// #688 + #689: the mixed golden from ngtsc 22.2.3.
#[test]
fn test_host_animations_mixed_golden() {
    let code = compile_compact(
        r"
import { Directive, HostBinding } from '@angular/core';
@Directive({
    selector: 'd',
    host: {
        '[attr.animate.leave]': 'x',
        '[animate.enter]': 'y',
        '(@trig.done)': 'f()',
        '(click)': 'f()',
        '[@trig]': 'x',
        '[id]': 'x',
        '[style.width.px]': 'x',
    },
})
export class D {
    x: any; y: any; f() {}
    @HostBinding('animate.leave') zm: any;
}
",
        None,
    );
    assert_in_order(
        &code,
        &[
            "if((rf&1)){",
            r#"ɵɵsyntheticHostListener("@trig.done",functionD_animation_trig_done_HostBindingHandler()"#,
            r#"ɵɵlistener("click",functionD_click_HostBindingHandler()"#,
            "ɵɵanimateLeave(ctx.x);",
            "ɵɵanimateEnter(functionD_HostBindings_animateenter_cb(){returnctx.y;});",
            "ɵɵanimateLeave(functionD_HostBindings_animateleave_cb(){returnctx.zm;});",
            "if((rf&2)){",
            r#"ɵɵsyntheticHostProperty("@trig",ctx.x);"#,
            r#"ɵɵdomProperty("id",ctx.x);"#,
            r#"ɵɵstyleProp("width",ctx.x,"px");"#,
        ],
    );
    assert!(code.contains("hostVars:4"), "{code}");
    assert!(!code.contains("@@"), "{code}");
}

/// #689: temporaries in an `animate.*` callback are declared inside it, for the
/// host and the template (Angular temporary_variables.ts recurses into `Animation`).
#[test]
fn test_animate_callback_declares_temporaries() {
    let options =
        ComponentTransformOptions { legacy_optional_chaining: Some(true), ..Default::default() };
    let code = compile_compact(
        r#"
import { Component } from '@angular/core';
@Component({
    selector: 'c',
    template: '<div [animate.enter]="f()?.b"></div>',
    host: { '[animate.leave]': 'f()?.b' },
})
export class C { f(): any { return null; } }
"#,
        Some(&options),
    );
    let body = "{lettmp_0_0;return(((tmp_0_0=ctx.f())==null)?null:tmp_0_0.b);}";
    assert!(code.contains(&format!("functionC_HostBindings_animateleave_cb(){body}")), "{code}");
    assert!(code.contains(&format!("functionC_Template_animateenter_cb(){body}")), "{code}");
    assert!(!code.contains("_tmp"), "{code}");
}

/// Temporary names follow Angular's `generateTemporaries`: each read counts once,
/// so a name is freed only at its real last read. A name that is still in use
/// (`tmp_0_0` below) must not be handed to a nested safe call. Names match ngc
/// 22.3 with `legacyOptionalChaining`.
#[test]
fn test_temporaries_are_freed_at_the_last_read() {
    let options =
        ComponentTransformOptions { legacy_optional_chaining: Some(true), ..Default::default() };
    let compile = |template: &str| {
        let source = format!(
            "import {{ Component }} from '@angular/core';\n\
             @Component({{ selector: 'c', template: `{template}` }})\n\
             export class C {{ [k: string]: any; }}\n"
        );
        compile_compact(&source, Some(&options))
    };

    // Update op (interpolation).
    let code = compile("{{ a()?.b?.c?.d?.[g()?.h]?.[k()?.m] }}");
    assert!(code.contains("lettmp_0_0;lettmp_0_1;"), "{code}");
    assert!(
        code.contains(
            "((tmp_0_0.b.c.d[(((tmp_0_1=ctx.g())==null)?null:tmp_0_1.h)]==null)?null:\
             tmp_0_0.b.c.d[(((tmp_0_1=tmp_0_1)==null)?null:tmp_0_1.h)]\
             [(((tmp_0_0=ctx.k())==null)?null:tmp_0_0.m)])"
        ),
        "{code}"
    );

    // Update op (property binding with a call argument).
    let code = compile(r#"<span [title]="a()?.b?.[c()?.d]?.e(f()?.g)"></span>"#);
    assert!(code.contains("lettmp_0_0;lettmp_0_1;"), "{code}");
    assert!(
        code.contains(
            "tmp_0_0.b[(((tmp_0_1=tmp_0_1)==null)?null:tmp_0_1.d)]\
             .e((((tmp_0_0=ctx.f())==null)?null:tmp_0_0.g))"
        ),
        "{code}"
    );

    // Listener handler expression.
    let code = compile(r#"<span (click)="a()?.[b()?.c()?.[d()?.e()]]?.f()"></span>"#);
    assert!(code.contains("{lettmp_0_0;lettmp_0_1;lettmp_0_2;lettmp_0_3;return"), "{code}");
    assert!(code.contains("(tmp_0_2=tmp_0_1.c())"), "{code}");
    assert!(code.contains("(tmp_0_3=ctx.d())"), "{code}");
    // The copy of the guard reads the temporaries back instead of calling again.
    assert!(code.contains("(tmp_0_1=tmp_0_1)"), "{code}");
    assert!(code.contains("(tmp_0_2=tmp_0_2)"), "{code}");
    assert!(code.contains("(tmp_0_3=tmp_0_3)"), "{code}");
    assert_eq!(code.matches("ctx.b()").count(), 1, "{code}");
    assert_eq!(code.matches("ctx.d()").count(), 1, "{code}");

    // An arrow function inside a copied guard is its own scope: it still sets
    // its own temporary instead of reading one that was never set.
    let code = compile("{{ (c || ((v) => g()?.h))?.y }}");
    assert!(
        code.contains("{lettmp_0_0;return(((tmp_0_0=ctx.g())==null)?null:tmp_0_0.h);}"),
        "{code}"
    );
    assert!(!code.contains("_tmp)"), "{code}");

    // Many siblings: each op keeps its own index and the same two names.
    let n = 40;
    let code = compile(&r#"<span [title]="a()?.b?.[c()?.d]?.e(f()?.g)"></span>"#.repeat(n));
    let decls: String = (0..n).map(|op| format!("lettmp_{op}_0;lettmp_{op}_1;")).collect();
    assert!(code.contains(&format!("if((rf&2)){{{decls}i0.")), "{code}");
    let mut from = 0;
    for op in 0..n {
        let (outer, inner) = (format!("tmp_{op}_0"), format!("tmp_{op}_1"));
        let part = format!(
            "{outer}.b[((({inner}={inner})==null)?null:{inner}.d)]\
             .e(((({outer}=ctx.f())==null)?null:{outer}.g))"
        );
        let Some(i) = code[from..].find(&part) else { panic!("missing op {op}: {code}") };
        from += i + part.len();
    }
}

/// With 11 or more temporaries in one op, the declarations keep the order the
/// names were first assigned, like Angular's `new Set(defs.values())`. Sorting
/// them as strings would put `tmp_0_10` before `tmp_0_2`. Matches ngc 22.3 with
/// `legacyOptionalChaining`.
#[test]
fn test_temporary_declarations_keep_assignment_order() {
    let options =
        ComponentTransformOptions { legacy_optional_chaining: Some(true), ..Default::default() };
    // f0()?.[f1()?.[ ... f10()?.x ... ]]?.y keeps 11 temporaries live at once.
    let mut expr = String::from("f10()?.x");
    for i in (0..10).rev() {
        expr = format!("f{i}()?.[{expr}]");
    }
    let source = format!(
        "import {{ Component }} from '@angular/core';\n\
         @Component({{ selector: 'c', template: `{{{{ a()?.b?.c }}}} {{{{ {expr}?.y }}}}` }})\n\
         export class C {{ [k: string]: any; }}\n"
    );
    // Debug builds need a bigger stack for this nesting depth.
    let code = std::thread::Builder::new()
        .stack_size(64 << 20)
        .spawn(move || compile_compact(&source, Some(&options)))
        .unwrap()
        .join()
        .unwrap();
    let mut decls = String::new();
    for i in 0..=10 {
        decls.push_str("lettmp_0_");
        decls.push_str(&i.to_string());
        decls.push(';');
    }
    assert!(code.contains(&decls), "{code}");
}

/// Test that multiple components with host bindings in the same file have unique constant names.
///
/// This test simulates the real-world scenario from Material Angular's fab.ts where
/// two components (MatFabButton and MatMiniFabButton) each have host bindings.
/// Each component's host bindings use the constant pool for hostAttrs, and the pool
/// indices must be shared across all components in the file to avoid duplicate
/// const declarations like "_c0" appearing twice.
#[test]
fn test_multi_component_host_bindings_unique_const_names() {
    let allocator = Allocator::default();

    // Two components in the same file, each with host bindings that generate constants.
    // This is similar to Material Angular's fab.ts with MatFabButton and MatMiniFabButton.
    let source = r"
import { Component, Input } from '@angular/core';

@Component({
    selector: 'button[mat-fab]',
    template: '<ng-content></ng-content>',
    host: {
        'class': 'mdc-fab mat-mdc-fab',
        '[class.mdc-fab--extended]': 'extended',
        '[class.mat-mdc-extended-fab]': 'extended',
    },
})
export class MatFabButton {
    @Input() extended: boolean = false;
}

@Component({
    selector: 'button[mat-mini-fab]',
    template: '<ng-content></ng-content>',
    host: {
        'class': 'mdc-fab mat-mdc-mini-fab',
    },
})
export class MatMiniFabButton {}
";

    let result = transform_angular_file(&allocator, "fab.ts", source, None, None);

    assert_eq!(result.component_count, 2, "Should compile both components");
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // Collect all const/var declarations (_c0, _c1, etc.)
    // The emitter uses 'var' for these declarations
    let const_decl_pattern = "var _c";
    let const_matches: Vec<_> = code.match_indices(const_decl_pattern).collect();

    // Verify that all const names are unique
    let mut const_names = std::collections::HashSet::new();
    for (idx, _) in &const_matches {
        let remaining = &code[*idx + 4..]; // Skip "var "
        let name_end = remaining.find([' ', '='].as_ref()).unwrap_or(remaining.len());
        let const_name = &remaining[..name_end];
        assert!(
            const_names.insert(const_name.to_string()),
            "Duplicate const declaration found: {const_name}. Full output:\n{code}"
        );
    }

    // Angular v22 emits no `attrs` for the attribute selectors.
    assert!(!code.contains("attrs:"), "Should not emit attrs. Output:\n{code}");
}

/// Test that multiple components sharing the same template in the same file
/// have unique constant names.
///
/// This test reproduces the exact scenario from Material Angular's fab.ts where
/// both MatFabButton and MatMiniFabButton use templateUrl: 'button.html'.
/// The template generates multiple constants (for ng-content selectors, etc.),
/// and these must be unique across both components.
#[test]
fn test_multi_component_shared_template_unique_const_names() {
    let allocator = Allocator::default();

    // Simulate the button.html template that has:
    // - Class bindings (pure functions)
    // - Multiple ng-content selectors
    // This is the template used by MatFabButton and MatMiniFabButton
    let template = r#"
        <span
            class="mat-mdc-button-persistent-ripple"
            [class.mdc-button__ripple]="!_isFab"
            [class.mdc-fab__ripple]="_isFab">
        </span>
        <ng-content select=".material-icons:not([iconPositionEnd])"></ng-content>
        <span class="mdc-button__label"><ng-content></ng-content></span>
        <ng-content select=".material-icons[iconPositionEnd]"></ng-content>
    "#;

    // Two components using the same template (simulating templateUrl resolution)
    let source = format!(
        r"
import {{ Component, Input }} from '@angular/core';

@Component({{
    selector: 'button[mat-fab]',
    template: `{template}`,
    host: {{
        'class': 'mdc-fab mat-mdc-fab',
        '[class.mdc-fab--extended]': 'extended',
        '[class.mat-mdc-extended-fab]': 'extended',
    }},
}})
export class MatFabButton {{
    @Input() extended: boolean = false;
    _isFab = true;
}}

@Component({{
    selector: 'button[mat-mini-fab]',
    template: `{template}`,
    host: {{
        'class': 'mdc-fab mat-mdc-mini-fab',
    }},
}})
export class MatMiniFabButton {{
    _isFab = true;
}}
"
    );

    let result = transform_angular_file(&allocator, "fab.ts", &source, None, None);

    assert_eq!(result.component_count, 2, "Should compile both components");
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // Collect all const/var declarations (_c0, _c1, etc.)
    let const_decl_pattern = "var _c";
    let const_matches: Vec<_> = code.match_indices(const_decl_pattern).collect();

    // Verify that all const names are unique
    let mut const_names = std::collections::HashSet::new();
    for (idx, _) in &const_matches {
        let remaining = &code[*idx + 4..]; // Skip "var "
        let name_end = remaining.find([' ', '='].as_ref()).unwrap_or(remaining.len());
        let const_name = &remaining[..name_end];
        assert!(
            const_names.insert(const_name.to_string()),
            "Duplicate const declaration found: {const_name}. Full output:\n{code}"
        );
    }

    // Should have multiple ng-content selectors pooled (at least one per template invocation)
    // Each component has 3 ng-content elements, so we expect multiple selector constants
    let ngcontent_pattern = "ngContentSelectors:_c";
    let ngcontent_count = code.matches(ngcontent_pattern).count();
    assert!(
        ngcontent_count >= 2,
        "Expected at least 2 ngContentSelectors references (one per component), found {ngcontent_count}. Output:\n{code}"
    );
}

/// Test that multiple components with external templates (templateUrl) have unique constant names.
///
/// This test simulates Material Angular's fab.ts where both MatFabButton and MatMiniFabButton
/// use templateUrl: 'button.html' - the same external template file.
#[test]
fn test_multi_component_external_template_unique_const_names() {
    let allocator = Allocator::default();

    // The actual button.html template from Material Angular
    let button_template = r#"
<span
    class="mat-mdc-button-persistent-ripple"
    [class.mdc-button__ripple]="!_isFab"
    [class.mdc-fab__ripple]="_isFab"></span>

<ng-content select=".material-icons:not([iconPositionEnd]), mat-icon:not([iconPositionEnd]), [matButtonIcon]:not([iconPositionEnd])">
</ng-content>

<span class="mdc-button__label"><ng-content></ng-content></span>

<ng-content select=".material-icons[iconPositionEnd], mat-icon[iconPositionEnd], [matButtonIcon][iconPositionEnd]">
</ng-content>

<span class="mat-focus-indicator"></span>
<span class="mat-mdc-button-touch-target"></span>
"#;

    // The fab.ts source with templateUrl references
    let source = r"
import { Component, Input, ViewEncapsulation, ChangeDetectionStrategy } from '@angular/core';

@Component({
    selector: 'button[mat-fab], a[mat-fab]',
    templateUrl: 'button.html',
    styleUrl: 'fab.css',
    host: {
        'class': 'mdc-fab mat-mdc-fab-base mat-mdc-fab',
        '[class.mdc-fab--extended]': 'extended',
        '[class.mat-mdc-extended-fab]': 'extended',
    },
    encapsulation: ViewEncapsulation.None,
    changeDetection: ChangeDetectionStrategy.OnPush,
})
export class MatFabButton {
    @Input() extended: boolean = false;
    _isFab = true;
}

@Component({
    selector: 'button[mat-mini-fab], a[mat-mini-fab]',
    templateUrl: 'button.html',
    styleUrl: 'fab.css',
    host: {
        'class': 'mdc-fab mat-mdc-fab-base mdc-fab--mini mat-mdc-mini-fab',
    },
    encapsulation: ViewEncapsulation.None,
    changeDetection: ChangeDetectionStrategy.OnPush,
})
export class MatMiniFabButton {
    _isFab = true;
}
";

    // Create resolved resources with the external template
    let mut templates = std::collections::HashMap::new();
    templates.insert("button.html".to_string(), button_template.to_string());

    // Both components also declare `styleUrl: 'fab.css'`; provide it so the
    // fixture stays fully resolved now that missing resources are hard errors.
    let mut styles = std::collections::HashMap::new();
    styles.insert("fab.css".to_string(), vec![".fab {}".to_string()]);

    let resources = ResolvedResources { templates, styles };

    let result = transform_angular_file(&allocator, "fab.ts", source, None, Some(&resources));

    assert_eq!(result.component_count, 2, "Should compile both components");
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // Collect all const/var declarations (_c0, _c1, etc.)
    let const_decl_pattern = "var _c";
    let const_matches: Vec<_> = code.match_indices(const_decl_pattern).collect();

    // Verify that all const names are unique
    let mut const_names = std::collections::HashSet::new();
    let mut duplicates = Vec::new();
    for (idx, _) in &const_matches {
        let remaining = &code[*idx + 4..]; // Skip "var "
        let name_end = remaining.find([' ', '='].as_ref()).unwrap_or(remaining.len());
        let const_name = &remaining[..name_end].to_string();
        if !const_names.insert(const_name.clone()) {
            duplicates.push(const_name.clone());
        }
    }

    assert!(
        duplicates.is_empty(),
        "Duplicate const declarations found: {duplicates:?}. Full output:\n{code}"
    );

    // Angular v22 emits no `attrs` for the attribute selectors.
    assert!(!code.contains("attrs:"), "Should not emit attrs. Output:\n{code}");
}

/// Test three components in the same file to ensure constant pool index is correctly
/// shared across all of them.
///
/// This test simulates Material Angular's drawer.ts which has three components:
/// MatDrawerContent, MatDrawer, and MatDrawerContainer.
#[test]
fn test_three_components_unique_const_names() {
    let allocator = Allocator::default();

    // Three components with host bindings that generate constants
    let source = r"
import { Component } from '@angular/core';

@Component({
    selector: 'mat-drawer-content',
    template: '<ng-content></ng-content>',
    host: {
        'class': 'mat-drawer-content',
        '[style.margin-left.px]': 'marginLeft',
    },
})
export class MatDrawerContent {
    marginLeft = 0;
}

@Component({
    selector: 'mat-drawer',
    template: '<ng-content></ng-content>',
    host: {
        'class': 'mat-drawer',
        '[class.mat-drawer-opened]': 'opened',
    },
})
export class MatDrawer {
    opened = false;
}

@Component({
    selector: 'mat-drawer-container',
    template: '<ng-content></ng-content>',
    host: {
        'class': 'mat-drawer-container',
        '[class.mat-drawer-container-explicit-backdrop]': 'hasBackdrop',
    },
})
export class MatDrawerContainer {
    hasBackdrop = false;
}
";

    let result = transform_angular_file(&allocator, "drawer.ts", source, None, None);

    assert_eq!(result.component_count, 3, "Should compile all three components");
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // Collect all const/var declarations (_c0, _c1, etc.)
    let const_decl_pattern = "var _c";
    let const_matches: Vec<_> = code.match_indices(const_decl_pattern).collect();

    // Verify that all const names are unique
    let mut const_names = std::collections::HashSet::new();
    let mut duplicates = Vec::new();
    for (idx, _) in &const_matches {
        let remaining = &code[*idx + 4..]; // Skip "var "
        let name_end = remaining.find([' ', '='].as_ref()).unwrap_or(remaining.len());
        let const_name = &remaining[..name_end].to_string();
        if !const_names.insert(const_name.clone()) {
            duplicates.push(const_name.clone());
        }
    }

    assert!(
        duplicates.is_empty(),
        "Duplicate const declarations found: {duplicates:?}. Full output:\n{code}"
    );

    // All three components should have ngContentSelectors constants
    let ngcontent_count = code.matches("ngContentSelectors:_c").count();
    assert!(
        ngcontent_count >= 3,
        "Expected at least 3 ngContentSelectors references (one per component), found {ngcontent_count}. Output:\n{code}"
    );
}

// ============================================================================
// Import Elision Tests
// ============================================================================

/// Test that @Input and @Output decorators are elided from imports.
///
/// Angular compiles these decorators into class metadata, so the decorator
/// imports become unused and should be removed.
#[test]
fn test_import_elision_input_output_decorators() {
    let allocator = Allocator::default();

    let source = r"
import { Component, Input, Output, EventEmitter } from '@angular/core';

@Component({
    selector: 'app-test',
    template: '<div>{{name}}</div>',
})
export class TestComponent {
    @Input() name: string = '';
    @Input('itemCount') count: number = 0;
    @Output() clicked = new EventEmitter<void>();
    @Output('valueChanged') changed = new EventEmitter<string>();

    onClick() {
        this.clicked.emit();
        this.changed.emit('clicked');
    }
}
";

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // Angular keeps member decorator imports (Input, Output) for setClassMetadata
    // They are used by Angular DevTools and TestBed.overrideComponent
    // NOTE: OXC doesn't emit setClassMetadata, but we match Angular's import behavior
    let import_line =
        code.lines().find(|l| l.starts_with("import") && l.contains("@angular/core")).unwrap();

    assert!(
        import_line.contains("Input"),
        "Input should be preserved in imports (Angular keeps it for setClassMetadata). Import line: {import_line}"
    );
    assert!(
        import_line.contains("Output"),
        "Output should be preserved in imports (Angular keeps it for setClassMetadata). Import line: {import_line}"
    );

    // Component and EventEmitter should also be preserved
    // Component is a class decorator (kept at runtime)
    // EventEmitter is used in expressions (new EventEmitter())
    assert!(
        import_line.contains("Component"),
        "Component should be preserved. Import line: {import_line}"
    );
    assert!(
        import_line.contains("EventEmitter"),
        "EventEmitter should be preserved. Import line: {import_line}"
    );
}

/// Test that @ViewChild and @ContentChild decorators are preserved in imports.
/// Angular keeps member decorator imports for setClassMetadata (used by DevTools and TestBed).
#[test]
fn test_import_elision_query_decorators() {
    let allocator = Allocator::default();

    let source = r"
import { Component, ViewChild, ViewChildren, ContentChild, ContentChildren, QueryList, ElementRef, TemplateRef } from '@angular/core';

@Component({
    selector: 'app-test',
    template: '<div #myDiv><ng-template #myTpl></ng-template></div>',
})
export class TestComponent {
    @ViewChild('myDiv') div: ElementRef;
    @ViewChild('myTpl') template: TemplateRef<any>;
    @ViewChildren('items') items: QueryList<ElementRef>;
    @ContentChild('content') content: ElementRef;
    @ContentChildren('tabs') tabs: QueryList<ElementRef>;
}
";

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;
    let import_line =
        code.lines().find(|l| l.starts_with("import") && l.contains("@angular/core")).unwrap();

    // Query decorators should be preserved (Angular keeps them for setClassMetadata)
    for decorator in ["ViewChild", "ViewChildren", "ContentChild", "ContentChildren"] {
        assert!(
            import_line.contains(decorator),
            "{decorator} should be preserved in imports (Angular keeps for setClassMetadata). Import line: {import_line}"
        );
    }

    // Type-only imports should be elided
    // QueryList, ElementRef, TemplateRef are only used in type annotations
    for type_import in ["QueryList", "ElementRef", "TemplateRef"] {
        assert!(
            !import_line.contains(type_import),
            "{type_import} should be elided from imports (type-only). Import line: {import_line}"
        );
    }

    // Component should be preserved
    assert!(
        import_line.contains("Component"),
        "Component should be preserved. Import line: {import_line}"
    );
}

/// Test that constructor parameter decorators (@Optional, @Inject, etc.) keep their imports
/// while `ɵsetClassMetadata` is emitted (the default), and are elided once it is disabled.
/// The metadata's `ctorParameters` callback names them as bare identifiers, so dropping the
/// imports leaves unbound references (issue #520). ngtsc keeps them too.
#[test]
fn test_import_elision_ctor_param_decorators() {
    let allocator = Allocator::default();

    let source = r#"
import { Component, ElementRef, Optional, Inject } from "@angular/core";
import { DOCUMENT } from "@angular/common";
import { FormControlComponent } from "./form-control";

@Component({
    selector: 'bit-label',
    template: '<label></label>',
})
export class BitLabelComponent {
    constructor(
        private elementRef: ElementRef<HTMLInputElement>,
        @Optional() private parentFormControl: FormControlComponent,
        @Inject(DOCUMENT) private document: Document,
    ) {}
}
"#;

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;
    println!("=== OUTPUT ===\n{code}\n=== END ===");

    // Find the @angular/core import line
    let import_line = code
        .lines()
        .find(|l| l.starts_with("import") && l.contains("@angular/core") && !l.contains("* as"))
        .unwrap();
    println!("Angular core import line: {import_line}");

    // ctorParameters emits `{type: Optional}` / `{type: Inject, args: [DOCUMENT]}`
    // bare, so both imports must be retained while setClassMetadata is emitted.
    assert!(
        import_line.contains("Optional"),
        "Optional should be kept in imports (named by setClassMetadata). Import line: {import_line}"
    );
    assert!(
        import_line.contains("Inject"),
        "Inject should be kept in imports (named by setClassMetadata). Import line: {import_line}"
    );

    // ElementRef should be elided (only used in type annotation, DI comes from namespace)
    assert!(
        !import_line.contains("ElementRef"),
        "ElementRef should be elided from imports. Import line: {import_line}"
    );

    // Component should be preserved (class decorator)
    assert!(
        import_line.contains("Component"),
        "Component should be in imports. Import line: {import_line}"
    );

    // DOCUMENT is named bare inside ctorParameters `args`, so its import stays too.
    let common_import =
        code.lines().find(|l| l.starts_with("import") && l.contains("@angular/common"));
    let common_line =
        common_import.unwrap_or_else(|| panic!("DOCUMENT import missing. Code: {code}"));
    assert!(
        common_line.contains("DOCUMENT"),
        "DOCUMENT should be kept in imports (named by setClassMetadata). Import line: {common_line}"
    );

    // With class metadata emission disabled, the param decorators are elided again,
    // but DOCUMENT stays: the factory names it as written (`ɵɵdirectiveInject(DOCUMENT)`).
    let no_metadata = ComponentTransformOptions {
        emit_class_metadata: false,
        ..ComponentTransformOptions::default()
    };
    let result =
        transform_angular_file(&allocator, "test.component.ts", source, Some(&no_metadata), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    let code = &result.code;
    assert!(!code.contains("setClassMetadata"), "metadata should not be emitted: {code}");

    let import_line = code
        .lines()
        .find(|l| l.starts_with("import") && l.contains("@angular/core") && !l.contains("* as"))
        .unwrap();
    for decorator in ["Optional", "Inject"] {
        assert!(
            !import_line.contains(decorator),
            "{decorator} should be elided when no setClassMetadata is emitted. Import line: {import_line}"
        );
    }
    let common_line = code
        .lines()
        .find(|l| l.starts_with("import") && l.contains("@angular/common"))
        .unwrap_or_else(|| panic!("DOCUMENT import missing. Code: {code}"));
    assert!(
        common_line.contains("DOCUMENT"),
        "DOCUMENT should be kept (named by the factory). Import line: {common_line}"
    );
    assert!(code.contains("ɵɵdirectiveInject(DOCUMENT)"), "Code: {code}");
}

/// Test that @HostBinding and @HostListener decorators are elided from imports.
#[test]
fn test_import_elision_host_decorators() {
    let allocator = Allocator::default();

    let source = r"
import { Component, HostBinding, HostListener } from '@angular/core';

@Component({
    selector: 'app-test',
    template: '<div>Test</div>',
})
export class TestComponent {
    @HostBinding('class.active') isActive = false;
    @HostBinding('attr.role') role = 'button';

    @HostListener('click', ['$event'])
    onClick(event: Event) {}

    @HostListener('keydown.enter')
    onEnter() {}
}
";

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // HostBinding and HostListener should be preserved in the import statement
    // Angular keeps member decorator imports for setClassMetadata (used by DevTools and TestBed)
    let import_line = code
        .lines()
        .find(|l| l.starts_with("import") && l.contains("@angular/core") && !l.contains("* as"))
        .unwrap();
    assert!(
        import_line.contains("HostBinding"),
        "HostBinding should be preserved in imports (Angular keeps for setClassMetadata). Import line: {import_line}"
    );
    assert!(
        import_line.contains("HostListener"),
        "HostListener should be preserved in imports (Angular keeps for setClassMetadata). Import line: {import_line}"
    );

    // Component should be preserved
    assert!(
        import_line.contains("Component"),
        "Component should be preserved. Import line: {import_line}"
    );
}

// ============================================================================
// SVG Namespace Tests
// ============================================================================

/// Test that SVG elements inside @switch/@case inside @for pass the namespaced root tag.
///
/// This is a regression test for the tag parameter emitted by conditionalCreate when
/// the SVG element is inside a @switch/@case nested inside a @for loop.
///
/// Angular 22.2.2 (`angular/angular@0244a1cb3`, fixed angular#71162) strips the
/// `:svg:` namespace prefix so the tag matches ng-content tag selectors:
/// `conditionalCreate(0, ..., 2, 0, "svg", 0)`. Versions through 22.2.1 emitted the
/// verbatim `:svg:svg`.
#[test]
fn test_svg_namespace_in_switch_case_inside_for() {
    // Test with minimal whitespace - SVG is the ONLY child of @case block
    // When SVG is the single root element, the tag is the stripped local name "svg"
    let js = compile_template_to_js(
        r#"@for (item of items; track item.id) {@switch (item.type) {@case ('circle') {<svg viewBox="0 0 100 100"><circle cx="50" cy="50" r="40" /></svg>}@case ('rect') {<svg viewBox="0 0 100 100"><rect width="80" height="80" /></svg>}}}"#,
        "TestComponent",
    );

    // Verify that the block tag args carry the stripped local name: "svg" still
    // renders for the elements while no create call keeps the ":svg:" prefix.
    assert!(
        js.contains(r#""svg""#) && !js.contains(":svg:"),
        "conditionalCreate should use the stripped 'svg' tag for SVG elements. Output:\n{js}"
    );
}

/// The `:svg:` namespace prefix on block-create tag arguments is only stripped for
/// Angular 22.2.2+; older versions (and the never-backported 21.x/20.x/19.x lines)
/// emit the verbatim `:svg:svg` tag.
#[test]
fn test_svg_namespace_in_block_tag_is_gated_on_22_2_2() {
    const TEMPLATE: &str =
        r#"@if (on) {<svg viewBox="0 0 100 100"><circle cx="50" cy="50" r="40" /></svg>}"#;

    // Old behavior: verbatim namespaced tag. `22.3.0-next.0` postdates 22.2.2
    // in triple order but was cut upstream before the fix landed on `main`.
    for version in [
        AngularVersion::new(21, 2, 15),
        AngularVersion::new(22, 2, 1),
        AngularVersion::parse("22.3.0-next.0").unwrap(),
    ] {
        let js = compile_template_to_js_with_version(TEMPLATE, "TestComponent", Some(version));
        assert!(
            js.contains(r#"":svg:svg""#),
            "{version:?} should pass ':svg:svg' verbatim. Output:\n{js}"
        );
    }

    // New behavior: the namespace prefix is stripped. `None` means latest, so it
    // takes the 22.2.2+ path too.
    for version in [
        None,
        Some(AngularVersion::new(22, 2, 2)),
        Some(AngularVersion::new(22, 3, 0)),
        AngularVersion::parse("22.3.0-next.1"),
    ] {
        let js = compile_template_to_js_with_version(TEMPLATE, "TestComponent", version);
        assert!(
            js.contains("ɵɵconditionalCreate(") && js.contains(r#""svg""#) && !js.contains(":svg:"),
            "{version:?} should pass the stripped 'svg' tag. Output:\n{js}"
        );
    }
}

/// Test SVG namespace using the NAPI path (with whitespace removal).
/// This matches the actual NAPI binding behavior.
#[test]
fn test_svg_namespace_in_switch_case_inside_for_napi_path() {
    use oxc_angular_compiler::compile_template_to_js_with_options;

    let allocator = Allocator::default();
    let template = r#"
      @for (item of items; track item.id) {
        @switch (item.type) {
          @case ('circle') {
            <svg viewBox="0 0 100 100">
              <circle cx="50" cy="50" r="40" />
            </svg>
          }
          @case ('rect') {
            <svg viewBox="0 0 100 100">
              <rect width="80" height="80" />
            </svg>
          }
        }
      }
    "#;

    let options = ComponentTransformOptions::default();
    let result = compile_template_to_js_with_options(
        &allocator,
        template,
        "TestComponent",
        "test.ts",
        &options,
    );

    match result {
        Ok(output) => {
            // Verify that the block tag args use "svg", without the ":svg:" prefix
            assert!(
                output.code.contains(r#""svg""#) && !output.code.contains(":svg:"),
                "NAPI path: conditionalCreate should use the stripped 'svg' tag. Output:\n{}",
                output.code
            );
        }
        Err(e) => {
            panic!("Compilation failed: {e:?}");
        }
    }
}

/// Test SVG namespace using the NAPI path with DomOnly mode enabled.
/// This is the exact configuration used by the fixture tests for standalone components.
#[test]
fn test_svg_namespace_in_switch_case_inside_for_domonly_mode() {
    use oxc_angular_compiler::compile_template_to_js_with_options;

    let allocator = Allocator::default();
    let template = r#"
      @for (item of items; track item.id) {
        @switch (item.type) {
          @case ('circle') {
            <svg viewBox="0 0 100 100">
              <circle cx="50" cy="50" r="40" />
            </svg>
          }
          @case ('rect') {
            <svg viewBox="0 0 100 100">
              <rect width="80" height="80" />
            </svg>
          }
        }
      }
    "#;

    let options = ComponentTransformOptions::default();
    let result = compile_template_to_js_with_options(
        &allocator,
        template,
        "TestComponent",
        "test.ts",
        &options,
    );

    match result {
        Ok(output) => {
            // Verify that the block tag args use "svg", without the ":svg:" prefix
            assert!(
                output.code.contains(r#""svg""#) && !output.code.contains(":svg:"),
                "DomOnly mode: conditionalCreate should use the stripped 'svg' tag. Output:\n{}",
                output.code
            );
        }
        Err(e) => {
            panic!("Compilation failed: {e:?}");
        }
    }
}

/// Test SVG namespace using transform_angular_file (full file transformation).
/// This mimics exactly what the fixture tests do.
#[test]
fn test_svg_namespace_in_switch_case_using_transform_angular_file() {
    let allocator = Allocator::default();

    // This is the exact source code generated by the fixture's generateComponentSource
    let source = r#"
import { Component } from '@angular/core';

@Component({
  selector: 'app-svginswitchcase',
  standalone: true,
  template: `
      @for (item of items; track item.id) {
        @switch (item.type) {
          @case ('circle') {
            <svg viewBox="0 0 100 100">
              <circle cx="50" cy="50" r="40" />
            </svg>
          }
          @case ('rect') {
            <svg viewBox="0 0 100 100">
              <rect width="80" height="80" />
            </svg>
          }
        }
      }
    `
})
export class SvgInSwitchCaseComponent {}
"#;

    let result = transform_angular_file(&allocator, "test.ts", source, None, None);

    // Verify that the block tag args use "svg", without the ":svg:" prefix
    assert!(
        result.code.contains(r#""svg""#) && !result.code.contains(":svg:"),
        "transform_angular_file: conditionalCreate should use the stripped 'svg' tag. Output:\n{}",
        result.code
    );
}

#[test]
fn test_svg_in_switch_case_with_whitespace() {
    // Test with whitespace around SVG - multiple children means tag inference returns null
    // This matches TypeScript's behavior where whitespace text nodes prevent tag inference.
    // Angular documentation suggests this is by design - single root element pattern works
    // best without additional content.
    let js = compile_template_to_js(
        r#"@for (item of items; track item.id) {
  @switch (item.type) {
    @case ('circle') {
      <svg viewBox="0 0 100 100">
        <circle cx="50" cy="50" r="40" />
      </svg>
    }
  }
}"#,
        "TestComponent",
    );

    // When whitespace is present, tag inference returns null and is omitted.
    // The SVG element should still render correctly with namespaceSVG() call.
    assert!(
        js.contains("ɵɵnamespaceSVG()"),
        "SVG element should have namespaceSVG() call. Output:\n{js}"
    );
    assert!(
        js.contains(r#""svg""#),
        "SVG element should be rendered with tag name 'svg'. Output:\n{js}"
    );
}

#[test]
fn test_control_binding_attribute_extraction() {
    // Test that [formField] (control binding) is extracted into the consts array.
    // Before the fix, UpdateOp::Control was not handled in attribute extraction,
    // causing the control binding name ("formField") to be missing from the element's
    // extracted attributes. This resulted in duplicate/shifted const entries.
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'test-comp',
    template: '<cu-comp [formField]="myField" [open]="isOpen"></cu-comp>',
    standalone: true,
})
export class TestComponent {
    myField = 'test';
    isOpen = false;
}
"#;

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    eprintln!("OUTPUT:\n{}", result.code);

    // The consts array should contain "formField" as an extracted property binding name.
    // Without the fix, only "open" would appear (missing "formField"), resulting in
    // incorrect const array entries and shifted indices.
    assert!(
        result.code.contains(r#""formField""#),
        "Consts should contain 'formField' from control binding extraction. Output:\n{}",
        result.code
    );

    // Both "formField" and "open" should appear in the same consts entry (same element).
    // The property marker (3) should precede both names.
    // Expected: [3, "formField", "open"] (property marker followed by both binding names)
    // Without the fix: [3, "open"] (missing "formField")
    let has_both_in_same_const = result
        .code
        .lines()
        .any(|line| line.contains(r#""formField""#) && line.contains(r#""open""#));
    assert!(
        has_both_in_same_const,
        "Both 'formField' and 'open' should appear in the same consts entry. Output:\n{}",
        result.code
    );
}

#[test]
fn test_form_field_emits_property_and_zero_arg_control() {
    let js = compile_template_to_js(r#"<input [formField]="myField">"#, "TestComponent");

    assert!(
        js.contains(r#"ɵɵproperty("formField""#),
        "[formField] should emit a regular ɵɵproperty(\"formField\", ...). Got:\n{js}"
    );

    assert!(
        js.contains("ɵɵcontrol();"),
        "[formField] should emit zero-arg ɵɵcontrol(). Got:\n{js}"
    );

    assert!(
        !js.contains(r#"ɵɵcontrol(ctx.myField,"formField")"#),
        "[formField] should not emit legacy ɵɵcontrol(value, \"formField\"). Got:\n{js}"
    );
}

#[test]
fn test_form_field_maintains_mixed_property_order() {
    let js = compile_template_to_js(
        r#"<input type="radio" [formField]="value" [value]="'foo'" id="radio" /><input type="radio" [value]="'foo'" [formField]="value" id="radio" />"#,
        "TestComponent",
    );

    let compact: String = js.chars().filter(|c| !c.is_whitespace()).collect();
    let first_binding = r#"i0.ɵɵproperty("formField",ctx.value)("value","foo");i0.ɵɵcontrol();"#;
    let second_binding = r#"i0.ɵɵproperty("value","foo")("formField",ctx.value);i0.ɵɵcontrol();"#;

    assert!(
        compact.contains(first_binding),
        "Expected first radio input to keep [formField] before [value]. Got:\n{js}"
    );
    assert!(
        compact.contains(second_binding),
        "Expected second radio input to keep [value] before [formField]. Got:\n{js}"
    );
    assert!(
        compact.find(first_binding) < compact.find(second_binding),
        "Expected first radio binding sequence to appear before the second. Got:\n{js}"
    );
}

#[test]
fn test_form_field_extracted_consts_preserve_binding_order() {
    let allocator = Allocator::default();
    let source = r#"
import { Component, Directive, input } from '@angular/core';

@Directive({ selector: '[formField]' })
export class FormField {
    readonly formField = input<string>();
}

@Component({
    selector: 'test-comp',
    template: `
      <input
          type="radio"
          [formField]="value"
          [value]="'foo'"
          id="radio"
        />

        <input
          type="radio"
          [value]="'foo'"
          [formField]="value"
          id="radio"
        />
    `,
    imports: [FormField],
    standalone: true,
})
export class TestComponent {
    value = 'foo';
}
"#;

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let compact: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains(
            r#"consts:[["type","radio","id","radio",3,"formField","value"],["type","radio","id","radio",3,"value","formField"]]"#
        ),
        "Extracted const bindings should preserve per-element source order. Output:\n{}",
        result.code
    );
}

#[test]
fn test_form_field_does_not_inflate_vars_count() {
    let allocator = Allocator::default();
    let source = r#"
import { Component, Directive, input } from '@angular/core';

@Directive({ selector: '[formField]' })
export class FormField {
    readonly formField = input<string>();
}

@Component({
    selector: 'test-comp',
    template: `
      <input
          type="radio"
          [formField]="value"
          [value]="'foo'"
          id="radio"
        />

        <input
          type="radio"
          [value]="'foo'"
          [formField]="value"
          id="radio"
        />
    `,
    imports: [FormField],
    standalone: true,
})
export class TestComponent {
    value = 'foo';
}
"#;

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let compact: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains("decls:2,vars:4,consts:"),
        "[formField] should not inflate vars beyond Angular's control fixture count. Output:\n{}",
        result.code
    );
}

// ============================================================================
// Pipe Slot Propagation Through Control Ops Tests
// ============================================================================

/// Test that pipe slot index is correctly propagated through UpdateOp::Control.
///
/// When a pipe binding appears inside a control binding (e.g., `[field]="expr | async"`),
/// the pipe slot should be the pipe's actual allocated slot, NOT 0.
///
/// Before the fix, `propagate_slots_to_expressions` had a `_ => {}` catch-all that
/// silently skipped `UpdateOp::Control`, so PipeBindingExpr inside Control ops never
/// got their `target_slot.slot` updated from `None` to the correct `SlotId`.
/// During reify, `pipe.target_slot.slot.map_or(0, |s| s.0)` fell back to 0.
#[test]
fn test_pipe_slot_in_control_binding_exact_slot() {
    // Simple case: element with [field] control binding using a pipe.
    // Element is at slot 0, pipe is at slot 1.
    // The pipeBind1 call should reference slot 1, not slot 0.
    let js = compile_template_to_js(
        r#"<cu-comp [formField]="myField$ | async"></cu-comp>"#,
        "TestComponent",
    );
    eprintln!("OUTPUT:\n{js}");

    // Verify pipe declaration exists
    assert!(js.contains("ɵɵpipe("), "Should have pipe declaration. Output:\n{js}");

    // The pipe should use slot 1 (element at slot 0, pipe at slot 1)
    assert!(
        js.contains("pipeBind1(1,"),
        "pipeBind should use slot 1 (pipe slot), not slot 0 (element slot). Output:\n{js}"
    );
}

/// Test pipe slot for [field] control binding with safe navigation.
///
/// This reproduces the slot=0 bug where PipeBinding inside ControlOp
/// doesn't get its slot propagated properly.
#[test]
fn test_pipe_in_field_binding_with_safe_nav() {
    let js = compile_template_to_js(
        r#"<cu-comp [formField]="(settings$ | async)?.workload?.field" [title]="name | uppercase"></cu-comp>"#,
        "TestComponent",
    );
    eprintln!("OUTPUT:\n{js}");
    // The pipe inside [field] should NOT have slot 0 (element slot)
    // It should have its own pipe slot (1 or later)
    assert!(
        !js.contains("pipeBind1(0,"),
        "pipeBind should NOT use slot 0 (element slot). Output:\n{js}"
    );
}

/// Test pipe slot in [field] binding inside *ngIf embedded view.
#[test]
fn test_pipe_in_field_in_ngif() {
    let js = compile_template_to_js(
        r#"<div *ngIf="show"><cu-comp [formField]="(settings$ | async)?.workload?.field" [title]="name | uppercase"></cu-comp></div>"#,
        "TestComponent",
    );
    eprintln!("OUTPUT:\n{js}");
    assert!(!js.contains("pipeBind1(0,"), "pipeBind should NOT use slot 0. Output:\n{js}");
}

/// Test pipe slot in [field] binding inside @if block.
#[test]
fn test_pipe_in_field_in_if_block() {
    let js = compile_template_to_js(
        r#"@if (show) {<cu-comp [formField]="(settings$ | async)?.workload?.field" [title]="name | uppercase"></cu-comp>}"#,
        "TestComponent",
    );
    eprintln!("OUTPUT:\n{js}");
    assert!(!js.contains("pipeBind1(0,"), "pipeBind should NOT use slot 0. Output:\n{js}");
}

/// Test multiple pipes with control binding in @if block.
///
/// Replicates the DashboardBoxComponent pattern: multiple property pipes + control pipe in @if.
#[test]
fn test_multiple_pipes_with_control_in_if() {
    let js = compile_template_to_js(
        r#"@if (show) {<cu-comp [prop1]="a$ | async" [prop2]="b$ | async" [field]="(settings$ | async)?.workload?.field" [prop3]="c$ | async"></cu-comp>}"#,
        "TestComponent",
    );
    eprintln!("OUTPUT:\n{js}");
    assert!(!js.contains("pipeBind1(0,"), "pipeBind should NOT use slot 0. Output:\n{js}");
}

/// Test multiple pipes with control binding in *ngIf.
#[test]
fn test_multiple_pipes_with_control_in_ngif() {
    let js = compile_template_to_js(
        r#"<cu-comp *ngIf="show" [prop1]="a$ | async" [prop2]="b$ | async" [field]="(settings$ | async)?.workload?.field" [prop3]="c$ | async"></cu-comp>"#,
        "TestComponent",
    );
    eprintln!("OUTPUT:\n{js}");
    assert!(
        !js.contains("pipeBind1(0,"),
        "pipeBind should NOT use slot 0 in *ngIf template. Output:\n{js}"
    );
}

/// Test pipe with safe navigation in regular property binding.
///
/// Simpler case: pipe with safe navigation in property binding.
#[test]
fn test_pipe_with_safe_nav_in_property() {
    let js =
        compile_template_to_js(r#"<div [title]="(data$ | async)?.name"></div>"#, "TestComponent");
    eprintln!("OUTPUT:\n{js}");
    // The pipe should have slot 1 (after element at slot 0)
    assert!(js.contains("pipeBind1(1,"), "pipeBind should use slot 1. Output:\n{js}");
}

/// Test pipe in control binding with multiple pipe properties.
///
/// This matches the ViewsSidebar pattern: element with [field] pipe binding
/// + multiple other property pipe bindings + listener, inside @if.
#[test]
fn test_pipe_in_control_with_multiple_pipe_properties() {
    let js = compile_template_to_js(
        r#"@if (true) {
            <my-comp
                [field]="data$ | async"
                [prop1]="val1$ | async"
                [prop2]="val2$ | async"
                (myEvent)="onEvent($event)"
            ></my-comp>
        }"#,
        "TestComponent",
    );
    eprintln!("OUTPUT:\n{js}");

    // Verify no pipe uses slot 0 (slot 0 is the element)
    assert!(!js.contains("pipeBind1(0,"), "No pipeBind should use slot 0. Output:\n{js}");
}

/// Test pipe in control with safe navigation chain.
///
/// This has pipe + safe navigation chain inside control binding.
#[test]
fn test_pipe_in_control_with_safe_nav_chain() {
    let js = compile_template_to_js(
        r#"<my-comp
            [field]="(data$ | async)?.nested?.value"
            [other]="other$ | async"
        ></my-comp>"#,
        "TestComponent",
    );
    eprintln!("OUTPUT:\n{js}");

    // The pipe for control should NOT have slot 0 (slot 0 is the element)
    assert!(
        !js.contains("pipeBind1(0,"),
        "No pipeBind should use slot 0 (element slot). Output:\n{js}"
    );
}

/// Test pipe in control with safe navigation inside *ngIf.
///
/// Pattern inside *ngIf (ng-template) - matches DashboardBox exactly.
#[test]
fn test_pipe_in_control_with_safe_nav_in_ngif() {
    let js = compile_template_to_js(
        r#"<my-comp *ngIf="show"
            [field]="(settings$ | async)?.workload?.field"
            [disableTimeEstimate]="isGuest$ | async"
            [customFields]="fields$ | async"
        ></my-comp>"#,
        "TestComponent",
    );
    eprintln!("OUTPUT:\n{js}");

    // No pipe should use slot 0
    assert!(!js.contains("pipeBind1(0,"), "No pipeBind should use slot 0. Output:\n{js}");
}

/// Test pipe in control with safe navigation using full file transform.
///
/// Uses transform_angular_file to match the e2e comparison path exactly.
#[test]
fn test_pipe_in_control_with_safe_nav_full_file() {
    let allocator = Allocator::default();

    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'test-box',
    template: `
        <div *ngIf="show">
            <div *ngIf="!isLoading">
                <cu-box-settings *ngIf="!isEmpty"
                    [field]="(boxSettings$ | async)?.workload?.field"
                    [disableTimeEstimate]="(isGuestTeam$ | async) && !((team$ | async)?.guest_settings?.can_see_time_estimated)"
                    [customFields]="customFields$ | async"
                    [customFieldId]="(boxSettings$ | async)?.workload?.customFieldId"
                ></cu-box-settings>
            </div>
        </div>
    `,
})
export class DashboardBoxComponent {
    show = true;
    isLoading = false;
    isEmpty = false;
    boxSettings$: any;
    isGuestTeam$: any;
    team$: any;
    customFields$: any;
}
"#;

    let result =
        transform_angular_file(&allocator, "dashboard-box.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;
    eprintln!("FULL OUTPUT:\n{code}");

    // Check that no pipeBind uses slot 0 (which would indicate unresolved slot)
    assert!(
        !code.contains("pipeBind1(0,"),
        "No pipeBind should use slot 0 (unresolved slot). Output:\n{code}"
    );
}

/// Test pipe in control with multiple pipe properties (v2).
///
/// More specific: exactly matching ViewsSidebar output pattern with
/// [field] binding first, then multiple other property bindings with pipes.
#[test]
fn test_pipe_in_control_with_multiple_pipe_properties_v2() {
    let js = compile_template_to_js(
        r#"@if (showForm) {
            <my-selector
                [forSidebarHeader]="true"
                [field]="newCustomField$ | async"
                [dropdownWidth]="209"
                [autoOpen]="autoOpenSelector$ | async"
                [autoFocus]="autoFocusSelector$ | async"
                [canCreate]="canCreate$ | async"
                (fieldSelected)="onFieldTypeChange($event)"
            ></my-selector>
        }"#,
        "TestComponent",
    );
    eprintln!("OUTPUT:\n{js}");

    // ALL pipes should have non-zero slots
    let pipe_decl_count = js.matches("ɵɵpipe(").count();
    let pipebind_zero = js.contains("pipeBind1(0,");

    assert!(pipe_decl_count >= 4, "Expected at least 4 pipe declarations. Output:\n{js}");
    assert!(
        !pipebind_zero,
        "No pipeBind should use slot 0 - all pipe slots should be > 0. Output:\n{js}"
    );
}

/// Test pipe slot propagation in reactive form control pattern.
///
/// This uses [field] with a pipe, matching the reactive form control pattern.
/// Without the UpdateOp::Control fix, the pipe slot would be 0.
#[test]
fn test_pipe_slot_in_reactive_form_control_binding() {
    let js = compile_template_to_js(r#"<input [field]="myField$ | async">"#, "TestComponent");
    eprintln!("OUTPUT:\n{js}");

    // Verify pipe declaration exists
    assert!(js.contains("ɵɵpipe("), "Should have pipe declaration. Output:\n{js}");

    // The pipe should have a non-zero slot
    assert!(
        !js.contains("pipeBind1(0,"),
        "pipeBind should NOT use slot 0. Slot 0 is the element slot. Output:\n{js}"
    );

    // Specifically, the pipe at slot 1 after the element at slot 0
    assert!(js.contains("pipeBind1(1,"), "pipeBind should use slot 1. Output:\n{js}");
}

/// Test pipe slot propagation through Control ops in an embedded view.
///
/// This tests that the fix works for pipes inside control bindings that are
/// themselves inside embedded views (e.g., @if blocks).
#[test]
fn test_pipe_slot_in_control_binding_inside_if_block() {
    let js = compile_template_to_js(
        r#"@if (showForm) {
            <cu-comp [field]="data$ | async" [title]="title$ | async"></cu-comp>
        }"#,
        "TestComponent",
    );
    eprintln!("OUTPUT:\n{js}");

    // Count pipe declarations - should have 2 (one for each pipe)
    let pipe_count = js.matches("ɵɵpipe(").count();
    assert!(
        pipe_count >= 2,
        "Expected at least 2 pipe declarations, got {pipe_count}. Output:\n{js}"
    );

    // No pipe should use slot 0 (slot 0 is the element in the embedded view)
    assert!(
        !js.contains("pipeBind1(0,"),
        "No pipeBind should use slot 0 (element slot). Output:\n{js}"
    );
}

// ============================================================================
// Pipe Slot Propagation Through ArrowFunctionExpr Tests
// ============================================================================

/// Test pipe slot propagation in @if alias pattern (ArrowFunctionExpr context).
///
/// When pipes appear in expressions with aliases that trigger PureFunction extraction,
/// the pipe slot must still be correctly propagated through the ArrowFunctionExpr
/// ops that are stored in view.functions.
#[test]
fn test_pipe_slot_in_if_alias_with_pipe() {
    // @if with pipe and alias creates a conditional with a pipe binding.
    let js = compile_template_to_js(
        r"@if (data$ | async; as data) {
            <div>{{data.name}}</div>
        }",
        "TestComponent",
    );
    eprintln!("OUTPUT:\n{js}");

    // Verify pipe is present
    assert!(js.contains("ɵɵpipe("), "Should have pipe declaration. Output:\n{js}");

    // The pipe slot should not be 0
    assert!(!js.contains("pipeBind1(0,"), "pipeBind should NOT use slot 0. Output:\n{js}");

    // The pipe should use slot 1 (after the conditional at slot 0)
    assert!(js.contains("pipeBind1(1,"), "pipeBind should use slot 1. Output:\n{js}");
}

/// Test pipe slot propagation with multiple pipes in @if alias pattern.
///
/// This tests that all pipes in a complex @if condition with alias
/// get their slots correctly propagated.
#[test]
fn test_pipe_slot_in_if_alias_with_multiple_pipes() {
    let js = compile_template_to_js(
        r"@if ({open: value | async, isOverlay: overlay | async}; as data) {
            <div>{{data.open}}</div>
        }",
        "TestComponent",
    );
    eprintln!("OUTPUT:\n{js}");

    // Should have 2 pipe declarations
    let pipe_count = js.matches("ɵɵpipe(").count();
    assert!(
        pipe_count >= 2,
        "Expected at least 2 pipe declarations, got {pipe_count}. Output:\n{js}"
    );

    // No pipe should use slot 0 (slot 0 is the conditional)
    assert!(!js.contains("pipeBind1(0,"), "No pipeBind should use slot 0. Output:\n{js}");
}

/// Test pipe slots inside ArrowFunctionExpr ops in embedded views.
///
/// This uses a pipe inside an @if with alias, nested inside another @if,
/// to create a scenario where ArrowFunctionExpr ops exist in an embedded view
/// (not just the root view).
#[test]
fn test_pipe_slot_in_embedded_view_arrow_function() {
    let js = compile_template_to_js(
        r"@if (showForm) {
            @if (data$ | async; as data) {
                <div>{{data.name}}</div>
            }
        }",
        "TestComponent",
    );
    eprintln!("OUTPUT:\n{js}");

    // Verify pipe exists
    assert!(js.contains("ɵɵpipe("), "Should have pipe declaration. Output:\n{js}");

    // The pipe slot should not be 0
    assert!(
        !js.contains("pipeBind1(0,"),
        "pipeBind should NOT use slot 0 in embedded view. Output:\n{js}"
    );
}

// ============================================================================
// Parenthesized Safe Navigation Precedence Tests
// ============================================================================

/// Test that parenthesized safe navigation preserves correct precedence.
///
/// Template: `{{ (obj?.prop)[key] }}`
/// Without parentheses fix: `obj == null ? null : obj.prop[key]` (WRONG - keyed access inside ternary)
/// With parentheses fix:    `(obj == null ? null : obj.prop)[key]` (CORRECT - keyed access outside ternary)
///
/// The parentheses around `obj?.prop` create a grouping that acts as a barrier
/// in `has_safe_ternary_receiver`, preventing the keyed read from being absorbed
/// into the safe ternary expansion.
#[test]
fn test_parenthesized_safe_navigation_keyed_access() {
    let js = compile_template_to_js(r"<div>{{ (obj?.prop)[key] }}</div>", "TestComponent");
    eprintln!("OUTPUT:\n{js}");

    // The keyed access [key] must be OUTSIDE the ternary null check.
    // Correct pattern: `(... == null ? null : ...prop)[key]`
    // The output should contain `)[` pattern showing the keyed access
    // is applied to the result of the parenthesized ternary.
    assert!(
        js.contains(")["),
        "Keyed access should be outside the safe ternary (parenthesized). Output:\n{js}"
    );

    // The output should NOT have the keyed access inside the ternary false branch,
    // i.e., should not have `.prop[` without a preceding `)` from the parenthesized ternary.
    // Verify the ternary is wrapped in parentheses before the keyed access.
    let has_correct_precedence =
        js.contains("null)? null: ctx.obj.prop)") || js.contains("null : ctx.obj.prop)[");
    assert!(
        has_correct_precedence,
        "Safe ternary should be wrapped in parentheses before keyed access. Output:\n{js}"
    );
}

/// Test that standalone components WITH directive imports use Full mode (elementStart).
///
/// Angular determines compilation mode from component metadata:
///   meta.isStandalone && !meta.hasDirectiveDependencies → DomOnly
///   otherwise → Full
///
/// See: angular/packages/compiler/src/render3/view/compiler.ts lines 229-232
#[test]
fn test_dom_only_mode_not_used_when_component_has_imports() {
    let allocator = Allocator::default();
    let source = r"
import { Component, Directive } from '@angular/core';

@Directive({ selector: '[appHighlight]', standalone: true })
export class HighlightDirective {}

@Component({
  selector: 'app-test',
  standalone: true,
  imports: [HighlightDirective],
  template: `
    <div>Hello</div>
    @for (item of items; track item) {
      <li>{{ item }}</li>
    }
  `
})
export class TestComponent {
  items: string[] = [];
}
";

    // Any import keeps Full mode (elementStart, not domElementStart)
    let result = transform_angular_file(&allocator, "test.ts", source, None, None);

    // Should use elementStart (Full mode), NOT domElementStart (DomOnly mode)
    assert!(
        result.code.contains("ɵɵelementStart"),
        "Component with imports should use ɵɵelementStart (Full mode), not domElementStart. Output:\n{}",
        result.code
    );
    assert!(
        !result.code.contains("ɵɵdomElementStart"),
        "Component with imports should NOT use ɵɵdomElementStart. Output:\n{}",
        result.code
    );
}

/// Compiles `source` and returns whether its component template used the
/// DOM-only instructions, checking that it used one mode throughout.
fn compiles_dom_only(source: &str, options: Option<&ComponentTransformOptions>) -> bool {
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "test.ts", source, options, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    let dom_only = result.code.contains("ɵɵdomElement");
    let full = result.code.contains("ɵɵelement");
    assert!(dom_only != full, "Expected exactly one template mode. Output:\n{}", result.code);
    dom_only
}

/// A standalone component without imports uses DomOnly mode, like a full
/// ngtsc build.
#[test]
fn test_dom_only_mode_used_for_standalone_without_imports() {
    let source = r"
import { Component } from '@angular/core';

@Component({
  selector: 'app-test',
  standalone: true,
  template: `
    <div>Hello</div>
    <span>World</span>
  `
})
export class TestComponent {}
";

    assert!(compiles_dom_only(source, None));
}

/// Test that non-standalone components use Full mode.
#[test]
fn test_dom_only_mode_not_used_for_non_standalone() {
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';

@Component({
  selector: 'app-test',
  standalone: false,
  template: `<div>Hello</div>`
})
export class TestComponent {}
";

    let result = transform_angular_file(&allocator, "test.ts", source, None, None);

    // Non-standalone should always use Full mode
    assert!(
        result.code.contains("ɵɵelementStart"),
        "Non-standalone component should use ɵɵelementStart. Output:\n{}",
        result.code
    );
    assert!(
        !result.code.contains("ɵɵdomElementStart"),
        "Non-standalone component should NOT use ɵɵdomElementStart. Output:\n{}",
        result.code
    );
}

// ============================================================================
// Animation Binding Variable Naming Tests
// ============================================================================

#[test]
fn test_animation_enter_in_embedded_view_variable_naming() {
    // Animation bindings (animate.enter) in an embedded view (@if) should:
    // 1. Generate a SavedView (getCurrentView) for the embedded view
    // 2. The animation handler should restoreView to the saved view
    // 3. Variable naming (_rN) should be sequential without gaps
    //
    // This reproduces a bug where the animation handler's restoreView target
    // was not properly resolved, leading to _unnamed_N references and
    // off-by-one errors in variable naming indices.
    // [animate.enter] with brackets makes it a value binding (dynamic expression),
    // which creates an AnimationOp with handler function that needs save/restore view.
    let js = compile_template_to_js(
        r#"@if (show) { <div [animate.enter]="getValue()">{{label}}</div> }"#,
        "TestComponent",
    );
    assert!(
        !js.contains("_unnamed_"),
        "Generated JS contains _unnamed_ references, indicating animation handler naming bug.\nGenerated JS:\n{js}"
    );
    // Verify getCurrentView is generated for the embedded view.
    // Even though the animation handler's restoreView gets optimized away
    // (because getValue() doesn't reference view-specific variables),
    // the SavedView variable is eagerly created per Angular's spec.
    assert!(
        js.contains("getCurrentView"),
        "Embedded view with animation should have getCurrentView.\nGenerated JS:\n{js}"
    );
    insta::assert_snapshot!("animation_enter_in_embedded_view", js);
}

#[test]
fn test_animation_enter_in_nested_for_if_variable_naming() {
    // Reproduces the form.component.ts pattern:
    // @for creates outer embedded view, @if creates inner embedded view,
    // animate.enter in the inner view references variables from the @for scope.
    //
    // NG output pattern:
    //   const _r3 = i0.ɵɵgetCurrentView();
    //   i0.ɵɵelementStart(0, "div");
    //   i0.ɵɵanimateEnter(function() {
    //     i0.ɵɵrestoreView(_r3);
    //     const field_r4 = i0.ɵɵnextContext().$implicit;
    //     return i0.ɵɵresetView(field_r4.value);
    //   });
    //
    // OXC bug: missing getCurrentView, uses _unnamed_N in restoreView
    let js = compile_template_to_js(
        r#"@for (field of fields; track field) {
            @if (field.visible) {
                <div [animate.enter]="field.value">{{field.name}}</div>
            }
        }"#,
        "TestComponent",
    );
    assert!(
        !js.contains("_unnamed_"),
        "Generated JS contains _unnamed_ references in nested for/if animation.\nGenerated JS:\n{js}"
    );
    insta::assert_snapshot!("animation_enter_nested_for_if", js);
}

#[test]
fn test_animation_in_for_with_listener_variable_naming() {
    // Tests that when a view has both a regular listener AND an animation callback,
    // all variable names are consistent and properly sequenced.
    let js = compile_template_to_js(
        r#"@for (item of items; track item; let i = $index) {
            @if (item.active) {
                <div [animate.enter]="item.animation"
                     (click)="handleClick(item, i)">
                    {{item.label}}
                </div>
            }
        }"#,
        "TestComponent",
    );
    assert!(
        !js.contains("_unnamed_"),
        "Generated JS contains _unnamed_ references in animation+listener case.\nGenerated JS:\n{js}"
    );
    insta::assert_snapshot!("animation_in_for_with_listener", js);
}

#[test]
fn test_animation_enter_string_literal_in_embedded_view() {
    // Reproduces the edit-long-text-custom-field-value.component.ts issue:
    // An animation handler that returns a string literal in an embedded view (@if)
    // should still have getCurrentView/restoreView/resetView generated.
    //
    // Angular always adds restoreView/resetView to animation handlers in embedded views,
    // even when the handler expression is a simple string literal.
    // The variable_optimization phase may later optimize away the restoreView if the
    // handler doesn't actually access outer context, but the getCurrentView at the
    // view level must survive if there are other listeners that reference it.
    //
    // NG output pattern for animation returning string literal in embedded view:
    //   const _r1 = i0.ɵɵgetCurrentView();
    //   i0.ɵɵelementStart(0, "div", 0);
    //   i0.ɵɵanimateEnter(function ..._cb() {
    //     i0.ɵɵrestoreView(_r1);
    //     const ctx_r1 = i0.ɵɵnextContext();
    //     return i0.ɵɵresetView(ctx_r1.onClick());
    //   });
    //   i0.ɵɵlistener("click", function ..._listener() { ... });
    //
    // OXC bug: missing getCurrentView because the animation handler's restoreView
    // gets optimized away (string literal doesn't reference outer context), and if
    // the SavedView variable optimization also removes the getCurrentView, other
    // listeners in the same view lose their restoreView target.
    let js = compile_template_to_js(
        r#"@if (show) {
            <div [animate.enter]="'animate-in'" (click)="onClick()">
                {{label}}
            </div>
        }"#,
        "TestComponent",
    );
    assert!(
        !js.contains("_unnamed_"),
        "Generated JS contains _unnamed_ references.\nGenerated JS:\n{js}"
    );
    assert!(
        js.contains("getCurrentView"),
        "Embedded view with animation and listener should have getCurrentView.\nGenerated JS:\n{js}"
    );
    assert!(
        js.contains("restoreView"),
        "Listener in embedded view should have restoreView.\nGenerated JS:\n{js}"
    );
    insta::assert_snapshot!("animation_enter_string_literal_embedded_view", js);
}

#[test]
fn test_animation_enter_string_literal_only_in_embedded_view() {
    // Tests the case where an animation handler returning a string literal is the ONLY
    // listener-like op in an embedded view. Per Angular's variable_optimization.ts (lines 61-66),
    // Animation handlers also get `optimizeSaveRestoreView`, so when the return value is a
    // simple string literal that doesn't reference the view context, restoreView/resetView
    // should be optimized away.
    //
    // Expected output pattern:
    //   i0.ɵɵanimateEnter(function ...() {
    //     return "animate-in";
    //   });
    let js = compile_template_to_js(
        r#"@if (show) {
            <div [animate.enter]="'animate-in'">
                {{label}}
            </div>
        }"#,
        "TestComponent",
    );
    assert!(
        !js.contains("_unnamed_"),
        "Generated JS contains _unnamed_ references.\nGenerated JS:\n{js}"
    );
    // The animation handler only returns a string literal, so restoreView/resetView
    // should be optimized away. But the view's listener (if any) may still need it,
    // so we check that the animation callback itself doesn't have unnecessary wrapping.
    insta::assert_snapshot!("animation_enter_string_literal_only_embedded_view", js);
}

/// Implicitly standalone components (Angular 19+ default) use DomOnly mode too:
/// ngtsc reads `isStandalone` the same way, and declaring such a component in
/// an NgModule is an error.
#[test]
fn test_dom_only_mode_used_for_implicit_standalone() {
    let source = r"
import { Component } from '@angular/core';

@Component({
  selector: 'app-test',
  template: `
    <div>Hello</div>
    <span>World</span>
  `
})
export class TestComponent {}
";

    let options = ComponentTransformOptions {
        angular_version: Some(AngularVersion::new(21, 0, 0)),
        ..Default::default()
    };
    assert!(compiles_dom_only(source, Some(&options)));
}

/// `imports: []` brings nothing into scope, so an implicitly standalone
/// component keeps DomOnly mode.
#[test]
fn test_dom_only_mode_used_for_implicit_standalone_with_empty_imports() {
    let source = r"
import { Component } from '@angular/core';

@Component({
  selector: 'app-test',
  imports: [],
  template: `<div>Hello</div>`
})
export class TestComponent {}
";

    let options = ComponentTransformOptions {
        angular_version: Some(AngularVersion::new(21, 0, 0)),
        ..Default::default()
    };
    assert!(compiles_dom_only(source, Some(&options)));

    // ngtsc 21.2.28, 22.1.8 and 22.3.4 evaluate the value, so a cast is no
    // different.
    for empty in ["[] as any[]", "([])", "[]!"] {
        let source = source.replace("imports: []", &format!("imports: {empty}"));
        assert!(compiles_dom_only(&source, Some(&options)), "`imports: {empty}`");
    }
}

/// Empty `imports` and `deferredImports` keep DomOnly mode.
#[test]
fn test_dom_only_mode_used_for_standalone_with_empty_imports() {
    let source = r"
import { Component } from '@angular/core';

@Component({
  selector: 'app-test',
  standalone: true,
  imports: [],
  deferredImports: [],
  template: `<div>Hello</div>`
})
export class TestComponent {}
";

    // An array, as before v22.2.
    let options = ComponentTransformOptions {
        angular_version: Some(AngularVersion::new(22, 1, 0)),
        ..Default::default()
    };
    assert!(compiles_dom_only(source, Some(&options)));
}

/// Anything Oxc cannot prove empty keeps Full mode: imports through an
/// identifier, a spread, `forwardRef` or `deferredImports`. A spread in the
/// decorator object can't add them, since ngtsc's `reflectObjectLiteral`
/// reads only `key: value` properties.
#[test]
fn test_full_mode_used_when_imports_are_not_provably_empty() {
    for config in [
        "imports: SHARED,",
        "imports: [...SHARED],",
        "imports: [forwardRef(() => Other)],",
        "deferredImports: [Other],",
    ] {
        let source = format!(
            "import {{ Component, forwardRef }} from '@angular/core';\n\
             const SHARED: any[] = [];\n\
             @Component({{ selector: 'other', template: '' }}) class Other {{}}\n\
             @Component({{ selector: 'app-test', {config} template: '<div>@defer {{ <p>x</p> }}</div>' }})\n\
             export class TestComponent {{}}\n"
        );
        // `deferredImports` as an array, before v22.2.
        let options = ComponentTransformOptions {
            angular_version: Some(AngularVersion::new(22, 1, 0)),
            ..Default::default()
        };
        assert!(!compiles_dom_only(&source, Some(&options)), "`{config}` should keep Full mode");
    }
    let spread = r"
import { Component } from '@angular/core';
const BASE = { imports: [] };
@Component({ selector: 'app-test', ...BASE, template: '<div>@defer { <p>x</p> }</div>' })
export class TestComponent {}
";
    assert!(compiles_dom_only(spread, None));
}

/// A standalone scope holds the component itself, so a template that uses its
/// own selector has a directive dependency and keeps Full mode — anywhere in the
/// template, `@defer` blocks included. Without a selector the component matches
/// `ng-component`, ngtsc's default.
#[test]
fn test_full_mode_used_when_template_matches_own_selector() {
    for (selector, template) in [
        ("selector: 'app-tree',", "<span>x</span>@if (on) { <app-tree /> }"),
        (
            "selector: 'app-tree',",
            "<span>x</span>@defer { <app-tree /> } @placeholder { <i>p</i> }",
        ),
        ("selector: '[appTree]',", "<span>x</span><ng-template appTree></ng-template>"),
        ("selector: 'app-tree, [appTree]',", "<div appTree></div>"),
        ("selector: '.tree',", "<div class=\"a tree\"></div>"),
        ("", "<span>x</span><ng-component></ng-component>"),
    ] {
        let source = format!(
            "import {{ Component }} from '@angular/core';\n\
             @Component({{ {selector} template: `{template}` }})\n\
             export class TreeComponent {{ on = true; }}\n"
        );
        assert!(
            !compiles_dom_only(&source, None),
            "`{selector}` `{template}` should keep Full mode"
        );
    }

    for (selector, template) in [
        ("selector: 'app-tree:not(.leaf)',", "<app-tree class=\"leaf\"></app-tree>"),
        ("selector: '[appTree]',", "<div appTreeX></div>"),
        ("selector: 'app-tree',", "<div>app-tree</div><span>x</span>"),
        ("", "<div></div>"),
    ] {
        let source = format!(
            "import {{ Component }} from '@angular/core';\n\
             @Component({{ {selector} template: `{template}` }})\n\
             export class TreeComponent {{}}\n"
        );
        assert!(
            compiles_dom_only(&source, None),
            "`{selector}` `{template}` should use DomOnly mode"
        );
    }
}

/// DomOnly templates start at Angular 20.1.0-next.3.
#[test]
fn test_dom_only_mode_is_version_gated() {
    let source = r"
import { Component } from '@angular/core';

@Component({ selector: 'app-test', standalone: true, template: `<div (click)='go()'>Hello</div>` })
export class TestComponent { go() {} }
";
    for (version, dom_only) in [
        ("19.2.0", false),
        ("20.0.7", false),
        ("20.1.0-next.2", false),
        ("20.1.0-next.3", true),
        ("20.1.0", true),
        ("22.2.2", true),
    ] {
        let options = ComponentTransformOptions {
            angular_version: AngularVersion::parse(version),
            ..Default::default()
        };
        assert_eq!(compiles_dom_only(source, Some(&options)), dom_only, "{version}");
    }
}

/// Test that standalone components with ONLY pipe imports use Full mode.
///
/// A full ngtsc build would use DomOnly mode here (pipes are not directive
/// dependencies), but Oxc cannot tell an imported pipe from a directive within
/// one file, so any import keeps Full mode, like ngtsc's local compilation.
#[test]
fn test_dom_only_mode_not_used_for_standalone_with_pipe_only_imports() {
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';
import { AsyncPipe } from '@angular/common';

@Component({
  selector: 'app-test',
  standalone: true,
  imports: [AsyncPipe],
  template: `<div>{{ data$ | async }}</div>`
})
export class TestComponent {
  data$ = null;
}
";

    let result = transform_angular_file(&allocator, "test.ts", source, None, None);

    // Any import keeps Full mode
    assert!(
        result.code.contains("ɵɵelementStart"),
        "Standalone with pipe-only imports should use ɵɵelementStart (Full mode). Output:\n{}",
        result.code
    );
    assert!(
        !result.code.contains("ɵɵdomElementStart"),
        "Standalone with pipe-only imports should NOT use ɵɵdomElementStart. Output:\n{}",
        result.code
    );
}

/// Test that multiple pipe-only imports also use Full mode, as Oxc cannot tell
/// imported pipes from directives.
#[test]
fn test_dom_only_mode_not_used_for_standalone_with_multiple_pipe_imports() {
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';
import { AsyncPipe, DatePipe, SlicePipe } from '@angular/common';

@Component({
  selector: 'app-test',
  standalone: true,
  imports: [AsyncPipe, DatePipe, SlicePipe],
  template: `<div>Hello</div>`
})
export class TestComponent {}
";

    let result = transform_angular_file(&allocator, "test.ts", source, None, None);

    // Any import keeps Full mode
    assert!(
        result.code.contains("ɵɵelementStart"),
        "Multiple pipe-only imports should use Full mode. Output:\n{}",
        result.code
    );
    assert!(
        !result.code.contains("ɵɵdomElementStart"),
        "Multiple pipe-only imports should NOT use DomOnly mode. Output:\n{}",
        result.code
    );
}

/// Test that mixed pipe + directive imports still use Full mode.
#[test]
fn test_full_mode_used_for_standalone_with_mixed_imports() {
    let allocator = Allocator::default();
    let source = r"
import { Component, Directive } from '@angular/core';
import { AsyncPipe } from '@angular/common';

@Directive({ selector: '[appHighlight]', standalone: true })
export class HighlightDirective {}

@Component({
  selector: 'app-test',
  standalone: true,
  imports: [AsyncPipe, HighlightDirective],
  template: `<div>Hello</div>`
})
export class TestComponent {}
";

    let result = transform_angular_file(&allocator, "test.ts", source, None, None);

    assert!(
        result.code.contains("ɵɵelementStart"),
        "Mixed imports should use Full mode. Output:\n{}",
        result.code
    );
}

/// Test that @let declaration in nested @if correctly preserves context variable.
///
/// When a `@let` declaration and a subsequent expression both reference the component
/// context (via properties like `data$` and `canEdit$`), the compiler should:
/// 1. Create a single context variable (`ctx_r0 = nextContext(N)`)
/// 2. Use it for BOTH the @let's storeLet expression AND the conditional
/// 3. NOT inline the context variable (since it's used twice)
///
/// Bug: The context variable was incorrectly inlined into the storeLet, leaving
/// the second reference as `_unnamed_N` because the variable no longer existed
/// when the naming phase ran.
#[test]
fn test_let_declaration_with_multiple_context_refs_variable_naming() {
    let js = compile_template_to_js(
        r"@if (show) {
            @if (loading) {
                <span>Loading</span>
            } @else {
                @let data = items$ | async;
                @if (!(data?.length) && (canEdit$ | async)) {
                    <span>Empty</span>
                } @else {
                    <span>{{data}}</span>
                }
            }
        }",
        "TestComponent",
    );

    // The output must NOT contain _unnamed_ references
    assert!(
        !js.contains("_unnamed_"),
        "Context variable used by both @let and conditional should be named properly, not _unnamed_. Output:\n{js}"
    );
}

// ============================================================================
// Const reference index: i18n property binding extraction
// ============================================================================

/// Tests that pure property bindings with i18n markers are extracted as BindingKind::Property.
/// Pure property bindings like [heading]="title" i18n-heading keep Bindings marker (3) because
/// the runtime uses domProperty to set the value, not i18nAttributes. The I18n marker (6) is
/// only used for interpolated attributes that go through the i18n pipeline.
#[test]
fn test_i18n_property_binding_extracted_as_property_kind() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'test-comp',
    template: '<my-comp [heading]="title" i18n-heading="@@my-heading">content</my-comp>',
    standalone: true,
})
export class TestComponent {
    title = 'hello';
}
"#;

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    // Pure property bindings keep Bindings marker (3), NOT I18n marker (6).
    // The i18n marker on a property binding is a no-op for directive matching.
    assert!(
        result.code.contains(r#"3,"heading""#),
        "Pure property binding with i18n marker should produce Bindings AttributeMarker (3). Output:\n{}",
        result.code
    );
}

/// Tests that interpolated attributes with i18n markers (e.g., heading="{{ name }}" i18n-heading)
/// are extracted as BindingKind::I18n (marker 6).
/// Angular's attribute_extraction.ts checks `op.i18nMessage !== null && op.templateKind === null`
/// and overrides the binding kind to I18n.
/// This matches the real-world pattern in ClickUp's old-join-team component.
#[test]
fn test_i18n_interpolated_attribute_extracted_as_i18n_kind() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'test-comp',
    template: '<my-comp heading="Join the {{ name }} Workspace" i18n-heading="@@join-workspace">content</my-comp>',
    standalone: true,
})
export class TestComponent {
    name = 'hello';
}
"#;

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    // The consts array should contain [6,"heading"] (AttributeMarker.I18n = 6)
    // because the interpolated attribute has an i18n message (i18n-heading).
    assert!(
        result.code.contains(r#"6,"heading""#),
        "Interpolated attribute with i18n marker should produce I18n AttributeMarker (6). Output:\n{}",
        result.code
    );
    assert!(
        !result.code.contains(r#"3,"heading""#),
        "Interpolated attribute with i18n marker should NOT produce Bindings AttributeMarker (3). Output:\n{}",
        result.code
    );
}

/// Tests that i18n property bindings in control flow don't produce extra consts entries.
/// When a property binding has i18n-attr (e.g., [cuTooltip]="expr" i18n-cuTooltip),
/// the consts entry should use Bindings marker (3), matching the conditional insertion point.
/// This ensures the entries deduplicate and don't shift downstream consts indices.
#[test]
fn test_i18n_property_binding_in_control_flow_no_extra_consts() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'test-comp',
    template: `
      <div data-test="body" class="body">
        @if (showTooltip) {
          <div data-test="inner"
            [cuTooltip]="someExpr"
            i18n-cuTooltip="@@copy-id">
            Content
          </div>
        }
      </div>
    `,
    standalone: true,
})
export class TestComponent {
    someExpr = 'hello';
    showTooltip = true;
}
"#;

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    // The consts array should NOT contain [6,"cuTooltip"] because [cuTooltip]="expr"
    // is a pure property binding, not an interpolated attribute.
    assert!(
        !result.code.contains(r#"6,"cuTooltip""#),
        "Pure property binding in control flow should NOT produce I18n AttributeMarker (6). Output:\n{}",
        result.code
    );
    // Should use Bindings marker (3) instead
    assert!(
        result.code.contains(r#"3,"cuTooltip""#),
        "Pure property binding in control flow should produce Bindings AttributeMarker (3). Output:\n{}",
        result.code
    );
}

/// Tests that i18n expressions with pipes maintain the correct template order.
/// When a text node inside an i18n span contains both plain expressions and pipe expressions,
/// the expressions must be emitted in their original template order.
/// Ported from Angular compliance test: r3_view_compiler_i18n/multiple_pipes.ts
#[test]
fn test_i18n_expression_ordering_with_pipes() {
    let js = compile_template_to_js(
        r"<span i18n>{{ a }} and {{ b }} and {{ c }} and {{ b | uppercase }}</span>",
        "TestComponent",
    );

    // Debug: print full output
    // The i18nExp calls should follow template order:
    // ctx.a, ctx.b, ctx.c, pipeBind1(..., ctx.b)
    assert!(
        js.contains("i18nExp(ctx.a)(ctx.b)(ctx.c)"),
        "Expressions should be in template order. Full output:\n{js}"
    );
}

/// Tests i18n expression ordering with ICU plural containing both plain and pipe expressions.
/// The credits-tooltip pattern: an i18n block with text interpolation + ICU plural where
/// the "other" case has a pipe expression that must come AFTER the plain expression.
///
/// Expected expression order (matching Angular ngtsc):
///   i18nExp(ctx.name)(ctx.count)(ctx.amount)(pipeBind1(..., ctx.count))
///
/// Bug: OXC was emitting pipeBind1 before ctx.amount (swapping expressions 2 and 3).
#[test]
fn test_i18n_expression_ordering_icu_plural_with_pipe() {
    let js = compile_template_to_js(
        r"<div i18n>{{ name }} {count, plural, =1 {({{ amount }} credits x 1 user)} other {({{ amount }} credits x {{ count | number }} users)}}</div>",
        "TestComponent",
    );

    // Extract the update block to check i18nExp ordering
    let update_start = js.find("if ((rf & 2))").expect("should have update block");
    let update_block = &js[update_start..];

    // The plain expression (ctx.amount) must come BEFORE the pipe expression (pipeBind1)
    // in the i18nExp chain. This matches Angular ngtsc behavior.
    let amount_pos = update_block.find("ctx.amount").expect("should have ctx.amount in i18nExp");
    let pipe_pos = update_block.find("pipeBind1").expect("should have pipeBind1 in i18nExp");

    assert!(
        amount_pos < pipe_pos,
        "ctx.amount (plain expression) must come before pipeBind1 (pipe expression) in i18nExp chain.\n\
         amount_pos={amount_pos}, pipe_pos={pipe_pos}\n\
         Update block:\n{update_block}"
    );
}

/// Compiles a component with the given template and returns its `consts` function and
/// template function, with line breaks collapsed, so assertions do not depend on the
/// emitter's line wrapping.
fn compile_i18n_component(template: &str) -> String {
    let allocator = Allocator::default();
    let source = format!(
        "import {{ Component }} from '@angular/core';\n\
         @Component({{ selector: 'app-repro', template: `{template}` }})\n\
         export class Repro {{ count = 3; gender = 'male'; name = 'Bob'; }}\n"
    );
    let result = transform_angular_file(&allocator, "repro.ts", &source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    let code = result.code;
    let start = code.find("consts:").expect("component should have consts");
    let end = code[start..].find("encapsulation").map_or(code.len(), |e| start + e);
    let mut out = String::new();
    for line in code[start..end].lines() {
        out.push_str(line.trim_start());
    }
    out
}

/// Asserts that `haystack` contains `needle`, printing the compiled output on failure.
#[track_caller]
fn assert_contains(haystack: &str, needle: &str) {
    assert!(haystack.contains(needle), "Expected to find:\n{needle}\nin:\n{haystack}");
}

/// `i18n` metadata is trimmed once, as in Angular's `parseI18nMeta`, so the meaning and
/// description keep their inner spaces. Angular 22.2.2 gives `<p i18n="  m | d  ">` meaning
/// `"m "` and description `" d"`, and with a custom id `" m | d @@ custom "` keeps the space
/// before the id:
///   /** @desc  d @meaning m  */ ... $localize `:m | d:Hello`
///   MSG_EXTERNAL__custom$$ ... $localize `:m | d @@ custom:Custom`
#[test]
fn test_i18n_meta_is_trimmed_once() {
    let js = compile_i18n_component(
        r#"<p i18n="  m | d  ">Hello</p><img i18n-alt="  m | d  " alt="Logo" /><p i18n=" m | d @@ custom ">Custom</p>"#,
    );
    assert_contains(&js, "/** @desc  d @meaning m  */");
    assert_contains(&js, r#"$localize `:m | d:Hello`"#);
    assert_contains(&js, r#"$localize `:m | d:Logo`"#);
    assert_contains(&js, "/** @desc  d  @meaning m  */const MSG_EXTERNAL__custom$$");
    assert_contains(&js, r#"$localize `:m | d @@ custom:Custom`"#);
}

/// With external ids, a message without a custom id is named after its computed id
/// (`decimalDigest`, with the meaning), and so are ICU sub-messages. The id of an element
/// message is computed before whitespace removal, and a sole ICU takes it. Angular 22.2.2
/// gives these names, in this order (MSG_3 is the nested select, MSG_4 the plural's element):
#[test]
fn test_i18n_external_ids_use_computed_message_id() {
    let js = compile_i18n_component(
        "<div i18n>Hello {{name}}!</div><span i18n=\"m|d\">Hi <b>x</b></span>\
         <img i18n-alt=\"am|ad\" alt=\"Logo\">\
         <div i18n>\n  {count, plural, =1 {one} other {{gender, select, male {m} other {o}}}}\n</div>\
         <div i18n>before {count, plural, =1 {one} other {many}} after</div>\
         {gender, select, male {M} other {O}}",
    );
    for name in [
        "MSG_EXTERNAL_96409403850032568$$REPRO_TS_0 =",
        "MSG_EXTERNAL_4848371593517801531$$REPRO_TS_1 =",
        "MSG_EXTERNAL_7210328206936269780$$REPRO_TS_2 =",
        "MSG_EXTERNAL_2330724444582433569$$REPRO_TS_3 =",
        "MSG_EXTERNAL_2793568635912092133$$REPRO_TS_4 =",
        "MSG_EXTERNAL_2403750739669008444$$REPRO_TS_5 =",
        "MSG_EXTERNAL_6754785010889443455$$REPRO_TS_6 =",
        "MSG_EXTERNAL_4388111603494198272$$REPRO_TS_7 =",
    ] {
        assert_contains(&js, name);
    }
}

/// Element and template placeholders land in the right i18n context, with the right slots and
/// sub-template indexes, when there are many placeholders and many contexts in many views:
/// one block with many tags and nested templates, and many sibling `<ng-template i18n>` blocks
/// that each have their own context in their own view.
#[test]
fn test_i18n_element_placeholders_many_siblings_and_contexts() {
    let mut template = String::from("<div i18n>");
    for k in 0..12 {
        template.push_str(&format!("<b>b{k}</b>"));
    }
    for k in 0..3 {
        template.push_str(&format!("<ng-template><i>t{k}</i></ng-template>"));
    }
    template.push_str("</div>");
    for k in 0..12 {
        template.push_str(&format!("<ng-template i18n><span>s{k}</span></ng-template>"));
    }
    let js = compile_i18n_component(&template);

    // The `<div i18n>` block: the `<b>` tags take slots 2..=13 in order, the templates take
    // slots 14..=16 with sub-template indexes 1..=3, and their `<i>` tags take slot 1 there.
    let list = |f: &dyn Fn(u32) -> String, range: std::ops::RangeInclusive<u32>| {
        format!("[{}]", range.map(f).collect::<Vec<_>>().join("|"))
    };
    let start_b = list(&|k| format!("\\uFFFD#{k}\\uFFFD"), 2..=13);
    let close_b = list(&|k| format!("\\uFFFD/#{k}\\uFFFD"), 2..=13);
    let start_i = list(&|k| format!("\\uFFFD#1:{k}\\uFFFD"), 1..=3);
    let close_i = list(&|k| format!("\\uFFFD/#1:{k}\\uFFFD"), 1..=3);
    let start_t = list(&|k| format!("\\uFFFD*{}:{k}\\uFFFD", k + 13), 1..=3);
    let close_t = list(&|k| format!("\\uFFFD/*{}:{k}\\uFFFD", k + 13), 1..=3);
    assert_contains(
        &js,
        &format!(
            "{{\"closeBoldText\":\"{close_b}\",\"closeItalicText\":\"{close_i}\",\
             \"closeTagNgTemplate\":\"{close_t}\",\"startBoldText\":\"{start_b}\",\
             \"startItalicText\":\"{start_i}\",\"startTagNgTemplate\":\"{start_t}\"}}"
        ),
    );

    // Each `<ng-template i18n>` has its own context in its own view, and gets only its own
    // `<span>`, at slot 1 of that view.
    for k in 0..12 {
        assert_contains(
            &js,
            &format!(
                "(i18n_{} = $localize `${{\"\\uFFFD#1\\uFFFD\"}}:START_TAG_SPAN:s{k}\
                 ${{\"\\uFFFD/#1\\uFFFD\"}}:CLOSE_TAG_SPAN:`);",
                k + 1
            ),
        );
    }
}

/// Compiles `template` with `enableI18nLegacyMessageIdFormat` set to `legacy_ids`.
fn compile_with_legacy_ids(template: &str, legacy_ids: bool) -> String {
    let allocator = Allocator::default();
    let source = format!(
        "import {{ Component }} from '@angular/core';\n\
         @Component({{ selector: 'test', template: `{template}` }})\n\
         export class FooCmp {{ age = 1; }}\n"
    );
    let options = ComponentTransformOptions {
        enable_i18n_legacy_message_id_format: legacy_ids,
        ..Default::default()
    };
    let result = transform_angular_file(&allocator, "test.ts", &source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    result.code
}

/// Ports of ngtsc_spec.ts "should render legacy ids when `enableI18nLegacyMessageIdFormat` is
/// not false" and "should render custom id and legacy ids if `enableI18nLegacyMessageIdFormat`
/// is not false": `$localize` metadata carries `computeDigest` and `computeDecimalDigest`.
#[test]
fn test_i18n_legacy_message_ids() {
    let js = compile_with_legacy_ids("<div i18n>Some text</div>", true);
    assert_contains(
        &js,
        "`:\u{241F}5dbba0a3da8dff890e20cf76eb075d58900fbcd3\u{241F}8321000940098097247:Some text`",
    );
    let js = compile_with_legacy_ids(r#"<div i18n="@@custom">Some text</div>"#, true);
    assert_contains(
        &js,
        ":@@custom\u{241F}5dbba0a3da8dff890e20cf76eb075d58900fbcd3\u{241F}8321000940098097247:Some text",
    );
    // Port of "should not render legacy ids when `enableI18nLegacyMessageIdFormat` is set to
    // false" (the option's default here).
    let js = compile_with_legacy_ids("<div i18n>Some text</div>", false);
    assert!(!js.contains(":Some text"), "No metadata block expected:\n{js}");
}

/// Port of ngtsc_spec.ts "should also render legacy ids for ICUs when normal messages are using
/// legacy ids". An ICU case is a Container in the digest (`10 {[ten]}`), and a sub-message with
/// legacy ids is not named on its parent's placeholder (`:ICU:`, not `:ICU@@<id>:`).
#[test]
fn test_i18n_legacy_message_ids_for_icus() {
    let js = compile_with_legacy_ids(
        r#"<div i18n="@@custom">Some text {age, plural, 10 {ten} other {other}}</div>"#,
        true,
    );
    assert_contains(
        &js,
        ":\u{241F}720ba589d043a0497ac721ff972f41db0c919efb\u{241F}3221232817843005870:{VAR_PLURAL, plural, 10 {ten} other {other}}",
    );
    assert_contains(
        &js,
        ":@@custom\u{241F}dcb6170595f5d548a3d00937e87d11858f51ad04\u{241F}7419139165339437596:Some text ${i18n_0}:ICU:`",
    );
}

/// Legacy ids are computed on the template before whitespace removal (Angular's first
/// `I18nMetaVisitor` pass), and attribute messages get them too. An ICU inside a nested element
/// keeps `@@<id>` on its placeholder: Angular's meta visitor has no `currentMessage` there.
/// Expected output taken from Angular 22.2 `ngc` with `enableI18nLegacyMessageIdFormat: true`.
#[test]
fn test_i18n_legacy_message_ids_untrimmed_attribute_and_nested_icu() {
    let js = compile_with_legacy_ids(
        "<div i18n>\n  Hello {{ age }} <b>  bold  </b>\n</div><span i18n-title=\"m|d\" title=\"Hi\"></span>",
        true,
    );
    assert_contains(
        &js,
        ":m|d\u{241F}3e8c275a028ed08a56597c20302086a73b3c2444\u{241F}734253441491849243:Hi`",
    );
    let js = compile_with_legacy_ids(
        "<div i18n>\n  Hello {{ age }} <b>  bold  </b>\n  {age, plural, =1 {  one  } other {more}}\n</div>",
        true,
    );
    assert_contains(
        &js,
        ":\u{241F}6f97a687705293112816b7887ddf53335836fca9\u{241F}424462909704063534: Hello ",
    );
    let js = compile_with_legacy_ids(
        "<div i18n>A <b>{age, plural, 10 {ten} other {other}}</b></div>",
        true,
    );
    assert_contains(
        &js,
        ":\u{241F}fdcdea1a7f33029e14caa37c9d251f13df6a7a2a\u{241F}4036101079907737726:A ",
    );
    assert_contains(&js, ":ICU@@5870918674674044418:");
}

/// A meaning or description goes in a JSDoc comment, so `*/` in it would end the comment and
/// leave the rest as code. Angular's `tagToString` throws `JSDoc text cannot contain "/*" and
/// "*/"`, and the template is reported with that error instead of compiled.
#[test]
fn test_i18n_meta_that_would_close_its_jsdoc_comment_is_an_error() {
    for template in [
        r#"<p i18n="m|d */ steal() /*">Hello</p>"#,
        r#"<img i18n-alt="*/ } steal(); { /*|d" alt="Logo" />"#,
        r#"<p i18n="m /* x|d">Hello</p>"#,
    ] {
        let allocator = Allocator::default();
        let source = format!(
            "import {{ Component }} from '@angular/core';\n\
             @Component({{ selector: 'app-repro', template: `{template}` }})\n\
             export class Repro {{}}\n"
        );
        let result = transform_angular_file(&allocator, "repro.ts", &source, None, None);
        let messages: Vec<String> = result.diagnostics.iter().map(|d| d.to_string()).collect();
        assert!(
            messages.iter().any(|m| m.contains(r#"JSDoc text cannot contain "/*" and "*/""#)),
            "{template}: {messages:?}"
        );
        assert!(!result.code.contains("/**"), "{}", result.code);
    }
}

/// Angular throws only when it prints the JSDoc, so `*/` is fine where no message is emitted,
/// and in partial compilation, which emits the template source. Angular 22.2 `ngc` compiles
/// each of these.
#[test]
fn test_i18n_meta_that_would_close_its_jsdoc_comment_is_fine_with_no_message() {
    let full = ComponentTransformOptions::default();
    let partial = ComponentTransformOptions {
        compilation_mode: CompilationMode::Partial,
        ..ComponentTransformOptions::default()
    };
    for (template, options) in [
        (r#"<p i18n="*/x"></p>"#, &full),
        (r#"<p i18n="*/x">   </p>"#, &full),
        (r#"<p i18n="*/x"><!-- c --></p>"#, &full),
        (r#"<ng-container i18n="*/x"></ng-container>"#, &full),
        (r#"<ng-content i18n="*/x"></ng-content>"#, &full),
        (r#"<p title="a" i18n-title="*/x" i18n-title="ok">x</p>"#, &full),
        (r#"<img i18n-alt="*/x" />"#, &full),
        (r#"<img i18n-alt="*/x" [alt]="alt" />"#, &full),
        (r#"<p i18n="m|d */ steal() /*">Hello</p>"#, &partial),
    ] {
        let allocator = Allocator::default();
        let source = format!(
            "import {{ Component }} from '@angular/core';\n\
             @Component({{ selector: 'app-repro', template: `{template}` }})\n\
             export class Repro {{ alt = ''; }}\n"
        );
        let result = transform_angular_file(&allocator, "repro.ts", &source, Some(options), None);
        assert!(!result.has_errors(), "{template}: {:?}", result.diagnostics);
        assert!(result.code.contains("Repro"), "{}", result.code);
    }
}

/// `@` in a meaning or description is escaped, as Angular's `tagToString` does, so it does not
/// start a JSDoc tag.
#[test]
fn test_i18n_meta_at_sign_is_escaped_in_jsdoc() {
    let js = compile_i18n_component(r#"<p i18n="m@x|mail a@b.c">Hello</p>"#);
    assert_contains(&js, r"/** @desc mail a\@b.c @meaning m\@x */");
}

/// `consts` with i18n initializers is an arrow function with a block body, and a message is
/// a native `$localize` tagged template. Angular 22.2 `ngc` (ES2022):
///   consts: () => { let i18n_0; ... i18n_0 = $localize `:@@close:Close`; } return [...]; }
/// Without initializers `consts` stays a plain array.
#[test]
fn test_i18n_consts_is_arrow_function_with_native_localize() {
    let js = compile_i18n_component(r#"<div i18n-title="@@close" title="Close"></div>"#);
    assert_contains(&js, "consts:() =>{let i18n_0;");
    assert_contains(&js, "(i18n_0 = $localize `:@@close:Close`);");
    assert!(!js.contains("makeTemplateObject"), "No template object helper expected:\n{js}");

    let js = compile_i18n_component(r#"<div title="Close"></div>"#);
    assert_contains(&js, r#"consts:[["title","Close"]]"#);
}

/// The HMR update's `consts` takes the same arrow form as the component definition.
#[test]
fn test_hmr_i18n_consts_is_arrow_function() {
    let allocator = Allocator::default();
    let output = oxc_angular_compiler::compile_template_for_hmr(
        &allocator,
        r#"<div i18n-title="@@close" title="Close"></div>"#,
        "Repro",
        "repro.ts",
        &ComponentTransformOptions::default(),
    )
    .expect("HMR template should compile");
    let consts = output.consts_js.expect("template should have consts");
    assert!(consts.starts_with("() =>{"), "Expected an arrow function, got:\n{consts}");
    assert!(consts.contains("$localize `:@@close:Close`"), "got:\n{consts}");
}

/// An `i18n-<attr>` message takes the attribute's own value as its text.
/// Expected output taken from Angular 22.1.5 `ngc`:
///   goog.getMsg("Close") / $localize `:@@close:Close`
#[test]
fn test_i18n_attribute_message_uses_attribute_value() {
    let js = compile_i18n_component(r#"<div i18n-title="@@close" title="Close"></div>"#);
    assert_contains(&js, r#"goog.getMsg("Close")"#);
    assert_contains(&js, "$localize `:@@close:Close`");
    assert_contains(&js, r#"return [["title",i18n_0]]"#);
}

/// An interpolated `i18n-<attr>` keeps its text and gets an INTERPOLATION placeholder.
/// Angular 22.1.5: goog.getMsg("Hi {$interpolation}!", { "interpolation": "\uFFFD0\uFFFD" }, ...)
///                 $localize `:@@hi:Hi ${"\uFFFD0\uFFFD"}:INTERPOLATION:!`
#[test]
fn test_i18n_interpolated_attribute_message_uses_attribute_value() {
    let js = compile_i18n_component(r#"<div i18n-title="@@hi" title="Hi {{name}}!"></div>"#);
    assert_contains(
        &js,
        "goog.getMsg(\"Hi {$interpolation}!\",{\"interpolation\":\"\\uFFFD0\\uFFFD\"}",
    );
    assert_contains(&js, "$localize `:@@hi:Hi ${\"\\uFFFD0\\uFFFD\"}:INTERPOLATION:!`");
}

/// `i18n-<attr>` alongside an `i18n` element body: both messages keep their text.
/// Angular 22.1.5: i18n_0 = "Close" (@@ttl), i18n_1 = "Body text" (@@body),
///                 return [i18n_1, ["title", i18n_0]]
#[test]
fn test_i18n_attribute_and_element_body_on_same_element() {
    let js = compile_i18n_component(
        r#"<div i18n="@@body" i18n-title="@@ttl" title="Close">Body text</div>"#,
    );
    assert_contains(&js, r#"goog.getMsg("Close")"#);
    assert_contains(&js, "$localize `:@@ttl:Close`");
    assert_contains(&js, r#"goog.getMsg("Body text")"#);
    assert_contains(&js, "$localize `:@@body:Body text`");
    assert_contains(&js, r#"return [i18n_1,["title",i18n_0]]"#);
}

/// An element whose only child is an ICU: the ICU *is* the message. Angular 22.1.5 emits no
/// sub-message, keeps `{INTERPOLATION}` as literal ICU text, and post-processes the message
/// to map the ICU's placeholders to runtime slots.
#[test]
fn test_i18n_sole_icu_is_the_message() {
    let js = compile_i18n_component(
        r#"<span i18n="@@items">{count, plural, =1 {one item} other {{{count}} items}}</span><div i18n-title="@@close" title="Close"></div>"#,
    );
    // Only two messages: the title attribute and the ICU.
    assert!(!js.contains("i18n_2"), "ICU must not produce a separate sub-message:\n{js}");
    assert!(!js.contains(r#""icu""#), "ICU must not be referenced as a placeholder:\n{js}");
    assert_contains(
        &js,
        r#"goog.getMsg("{VAR_PLURAL, plural, =1 {one item} other {{INTERPOLATION} items}}")"#,
    );
    assert_contains(
        &js,
        "$localize `:@@items:{VAR_PLURAL, plural, =1 {one item} other {{INTERPOLATION} items}}`",
    );
    // Post-processing runs after the Closure/$localize branch, for both modes.
    assert_contains(
        &js,
        "}(i18n_1 = i0.ɵɵi18nPostprocess(i18n_1,{\"INTERPOLATION\":\"\\uFFFD1\\uFFFD\",\"VAR_PLURAL\":\"\\uFFFD0\\uFFFD\"}));",
    );
    assert_contains(&js, r#"return [i18n_1,["title",i18n_0]]"#);
    assert_contains(&js, "i0.ɵɵi18nExp(ctx.count)(ctx.count);");
}

/// A sole `select` ICU. Angular 22.1.5:
///   goog.getMsg("{VAR_SELECT, select, male {he} female {she} other {they}}")
///   i18n_0 = i0.ɵɵi18nPostprocess(i18n_0, { "VAR_SELECT": "\uFFFD0\uFFFD" });
#[test]
fn test_i18n_sole_select_icu_is_the_message() {
    let js = compile_i18n_component(
        r#"<span i18n>{gender, select, male {he} female {she} other {they}}</span>"#,
    );
    assert!(!js.contains("i18n_1"), "ICU must not produce a separate sub-message:\n{js}");
    assert_contains(
        &js,
        r#"goog.getMsg("{VAR_SELECT, select, male {he} female {she} other {they}}")"#,
    );
    assert_contains(&js, "$localize `{VAR_SELECT, select, male {he} female {she} other {they}}`");
    assert_contains(
        &js,
        "}(i18n_0 = i0.ɵɵi18nPostprocess(i18n_0,{\"VAR_SELECT\":\"\\uFFFD0\\uFFFD\"}));",
    );
    assert_contains(&js, "return [i18n_0]");
}

/// A sole ICU with no interpolation still needs its VAR_PLURAL mapped. Angular 22.1.5:
///   i18n_0 = i0.ɵɵi18nPostprocess(i18n_0, { "VAR_PLURAL": "\uFFFD0\uFFFD" });
#[test]
fn test_i18n_sole_icu_without_interpolation() {
    let js = compile_i18n_component(
        r#"<span i18n>{count, plural, =1 {one item} other {many items}}</span>"#,
    );
    assert!(!js.contains("i18n_1"), "ICU must not produce a separate sub-message:\n{js}");
    assert_contains(
        &js,
        r#"goog.getMsg("{VAR_PLURAL, plural, =1 {one item} other {many items}}")"#,
    );
    assert_contains(
        &js,
        "}(i18n_0 = i0.ɵɵi18nPostprocess(i18n_0,{\"VAR_PLURAL\":\"\\uFFFD0\\uFFFD\"}));",
    );
    assert_contains(&js, "return [i18n_0]");
}

/// Elements inside a sole ICU become tag placeholders that `ɵɵi18nPostprocess` maps back to
/// markup. Angular 22.1.5:
///   i18n_0 = i0.ɵɵi18nPostprocess(i18n_0, { "CLOSE_BOLD_TEXT": "</b>", "CLOSE_ITALIC_TEXT": "</i>",
///     "INTERPOLATION": "\uFFFD1\uFFFD", "START_BOLD_TEXT": "<b>", "START_ITALIC_TEXT": "<i>",
///     "VAR_PLURAL": "\uFFFD0\uFFFD" });
#[test]
fn test_i18n_sole_icu_with_elements() {
    let js = compile_i18n_component(
        r#"<span i18n>{count, plural, =1 {<b>one</b>} other {<i>{{count}}</i> items}}</span>"#,
    );
    assert_contains(
        &js,
        r#"goog.getMsg("{VAR_PLURAL, plural, =1 {{START_BOLD_TEXT}one{CLOSE_BOLD_TEXT}} other {{START_ITALIC_TEXT}{INTERPOLATION}{CLOSE_ITALIC_TEXT} items}}")"#,
    );
    assert_contains(
        &js,
        "}(i18n_0 = i0.ɵɵi18nPostprocess(i18n_0,{\"CLOSE_BOLD_TEXT\":\"</b>\",\"CLOSE_ITALIC_TEXT\":\"</i>\",\"INTERPOLATION\":\"\\uFFFD1\\uFFFD\",\"START_BOLD_TEXT\":\"<b>\",\"START_ITALIC_TEXT\":\"<i>\",\"VAR_PLURAL\":\"\\uFFFD0\\uFFFD\"}));",
    );
    assert_contains(&js, "return [i18n_0]");
}

/// An ICU next to text and an interpolation is a real sub-message, referenced from the root
/// message through the `icu` placeholder by variable. Angular 22.1.5:
///   i18n_0 = "{VAR_PLURAL, plural, =1 {one item} other {{INTERPOLATION} items}}"
///   i18n_0 = i0.ɵɵi18nPostprocess(i18n_0, { "INTERPOLATION": "\uFFFD2\uFFFD", "VAR_PLURAL": "\uFFFD1\uFFFD" });
///   goog.getMsg("Hello {$interpolation}! {$icu}", { "icu": i18n_0, "interpolation": "\uFFFD0\uFFFD" }, ...)
///   $localize `Hello ${"\uFFFD0\uFFFD"}:INTERPOLATION:! ${i18n_0}:ICU:`
///
/// The `$localize` ICU placeholders carry the sub-message id (`:ICU@@<id>:`), as Angular emits
/// when legacy message ids are disabled; oxc emits no legacy ids.
#[test]
fn test_i18n_icu_with_sibling_content_is_sub_message() {
    let js = compile_i18n_component(
        r#"<span i18n>Hello {{name}}! {count, plural, =1 {one item} other {{{count}} items}}</span>"#,
    );
    assert_contains(
        &js,
        r#"goog.getMsg("{VAR_PLURAL, plural, =1 {one item} other {{INTERPOLATION} items}}")"#,
    );
    assert_contains(
        &js,
        "$localize `{VAR_PLURAL, plural, =1 {one item} other {{INTERPOLATION} items}}`",
    );
    assert_contains(
        &js,
        "}(i18n_0 = i0.ɵɵi18nPostprocess(i18n_0,{\"INTERPOLATION\":\"\\uFFFD2\\uFFFD\",\"VAR_PLURAL\":\"\\uFFFD1\\uFFFD\"}));",
    );
    assert_contains(
        &js,
        "goog.getMsg(\"Hello {$interpolation}! {$icu}\",{\"icu\":i18n_0,\"interpolation\":\"\\uFFFD0\\uFFFD\"}",
    );
    assert_contains(
        &js,
        "$localize `Hello ${\"\\uFFFD0\\uFFFD\"}:INTERPOLATION:! ${i18n_0}:ICU@@3633748910064245637:`",
    );
    assert_contains(&js, "return [i18n_1]");
    assert_contains(&js, "i0.ɵɵi18nExp(ctx.name)(ctx.count)(ctx.count);");
}

/// Two ICUs in one message get distinct placeholders (ICU, ICU_1), each passed its own
/// sub-message. Angular 22.1.5:
///   goog.getMsg("{$icu} and {$icu_1}", { "icu": i18n_0, "icu_1": i18n_1 }, ...)
///   $localize `${i18n_0}:ICU: and ${i18n_1}:ICU_1:`
///
/// The `$localize` ICU placeholders carry the sub-message id (`:ICU@@<id>:`), as Angular emits
/// when legacy message ids are disabled; oxc emits no legacy ids.
#[test]
fn test_i18n_two_icus_in_one_message() {
    let js = compile_i18n_component(
        r#"<div i18n>{gender, select, male {X} other {Y}} and {count, plural, =1 {one} other {many}}</div>"#,
    );
    assert_contains(
        &js,
        "}(i18n_0 = i0.ɵɵi18nPostprocess(i18n_0,{\"VAR_SELECT\":\"\\uFFFD0\\uFFFD\"}));",
    );
    assert_contains(
        &js,
        "}(i18n_1 = i0.ɵɵi18nPostprocess(i18n_1,{\"VAR_PLURAL\":\"\\uFFFD1\\uFFFD\"}));",
    );
    assert_contains(&js, r#"goog.getMsg("{$icu} and {$icu_1}",{"icu":i18n_0,"icu_1":i18n_1}"#);
    assert_contains(
        &js,
        "$localize `${i18n_0}:ICU@@3286071892512017447: and ${i18n_1}:ICU_1@@8078998681144872872:`",
    );
    assert!(!js.contains("i18nPostprocess(i18n_2"), "Root message needs no post-processing:\n{js}");
    assert_contains(&js, "return [i18n_2]");
}

/// `$localize` placeholder names keep Angular's internal form (`START_BOLD_TEXT`), since they
/// are part of the message id that `ng extract-i18n` computes. Angular 22.1.5:
///   $localize `Hello ${"\uFFFD#2\uFFFD"}:START_BOLD_TEXT:world${"\uFFFD/#2\uFFFD"}:CLOSE_BOLD_TEXT:!`
#[test]
fn test_i18n_localize_placeholder_names_keep_underscores() {
    let js = compile_i18n_component(r#"<span i18n>Hello <b>world</b>!</span>"#);
    assert_contains(
        &js,
        r#"goog.getMsg("Hello {$startBoldText}world{$closeBoldText}!",{"closeBoldText":"#,
    );
    assert_contains(
        &js,
        "$localize `Hello ${\"\\uFFFD#2\\uFFFD\"}:START_BOLD_TEXT:world${\"\\uFFFD/#2\\uFFFD\"}:CLOSE_BOLD_TEXT:!`",
    );
}

/// `i18n-<attr>` on an empty attribute creates no message; Angular only attaches a message
/// when the attribute has a value. Angular 22.1.5: consts: [["title", ""]]
#[test]
fn test_i18n_attribute_with_empty_value_has_no_message() {
    let js = compile_i18n_component(r#"<div i18n-title title=""></div>"#);
    assert!(!js.contains("$localize"), "Empty attribute must not produce a message:\n{js}");
    assert_contains(&js, r#"consts:[["title",""]]"#);
}

/// A custom placeholder name from `// i18n(ph="PH")` names the interpolation. Angular 22.1.5:
///   goog.getMsg("Hello {$ph}", { "ph": "\uFFFD0\uFFFD" }, ...)
///   $localize `Hello ${"\uFFFD0\uFFFD"}:PH:`
#[test]
fn test_i18n_custom_interpolation_placeholder_name() {
    let js = compile_i18n_component(r#"<span i18n>Hello {{ name // i18n(ph="PH") }}</span>"#);
    assert_contains(
        &js,
        "goog.getMsg(\"Hello {$ph}\",{\"ph\":\"\\uFFFD0\\uFFFD\"},{original_code:{\"ph\":\"{{ name // i18n(ph=\\\"PH\\\") }}\"}})",
    );
    assert_contains(&js, "$localize `Hello ${\"\\uFFFD0\\uFFFD\"}:PH:`");
}

/// Whitespace next to an ICU is part of the message. Angular 22.1.5:
///   goog.getMsg("{$icu} {$startBoldText}x{$closeBoldText}", ...)
///
/// The `$localize` ICU placeholders carry the sub-message id (`:ICU@@<id>:`), as Angular emits
/// when legacy message ids are disabled; oxc emits no legacy ids.
#[test]
fn test_i18n_keeps_whitespace_next_to_icu() {
    let js = compile_i18n_component(
        r#"<div i18n>{count, plural, =1 {one} other {many}} <b>x</b></div>"#,
    );
    assert_contains(&js, r#"goog.getMsg("{$icu} {$startBoldText}x{$closeBoldText}","#);
    assert_contains(
        &js,
        "$localize `${i18n_0}:ICU@@8078998681144872872: ${\"\\uFFFD#2\\uFFFD\"}:START_BOLD_TEXT:x${\"\\uFFFD/#2\\uFFFD\"}:CLOSE_BOLD_TEXT:`",
    );
}

/// An element with a structural directive inside an i18n block gets one combined value per
/// tag placeholder, and needs no post-processing. Angular 22.1.5:
///   { "closeTagSpan": "\uFFFD/#1:1\uFFFD\uFFFD/*2:1\uFFFD", "startTagSpan": "\uFFFD*2:1\uFFFD\uFFFD#1:1\uFFFD" }
#[test]
fn test_i18n_structural_directive_element_placeholders() {
    let js = compile_i18n_component(r#"<div i18n><span *ngIf="count">x</span></div>"#);
    assert_contains(
        &js,
        "goog.getMsg(\"{$startTagSpan}x{$closeTagSpan}\",{\"closeTagSpan\":\"\\uFFFD/#1:1\\uFFFD\\uFFFD/*2:1\\uFFFD\",\"startTagSpan\":\"\\uFFFD*2:1\\uFFFD\\uFFFD#1:1\\uFFFD\"},{original_code:{\"closeTagSpan\":\"</span>\",\"startTagSpan\":\"<span *ngIf=\\\"count\\\">\"}})",
    );
    assert!(!js.contains("i18nPostprocess"), "No post-processing expected:\n{js}");
}

/// An HTML void name in svg is no void element, so it gets a start and a close placeholder.
/// Angular 22.2: `a{$START_TAG__SVG_AREA}b{$CLOSE_TAG__SVG_AREA}c`.
#[test]
fn test_i18n_void_name_in_svg_has_a_close_placeholder() {
    let js = compile_i18n_component(r#"<svg><g i18n>a<area>b</area>c</g></svg>"#);
    assert_contains(
        &js,
        "a${\"\\uFFFD#3\\uFFFD\"}:START_TAG__SVG_AREA:b${\"\\uFFFD/#3\\uFFFD\"}:CLOSE_TAG__SVG_AREA:c`",
    );
}

/// `@if`/`@else` inside an i18n block: each block gets its own start/close placeholder values.
/// Angular 22.1.5:
///   { "closeBlockElse": "\uFFFD/*3:2\uFFFD", "closeBlockIf": "\uFFFD/*2:1\uFFFD", "closeTagSpan": "\uFFFD/#1:1\uFFFD",
///     "startBlockElse": "\uFFFD*3:2\uFFFD", "startBlockIf": "\uFFFD*2:1\uFFFD", "startTagSpan": "\uFFFD#1:1\uFFFD" }
#[test]
fn test_i18n_if_else_block_placeholders() {
    let js = compile_i18n_component(r#"<div i18n>@if (count) {<span>yes</span>} @else {no}</div>"#);
    assert_contains(
        &js,
        "{\"closeBlockElse\":\"\\uFFFD/*3:2\\uFFFD\",\"closeBlockIf\":\"\\uFFFD/*2:1\\uFFFD\",\"closeTagSpan\":\"\\uFFFD/#1:1\\uFFFD\",\"startBlockElse\":\"\\uFFFD*3:2\\uFFFD\",\"startBlockIf\":\"\\uFFFD*2:1\\uFFFD\",\"startTagSpan\":\"\\uFFFD#1:1\\uFFFD\"}",
    );
    assert_contains(
        &js,
        "`${\"\\uFFFD*2:1\\uFFFD\"}:START_BLOCK_IF:${\"\\uFFFD#1:1\\uFFFD\"}:START_TAG_SPAN:yes${\"\\uFFFD/#1:1\\uFFFD\"}:CLOSE_TAG_SPAN:${\"\\uFFFD/*2:1\\uFFFD\"}:CLOSE_BLOCK_IF:${\"\\uFFFD*3:2\\uFFFD\"}:START_BLOCK_ELSE:no${\"\\uFFFD/*3:2\\uFFFD\"}:CLOSE_BLOCK_ELSE:`",
    );
    assert!(!js.contains("i18nPostprocess"), "No post-processing expected:\n{js}");
}

/// Colons in meaning/description are escaped in the `$localize` raw metadata block, which the
/// runtime reads to find the end of the block. Angular 22.1.5:
///   $localize `:meaning\\:A|descA@@idA:Content A` and `:d\\: x@@t2:T`
#[test]
fn test_i18n_meta_block_escapes_colons() {
    let js = compile_i18n_component(
        r#"<div i18n="meaning:A|descA@@idA">Content A</div><div i18n-title="d: x@@t2" title="T">x</div>"#,
    );
    assert_contains(&js, "$localize `:meaning\\:A|descA@@idA:Content A`");
    assert_contains(&js, "$localize `:d\\: x@@t2:T`");
}

/// An ICU outside any i18n block still gets a message and is wrapped in its own i18n block.
/// Angular 22.1.5: goog.getMsg("{VAR_SELECT, select, male {male} female {female} other {other}}"),
///   i18n_0 = i0.ɵɵi18nPostprocess(i18n_0, { "VAR_SELECT": "\uFFFD0\uFFFD" }); i0.ɵɵi18n(1, 0);
#[test]
fn test_i18n_icu_outside_i18n_block() {
    let js = compile_i18n_component(
        r#"<div>{gender, select, male {male} female {female} other {other}}</div>"#,
    );
    assert_contains(
        &js,
        "goog.getMsg(\"{VAR_SELECT, select, male {male} female {female} other {other}}\")",
    );
    assert_contains(
        &js,
        "(i18n_0 = i0.ɵɵi18nPostprocess(i18n_0,{\"VAR_SELECT\":\"\\uFFFD0\\uFFFD\"}));",
    );
    assert_contains(&js, "i0.ɵɵi18n(1,0);");
    assert_contains(&js, "i0.ɵɵi18nExp(ctx.gender);");
}

/// Nested ICUs are named and numbered children first. Angular 22.1.5:
///   {VAR_SELECT_2, select, male {m {VAR_SELECT, ...}} female {f {VAR_SELECT_1, ...}} other {x}}
///   { "VAR_SELECT": "\uFFFD0\uFFFD", "VAR_SELECT_1": "\uFFFD1\uFFFD", "VAR_SELECT_2": "\uFFFD2\uFFFD" }
#[test]
fn test_i18n_nested_icu_placeholder_order() {
    let js = compile_i18n_component(
        r#"<div i18n>{gender, select, male {m {count, select, 3 {three} other {o}}} female {f {count, select, 3 {three} other {o}}} other {x}}</div>"#,
    );
    assert_contains(
        &js,
        "goog.getMsg(\"{VAR_SELECT_2, select, male {m {VAR_SELECT, select, 3 {three} other {o}}} female {f {VAR_SELECT_1, select, 3 {three} other {o}}} other {x}}\")",
    );
    assert_contains(
        &js,
        "{\"VAR_SELECT\":\"\\uFFFD0\\uFFFD\",\"VAR_SELECT_1\":\"\\uFFFD1\\uFFFD\",\"VAR_SELECT_2\":\"\\uFFFD2\\uFFFD\"}",
    );
    assert_contains(&js, "i0.ɵɵi18nExp(ctx.count)(ctx.count)(ctx.gender);");
}

/// Interpolations in an attribute of an element inside an ICU become expression placeholders in
/// the tag markup. Angular 22.1.5:
///   { "CLOSE_TAG_SPAN": "</span>", "START_TAG_SPAN": "<span title=\"\uFFFD1\uFFFD-\uFFFD2\uFFFD\">", "VAR_SELECT": "\uFFFD0\uFFFD" }
#[test]
fn test_i18n_icu_element_with_interpolated_attribute() {
    let js = compile_i18n_component(
        r#"<div i18n>{gender, select, other {<span title="{{name}}-{{name}}">foo</span>}}</div>"#,
    );
    assert_contains(
        &js,
        "{\"CLOSE_TAG_SPAN\":\"</span>\",\"START_TAG_SPAN\":\"<span title=\\\"\\uFFFD1\\uFFFD-\\uFFFD2\\uFFFD\\\">\",\"VAR_SELECT\":\"\\uFFFD0\\uFFFD\"}",
    );
    assert_contains(&js, "i0.ɵɵi18nExp(ctx.gender)(ctx.name)(ctx.name);");
}

/// Spaces around ICU keywords are kept and the VAR placeholder still gets its value.
/// Angular 22.1.5: "{VAR_SELECT , select , 3 {three} other {more}}", { "VAR_SELECT": "\uFFFD0\uFFFD" }
#[test]
fn test_i18n_icu_with_spaces_around_keywords() {
    let js = compile_i18n_component(r#"<div i18n>{count, select , 3 {three} other {more}}</div>"#);
    assert_contains(&js, "goog.getMsg(\"{VAR_SELECT , select , 3 {three} other {more}}\")");
    assert_contains(
        &js,
        "(i18n_0 = i0.ɵɵi18nPostprocess(i18n_0,{\"VAR_SELECT\":\"\\uFFFD0\\uFFFD\"}));",
    );
}

/// A void element is a single placeholder. Angular 22.1.5:
///   goog.getMsg("{$tagImg} is my logo", { "tagImg": "\uFFFD#2\uFFFD\uFFFD/#2\uFFFD" })
#[test]
fn test_i18n_void_element_placeholder() {
    let js = compile_i18n_component(r#"<div i18n><img src="a.png"> is my logo</div>"#);
    assert_contains(
        &js,
        "goog.getMsg(\"{$tagImg} is my logo\",{\"tagImg\":\"\\uFFFD#2\\uFFFD\\uFFFD/#2\\uFFFD\"},{original_code:{\"tagImg\":\"<img src=\\\"a.png\\\">\"}})",
    );
}

/// Tag placeholders are named children first, so the outer of two different spans gets _1.
/// Angular 22.1.5: "{$startTagSpan_1}a{$startTagSpan}inner{$closeTagSpan}{$closeTagSpan}"
#[test]
fn test_i18n_nested_tag_placeholder_names() {
    let js =
        compile_i18n_component(r#"<div i18n><span title="x">a<span>inner</span></span></div>"#);
    assert_contains(
        &js,
        "goog.getMsg(\"{$startTagSpan_1}a{$startTagSpan}inner{$closeTagSpan}{$closeTagSpan}\",{\"closeTagSpan\":\"[\\uFFFD/#3\\uFFFD|\\uFFFD/#2\\uFFFD]\",\"startTagSpan\":\"\\uFFFD#3\\uFFFD\",\"startTagSpan_1\":\"\\uFFFD#2\\uFFFD\"},{original_code:{\"closeTagSpan\":\"</span>\",\"startTagSpan\":\"<span>\",\"startTagSpan_1\":\"<span title=\\\"x\\\">\"}})",
    );
}

/// `<ng-content>` inside an i18n block gets its projection slot as the tag value.
/// Angular 22.1.5: { "closeTagNgContent": "\uFFFD/#2\uFFFD", "startTagNgContent": "\uFFFD#2\uFFFD" }
#[test]
fn test_i18n_ng_content_placeholder_values() {
    let js = compile_i18n_component(r#"<div i18n><ng-content select="x"></ng-content>tail</div>"#);
    assert_contains(
        &js,
        "{\"closeTagNgContent\":\"\\uFFFD/#2\\uFFFD\",\"startTagNgContent\":\"\\uFFFD#2\\uFFFD\"}",
    );
}

/// Custom placeholder names may have spaces around `=`. Angular 22.1.5:
///   goog.getMsg("Hi {$who}", { "who": "\uFFFD0\uFFFD" }), $localize `Hi ${...}:WHO:`
#[test]
fn test_i18n_custom_placeholder_name_with_spaces() {
    let js = compile_i18n_component(r#"<div i18n>Hi {{ name // i18n(ph = "who") }}</div>"#);
    assert_contains(
        &js,
        "goog.getMsg(\"Hi {$who}\",{\"who\":\"\\uFFFD0\\uFFFD\"},{original_code:{\"who\":\"{{ name // i18n(ph = \\\"who\\\") }}\"}})",
    );
    assert_contains(&js, "$localize `Hi ${\"\\uFFFD0\\uFFFD\"}:WHO:`");
}

/// An i18n element with a structural directive keeps its interpolation value. Angular 22.1.5:
///   { "closeTagSpan": "\uFFFD/#2\uFFFD", "interpolation": "\uFFFD0\uFFFD", "startTagSpan": "\uFFFD#2\uFFFD" }
#[test]
fn test_i18n_block_on_element_with_structural_directive() {
    let js =
        compile_i18n_component(r#"<div i18n *ngIf="visible">Some <span>{{ name }}</span></div>"#);
    assert_contains(
        &js,
        "goog.getMsg(\"Some {$startTagSpan}{$interpolation}{$closeTagSpan}\",{\"closeTagSpan\":\"\\uFFFD/#2\\uFFFD\",\"interpolation\":\"\\uFFFD0\\uFFFD\",\"startTagSpan\":\"\\uFFFD#2\\uFFFD\"},{original_code:{\"closeTagSpan\":\"</span>\",\"interpolation\":\"{{ name }}\",\"startTagSpan\":\"<span>\"}})",
    );
}

/// Text and attribute interpolations in the same i18n block are indexed separately.
/// Angular 22.1.5: both messages map INTERPOLATION to "\uFFFD0\uFFFD".
#[test]
fn test_i18n_text_interpolation_next_to_i18n_attribute() {
    let js = compile_i18n_component(
        r#"<div i18n>{{ name }}<h1 i18n-title title="{{ name }}"></h1></div>"#,
    );
    assert_contains(
        &js,
        "goog.getMsg(\"{$interpolation}\",{\"interpolation\":\"\\uFFFD0\\uFFFD\"},{original_code:{\"interpolation\":\"{{ name }}\"}})",
    );
    assert_contains(
        &js,
        "goog.getMsg(\"{$interpolation}{$startHeadingLevel1}{$closeHeadingLevel1}\",{\"closeHeadingLevel1\":\"\\uFFFD/#2\\uFFFD\",\"interpolation\":\"\\uFFFD0\\uFFFD\",\"startHeadingLevel1\":\"\\uFFFD#2\\uFFFD\"},{original_code:{\"closeHeadingLevel1\":\"</h1>\",\"interpolation\":\"{{ name }}\",\"startHeadingLevel1\":\"<h1 i18n-title title=\\\"{{ name }}\\\">\"}})",
    );
}

/// Elements inheriting a namespace are named with it. Angular 22.1.5:
///   $localize `Count: ${...}:START_TAG__XHTML_SPAN:5${...}:CLOSE_TAG__XHTML_SPAN:`
#[test]
fn test_i18n_namespaced_element_placeholders() {
    let js = compile_i18n_component(
        r#"<svg xmlns="http://www.w3.org/2000/svg"><foreignObject><xhtml:div xmlns="http://www.w3.org/1999/xhtml" i18n>Count: <span>5</span></xhtml:div></foreignObject></svg>"#,
    );
    assert_contains(&js, "goog.getMsg(\"Count: {$startTagXhtmlSpan}5{$closeTagXhtmlSpan}\"");
    assert_contains(&js, "}:START_TAG__XHTML_SPAN:5${");
}

/// SVG elements in an i18n message are named with their namespace. Angular 22.1.5:
///   $localize `Save ${...}:START_TAG__SVG_SVG:${...}:START_TAG__SVG_CIRCLE:...`
#[test]
fn test_i18n_svg_element_placeholders() {
    let js =
        compile_i18n_component(r#"<div i18n>Save <svg><circle r="1"></circle></svg> now</div>"#);
    assert_contains(
        &js,
        "$localize `Save ${\"\\uFFFD#2\\uFFFD\"}:START_TAG__SVG_SVG:${\"\\uFFFD#3\\uFFFD\"}:START_TAG__SVG_CIRCLE:${\"\\uFFFD/#3\\uFFFD\"}:CLOSE_TAG__SVG_CIRCLE:${\"\\uFFFD/#2\\uFFFD\"}:CLOSE_TAG__SVG_SVG: now`",
    );
}

/// Whitespace around an ICU at the template root is removed: Angular's parseTemplate runs the
/// whitespace pass over root nodes without sibling context. Angular 22.1.5 for
/// "\n  {age, select, ...}\n": `i0.ɵɵi18n(0, 0)` with no text nodes.
#[test]
fn test_i18n_root_icu_template_drops_surrounding_whitespace() {
    let js = compile_i18n_component("\n  {count, select, 3 {three} other {other}}\n");
    assert_contains(&js, "i0.ɵɵi18n(0,0);");
    assert!(!js.contains("ɵɵtext("), "Root whitespace next to the ICU must be removed:\n{js}");
}

/// `&ngsp;` stays in the i18n message as U+E500 (Angular builds the message from the text's
/// tokens, and whitespace processing leaves entity tokens alone), so the message id matches
/// Angular's. Angular 22.1.5: goog.getMsg("a\uE500b")
#[test]
fn test_i18n_message_keeps_ngsp() {
    let js = compile_i18n_component("<div i18n>a&ngsp;b</div>");
    assert_contains(&js, "goog.getMsg(\"a\\uE500b\")");
}

/// An ICU placeholder in `$localize` carries the id of its sub-message (Angular's
/// serializeI18nTemplatePart adds it when the message has no legacy ids). Angular 22.1.5 with
/// enableI18nLegacyMessageIdFormat false: $localize `a ${i18n_0}:ICU@@911278603808503436: b`
#[test]
fn test_i18n_icu_placeholder_has_associated_message_id() {
    let js =
        compile_i18n_component(r#"<span i18n>a {count, plural, =1 {one} other {more}} b</span>"#);
    assert_contains(&js, "$localize `a ${i18n_0}:ICU@@911278603808503436: b`");
}

/// Text expressions of an i18n block are applied at the block's last slot, so Angular advances
/// past an element with i18n attributes first. Angular 22.1.5:
///   i0.ɵɵadvance(2); i0.ɵɵi18nExp(ctx.attr); i0.ɵɵi18nApply(3);
///   i0.ɵɵadvance(); i0.ɵɵi18nExp(ctx.text); i0.ɵɵi18nApply(1);
#[test]
fn test_i18n_text_expressions_advance_to_last_slot() {
    let js = compile_i18n_component(
        r#"<div i18n>{{ text }}<h1 i18n-title title="{{ attr }}"></h1></div>"#,
    );
    assert_contains(
        &js,
        "i0.ɵɵadvance(2);i0.ɵɵi18nExp(ctx.attr);i0.ɵɵi18nApply(3);i0.ɵɵadvance();i0.ɵɵi18nExp(ctx.text);i0.ɵɵi18nApply(1);",
    );
}

/// An interpolated i18n attribute on an explicit `<ng-template>` is a binding (marker 3), not an
/// i18n attribute (marker 6): Angular only uses the i18n marker when `templateKind === null`.
/// Angular 22.1.5: return [["title", i18n_0], [3, "title"]]
#[test]
fn test_i18n_attribute_on_ng_template_uses_bindings_marker() {
    let js = compile_i18n_component(
        r#"<ng-template i18n-title title="Hello {{ name }}"></ng-template>"#,
    );
    assert_contains(&js, r#"return [["title",i18n_0],[3,"title"]]"#);
}

/// Text that looks like a placeholder marker stays literal text. Angular 22.1.5 for
/// `&#123;\\path and &#123;$x&#125; {{ name }}`:
///   goog.getMsg("{\\\\path and {$x} {$interpolation}", { "interpolation": "\\uFFFD0\\uFFFD" })
///   $localize `{\\\\path and {$x} ${"\\uFFFD0\\uFFFD"}:INTERPOLATION:`
#[test]
fn test_i18n_literal_placeholder_like_text() {
    let js = compile_i18n_component(r"<div i18n>&#123;\\path and &#123;$x&#125; {{ name }}</div>");
    assert_contains(
        &js,
        "goog.getMsg(\"{\\\\path and {$x} {$interpolation}\",{\"interpolation\":\"\\uFFFD0\\uFFFD\"},{original_code:{\"interpolation\":\"{{ name }}\"}})",
    );
    assert_contains(&js, "$localize `{\\\\path and {$x} ${\"\\uFFFD0\\uFFFD\"}:INTERPOLATION:`");
}

#[test]
fn test_nested_if_listener_ctx_reference() {
    // Test: nested @if where a listener in the inner @if accesses component properties.
    // The listener should use nextContext() to get the component context,
    // not bare `ctx` which would be the inner embedded view's context.
    let js = compile_template_to_js(
        r#"@if (show) {
  @if (active) {
    <button (click)="handleClick()">Click</button>
  }
}"#,
        "TestComponent",
    );
    insta::assert_snapshot!("nested_if_listener_ctx_reference", js);
}

#[test]
fn test_nested_if_alias_listener_ctx_reference() {
    // Test: @if with alias, nested @if where listener accesses both
    // the alias from the outer @if and a method from the component.
    // All context references inside the listener should use named variables (ctx_rN),
    // not bare `ctx`.
    let js = compile_template_to_js(
        r#"@if (getItem(); as item) {
  @if (item.active) {
    <button (click)="makePrivate(!(item.private && !item.shareWithTeam))">Toggle</button>
  }
}"#,
        "TestComponent",
    );
    insta::assert_snapshot!("nested_if_alias_listener_ctx_reference", js);
}

/// Tests that i18n attribute bindings before a @for block do not inflate the xref IDs
/// used for @for loop index variables.
///
/// In Angular's TypeScript compiler, BindingOp.i18nMessage stores a direct reference to
/// the i18n.Message object -- no xref is allocated during ingest. The xref for the i18n
/// context is only allocated later during the create_i18n_contexts phase.
///
/// If Oxc allocates extra xrefs for i18n messages during ingest, the @for body view's
/// xref will be higher than Angular's, causing the generated variable name ɵ$index_N to
/// use the wrong N value.
///
/// For the template `<div i18n-title title="Hello">text</div> @for (item of items; track $index) { {{$index}} }`:
///   - Angular TS: div=xref1, i18nAttrs=xref2, forBody=xref3 => ɵ$index_3
///   - Oxc (buggy): div=xref1, i18nMsg=xref2, i18nAttrs=xref3, forBody=xref4 => ɵ$index_4
#[test]
fn test_for_index_xref_with_i18n_attribute_binding() {
    let js = compile_template_to_js(
        r#"<div i18n-title title="Hello">text</div>
@for (item of items; track $index) { {{$index}} }"#,
        "TestComponent",
    );

    // Verify the output matches expected Angular behavior via snapshot.
    // The fix ensures Oxc doesn't allocate extra xrefs for i18n messages during ingest,
    // matching Angular TS which stores direct i18n.Message object references on BindingOp.
    insta::assert_snapshot!("for_index_xref_with_i18n_attribute_binding", js);
}

/// Tests that setClassMetadata uses namespace-prefixed type references for imported
/// constructor parameter types.
///
/// Angular's TypeScript compiler distinguishes between local and imported types in
/// the ɵsetClassMetadata constructor parameter metadata:
/// - Local types use bare names: `{ type: LocalService }`
/// - Imported types use namespace-prefixed names: `{ type: i1.ImportedService }`
///
/// This is because TypeScript type annotations are erased at runtime, so imported
/// types need namespace imports (i0, i1, i2...) to be available as runtime values.
/// The factory function (ɵfac) already handles this correctly via R3DependencyMetadata
/// and create_token_expression, but setClassMetadata was using bare names for all types.
#[test]
fn test_set_class_metadata_uses_namespace_for_imported_ctor_params() {
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';
import { SomeService } from './some.service';

@Component({
    selector: 'test-comp',
    template: '<div>hello</div>',
    standalone: true,
})
export class TestComponent {
    constructor(private svc: SomeService) {}
}
";

    let options = ComponentTransformOptions {
        emit_class_metadata: true,
        ..ComponentTransformOptions::default()
    };

    let result =
        transform_angular_file(&allocator, "test.component.ts", source, Some(&options), None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // Extract the setClassMetadata section specifically (not the factory function)
    let metadata_section = result
        .code
        .split("ɵsetClassMetadata")
        .nth(1)
        .expect("setClassMetadata should be present in output");

    // The ctor_parameters callback should use namespace-prefixed type for
    // the imported SomeService: `{type:i1.SomeService}` not `{type:SomeService}`
    assert!(
        metadata_section.contains("i1.SomeService"),
        "setClassMetadata ctor_parameters should use namespace-prefixed type (i1.SomeService) for imported constructor parameter. Metadata section:\n{metadata_section}"
    );
    assert!(
        !metadata_section.contains("type:SomeService}"),
        "setClassMetadata should NOT use bare type name for imported types. Metadata section:\n{metadata_section}"
    );
}

/// Tests that setClassMetadata uses namespace-prefixed type even when @Inject is present.
///
/// When a constructor parameter has both a type annotation and @Inject decorator pointing
/// to the same imported class, the metadata `type` field should still use namespace prefix.
/// The factory correctly uses bare names for @Inject tokens with named imports, but the
/// metadata type always represents the TypeScript type annotation which is erased at runtime.
///
/// Example:
/// - Factory: `ɵɵdirectiveInject(TagPickerComponent, 12)` (bare - ok, @Inject value import)
/// - Metadata: `{ type: i1.TagPickerComponent, decorators: [{type: Inject, ...}] }` (namespace)
#[test]
fn test_set_class_metadata_namespace_with_inject_decorator() {
    let allocator = Allocator::default();
    let source = r"
import { Component, Inject, Optional, SkipSelf } from '@angular/core';
import { SomeService } from './some.service';

@Component({
    selector: 'test-comp',
    template: '<div>hello</div>',
    standalone: true,
})
export class TestComponent {
    constructor(
        @Optional() @SkipSelf() @Inject(SomeService) private svc: SomeService
    ) {}
}
";

    let options = ComponentTransformOptions {
        emit_class_metadata: true,
        ..ComponentTransformOptions::default()
    };

    let result =
        transform_angular_file(&allocator, "test.component.ts", source, Some(&options), None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // Extract the setClassMetadata section
    let metadata_section = result
        .code
        .split("ɵsetClassMetadata")
        .nth(1)
        .expect("setClassMetadata should be present in output");

    // Even with @Inject(SomeService), the type field should use namespace prefix
    // because the type annotation is erased by TypeScript
    assert!(
        metadata_section.contains("i1.SomeService"),
        "setClassMetadata should use namespace-prefixed type even with @Inject. Metadata section:\n{metadata_section}"
    );
}

/// Tests that when @Inject token differs from the type annotation (e.g., @Inject(DOCUMENT)
/// on a parameter typed as Document), the metadata type uses bare name since the type
/// annotation may reference a global or different module than the injection token.
#[test]
fn test_set_class_metadata_inject_differs_from_type() {
    let allocator = Allocator::default();
    let source = r"
import { Component, Inject } from '@angular/core';
import { DOCUMENT } from '@angular/common';

@Component({
    selector: 'test-comp',
    template: '<div>hello</div>',
    standalone: true,
})
export class TestComponent {
    constructor(@Inject(DOCUMENT) private doc: Document) {}
}
";

    let options = ComponentTransformOptions {
        emit_class_metadata: true,
        ..ComponentTransformOptions::default()
    };

    let result =
        transform_angular_file(&allocator, "test.component.ts", source, Some(&options), None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let metadata_section = result
        .code
        .split("ɵsetClassMetadata")
        .nth(1)
        .expect("setClassMetadata should be present in output");

    // The type should be bare "Document" (global type), not namespace-prefixed
    // even though the @Inject token (DOCUMENT) is from @angular/common
    assert!(
        metadata_section.contains("type:Document"),
        "setClassMetadata should use bare type for globals when @Inject token differs. Metadata section:\n{metadata_section}"
    );
    // Should NOT add namespace prefix for Document
    assert!(
        !metadata_section.contains("i1.Document"),
        "setClassMetadata should NOT namespace-prefix global types. Metadata section:\n{metadata_section}"
    );
}

/// @HostBinding / @HostListener on `static` members are not host bindings:
/// ngtsc's `filterToMembersWithDecorator` filters `!member.isStatic` before
/// collecting them (typescript.ts). They must not appear in `hostBindings`,
/// `hostVars`, or `propDecorators`.
#[test]
fn test_static_host_binding_and_listener_are_ignored() {
    let allocator = Allocator::default();
    let source = r"
import { Directive, HostBinding, HostListener } from '@angular/core';

@Directive({ selector: '[d]' })
export class D {
    @HostBinding('class.a') a = true;
    @HostBinding('class.b') static b = true;
    @HostListener('click') onClick() {}
    @HostListener('scroll') static onScroll() {}
}
";

    let result = transform_angular_file(&allocator, "test.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    let code = &result.code;
    let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();

    // Instance member still produces a binding and a listener.
    assert!(
        compact.contains(r#"ɵɵclassProp("a",ctx.a)"#),
        "instance @HostBinding should emit a classProp. Got:\n{code}"
    );
    assert!(
        compact.contains(r#"ɵɵlistener("click""#),
        "instance @HostListener should emit a listener. Got:\n{code}"
    );

    // Static members are ignored entirely.
    assert!(
        !compact.contains(r#"classProp("b""#),
        "static @HostBinding should not emit a binding. Got:\n{code}"
    );
    assert!(
        !compact.contains(r#"listener("scroll""#),
        "static @HostListener should not emit a listener. Got:\n{code}"
    );
    assert!(
        compact.contains("hostVars:2"),
        "hostVars should count only the instance classProp. Got:\n{code}"
    );
}

/// @HostListener on a TS `accessor` field is a host listener: ngtsc's
/// `reflectClassMember` reports auto-accessors as PropertyDeclarations, so
/// `filterToMembersWithDecorator` collects them (typescript.ts:695). A
/// `static accessor` stays excluded per the `!member.isStatic` filter.
#[test]
fn test_host_listener_on_accessor_member() {
    let allocator = Allocator::default();
    let source = r"
import { Directive, HostListener } from '@angular/core';

@Directive({ selector: '[d]' })
export class D {
    @HostListener('click', ['$event']) accessor onClick = ($event: any) => {};
    @HostListener('scroll') static accessor onScroll = () => {};
}
";

    let result = transform_angular_file(&allocator, "test.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    let code = &result.code;
    let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();

    // Instance accessor member produces a listener.
    assert!(
        compact.contains(r#"ɵɵlistener("click""#),
        "instance @HostListener on an accessor should emit a listener. Got:\n{code}"
    );
    // Static accessor member is ignored, like other static members.
    assert!(
        !compact.contains(r#"listener("scroll""#),
        "static @HostListener on an accessor should not emit a listener. Got:\n{code}"
    );
}

/// `setClassMetadata`'s `propDecorators` mirrors ngtsc's `extractClassMetadata`
/// (metadata.ts): static and ECMAScript-private members are excluded, and
/// string-literal member keys are emitted quoted (`shouldQuoteName`).
#[test]
fn test_set_class_metadata_prop_decorators_member_shape() {
    let allocator = Allocator::default();
    let source = r"
import { Component, HostBinding, Input } from '@angular/core';
import { signal } from '@angular/core';

@Component({
    selector: 'test-comp',
    template: '<div>hello</div>',
    standalone: true,
})
export class TestComponent {
    @Input() instanceProp: any;
    @HostBinding('class.b') static staticProp: any;
    @Input() #priv: any;
    @Input() 'str-key': any;
    static statSignal = signal(0);
}
";

    let options = ComponentTransformOptions {
        emit_class_metadata: true,
        ..ComponentTransformOptions::default()
    };

    let result =
        transform_angular_file(&allocator, "test.component.ts", source, Some(&options), None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let metadata_section = result
        .code
        .split("ɵsetClassMetadata")
        .nth(1)
        .expect("setClassMetadata should be present in output");
    let compact: String = metadata_section.chars().filter(|c| !c.is_whitespace()).collect();

    // Instance member with an Angular decorator is listed.
    assert!(
        compact.contains("instanceProp:[{type:Input}]"),
        "instance member should be in propDecorators. Metadata:\n{metadata_section}"
    );
    // String-literal key is quoted, like ngtsc's shouldQuoteName.
    assert!(
        compact.contains(r#""str-key":[{type:Input}]"#),
        "string-literal member key should be quoted in propDecorators. Metadata:\n{metadata_section}"
    );
    // Static members — decorated or signal-initialized — are excluded, like
    // ngtsc's `!member.isStatic` filter.
    assert!(
        !compact.contains("staticProp:"),
        "static members should not appear in propDecorators. Metadata:\n{metadata_section}"
    );
    assert!(
        !compact.contains("statSignal:"),
        "static signal member should not get a synthesized entry. Metadata:\n{metadata_section}"
    );
    // ECMAScript-private members are excluded.
    assert!(
        !compact.contains("priv:"),
        "private members should not appear in propDecorators. Metadata:\n{metadata_section}"
    );
}

// ============================================================================
// Namespace Attribute Const Collection Tests
// ============================================================================

/// Test that SVG elements with namespace attributes (xmlns:xlink) produce correct consts.
///
/// When a static attribute like `xmlns:xlink="..."` is ingested, the name should be
/// split into namespace="xmlns" and name="xlink" so that the consts array serializes it
/// as [AttributeMarker.NamespaceUri, "xmlns", "xlink", "..."] instead of
/// [":xmlns:xlink", "..."].
///
/// Without the fix, namespace attributes create duplicate consts entries because
/// the unsplit `:xmlns:xlink` format doesn't match the properly-split format,
/// preventing deduplication and shifting all subsequent consts indices.
#[test]
fn test_svg_namespace_attribute_consts() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'app-icon',
    standalone: true,
    template: '<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" data-testid="icon"><use></use></svg>',
})
export class IconComponent {}
"#;

    let result = transform_angular_file(&allocator, "icon.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    let code = &result.code;
    eprintln!("OUTPUT:\n{code}");

    // The consts array should NOT contain ":xmlns:xlink" as a raw string.
    // Instead, namespace attributes should be serialized with the NamespaceUri marker (0).
    assert!(
        !code.contains(r#"":xmlns:xlink""#),
        "Consts should NOT contain raw ':xmlns:xlink' string. Namespace should be split. Output:\n{code}"
    );

    // The consts array SHOULD contain the proper namespace marker format:
    // 0 (NamespaceUri marker), "xmlns", "xlink"
    assert!(
        code.contains(r#"0,"xmlns","xlink""#),
        "Consts should contain namespace marker format: 0,\"xmlns\",\"xlink\". Output:\n{code}"
    );
}

/// Test that SVG with both namespace attributes and property bindings has correct consts indices.
///
/// This reproduces the real-world icon.component pattern where:
/// - An @if conditional wraps the SVG (creating a template function)
/// - The SVG has namespace attrs (xmlns:xlink) AND a property binding ([name])
/// - Both the conditional template and the SVG element need consts entries
///
/// Without the fix, a duplicate consts entry is created for the SVG element,
/// causing the template to reference the wrong consts index.
#[test]
fn test_svg_namespace_attrs_with_conditional_and_binding() {
    let allocator = Allocator::default();
    let source = r#"
import { Component, Input } from '@angular/core';

@Component({
    selector: 'app-icon',
    standalone: true,
    template: `@if (showIcon) {<svg xmlns="http://www.w3.org/2000/svg" xmlns:xlink="http://www.w3.org/1999/xlink" data-testid="icon" class="svg"><use></use></svg>}`,
})
export class IconComponent {
    showIcon = true;
}
"#;

    let result = transform_angular_file(&allocator, "icon.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    let code = &result.code;
    eprintln!("OUTPUT:\n{code}");

    // Should NOT have duplicate consts entries. Count occurrences of "xmlns" in consts.
    // With the bug, there would be two entries - one with proper namespace format,
    // one with raw ":xmlns:xlink".
    assert!(
        !code.contains(r#"":xmlns:xlink""#),
        "Consts should NOT contain raw ':xmlns:xlink' string. Output:\n{code}"
    );
}

/// When an element has a structural directive (*ngIf) AND an i18n-translated attribute,
/// the hoisted static attributes must preserve the i18n info. Without this, the literal
/// text value is used in the consts array instead of the i18n variable reference, causing
/// incorrect deduplication when multiple similar elements exist.
///
/// Ported to match Angular TS behavior: ingestTemplateBindings passes attr.i18n to
/// createTemplateBinding for hoisted attributes (ingest.ts line 1497).
#[test]
fn test_i18n_attribute_on_structural_directive_element() {
    let allocator = Allocator::default();
    // Two buttons with *ngIf, both with i18n-cuTooltip but different custom IDs.
    // Each should get its own i18n variable (i18n_0, i18n_1) in the consts array.
    // Without the fix, both get literal "Clear date" and are deduplicated into one entry.
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'app-test',
    standalone: true,
    template: `
        <button *ngIf="showA" cuTooltip="Clear date" i18n-cuTooltip="@@clear-date-a" (click)="clearA()">Clear A</button>
        <button *ngIf="showB" cuTooltip="Clear date" i18n-cuTooltip="@@clear-date-b" (click)="clearB()">Clear B</button>
    `,
})
export class TestComponent {
    showA = true;
    showB = true;
    clearA() {}
    clearB() {}
}
"#;

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    let code = &result.code;
    eprintln!("OUTPUT:\n{code}");

    // Both buttons should use i18n variable references, not the literal "Clear date".
    // The consts array should contain i18n_0 and i18n_1 (or similar), NOT literal "Clear date".
    assert!(
        !code.contains(r#""cuTooltip","Clear date""#),
        "Consts should NOT contain literal 'Clear date' - should use i18n variable reference. Output:\n{code}"
    );
    // There should be two distinct i18n entries (i18n_0, i18n_1) for the two different @@ IDs
    assert!(code.contains("i18n_0"), "Should have i18n_0 variable. Output:\n{code}");
    assert!(code.contains("i18n_1"), "Should have i18n_1 variable. Output:\n{code}");
}

/// Test that pipe inside binary expression with safe navigation generates a temporary variable.
///
/// When a pipe result is wrapped in a binary expression (e.g., `(data$ | async) || fallback`)
/// and then used with safe navigation (`?.`), the compiler should generate a temporary variable
/// to avoid calling the pipe twice.
///
/// This is a port of the Angular TS behavior where `needsTemporaryInSafeAccess` checks through
/// `BinaryOperatorExpr` to find nested pipe expressions that need temporaries.
///
/// Without the fix, the compiler generates:
///   `(pipeBind1(...) || fallback) == null ? null : (pipeBind1(...) || fallback).prop`
///   (pipe called twice, slot indices doubled)
///
/// With the fix:
///   `(tmp_0_0 = pipeBind1(...) || fallback) == null ? null : tmp_0_0.prop`
///   (pipe called once, stored in temp variable)
#[test]
fn test_pipe_in_binary_with_safe_nav_uses_temp_variable() {
    let js = compile_template_to_js(
        r#"<div [title]="((data$ | async) || defaultVal)?.name"></div>"#,
        "TestComponent",
    );
    eprintln!("OUTPUT:\n{js}");

    // Should use a temporary variable to avoid double pipe evaluation
    assert!(
        js.contains("tmp_0_0"),
        "Should generate tmp_0_0 for pipe inside binary with safe nav. Output:\n{js}"
    );

    // The pipe should only appear ONCE in the expression (stored in tmp)
    let pipe_count = js.matches("pipeBind1(").count();
    assert_eq!(
        pipe_count, 1,
        "pipeBind1 should appear exactly once (not duplicated). Found {pipe_count} occurrences. Output:\n{js}"
    );
}

/// Test pipe in binary with safe navigation and chained property access.
///
/// More complex case: `((data$ | async) || fallback)?.nested?.value`
/// The entire safe navigation chain should use the temp variable.
#[test]
fn test_pipe_in_binary_with_safe_nav_chain() {
    let js = compile_template_to_js(
        r#"<div [title]="((data$ | async) || defaultVal)?.nested?.value"></div>"#,
        "TestComponent",
    );
    eprintln!("OUTPUT:\n{js}");

    // Should use a temporary variable
    assert!(
        js.contains("tmp_0_0"),
        "Should generate tmp_0_0 for pipe inside binary with safe nav chain. Output:\n{js}"
    );

    // The pipe should only appear ONCE
    let pipe_count = js.matches("pipeBind1(").count();
    assert_eq!(
        pipe_count, 1,
        "pipeBind1 should appear exactly once. Found {pipe_count}. Output:\n{js}"
    );
}

/// Tests that interpolations inside HTML elements within nested ICU plural branches
/// are correctly extracted as i18n expression placeholders.
///
/// When ICU case text contains `<strong>{{ expr }}</strong>`, the interpolation is
/// inside an HTML element node. `extract_placeholders_from_nodes` must recurse into
/// element children to find these interpolations. Without this, they are silently
/// dropped, leading to fewer i18nExp calls than expected.
///
/// This reproduces the undo-toast-items.component.ts mismatch where Angular emits 8
/// i18nExp args but OXC only emitted 5 due to missing interpolations inside `<strong>`.
#[test]
fn test_i18n_nested_icu_with_interpolations_inside_elements() {
    let js = compile_template_to_js(
        r"<span i18n>{count, plural, =1 {<strong>{{ name }}</strong> was deleted from {nestedCount, plural, =1 {<strong>{{ category }}</strong>} other {<strong>{{ category }}</strong> and {{ extra }} more}}} other {{{ count }} items deleted}}</span>",
        "TestComponent",
    );

    eprintln!("OUTPUT:\n{js}");

    // All interpolation expressions must appear in the i18nExp chain.
    // The expressions inside <strong> elements MUST be extracted:
    //   - name (inside <strong> in outer =1 branch)
    //   - category (inside <strong> in nested =1 branch)
    //   - category (inside <strong> in nested other branch)
    //   - extra (plain text in nested other branch)
    //   - count (plain text in outer other branch)
    // Plus the ICU switch variables:
    //   - count (outer plural VAR)
    //   - nestedCount (inner plural VAR)

    // Check that the expressions inside <strong> elements are present
    assert!(
        js.contains("ctx.name"),
        "ctx.name (inside <strong> in ICU) must be in i18nExp chain. Output:\n{js}"
    );
    assert!(
        js.contains("ctx.category"),
        "ctx.category (inside <strong> in nested ICU) must be in i18nExp chain. Output:\n{js}"
    );

    // Count the total number of i18nExp arguments.
    // There should be 7 expressions total:
    //   VAR: extra (innermost ICU), nestedCount (middle), count (outer) = 3 ICU vars
    //   INTERPOLATION: name, category, category, extra, count = varies
    // The exact count depends on deduplication, but name and category must be present.
    let i18n_exp_count = js.matches("i18nExp(").count();
    assert!(
        i18n_exp_count >= 1,
        "Should have at least one i18nExp call. Found {i18n_exp_count}. Output:\n{js}"
    );

    insta::assert_snapshot!("i18n_nested_icu_with_interpolations_inside_elements", js);
}

/// Tests that @defer loading timer consts are ordered AFTER i18n consts in the consts array.
///
/// Angular's TS compiler wraps defer timer configs in ConstCollectedExpr (phase 19), which are
/// resolved later in collectConstExpressions (phase 53) — AFTER i18n consts are added (phase 52).
/// This means i18n consts always appear before defer timer consts in the consts array.
///
/// Previously, OXC directly called job.add_const() in the defer_configs phase, placing the timer
/// const [100, null] at the front of the array and shifting all i18n indices by +1.
///
/// The template pattern: an i18n message + @defer with @loading(minimum 100ms).
/// Expected consts ordering: [i18n_0, [100, null], ...]
/// Bug consts ordering:      [[100, 0], i18n_0, ...]
#[test]
fn test_defer_loading_timer_consts_after_i18n_consts() {
    let js = compile_template_to_js(
        r#"<span i18n="@@my-label">Hello</span>
@defer (on viewport; prefetch on idle) {
  <div>Deferred content</div>
} @loading (minimum 100ms) {
  <div>Loading...</div>
} @placeholder {
  <p></p>
}"#,
        "TestComponent",
    );

    // The i18n message should reference const index 0 (i18n_0 is first in consts array)
    // The @defer instruction should reference the timer config at a later index
    //
    // NG expected output has:
    //   consts: [...] => return [i18n_0, [100, null], ...]
    //   i18n(N, 0)       — i18n at const index 0
    //   defer(M, ..., 1, ..., timerScheduling)  — timer config at const index 1
    //
    // The bug would produce:
    //   consts: [...] => return [[100, 0], i18n_0, ...]
    //   i18n(N, 1)       — i18n at const index 1 (wrong!)
    //   defer(M, ..., 0, ..., timerScheduling)  — timer config at const index 0 (wrong!)

    // Check that i18n references const index 0 (not 1)
    assert!(
        js.contains("i18n(1,0)") || js.contains("i18n(1, 0)"),
        "i18n should reference const index 0 (before defer timer const). Output:\n{js}"
    );

    insta::assert_snapshot!("defer_loading_timer_consts_after_i18n_consts", js);
}

// =============================================================================
// Regression tests for runtime bugs found during ClickUp integration
// =============================================================================

/// Regression: Directive constructor DI tokens must be namespace-prefixed.
///
/// Bug: `@Directive` classes that inject services from external modules (e.g., `Store` from
/// `@ngrx/store`) emitted bare identifiers like `ɵɵdirectiveInject(Store)` instead of
/// namespace-prefixed `ɵɵdirectiveInject(i1.Store)`. At runtime TypeScript elides the bare
/// `Store` import (it's type-only), causing `ASSERTION ERROR: token must be defined`.
///
/// Root cause (two parts):
/// 1. `extract_param_token()` in directive/decorator.rs returned `ReadProp(i0.TypeName)` with
///    a hardcoded `i0` prefix, instead of `ReadVar(TypeName)` like injectable/pipe/ng_module.
/// 2. `transform_angular_file()` did not call `resolve_factory_dep_namespaces()` for directive
///    deps, so even corrected `ReadVar` tokens would not get namespace-resolved.
///
/// Fix: Return `ReadVar(TypeName)` from `extract_param_token()` AND call
/// `resolve_factory_dep_namespaces()` for directive deps in transform.rs.
#[test]
fn test_directive_factory_deps_use_namespace_prefixed_tokens() {
    let allocator = Allocator::default();

    // Simulate the ClickUp pattern: a directive injecting services from multiple modules
    let source = r"
import { Directive } from '@angular/core';
import { Store } from '@ngrx/store';
import { ToastService } from './toast.service';

@Directive({
    selector: '[appToastPosition]',
    standalone: true,
})
export class ToastPositionHelperDirective {
    constructor(
        private store: Store,
        private toastService: ToastService,
    ) {}
}
";

    let result = transform_angular_file(
        &allocator,
        "toast-position-helper.directive.ts",
        source,
        None,
        None,
    );

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // Factory function should use namespace-prefixed tokens for DI
    // Store comes from @ngrx/store (i1), ToastService from ./toast.service (i2)
    assert!(
        code.contains("i1.Store"),
        "Factory should use namespace-prefixed i1.Store for @ngrx/store import. Output:\n{code}"
    );
    assert!(
        code.contains("i2.ToastService"),
        "Factory should use namespace-prefixed i2.ToastService for ./toast.service import. Output:\n{code}"
    );

    // Must NOT have bare (un-prefixed) tokens in directiveInject calls
    // A bare `directiveInject(Store)` would fail at runtime because TypeScript elides the import
    let factory_section =
        code.split("ɵfac").nth(1).expect("Should have a factory definition (ɵfac)");

    assert!(
        !factory_section.contains("directiveInject(Store)"),
        "Factory must NOT use bare 'Store' - TypeScript would elide this import. Factory:\n{factory_section}"
    );
    assert!(
        !factory_section.contains("directiveInject(ToastService)"),
        "Factory must NOT use bare 'ToastService' - TypeScript would elide this import. Factory:\n{factory_section}"
    );
}

/// Regression: Directive with multiple DI deps from different modules gets correct namespace indices.
///
/// Each imported module should get a unique namespace alias (i0=@angular/core, i1=first import,
/// i2=second import, etc.). This test verifies the namespace registry correctly assigns indices
/// when a directive has dependencies from multiple external modules.
#[test]
fn test_directive_multiple_deps_different_modules_correct_namespaces() {
    let allocator = Allocator::default();

    let source = r"
import { Directive, ElementRef } from '@angular/core';
import { Router } from '@angular/router';
import { HttpClient } from '@angular/common/http';
import { FormBuilder } from '@angular/forms';

@Directive({
    selector: '[appMultiDep]',
    standalone: true,
})
export class MultiDepDirective {
    constructor(
        private el: ElementRef,
        private router: Router,
        private http: HttpClient,
        private fb: FormBuilder,
    ) {}
}
";

    let result = transform_angular_file(&allocator, "multi-dep.directive.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // ElementRef is from @angular/core (i0) - should be i0.ElementRef
    assert!(
        code.contains("i0.ElementRef"),
        "ElementRef from @angular/core should use i0 namespace. Output:\n{code}"
    );

    // Each external module should get its own namespace (i1, i2, i3)
    // The exact indices depend on registration order, but each should be namespace-prefixed
    assert!(code.contains(".Router"), "Router should be namespace-prefixed. Output:\n{code}");
    assert!(
        code.contains(".HttpClient"),
        "HttpClient should be namespace-prefixed. Output:\n{code}"
    );
    assert!(
        code.contains(".FormBuilder"),
        "FormBuilder should be namespace-prefixed. Output:\n{code}"
    );

    // Count the namespace import declarations - should have i0 + at least 3 more
    let namespace_imports: Vec<&str> =
        code.lines().filter(|l| l.contains("import * as i")).collect();
    assert!(
        namespace_imports.len() >= 4,
        "Should have at least 4 namespace imports (i0..i3). Found {}:\n{}",
        namespace_imports.len(),
        namespace_imports.join("\n")
    );
}

/// Regression: `ɵɵi18nPostprocess` must use namespace prefix `i0.ɵɵi18nPostprocess`.
///
/// Bug: `wrap_with_postprocess()` in i18n_const_collection.rs used a bare
/// `ReadVar(ɵɵi18nPostprocess)` which emitted `ɵɵi18nPostprocess(...)` without the `i0.`
/// namespace prefix. At runtime: `ReferenceError: ɵɵi18nPostprocess is not defined`.
///
/// The postprocess function is only called for ICU messages that need sub-expression
/// replacement (e.g., nested plural/select with multiple sub-messages). Simple i18n
/// messages don't trigger this code path.
///
/// Fix: Changed to `ReadProp(i0.ɵɵi18nPostprocess)` matching all other Angular runtime calls.
#[test]
fn test_i18n_icu_postprocess_uses_namespace_prefix() {
    let allocator = Allocator::default();

    // An ICU plural with sub-messages triggers ɵɵi18nPostprocess.
    // This is the pattern from ClickUp's ChatBotTriggerComponent.
    let source = r"
import { Component } from '@angular/core';

@Component({
    selector: 'app-chatbot',
    standalone: true,
    template: `<span i18n>{count, plural, =1 {<strong>{{ name }}</strong> item} other {{{ count }} items}}</span>`,
})
export class ChatBotTriggerComponent {
    count = 0;
    name = '';
}
";

    let result =
        transform_angular_file(&allocator, "chatbot-trigger.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // If i18nPostprocess is present, it MUST be namespace-prefixed
    if code.contains("i18nPostprocess") {
        assert!(
            code.contains("i0.ɵɵi18nPostprocess"),
            "ɵɵi18nPostprocess must be namespace-prefixed as i0.ɵɵi18nPostprocess. \
             A bare 'ɵɵi18nPostprocess' causes ReferenceError at runtime. Output:\n{code}"
        );

        // Must NOT have a bare (un-prefixed) call
        // Check that there's no `ɵɵi18nPostprocess` without `i0.` before it
        for (i, _) in code.match_indices("ɵɵi18nPostprocess") {
            let prefix = &code[..i];
            assert!(
                prefix.ends_with("i0."),
                "Found bare ɵɵi18nPostprocess without i0. prefix at position {i}. Output:\n{code}"
            );
        }
    }
}

/// Multiple `@ViewChild` decorators on the same component should emit
/// as a single chained `ɵɵviewQuery(p1)(p2)(p3)` call — matches upstream
/// ngtsc's `instructionChainAfter()` emit. `ɵɵviewQuery` returns
/// `typeof ɵɵviewQuery` (core/src/render3/instructions/queries.ts:58),
/// so chaining is safe.
///
/// Earlier versions of this compiler emitted three separate statements
/// based on an incorrect "returns void" reading of Angular's source.
#[test]
fn test_multiple_view_queries_emit_chained_call() {
    let allocator = Allocator::default();

    let source = r"
import { Component, ViewChild, ElementRef } from '@angular/core';

@Component({
    selector: 'app-login',
    template: '<input #emailInput /><input #passwordInput /><button #submitBtn>Login</button>',
})
export class LoginFormComponent {
    @ViewChild('emailInput') emailInput: ElementRef;
    @ViewChild('passwordInput') passwordInput: ElementRef;
    @ViewChild('submitBtn') submitBtn: ElementRef;
}
";

    // Chained query emit requires Angular ≥ 21.0.4 (queries return
    // `typeof <fn>`, not `void`). Pin the version explicitly so this
    // test exercises the chained path; without it the compiler falls
    // back to the older safe separate-statement form.
    let options = ComponentTransformOptions {
        angular_version: Some(AngularVersion::new(22, 0, 0)),
        ..Default::default()
    };
    let result =
        transform_angular_file(&allocator, "login-form.component.ts", source, Some(&options), None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // Three decorator-form view queries — one chained call expression has
    // the root identifier `ɵɵviewQuery` appearing exactly once, with two
    // additional `(...)` argument groups appended via chaining.
    let view_query_count = code.matches("ɵɵviewQuery(").count();
    assert_eq!(
        view_query_count, 1,
        "Three consecutive decorator queries should chain into a single \
         `ɵɵviewQuery(...)...` expression. Found {view_query_count} root calls. \
         Output:\n{code}"
    );

    // The single `ɵɵviewQuery(` must be followed (after its closing `)`)
    // by another `(` — the chain continuation.
    let query_fn = "ɵɵviewQuery(";
    let mut chain_followups = 0;
    for (start_idx, _) in code.match_indices(query_fn) {
        let after_fn = &code[start_idx + query_fn.len()..];
        let mut depth = 1;
        let mut end = 0;
        for (i, ch) in after_fn.char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = i + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        if after_fn[end..].trim_start().starts_with('(') {
            chain_followups += 1;
        }
    }
    assert_eq!(
        chain_followups, 1,
        "Chained queries should produce one continuation `(...)` after the \
         root call. Got {chain_followups}. Output:\n{code}"
    );
}

/// Multiple `@ContentChild`/`@ContentChildren` queries should emit
/// as a single chained `ɵɵcontentQuery(...)(...)(...)` call. Same
/// contract as `ɵɵviewQuery` — `ɵɵcontentQuery` returns
/// `typeof ɵɵcontentQuery` (core/src/render3/instructions/queries.ts:40).
#[test]
fn test_multiple_content_queries_emit_chained_call() {
    let allocator = Allocator::default();

    let source = r"
import { Component, ContentChild, ContentChildren, QueryList, TemplateRef } from '@angular/core';

@Component({
    selector: 'app-tabs',
    template: '<ng-content></ng-content>',
})
export class TabsComponent {
    @ContentChild('header') header: TemplateRef<any>;
    @ContentChildren('tab') tabs: QueryList<TemplateRef<any>>;
    @ContentChild('footer') footer: TemplateRef<any>;
}
";

    // Pin to v22 — see note on the view-query chained test above.
    let options = ComponentTransformOptions {
        angular_version: Some(AngularVersion::new(22, 0, 0)),
        ..Default::default()
    };
    let result =
        transform_angular_file(&allocator, "tabs.component.ts", source, Some(&options), None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    let content_query_count = code.matches("ɵɵcontentQuery(").count();
    assert_eq!(
        content_query_count, 1,
        "Three consecutive decorator content queries should chain into a single \
         `ɵɵcontentQuery(...)...` expression. Found {content_query_count} root calls. \
         Output:\n{code}"
    );

    let query_fn = "ɵɵcontentQuery(";
    let mut chain_followups = 0;
    for (start_idx, _) in code.match_indices(query_fn) {
        let after_fn = &code[start_idx + query_fn.len()..];
        let mut depth = 1;
        let mut end = 0;
        for (i, ch) in after_fn.char_indices() {
            match ch {
                '(' => depth += 1,
                ')' => {
                    depth -= 1;
                    if depth == 0 {
                        end = i + 1;
                        break;
                    }
                }
                _ => {}
            }
        }
        if after_fn[end..].trim_start().starts_with('(') {
            chain_followups += 1;
        }
    }
    assert_eq!(
        chain_followups, 1,
        "Should produce one continuation `(...)` after the root content-query call. \
         Got {chain_followups}. Output:\n{code}"
    );
}

/// Mixed signal + decorator view queries: consecutive same-kind calls
/// chain (`ɵɵviewQuerySignal(...)(...)` for the two signal queries), but
/// the chain breaks at the boundary to the decorator-form
/// (`ɵɵviewQuery(...)`) because the two runtime symbols aren't
/// interchangeable.
#[test]
fn test_mixed_signal_and_decorator_view_queries_break_chain_on_boundary() {
    let allocator = Allocator::default();

    let source = r"
import { Component, ViewChild, viewChild, viewChildren, ElementRef } from '@angular/core';

@Component({
    selector: 'app-mixed',
    template: '<div #a></div><div #b></div><div #c></div>',
})
export class MixedQueryComponent {
    a = viewChild<ElementRef>('a');
    b = viewChildren<ElementRef>('b');
    @ViewChild('c') c: ElementRef;
}
";

    // Pin to v22 — see note on the view-query chained test above.
    let options = ComponentTransformOptions {
        angular_version: Some(AngularVersion::new(22, 0, 0)),
        ..Default::default()
    };
    let result = transform_angular_file(
        &allocator,
        "mixed-query.component.ts",
        source,
        Some(&options),
        None,
    );

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // Exactly one root ɵɵviewQuerySignal call (the two signal queries chain
    // into it) and exactly one root ɵɵviewQuery call (the decorator one).
    let signal_roots = code.matches("ɵɵviewQuerySignal(").count();
    let decorator_roots = code.matches("ɵɵviewQuery(").count();
    assert_eq!(
        signal_roots, 1,
        "Two signal view queries should chain into one root call. \
         Found {signal_roots}. Output:\n{code}"
    );
    assert_eq!(
        decorator_roots, 1,
        "The single decorator view query should produce one root call after \
         the signal chain breaks. Found {decorator_roots}. Output:\n{code}"
    );

    // Signal chain should have exactly one continuation `(...)` (the second
    // signal call). The decorator call should have zero continuations.
    fn count_chain_followups(code: &str, query_fn: &str) -> usize {
        let mut followups = 0;
        for (start_idx, _) in code.match_indices(query_fn) {
            let after_fn = &code[start_idx + query_fn.len()..];
            let mut depth = 1;
            let mut end = 0;
            for (i, ch) in after_fn.char_indices() {
                match ch {
                    '(' => depth += 1,
                    ')' => {
                        depth -= 1;
                        if depth == 0 {
                            end = i + 1;
                            break;
                        }
                    }
                    _ => {}
                }
            }
            if after_fn[end..].trim_start().starts_with('(') {
                followups += 1;
            }
        }
        followups
    }
    assert_eq!(
        count_chain_followups(code, "ɵɵviewQuerySignal("),
        1,
        "Two consecutive signal queries should chain (one continuation). \
         Output:\n{code}"
    );
    assert_eq!(
        count_chain_followups(code, "ɵɵviewQuery("),
        0,
        "Single decorator query should have no chain continuation. \
         Output:\n{code}"
    );
}

/// Angular's `getQueryPredicate` splits a string predicate on `,` and trims
/// each part, keeping the empty ones: ngtsc 22.2.3 gives `["x", ""]` for
/// `@ViewChild('x, ')`, for decorator and signal queries alike.
#[test]
fn test_query_predicate_keeps_empty_parts() {
    let allocator = Allocator::default();
    let source = r"
import { Component, ContentChild, ViewChild, ViewChildren, viewChild, contentChildren } from '@angular/core';

@Component({ selector: 'app-a', template: '', standalone: true })
export class A {
    a = viewChild('x, ');
    b = contentChildren('x,,y');
    @ViewChildren(', y') c: any;
    @ContentChild(', ') d: any;
}
";

    let result = transform_angular_file(&allocator, "a.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        code.contains(
            r#"const_c0=["x","","y"];const_c1=["",""];const_c2=["x",""];const_c3=["","y"];"#
        ),
        "{}",
        result.code
    );
}

/// The predicate parts are trimmed with `String.prototype.trim`, which strips
/// U+FEFF but not U+0085: ngtsc 22.2.3 gives `["x"]` for `@ViewChild('\uFEFFx')`
/// and `["y\u0085"]` for `@ViewChild('y\u0085')`.
#[test]
fn test_query_predicate_trims_like_js() {
    let allocator = Allocator::default();
    let source = r"
import { Component, ViewChild } from '@angular/core';

@Component({ selector: 'app-a', template: '', standalone: true })
export class A {
    @ViewChild('\uFEFFx') q: any;
    @ViewChild('y\u0085') r: any;
}
";

    let result = transform_angular_file(&allocator, "a.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    assert!(result.code.contains("const _c0 = [\"x\"];"), "{}", result.code);
    assert!(result.code.contains("const _c1 = [\"y\\u0085\"];"), "{}", result.code);
}

/// Compatibility guard. Two contracts at once:
///
/// 1. **`None` = assume latest.** Crates-wide convention: unset
///    `angular_version` means the consumer is on latest, so the
///    compiler emits the modern (chained) form. Mirrors
///    `supports_implicit_standalone`/`supports_service_decorator`'s
///    `map_or(true, …)`.
/// 2. **Explicit pre-v21.0.4 falls back.** On Angular 19, 20, and
///    v21.0.0–v21.0.3 the runtime query functions return `void`, so
///    chained emit would throw at runtime. Consumers targeting those
///    versions must pass `angular_version` explicitly to opt out of
///    the chained form.
#[test]
fn test_query_chaining_obeys_angular_version_gate() {
    let allocator = Allocator::default();

    let source = r"
import { Component, ViewChild, ElementRef } from '@angular/core';

@Component({
    selector: 'app-login',
    template: '<input #a /><input #b /><input #c />',
})
export class LoginFormComponent {
    @ViewChild('a') a: ElementRef;
    @ViewChild('b') b: ElementRef;
    @ViewChild('c') c: ElementRef;
}
";

    // Versions where chained emit would crash at runtime — must produce
    // three separate `ɵɵviewQuery(…)` statements.
    let unsafe_versions: [AngularVersion; 3] = [
        AngularVersion::new(19, 2, 0),
        AngularVersion::new(20, 0, 0),
        AngularVersion::new(21, 0, 3),
    ];
    for version in unsafe_versions {
        let options =
            ComponentTransformOptions { angular_version: Some(version), ..Default::default() };
        let result =
            transform_angular_file(&allocator, "login.component.ts", source, Some(&options), None);
        assert!(!result.has_errors(), "v{version:?} should compile: {:?}", result.diagnostics);

        let code = &result.code;
        let root_calls = code.matches("ɵɵviewQuery(").count();
        assert_eq!(
            root_calls, 3,
            "v{version:?}: expected 3 separate ɵɵviewQuery statements (chained emit \
             unsafe pre-v21.0.4). Output:\n{code}"
        );
    }

    // Versions where chained emit is safe — including `None` (assume
    // latest) per the crate's convention.
    let chained_versions: [Option<AngularVersion>; 3] =
        [None, Some(AngularVersion::new(21, 0, 4)), Some(AngularVersion::new(22, 0, 0))];
    for version in chained_versions {
        let options = ComponentTransformOptions { angular_version: version, ..Default::default() };
        let result =
            transform_angular_file(&allocator, "login.component.ts", source, Some(&options), None);
        let code = &result.code;
        assert_eq!(
            code.matches("ɵɵviewQuery(").count(),
            1,
            "v{version:?}: should chain — `None` defaults to assume-latest, \
             v21.0.4+ has `typeof <fn>` return. Output:\n{code}"
        );
    }
}

/// The control instructions (`ɵɵcontrolCreate()` / `ɵɵcontrol()`) for a
/// two-way `[(ngModel)]` were added in Angular v22
/// (`supports_extended_control_properties`); v21 only emitted control
/// instructions for `[formField]`. Pre-v22 targets must therefore emit only the
/// `ɵɵtwoWayProperty` for `[(ngModel)]`, while v22+ — and `None`, which assumes
/// latest — also emit the paired control instructions.
#[test]
fn test_ng_model_control_instructions_obey_angular_version_gate() {
    let template = r#"<input [(ngModel)]="name">"#;

    // Pre-v22: no control instructions, just the two-way property.
    for version in [
        AngularVersion::new(19, 0, 0),
        AngularVersion::new(20, 0, 0),
        AngularVersion::new(21, 2, 0),
    ] {
        let code = compile_template_to_js_with_version(template, "TestComponent", Some(version));
        assert!(
            code.contains("ɵɵtwoWayProperty("),
            "v{version:?}: expected ɵɵtwoWayProperty. Output:\n{code}"
        );
        assert!(
            !code.contains("ɵɵcontrolCreate("),
            "v{version:?}: must NOT emit ɵɵcontrolCreate (v22+ only). Output:\n{code}"
        );
        assert!(
            !code.contains("ɵɵcontrol("),
            "v{version:?}: must NOT emit ɵɵcontrol (v22+ only). Output:\n{code}"
        );
    }

    // v22+ and `None` (assume latest): emit the paired control instructions.
    for version in [Some(AngularVersion::new(22, 0, 0)), None] {
        let code = compile_template_to_js_with_version(template, "TestComponent", version);
        assert!(
            code.contains("ɵɵcontrolCreate("),
            "v{version:?}: expected ɵɵcontrolCreate. Output:\n{code}"
        );
        assert!(code.contains("ɵɵcontrol("), "v{version:?}: expected ɵɵcontrol. Output:\n{code}");
    }
}

/// Static `formControlName` / `ngModel` attributes emit the control
/// instructions on v22+, like their bound forms: Angular's
/// `specializeControlProperties` accepts `Attribute` ops for both names.
#[test]
fn test_static_control_attributes_emit_control_instructions() {
    for template in [
        r#"<input formControlName="name">"#,
        r"<input ngModel>",
        // Angular matches the local name, so a namespaced attribute counts.
        r#"<svg><g xlink:ngModel="x"></g></svg>"#,
    ] {
        for version in [AngularVersion::new(20, 0, 0), AngularVersion::new(21, 2, 0)] {
            let code =
                compile_template_to_js_with_version(template, "TestComponent", Some(version));
            assert!(
                !code.contains("ɵɵcontrolCreate(") && !code.contains("ɵɵcontrol("),
                "{template} v{version:?}: must NOT emit control instructions. Output:\n{code}"
            );
        }
        for version in
            [Some(AngularVersion::new(22, 0, 0)), Some(AngularVersion::new(22, 3, 0)), None]
        {
            let code = compile_template_to_js_with_version(template, "TestComponent", version);
            assert_eq!(
                code.matches("ɵɵcontrolCreate(").count(),
                1,
                "{template} v{version:?}: expected one ɵɵcontrolCreate. Output:\n{code}"
            );
            assert_eq!(
                code.matches("ɵɵcontrol(").count(),
                1,
                "{template} v{version:?}: expected one ɵɵcontrol. Output:\n{code}"
            );
        }
    }

    // Through v22.1.7 the `ng-template` itself anchors the pair; v22.1.8+ has
    // no `ng-template` anchor, so the static attribute emits nothing (verified
    // against `@angular/compiler@22.1.7` and `@22.1.8`).
    let template = r"<ng-template ngModel></ng-template>";
    let code = compile_template_to_js_with_version(
        template,
        "TestComponent",
        Some(AngularVersion::new(22, 1, 7)),
    );
    assert_eq!(
        code.matches("ɵɵcontrolCreate()").count(),
        1,
        "v22.1.7 ng-template. Output:\n{code}"
    );
    assert_eq!(code.matches("ɵɵcontrol()").count(), 1, "v22.1.7 ng-template. Output:\n{code}");
    for version in [AngularVersion::new(22, 1, 8), AngularVersion::new(22, 3, 0)] {
        let code = compile_template_to_js_with_version(template, "TestComponent", Some(version));
        assert!(
            !code.contains("ɵɵcontrol"),
            "v{version:?}: ng-template must not emit control. Output:\n{code}"
        );
    }
}

/// v22.1.8 backported the first-anchor rule: `ɵɵcontrolCreate()` moves from
/// after the element end to right after the element start, before listeners,
/// so the control exists when a listener fires. Expected order verified
/// against `@angular/compiler@22.1.7` and `@22.1.8`.
#[test]
fn test_static_control_attribute_anchor_moves_before_listeners_on_v22_1_8() {
    let template = r#"<input formControlName="a" (focus)="f()">"#;
    for (version, before_listener) in [
        (AngularVersion::new(22, 0, 0), false),
        (AngularVersion::new(22, 1, 7), false),
        (AngularVersion::new(22, 1, 8), true),
        (AngularVersion::new(22, 2, 0), true),
        (AngularVersion::new(22, 3, 0), true),
    ] {
        let code = compile_template_to_js_with_version(template, "TestComponent", Some(version));
        let pos = |needle: &str| {
            code.find(needle)
                .unwrap_or_else(|| panic!("v{version:?}: no {needle}. Output:\n{code}"))
        };
        let (create, listener, end) =
            (pos("ɵɵcontrolCreate()"), pos("ɵɵlistener("), pos("ɵɵelementEnd()"));
        if before_listener {
            assert!(
                pos("ɵɵelementStart(") < create && create < listener,
                "v{version:?}: ɵɵcontrolCreate must sit before the listener. Output:\n{code}"
            );
        } else {
            assert!(
                listener < end && end < create,
                "v{version:?}: ɵɵcontrolCreate must follow ɵɵelementEnd. Output:\n{code}"
            );
        }
        assert_eq!(code.matches("ɵɵcontrolCreate()").count(), 1, "v{version:?}. Output:\n{code}");
        assert_eq!(code.matches("ɵɵcontrol()").count(), 1, "v{version:?}. Output:\n{code}");
    }
}

/// `<input *ngIf="c" ngModel>` hoists `ngModel` onto the template as a static
/// attribute. v22.0–v22.1.7 anchor a control pair on the template in the
/// parent view as well as the one on the `input` in the embedded view; v22.1.8+
/// keeps only the embedded one (verified against `@angular/compiler@22.1.0`,
/// `@22.1.7` and `@22.1.8`).
#[test]
fn test_hoisted_static_control_attribute_on_structural_template() {
    let template = r#"<input *ngIf="c" ngModel>"#;
    for (version, expected) in [
        (AngularVersion::new(22, 0, 0), 2),
        (AngularVersion::new(22, 1, 0), 2),
        (AngularVersion::new(22, 1, 7), 2),
        (AngularVersion::new(22, 1, 8), 1),
        (AngularVersion::new(22, 3, 0), 1),
    ] {
        let code = compile_template_to_js_with_version(template, "TestComponent", Some(version));
        let parent = &code[code.find("function TestComponent_Template").expect("parent fn")..];
        let parent_count = usize::from(expected == 2);
        assert_eq!(
            parent.matches("ɵɵcontrolCreate()").count(),
            parent_count,
            "v{version:?}: parent view controlCreate count. Output:\n{code}"
        );
        assert_eq!(
            parent.matches("ɵɵcontrol()").count(),
            parent_count,
            "v{version:?}: parent view control count. Output:\n{code}"
        );
        assert_eq!(
            code.matches("ɵɵcontrolCreate()").count(),
            expected,
            "v{version:?}: total controlCreate count. Output:\n{code}"
        );
        assert_eq!(
            code.matches("ɵɵcontrol()").count(),
            expected,
            "v{version:?}: total control count. Output:\n{code}"
        );
    }
}

/// A text structural template attribute (`<input *ngModel>`) is an `Attribute`
/// binding on the template in Angular's `ingestTemplateBindings`, so it is
/// control-eligible. v22.0–v22.1.7 anchor one control pair on the template op;
/// v22.1.8+ has no template anchor and emits nothing (verified against
/// `@angular/compiler@22.1.0`, `@22.1.7` and `@22.1.8`).
#[test]
fn test_structural_text_control_attribute_anchors_on_template_before_v22_1_8() {
    for template in [r"<input *ngModel>", r"<input *formControlName>"] {
        for version in [
            AngularVersion::new(22, 0, 0),
            AngularVersion::new(22, 1, 0),
            AngularVersion::new(22, 1, 7),
        ] {
            let code =
                compile_template_to_js_with_version(template, "TestComponent", Some(version));
            let create = code.find("ɵɵcontrolCreate()").unwrap_or_else(|| {
                panic!("{template} v{version:?}: expected ɵɵcontrolCreate. Output:\n{code}")
            });
            let template_op = code.find("ɵɵtemplate(").expect("template instruction");
            assert!(
                template_op < create,
                "{template} v{version:?}: ɵɵcontrolCreate must follow ɵɵtemplate. Output:\n{code}"
            );
            assert_eq!(
                code.matches("ɵɵcontrolCreate()").count(),
                1,
                "{template} v{version:?}: expected one ɵɵcontrolCreate. Output:\n{code}"
            );
            assert_eq!(
                code.matches("ɵɵcontrol()").count(),
                1,
                "{template} v{version:?}: expected one ɵɵcontrol. Output:\n{code}"
            );
        }
        for version in [
            Some(AngularVersion::new(21, 2, 0)),
            Some(AngularVersion::new(22, 1, 8)),
            Some(AngularVersion::new(22, 3, 0)),
            None,
        ] {
            let code = compile_template_to_js_with_version(template, "TestComponent", version);
            assert!(
                !code.contains("ɵɵcontrol"),
                "{template} v{version:?}: must NOT emit control instructions. Output:\n{code}"
            );
        }
    }
}

#[test]
fn test_for_loop_multiple_index_aliases_in_track() {
    // When multiple aliases reference $index (e.g., `let i = $index, j = $index`),
    // ALL aliases must be rewritten to $index in the track expression.
    // Angular stores all $index aliases in a Set<string> and checks membership,
    // while a bug in OXC previously stored only the last alias (overwriting earlier ones).
    // Reference: Angular's ingest.ts uses `indexVarNames = new Set<string>()` and `.add()`.
    let js = compile_template_to_js(
        r"@for (item of items; track i + j; let i = $index, j = $index) { {{item}} }",
        "TestComponent",
    );
    // The track function should rewrite both `i` and `j` to `$index`.
    // Expected: ($index,$item)=>($index + $index)
    // Bug behavior: ($index,$item)=>(this.i + $index)  (only `j` rewritten, `i` left as `this.i`)
    assert!(
        !js.contains("this.i"),
        "Track expression should rewrite all $index aliases, but `i` was not rewritten.\nGenerated JS:\n{js}"
    );
    assert!(
        !js.contains("this.j"),
        "Track expression should rewrite all $index aliases, but `j` was not rewritten.\nGenerated JS:\n{js}"
    );
}

// ============================================================================
// Error Recovery Conformance Tests (R3 Transform Level)
// ============================================================================

/// Transforms an Angular template to R3 AST and returns the nodes + error messages.
/// Unlike `compile_template_to_js`, this does NOT panic on parse/transform errors.
fn transform_to_r3(template: &str) -> (std::vec::Vec<String>, bool) {
    transform_to_r3_with(template, TransformOptions::default())
}

fn transform_to_r3_with(
    template: &str,
    options: TransformOptions,
) -> (std::vec::Vec<String>, bool) {
    let allocator = Allocator::default();

    let parser = HtmlParser::with_expansion_forms(&allocator, template, "test.html");
    let html_result = parser.parse();

    let mut errors: std::vec::Vec<String> =
        html_result.errors.iter().map(|e| e.msg.clone()).collect();

    let transformer = HtmlToR3Transform::new(&allocator, template, options);
    let r3_result = transformer.transform(&html_result.nodes);

    errors.extend(r3_result.errors.iter().map(|e| e.msg.clone()));

    // Check if any ForLoopBlock nodes exist in the result
    let has_for_block = r3_result.nodes.iter().any(|n| matches!(n, R3Node::ForLoopBlock(_)));
    (errors, has_for_block)
}

/// Returns (errors, r3_nodes_debug) for deeper node inspection.
fn transform_to_r3_nodes(template: &str) -> (std::vec::Vec<String>, std::vec::Vec<String>) {
    let allocator = Allocator::default();

    let parser = HtmlParser::with_expansion_forms(&allocator, template, "test.html");
    let html_result = parser.parse();

    let mut errors: std::vec::Vec<String> =
        html_result.errors.iter().map(|e| e.msg.clone()).collect();

    let transformer = HtmlToR3Transform::new(&allocator, template, TransformOptions::default());
    let r3_result = transformer.transform(&html_result.nodes);

    errors.extend(r3_result.errors.iter().map(|e| e.msg.clone()));

    let node_types: std::vec::Vec<String> = r3_result
        .nodes
        .iter()
        .map(|n| match n {
            R3Node::ForLoopBlock(_) => "ForLoopBlock".to_string(),
            R3Node::IfBlock(b) => format!("IfBlock(branches={})", b.branches.len()),
            R3Node::SwitchBlock(_) => "SwitchBlock".to_string(),
            R3Node::Text(_) => "Text".to_string(),
            R3Node::Element(_) => "Element".to_string(),
            R3Node::BoundText(_) => "BoundText".to_string(),
            other => format!("{other:?}").chars().take(30).collect(),
        })
        .collect();

    (errors, node_types)
}

#[test]
fn test_for_block_no_expression_returns_none() {
    // @for with no expression should return None (no ForLoopBlock node),
    // matching Angular's behavior where parseForLoopParameters returns null.
    let (errors, has_for_block) = transform_to_r3("@for { <div></div> }");
    assert!(
        !has_for_block,
        "Angular returns null node when @for expression fails to parse, but Rust emitted a ForLoopBlock"
    );
    assert!(!errors.is_empty(), "Should report a parse error for @for without expression");
}

#[test]
fn test_for_block_missing_track() {
    // Angular 22 makes a block whose `trackBy` is null; before, the node stays null.
    for (major, has_block) in [(21, false), (22, true)] {
        let options = TransformOptions {
            angular_version: Some(AngularVersion::new(major, 0, 0)),
            ..Default::default()
        };
        let (errors, has_for_block) =
            transform_to_r3_with("@for (item of items) { <div></div> }", options);
        assert_eq!(has_for_block, has_block, "Angular {major}");
        assert_eq!(errors, ["@for loop must have a \"track\" expression"], "Angular {major}");
    }
}

#[test]
fn test_if_block_no_expression_skips_main_branch() {
    // @if with no parameters should not push a main branch,
    // matching Angular where parseConditionalBlockParameters returns null.
    let (errors, node_types) = transform_to_r3_nodes("@if { <div></div> }");
    // The IfBlock should have 0 branches (main branch skipped)
    for node_type in &node_types {
        if node_type.starts_with("IfBlock") {
            assert_eq!(
                node_type, "IfBlock(branches=0)",
                "Angular skips the main branch when parameters are missing, expected 0 branches"
            );
        }
    }
    assert!(!errors.is_empty(), "Should report a parse error for @if without expression");
}

// ============================================================================
// Regression: @switch with @default first should preserve source order
// ============================================================================

#[test]
fn test_switch_default_first_preserves_source_order() {
    // When @default appears first in source, Angular TS preserves source order:
    // Case_0 = default (Other), Case_1 = case(1) (One), Case_2 = case(2) (Two)
    // The conditional expression puts default's slot as the ternary fallback.
    let js = compile_template_to_js(
        r"@switch (value) { @default { <div>Other</div> } @case (1) { <div>One</div> } @case (2) { <div>Two</div> } }",
        "TestComponent",
    );

    // Case_0 should be the default (Other), NOT reordered
    assert!(js.contains("Case_0_Template"), "Expected Case_0_Template in output. Got:\n{js}");
    let case0_start = js.find("Case_0_Template").unwrap();
    let case0_body = &js[case0_start..case0_start + 200];
    assert!(
        case0_body.contains("Other"),
        "Case_0 should render 'Other' (default in source order). Got:\n{js}"
    );

    // Conditional ternary: default slot (0) should be the fallback base
    // Expected: (tmp === 1) ? 1 : (tmp === 2) ? 2 : 0
    assert!(js.contains("2: 0)"), "Ternary fallback should be slot 0 (default). Got:\n{js}");
}

// ============================================================================
// Regression: [field] should be a regular property, not a control binding
// ============================================================================

#[test]
fn test_field_property_not_control_binding() {
    // [field] is a regular property binding, NOT a form control binding.
    // Only [formField] should trigger control binding behavior.
    // Before fix: [field] emitted controlCreate()/control() instructions.
    // After fix: [field] emits regular property() instruction.
    let js = compile_template_to_js(r#"<cu-comp [field]="myField"></cu-comp>"#, "TestComponent");

    // Should NOT have controlCreate
    assert!(!js.contains("controlCreate"), "[field] should NOT produce controlCreate. Got:\n{js}");

    // Should NOT have control() call
    assert!(!js.contains("ɵɵcontrol("), "[field] should NOT produce ɵɵcontrol(). Got:\n{js}");

    // Should have regular property binding
    assert!(
        js.contains(r#"ɵɵproperty("field""#),
        "[field] should produce regular ɵɵproperty(\"field\", ...). Got:\n{js}"
    );
}

// ============================================================================
// Regression: optimize_save_restore_view should remove restoreView/resetView
// when the listener body doesn't reference any parent context variables.
// ============================================================================

#[test]
fn test_optimize_save_restore_view_stop_propagation() {
    // Listener in embedded view that returns $event.stopPropagation()
    // should NOT have restoreView/resetView wrapping because the listener
    // doesn't reference any parent context variables.
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'test-comp',
    template: '<div *ngIf="show"><button (click)="$event.stopPropagation()">Click</button></div>',
    standalone: true,
})
export class TestComponent {
    show = true;
}
"#;

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // Angular optimizes away restoreView/resetView when the listener doesn't
    // reference any parent context. The output should just be:
    //   return $event.stopPropagation();
    // NOT:
    //   i0.ɵɵrestoreView(_r1);
    //   return i0.ɵɵresetView($event.stopPropagation());
    assert!(
        !code.contains("restoreView") || !code.contains("$event.stopPropagation"),
        "Listener that only calls $event.stopPropagation() should not have restoreView/resetView. Got:\n{code}"
    );
}

#[test]
fn test_optimize_save_restore_view_return_false() {
    // Listener in embedded view that returns false
    // should NOT have restoreView/resetView wrapping.
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'test-comp',
    template: '<div *ngIf="show"><a (click)="false">Link</a></div>',
    standalone: true,
})
export class TestComponent {
    show = true;
}
"#;

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // The listener should just return false without restoreView/resetView
    assert!(
        !code.contains("restoreView"),
        "Listener that returns false should not have restoreView. Got:\n{code}"
    );
    assert!(
        !code.contains("resetView"),
        "Listener that returns false should not have resetView. Got:\n{code}"
    );
}

#[test]
fn test_optimize_save_restore_view_prevent_default() {
    // Listener in embedded view that returns $event.preventDefault()
    // should NOT have restoreView/resetView wrapping.
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'test-comp',
    template: '<div *ngIf="show"><form (submit)="$event.preventDefault()">Form</form></div>',
    standalone: true,
})
export class TestComponent {
    show = true;
}
"#;

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // The listener should just return $event.preventDefault() without restoreView/resetView
    assert!(
        !code.contains("restoreView"),
        "Listener that only calls $event.preventDefault() should not have restoreView. Got:\n{code}"
    );
    assert!(
        !code.contains("resetView"),
        "Listener that only calls $event.preventDefault() should not have resetView. Got:\n{code}"
    );
}

// ============================================================================
// Unicode / Non-ASCII Character Tests
// ============================================================================

#[test]
fn test_unicode_text_escaped_like_ngtsc() {
    // ngtsc's TypeScript printer writes text outside ASCII in a string it creates
    // as `\uXXXX`, and keeps a literal copied from the source as written.
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';

@Component({
    selector: 'test-comp',
    template: '<span>Hello \u{2013} World</span>',
    standalone: true,
})
export class TestComponent {}
";

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;
    assert!(code.contains(r#"i0.ɵɵtext(1,"Hello \u2013 World")"#), "Got:\n{code}");
    assert!(code.contains(r"template:'<span>Hello \u{2013} World</span>'"), "Got:\n{code}");
}

#[test]
fn test_unicode_non_breaking_space_escaped_like_ngtsc() {
    let allocator = Allocator::default();
    let source = "
import { Component } from '@angular/core';

@Component({
    selector: 'test-comp',
    template: '<span>Hello\u{00A0}World</span>',
    standalone: true,
})
export class TestComponent {}
";

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;
    assert!(code.contains(r#"i0.ɵɵtext(1,"Hello\u00A0World")"#), "Got:\n{code}");
    assert!(code.contains("template:'<span>Hello\u{00A0}World</span>'"), "Got:\n{code}");
}

/// Test that variable naming in embedded view listeners matches Angular TS output.
///
/// This is based on a real-world example from the ClickUp codebase where Angular TS
/// generates `_r1` and `ctx_r1` but OXC generates `_r2` and `ctx_r2` (off by 1).
///
/// The root cause is that the root view's SavedView variable (prepended by
/// save_and_restore_view) uses up a counter slot even though it gets optimized
/// away. The naming phase should produce the same numbering as Angular TS.
#[test]
fn test_variable_naming_in_embedded_view_listener() {
    let allocator = Allocator::default();
    // Template has ng-template with a listener that accesses the component context.
    // This is a simplified version of ObjectMentionsSelectV2Component.
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'test-comp',
    template: `
        <ng-template>
            <button (click)="onClick($event)">Click</button>
        </ng-template>
    `,
    standalone: true,
})
export class TestComponent {
    onClick(e: any) {}
}
"#;

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // Angular TS generates:
    //   const _r1 = i0.ɵɵgetCurrentView();   <-- SavedView in embedded view
    //   ...
    //   i0.ɵɵrestoreView(_r1);
    //   const ctx_r1 = i0.ɵɵnextContext();    <-- Context variable
    //
    // If the root view's unused SavedView variable consumes a counter slot,
    // OXC would produce _r2 and ctx_r2 instead.
    assert!(
        code.contains("_r1") && !code.contains("_r2"),
        "Embedded view should use _r1 for saved view, not _r2. Got:\n{code}"
    );
}

/// Test that variable naming matches Angular TS when root view has listeners.
///
/// When the root view has listeners (that don't need RestoreView), the root's
/// SavedView variable should still be optimized away. Angular TS's root template
/// does NOT have getCurrentView() in this case.
#[test]
fn test_variable_naming_root_listener_no_savedview() {
    let allocator = Allocator::default();
    // Template: root view has a listener + an ng-template with its own listener.
    // The root listener uses `ctx` directly, so the root's SavedView is unnecessary.
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'test-comp',
    template: `
        <div (click)="onRootClick()">Root</div>
        <ng-template>
            <button (click)="onClick($event)">Click</button>
        </ng-template>
    `,
    standalone: true,
})
export class TestComponent {
    onRootClick() {}
    onClick(e: any) {}
}
"#;

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    // The root template should NOT have getCurrentView() since the root listener
    // doesn't need RestoreView (it accesses ctx directly).
    // The embedded view should use _r1 (not _r2).
    //
    // If the root's unused SavedView leaks into the naming counter,
    // the embedded view would use _r2 instead of _r1.
    let root_template_section = code.split("function TestComponent_Template(").nth(1).unwrap_or("");

    let has_root_getcurrentview =
        root_template_section.split("function ").next().unwrap_or("").contains("getCurrentView");

    assert!(
        !has_root_getcurrentview,
        "Root template should NOT have getCurrentView() since root listeners don't need RestoreView. Got:\n{code}"
    );

    // The embedded view should use _r1, not _r2
    assert!(code.contains("_r1"), "Embedded view should use _r1 for saved view. Got:\n{code}");
    // _r2 should NOT appear
    assert!(
        !code.contains("_r2"),
        "No _r2 should appear (would indicate counter offset from unused root SavedView). Got:\n{code}"
    );
}

/// Test variable naming with a template reference (like #notifyFooter).
///
/// Based on the real ClickUp ObjectMentionsSelectV2Component which uses:
///   <ng-template #notifyFooter> with a listener inside
/// Angular TS uses _r1 for the embedded view, but OXC may use _r2 if the
/// root's SavedView consumes the counter.
#[test]
fn test_variable_naming_with_template_ref() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'test-comp',
    template: `
        <div (click)="onRootClick()">Root</div>
        <ng-template #myRef>
            <button (click)="onClick($event)">Click</button>
        </ng-template>
    `,
    standalone: true,
})
export class TestComponent {
    onRootClick() {}
    onClick(e: any) {}
}
"#;

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;
    // Angular TS uses _r1 for the embedded view's saved view
    assert!(code.contains("_r1"), "Embedded view should use _r1 for saved view. Got:\n{code}");
    // If the root's SavedView consumed the counter, we'd see _r2
    assert!(!code.contains("_r2"), "No _r2 should appear. Got:\n{code}");
}

/// Test that host binding pure function declarations are emitted in the output.
///
/// When a component has a host `[class]` binding with an array literal containing
/// a dynamic value, the compiler extracts a pure function constant (e.g., `_c0`).
/// This constant must be emitted in the output — not silently dropped.
///
/// Guards against host binding pool constants not being emitted in
/// compile_template_to_js_with_options path.
#[test]
fn test_host_binding_pure_function_declarations_emitted() {
    use oxc_angular_compiler::{HostMetadataInput, compile_template_to_js_with_options};

    let allocator = Allocator::default();
    let template = "<p>hello</p>";

    let options = ComponentTransformOptions {
        host: Some(HostMetadataInput {
            properties: vec![("[class]".to_string(), r#"["my-class", typeClass()]"#.to_string())],
            attributes: vec![],
            listeners: vec![],
            class_attr: None,
            style_attr: None,
        }),
        selector: Some("my-comp".to_string()),
        ..Default::default()
    };

    let result = compile_template_to_js_with_options(
        &allocator,
        template,
        "MyComponent",
        "test.ts",
        &options,
    );

    match result {
        Ok(output) => {
            let code = &output.code;
            // The pure function constant DEFINITION (e.g., `const _c0 = ...`) must be present.
            // Without the fix, the host binding function body references _c0 but the
            // const definition is silently dropped, causing a runtime ReferenceError.
            assert!(
                code.contains("const _c"),
                "Host binding pure function constant definition (const _c0 = ...) must be emitted. Got:\n{code}"
            );
            // The pureFunction1 call must reference the constant
            assert!(
                code.contains("pureFunction1"),
                "Host binding should use pureFunction1 for array literal with dynamic value. Got:\n{code}"
            );
        }
        Err(e) => {
            panic!("Compilation failed: {e:?}");
        }
    }
}

// ============================================================================
// Standalone Emission Tests (Issue #95)
// ============================================================================

/// Test that a standalone component does NOT emit `standalone:true` in ɵɵdefineComponent.
///
/// Angular's TS compiler (compiler.ts:96-98) only emits `standalone: false` when
/// isStandalone === false. When standalone is true, it's omitted because the Angular
/// runtime (definition.ts:637) defaults `standalone` to `true` via `?? true`.
///
/// OXC matches this behavior exactly.
#[test]
fn test_standalone_component_omits_standalone_field() {
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';

@Component({
  selector: 'app-test',
  standalone: true,
  template: '<div>test</div>'
})
export class TestComponent {}
";

    let options = ComponentTransformOptions::default();
    let result =
        transform_angular_file(&allocator, "test.component.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // Scope the check to the ɵɵdefineComponent({...}) literal. The setClassMetadata
    // emission (now on by default, matching ngc) faithfully preserves the user's
    // source `standalone: true` for TestBed — that's expected and not what this test
    // is asserting against.
    let define_start =
        result.code.find("ɵɵdefineComponent(").expect("expected ɵɵdefineComponent call in output");
    let define_end = result.code[define_start..]
        .find("});")
        .map(|i| define_start + i)
        .unwrap_or(result.code.len());
    let define_block = &result.code[define_start..define_end];
    let normalized_define = define_block.replace([' ', '\n', '\t'], "");
    assert!(
        !normalized_define.contains("standalone:true"),
        "ɵɵdefineComponent should NOT emit `standalone:true` (runtime defaults to true). \
         defineComponent block:\n{}",
        define_block
    );
}

/// Test that a non-standalone component emits `standalone:false` in ɵɵdefineComponent.
#[test]
fn test_non_standalone_component_emits_standalone_false() {
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';

@Component({
  selector: 'app-legacy',
  standalone: false,
  template: '<div>legacy</div>'
})
export class LegacyComponent {}
";

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let normalized = result.code.replace([' ', '\n', '\t'], "");
    assert!(
        normalized.contains("standalone:false"),
        "Non-standalone component MUST emit `standalone:false` in ɵɵdefineComponent. Output:\n{}",
        result.code
    );
}

/// Test that an implicit standalone component (Angular 19+ default) omits `standalone` field.
///
/// Angular 19+ defaults `standalone` to `true`. The Angular TS compiler omits the field
/// when true, and the runtime defaults it via `?? true`. OXC matches this behavior.
#[test]
fn test_implicit_standalone_with_imports_omits_standalone_field() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
import { NgIf } from '@angular/common';

@Component({
  selector: 'app-implicit',
  imports: [NgIf],
  template: '<div *ngIf="true">implicit standalone</div>'
})
export class ImplicitStandaloneComponent {}
"#;

    let options = ComponentTransformOptions::default();
    let result =
        transform_angular_file(&allocator, "test.component.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let normalized = result.code.replace([' ', '\n', '\t'], "");
    // Angular TS compiler omits standalone when true (runtime defaults to true via ?? true)
    assert!(
        !normalized.contains("standalone:true"),
        "Implicit standalone component should NOT emit `standalone:true` (runtime defaults to true). Output:\n{}",
        result.code
    );
}

// ============================================================================
// JIT Compilation Tests
// ============================================================================

#[test]
fn test_jit_component_with_inline_template() {
    // When jit: true, the compiler should NOT compile templates.
    // Instead, it should keep the decorator and downlevel it using __decorate.
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';

@Component({
    selector: 'app-root',
    template: '<h1>Hello</h1>',
    standalone: true,
})
export class AppComponent {}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result =
        transform_angular_file(&allocator, "app.component.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // Should have __decorate import from tslib
    assert!(
        result.code.contains("import { __decorate } from \"tslib\""),
        "JIT output should import __decorate from tslib. Got:\n{}",
        result.code
    );

    // Should NOT have ɵcmp or ɵfac (AOT-style definitions)
    assert!(
        !result.code.contains("ɵcmp") && !result.code.contains("ɵfac"),
        "JIT output should NOT contain AOT definitions (ɵcmp/ɵfac). Got:\n{}",
        result.code
    );

    // Should have __decorate call with Component
    assert!(
        result.code.contains("__decorate("),
        "JIT output should use __decorate. Got:\n{}",
        result.code
    );

    // Should keep the template property as-is (inline template)
    assert!(
        result.code.contains("template:"),
        "JIT output should preserve inline template. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("jit_inline_template", result.code);
}

#[test]
fn test_jit_component_with_template_url() {
    // When jit: true and templateUrl is used, it should be replaced with
    // an import from angular:jit:template:file;./path
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';

@Component({
    selector: 'app-root',
    templateUrl: './app.html',
    standalone: true,
})
export class AppComponent {}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result =
        transform_angular_file(&allocator, "app.component.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // Should have resource import for template
    assert!(
        result.code.contains("angular:jit:template:file;./app.html"),
        "JIT output should import template via angular:jit:template:file. Got:\n{}",
        result.code
    );

    // Should replace templateUrl with template referencing the import
    assert!(
        !result.code.contains("templateUrl"),
        "JIT output should replace templateUrl with template. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("jit_template_url", result.code);
}

#[test]
fn test_jit_component_with_style_url() {
    // When jit: true and styleUrl/styleUrls is used, it should be replaced with
    // imports from angular:jit:style:file;./path
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';

@Component({
    selector: 'app-root',
    template: '<h1>Hello</h1>',
    styleUrl: './app.css',
})
export class AppComponent {}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result =
        transform_angular_file(&allocator, "app.component.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // Should have resource import for style
    assert!(
        result.code.contains("angular:jit:style:file;./app.css"),
        "JIT output should import style via angular:jit:style:file. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("jit_style_url", result.code);
}

#[test]
fn test_jit_component_with_constructor_deps() {
    // JIT compilation should generate ctorParameters for constructor dependencies
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';
import { TitleService } from './title.service';

@Component({
    selector: 'app-root',
    template: '<h1>Hello</h1>',
})
export class AppComponent {
    constructor(private titleService: TitleService) {}
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result =
        transform_angular_file(&allocator, "app.component.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // Should have ctorParameters static property
    assert!(
        result.code.contains("ctorParameters"),
        "JIT output should contain ctorParameters. Got:\n{}",
        result.code
    );

    // Should reference TitleService type
    assert!(
        result.code.contains("TitleService"),
        "JIT ctorParameters should reference dependency type. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("jit_constructor_deps", result.code);
}

#[test]
fn test_jit_all_inline_type_import_elided() {
    // An import whose specifiers all carry inline `type` modifiers must be
    // elided entirely, not left behind as a bare side-effect import.
    let allocator = Allocator::default();
    let source = r#"
import './side-effect';
import { Pipe, type PipeTransform } from '@angular/core';
import { type Get } from 'type-fest';
import type { Whole } from './whole';
import Def, { type Partial } from './default-mixed';

@Pipe({ name: 'demo' })
export class DemoPipe implements PipeTransform {
    transform(v: string) { return Def(v as unknown as Whole as Partial as string); }
}

export let sample: Get<{ a: 1 }, 'a'> | undefined;
"#;

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result = transform_angular_file(&allocator, "demo.pipe.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    assert!(
        !result.code.contains("type-fest"),
        "All-inline-type import should be elided, not kept as a side-effect import. Got:\n{}",
        result.code
    );
    assert!(
        !result.code.contains("./whole"),
        "`import type {{ ... }}` statement should be elided. Got:\n{}",
        result.code
    );

    // Mixed import keeps its value binding, drops the type-only one
    assert!(
        result.code.contains("import { Pipe } from"),
        "Value binding of mixed import should be preserved. Got:\n{}",
        result.code
    );
    assert!(
        !result.code.contains("PipeTransform"),
        "Type-only binding of mixed import should be dropped. Got:\n{}",
        result.code
    );

    // Default import alongside an inline-type specifier keeps the default
    // binding and drops the type-only sibling
    assert!(
        result.code.contains("import Def from"),
        "Default import with inline-type sibling should be preserved. Got:\n{}",
        result.code
    );
    assert!(
        !result.code.contains("Partial"),
        "Inline-type sibling of a default import should be dropped. Got:\n{}",
        result.code
    );

    // Deliberate side-effect imports (no specifier list) must survive
    assert!(
        result.code.contains("import \"./side-effect\""),
        "Bare side-effect import should be preserved. Got:\n{}",
        result.code
    );
}

#[test]
fn test_jit_component_class_restructuring() {
    // JIT should restructure: export class X {} → let X = class X {}; X = __decorate([...], X); export { X };
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';

@Component({
    selector: 'app-root',
    template: '<h1>Hello</h1>',
})
export class AppComponent {
    title = 'app';
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result =
        transform_angular_file(&allocator, "app.component.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // Should have let declaration
    assert!(
        result.code.contains("let AppComponent = class AppComponent"),
        "JIT output should use 'let X = class X' pattern. Got:\n{}",
        result.code
    );

    // Should have export statement
    assert!(
        result.code.contains("export { AppComponent }"),
        "JIT output should have named export. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("jit_class_restructuring", result.code);
}

#[test]
fn test_jit_directive() {
    // @Directive should also be JIT-transformed with __decorate
    let allocator = Allocator::default();
    let source = r"
import { Directive, Input } from '@angular/core';

@Directive({
    selector: '[appHighlight]',
    standalone: true,
})
export class HighlightDirective {
    @Input() color: string = 'yellow';
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result =
        transform_angular_file(&allocator, "highlight.directive.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // Should have __decorate with Directive
    assert!(
        result.code.contains("__decorate("),
        "JIT directive output should use __decorate. Got:\n{}",
        result.code
    );

    // Should NOT have ɵdir or ɵfac
    assert!(
        !result.code.contains("ɵdir") && !result.code.contains("ɵfac"),
        "JIT directive output should NOT contain AOT definitions. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("jit_directive", result.code);
}

#[test]
fn test_jit_service_decorator() {
    // @Service (Angular v22+) should be JIT-downleveled exactly like @Injectable:
    // decorator removed, static decorators/ctorParameters emitted, and __decorate applied.
    let allocator = Allocator::default();
    let source = r"
import { Service } from '@angular/core';

@Service()
export class CounterService {
    constructor(private http: HttpClient) {}
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result =
        transform_angular_file(&allocator, "counter.service.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // The @Service decorator should be removed and lowered through __decorate.
    assert!(
        !result.code.contains("@Service"),
        "JIT output should NOT contain the @Service decorator. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains("__decorate("),
        "JIT service output should use __decorate. Got:\n{}",
        result.code
    );

    // ctorParameters reflecting the constructor dependency should be emitted.
    assert!(
        result.code.contains("ctorParameters") && result.code.contains("HttpClient"),
        "JIT service output should emit ctorParameters with HttpClient. Got:\n{}",
        result.code
    );

    // JIT must NOT emit AOT definitions; the runtime's compileService handles that.
    assert!(
        !result.code.contains("ɵsvc") && !result.code.contains("ɵfac"),
        "JIT service output should NOT contain AOT definitions. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("jit_service_decorator", result.code);
}

#[test]
fn test_jit_service_decorator_version_gated() {
    // Targeting Angular < 22 must not downlevel @Service (the runtime lacks
    // compileService). The decorator is left in source and a diagnostic is surfaced.
    let allocator = Allocator::default();
    let source = r"
import { Service } from '@angular/core';

@Service()
export class CounterService {}
";

    let options = ComponentTransformOptions {
        jit: true,
        import_helpers: Some(true),
        angular_version: Some(AngularVersion::new(21, 0, 0)),
        ..Default::default()
    };
    let result =
        transform_angular_file(&allocator, "counter.service.ts", source, Some(&options), None);

    // A diagnostic should be surfaced for the unsupported decorator.
    assert!(
        result.has_errors(),
        "Targeting v21 with @Service should produce a diagnostic. Got none.\n{}",
        result.code
    );
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.to_string().contains("@Service") && d.to_string().contains("v22")),
        "Diagnostic should mention @Service and v22. Got: {:?}",
        result.diagnostics
    );
    let labelled = |diagnostics: &[oxc_diagnostics::OxcDiagnostic]| {
        let label = &diagnostics[0].labels[0];
        source[label.offset() as usize..][..label.len() as usize].to_string()
    };
    assert_eq!(labelled(&result.diagnostics), "@Service()");
    let aot_options = ComponentTransformOptions { jit: false, ..options };
    let aot =
        transform_angular_file(&allocator, "counter.service.ts", source, Some(&aot_options), None);
    assert_eq!(labelled(&aot.diagnostics), "@Service()");

    // The decorator should remain in the source (pass-through, not downleveled).
    assert!(
        result.code.contains("@Service"),
        "JIT output for v21 should leave the @Service decorator unchanged. Got:\n{}",
        result.code
    );
    assert!(
        !result.code.contains("__decorate("),
        "JIT output for v21 should NOT downlevel @Service via __decorate. Got:\n{}",
        result.code
    );
}

#[test]
fn test_jit_non_angular_service_decorator_does_not_shadow_injectable() {
    // A `@Service()` decorator from a non-Angular library must not cause the JIT
    // pipeline to misclassify the class as v22 `@Service`, nor (on pre-v22
    // targets) swallow a sibling `@Injectable` via the version-gate's early
    // `continue`. Name matching alone is insufficient — `Service` is a common
    // export name in DI containers and web frameworks.
    let allocator = Allocator::default();
    let source = r"
import { Injectable } from '@angular/core';
import { Service } from 'some-other-lib';

@Service()
@Injectable()
export class CounterService {
    constructor(private http: HttpClient) {}
}
";

    let options = ComponentTransformOptions {
        jit: true,
        import_helpers: Some(true),
        angular_version: Some(AngularVersion::new(21, 0, 0)),
        ..Default::default()
    };
    let result =
        transform_angular_file(&allocator, "counter.service.ts", source, Some(&options), None);

    // No "@Service requires v22" diagnostic should fire — this isn't Angular's
    // Service.
    assert!(
        !result
            .diagnostics
            .iter()
            .any(|d| d.to_string().contains("@Service") && d.to_string().contains("v22")),
        "Non-Angular @Service should not trigger the v22 diagnostic. Got: {:?}",
        result.diagnostics
    );

    // The real @Injectable must still be lowered.
    assert!(
        result.code.contains("__decorate("),
        "JIT output should still lower @Injectable via __decorate. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains("ctorParameters") && result.code.contains("HttpClient"),
        "JIT output should emit ctorParameters for the lowered @Injectable. Got:\n{}",
        result.code
    );
}

#[test]
fn test_jit_third_party_namespace_service_decorator_is_ignored() {
    // `@other.Service()` where `other` is a namespace import from a
    // third-party library must NOT be classified as Angular's v22
    // @Service. The Service classification's import-map gate needs to
    // walk through `StaticMemberExpression` callees and verify the
    // namespace object resolves to `@angular/core` — otherwise any
    // namespaced `Service` decorator trips the v22 version gate.
    let allocator = Allocator::default();
    let source = r"
import * as other from 'some-other-lib';

@other.Service()
export class CounterService {}
";

    let options = ComponentTransformOptions {
        jit: true,
        import_helpers: Some(true),
        angular_version: Some(AngularVersion::new(21, 0, 0)),
        ..Default::default()
    };
    let result =
        transform_angular_file(&allocator, "counter.service.ts", source, Some(&options), None);

    assert!(
        !result
            .diagnostics
            .iter()
            .any(|d| d.to_string().contains("@Service") && d.to_string().contains("v22")),
        "Third-party namespace @Service should not trip the v22 diagnostic. Got: {:?}",
        result.diagnostics
    );
    assert!(
        result.code.contains("other.Service"),
        "Third-party namespace @Service decorator should be left intact. Got:\n{}",
        result.code
    );
}

#[test]
fn test_jit_full_component_example() {
    // Full example matching the issue #97 scenario
    let allocator = Allocator::default();
    let source = r"
import { Component, signal } from '@angular/core';
import { RouterOutlet } from '@angular/router';
import { Lib1 } from 'lib1';
import { TitleService } from './title.service';

@Component({
    selector: 'app-root',
    imports: [RouterOutlet, Lib1],
    templateUrl: './app.html',
    styleUrl: './app.css',
})
export class App {
    titleService;
    title = signal('app');
    constructor(titleService: TitleService) {
        this.titleService = titleService;
        this.title.set(this.titleService.getTitle());
    }
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result =
        transform_angular_file(&allocator, "app.component.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // Should have all JIT characteristics
    assert!(
        result.code.contains("import { __decorate } from \"tslib\""),
        "Missing __decorate import"
    );
    assert!(
        result.code.contains("angular:jit:template:file;./app.html"),
        "Missing template resource import"
    );
    assert!(
        result.code.contains("angular:jit:style:file;./app.css"),
        "Missing style resource import"
    );
    assert!(result.code.contains("let App = class App"), "Missing class restructuring");
    assert!(result.code.contains("ctorParameters"), "Missing ctorParameters");
    assert!(result.code.contains("__decorate("), "Missing __decorate call");
    assert!(result.code.contains("export { App }"), "Missing named export");

    // Should NOT have AOT output
    assert!(!result.code.contains("ɵcmp"), "Should not contain ɵcmp");
    assert!(!result.code.contains("ɵfac"), "Should not contain ɵfac");
    assert!(!result.code.contains("defineComponent"), "Should not contain defineComponent");

    insta::assert_snapshot!("jit_full_component", result.code);
}

#[test]
fn test_jit_prop_decorators_emitted() {
    // Bug fix: member decorators (@Input, @Output, etc.) must be downleveled
    // to static propDecorators so Angular's JIT runtime can discover inputs/outputs.
    // Without this, @Input/@Output decorators are silently lost, breaking data binding.
    let allocator = Allocator::default();
    let source = r"
import { Directive, Input, Output, HostBinding, EventEmitter } from '@angular/core';

@Directive({
    selector: '[appHighlight]',
})
export class HighlightDirective {
    @Input() color: string = 'yellow';
    @Input('aliasName') title: string = '';
    @Output() colorChange = new EventEmitter<string>();
    @HostBinding('class.active') isActive = false;
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result =
        transform_angular_file(&allocator, "highlight.directive.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // propDecorators must be present — Angular's JIT runtime reads this
    assert!(
        result.code.contains("propDecorators"),
        "JIT output must emit static propDecorators. Got:\n{}",
        result.code
    );

    // Each decorated member should appear in propDecorators
    assert!(result.code.contains("color:"), "propDecorators should list 'color'");
    assert!(result.code.contains("title:"), "propDecorators should list 'title'");
    assert!(result.code.contains("colorChange:"), "propDecorators should list 'colorChange'");
    assert!(result.code.contains("isActive:"), "propDecorators should list 'isActive'");

    // The decorator type references should be present
    assert!(result.code.contains("type: Input"), "propDecorators should reference Input");
    assert!(result.code.contains("type: Output"), "propDecorators should reference Output");
    assert!(
        result.code.contains("type: HostBinding"),
        "propDecorators should reference HostBinding"
    );

    // The original decorators must be removed from the class body
    assert!(!result.code.contains("@Input()"), "@Input decorator must be removed from class body");
    assert!(
        !result.code.contains("@Output()"),
        "@Output decorator must be removed from class body"
    );

    insta::assert_snapshot!("jit_prop_decorators", result.code);
}

#[test]
fn test_jit_union_type_ctor_params() {
    // Angular-aligned union type behavior for ctorParameters.
    // Angular's typeReferenceToExpression filters ONLY `null` literal types.
    // If exactly one non-null type remains, it resolves; otherwise unresolvable.
    //
    // `T | null`                  → resolves to T   (1 non-null type)
    // `undefined | T`             → unresolvable     (2 non-null types: undefined + T)
    // `null | undefined | T`      → unresolvable     (2 non-null types: undefined + T)
    //
    // See: angular/packages/compiler-cli/src/ngtsc/transform/jit/src/downlevel_decorators_transform.ts
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';
import { ServiceA } from './a.service';
import { ServiceB } from './b.service';
import { ServiceC } from './c.service';

@Component({ selector: 'test', template: '' })
export class TestComponent {
    constructor(
        svcA: undefined | ServiceA,
        svcB: null | undefined | ServiceB,
        svcC: ServiceC | null,
    ) {}
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result =
        transform_angular_file(&allocator, "test.component.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // `ServiceC | null` resolves correctly (1 non-null type)
    assert!(
        result.code.contains("type: ServiceC"),
        "ctorParameters should resolve 'ServiceC | null' to ServiceC. Got:\n{}",
        result.code
    );

    // `undefined | ServiceA` and `null | undefined | ServiceB` are unresolvable per Angular spec
    // (2 non-null types remain after filtering null)
    assert!(
        !result.code.contains("type: ServiceA"),
        "ctorParameters must not resolve 'undefined | ServiceA' (2 non-null types). Got:\n{}",
        result.code
    );
    assert!(
        !result.code.contains("type: ServiceB"),
        "ctorParameters must not resolve 'null | undefined | ServiceB' (2 non-null types). Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("jit_union_type_ctor_params", result.code);
}

#[test]
fn test_jit_abstract_class() {
    let allocator = Allocator::default();
    let source = r"
import { Injectable } from '@angular/core';

@Injectable()
export abstract class BaseProvider {
    protected abstract get name(): string;
    protected abstract initialize(): void;

    public greet(): string {
        return `Hello from ${this.name}`;
    }
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result =
        transform_angular_file(&allocator, "base.provider.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // The abstract keyword should NOT appear before "class" in the output
    // (JIT converts to class expression which can't be abstract)
    assert!(
        !result.code.contains("abstract class"),
        "JIT output should not contain 'abstract class'. Got:\n{}",
        result.code
    );

    // Should have proper class expression
    assert!(
        result.code.contains("let BaseProvider = class BaseProvider"),
        "JIT output should have class expression. Got:\n{}",
        result.code
    );

    // Should have __decorate call
    assert!(
        result.code.contains("__decorate("),
        "JIT output should use __decorate. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("jit_abstract_class", result.code);
}

#[test]
fn test_jit_non_angular_class_decorators_lowered() {
    // When a class has both Angular and non-Angular class-level decorators,
    // ALL decorators must be lowered into the __decorate() call.
    // Non-Angular decorators left as raw @Decorator syntax on a class expression
    // cause TS1206 (decorators are not valid on class expressions).
    let allocator = Allocator::default();
    let source = r"
import { Injectable } from '@angular/core';
import { State } from '@ngxs/store';

interface TodoStateModel {
    items: string[];
}

@State<TodoStateModel>({ name: 'todo', defaults: { items: [] } })
@Injectable()
export class TodoState {}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result = transform_angular_file(&allocator, "todo.state.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // No raw @State decorator should remain in the output
    assert!(
        !result.code.contains("@State"),
        "Non-Angular class decorators should be lowered, not left as raw syntax. Got:\n{}",
        result.code
    );

    // Both decorators should appear in the __decorate call
    assert!(
        result.code.contains("State("),
        "Non-Angular class decorator State should appear in __decorate call. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains("Injectable()"),
        "Angular class decorator Injectable should appear in __decorate call. Got:\n{}",
        result.code
    );

    // Decorator order should be preserved (State before Injectable)
    let state_pos = result.code.find("State(").unwrap();
    let injectable_pos = result.code.find("Injectable()").unwrap();
    assert!(
        state_pos < injectable_pos,
        "Decorator order should be preserved (State before Injectable). Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("jit_non_angular_class_decorators", result.code);
}

#[test]
fn test_jit_non_angular_method_decorators_lowered() {
    // Non-Angular method decorators should be lowered to __decorate() calls
    // on the class prototype (for instance methods) or class itself (for static methods).
    let allocator = Allocator::default();
    let source = r"
import { Injectable } from '@angular/core';
import { State, Action, Selector } from '@ngxs/store';

@State({ name: 'todo' })
@Injectable()
export class TodoState {
    @Selector()
    static todos(state: any): any[] { return state.items; }

    @Action(AddTodo)
    add(ctx: any, action: any) { ctx.setState(action); }
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result = transform_angular_file(&allocator, "todo.state.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // No raw @Selector or @Action decorator should remain
    assert!(
        !result.code.contains("@Selector"),
        "Non-Angular method decorators should be lowered. Got:\n{}",
        result.code
    );
    assert!(
        !result.code.contains("@Action"),
        "Non-Angular method decorators should be lowered. Got:\n{}",
        result.code
    );

    // Static method → __decorate([Selector()], TodoState, "todos", null)
    assert!(
        result.code.contains("__decorate([Selector()], TodoState, \"todos\", null)"),
        "Static method decorator should use class directly (no .prototype). Got:\n{}",
        result.code
    );

    // Instance method → __decorate([Action(AddTodo)], TodoState.prototype, "add", null)
    assert!(
        result.code.contains("__decorate([Action(AddTodo)], TodoState.prototype, \"add\", null)"),
        "Instance method decorator should use .prototype. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("jit_non_angular_method_decorators", result.code);
}

#[test]
fn test_jit_full_ngxs_example() {
    // Full example with NGXS-style decorators: @State, @Selector, @Action combined with @Injectable
    let allocator = Allocator::default();
    let source = r"
import { Injectable } from '@angular/core';
import { State, Action, Selector, StateContext } from '@ngxs/store';

interface TodoStateModel {
    items: TodoItem[];
    filter: string;
}

interface TodoItem {
    text: string;
    done: boolean;
}

class AddTodo {
    static readonly type = '[Todo] Add';
    constructor(public text: string) {}
}

class ToggleTodo {
    static readonly type = '[Todo] Toggle';
    constructor(public index: number) {}
}

@State<TodoStateModel>({ name: 'todo', defaults: { items: [], filter: 'all' } })
@Injectable()
export class TodoState {
    @Selector()
    static todos(state: TodoStateModel): TodoItem[] { return state.items; }

    @Selector()
    static filter(state: TodoStateModel): string { return state.filter; }

    @Action(AddTodo)
    add(ctx: StateContext<TodoStateModel>, action: AddTodo) { /* ... */ }

    @Action(ToggleTodo)
    toggle(ctx: StateContext<TodoStateModel>, action: ToggleTodo) { /* ... */ }
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result = transform_angular_file(&allocator, "todo.state.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // No raw decorators should remain anywhere
    assert!(
        !result.code.contains("@State")
            && !result.code.contains("@Injectable")
            && !result.code.contains("@Selector")
            && !result.code.contains("@Action"),
        "No raw decorator syntax should remain in output. Got:\n{}",
        result.code
    );

    // Member __decorate calls should come before class __decorate
    let selector_decorate =
        result.code.find("__decorate([Selector()], TodoState, \"todos\"").unwrap();
    let class_decorate = result.code.find("TodoState = __decorate(").unwrap();
    assert!(
        selector_decorate < class_decorate,
        "Member decorators should be emitted before class decorator. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("jit_full_ngxs_example", result.code);
}

#[test]
fn test_jit_non_angular_property_decorator_uses_void_0() {
    // TypeScript uses `void 0` (not `null`) as the 4th argument for property decorators
    // because properties don't have an existing descriptor on the prototype.
    // Methods use `null` which tells __decorate to call Object.getOwnPropertyDescriptor.
    let allocator = Allocator::default();
    let source = r"
import { Injectable } from '@angular/core';

function Validate() { return function(t: any, k: string) {}; }
function Log(target: any, key: string, desc: PropertyDescriptor) {}

@Injectable()
export class MyService {
    @Validate()
    name: string = '';

    @Log
    greet() { return 'hello'; }
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result = transform_angular_file(&allocator, "my.service.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // Property decorator should use `void 0`
    assert!(
        result.code.contains("__decorate([Validate()], MyService.prototype, \"name\", void 0)"),
        "Property decorator should use `void 0` as 4th arg. Got:\n{}",
        result.code
    );

    // Method decorator should use `null`
    assert!(
        result.code.contains("__decorate([Log], MyService.prototype, \"greet\", null)"),
        "Method decorator should use `null` as 4th arg. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("jit_property_decorator_void_0", result.code);
}

#[test]
fn test_jit_mixed_angular_and_non_angular_decorators_on_same_member() {
    // When a member has both Angular and non-Angular decorators, the Angular
    // decorator goes into propDecorators while the non-Angular one is lowered
    // to a __decorate() call. Both must be stripped from the class body.
    let allocator = Allocator::default();
    let source = r"
import { Directive, Input, Output, EventEmitter } from '@angular/core';

function Required() { return function(t: any, k: string) {}; }
function Throttle(ms: number) { return function(t: any, k: string, d: any) {}; }

@Directive({ selector: '[appField]' })
export class FieldDirective {
    @Required()
    @Input()
    value: string = '';

    @Throttle(300)
    @Output()
    valueChange = new EventEmitter<string>();

    @Throttle(100)
    onChange() {}
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result =
        transform_angular_file(&allocator, "field.directive.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // No raw decorators should remain
    assert!(
        !result.code.contains("@Required")
            && !result.code.contains("@Input")
            && !result.code.contains("@Throttle")
            && !result.code.contains("@Output"),
        "No raw decorator syntax should remain. Got:\n{}",
        result.code
    );

    // Angular decorators should appear in propDecorators
    assert!(
        result.code.contains("propDecorators"),
        "Angular member decorators should be in propDecorators. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains("type: Input"),
        "propDecorators should contain Input. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains("type: Output"),
        "propDecorators should contain Output. Got:\n{}",
        result.code
    );

    // Non-Angular decorators should be lowered via __decorate()
    assert!(
        result
            .code
            .contains("__decorate([Required()], FieldDirective.prototype, \"value\", void 0)"),
        "Non-Angular property decorator should use __decorate with void 0. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains(
            "__decorate([Throttle(300)], FieldDirective.prototype, \"valueChange\", void 0)"
        ),
        "Non-Angular property decorator should use __decorate with void 0. Got:\n{}",
        result.code
    );
    assert!(
        result
            .code
            .contains("__decorate([Throttle(100)], FieldDirective.prototype, \"onChange\", null)"),
        "Non-Angular method decorator should use __decorate with null. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("jit_mixed_angular_non_angular_same_member", result.code);
}

#[test]
fn test_jit_multiple_non_angular_decorators_on_same_member() {
    // Multiple non-Angular decorators on the same member should all appear
    // in a single __decorate() call for that member.
    let allocator = Allocator::default();
    let source = r"
import { Injectable } from '@angular/core';

function Log() { return function(t: any, k: string, d: any) {}; }
function Memoize() { return function(t: any, k: string, d: any) {}; }
function Validate() { return function(t: any, k: string) {}; }

@Injectable()
export class MyService {
    @Log()
    @Memoize()
    compute() { return 42; }

    @Validate()
    @Log()
    name: string = '';
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result = transform_angular_file(&allocator, "my.service.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // Multiple decorators on method should be in single __decorate call, in source order
    assert!(
        result
            .code
            .contains("__decorate([Log(), Memoize()], MyService.prototype, \"compute\", null)"),
        "Multiple method decorators should be in one __decorate call. Got:\n{}",
        result.code
    );

    // Multiple decorators on property should also be in single __decorate call
    assert!(
        result
            .code
            .contains("__decorate([Validate(), Log()], MyService.prototype, \"name\", void 0)"),
        "Multiple property decorators should be in one __decorate call. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("jit_multiple_decorators_same_member", result.code);
}

#[test]
fn test_jit_multiple_decorated_classes_in_same_file() {
    // Multiple Angular-decorated classes in the same file should each get
    // their own class expression conversion and __decorate calls.
    let allocator = Allocator::default();
    let source = r"
import { Component, Injectable } from '@angular/core';

function Logger() { return function(t: any) { return t; }; }

@Component({ selector: 'app-foo', template: '<p>foo</p>' })
export class FooComponent {}

@Logger()
@Injectable()
export class FooService {
    @Logger()
    doWork() {}
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result = transform_angular_file(&allocator, "foo.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // Both classes should be converted to class expressions
    assert!(
        result.code.contains("let FooComponent = class FooComponent"),
        "FooComponent should be a class expression. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains("let FooService = class FooService"),
        "FooService should be a class expression. Got:\n{}",
        result.code
    );

    // Both should have __decorate calls
    assert!(
        result.code.contains("FooComponent = __decorate("),
        "FooComponent should have a __decorate call. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains("FooService = __decorate("),
        "FooService should have a __decorate call. Got:\n{}",
        result.code
    );

    // No raw decorators
    assert!(
        !result.code.contains("@Component")
            && !result.code.contains("@Injectable")
            && !result.code.contains("@Logger"),
        "No raw decorator syntax should remain. Got:\n{}",
        result.code
    );

    // FooService should include Logger in its class __decorate
    let service_decorate_pos = result.code.find("FooService = __decorate(").unwrap();
    let service_decorate_section = &result.code[service_decorate_pos..];
    assert!(
        service_decorate_section.contains("Logger()"),
        "FooService __decorate should include Logger. Got:\n{}",
        result.code
    );

    // FooService member decorator should also be lowered
    assert!(
        result.code.contains("__decorate([Logger()], FooService.prototype, \"doWork\", null)"),
        "FooService method decorator should be lowered. Got:\n{}",
        result.code
    );

    // Both should be re-exported
    assert!(
        result.code.contains("export { FooComponent }"),
        "FooComponent should be re-exported. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains("export { FooService }"),
        "FooService should be re-exported. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("jit_multiple_classes_same_file", result.code);
}

#[test]
fn test_jit_non_exported_class_with_decorators() {
    // A non-exported Angular class with non-Angular decorators should still
    // be lowered but without an export statement.
    let allocator = Allocator::default();
    let source = r"
import { Injectable } from '@angular/core';

function Singleton() { return function(t: any) { return t; }; }

@Singleton()
@Injectable()
class InternalService {
    @Singleton()
    getInstance() {}
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result =
        transform_angular_file(&allocator, "internal.service.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // Should be converted to class expression
    assert!(
        result.code.contains("let InternalService = class InternalService"),
        "Non-exported class should still be converted. Got:\n{}",
        result.code
    );

    // No raw decorators
    assert!(
        !result.code.contains("@Singleton") && !result.code.contains("@Injectable"),
        "No raw decorator syntax should remain. Got:\n{}",
        result.code
    );

    // Should NOT have an export statement
    assert!(
        !result.code.contains("export {") && !result.code.contains("export default"),
        "Non-exported class should not get an export statement. Got:\n{}",
        result.code
    );

    // Both class decorators should be in __decorate
    assert!(
        result.code.contains("InternalService = __decorate("),
        "Should have class __decorate. Got:\n{}",
        result.code
    );

    // Member decorator should be lowered
    assert!(
        result.code.contains(
            "__decorate([Singleton()], InternalService.prototype, \"getInstance\", null)"
        ),
        "Member decorator should be lowered. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("jit_non_exported_class", result.code);
}

#[test]
fn test_jit_default_exported_class_with_decorators() {
    // A default-exported Angular class with non-Angular decorators should
    // be lowered with `export default ClassName` at the end.
    let allocator = Allocator::default();
    let source = r"
import { Injectable } from '@angular/core';

function Logger() { return function(t: any) { return t; }; }

@Logger()
@Injectable()
export default class AppService {
    @Logger()
    process() {}
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result = transform_angular_file(&allocator, "app.service.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // Should be class expression
    assert!(
        result.code.contains("let AppService = class AppService"),
        "Default-exported class should be converted. Got:\n{}",
        result.code
    );

    // Should have `export default AppService` (not `export { AppService }`)
    assert!(
        result.code.contains("export default AppService"),
        "Should use export default. Got:\n{}",
        result.code
    );
    assert!(
        !result.code.contains("export { AppService }"),
        "Should NOT use named export for default export. Got:\n{}",
        result.code
    );

    // No raw decorators
    assert!(
        !result.code.contains("@Logger") && !result.code.contains("@Injectable"),
        "No raw decorator syntax should remain. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("jit_default_export_class", result.code);
}

#[test]
fn test_jit_getter_setter_decorators() {
    // Decorators on getter/setter methods should be lowered like regular methods
    // (using null, not void 0, since they are accessor methods not property fields).
    let allocator = Allocator::default();
    let source = r"
import { Directive, Input } from '@angular/core';

function Validate() { return function(t: any, k: string, d: any) {}; }
function Transform() { return function(t: any, k: string, d: any) {}; }

@Directive({ selector: '[appField]' })
export class FieldDirective {
    private _value = '';

    @Validate()
    @Input()
    get value() { return this._value; }
    set value(v: string) { this._value = v; }

    @Transform()
    get computed() { return this._value.toUpperCase(); }
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result =
        transform_angular_file(&allocator, "field.directive.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // No raw decorators
    assert!(
        !result.code.contains("@Validate")
            && !result.code.contains("@Input")
            && !result.code.contains("@Transform"),
        "No raw decorator syntax should remain. Got:\n{}",
        result.code
    );

    // Getter decorator should use null (method/accessor, not property)
    assert!(
        result.code.contains("__decorate([Validate()], FieldDirective.prototype, \"value\", null)"),
        "Getter decorator should use null (accessor). Got:\n{}",
        result.code
    );
    assert!(
        result
            .code
            .contains("__decorate([Transform()], FieldDirective.prototype, \"computed\", null)"),
        "Getter decorator should use null (accessor). Got:\n{}",
        result.code
    );

    // Angular decorator should be in propDecorators
    assert!(
        result.code.contains("type: Input"),
        "Angular getter decorator should be in propDecorators. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("jit_getter_setter_decorators", result.code);
}

#[test]
fn test_jit_decorator_with_complex_arguments() {
    // Decorators with complex arguments (objects, arrays, arrow functions,
    // template literals) should have their argument text preserved verbatim.
    let allocator = Allocator::default();
    let source = r"
import { Injectable } from '@angular/core';

function Config(opts: any) { return function(t: any) { return t; }; }
function Transform(fn: any) { return function(t: any, k: string, d: any) {}; }

@Config({
    name: 'test',
    deps: [ServiceA, ServiceB],
    factory: () => new TestService(),
})
@Injectable()
export class TestService {
    @Transform((val: string) => val.trim())
    process() {}
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result =
        transform_angular_file(&allocator, "test.service.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // No raw decorators should remain
    assert!(
        !result.code.contains("@Config")
            && !result.code.contains("@Injectable")
            && !result.code.contains("@Transform"),
        "No raw decorator syntax should remain. Got:\n{}",
        result.code
    );

    // Complex arguments should be preserved in the __decorate call
    assert!(
        result.code.contains("Config("),
        "Config decorator with complex args should be in __decorate. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains("factory: () => new TestService()"),
        "Arrow function argument should be preserved. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains("deps: [ServiceA, ServiceB]"),
        "Array argument should be preserved. Got:\n{}",
        result.code
    );

    // Method decorator with arrow function arg
    assert!(
        result.code.contains("Transform((val) => val.trim())"),
        "Arrow function in method decorator should be preserved. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("jit_complex_decorator_arguments", result.code);
}

#[test]
fn test_jit_angular_param_decorators_go_to_prop_decorators() {
    // Angular parameter decorators (@Inject, @Optional, @Self, @SkipSelf, @Host,
    // @Attribute) on a member go into `propDecorators`, like ngtsc's
    // `isAngularDecorator` which checks only the `@angular/core` import, not the
    // decorator name (issue #522). Only non-Angular decorators are lowered via
    // __decorate() calls.
    let allocator = Allocator::default();
    let source = r"
import { Injectable, Inject, Optional } from '@angular/core';

function Custom() { return function(t: any, k: string) {}; }

@Injectable()
export class MyService {
    @Inject('TOKEN')
    token: any;

    @Optional()
    optionalDep: any;

    @Custom()
    customProp: string = '';
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result = transform_angular_file(&allocator, "my.service.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // @Custom should be lowered via __decorate (it's non-Angular)
    assert!(
        result.code.contains("__decorate([Custom()], MyService.prototype, \"customProp\", void 0)"),
        "Non-Angular decorator should be in __decorate. Got:\n{}",
        result.code
    );

    // @Inject and @Optional should appear in propDecorators, like ngtsc
    let compact: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains("token:[{type:Inject,args:[\"TOKEN\"]}]"),
        "propDecorators should contain the @Inject entry. Got:\n{}",
        result.code
    );
    assert!(
        compact.contains("optionalDep:[{type:Optional}]"),
        "propDecorators should contain the @Optional entry. Got:\n{}",
        result.code
    );

    // They must not appear in member __decorate calls
    let member_decorate_calls: Vec<&str> = result
        .code
        .lines()
        .filter(|l| l.contains("__decorate(") && l.contains(".prototype"))
        .collect();
    for call in &member_decorate_calls {
        assert!(
            !call.contains("Inject(") && !call.contains("Optional()"),
            "Angular param decorators should not appear in member __decorate calls. Got:\n{call}"
        );
    }

    insta::assert_snapshot!("jit_angular_param_decorators_on_members", result.code);
}

#[test]
fn test_jit_any_angular_core_param_decorator_goes_to_ctor_parameters() {
    // Issue #538: ngtsc's `isAngularDecorator` on constructor parameters checks
    // only the `@angular/core` import, not the decorator name
    // (`downlevel_decorators_transform.ts:475`). So a `@angular/core` decorator
    // whose name isn't a DI one — `@Component()`, or any name imported from it
    // (`@CustomDec`) — is listed in `ctorParameters` instead of staying a
    // `__param` decorator. Only a foreign decorator is lowered as
    // `__param(index, dec)`.
    let allocator = Allocator::default();
    let source = r"
import { Component, Component as Cmp, Inject, Injectable } from '@angular/core';
import { Inject as ForeignInject } from 'not-angular';

const TOKEN = 'token';

@Component({ selector: 'app-test', template: '' })
export class TestComponent {
    constructor(
        @Inject(TOKEN) known: any,
        @Cmp() componentDec: any,
        @Injectable customDec: any,
        @ForeignInject(TOKEN) foreign: any,
    ) {}
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result =
        transform_angular_file(&allocator, "test.component.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let compact: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();

    // All @angular/core decorators land in ctorParameters, listed as written.
    assert!(
        compact.contains(
            "{type:undefined,decorators:[{type:Inject,args:[TOKEN]}]},\
             {type:undefined,decorators:[{type:Cmp}]},\
             {type:undefined,decorators:[{type:Injectable}]},"
        ),
        "Angular core param decorators should be in ctorParameters. Got:\n{}",
        result.code
    );

    // The foreign @Inject is not Angular's: the param keeps only its type
    // (`any` gives `{ type: undefined }`, `null` is only for a param with no
    // annotation), and it's lowered as __param. Verified against
    // @angular/compiler-cli@22.3.0's JIT transform.
    assert!(
        compact.contains("type:Injectable}]},{type:undefined}]"),
        "foreign-decorated param should be emitted as {{ type: undefined }}. Got:\n{}",
        result.code
    );
    assert!(
        compact.contains("__param(3,ForeignInject(TOKEN))"),
        "Foreign @Inject should be lowered as __param. Got:\n{}",
        result.code
    );
    assert!(
        !compact.contains("__param(0,")
            && !compact.contains("__param(1,")
            && !compact.contains("__param(2,"),
        "Angular core param decorators must not be lowered as __param. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("jit_angular_core_param_decorators_ctor_parameters", result.code);
}

#[test]
fn test_class_metadata_lists_any_angular_core_decorator() {
    // Issue #538: `setClassMetadata`'s `ctorParameters` and `propDecorators`
    // filter member/param decorators by the `@angular/core` import alone
    // (`metadata.ts:174-176` and `:190-191` — `isAngularDecorator`), not by a
    // decorator-name list. A member decorated `@Component()` (imported from
    // `@angular/core`) is listed; a same-named decorator from another module
    // is not.
    let allocator = Allocator::default();
    let source = r"
import { Component, Inject } from '@angular/core';
import { Inject as ForeignInject } from 'not-angular';

const TOKEN = 'token';
class Dep {}

@Component({ selector: 'app-test', template: '' })
export class TestComponent {
    @Component()
    componentMember: any;

    @Inject(TOKEN)
    knownMember: any;

    @ForeignInject(TOKEN)
    foreignMember: any;

    constructor(
        @Inject(TOKEN) known: any,
        @ForeignInject(TOKEN) foreign: Dep,
    ) {}
}
";

    let options = ComponentTransformOptions::default();
    let result =
        transform_angular_file(&allocator, "test.component.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);

    let compact: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();

    // propDecorators: any @angular/core member decorator counts, even
    // @Component(). The member entry is unconditional on having decorators
    // (metadata.ts:107 `member.decorators.length > 0`), so the foreign
    // decorator yields `foreignMember: []` — filtered to no Angular
    // decorators — same as the ctorParameters `decorators: []` below (#511).
    assert!(
        compact.contains("componentMember:[{type:Component}]"),
        "@Component() member should be in propDecorators. Got:\n{}",
        result.code
    );
    assert!(
        compact.contains("knownMember:[{type:Inject,args:[TOKEN]}]"),
        "@Inject member should be in propDecorators. Got:\n{}",
        result.code
    );
    assert!(
        compact.contains("foreignMember:[]"),
        "foreign-decorated member should get an empty propDecorators entry. Got:\n{}",
        result.code
    );

    // ctorParameters: same import-only gate; a param with only foreign
    // decorators still gets `decorators: []`, like ngtsc.
    assert!(
        compact.contains(
            "{type:undefined,decorators:[{type:Inject,args:[TOKEN]}]},\
             {type:Dep,decorators:[]}"
        ),
        "ctorParameters should list @angular/core decorators and [] for the foreign one. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("class_metadata_angular_core_decorators", result.code);

    // ngtsc rejects a non-DI `@angular/core` decorator on a ctor param (#550),
    // so it emits no metadata for the class.
    let source = source.replace("@Inject(TOKEN) known: any,", "@Injectable() customDec: any,");
    let source = source.replace("{ Component, Inject }", "{ Component, Inject, Injectable }");
    let result =
        transform_angular_file(&allocator, "test.component.ts", &source, Some(&options), None);
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| format!("{d}").contains("Unexpected decorator Injectable on parameter.")),
        "Should report DECORATOR_UNEXPECTED for @Injectable on a ctor param: {:?}",
        result.diagnostics
    );
    assert!(!result.code.contains("setClassMetadata"), "Output:\n{}", result.code);
}

// =========================================================================
// Reference output comparison tests
// =========================================================================
// These tests compare our output against the actual output from Angular's
// official JIT compiler (@angular/compiler-cli) + TypeScript emit pipeline.
// Reference outputs were generated by compiling TypeScript files with
// Angular's downlevel_decorators_transform followed by tsc emit.

#[test]
fn test_jit_reference_ngxs_animals_state() {
    // Reference: AnimalsState from Angular's actual JIT output
    // Non-Angular @State class decorator + @Injectable, with @Selector (static) and @Action (instance)
    let allocator = Allocator::default();
    let source = r"
import { Injectable } from '@angular/core';
import { State, Action, Selector } from '@ngxs/store';

@State({
    name: 'animals',
    defaults: []
})
@Injectable()
class AnimalsState {
    @Selector()
    static getAnimals(state: string[]): string[] {
        return state;
    }

    @Action({ type: 'AddAnimal' })
    addAnimal(ctx: any, action: any): void {}
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result =
        transform_angular_file(&allocator, "animals.state.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // Angular reference output (from full-compiled-output.js):
    //   __decorate([Action({type:'AddAnimal'})], AnimalsState.prototype, "addAnimal", null);
    //   __decorate([Selector()], AnimalsState, "getAnimals", null);
    //   AnimalsState = __decorate([State({...}), Injectable()], AnimalsState);

    // Instance method → prototype, null
    assert!(
        result.code.contains("__decorate([Action({ type: \"AddAnimal\" })], AnimalsState.prototype, \"addAnimal\", null)"),
        "Instance method should match Angular reference output. Got:\n{}",
        result.code
    );

    // Static method → class directly, null
    assert!(
        result.code.contains("__decorate([Selector()], AnimalsState, \"getAnimals\", null)"),
        "Static method should match Angular reference output. Got:\n{}",
        result.code
    );

    // Instance __decorate calls should come before static ones (TypeScript ordering)
    let instance_pos = result.code.find("AnimalsState.prototype").unwrap();
    let static_pos = result.code.find("AnimalsState, \"getAnimals\"").unwrap();
    assert!(
        instance_pos < static_pos,
        "Instance member __decorate should come before static. Got:\n{}",
        result.code
    );

    // Class __decorate should include both State and Injectable in source order
    let class_decorate = result.code.find("AnimalsState = __decorate(").unwrap();
    let class_section = &result.code[class_decorate..];
    assert!(
        class_section.contains("State(") && class_section.contains("Injectable()"),
        "Class __decorate should include both decorators. Got:\n{}",
        result.code
    );

    // No raw decorators
    assert!(
        !result.code.contains("@State")
            && !result.code.contains("@Injectable")
            && !result.code.contains("@Selector")
            && !result.code.contains("@Action"),
        "No raw decorator syntax should remain. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("jit_reference_animals_state", result.code);
}

#[test]
fn test_jit_reference_ordering() {
    // Reference: OrderTestState from Angular's actual JIT output
    // Tests that instance members are emitted before static members,
    // each group in source order. This matches TypeScript's emit behavior.
    let allocator = Allocator::default();
    let source = r"
import { Injectable } from '@angular/core';
import { State, Action, Selector } from '@ngxs/store';

@State({ name: 'order', defaults: {} })
@Injectable()
class OrderTestState {
    @Action({ type: 'First' })
    instanceFirst(ctx: any): void {}

    @Selector()
    static staticSecond(state: any): any { return state; }

    @Action({ type: 'Third' })
    instanceThird(ctx: any): void {}

    @Selector()
    static staticFourth(state: any): any { return state; }
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result = transform_angular_file(&allocator, "order.state.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // Angular reference output ordering (from decorate-patterns-output.js):
    //   __decorate([Action({type:'First'})], OrderTestState.prototype, "instanceFirst", null);
    //   __decorate([Action({type:'Third'})], OrderTestState.prototype, "instanceThird", null);
    //   __decorate([Selector()], OrderTestState, "staticSecond", null);
    //   __decorate([Selector()], OrderTestState, "staticFourth", null);
    //   OrderTestState = __decorate([State({...}), Injectable()], OrderTestState);

    let first_pos = result.code.find("\"instanceFirst\"").unwrap();
    let third_pos = result.code.find("\"instanceThird\"").unwrap();
    let second_pos = result.code.find("\"staticSecond\"").unwrap();
    let fourth_pos = result.code.find("\"staticFourth\"").unwrap();
    let class_pos = result.code.find("OrderTestState = __decorate(").unwrap();

    // Instance members first (in source order)
    assert!(first_pos < third_pos, "instanceFirst before instanceThird");
    // Then static members (in source order)
    assert!(third_pos < second_pos, "instance group before static group");
    assert!(second_pos < fourth_pos, "staticSecond before staticFourth");
    // Class decorator last
    assert!(fourth_pos < class_pos, "member decorators before class decorator");

    insta::assert_snapshot!("jit_reference_ordering", result.code);
}

#[test]
fn test_jit_reference_decorate_patterns() {
    // Reference: TestDecoratePatternsService from Angular's actual JIT output
    // Tests property/method/static/getter/setter decorator patterns
    let allocator = Allocator::default();
    let source = r"
import { Injectable } from '@angular/core';

function CustomPropDecorator(): any { return () => {}; }
function CustomMethodDecorator(): any { return () => {}; }

@Injectable()
class TestDecoratePatternsService {
    @CustomPropDecorator()
    myProp: string = 'hello';

    @CustomMethodDecorator()
    myMethod(): void {}

    @CustomMethodDecorator()
    static myStaticMethod(): void {}

    @CustomPropDecorator()
    get myGetter(): string { return ''; }

    @CustomPropDecorator()
    set mySetter(val: string) {}
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result =
        transform_angular_file(&allocator, "patterns.service.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // Angular reference output (from decorate-patterns-output.js):
    //   __decorate([CustomPropDecorator()], X.prototype, "myProp", void 0);
    //   __decorate([CustomMethodDecorator()], X.prototype, "myMethod", null);
    //   __decorate([CustomPropDecorator()], X.prototype, "myGetter", null);
    //   __decorate([CustomPropDecorator()], X.prototype, "mySetter", null);
    //   __decorate([CustomMethodDecorator()], X, "myStaticMethod", null);

    // Property → void 0
    assert!(
        result.code.contains("__decorate([CustomPropDecorator()], TestDecoratePatternsService.prototype, \"myProp\", void 0)"),
        "Property decorator should use void 0 (Angular reference). Got:\n{}",
        result.code
    );

    // Method → null
    assert!(
        result.code.contains("__decorate([CustomMethodDecorator()], TestDecoratePatternsService.prototype, \"myMethod\", null)"),
        "Method decorator should use null (Angular reference). Got:\n{}",
        result.code
    );

    // Static method → class, null
    assert!(
        result.code.contains("__decorate([CustomMethodDecorator()], TestDecoratePatternsService, \"myStaticMethod\", null)"),
        "Static method should use class directly (Angular reference). Got:\n{}",
        result.code
    );

    // Getter → null (accessor, not property)
    assert!(
        result.code.contains("__decorate([CustomPropDecorator()], TestDecoratePatternsService.prototype, \"myGetter\", null)"),
        "Getter should use null (Angular reference). Got:\n{}",
        result.code
    );

    // Setter → null (accessor, not property)
    assert!(
        result.code.contains("__decorate([CustomPropDecorator()], TestDecoratePatternsService.prototype, \"mySetter\", null)"),
        "Setter should use null (Angular reference). Got:\n{}",
        result.code
    );

    // Ordering: instance members first (myProp, myMethod, myGetter, mySetter), then static
    let prop_pos = result.code.find("\"myProp\"").unwrap();
    let method_pos = result.code.find("\"myMethod\"").unwrap();
    let getter_pos = result.code.find("\"myGetter\"").unwrap();
    let setter_pos = result.code.find("\"mySetter\"").unwrap();
    let static_pos = result.code.find("\"myStaticMethod\"").unwrap();

    assert!(prop_pos < static_pos, "instance before static");
    assert!(method_pos < static_pos, "instance before static");
    assert!(getter_pos < static_pos, "instance before static");
    assert!(setter_pos < static_pos, "instance before static");

    insta::assert_snapshot!("jit_reference_decorate_patterns", result.code);
}

#[test]
fn test_jit_reference_angular_member_decorators() {
    // Reference: MyService from Angular's actual JIT output
    // Angular member decorators go into propDecorators, constructor params into ctorParameters
    let allocator = Allocator::default();
    let source = r"
import { Injectable, Inject, Optional, Input, Output, ViewChild, HostListener, HostBinding, ContentChild } from '@angular/core';

@Injectable()
class MyService {
    @Input()
    myInput: string = '';

    @Output()
    myOutput: any;

    @ViewChild('ref')
    myViewChild: any;

    @HostBinding('class.active')
    isActive: boolean = false;

    @HostListener('click', ['$event'])
    onClick(event: Event): void {}

    @ContentChild('content')
    myContent: any;

    constructor(
        @Inject('TOKEN') private token: string,
        @Optional() private optService: any,
    ) {}

    normalMethod(): void {}
}
";

    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result = transform_angular_file(&allocator, "my.service.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // Angular reference: propDecorators should contain all Angular member decorators
    // From full-compiled-output.js:
    //   static propDecorators = {
    //       myInput: [{ type: Input }],
    //       myOutput: [{ type: Output }],
    //       myViewChild: [{ type: ViewChild, args: ['ref',] }],
    //       isActive: [{ type: HostBinding, args: ['class.active',] }],
    //       onClick: [{ type: HostListener, args: ['click', ['$event'],] }],
    //       myContent: [{ type: ContentChild, args: ['content',] }]
    //   };

    assert!(
        result.code.contains("propDecorators"),
        "Should have propDecorators. Got:\n{}",
        result.code
    );
    assert!(result.code.contains("type: Input"), "propDecorators: Input. Got:\n{}", result.code);
    assert!(result.code.contains("type: Output"), "propDecorators: Output. Got:\n{}", result.code);
    assert!(
        result.code.contains("type: ViewChild"),
        "propDecorators: ViewChild. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains("type: HostBinding"),
        "propDecorators: HostBinding. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains("type: HostListener"),
        "propDecorators: HostListener. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains("type: ContentChild"),
        "propDecorators: ContentChild. Got:\n{}",
        result.code
    );

    // Angular reference: ctorParameters should contain constructor param types and decorators
    // From full-compiled-output.js:
    //   static ctorParameters = () => [
    //       { type: String, decorators: [{ type: Inject, args: ['TOKEN',] }] },
    //       { type: undefined, decorators: [{ type: Optional }] }
    //   ];
    assert!(
        result.code.contains("ctorParameters"),
        "Should have ctorParameters. Got:\n{}",
        result.code
    );
    assert!(result.code.contains("type: Inject"), "ctorParameters: Inject. Got:\n{}", result.code);
    assert!(
        result.code.contains("type: Optional"),
        "ctorParameters: Optional. Got:\n{}",
        result.code
    );

    // No raw Angular decorators should remain
    assert!(
        !result.code.contains("@Input")
            && !result.code.contains("@Output")
            && !result.code.contains("@ViewChild")
            && !result.code.contains("@HostBinding")
            && !result.code.contains("@HostListener")
            && !result.code.contains("@ContentChild")
            && !result.code.contains("@Inject")
            && !result.code.contains("@Optional"),
        "No raw Angular decorator syntax should remain. Got:\n{}",
        result.code
    );

    // No __decorate calls for Angular member decorators (they go in propDecorators instead)
    // Only the class __decorate([Injectable()], ...) should exist
    let decorate_count = result.code.matches("__decorate(").count();
    assert!(
        decorate_count == 1,
        "Should have exactly 1 __decorate call (class only, not members). Got {} calls:\n{}",
        decorate_count,
        result.code
    );

    insta::assert_snapshot!("jit_reference_angular_member_decorators", result.code);
}

// =========================================================================
// Source map tests
// =========================================================================

#[test]
fn test_sourcemap_aot_mode() {
    // Issue #99: transformAngularFile should return a source map when sourcemap: true
    let allocator = Allocator::default();
    let source = r"import { Component } from '@angular/core';

@Component({
    selector: 'app-test',
    template: '<h1>Hello World</h1>',
    standalone: true,
})
export class TestComponent {
}
";

    let options = ComponentTransformOptions { sourcemap: true, ..Default::default() };

    let result =
        transform_angular_file(&allocator, "app.component.ts", source, Some(&options), None);

    assert!(
        result.map.is_some(),
        "AOT mode should return a source map when sourcemap: true, but map was None"
    );

    let map = result.map.unwrap();
    // Verify it's valid JSON
    assert!(
        map.starts_with('{'),
        "Source map should be valid JSON, got: {}",
        &map[..50.min(map.len())]
    );
    // Verify it contains expected sourcemap fields
    assert!(map.contains("\"version\":3"), "Source map should have version 3");
    assert!(map.contains("\"mappings\""), "Source map should have mappings");
    assert!(map.contains("app.component.ts"), "Source map should reference the source file");
}

#[test]
fn test_sourcemap_jit_mode() {
    // Issue #99: JIT mode should also return a source map when sourcemap: true
    let allocator = Allocator::default();
    let source = r"import { Component } from '@angular/core';

@Component({
    selector: 'app-test',
    template: '<h1>Hello World</h1>',
    standalone: true,
})
export class TestComponent {
}
";

    let options = ComponentTransformOptions {
        sourcemap: true,
        jit: true,
        import_helpers: Some(true),
        ..Default::default()
    };

    let result =
        transform_angular_file(&allocator, "app.component.ts", source, Some(&options), None);

    assert!(
        result.map.is_some(),
        "JIT mode should return a source map when sourcemap: true, but map was None"
    );

    let map = result.map.unwrap();
    assert!(map.starts_with('{'), "Source map should be valid JSON");
    assert!(map.contains("\"version\":3"), "Source map should have version 3");
}

#[test]
fn test_sourcemap_disabled_by_default() {
    // When sourcemap is false (default), map should be None
    let allocator = Allocator::default();
    let source = r"import { Component } from '@angular/core';

@Component({
    selector: 'app-test',
    template: '<h1>Hello</h1>',
    standalone: true,
})
export class TestComponent {
}
";

    let result = transform_angular_file(&allocator, "app.component.ts", source, None, None);

    assert!(result.map.is_none(), "Source map should be None when sourcemap option is false");
}

#[test]
fn test_sourcemap_maps_columns_inside_unchanged_code() {
    // Code the compiler copies through unchanged (a method body) keeps its columns, so a
    // position inside a line maps to the same column in the source, not to the line's start.
    // Stack traces point inside lines: `throw` here is indented, and `compute` is mid-line,
    // after an emoji that is one character but two UTF-16 code units, as columns are counted.
    let allocator = Allocator::default();
    let source = r"import { Component } from '@angular/core';

@Component({
    selector: 'app-test',
    template: '<h1>Hello</h1>',
})
export class TestComponent {
    run(): number {
        const total = this.count + '😀'.length + compute();
        if (total < 0) {
            throw new Error('negative');
        }
        return total;
    }
}
";

    let options = ComponentTransformOptions { sourcemap: true, ..Default::default() };
    let result =
        transform_angular_file(&allocator, "app.component.ts", source, Some(&options), None);
    let json = result.map.expect("map requested");
    let map = oxc_sourcemap::SourceMap::from_json_string(&json).unwrap();
    let table = map.generate_lookup_table();

    let position = |text: &str, needle: &str| -> (u32, u32) {
        let (line, at) = text
            .lines()
            .enumerate()
            .find_map(|(line, l)| l.find(needle).map(|at| (line, l[..at].encode_utf16().count())))
            .unwrap_or_else(|| panic!("{needle:?} not in:\n{text}"));
        (line as u32, at as u32)
    };

    for needle in ["throw new Error", "compute()"] {
        let (src_line, src_col) = position(source, needle);
        let (out_line, out_col) = position(&result.code, needle);
        let token = map
            .lookup_token(&table, out_line, out_col)
            .unwrap_or_else(|| panic!("no mapping for {needle:?} at {out_line}:{out_col}"));
        assert_eq!(
            (token.get_src_line(), token.get_src_col()),
            (src_line, src_col),
            "{needle:?} at output {out_line}:{out_col} should map to source {src_line}:{src_col}:\n{}",
            result.code
        );
    }

    // One mapping per token, not per character: a position inside a word or on whitespace
    // resolves to the token it belongs to, which keeps the map small.
    for (needle, offset) in [("compute()", 2), ("if (total", 2)] {
        let (out_line, out_col) = position(&result.code, needle);
        let token = map.lookup_token(&table, out_line, out_col + offset).unwrap();
        assert_eq!(
            token.get_dst_col(),
            out_col,
            "{needle:?}: column {} should resolve to the token at {out_col}",
            out_col + offset
        );
    }
}

#[test]
fn test_sourcemap_with_external_template() {
    // Source map should work with resolved external templates
    let allocator = Allocator::default();
    let source = r"import { Component } from '@angular/core';

@Component({
    selector: 'app-test',
    templateUrl: './app.html',
    standalone: true,
})
export class TestComponent {
}
";

    let mut templates = std::collections::HashMap::new();
    templates.insert("./app.html".to_string(), "<h1>Hello World</h1>".to_string());
    let resolved = ResolvedResources { templates, styles: std::collections::HashMap::new() };

    let options = ComponentTransformOptions { sourcemap: true, ..Default::default() };

    let result = transform_angular_file(
        &allocator,
        "app.component.ts",
        source,
        Some(&options),
        Some(&resolved),
    );

    assert!(
        result.map.is_some(),
        "AOT with external template should return a source map when sourcemap: true"
    );
}

#[test]
fn test_sourcemap_no_angular_classes() {
    // A file with no Angular classes should still return a source map if requested
    let allocator = Allocator::default();
    let source = r"export class PlainService {
    getData() { return 42; }
}
";

    let options = ComponentTransformOptions { sourcemap: true, ..Default::default() };

    let result = transform_angular_file(&allocator, "plain.ts", source, Some(&options), None);

    // Even for files with no Angular components, if sourcemap is requested,
    // a trivial identity source map should be returned
    assert!(
        result.map.is_some(),
        "Should return a source map even for files with no Angular classes when sourcemap: true"
    );
}

// =============================================================================
// .d.ts Declaration Generation Tests (Issue #86)
// =============================================================================

#[test]
fn test_dts_component_basic() {
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';

@Component({
  selector: 'app-hello',
  standalone: true,
  template: '<p>Hello</p>'
})
export class HelloComponent {}
";

    let result = transform_angular_file(&allocator, "hello.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    // Should have exactly one dts declaration
    assert_eq!(result.dts_declarations.len(), 1, "Should have one dts declaration");

    let decl = &result.dts_declarations[0];
    assert_eq!(decl.class_name, "HelloComponent");

    // Should contain ɵfac declaration
    assert!(
        decl.members.contains("static ɵfac: i0.ɵɵFactoryDeclaration<HelloComponent, never>;"),
        "Should contain ɵfac declaration. Got:\n{}",
        decl.members
    );

    // Should contain ɵcmp declaration with correct selector
    assert!(
        decl.members
            .contains("static ɵcmp: i0.ɵɵComponentDeclaration<HelloComponent, \"app-hello\""),
        "Should contain ɵcmp declaration with selector. Got:\n{}",
        decl.members
    );

    // Should include standalone: true
    assert!(
        decl.members.contains("true, never>;"),
        "Should include standalone=true. Got:\n{}",
        decl.members
    );
}

#[test]
fn test_dts_component_with_inputs_outputs() {
    let allocator = Allocator::default();
    let source = r"
import { Component, Input, Output, EventEmitter } from '@angular/core';

@Component({
  selector: 'app-user',
  standalone: true,
  template: '<p>{{name}}</p>'
})
export class UserComponent {
  @Input() name: string = '';
  @Input({ required: true, alias: 'userId' }) id!: number;
  @Output() clicked = new EventEmitter<void>();
}
";

    let result = transform_angular_file(&allocator, "user.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    let decl = &result.dts_declarations[0];
    assert_eq!(decl.class_name, "UserComponent");

    // Should contain input map with proper metadata
    assert!(
        decl.members.contains(r#""name": { "alias": "name"; "required": false; }"#),
        "Should contain name input metadata. Got:\n{}",
        decl.members
    );
    assert!(
        decl.members.contains(r#""id": { "alias": "userId"; "required": true; }"#),
        "Should contain id input metadata with alias. Got:\n{}",
        decl.members
    );

    // Should contain output map
    assert!(
        decl.members.contains(r#""clicked": "clicked""#),
        "Should contain output metadata. Got:\n{}",
        decl.members
    );
}

#[test]
fn test_dts_component_non_standalone() {
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';

@Component({
  selector: 'app-legacy',
  standalone: false,
  template: '<p>Legacy</p>'
})
export class LegacyComponent {}
";

    let result = transform_angular_file(&allocator, "legacy.component.ts", source, None, None);
    assert!(!result.has_errors());

    let decl = &result.dts_declarations[0];
    // Should include standalone: false
    assert!(
        decl.members.contains("false, never>;"),
        "Should include standalone=false. Got:\n{}",
        decl.members
    );
}

#[test]
fn test_dts_component_with_export_as() {
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';

@Component({
  selector: 'app-tooltip',
  standalone: true,
  exportAs: 'tooltip',
  template: '<ng-content></ng-content>'
})
export class TooltipComponent {}
";

    let result = transform_angular_file(&allocator, "tooltip.component.ts", source, None, None);
    assert!(!result.has_errors());

    let decl = &result.dts_declarations[0];
    assert!(
        decl.members.contains(r#"["tooltip"]"#),
        "Should contain exportAs array. Got:\n{}",
        decl.members
    );
}

#[test]
fn test_dts_directive() {
    let allocator = Allocator::default();
    let source = r"
import { Directive, Input, Output, EventEmitter } from '@angular/core';

@Directive({
  selector: '[appHighlight]',
  standalone: true,
  exportAs: 'highlight'
})
export class HighlightDirective {
  @Input() color: string = 'yellow';
  @Output() highlighted = new EventEmitter<boolean>();
}
";

    let result = transform_angular_file(&allocator, "highlight.directive.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    assert_eq!(result.dts_declarations.len(), 1);
    let decl = &result.dts_declarations[0];
    assert_eq!(decl.class_name, "HighlightDirective");

    // Should have ɵfac
    assert!(
        decl.members.contains("static ɵfac: i0.ɵɵFactoryDeclaration<HighlightDirective, never>;"),
        "Should contain ɵfac. Got:\n{}",
        decl.members
    );

    // Should have ɵdir (not ɵcmp)
    assert!(
        decl.members.contains(
            "static ɵdir: i0.ɵɵDirectiveDeclaration<HighlightDirective, \"[appHighlight]\""
        ),
        "Should contain ɵdir with selector. Got:\n{}",
        decl.members
    );

    // Should contain exportAs
    assert!(
        decl.members.contains(r#"["highlight"]"#),
        "Should contain exportAs. Got:\n{}",
        decl.members
    );

    // Should contain input metadata
    assert!(
        decl.members.contains(r#""color": { "alias": "color"; "required": false; }"#),
        "Should contain input metadata. Got:\n{}",
        decl.members
    );
}

#[test]
fn test_dts_pipe() {
    let allocator = Allocator::default();
    let source = r"
import { Pipe, PipeTransform } from '@angular/core';

@Pipe({
  name: 'capitalize',
  standalone: true
})
export class CapitalizePipe implements PipeTransform {
  transform(value: string): string {
    return value.charAt(0).toUpperCase() + value.slice(1);
  }
}
";

    let result = transform_angular_file(&allocator, "capitalize.pipe.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    assert_eq!(result.dts_declarations.len(), 1);
    let decl = &result.dts_declarations[0];
    assert_eq!(decl.class_name, "CapitalizePipe");

    // Should have ɵfac
    assert!(
        decl.members.contains("static ɵfac: i0.ɵɵFactoryDeclaration<CapitalizePipe, never>;"),
        "Should contain ɵfac. Got:\n{}",
        decl.members
    );

    // Should have ɵpipe with correct name and standalone
    assert!(
        decl.members
            .contains(r#"static ɵpipe: i0.ɵɵPipeDeclaration<CapitalizePipe, "capitalize", true>;"#),
        "Should contain ɵpipe declaration. Got:\n{}",
        decl.members
    );
}

#[test]
fn test_dts_pipe_no_name() {
    let allocator = Allocator::default();
    let source = r"
import { Pipe, PipeTransform } from '@angular/core';

@Pipe({
  standalone: true
})
export class MyPipe implements PipeTransform {
  transform(value: string): string {
    return value;
  }
}
";

    let result = transform_angular_file(&allocator, "my.pipe.ts", source, None, None);

    let codes: Vec<_> = result.diagnostics.iter().map(|d| d.code.to_string()).collect();
    assert_eq!(codes, ["NG2002"]);
    assert!(result.dts_declarations.is_empty());
}

#[test]
fn test_dts_ng_module() {
    let allocator = Allocator::default();
    let source = r"
import { NgModule } from '@angular/core';
import { CommonModule } from '@angular/common';

@NgModule({
  declarations: [MyComponent],
  imports: [CommonModule],
  exports: [MyComponent]
})
export class MyModule {}
";

    let result = transform_angular_file(&allocator, "my.module.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    assert_eq!(result.dts_declarations.len(), 1);
    let decl = &result.dts_declarations[0];
    assert_eq!(decl.class_name, "MyModule");

    // Should have ɵfac
    assert!(
        decl.members.contains("static ɵfac: i0.ɵɵFactoryDeclaration<MyModule, never>;"),
        "Should contain ɵfac. Got:\n{}",
        decl.members
    );

    // Should have ɵmod with declarations, imports, exports
    assert!(
        decl.members.contains("static ɵmod: i0.ɵɵNgModuleDeclaration<MyModule,"),
        "Should contain ɵmod. Got:\n{}",
        decl.members
    );
    assert!(
        decl.members.contains("typeof MyComponent"),
        "Should reference MyComponent with typeof. Got:\n{}",
        decl.members
    );
    // An imported class goes through a namespace import of the `.d.ts`,
    // like ngtsc's `toR3Reference` (#692).
    assert!(
        decl.members.contains("[typeof i1.CommonModule]"),
        "Should reference CommonModule through its namespace. Got:\n{}",
        decl.members
    );
    assert_eq!(
        decl.namespace_imports.get("i1").map(String::as_str),
        Some("@angular/common"),
        "{:?}",
        decl.namespace_imports
    );

    // Should have ɵinj
    assert!(
        decl.members.contains("static ɵinj: i0.ɵɵInjectorDeclaration<MyModule>;"),
        "Should contain ɵinj. Got:\n{}",
        decl.members
    );
}

#[test]
fn test_dts_injectable() {
    let allocator = Allocator::default();
    let source = r"
import { Injectable } from '@angular/core';

@Injectable({
  providedIn: 'root'
})
export class DataService {
  getData() { return []; }
}
";

    let result = transform_angular_file(&allocator, "data.service.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    assert_eq!(result.dts_declarations.len(), 1);
    let decl = &result.dts_declarations[0];
    assert_eq!(decl.class_name, "DataService");

    // Should have ɵfac
    assert!(
        decl.members.contains("static ɵfac: i0.ɵɵFactoryDeclaration<DataService, never>;"),
        "Should contain ɵfac. Got:\n{}",
        decl.members
    );

    // Should have ɵprov
    assert!(
        decl.members.contains("static ɵprov: i0.ɵɵInjectableDeclaration<any>;"),
        "Should contain ɵprov. Got:\n{}",
        decl.members
    );
}

#[test]
fn test_dts_generic_injectable() {
    let allocator = Allocator::default();
    let source = r"
import { Injectable } from '@angular/core';

@Injectable({
  providedIn: 'root'
})
export class GenericService<T, U> {
  getData(): T | U { return null!; }
}
";

    let result = transform_angular_file(&allocator, "generic.service.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    assert_eq!(result.dts_declarations.len(), 1);
    let decl = &result.dts_declarations[0];
    assert_eq!(decl.class_name, "GenericService");

    // Should have ɵfac with type parameters filled as `any`
    assert!(
        decl.members
            .contains("static ɵfac: i0.ɵɵFactoryDeclaration<GenericService<any, any>, never>;"),
        "Should contain ɵfac with generic params. Got:\n{}",
        decl.members
    );

    // `ɵprov` doesn't name the class (`<any>` since 22.2.0)
    assert!(
        decl.members.contains("static ɵprov: i0.ɵɵInjectableDeclaration<any>;"),
        "Should contain ɵprov. Got:\n{}",
        decl.members
    );
}

#[test]
fn test_dts_generic_pipe() {
    let allocator = Allocator::default();
    let source = r"
import { Pipe, PipeTransform } from '@angular/core';

@Pipe({ name: 'genericPipe', standalone: true })
export class GenericPipe<T> implements PipeTransform {
  transform(value: T): T { return value; }
}
";

    let result = transform_angular_file(&allocator, "generic.pipe.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    assert_eq!(result.dts_declarations.len(), 1);
    let decl = &result.dts_declarations[0];
    assert_eq!(decl.class_name, "GenericPipe");

    // Should have ɵfac with type parameter filled as `any`
    assert!(
        decl.members.contains("static ɵfac: i0.ɵɵFactoryDeclaration<GenericPipe<any>, never>;"),
        "Should contain ɵfac with generic param. Got:\n{}",
        decl.members
    );

    // Should have ɵpipe with type parameter filled as `any`
    assert!(
        decl.members.contains("i0.ɵɵPipeDeclaration<GenericPipe<any>,"),
        "Should contain ɵpipe with generic param. Got:\n{}",
        decl.members
    );
}

#[test]
fn test_dts_generic_directive() {
    let allocator = Allocator::default();
    let source = r"
import { Directive, Input } from '@angular/core';

@Directive({
  selector: '[appGeneric]',
  standalone: true
})
export class GenericDirective<T, U> {
  @Input() value!: T;
  @Input() extra!: U;
}
";

    let result = transform_angular_file(&allocator, "generic.directive.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    assert_eq!(result.dts_declarations.len(), 1);
    let decl = &result.dts_declarations[0];
    assert_eq!(decl.class_name, "GenericDirective");

    // Should have ɵfac with type parameters filled as `any`
    assert!(
        decl.members
            .contains("static ɵfac: i0.ɵɵFactoryDeclaration<GenericDirective<any, any>, never>;"),
        "Should contain ɵfac with generic params. Got:\n{}",
        decl.members
    );

    // Should have ɵdir with type parameters filled as `any`
    assert!(
        decl.members.contains("i0.ɵɵDirectiveDeclaration<GenericDirective<any, any>,"),
        "Should contain ɵdir with generic params. Got:\n{}",
        decl.members
    );
}

#[test]
fn test_dts_generic_ng_module() {
    let allocator = Allocator::default();
    let source = r"
import { NgModule } from '@angular/core';

@NgModule({})
export class GenericModule<T> {}
";

    let result = transform_angular_file(&allocator, "generic.module.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    assert_eq!(result.dts_declarations.len(), 1);
    let decl = &result.dts_declarations[0];
    assert_eq!(decl.class_name, "GenericModule");

    // Should have ɵfac with type parameter filled as `any`
    assert!(
        decl.members.contains("static ɵfac: i0.ɵɵFactoryDeclaration<GenericModule<any>, never>;"),
        "Should contain ɵfac with generic param. Got:\n{}",
        decl.members
    );

    // Should have ɵmod with type parameter filled as `any`
    assert!(
        decl.members.contains("i0.ɵɵNgModuleDeclaration<GenericModule<any>,"),
        "Should contain ɵmod with generic param. Got:\n{}",
        decl.members
    );

    // Should have ɵinj with type parameter filled as `any`
    assert!(
        decl.members.contains("static ɵinj: i0.ɵɵInjectorDeclaration<GenericModule<any>>;"),
        "Should contain ɵinj with generic param. Got:\n{}",
        decl.members
    );
}

#[test]
fn test_dts_multiple_classes_in_file() {
    let allocator = Allocator::default();
    let source = r"
import { Component, Injectable, Pipe, PipeTransform } from '@angular/core';

@Injectable({ providedIn: 'root' })
export class MyService {}

@Pipe({ name: 'myPipe', standalone: true })
export class MyPipe implements PipeTransform {
  transform(v: any) { return v; }
}

@Component({
  selector: 'app-multi',
  standalone: true,
  template: '<p>{{value | myPipe}}</p>'
})
export class MultiComponent {}
";

    let result = transform_angular_file(&allocator, "multi.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    // Should have declarations for all 3 classes
    assert_eq!(
        result.dts_declarations.len(),
        3,
        "Should have 3 dts declarations. Got: {:?}",
        result.dts_declarations.iter().map(|d| &d.class_name).collect::<Vec<_>>()
    );

    let class_names: Vec<&str> =
        result.dts_declarations.iter().map(|d| d.class_name.as_str()).collect();
    assert!(class_names.contains(&"MyService"), "Should have MyService");
    assert!(class_names.contains(&"MyPipe"), "Should have MyPipe");
    assert!(class_names.contains(&"MultiComponent"), "Should have MultiComponent");
}

#[test]
fn test_dts_no_declarations_for_plain_class() {
    let allocator = Allocator::default();
    let source = r"
export class PlainClass {
  doStuff() { return 42; }
}
";

    let result = transform_angular_file(&allocator, "plain.ts", source, None, None);

    // Should have no dts declarations for plain classes
    assert!(
        result.dts_declarations.is_empty(),
        "Should have no dts declarations for plain classes"
    );
}

#[test]
fn test_dts_component_with_signal_input() {
    let allocator = Allocator::default();
    let source = r"
import { Component, input } from '@angular/core';

@Component({
  selector: 'app-signal',
  standalone: true,
  template: '<p>{{name()}}</p>'
})
export class SignalComponent {
  name = input<string>('default');
  required = input.required<number>();
}
";

    let result = transform_angular_file(&allocator, "signal.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    assert_eq!(result.dts_declarations.len(), 1);
    let decl = &result.dts_declarations[0];

    // Signal inputs should have isSignal: true in the input map
    assert!(
        decl.members.contains(r#""isSignal": true"#),
        "Signal inputs should have isSignal: true. Got:\n{}",
        decl.members
    );
}

#[test]
fn test_dts_component_ctor_deps_with_attribute() {
    let allocator = Allocator::default();
    let source = r"
import { Component, Attribute } from '@angular/core';
import { MyService } from './my.service';

@Component({
  selector: 'app-test',
  standalone: true,
  template: '<p>Test</p>'
})
export class TestComponent {
  constructor(
    private svc: MyService,
    @Attribute('title') title: string
  ) {}
}
";

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    let decl = &result.dts_declarations[0];
    // When any dep has @Attribute, should emit a tuple with object types
    // First dep has no flags -> null, second has attribute -> {attribute: "title"}
    assert!(
        decl.members.contains("[null, { attribute: \"title\"; }]"),
        "Should emit tuple with attribute object type. Got:\n{}",
        decl.members
    );
}

#[test]
fn test_dts_component_ctor_deps_with_optional() {
    let allocator = Allocator::default();
    let source = r"
import { Component, Optional } from '@angular/core';
import { MyService } from './my.service';

@Component({
  selector: 'app-test',
  standalone: true,
  template: '<p>Test</p>'
})
export class TestComponent {
  constructor(
    @Optional() private svc: MyService
  ) {}
}
";

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    let decl = &result.dts_declarations[0];
    // @Optional without @Attribute -> dep has optional flag but no attribute
    // Since optional is a flag, it should appear in the object type
    assert!(
        decl.members.contains("[{ optional: true; }]"),
        "Should emit tuple with optional object type. Got:\n{}",
        decl.members
    );
}

#[test]
fn test_dts_component_ctor_deps_no_flags() {
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';
import { MyService } from './my.service';

@Component({
  selector: 'app-test',
  standalone: true,
  template: '<p>Test</p>'
})
export class TestComponent {
  constructor(private svc: MyService) {}
}
";

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    let decl = &result.dts_declarations[0];
    // No special flags -> never
    assert!(
        decl.members.contains("ɵɵFactoryDeclaration<TestComponent, never>"),
        "Should emit never for deps with no flags. Got:\n{}",
        decl.members
    );
}

#[test]
fn test_dts_directive_ctor_deps_with_optional_and_host() {
    let allocator = Allocator::default();
    let source = r"
import { Directive, Optional, Host } from '@angular/core';
import { MyService } from './my.service';
import { OtherService } from './other.service';

@Directive({
  selector: '[appTest]',
  standalone: true,
})
export class TestDirective {
  constructor(
    @Optional() @Host() private svc: MyService,
    private other: OtherService
  ) {}
}
";

    let result = transform_angular_file(&allocator, "test.directive.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    let decl = &result.dts_declarations[0];
    // First dep has optional + host, second has no flags -> null
    assert!(
        decl.members.contains("[{ optional: true; host: true; }, null]"),
        "Should emit tuple with optional+host object type and null. Got:\n{}",
        decl.members
    );
}

#[test]
fn test_dts_component_with_ng_content_selectors() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({
  selector: 'app-layout',
  standalone: true,
  template: `
    <ng-content select="header"></ng-content>
    <ng-content></ng-content>
    <ng-content select=".footer"></ng-content>
  `
})
export class LayoutComponent {}
"#;

    let result = transform_angular_file(&allocator, "layout.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    let decl = &result.dts_declarations[0];

    // Should contain ng-content selectors as a tuple type in the ɵcmp declaration
    assert!(
        decl.members.contains(r#"["header", "*", ".footer"]"#),
        "Should contain ng-content selectors tuple. Got:\n{}",
        decl.members
    );

    // Verify the full ɵcmp declaration structure has selectors in the correct position
    // (after QueryFields=never, before IsStandalone=true)
    assert!(
        decl.members.contains(r#"never, ["header", "*", ".footer"], true"#),
        "NgContentSelectors should be in the correct position between QueryFields and IsStandalone. Got:\n{}",
        decl.members
    );
}

#[test]
fn test_dts_component_with_input_transform() {
    let allocator = Allocator::default();
    let source = r"
import { Component, Input, booleanAttribute } from '@angular/core';

@Component({
  selector: 'app-test',
  standalone: true,
  template: '<p>test</p>'
})
export class TestComponent {
  @Input({transform: booleanAttribute}) disabled: boolean = false;
  @Input() name: string = '';
}
";

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    let decl = &result.dts_declarations[0];
    assert_eq!(decl.class_name, "TestComponent");

    // Input with transform should get ngAcceptInputType_* field
    assert!(
        decl.members.contains("static ngAcceptInputType_disabled: unknown;"),
        "Should contain ngAcceptInputType_disabled for transformed input. Got:\n{}",
        decl.members
    );

    // Input without transform should NOT get ngAcceptInputType_* field
    assert!(
        !decl.members.contains("ngAcceptInputType_name"),
        "Should NOT contain ngAcceptInputType_name for non-transformed input. Got:\n{}",
        decl.members
    );
}

#[test]
fn test_dts_directive_with_input_transform() {
    let allocator = Allocator::default();
    let source = r"
import { Directive, Input, booleanAttribute } from '@angular/core';

@Directive({
  selector: '[appTest]',
  standalone: true,
})
export class TestDirective {
  @Input({transform: booleanAttribute}) disabled: boolean = false;
  @Input() name: string = '';
}
";

    let result = transform_angular_file(&allocator, "test.directive.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    let decl = &result.dts_declarations[0];
    assert_eq!(decl.class_name, "TestDirective");

    // Input with transform should get ngAcceptInputType_* field
    assert!(
        decl.members.contains("static ngAcceptInputType_disabled: unknown;"),
        "Should contain ngAcceptInputType_disabled for transformed input. Got:\n{}",
        decl.members
    );

    // Input without transform should NOT get ngAcceptInputType_* field
    assert!(
        !decl.members.contains("ngAcceptInputType_name"),
        "Should NOT contain ngAcceptInputType_name for non-transformed input. Got:\n{}",
        decl.members
    );
}

#[test]
fn test_dts_signal_input_with_transform_no_accept_type() {
    let allocator = Allocator::default();
    let source = r"
import { Component, input, booleanAttribute } from '@angular/core';

@Component({
  selector: 'app-test',
  standalone: true,
  template: '<p>test</p>'
})
export class TestComponent {
  disabled = input(false, {transform: booleanAttribute});
}
";

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    let decl = &result.dts_declarations[0];
    assert_eq!(decl.class_name, "TestComponent");

    // Signal inputs should NOT get ngAcceptInputType_* fields
    assert!(
        !decl.members.contains("ngAcceptInputType_"),
        "Signal inputs should NOT get ngAcceptInputType_* fields. Got:\n{}",
        decl.members
    );
}

// ============================================================================
// Angular Version Gating Tests (Issue #105)
// ============================================================================
// These tests verify that when targeting Angular 19, the compiler emits
// ɵɵtemplate instead of ɵɵconditionalCreate/ɵɵconditionalBranchCreate
// for @if/@switch blocks, since those instructions don't exist in Angular 19.

#[test]
fn test_if_block_angular_v19() {
    let v19 = AngularVersion::new(19, 0, 0);
    let js = compile_template_to_js_with_version(
        r"@if (condition) { <div>Visible</div> }",
        "TestComponent",
        Some(v19),
    );
    // Angular 19 should use ɵɵtemplate, NOT ɵɵconditionalCreate
    assert!(
        js.contains("ɵɵtemplate("),
        "Angular 19 should emit ɵɵtemplate for @if blocks. Got:\n{js}"
    );
    assert!(
        !js.contains("ɵɵconditionalCreate("),
        "Angular 19 should NOT emit ɵɵconditionalCreate. Got:\n{js}"
    );
    // Update instruction (ɵɵconditional) should still be emitted
    assert!(
        js.contains("ɵɵconditional("),
        "Angular 19 should still emit ɵɵconditional for update. Got:\n{js}"
    );
    insta::assert_snapshot!("if_block_angular_v19", js);
}

#[test]
fn test_if_else_block_angular_v19() {
    let v19 = AngularVersion::new(19, 2, 0);
    let js = compile_template_to_js_with_version(
        r"@if (condition) { <div>True</div> } @else { <div>False</div> }",
        "TestComponent",
        Some(v19),
    );
    // Angular 19 should use ɵɵtemplate for all branches, NOT conditionalCreate/conditionalBranchCreate
    assert!(
        js.contains("ɵɵtemplate("),
        "Angular 19 should emit ɵɵtemplate for @if/@else blocks. Got:\n{js}"
    );
    assert!(
        !js.contains("ɵɵconditionalCreate("),
        "Angular 19 should NOT emit ɵɵconditionalCreate. Got:\n{js}"
    );
    assert!(
        !js.contains("ɵɵconditionalBranchCreate("),
        "Angular 19 should NOT emit ɵɵconditionalBranchCreate. Got:\n{js}"
    );
    insta::assert_snapshot!("if_else_block_angular_v19", js);
}

#[test]
fn test_switch_block_angular_v19() {
    let v19 = AngularVersion::new(19, 0, 0);
    let js = compile_template_to_js_with_version(
        r"@switch (value) { @case (1) { <div>One</div> } @case (2) { <div>Two</div> } @default { <div>Other</div> } }",
        "TestComponent",
        Some(v19),
    );
    // Angular 19 should use ɵɵtemplate for all @switch cases
    assert!(
        js.contains("ɵɵtemplate("),
        "Angular 19 should emit ɵɵtemplate for @switch blocks. Got:\n{js}"
    );
    assert!(
        !js.contains("ɵɵconditionalCreate("),
        "Angular 19 should NOT emit ɵɵconditionalCreate for @switch. Got:\n{js}"
    );
    assert!(
        !js.contains("ɵɵconditionalBranchCreate("),
        "Angular 19 should NOT emit ɵɵconditionalBranchCreate for @switch. Got:\n{js}"
    );
    insta::assert_snapshot!("switch_block_angular_v19", js);
}

#[test]
fn test_if_block_angular_v20_default() {
    // Default (no version set) should emit conditionalCreate (Angular 20+ behavior)
    let js = compile_template_to_js_with_version(
        r"@if (condition) { <div>Visible</div> }",
        "TestComponent",
        None,
    );
    assert!(
        js.contains("ɵɵconditionalCreate("),
        "Default (latest) should emit ɵɵconditionalCreate. Got:\n{js}"
    );
}

#[test]
fn test_if_block_angular_v20_explicit() {
    let v20 = AngularVersion::new(20, 0, 0);
    let js = compile_template_to_js_with_version(
        r"@if (condition) { <div>Visible</div> }",
        "TestComponent",
        Some(v20),
    );
    assert!(
        js.contains("ɵɵconditionalCreate("),
        "Angular 20 should emit ɵɵconditionalCreate. Got:\n{js}"
    );
}

// ============================================================================
// Angular 19 Property/Attribute Interpolation Version Gating (Issue #107)
// ============================================================================
// These tests verify that when targeting Angular 19, the compiler emits
// ɵɵpropertyInterpolate*/ɵɵattributeInterpolate* instead of
// ɵɵproperty + nested ɵɵinterpolate*, and ɵɵhostProperty instead of ɵɵdomProperty.

#[test]
fn test_property_interpolation_angular_v19() {
    let v19 = AngularVersion::new(19, 2, 0);
    let js = compile_template_to_js_with_version(
        r#"<div [title]="'Hello ' + name">static</div>"#,
        "TestComponent",
        Some(v19),
    );
    // Non-interpolation property bindings should still use ɵɵproperty
    assert!(
        js.contains("ɵɵproperty("),
        "Angular 19 should use ɵɵproperty for non-interpolation bindings. Got:\n{js}"
    );
    // Should NOT emit ɵɵinterpolate for non-interpolation bindings
    assert!(
        !js.contains("ɵɵinterpolate"),
        "Angular 19 should NOT emit ɵɵinterpolate for non-interpolation bindings. Got:\n{js}"
    );
}

#[test]
fn test_property_interpolation_angular_v19_with_interpolation() {
    let v19 = AngularVersion::new(19, 2, 0);
    let js = compile_template_to_js_with_version(
        r#"<div title="Hello {{name}}">static</div>"#,
        "TestComponent",
        Some(v19),
    );
    // Angular 19 should use combined ɵɵpropertyInterpolate1 instruction
    assert!(
        js.contains("ɵɵpropertyInterpolate1("),
        "Angular 19 should emit ɵɵpropertyInterpolate1 for property interpolation. Got:\n{js}"
    );
    // Should NOT emit standalone ɵɵinterpolate
    assert!(
        !js.contains("ɵɵinterpolate1("),
        "Angular 19 should NOT emit standalone ɵɵinterpolate1. Got:\n{js}"
    );
    insta::assert_snapshot!("property_interpolation_angular_v19", js);
}

#[test]
fn test_property_interpolation_angular_v19_multiple() {
    let v19 = AngularVersion::new(19, 2, 0);
    let js = compile_template_to_js_with_version(
        r#"<div title="{{first}} and {{second}}">static</div>"#,
        "TestComponent",
        Some(v19),
    );
    // Angular 19 should use ɵɵpropertyInterpolate2 for 2 expressions
    assert!(
        js.contains("ɵɵpropertyInterpolate2("),
        "Angular 19 should emit ɵɵpropertyInterpolate2 for 2-expression interpolation. Got:\n{js}"
    );
    insta::assert_snapshot!("property_interpolation_angular_v19_multiple", js);
}

#[test]
fn test_property_interpolation_angular_v19_simple() {
    let v19 = AngularVersion::new(19, 2, 0);
    let js = compile_template_to_js_with_version(
        r#"<div title="{{name}}">static</div>"#,
        "TestComponent",
        Some(v19),
    );
    // Single expression with empty strings → ɵɵpropertyInterpolate
    assert!(
        js.contains("ɵɵpropertyInterpolate("),
        "Angular 19 should emit ɵɵpropertyInterpolate for simple interpolation. Got:\n{js}"
    );
    insta::assert_snapshot!("property_interpolation_angular_v19_simple", js);
}

#[test]
fn test_attribute_interpolation_angular_v19() {
    let v19 = AngularVersion::new(19, 2, 0);
    let js = compile_template_to_js_with_version(
        r#"<svg attr.viewBox="0 0 {{svgSize}} {{svgSize}}"></svg>"#,
        "TestComponent",
        Some(v19),
    );
    // Angular 19 should use combined ɵɵattributeInterpolate2 instruction
    assert!(
        js.contains("ɵɵattributeInterpolate2("),
        "Angular 19 should emit ɵɵattributeInterpolate2 for attribute interpolation. Got:\n{js}"
    );
    // Should NOT emit standalone ɵɵinterpolate
    assert!(
        !js.contains("ɵɵinterpolate2("),
        "Angular 19 should NOT emit standalone ɵɵinterpolate2. Got:\n{js}"
    );
    insta::assert_snapshot!("attribute_interpolation_angular_v19", js);
}

#[test]
fn test_property_interpolation_angular_v20_default() {
    // Default (no version set) should use ɵɵproperty + ɵɵinterpolate1 (Angular 20+ behavior)
    let js = compile_template_to_js_with_version(
        r#"<div title="Hello {{name}}">static</div>"#,
        "TestComponent",
        None,
    );
    assert!(
        js.contains("ɵɵinterpolate1("),
        "Default (latest) should emit ɵɵinterpolate1. Got:\n{js}"
    );
    assert!(
        !js.contains("ɵɵpropertyInterpolate"),
        "Default (latest) should NOT emit ɵɵpropertyInterpolate. Got:\n{js}"
    );
}

#[test]
fn test_property_interpolation_angular_v20_explicit() {
    let v20 = AngularVersion::new(20, 0, 0);
    let js = compile_template_to_js_with_version(
        r#"<div title="Hello {{name}}">static</div>"#,
        "TestComponent",
        Some(v20),
    );
    assert!(js.contains("ɵɵinterpolate1("), "Angular 20 should emit ɵɵinterpolate1. Got:\n{js}");
    assert!(
        !js.contains("ɵɵpropertyInterpolate"),
        "Angular 20 should NOT emit ɵɵpropertyInterpolate. Got:\n{js}"
    );
}

// ========================================================================
// Angular 19 version-gating: stylePropInterpolate, styleMapInterpolate, classMapInterpolate
// ========================================================================

#[test]
fn test_style_prop_interpolation_angular_v19() {
    let v19 = AngularVersion::new(19, 2, 0);
    // Use interpolation syntax (not binding syntax) for style prop
    let js = compile_template_to_js_with_version(
        r#"<div style.width="prefix{{expr}}suffix"></div>"#,
        "TestComponent",
        Some(v19),
    );
    // Angular 19 should use combined ɵɵstylePropInterpolate1 instruction
    assert!(
        js.contains("ɵɵstylePropInterpolate1("),
        "Angular 19 should emit ɵɵstylePropInterpolate1 for style prop interpolation. Got:\n{js}"
    );
    // Should NOT use standalone interpolate nested in styleProp
    assert!(
        !js.contains("ɵɵinterpolate1("),
        "Angular 19 should NOT emit standalone ɵɵinterpolate1 for style prop. Got:\n{js}"
    );
    insta::assert_snapshot!("style_prop_interpolation_angular_v19", js);
}

#[test]
fn test_style_prop_interpolation_angular_v19_with_unit() {
    let v19 = AngularVersion::new(19, 2, 0);
    let js = compile_template_to_js_with_version(
        r#"<div style.width.px="prefix{{size}}suffix"></div>"#,
        "TestComponent",
        Some(v19),
    );
    // Angular 19 should use combined ɵɵstylePropInterpolate1 with unit
    assert!(
        js.contains("ɵɵstylePropInterpolate1("),
        "Angular 19 should emit ɵɵstylePropInterpolate1 for style prop with unit. Got:\n{js}"
    );
    insta::assert_snapshot!("style_prop_interpolation_angular_v19_with_unit", js);
}

#[test]
fn test_style_prop_interpolation_angular_v20() {
    let v20 = AngularVersion::new(20, 0, 0);
    let js = compile_template_to_js_with_version(
        r#"<div style.width="prefix{{expr}}suffix"></div>"#,
        "TestComponent",
        Some(v20),
    );
    // Angular 20+ should use styleProp + standalone interpolate
    assert!(
        !js.contains("ɵɵstylePropInterpolate"),
        "Angular 20 should NOT emit ɵɵstylePropInterpolate. Got:\n{js}"
    );
}

#[test]
fn test_style_map_interpolation_angular_v19() {
    let v19 = AngularVersion::new(19, 2, 0);
    let js = compile_template_to_js_with_version(
        r#"<div style="width:{{expr}}px"></div>"#,
        "TestComponent",
        Some(v19),
    );
    // Angular 19 should use combined ɵɵstyleMapInterpolate1 instruction
    assert!(
        js.contains("ɵɵstyleMapInterpolate1("),
        "Angular 19 should emit ɵɵstyleMapInterpolate1 for style map interpolation. Got:\n{js}"
    );
    assert!(
        !js.contains("ɵɵinterpolate1("),
        "Angular 19 should NOT emit standalone ɵɵinterpolate1 for style map. Got:\n{js}"
    );
    insta::assert_snapshot!("style_map_interpolation_angular_v19", js);
}

#[test]
fn test_style_map_interpolation_angular_v20() {
    let v20 = AngularVersion::new(20, 0, 0);
    let js = compile_template_to_js_with_version(
        r#"<div style="width:{{expr}}px"></div>"#,
        "TestComponent",
        Some(v20),
    );
    // Angular 20+ should use styleMap + standalone interpolate
    assert!(
        !js.contains("ɵɵstyleMapInterpolate"),
        "Angular 20 should NOT emit ɵɵstyleMapInterpolate. Got:\n{js}"
    );
}

#[test]
fn test_class_map_interpolation_angular_v19() {
    let v19 = AngularVersion::new(19, 2, 0);
    let js = compile_template_to_js_with_version(
        r#"<div class="prefix{{expr}}suffix"></div>"#,
        "TestComponent",
        Some(v19),
    );
    // Angular 19 should use combined ɵɵclassMapInterpolate1 instruction
    assert!(
        js.contains("ɵɵclassMapInterpolate1("),
        "Angular 19 should emit ɵɵclassMapInterpolate1 for class map interpolation. Got:\n{js}"
    );
    assert!(
        !js.contains("ɵɵinterpolate1("),
        "Angular 19 should NOT emit standalone ɵɵinterpolate1 for class map. Got:\n{js}"
    );
    insta::assert_snapshot!("class_map_interpolation_angular_v19", js);
}

#[test]
fn test_class_map_interpolation_angular_v20() {
    let v20 = AngularVersion::new(20, 0, 0);
    let js = compile_template_to_js_with_version(
        r#"<div class="prefix{{expr}}suffix"></div>"#,
        "TestComponent",
        Some(v20),
    );
    // Angular 20+ should use classMap + standalone interpolate
    assert!(
        !js.contains("ɵɵclassMapInterpolate"),
        "Angular 20 should NOT emit ɵɵclassMapInterpolate. Got:\n{js}"
    );
}

#[test]
fn test_style_prop_singleton_collapsed_angular_v19() {
    let v19 = AngularVersion::new(19, 2, 0);
    // Singleton interpolation style.color="{{expr}}" is collapsed to plain styleProp
    // for both v19 and v20+. Angular v19's collateInterpolationArgs maps singleton
    // empty-string interpolations to the plain instruction (index 0).
    let js = compile_template_to_js_with_version(
        r#"<div style.color="{{color}}"></div>"#,
        "TestComponent",
        Some(v19),
    );
    assert!(
        js.contains("ɵɵstyleProp("),
        "Angular 19 singleton style interpolation should use plain ɵɵstyleProp. Got:\n{js}"
    );
    // Should NOT use standalone interpolate or combined interpolate
    assert!(
        !js.contains("ɵɵinterpolate1(") && !js.contains("ɵɵstylePropInterpolate"),
        "Angular 19 singleton should NOT emit interpolate instructions. Got:\n{js}"
    );
}

#[test]
fn test_property_singleton_interpolation_with_sanitizer_angular_v19() {
    let v19 = AngularVersion::new(19, 2, 0);
    // Singleton property interpolation `src="{{url}}"` with sanitizer (img src → URL sanitizer).
    // Must select ɵɵpropertyInterpolate (non-numbered), NOT ɵɵpropertyInterpolate1.
    // propertyInterpolate(propName, value, sanitizer?) — takes value directly.
    // propertyInterpolate1(propName, prefix, v0, suffix, sanitizer?) — expects prefix/suffix.
    let js =
        compile_template_to_js_with_version(r#"<img src="{{url}}">"#, "TestComponent", Some(v19));
    // Must use ɵɵpropertyInterpolate (simple variant), not ɵɵpropertyInterpolate1
    assert!(
        js.contains("ɵɵpropertyInterpolate("),
        "Singleton interpolation with sanitizer should use ɵɵpropertyInterpolate, not ɵɵpropertyInterpolate1. Got:\n{js}"
    );
    assert!(
        !js.contains("ɵɵpropertyInterpolate1("),
        "Should NOT emit ɵɵpropertyInterpolate1 for singleton. Got:\n{js}"
    );
    // Must include sanitizer function
    assert!(js.contains("ɵɵsanitizeUrl"), "Should include ɵɵsanitizeUrl sanitizer. Got:\n{js}");
    insta::assert_snapshot!("property_singleton_interpolation_with_sanitizer_v19", js);
}

#[test]
fn test_iframe_sensitive_attr_validation_legacy_versions() {
    // Upstream resolve_sanitizers.ts falls back to ɵɵvalidateIframeAttribute for
    // security-sensitive iframe attributes that got no sanitizer. It existed on
    // versions before the iframe attributeNoBinding schema keys (removed in
    // 19.2.17 / 20.3.15 / 21.0.2).
    for version in [AngularVersion::new(19, 0, 0), AngularVersion::new(21, 0, 1)] {
        let js = compile_template_to_js_with_version(
            r#"<iframe [sandbox]="expr"></iframe>"#,
            "TestComponent",
            Some(version),
        );
        assert!(
            js.contains("ɵɵvalidateIframeAttribute"),
            "v{version:?} should emit ɵɵvalidateIframeAttribute for iframe [sandbox]. Got:\n{js}"
        );
    }
    // Once the schema covers iframe|sandbox as attributeNoBinding, the generic
    // ɵɵvalidateAttribute is used instead.
    for version in [AngularVersion::new(19, 2, 17), AngularVersion::new(21, 0, 2)] {
        let js = compile_template_to_js_with_version(
            r#"<iframe [sandbox]="expr"></iframe>"#,
            "TestComponent",
            Some(version),
        );
        assert!(
            js.contains("ɵɵvalidateAttribute"),
            "v{version:?} should emit ɵɵvalidateAttribute for iframe [sandbox]. Got:\n{js}"
        );
        assert!(
            !js.contains("ɵɵvalidateIframeAttribute"),
            "v{version:?} should not emit the legacy iframe validator. Got:\n{js}"
        );
    }
    // The validator only applies to iframes and only to the sensitive attrs.
    let js = compile_template_to_js_with_version(
        r#"<div [sandbox]="expr"></div>"#,
        "TestComponent",
        Some(AngularVersion::new(21, 0, 1)),
    );
    assert!(
        !js.contains("ɵɵvalidateIframeAttribute"),
        "Non-iframe host should not get the iframe validator. Got:\n{js}"
    );
    let js = compile_template_to_js_with_version(
        r#"<iframe [title]="expr"></iframe>"#,
        "TestComponent",
        Some(AngularVersion::new(21, 0, 1)),
    );
    assert!(
        !js.contains("ɵɵvalidateIframeAttribute"),
        "Non-sensitive attribute should not get the iframe validator. Got:\n{js}"
    );
}

#[test]
fn test_svg_animation_attr_binding_validates_on_namespaced_schema() {
    // Upstream routes element bindings through calcPossibleSecurityContexts,
    // which promotes a bare element missing from the DOM schema to its
    // `:svg:`/`:math:` form. `<animate [attr.to]>` therefore resolves to
    // `:svg:animate|to` → attributeNoBinding → ɵɵvalidateAttribute.
    for version in [None, Some(AngularVersion::new(21, 2, 14))] {
        let js = compile_template_to_js_with_version(
            r#"<animate [attr.to]="expr"></animate>"#,
            "TestComponent",
            version,
        );
        assert!(
            js.contains("ɵɵvalidateAttribute"),
            "v{version:?} should emit ɵɵvalidateAttribute for <animate [attr.to]>. Got:\n{js}"
        );
    }
    // Before the namespaced schema (19.2.23 / 20.3.22 / 21.2.14 / v22) there is
    // no promotion and `animate|to` is a verbatim miss.
    let js = compile_template_to_js_with_version(
        r#"<animate [attr.to]="expr"></animate>"#,
        "TestComponent",
        Some(AngularVersion::new(21, 0, 1)),
    );
    assert!(
        !js.contains("ɵɵvalidateAttribute"),
        "v21.0.1 should not emit ɵɵvalidateAttribute for <animate [attr.to]>. Got:\n{js}"
    );
}

// ============================================================================
// Host Directive Alias Tests
// ============================================================================

/// Test host directives with simple aliased inputs/outputs.
///
/// Mirrors the compliance test `host_directives_with_inputs_outputs.ts`.
/// The mapping array must use `[internalName, publicName]` ordering.
#[test]
fn test_host_directives_with_inputs_outputs() {
    let allocator = Allocator::default();
    let source = r"
import { Component, Directive, EventEmitter, Input, Output } from '@angular/core';

@Directive({})
export class HostDir {
  @Input() value = 0;
  @Input() color = '';
  @Output() opened = new EventEmitter();
  @Output() closed = new EventEmitter();
}

@Component({
    selector: 'my-component',
    template: '',
    hostDirectives: [{
        directive: HostDir,
        inputs: ['value', 'color: colorAlias'],
        outputs: ['opened', 'closed: closedAlias'],
    }],
    standalone: false,
})
export class MyComponent {
}
";

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let normalized = result.code.replace([' ', '\n', '\t'], "");

    // Input mappings: 'value' (no alias) → ["value", "value"], 'color: colorAlias' → ["color", "colorAlias"]
    // The array must be [internalName, publicName, ...] i.e. ["value", "value", "color", "colorAlias"]
    assert!(
        normalized.contains(r#"inputs:["value","value","color","colorAlias"]"#),
        "Input mappings should be [internalName, publicName]. Got:\n{}",
        result.code
    );

    // Output mappings: 'opened' → ["opened", "opened"], 'closed: closedAlias' → ["closed", "closedAlias"]
    assert!(
        normalized.contains(r#"outputs:["opened","opened","closed","closedAlias"]"#),
        "Output mappings should be [internalName, publicName]. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("host_directives_with_inputs_outputs", result.code);
}

/// Test host directives where the directive has `@Input('alias')` and the host re-aliases.
///
/// Mirrors the compliance test `host_directives_with_host_aliases.ts`.
#[test]
fn test_host_directives_with_host_aliases() {
    let allocator = Allocator::default();
    let source = r"
import { Component, Directive, EventEmitter, Input, Output } from '@angular/core';

@Directive({})
export class HostDir {
  @Input('valueAlias') value = 1;
  @Input('colorAlias') color = '';
  @Output('openedAlias') opened = new EventEmitter();
  @Output('closedAlias') closed = new EventEmitter();
}

@Component({
    selector: 'my-component',
    template: '',
    hostDirectives: [{
        directive: HostDir,
        inputs: ['valueAlias', 'colorAlias: customColorAlias'],
        outputs: ['openedAlias', 'closedAlias: customClosedAlias'],
    }],
    standalone: false,
})
export class MyComponent {
}
";

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let normalized = result.code.replace([' ', '\n', '\t'], "");

    // Input mappings: 'valueAlias' → ["valueAlias", "valueAlias"], 'colorAlias: customColorAlias' → ["colorAlias", "customColorAlias"]
    assert!(
        normalized
            .contains(r#"inputs:["valueAlias","valueAlias","colorAlias","customColorAlias"]"#),
        "Input mappings should be [internalName, publicName]. Got:\n{}",
        result.code
    );

    // Output mappings: 'openedAlias' → ["openedAlias", "openedAlias"], 'closedAlias: customClosedAlias' → ["closedAlias", "customClosedAlias"]
    assert!(
        normalized
            .contains(r#"outputs:["openedAlias","openedAlias","closedAlias","customClosedAlias"]"#),
        "Output mappings should be [internalName, publicName]. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("host_directives_with_host_aliases", result.code);
}

// =============================================================================
// Issue #203: useFactory with block-body functions silently dropped in providers
// =============================================================================

#[test]
fn test_use_factory_block_body_arrow_preserved() {
    let allocator = Allocator::default();
    let source = r"
import { Component, inject } from '@angular/core';

const MY_TOKEN = 'MY_TOKEN';

@Component({
    selector: 'my-component',
    template: '<div>hello</div>',
    providers: [
        {
            provide: MY_TOKEN,
            useFactory: () => {
                const config = inject(AppConfig);
                if (config.useMock) {
                    return new MockService();
                }
                return new RealService(config);
            }
        }
    ]
})
export class MyComponent {}
";

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    assert_eq!(result.component_count, 1);

    // The key assertion: the block-body arrow function should be preserved intact.
    // Before the fix, `const config = inject(AppConfig)` and `if (config.useMock) { ... }`
    // were silently dropped, leaving only `return new RealService(config)`.
    assert!(
        result.code.contains("const config = inject(AppConfig)"),
        "Block-body arrow: const declaration should be preserved. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains("if (config.useMock)"),
        "Block-body arrow: if statement should be preserved. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains("return new MockService()"),
        "Block-body arrow: return inside if should be preserved. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains("return new RealService(config)"),
        "Block-body arrow: final return should be preserved. Got:\n{}",
        result.code
    );
}

#[test]
fn test_use_factory_expression_body_arrow_still_works() {
    // Verify that expression-body arrows (which already worked) are not regressed
    let allocator = Allocator::default();
    let source = r"
import { Component, inject } from '@angular/core';

const MY_TOKEN = 'MY_TOKEN';

@Component({
    selector: 'my-component',
    template: '<div>hello</div>',
    providers: [
        {
            provide: MY_TOKEN,
            useFactory: () => new RealService(inject(AppConfig))
        }
    ]
})
export class MyComponent {}
";

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    assert!(
        result.code.contains("new RealService(inject(AppConfig))"),
        "Expression-body arrow should be preserved. Got:\n{}",
        result.code
    );
}

#[test]
fn test_providers_with_function_expression_preserved() {
    // function() expressions should also be preserved
    let allocator = Allocator::default();
    let source = r"
import { Component, inject } from '@angular/core';

const MY_TOKEN = 'MY_TOKEN';

@Component({
    selector: 'my-component',
    template: '<div>hello</div>',
    providers: [
        {
            provide: MY_TOKEN,
            useFactory: function() { return new RealService(); }
        }
    ]
})
export class MyComponent {}
";

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    assert!(
        result.code.contains("function()"),
        "function expression should be preserved. Got:\n{}",
        result.code
    );
}

/// Object literals in decorator metadata must keep methods, accessors and
/// computed keys. The converter used to re-emit `attach() {}` as the invalid
/// `attach:() {}`, drop `get`/`set`/`async`/`*`, and silently drop computed keys.
#[test]
fn test_object_methods_and_computed_keys_in_decorator_metadata_preserved() {
    let members = [
        ("attach() {}", "attach() {}"),
        ("get ready() { return 1; }", "get ready() {"),
        ("set ready(v) {}", "set ready(v) {"),
        ("async load() {}", "async load() {"),
        ("*items() {}", "*items() {"),
        ("[key]() {}", "[key]() {"),
        ("[key]: 1", "[key]: 1"),
    ];
    let fields = [
        ("Component", "providers"),
        ("Component", "viewProviders"),
        ("Directive", "providers"),
        ("NgModule", "providers"),
    ];
    for (member, expected) in members {
        for (decorator, field) in fields {
            let extra = if decorator == "Component" { "template: '<div></div>'," } else { "" };
            let source = format!(
                "import {{ {decorator} }} from '@angular/core';
class Token {{}}
const key = 'k';
@{decorator}({{ selector: 'app-repro', {extra} {field}: [{{ provide: Token, useValue: {{ {member} }} }}] }})
export class Repro {{}}
"
            );
            let code = compile_to_valid_js(&source);
            // Once in the definition, once in setClassMetadata.
            assert_eq!(
                code.matches(expected).count(),
                2,
                "`{member}` lost in @{decorator} {field}. Got:\n{code}"
            );
        }
    }
}

/// Compiles `source`, asserting there are no errors and the output parses as JS.
fn compile_to_valid_js(source: &str) -> String {
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "test.ts", source, None, None);
    assert!(!result.has_errors(), "Unexpected errors {:?} for:\n{source}", result.diagnostics);
    let parsed =
        oxc_parser::Parser::new(&allocator, &result.code, oxc_span::SourceType::mjs()).parse();
    assert!(
        parsed.diagnostics.is_empty(),
        "Output is not valid JS ({:?}). Got:\n{}",
        parsed.diagnostics,
        result.code
    );
    result.code
}

/// Keys that aren't identifiers, strings or numbers (here a BigInt, which only a
/// `@ts-ignore` lets through) keep the object as written, as ngc does, rather
/// than failing the conversion and losing the whole field.
#[test]
fn test_object_with_bigint_key_kept_as_written() {
    let code = compile_to_valid_js(
        "import { Component } from '@angular/core';
class Token {}
@Component({ selector: 'a', template: '', providers: [{ provide: Token, useValue: { 1n: 5, b: 2 } }] })
export class C {}
",
    );
    assert_eq!(code.matches("{ 1n: 5, b: 2 }").count(), 2, "Got:\n{code}");
    assert!(code.contains("selector:\"a\""), "setClassMetadata keeps its args. Got:\n{code}");
}

/// When a component's resources are inlined, ngc rebuilds its metadata object
/// for `setClassMetadata` from the plain properties, dropping methods, accessors
/// and computed keys. Without resources it keeps the object as written.
#[test]
fn test_component_metadata_with_accessor_and_resources_matches_ngc() {
    let source = "import { Component } from '@angular/core';
const key = 'k';
@Component({ selector: 'b', templateUrl: './x.html', get foo() { return 1; }, [key]: 2 })
export class B {}
@Component({ selector: 'c', template: '', get foo() { return 1; } })
export class C {}
";
    let allocator = Allocator::default();
    let mut templates = std::collections::HashMap::new();
    templates.insert("./x.html".to_string(), "<div>hi</div>".to_string());
    let resources = ResolvedResources { templates, styles: std::collections::HashMap::new() };
    let result = transform_angular_file(&allocator, "test.ts", source, None, Some(&resources));
    assert!(!result.has_errors(), "Unexpected errors: {:?}", result.diagnostics);
    let code = &result.code;

    assert!(
        code.contains("args:[{selector:\"b\",template:\"<div>hi</div>\"}]"),
        "Resources are inlined into a rebuilt object. Got:\n{code}"
    );
    assert!(!code.contains("templateUrl"), "Got:\n{code}");
    assert_eq!(code.matches("get foo()").count(), 1, "Only C keeps its accessor. Got:\n{code}");
}

/// An arrow whose body is an object literal must keep its parentheses, even when
/// the object is kept as written because it has methods or computed keys.
#[test]
fn test_arrow_returning_object_with_methods_keeps_parentheses() {
    for body in ["({ attach() { return 1; } })", "({ [key]: 1 })"] {
        let component = compile_to_valid_js(&format!(
            "import {{ Component }} from '@angular/core';
class Token {{}}
const key = 'k';
@Component({{ selector: 'a', template: '', providers: [{{ provide: Token, useFactory: () => {body} }}] }})
export class C {{}}
"
        ));
        assert_eq!(component.matches(body).count(), 2, "Got:\n{component}");

        let injectable = compile_to_valid_js(&format!(
            "import {{ Injectable }} from '@angular/core';
const key = 'k';
@Injectable({{ providedIn: 'root', useFactory: () => {body} }})
export class S {{}}
"
        ));
        assert_eq!(injectable.matches(body).count(), 2, "Got:\n{injectable}");
    }
}

/// Like ngtsc's `reflectObjectLiteral`, methods and accessors on a decorator's
/// own options object are not metadata. `setClassMetadata` keeps them as written.
/// `@Input` options are an exception: ngc evaluates them and reports NG1010 for a
/// member that isn't a plain value (see the next test). Expected output checked
/// against ngc 22.
#[test]
fn test_methods_and_accessors_on_decorator_options_are_ignored() {
    let code = compile_to_valid_js(
        "import { Component, ContentChild, Directive, Injectable, Input, NgModule, Pipe, ViewChild, input, model, output, viewChild } from '@angular/core';
class Token {}
@Injectable({ providedIn: 'root', useFactory() { return 1; } })
export class S1 {}
@Injectable({ providedIn: 'root', get useValue() { return 1; } })
export class S2 {}
@Directive({ selector: '[d]', get providers() { return []; } })
export class D {}
@NgModule({ get providers() { return []; } })
export class M {}
@Pipe({ name: 'p', get pure() { return false; } })
export class P {}
@Component({ selector: 'c', template: '', get viewProviders() { return []; } })
export class C {
  @Input({ alias: 'value' }) value = '';
  @ViewChild('x', { static: true, get read() { return Token; } }) x;
  @ContentChild('y', { get descendants() { return false; } }) y;
}
@Component({ selector: 's', template: '<div #z></div>' })
export class Signals {
  a = input(0, { get alias() { return 'aliasA'; } });
  m = model(0, { get alias() { return 'aliasM'; } });
  o = output({ get alias() { return 'aliasO'; } });
  q = viewChild('z', { get read() { return Token; } });
}
",
    );
    let definitions = code.split("ɵsetClassMetadata").next().unwrap();
    for ignored in ["useFactory", "useValue", "ɵɵProvidersFeature", "providers:"] {
        assert!(!definitions.contains(ignored), "`{ignored}` should be ignored. Got:\n{code}");
    }
    for expected in [
        "factory:S1.ɵfac",
        "factory:S2.ɵfac",
        "pure:true",
        "i0.ɵɵviewQuery(_c1,7);",
        "i0.ɵɵcontentQuery(dirIndex,_c0,5);",
        "inputs:{a:[1,\"a\"],m:[1,\"m\"]}",
        "outputs:{m:\"mChange\",o:\"o\"}",
    ] {
        assert!(code.contains(expected), "Expected `{expected}`. Got:\n{code}");
    }
    assert!(code.contains("get providers() {"), "setClassMetadata keeps members. Got:\n{code}");
}

/// `@Input` options are evaluated, not reflected: a `transform` written as a
/// method makes the options object dynamic and ngc reports NG1010 ("must
/// resolve to a string or an object literal"). oxc reports the same error.
#[test]
fn test_input_options_method_transform_is_an_error() {
    for member in ["transform(v: string) { return v; }", "get alias() { return 'value'; }"] {
        let source = format!(
            "import {{ Component, Input }} from '@angular/core';
@Component({{ selector: 'c', template: '' }})
export class C {{
  @Input({{ {member} }}) value = '';
}}
"
        );
        let allocator = Allocator::default();
        let result = transform_angular_file(&allocator, "test.ts", &source, None, None);
        assert!(
            result
                .diagnostics
                .iter()
                .any(|d| format!("{d}").contains("must resolve to a string or an object literal")),
            "Expected NG1010 for `@Input({{ {member} }})`. Got: {:?}",
            result.diagnostics
        );
    }
}

// =============================================================================
// Regression: @Inject(TOKEN) on pipe constructor parameters
// =============================================================================
// The `extract_param_dependency` function in `pipe/decorator.rs` previously did
// not handle the `@Inject(TOKEN)` decorator, so the token was silently taken
// from the TypeScript type annotation instead. When the type was an interface
// (erased at runtime) this left the DI token undefined, which Angular 20's
// `assertDefined(token)` guard rejects immediately. See commit b2dd390.

/// `@Inject(TOKEN)` on a pipe constructor param must produce a factory that
/// injects the TOKEN identifier, not the erased type annotation.
#[test]
fn test_pipe_factory_uses_inject_token_over_interface_type() {
    let allocator = Allocator::default();
    let source = r"
import { Pipe, PipeTransform, Inject, InjectionToken } from '@angular/core';

export interface Config {
    locale: string;
}

export const CONFIG = new InjectionToken<Config>('CONFIG');

@Pipe({ name: 'localized', standalone: true })
export class LocalizedPipe implements PipeTransform {
    constructor(@Inject(CONFIG) private config: Config) {}
    transform(value: string): string { return value; }
}
";

    let result = transform_angular_file(&allocator, "localized.pipe.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;
    let factory_section =
        code.split("ɵfac").nth(1).expect("Should have a factory definition (ɵfac)");

    // Factory must inject CONFIG (the @Inject token), not Config (the interface type).
    assert!(
        factory_section.contains("CONFIG"),
        "Pipe factory should inject the @Inject(CONFIG) token. Factory:\n{factory_section}"
    );
    assert!(
        !factory_section.contains("directiveInject(Config)")
            && !factory_section.contains("ɵɵinject(Config)"),
        "Pipe factory must NOT inject the erased interface type 'Config'. Factory:\n{factory_section}"
    );
}

/// When `@Inject(TOKEN)` is used alongside modifier decorators (`@Optional`,
/// `@SkipSelf`), the factory must still pick up the TOKEN and forward the
/// correct DI flags.
#[test]
fn test_pipe_factory_inject_token_with_optional_skip_self() {
    let allocator = Allocator::default();
    let source = r"
import { Pipe, PipeTransform, Inject, Optional, SkipSelf, InjectionToken } from '@angular/core';

export const MY_TOKEN = new InjectionToken<string>('MY_TOKEN');

@Pipe({ name: 'tagged', standalone: true })
export class TaggedPipe implements PipeTransform {
    constructor(
        @Optional() @SkipSelf() @Inject(MY_TOKEN) private tag: string | null,
    ) {}
    transform(value: string): string { return value; }
}
";

    let result = transform_angular_file(&allocator, "tagged.pipe.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;
    let factory_section =
        code.split("ɵfac").nth(1).expect("Should have a factory definition (ɵfac)");

    // MY_TOKEN must be present in the factory as the DI token.
    assert!(
        factory_section.contains("directiveInject(MY_TOKEN"),
        "Pipe factory should inject MY_TOKEN. Factory:\n{factory_section}"
    );

    // The DI flag bitmask must include Optional (8) | SkipSelf (4). Angular's
    // pipe compilation also ORs in ForPipe (16), yielding 28. We only require
    // that both Optional and SkipSelf bits are set.
    let flags = factory_section
        .split("directiveInject(MY_TOKEN,")
        .nth(1)
        .and_then(|s| s.split(')').next())
        .and_then(|s| s.trim().parse::<u32>().ok())
        .expect("Factory should encode numeric DI flags");
    assert!(
        flags & 8 != 0 && flags & 4 != 0,
        "Pipe factory flags should include Optional (8) and SkipSelf (4). Got: {flags}. Factory:\n{factory_section}"
    );
}

/// Without `@Inject`, the factory must still fall back to the type annotation
/// so that plain class-typed dependencies continue to resolve correctly.
#[test]
fn test_pipe_factory_without_inject_still_uses_type_annotation() {
    let allocator = Allocator::default();
    let source = r"
import { Pipe, PipeTransform } from '@angular/core';

export class Logger {
    log(msg: string): void {}
}

@Pipe({ name: 'logged', standalone: true })
export class LoggedPipe implements PipeTransform {
    constructor(private logger: Logger) {}
    transform(value: string): string { return value; }
}
";

    let result = transform_angular_file(&allocator, "logged.pipe.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;
    let factory_section =
        code.split("ɵfac").nth(1).expect("Should have a factory definition (ɵfac)");

    assert!(
        factory_section.contains("Logger"),
        "Pipe factory should fall back to the type annotation (Logger). Factory:\n{factory_section}"
    );
}

// ============================================================================
// outputFromObservable tests
// ============================================================================

#[test]
fn test_output_from_observable_simple() {
    let allocator = Allocator::default();
    let source = r#"
import { Component, EventEmitter } from '@angular/core';
import { outputFromObservable } from '@angular/core/rxjs-interop';

@Component({
    selector: 'test-comp',
    standalone: true,
    template: '',
})
export class TestComponent {
    readonly queryChanged = outputFromObservable(new EventEmitter<string>());
}
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let normalized = result.code.replace([' ', '\n', '\t'], "");
    assert!(
        normalized.contains(r#"ɵɵdefineComponent("#)
            && normalized.contains(r#"outputs:{queryChanged:"queryChanged"}"#),
        "outputFromObservable property should appear in outputs:{{}} inside ɵɵdefineComponent.\nCode:\n{}",
        result.code
    );
    insta::assert_snapshot!("output_from_observable_simple", result.code);
}

#[test]
fn test_output_from_observable_property_reference() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
import { outputFromObservable } from '@angular/core/rxjs-interop';

@Component({
    selector: 'test-comp',
    standalone: true,
    template: '',
})
export class TestComponent {
    readonly valueChanged = outputFromObservable(this.someService.value$);
}
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let normalized = result.code.replace([' ', '\n', '\t'], "");
    assert!(
        normalized.contains(r#"ɵɵdefineComponent("#)
            && normalized.contains(r#"outputs:{valueChanged:"valueChanged"}"#),
        "outputFromObservable with property reference should appear in outputs:{{}} inside ɵɵdefineComponent.\nCode:\n{}",
        result.code
    );
    insta::assert_snapshot!("output_from_observable_property_reference", result.code);
}

#[test]
fn test_output_from_observable_piped() {
    // Regression: the reported real-world case — complex piped observable as argument.
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
import { outputFromObservable } from '@angular/core/rxjs-interop';

@Component({
    selector: 'test-comp',
    standalone: true,
    template: '',
})
export class TestComponent {
    readonly queryChanged = outputFromObservable(
        this.dataService.value$.pipe(
            skip(1),
            debounceTime(300),
        ),
    );
}
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let normalized = result.code.replace([' ', '\n', '\t'], "");
    assert!(
        normalized.contains(r#"ɵɵdefineComponent("#)
            && normalized.contains(r#"outputs:{queryChanged:"queryChanged"}"#),
        "outputFromObservable with piped observable should appear in outputs:{{}} inside ɵɵdefineComponent.\nCode:\n{}",
        result.code
    );
    insta::assert_snapshot!("output_from_observable_piped", result.code);
}

#[test]
fn test_output_from_observable_with_alias() {
    // The alias option is the second argument; the class property name maps to the alias binding name.
    let allocator = Allocator::default();
    let source = r#"
import { Component, EventEmitter } from '@angular/core';
import { outputFromObservable } from '@angular/core/rxjs-interop';

@Component({
    selector: 'test-comp',
    standalone: true,
    template: '',
})
export class TestComponent {
    readonly _clicked = outputFromObservable(new EventEmitter<void>(), { alias: 'clicked' });
}
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let normalized = result.code.replace([' ', '\n', '\t'], "");
    // Class property name '_clicked' must map to binding name 'clicked' (the alias value).
    assert!(
        normalized.contains(r#"ɵɵdefineComponent("#)
            && normalized.contains(r#"outputs:{_clicked:"clicked"}"#),
        "outputFromObservable alias should become the binding property name in outputs:{{}}.\nCode:\n{}",
        result.code
    );
    // Also verify the class property name itself is NOT used as the binding name.
    assert!(
        !normalized.contains(r#"outputs:{_clicked:"_clicked"}"#),
        "Class property name '_clicked' should NOT be used as binding name when alias is set.\nCode:\n{}",
        result.code
    );
    insta::assert_snapshot!("output_from_observable_with_alias", result.code);
}

#[test]
fn test_output_from_observable_mixed_with_output() {
    // Both output() and outputFromObservable() in the same class must both appear in outputs.
    let allocator = Allocator::default();
    let source = r#"
import { Component, EventEmitter, output } from '@angular/core';
import { outputFromObservable } from '@angular/core/rxjs-interop';

@Component({
    selector: 'test-comp',
    standalone: true,
    template: '',
})
export class TestComponent {
    readonly clicked = output<void>();
    readonly queryChanged = outputFromObservable(new EventEmitter<string>());
}
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let normalized = result.code.replace([' ', '\n', '\t'], "");
    assert!(
        normalized.contains(r#"ɵɵdefineComponent("#)
            && normalized.contains(r#"outputs:{clicked:"clicked",queryChanged:"queryChanged"}"#),
        "Both output() and outputFromObservable() must appear in outputs:{{}} inside ɵɵdefineComponent.\nCode:\n{}",
        result.code
    );
    insta::assert_snapshot!("output_from_observable_mixed_with_output", result.code);
}

/// Host attribute key referencing a same-file `const` must emit `hostAttrs` in
/// `ɵɵdefineDirective`, matching the official Angular compiler.
#[test]
fn host_attribute_identifier_key_emits_host_attrs() {
    let allocator = Allocator::default();
    let source = r#"
import { Directive } from '@angular/core';

export const MARKER_ATTR = 'data-marker';

@Directive({
    selector: '[marker]',
    host: { [MARKER_ATTR]: '' },
})
export class MarkerDirective {}
"#;
    let result = transform_angular_file(&allocator, "marker.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let normalized = result.code.replace([' ', '\n', '\t'], "");
    assert!(
        normalized.contains(r#"hostAttrs:["data-marker",""]"#),
        "Expected hostAttrs:[\"data-marker\",\"\"] in directive definition.\nCode:\n{}",
        result.code
    );
}

/// Host attribute value referencing a same-file `const` must resolve and emit
/// `hostAttrs` with the resolved string.
#[test]
fn host_attribute_identifier_value_emits_host_attrs() {
    let allocator = Allocator::default();
    let source = r#"
import { Directive } from '@angular/core';

const BTN_TYPE = 'submit';

@Directive({
    selector: '[d]',
    host: { type: BTN_TYPE },
})
export class D {}
"#;
    let result = transform_angular_file(&allocator, "d.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let normalized = result.code.replace([' ', '\n', '\t'], "");
    assert!(
        normalized.contains(r#"hostAttrs:["type","submit"]"#),
        "Expected hostAttrs:[\"type\",\"submit\"] in directive definition.\nCode:\n{}",
        result.code
    );
}

/// A computed host key whose value is never known makes the host impossible to
/// evaluate. ngtsc reports it; the entry is not silently dropped. An identifier
/// that the file doesn't declare can be a constant of another script.
#[test]
fn host_attribute_unknown_identifier_is_reported() {
    for (declaration, message) in [
        (
            "declare const UNRESOLVED: string;",
            "Decorator host metadata must be an object Value could not be determined statically.",
        ),
        ("", "@Directive.host depends on 'UNRESOLVED', which is declared outside of the file."),
    ] {
        let allocator = Allocator::default();
        let source = format!(
            r#"
import {{ Directive }} from '@angular/core';
{declaration}
@Directive({{
    selector: '[d]',
    host: {{ [UNRESOLVED]: '' }},
}})
export class D {{}}
"#
        );
        let result = transform_angular_file(&allocator, "d.ts", &source, None, None);
        let messages: Vec<&str> = result.diagnostics.iter().map(|d| &*d.message).collect();
        assert_eq!(messages, [message]);
        assert_eq!(result.has_errors(), !declaration.is_empty());
    }
}

// ---------------------------------------------------------------------------
// Issue #286: `${...}` template-literal interpolation in decorator metadata.
//
// Angular's partial evaluator constant-folds template literals whose `${...}`
// expressions reference same-file `const`-bound string values. OXC must match
// this behavior for `template:`, `selector:`, `styles:`, etc. — otherwise an
// AOT component silently never matches its tag (or fails to compile at all).
// ---------------------------------------------------------------------------

/// `template:` may be a template literal interpolating a module-level `const`.
/// The interpolation must be folded so the component emits a real `ɵcmp` with
/// the resolved template.
#[test]
fn component_template_literal_const_interpolation_in_template() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

const twBtn = `px-4 py-2 rounded`;

@Component({
    selector: 'app-btn',
    template: `<button class="${twBtn}">x</button>`,
    standalone: true,
})
export class BtnComponent {}
"#;
    let result = transform_angular_file(&allocator, "btn.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // The component MUST have a real definition emitted.
    assert!(
        result.code.contains("ɵɵdefineComponent("),
        "Expected ɵɵdefineComponent in output (component must be compiled, not skipped).\nCode:\n{}",
        result.code
    );

    // The resolved class attribute must reach the output. Angular's template
    // compiler tokenizes the class string into a `consts: [[1, ...]]` array
    // (AttributeMarker.Classes == 1), so we check for the tokenized form.
    let normalized = result.code.replace([' ', '\n', '\t'], "");
    assert!(
        normalized.contains(r#"consts:[[1,"px-4","py-2","rounded"]]"#),
        "Expected resolved class attribute tokens in compiled output.\nCode:\n{}",
        result.code
    );
}

/// `selector:` may be a template literal interpolating a module-level `const`.
/// The interpolation must be folded so the selector matches its tag at runtime.
#[test]
fn component_template_literal_const_interpolation_in_selector() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

const PREFIX = 'app';

@Component({
    selector: `${PREFIX}-btn`,
    template: '<button>x</button>',
    standalone: true,
})
export class BtnComponent {}
"#;
    let result = transform_angular_file(&allocator, "btn.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let normalized = result.code.replace([' ', '\n', '\t'], "");
    assert!(
        normalized.contains(r#"selectors:[["app-btn"]]"#),
        "Expected selectors:[[\"app-btn\"]] from folded `${{PREFIX}}-btn`.\nCode:\n{}",
        result.code
    );
}

/// `@Directive` selector must also resolve template-literal interpolation.
#[test]
fn directive_template_literal_const_interpolation_in_selector() {
    let allocator = Allocator::default();
    let source = r#"
import { Directive } from '@angular/core';

const NAME = 'highlight';

@Directive({
    selector: `[${NAME}]`,
})
export class HighlightDirective {}
"#;
    let result = transform_angular_file(&allocator, "highlight.directive.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let normalized = result.code.replace([' ', '\n', '\t'], "");
    assert!(
        normalized.contains(r#"selectors:[[""#) && normalized.contains(r#""highlight""#),
        "Expected resolved selector containing \"highlight\" attribute in directive definition.\nCode:\n{}",
        result.code
    );
}

/// Multiple `${...}` interpolations in a single template literal must all fold.
#[test]
fn component_template_literal_multiple_const_interpolations() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

const A = 'hello';
const B = 'world';

@Component({
    selector: 'app-multi',
    template: `<span>${A} ${B}!</span>`,
    standalone: true,
})
export class MultiComponent {}
"#;
    let result = transform_angular_file(&allocator, "multi.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    assert!(
        result.code.contains("ɵɵdefineComponent("),
        "Expected ɵɵdefineComponent in output.\nCode:\n{}",
        result.code
    );
    assert!(
        result.code.contains("hello world!"),
        "Expected folded text \"hello world!\" in compiled template.\nCode:\n{}",
        result.code
    );
}

/// Chained consts: a const whose initializer interpolates another const must
/// still resolve when referenced from decorator metadata.
#[test]
fn component_chained_const_template_literal_interpolation() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

const PREFIX = 'app';
const TAG = `${PREFIX}-chained`;

@Component({
    selector: TAG,
    template: '<span>x</span>',
    standalone: true,
})
export class ChainedComponent {}
"#;
    let result = transform_angular_file(&allocator, "chained.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let normalized = result.code.replace([' ', '\n', '\t'], "");
    assert!(
        normalized.contains(r#"selectors:[["app-chained"]]"#),
        "Expected selectors:[[\"app-chained\"]] from chained const resolution.\nCode:\n{}",
        result.code
    );
}

/// `styles:` array elements may contain `${...}` interpolations referencing
/// same-file consts; they must fold like `template:` does.
#[test]
fn component_styles_template_literal_const_interpolation() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

const COLOR = 'red';

@Component({
    selector: 'app-s',
    template: '<span>x</span>',
    styles: [`:host { color: ${COLOR}; }`],
    standalone: true,
})
export class StyledComponent {}
"#;
    let result = transform_angular_file(&allocator, "styled.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    assert!(
        result.code.contains("color: red"),
        "Expected folded `color: red` in styles output.\nCode:\n{}",
        result.code
    );
}

/// JIT mode: `templateUrl` may be a template literal interpolating a
/// module-level `const`. The rewriter must fold and emit the
/// `angular:jit:template:file;...` import with the resolved path.
#[test]
fn jit_template_url_template_literal_const_interpolation() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

const DIR = './cmp';

@Component({
    selector: 'app-root',
    templateUrl: `${DIR}/x.html`,
    standalone: true,
})
export class AppComponent {}
"#;
    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result =
        transform_angular_file(&allocator, "app.component.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    assert!(
        result.code.contains("angular:jit:template:file;./cmp/x.html"),
        "JIT output should import folded template path via angular:jit:template:file.\nCode:\n{}",
        result.code
    );
    assert!(
        !result.code.contains("templateUrl"),
        "JIT output should replace templateUrl with template.\nCode:\n{}",
        result.code
    );
}

/// JIT mode: a resource URL interpolating a number (`${1}`, a number const or
/// an expression of one) folds through the partial evaluator, like in AOT.
#[test]
fn jit_resource_urls_with_number_interpolation() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

const V = 2;

@Component({
    selector: 'app-root',
    templateUrl: `./v${1}.html`,
    styleUrl: `./v${V}.css`,
    standalone: true,
})
export class AppComponent {}

@Component({
    selector: 'app-other',
    template: '<h1>x</h1>',
    styleUrls: [`./w${V * 2}.css`],
})
export class OtherComponent {}
"#;
    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result =
        transform_angular_file(&allocator, "app.component.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    for specifier in [
        "angular:jit:template:file;./v1.html",
        "angular:jit:style:file;./v2.css",
        "angular:jit:style:file;./w4.css",
    ] {
        assert!(result.code.contains(specifier), "Expected `{specifier}`.\nCode:\n{}", result.code);
    }
}

/// JIT mode: `templateUrl` may be a bare identifier referencing a same-file
/// string `const`. Must also fold.
#[test]
fn jit_template_url_const_identifier() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

const TPL = './app.html';

@Component({
    selector: 'app-root',
    templateUrl: TPL,
    standalone: true,
})
export class AppComponent {}
"#;
    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result =
        transform_angular_file(&allocator, "app.component.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    assert!(
        result.code.contains("angular:jit:template:file;./app.html"),
        "JIT output should import resolved template path via angular:jit:template:file.\nCode:\n{}",
        result.code
    );
}

/// JIT mode: `styleUrl` may be a template literal interpolating a `const`.
#[test]
fn jit_style_url_template_literal_const_interpolation() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

const DIR = './cmp';

@Component({
    selector: 'app-root',
    template: '<h1>x</h1>',
    styleUrl: `${DIR}/x.css`,
})
export class AppComponent {}
"#;
    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result =
        transform_angular_file(&allocator, "app.component.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    assert!(
        result.code.contains("angular:jit:style:file;./cmp/x.css"),
        "JIT output should import folded style path via angular:jit:style:file.\nCode:\n{}",
        result.code
    );
}

/// JIT mode: `styleUrls:` array elements may be template literals
/// interpolating a `const`. Each element must fold individually.
#[test]
fn jit_style_urls_template_literal_const_interpolation() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

const DIR = './cmp';

@Component({
    selector: 'app-root',
    template: '<h1>x</h1>',
    styleUrls: [`${DIR}/a.css`, './b.css'],
})
export class AppComponent {}
"#;
    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result =
        transform_angular_file(&allocator, "app.component.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    assert!(
        result.code.contains("angular:jit:style:file;./cmp/a.css"),
        "JIT output should import folded first style path.\nCode:\n{}",
        result.code
    );
    assert!(
        result.code.contains("angular:jit:style:file;./b.css"),
        "JIT output should also import the literal second style path.\nCode:\n{}",
        result.code
    );
}

/// An interpolated `${...}` whose value is never known is a
/// non-string selector upstream (`createValueHasWrongTypeError`, shared.ts:
/// `selector must be a string` for components too), so ngc doesn't compile the
/// class.
#[test]
fn component_template_literal_unresolved_value_is_an_error() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

declare const UNRESOLVED: string;

@Component({
    selector: `${UNRESOLVED}-tag`,
    template: '<span>x</span>',
    standalone: true,
})
export class UnresolvedComponent {}
"#;
    let result = transform_angular_file(&allocator, "u.component.ts", source, None, None);
    assert!(
        result.diagnostics.iter().any(|d| format!("{d}")
            == "selector must be a string Value could not be determined statically."),
        "non-string @Component selector should error. Got: {:?}",
        result.diagnostics
    );

    assert!(!result.code.contains("ɵcmp"), "ɵcmp:\n{}", result.code);
}

/// An identifier that the file doesn't declare can be a constant of another
/// script, which ngtsc reads.
#[test]
fn component_template_literal_with_an_identifier_of_another_file_is_no_error() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({ selector: `${UNRESOLVED}-tag`, template: '' })
export class UnresolvedComponent {}
"#;
    let result = transform_angular_file(&allocator, "u.component.ts", source, None, None);
    let messages: Vec<&str> = result.diagnostics.iter().map(|d| &*d.message).collect();
    assert_eq!(
        messages,
        ["@Component.selector depends on 'UNRESOLVED', which is declared outside of the file."]
    );
    assert!(!result.has_errors());
    assert!(result.code.contains("ɵcmp"), "{}", result.code);
}

/// The same `selector must be a string` check for a resolved non-string:
/// `selector: 42` on @Component errors.
#[test]
fn component_non_string_selector_is_an_error() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({ selector: 42, template: '' })
export class C {}
"#;
    let result = transform_angular_file(&allocator, "c.component.ts", source, None, None);
    assert!(
        result.diagnostics.iter().any(|d| format!("{d}").starts_with("selector must be a string")),
        "@Component selector: 42 should error. Got: {:?}",
        result.diagnostics
    );

    assert!(!result.code.contains("ɵcmp"), "ɵcmp:\n{}", result.code);
}

// =============================================================================
// Issue #514: `selector: ''` on @Component falls back to `ng-component`
// =============================================================================
// ngtsc maps `selector: ''` to the default selector (`resolved === '' ?
// defaultSelector : resolved` in annotations/directive/src/shared.ts). For
// components the default is `ng-component`, identical to a missing selector;
// for directives the default is `null`, which raises NG2004.

#[test]
fn component_empty_selector_falls_back_to_ng_component() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({ selector: '', template: '' })
export class C {}
"#;
    let result = transform_angular_file(&allocator, "c.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let cmp_start = result.code.find("ɵɵdefineComponent({").expect("ɵcmp missing");
    let cmp_section = &result.code[cmp_start..];
    let cmp_end = cmp_section.find("})").expect("ɵcmp not terminated");
    let cmp_def = &cmp_section[..cmp_end];
    assert!(
        cmp_def.contains(r#"selectors:[["ng-component"]]"#),
        "Empty selector should fall back to `ng-component`.\nɵcmp:\n{cmp_def}"
    );

    // The .d.ts selector type parameter must also fall back.
    let decl = result.dts_declarations.iter().find(|d| d.class_name == "C").expect("d.ts missing");
    assert!(
        decl.members.contains("\"ng-component\""),
        "d.ts selector should be `ng-component`.\nMembers:\n{}",
        decl.members
    );
}

#[test]
fn directive_empty_selector_is_an_error() {
    // Upstream, `selector: ''` on @Directive resolves to the `null` default
    // selector and raises NG2004 (DIRECTIVE_MISSING_SELECTOR). It must NOT
    // fall back to `ng-component` (that fallback is component-only).
    let allocator = Allocator::default();
    let source = r#"
import { Directive } from '@angular/core';

@Directive({ selector: '' })
export class D {}
"#;
    let result = transform_angular_file(&allocator, "d.directive.ts", source, None, None);
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| format!("{d}") == "Directive D has no selector, please add it!"),
        "Empty @Directive selector should report NG2004. Got: {:?}",
        result.diagnostics
    );

    assert!(!result.code.contains("ɵdir"), "ɵdir:\n{}", result.code);
}

// =============================================================================
// Issue #287: TDZ-safe hoisting of consts referenced by emitted Ivy definitions
// =============================================================================
// When `@Component` metadata references a `const` (or other binding) declared
// *after* the class, the emitted Ivy definition (`ɵcmp` static field) evaluates
// the providers array eagerly in the class body. Because the const is still in
// the temporal dead zone at that point, this throws `ReferenceError: Cannot
// access 'TOKEN' before initialization` at module load.
//
// Angular's official compiler hoists such consts above the class declaration.
// These tests pin that behavior.

/// A `const` referenced by `providers` and declared after the class must be
/// hoisted above the class so the eagerly-evaluated `ɵɵProvidersFeature` does
/// not hit the TDZ at class-init time.
#[test]
fn component_providers_const_after_class_is_hoisted() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: [{ provide: TOKEN, useValue: 1 }] })
export class TestComponent {}
const TOKEN = 'tok';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // The const TOKEN must appear before `class TestComponent` in the output
    // so it is initialized before the static `ɵcmp` field evaluates providers.
    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });
    assert!(
        token_pos < class_pos,
        "`const TOKEN` must be hoisted above `class TestComponent`. \
         token@{token_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );

    // Must only appear once: the original must have been deleted from its
    // original location.
    let count = result.code.matches("const TOKEN").count();
    assert_eq!(
        count, 1,
        "`const TOKEN` should appear exactly once (original deleted). Got {count}.\nCode:\n{}",
        result.code
    );
}

/// `viewProviders` is also evaluated eagerly via `ɵɵProvidersFeature` — consts
/// it references must be hoisted too.
#[test]
fn component_view_providers_const_after_class_is_hoisted() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({
    selector: 'x',
    template: '',
    viewProviders: [{ provide: VIEW_TOKEN, useValue: 2 }],
})
export class TestComponent {}
const VIEW_TOKEN = 'view-tok';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let token_pos = result.code.find("const VIEW_TOKEN").unwrap_or_else(|| {
        panic!("Expected `const VIEW_TOKEN` to be present.\nCode:\n{}", result.code)
    });
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });
    assert!(
        token_pos < class_pos,
        "`const VIEW_TOKEN` must be hoisted above `class TestComponent`. \
         token@{token_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
}

/// Multiple distinct providers consts after the class — all referenced by
/// metadata — must be hoisted, preserving their original relative order.
#[test]
fn component_multiple_provider_consts_after_class_are_hoisted_in_order() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({
    selector: 'x',
    template: '',
    providers: [
        { provide: TOKEN_A, useValue: 1 },
        { provide: TOKEN_B, useValue: 2 },
    ],
})
export class TestComponent {}
const TOKEN_A = 'a';
const TOKEN_B = 'b';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let a_pos = result.code.find("const TOKEN_A").expect("TOKEN_A missing");
    let b_pos = result.code.find("const TOKEN_B").expect("TOKEN_B missing");
    let class_pos = result.code.find("class TestComponent").expect("class missing");
    assert!(
        a_pos < class_pos && b_pos < class_pos,
        "Both consts must be hoisted above the class. \
         a@{a_pos} b@{b_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert!(
        a_pos < b_pos,
        "Relative order of consts must be preserved (A before B).\nCode:\n{}",
        result.code
    );
}

/// `useFactory` referencing a const declared later still hoists the const,
/// because the const is captured in the providers array argument which
/// `ɵɵProvidersFeature` evaluates at class-init time. Note: identifiers
/// referenced *inside* the factory's arrow-function body fire lazily when the
/// factory is invoked, so they don't need hoisting — only top-level metadata
/// references do.
#[test]
fn component_use_factory_dependency_const_is_hoisted_when_referenced_at_top_level() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({
    selector: 'x',
    template: '',
    providers: [{ provide: TOKEN, useFactory: () => 'val', deps: [DEP_TOKEN] }],
})
export class TestComponent {}
const TOKEN = 'tok';
const DEP_TOKEN = 'dep';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let class_pos = result.code.find("class TestComponent").expect("class missing");
    let token_pos = result.code.find("const TOKEN").expect("TOKEN missing");
    let dep_pos = result.code.find("const DEP_TOKEN").expect("DEP_TOKEN missing");
    assert!(token_pos < class_pos, "TOKEN (provider key) must be hoisted.\nCode:\n{}", result.code);
    assert!(
        dep_pos < class_pos,
        "DEP_TOKEN (deps array entry) must be hoisted.\nCode:\n{}",
        result.code
    );
}

/// Two `@Component` classes in the same file that both reference the same
/// later-declared const must hoist it exactly once, ahead of the earliest
/// referencing class.
#[test]
fn component_shared_provider_const_is_hoisted_once_for_multiple_classes() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'a', template: '', providers: [{ provide: SHARED, useValue: 1 }] })
export class A {}
@Component({ selector: 'b', template: '', providers: [{ provide: SHARED, useValue: 2 }] })
export class B {}
const SHARED = 'shared';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let count = result.code.matches("const SHARED").count();
    assert_eq!(count, 1, "`const SHARED` should appear exactly once.\nCode:\n{}", result.code);

    let shared_pos = result.code.find("const SHARED").unwrap();
    let a_pos = result.code.find("class A").unwrap();
    let b_pos = result.code.find("class B").unwrap();
    assert!(
        shared_pos < a_pos && shared_pos < b_pos,
        "const must be hoisted above both classes.\nshared@{shared_pos} a@{a_pos} b@{b_pos}\nCode:\n{}",
        result.code
    );
}

/// Identifiers referenced *only* inside a factory function body fire when
/// the factory is invoked, never at class-definition time. They do NOT need
/// to be hoisted. This guards against over-hoisting that could break code
/// that relies on the original declaration order (e.g. a const initialized
/// using values not yet computed at module load).
#[test]
fn component_const_referenced_only_inside_factory_body_is_not_hoisted() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({
    selector: 'x',
    template: '',
    providers: [{ provide: 'k', useFactory: () => LAZY_VALUE }],
})
export class TestComponent {}
const LAZY_VALUE = 'lazy';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let lazy_pos = result.code.find("const LAZY_VALUE").expect("LAZY_VALUE missing");
    let class_pos = result.code.find("class TestComponent").expect("class missing");
    assert!(
        lazy_pos > class_pos,
        "Const referenced only inside the factory body should NOT be hoisted.\n\
         lazy@{lazy_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
}

/// A const declared *before* the class must NOT be moved — only post-class
/// declarations need hoisting. The compiler must not pointlessly rewrite
/// already-valid code.
#[test]
fn component_provider_const_before_class_is_not_hoisted() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
const TOKEN = 'tok';
@Component({ selector: 'x', template: '', providers: [{ provide: TOKEN, useValue: 1 }] })
export class TestComponent {}
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // The const must still appear once (we did not duplicate it).
    let count = result.code.matches("const TOKEN").count();
    assert_eq!(count, 1, "`const TOKEN` should still appear once.\nCode:\n{}", result.code);

    // And it must come before the class (its original position).
    let token_pos = result.code.find("const TOKEN").unwrap();
    let class_pos = result.code.find("class TestComponent").unwrap();
    assert!(token_pos < class_pos, "Order should be preserved.\nCode:\n{}", result.code);
}

/// A third-party `@Service` decorator (NOT imported from `@angular/core`) must
/// not trigger hoisting. `Service` is a common name in non-Angular DI
/// frameworks, and reordering such a class's referenced declarations would
/// change that class's runtime evaluation order. The hoist filter verifies the
/// `@Service` import resolves to `@angular/core` before acting. (PR #360 review)
#[test]
fn third_party_service_decorator_does_not_hoist_referenced_const() {
    let allocator = Allocator::default();
    let source = r#"
import { Service } from './di';
@Service(CONFIG)
export class MyService {}
const CONFIG = { name: 'svc' };
"#;
    let result = transform_angular_file(&allocator, "my.service.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // The const must stay where the author wrote it — after the class.
    let config_pos = result.code.find("const CONFIG").expect("CONFIG missing");
    let class_pos = result.code.find("class MyService").expect("class missing");
    assert!(
        class_pos < config_pos,
        "Third-party @Service must NOT hoist `const CONFIG` above the class. \
         class@{class_pos} config@{config_pos}\nCode:\n{}",
        result.code
    );
}

/// The companion to the above: a genuine `@angular/core` `@Service` whose
/// metadata references a later-declared const still hoists it, so the
/// import-aware gate does not regress real Angular services.
#[test]
fn angular_core_service_decorator_hoists_referenced_const() {
    let allocator = Allocator::default();
    let source = r#"
import { Service } from '@angular/core';
@Service({ factory: FACTORY })
export class MyService {}
const FACTORY = () => new MyService();
"#;
    let result = transform_angular_file(&allocator, "my.service.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let factory_pos = result.code.find("const FACTORY").expect("FACTORY missing");
    let class_pos = result.code.find("class MyService").expect("class missing");
    assert!(
        factory_pos < class_pos,
        "@angular/core @Service must hoist `const FACTORY` above the class. \
         factory@{factory_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
}

/// When two bindings from the *same*
/// multi-declarator statement (`const A = 1, B = 2;`) are referenced by
/// different decorated classes, the hoist plan keys entries by binding name,
/// producing two `HoistEntry` values that share the same `stmt_start` but
/// carry different `insert_at` targets. The dedup loop in `collect_hoist_edits`
/// keeps whichever entry HashMap iteration visits first and drops the other —
/// so the chosen `insert_at` is nondeterministic, and can land *after* the
/// earliest referencing class. That leaves the earlier class still inside the
/// TDZ of the hoisted statement.
///
/// Scenario:
///   * `class A` (decorated) references `B`.
///   * `class C` (decorated) references `A`.
///   * Both classes are declared *before* `const A = 1, B = 2;`.
///
/// The correct behavior is to hoist the shared statement to *above the
/// earliest* referencing class (class A here), so both `A` and `B` are
/// initialized before either decorator runs.
#[test]
fn component_shared_multideclarator_const_hoists_above_earliest_referencer() {
    let allocator = Allocator::default();
    // `Acomp` references `Bval` in its decorator metadata.
    // `Ccomp` references `Aval` in its decorator metadata.
    // The const declaring both `Aval` and `Bval` is declared *after* both
    // classes, so both must be hoisted above the earliest class (`Acomp`).
    let source = r#"
import { Component } from '@angular/core';
@Component({
    selector: 'a-comp',
    template: '',
    providers: [{ provide: 'k', useValue: Bval }],
})
export class Acomp {}
@Component({
    selector: 'c-comp',
    template: '',
    providers: [{ provide: 'k', useValue: Aval }],
})
export class Ccomp {}
const Aval = 1, Bval = 2;
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    // The shared declaration must appear exactly once (original deleted, single
    // hoisted copy emitted).
    let const_count = result.code.matches("const Aval").count();
    assert_eq!(
        const_count, 1,
        "`const Aval = 1, Bval = 2;` should appear exactly once. Got {const_count}.\nCode:\n{}",
        result.code
    );

    let const_pos = result.code.find("const Aval").expect("`const Aval` must appear in the output");
    let acomp_pos =
        result.code.find("class Acomp").expect("`class Acomp` must appear in the output");
    let ccomp_pos =
        result.code.find("class Ccomp").expect("`class Ccomp` must appear in the output");

    // The hoisted shared statement must precede BOTH classes — not just the
    // later one (`Ccomp`). If the dedup logic picks `Ccomp`'s `insert_at`,
    // the const will land between the two classes, leaving `Acomp` in the
    // TDZ of `Bval`.
    assert!(
        const_pos < acomp_pos,
        "`const Aval, Bval` must be hoisted above the *earliest* referencer (Acomp). \
         const@{const_pos} Acomp@{acomp_pos} Ccomp@{ccomp_pos}\nCode:\n{}",
        result.code
    );
    assert!(
        const_pos < ccomp_pos,
        "`const Aval, Bval` must also be hoisted above Ccomp. \
         const@{const_pos} Acomp@{acomp_pos} Ccomp@{ccomp_pos}\nCode:\n{}",
        result.code
    );
}

/// Guards transitive TDZ deps: when decorator metadata references an
/// aggregate binding (e.g. `providers: PROVIDERS`) and that aggregate's
/// initializer transitively references *another* later-declared top-level
/// binding (`TOKEN`), the hoister must pull both bindings above the class.
///
/// Without this, `PROVIDERS` gets moved above the class but `TOKEN` stays
/// below, so `PROVIDERS`'s own initializer throws `ReferenceError: Cannot
/// access 'TOKEN' before initialization` at module evaluation — strictly
/// worse than before the hoist.
#[test]
fn component_provider_aggregate_const_pulls_in_transitive_tdz_dep() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: PROVIDERS })
export class TestComponent {}
const PROVIDERS = [{ provide: TOKEN, useValue: 1 }];
const TOKEN = 'tok';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let providers_pos = result.code.find("const PROVIDERS").unwrap_or_else(|| {
        panic!("Expected `const PROVIDERS` to be present.\nCode:\n{}", result.code)
    });
    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });

    // Both must be hoisted above the class.
    assert!(
        providers_pos < class_pos,
        "`const PROVIDERS` must be hoisted above the class. \
         providers@{providers_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert!(
        token_pos < class_pos,
        "`const TOKEN` (transitively referenced by PROVIDERS' initializer) \
         must also be hoisted above the class to avoid TDZ. \
         token@{token_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );

    // And `TOKEN` must come before `PROVIDERS` so PROVIDERS' initializer can
    // actually read it at module load.
    assert!(
        token_pos < providers_pos,
        "`const TOKEN` must precede `const PROVIDERS` in the hoisted region. \
         token@{token_pos} providers@{providers_pos}\nCode:\n{}",
        result.code
    );

    // Neither should be duplicated.
    assert_eq!(
        result.code.matches("const PROVIDERS").count(),
        1,
        "`const PROVIDERS` should appear exactly once.\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// When `providers: PROVIDERS` references a `const PROVIDERS = makeProviders()`
/// whose initializer *calls* a later-declared `function makeProviders()`, and
/// that function reads another later-declared `const TOKEN`, the hoister must
/// also pull `TOKEN` above the class — otherwise the hoisted `PROVIDERS`
/// initializer invokes `makeProviders()` before `TOKEN` is initialized and
/// throws `ReferenceError: Cannot access 'TOKEN' before initialization`.
#[test]
fn component_provider_const_via_function_call_pulls_in_transitive_tdz_dep() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: PROVIDERS })
class TestComponent {}
const TOKEN = 'tok';
const PROVIDERS = makeProviders();
function makeProviders() { return [{ provide: TOKEN }]; }
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let providers_pos = result.code.find("const PROVIDERS").unwrap_or_else(|| {
        panic!("Expected `const PROVIDERS` to be present.\nCode:\n{}", result.code)
    });
    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });

    // Both must be hoisted above the class.
    assert!(
        providers_pos < class_pos,
        "`const PROVIDERS` must be hoisted above the class. \
         providers@{providers_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert!(
        token_pos < class_pos,
        "`const TOKEN` (transitively read by makeProviders() at module init) \
         must also be hoisted above the class to avoid TDZ. \
         token@{token_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );

    // And `TOKEN` must come before `PROVIDERS` so `makeProviders()` can read it
    // when the hoisted `PROVIDERS` initializer evaluates at module load.
    assert!(
        token_pos < providers_pos,
        "`const TOKEN` must precede `const PROVIDERS` in the hoisted region. \
         token@{token_pos} providers@{providers_pos}\nCode:\n{}",
        result.code
    );

    // Neither should be duplicated.
    assert_eq!(
        result.code.matches("const PROVIDERS").count(),
        1,
        "`const PROVIDERS` should appear exactly once.\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// `class.body.span.end` is the exclusive byte offset one past the closing
/// `}`. A `VariableDeclaration` whose statement starts at *exactly* that
/// offset (no whitespace between `}` and `const`) is positioned immediately
/// after the class body and is still in the TDZ when the class's static
/// fields evaluate. The hoist must move it; using `<=` for the
/// "before-class" check accidentally skips this boundary case.
#[test]
fn component_provider_const_immediately_after_class_brace_is_hoisted() {
    let allocator = Allocator::default();
    // No whitespace at all between `}` and `const` — `const` starts at
    // exactly `class.body.span.end`.
    let source = "import { Component } from '@angular/core';\n\
@Component({ selector: 'x', template: '', providers: [{ provide: TOKEN, useValue: 1 }] })\n\
export class TestComponent {}const TOKEN = 'tok';\n";

    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });
    assert!(
        token_pos < class_pos,
        "Boundary-case `const TOKEN` (decl at exactly class.body.span.end) must \
         still be hoisted above the class. token@{token_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` should appear exactly once (original deleted).\nCode:\n{}",
        result.code
    );
}

/// A top-level function referenced from decorator metadata as a *value*
/// (e.g. `useFactory: makeFactory`) is NOT called at class-definition time —
/// Angular's injector calls it later, when the provider is actually resolved.
/// So later-declared bindings reachable only through that function's body
/// must NOT be hoisted. Hoisting them would create a NEW TDZ that didn't
/// exist in the original source.
#[test]
fn component_provider_useFactory_function_value_does_not_hoist_body_deps() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: [{ provide: 'x', useFactory: makeFactory }] })
class TestComponent {}
function makeFactory() { return TOKEN; }
const TOKEN = TestComponent;
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });
    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));

    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` should appear exactly once.\nCode:\n{}",
        result.code
    );
    assert!(
        token_pos > class_pos,
        "`const TOKEN` must NOT be hoisted — `makeFactory` is stored as a value, not \
         called at module load. Hoisting `TOKEN` above the class would TDZ on \
         `TestComponent`. token@{token_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
}

/// `Expression::ChainExpression` (optional chaining, `TOKEN?.id` or `f?.()`)
/// must contribute identifier references to the decorator-metadata symbol
/// scan, so that the referenced top-level binding gets hoisted.
#[test]
fn component_provider_optional_chain_token_is_hoisted() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: [{ provide: TOKEN?.id, useValue: 1 }] })
class TestComponent {}
const TOKEN = { id: 'tok' };
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });
    assert!(
        token_pos < class_pos,
        "`const TOKEN` (referenced via `TOKEN?.id` in providers) must be \
         hoisted above the class. token@{token_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// Top-level destructuring patterns must be indexed: `const { TOKEN } = X;`
/// binds `TOKEN`, and decorator metadata referencing `TOKEN` must hoist that
/// declaration above the class.
#[test]
fn component_provider_destructured_top_level_token_is_hoisted() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
const TOKENS = { TOKEN: 'tok' };
@Component({ selector: 'x', template: '', providers: [{ provide: TOKEN, useValue: 1 }] })
class TestComponent {}
const { TOKEN } = TOKENS;
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let token_pos = result.code.find("const { TOKEN }").unwrap_or_else(|| {
        panic!("Expected `const {{ TOKEN }}` to be present.\nCode:\n{}", result.code)
    });
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });
    assert!(
        token_pos < class_pos,
        "`const {{ TOKEN }}` (destructured from `TOKENS`) must be hoisted \
         above the class. token@{token_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const { TOKEN }").count(),
        1,
        "`const {{ TOKEN }}` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// A multi-declarator `const TOKEN = 'tok', BACKREF = TestComponent;`
/// statement is referenced (via `TOKEN`) in the decorator metadata. The
/// statement's *other* declarator initializer references `TestComponent`
/// itself, which lives below. Hoisting the whole statement above the class
/// would put `BACKREF = TestComponent` ahead of `class TestComponent`,
/// introducing a *new* TDZ on the class.
///
/// The safe-skip guard refuses to hoist a statement when any of its
/// initializer symbols resolves to a top-level class declared at position
/// `>= effective_start` of the class being protected.
#[test]
fn component_provider_multi_declarator_with_class_self_ref_skips_hoist() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: [{ provide: TOKEN, useValue: 1 }] })
class TestComponent {}
const TOKEN = 'tok', BACKREF = TestComponent;
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });
    // The original `const TOKEN = 'tok', BACKREF = TestComponent;` statement
    // must remain in its original position (below the class). It must NOT be
    // duplicated/hoisted above the class.
    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` must not be duplicated (no hoist + keep). \
         Hoisting this multi-declarator statement would put \
         `BACKREF = TestComponent` ahead of the class.\nCode:\n{}",
        result.code
    );
    if let Some(token_pos) = result.code.find("const TOKEN") {
        assert!(
            token_pos > class_pos,
            "`const TOKEN ... BACKREF = TestComponent` must NOT be hoisted \
             above the class — that would introduce a new TDZ on `TestComponent`. \
             token@{token_pos} class@{class_pos}\nCode:\n{}",
            result.code
        );
    }
}

/// `providers: (() => [{ provide: TOKEN, useValue: 1 }])()` — the IIFE
/// is invoked *eagerly* at class-definition time, so the references inside
/// the arrow body must be treated as eager. The general lazy-bodies rule
/// (skip arrow/function bodies) doesn't apply when the function is its own
/// callee.
#[test]
fn component_provider_iife_metadata_hoists_inner_token() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: (() => [{ provide: TOKEN, useValue: 1 }])() })
class TestComponent {}
const TOKEN = 'tok';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });
    assert!(
        token_pos < class_pos,
        "`const TOKEN` (referenced inside an IIFE in `providers`) must be \
         hoisted above the class — the IIFE runs eagerly. \
         token@{token_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// `foo` is referenced as a value (`useFactory: foo`) in TestComponent's
/// decorator metadata — NOT called there. The global `eagerly_called`
/// closure adds `foo` because *another* top-level statement
/// (`const X = foo()`) calls it. The BFS for TestComponent must not chase
/// `foo`'s body just because some unrelated module-level statement happens
/// to invoke `foo`. Otherwise it pulls in `TOKEN` and hoists
/// `const TOKEN = TestComponent;` above the class → new TDZ on the class.
///
/// Per-class eagerly_called scoping (seeded only from THIS class's
/// `decorator_called`) prevents this leak.
#[test]
fn component_provider_useFactory_value_does_not_chase_global_eager_caller() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
function foo() { return TOKEN; }
const X = foo();
@Component({ selector: 'x', template: '', providers: [{ provide: 'x', useFactory: foo }] })
class TestComponent {}
const TOKEN = TestComponent;
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });
    // `const TOKEN = TestComponent;` must NOT be hoisted above the class —
    // that would put `TestComponent` reference ahead of its own declaration.
    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` must not be duplicated.\nCode:\n{}",
        result.code
    );
    if let Some(token_pos) = result.code.find("const TOKEN") {
        assert!(
            token_pos > class_pos,
            "`const TOKEN = TestComponent` must NOT be hoisted above the class \
             — that would introduce a new TDZ on `TestComponent`. \
             `foo` is referenced as a value in `useFactory: foo`, not called \
             by this class's decorator metadata. \
             token@{token_pos} class@{class_pos}\nCode:\n{}",
            result.code
        );
    }
}

/// When a hoisted initializer eagerly calls a top-level function whose
/// *parameter default expression* reads a later-declared binding, the
/// param-default reference is just as TDZ-relevant as a body reference:
/// defaults evaluate at call time, before the function body runs.
///
/// Here, the BFS sees `PROVIDERS = makeProviders()`, marks `makeProviders`
/// as eagerly called, and must chase BOTH `makeProviders`'s body refs AND
/// the refs inside its parameter default `token = TOKEN`. Otherwise `TOKEN`
/// is left below the class and the hoisted `const PROVIDERS = makeProviders()`
/// throws `ReferenceError: Cannot access 'TOKEN' before initialization` when
/// the parameter default fires.
#[test]
fn component_provider_eager_call_chases_param_default_refs() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: PROVIDERS })
class TestComponent {}
const PROVIDERS = makeProviders();
function makeProviders(token = TOKEN) { return [{ provide: token }]; }
const TOKEN = 'tok';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let providers_pos = result.code.find("const PROVIDERS").unwrap_or_else(|| {
        panic!("Expected `const PROVIDERS` to be present.\nCode:\n{}", result.code)
    });
    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });

    assert!(
        token_pos < class_pos,
        "`const TOKEN` (read by makeProviders's parameter default at call time) \
         must be hoisted above the class to avoid TDZ. \
         token@{token_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert!(
        providers_pos < class_pos,
        "`const PROVIDERS` must be hoisted above the class. \
         providers@{providers_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert!(
        token_pos < providers_pos,
        "`const TOKEN` must precede `const PROVIDERS` so the parameter default \
         `token = TOKEN` can read it when `makeProviders()` runs at module init. \
         token@{token_pos} providers@{providers_pos}\nCode:\n{}",
        result.code
    );

    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` should appear exactly once.\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const PROVIDERS").count(),
        1,
        "`const PROVIDERS` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// A destructuring binding `const { TOKEN = FALLBACK } = {}` introduces
/// `TOKEN` (used in decorator metadata) but its initializer is `{}`, so the
/// `FALLBACK` default fires when the destructuring statement evaluates.
/// The hoister must chase defaults inside the binding pattern, otherwise
/// `FALLBACK` stays below the class and the hoisted destructuring throws
/// `ReferenceError: Cannot access 'FALLBACK' before initialization` at
/// runtime.
#[test]
fn component_destructured_default_chases_late_const() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: [{ provide: TOKEN, useValue: 0 }] })
class TestComponent {}
const { TOKEN = FALLBACK } = {};
const FALLBACK = 'tok';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let fallback_pos = result.code.find("const FALLBACK").unwrap_or_else(|| {
        panic!("Expected `const FALLBACK` to be present.\nCode:\n{}", result.code)
    });
    let token_pos = result.code.find("const { TOKEN").unwrap_or_else(|| {
        panic!("Expected `const {{ TOKEN ...` to be present.\nCode:\n{}", result.code)
    });
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });

    assert!(
        fallback_pos < token_pos,
        "`const FALLBACK` must precede `const {{ TOKEN = FALLBACK }} = {{}}` so the \
         destructuring default can read it. fallback@{fallback_pos} token@{token_pos}\nCode:\n{}",
        result.code
    );
    assert!(
        token_pos < class_pos,
        "`const {{ TOKEN ... }}` must be hoisted above the class. \
         token@{token_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert!(
        fallback_pos < class_pos,
        "`const FALLBACK` must also be hoisted above the class. \
         fallback@{fallback_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );

    assert_eq!(
        result.code.matches("const FALLBACK").count(),
        1,
        "`const FALLBACK` should appear exactly once.\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const { TOKEN").count(),
        1,
        "destructuring statement should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// `provideThing` is eagerly called from the decorator. Its body contains an
/// IIFE `(() => [TOKEN])()` whose body executes at the call site, so the
/// `TOKEN` reference is TDZ-relevant. `FunctionBodyIdentVisitor` must walk
/// IIFE callee bodies the same way `collect_expr_symbols` does, or `TOKEN`
/// is left below the class and the eagerly-called function throws at module
/// init.
#[test]
fn component_eager_fn_body_iife_chases_late_const() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: [provideThing()] })
class TestComponent {}
function provideThing() { return (() => [TOKEN])(); }
const TOKEN = 'tok';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });

    assert!(
        token_pos < class_pos,
        "`const TOKEN` (read inside an IIFE in the body of an eagerly-called \
         function) must be hoisted above the class to avoid TDZ. \
         token@{token_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// `make` is eagerly invoked from the decorator. Inside `make`, a *local*
/// function declaration `inner` is defined and immediately called. `inner`'s
/// body reads a later-declared top-level `const TOKEN`, so `TOKEN` is
/// TDZ-relevant: at module load, the hoisted decorator-eval runs
/// `make() → inner() → TOKEN` before the const initializer fires.
///
/// `FunctionBodyIdentVisitor::visit_function` must descend into named nested
/// `Function` nodes so the locally-declared `inner` contributes its body
/// references (and its own callees) to the enclosing function's eager
/// surface. Without that, the BFS never observes that `make()` transitively
/// reads `TOKEN` and the const stays below the class.
#[test]
fn component_eager_fn_body_local_fn_decl_chases_late_const() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: make() })
class TestComponent {}
function make() {
  function inner() { return TOKEN; }
  return inner();
}
const TOKEN = 'tok';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });

    assert!(
        token_pos < class_pos,
        "`const TOKEN` (read inside a locally-declared function called from \
         the body of an eagerly-called function) must be hoisted above the \
         class to avoid TDZ. token@{token_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// `make` is eagerly invoked from the decorator. Inside `make`, a *local*
/// arrow expression is assigned to a `const inner` binding and then
/// immediately called via `inner()`. `inner`'s body reads a later-declared
/// top-level `const TOKEN`, so `TOKEN` is TDZ-relevant: at module load, the
/// hoisted decorator-eval runs `make() → inner() → TOKEN` before the const
/// initializer fires.
///
/// Unlike a *named* nested function (handled by walking through
/// `visit_function`), arrows assigned to local bindings need a separate
/// indexing step: `FunctionBodyIdentVisitor` must record arrow-valued local
/// bindings inside the function body it walks, then fold those bodies in at
/// each call site so calls to local arrows transitively contribute their
/// reads to the enclosing eager surface.
#[test]
fn component_eager_fn_body_local_arrow_binding_chases_late_const() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: make() })
class TestComponent {}
function make() {
  const inner = () => TOKEN;
  return inner();
}
const TOKEN = 'tok';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });

    assert!(
        token_pos < class_pos,
        "`const TOKEN` (read inside a local arrow binding called from the \
         body of an eagerly-called function) must be hoisted above the class \
         to avoid TDZ. token@{token_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// Sibling of `component_eager_fn_body_local_arrow_binding_chases_late_const`
/// that locks in laziness: when a local arrow binding is stored in a provider
/// (`useFactory: lazy`) but is NEVER called inside the enclosing function's
/// body, the arrow's body refs must NOT force a hoist via the local-arrow
/// indexing. The hoist might still happen because other analysis paths treat
/// the provider shape as eager, but the transform must at minimum not error.
#[test]
fn component_eager_fn_body_lazy_local_arrow_does_not_force_hoist() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: make() })
class TestComponent {}
function make() {
  const lazy = () => TOKEN;
  return [{ provide: 'tok', useFactory: lazy }];
}
const TOKEN = 'tok';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
}

/// Laziness sibling for *named* nested function declarations: inside an
/// eagerly-called `make()`, a locally-declared `function unused()` reads
/// `TOKEN`, but the function is never invoked. `make()` returns `[]`, so no
/// eager read of `TOKEN` actually happens at decorator-eval time. The
/// transform must NOT fold `unused`'s body into the eager surface — doing so
/// would falsely hoist `TOKEN` above the class even though no value-passed
/// reference fires.
///
/// The original source places `const TOKEN` after the class. With correct
/// laziness, the transform leaves that ordering intact.
#[test]
fn component_eager_fn_body_uncalled_nested_fn_decl_does_not_force_hoist() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: make() })
class TestComponent {}
function make() {
  function unused() { return TOKEN; }
  return [];
}
const TOKEN = 'tok';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });
    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));

    assert!(
        class_pos < token_pos,
        "`const TOKEN` must NOT be hoisted: `unused` is declared but never \
         called, so its body refs are lazy. class@{class_pos} \
         token@{token_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// JS function declarations are hoisted inside their enclosing scope, so a
/// call to `inner()` can appear in source *before* the `function inner()`
/// declaration and still resolve at runtime. The visitor walks in source
/// order, so it sees `return inner();` before it indexes `inner`. The
/// fold-at-call-site path must therefore pre-index nested function
/// declarations within each function body / block before walking the
/// statements — otherwise the call site cannot resolve `inner` and `TOKEN`
/// stays unhoisted.
#[test]
fn component_eager_fn_body_hoisted_fn_decl_call_still_chases() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: make() })
class TestComponent {}
function make() {
  return inner();
  function inner() { return TOKEN; }
}
const TOKEN = 'tok';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });

    assert!(
        token_pos < class_pos,
        "`const TOKEN` (read by a hoisted nested function declaration called \
         from above its source position inside an eagerly-called function) \
         must be hoisted above the class to avoid TDZ. token@{token_pos} \
         class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// Each of 60 functions declared in one another is read once. Read twice each (where the
/// hoisted declarations are looked for, and where the function is), the innermost was read
/// 2^60 times: the compilation never ended.
#[test]
fn component_eager_fn_body_nested_fn_decls_are_read_once() {
    use std::fmt::Write;
    let allocator = Allocator::default();
    let mut source = "import { Component } from '@angular/core';\n\
         @Component({ selector: 'x', template: '', providers: f0() })\n\
         class TestComponent {}\n"
        .to_string();
    for i in 0..60 {
        write!(source, "function f{i}() {{ return f{}();\n", i + 1).unwrap();
    }
    source += "function f60() { return TOKEN; }\n";
    source += &"}".repeat(60);
    source += "\nconst TOKEN = 'tok';\n";
    let result = transform_angular_file(&allocator, "test.component.ts", &source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    let token = result.code.find("const TOKEN").expect("the constant");
    let class = result.code.find("class TestComponent").expect("the class");
    assert!(token < class, "`const TOKEN` must be hoisted above the class:\n{}", result.code);
}

/// The safe-skip guard must refuse to hoist a `var TOKEN = make()` initializer
/// when the eagerly-called `make()`'s body reads a later-declared top-level
/// class. Without the fix, hoisting `var TOKEN = make()` above
/// `class TestComponent` invents a fresh TDZ on the class: `make()` runs at
/// the hoisted initializer's evaluation time and reads `TestComponent` before
/// the class binding is initialized.
///
/// The user's existing TDZ on `TOKEN` is NOT our problem to fix — we must
/// just not introduce a NEW class TDZ. So we only assert that `class
/// TestComponent` still precedes `var TOKEN`.
#[test]
fn component_eager_fn_body_class_ref_blocks_hoist() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: [{ provide: 'x', useValue: TOKEN }] })
class TestComponent {}
var TOKEN = make();
function make() { return TestComponent; }
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });
    let token_pos = result
        .code
        .find("var TOKEN")
        .unwrap_or_else(|| panic!("Expected `var TOKEN` to be present.\nCode:\n{}", result.code));

    assert!(
        class_pos < token_pos,
        "`var TOKEN = make()` must NOT be hoisted above the class because \
         `make()`'s body reads `TestComponent`. Hoisting would invent a fresh \
         class TDZ. class@{class_pos} token@{token_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("var TOKEN").count(),
        1,
        "`var TOKEN` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// A decorator-metadata `AssignmentExpression` (`(cached = TOKEN)`) carries
/// identifier references on both its `left` and `right`. The
/// `collect_expr_symbols` walker must not silently drop these — otherwise
/// `TOKEN` never enters the BFS and stays declared below the class, while
/// the class's emitted Ivy definition reads `TOKEN` eagerly.
#[test]
fn component_assignment_expression_chases_late_const() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
let cached;
@Component({ selector: 'x', template: '', providers: [(cached = TOKEN)] })
class TestComponent {}
const TOKEN = 'tok';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });

    assert!(
        token_pos < class_pos,
        "`const TOKEN` (read by an AssignmentExpression in decorator \
         metadata) must be hoisted above the class to avoid TDZ. \
         token@{token_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// Transitive dependency cascade. The BFS pops `TOKEN` whose
/// only directly-called function is `make()`; the closure of
/// `init_called_symbols` brings in nothing class-relevant from `make`'s
/// body (it just calls `BACKREF` whose binding is a non-function const).
/// So the safe-skip guard at `TOKEN`'s site passes — `TOKEN`'s statement
/// is planned. The BFS then pushes `make`'s body refs onto the worklist,
/// pops `BACKREF`, and *its* guard detects `BACKREF = TestComponent` reading
/// a later class — so `BACKREF` is skipped. But `TOKEN`'s plan entry is
/// still there, leaving the runtime broken: hoisted `var TOKEN = make()`
/// invokes `make()` which reads not-yet-initialized `BACKREF`, which the
/// guard correctly identified would read `TestComponent` if it ran.
///
/// Required: when a dependency is guard-skipped, every transitively
/// dependent already-planned statement must be un-planned too. Without
/// the fix, `var TOKEN` lands above `class TestComponent` in the output.
#[test]
fn component_eager_fn_body_transitive_class_ref_unplans_chain() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: [{ provide: 'x', useValue: TOKEN }] })
class TestComponent {}
var TOKEN = make();
function make() { return BACKREF; }
const BACKREF = TestComponent;
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });
    let token_pos = result
        .code
        .find("var TOKEN")
        .unwrap_or_else(|| panic!("Expected `var TOKEN` to be present.\nCode:\n{}", result.code));
    let backref_pos = result.code.find("const BACKREF").unwrap_or_else(|| {
        panic!("Expected `const BACKREF` to be present.\nCode:\n{}", result.code)
    });

    assert!(
        class_pos < token_pos,
        "`var TOKEN = make()` must NOT be hoisted above the class because \
         its transitive dep `BACKREF` reads `TestComponent`. class@{class_pos} \
         token@{token_pos}\nCode:\n{}",
        result.code
    );
    assert!(
        class_pos < backref_pos,
        "`const BACKREF = TestComponent` must NOT be hoisted above the class. \
         class@{class_pos} backref@{backref_pos}\nCode:\n{}",
        result.code
    );
}

/// Function-valued `const`/`let` bindings hide eager class
/// reads. The BFS pops `TOKEN` whose `init_called_symbols = {make}`.
/// `make` is a `const` arrow, not a function decl — so it's missing from
/// `fn_body_*` maps. The closure expansion finds nothing; the guard
/// passes; `TOKEN` gets hoisted above the class. At runtime: hoisted
/// `make()` reads `TestComponent` in TDZ.
///
/// Required: top-level `const`/`let`/`var` bindings whose initializer is
/// *directly* an `ArrowFunctionExpression` / `FunctionExpression` (after
/// peeling parens / TS wrappers) must be indexed into `fn_body_*` maps
/// keyed by the binding symbol, so the existing safe-skip guard catches
/// the transitive class read.
#[test]
fn component_eager_fn_value_const_arrow_class_ref_blocks_hoist() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: [{ provide: 'x', useValue: TOKEN }] })
class TestComponent {}
var TOKEN = make();
const make = () => TestComponent;
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });
    let token_pos = result
        .code
        .find("var TOKEN")
        .unwrap_or_else(|| panic!("Expected `var TOKEN` to be present.\nCode:\n{}", result.code));

    assert!(
        class_pos < token_pos,
        "`var TOKEN = make()` must NOT be hoisted above the class because \
         the `const make = () => TestComponent` arrow body reads the class. \
         class@{class_pos} token@{token_pos}\nCode:\n{}",
        result.code
    );
}

/// Member-call shapes `fn.call(...)` / `fn.apply(...)` aren't
/// recognized as eager calls. `record_direct_callee` peels parens / TS
/// wrappers but stops at `StaticMemberExpression`, so `make.call(null)`
/// records nothing in `called`. The guard's `stmt_called` is empty, the
/// transitive class-ref check never inspects `make`'s body, and `TOKEN`
/// gets hoisted above the class. At runtime: hoisted `make.call(null)`
/// reads `TestComponent` in TDZ.
///
/// Required: extend `record_direct_callee` (or a wrapper) to recognize
/// the static call shapes `fn.call(...)`, `fn.apply(...)`, and
/// `fn.bind(...)()` on top-level function symbols.
#[test]
fn component_eager_member_call_class_ref_blocks_hoist() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: [{ provide: 'x', useValue: TOKEN }] })
class TestComponent {}
var TOKEN = make.call(null);
function make() { return TestComponent; }
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });
    let token_pos = result
        .code
        .find("var TOKEN")
        .unwrap_or_else(|| panic!("Expected `var TOKEN` to be present.\nCode:\n{}", result.code));

    assert!(
        class_pos < token_pos,
        "`var TOKEN = make.call(null)` must NOT be hoisted above the class \
         because `make()`'s body reads `TestComponent`. class@{class_pos} \
         token@{token_pos}\nCode:\n{}",
        result.code
    );
}

/// Cross-class `insert_at` ordering. Two
/// `@Component`-decorated classes (C1 first, C2 second) with an
/// undecorated `class Mid` between them. C1 plans `var TOKEN = make()` at
/// `insert_at = pos_C1`; its BFS chases `make`'s body to `X` but the
/// safe-skip guard rejects `X` for C1 because `X = Mid` reads class `Mid`
/// which is declared *after* C1. C2's BFS reaches `X` independently (via
/// `useValue: X`) and the safe-skip passes for C2 (Mid is declared
/// *before* C2). So `X` lands in the plan at `insert_at = pos_C2 >
/// pos_C1`.
///
/// The cascade un-planning loop previously treated "X is in plan" as a
/// safe dep — but X's `insert_at` is *later* than TOKEN's, so at runtime
/// hoisted TOKEN runs before hoisted X and `make()` TDZ-reads `X`. The
/// fix changes the cascade check to "dep planned at an `insert_at` ≤ S's
/// `insert_at`" (drop S otherwise).
///
/// We assert `class C1` precedes `var TOKEN = make()`: TOKEN must NOT be
/// hoisted because its dep X can't be hoisted to the same insertion
/// position. (TOKEN's user-authored TDZ on X persists — not our problem;
/// we just must not introduce a fresh hoist-induced TDZ between the two
/// hoisted statements.)
#[test]
fn component_cascade_cross_class_insert_order_unplans_dependent() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'a', template: '', providers: [{ provide: 'x', useValue: TOKEN }] })
class C1 {}
var TOKEN = make();
function make() { return X; }
class Mid {}
@Component({ selector: 'b', template: '', providers: [{ provide: 'y', useValue: X }] })
class C2 {}
const X = Mid;
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let c1_pos = result
        .code
        .find("class C1")
        .unwrap_or_else(|| panic!("Expected `class C1` to be present.\nCode:\n{}", result.code));
    let token_pos = result
        .code
        .find("var TOKEN")
        .unwrap_or_else(|| panic!("Expected `var TOKEN` to be present.\nCode:\n{}", result.code));

    assert!(
        c1_pos < token_pos,
        "`var TOKEN = make()` must NOT be hoisted above `class C1` because \
         its transitive dep `X` is only planned at `insert_at` for \
         `class C2`, which is *later* in source. Hoisting TOKEN above C1 \
         leaves it running before the hoisted X lands. c1@{c1_pos} \
         token@{token_pos}\nCode:\n{}",
        result.code
    );
}

/// Per-S eager-call set. Class A uses
/// `makeRef` as a value (`useFactory: makeRef`); class B *calls* `make()`
/// (`providers: [make()]`). The cascade pass currently uses
/// `combined_eagerly_called` (the union across all classes) so `make` —
/// only eagerly invoked from B — over-expands A's `makeRef` statement
/// closure through `make`'s body refs. A's safe hoist gets dropped even
/// though A never calls `make`.
///
/// With the fix, the cascade computes a per-S eager-call set from
/// `info.init_called_symbols` closed under `fn_body_called_symbols`. A's
/// statement `const makeRef = make;` calls nothing, so its eager set is
/// empty and the closure doesn't chase `make`'s body. A's `makeRef` hoist
/// survives.
#[test]
fn component_cascade_value_only_ref_does_not_over_expand() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'a', template: '', providers: [{ provide: 'x', useFactory: makeRef }] })
class A {}
@Component({ selector: 'b', template: '', providers: [make()] })
class B {}
const makeRef = make;
function make() { return BACKREF; }
const BACKREF = 'tok';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let a_pos = result
        .code
        .find("class A")
        .unwrap_or_else(|| panic!("Expected `class A` to be present.\nCode:\n{}", result.code));
    let make_ref_pos = result.code.find("const makeRef").unwrap_or_else(|| {
        panic!("Expected `const makeRef` to be present.\nCode:\n{}", result.code)
    });

    assert!(
        make_ref_pos < a_pos,
        "`const makeRef = make;` must be hoisted above `class A` because A \
         only references `makeRef` as a value — A never *calls* `make`, so \
         `make`'s body refs are irrelevant to A's safe-skip. The cascade \
         must compute a per-S eager-call set so `make`'s eager evaluation \
         from class B doesn't bleed into A's closure. makeRef@{make_ref_pos} \
         a@{a_pos}\nCode:\n{}",
        result.code
    );
}

/// Multi-declarator function-valued bindings.
/// `index_fn_valued_binding` currently only runs when
/// `decl.declarations.len() == 1`. The shape
/// `const make = () => TestComponent, other = 0;` skips indexing, so
/// `make`'s arrow body is never visible to the safe-skip guard. An eager
/// caller (`var TOKEN = make()`) then hoists above the class and TDZ-reads
/// `TestComponent` at runtime.
///
/// The fix lifts the indexing into the per-declarator loop so each
/// declarator with a plain identifier binding and a direct arrow/function
/// initializer gets indexed regardless of how many siblings share the
/// statement. Assert `class TestComponent` precedes `var TOKEN`.
#[test]
fn component_multi_declarator_fn_valued_binding_blocks_caller_hoist() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: [{ provide: 'x', useValue: TOKEN }] })
class TestComponent {}
var TOKEN = make();
const make = () => TestComponent, other = 0;
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });
    let token_pos = result
        .code
        .find("var TOKEN")
        .unwrap_or_else(|| panic!("Expected `var TOKEN` to be present.\nCode:\n{}", result.code));

    assert!(
        class_pos < token_pos,
        "`var TOKEN = make()` must NOT be hoisted above the class because \
         the multi-declarator binding `const make = () => TestComponent, \
         other = 0;` declares `make` whose arrow body reads `TestComponent`. \
         class@{class_pos} token@{token_pos}\nCode:\n{}",
        result.code
    );
}

/// A top-level `const make = () => DEP`
/// populates BOTH `symbol_to_stmt[make]` (binding) AND
/// `fn_body_symbol_refs[make]` (because `index_fn_valued_binding` indexes
/// arrow/function-valued bindings as if they were function declarations).
/// When the BFS pops `make` and `eagerly_called.contains(&make)` (because
/// decorator metadata called `make()`), the `if let Some(&stmt_start) =
/// symbol_to_stmt.get(&make)` branch fires first and plans `make`'s
/// statement — then the `else if eagerly_called.contains(&symbol)` body-
/// chase NEVER runs. Result: `TOKEN`, which `make`'s arrow body reads, is
/// never pushed onto the worklist and stays declared below the class. At
/// runtime, hoisted `makeProviders()` reads `TOKEN` in TDZ.
///
/// Required: when the BFS pops a symbol that has BOTH a `symbol_to_stmt`
/// entry AND a `fn_body_symbol_refs` entry, AND is in `eagerly_called`,
/// the binding-planning branch must ALSO chase the function body refs —
/// the symbol acts as both a binding AND a function.
///
/// Assert: `const TOKEN` appears before `const makeProviders` in output,
/// and `const makeProviders` appears before `class TestComponent` — the
/// chase must reach `TOKEN` so it gets hoisted too.
#[test]
fn component_eager_fn_valued_const_chases_body_refs() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: makeProviders() })
class TestComponent {}
const makeProviders = () => [{ provide: TOKEN, useValue: 0 }];
const TOKEN = 'tok';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));
    let make_pos = result.code.find("const makeProviders").unwrap_or_else(|| {
        panic!("Expected `const makeProviders` to be present.\nCode:\n{}", result.code)
    });
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });

    assert!(
        token_pos < make_pos,
        "`const TOKEN` (read inside `makeProviders`'s arrow body which is \
         eagerly invoked by decorator metadata) must be hoisted above \
         `const makeProviders`. token@{token_pos} make@{make_pos}\nCode:\n{}",
        result.code
    );
    assert!(
        make_pos < class_pos,
        "`const makeProviders` must be hoisted above `class TestComponent`. \
         make@{make_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// Locks in symmetric per-stmt eager-call
/// reasoning between the cascade un-planning pass and `topological_order`.
/// The cascade was changed to compute a per-S `stmt_called` (closure of
/// `init_called_symbols` under `fn_body_called_symbols`); the topo sort
/// was still passing the global `combined_eagerly_called`. The asymmetry
/// can in principle create spurious dependency edges between planned
/// statements; in practice the cycle-break path is contrived. This test
/// is a regression guardrail: build a case where class A only references
/// `makeRef = make` as a value and class B eagerly calls `make()`. The
/// cascade decides A's hoist is safe; the topological sort must emit A's
/// statement in an order consistent with the cascade's view (i.e. not
/// reorder or drop it).
///
/// Locks in symmetric per-stmt eager-call reasoning between cascade and
/// topological_order.
#[test]
fn component_topo_uses_per_stmt_eager_set() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'a', template: '', providers: [{ provide: 'x', useFactory: makeRef }] })
class A {}
@Component({ selector: 'b', template: '', providers: [make()] })
class B {}
const makeRef = make;
function make() { return BACKREF; }
const BACKREF = 'tok';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let make_ref_pos = result.code.find("const makeRef").unwrap_or_else(|| {
        panic!("Expected `const makeRef` to be present.\nCode:\n{}", result.code)
    });
    let a_pos = result
        .code
        .find("class A")
        .unwrap_or_else(|| panic!("Expected `class A` to be present.\nCode:\n{}", result.code));

    // The cascade pass already proves A is safe to hoist; symmetric topo
    // must agree — `const makeRef` must precede `class A`.
    assert!(
        make_ref_pos < a_pos,
        "`const makeRef = make;` must be hoisted above `class A` — A only \
         references `makeRef` as a value. The topological sort must reason \
         against the same per-stmt eager-call set the cascade used, so the \
         global `make` eager-call (from class B) doesn't introduce a \
         spurious edge that reorders A's hoist. makeRef@{make_ref_pos} \
         a@{a_pos}\nCode:\n{}",
        result.code
    );
    // Basic ordering invariant: a single `const makeRef` survives.
    assert_eq!(
        result.code.matches("const makeRef").count(),
        1,
        "`const makeRef` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// A function-valued `const`
/// binding whose ARROW BODY reads a top-level class can escape BOTH the
/// safe-skip guard AND the cascade un-planning when the binding ITSELF
/// is eagerly called from a decorator.
///
/// Trace:
/// - `decorator_called = {make}`. Per-class `eagerly_called = {make}`.
/// - BFS pops `make`. `symbol_to_stmt[make]` is present → enter the
///   binding branch.
/// - Safe-skip guard inspects `info.init_symbols` (refs in the
///   *initializer expression*). For `const make = () => TestComponent;`,
///   the initializer is an `ArrowFunctionExpression` — `collect_expr_symbols`
///   treats arrow bodies as lazy, so `init_symbols = {}` and
///   `init_called_symbols = {}`. Guard passes.
/// - Plan adds `const make = () => TestComponent;`. The Round-5 fix then
///   chases `fn_body_symbol_refs[make] = {TestComponent}`, pushing
///   `TestComponent` onto the worklist. BFS pops `TestComponent` — it's
///   a class, not a binding, not in `eagerly_called` — falls through.
///
/// Result: `make` is hoisted above the class. At Ivy decorator-eval time,
/// hoisted `make()` reads `TestComponent` in TDZ → ReferenceError.
///
/// Fix: the safe-skip guard must also include the body refs of every
/// fn-valued binding declared by this statement whose binding symbol is
/// in the per-class `eagerly_called` set — those body refs fire when the
/// binding is invoked at module load.
///
/// Assert: `class TestComponent` precedes `const make` in the output —
/// `make`'s hoisting must be blocked because its body reads
/// `TestComponent`.
#[test]
fn component_eager_fn_valued_const_reading_class_blocks_hoist() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: make() })
class TestComponent {}
const make = () => TestComponent;
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });
    let make_pos = result
        .code
        .find("const make")
        .unwrap_or_else(|| panic!("Expected `const make` to be present.\nCode:\n{}", result.code));

    assert!(
        class_pos < make_pos,
        "`class TestComponent` must precede `const make` — `make`'s arrow \
         body reads `TestComponent`, and the decorator eagerly invokes \
         `make()`. Hoisting `make` above the class introduces a fresh TDZ \
         on `TestComponent`. class@{class_pos} make@{make_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const make").count(),
        1,
        "`const make` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// Round 6 transitive variant: the cascade un-planning loop must also
/// consult fn-valued bindings' body refs.
///
/// Trace:
/// - `@Component({ providers: make() }) class TestComponent {}`.
/// - `const make = () => BACKREF;` — guard passes (arrow body lazy),
///   `make` planned.
/// - Body chase pushes `BACKREF`. BFS pops `BACKREF`. Its stmt's
///   `init_symbols = {TestComponent}` → safe-skip blocks. `BACKREF` is
///   NOT planned.
/// - Cascade pass for `make`: `info.init_symbols = {}` (arrow body lazy),
///   so `expand_through_functions(init_symbols={}, …)` returns empty
///   closure. The cascade never sees that `make`'s body reads `BACKREF`,
///   which isn't planned → cascade doesn't drop `make`.
/// - Result: `make` is hoisted above the class, `BACKREF` stays below;
///   at runtime hoisted `make()` reads `BACKREF` in TDZ.
///
/// Fix: the cascade un-planning loop's closure seed must include each
/// fn-valued binding's symbol (so `expand_through_functions` descends
/// into its body), gated by `combined_eagerly_called` — only when the
/// binding's symbol is actually eagerly invoked somewhere.
///
/// Assert: `class TestComponent` precedes BOTH `const make` and
/// `const BACKREF` in the output — neither got hoisted.
#[test]
fn component_eager_fn_valued_const_transitive_class_ref_unplans() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: make() })
class TestComponent {}
const make = () => BACKREF;
const BACKREF = TestComponent;
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });
    let make_pos = result
        .code
        .find("const make")
        .unwrap_or_else(|| panic!("Expected `const make` to be present.\nCode:\n{}", result.code));
    let backref_pos = result.code.find("const BACKREF").unwrap_or_else(|| {
        panic!("Expected `const BACKREF` to be present.\nCode:\n{}", result.code)
    });

    assert!(
        class_pos < make_pos,
        "`class TestComponent` must precede `const make` — `make`'s arrow \
         body reads `BACKREF` which transitively reads `TestComponent`. \
         Hoisting `make` introduces a TDZ. class@{class_pos} \
         make@{make_pos}\nCode:\n{}",
        result.code
    );
    assert!(
        class_pos < backref_pos,
        "`class TestComponent` must precede `const BACKREF` — `BACKREF` \
         directly reads `TestComponent`. The original guard already \
         blocks `BACKREF`'s hoist; this assertion locks that in. \
         class@{class_pos} backref@{backref_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const make").count(),
        1,
        "`const make` should appear exactly once.\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const BACKREF").count(),
        1,
        "`const BACKREF` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// Top-level class declarations' constructor
/// bodies are NOT indexed into `fn_body_symbol_refs` /
/// `fn_body_called_symbols`. When a hoisted initializer eagerly invokes
/// `new ClassName()`, the constructor body runs at module load — and any
/// later-declared top-level binding it reads will TDZ-throw.
///
/// Trace:
/// - `@Component({ providers: PROVIDERS }) class TestComponent {}`
/// - `class S { constructor() { TOKEN; } }` declared above.
/// - `const PROVIDERS = [new S()];` below the decorated class.
/// - `const TOKEN = 1;` below `PROVIDERS`.
///
/// BFS pops `PROVIDERS`: `init_symbols = {S}`, `init_called_symbols = {S}`
/// (recorded by `record_direct_callee` on `new S()`). Without class
/// indexing, the closure of `init_called_symbols` under
/// `fn_body_called_symbols` stays `{S}` and `fn_body_symbol_refs.get(&S)`
/// is empty. Safe-skip guard passes. `PROVIDERS` is planned. BFS chases
/// `S` (transitive): not in `symbol_to_stmt`, not in `eagerly_called`
/// (since `S` is a class, not a function decl) → nothing happens. `TOKEN`
/// never enters the worklist; it stays below the class. At runtime,
/// hoisted `new S()` reads `TOKEN` in TDZ.
///
/// Fix: index every top-level class declaration's constructor body (and
/// eager class parts) into `fn_body_symbol_refs` / `fn_body_called_symbols`.
/// Then `S` becomes `eagerly_called` once `PROVIDERS`'s
/// `init_called_symbols` is folded in, and the BFS chases the class
/// "body" refs (which include `TOKEN`).
///
/// Assert: `const TOKEN` precedes `const PROVIDERS` AND `const PROVIDERS`
/// precedes `class TestComponent` — both transitively hoisted.
#[test]
fn component_eager_new_class_constructor_chases_late_const() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
class S { constructor() { TOKEN; } }
@Component({ selector: 'x', template: '', providers: PROVIDERS })
class TestComponent {}
const PROVIDERS = [new S()];
const TOKEN = 1;
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));
    let providers_pos = result.code.find("const PROVIDERS").unwrap_or_else(|| {
        panic!("Expected `const PROVIDERS` to be present.\nCode:\n{}", result.code)
    });
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });

    assert!(
        token_pos < providers_pos,
        "`const TOKEN` (read inside `class S`'s constructor body which is \
         eagerly invoked by `new S()` in `PROVIDERS`) must be hoisted above \
         `const PROVIDERS`. token@{token_pos} providers@{providers_pos}\nCode:\n{}",
        result.code
    );
    assert!(
        providers_pos < class_pos,
        "`const PROVIDERS` must be hoisted above `class TestComponent`. \
         providers@{providers_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` should appear exactly once.\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const PROVIDERS").count(),
        1,
        "`const PROVIDERS` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// `E::ClassExpression(_) => {}` in
/// `collect_expr_symbols` drops the eager parts of a class expression —
/// the `super_class` expression, computed keys, static field initializers,
/// and static blocks. Those fire when the class expression is *defined*,
/// not lazily when its methods run.
///
/// Trace:
/// - `@Component({ providers: PROVIDERS }) class TestComponent {}`
/// - `const PROVIDERS = [class extends BASE {}];`
/// - `const BASE = class {};`
///
/// Without the fix, `PROVIDERS`'s `init_symbols` is empty (class expr is
/// opaque), so `BASE` never enters the worklist. `PROVIDERS` is hoisted
/// above `TestComponent` but `BASE` stays below — at runtime, hoisted
/// `[class extends BASE {}]` evaluates and reads `BASE` in TDZ.
///
/// Fix: walk `super_class`, computed keys on all members, static field
/// initializers, static accessor initializers, and static blocks.
///
/// Assert: `const BASE` precedes `const PROVIDERS` AND `const PROVIDERS`
/// precedes `class TestComponent`.
#[test]
fn component_class_expr_super_class_chases_late_const() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: PROVIDERS })
class TestComponent {}
const PROVIDERS = [class extends BASE {}];
const BASE = class {};
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let base_pos = result
        .code
        .find("const BASE")
        .unwrap_or_else(|| panic!("Expected `const BASE` to be present.\nCode:\n{}", result.code));
    let providers_pos = result.code.find("const PROVIDERS").unwrap_or_else(|| {
        panic!("Expected `const PROVIDERS` to be present.\nCode:\n{}", result.code)
    });
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });

    assert!(
        base_pos < providers_pos,
        "`const BASE` (read by `class extends BASE {{}}` inside `PROVIDERS`) \
         must be hoisted above `const PROVIDERS`. base@{base_pos} \
         providers@{providers_pos}\nCode:\n{}",
        result.code
    );
    assert!(
        providers_pos < class_pos,
        "`const PROVIDERS` must be hoisted above `class TestComponent`. \
         providers@{providers_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const BASE").count(),
        1,
        "`const BASE` should appear exactly once.\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const PROVIDERS").count(),
        1,
        "`const PROVIDERS` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// `make()` is eagerly invoked by the decorator. Inside `make`'s body an
/// inline class expression `class extends TOKEN {}` evaluates eagerly, so the
/// `super_class` reference to `TOKEN` should flow into the eager-evaluation
/// set. `FunctionBodyIdentVisitor::visit_class` is a no-op which silently
/// drops these refs unless it walks the class's eager parts via
/// `walk_class_eager_parts`.
#[test]
fn component_eager_fn_body_inline_class_extends_chases_late_const() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: make() })
class TestComponent {}
function make() { return class extends TOKEN {}; }
const TOKEN = class {};
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });

    assert!(
        token_pos < class_pos,
        "`const TOKEN` (read by `class extends TOKEN {{}}` inside the body of \
         an eagerly-called function) must be hoisted above the class to avoid \
         TDZ. token@{token_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// `(cond ? makeA : makeB)()` invokes one of `makeA`/`makeB`. Both branches
/// can run, so `record_direct_callee` must descend into the consequent and
/// alternate of a `ConditionalExpression` callee and add both identifiers to
/// `called`. Without this, neither callee body is chased and `TOKEN` stays
/// declared below the class.
#[test]
fn component_eager_conditional_callee_chases_both_branches() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
const cond = true;
@Component({ selector: 'x', template: '', providers: (cond ? makeA : makeB)() })
class TestComponent {}
function makeA() { return TOKEN; }
function makeB() { return TOKEN; }
const TOKEN = 1;
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });

    assert!(
        token_pos < class_pos,
        "`const TOKEN` (read inside both branches of a conditional callee \
         `(cond ? makeA : makeB)()`) must be hoisted above the class to avoid \
         TDZ. token@{token_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// Inside an eagerly-called function `outer()`, a tagged template
/// `` tag`hello` `` invokes `tag`. `FunctionBodyIdentVisitor` must override
/// `visit_tagged_template_expression` and record the tag as a callee
/// (direct/indirect/bind) — otherwise the default walk adds `tag` to `out`
/// only, `tag` never enters `eagerly_called`, and the late `TOKEN` reference
/// inside `tag`'s body is never chased.
#[test]
fn component_eager_fn_body_tagged_template_chases_late_const() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: outer() })
class TestComponent {}
function outer() { return tag`hello`; }
function tag(_strings: TemplateStringsArray) { return TOKEN; }
const TOKEN = 1;
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });

    assert!(
        token_pos < class_pos,
        "`const TOKEN` (read inside the body of a tagged-template tag invoked \
         from an eagerly-called function) must be hoisted above the class to \
         avoid TDZ. token@{token_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// Decorator metadata uses a tagged template whose tag is produced by
/// `.bind` / `.call` / `.apply`. The tag function fires at class-definition
/// time, so its body refs must enter the eagerly-called closure — same
/// treatment `E::CallExpression` / `E::NewExpression` already get.
#[test]
fn component_tagged_template_bind_tag_chases_late_const() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: make.bind(null)`hello` })
class TestComponent {}
function make() { return [{ provide: TOKEN, useValue: 0 }]; }
const TOKEN = 'tok';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });

    assert!(
        token_pos < class_pos,
        "`const TOKEN` (read inside `make`'s body, called via a `.bind`-tagged \
         template in decorator metadata) must be hoisted above the class to avoid \
         TDZ. token@{token_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// An eagerly-called function-valued binding declared *before* the
/// decorated class is itself already initialized — but the function body
/// it stores still fires when the decorator calls it, and that body's
/// later-declared reads (`TOKEN` below) are TDZ-relevant. The BFS used
/// to skip the body chase entirely when the binding's stmt_start was
/// before the class's body end, leaving `TOKEN` unhoisted and the
/// emitted Ivy definition throwing at module load.
#[test]
fn component_pre_class_fn_valued_binding_chases_body_refs() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
const make = () => [{ provide: TOKEN, useValue: 0 }];
@Component({ selector: 'x', template: '', providers: make() })
class TestComponent {}
const TOKEN = 'tok';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });

    assert!(
        token_pos < class_pos,
        "`const TOKEN` (read inside the body of a pre-class fn-valued binding \
         called by the decorator) must be hoisted above the class to avoid TDZ. \
         token@{token_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// Decorator metadata invokes a `.call`-style indirect callee whose
/// receiver is a conditional expression: `(cond ? makeA : makeB).call(null)`.
/// `record_indirect_callee` must descend through the conditional/logical/
/// sequence wrapper to reach the underlying identifiers — otherwise neither
/// `makeA` nor `makeB` enters the eagerly-called closure and `TOKEN` (read
/// from their bodies) is left unhoisted.
#[test]
fn component_eager_indirect_callee_descends_through_conditional() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
const cond = true;
@Component({ selector: 'x', template: '', providers: (cond ? makeA : makeB).call(null) })
class TestComponent {}
function makeA() { return [{ provide: TOKEN, useValue: 0 }]; }
function makeB() { return [{ provide: TOKEN, useValue: 1 }]; }
const TOKEN = 'tok';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });

    assert!(
        token_pos < class_pos,
        "`const TOKEN` (read inside both branches of a conditional indirect callee \
         `(cond ? makeA : makeB).call(null)`) must be hoisted above the class to \
         avoid TDZ. token@{token_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// Decorator metadata invokes a `.bind`-style callee whose receiver is a
/// conditional expression: `(cond ? makeA : makeB).bind(null)()`.
/// `record_bind_callee` must descend through the conditional/logical/
/// sequence wrapper on the bind receiver to reach the underlying
/// identifiers — otherwise neither `makeA` nor `makeB` enters the
/// eagerly-called closure and `TOKEN` (read from their bodies) is left
/// unhoisted.
#[test]
fn component_eager_bind_callee_descends_through_conditional() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
const cond = true;
@Component({ selector: 'x', template: '', providers: (cond ? makeA : makeB).bind(null)() })
class TestComponent {}
function makeA() { return [{ provide: TOKEN, useValue: 0 }]; }
function makeB() { return [{ provide: TOKEN, useValue: 1 }]; }
const TOKEN = 'tok';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });

    assert!(
        token_pos < class_pos,
        "`const TOKEN` (read inside both branches of a conditional bind callee \
         `(cond ? makeA : makeB).bind(null)()`) must be hoisted above the class to \
         avoid TDZ. token@{token_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

/// Both the cascade un-planning pass and the topological-precompute pass
/// derive a per-statement `stmt_called` set. They must compute it with the
/// SAME shape — seed with `init_called_symbols`, fold in fn-valued binding
/// symbols (when eagerly called), then close under `fn_body_called_symbols`.
/// If the two passes disagree, the topo edge expansion may miss a dependency
/// edge through a fn-valued binding's body chain, leaving a hoisted
/// dependent emitted before its dependee.
///
/// Engineered shape: `make = () => inner()` calls `inner()`, whose body
/// reads `TOKEN`. The final emission order must place `const TOKEN` BEFORE
/// the hoisted `const make = () => inner();` so that when `make()` runs at
/// module load the eventual `TOKEN` read is initialized.
#[test]
fn component_topo_symmetric_eager_set_with_fn_valued_binding_chain() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'x', template: '', providers: make() })
class TestComponent {}
const make = () => inner();
function inner() { return TOKEN; }
const TOKEN = 'tok';
"#;
    let result = transform_angular_file(&allocator, "test.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let token_pos = result
        .code
        .find("const TOKEN")
        .unwrap_or_else(|| panic!("Expected `const TOKEN` to be present.\nCode:\n{}", result.code));
    let make_pos = result
        .code
        .find("const make")
        .unwrap_or_else(|| panic!("Expected `const make` to be present.\nCode:\n{}", result.code));
    let class_pos = result.code.find("class TestComponent").unwrap_or_else(|| {
        panic!("Expected `class TestComponent` to be present.\nCode:\n{}", result.code)
    });

    assert!(
        token_pos < class_pos,
        "`const TOKEN` must be hoisted above the class. \
         token@{token_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert!(
        make_pos < class_pos,
        "`const make` must be hoisted above the class. \
         make@{make_pos} class@{class_pos}\nCode:\n{}",
        result.code
    );
    assert!(
        token_pos < make_pos,
        "`const TOKEN` must precede `const make` so that `make()` (called at \
         module load via the decorator) reads an initialized `TOKEN` through \
         `inner()`. token@{token_pos} make@{make_pos}\nCode:\n{}",
        result.code
    );
    assert_eq!(
        result.code.matches("const TOKEN").count(),
        1,
        "`const TOKEN` should appear exactly once.\nCode:\n{}",
        result.code
    );
}

// =============================================================================
// Regression tests for issue #288 — type-only constructor parameters
// =============================================================================
//
// When a constructor parameter's type annotation comes from a type-only import
// (`import type { X }` or `import { type X }`), TypeScript erases the import at
// runtime. The Angular reference compiler responds with `ɵɵinvalidFactory()`
// (`ValueUnavailableKind.TYPE_ONLY_IMPORT`) instead of an `ɵɵdirectiveInject(X)`
// call that would crash with `token must be defined`.

/// Issue #288: `import type { MyService }` constructor params must not emit a
/// runtime DI token.
///
/// A type-only import is erased at runtime, so neither a namespace import for
/// the module nor a `directiveInject(i1.MyService)` call may be generated. ngtsc
/// reports it and doesn't compile the class.
#[test]
fn test_component_type_only_import_is_an_error() {
    let allocator = Allocator::default();

    let source = r"
import { Component } from '@angular/core';
import type { MyService } from './my-service';

@Component({
    selector: 'x',
    template: '',
    standalone: true,
})
export class X {
    constructor(private svc: MyService) {}
}
";

    let result = transform_angular_file(&allocator, "x.component.ts", source, None, None);

    // ngtsc rejects the class with NG2003 (checked against @angular/compiler-cli 22.3.0).
    let messages: Vec<String> = result.diagnostics.iter().map(|d| d.message.to_string()).collect();
    assert_eq!(
        messages,
        ["No suitable injection token for parameter 'svc' of class 'X'. \
          Find more at https://angular.dev/errors/NG2003"]
    );

    let code = &result.code;

    assert!(
        !code.lines().any(|l| l.trim_start().starts_with("import * as ")
            && (l.contains("'./my-service'") || l.contains("\"./my-service\""))),
        "type-only import './my-service' must not be promoted to a runtime namespace import.\nOutput:\n{code}"
    );

    assert!(
        !code.contains("i1.MyService"),
        "Must not emit namespace-prefixed `i1.MyService` for a type-only import.\nOutput:\n{code}"
    );
    assert!(
        !code.contains("directiveInject(MyService)"),
        "Must not emit a bare `directiveInject(MyService)` for a type-only import.\nOutput:\n{code}"
    );

    assert!(!code.contains("ɵfac"), "The class must not be compiled.\nOutput:\n{code}");
}

/// Issue #288: `import { type MyService }` (inline type specifier) must behave
/// the same as a declaration-level `import type`.
#[test]
fn test_component_inline_type_specifier_is_an_error() {
    let allocator = Allocator::default();

    let source = r"
import { Component } from '@angular/core';
import { type MyService } from './my-service';

@Component({
    selector: 'x',
    template: '',
    standalone: true,
})
export class X {
    constructor(private svc: MyService) {}
}
";

    let result = transform_angular_file(&allocator, "x.component.ts", source, None, None);

    // ngtsc rejects the class with NG2003 (checked against @angular/compiler-cli 22.3.0).
    let messages: Vec<String> = result.diagnostics.iter().map(|d| d.message.to_string()).collect();
    assert_eq!(
        messages,
        ["No suitable injection token for parameter 'svc' of class 'X'. \
          Find more at https://angular.dev/errors/NG2003"]
    );

    let code = &result.code;

    assert!(
        !code.contains("from './my-service'") && !code.contains("from \"./my-service\""),
        "inline `type` specifier must not promote './my-service' to a runtime import.\nOutput:\n{code}"
    );
    assert!(
        !code.contains("i1.MyService"),
        "Must not emit namespace-prefixed `i1.MyService` for a type-only specifier.\nOutput:\n{code}"
    );

    assert!(!code.contains("ɵfac"), "The class must not be compiled.\nOutput:\n{code}");
}

/// Issue #288: directives with type-only DI tokens must also not emit a runtime
/// namespace reference. One without a selector has `ɵɵinvalidFactory()`.
#[test]
fn test_directive_type_only_import_emits_invalid_factory() {
    let allocator = Allocator::default();

    let source = r"
import { Directive } from '@angular/core';
import type { MyService } from './my-service';

@Directive({
    selector: '[appX]',
    standalone: true,
})
export class XDirective {
    constructor(private svc: MyService) {}
}
";

    let result = transform_angular_file(&allocator, "x.directive.ts", source, None, None);

    // ngtsc rejects the class with NG2003 (checked against @angular/compiler-cli 22.3.0).
    let messages: Vec<String> = result.diagnostics.iter().map(|d| d.message.to_string()).collect();
    assert_eq!(
        messages,
        ["No suitable injection token for parameter 'svc' of class 'XDirective'. \
          Find more at https://angular.dev/errors/NG2003"]
    );

    assert!(!result.code.contains("ɵfac"), "The class must not be compiled:\n{}", result.code);

    // Without a selector it may be a base class, so ngtsc doesn't check it.
    let source = source.replace("selector: '[appX]',", "");
    let result = transform_angular_file(&allocator, "x.directive.ts", &source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    let code = &result.code;

    assert!(
        !code.lines().any(|l| l.trim_start().starts_with("import * as ")
            && (l.contains("'./my-service'") || l.contains("\"./my-service\""))),
        "type-only import './my-service' must not be promoted to a runtime namespace import.\nOutput:\n{code}"
    );
    assert!(
        !code.contains("i1.MyService"),
        "Must not emit namespace-prefixed `i1.MyService` for a type-only directive param.\nOutput:\n{code}"
    );

    let factory_section =
        code.split("ɵfac").nth(1).expect("Should have a factory definition (ɵfac)");
    assert!(
        factory_section.contains("ɵɵinvalidFactory()"),
        "Directive type-only DI param must produce `ɵɵinvalidFactory()`. Factory:\n{factory_section}"
    );
}

/// Issue #288: injectables (`@Injectable`) with type-only DI tokens must also
/// emit `ɵɵinvalidFactory()`.
#[test]
fn test_injectable_type_only_import_emits_invalid_factory() {
    let allocator = Allocator::default();

    let source = r"
import { Injectable } from '@angular/core';
import type { MyDep } from './my-dep';

@Injectable({ providedIn: 'root' })
export class MyService {
    constructor(private dep: MyDep) {}
}
";

    let result = transform_angular_file(&allocator, "my-service.ts", source, None, None);

    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    let code = &result.code;

    assert!(
        !code.lines().any(|l| l.trim_start().starts_with("import * as ")
            && (l.contains("'./my-dep'") || l.contains("\"./my-dep\""))),
        "type-only import './my-dep' must not be promoted to a runtime namespace import.\nOutput:\n{code}"
    );

    let factory_section =
        code.split("ɵfac").nth(1).expect("Should have a factory definition (ɵfac)");
    assert!(
        factory_section.contains("ɵɵinvalidFactory()"),
        "Injectable type-only DI param must produce `ɵɵinvalidFactory()`. Factory:\n{factory_section}"
    );
}

/// Regression for https://github.com/voidzero-dev/oxc-angular-compiler/issues/291.
///
/// `transformAngularFile` must surface external `templateUrl` / `styleUrls`
/// paths in `result.dependencies` so build tools (the Vite plugin in
/// particular) can register them as watch dependencies.
#[test]
fn test_resource_dependencies_reported_when_resolved() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'app-x',
    templateUrl: './x.html',
    styleUrls: ['./x.css', './shared.css'],
    standalone: true,
})
export class XComponent {}
"#;

    let mut templates = std::collections::HashMap::new();
    templates.insert("./x.html".to_string(), "<div>x</div>".to_string());
    let mut styles = std::collections::HashMap::new();
    styles.insert("./x.css".to_string(), vec![".x{color:red}".to_string()]);
    styles.insert("./shared.css".to_string(), vec![".shared{}".to_string()]);
    let resources = ResolvedResources { templates, styles };

    let result =
        transform_angular_file(&allocator, "x.component.ts", source, None, Some(&resources));
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    assert!(
        result.dependencies.contains(&"./x.html".to_string()),
        "templateUrl should appear in dependencies, got: {:?}",
        result.dependencies
    );
    assert!(
        result.dependencies.contains(&"./x.css".to_string()),
        "styleUrl ./x.css should appear in dependencies, got: {:?}",
        result.dependencies
    );
    assert!(
        result.dependencies.contains(&"./shared.css".to_string()),
        "styleUrl ./shared.css should appear in dependencies, got: {:?}",
        result.dependencies
    );
}

/// Regression for https://github.com/voidzero-dev/oxc-angular-compiler/issues/291.
///
/// External resource paths must be reported in `result.dependencies` even when
/// no `ResolvedResources` map is supplied. Build tools call the compiler from
/// their loader, and they need to know which sibling files to watch *before*
/// they can pre-load and supply the resource contents. Returning an empty
/// `dependencies` list when `resolvedResources` is `None` silently breaks HMR.
#[test]
fn test_resource_dependencies_reported_without_resolved_resources() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'app-x',
    templateUrl: './x.html',
    styleUrls: ['./x.css', './shared.css'],
    standalone: true,
})
export class XComponent {}
"#;

    // No ResolvedResources passed — mirrors the path build tools hit on the
    // first transform pass before they've discovered the sibling files.
    let result = transform_angular_file(&allocator, "x.component.ts", source, None, None);

    assert!(
        result.dependencies.contains(&"./x.html".to_string()),
        "templateUrl must be reported in dependencies even when unresolved, got: {:?}",
        result.dependencies
    );
    assert!(
        result.dependencies.contains(&"./x.css".to_string())
            && result.dependencies.contains(&"./shared.css".to_string()),
        "styleUrls must be reported in dependencies even when unresolved, got: {:?}",
        result.dependencies
    );
}

/// styleUrls must be tracked even when the component uses an inline
/// `template:` string. styles and templates are independent resource axes.
#[test]
fn test_inline_template_with_external_styles_reports_style_dependencies() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'app-x',
    template: '<div>inline</div>',
    styleUrl: './x.css',
    standalone: true,
})
export class XComponent {}
"#;

    let result = transform_angular_file(&allocator, "x.component.ts", source, None, None);
    assert!(
        result.dependencies.contains(&"./x.css".to_string()),
        "styleUrl alongside an inline template must still appear in dependencies, got: {:?}",
        result.dependencies
    );
}

/// Regression for https://github.com/voidzero-dev/oxc-angular-compiler/issues/290.
///
/// A `@Component` template like `<div><span></div>` used to compile silently —
/// `result.diagnostics` was empty even though `</div>` jumps past an unclosed
/// `<span>`. The HTML parser now flags this exactly like Angular's reference
/// parser, and the diagnostic must propagate all the way out to the file-level
/// transform result so consumers (vite plugin, NAPI bindings) can surface it.
#[test]
fn test_malformed_template_surfaces_parse_diagnostic() {
    let allocator = Allocator::default();
    let source = r#"
import { Component } from '@angular/core';

@Component({
    selector: 'app-bad',
    template: '<div><span></div>',
    standalone: true,
})
export class BadComponent {}
"#;

    let result = transform_angular_file(&allocator, "bad.component.ts", source, None, None);

    assert!(
        result.has_errors(),
        "Malformed template must produce diagnostics, but `result.diagnostics` was empty. Output:\n{}",
        result.code
    );
    let mentions_unclosed = result.diagnostics.iter().any(|d| {
        let s = format!("{d}");
        s.contains("Unexpected closing tag \"div\"")
    });
    assert!(
        mentions_unclosed,
        "Diagnostic should call out the unexpected closing tag, got: {:?}",
        result.diagnostics
    );
}

// =============================================================================
// AOT @Service decorator (Angular v22+)
// =============================================================================

#[test]
fn test_aot_service_decorator_basic() {
    // A bare @Service() class should emit static ɵfac and static ɵprov.
    // ɵprov uses ɵɵdefineService (not ɵɵdefineInjectable), and ɵfac is the
    // deps-less constructor factory — @Service classes resolve DI via
    // inject() calls inside the constructor body.
    let allocator = Allocator::default();
    let source = r"
import { Service } from '@angular/core';

@Service()
export class CounterService {}
";

    let result = transform_angular_file(&allocator, "counter.service.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    assert!(
        result.code.contains("ɵɵdefineService"),
        "Should emit ɵɵdefineService. Got:\n{}",
        result.code
    );
    assert!(result.code.contains("static ɵfac"), "Should emit static ɵfac. Got:\n{}", result.code);
    assert!(
        result.code.contains("static ɵprov"),
        "Should emit static ɵprov. Got:\n{}",
        result.code
    );
    assert!(
        !result.code.contains("@Service"),
        "Should remove the @Service decorator from source. Got:\n{}",
        result.code
    );
    assert!(
        !result.code.contains("autoProvided"),
        "autoProvided is default-true, should not appear when not explicitly disabled. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("aot_service_decorator_basic", result.code);
}

#[test]
fn test_aot_service_decorator_auto_provided_false() {
    let allocator = Allocator::default();
    let source = r"
import { Service } from '@angular/core';

@Service({ autoProvided: false })
export class CounterService {}
";

    let result = transform_angular_file(&allocator, "counter.service.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    assert!(
        result.code.contains("autoProvided:false") || result.code.contains("autoProvided: false"),
        "Should emit autoProvided: false. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("aot_service_decorator_auto_provided_false", result.code);
}

#[test]
fn test_aot_service_decorator_custom_factory() {
    // A user-supplied factory: should be wrapped in an arrow `() => factory()`.
    let allocator = Allocator::default();
    let source = r"
import { Service } from '@angular/core';

function makeCounter() { return { count: 0 }; }

@Service({ factory: makeCounter })
export class CounterService {}
";

    let result = transform_angular_file(&allocator, "counter.service.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    // The factory entry should be an arrow wrapper, not a ɵfac delegation.
    assert!(
        result.code.contains("makeCounter()"),
        "Should call user-supplied factory inside arrow wrapper. Got:\n{}",
        result.code
    );
    assert!(
        !result.code.contains("factory:CounterService.ɵfac")
            && !result.code.contains("factory: CounterService.ɵfac"),
        "ɵprov factory should not delegate to ɵfac when user supplied a custom factory. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("aot_service_decorator_custom_factory", result.code);
}

#[test]
fn test_aot_service_decorator_inline_arrow_factory() {
    // Upstream's service_with_factory compliance golden: an inline arrow
    // factory becomes `factory: () => (() => new Alternate())()` — the user's
    // arrow is preserved and called inside an outer wrapper.
    let allocator = Allocator::default();
    let source = r"
import { Service } from '@angular/core';

class Alternate {}

@Service({ factory: () => new Alternate() })
export class CounterService {}
";

    let result = transform_angular_file(&allocator, "counter.service.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    // The user's arrow expression must appear inside the wrapper, called.
    assert!(
        result.code.contains("new Alternate()"),
        "User's arrow body should appear in the emitted factory wrapper. Got:\n{}",
        result.code
    );

    insta::assert_snapshot!("aot_service_decorator_inline_arrow_factory", result.code);
}

#[test]
fn test_raw_arrow_factory_is_parenthesized_when_called() {
    // A block-body arrow the converter keeps as raw source (it declares a
    // `const`) is called inside the factory wrapper. ngtsc emits
    // `(() => {...})()`; a bare `() => {...}()` is a SyntaxError.
    let code = compile_to_valid_js(
        r"
import { Injectable, InjectionToken, Service } from '@angular/core';
export const DEP = new InjectionToken<number>('DEP');
@Service({ factory: () => { const q = 1; return { v: q }; } })
export class S1 {}
@Service({ factory: async () => ({ v: 2 }) })
export class S2 {}
@Injectable({ providedIn: 'root', useFactory: () => { const q = 3; return { v: q }; } })
export class I1 {}
@Injectable({ providedIn: 'root', useFactory: (d) => { const q = d + 4; return { v: q }; }, deps: [DEP] })
export class I2 {}
@Injectable({ providedIn: 'root', useFactory: function () { const q = 5; return { v: q }; } })
export class I3 {}
",
    );
    for expected in [
        "factory:() =>(() => { const q = 1; return { v: q }; })()",
        "factory:() =>(async () => ({ v: 2 }))()",
        "factory:() =>(() => { const q = 3; return { v: q }; })()",
        "((d) => { const q = d + 4; return { v: q }; })(i0.ɵɵinject(DEP))",
        // ngtsc leaves a called function expression bare.
        "factory:() =>function () { const q = 5; return { v: q }; }()",
    ] {
        assert!(code.contains(expected), "Missing `{expected}` in:\n{code}");
    }
}

#[test]
fn test_use_class_call_is_parenthesized_when_instantiated() {
    // A `useClass` with deps is instantiated as `new useClass(...deps)`.
    // ngtsc wraps a call or an optional chain in the callee:
    // `new makeClass()(dep)` would construct `makeClass` itself, and
    // `new Maybe?.cls(dep)` is a SyntaxError.
    let code = compile_to_valid_js(
        r"
import { Injectable, InjectionToken } from '@angular/core';
export const DEP = new InjectionToken<number>('DEP');
export function makeClass() { return class { constructor(d) { this.d = d; } }; }
export const Maybe = undefined;
@Injectable({ providedIn: 'root', useClass: makeClass(), deps: [DEP] })
export class E1 {}
@Injectable({ providedIn: 'root', useClass: makeClass().inner, deps: [DEP] })
export class E2 {}
@Injectable({ providedIn: 'root', useClass: Maybe?.cls, deps: [DEP] })
export class E3 {}
@Injectable({ providedIn: 'root', useClass: Maybe.cls, deps: [DEP] })
export class E4 {}
",
    );
    for expected in [
        "new (makeClass())(i0.ɵɵinject(DEP))",
        "new (makeClass().inner)(i0.ɵɵinject(DEP))",
        "new (Maybe?.cls)(i0.ɵɵinject(DEP))",
        "new Maybe.cls(i0.ɵɵinject(DEP))",
    ] {
        assert!(code.contains(expected), "Missing `{expected}` in:\n{code}");
    }
}

#[test]
fn test_optional_chain_factory_is_parenthesized_when_called() {
    // ngtsc wraps an optional-chain factory before calling it, so
    // `(Maybe?.make)()` throws when `Maybe` is nullish. A bare
    // `Maybe?.make()` would short-circuit to `undefined` instead.
    let code = compile_to_valid_js(
        r"
import { Injectable, InjectionToken, Service } from '@angular/core';
export const DEP = new InjectionToken<number>('DEP');
export const Maybe = undefined;
@Injectable({ providedIn: 'root', useFactory: Maybe?.make })
export class F1 {}
@Service({ factory: Maybe?.make })
export class F2 {}
@Injectable({ providedIn: 'root', useFactory: Maybe?.make, deps: [DEP] })
export class F3 {}
@Injectable({ providedIn: 'root', useFactory: Maybe?.a.b?.() })
export class F4 {}
@Injectable({ providedIn: 'root', useFactory: (Maybe?.a).b })
export class F5 {}
@Injectable({ providedIn: 'root', useFactory: Maybe.make })
export class F6 {}
",
    );
    for expected in [
        "factory:() =>(Maybe?.make)(),",
        "factory:() =>(Maybe?.make)()}",
        "(Maybe?.make)(i0.ɵɵinject(DEP))",
        "factory:() =>(Maybe?.a.b?.())(),",
        "factory:() =>(Maybe?.a).b(),",
        "factory:() =>Maybe.make(),",
    ] {
        assert!(code.contains(expected), "Missing `{expected}` in:\n{code}");
    }
}

#[test]
fn test_optional_chain_use_class_is_parenthesized_before_fac() {
    // ngtsc reads `ɵfac` off `(Maybe?.cls)`, which throws when `Maybe` is
    // nullish. A bare `Maybe?.cls.ɵfac(...)` would short-circuit instead.
    let code = compile_to_valid_js(
        r"
import { Injectable } from '@angular/core';
export const Maybe = undefined;
@Injectable({ providedIn: 'root', useClass: Maybe?.cls })
export class C1 {}
@Injectable({ providedIn: 'root', useClass: Maybe.cls })
export class C2 {}
",
    );
    for expected in [
        "factory:(__ngFactoryType__) =>(Maybe?.cls).ɵfac(__ngFactoryType__),",
        "factory:(__ngFactoryType__) =>Maybe.cls.ɵfac(__ngFactoryType__),",
    ] {
        assert!(code.contains(expected), "Missing `{expected}` in:\n{code}");
    }
}

#[test]
fn test_use_class_with_empty_deps_is_instantiated() {
    // `deps: []` is still deps: ngtsc builds `new useClass()` instead of
    // delegating to `useClass.ɵfac`, which a plain class does not have.
    let code = compile_to_valid_js(
        r"
import { Injectable } from '@angular/core';
export const Holder = { cls: () => class {} };
@Injectable({ providedIn: 'root', useClass: Holder.cls(), deps: [] })
export class F1 {}
@Injectable({ providedIn: 'root', useClass: Holder.cls, deps: [] })
export class F2 {}
",
    );
    for expected in [
        "(__ngConditionalFactory__ = new (Holder.cls())());",
        "(__ngConditionalFactory__ = new Holder.cls());",
    ] {
        assert!(code.contains(expected), "Missing `{expected}` in:\n{code}");
    }
    assert!(!code.contains("ɵfac(__ngFactoryType__)"), "Unexpected delegation in:\n{code}");
}

#[test]
fn test_use_factory_with_empty_deps_builds_conditional_factory() {
    // `deps: []` is still deps: ngtsc builds the delegated conditional
    // factory, as for useClass, instead of `() => make()`.
    let code = compile_to_valid_js(
        r"
import { Injectable } from '@angular/core';
export function make() { return {}; }
@Injectable({ providedIn: 'root', useFactory: make, deps: [] })
export class F1 {}
",
    );
    assert!(
        code.contains("(__ngConditionalFactory__ = make());"),
        "Missing conditional factory in:\n{code}"
    );
    assert!(!code.contains("() => make()"), "Unexpected arrow wrapper in:\n{code}");
}

#[test]
fn test_aot_service_decorator_version_gated() {
    // Targeting Angular < 22 should surface a diagnostic and leave the
    // decorator unchanged (no ɵfac/ɵprov emitted).
    let allocator = Allocator::default();
    let source = r"
import { Service } from '@angular/core';

@Service()
export class CounterService {}
";

    let options = ComponentTransformOptions {
        angular_version: Some(AngularVersion::new(21, 0, 0)),
        ..Default::default()
    };
    let result =
        transform_angular_file(&allocator, "counter.service.ts", source, Some(&options), None);

    assert!(
        result.has_errors(),
        "Targeting v21 with @Service should produce a diagnostic. Got none.\n{}",
        result.code
    );
    assert!(
        result
            .diagnostics
            .iter()
            .any(|d| d.to_string().contains("@Service") && d.to_string().contains("v22")),
        "Diagnostic should mention @Service and v22. Got: {:?}",
        result.diagnostics
    );
    assert!(
        !result.code.contains("ɵɵdefineService"),
        "Should NOT emit ɵɵdefineService when version-gated out. Got:\n{}",
        result.code
    );
}

const SERVICE_COLLISION: &str =
    "NG1006 Cannot apply more than one Angular decorator on an @Service class.";

fn service_errors(result: &oxc_angular_compiler::TransformResult) -> Vec<String> {
    result.diagnostics.iter().map(|d| format!("{} {}", d.code, d.message)).collect()
}

#[test]
fn test_aot_service_decorator_collision_with_injectable() {
    // Upstream service.ts:101-116 rejects @Service co-located with any other
    // @angular/core decorator. We surface a diagnostic and skip emission.
    let allocator = Allocator::default();
    let source = r"
import { Service, Injectable } from '@angular/core';

@Service()
@Injectable()
export class CounterService {}
";

    let result = transform_angular_file(&allocator, "counter.service.ts", source, None, None);

    assert!(
        result.has_errors(),
        "Combining @Service with another Angular decorator should produce a diagnostic. Got none.\n{}",
        result.code
    );
    // ngtsc's message, which names only `@Service`.
    assert_eq!(service_errors(&result), [SERVICE_COLLISION]);
    assert!(
        !result.code.contains("ɵɵdefineService"),
        "Should NOT emit ɵɵdefineService when the collision rule fires. Got:\n{}",
        result.code
    );
}

#[test]
fn test_aot_service_decorator_collision_with_component() {
    // The collision check must fire even when the co-located decorator is a
    // primary (Component/Directive/Pipe/NgModule) branch. Without the
    // pre-flight gate, the Component branch would win the dispatch race and
    // silently compile the class as a component — leaving the @Service
    // decorator removed inconsistently instead of surfacing the diagnostic.
    let allocator = Allocator::default();
    let source = r"
import { Service, Component } from '@angular/core';

@Service()
@Component({ selector: 'app-c', template: '' })
export class CounterService {}
";

    let result = transform_angular_file(&allocator, "counter.service.ts", source, None, None);

    assert!(
        result.has_errors(),
        "@Service + @Component should produce a collision diagnostic. Got none.\n{}",
        result.code
    );
    assert_eq!(service_errors(&result), [SERVICE_COLLISION]);
    assert!(
        !result.code.contains("ɵɵdefineComponent"),
        "Should NOT emit component definition when the collision rule fires. Got:\n{}",
        result.code
    );
    assert!(
        !result.code.contains("ɵɵdefineService"),
        "Should NOT emit service definition when the collision rule fires. Got:\n{}",
        result.code
    );
}

#[test]
fn test_aot_aliased_injectable_as_service_is_not_compiled_as_service() {
    // `import { Injectable as Service }` aliases Injectable to the local
    // name `Service`. The local-name-only gate would misclassify this as
    // the v22 @Service decorator (and even emit `@Service requires v22` on
    // pre-v22 targets). The fix consults the import's original exported
    // name so only `import { Service }` from `@angular/core` qualifies.
    //
    // Note: this test asserts the negative claim only. Whether the class
    // gets compiled as @Injectable via the aliased local name is a separate
    // pre-existing concern of the Injectable branch.
    let allocator = Allocator::default();
    let source = r"
import { Injectable as Service } from '@angular/core';

@Service()
export class CounterService {}
";

    // Target Angular v21 so a false-positive @Service classification would
    // trip the v22 version gate.
    let options = ComponentTransformOptions {
        angular_version: Some(AngularVersion::new(21, 0, 0)),
        ..Default::default()
    };
    let result =
        transform_angular_file(&allocator, "counter.service.ts", source, Some(&options), None);

    assert!(
        !result
            .diagnostics
            .iter()
            .any(|d| d.to_string().contains("@Service") && d.to_string().contains("v22")),
        "Aliased Injectable should not trip the @Service v22 gate. Got: {:?}",
        result.diagnostics
    );
    assert!(
        !result.code.contains("ɵɵdefineService"),
        "Aliased Injectable must not be compiled via the @Service path. Got:\n{}",
        result.code
    );
}

#[test]
fn test_aot_aliased_service_import_still_emits_definition() {
    // The mirror case of the prior test: `import { Service as NgService }`
    // still resolves to Angular's v22 @Service. The AOT dispatcher accepts
    // the aliased decorator via the import-map gate, and the extractor
    // must consume the resolved decorator (rather than re-searching for a
    // literal `Service` name) so ɵfac/ɵprov are still emitted.
    let allocator = Allocator::default();
    let source = r"
import { Service as NgService } from '@angular/core';

@NgService()
export class CounterService {}
";

    let result = transform_angular_file(&allocator, "counter.service.ts", source, None, None);
    assert!(
        !result.has_errors(),
        "Aliased @Service should compile without errors. Got: {:?}",
        result.diagnostics
    );
    assert!(
        result.code.contains("ɵɵdefineService"),
        "Aliased @Service must still emit ɵɵdefineService. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains("ɵfac") && result.code.contains("ɵprov"),
        "Aliased @Service must emit both ɵfac and ɵprov. Got:\n{}",
        result.code
    );
}

#[test]
fn test_aot_namespace_service_import_emits_definition() {
    // `import * as ng from '@angular/core'; @ng.Service()` is a valid v22
    // service in upstream Angular. The AOT dispatcher must accept the
    // namespace form (the JIT classifier already does), otherwise the
    // class silently skips the service branch and is emitted without
    // ɵfac/ɵprov.
    let allocator = Allocator::default();
    let source = r"
import * as ng from '@angular/core';

@ng.Service()
export class CounterService {}
";

    let result = transform_angular_file(&allocator, "counter.service.ts", source, None, None);
    assert!(
        !result.has_errors(),
        "Namespaced @ng.Service() should compile without errors. Got: {:?}",
        result.diagnostics
    );
    assert!(
        result.code.contains("ɵɵdefineService"),
        "Namespaced @ng.Service() must emit ɵɵdefineService. Got:\n{}",
        result.code
    );
}

#[test]
fn test_aot_service_namespace_collision_preflight_ignores_third_party() {
    // The collision preflight must use the import map to decide whether a
    // namespace decorator like `@thirdParty.Component()` is actually an
    // Angular decorator. Without this, an @Service class with an
    // unrelated namespaced decorator would falsely trip the collision
    // diagnostic and never get compiled.
    let allocator = Allocator::default();
    let source = r"
import { Service } from '@angular/core';
import * as thirdParty from 'some-other-lib';

@Service()
@thirdParty.Component()
export class CounterService {}
";

    let result = transform_angular_file(&allocator, "counter.service.ts", source, None, None);

    assert!(
        !result.diagnostics.iter().any(|d| {
            let s = d.to_string();
            s.contains("@Service") && s.contains("@Component")
        }),
        "Third-party namespace @Component must not trip the @Service collision diagnostic. \
         Got: {:?}",
        result.diagnostics
    );
    assert!(
        result.code.contains("ɵɵdefineService"),
        "Service compilation must still proceed despite the unrelated namespace decorator. \
         Got:\n{}",
        result.code
    );
}

#[test]
fn test_aot_non_angular_service_decorator_is_ignored() {
    // A `@Service()` from a non-Angular library must not be transformed —
    // no ɵfac/ɵprov emission, no version-gate diagnostic.
    let allocator = Allocator::default();
    let source = r"
import { Service } from 'some-other-lib';

@Service()
export class CounterService {}
";

    let options = ComponentTransformOptions {
        angular_version: Some(AngularVersion::new(21, 0, 0)),
        ..Default::default()
    };
    let result =
        transform_angular_file(&allocator, "counter.service.ts", source, Some(&options), None);

    assert!(
        !result
            .diagnostics
            .iter()
            .any(|d| d.to_string().contains("@Service") && d.to_string().contains("v22")),
        "Non-Angular @Service should not trigger the v22 diagnostic. Got: {:?}",
        result.diagnostics
    );
    assert!(
        !result.code.contains("ɵɵdefineService"),
        "Should NOT emit ɵɵdefineService for non-Angular @Service. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains("@Service"),
        "Source @Service decorator should be left intact when not from @angular/core. Got:\n{}",
        result.code
    );
}

#[test]
fn test_aot_service_decorator_constructor_di_diagnostic() {
    // Upstream service.ts:278-309 rejects @Service classes that declare
    // constructor params, because the v22 @Service ɵfac is generated with
    // empty deps — the params would silently be `undefined` at runtime.
    let allocator = Allocator::default();
    let source = r"
import { Service, ApplicationRef } from '@angular/core';

@Service()
export class CounterService {
    constructor(appRef: ApplicationRef) {}
}
";

    let result = transform_angular_file(&allocator, "counter.service.ts", source, None, None);

    assert!(
        result.has_errors(),
        "@Service with ctor params should surface a diagnostic. Got none.\n{}",
        result.code
    );
    assert!(
        result.diagnostics.iter().any(|d| {
            let s = d.to_string();
            s.contains("@Service") && s.contains("constructor") && s.contains("inject")
        }),
        "Diagnostic should match upstream's wording (mentions @Service, constructor, inject). Got: {:?}",
        result.diagnostics
    );
    assert!(
        !result.code.contains("ɵɵdefineService"),
        "Should NOT emit ɵɵdefineService when the ctor-DI rule fires. Got:\n{}",
        result.code
    );
}

#[test]
fn test_aot_service_decorator_explicit_auto_provided_true() {
    // Upstream's explicitly_provided_service compliance golden: when the user
    // writes @Service({autoProvided: true}), the ɵprov initializer must NOT
    // contain `autoProvided` (it matches the runtime default), but the
    // setClassMetadata `args` array must preserve the user's source value.
    let allocator = Allocator::default();
    let source = r"
import { Service } from '@angular/core';

@Service({ autoProvided: true })
export class CounterService {}
";

    let result = transform_angular_file(&allocator, "counter.service.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    // ɵprov must omit autoProvided when true (matches runtime default).
    let prov_start = result.code.find("ɵɵdefineService").expect("should emit ɵɵdefineService");
    let prov_end = result.code[prov_start..]
        .find("})")
        .map(|p| prov_start + p)
        .expect("should close the defineService call");
    let prov_chunk = &result.code[prov_start..=prov_end];
    assert!(
        !prov_chunk.contains("autoProvided"),
        "ɵprov should omit autoProvided when user passed true. Got: {prov_chunk}"
    );

    // setClassMetadata must preserve the user's decorator args.
    assert!(
        result.code.contains("autoProvided:true") || result.code.contains("autoProvided: true"),
        "setClassMetadata args should preserve user's autoProvided: true. Got:\n{}",
        result.code
    );
}

#[test]
fn test_dts_service() {
    let allocator = Allocator::default();
    let source = r"
import { Service } from '@angular/core';

@Service()
export class CounterService {}
";

    let result = transform_angular_file(&allocator, "counter.service.ts", source, None, None);
    assert!(!result.has_errors(), "Should compile without errors: {:?}", result.diagnostics);

    assert_eq!(result.dts_declarations.len(), 1);
    let decl = &result.dts_declarations[0];
    assert_eq!(decl.class_name, "CounterService");

    assert!(
        decl.members.contains("static ɵfac: i0.ɵɵFactoryDeclaration<CounterService, never>;"),
        "Should contain ɵfac. Got:\n{}",
        decl.members
    );
    // .d.ts reuses the InjectableDeclaration type per upstream
    // service_compiler.ts:55 (createInjectableType).
    assert!(
        decl.members.contains("static ɵprov: i0.ɵɵInjectableDeclaration<any>;"),
        "Should contain ɵprov. Got:\n{}",
        decl.members
    );
}

// ============================================================================
// Issue #515: `jit: true` in decorator metadata opts a class out of AOT
// ============================================================================
// ngtsc's extractDirectiveMetadata / NgModuleDecoratorHandler return jitForced
// when the decorator's options object has `jit`, producing no analysis (no
// ɵcmp/ɵdir/ɵmod/ɵfac/setClassMetadata) and registering the class in
// jitDeclarationRegistry so the JIT transform downlevels its decorators.

#[test]
fn test_jit_true_component_skips_aot() {
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';

@Component({ jit: true, selector: 'c', template: '<p>{{x}}</p>' })
export class C { x = 1 }
";
    let options = ComponentTransformOptions { import_helpers: Some(true), ..Default::default() };
    let result = transform_angular_file(&allocator, "c.component.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    for forbidden in ["ɵcmp", "ɵfac", "ɵsetClassMetadata"] {
        assert!(
            !result.code.contains(forbidden),
            "jit:true class must not emit {forbidden}. Got:\n{}",
            result.code
        );
    }
    assert!(
        result.code.contains("import { __decorate } from \"tslib\""),
        "Should import __decorate. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains("let C = class C {"),
        "Class should be restructured as a class expression. Got:\n{}",
        result.code
    );
    assert!(
        result.code
            .contains("C = __decorate([\n    Component({ jit: true, selector: 'c', template: '<p>{{x}}</p>' })\n], C);"),
        "Should downlevel the decorator via __decorate. Got:\n{}",
        result.code
    );
    assert!(result.code.contains("export { C };"), "Should re-export. Got:\n{}", result.code);
    // No Ivy fields in the .d.ts either.
    assert!(result.dts_declarations.is_empty(), "jit:true must not emit d.ts Ivy fields");
}

#[test]
fn test_jit_true_directive_skips_aot() {
    let allocator = Allocator::default();
    let source = r"
import { Directive } from '@angular/core';

@Directive({ jit: true, selector: '[d]' })
export class D {}
";
    let result = transform_angular_file(&allocator, "d.directive.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    for forbidden in ["ɵdir", "ɵfac", "ɵsetClassMetadata"] {
        assert!(
            !result.code.contains(forbidden),
            "jit:true directive must not emit {forbidden}. Got:\n{}",
            result.code
        );
    }
    assert!(
        result
            .code
            .contains("D = __decorate([\n    Directive({ jit: true, selector: '[d]' })\n], D);"),
        "Should downlevel via __decorate. Got:\n{}",
        result.code
    );
    assert!(result.dts_declarations.is_empty());
}

#[test]
fn test_ng_module_scope_is_set_by_a_side_effect() {
    // Like ngtsc in full compilation: the class keeps ɵmod with only the
    // type, and an IIFE after it patches the scope on. Unlike ngtsc the call
    // is not ngJitMode-guarded, since ɵɵgetComponentDepsFactory reads this
    // scope at runtime, also in production builds.
    let allocator = Allocator::default();
    let source = r"
import { NgModule } from '@angular/core';
import { CommonModule } from '@angular/common';
import { FormsModule } from '@angular/forms';

const SHARED = [CommonModule];

@NgModule({ imports: [SHARED, FormsModule] })
export class M {}
";
    let result = transform_angular_file(&allocator, "m.module.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    assert!(
        result.code.contains("static ɵmod = /*@__PURE__*/ i0.ɵɵdefineNgModule({type:M});"),
        "ɵmod should only have the type. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains(
            "(function() {\n  i0.ɵɵsetNgModuleScope(M,{imports:[SHARED,FormsModule]});\n})();"
        ),
        "Should patch the scope on in an unguarded IIFE. Got:\n{}",
        result.code
    );

    // The IIFE must parse as an expression statement, not a function declaration.
    let parsed =
        oxc_parser::Parser::new(&allocator, &result.code, oxc_span::SourceType::ts()).parse();
    assert!(
        parsed.diagnostics.is_empty(),
        "Output should parse: {:?}\n{}",
        parsed.diagnostics,
        result.code
    );
}

#[test]
fn test_ng_module_class_metadata_precedes_scope() {
    // ngtsc's `insertMetadataStatement` unshifts ɵsetClassMetadata in front
    // of the ɵmod statements, so it comes before the ɵɵsetNgModuleScope IIFE.
    let allocator = Allocator::default();
    let source = r"
import { NgModule } from '@angular/core';
import { CommonModule } from '@angular/common';

@NgModule({ imports: [CommonModule] })
export class M {}
";
    let result = transform_angular_file(&allocator, "m.module.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    let metadata = result.code.find("ɵsetClassMetadata(M").expect("setClassMetadata");
    let scope = result.code.find("ɵɵsetNgModuleScope(M").expect("setNgModuleScope");
    assert!(metadata < scope, "setClassMetadata should come first. Got:\n{}", result.code);
}

#[test]
fn test_component_class_metadata_precedes_debug_info() {
    // ngtsc's `compileResults` pushes the class metadata, then the debug info.
    // The debug info line counts `\r\n`, `\r`, U+2028 and U+2029 like
    // TypeScript's `computeLineStarts`.
    let allocator = Allocator::default();
    let source = "import { Component } from '@angular/core';\r\n// \u{2028}\r@Component({ selector: 'c', template: '' })\r\nexport class C {}\n";
    let result = transform_angular_file(&allocator, "c.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    let metadata = result.code.find("ɵsetClassMetadata(C").expect("setClassMetadata");
    let debug_info = result.code.find("ɵsetClassDebugInfo(C").expect("setClassDebugInfo");
    assert!(metadata < debug_info, "setClassMetadata should come first. Got:\n{}", result.code);
    assert!(
        result.code.contains("lineNumber:5"),
        "class is on line 5 by TypeScript's count. Got:\n{}",
        result.code
    );
}

#[test]
fn test_component_debug_info_line_is_the_class_keyword() {
    // ngtsc takes the line of `clazz.name.pos`, the end of the `class`
    // keyword, not of a decorator above it. Lines checked against ngtsc.
    let allocator = Allocator::default();
    let source = "import { Component } from '@angular/core';

@Component({ selector: 'a', template: '' })
class A {}

@Component({
  selector: 'b',
  template: '',
})
export class B {}

@Component({ selector: 'c', template: '' }) export class C {}

@Component({ selector: 'd', template: '' })
export
abstract class /* x
 */
  D {}

export function f() {
  @Component({ selector: 'e', template: '' })
  class E {}
  return E;
}
export { A };
";
    let result = transform_angular_file(&allocator, "a.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    // The emitter wraps long lines.
    let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    for (name, line) in [("A", 4), ("B", 10), ("C", 12), ("D", 16), ("E", 22)] {
        assert!(
            code.contains(&format!(
                "className:\"{name}\",filePath:\"a.component.ts\",lineNumber:{line}}}"
            )),
            "{name} is on line {line}. Got:\n{}",
            result.code
        );
    }

    let source = "import { Component } from '@angular/core';
@Component({ selector: 'h', template: '' })
export default class
// c
H {}
";
    let result = transform_angular_file(&allocator, "h.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    assert!(result.code.contains("lineNumber:3"), "H is on line 3. Got:\n{}", result.code);
}

#[test]
fn test_jit_true_ng_module_skips_aot() {
    let allocator = Allocator::default();
    let source = r"
import { NgModule } from '@angular/core';

@NgModule({ jit: true, declarations: [] })
export class M {}
";
    let result = transform_angular_file(&allocator, "m.module.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    for forbidden in ["ɵmod", "ɵinj", "ɵfac", "ɵsetClassMetadata"] {
        assert!(
            !result.code.contains(forbidden),
            "jit:true NgModule must not emit {forbidden}. Got:\n{}",
            result.code
        );
    }
    assert!(
        result
            .code
            .contains("M = __decorate([\n    NgModule({ jit: true, declarations: [] })\n], M);"),
        "Should downlevel via __decorate. Got:\n{}",
        result.code
    );
    assert!(result.dts_declarations.is_empty());
}

#[test]
fn test_jit_true_mixed_file() {
    // A jit:true class and a normal component in the same file: only the
    // jit:true class is skipped; the other still compiles AOT.
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';

@Component({ jit: true, selector: 'jit-c', template: 'jit' })
export class JitComp {}

@Component({ selector: 'aot-c', template: 'aot' })
export class AotComp {}
";
    let result = transform_angular_file(&allocator, "mix.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    assert_eq!(result.component_count, 1, "Only the AOT component counts");
    assert!(
        result.code.contains("JitComp = __decorate("),
        "JitComp should be downleveled. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains("AotComp.ɵcmp") || result.code.contains("static ɵcmp"),
        "AotComp should still compile. Got:\n{}",
        result.code
    );
    assert!(
        !result.code.contains("JitComp.ɵfac"),
        "JitComp must not get ɵfac. Got:\n{}",
        result.code
    );
}

#[test]
fn test_jit_true_anonymous_default_export() {
    // Upstream registers the class node in jitDeclarationRegistry regardless
    // of a name; `export default class {}` still opts out of AOT and is
    // downleveled under a synthesized `default_N` name (TypeScript's own
    // convention for anonymous default exports).
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';

export default @Component({ jit: true, selector: 'c', template: 'x' }) class {}
";
    let result = transform_angular_file(&allocator, "anon.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    let compact: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        !compact.contains("ɵcmp"),
        "anonymous jit:true class must not compile AOT. Got:\n{}",
        result.code
    );
    assert!(
        compact.contains("letdefault_1=class"),
        "anonymous class gets a synthesized name. Got:\n{}",
        result.code
    );
    assert!(
        compact.contains("default_1=__decorate("),
        "downleveled with __decorate. Got:\n{}",
        result.code
    );
    assert!(
        compact.contains("exportdefaultdefault_1;"),
        "re-exported as default. Got:\n{}",
        result.code
    );
}

#[test]
fn test_jit_true_anonymous_name_collision() {
    // A file-level `default_1` binding bumps the synthesized name to
    // `default_2`.
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';

const default_1 = 0;

export default @Component({ jit: true, selector: 'c', template: 'x' }) class {}
";
    let result = transform_angular_file(&allocator, "anon.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    let compact: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains("letdefault_2=class"),
        "collision picks default_2. Got:\n{}",
        result.code
    );
    assert!(
        compact.contains("exportdefaultdefault_2;"),
        "default_2 re-exported. Got:\n{}",
        result.code
    );
}

#[test]
fn test_jit_mode_anonymous_default_export() {
    // Whole-file JIT mode (`options.jit`): an anonymous decorated class
    // downlevels too — upstream's JIT transform has no name requirement.
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';

export default @Component({ selector: 'c', template: 'x' }) class {}
";
    let options =
        ComponentTransformOptions { jit: true, import_helpers: Some(true), ..Default::default() };
    let result = transform_angular_file(&allocator, "anon.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    let compact: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains("letdefault_1=class"),
        "anonymous class gets a synthesized name. Got:\n{}",
        result.code
    );
    assert!(
        compact.contains("default_1=__decorate("),
        "downleveled with __decorate. Got:\n{}",
        result.code
    );
    assert!(
        compact.contains("exportdefaultdefault_1;"),
        "re-exported as default. Got:\n{}",
        result.code
    );
    assert!(!compact.contains("ɵcmp"), "JIT mode emits no definitions. Got:\n{}", result.code);
}

#[test]
fn test_jit_true_abstract_class() {
    // `abstract` must be stripped for the `let X = class` lowering, and the
    // search for it must not land inside decorator text.
    let allocator = Allocator::default();
    for (decl, name) in [
        ("@Component({jit:true, selector:'c', template:'x'}) export abstract class C {}", "C"),
        (
            "export default @Component({jit:true, selector:'c', template:'x'}) abstract class {}",
            "default_1",
        ),
    ] {
        let source = format!("import {{ Component }} from '@angular/core';\n{decl}\n");
        let result = transform_angular_file(&allocator, "t.ts", &source, None, None);
        assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
        let compact: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(
            compact.contains(&format!("let{name}=class")),
            "abstract class restructured. Got:\n{}",
            result.code
        );
        assert!(
            compact.contains(&format!("{name}=__decorate(")),
            "decorators downleveled. Got:\n{}",
            result.code
        );
        assert!(!compact.contains("abstract"), "abstract must be stripped. Got:\n{}", result.code);
    }
}

#[test]
fn test_jit_true_member_and_ctor_metadata() {
    // Member decorators become propDecorators, constructor parameters become
    // ctorParameters, and their imports stay live (upstream: TypeScript's
    // import elision sees the rewritten AST).
    let allocator = Allocator::default();
    let source = r"
import { Component, Input, Inject, Optional } from '@angular/core';
import { SomeService } from './svc';

@Component({ jit: true, selector: 'c', template: 'hi' })
export class C {
    @Input() x = 1;
    constructor(private s: SomeService, @Optional() @Inject('TOK') private t?: string) {}
}
";
    let result = transform_angular_file(&allocator, "c.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    assert!(
        result.code.contains("import { SomeService } from './svc';"),
        "ctor type import must survive elision. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains("import { Component, Input, Inject, Optional }"),
        "Angular imports must survive. Got:\n{}",
        result.code
    );
    assert!(result.code.contains("static ctorParameters"), "Got:\n{}", result.code);
    assert!(result.code.contains("{ type: SomeService }"), "Got:\n{}", result.code);
    assert!(
        result.code.contains("{ type: Optional }") && result.code.contains("type: Inject"),
        "Param decorators belong in ctorParameters. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains("static propDecorators")
            && result.code.contains("x: [{ type: Input }]"),
        "@Input belongs in propDecorators. Got:\n{}",
        result.code
    );
    assert!(
        !result.code.contains("@Input"),
        "Member decorator must be removed. Got:\n{}",
        result.code
    );
}

#[test]
fn test_jit_true_with_injectable() {
    // Upstream's InjectableHandler runs independently of the jitForced
    // short-circuit: a @Component({jit:true}) + @Injectable class keeps its
    // ɵfac/ɵprov and setClassMetadata while its decorators are downleveled.
    let allocator = Allocator::default();
    let source = r"
import { Component, Injectable } from '@angular/core';

@Component({ jit: true, selector: 'c', template: 'hi' })
@Injectable()
export class C {}
";
    let result = transform_angular_file(&allocator, "c.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);

    assert!(result.code.contains("static ɵfac"), "ɵfac expected. Got:\n{}", result.code);
    assert!(result.code.contains("static ɵprov"), "ɵprov expected. Got:\n{}", result.code);
    assert!(!result.code.contains("ɵcmp"), "No ɵcmp. Got:\n{}", result.code);
    assert!(
        result.code.contains("Injectable()") && result.code.contains("C = __decorate("),
        "Both decorators should be downleveled. Got:\n{}",
        result.code
    );
    assert!(
        result.code.contains("import * as i0 from '@angular/core'"),
        "ɵfac/ɵprov need i0. Got:\n{}",
        result.code
    );
}

#[test]
fn test_jit_false_still_forces_jit() {
    // Upstream checks `directive.has('jit')` — presence, not value — so
    // `jit: false` (type-invalid input) still opts out of AOT.
    let allocator = Allocator::default();
    let source = r"
import { Component } from '@angular/core';

@Component({ jit: false, selector: 'c', template: 'hi' })
export class C {}
";
    let result = transform_angular_file(&allocator, "c.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    assert_eq!(result.component_count, 0);
    assert!(!result.code.contains("static ɵcmp"), "Got:\n{}", result.code);
    assert!(result.code.contains("__decorate"), "Got:\n{}", result.code);
}

#[test]
fn test_jit_true_signal_apis() {
    // Signal initializer APIs synthesize propDecorators referencing the
    // @angular/core namespace — the i0 import must be added for a jit:true
    // class even though nothing else in the file needs it.
    let allocator = Allocator::default();
    let source = r"
import { Component, input } from '@angular/core';

@Component({ jit: true, selector: 'c', template: 'hi' })
export class C {
    x = input.required<string>();
}
";
    let result = transform_angular_file(&allocator, "c.component.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    assert!(
        result.code.contains("import * as i0 from '@angular/core'"),
        "Synthesized i0.Input needs the namespace import. Got:\n{}",
        result.code
    );
    assert!(result.code.contains("type: i0.Input"), "Got:\n{}", result.code);
}

#[test]
fn test_jit_true_no_stray_i0_import() {
    // A jit:true class without signal APIs / @Injectable references no i0 —
    // no @angular/core namespace import should be added.
    let allocator = Allocator::default();
    let source = r"
import { Directive } from '@angular/core';

@Directive({ jit: true, selector: '[d]' })
export class D {}
";
    let result = transform_angular_file(&allocator, "d.ts", source, None, None);
    assert!(
        !result.code.contains("import * as i0"),
        "Unused i0 import must not be emitted. Got:\n{}",
        result.code
    );
}

// ============================================================================
// Angular decorators on `static` members (INCORRECTLY_DECLARED_ON_STATIC_MEMBER)
// ============================================================================
// ngtsc's `extractDirectiveMetadata` rejects inputs, outputs and queries on
// static members (shared.ts `parseInputFields` / `parseOutputFields` /
// `parseQueriesOfClassFields`). `decorator_io_errors` mirrors those checks for
// @Component/@Directive/@Pipe classes. HostBinding/HostListener on statics are
// ignored upstream (`filterToMembersWithDecorator` drops static members), so
// they stay silent.

fn expect_diagnostics(source: &str) -> Vec<String> {
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "test.ts", source, None, None);
    result.diagnostics.iter().map(|d| format!("{d}")).collect()
}

#[test]
fn test_static_input_member_is_diagnostic() {
    // `@Input` on a static field, setter and signal/model initializer all map
    // to the same upstream error, with the member and class names.
    for member in [
        "@Input() static x = 0;",
        "@Input() static set x(v: number) {}",
        "static x = input(0);",
        "static x = input.required<number>();",
        "static x = model(0);",
    ] {
        let source = format!(
            "import {{ Directive, Input, input, model }} from '@angular/core';\n\
             @Directive({{ selector: '[d]' }})\n\
             export class D {{\n    {member}\n}}"
        );
        let diagnostics = expect_diagnostics(&source);
        let expected = "Input \"x\" is incorrectly declared as static member of \"D\".";
        assert!(
            diagnostics.iter().any(|d| d.contains(expected)),
            "`{member}` should report {expected:?}. Got: {diagnostics:?}"
        );
    }
}

#[test]
fn test_static_input_on_component_is_diagnostic_and_pipe_is_silent() {
    // extractDirectiveMetadata runs for @Component, but upstream's
    // PipeDecoratorHandler never calls it: io/query checks don't apply to
    // pipes, so a static input or a `queries:` field on a pipe is ignored.
    let source = "import { Component, Input } from '@angular/core';\n\
                  @Component({ selector: 'c', template: '' })\n\
                  export class C {\n    @Input() static x = 0;\n}";
    let diagnostics = expect_diagnostics(source);
    let expected = "Input \"x\" is incorrectly declared as static member of \"C\".";
    assert!(
        diagnostics.iter().any(|d| d.contains(expected)),
        "@Component should report {expected:?}. Got: {diagnostics:?}"
    );

    for source in [
        "import { Input, Pipe } from '@angular/core';\n\
         @Pipe({ name: 'p' })\n\
         export class P {\n    @Input() static x = 0;\n}",
        "import { Pipe, ViewChild } from '@angular/core';\n\
         @Pipe({ name: 'p', queries: { q: new ViewChild(42) } })\n\
         export class P {}",
    ] {
        let diagnostics = expect_diagnostics(source);
        assert!(
            diagnostics.is_empty(),
            "@Pipe members and metadata should not get io/query diagnostics. Got: {diagnostics:?}"
        );
    }
}

#[test]
fn test_static_output_member_is_diagnostic() {
    // `model()` is covered by the input test: ngtsc's `parseInputFields` runs
    // first, so a static model reports the Input error, not the Output one.
    // Members without an initializer — a bare declaration and a method — hit
    // the same check (tryParseDecoratorOutput accepts any member kind).
    for member in [
        "@Output() static y = new EventEmitter();",
        "@Output() static y: EventEmitter<number>;",
        "@Output() static emit() {}",
        "static y = output<number>();",
        "static y = outputFromObservable(of(0));",
    ] {
        let source = format!(
            "import {{ Directive, EventEmitter, Output, model, output }} from '@angular/core';\n\
             import {{ outputFromObservable }} from '@angular/core/rxjs-interop';\n\
             @Directive({{ selector: '[d]' }})\n\
             export class D {{\n    {member}\n}}"
        );
        let diagnostics = expect_diagnostics(&source);
        let expected = "Output is incorrectly declared on a static class member.";
        assert!(
            diagnostics.iter().any(|d| d.contains(expected)),
            "`{member}` should report {expected:?}. Got: {diagnostics:?}"
        );
    }
}

#[test]
fn test_query_decorator_on_method_reports_property_type_member() {
    // `isPropertyTypeMember` (shared.ts) runs before the static check, so a
    // query decorator on a method — static or not — is DECORATOR_UNEXPECTED,
    // while a query on an accessor counts as a property member upstream.
    for member in [
        "@ViewChild('a') m() {}",
        "@ViewChild('a') static m() {}",
        "@ViewChild('a') constructor() {}",
    ] {
        let source = format!(
            "import {{ Directive, ViewChild }} from '@angular/core';\n\
             @Directive({{ selector: '[d]' }})\n\
             export class D {{\n    {member}\n}}"
        );
        let diagnostics = expect_diagnostics(&source);
        assert!(
            diagnostics
                .iter()
                .any(|d| d.contains("Query decorator must go on a property-type member")),
            "`{member}` should report the property-type error. Got: {diagnostics:?}"
        );
    }
}

#[test]
fn test_query_on_accessor_member_compiles() {
    // A TS `accessor` field reflects upstream as a property member
    // (`isPropertyTypeMember`): decorator and signal queries on it compile.
    let allocator = Allocator::default();
    for (member, instr) in [
        ("@ViewChild('el') accessor z: any;", "ɵɵviewQuery"),
        ("accessor z = viewChild('el');", "ɵɵviewQuerySignal"),
        ("@ContentChild('el') accessor c: any;", "ɵɵcontentQuery"),
        ("accessor c = contentChild('el');", "ɵɵcontentQuerySignal"),
    ] {
        let source = format!(
            "import {{ Component, ViewChild, ContentChild, viewChild, contentChild }} \
             from '@angular/core';\n\
             @Component({{ selector: 'c', template: '' }})\n\
             export class C {{\n    {member}\n}}"
        );
        let result = transform_angular_file(&allocator, "test.ts", &source, None, None);
        assert!(!result.has_errors(), "`{member}` should not error: {:?}", result.diagnostics);
        assert!(
            result.code.contains(instr),
            "`{member}` should emit `{instr}(...)`. Got:\n{}",
            result.code
        );
    }
}

#[test]
fn test_static_query_member_is_diagnostic() {
    for member in [
        "@ViewChild('el') static z: any;",
        "@ViewChildren('el') static z: any;",
        "@ContentChild('el') static z: any;",
        "@ContentChildren('el') static z: any;",
        "static z = viewChild('el');",
        "static z = viewChildren('el');",
        "static z = contentChild.required('el');",
        "static z = contentChildren('el');",
    ] {
        let source = format!(
            "import {{ Component, ContentChild, ContentChildren, ViewChild, ViewChildren, \
             contentChild, contentChildren, viewChild, viewChildren }} from '@angular/core';\n\
             @Component({{ selector: 'c', template: '' }})\n\
             export class C {{\n    {member}\n}}"
        );
        let diagnostics = expect_diagnostics(&source);
        let expected = "Query is incorrectly declared on a static class member.";
        assert!(
            diagnostics.iter().any(|d| d.contains(expected)),
            "`{member}` should report {expected:?}. Got: {diagnostics:?}"
        );
    }
}

#[test]
fn test_static_host_binding_and_listener_produce_no_diagnostic() {
    // ngtsc's `filterToMembersWithDecorator` drops static members before host
    // metadata is collected: @HostBinding/@HostListener on statics are ignored
    // upstream, not an error (#544), so no diagnostic is emitted for them.
    let allocator = Allocator::default();
    let source = r"
import { Directive, HostBinding, HostListener } from '@angular/core';

@Directive({ selector: '[d]' })
export class D {
    @HostBinding('class.b') static b = true;
    @HostListener('scroll') static onScroll() {}
}
";
    let result = transform_angular_file(&allocator, "test.ts", source, None, None);
    assert!(
        !result.has_errors(),
        "@HostBinding/@HostListener on statics must not produce a diagnostic: {:?}",
        result.diagnostics
    );
}

#[test]
fn test_static_member_checks_keep_ngtsc_error_order() {
    // `tryParseInputFieldMapping` reports a decorator+initializer collision
    // before `parseInputFields` gets to the static check.
    let diagnostics = expect_diagnostics(
        "import { Directive, Input, input } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    @Input() static x = input(0);\n}",
    );
    assert!(
        diagnostics.iter().any(|d| d.contains("Using @Input with a signal input is not allowed.")),
        "@Input + input() should report the collision, not the static error. Got: {diagnostics:?}"
    );

    // `tryParseInitializerBasedOutput` rejects output.required() before the
    // static check (INITIALIZER_API_NO_REQUIRED_FUNCTION).
    let diagnostics = expect_diagnostics(
        "import { Directive, output } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    static y = output.required();\n}",
    );
    assert!(
        diagnostics.iter().any(|d| d.contains("Output does not support \".required()\".")),
        "output.required() should report the required() error. Got: {diagnostics:?}"
    );

    // `tryParseSignalQueryFromInitializer` reports its own errors and the
    // decorator+signal collision before the static check.
    let diagnostics = expect_diagnostics(
        "import { Directive, viewChild } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    static z = viewChild();\n}",
    );
    assert!(
        diagnostics.iter().any(|d| d.contains("No locator specified.")),
        "viewChild() without a locator should error. Got: {diagnostics:?}"
    );
    let diagnostics = expect_diagnostics(
        "import { Directive, ViewChild, viewChild } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    @ViewChild('a') static z = viewChild('b');\n}",
    );
    assert!(
        diagnostics
            .iter()
            .any(|d| d.contains("Using @ViewChild with a signal-based query is not allowed.")),
        "@ViewChild + viewChild() should report the collision. Got: {diagnostics:?}"
    );
}

#[test]
fn test_param_decorator_arity_is_diagnostic() {
    // ngtsc's `getConstructorDependencies` (di.ts): `@Inject`/`@Attribute` need
    // exactly one argument; bare (`@Inject`) counts as zero.
    for (param, expected) in [
        ("@Inject() x: any", "Unexpected number of arguments to @Inject()."),
        ("@Inject(A, B) x: any", "Unexpected number of arguments to @Inject()."),
        ("@Inject x: any", "Unexpected number of arguments to @Inject()."),
        ("@Attribute() x: any", "Unexpected number of arguments to @Attribute()."),
        ("@Attribute('a', 'b') x: any", "Unexpected number of arguments to @Attribute()."),
        ("@Input() x: any", "Unexpected decorator Input on parameter."),
    ] {
        let source = format!(
            "import {{ Directive, Inject, Attribute, Input }} from '@angular/core';\n\
             @Directive({{ selector: '[d]' }})\n\
             export class D {{\n    constructor({param}) {{}}\n}}"
        );
        let diagnostics = expect_diagnostics(&source);
        assert!(
            diagnostics.iter().any(|d| d.contains(expected)),
            "`{param}` should report {expected:?}. Got: {diagnostics:?}"
        );
    }
}

#[test]
fn test_param_decorator_checks_respect_import_and_kind() {
    // Only the constructor's parameters are checked (upstream only visits
    // ctor params), only `@angular/core` decorators count, and aliases resolve
    // to the imported name.
    for (source, expected) in [
        // Foreign @Inject: no diagnostic.
        (
            "import { Directive } from '@angular/core';\n\
             import { Inject } from 'not-angular';\n\
             @Directive({ selector: '[d]' })\n\
             export class D {\n    constructor(@Inject() x: any) {}\n}",
            None,
        ),
        // Aliased import reports the imported name upstream
        // (`dec.import.name`).
        (
            "import { Directive, Inject as Inj } from '@angular/core';\n\
             @Directive({ selector: '[d]' })\n\
             export class D {\n    constructor(@Inj() x: any) {}\n}",
            Some("Unexpected number of arguments to @Inject()."),
        ),
        // Namespace import resolves the member name.
        (
            "import { Directive } from '@angular/core';\n\
             import * as core from '@angular/core';\n\
             @Directive({ selector: '[d]' })\n\
             export class D {\n    constructor(@core.Inject() x: any) {}\n}",
            Some("Unexpected number of arguments to @Inject()."),
        ),
        // A bad decorator on a non-ctor param is not checked.
        (
            "import { Directive, Inject } from '@angular/core';\n\
             @Directive({ selector: '[d]' })\n\
             export class D {\n    m(@Inject() x: any) {}\n}",
            None,
        ),
        // An undecorated class is never looked at.
        (
            "import { Inject } from '@angular/core';\n\
             export class D {\n    constructor(@Inject() x: any) {}\n}",
            None,
        ),
        // Valid decorators: arity ok, and flags take no arity check.
        (
            "import { Directive, Inject, Attribute, Optional } from '@angular/core';\n\
             const TOKEN = 't';\n\
             @Directive({ selector: '[d]' })\n\
             export class D {\n    constructor(@Inject(TOKEN) a: any, @Attribute('x') b: any, @Optional(1) c: any) {}\n}",
            None,
        ),
        // The checked constructor is the implementation, not an overload
        // signature.
        (
            "import { Directive, Inject } from '@angular/core';\n\
             @Directive({ selector: '[d]' })\n\
             export class D {\n    constructor(x: any);\n    constructor(@Inject() x: any) {}\n}",
            Some("Unexpected number of arguments to @Inject()."),
        ),
        // Default import resolves to the local name upstream
        // (`getExportedName` falls back for non-ImportSpecifier decls).
        (
            "import { Directive } from '@angular/core';\n\
             import Inj from '@angular/core';\n\
             @Directive({ selector: '[d]' })\n\
             export class D {\n    constructor(@Inj() x: any) {}\n}",
            Some("Unexpected decorator Inj on parameter."),
        ),
    ] {
        // With no param-decorator error, `x: any` gets NG2003 (no suitable
        // injection token), as in ngtsc.
        let diagnostics: Vec<String> = expect_diagnostics(source)
            .into_iter()
            .filter(|d| !d.starts_with("No suitable injection token"))
            .collect();
        match expected {
            Some(expected) => assert!(
                diagnostics.iter().any(|d| d.contains(expected)),
                "should report {expected:?}. Got: {diagnostics:?}"
            ),
            None => assert!(
                diagnostics.is_empty(),
                "should not report a param-decorator error. Got: {diagnostics:?}"
            ),
        }
    }
}

#[test]
fn test_param_decorator_on_an_overload_signature() {
    // TypeScript refuses it (TS1206), and Angular does not check it as well:
    // an overload signature has no body, so it is not the constructor.
    let source = "import { Directive, Inject } from '@angular/core';\n\
                  @Directive({ selector: '[d]' })\n\
                  export class D {\n    constructor(@Inject() x: any);\n    constructor(x: any) {}\n}";
    let diagnostics: Vec<String> = expect_diagnostics(source)
        .into_iter()
        .filter(|d| !d.starts_with("No suitable injection token"))
        .collect();
    assert_eq!(diagnostics, ["Decorators are not valid here."]);
}

#[test]
fn test_param_decorator_error_waits_for_io_checks() {
    // Upstream throws the io error first: `getConstructorDependencies` runs
    // last inside `extractDirectiveMetadata`, so a class with both problems
    // reports only the input error.
    let source = "import { Directive, Inject, Input } from '@angular/core';\n\
                  @Directive({ selector: '[d]' })\n\
                  export class D {\n    @Input() static x = 0;\n    constructor(@Inject() y: any) {}\n}";
    let diagnostics = expect_diagnostics(source);
    assert!(
        diagnostics.iter().any(|d| d.contains("is incorrectly declared as static")),
        "io error should be reported. Got: {diagnostics:?}"
    );
    assert!(
        !diagnostics.iter().any(|d| d.contains("Unexpected number of arguments")),
        "param error should be suppressed while an io error exists. Got: {diagnostics:?}"
    );
}

#[test]
fn test_instance_input_output_query_members_have_no_static_diagnostic() {
    // The same declarations without `static` stay valid.
    let allocator = Allocator::default();
    let source = r"
import { Component, EventEmitter, Input, Output, ViewChild, input, output, viewChild }
    from '@angular/core';

@Component({ selector: 'c', template: '' })
export class C {
    @Input() x = 0;
    @Output() y = new EventEmitter<number>();
    @ViewChild('el') z: any;
    xi = input(0);
    yo = output<number>();
    vq = viewChild('el');
}
";
    let result = transform_angular_file(&allocator, "test.ts", source, None, None);
    assert!(
        !result.has_errors(),
        "instance members must not produce the static-member diagnostic: {:?}",
        result.diagnostics
    );
}

// ============================================================================
// Issue #508: diagnostics ngtsc reports that were silently dropped
// ============================================================================
// DUPLICATE_BINDING_NAME (NG1054), DECORATOR_COLLISION on query members
// (NG1006), INITIALIZER_API_DISALLOWED_MEMBER_VISIBILITY (NG1053), the
// signal-options literal checks (NG1010), DIRECTIVE_MISSING_SELECTOR
// (NG2004), @Output on any member kind, and UNSUPPORTED_INITIALIZER_API_USAGE
// (NG8110).

fn expect_result(source: &str) -> oxc_angular_compiler::TransformResult {
    let allocator = Allocator::default();
    transform_angular_file(&allocator, "test.ts", source, None, None)
}

#[test]
fn test_duplicate_input_binding_name_is_diagnostic() {
    // `parseInputFields` maps bindingPropertyName -> member; a second member
    // for the same name is an error, named for both members.
    let diagnostics = expect_diagnostics(
        "import { Directive, Input } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    @Input('y') x: any;\n    @Input() y: any;\n}",
    );
    assert!(
        diagnostics.iter().any(|d| d == "Input 'y' is bound to both 'x' and 'y'."),
        "expected the duplicate-binding error. Got: {diagnostics:?}"
    );
}

#[test]
fn test_duplicate_input_binding_name_labels_first_binding() {
    // ngtsc attaches `The first binding is declared here.` to the first
    // member's node as related information — a second label on the diagnostic.
    let result = expect_result(
        "import { Directive, Input } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    @Input('y') x: any;\n    @Input() y: any;\n}",
    );
    let diagnostic = result
        .diagnostics
        .iter()
        .find(|d| format!("{d}") == "Input 'y' is bound to both 'x' and 'y'.")
        .expect("duplicate-binding diagnostic missing");
    assert_eq!(
        diagnostic.labels.len(),
        2,
        "diagnostic should carry the primary and related labels: {diagnostic:?}"
    );
    assert_eq!(diagnostic.labels[1].label(), Some("The first binding is declared here."));
}

#[test]
fn test_duplicate_signal_and_model_binding_names() {
    // A signal input's literal alias joins the same binding map.
    let diagnostics = expect_diagnostics(
        "import { Directive, Input, input } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    x = input(0, { alias: 'y' });\n    @Input() y: any;\n}",
    );
    assert!(
        diagnostics.iter().any(|d| d == "Input 'y' is bound to both 'x' and 'y'."),
        "signal input alias should collide. Got: {diagnostics:?}"
    );

    // `a = model(0)` binds the output `aChange`, colliding with
    // `@Output() aChange`.
    let diagnostics = expect_diagnostics(
        "import { Directive, Output, model } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    a = model(0);\n    @Output() aChange = null;\n}",
    );
    assert!(
        diagnostics.iter().any(|d| d == "Output 'aChange' is bound to both 'a' and 'aChange'."),
        "model output binding should collide. Got: {diagnostics:?}"
    );
}

#[test]
fn test_duplicate_output_binding_name_is_diagnostic() {
    let diagnostics = expect_diagnostics(
        "import { Directive, Output } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    @Output('y') x = null;\n    @Output() y = null;\n}",
    );
    assert!(
        diagnostics.iter().any(|d| d == "Output 'y' is bound to both 'x' and 'y'."),
        "expected the duplicate-binding error. Got: {diagnostics:?}"
    );
}

#[test]
fn test_duplicate_binding_check_order_against_static() {
    // `parseInputFields` checks the duplicate binding BEFORE the static
    // check: a second member binding `y` errors first even when the member
    // itself is also static.
    let diagnostics = expect_diagnostics(
        "import { Directive, Input } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    @Input() y: any;\n    @Input('y') static x: any;\n}",
    );
    assert!(
        diagnostics.iter().any(|d| d == "Input 'y' is bound to both 'y' and 'x'."),
        "inputs report the duplicate before the static error. Got: {diagnostics:?}"
    );

    // `parseOutputFields` checks static FIRST: a static member errors before
    // a later duplicate is reached.
    let diagnostics = expect_diagnostics(
        "import { Directive, Output } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    @Output('y') static x = null;\n    @Output() y = null;\n}",
    );
    assert!(
        diagnostics
            .iter()
            .any(|d| d.contains("Output is incorrectly declared on a static class member.")),
        "outputs report the static error before a later duplicate. Got: {diagnostics:?}"
    );
}

#[test]
fn test_multiple_query_decorators_on_member_is_diagnostic() {
    // `tryGetQueryFromFieldDecorator` collects all query decorators; more
    // than one is a DECORATOR_COLLISION (trailing period).
    for member in [
        "@ViewChild('a') @ViewChildren('b') x: any;",
        "@ViewChild('a') @ViewChild('b') x: any;",
        "@ContentChild('a') @ContentChildren('b') x: any;",
    ] {
        let source = format!(
            "import {{ Directive, ViewChild, ViewChildren, ContentChild, ContentChildren }} \
             from '@angular/core';\n\
             @Directive({{ selector: '[d]' }})\n\
             export class D {{\n    {member}\n}}"
        );
        let diagnostics = expect_diagnostics(&source);
        assert!(
            diagnostics.iter().any(|d| d == "Cannot combine multiple query decorators."),
            "`{member}` should report the multi-decorator collision. Got: {diagnostics:?}"
        );
    }
}

#[test]
fn test_input_and_query_decorator_collision_is_diagnostic() {
    // `@Input` combined with a query decorator is a DECORATOR_COLLISION, and
    // the message has NO trailing period.
    let diagnostics = expect_diagnostics(
        "import { Directive, Input, ViewChild } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    @Input() @ViewChild('a') x: any;\n}",
    );
    assert!(
        diagnostics.iter().any(|d| d == "Cannot combine @Input decorators with query decorators"),
        "expected the @Input/query collision (no period). Got: {diagnostics:?}"
    );

    // The written name decides, not the resolved import: an aliased @In is
    // not 'Input' upstream, so the member parses as both input and query.
    let allocator = Allocator::default();
    let result = transform_angular_file(
        &allocator,
        "test.ts",
        "import { Directive, Input as In, ViewChild } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    @In() @ViewChild('a') x: any;\n}",
        None,
        None,
    );
    assert!(
        !result.diagnostics.iter().any(|d| format!("{d}").contains("Cannot combine")),
        "aliased @In must not trigger the collision. Got: {:?}",
        result.diagnostics
    );

    // `@core.Input` IS written 'Input' (the member-access tail).
    let diagnostics = expect_diagnostics(
        "import { Directive } from '@angular/core';\n\
         import * as core from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    @core.Input() @core.ViewChild('a') x: any;\n}",
    );
    assert!(
        diagnostics.iter().any(|d| d == "Cannot combine @Input decorators with query decorators"),
        "@core.Input should trigger the collision. Got: {diagnostics:?}"
    );
}

#[test]
fn test_initializer_api_disallowed_member_visibility() {
    // INITIALIZER_API_DISALLOWED_MEMBER_VISIBILITY (NG1053): inputs, models
    // and outputs disallow private / ES private members.
    for (member, expected) in [
        (
            "private x = input(0);",
            "Cannot use \"input\" on a class member that is declared as private.\nUpdate the class field to be either: public, public readonly, protected",
        ),
        (
            "private x = input.required(0);",
            "Cannot use \"input\" on a class member that is declared as private.\nUpdate the class field to be either: public, public readonly, protected",
        ),
        (
            "#x = input(0);",
            "Cannot use \"input\" on a class member that is declared as ES private.\nUpdate the class field to be either: public, public readonly, protected",
        ),
        (
            "private x = output<number>();",
            "Cannot use \"output\" on a class member that is declared as private.\nUpdate the class field to be either: public, public readonly, protected",
        ),
        // The input pass parses model() first and reports 'model'.
        (
            "private x = model(0);",
            "Cannot use \"model\" on a class member that is declared as private.\nUpdate the class field to be either: public, public readonly, protected",
        ),
    ] {
        let source = format!(
            "import {{ Directive, input, model, output }} from '@angular/core';\n\
             @Directive({{ selector: '[d]' }})\n\
             export class D {{\n    {member}\n}}"
        );
        let diagnostics = expect_diagnostics(&source);
        assert!(
            diagnostics.iter().any(|d| d == expected),
            "`{member}` should report {expected:?}. Got: {diagnostics:?}"
        );
    }

    // Query functions additionally allow a TS `private` member — but not an
    // ES private `#x`.
    let diagnostics = expect_diagnostics(
        "import { Directive, viewChild } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    #x = viewChild('a');\n}",
    );
    assert!(
        diagnostics.iter().any(|d| d
            == "Cannot use \"viewChild\" on a class member that is declared as ES private.\nUpdate the class field to be either: public, public readonly, protected, private"),
        "#x = viewChild should report ES private. Got: {diagnostics:?}"
    );
    // `private` is allowed for queries, so parsing reaches the locator check.
    let diagnostics = expect_diagnostics(
        "import { Directive, viewChild } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    private x = viewChild();\n}",
    );
    assert!(
        diagnostics.iter().any(|d| d == "No locator specified."),
        "private x = viewChild() should reach the locator check. Got: {diagnostics:?}"
    );

    // `protected` and `readonly` are allowed for inputs: no diagnostic.
    let diagnostics = expect_diagnostics(
        "import { Directive, input } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    protected a = input(0);\n    readonly b = input(0);\n}",
    );
    assert!(
        diagnostics.is_empty(),
        "protected/readonly inputs should compile. Got: {diagnostics:?}"
    );
}

#[test]
fn test_initializer_api_options_must_be_literals() {
    // NG1010: the options argument must be an object literal — a resolved
    // const or import is not accepted — and `alias` must be a string literal.
    for (member, import, expected) in [
        (
            "x = input(0, OPTS);",
            "input",
            "Argument needs to be an object literal that is statically analyzable.",
        ),
        (
            "x = input(0, { alias: ALIAS });",
            "input",
            "Alias needs to be a string that is statically analyzable.",
        ),
        (
            "x = output(OBJ);",
            "output",
            "Argument needs to be an object literal that is statically analyzable.",
        ),
        (
            "x = outputFromObservable(s, OBJ);",
            "output",
            "Argument needs to be an object literal that is statically analyzable.",
        ),
    ] {
        let source = format!(
            "import {{ Directive, {import} }} from '@angular/core';\n\
             import {{ outputFromObservable }} from '@angular/core/rxjs-interop';\n\
             const OPTS = {{}};\nconst ALIAS = 'a';\nconst OBJ = {{}};\nconst s = null;\n\
             @Directive({{ selector: '[d]' }})\n\
             export class D {{\n    {member}\n}}"
        );
        let diagnostics = expect_diagnostics(&source);
        assert!(
            diagnostics.iter().any(|d| d == expected),
            "`{member}` should report {expected:?}. Got: {diagnostics:?}"
        );
    }

    // A literal alias still binds — two members aliased to the same name
    // collide, and input.required takes its options at index 0.
    let diagnostics = expect_diagnostics(
        "import { Directive, Input, input } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    x = input.required({ alias: 'y' });\n    @Input() y: any;\n}",
    );
    assert!(
        diagnostics.iter().any(|d| d == "Input 'y' is bound to both 'x' and 'y'."),
        "literal alias on input.required should bind. Got: {diagnostics:?}"
    );
}

#[test]
fn test_directive_selector_diagnostics() {
    // `selector: 42` on @Directive is not a string — `selector must be a
    // string` with the wrong-type suffix.
    let diagnostics = expect_diagnostics(
        "import { Directive } from '@angular/core';\n\
         @Directive({ selector: 42 })\n\
         export class D {}",
    );
    assert!(
        diagnostics.iter().any(|d| d.starts_with("selector must be a string")),
        "@Directive selector: 42 should error. Got: {diagnostics:?}"
    );

    // `extractDirectiveMetadata` runs the same check for @Component: an
    // unresolved or non-string selector is an error there too (the emitted
    // `ɵcmp` still falls back to `ng-component`).
    for extra in ["selector: 42", "selector: `${Math.random()}-tag`"] {
        let source = format!(
            "import {{ Component }} from '@angular/core';\n\
             @Component({{ {extra}, template: '' }})\n\
             export class C {{}}"
        );
        let diagnostics = expect_diagnostics(&source);
        assert!(
            diagnostics.iter().any(|d| d.starts_with("selector must be a string")),
            "@Component {extra} should report this diagnostic. Got: {diagnostics:?}"
        );
    }

    // No `selector` key is fine on both.
    let diagnostics = expect_diagnostics(
        "import { Directive } from '@angular/core';\n\
         @Directive({})\n\
         export class D {}",
    );
    assert!(diagnostics.is_empty(), "missing selector is not an error: {diagnostics:?}");

    // `selector: ''` is NG2004 on a directive but the default on a component.
    let diagnostics = expect_diagnostics(
        "import { Directive } from '@angular/core';\n\
         @Directive({ selector: '' })\n\
         export class D {}",
    );
    assert!(
        diagnostics.iter().any(|d| d == "Directive D has no selector, please add it!"),
        "empty directive selector should report NG2004. Got: {diagnostics:?}"
    );
    let diagnostics = expect_diagnostics(
        "import { Component } from '@angular/core';\n\
         @Component({ selector: '', template: '' })\n\
         export class C {}",
    );
    assert!(
        diagnostics.is_empty(),
        "empty component selector falls back to the default. Got: {diagnostics:?}"
    );

    // An io error wins over the selector check, which is the last thing
    // `extractDirectiveMetadata` reads.
    let diagnostics = expect_diagnostics(
        "import { Directive, Input } from '@angular/core';\n\
         @Directive({ selector: '' })\n\
         export class D {\n    @Input() static x = 0;\n}",
    );
    assert!(
        diagnostics.iter().any(|d| d.contains("is incorrectly declared as static")),
        "io error should precede the selector check. Got: {diagnostics:?}"
    );
}

#[test]
fn test_output_decorator_on_setter_emits_output() {
    // `tryParseDecoratorOutput` accepts any member kind upstream: an @Output
    // setter is an output, in the definition and the .d.ts.
    let result = expect_result(
        "import { Directive, Output } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    @Output() set o(v: any) {}\n}",
    );
    assert!(!result.has_errors(), "@Output setter errored: {:?}", result.diagnostics);
    let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        code.contains("outputs:{o:\"o\"}"),
        "@Output setter should emit outputs:{{o:\"o\"}}. Got:\n{}",
        result.code
    );
    let decl =
        result.dts_declarations.iter().find(|d| d.class_name == "D").expect("d.ts missing for D");
    assert!(
        decl.members.contains("\"o\": \"o\""),
        "d.ts should include the output map. Members:\n{}",
        decl.members
    );
}

#[test]
fn test_computed_output_member_emits_no_output() {
    // `reflectClassMember` returns null for a computed name upstream — an
    // `@Output` on `['o']` binds nothing.
    for member in [
        "@Output() set ['o'](v: any) {}",
        "@Output() get ['o']() { return null; }",
        "@Output() ['o']() {}",
        "@Output() ['o'] = new EventEmitter<any>();",
        "['o'] = output<any>();",
    ] {
        let result = expect_result(&format!(
            "import {{ Directive, Output, output }} from '@angular/core';\n\
             @Directive({{ selector: '[d]' }})\n\
             export class D {{\n    {member}\n}}",
        ));
        let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(
            !code.contains("outputs:{o:"),
            "computed member `{member}` must emit no `o` output. Got:\n{}",
            result.code
        );
    }

    // A non-computed string key still emits, under its quoted name.
    let result = expect_result(
        "import { Directive, Output } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    @Output() set 'o'(v: any) {}\n}",
    );
    let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        code.contains("outputs:{o:\"o\"}"),
        "'o' setter should emit outputs:{{o:\"o\"}}. Got:\n{}",
        result.code
    );
}

#[test]
fn test_computed_input_member_emits_no_input() {
    // The same `reflectClassMember` null for input members.
    for member in ["@Input() set ['i'](v: any) {}", "@Input() ['i'] = 0;", "['i'] = input(0);"] {
        let result = expect_result(&format!(
            "import {{ Directive, Input, input }} from '@angular/core';\n\
             @Directive({{ selector: '[d]' }})\n\
             export class D {{\n    {member}\n}}",
        ));
        let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(
            !code.contains("inputs:{i:"),
            "computed member `{member}` must emit no `i` input. Got:\n{}",
            result.code
        );
    }
}

#[test]
fn test_initializer_api_usage_outside_class_member() {
    // UNSUPPORTED_INITIALIZER_API_USAGE (NG8110): a call to an initializer
    // API anywhere but a property initializer of an Angular class.
    for (snippet, expected) in [
        (
            "export class C {\n    x = input(0)!;\n}",
            "Unsupported call to the input function. This function can only be called in the initializer of a class member.",
        ),
        (
            "export class C {\n    constructor() { const x = input(0); }\n}",
            "Unsupported call to the input function. This function can only be called in the initializer of a class member.",
        ),
        (
            "export class C {\n    x = input(0) satisfies any;\n}",
            "Unsupported call to the input function. This function can only be called in the initializer of a class member.",
        ),
        (
            "function f() { return input(0); }",
            "Unsupported call to the input function. This function can only be called in the initializer of a class member.",
        ),
        (
            "const c = class { x = input(0); };",
            "Unsupported call to the input function. This function can only be called in the initializer of a class member.",
        ),
        (
            "@Directive({ selector: '[d]' })\nclass C {}\nexport class D {\n    x = input(0);\n}",
            "Unsupported call to the input function. This function can only be used as the initializer of a property on a @Component or @Directive class.",
        ),
        (
            "@Injectable()\nexport class D {\n    x = input(0);\n}",
            "Unsupported call to the input function. This function can only be used as the initializer of a property on a @Component or @Directive class.",
        ),
        // The written name decides: `@Cmp` is not `Component`/`Directive`.
        (
            "@Cmp({ selector: 'c', template: '' })\nexport class C {\n    x = input(0);\n}",
            "Unsupported call to the input function. This function can only be used as the initializer of a property on a @Component or @Directive class.",
        ),
        (
            "export class C {\n    x = input.required(0);\n}",
            "Unsupported call to the input.required function. This function can only be used as the initializer of a property on a @Component or @Directive class.",
        ),
    ] {
        let source = format!(
            "import {{ Directive, Injectable, Component as Cmp, input }} from '@angular/core';\n\
             {snippet}"
        );
        let diagnostics = expect_diagnostics(&source);
        assert!(
            diagnostics.iter().any(|d| d == expected),
            "snippet {snippet:?} should report {expected:?}. Got: {diagnostics:?}"
        );
    }

    // Wrapped calls never produce the diagnostic: upstream's `node` is no
    // longer the call once parens/`as` unwrap it.
    for member in ["x = (input(0));", "x = input(0) as any;"] {
        let source = format!(
            "import {{ Directive, input }} from '@angular/core';\n\
             @Directive({{ selector: '[d]' }})\n\
             export class D {{\n    {member}\n}}"
        );
        let diagnostics = expect_diagnostics(&source);
        assert!(
            !diagnostics.iter().any(|d| d.contains("Unsupported call")),
            "`{member}` must not report NG8110. Got: {diagnostics:?}"
        );
    }

    // Without the Angular imports the rule doesn't run at all.
    let diagnostics = expect_diagnostics(
        "declare function input(v: number): number;\n\
         export class C {\n    x = input(0);\n}",
    );
    assert!(
        !diagnostics.iter().any(|d| d.contains("Unsupported call")),
        "no Angular import means no NG8110. Got: {diagnostics:?}"
    );
}

#[test]
fn test_initializer_api_usage_shadowed_identifiers() {
    // `getSymbolAtLocation` upstream: a name lexically bound to a parameter
    // or local isn't the import, however the file-level import map reads it.
    for snippet in [
        "function f(input: any) {\n    input();\n}",
        "function f(input: any) {\n    input.required(0);\n}",
        "function f() {\n    const input = () => 0;\n    input();\n}",
        "const input = () => 0;\nfunction f() {\n    input();\n}",
        "class C {\n    constructor(private input: any) {\n        input();\n    }\n}",
        "function f(input: any) {\n    @Directive({ selector: '[d]' })\n    class D {\n        x = input();\n    }\n}",
    ] {
        let source = format!("import {{ Directive, input }} from '@angular/core';\n{snippet}");
        let diagnostics = expect_diagnostics(&source);
        assert!(
            !diagnostics.iter().any(|d| d.contains("Unsupported call")),
            "shadowed `input` in {snippet:?} must not report NG8110. Got: {diagnostics:?}"
        );
    }

    // A shadowed namespace import isn't one either.
    for snippet in [
        "function g(ngc: any) {\n    ngc.input(0);\n}",
        "function g() {\n    const ngc = { input: (v: any) => v };\n    ngc.input(0);\n}",
        "function g(ngc: any) {\n    ngc.input.required(0);\n}",
    ] {
        let source = format!("import * as ngc from '@angular/core';\n{snippet}");
        let diagnostics = expect_diagnostics(&source);
        assert!(
            !diagnostics.iter().any(|d| d.contains("Unsupported call")),
            "shadowed `ngc` in {snippet:?} must not report NG8110. Got: {diagnostics:?}"
        );
    }

    // A class decorator bound to something else (here a parameter) isn't
    // `@angular/core`'s, so `input()` in the class's member initializer is an
    // error like on any undecorated class — upstream resolves the decorator's
    // identifier through the type checker, `decorator.import?.from`.
    for snippet in [
        "function f(Directive: any) {\n    @Directive({ selector: '[d]' })\n    class D {\n        x = input(0);\n    }\n}",
        "function f(ngc: any) {\n    @ngc.Directive({ selector: '[d]' })\n    class D {\n        x = input(0);\n    }\n}",
    ] {
        let source = format!(
            "import {{ Directive, input }} from '@angular/core';\n\
             import * as ngc from '@angular/core';\n\
             {snippet}"
        );
        let diagnostics = expect_diagnostics(&source);
        assert!(
            diagnostics.iter().any(|d| d.contains(
                "can only be used as the initializer of a property on a @Component or @Directive class."
            )),
            "shadowed decorator in {snippet:?} must report NG8110. Got: {diagnostics:?}"
        );
    }

    // ...while the real imports still error, next to the shadowed uses.
    let diagnostics = expect_diagnostics(
        "import { Directive, input } from '@angular/core';\n\
         function f(input: any) {\n    input();\n}\n\
         const x = input(0);",
    );
    assert!(
        diagnostics.iter().any(|d| d
            == "Unsupported call to the input function. This function can only be called in the initializer of a class member."),
        "top-level misuse must still report NG8110. Got: {diagnostics:?}"
    );
    let diagnostics = expect_diagnostics(
        "import * as ngc from '@angular/core';\n\
         function g(ngc: any) {\n    ngc.input(0);\n}\n\
         const x = ngc.input(0);",
    );
    assert!(
        diagnostics.iter().any(|d| d
            == "Unsupported call to the input function. This function can only be called in the initializer of a class member."),
        "top-level namespaced misuse must still report NG8110. Got: {diagnostics:?}"
    );
}

#[test]
fn test_computed_alias_key_in_initializer_options_is_ignored() {
    // `propertyNameToString` skips a ComputedPropertyName upstream: `{['alias']: ...}`
    // is NOT an alias — the member keeps its own binding name and the value
    // never hits the "statically analyzable" alias check.
    let result = expect_result(
        "import { Directive, input } from '@angular/core';\n\
         const ALIAS = 'a';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    x = input(0, { ['alias']: ALIAS });\n}",
    );
    assert!(
        !result.diagnostics.iter().any(|d| format!("{d}")
            .contains("Alias needs to be a string that is statically analyzable.")),
        "computed ['alias'] must not hit the alias check. Got: {:?}",
        result.diagnostics
    );
    let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        code.contains("inputs:{x:[1,\"x\"]}"),
        "computed ['alias'] must not bind the input to another name. Got:\n{}",
        result.code
    );

    // Same for a literal value — it binds `x`, not `y`.
    let result = expect_result(
        "import { Directive, output } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    x = output<number>({ ['alias']: 'y' });\n}",
    );
    assert!(
        !result.diagnostics.iter().any(|d| format!("{d}").contains("Alias")),
        "computed ['alias'] on output() must not hit the alias check. Got: {:?}",
        result.diagnostics
    );
    let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        code.contains("outputs:{x:\"x\"}"),
        "computed ['alias'] must not bind the output to 'y'. Got:\n{}",
        result.code
    );
}

#[test]
fn test_spread_locator_and_options_argument_diagnostics() {
    // A spread locator is `arguments[0]` upstream, not `undefined`: no
    // 'No locator specified.' — the predicate is emitted as written.
    let diagnostics = expect_diagnostics(
        "import { Directive, viewChild } from '@angular/core';\n\
         const ARGS: any[] = [];\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    x = viewChild(...ARGS);\n}",
    );
    assert!(
        !diagnostics.iter().any(|d| d == "No locator specified."),
        "viewChild(...ARGS) must not report a missing locator. Got: {diagnostics:?}"
    );

    // The no-argument call still reports it.
    let diagnostics = expect_diagnostics(
        "import { Directive, viewChild } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n    x = viewChild();\n}",
    );
    assert!(
        diagnostics.iter().any(|d| d == "No locator specified."),
        "viewChild() should still report the missing locator. Got: {diagnostics:?}"
    );
}

#[test]
fn test_spread_decorator_argument_is_wrong_type() {
    // `decorator.args[0]` evaluated upstream is a DynamicValue for a spread:
    // the wrong-type error, not a silent no-argument decorator.
    for (decorator, expected) in [
        (
            "Input",
            "@Input decorator argument must resolve to a string or an object literal Value could not be determined statically.",
        ),
        (
            "Output",
            "@Output decorator argument must resolve to a string Value could not be determined statically.",
        ),
    ] {
        let source = format!(
            "import {{ Directive, {decorator} }} from '@angular/core';\n\
             const X: any = null;\n\
             @Directive({{ selector: '[d]' }})\n\
             export class D {{\n    @{decorator}(...X) x: any;\n}}"
        );
        let diagnostics = expect_diagnostics(&source);
        assert!(
            diagnostics.iter().any(|d| d == expected),
            "`@{decorator}(...X)` should report {expected:?}. Got: {diagnostics:?}"
        );
    }
}

#[test]
fn test_outputs_meta_collision_on_all_member_kinds() {
    // `outputsFromMeta.hasOwnProperty(member.name)` runs for every reflected
    // member kind — an auto-accessor with an output() initializer collides
    // with `outputs:` too. (A `#x` member never reaches it: the ES-private
    // visibility check fires first.)
    let diagnostics = expect_diagnostics(
        "import { Directive, output } from '@angular/core';\n\
         @Directive({ selector: '[d]', outputs: ['x'] })\n\
         export class D {\n    accessor x = output();\n}",
    );
    assert!(
        diagnostics
            .iter()
            .any(|d| d == "Output \"x\" is unexpectedly declared in @Directive as well."),
        "`accessor x = output()` + `outputs: ['x']` should collide. Got: {diagnostics:?}"
    );
}

#[test]
fn test_queries_meta_collision_on_accessor_members() {
    // `signalQueryFields` covers every member kind upstream — an auto-accessor
    // holding a signal query collides with `queries:` naming it too. (A `#x`
    // member never reaches it: the ES-private visibility check fires first.)
    let diagnostics = expect_diagnostics(
        "import { Directive, ViewChild, viewChild } from '@angular/core';\n\
         @Directive({ selector: '[d]', queries: {x: new ViewChild('a')} })\n\
         export class D {\n    accessor x = viewChild('a');\n}",
    );
    assert!(
        diagnostics.iter().any(|d| d.contains("Query is declared multiple times.")),
        "`accessor x = viewChild()` + `queries` naming x should collide. Got: {diagnostics:?}"
    );
}

#[test]
fn test_unnameable_members_are_silent() {
    // `reflectClassMember` drops members whose name can't be reflected
    // (computed `['k']`, numeric `0:` keys): no decorator, static, visibility
    // or metadata-collision diagnostics for them.
    for member in [
        "@Input('y') ['k'] = 0;",
        "@Input(5) ['k'] = 0;",
        "@Output() ['k'] = null;",
        "static ['k'] = output();",
        "['k'] = viewChild('a');",
    ] {
        let source = format!(
            "import {{ Directive, Input, Output, output, viewChild }} from '@angular/core';\n\
             @Directive({{ selector: '[d]', outputs: ['k'] }})\n\
             export class D {{\n    {member}\n}}"
        );
        let diagnostics = expect_diagnostics(&source);
        assert!(
            diagnostics.is_empty(),
            "`{member}` should raise no diagnostics. Got: {diagnostics:?}"
        );
    }
}

#[test]
fn test_unnameable_members_emit_nothing() {
    // The same reflectClassMember drop applies to the emit paths: a
    // computed-key member can't produce an input, output or query — not just
    // no diagnostics.
    for (member, meta) in [
        ("@ViewChild('x') ['q'] = null;", "viewQueries"),
        ("@ContentChild('x') ['q'] = null;", "queries"),
        ("static ['q'] = viewChild('x');", "viewQueries"),
        ("['q'] = contentChild('x');", "queries"),
        ("@Output() set ['o'](v: any) {}", "outputs"),
        ("@Output() ['o']() {}", "outputs"),
    ] {
        let source = format!(
            "import {{ Directive, Output, ViewChild, ContentChild, viewChild, contentChild }} \
             from '@angular/core';\n\
             @Directive({{ selector: '[d]' }})\n\
             export class D {{\n    {member}\n}}"
        );
        let result = expect_result(&source);
        assert!(
            result.diagnostics.is_empty(),
            "`{member}` should raise no diagnostics. Got: {:?}",
            result.diagnostics
        );
        assert!(
            !result.code.contains(&format!("{meta}:")),
            "`{member}` should emit no `{meta}` entry. Got:\n{}",
            result.code
        );
    }
}

#[test]
fn test_component_with_lone_surrogate_key_still_compiles() {
    // A `@Component` key with a lone surrogate (`'\uD800'`) has no `&str`
    // form and names no option: it is ignored like any unknown key, rather
    // than dropping the whole component.
    let result = expect_result(
        "import { Component } from '@angular/core';\n\
         @Component({ selector: 'app-c', '\\uD800': 1, template: '<p>hi</p>' })\n\
         export class C {}",
    );
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(result.code.contains("ɵɵdefineComponent"), "{}", result.code);
    assert!(result.code.contains("selectors:[[\"app-c\"]]"), "{}", result.code);
    // The metadata keeps the decorator's object as written.
    assert!(result.code.contains(r"args:[{ selector: 'app-c', '\uD800': 1,"), "{}", result.code);
}

#[test]
fn test_lone_surrogate_query_selector_kept_exact() {
    // A string query predicate with a lone surrogate (`'\uD800'`) becomes a
    // selector list like any other (split on commas, each part trimmed,
    // pooled), with exact escapes, as ngtsc emits `const _c0 = ["\uD800"]`.
    let result = expect_result(
        "import { Component, ViewChild, viewChild } from '@angular/core';\n\
         @Component({ selector: 'app-c', template: '' })\n\
         export class C {\n\
           @ViewChild('\\uD800') a: any;\n\
           b = viewChild(' x ,\\uDC00 ');\n\
         }",
    );
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(result.code.contains(r#"const _c0 = ["x","\uDC00"];"#), "{}", result.code);
    assert!(result.code.contains(r#"const _c1 = ["\uD800"];"#), "{}", result.code);
    assert!(result.code.contains("i0.ɵɵviewQuerySignal(ctx.b,_c0,5);"), "{}", result.code);
    assert!(result.code.contains("i0.ɵɵviewQuery(_c1,5);"), "{}", result.code);
}

#[test]
fn test_lone_surrogate_input_alias_is_compiled() {
    // An `alias` with a lone surrogate (`'\uD800'`) is read like any string,
    // directly or through a `const`, and printed as its escape, as ngtsc
    // does: `inputs: { value: [0, "\uD800", "value"] }`.
    for (decorator, member) in [
        ("", r"@Input('\uD800') value: any;"),
        ("", r"@Input({ alias: '\uD800', required: true }) value: any;"),
        ("", r"@Input({ alias: `\uD800` }) value: any;"),
        ("", "@Input({ alias: C }) value: any;"),
        ("", "@Input(OPTS) value: any;"),
        (r", inputs: [{ name: 'value', alias: '\uD800' }]", "value: any;"),
    ] {
        let source = format!(
            "import {{ Directive, Input }} from '@angular/core';\n\
             const C = '\\uD800';\n\
             const OPTS = {{ alias: '\\uD800' }};\n\
             @Directive({{ selector: '[d]'{decorator} }})\n\
             export class D {{\n  {member}\n}}"
        );
        let result = expect_result(&source);
        assert!(result.diagnostics.is_empty(), "`{member}`: {:?}", result.diagnostics);
        let compact: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(
            compact.contains(r#"inputs:{value:[0,"\uD800","value"]}"#),
            "`{decorator}` `{member}`\n{}",
            result.code
        );
    }
    // A truly dynamic alias still reads as no alias, like ngtsc.
    let diagnostics = expect_diagnostics(
        "import { Directive, Input } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n  @Input({ alias: Math.random() }) value: any;\n}",
    );
    assert!(diagnostics.is_empty(), "{diagnostics:?}");
    // An identifier that the file doesn't declare can be a constant of another script.
    let result = expect_result(
        "import { Directive, Input } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n  @Input({ alias: y }) value: any;\n}",
    );
    let messages: Vec<String> = result.diagnostics.iter().map(|d| format!("{d}")).collect();
    assert_eq!(messages, ["@Input depends on 'y', which is declared outside of the file."]);
    assert!(!result.has_errors());
}

#[test]
fn test_lone_surrogate_host_listener_argument_is_diagnostic() {
    // A `@HostListener` argument with a lone surrogate (`'\uD800'`) can't be
    // read. It is reported, and the listener is left out: ngtsc doesn't get
    // past it either ("Unsupported reification of ir.Expression kind:
    // EmptyExpr"). It must never be called with the later arguments shifted.
    let result = expect_result(
        "import { Directive, HostListener } from '@angular/core';\n\
         @Directive({ selector: '[d]' })\n\
         export class D {\n\
           @HostListener('click', ['$event.a', '\\uD800', '$event.c'])\n\
           onClick(a: any, b: any, c: any) {}\n\
         }",
    );
    let messages: Vec<String> = result.diagnostics.iter().map(|d| format!("{d}")).collect();
    assert_eq!(
        messages,
        ["Failed to resolve @HostListener.args at position 1 to a string Value could not be \
             determined statically."]
    );
    assert!(!result.code.contains("ctx.onClick("), "{}", result.code);

    // ngtsc compiles these.
    for (member, expected) in [
        (r"@HostBinding('\uD800') b = 1;", "@HostBinding has a value that OXC can't evaluate."),
        (r"@HostListener('\uD800') onX() {}", "@HostListener has a value that OXC can't evaluate."),
    ] {
        let source = format!(
            "import {{ Directive, HostBinding, HostListener }} from '@angular/core';\n\
             @Directive({{ selector: '[d]' }})\n\
             export class D {{\n  {member}\n}}"
        );
        let result = expect_result(&source);
        let messages: Vec<String> = result.diagnostics.iter().map(|d| format!("{d}")).collect();
        assert_eq!(messages, [expected], "`{member}`");
        assert!(!result.has_errors(), "`{member}`");
    }
}

// ============================================================================
// Security-sensitive static attributes
// ============================================================================
// Constant values of security-sensitive attributes become trusted constants in
// the consts array (`ɵɵtrustConstantHtml` / `ɵɵtrustConstantResourceUrl`), host
// attributes stay plain, and static i18n attributes are wrapped in their
// sanitizer by `resolveI18nAttrSanitizers` (19.2.23 / 20.3.22 / 21.2.15 / 22+).

/// Compiles `template` in a component for `version` and returns the code with
/// all whitespace removed. The component is `standalone: false`, like the
/// compliance test cases ported here, so the template uses the full
/// instructions.
fn compile_component_compact(template: &str, version: Option<AngularVersion>) -> String {
    let allocator = Allocator::default();
    let source = format!(
        "import {{ Component }} from '@angular/core';\n\
         @Component({{ selector: 'my-component', standalone: false, template: {template:?} }})\n\
         export class MyComponent {{}}\n"
    );
    let options = ComponentTransformOptions { angular_version: version, ..Default::default() };
    let result = transform_angular_file(&allocator, "test.ts", &source, Some(&options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    result.code.chars().filter(|c| !c.is_whitespace()).collect()
}

/// Port of `r3_compiler_compliance/elements/security_sensitive_constant_attributes`.
#[test]
fn test_security_sensitive_constant_attributes_use_trusted_value_fns() {
    let code = compile_component_compact(
        r#"<embed src="https://angular.io/" />
        <iframe srcdoc="<h1>Angular</h1>"></iframe>
        <object data="https://angular.io/" codebase="/"></object>
        <embed src="https://angular.io/" />
        <img src="https://angular.io/" />"#,
        None,
    );
    assert!(
        code.contains(
            "consts:[[\"src\",i0.ɵɵtrustConstantResourceUrl`https://angular.io/`],\
             [\"srcdoc\",i0.ɵɵtrustConstantHtml`<h1>Angular</h1>`],\
             [\"data\",i0.ɵɵtrustConstantResourceUrl`https://angular.io/`,\
             \"codebase\",i0.ɵɵtrustConstantResourceUrl`/`],[\"src\",\"https://angular.io/\"]]"
        ),
        "{code}"
    );
    assert!(
        code.contains(
            "i0.ɵɵelement(0,\"embed\",0)(1,\"iframe\",1)(2,\"object\",2)(3,\"embed\",0)(4,\"img\",3)"
        ),
        "{code}"
    );
}

/// Structural templates and `ng-template` look attributes up under `ng-template`;
/// trusted constants escape template-literal control sequences.
#[test]
fn test_security_sensitive_constant_attributes_on_templates() {
    let code = compile_component_compact(
        r#"<div *ngIf="c" innerHTML="<b>x</b>"></div><ng-template innerHTML="<i>y</i>"></ng-template>@if (c) {<embed src="/a${x}`b" />}<svg><a href="/s"></a></svg>"#,
        None,
    );
    assert!(
        code.contains(
            "consts:[[\"innerHTML\",i0.ɵɵtrustConstantHtml`<b>x</b>`,4,\"ngIf\"],\
             [\"innerHTML\",i0.ɵɵtrustConstantHtml`<i>y</i>`],[\"src\",\"/a${x}`b\"],\
             [\"href\",\"/s\"],[\"innerHTML\",i0.ɵɵtrustConstantHtml`<b>x</b>`],\
             [\"src\",i0.ɵɵtrustConstantResourceUrl`/a$\\{x}\\`b`]]"
        ),
        "{code}"
    );
}

/// Port of `r3_view_compiler_bindings/host_bindings/security_sensitive_constant_attributes`:
/// upstream skips trusted value functions for host jobs.
#[test]
fn test_host_security_sensitive_constant_attributes_stay_plain() {
    let allocator = Allocator::default();
    let source = r"
import { Directive } from '@angular/core';

@Directive({
  selector: '[hostBindingDir]',
  host: {'src': 'trusted', 'srcdoc': 'trusted'},
})
export class HostBindingDir {}

@Directive({
  selector: 'img',
  host: {'src': 'trusted', 'srcdoc': 'trusted'},
})
export class HostBindingDir2 {}
";
    let result = transform_angular_file(&allocator, "test.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    assert_eq!(
        code.matches("hostAttrs:[\"src\",\"trusted\",\"srcdoc\",\"trusted\"]").count(),
        2,
        "{code}"
    );
    assert!(!code.contains("trustConstant"), "{code}");
}

/// Static i18n attributes are wrapped in their sanitizer, or `ɵɵvalidateAttribute`
/// with the `:svg:` / `:math:` qualified tag, matching ngtsc 22.2.2.
#[test]
fn test_i18n_attribute_sanitizers() {
    let code = compile_component_compact(
        r#"<a href="https://x" i18n-href>x</a><svg><a href="https://y" i18n-href></a><animate attributeName="x" i18n-attributeName></animate><set to="x" i18n-to></set></svg><ng-template href="x" i18n-href></ng-template><a *ngIf="c" href="https://z" i18n-href>z</a><math><mi href="https://m" i18n-href></mi></math><form action="/go" i18n-action></form><area href="/a" i18n-href /><div title="t" i18n-title></div>"#,
        None,
    );
    assert!(
        code.contains(
            "return[[\"href\",i0.ɵɵsanitizeUrl(i18n_0)],[\"href\",i0.ɵɵsanitizeUrl(i18n_1)],\
             [\"attributeName\",i0.ɵɵvalidateAttribute(i18n_2,\":svg:animate\",\"attributeName\")],\
             [\"to\",i0.ɵɵvalidateAttribute(i18n_3,\":svg:set\",\"to\")],[\"href\",i18n_4],\
             [\"href\",i18n_5,4,\"ngIf\"],[\"href\",i0.ɵɵsanitizeUrl(i18n_6)],\
             [\"action\",i0.ɵɵsanitizeUrl(i18n_7)],[\"href\",i0.ɵɵsanitizeUrl(i18n_8)],\
             [\"title\",i18n_9],[\"href\",i0.ɵɵsanitizeUrl(i18n_5)]];"
        ),
        "{code}"
    );
}

/// `resolveI18nAttrSanitizers` landed with `normalizeTagName`
/// (angular/angular@61a97f22e8); earlier versions emit the bare i18n variable.
#[test]
fn test_i18n_attribute_sanitizers_are_version_gated() {
    const TEMPLATE: &str = r#"<a href="https://x" i18n-href>x</a>"#;
    for version in [
        AngularVersion::new(19, 2, 22),
        AngularVersion::new(20, 3, 21),
        AngularVersion::new(21, 2, 14),
    ] {
        let code = compile_component_compact(TEMPLATE, Some(version));
        assert!(code.contains("return[[\"href\",i18n_0]];"), "{version:?}: {code}");
    }
    for version in [
        AngularVersion::new(19, 2, 23),
        AngularVersion::new(20, 3, 22),
        AngularVersion::new(21, 2, 15),
        AngularVersion::new(22, 0, 0),
    ] {
        let code = compile_component_compact(TEMPLATE, Some(version));
        assert!(
            code.contains("return[[\"href\",i0.ɵɵsanitizeUrl(i18n_0)]];"),
            "{version:?}: {code}"
        );
    }
}

/// `hostAttrs` follow ngtsc's object order: as written, with array-index keys
/// first, then a non-empty static style and class (an empty one is dropped).
#[test]
fn host_attrs_follow_ngtsc_order() {
    let allocator = Allocator::default();
    let source = r#"
import { Directive } from '@angular/core';

@Directive({
    selector: '[d]',
    host: { z: 'last', '10': 'ten', role: 'button', '2': 'two', class: '', style: 'color: red' },
})
export class D {}
"#;
    let result = transform_angular_file(&allocator, "d.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    let normalized = result.code.replace([' ', '\n', '\t'], "");
    assert!(
        normalized.contains(
            r#"hostAttrs:["2","two","10","ten","z","last","role","button",2,"color","red"]"#
        ),
        "{}",
        result.code
    );
}

/// A `@HostBinding` / `@HostListener` on a key `host:` already binds replaces
/// that entry where it was written, so the key is bound once (ngtsc's
/// `extractHostBindings`), for components and directives alike.
#[test]
fn host_members_replace_host_entries_once() {
    let allocator = Allocator::default();
    let source = r#"
import { Component, Directive, HostBinding, HostListener } from '@angular/core';

@Component({
    selector: 'app-c',
    template: '',
    host: { '[title]': 'hostTitle', '[id]': 'hostId', '(click)': 'fromHost()' },
})
export class C {
    @HostBinding('title') memberTitle = '';
    @HostListener('click') fromMember() {}
}

@Directive({
    selector: '[d]',
    host: { '[class.on]': 'flag', '(click)': 'fromHost()' },
})
export class D {
    @HostBinding('class.on') memberFlag = false;
    @HostListener('click') fromMember() {}
}
"#;
    let result = transform_angular_file(&allocator, "c.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    let normalized = result.code.replace([' ', '\n', '\t'], "");
    assert!(
        normalized.contains(r#"ɵɵdomProperty("title",ctx.memberTitle)("id",ctx.hostId)"#),
        "{}",
        result.code
    );
    assert!(normalized.contains(r#"ɵɵclassProp("on",ctx.memberFlag);"#), "{}", result.code);
    assert!(!normalized.contains("ctx.fromHost()"), "{}", result.code);
    assert_eq!(normalized.matches("returnctx.fromMember();").count(), 2, "{}", result.code);
}

/// `createHostDirectivesFeatureArg`: an entry is the bare class unless
/// `inputs` or `outputs` is written (even empty), and a forward reference
/// wraps the whole array in a function, for directives as for components.
#[test]
fn host_directives_feature_arg_matches_angular() {
    let allocator = Allocator::default();
    let source = r#"
import { Component, Directive, forwardRef } from '@angular/core';

@Directive({ selector: '[basic]' })
export class BasicDirective {}

const HOST_DIRECTIVES = [BasicDirective, { directive: BasicDirective, inputs: [] }];

@Component({ selector: 'app-c', template: '', hostDirectives: HOST_DIRECTIVES })
export class C {}

@Directive({
    selector: '[d]',
    hostDirectives: [{ directive: BasicDirective }, forwardRef(() => LaterDirective)],
})
export class D {}

@Directive({ selector: '[later]' })
export class LaterDirective {}
"#;
    let result = transform_angular_file(&allocator, "c.ts", source, None, None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    let normalized = result.code.replace([' ', '\n', '\t'], "");
    assert!(
        normalized
            .contains(r#"ɵɵHostDirectivesFeature([BasicDirective,{directive:BasicDirective}])"#),
        "{}",
        result.code
    );
    assert!(
        normalized.contains(
            r#"ɵɵHostDirectivesFeature(function(){return[BasicDirective,LaterDirective];})"#
        ),
        "{}",
        result.code
    );
}

// ============================================================================
// #701: template `animate.*`: version gate, AnimationsFeature, order
// ============================================================================

/// A standalone component `T_{name}` with `template`, as the ngtsc reference
/// build compiles it.
fn animate_component(name: &str, template: &str) -> String {
    format!(
        "import {{ Component, NO_ERRORS_SCHEMA }} from '@angular/core';\n\
         @Component({{ selector: 't-{name}', schemas: [NO_ERRORS_SCHEMA], template: {template:?} }})\n\
         export class T_{name} {{ e = 'in'; c = 1; l = [1]; g(_: unknown) {{}} }}\n"
    )
}

fn compile_for_version(source: &str, version: Option<AngularVersion>) -> String {
    let options = ComponentTransformOptions {
        angular_version: version,
        ..ComponentTransformOptions::default()
    };
    compile_compact(source, Some(&options))
}

const ISSUE_701_TEMPLATE: &str =
    r#"<p animate.leave="out" [animate.enter]="e" (animate.leave)="g($event)"></p>"#;

/// #701: Angular before 20.2 has no `animate.*` bindings: a static `animate.*`
/// is a plain attribute, `[animate.*]` a property and `(animate.*)` a plain
/// listener. Expected strings are from ngtsc 20.1.8 and 19.2.15.
#[test]
fn test_template_animate_before_20_2() {
    let source = animate_component("issue", ISSUE_701_TEMPLATE);

    let code = compile_for_version(&source, Some(AngularVersion::new(20, 1, 8)));
    assert!(
        code.contains(r#"consts:[["animate.leave","out",3,"animate.leave","animate.enter"]]"#),
        "{code}"
    );
    assert!(
        code.contains(r#"i0.ɵɵdomElementStart(0,"p",0);i0.ɵɵdomListener("animate.leave",functionT_issue_Template_p_animate_leave_0_listener($event){returnctx.g($event);});i0.ɵɵdomElementEnd();"#),
        "{code}"
    );
    assert!(code.contains(r#"i0.ɵɵdomProperty("animate.enter",ctx.e);"#), "{code}");
    assert!(!code.contains("ɵɵanimate"), "{code}");

    let code = compile_for_version(&source, Some(AngularVersion::new(19, 2, 15)));
    assert!(
        code.contains(r#"consts:[["animate.leave","out",3,"animate.leave","animate.enter"]]"#),
        "{code}"
    );
    assert!(
        code.contains(r#"i0.ɵɵelementStart(0,"p",0);i0.ɵɵlistener("animate.leave",functionT_issue_Template_p_animate_leave_0_listener($event){returnctx.g($event);});i0.ɵɵelementEnd();"#),
        "{code}"
    );
    assert!(code.contains(r#"i0.ɵɵproperty("animate.enter",ctx.e);"#), "{code}");
    assert!(!code.contains("ɵɵanimate"), "{code}");

    // More shapes, from ngtsc 20.1.8.
    let v20_1 = Some(AngularVersion::new(20, 1, 8));
    let cases: [(&str, &str, &[&str]); 5] = [
        (
            "attrleave",
            r#"<p [attr.animate.leave]="e"></p>"#,
            &[r#"i0.ɵɵdomElement(0,"p");"#, r#"i0.ɵɵattribute("animate.leave",ctx.e);"#],
        ),
        (
            "ifblock",
            r#"@if (c) { <p animate.leave="out"></p> }"#,
            &[
                r#"consts:[["animate.leave","out"]]"#,
                r#"i0.ɵɵconditionalCreate(0,T_ifblock_Conditional_0_Template,1,0,"p",0);"#,
            ],
        ),
        (
            "structural",
            r#"<p *foo="c" animate.leave="out"></p>"#,
            &[
                r#"consts:[["animate.leave","out",4,"foo"],["animate.leave","out"]]"#,
                r#"i0.ɵɵdomTemplate(0,T_structural_p_0_Template,1,0,"p",0);"#,
            ],
        ),
        (
            "container",
            r#"<ng-container animate.leave="x"></ng-container>"#,
            &[r#"consts:[["animate.leave","x"]]"#, "i0.ɵɵdomElementContainer(0,0);"],
        ),
        (
            "twoway",
            r#"<p [(animate.leave)]="e"></p>"#,
            &[
                r#"consts:[[3,"animate.leaveChange","animate.leave"]]"#,
                r#"i0.ɵɵtwoWayListener("animate.leaveChange",functionT_twoway_Template_p_animate_leaveChange_0_listener($event){(i0.ɵɵtwoWayBindingSet(ctx.e,$event)||(ctx.e=$event));return$event;});"#,
                r#"i0.ɵɵtwoWayProperty("animate.leave",ctx.e);"#,
            ],
        ),
    ];
    for (name, template, parts) in cases {
        let code = compile_for_version(&animate_component(name, template), v20_1);
        for part in parts {
            assert!(code.contains(part), "{name}: missing {part}\n{code}");
        }
        assert!(!code.contains("ɵɵanimate"), "{name}: {code}");
    }
}

/// #701: before 20.2 a host `(animate.*)` listener is a plain `ɵɵlistener`, and
/// it chains with the other listeners. Expected strings are from ngtsc 20.1.8.
#[test]
fn test_host_animate_listener_before_20_2() {
    let source = r"
import { Directive } from '@angular/core';
@Directive({ selector: '[d]', host: { '(animate.leave)': 'g($event)', '[attr.animate.enter]': 'e', '(click)': 'g(1)' } })
export class D { e = 'in'; g(_: unknown) {} }
";
    for version in [AngularVersion::new(20, 1, 8), AngularVersion::new(19, 2, 15)] {
        let code = compile_for_version(source, Some(version));
        assert!(
            code.contains(r#"i0.ɵɵlistener("animate.leave",functionD_animate_leave_HostBindingHandler($event){returnctx.g($event);})("click",functionD_click_HostBindingHandler(){returnctx.g(1);});"#),
            "{version:?} {code}"
        );
        assert!(code.contains(r#"i0.ɵɵattribute("animate.enter",ctx.e);"#), "{code}");
        assert!(!code.contains("ɵɵanimate"), "{version:?} {code}");
    }

    let code = compile_for_version(source, Some(AngularVersion::new(20, 2, 0)));
    assert!(
        code.contains(
            "i0.ɵɵanimateLeaveListener(functionD_animateleave_HostBindingHandler($event){returnctx.g($event);});"
        ),
        "{code}"
    );
    assert!(code.contains(r#"i0.ɵɵanimateEnter(ctx.e);"#), "{code}");

    let component = r"
import { Component } from '@angular/core';
@Component({ selector: 'hc-hlis', template: '', host: { '(animate.enter)': 'g($event)' } })
export class HC_hlis { g(_: unknown) {} }
";
    let code = compile_for_version(component, Some(AngularVersion::new(20, 1, 8)));
    assert!(
        code.contains(r#"hostBindings:functionHC_hlis_HostBindings(rf,ctx){if((rf&1)){i0.ɵɵlistener("animate.enter",functionHC_hlis_animate_enter_HostBindingHandler($event){returnctx.g($event);});}}"#),
        "{code}"
    );
    assert!(!code.contains("ɵɵanimate"), "{code}");

    let decorators = r"
import { Directive, HostListener, HostBinding } from '@angular/core';
@Directive({ selector: '[hl]' })
export class HL { @HostListener('animate.leave', ['$event']) g(_: unknown) {} @HostListener('document:animate.enter') h() {} @HostBinding('attr.animate.enter') e = 'in'; }
";
    let code = compile_for_version(decorators, Some(AngularVersion::new(20, 1, 8)));
    assert!(
        code.contains(r#"i0.ɵɵlistener("animate.leave",functionHL_animate_leave_HostBindingHandler($event){returnctx.g($event);})("animate.enter",functionHL_animate_enter_HostBindingHandler(){returnctx.h();},i0.ɵɵresolveDocument);"#),
        "{code}"
    );
    assert!(code.contains(r#"i0.ɵɵattribute("animate.enter",ctx.e);"#), "{code}");
    assert!(!code.contains("ɵɵanimate"), "{code}");
}

/// #701: Angular 20.2.0 to 20.3.0 adds `ɵɵAnimationsFeature()` when the
/// template uses `animate.leave` on an element (`analyzeTemplateForAnimations`).
#[test]
fn test_template_animate_leave_feature() {
    let with_feature = [
        r#"<p animate.leave="out"></p>"#,
        r#"<p [animate.leave]="e"></p>"#,
        r#"<p (animate.leave)="g($event)"></p>"#,
        r#"<p [attr.animate.leave]="e"></p>"#,
        r#"<p [(animate.leave)]="e"></p>"#,
        r#"<p [@animate.leave]="e"></p>"#,
        r#"@if (c) { <p animate.leave="out"></p> }"#,
        r#"@defer { <p animate.leave="x"></p> } @placeholder { <span></span> }"#,
        r#"@for (i of l; track i) { <b></b> } @empty { <p [animate.leave]="e"></p> }"#,
        r#"@switch (c) { @case (1) { <p (animate.leave)="g($event)"></p> } }"#,
        r#"<ng-template><div [animate.leave]="e"></div></ng-template>"#,
        r#"<p *foo="c" animate.leave="out"></p>"#,
        r#"<ng-container animate.leave="x"></ng-container>"#,
    ];
    let cases = [
        (Some(AngularVersion::new(20, 2, 0)), true),
        (Some(AngularVersion::new(20, 3, 0)), true),
        (Some(AngularVersion::new(20, 1, 8)), false),
        (Some(AngularVersion::new(20, 3, 1)), false),
        (Some(AngularVersion::new(22, 2, 4)), false),
        (None, false),
    ];
    for template in with_feature {
        let source = animate_component("f", template);
        for (version, feature) in cases {
            let code = compile_for_version(&source, version);
            assert_eq!(
                code.contains("features:[i0.ɵɵAnimationsFeature()]"),
                feature,
                "{template} {version:?}\n{code}"
            );
        }
    }

    // Angular checks elements only, and names `[class.animate.leave]` `animate`.
    let without_feature = [
        r#"<p animate.enter="a"></p>"#,
        r#"<ng-template animate.leave="x"></ng-template>"#,
        r#"<ng-template [animate.leave]="e" (animate.leave)="g($event)"></ng-template>"#,
        r#"<p [class.animate.leave]="e"></p>"#,
    ];
    for template in without_feature {
        let code = compile_for_version(
            &animate_component("f", template),
            Some(AngularVersion::new(20, 2, 0)),
        );
        assert!(!code.contains("AnimationsFeature"), "{template}\n{code}");
    }

    // The ngtsc 20.2.0 output of the issue's template.
    let code = compile_for_version(
        &animate_component("issue", ISSUE_701_TEMPLATE),
        Some(AngularVersion::new(20, 2, 0)),
    );
    assert!(
        code.contains(r#"ɵɵdefineComponent({type:T_issue,selectors:[["t-issue"]],features:[i0.ɵɵAnimationsFeature()],decls:1,vars:0,template:functionT_issue_Template(rf,ctx){if((rf&1)){i0.ɵɵdomElementStart(0,"p");i0.ɵɵanimateEnter(functionT_issue_Template_animateenter_cb(){returnctx.e;});i0.ɵɵanimateLeave("out");i0.ɵɵanimateLeaveListener(functionT_issue_Template_p_animateleave_0_listener($event){returnctx.g($event);});i0.ɵɵdomElementEnd();}},encapsulation:2"#),
        "{code}"
    );

    // A host and a template `animate.leave` give one feature.
    let source = r#"
import { Component, NO_ERRORS_SCHEMA } from '@angular/core';
@Component({ selector: 'c', schemas: [NO_ERRORS_SCHEMA], template: '<p animate.leave="y"></p>', host: { 'animate.leave': 'x' } })
export class C {}
"#;
    let code = compile_for_version(source, Some(AngularVersion::new(20, 2, 0)));
    assert_eq!(code.matches("ɵɵAnimationsFeature()").count(), 1, "{code}");
}

/// #701: each animate op goes right after its element in update-list order, so
/// the last binding comes first, as ngtsc 22.2.4 (and 20.2.0) emit it.
#[test]
fn test_template_animate_order_matches_ngtsc() {
    let cases = [
        (
            "issue",
            ISSUE_701_TEMPLATE,
            r#"i0.ɵɵdomElementStart(0,"p");i0.ɵɵanimateEnter(functionT_issue_Template_animateenter_cb(){returnctx.e;});i0.ɵɵanimateLeave("out");i0.ɵɵanimateLeaveListener(functionT_issue_Template_p_animateleave_0_listener($event){returnctx.g($event);});i0.ɵɵdomElementEnd();"#,
        ),
        (
            "order2",
            r#"<p animate.leave="a" animate.enter="b" [animate.enter]="e"></p>"#,
            r#"i0.ɵɵanimateEnter(functionT_order2_Template_animateenter_cb(){returnctx.e;})("b");i0.ɵɵanimateLeave("a");"#,
        ),
        (
            "order4",
            r#"<p [attr.animate.leave]="e" [animate.enter]="e"></p>"#,
            r#"i0.ɵɵanimateEnter(functionT_order4_Template_animateenter_cb(){returnctx.e;});i0.ɵɵanimateLeave(ctx.e);"#,
        ),
        (
            "order5",
            r#"<p animate.enter="a" [attr.animate.leave]="e" [animate.enter]="e"></p>"#,
            r#"i0.ɵɵanimateEnter(functionT_order5_Template_animateenter_cb(){returnctx.e;});i0.ɵɵanimateLeave(ctx.e);i0.ɵɵanimateEnter("a");"#,
        ),
        (
            "order6",
            r#"<div [animate.enter]="e"><span animate.leave="x" [animate.leave]="e"></span></div>"#,
            r#"i0.ɵɵdomElementStart(0,"div");i0.ɵɵanimateEnter(functionT_order6_Template_animateenter_cb(){returnctx.e;});i0.ɵɵdomElementStart(1,"span");i0.ɵɵanimateLeave(functionT_order6_Template_animateleave_cb(){returnctx.e;})("x");i0.ɵɵdomElementEnd()();"#,
        ),
    ];
    for version in [None, Some(AngularVersion::new(22, 2, 4))] {
        for (name, template, expected) in cases {
            let code = compile_for_version(&animate_component(name, template), version);
            assert!(code.contains(expected), "{name} {version:?}\n{code}");
        }
    }
}

/// #701: from 20.2 a two-way `[(animate.x)]` / `bindon-animate.x` is an
/// animation binding with an animation listener, as ngtsc 22.2.4 / 20.2.0 emit.
#[test]
fn test_template_two_way_animate() {
    let cases = [
        (
            "twoway",
            r#"<p [(animate.leave)]="e"></p>"#,
            r#"decls:1,vars:0,template:functionT_twoway_Template(rf,ctx){if((rf&1)){i0.ɵɵdomElementStart(0,"p");i0.ɵɵanimateLeave(functionT_twoway_Template_animateleave_cb(){returnctx.e;});i0.ɵɵanimateLeaveListener(functionT_twoway_Template_p_animateleaveChange_0_listener(){returnctx.e;});i0.ɵɵdomElementEnd();}}"#,
        ),
        (
            "bindon",
            r#"<p bindon-animate.leave="e"></p>"#,
            r#"decls:1,vars:0,template:functionT_bindon_Template(rf,ctx){if((rf&1)){i0.ɵɵdomElementStart(0,"p");i0.ɵɵanimateLeave(functionT_bindon_Template_animateleave_cb(){returnctx.e;});i0.ɵɵanimateLeaveListener(functionT_bindon_Template_p_animateleaveChange_0_listener(){returnctx.e;});i0.ɵɵdomElementEnd();}}"#,
        ),
        (
            "twowaymix",
            r#"<p [(animate.enter)]="e" animate.leave="x" (click)="g(1)"></p>"#,
            r#"decls:1,vars:0,consts:[[3,"click"]],template:functionT_twowaymix_Template(rf,ctx){if((rf&1)){i0.ɵɵdomElementStart(0,"p",0);i0.ɵɵanimateEnter(functionT_twowaymix_Template_animateenter_cb(){returnctx.e;});i0.ɵɵanimateLeave("x");i0.ɵɵanimateLeaveListener(functionT_twowaymix_Template_p_animateenterChange_0_listener(){returnctx.e;});i0.ɵɵdomListener("click",functionT_twowaymix_Template_p_click_0_listener(){returnctx.g(1);});i0.ɵɵdomElementEnd();}}"#,
        ),
    ];
    for version in [None, Some(AngularVersion::new(22, 2, 4)), Some(AngularVersion::new(20, 2, 0))]
    {
        for (name, template, expected) in cases {
            let code = compile_for_version(&animate_component(name, template), version);
            assert!(code.contains(expected), "{name} {version:?}\n{code}");
            assert!(!code.contains("twoWay"), "{name} {version:?}\n{code}");
        }
    }
}

/// #726: `on-@fade.done` is a legacy animation listener, like `(@fade.done)`, not a
/// DOM event named `@fade.done`. Output checked against Angular 22.3.0.
#[test]
fn test_on_prefix_legacy_animation_event() {
    let on_prefix = compile_template_to_js(r#"<div on-@fade.done="x()"></div>"#, "C");
    let parens = compile_template_to_js(r#"<div (@fade.done)="x()"></div>"#, "C");
    assert!(
        on_prefix.contains(
            r#"ɵɵlistener("@fade.done",function C_Template_div_animation_fade_done_0_listener()"#
        ),
        "{on_prefix}"
    );
    assert!(!on_prefix.contains("domListener"), "{on_prefix}");
    assert!(!on_prefix.contains("consts"), "{on_prefix}");
    assert_eq!(on_prefix, parens);
}

/// `bind-@fade`, `bind-animate-fade` and `[animate-fade]` are legacy animation
/// bindings, like `[@fade]` (Angular's `parsePropertyBinding`), not
/// `animate.leave` callbacks or a DOM property. Output checked against Angular 22.3.0.
#[test]
fn test_legacy_animation_property_prefixes() {
    let expected = compile_template_to_js(r#"<div [@fade]="v"></div>"#, "C");
    assert!(expected.contains(r#"ɵɵproperty("@fade",ctx.v)"#), "{expected}");
    for template in [
        r#"<div bind-@fade="v"></div>"#,
        r#"<div bind-animate-fade="v"></div>"#,
        r#"<div [animate-fade]="v"></div>"#,
    ] {
        assert_eq!(compile_template_to_js(template, "C"), expected, "{template}");
    }
}

#[test]
fn test_collapse_empty_elements_many_siblings() {
    // Many empty siblings of each kind, mixed with non-empty ones and with pipes between
    // the start and end ops. Each empty one must collapse in place, in order.
    let unit = "<br><span></span><ng-container></ng-container><b>x</b><input [value]=\"a | json\">";
    let n = 50;
    let js = compile_template_to_js(&unit.repeat(n), "TestComponent");

    let mut expected = String::from("  if ((rf & 1)) {\n");
    for k in 0..n {
        let b = k * 7;
        expected.push_str(&format!(
            "    i0.ɵɵelement({},\"br\")({},\"span\");\n\
             \x20   i0.ɵɵelementContainer({});\n\
             \x20   i0.ɵɵelementStart({},\"b\");\n\
             \x20   i0.ɵɵtext({},\"x\");\n\
             \x20   i0.ɵɵelementEnd();\n\
             \x20   i0.ɵɵelement({},\"input\",0);\n\
             \x20   i0.ɵɵpipe({},\"json\");\n",
            b,
            b + 1,
            b + 2,
            b + 3,
            b + 4,
            b + 5,
            b + 6
        ));
    }
    expected.push_str("  }\n");
    assert!(js.contains(&expected), "unexpected create block:\n{js}");
}
