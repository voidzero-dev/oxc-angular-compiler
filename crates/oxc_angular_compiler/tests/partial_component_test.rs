//! End-to-end tests for the partial-declaration Component emitter
//! (`ɵɵngDeclareComponent`). Unit-shape tests of the emitter live alongside
//! E2E tests because constructing a `ComponentMetadata` directly is
//! verbose; going through `transform_angular_file` is closer to how the
//! emitter is actually used.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    CompilationMode, ResolvedResources, TransformOptions, link, transform_angular_file,
};

fn compile_partial(allocator: &Allocator, filename: &str, source: &str) -> String {
    let options =
        TransformOptions { compilation_mode: CompilationMode::Partial, ..Default::default() };
    let result = transform_angular_file(allocator, filename, source, Some(&options), None);
    assert!(!result.has_errors(), "should not have errors, got: {:?}", result.diagnostics);
    result.code
}

#[test]
fn minimal_component_emits_template_as_string_literal() {
    let allocator = Allocator::default();
    let source = "import { Component } from '@angular/core';

@Component({ selector: 'app-hello', template: '<h1>Hello</h1>', standalone: true })
export class HelloComponent {}
";
    let code = compile_partial(&allocator, "hello.component.ts", source);

    assert!(
        code.contains("\u{0275}\u{0275}ngDeclareComponent"),
        "expected ɵɵngDeclareComponent, got:\n{code}"
    );
    assert!(
        code.contains("\u{0275}\u{0275}ngDeclareFactory"),
        "expected ɵɵngDeclareFactory, got:\n{code}"
    );
    // Template is emitted as a string literal — the linker re-parses.
    assert!(
        code.contains(r#"template:"<h1>Hello</h1>""#),
        "expected template as string literal, got:\n{code}"
    );
    // Inline template marker.
    assert!(code.contains("isInline:true"), "expected isInline:true, got:\n{code}");
    assert!(
        !code.contains("\u{0275}\u{0275}defineComponent"),
        "ɵɵdefineComponent should not appear in partial mode, got:\n{code}"
    );
}

#[test]
fn component_no_template_pipeline_runs_in_partial_mode() {
    // Even templates that would normally trigger the IR pipeline (block
    // syntax, control flow) compile in partial mode — the linker handles
    // parsing.
    let allocator = Allocator::default();
    let source = "import { Component } from '@angular/core';

@Component({
  selector: 'app-list',
  template: '@if (show) { <p>shown</p> } @for (i of items; track i) { <span>{{ i }}</span> }',
  standalone: true
})
export class ListComponent {
  show = true;
  items = [1, 2, 3];
}
";
    let code = compile_partial(&allocator, "list.component.ts", source);

    assert!(
        code.contains("\u{0275}\u{0275}ngDeclareComponent"),
        "expected ɵɵngDeclareComponent, got:\n{code}"
    );
    // Block syntax in template bumps minVersion to 17.0.0.
    assert!(
        code.contains(r#"minVersion:"17.0.0""#),
        "expected minVersion:\"17.0.0\" (block syntax), got:\n{code}"
    );
    // The template stays a string — no instruction emission; it is only
    // parsed to report errors.
    assert!(
        code.contains(r#"template:"@if"#),
        "expected raw @if in template literal, got:\n{code}"
    );
}

#[test]
fn broken_template_reports_errors_in_partial_mode() {
    // ngtsc parses the template in partial mode too: its errors are reported
    // and `compilePartial` emits no declaration for the class.
    let allocator = Allocator::default();
    let source = "import { Component } from '@angular/core';

@Component({ selector: 'app-broken', template: '<div>@if (a) {' })
export class BrokenComponent {}

@Component({ selector: 'app-binding', template: '<b [x]=\"a +\"></b>' })
export class BindingComponent {}
";
    let options =
        TransformOptions { compilation_mode: CompilationMode::Partial, ..Default::default() };
    let result =
        transform_angular_file(&allocator, "broken.component.ts", source, Some(&options), None);
    let messages: Vec<_> = result.diagnostics.iter().map(|d| d.message.to_string()).collect();
    assert!(
        messages.iter().any(|m| m.contains("Unclosed block \"if\"")),
        "expected the HTML parse error, got: {messages:?}"
    );
    assert!(
        messages.iter().any(|m| m.contains("Unexpected end of expression")),
        "expected the binding parse error, got: {messages:?}"
    );
    assert!(
        !result.code.contains("\u{0275}\u{0275}ngDeclareComponent"),
        "a broken template must not get a declaration, got:\n{}",
        result.code
    );
}

#[test]
fn component_styles_emitted_as_string_array() {
    let allocator = Allocator::default();
    let source = "import { Component } from '@angular/core';

@Component({
  selector: 'app-styled',
  template: '<div></div>',
  styles: ['div { color: red; }', 'p { font: 12px; }'],
  standalone: true
})
export class StyledComponent {}
";
    let code = compile_partial(&allocator, "styled.component.ts", source);

    assert!(
        code.contains("\u{0275}\u{0275}ngDeclareComponent"),
        "expected ɵɵngDeclareComponent, got:\n{code}"
    );
    // Styles preserved as raw strings.
    let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains(r#"styles:["div{color:red;}","p{font:12px;}"]"#),
        "expected styles array of raw strings, got:\n{code}"
    );
}

#[test]
fn component_change_detection_omitted_when_default() {
    let allocator = Allocator::default();
    let source = "import { Component } from '@angular/core';

@Component({ selector: 'app-foo', template: '', standalone: true })
export class FooComponent {}
";
    let code = compile_partial(&allocator, "foo.component.ts", source);
    assert!(
        !code.contains("changeDetection"),
        "Default change detection should be omitted, got:\n{code}"
    );
}

#[test]
fn component_change_detection_on_push_emitted() {
    let allocator = Allocator::default();
    let source = "import { Component, ChangeDetectionStrategy } from '@angular/core';

@Component({
  selector: 'app-push',
  template: '',
  changeDetection: ChangeDetectionStrategy.OnPush,
  standalone: true
})
export class PushComponent {}
";
    let code = compile_partial(&allocator, "push.component.ts", source);
    assert!(
        code.contains("\u{0275}\u{0275}ChangeDetectionStrategy.OnPush")
            || code.contains("ChangeDetectionStrategy.OnPush"),
        "expected i0.ChangeDetectionStrategy.OnPush, got:\n{code}"
    );
}

#[test]
fn component_encapsulation_omitted_when_emulated() {
    let allocator = Allocator::default();
    let source = "import { Component } from '@angular/core';

@Component({ selector: 'app-emu', template: '', standalone: true })
export class EmuComponent {}
";
    let code = compile_partial(&allocator, "emu.component.ts", source);
    assert!(
        !code.contains("encapsulation"),
        "Emulated encapsulation should be omitted, got:\n{code}"
    );
}

#[test]
fn component_encapsulation_none_emitted() {
    let allocator = Allocator::default();
    let source = "import { Component, ViewEncapsulation } from '@angular/core';

@Component({
  selector: 'app-noenc',
  template: '',
  encapsulation: ViewEncapsulation.None,
  standalone: true
})
export class NoEncComponent {}
";
    let code = compile_partial(&allocator, "noenc.component.ts", source);
    assert!(
        code.contains("ViewEncapsulation.None"),
        "expected i0.ViewEncapsulation.None, got:\n{code}"
    );
}

#[test]
fn component_round_trips_through_linker_to_full_define_component() {
    // The full E2E test: partial output → our own linker →
    // ɵɵdefineComponent with no ngDeclare residue.
    let allocator = Allocator::default();
    let source = "import { Component } from '@angular/core';

@Component({ selector: 'app-rt', template: '<h1>{{ title }}</h1>', standalone: true })
export class RtComponent {
  title = 'round-tripped';
}
";
    let code = compile_partial(&allocator, "rt.component.ts", source);

    let linked = link(&allocator, &code, "rt.component.mjs");
    assert!(linked.linked, "linker should accept the partial component output. emitted:\n{code}");
    assert!(
        linked.code.contains("\u{0275}\u{0275}defineComponent"),
        "linked output should contain ɵɵdefineComponent, got:\n{}",
        linked.code
    );
    assert!(
        !linked.code.contains("\u{0275}\u{0275}ngDeclare"),
        "linked output should have no ngDeclare* calls left, got:\n{}",
        linked.code
    );
}

#[test]
fn component_host_bindings_keyed_by_bare_name() {
    // Like ngtsc's `parseHostBindings`, the declaration keys `listeners` /
    // `properties` by the `host:` key without its `(…)` / `[…]` (#680), for
    // both `host:` entries and `@HostBinding` / `@HostListener` members.
    let allocator = Allocator::default();
    let source = "import { Component, HostBinding, HostListener } from '@angular/core';

@Component({
  selector: 'app-host',
  template: '',
  host: { '(window:resize)': 'onResize()', '[attr.aria-label]': 'label' },
})
export class HostComponent {
  label = '';
  @HostBinding('style.height.px') height = 1;
  @HostListener('keydown.enter') onEnter() {}
  onResize() {}
}
";
    // The emitter wraps long lines.
    let code: String =
        compile_partial(&allocator, "host.component.ts", source).split_whitespace().collect();
    assert!(
        code.contains(r#"listeners:{"window:resize":"onResize()","keydown.enter":"onEnter()"}"#),
        "expected listeners keyed by event name, got:\n{code}"
    );
    assert!(
        code.contains(r#"properties:{"attr.aria-label":"label","style.height.px":"this.height"}"#),
        "expected properties keyed by property name, got:\n{code}"
    );
}

#[test]
fn component_host_quotes_every_key() {
    // ngtsc's `toOptionalLiteralMap` (partial/util.ts) quotes every key of
    // `host.attributes` / `listeners` / `properties` (#686). ngtsc 22.2.2
    // emits the same text.
    let allocator = Allocator::default();
    let source = "import { Component } from '@angular/core';

@Component({ selector: 'c', template: '', host: { '(click)': 'a()', '[id]': 'b', 'role': 'x' } })
export class C {
  a() {}
  b = '';
}
";
    let code: String =
        compile_partial(&allocator, "c.component.ts", source).split_whitespace().collect();
    assert!(
        code.contains(
            r#"host:{attributes:{"role":"x"},listeners:{"click":"a()"},properties:{"id":"b"}}"#
        ),
        "{code}"
    );
}

#[test]
fn component_host_drops_proto_bindings() {
    // A binding named `__proto__` is lost in ngtsc's plain-object host
    // bindings (#687).
    let allocator = Allocator::default();
    let source = "import { Component, HostBinding, HostListener } from '@angular/core';

@Component({ selector: 'c', template: '', host: { '(__proto__)': 'pp()', '(click)': 'a()', '[__proto__]': 'q' } })
export class C {
  a() {}
  pp() {}
  q = '';
  @HostBinding('__proto__') m = 1;
}

@Component({ selector: 'd', template: '' })
export class D {
  @HostBinding('__proto__') m = 1;
  @HostListener('__proto__') n() {}
}
";
    let code: String =
        compile_partial(&allocator, "c.component.ts", source).split_whitespace().collect();
    // The class metadata calls repeat the decorators as written.
    let declarations: std::vec::Vec<&str> = code
        .split("\u{0275}\u{0275}ngDeclareComponent(")
        .skip(1)
        .map(|call| &call[..call.find("ngImport:i0").expect("ngImport")])
        .collect();
    let [c, d] = declarations.as_slice() else { panic!("{code}") };
    assert!(c.contains(r#"host:{listeners:{"click":"a()"}}"#), "{c}");
    assert!(!c.contains("__proto__"), "{c}");
    assert!(!d.contains("host:"), "{d}");
}

#[test]
fn full_mode_component_unchanged() {
    let allocator = Allocator::default();
    let source = "import { Component } from '@angular/core';

@Component({ selector: 'app-full', template: '<p>hi</p>', standalone: true })
export class FullComponent {}
";
    let result = transform_angular_file(&allocator, "full.component.ts", source, None, None);
    assert!(!result.has_errors(), "should not have errors, got: {:?}", result.diagnostics);
    assert!(
        result.code.contains("\u{0275}\u{0275}defineComponent"),
        "default-mode (Full) should still emit ɵɵdefineComponent, got:\n{}",
        result.code
    );
    assert!(
        !result.code.contains("\u{0275}\u{0275}ngDeclareComponent"),
        "Full mode must not leak ngDeclare calls, got:\n{}",
        result.code
    );
}

#[test]
fn component_preserve_whitespaces_emitted() {
    let allocator = Allocator::default();
    let source = "import { Component } from '@angular/core';

@Component({
  selector: 'app-ws',
  template: '<p>   spaced   </p>',
  preserveWhitespaces: true,
  standalone: true
})
export class WsComponent {}
";
    let code = compile_partial(&allocator, "ws.component.ts", source);
    assert!(
        code.contains("preserveWhitespaces:true"),
        "expected preserveWhitespaces:true, got:\n{code}"
    );
}

/// Regression test for the codex P1 review on PR #325:
///
/// Standalone components with `imports: [...]` are extracted with
/// `declaration_list_emit_mode = RuntimeResolved`, which means
/// `metadata.declarations` stays empty (full mode emits
/// `ɵɵgetComponentDepsFactory` at runtime instead). Partial mode can't
/// do that — the linker emits a static `dependencies: [...]` array. The
/// pre-fix behavior omitted the `dependencies` field entirely, so any
/// standalone library component that imported `CommonModule`, child
/// components, or pipes would render with the directives/pipes silently
/// not registered.
///
/// Fix: in partial mode, when `meta.declarations.is_empty()` but
/// `meta.imports` is non-empty, lower each import to a synthetic
/// directive-shape dep on the fly. Our linker reads only the `type`
/// expression from each entry, so the resulting `dependencies: [Import1,
/// Import2, …]` array is byte-equivalent to what we'd get if the
/// analyzer had populated `declarations` directly.
#[test]
fn standalone_component_with_imports_emits_dependencies_in_partial_mode() {
    let allocator = Allocator::default();
    let source = "import { Component } from '@angular/core';
import { CommonModule } from '@angular/common';
import { MyDir } from './my.directive';

@Component({
  selector: 'app-foo',
  template: '<div *ngIf=\"show\" myDir>hi</div>',
  standalone: true,
  imports: [CommonModule, MyDir]
})
export class FooComponent {
  show = true;
}
";
    let code = compile_partial(&allocator, "foo.component.ts", source);

    assert!(
        code.contains("\u{0275}\u{0275}ngDeclareComponent"),
        "expected ɵɵngDeclareComponent, got:\n{code}"
    );
    // The partial declaration should include both imports as deps.
    assert!(code.contains("dependencies:"), "expected dependencies field, got:\n{code}");
    assert!(
        code.contains("type:CommonModule"),
        "expected CommonModule in dependencies, got:\n{code}"
    );
    assert!(code.contains("type:MyDir"), "expected MyDir in dependencies, got:\n{code}");

    // Round-trip through the linker — the full ɵcmp should carry both
    // imports in its dependencies array.
    let linked = link(&allocator, &code, "foo.component.mjs");
    assert!(linked.linked, "linker should accept the partial output, emitted:\n{code}");
    assert!(
        linked.code.contains("\u{0275}\u{0275}defineComponent"),
        "linked output should contain ɵɵdefineComponent, got:\n{}",
        linked.code
    );
    // After linking, both import types must be in the final dependencies array.
    assert!(
        linked.code.contains("dependencies: [")
            && linked.code.contains("CommonModule")
            && linked.code.contains("MyDir"),
        "linked dependencies array should preserve both imports, got:\n{}",
        linked.code
    );
}

/// ngtsc flattens and resolves `imports` before it lists `dependencies`: a
/// nested array, a namespace member, a spread and a `const` array named by
/// `imports` all reach it, once per class. One `forwardRef` makes every entry a
/// forward reference.
#[test]
fn partial_dependencies_list_classes_of_every_imports_entry() {
    let allocator = Allocator::default();
    let source = "import { Component, forwardRef } from '@angular/core';
import { ChildA, OtherB } from './children';
import * as ns from './more';

const SHARED = [OtherB];
const IMPORTS = [ChildA, [OtherB]];

@Component({
  selector: 'app-x',
  template: '<child-a/><other-b/><child-b/><child-c/>',
  imports: [ChildA, [OtherB], ns.ChildB, ...SHARED, forwardRef(() => ChildC)],
})
export class X {}

@Component({ selector: 'app-y', template: '<child-a/><other-b/>', imports: IMPORTS })
export class Y {}

@Component({ selector: 'child-c', template: 'c' })
export class ChildC {}
";
    let code = compile_partial(&allocator, "x.component.ts", source);
    let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains(
            "dependencies:[{kind:\"directive\",type:i0.forwardRef(()=>ChildA),selector:\"*\"},\
             {kind:\"directive\",type:i0.forwardRef(()=>OtherB),selector:\"*\"},\
             {kind:\"directive\",type:i0.forwardRef(()=>ns.ChildB),selector:\"*\"},\
             {kind:\"component\",type:i0.forwardRef(()=>ChildC),selector:\"child-c\"}]"
        ),
        "got:\n{code}"
    );
    assert!(
        compact.contains(
            "dependencies:[{kind:\"directive\",type:ChildA,selector:\"*\"},\
             {kind:\"directive\",type:OtherB,selector:\"*\"}]"
        ),
        "got:\n{code}"
    );

    let linked = link(&allocator, &code, "x.component.mjs");
    assert!(linked.linked, "linker should accept the partial output, emitted:\n{code}");
    let linked: String = linked.code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(linked.contains("dependencies:()=>[ChildA,OtherB,ns.ChildB,ChildC]"), "got:\n{linked}");
    assert!(linked.contains("dependencies:[ChildA,OtherB]"), "got:\n{linked}");
}

/// `ns.ChildA` reads the export `ChildA` of the module `ChildA` is imported
/// from: ngtsc lists the class once, and a component matched twice on one
/// element throws NG0300 at runtime.
#[test]
fn partial_dependencies_list_a_named_and_a_namespace_import_of_one_export_once() {
    let allocator = Allocator::default();
    let source = "import { Component } from '@angular/core';
import { ChildA } from './a';
import * as ns from './a';
import * as other from './other';

@Component({ selector: 'app-x', template: '<child-a/>', imports: [ChildA, ns.ChildA, other.ChildA] })
export class X {}
";
    let code = compile_partial(&allocator, "x.component.ts", source);
    let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains(
            "dependencies:[{kind:\"directive\",type:ChildA,selector:\"*\"},\
             {kind:\"directive\",type:other.ChildA,selector:\"*\"}]"
        ),
        "got:\n{code}"
    );
}

/// Sanity: a non-standalone component or a standalone component with no
/// imports should NOT get a synthetic `dependencies` field.
#[test]
fn standalone_component_with_no_imports_omits_dependencies() {
    let allocator = Allocator::default();
    let source = "import { Component } from '@angular/core';

@Component({ selector: 'app-bar', template: '<p>hi</p>', standalone: true })
export class BarComponent {}
";
    let code = compile_partial(&allocator, "bar.component.ts", source);
    assert!(!code.contains("dependencies:"), "no imports → no dependencies field, got:\n{code}");
}

// ---- queries (issue #513) --------------------------------------------------

/// Member-decorator queries on a component land in the partial declaration:
/// `queries` for content queries, `viewQueries` for view queries — the same
/// shape directives emit (upstream builds the component map on top of the
/// directive map).
#[test]
fn partial_component_emits_view_and_content_queries() {
    let allocator = Allocator::default();
    let source = "import { Component, ViewChild, ContentChild, ElementRef } from '@angular/core';

@Component({ selector: 'c', template: '<div #a></div>' })
export class C {
  @ViewChild('a') q!: ElementRef;
  @ContentChild('b') c!: unknown;
}
";
    let code = compile_partial(&allocator, "test.ts", source);
    let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains(
            r#"viewQueries:[{propertyName:"q",first:true,predicate:["a"],descendants:true}]"#
        ),
        "expected viewQueries map, got:\n{code}"
    );
    assert!(
        compact.contains(
            r#"queries:[{propertyName:"c",first:true,predicate:["b"],descendants:true}]"#
        ),
        "expected queries map, got:\n{code}"
    );
}

/// `queries:` declared in the decorator itself must be emitted too
/// (ngtsc emits both member decorators and the `queries:` field).
#[test]
fn partial_component_emits_decorator_queries_field() {
    let allocator = Allocator::default();
    let source = "import { Component, ViewChildren, QueryList, ElementRef } from '@angular/core';

@Component({
  selector: 'c',
  template: '<div #a></div>',
  queries: { items: new ViewChildren('a') },
})
export class C {
  items!: QueryList<ElementRef>;
}
";
    let code = compile_partial(&allocator, "test.ts", source);
    let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact
            .contains(r#"viewQueries:[{propertyName:"items",predicate:["a"],descendants:true}]"#),
        "expected decorator queries in viewQueries, got:\n{code}"
    );
}

/// Signal queries (`viewChild(...)`) emit `isSignal: true` and bump
/// `minVersion` to 17.2.0 — the linker version that understands them
/// (directive.ts:146-149).
#[test]
fn partial_component_signal_queries_bump_min_version() {
    let allocator = Allocator::default();
    let source =
        "import { Component, viewChild, contentChildren, ElementRef } from '@angular/core';

@Component({ selector: 'c', template: '<div #a></div>' })
export class C {
  q = viewChild<ElementRef>('a');
  cs = contentChildren<ElementRef>('b');
}
";
    let code = compile_partial(&allocator, "test.ts", source);
    let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains(r#"viewQueries:[{propertyName:"q",first:true,predicate:["a"],descendants:true,isSignal:true}]"#),
        "expected signal viewQuery, got:\n{code}"
    );
    // `descendants` is omitted: it defaults to false for contentChildren
    // (query_functions.ts defaultDescendantsValue — true for every query
    // function except contentChildren).
    assert!(
        compact.contains(r#"queries:[{propertyName:"cs",predicate:["b"],isSignal:true}]"#),
        "expected signal content query, got:\n{code}"
    );
    assert!(compact.contains(r#"minVersion:"17.2.0""#), "expected minVersion 17.2.0, got:\n{code}");
}

/// A `forwardRef(() => Child)` predicate must stay wrapped in the partial
/// output: the declaration is evaluated at class-definition time, so a bare
/// `Child` would hit the TDZ when `Child` is declared later. Upstream
/// re-wraps via `convertFromMaybeForwardRefExpression` (util.ts).
#[test]
fn partial_component_preserves_forward_ref_query_predicates() {
    let allocator = Allocator::default();
    let source = "import { Component, ViewChild, forwardRef } from '@angular/core';
import { ChildDir } from './child';

@Component({ selector: 'c', template: '<div></div>' })
export class C {
  @ViewChild(forwardRef(() => ChildDir)) q!: ChildDir;
}
";
    let code = compile_partial(&allocator, "test.ts", source);
    assert!(
        code.contains("predicate:i0.forwardRef(() =>ChildDir)"),
        "expected forwardRef-wrapped predicate, got:\n{code}"
    );
}

/// Same for signal queries — `viewChild(forwardRef(() => T))` keeps its
/// wrapper and still emits `isSignal: true`.
#[test]
fn partial_component_signal_query_preserves_forward_ref() {
    let allocator = Allocator::default();
    let source = "import { Component, viewChild, forwardRef } from '@angular/core';
import { ChildDir } from './child';

@Component({ selector: 'c', template: '<div></div>' })
export class C {
  q = viewChild(forwardRef(() => ChildDir));
}
";
    let code = compile_partial(&allocator, "test.ts", source);
    assert!(
        code.contains("predicate:i0.forwardRef(() =>ChildDir)") && code.contains("isSignal:true"),
        "expected forwardRef-wrapped signal predicate, got:\n{code}"
    );
}

/// Round-trip: the linked ɵɵdefineComponent must carry the queries so
/// `@ViewChild`/`@ContentChild` actually resolve at runtime (the issue's
/// user-visible symptom).
#[test]
fn linked_component_gets_queries() {
    let allocator = Allocator::default();
    let source = "import { Component, ViewChild, ContentChild, ElementRef } from '@angular/core';

@Component({ selector: 'c', template: '<div #a></div>' })
export class C {
  @ViewChild('a') q!: ElementRef;
  @ContentChild('b') c!: unknown;
}
";
    let code = compile_partial(&allocator, "test.ts", source);
    // `.ts` — the partial output still carries TS syntax (field type
    // annotations); a bundler would strip types before the linker sees it.
    let linked = link(&allocator, &code, "test.ts");
    assert!(linked.linked, "linker should accept the partial output, emitted:\n{code}");
    let compact: String = linked.code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains("viewQuery:"),
        "linked output should wire the view query, got:\n{}",
        linked.code
    );
    assert!(
        compact.contains("contentQueries:"),
        "linked output should wire the content query, got:\n{}",
        linked.code
    );
}

/// A component without a selector gets ngtsc's default one: linked without
/// `selectors`, it would throw when it is created.
#[test]
fn component_without_a_selector_gets_the_default_one() {
    let allocator = Allocator::default();
    for metadata in ["template: ''", "selector: '', template: ''"] {
        let source = format!(
            "import {{ Component }} from '@angular/core';\n@Component({{ {metadata} }}) export class C {{}}"
        );
        let code = compile_partial(&allocator, "test.ts", &source);
        assert!(code.contains(r#"selector:"ng-component""#), "{metadata}:\n{code}");
        let linked = link(&allocator, &code, "test.mjs").code;
        assert!(linked.contains(r#"selectors: [["ng-component"]]"#), "{metadata}:\n{linked}");
    }
}

/// `ɵɵComponentDeclaration` lists the `<ng-content>` selectors in partial mode
/// too: a consumer's NG8011 check reads them.
#[test]
fn partial_dts_lists_the_ng_content_selectors() {
    let allocator = Allocator::default();
    let source = "import { Component } from '@angular/core';
@Component({ selector: 'q-q', template: '<ng-content/>@if (a) {<ng-content select=\"[slot], b\"/>}' })
export class Q { a = 1; }
";
    let options =
        TransformOptions { compilation_mode: CompilationMode::Partial, ..Default::default() };
    let result = transform_angular_file(&allocator, "q.ts", source, Some(&options), None);
    let members = &result.dts_declarations[0].members;
    assert!(
        members.ends_with(
            r#"ɵɵComponentDeclaration<Q, "q-q", never, {}, {}, never, ["*", "[slot], b"], true, never>;"#
        ),
        "{members}"
    );
}

/// The `styles` of a partial declaration include the template's `<link>`s and
/// `<style>`s: the linker reads only this list.
#[test]
fn partial_styles_include_the_styles_of_the_template() {
    let allocator = Allocator::default();
    let source = "import { Component } from '@angular/core';
@Component({ selector: 'a-a', styles: 'b{color:red}',
  template: '<style>s{color:gray}</style><link rel=\"stylesheet\" href=\"./b.css\"><s>t</s>' })
export class A {}
";
    let options =
        TransformOptions { compilation_mode: CompilationMode::Partial, ..Default::default() };
    let resources = ResolvedResources {
        templates: Default::default(),
        styles: std::iter::once(("./b.css".into(), vec!["i{color:blue}".into()])).collect(),
    };
    let result =
        transform_angular_file(&allocator, "a.ts", source, Some(&options), Some(&resources));
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    let compact: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    let styles = r#"isInline:true,styles:["i{color:blue}","b{color:red}","s{color:gray}"]"#;
    assert!(compact.contains(styles), "{}", result.code);
}
