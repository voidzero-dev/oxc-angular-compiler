//! A standalone component is the first entry of its own scope
//! (`StandaloneComponentScopeReader` in ngtsc), so one whose template uses its own
//! selector depends on itself: in `dependencies`, or in the dependency function of
//! the `@defer` block that uses it. Without that entry the runtime never renders
//! the inner component. Every expected value is ngtsc 22.3.3's full compilation.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{CompilationMode, TransformOptions, transform_angular_file};

fn compile_with(source: &str, options: TransformOptions) -> String {
    let allocator = Allocator::default();
    let options = TransformOptions { emit_class_metadata: false, ..options };
    let result = transform_angular_file(&allocator, "app.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    squeeze(&result.code)
}

fn squeeze(code: &str) -> String {
    code.chars().filter(|c| !c.is_whitespace()).collect()
}

/// The full and the partial output of `@Component({config}) class Tree`.
fn compile(config: &str) -> [String; 2] {
    let source = format!(
        "import {{ Component, Input, Output, EventEmitter }} from '@angular/core';
@Component({{ {config} }}) export class Tree {{
  @Input() cs: any[] = [];
  @Input('alias') other: any;
  @Output() done = new EventEmitter();
}}"
    );
    [CompilationMode::Full, CompilationMode::Partial].map(|compilation_mode| {
        compile_with(&source, TransformOptions { compilation_mode, ..Default::default() })
    })
}

#[test]
fn a_recursive_component_lists_itself() {
    let [full, partial] = compile(
        "selector: 'tree-n', exportAs: 'tree', template: '@for (c of cs; track $index) {<tree-n [cs]=\"c\"/>}'",
    );
    assert!(full.contains("dependencies:[Tree],encapsulation:2"), "{full}");
    let expected = r#"dependencies:[{kind:"component",type:Tree,selector:"tree-n",inputs:["cs","alias"],outputs:["done"],exportAs:["tree"]}]"#;
    assert!(partial.contains(expected), "expected {expected} in\n{partial}");
}

#[test]
fn it_is_matched_by_any_selector() {
    for (selector, template) in [
        ("selector: 'tree-n, [tree]',", "<i tree></i>"),
        ("selector: '.tree',", "<i class=\"a tree\"></i>"),
        ("selector: 'tree-n[a]:not([b])',", "<tree-n a></tree-n>"),
        // `ng-component` is the selector of a component without one.
        ("", "<ng-component></ng-component>"),
    ] {
        let [full, partial] = compile(&format!("{selector} template: '{template}'"));
        assert!(full.contains("dependencies:[Tree],"), "{selector} {template}:\n{full}");
        assert!(partial.contains("dependencies:[{kind:\"component\",type:Tree,"), "{partial}");
    }
    let [full, partial] =
        compile("selector: 'tree-n[a]', template: '<tree-n></tree-n>', schemas: []");
    assert!(!full.contains("dependencies"), "{full}");
    assert!(!partial.contains("dependencies"), "{partial}");
}

/// ngtsc flattens the list, so one without a class is no `imports` at all.
#[test]
fn empty_imports_are_no_imports() {
    for imports in
        ["[]", "[ /* none */ ]", "([])", "[] as any", "[]!", "[[], ...[], ([] as any[])]"]
    {
        for template in ["<b></b>", "<tree-n/>", "<other-c/>", "@defer { <tree-n/> }"] {
            let rest = format!("selector: 'tree-n', template: '{template}'");
            let expected = compile(&rest);
            assert_eq!(expected[0].contains("dependencies:[Tree]"), template == "<tree-n/>");
            assert_eq!(compile(&format!("imports: {imports}, {rest}")), expected, "{imports}");
        }
    }
    // A name may hold classes: the runtime reads the list.
    let [full, _] = compile("selector: 'tree-n', imports: [LIST], template: '<tree-n/>'");
    assert!(full.contains("dependencies:i0.ɵɵgetComponentDepsFactory(Tree,[LIST])"), "{full}");
}

#[test]
fn a_defer_block_gets_a_function_that_lists_it() {
    let [full, partial] =
        compile("selector: 'tree-d', template: '@defer { <tree-d/> } @placeholder { <i>p</i> }'");
    assert!(full.contains("constTree_Defer_2_DepsFn=()=>[Tree];"), "{full}");
    assert!(full.contains("i0.ɵɵdefer(2,0,Tree_Defer_2_DepsFn"), "{full}");
    assert!(!full.contains("dependencies"), "{full}");
    assert!(partial.contains("deferBlockDependencies:[()=>[Tree]]"), "{partial}");
    assert!(!partial.contains("dependencies:["), "{partial}");
}

#[test]
fn a_placeholder_uses_it_eagerly() {
    let [full, partial] =
        compile("selector: 'tree-p', template: '@defer { <i>a</i> } @placeholder { <tree-p/> }'");
    assert!(full.contains("dependencies:[Tree],"), "{full}");
    assert!(!full.contains("DepsFn"), "{full}");
    assert!(partial.contains("dependencies:[{kind:\"component\",type:Tree,"), "{partial}");
}

#[test]
fn a_non_standalone_component_gets_its_scope_from_its_module() {
    let [full, _] = compile("selector: 'tree-n', standalone: false, template: '<tree-n></tree-n>'");
    assert!(full.contains("dependencies:i0.ɵɵgetComponentDepsFactory(Tree)"), "{full}");
}

#[test]
fn it_comes_before_the_imports() {
    let source = "import { Component } from '@angular/core';
import { Other } from './other';
@Component({ selector: 'tree-n', template: '<tree-n/><o-o/>', imports: [Other] })
export class Tree {}";
    // At runtime `ɵɵgetComponentDepsFactory` adds the component to its `imports`.
    let full = compile_with(source, TransformOptions::default());
    assert!(full.contains("dependencies:i0.ɵɵgetComponentDepsFactory(Tree,[Other])"), "{full}");
    let partial = compile_with(
        source,
        TransformOptions { compilation_mode: CompilationMode::Partial, ..Default::default() },
    );
    let expected = r#"dependencies:[{kind:"component",type:Tree,selector:"tree-n"},{kind:"directive",type:Other,"#;
    assert!(partial.contains(expected), "expected {expected} in\n{partial}");
}

#[test]
fn an_hmr_build_lists_it_too() {
    let source = "import { Component } from '@angular/core';
@Component({ selector: 'tree-n', template: '<tree-n/>' }) export class Tree {}
@Component({ selector: 'tree-d', template: '@defer { <tree-d/> }' }) export class TreeD {}";
    let code = compile_with(source, TransformOptions { hmr: true, ..Default::default() });
    assert!(code.contains("dependencies:[Tree],"), "{code}");
    assert!(code.contains("()=>[TreeD]"), "{code}");
}

#[cfg(feature = "cross_file_elision")]
#[test]
fn it_comes_first_in_a_block_next_to_lazy_imports() {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("la.ts"),
        "import { Component } from '@angular/core';
@Component({ selector: 'l-a', template: '' }) export class LA { }",
    )
    .unwrap();
    let source = "import { Component, Input } from '@angular/core';
import { LA } from './la';
@Component({ selector: 'mix-c', template: '@if (n) {<mix-c [n]=\"n - 1\"/>}@defer { <l-a/> }', imports: [LA] })
export class Mix { @Input() n = 0 }
@Component({ selector: 'mix-d', template: '@defer { <l-a/> @if (n) {<mix-d [n]=\"n - 1\"/>} }', imports: [LA] })
export class MixD { @Input() n = 0 }";
    let path = dir.path().join("app.ts");
    std::fs::write(&path, source).unwrap();
    let compile = |compilation_mode| {
        let allocator = Allocator::default();
        let options = TransformOptions {
            compilation_mode,
            emit_class_metadata: false,
            resolve_imported_values: true,
            ..Default::default()
        };
        let path = path.to_str().unwrap();
        let result = transform_angular_file(&allocator, path, source, Some(&options), None);
        assert!(!result.has_errors(), "{:?}", result.diagnostics);
        squeeze(&result.code)
    };
    let full = compile(CompilationMode::Full);
    assert!(full.contains("()=>[/*@ts-ignore*/import(\"./la\").then((m)=>m.LA)];"), "{full}");
    assert!(full.contains("()=>[MixD,/*@ts-ignore*/import(\"./la\").then((m)=>m.LA)];"), "{full}");
    // `Mix` is used eagerly, `MixD` only in its block.
    assert_eq!(full.matches("dependencies").count(), 1, "{full}");
    assert!(full.contains("dependencies:[Mix],"), "{full}");
    let partial = compile(CompilationMode::Partial);
    let expected = r#"dependencies:[{kind:"component",type:Mix,selector:"mix-c",inputs:["n"]}],deferBlockDependencies:[()=>[/*@ts-ignore*/import("./la").then((m)=>m.LA)]]"#;
    assert!(partial.contains(expected), "expected {expected} in\n{partial}");
    let expected =
        r#"deferBlockDependencies:[()=>[MixD,/*@ts-ignore*/import("./la").then((m)=>m.LA)]]"#;
    assert!(partial.contains(expected), "expected {expected} in\n{partial}");
    assert!(!partial.contains("type:MixD,selector:\"mix-d\",inputs:[\"n\"]"), "{partial}");
}
