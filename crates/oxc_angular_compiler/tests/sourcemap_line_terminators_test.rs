//! Source maps count lines as a JS engine does: a lone `\r`, U+2028 and
//! U+2029 end a line just like `\n`, and `\r\n` ends one line. Stack traces
//! then point at the right line in both the output and the source.

use oxc_allocator::Allocator;
use oxc_angular_compiler::linker::{LinkOptions, link_with_options};
use oxc_angular_compiler::{TransformOptions as ComponentTransformOptions, transform_angular_file};

/// Line and UTF-16 column of byte `offset`, splitting lines at every JS line
/// terminator, with `\r\n` counted once.
fn js_position(text: &str, offset: usize) -> (u32, u32) {
    let (mut line, mut col) = (0, 0);
    for (i, ch) in text[..offset].char_indices() {
        match ch {
            '\r' if text[i + 1..].starts_with('\n') => col += 1,
            '\n' | '\r' | '\u{2028}' | '\u{2029}' => {
                line += 1;
                col = 0;
            }
            _ => col += ch.len_utf16() as u32,
        }
    }
    (line, col)
}

/// Checks that each needle in `code` has a token of its own that points at
/// the needle in `source`.
fn assert_needles_map(source: &str, code: &str, map: &str, needles: &[&str]) {
    let map = oxc_sourcemap::SourceMap::from_json_string(map).unwrap();
    let table = map.generate_lookup_table();
    for needle in needles {
        let src = js_position(source, source.find(needle).expect("needle in source"));
        let out =
            js_position(code, code.find(needle).unwrap_or_else(|| panic!("{needle:?} in {code}")));
        let token = map
            .lookup_token(&table, out.0, out.1)
            .unwrap_or_else(|| panic!("no mapping for {needle:?} at {out:?}:\n{code}"));
        assert_eq!(
            (
                (token.get_dst_line(), token.get_dst_col()),
                (token.get_src_line(), token.get_src_col())
            ),
            (out, src),
            "{needle:?} should map to {src:?}:\n{code}"
        );
    }
}

/// A component whose class body is split by `sep`.
fn component_with_separator(sep: &str) -> String {
    format!(
        "import {{ Component }} from '@angular/core';\n\
         \n\
         @Component({{ selector: 'app-test', template: '<b>hi</b>' }})\n\
         export class TestComponent {{{sep}  \
         total(items: number[]): number {{{sep}    \
         if (items.length < 0) {{ throw new Error('negative'); }}{sep}    \
         return items.length;{sep}  \
         }}\n\
         }}\n"
    )
}

fn assert_aot_maps(source: &str) {
    let allocator = Allocator::default();
    let options = ComponentTransformOptions { sourcemap: true, ..Default::default() };
    let result =
        transform_angular_file(&allocator, "app.component.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "compile errored: {:?}", result.diagnostics);
    let map = result.map.expect("map requested");
    assert_needles_map(source, &result.code, &map, &["throw new Error", "return items.length"]);
}

#[test]
fn aot_sourcemap_lone_cr() {
    assert_aot_maps(&component_with_separator("\r"));
}

#[test]
fn aot_sourcemap_cr_only_file() {
    assert_aot_maps(&component_with_separator("\n").replace('\n', "\r"));
}

#[test]
fn aot_sourcemap_crlf_file() {
    assert_aot_maps(&component_with_separator("\n").replace('\n', "\r\n"));
}

#[test]
fn aot_sourcemap_mixed_line_endings() {
    assert_aot_maps(&component_with_separator("\r\n").replacen("\r\n", "\r", 1));
}

#[test]
fn aot_sourcemap_line_and_paragraph_separators() {
    // Between statements, and raw in a string literal (ES2019).
    for sep in ["\u{2028}", "\u{2029}"] {
        assert_aot_maps(&component_with_separator(sep));
        let in_string =
            component_with_separator("\n").replace("'negative'", &format!("'neg{sep}ative'"));
        assert_aot_maps(&in_string);
    }
}

#[test]
fn linker_sourcemap_counts_js_line_terminators() {
    for sep in ["\n", "\r\n", "\r", "\u{2028}", "\u{2029}"] {
        let code = format!(
            "import * as i0 from '@angular/core';{sep}\
             export class Cmp {{{sep}  f() {{ throw new Error('x'); }}{sep}}}{sep}\
             Cmp.ɵcmp = i0.ɵɵngDeclareComponent({{ minVersion: \"14.0.0\", version: \"20.0.0\", \
             type: Cmp, isStandalone: true, selector: \"x-cmp\", ngImport: i0, template: \"<b>hi</b>\" }});{sep}\
             export function after() {{ return 42; }}\n"
        );
        let allocator = Allocator::default();
        let options = LinkOptions { sourcemap: true, ..LinkOptions::default() };
        let result = link_with_options(&allocator, &code, "cmp.mjs", &options);
        assert!(result.linked, "{:?}", result.errors);
        let map = result.map.expect("map requested");
        assert_needles_map(&code, &result.code, &map, &["throw new Error", "return 42"]);
    }
}
