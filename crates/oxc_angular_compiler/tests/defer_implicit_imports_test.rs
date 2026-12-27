//! Implicit `@defer` dependencies (#313): a standalone component or directive
//! listed in `@Component.imports` and matched only inside `@defer` blocks is
//! lazy-loaded through a dynamic `import()`, the way ngc's full compilation
//! does, when cross-file analysis can read its selector
//! (`TransformOptions::resolve_imported_values`).

#![cfg(feature = "cross_file_elision")]

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    AngularVersion, TransformOptions, TransformResult, transform_angular_file,
};
use tempfile::TempDir;

fn create_test_file(dir: &std::path::Path, name: &str, content: &str) -> std::path::PathBuf {
    let path = dir.join(name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&path, content).unwrap();
    path
}

fn options() -> TransformOptions {
    TransformOptions { resolve_imported_values: true, ..Default::default() }
}

/// Options for a `deferredImports` array, which v22.2 replaced with an object.
fn before_named_deferred_imports() -> TransformOptions {
    TransformOptions { angular_version: Some(AngularVersion::new(22, 1, 0)), ..options() }
}

fn transform_with(dir: &TempDir, source: &str, options: &TransformOptions) -> TransformResult {
    let result = try_transform(dir, source, options);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    result
}

fn try_transform(dir: &TempDir, source: &str, options: &TransformOptions) -> TransformResult {
    let path = create_test_file(dir.path(), "app/parent.component.ts", source);
    let allocator = Allocator::default();
    transform_angular_file(&allocator, path.to_str().unwrap(), source, Some(options), None)
}

fn transform(dir: &TempDir, source: &str) -> TransformResult {
    transform_with(dir, source, &options())
}

fn compact(code: &str) -> String {
    code.chars().filter(|c| !c.is_whitespace()).collect()
}

fn lazy_cmp(dir: &TempDir) {
    create_test_file(
        dir.path(),
        "app/lazy.ts",
        r#"
import { Component } from '@angular/core';

@Component({ selector: 'app-lazy', template: 'lazy' })
export class LazyCmp {}
"#,
    );
}

fn assert_lazy(code: &str, module: &str, member: &str) {
    let compact = compact(code);
    assert!(
        compact.contains(&format!("import(\"{module}\").then((m)=>m.{member})"))
            || compact.contains(&format!("import(\"{module}\").then(m=>m.{member})")),
        "Expected `import('{module}').then(m => m.{member})`. Output:\n{code}"
    );
}

fn assert_eager(code: &str, module: &str) {
    assert!(
        !code.contains(&format!("import(\"{module}\")")),
        "`{module}` must stay an eager dependency. Output:\n{code}"
    );
}

#[test]
fn component_used_only_inside_defer_is_lazy_loaded() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '@defer { <app-lazy/> }',
})
export class Parent {}
"#,
    );
    let code = &result.code;
    let compact = compact(code);

    assert_lazy(code, "./lazy", "LazyCmp");
    assert!(
        compact.contains("constParent_Defer_1_DepsFn=()=>[/*@ts-ignore*/import(\"./lazy\")")
            && compact.contains("ɵɵdefer(1,0,Parent_Defer_1_DepsFn)"),
        "The block's resolver must be wired into `ɵɵdefer`. Output:\n{code}"
    );
    // Like ngc: nothing is used eagerly, so there is no `dependencies`.
    assert!(
        !compact.contains("dependencies:"),
        "The lazy component must leave the eager dependencies. Output:\n{code}"
    );
    assert!(
        !code.contains("import { LazyCmp }"),
        "The static import of the lazy component must be removed. Output:\n{code}"
    );
    assert!(code.contains("setClassMetadataAsync"), "Output:\n{code}");
}

#[test]
fn component_also_used_outside_defer_stays_eager() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '<app-lazy/> @defer { <app-lazy/> }',
})
export class Parent {}
"#,
    );
    let code = &result.code;
    assert_eager(code, "./lazy");
    assert!(compact(code).contains("ɵɵgetComponentDepsFactory(Parent,[LazyCmp])"), "{code}");
    assert!(code.contains("import { LazyCmp }"), "{code}");
}

#[test]
fn component_used_in_a_placeholder_stays_eager() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '@defer { <app-lazy/> } @placeholder { <app-lazy/> }',
})
export class Parent {}
"#,
    );
    assert_eager(&result.code, "./lazy");
}

#[test]
fn component_used_in_nested_control_flow_inside_defer_is_lazy_loaded() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '@defer { @switch (mode) { @case (1) { <div><app-lazy/></div> } } }',
})
export class Parent { mode = 1; }
"#,
    );
    assert_lazy(&result.code, "./lazy", "LazyCmp");
}

#[test]
fn aliased_import_reads_the_exported_name() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { LazyCmp as Lazy } from './lazy';

@Component({
    selector: 'app-parent',
    imports: [Lazy],
    template: '@defer { <app-lazy/> }',
})
export class Parent {}
"#,
    );
    assert_lazy(&result.code, "./lazy", "LazyCmp");
}

#[test]
fn default_import_reads_default() {
    let dir = TempDir::new().unwrap();
    create_test_file(
        dir.path(),
        "app/lazy.ts",
        r#"
import { Component } from '@angular/core';

@Component({ selector: 'app-lazy', template: 'lazy' })
export default class LazyCmp {}
"#,
    );
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import LazyCmp from './lazy';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '@defer { <app-lazy/> }',
})
export class Parent {}
"#,
    );
    assert_lazy(&result.code, "./lazy", "default");
}

/// Port of ngtsc's `defer_spec.ts`: "should lazy-load dependency referenced
/// with a fowrardRef".
#[test]
fn forward_ref_import_used_only_inside_defer_is_lazy_loaded() {
    for entry in [
        "forwardRef(() => LazyCmp)",
        "forwardRef(() => { return LazyCmp; })",
        "forwardRef(function () { return LazyCmp; })",
    ] {
        let dir = TempDir::new().unwrap();
        lazy_cmp(&dir);
        let result = transform(
            &dir,
            &format!(
                r#"
import {{ Component, forwardRef }} from '@angular/core';
import {{ LazyCmp }} from './lazy';

@Component({{
    selector: 'app-parent',
    imports: [{entry}],
    template: '@defer {{ <app-lazy/> }}',
}})
export class Parent {{}}
"#
            ),
        );
        let code = &result.code;
        assert_lazy(code, "./lazy", "LazyCmp");
        assert!(compact(code).contains("ɵɵdefer(1,0,Parent_Defer_1_DepsFn)"), "{code}");
        assert!(!compact(code).contains("dependencies:"), "{code}");
        assert!(!code.contains("import { LazyCmp }"), "{code}");
    }
}

#[test]
fn forward_ref_entry_next_to_a_cast_entry_is_lazy_loaded_alone() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    create_test_file(
        dir.path(),
        "app/eager.ts",
        r#"
import { Component } from '@angular/core';

@Component({ selector: 'app-eager', template: 'eager' })
export class EagerCmp {}
"#,
    );
    let result = transform(
        &dir,
        r#"
import { Component, forwardRef } from '@angular/core';
import { LazyCmp } from './lazy';
import { EagerCmp } from './eager';

@Component({
    selector: 'app-parent',
    imports: [forwardRef(() => LazyCmp), EagerCmp as any],
    template: '@defer { <app-lazy/> <app-eager/> }',
})
export class Parent {}
"#,
    );
    let code = &result.code;
    assert_lazy(code, "./lazy", "LazyCmp");
    assert!(compact(code).contains("ɵɵgetComponentDepsFactory(Parent,[EagerCmp])"), "{code}");
    assert!(code.contains("import { EagerCmp }"), "{code}");
}

fn shared_other_cmp(dir: &TempDir) {
    other_cmp(dir);
    create_test_file(
        dir.path(),
        "app/shared.ts",
        r"
import { OtherCmp } from './other';

export const SHARED = [OtherCmp];
",
    );
}

#[test]
fn entry_next_to_a_spread_entry_is_lazy_loaded() {
    // ngc's `registerDeferrableCandidate` skips the spread, and the classes it
    // brings in stay eager.
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    shared_other_cmp(&dir);
    let result = transform(
        &dir,
        r"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';
import { SHARED } from './shared';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp, ...SHARED],
    template: '@defer { <app-lazy/> } <app-other/>',
})
export class Parent {}
",
    );
    let code = &result.code;
    assert_lazy(code, "./lazy", "LazyCmp");
    assert!(compact(code).contains("ɵɵdefer(1,0,Parent_Defer_1_DepsFn)"), "{code}");
    assert!(compact(code).contains("ɵɵgetComponentDepsFactory(Parent,[...SHARED])"), "{code}");
    assert!(!code.contains("import { LazyCmp }"), "{code}");
}

#[test]
fn entry_deferred_by_two_components_one_with_a_spread_entry_is_lazy_loaded() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    shared_other_cmp(&dir);
    let result = transform(
        &dir,
        r"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';
import { SHARED } from './shared';

@Component({ selector: 'app-a', imports: [LazyCmp], template: '@defer { <app-lazy/> }' })
export class ParentA {}

@Component({
    selector: 'app-b',
    imports: [LazyCmp, ...SHARED],
    template: '@defer { <app-lazy/> } <app-other/>',
})
export class ParentB {}
",
    );
    let code = &result.code;
    assert_lazy(code, "./lazy", "LazyCmp");
    assert!(
        compact(code)
            .contains("setClassMetadataAsync(ParentA,()=>[/*@ts-ignore*/import(\"./lazy\")")
            && compact(code)
                .contains("setClassMetadataAsync(ParentB,()=>[/*@ts-ignore*/import(\"./lazy\")"),
        "{code}"
    );
    assert!(!code.contains("import { LazyCmp }"), "{code}");
}

#[test]
fn entry_next_to_a_nested_array_entry_is_lazy_loaded() {
    // Like a spread, ngc skips the nested array, and its classes stay eager.
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    other_cmp(&dir);
    let source = r"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';
import { OtherCmp } from './other';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp, [OtherCmp]],
    template: '@defer { <app-lazy/> } <app-other/>',
})
export class Parent {}
";
    let code = &transform(&dir, source).code;
    assert_lazy(code, "./lazy", "LazyCmp");
    assert!(compact(code).contains("ɵɵdefer(1,0,Parent_Defer_1_DepsFn)"), "{code}");
    assert!(compact(code).contains("ɵɵgetComponentDepsFactory(Parent,[[OtherCmp]])"), "{code}");
    assert!(!code.contains("import { LazyCmp }"), "{code}");

    let code = &transform_with(&dir, source, &partial_options()).code;
    assert!(
        compact(code).contains(
            "deferBlockDependencies:[()=>[/*@ts-ignore*/import(\"./lazy\").then((m)=>m.LazyCmp)]]"
        ),
        "{code}"
    );
    assert!(!code.contains("import { LazyCmp }"), "{code}");
}

#[test]
fn entry_next_to_a_namespace_member_entry_is_lazy_loaded() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    other_cmp(&dir);
    let code = &transform(
        &dir,
        r"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';
import * as other from './other';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp, other.OtherCmp],
    template: '@defer { <app-lazy/> } <app-other/>',
})
export class Parent {}
",
    )
    .code;
    assert_lazy(code, "./lazy", "LazyCmp");
    assert!(compact(code).contains("ɵɵgetComponentDepsFactory(Parent,[other.OtherCmp])"), "{code}");
    assert!(!code.contains("import { LazyCmp }"), "{code}");
}

#[test]
fn deps_fns_list_classes_of_entries_that_are_not_identifiers() {
    // ngc's scope flattens nested arrays and spreads and resolves `ns.Cmp`, so
    // a block's function lists what they bring in, eagerly, once per class:
    // `other.LazyCmp` is `LazyCmp`, which its identifier entry lazy-loads.
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    other_cmp(&dir);
    create_test_file(
        dir.path(),
        "app/third.ts",
        r"
import { Component } from '@angular/core';

@Component({ selector: 'app-third', template: 'third' })
export class ThirdCmp {}

export { LazyCmp } from './lazy';
",
    );
    let source = r"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';
import { OtherCmp } from './other';
import * as third from './third';

const SHARED = [third.ThirdCmp];

@Component({
    selector: 'app-parent',
    imports: [third.LazyCmp, LazyCmp, [OtherCmp], ...SHARED],
    template: '@defer { <app-third/><app-other/><app-lazy/> }',
})
export class Parent {}
";
    let code = &transform(&dir, source).code;
    assert!(
        compact(code).contains(
            "constParent_Defer_1_DepsFn=()=>[/*@ts-ignore*/import(\"./lazy\").then((m)=>m.LazyCmp),OtherCmp,third.ThirdCmp];"
        ),
        "{code}"
    );
    assert!(!code.contains("import { LazyCmp }"), "{code}");

    let code = &transform_with(&dir, source, &partial_options()).code;
    assert!(
        compact(code).contains(
            "deferBlockDependencies:[()=>[/*@ts-ignore*/import(\"./lazy\").then((m)=>m.LazyCmp),OtherCmp,third.ThirdCmp]]"
        ),
        "{code}"
    );
}

#[test]
fn partial_dependencies_list_a_class_two_entries_name_once() {
    // `more.LazyCmp` is `LazyCmp`: ngc's scope lists it once, and a component
    // matched twice on one element is an error at runtime.
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    other_cmp(&dir);
    create_test_file(
        dir.path(),
        "app/more.ts",
        "export { LazyCmp } from './lazy';\nexport { OtherCmp } from './other';\n",
    );
    let source = r"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';
import * as more from './more';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp, more.LazyCmp, more.OtherCmp],
    template: '<app-lazy/><app-other/>',
})
export class Parent {}
";
    let code = &transform_with(&dir, source, &partial_options()).code;
    assert!(
        compact(code).contains(
            "dependencies:[{kind:\"component\",type:LazyCmp,selector:\"app-lazy\"},{kind:\"component\",type:more.OtherCmp,selector:\"app-other\"}]"
        ),
        "{code}"
    );
}

#[test]
fn partial_dependencies_leave_out_a_lazy_loaded_class_another_entry_names() {
    // `@defer` lazy-loads `LazyCmp`, which `more.LazyCmp` names too: ngc's
    // `dependencies` leaves it out, in whichever order the entries come.
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    other_cmp(&dir);
    create_test_file(
        dir.path(),
        "app/more.ts",
        "export { LazyCmp } from './lazy';\nexport { OtherCmp } from './other';\n",
    );
    for imports in
        ["[LazyCmp, more.LazyCmp, more.OtherCmp]", "[more.LazyCmp, LazyCmp, more.OtherCmp]"]
    {
        let source = format!(
            r"
import {{ Component }} from '@angular/core';
import {{ LazyCmp }} from './lazy';
import * as more from './more';

@Component({{
    selector: 'app-parent',
    imports: {imports},
    template: '<app-other/> @defer {{ <app-lazy/> }}',
}})
export class Parent {{}}
"
        );
        let code = &transform_with(&dir, &source, &partial_options()).code;
        assert!(
            compact(code).contains(
                "dependencies:[{kind:\"component\",type:more.OtherCmp,selector:\"app-other\"}]"
            ),
            "{code}"
        );
        assert_lazy(code, "./lazy", "LazyCmp");
    }
}

#[test]
fn forward_ref_not_from_angular_core_stays_eager() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { forwardRef } from './my-forward-ref';
import { LazyCmp } from './lazy';

@Component({
    selector: 'app-parent',
    imports: [forwardRef(() => LazyCmp)],
    template: '@defer { <app-lazy/> }',
})
export class Parent {}
"#,
    );
    assert_eager(&result.code, "./lazy");
}

#[test]
fn import_referenced_elsewhere_in_the_file_stays_eager() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

export const EXPOSED = LazyCmp;

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '@defer { <app-lazy/> }',
})
export class Parent {}
"#,
    );
    assert_eager(&result.code, "./lazy");
}

#[test]
fn attribute_directive_used_only_inside_defer_is_lazy_loaded() {
    let dir = TempDir::new().unwrap();
    create_test_file(
        dir.path(),
        "app/tooltip.ts",
        r#"
import { Directive } from '@angular/core';

@Directive({ selector: '[appTooltip]' })
export class Tooltip {}
"#,
    );
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { Tooltip } from './tooltip';

@Component({
    selector: 'app-parent',
    imports: [Tooltip],
    template: '<button>eager</button> @defer { <button appTooltip>lazy</button> }',
})
export class Parent {}
"#,
    );
    assert_lazy(&result.code, "./tooltip", "Tooltip");
}

#[test]
fn bound_input_matches_an_attribute_selector() {
    let dir = TempDir::new().unwrap();
    create_test_file(
        dir.path(),
        "app/tooltip.ts",
        r#"
import { Directive, input } from '@angular/core';

@Directive({ selector: '[appTooltip]' })
export class Tooltip { appTooltip = input(''); }
"#,
    );
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { Tooltip } from './tooltip';

@Component({
    selector: 'app-parent',
    imports: [Tooltip],
    template: '<button [appTooltip]="text">eager</button> @defer { <span appTooltip></span> }',
})
export class Parent { text = ''; }
"#,
    );
    assert_eager(&result.code, "./tooltip");
}

#[test]
fn not_standalone_component_stays_eager() {
    let dir = TempDir::new().unwrap();
    create_test_file(
        dir.path(),
        "app/lazy.ts",
        r#"
import { Component } from '@angular/core';

@Component({ selector: 'app-lazy', template: 'lazy', standalone: false })
export class LazyCmp {}
"#,
    );
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '@defer { <app-lazy/> }',
})
export class Parent {}
"#,
    );
    assert_eager(&result.code, "./lazy");
}

#[test]
fn pipe_used_only_inside_defer_is_lazy_loaded() {
    // ngc matches a standalone pipe by its name: used only inside `@defer`,
    // it is lazy-loaded like a component, and listed after the directives.
    // A `when` condition is part of the enclosing template.
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    create_test_file(
        dir.path(),
        "app/shout.ts",
        r"
import { Pipe } from '@angular/core';

@Pipe({ name: 'shout' })
export class ShoutPipe { transform(v: string) { return v; } }
",
    );
    create_test_file(
        dir.path(),
        "app/whisper.ts",
        r"
import { Pipe } from '@angular/core';

@Pipe({ name: 'whisper' })
export class WhisperPipe { transform(v: string) { return v; } }
",
    );
    let source = r"
import { Component } from '@angular/core';
import { ShoutPipe } from './shout';
import { WhisperPipe } from './whisper';
import { LazyCmp } from './lazy';

@Component({
    selector: 'app-parent',
    imports: [ShoutPipe, LazyCmp, WhisperPipe],
    template: '@defer { {{ name | shout }} <app-lazy/> } @defer (when name | whisper) { {{ name | whisper }} }',
})
export class Parent { name = ''; }
";
    let code = &transform(&dir, source).code;
    assert!(
        compact(code).contains(
            "constParent_Defer_1_DepsFn=()=>[/*@ts-ignore*/import(\"./lazy\").then((m)=>m.LazyCmp),/*@ts-ignore*/import(\"./shout\").then((m)=>m.ShoutPipe)];"
        ),
        "{code}"
    );
    assert!(compact(code).contains("constParent_Defer_4_DepsFn=()=>[WhisperPipe];"), "{code}");
    assert!(compact(code).contains("ɵɵgetComponentDepsFactory(Parent,[WhisperPipe])"), "{code}");
    assert!(code.contains("import { WhisperPipe } from './whisper'"), "{code}");
    assert!(!code.contains("import { ShoutPipe }"), "{code}");

    // Before v20.1.0-next.0 the pipes keep their place in `imports` (ngtsc 19.2.17 and 20.0.7).
    for version in [AngularVersion::new(19, 2, 17), AngularVersion::new(20, 0, 7)] {
        let options = TransformOptions { angular_version: Some(version), ..options() };
        let code = &transform_with(&dir, source, &options).code;
        assert!(
            compact(code).contains(
                "constParent_Defer_1_DepsFn=()=>[import(\"./shout\").then((m)=>m.ShoutPipe),import(\"./lazy\").then((m)=>m.LazyCmp)];"
            ),
            "{code}"
        );
    }

    let code = &transform_with(&dir, source, &partial_options()).code;
    assert!(
        compact(code).contains(
            "deferBlockDependencies:[()=>[/*@ts-ignore*/import(\"./lazy\").then((m)=>m.LazyCmp),/*@ts-ignore*/import(\"./shout\").then((m)=>m.ShoutPipe)],()=>[WhisperPipe]]"
        ),
        "{code}"
    );
}

#[test]
fn implicit_and_explicit_deferred_imports_share_the_resolver() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform_with(
        &dir,
        r#"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';
import { Other } from './other';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    deferredImports: [Other],
    template: '@defer { <app-lazy/> <app-other/> }',
})
export class Parent {}
"#,
        &before_named_deferred_imports(),
    );
    assert_lazy(&result.code, "./lazy", "LazyCmp");
    assert_lazy(&result.code, "./other", "Other");
}

#[test]
fn hmr_keeps_imports_eager() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform_with(
        &dir,
        r#"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '@defer { <app-lazy/> }',
})
export class Parent {}
"#,
        &TransformOptions { hmr: true, ..options() },
    );
    assert_eager(&result.code, "./lazy");
}

// ---------------------------------------------------------------------------
// Selector matching (`pipeline/selector.rs`, `component/defer_resolver.rs`):
// elements are matched the way ngc's `createCssSelectorFromNode` and
// `SelectorMatcher` match them.
// ---------------------------------------------------------------------------

/// Writes `app/dep.ts`, a standalone directive `Dep` with `selector`.
fn selector_matching_dep(dir: &TempDir, selector: &str) {
    create_test_file(
        dir.path(),
        "app/dep.ts",
        &format!(
            r#"
import {{ Directive }} from '@angular/core';

@Directive({{ selector: '{selector}' }})
export class Dep {{}}
"#
        ),
    );
}

/// Compiles a parent component that imports `Dep` and uses `template`.
fn selector_matching_transform(dir: &TempDir, template: &str) -> TransformResult {
    transform(
        dir,
        &format!(
            r#"
import {{ Component }} from '@angular/core';
import {{ Dep }} from './dep';

@Component({{
    selector: 'app-parent',
    imports: [Dep],
    template: `{template}`,
}})
export class Parent {{ x = ''; }}
"#
        ),
    )
}

#[test]
fn selector_matching_svg_element_used_eagerly_stays_eager() {
    let dir = TempDir::new().unwrap();
    selector_matching_dep(&dir, "svg[appIcon], i[appIcon]");
    let result =
        selector_matching_transform(&dir, "<svg appIcon></svg> @defer { <i appIcon></i> }");
    assert_eager(&result.code, "./dep");
}

#[test]
fn selector_matching_element_inside_svg_used_eagerly_stays_eager() {
    let dir = TempDir::new().unwrap();
    selector_matching_dep(&dir, "a[appLink]");
    let result =
        selector_matching_transform(&dir, "<svg><a appLink></a></svg> @defer { <a appLink></a> }");
    assert_eager(&result.code, "./dep");
}

#[test]
fn selector_matching_element_inside_svg_used_only_inside_defer_is_lazy_loaded() {
    let dir = TempDir::new().unwrap();
    selector_matching_dep(&dir, "g[appDep]");
    let result = selector_matching_transform(&dir, "@defer { <svg><g appDep></g></svg> }");
    assert_lazy(&result.code, "./dep", "Dep");
}

#[test]
fn selector_matching_namespaced_attribute_used_eagerly_stays_eager() {
    let dir = TempDir::new().unwrap();
    selector_matching_dep(&dir, "[href]");
    let result = selector_matching_transform(
        &dir,
        r#"<svg><a xlink:href="x"></a></svg> @defer { <a href="x"></a> }"#,
    );
    assert_eager(&result.code, "./dep");
}

#[test]
fn selector_matching_only_i18n_attributes_are_skipped() {
    let dir = TempDir::new().unwrap();
    selector_matching_dep(&dir, "[i18nTip]");
    let result =
        selector_matching_transform(&dir, r#"<b i18nTip></b> @defer { <b [i18nTip]="x"></b> }"#);
    assert_eager(&result.code, "./dep");
}

#[test]
fn selector_matching_class_attribute_name_is_case_insensitive() {
    let dir = TempDir::new().unwrap();
    selector_matching_dep(&dir, ".foo");
    let result =
        selector_matching_transform(&dir, r#"<b CLASS="foo"></b> @defer { <b class="foo"></b> }"#);
    assert_eager(&result.code, "./dep");
}

#[test]
fn selector_matching_not_only_selector_matches_any_element() {
    let dir = TempDir::new().unwrap();
    selector_matching_dep(&dir, ":not(.plain)");
    let result = selector_matching_transform(&dir, "@defer { <span></span> }");
    assert_lazy(&result.code, "./dep", "Dep");

    let dir = TempDir::new().unwrap();
    selector_matching_dep(&dir, "[appDep], :not([appDep]):not(span)");
    let result = selector_matching_transform(&dir, "<div></div> @defer { <span appDep></span> }");
    assert_eager(&result.code, "./dep");
}

#[test]
fn selector_matching_empty_selector_in_a_list_matches_nothing() {
    let dir = TempDir::new().unwrap();
    selector_matching_dep(&dir, "[appDep],");
    let result = selector_matching_transform(&dir, "<div></div> @defer { <span appDep></span> }");
    assert_lazy(&result.code, "./dep", "Dep");
}

#[test]
fn selector_matching_binding_overrides_static_attribute_value() {
    let dir = TempDir::new().unwrap();
    selector_matching_dep(&dir, "[type=a]");
    let result = selector_matching_transform(
        &dir,
        r#"<input type="a" [type]="x"/> @defer { <input type="a"/> }"#,
    );
    assert_lazy(&result.code, "./dep", "Dep");

    let dir = TempDir::new().unwrap();
    selector_matching_dep(&dir, ".foo");
    let result = selector_matching_transform(
        &dir,
        r#"<div class="foo" [class]="x"></div> @defer { <div class="foo"></div> }"#,
    );
    assert_lazy(&result.code, "./dep", "Dep");
}

#[test]
fn selector_matching_placeholder_of_a_nested_defer_is_lazy_loaded() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '@defer { @defer { <p>x</p> } @placeholder { <app-lazy/> } }',
})
export class Parent {}
"#,
    );
    assert_lazy(&result.code, "./lazy", "LazyCmp");
}

// --- Import removal: names other emitted code needs, and ngc's
// per-declaration `canDefer` rule ---

/// `app/cmps.ts` with two standalone components, `app-lazy` and `app-eager`,
/// a `TOKEN` value and a `CmpOptions` interface.
fn two_cmps(dir: &TempDir) {
    create_test_file(
        dir.path(),
        "app/cmps.ts",
        r#"
import { Component, InjectionToken } from '@angular/core';

@Component({ selector: 'app-lazy', template: 'lazy' })
export class LazyCmp {}

@Component({ selector: 'app-eager', template: 'eager' })
export class EagerCmp {}

export const TOKEN = new InjectionToken<string>('token');

export interface CmpOptions {}
"#,
    );
}

/// A parent deferring `LazyCmp` next to a `jit: true` class that injects it.
fn jit_sibling_source(jit_first: bool) -> String {
    let jit = r#"
@Component({ selector: 'app-jit', template: '', jit: true })
export class JitCmp {
    constructor(lazy: LazyCmp) {}
}
"#;
    let parent = r#"
@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '@defer { <app-lazy/> }',
})
export class Parent {}
"#;
    let (first, second) = if jit_first { (jit, parent) } else { (parent, jit) };
    format!(
        "import {{ Component }} from '@angular/core';\nimport {{ LazyCmp }} from './lazy';\n{first}{second}"
    )
}

#[test]
fn jit_sibling_ctor_parameter_keeps_import_eager_when_declared_first() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(&dir, &jit_sibling_source(true));
    let code = &result.code;
    assert!(compact(code).contains("{type:LazyCmp}"), "{code}");
    assert!(code.contains("import { LazyCmp }"), "{code}");
    assert_eager(code, "./lazy");
}

#[test]
fn jit_sibling_ctor_parameter_keeps_import_eager_when_declared_last() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(&dir, &jit_sibling_source(false));
    let code = &result.code;
    assert!(compact(code).contains("{type:LazyCmp}"), "{code}");
    assert!(code.contains("import { LazyCmp }"), "{code}");
    assert_eager(code, "./lazy");
}

/// A component can inject a class that it defers. Since 22.3.2 the type of the parameter is written
/// through the file's own import, which then stays, but only with the names that types need: the
/// other classes of the declaration load with `import()` alone. Compared with ngtsc 22.3.0, 22.3.2
/// and 22.3.4.
#[test]
fn deferred_component_that_is_injected_is_lazy_loaded() {
    let dir = TempDir::new().unwrap();
    create_test_file(
        dir.path(),
        "app/lazy.ts",
        "import { Component, Injectable } from '@angular/core';
@Component({ selector: 'app-lazy', template: '' }) export class LazyCmp {}
@Component({ selector: 'app-b', template: '' }) export class LazyB {}
@Component({ selector: 'app-c', template: '' }) export default class LazyC {}
@Injectable() export class Svc {}
",
    );
    let plain = |code: &str| {
        compact(code).replace("/*@ts-ignore*/", "").replace("(m)=>", "m=>").replace('"', "'")
    };
    let compile = |version: Option<&str>, imports: &str, component: &str| {
        let options = TransformOptions {
            angular_version: version.map(|version| AngularVersion::parse(version).unwrap()),
            ..options()
        };
        let source = format!(
            "import {{ Component, Injectable, Optional }} from '@angular/core';\n{imports}\n{component}"
        );
        plain(&transform_with(&dir, &source, &options).code)
    };
    let has = |code: &str, expected: &[&str]| {
        for expected in expected {
            assert!(code.contains(&plain(expected)), "expected {expected} in\n{code}");
        }
    };

    let one =
        "@Component({ selector: 'a', imports: [LazyCmp], template: '@defer { <app-lazy/> }' })
export class A { constructor(s: LazyCmp) {} }";
    let both = "@Component({ selector: 'a', imports: [LazyCmp, LazyB], template: '@defer { <app-lazy/><app-b/> }' })
export class A { constructor(@Optional() s: LazyCmp | null) {} }";
    let load = "() => [import('./lazy').then((m) => m.LazyCmp)]";
    let load_both =
        "() => [import('./lazy').then((m) => m.LazyCmp), import('./lazy').then((m) => m.LazyB)]";
    for version in ["22.3.2", "22.3.4"] {
        let code = compile(Some(version), "import { LazyCmp } from './lazy';", one);
        has(
            &code,
            &[
                "import { LazyCmp } from './lazy';",
                &format!("const A_Defer_1_DepsFn = {load};"),
                &format!("i0.ɵsetClassMetadataAsync(A, {load}, (LazyCmp) =>"),
                "i0.ɵɵdirectiveInject(LazyCmp)",
            ],
        );
        // The class a service of the file injects.
        let service = format!(
            "@Injectable() export class S {{ constructor(s: LazyCmp) {{}} }}\n{}",
            both.replace("@Optional() s: LazyCmp | null", "")
        );
        for component in [both, &service] {
            let code =
                compile(Some(version), "import { LazyCmp, LazyB } from './lazy';", component);
            has(
                &code,
                &[
                    "import { LazyCmp } from './lazy';",
                    &format!("const A_Defer_1_DepsFn = {load_both};"),
                    &format!("i0.ɵsetClassMetadataAsync(A, {load_both}, (LazyCmp, LazyB) =>"),
                ],
            );
        }
    }
    let code = compile(Some("22.3.0"), "import { LazyCmp } from './lazy';", one);
    has(
        &code,
        &[
            "import * as i1 from './lazy';",
            &format!("const A_Defer_1_DepsFn = {load};"),
            "i0.ɵɵdirectiveInject(i1.LazyCmp)",
        ],
    );
    assert!(!code.contains("import{LazyCmp}"), "{code}");

    // An import that a type names and `@defer` does not load keeps its declaration eager.
    for version in ["22.3.0", "22.3.4"] {
        let code = compile(
            Some(version),
            "import { Svc, LazyB } from './lazy';",
            "@Component({ selector: 'a', imports: [LazyB], template: '@defer { <app-b/> }' })
export class A { constructor(s: Svc) {} }",
        );
        has(&code, &["const A_Defer_1_DepsFn = () => [LazyB];"]);
    }
}

/// A default import has always been written by its own name. Before 22.3.2 ngtsc defers it and
/// removes the import, which the factory reads: it stays eager here.
#[test]
fn deferred_default_import_that_is_injected() {
    let dir = TempDir::new().unwrap();
    create_test_file(
        dir.path(),
        "app/lazy.ts",
        "import { Component } from '@angular/core';
@Component({ selector: 'app-lazy', template: '' }) export default class LazyCmp {}
",
    );
    let source = "import { Component, Injectable } from '@angular/core';
import LazyCmp from './lazy';
@Injectable() export class Svc { constructor(lazy: LazyCmp) {} }
@Component({ selector: 'app-parent', imports: [LazyCmp], template: '@defer { <app-lazy/> }' })
export class Parent {}
";
    let compile = |version: Option<AngularVersion>| {
        let options = TransformOptions { angular_version: version, ..options() };
        transform_with(&dir, source, &options).code
    };
    for version in [None, Some(AngularVersion::new(22, 3, 2))] {
        let code = compile(version);
        assert!(code.contains("import LazyCmp from './lazy'"), "{code}");
        assert!(compact(&code).contains("ɵɵinject(LazyCmp)"), "{code}");
        assert_lazy(&code, "./lazy", "default");
    }
    let code = compile(Some(AngularVersion::new(22, 3, 0)));
    assert!(code.contains("import LazyCmp from './lazy'"), "{code}");
    assert_eager(&code, "./lazy");
}

#[test]
fn deferred_component_injected_by_a_sibling_uses_a_namespace_import() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(
        &dir,
        r#"
import { Component, Injectable } from '@angular/core';
import { LazyCmp } from './lazy';

@Injectable()
export class Svc {
    constructor(lazy: LazyCmp) {}
}

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '@defer { <app-lazy/> }',
})
export class Parent {}
"#,
    );
    let code = &result.code;
    // Like ngc: the token goes through a namespace import, so the removed
    // named import leaves no dangling reference.
    assert_lazy(code, "./lazy", "LazyCmp");
    assert!(!code.contains("import { LazyCmp }"), "{code}");
    assert!(code.contains("import * as i1 from './lazy'"), "{code}");
    assert!(compact(code).contains("ɵɵinject(i1.LazyCmp)"), "{code}");
}

#[test]
fn sibling_specifier_used_eagerly_keeps_the_declaration_eager() {
    let dir = TempDir::new().unwrap();
    two_cmps(&dir);
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { LazyCmp, EagerCmp } from './cmps';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp, EagerCmp],
    template: '<app-eager/> @defer { <app-lazy/> }',
})
export class Parent {}
"#,
    );
    let code = &result.code;
    assert_eager(code, "./cmps");
    assert!(code.contains("import { LazyCmp, EagerCmp }"), "{code}");
    // Like ngc: `LazyCmp` stays eager but is used only by the block, whose
    // function provides it.
    assert!(compact(code).contains("constParent_Defer_2_DepsFn=()=>[LazyCmp];"), "{code}");
    assert!(compact(code).contains("ɵɵgetComponentDepsFactory(Parent,[EagerCmp])"), "{code}");
}

#[test]
fn sibling_value_specifier_keeps_the_declaration_eager() {
    let dir = TempDir::new().unwrap();
    two_cmps(&dir);
    let result = transform(
        &dir,
        r#"
import { Component, inject } from '@angular/core';
import { LazyCmp, TOKEN } from './cmps';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '@defer { <app-lazy/> }',
})
export class Parent {
    token = inject(TOKEN);
}
"#,
    );
    let code = &result.code;
    assert_eager(code, "./cmps");
    assert!(code.contains("import { LazyCmp, TOKEN }"), "{code}");
}

#[test]
fn inline_type_specifier_does_not_block_deferral() {
    let dir = TempDir::new().unwrap();
    two_cmps(&dir);
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { type EagerCmp, LazyCmp } from './cmps';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '@defer { <app-lazy/> }',
})
export class Parent {
    other?: EagerCmp;
}
"#,
    );
    let code = &result.code;
    assert_lazy(code, "./cmps", "LazyCmp");
    assert!(!code.contains("from \"./cmps\""), "{code}");
}

#[test]
fn all_specifiers_deferred_removes_the_declaration() {
    let dir = TempDir::new().unwrap();
    two_cmps(&dir);
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { LazyCmp, EagerCmp } from './cmps';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp, EagerCmp],
    template: '@defer { <app-lazy/> <app-eager/> }',
})
export class Parent {}
"#,
    );
    let code = &result.code;
    assert_lazy(code, "./cmps", "LazyCmp");
    assert_lazy(code, "./cmps", "EagerCmp");
    assert!(!compact(code).contains("dependencies:"), "{code}");
    assert!(!code.contains("from \"./cmps\""), "{code}");
}

#[test]
fn sibling_specifier_in_deferred_imports_is_an_error() {
    // `imports` uses `LazyCmp`, so ngtsc can't remove the declaration for
    // `EagerCmp` (NG8014).
    let dir = TempDir::new().unwrap();
    two_cmps(&dir);
    let result = try_transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { LazyCmp, EagerCmp } from './cmps';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    deferredImports: [EagerCmp],
    template: '@defer { <app-lazy/> <app-eager/> }',
})
export class Parent {}
"#,
        &before_named_deferred_imports(),
    );
    let messages: Vec<_> = result.diagnostics.iter().map(|error| error.message.as_ref()).collect();
    assert!(
        matches!(messages[..], [message] if message.starts_with("This import contains symbols")),
        "{messages:?}"
    );
}

#[test]
fn sibling_interface_without_type_keeps_the_declaration_eager() {
    // Like ngc, which can't tell an interface from a value here (`AssumeEager`).
    let dir = TempDir::new().unwrap();
    two_cmps(&dir);
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { LazyCmp, CmpOptions } from './cmps';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '@defer { <app-lazy/> }',
})
export class Parent {
    options?: CmpOptions;
}
"#,
    );
    let code = &result.code;
    assert_eager(code, "./cmps");
    assert!(compact(code).contains("constParent_Defer_1_DepsFn=()=>[LazyCmp];"), "{code}");
    assert!(!compact(code).contains("dependencies:"), "{code}");
}

#[test]
fn computed_key_in_a_type_keeps_import_lazy() {
    // ngtsc's `DeferredSymbolTracker` looks into no type.
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '@defer { <app-lazy/> }',
})
export class Parent {
    keyed?: { [LazyCmp]: string };
}
"#,
    );
    let code = &result.code;
    assert!(!code.contains("import { LazyCmp }"), "{code}");
    assert_lazy(code, "./lazy", "LazyCmp");
}

// ---------------------------------------------------------------------------
// Cross-file selector lookup (`cross_file_elision.rs`)
// ---------------------------------------------------------------------------

#[test]
fn namespace_member_does_not_select_an_unexported_class() {
    // `NS.LazyCmp` is recorded as the barrel's `LazyCmp` export, but the
    // top-level `LazyCmp` class is not exported as `LazyCmp` (at most under
    // another name). The `LazyCmp` the barrel exports comes from `./real`
    // (`app-real`), which is used eagerly.
    for export_list in ["", "export { LazyCmp as Alias };"] {
        let dir = TempDir::new().unwrap();
        create_test_file(
            dir.path(),
            "app/real.ts",
            r#"
import { Component } from '@angular/core';

@Component({ selector: 'app-real', template: 'real' })
export class LazyCmp {}
"#,
        );
        create_test_file(
            dir.path(),
            "app/barrel.ts",
            &format!(
                r#"
import {{ Component }} from '@angular/core';

export * from './real';

namespace NS {{
    export class LazyCmp {{}}
}}

@Component({{ selector: 'app-lazy', template: 'lazy' }})
class LazyCmp {{}}

{export_list}
"#
            ),
        );
        let result = transform(
            &dir,
            r#"
import { Component } from '@angular/core';
import { LazyCmp } from './barrel';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '<app-real/> @defer { <app-lazy/> }',
})
export class Parent {}
"#,
        );
        assert_eager(&result.code, "./barrel");
    }
}

#[test]
fn class_exported_by_a_local_export_list_is_lazy_loaded() {
    let dir = TempDir::new().unwrap();
    create_test_file(
        dir.path(),
        "app/lazy.ts",
        r#"
import { Component } from '@angular/core';

@Component({ selector: 'app-lazy', template: 'lazy' })
class Impl {}

export { Impl as LazyCmp };
"#,
    );
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '@defer { <app-lazy/> }',
})
export class Parent {}
"#,
    );
    assert_lazy(&result.code, "./lazy", "LazyCmp");
}

/// The file of a class with `decorator`, and the consts that it reads.
fn decorated(decorator: &str) -> String {
    format!(
        r"
import {{ Component, Directive, Pipe }} from '@angular/core';
import {{ IMPORTED }} from './shared';

const PREFIX = 'c-', SELECTOR = 'c-c', NAME = 'c', selector = SELECTOR, STANDALONE = true;
const SHARED = {{ preserveWhitespaces: true, selector: 'c-d' }};
enum Selectors {{ C = 'c-c' }}

{decorator}
export class C {{ transform() {{}} }}
"
    )
}

/// The dependency function of `@defer { <content> }` in a component that
/// imports the class with `decorator`: from another file, then from its own.
#[track_caller]
fn deps_fns_for(decorator: &str, content: &str) -> [Option<String>; 2] {
    let dir = TempDir::new().unwrap();
    create_test_file(dir.path(), "app/shared.ts", "export const IMPORTED = 'c-c';");
    create_test_file(dir.path(), "app/dep.ts", &decorated(decorator));
    let component = format!(
        "@Component({{ selector: 'a-a', imports: [C], template: '@defer {{ {content} }}' }})\nexport class A {{}}\n"
    );
    let import = "import { Component } from '@angular/core';\nimport { C } from './dep';\n";
    [format!("{import}{component}"), format!("{}{component}", decorated(decorator))].map(|source| {
        let code = compact(&transform(&dir, &source).code);
        let (_, rest) = code.split_once("constA_Defer_1_DepsFn=()=>")?;
        let (deps, _) = rest.split_once(';')?;
        Some(deps.replace("/*@ts-ignore*/", ""))
    })
}

/// ngtsc evaluates `selector`, `name` and `standalone`, and reads the object
/// of the decorator as `reflectObjectLiteral` does.
#[test]
fn class_with_an_evaluated_selector_is_lazy_loaded() {
    for (decorator, content) in [
        ("@Component({ selector: SELECTOR, template: '' })", "<c-c />"),
        ("@Component({ selector: IMPORTED, template: '' })", "<c-c />"),
        ("@Component({ selector: PREFIX + 'c', template: '' })", "<c-c />"),
        ("@Component({ selector: `c-c`, template: '' })", "<c-c />"),
        ("@Component({ selector: `${PREFIX}c`, template: '' })", "<c-c />"),
        ("@Component({ selector: 'c-c' as const, template: '' })", "<c-c />"),
        ("@Component({ selector: ('c-c'), template: '' })", "<c-c />"),
        ("@Component({ 'selector': 'c-c', template: '' })", "<c-c />"),
        ("@Component({ selector, template: '' })", "<c-c />"),
        ("@Component({ selector: 'c-c', template: '' } as any)", "<c-c />"),
        ("@Component(({ selector: 'c-c', template: '' }))", "<c-c />"),
        ("@Component({ ...SHARED, selector: 'c-c', template: '' })", "<c-c />"),
        ("@Component({ selector: 'c-c', template: '', ...SHARED })", "<c-c />"),
        ("@Component({ selector: 'c-c', ['selector']: 'c-d', template: '' })", "<c-c />"),
        ("@Component({ selector: 'c-c', template: '', standalone: !false })", "<c-c />"),
        ("@Component({ selector: 'c-c', template: '', standalone: STANDALONE })", "<c-c />"),
        ("@Component({ template: '' })", "<ng-component />"),
        ("@Component({ selector: '', template: '' })", "<ng-component />"),
        ("@Directive({ selector: SELECTOR })", "<c-c></c-c>"),
        ("@Directive({ selector: `[${PREFIX}c]` } as any)", "<p c-c></p>"),
        ("@Pipe({ name: NAME })", "{{ 1 | c }}"),
        ("@Pipe({ name: 'c', standalone: STANDALONE } as any)", "{{ 1 | c }}"),
    ] {
        assert_eq!(
            deps_fns_for(decorator, content),
            [Some("[import(\"./dep\").then((m)=>m.C)]".to_string()), Some("[C]".to_string())],
            "{decorator}"
        );
    }
}

/// An empty `selector` is none, and the partial declaration lists the class by
/// the default one.
#[test]
fn partial_declaration_lists_a_component_with_an_empty_selector() {
    let dir = TempDir::new().unwrap();
    create_test_file(
        dir.path(),
        "app/dep.ts",
        "import { Component } from '@angular/core';\n@Component({ selector: '', template: '' })\nexport class C {}",
    );
    let result = transform_with(
        &dir,
        r"
import { Component } from '@angular/core';
import { C } from './dep';
@Component({ selector: 'a-a', imports: [C], template: '<ng-component /> @defer { <ng-component /> }' })
export class A {}
",
        &partial_options(),
    );
    let code = compact(&result.code);
    let listed = r#"dependencies:[{kind:"component",type:C,selector:"ng-component"}],deferBlockDependencies:[()=>[C]]"#;
    assert!(code.contains(listed), "{code}");
}

/// Neither do these for ngtsc, which mostly has an error for them.
#[test]
fn class_with_another_selector_is_not_lazy_loaded() {
    for (decorator, content) in [
        ("@Component({ ['selector']: 'c-c', template: '' })", "<c-c />"),
        ("@Component({ ...{ selector: 'c-c' }, template: '' })", "<c-c />"),
        ("@Component({ selector: 'c-d', template: '' })", "<c-c />"),
        ("@Component({ selector: PREFIX + 'd', template: '' })", "<c-c />"),
        ("@Directive({})", "<ng-component />"),
    ] {
        assert_eq!(deps_fns_for(decorator, content), [None, None], "{decorator}");
    }
}

/// The file that a selector is read from is watched.
#[test]
fn file_of_an_imported_selector_is_a_dependency() {
    let dir = TempDir::new().unwrap();
    create_test_file(dir.path(), "app/shared.ts", "export const IMPORTED = 'c-c';");
    let decorator = "@Component({ selector: IMPORTED, template: '' })";
    create_test_file(dir.path(), "app/dep.ts", &decorated(decorator));
    let result = transform(
        &dir,
        r"
import { Component } from '@angular/core';
import { C } from './dep';
@Component({ selector: 'a-a', imports: [C], template: '@defer { <c-c /> }' })
export class A {}
",
    );
    for file in ["app/dep.ts", "app/shared.ts"] {
        assert!(lists(&result.dependencies, &dir, file), "{file}: {:?}", result.dependencies);
    }
}

// --- Per-block dependency functions: ngc's full compilation gives each
// `@defer` block its own `<Cmp>_Defer_<slot>_DepsFn` (`resolveDeferBlocks`,
// `compileDeferBlocks` and `compileDeferResolverFunction`) ---

/// `app/other.ts`, a standalone component `OtherCmp` with `app-other`.
fn other_cmp(dir: &TempDir) {
    create_test_file(
        dir.path(),
        "app/other.ts",
        r"
import { Component } from '@angular/core';

@Component({ selector: 'app-other', template: 'other' })
export class OtherCmp {}
",
    );
}

#[test]
fn each_defer_block_loads_only_its_own_dependencies() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    other_cmp(&dir);
    let result = transform(
        &dir,
        r"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';
import { OtherCmp } from './other';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp, OtherCmp],
    template: '@defer { <app-lazy/> } @defer (on viewport) { <app-other/> } @placeholder { <p>x</p> }',
})
export class Parent {}
",
    );
    let code = &result.code;
    let compact = compact(code);
    assert!(
        compact.contains(
            "constParent_Defer_1_DepsFn=()=>[/*@ts-ignore*/import(\"./lazy\").then((m)=>m.LazyCmp)];\
             constParent_Defer_5_DepsFn=()=>[/*@ts-ignore*/import(\"./other\").then((m)=>m.OtherCmp)];"
        ),
        "Each block must get its own resolver. Output:\n{code}"
    );
    assert!(compact.contains("ɵɵdefer(1,0,Parent_Defer_1_DepsFn)"), "{code}");
    assert!(compact.contains("ɵɵdefer(5,3,Parent_Defer_5_DepsFn,null,4)"), "{code}");
    assert!(!compact.contains("dependencies:"), "{code}");
    assert!(
        compact.contains(
            "setClassMetadataAsync(Parent,()=>[/*@ts-ignore*/import(\"./lazy\").then((m)=>m.LazyCmp),\
             /*@ts-ignore*/import(\"./other\").then((m)=>m.OtherCmp)],(LazyCmp,OtherCmp)=>"
        ),
        "{code}"
    );
}

#[test]
fn eager_dependency_used_in_a_defer_block_is_listed_by_reference() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(
        &dir,
        r"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '<app-lazy/> @defer { <app-lazy/> }',
})
export class Parent {}
",
    );
    let code = &result.code;
    let compact = compact(code);
    assert_eager(code, "./lazy");
    assert!(compact.contains("constParent_Defer_2_DepsFn=()=>[LazyCmp];"), "{code}");
    assert!(compact.contains("ɵɵdefer(2,1,Parent_Defer_2_DepsFn)"), "{code}");
    assert!(compact.contains("ɵɵgetComponentDepsFactory(Parent,[LazyCmp])"), "{code}");
}

#[test]
fn import_referenced_elsewhere_is_listed_by_reference_next_to_a_lazy_one() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    other_cmp(&dir);
    let result = transform(
        &dir,
        r"
import { Component, ViewChild } from '@angular/core';
import { LazyCmp } from './lazy';
import { OtherCmp } from './other';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp, OtherCmp],
    template: '@defer { <app-lazy/><app-other/> }',
})
export class Parent { @ViewChild(LazyCmp) lazy: any; }
",
    );
    let code = &result.code;
    assert!(
        compact(code).contains(
            "constParent_Defer_1_DepsFn=()=>[LazyCmp,/*@ts-ignore*/import(\"./other\").then((m)=>m.OtherCmp)];"
        ),
        "{code}"
    );
}

#[test]
fn same_file_component_used_in_a_defer_block_is_listed_by_reference() {
    let dir = TempDir::new().unwrap();
    let result = transform(
        &dir,
        r"
import { Component } from '@angular/core';

@Component({ selector: 'app-local', template: 'local' })
class LocalCmp {}

@Component({
    selector: 'app-parent',
    imports: [LocalCmp],
    template: '@defer { <app-local/> }',
})
export class Parent {}
",
    );
    let code = &result.code;
    let compact = compact(code);
    assert!(compact.contains("constParent_Defer_1_DepsFn=()=>[LocalCmp];"), "{code}");
    assert!(compact.contains("ɵɵdefer(1,0,Parent_Defer_1_DepsFn)"), "{code}");
    // Like ngc: the block's function provides `LocalCmp`, so it leaves
    // `dependencies`.
    assert!(!compact.contains("dependencies:"), "{code}");
    assert!(!code.contains("setClassMetadataAsync"), "{code}");
}

#[test]
fn defer_block_mixes_a_lazy_import_and_a_same_file_component() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(
        &dir,
        r"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

@Component({ selector: 'app-local', template: 'local' })
export class LocalCmp {}

@Component({
    selector: 'app-parent',
    imports: [LazyCmp, LocalCmp],
    template: '@defer { <app-lazy/><app-local/> }',
})
export class Parent {}
",
    );
    let code = &result.code;
    let compact = compact(code);
    assert!(
        compact.contains(
            "constParent_Defer_1_DepsFn=()=>[/*@ts-ignore*/import(\"./lazy\").then((m)=>m.LazyCmp),LocalCmp];"
        ),
        "{code}"
    );
    assert!(!compact.contains("dependencies:"), "{code}");
}

#[test]
fn nested_defer_block_placeholder_belongs_to_the_outer_block() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    other_cmp(&dir);
    let result = transform(
        &dir,
        r"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';
import { OtherCmp } from './other';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp, OtherCmp],
    template: '@defer { @defer (on viewport) { <app-other/> } @placeholder { <app-lazy/> } }',
})
export class Parent {}
",
    );
    let code = &result.code;
    let compact = compact(code);
    assert!(
        compact
            .contains("constParent_Defer_1_DepsFn=()=>[/*@ts-ignore*/import(\"./lazy\").then((m)=>m.LazyCmp)];"),
        "{code}"
    );
    assert!(
        compact.contains(
            "constParent_Defer_0_Defer_2_DepsFn=()=>[/*@ts-ignore*/import(\"./other\").then((m)=>m.OtherCmp)];"
        ),
        "{code}"
    );
}

#[test]
fn class_metadata_lists_lazy_dependencies_block_by_block() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    other_cmp(&dir);
    let result = transform(
        &dir,
        r"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';
import { OtherCmp } from './other';

@Component({
    selector: 'app-parent',
    imports: [OtherCmp, LazyCmp],
    template: '@defer { <app-lazy/> } @defer (on viewport) { <app-other/> } @placeholder { <p>x</p> }',
})
export class Parent {}
",
    );
    let code = &result.code;
    assert!(
        compact(code).contains(
            "setClassMetadataAsync(Parent,()=>[/*@ts-ignore*/import(\"./lazy\").then((m)=>m.LazyCmp),\
             /*@ts-ignore*/import(\"./other\").then((m)=>m.OtherCmp)],(LazyCmp,OtherCmp)=>"
        ),
        "{code}"
    );
}

#[test]
fn defer_block_without_dependencies_has_no_resolver() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(
        &dir,
        r"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '@defer { <p>x</p> } <app-lazy/>',
})
export class Parent {}
",
    );
    let code = &result.code;
    assert!(compact(code).contains("ɵɵdefer(1,0);"), "{code}");
    assert!(!code.contains("DepsFn"), "{code}");
}

#[test]
fn deps_fn_name_drops_only_the_first_template_suffix() {
    // ngc names the function after `unit.fnName?.replace('_Template', '')`,
    // which replaces the first match only.
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    other_cmp(&dir);
    let result = transform(
        &dir,
        r"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';
import { OtherCmp } from './other';

@Component({ selector: 'app-a', imports: [LazyCmp], template: '@defer { <app-lazy/> }' })
export class Foo {}

@Component({ selector: 'app-b', imports: [OtherCmp], template: '@defer { <app-other/> }' })
export class Foo_Template {}

@Component({
    selector: 'app-c',
    imports: [LazyCmp],
    template: '@if (x) { @defer { <app-lazy/> } }',
})
export class My_TemplateCmp {
    x = true;
}
",
    );
    let code = &result.code;
    let compact = compact(code);
    assert!(
        compact.contains("constFoo_Defer_1_DepsFn=()=>[/*@ts-ignore*/import(\"./lazy\")"),
        "{code}"
    );
    assert!(compact.contains("ɵɵdefer(1,0,Foo_Defer_1_DepsFn)"), "{code}");
    assert!(
        compact.contains("constFoo_Template_Defer_1_DepsFn=()=>[/*@ts-ignore*/import(\"./other\")"),
        "{code}"
    );
    assert!(compact.contains("ɵɵdefer(1,0,Foo_Template_Defer_1_DepsFn)"), "{code}");
    // `My_TemplateCmp`'s block loads the same thing as `Foo`'s, and ngc's
    // file-wide pool hands it `Foo_Defer_1_DepsFn`.
    assert_eq!(compact.matches("ɵɵdefer(1,0,Foo_Defer_1_DepsFn)").count(), 2, "{code}");
    assert!(!compact.contains("MyCmp_Conditional_0_Template_Defer_1_DepsFn"), "{code}");
    assert_eq!(code.matches("const Foo_Defer_1_DepsFn").count(), 1, "{code}");
}

#[test]
fn deps_fns_do_not_move_the_constant_names_of_later_components() {
    // ngc pools the function under its own name (`getSharedFunctionReference`
    // with `useUniqueName` false), which takes no counter value.
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let source = |imports: &str| {
        format!(
            r#"
import {{ Component }} from '@angular/core';
import {{ LazyCmp }} from './lazy';

@Component({{ selector: 'app-local', template: 'local' }})
export class LocalCmp {{}}

@Component({{
    selector: 'app-a',
    imports: [{imports}],
    template: '<p [title]="[1, x]"></p> @defer {{ <app-lazy [title]="[x]"/> }} @defer {{ <app-local/> }}',
}})
export class A1 {{
    x = 1;
}}

@Component({{
    selector: 'app-b',
    imports: [LocalCmp],
    template: '<p [title]="[2, x]"></p> @defer {{ <app-local [title]="{{a: x}}"/> }}',
}})
export class A2 {{
    x = 1;
}}
"#
        )
    };
    // The name of A2's first pure function.
    let a2_constant = |code: &str| {
        let compact = compact(code);
        let end = compact.find("=(a0)=>[2,a0]").expect(code);
        let start = compact[..end].rfind("const").expect(code) + "const".len();
        compact[start..end].to_string()
    };
    let with_deps_fns = transform(&dir, &source("LazyCmp, LocalCmp")).code;
    assert!(with_deps_fns.contains("const A1_Defer_2_DepsFn"), "{with_deps_fns}");
    assert!(with_deps_fns.contains("const A1_Defer_5_DepsFn"), "{with_deps_fns}");
    let without = transform(&dir, &source("")).code;
    assert!(!without.contains("const A1_Defer"), "{without}");
    assert_eq!(a2_constant(&with_deps_fns), a2_constant(&without), "{with_deps_fns}");
}

#[test]
fn block_only_dependencies_leave_dependencies_of_each_component() {
    // Like ngc, a same-file component used only inside `@defer` is provided
    // by the block's function, not by `dependencies`. The second component's
    // function is the first one's, which ngc's single pool finds equivalent
    // (`getSharedFunctionReference`).
    let dir = TempDir::new().unwrap();
    let result = transform(
        &dir,
        r"
import { Component } from '@angular/core';

@Component({ selector: 'app-local', template: 'local' })
export class LocalCmp {}

@Component({ selector: 'app-a', imports: [LocalCmp], template: '@defer { <app-local/> }' })
export class App1 {}

@Component({
    selector: 'app-b',
    imports: [LocalCmp],
    template: '<app-local/> @defer { <app-local/> }',
})
export class App2 {}
",
    );
    let code = &result.code;
    let compact = compact(code);
    assert!(compact.contains("constApp1_Defer_1_DepsFn=()=>[LocalCmp];"), "{code}");
    assert!(compact.contains("ɵɵdefer(2,1,App1_Defer_1_DepsFn);"), "{code}");
    assert!(!compact.contains("App2_Defer_2_DepsFn"), "{code}");
    assert!(!compact.contains("ɵɵgetComponentDepsFactory(App1"), "{code}");
    assert!(compact.contains("ɵɵgetComponentDepsFactory(App2,[LocalCmp])"), "{code}");
}

#[test]
fn deps_fns_reading_an_imported_class_are_one_per_component() {
    // ngc reads an imported class through the identifier in each component's
    // `imports` (a `WrappedNodeExpr`), and `isEquivalent` compares nodes: the
    // blocks of one component share a function, two components don't.
    let dir = TempDir::new().unwrap();
    create_test_file(
        dir.path(),
        "app/deps.ts",
        r"
import { Component } from '@angular/core';

@Component({ selector: 'app-dep', template: 'dep' })
export class Dep {}

@Component({ selector: 'app-dep2', template: 'dep2' })
export class Dep2 {}
",
    );
    let result = transform(
        &dir,
        r"
import { Component } from '@angular/core';
import { Dep, Dep2 } from './deps';

@Component({
    selector: 'app-b',
    imports: [Dep, Dep2],
    template: '<app-dep2/> @defer { <app-dep/> } @defer { <app-dep/> }',
})
export class B {}

@Component({ selector: 'app-c', imports: [Dep, Dep2], template: '<app-dep2/> @defer { <app-dep/> }' })
export class C {}
",
    );
    let code = &result.code;
    let compact = compact(code);
    assert!(compact.contains("constB_Defer_2_DepsFn=()=>[Dep];"), "{code}");
    assert!(compact.contains("ɵɵdefer(2,1,B_Defer_2_DepsFn);"), "{code}");
    assert!(compact.contains("ɵɵdefer(5,4,B_Defer_2_DepsFn);"), "{code}");
    assert!(compact.contains("constC_Defer_2_DepsFn=()=>[Dep];"), "{code}");
    assert!(compact.contains("ɵɵdefer(2,1,C_Defer_2_DepsFn);"), "{code}");
}

#[test]
fn deps_fns_reading_a_const_imports_array_are_shared_by_components() {
    // ngc resolves `imports: IMPORTS` through the `const`, and reads each class
    // through the identifier in its array, which both components share: their
    // equivalent functions are one. Classes outside an `imports` array literal
    // are never lazy-loaded.
    let dir = TempDir::new().unwrap();
    create_test_file(
        dir.path(),
        "app/deps.ts",
        r"
import { Component } from '@angular/core';

@Component({ selector: 'app-dep', template: 'dep' })
export class Dep {}

@Component({ selector: 'app-dep2', template: 'dep2' })
export class Dep2 {}
",
    );
    let source = r"
import { Component } from '@angular/core';
import { Dep, Dep2 } from './deps';

const IMPORTS = [Dep, Dep2];

@Component({ selector: 'app-a', imports: IMPORTS, template: '<app-dep/> @defer { <app-dep2/> }' })
export class A {}

@Component({ selector: 'app-b', imports: IMPORTS, template: '@defer { <app-dep/><app-dep2/> }' })
export class B {}

@Component({ selector: 'app-c', imports: IMPORTS, template: '@defer { <app-dep/><app-dep2/> }' })
export class C {}
";
    let code = &transform(&dir, source).code;
    let compact = compact(code);
    assert!(compact.contains("constA_Defer_2_DepsFn=()=>[Dep2];"), "{code}");
    assert!(compact.contains("ɵɵdefer(2,1,A_Defer_2_DepsFn);"), "{code}");
    assert!(compact.contains("constB_Defer_1_DepsFn=()=>[Dep,Dep2];"), "{code}");
    assert!(!compact.contains("C_Defer_1_DepsFn"), "{code}");
    assert_eq!(compact.matches("ɵɵdefer(1,0,B_Defer_1_DepsFn);").count(), 2, "{code}");
    assert!(code.contains("import { Dep, Dep2 }"), "{code}");
    assert_eager(code, "./deps");

    let code = &transform_with(&dir, source, &partial_options()).code;
    let partial = self::compact(code);
    assert!(partial.contains("deferBlockDependencies:[()=>[Dep2]]"), "{code}");
    assert_eq!(partial.matches("deferBlockDependencies:[()=>[Dep,Dep2]]").count(), 2, "{code}");
}

#[test]
fn deps_fns_read_an_imports_array_through_let_an_alias_and_as_const() {
    // ngc's partial evaluator reads any top-level variable, through `as const`,
    // through a variable naming another one and through a destructuring.
    let dir = TempDir::new().unwrap();
    for declaration in [
        "let IMPORTS = [Dep, Dep2];",
        "const BASE = [Dep, Dep2];\nconst IMPORTS = BASE;",
        "const IMPORTS = [Dep, Dep2] as const;",
        "const [IMPORTS] = [[Dep, Dep2]];",
    ] {
        let source = format!(
            r"
import {{ Component }} from '@angular/core';

@Component({{ selector: 'app-dep', template: 'dep' }})
export class Dep {{}}

@Component({{ selector: 'app-dep2', template: 'dep2' }})
export class Dep2 {{}}

{declaration}

@Component({{ selector: 'app-a', imports: IMPORTS, template: '<app-dep/> @defer {{ <app-dep2/> }}' }})
export class A {{}}
"
        );
        let code = &transform(&dir, &source).code;
        let compact = compact(code);
        assert!(compact.contains("constA_Defer_2_DepsFn=()=>[Dep2];"), "{code}");
        assert!(compact.contains("ɵɵdefer(2,1,A_Defer_2_DepsFn);"), "{code}");

        let code = &transform_with(&dir, &source, &partial_options()).code;
        let partial = self::compact(code);
        assert!(partial.contains("deferBlockDependencies:[()=>[Dep2]]"), "{code}");
        assert!(!partial.contains("type:IMPORTS"), "{code}");
    }
}

// --- ngc's `DeferredSymbolTracker` over the whole file: the `imports`
// entries of every component that defers a class don't keep its import ---

/// Two components listing `LazyCmp` in `imports`, the second after `app-b`'s
/// template.
fn two_parents(lazy_template_b: &str, rest: &str) -> String {
    format!(
        r#"
import {{ Component }} from '@angular/core';
import {{ LazyCmp }} from './lazy';

@Component({{ selector: 'app-a', imports: [LazyCmp], template: '@defer {{ <app-lazy/> }}' }})
export class ParentA {{}}

@Component({{ selector: 'app-b', imports: [LazyCmp], template: '{lazy_template_b}' }})
export class ParentB {{}}
{rest}"#
    )
}

#[test]
fn import_deferred_by_two_components_is_lazy_loaded() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result =
        transform(&dir, &two_parents("@defer (on idle) { <app-lazy/> } @placeholder { p }", ""));
    let code = &result.code;
    let compact = compact(code);
    assert!(
        compact.contains("constParentA_Defer_1_DepsFn=()=>[/*@ts-ignore*/import(\"./lazy\")")
            && compact.contains("ɵɵdefer(2,0,ParentA_Defer_1_DepsFn,null,1);"),
        "Both components must load `LazyCmp` lazily, through one shared function. Output:\n{code}"
    );
    assert!(!code.contains("import { LazyCmp }"), "{code}");
    assert!(
        compact.contains("setClassMetadataAsync(ParentA,()=>[/*@ts-ignore*/import(\"./lazy\")")
            && compact
                .contains("setClassMetadataAsync(ParentB,()=>[/*@ts-ignore*/import(\"./lazy\")"),
        "{code}"
    );
}

#[test]
fn import_used_eagerly_by_another_component_stays_eager() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(&dir, &two_parents("<app-lazy/>", ""));
    let code = &result.code;
    assert_eager(code, "./lazy");
    assert!(code.contains("import { LazyCmp }"), "{code}");
}

#[test]
fn import_listed_by_another_component_that_does_not_use_it_stays_eager() {
    // ngc marks an `imports` entry only for a component whose `@defer`
    // blocks use the class.
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(&dir, &two_parents("@defer { nothing }", ""));
    let code = &result.code;
    assert_eager(code, "./lazy");
    assert!(code.contains("import { LazyCmp }"), "{code}");
}

#[test]
fn import_deferred_by_two_components_and_referenced_elsewhere_stays_eager() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result =
        transform(&dir, &two_parents("@defer { <app-lazy/> }", "export const LAZY = LazyCmp;\n"));
    let code = &result.code;
    assert_eager(code, "./lazy");
    assert!(code.contains("import { LazyCmp }"), "{code}");
}

#[test]
fn import_deferred_by_two_components_and_listed_by_a_module_stays_eager() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(
        &dir,
        &two_parents(
            "@defer { <app-lazy/> }",
            "import { NgModule } from '@angular/core';\n\
             @NgModule({ imports: [LazyCmp] })\nexport class LazyModule {}\n",
        ),
    );
    let code = &result.code;
    assert_eager(code, "./lazy");
    assert!(code.contains("import { LazyCmp }"), "{code}");
}

#[test]
fn specifiers_deferred_by_different_components_remove_the_declaration() {
    let dir = TempDir::new().unwrap();
    two_cmps(&dir);
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { LazyCmp, EagerCmp } from './cmps';

@Component({ selector: 'app-a', imports: [LazyCmp], template: '@defer { <app-lazy/> }' })
export class ParentA {}

@Component({ selector: 'app-b', imports: [EagerCmp], template: '@defer { <app-eager/> }' })
export class ParentB {}
"#,
    );
    let code = &result.code;
    assert_lazy(code, "./cmps", "LazyCmp");
    assert_lazy(code, "./cmps", "EagerCmp");
    // A declaration kept whole is printed with its own quotes.
    assert!(!code.contains("from './cmps'") && !code.contains("from \"./cmps\""), "{code}");
}

#[test]
fn class_two_imports_entries_name_is_loaded_once() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp, LazyCmp],
    template: '@defer { <app-lazy/> }',
})
export class Parent {}
"#,
    );
    let code = &result.code;
    assert!(!code.contains("import { LazyCmp }"), "{code}");
    assert!(
        compact(code).contains(
            "setClassMetadataAsync(Parent,()=>[/*@ts-ignore*/import(\"./lazy\").then((m)=>m.LazyCmp)],(LazyCmp)=>"
        ),
        "{code}"
    );
}

#[test]
fn deps_fns_are_declared_in_pool_order_with_the_constants() {
    // ngtsc's pool keeps one list of statements: the DepsFn is pooled before
    // the pure function and the track function, and declared first.
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let source = r#"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

@Component({
    selector: 'app-a',
    imports: [LazyCmp],
    template: '@defer {<app-lazy/>}<i [title]="[k, 1]"></i>@for (x of xs; track x.id) {}',
})
export class A { k = 1; xs: any[] = []; }
"#;
    let code = transform(&dir, source).code;
    let declared: Vec<&str> = code
        .lines()
        .filter_map(|line| line.strip_prefix("const ").or_else(|| line.strip_prefix("function ")))
        .filter_map(|rest| rest.split([' ', '=', '(']).next())
        .collect();
    assert_eq!(
        declared,
        ["A_Defer_1_DepsFn", "_c0", "_forTrack0", "A_Defer_0_Template", "A_For_5_Template"],
        "{code}"
    );
}

fn partial_options() -> TransformOptions {
    TransformOptions {
        compilation_mode: oxc_angular_compiler::CompilationMode::Partial,
        ..options()
    }
}

#[test]
fn partial_declaration_lazy_loads_a_component_used_only_inside_defer() {
    // Like ngc's `compilePartial`: the blocks are resolved as in a full
    // compilation, and the declaration carries their dependency functions.
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform_with(
        &dir,
        r"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '@defer { <app-lazy/> }',
})
export class Parent {}
",
        &partial_options(),
    );
    let code = &result.code;
    let compact = compact(code);

    assert!(
        compact.contains(
            "deferBlockDependencies:[()=>[/*@ts-ignore*/import(\"./lazy\").then((m)=>m.LazyCmp)]]"
        ),
        "The block's resolver must be in the declaration. Output:\n{code}"
    );
    assert!(!compact.contains("dependencies:[{"), "Output:\n{code}");
    assert!(!code.contains("import { LazyCmp }"), "Output:\n{code}");
    assert!(
        compact.contains(
            "ɵɵngDeclareClassMetadataAsync({minVersion:\"18.0.0\",version:\"22.2.3\",ngImport:i0,type:Parent,resolveDeferredDeps:()=>[/*@ts-ignore*/import(\"./lazy\").then((m)=>m.LazyCmp)],resolveMetadata:(LazyCmp)=>"
        ),
        "Output:\n{code}"
    );

    // The linker wires the resolver into `ɵɵdefer`, as Angular's does.
    let allocator = Allocator::default();
    let linked = oxc_angular_compiler::linker::link(&allocator, code, "parent.component.js");
    let linked = linked.code.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    assert!(
        linked.contains("constParent_Defer_1_DepsFn=()=>[/*@ts-ignore*/import(\"./lazy\")")
            && linked.contains("ɵɵdefer(1,0,Parent_Defer_1_DepsFn)"),
        "Linked:\n{linked}"
    );
}

#[test]
fn partial_declaration_lists_a_null_resolver_for_a_block_without_dependencies() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    other_cmp(&dir);
    let result = transform_with(
        &dir,
        r"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';
import { OtherCmp } from './other';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp, OtherCmp],
    template: '<app-other/> @defer { nothing } @defer { <app-lazy/> <app-other/> }',
})
export class Parent {}
",
        &partial_options(),
    );
    let code = &result.code;
    let compact = compact(code);

    assert!(
        compact.contains(
            "deferBlockDependencies:[null,()=>[/*@ts-ignore*/import(\"./lazy\").then((m)=>m.LazyCmp),OtherCmp]]"
        ),
        "Output:\n{code}"
    );
    assert!(compact.contains("dependencies:[{kind:\"component\",type:OtherCmp"), "Output:\n{code}");
}

// --- Classes nested in a function count with the file's other components ---

#[test]
fn import_deferred_by_a_nested_and_a_top_level_component_is_lazy_in_both() {
    // ngc's `DeferredSymbolTracker` sees every component of the file, nested
    // ones too: both lazy-load `LazyCmp`, and its static import goes.
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

export function make() {
  @Component({ selector: 'app-inner', imports: [LazyCmp], template: '@defer { <app-lazy/> }' })
  class Inner {}
  return Inner;
}

@Component({ selector: 'app-top', imports: [LazyCmp], template: '@defer { <app-lazy/> }' })
export class Top {}
"#,
    );
    let code = &result.code;
    let compact = compact(code);
    assert!(!code.contains("import { LazyCmp }"), "{code}");
    assert!(
        compact.contains("setClassMetadataAsync(Inner,()=>[/*@ts-ignore*/import(\"./lazy\")"),
        "{code}"
    );
    assert!(
        compact.contains("setClassMetadataAsync(Top,()=>[/*@ts-ignore*/import(\"./lazy\")"),
        "{code}"
    );
    assert!(!compact.contains("=()=>[LazyCmp]"), "{code}");
}

#[test]
fn import_deferred_by_two_nested_components_is_lazy_loaded() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

export function one() {
  @Component({ selector: 'app-one', imports: [LazyCmp], template: '@defer { <app-lazy/> }' })
  class One {}
  return One;
}

export function two() {
  @Component({ selector: 'app-two', imports: [LazyCmp], template: '@defer { <app-lazy/> }' })
  class Two {}
  return Two;
}
"#,
    );
    let code = &result.code;
    let compact = compact(code);
    assert!(!code.contains("import { LazyCmp }"), "{code}");
    assert!(
        compact.contains("setClassMetadataAsync(One,()=>[/*@ts-ignore*/import(\"./lazy\")"),
        "{code}"
    );
    assert!(
        compact.contains("setClassMetadataAsync(Two,()=>[/*@ts-ignore*/import(\"./lazy\")"),
        "{code}"
    );
}

#[test]
fn specifiers_deferred_by_a_top_level_and_a_nested_component_remove_the_declaration() {
    let dir = TempDir::new().unwrap();
    two_cmps(&dir);
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { LazyCmp, EagerCmp } from './cmps';

@Component({ selector: 'app-top', imports: [LazyCmp], template: '@defer { <app-lazy/> }' })
export class Top {}

export function make() {
  @Component({ selector: 'app-inner', imports: [EagerCmp], template: '@defer { <app-eager/> }' })
  class Inner {}
  return Inner;
}
"#,
    );
    let code = &result.code;
    assert_lazy(code, "./cmps", "LazyCmp");
    assert_lazy(code, "./cmps", "EagerCmp");
    assert!(!code.contains("from './cmps'") && !code.contains("from \"./cmps\""), "{code}");
}

#[test]
fn nested_component_keeping_its_decorators_keeps_the_import() {
    // `Inner` keeps its decorators and JIT compiles: its `imports` entry
    // stays a reference to `LazyCmp`.
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

export function make() {
  @Component({ selector: 'app-in', imports: [LazyCmp], template: '@defer { <app-lazy/> }', jit: true })
  class Inner {}
  return Inner;
}

@Component({ selector: 'app-top', imports: [LazyCmp], template: '@defer { <app-lazy/> }' })
export class Top {}
"#,
    );
    let code = &result.code;
    assert_eager(code, "./lazy");
    assert!(code.contains("import { LazyCmp }"), "{code}");
}

#[test]
fn named_deferred_imports_component_keeps_its_imports_eager_for_the_file() {
    // With block names, ngc defers no `imports` entry of `Named`, so its
    // `LazyCmp` stays a static reference and `Implicit` can't defer it.
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(
        &dir,
        r"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

@Component({ selector: 'app-implicit', imports: [LazyCmp], template: '@defer { <app-lazy/> }' })
export class Implicit {}

@Component({
    selector: 'app-named',
    imports: [LazyCmp],
    deferredImports: { blk: [] },
    template: '@defer (name blk) { <app-lazy/> }',
})
export class Named {}
",
    );
    let code = &result.code;
    assert!(code.contains("import { LazyCmp } from './lazy';"), "{code}");
    assert!(!code.contains("m.LazyCmp"), "{code}");
}

/// A package laid out like Angular's own: an `exports` map whose `types`
/// condition names bundled typings, which import the class from a chunk and
/// export it. `is_standalone` is the `IsStandalone` type argument of `ɵcmp`.
fn ui_package(dir: &TempDir, is_standalone: &str) {
    create_test_file(
        dir.path(),
        "node_modules/@ui/kit/package.json",
        r#"{
  "name": "@ui/kit",
  "exports": {
    "./bar": { "types": "./types/bar.d.ts", "default": "./fesm2022/bar.mjs" }
  }
}"#,
    );
    create_test_file(
        dir.path(),
        "node_modules/@ui/kit/fesm2022/bar.mjs",
        "export class UiBar {}\nexport class UiShout {}\n",
    );
    create_test_file(
        dir.path(),
        "node_modules/@ui/kit/types/bar.d.ts",
        r"import { UiBar } from './_bar-chunk.js';
export { UiShout } from './_bar-chunk.js';
export { UiBar };
",
    );
    create_test_file(
        dir.path(),
        "node_modules/@ui/kit/types/_bar-chunk.d.ts",
        &format!(
            r#"import * as i0 from '@angular/core';
declare class UiBar {{
    static ɵfac: i0.ɵɵFactoryDeclaration<UiBar, never>;
    static ɵcmp: i0.ɵɵComponentDeclaration<UiBar, "ui-bar", ["uiBar"], {{ "value": {{ "alias": "value"; "required": false; }}; }}, {{}}, never, never, {is_standalone}, never>;
}}
declare class UiShout {{
    static ɵfac: i0.ɵɵFactoryDeclaration<UiShout, never>;
    static ɵpipe: i0.ɵɵPipeDeclaration<UiShout, "shout", {is_standalone}>;
}}
export {{ UiBar, UiShout }};
"#
        ),
    );
}

#[test]
fn package_component_used_only_inside_defer_is_lazy_loaded() {
    let dir = TempDir::new().unwrap();
    ui_package(&dir, "true");
    let result = transform(
        &dir,
        r"
import { Component } from '@angular/core';
import { UiBar } from '@ui/kit/bar';

@Component({
    selector: 'app-parent',
    imports: [UiBar],
    template: '@defer { <ui-bar/> }',
})
export class Parent {}
",
    );
    let code = &result.code;
    assert_lazy(code, "@ui/kit/bar", "UiBar");
    assert!(!compact(code).contains("dependencies:"), "{code}");
    assert!(!code.contains("import { UiBar }"), "{code}");
}

#[test]
fn package_component_also_used_outside_defer_stays_eager() {
    let dir = TempDir::new().unwrap();
    ui_package(&dir, "true");
    let result = transform(
        &dir,
        r"
import { Component } from '@angular/core';
import { UiBar } from '@ui/kit/bar';

@Component({
    selector: 'app-parent',
    imports: [UiBar],
    template: '<ui-bar/> @defer { <ui-bar/> }',
})
export class Parent {}
",
    );
    let code = &result.code;
    assert_eager(code, "@ui/kit/bar");
    assert!(code.contains("import { UiBar }"), "{code}");
}

#[test]
fn package_component_not_declared_standalone_stays_eager() {
    let dir = TempDir::new().unwrap();
    ui_package(&dir, "false");
    let result = transform(
        &dir,
        r"
import { Component } from '@angular/core';
import { UiBar } from '@ui/kit/bar';

@Component({
    selector: 'app-parent',
    imports: [UiBar],
    template: '@defer { <ui-bar/> }',
})
export class Parent {}
",
    );
    let code = &result.code;
    assert_eager(code, "@ui/kit/bar");
    assert!(code.contains("import { UiBar } from '@ui/kit/bar';"), "{code}");
    assert!(compact(code).contains("ɵɵgetComponentDepsFactory(Parent,[UiBar])"), "{code}");
}

#[test]
fn package_pipe_used_only_inside_defer_is_lazy_loaded() {
    let dir = TempDir::new().unwrap();
    ui_package(&dir, "true");
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { UiShout } from '@ui/kit/bar';

@Component({
    selector: 'app-parent',
    imports: [UiShout],
    template: '@defer { {{ "hi" | shout }} }',
})
export class Parent {}
"#,
    );
    let code = &result.code;
    assert_lazy(code, "@ui/kit/bar", "UiShout");
    assert!(!compact(code).contains("dependencies:"), "{code}");
    assert!(!code.contains("import { UiShout }"), "{code}");
}

#[test]
fn package_with_a_types_field_and_export_star_is_lazy_loaded() {
    let dir = TempDir::new().unwrap();
    create_test_file(
        dir.path(),
        "node_modules/old-kit/package.json",
        r#"{ "name": "old-kit", "main": "index.js", "typings": "index.d.ts" }"#,
    );
    create_test_file(dir.path(), "node_modules/old-kit/index.js", "export class OldCard {}\n");
    create_test_file(dir.path(), "node_modules/old-kit/index.d.ts", "export * from './card';\n");
    create_test_file(
        dir.path(),
        "node_modules/old-kit/card.d.ts",
        r#"import * as i0 from '@angular/core';
export declare class OldCard {
    static ɵcmp: i0.ɵɵComponentDeclaration<OldCard, "old-card", never, {}, {}, never, never, true, never>;
}
"#,
    );
    let result = transform(
        &dir,
        r"
import { Component } from '@angular/core';
import { OldCard } from 'old-kit';

@Component({
    selector: 'app-parent',
    imports: [OldCard],
    template: '@defer { <old-card/> }',
})
export class Parent {}
",
    );
    assert_lazy(&result.code, "old-kit", "OldCard");
}

#[test]
fn source_file_re_exporting_a_package_component_is_lazy_loaded() {
    let dir = TempDir::new().unwrap();
    ui_package(&dir, "true");
    create_test_file(dir.path(), "app/ui.ts", "export { UiBar } from '@ui/kit/bar';\n");
    let result = transform(
        &dir,
        r"
import { Component } from '@angular/core';
import { UiBar } from './ui';

@Component({
    selector: 'app-parent',
    imports: [UiBar],
    template: '@defer { <ui-bar/> }',
})
export class Parent {}
",
    );
    assert_lazy(&result.code, "./ui", "UiBar");
}

/// The `.d.ts` text of a standalone component `KCard` with the selector
/// `selector`, written after `prefix` (`export declare `, `declare `,
/// `export default `).
fn declared_card(prefix: &str, selector: &str) -> String {
    format!(
        r#"import * as i0 from '@angular/core';
{prefix}class KCard {{
    static ɵfac: i0.ɵɵFactoryDeclaration<KCard, never>;
    static ɵcmp: i0.ɵɵComponentDeclaration<KCard, "{selector}", never, {{}}, {{}}, never, never, true, never>;
}}
"#
    )
}

/// The `.d.ts` text of an NgModule `name`.
fn declared_module(name: &str) -> String {
    format!(
        r"import * as i0 from '@angular/core';
export declare class {name} {{
    static ɵmod: i0.ɵɵNgModuleDeclaration<{name}, never, never, never>;
    static ɵinj: i0.ɵɵInjectorDeclaration<{name}>;
}}
"
    )
}

/// Write the files of the package `kit` (paths relative to it).
fn kit_package(dir: &TempDir, files: &[(&str, &str)]) {
    for (name, content) in files {
        create_test_file(dir.path(), &format!("node_modules/kit/{name}"), content);
    }
}

/// A parent that imports `KCard` with `import_line` and uses it only inside
/// `@defer`.
fn deferred_card_parent(import_line: &str) -> String {
    format!(
        r"
import {{ Component }} from '@angular/core';
{import_line}

@Component({{
    selector: 'app-parent',
    imports: [KCard],
    template: '@defer {{ <k-card/> }}',
}})
export class Parent {{}}
"
    )
}

/// `KCard` from `module` is lazy-loaded as `member`, and its static import
/// is gone.
fn assert_card_lazy(code: &str, module: &str, member: &str) {
    assert_lazy(code, module, member);
    assert!(!code.contains(&format!("from '{module}'")), "{code}");
    assert!(!compact(code).contains("dependencies:"), "{code}");
}

/// Transform `source` as `app/parent.component.ts` on another thread and
/// return its code, failing when that takes longer than `limit`.
fn transform_within(dir: &TempDir, source: String, limit: std::time::Duration) -> String {
    let path = create_test_file(dir.path(), "app/parent.component.ts", &source);
    let (sender, receiver) = std::sync::mpsc::channel();
    std::thread::spawn(move || {
        let allocator = Allocator::default();
        let result = transform_angular_file(
            &allocator,
            path.to_str().unwrap(),
            &source,
            Some(&options()),
            None,
        );
        let _ = sender.send(result.code);
    });
    receiver.recv_timeout(limit).expect("the transform did not finish in time")
}

#[test]
fn package_export_star_cycle_is_read_once() {
    // Each file of the cycle has two `export *`: walking every path through
    // it takes 2^64 steps. `XModule` is an NgModule, so no path finds a
    // class to defer and none stops the walk early.
    let dir = TempDir::new().unwrap();
    kit_package(
        &dir,
        &[
            (
                "package.json",
                r#"{ "name": "kit", "exports": { ".": { "types": "./index.d.ts", "default": "./index.mjs" } } }"#,
            ),
            ("index.mjs", "export class XModule {}\n"),
            ("index.d.ts", "export * from './a';\nexport * from './b';\nexport * from './d';\n"),
            ("a.d.ts", "export * from './index';\nexport * from './b';\n"),
            ("b.d.ts", "export * from './index';\nexport * from './a';\n"),
            ("d.d.ts", &declared_module("XModule")),
        ],
    );
    let limit = std::time::Duration::from_secs(20);
    let code = transform_within(
        &dir,
        r"
import { Component } from '@angular/core';
import { XModule } from 'kit';

@Component({
    selector: 'app-parent',
    imports: [XModule],
    template: '@defer { <span>x</span> }',
})
export class Parent {}
"
        .to_string(),
        limit,
    );
    assert!(code.contains("import { XModule } from 'kit';"), "{code}");
    assert!(compact(&code).contains("ɵɵgetComponentDepsFactory(Parent,[XModule])"), "{code}");

    // A name no file of the cycle exports.
    let code = transform_within(
        &dir,
        r"
import { Component } from '@angular/core';
import { Missing } from 'kit';

@Component({
    selector: 'app-parent',
    imports: [Missing],
    template: '@defer { <k-missing/> }',
})
export class Parent {}
"
        .to_string(),
        limit,
    );
    assert!(code.contains("import { Missing } from 'kit';"), "{code}");
    assert!(compact(&code).contains("ɵɵgetComponentDepsFactory(Parent,[Missing])"), "{code}");
}

#[test]
fn package_exports_without_a_default_condition_is_lazy_loaded() {
    let dir = TempDir::new().unwrap();
    kit_package(
        &dir,
        &[
            (
                "package.json",
                r#"{ "name": "kit", "type": "module", "exports": { ".": { "types": "./types/index.d.ts", "import": "./index.mjs" } } }"#,
            ),
            ("index.mjs", "export class KCard {}\n"),
            ("types/index.d.ts", &declared_card("export declare ", "k-card")),
        ],
    );
    let result = transform(&dir, &deferred_card_parent("import { KCard } from 'kit';"));
    assert_card_lazy(&result.code, "kit", "KCard");
}

#[test]
fn package_with_types_nested_in_import_condition_is_lazy_loaded() {
    let dir = TempDir::new().unwrap();
    kit_package(
        &dir,
        &[
            (
                "package.json",
                r#"{ "name": "kit", "exports": { ".": {
  "import": { "types": "./index.d.mts", "default": "./index.mjs" },
  "require": { "types": "./index.d.cts", "default": "./index.cjs" }
} } }"#,
            ),
            ("index.mjs", "export class KCard {}\n"),
            ("index.cjs", "exports.KCard = class KCard {};\n"),
            ("index.d.mts", &declared_card("export declare ", "k-card")),
            ("index.d.cts", &declared_card("export declare ", "k-cjs-card")),
        ],
    );
    let result = transform(&dir, &deferred_card_parent("import { KCard } from 'kit';"));
    assert_card_lazy(&result.code, "kit", "KCard");
}

#[test]
fn package_with_only_module_and_typings_fields_is_lazy_loaded() {
    let dir = TempDir::new().unwrap();
    kit_package(
        &dir,
        &[
            (
                "package.json",
                r#"{ "name": "kit", "module": "fesm2015/kit.mjs", "typings": "kit.d.ts" }"#,
            ),
            ("fesm2015/kit.mjs", "export class KCard {}\n"),
            ("kit.d.ts", &declared_card("export declare ", "k-card")),
        ],
    );
    let result = transform(&dir, &deferred_card_parent("import { KCard } from 'kit';"));
    assert_card_lazy(&result.code, "kit", "KCard");
}

#[test]
fn package_typings_found_through_types_versions_are_read() {
    let dir = TempDir::new().unwrap();
    kit_package(
        &dir,
        &[
            (
                "package.json",
                r#"{ "name": "kit", "main": "./index.js", "typesVersions": { "*": { "*": ["dist/types/*"] } } }"#,
            ),
            ("index.js", "export {};\n"),
            ("card.js", "export class KCard {}\n"),
            ("dist/types/card.d.ts", &declared_card("export declare ", "k-card")),
        ],
    );
    let result = transform(&dir, &deferred_card_parent("import { KCard } from 'kit/card';"));
    assert_card_lazy(&result.code, "kit/card", "KCard");
}

#[test]
fn package_main_with_a_sibling_declaration_file_is_lazy_loaded() {
    let dir = TempDir::new().unwrap();
    kit_package(
        &dir,
        &[
            ("package.json", r#"{ "name": "kit", "main": "lib/index.js" }"#),
            ("lib/index.js", "export class KCard {}\n"),
            ("lib/index.d.ts", &declared_card("export declare ", "k-card")),
        ],
    );
    let result = transform(&dir, &deferred_card_parent("import { KCard } from 'kit';"));
    assert_card_lazy(&result.code, "kit", "KCard");
}

#[test]
fn package_types_condition_after_default_is_read() {
    // TypeScript tries `default` first, finds no `index.d.mts` for
    // `index.mjs`, and moves on to `types`.
    let dir = TempDir::new().unwrap();
    kit_package(
        &dir,
        &[
            (
                "package.json",
                r#"{ "name": "kit", "exports": { ".": { "default": "./index.mjs", "types": "./index.d.ts" } } }"#,
            ),
            ("index.mjs", "export class KCard {}\n"),
            ("index.d.ts", &declared_card("export declare ", "k-card")),
        ],
    );
    let result = transform(&dir, &deferred_card_parent("import { KCard } from 'kit';"));
    assert_card_lazy(&result.code, "kit", "KCard");
}

#[test]
fn package_typed_by_an_at_types_package_is_lazy_loaded() {
    let dir = TempDir::new().unwrap();
    kit_package(
        &dir,
        &[
            ("package.json", r#"{ "name": "kit", "main": "index.js" }"#),
            ("index.js", "export class KCard {}\n"),
        ],
    );
    create_test_file(
        dir.path(),
        "node_modules/@types/kit/package.json",
        r#"{ "name": "@types/kit", "types": "index.d.ts" }"#,
    );
    create_test_file(
        dir.path(),
        "node_modules/@types/kit/index.d.ts",
        &declared_card("export declare ", "k-card"),
    );
    let result = transform(&dir, &deferred_card_parent("import { KCard } from 'kit';"));
    assert_card_lazy(&result.code, "kit", "KCard");
}

/// A library built with ng-packagr into `dist/my-lib`. A tsconfig `paths`
/// entry for its directory reads `typings`, not `exports`.
fn dist_library(dir: &TempDir) {
    create_test_file(
        dir.path(),
        "dist/my-lib/package.json",
        r#"{
  "name": "my-lib",
  "module": "fesm2022/my-lib.mjs",
  "typings": "types/my-lib.d.ts",
  "exports": {
    ".": { "types": "./types/my-lib.d.ts", "default": "./fesm2022/my-lib.mjs" }
  }
}"#,
    );
    create_test_file(dir.path(), "dist/my-lib/fesm2022/my-lib.mjs", "export class KCard {}\n");
    create_test_file(
        dir.path(),
        "dist/my-lib/types/my-lib.d.ts",
        &declared_card("export declare ", "k-card"),
    );
}

/// Whether `dependencies` lists `file` of `dir`.
fn lists(dependencies: &[String], dir: &TempDir, file: &str) -> bool {
    let file = std::fs::canonicalize(dir.path().join(file)).unwrap();
    dependencies.iter().any(|d| std::fs::canonicalize(d).is_ok_and(|d| d == file))
}

#[cfg(unix)]
#[test]
fn library_linked_into_node_modules_is_lazy_loaded() {
    // A workspace package (`workspace:*`, `link:`) resolves to its real path,
    // outside `node_modules`.
    let dir = TempDir::new().unwrap();
    dist_library(&dir);
    std::fs::create_dir_all(dir.path().join("node_modules")).unwrap();
    std::os::unix::fs::symlink("../dist/my-lib", dir.path().join("node_modules/my-lib")).unwrap();
    let result = transform(&dir, &deferred_card_parent("import { KCard } from 'my-lib';"));
    assert_card_lazy(&result.code, "my-lib", "KCard");
    // It is rebuilt while the app is watched.
    assert!(
        lists(&result.dependencies, &dir, "dist/my-lib/types/my-lib.d.ts"),
        "{:?}",
        result.dependencies
    );
}

#[test]
fn library_mapped_by_tsconfig_paths_is_lazy_loaded() {
    let dir = TempDir::new().unwrap();
    dist_library(&dir);
    let tsconfig = create_test_file(
        dir.path(),
        "tsconfig.json",
        r#"{ "compilerOptions": { "paths": { "my-lib": ["./dist/my-lib"] } } }"#,
    );
    let options = TransformOptions { tsconfig_path: Some(tsconfig), ..options() };
    let result =
        transform_with(&dir, &deferred_card_parent("import { KCard } from 'my-lib';"), &options);
    assert_card_lazy(&result.code, "my-lib", "KCard");
}

#[test]
fn source_file_next_to_a_declaration_file_is_read_as_source() {
    // `./lazy` is `lazy.ts`, as for TypeScript: its decorator, not the
    // `.d.ts` beside it, gives the selector.
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    create_test_file(
        dir.path(),
        "app/lazy.d.ts",
        r#"import * as i0 from '@angular/core';
export declare class LazyCmp {
    static ɵcmp: i0.ɵɵComponentDeclaration<LazyCmp, "app-other", never, {}, {}, never, never, true, never>;
}
"#,
    );
    let result = transform(
        &dir,
        r"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '@defer { <app-lazy/> }',
})
export class Parent {}
",
    );
    let code = &result.code;
    assert_lazy(code, "./lazy", "LazyCmp");
    assert!(!code.contains("import { LazyCmp }"), "{code}");
    assert!(lists(&result.dependencies, &dir, "app/lazy.ts"), "{:?}", result.dependencies);
}

#[test]
fn package_default_exported_class_is_lazy_loaded_as_default() {
    for typings in [
        declared_card("export default ", "k-card"),
        format!("{}export default KCard;\n", declared_card("declare ", "k-card")),
    ] {
        let dir = TempDir::new().unwrap();
        kit_package(
            &dir,
            &[
                ("package.json", r#"{ "name": "kit", "types": "./index.d.ts" }"#),
                ("index.js", "export default class KCard {}\n"),
                ("index.d.ts", &typings),
            ],
        );
        let result = transform(&dir, &deferred_card_parent("import KCard from 'kit';"));
        assert_card_lazy(&result.code, "kit", "default");
    }
}

#[test]
fn package_export_star_sources_are_read_in_order() {
    // Both stars export a `KCard`: TypeScript keeps the first one's.
    let dir = TempDir::new().unwrap();
    kit_package(
        &dir,
        &[
            ("package.json", r#"{ "name": "kit", "types": "./index.d.ts" }"#),
            ("index.d.ts", "export * from './xa';\nexport * from './ya';\n"),
            ("xa.d.ts", &declared_card("export declare ", "k-a")),
            ("ya.d.ts", &declared_card("export declare ", "k-card")),
        ],
    );
    let result = transform(
        &dir,
        r"
import { Component } from '@angular/core';
import { KCard } from 'kit';

@Component({
    selector: 'app-parent',
    imports: [KCard],
    template: '@defer { <k-a/> }',
})
export class Parent {}
",
    );
    assert_card_lazy(&result.code, "kit", "KCard");
}

#[test]
fn package_export_star_stops_at_the_first_source_exporting_the_name() {
    // The first star's `KCard` is an NgModule: the second's standalone
    // `KCard` is not what the import names.
    let dir = TempDir::new().unwrap();
    kit_package(
        &dir,
        &[
            (
                "package.json",
                r#"{ "name": "kit", "exports": { ".": { "types": "./index.d.ts", "default": "./index.mjs" } } }"#,
            ),
            ("index.mjs", "export class KCard {}\n"),
            ("index.d.ts", "export * from './xa';\nexport * from './ya';\n"),
            ("xa.d.ts", &declared_module("KCard")),
            ("ya.d.ts", &declared_card("export declare ", "k-card")),
        ],
    );
    let result = transform(
        &dir,
        r"
import { Component, CUSTOM_ELEMENTS_SCHEMA } from '@angular/core';
import { KCard } from 'kit';

@Component({
    selector: 'app-parent',
    imports: [KCard],
    schemas: [CUSTOM_ELEMENTS_SCHEMA],
    template: '@defer { <k-card/> }',
})
export class Parent {}
",
    );
    let code = &result.code;
    assert_eager(code, "kit");
    assert!(code.contains("import { KCard } from 'kit';"), "{code}");
    assert!(compact(code).contains("ɵɵgetComponentDepsFactory(Parent,[KCard])"), "{code}");
}

#[test]
fn package_export_import_equals_shadows_export_star() {
    // `export import KCard = Ns.RealModule` is the file's own export, so the
    // standalone `KCard` of `export *` is not what the import names.
    let dir = TempDir::new().unwrap();
    kit_package(
        &dir,
        &[
            (
                "package.json",
                r#"{ "name": "kit", "exports": { ".": { "types": "./index.d.ts", "default": "./index.mjs" } } }"#,
            ),
            ("index.mjs", "export class KCard {}\n"),
            (
                "index.d.ts",
                r"import * as i0 from '@angular/core';
export declare namespace Ns {
    class RealModule {
        static ɵmod: i0.ɵɵNgModuleDeclaration<RealModule, never, never, never>;
    }
}
export import KCard = Ns.RealModule;
export * from './star';
",
            ),
            ("star.d.ts", &declared_card("export declare ", "k-card")),
        ],
    );
    let result = transform(
        &dir,
        r"
import { Component, CUSTOM_ELEMENTS_SCHEMA } from '@angular/core';
import { KCard } from 'kit';

@Component({
    selector: 'app-parent',
    imports: [KCard],
    schemas: [CUSTOM_ELEMENTS_SCHEMA],
    template: '@defer { <k-card/> }',
})
export class Parent {}
",
    );
    let code = &result.code;
    assert_eager(code, "kit");
    assert!(code.contains("import { KCard } from 'kit';"), "{code}");
}

#[test]
fn package_typings_listed_in_file_replacements_are_read_from_the_replacement() {
    // The package's `KCard` is an NgModule; the replacement's is a standalone
    // component, which is what the build reads.
    let dir = TempDir::new().unwrap();
    kit_package(
        &dir,
        &[
            (
                "package.json",
                r#"{ "name": "kit", "exports": { ".": { "types": "./index.d.ts", "default": "./index.mjs" } } }"#,
            ),
            ("index.mjs", "export class KCard {}\n"),
            ("index.d.ts", &declared_module("KCard")),
        ],
    );
    create_test_file(
        dir.path(),
        "app/replacements/kit.d.ts",
        &declared_card("export declare ", "k-card"),
    );
    let options = TransformOptions {
        file_replacements: Some(std::collections::HashMap::from([(
            dir.path().join("node_modules/kit/index.d.ts"),
            dir.path().join("app/replacements/kit.d.ts"),
        )])),
        ..options()
    };
    let result =
        transform_with(&dir, &deferred_card_parent("import { KCard } from 'kit';"), &options);
    assert_card_lazy(&result.code, "kit", "KCard");
    assert!(
        lists(&result.dependencies, &dir, "app/replacements/kit.d.ts"),
        "{:?}",
        result.dependencies
    );
}

/// With `onlyExplicitDeferDependencyImports`, or HMR, the function of a block names the classes it
/// uses without loading them. Under HMR they stay in `dependencies`, too: the live component must
/// fit whatever template comes next.
#[test]
fn implicit_dependencies_can_stay_eager() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let source = r#"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '@defer { <app-lazy/> }',
})
export class Parent {}
"#;
    for (options, dependencies) in [
        (TransformOptions { only_explicit_defer_dependency_imports: true, ..options() }, false),
        (TransformOptions { hmr: true, ..options() }, true),
    ] {
        let code = transform_with(&dir, source, &options).code;
        assert_eager(&code, "./lazy");
        assert!(code.contains("import { LazyCmp } from './lazy'"), "{code}");
        let compact = compact(&code);
        assert!(compact.contains("constParent_Defer_1_DepsFn=()=>[LazyCmp];"), "{code}");
        assert!(compact.contains("ɵɵdefer(1,0,Parent_Defer_1_DepsFn)"), "{code}");
        assert!(!compact.contains("ɵsetClassMetadataAsync"), "{code}");
        assert_eq!(compact.contains("dependencies:"), dependencies, "{code}");
    }
}

/// An interface that shares the name of the class (declaration merging) does
/// not hide it, whichever comes first.
#[test]
fn class_merged_with_an_interface_is_lazy_loaded() {
    let class = "@Component({ selector: 'app-lazy', template: 'lazy' })\nexport class LazyCmp {}";
    let interface = "export interface LazyCmp { a: 1 }";
    let default_class = class.replace("export class", "export default class");
    let default_interface = interface.replace("export interface", "export default interface");
    for (first, second, import, module, member) in [
        (class, interface, "{ LazyCmp }", "./lazy", "LazyCmp"),
        (interface, class, "{ LazyCmp }", "./lazy", "LazyCmp"),
        (class, interface, "{ LazyCmp }", "./barrel", "LazyCmp"),
        (&default_class, &default_interface, "LazyCmp", "./lazy", "default"),
        (&default_interface, &default_class, "LazyCmp", "./lazy", "default"),
    ] {
        let dir = TempDir::new().unwrap();
        create_test_file(
            dir.path(),
            "app/lazy.ts",
            &format!("import {{ Component }} from '@angular/core';\n{first}\n{second}\n"),
        );
        create_test_file(dir.path(), "app/barrel.ts", "export { LazyCmp } from './lazy';");
        let result = transform(
            &dir,
            &format!(
                "import {{ Component }} from '@angular/core';
import {import} from '{module}';
@Component({{
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '@defer {{ <app-lazy/> }}',
}})
export class Parent {{}}
"
            ),
        );
        assert_lazy(&result.code, module, member);
    }
}

/// `./lazy.js` names `lazy.ts`.
#[test]
fn class_imported_by_the_javascript_file_name_is_lazy_loaded() {
    let dir = TempDir::new().unwrap();
    lazy_cmp(&dir);
    let result = transform(
        &dir,
        r#"
import { Component } from '@angular/core';
import { LazyCmp } from './lazy.js';

@Component({
    selector: 'app-parent',
    imports: [LazyCmp],
    template: '@defer { <app-lazy/> }',
})
export class Parent {}
"#,
    );
    assert_lazy(&result.code, "./lazy.js", "LazyCmp");
}

/// A class can be exported by another statement than its declaration, and by other files. ngtsc loads
/// the module that the import names.
#[test]
fn class_exported_by_another_statement_is_lazy_loaded() {
    let class = "import {Component} from '@angular/core';
@Component({selector: 'app-lazy', template: 'lazy'})";
    let star = "export * from './lazy';";
    for (files, import, module, member) in [
        (
            vec![("lazy", format!("{class} class LazyCmp {{}}\nexport default LazyCmp;"))],
            "LazyCmp",
            "./lazy",
            "default",
        ),
        (
            vec![("lazy", format!("{class} export class LazyCmp {{}}\nexport default LazyCmp;"))],
            "LazyCmp",
            "./lazy",
            "default",
        ),
        (
            vec![("lazy", format!("{class} class LazyCmp {{}}\nexport default LazyCmp;"))],
            "{default as LazyCmp}",
            "./lazy",
            "default",
        ),
        (
            vec![
                ("lazy", format!("{class} export class LazyCmp {{}}")),
                ("index", "import {LazyCmp} from './lazy';\nexport default LazyCmp;".into()),
            ],
            "LazyCmp",
            "./index",
            "default",
        ),
        (
            vec![
                ("lazy", format!("{class} export class LazyCmp {{}}")),
                (
                    "index",
                    "import {LazyCmp as Cmp} from './lazy';\nexport {Cmp as LazyCmp};".into(),
                ),
            ],
            "{LazyCmp}",
            "./index",
            "LazyCmp",
        ),
        (
            vec![
                ("lazy", format!("{class} class LazyCmp {{}}\nexport default LazyCmp;")),
                ("index", "export {default as LazyCmp} from './lazy';".into()),
            ],
            "{LazyCmp}",
            "./index",
            "LazyCmp",
        ),
        (
            vec![("lazy", format!("{class} export class LazyCmp {{}}")), ("index", star.into())],
            "{LazyCmp}",
            "./index",
            "LazyCmp",
        ),
        (
            vec![
                ("lazy", format!("{class} export class LazyCmp {{}}\nexport * from './index';")),
                ("more", star.into()),
                ("index", "export * from './none';\nexport * from './more';".into()),
                ("none", "export const none = 1;".into()),
            ],
            "{LazyCmp}",
            "./index",
            "LazyCmp",
        ),
    ] {
        let dir = TempDir::new().unwrap();
        for (name, content) in &files {
            create_test_file(dir.path(), &format!("app/{name}.ts"), content);
        }
        let source = |template: &str| {
            format!(
                "import {{Component}} from '@angular/core';
import {import} from '{module}';
@Component({{selector: 'app-parent', imports: [LazyCmp], template: '{template}'}})
export class Parent {{}}"
            )
        };
        let code = transform(&dir, &source("@defer { <app-lazy/> }")).code;
        assert_lazy(&code, module, member);
        let code = transform(&dir, &source("<app-lazy/> @defer { <app-lazy/> }")).code;
        assert_eager(&code, module);
    }
}
