//! The variables of the names in scope that a view, listener or arrow function does not read.
//!
//! Angular generates a variable for every name each of them can see and drops the unused ones
//! later, so a template with many names and many listeners takes quadratic time and memory. Oxc
//! generates the ones that are read. The others still show in Angular's output: they count in
//! the names of the temporaries, and a local reference or `@let` declaration of the root view
//! makes a listener with a temporary restore the view. The expected output below is ngtsc
//! 22.3's.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, transform_angular_file};

/// The code of a component with `template`, and the bytes it takes to compile it.
fn compile(template: &str) -> (String, usize) {
    let source = format!(
        "import {{ Component }} from '@angular/core';\n\
         @Component({{ selector: 'x-cut', template: `{template}` }})\n\
         export class Cut {{ a: any; f(x?: any): any {{}} }}\n"
    );
    let allocator = Allocator::default();
    let options = TransformOptions::default();
    let result = transform_angular_file(&allocator, "/x/cut.ts", &source, Some(&options), None);
    assert!(result.diagnostics.is_empty(), "{template}: {:?}", result.diagnostics);
    (result.code, allocator.used_bytes())
}

/// Collapses runs of whitespace.
fn squash(code: &str) -> String {
    code.split_whitespace().collect::<Vec<_>>().join(" ")
}

#[track_caller]
fn assert_has(code: &str, expected: &str) {
    let (code, expected) = (squash(code), squash(expected));
    assert!(code.contains(&expected), "expected {expected}\nin {code}");
}

#[test]
fn many_names_and_listeners_take_linear_memory() {
    // Each reads one name of the many it can see
    let shapes: [(&str, fn(usize) -> String); 6] = [
        ("references", |i| format!("<i #r{i}></i><b (c)=\"f(r{i})\"></b>")),
        ("else blocks", |i| {
            format!("<b *ngIf=\"a; else e{i}\">x</b><ng-template #e{i}>{{{{ a }}}}</ng-template>")
        }),
        ("viewport triggers", |i| format!("<i #r{i}></i>@defer (on viewport(r{i})) {{x}}")),
        ("declarations read in listeners", |i| {
            format!("@let l{i} = f({i});<b (c)=\"f(l{i})\"></b>")
        }),
        ("declarations read in blocks", |i| {
            format!("@let l{i} = f({i});@if (a) {{{{{{ l{i} }}}}}}")
        }),
        ("arrow functions", |i| format!("<i #r{i} [c]=\"(x) => f(x, r{i})\"></i>")),
    ];
    for (name, item) in shapes {
        let bytes = |count: usize| {
            let template: String = (0..count).map(item).collect();
            compile(&template).1
        };
        let (small, large) = (bytes(100), bytes(400));
        // 4 times the template
        assert!(large < small * 5, "{name}: {small} bytes, then {large}");
    }
}

#[test]
fn an_unread_name_counts_in_the_name_of_a_temporary() {
    let (code, _) = compile(
        "<i #r></i><i #s></i>\
         <b (c)=\"$safeNavigationMigration(f()?.x())\"></b>\
         @if (a) {\
         <b (d)=\"$safeNavigationMigration(f(s)?.x())\"></b>\
         {{ $safeNavigationMigration(f()?.x) }}\
         <i (e)=\"f(r); $safeNavigationMigration(f()?.x())\" #q></i>}",
    );
    // In the root view: `r`, `s` and the restored view
    assert_has(
        &code,
        "function Cut_Template_b_c_4_listener() { let tmp_3_0; i0.ɵɵrestoreView(_r1); \
         return i0.ɵɵresetView((((tmp_3_0 = ctx.f()) ",
    );
    // In the block: `q`, the next context, `r`, `s` and, in the listeners, the restored view
    assert_has(
        &code,
        "function Cut_Conditional_5_Template_b_d_0_listener() { let tmp_5_0; \
         i0.ɵɵrestoreView(_r2); const ctx_r2 = i0.ɵɵnextContext(); \
         const s_r4 = i0.ɵɵreference(3); \
         return i0.ɵɵresetView((((tmp_5_0 = ctx_r2.f(s_r4)) ",
    );
    // And the statement before
    assert_has(&code, "return i0.ɵɵresetView((((tmp_6_0 = ctx_r2.f()) ");
    assert_has(&code, "i0.ɵɵtextInterpolate((((tmp_4_0 = ctx_r2.f()) ");
}

#[test]
fn an_unread_loop_variable_counts_in_the_name_of_a_temporary() {
    let (code, _) = compile(
        "@for (i of a; track i; let e = $even) {\
         <b (c)=\"$safeNavigationMigration(f($index)?.x())\"></b>\
         @if (e) { {{ $safeNavigationMigration(f(e)?.x) }} }}\
         <i #r [title]=\"((x) => $safeNavigationMigration(f(x)?.x))(1)\"></i>",
    );
    assert_has(
        &code,
        "function Cut_For_1_Template_b_c_0_listener() { let tmp_13_0; \
         const $index_r2 = i0.ɵɵrestoreView(_r1).$index;",
    );
    assert_has(&code, "(tmp_13_0 = ctx_r2.f(((ɵ$index_1_r4 % 2) === 0)))");
    assert_has(&code, "=>(x) =>{ let tmp_2_0; i0.ɵɵrestoreView(view);");
}
