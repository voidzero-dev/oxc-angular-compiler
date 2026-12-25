//! Source maps of files that hold a large string.
//!
//! `json-escape-simd` before 3.1.0 wrote past the end of its buffer, because it
//! relied on its caller for spare capacity that `oxc_sourcemap` relies on it to
//! reserve: from about 256 KiB, the map of an inline template or stylesheet
//! corrupted the heap (a crash there or later, or a map that is not valid JSON).
//! A test build aborts at the write itself.

use oxc_allocator::Allocator;
use oxc_angular_compiler::optimizer::{OptimizeOptions, optimize};
use oxc_angular_compiler::{TransformOptions, transform_angular_file};
use serde_json::Value;

fn repeat(text: &str, len: usize) -> String {
    text.repeat(len / text.len() + 1)
}

/// The map holds `source` unchanged, and valid mappings.
#[track_caller]
fn assert_holds(map: &str, source: &str) {
    let json: Value = serde_json::from_str(map).expect("the map is valid JSON");
    let contents = json["sourcesContent"].as_array().expect("sourcesContent");
    assert_eq!(contents.len(), 1);
    // Not `assert_eq!`, which would print both.
    assert!(contents[0].as_str() == Some(source), "the map holds another source");
    let map = oxc_sourcemap::SourceMap::from_json_string(map).expect("valid mappings");
    assert!(map.get_tokens().next().is_some());
}

/// Lengths around the ones where the buffer's growth left too little room.
const LENGTHS: [usize; 6] = [1 << 10, 100_000, 1 << 18, 300_000, 400_000, 1 << 20];

#[test]
fn a_large_inline_template_or_stylesheet_is_kept() {
    let options = TransformOptions { sourcemap: true, ..Default::default() };
    for len in LENGTHS {
        // Indented with tabs, and blank lines: each tab and line break is escaped.
        let template = repeat("\t\t\t\t\t<li\n\t\t\t\t\t\tid=\"x\"\n\t\t\t\t\t>a</li>\n", len);
        let styles = repeat("\t\t\t.a {\n\t\t\t\tcolor: red;\n\t\t\t}\n\n", len);
        let blank = "\n".repeat(len);
        for source in [
            format!(
                "import {{Component}} from '@angular/core';\n\
                 @Component({{selector: 'a', template: `{template}`}}) export class A {{}}"
            ),
            format!(
                "import {{Component}} from '@angular/core';\n\
                 @Component({{selector: 'a', template: '', styles: [`{styles}`]}}) export class A {{}}"
            ),
            format!("import {{signal}} from '@angular/core';{blank}const a = 1;"),
        ] {
            let allocator = Allocator::default();
            let result = transform_angular_file(&allocator, "a.ts", &source, Some(&options), None);
            assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
            assert_holds(&result.map.expect("map requested"), &source);
        }
    }
}

#[test]
fn a_large_optimized_package_is_kept() {
    let options = OptimizeOptions { sourcemap: true, ..OptimizeOptions::all() };
    for len in LENGTHS {
        let template = repeat("\\t\\t\\t<li\\n\\t\\t\\t\\tid=\\\"x\\\"\\n\\t\\t\\t>a</li>\\n", len);
        let source = format!(
            "import * as i0 from '@angular/core';\n\
             class A {{}}\n\
             (() => {{ (typeof ngDevMode === \"undefined\" || ngDevMode) && \
             i0.ɵsetClassMetadata(A, [{{type: Component, args: [{{template: \"{template}\"}}]}}], \
             null, null); }})();\n\
             export {{A}};"
        );
        let allocator = Allocator::default();
        let result = optimize(&allocator, &source, "a.mjs", options.clone());
        assert_holds(&result.map.expect("map requested"), &source);
    }
}
