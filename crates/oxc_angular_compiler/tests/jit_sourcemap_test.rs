//! JIT mode reprints the edited file to strip TypeScript. The returned source
//! map must describe that reprinted code, not the text before it.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions as ComponentTransformOptions, transform_angular_file};

/// Line and UTF-16 column of the first `needle` in `text`.
fn position(text: &str, needle: &str) -> (u32, u32) {
    let (line, at) = text
        .lines()
        .enumerate()
        .find_map(|(line, l)| l.find(needle).map(|at| (line, l[..at].encode_utf16().count())))
        .unwrap_or_else(|| panic!("{needle:?} not in:\n{text}"));
    (line as u32, at as u32)
}

#[test]
fn jit_sourcemap_maps_the_code_after_typescript_is_stripped() {
    // Single quotes, 2-space indents, type-only code and a parameter property:
    // the printer changes all of these, so lines and columns move.
    let source = r"import { Component } from '@angular/core';
import { Service } from './service';

interface Totals {
  sum: number;
}

@Component({
  selector: 'app-test',
  templateUrl: './app.component.é.html',
  standalone: true,
})
export class TestComponent {
  private label: string = 'x';

  constructor(private readonly service: Service) {}

  total(items: number[]): number {
    const totals: Totals = { sum: 0 };
    for (const item of items) { totals.sum += item; }
    if (totals.sum < 0) { throw new Error('negative'); }
    return this.service.compute(totals.sum);
  }
}
";

    let allocator = Allocator::default();
    let options = ComponentTransformOptions { sourcemap: true, jit: true, ..Default::default() };
    let result =
        transform_angular_file(&allocator, "app.component.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "compile errored: {:?}", result.diagnostics);
    // The printer did reformat the file, so this test exercises the remap.
    assert!(!result.code.contains("interface Totals"), "{}", result.code);
    assert!(!result.code.contains("'negative'"), "{}", result.code);

    let json = result.map.expect("map requested");
    let map = oxc_sourcemap::SourceMap::from_json_string(&json).unwrap();
    assert_eq!(map.get_sources().collect::<Vec<_>>(), vec!["app.component.ts"]);
    assert_eq!(map.get_source_contents().collect::<Vec<_>>(), vec![Some(source)]);

    let table = map.generate_lookup_table();
    for needle in [
        "throw new Error",
        "this.service.compute(",
        "service.compute(",
        "compute(",
        "totals.sum += item",
        "for (const item of items)",
        "constructor(",
    ] {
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
}

/// Line and UTF-16 column of byte `offset`, splitting lines at `\n` only. This
/// is how the edit map (and so the AOT map) counts lines in the source.
fn lf_position(text: &str, offset: usize) -> (u32, u32) {
    let before = &text[..offset];
    let line_start = before.rfind('\n').map_or(0, |i| i + 1);
    (before.matches('\n').count() as u32, before[line_start..].encode_utf16().count() as u32)
}

/// Line and UTF-16 column of byte `offset`, splitting lines at every
/// ECMAScript line terminator (`\r\n` counts once). This is how the printer
/// counts lines in its output, and how a JS engine reports them.
fn js_position(text: &str, offset: usize) -> (u32, u32) {
    let (mut line, mut col) = (0, 0);
    let mut chars = text[..offset].chars().peekable();
    while let Some(ch) = chars.next() {
        match ch {
            '\r' if chars.peek() == Some(&'\n') => {}
            '\n' | '\r' | '\u{2028}' | '\u{2029}' => {
                line += 1;
                col = 0;
            }
            _ => col += ch.len_utf16() as u32,
        }
    }
    (line, col)
}

/// Compile `source` in JIT mode and check that each needle in the output maps
/// back to the exact place it came from in `source`.
fn assert_jit_maps_needles(source: &str, needles: &[&str]) {
    let allocator = Allocator::default();
    let options = ComponentTransformOptions { sourcemap: true, jit: true, ..Default::default() };
    let result =
        transform_angular_file(&allocator, "app.component.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "compile errored: {:?}", result.diagnostics);
    let json = result.map.expect("map requested");
    let map = oxc_sourcemap::SourceMap::from_json_string(&json).unwrap();
    let table = map.generate_lookup_table();
    for needle in needles {
        let src_offset = source.find(needle).unwrap_or_else(|| panic!("{needle:?} not in source"));
        let out_offset = result
            .code
            .find(needle)
            .unwrap_or_else(|| panic!("{needle:?} not in:\n{}", result.code));
        let (out_line, out_col) = js_position(&result.code, out_offset);
        let token = map.lookup_token(&table, out_line, out_col).unwrap_or_else(|| {
            panic!("no mapping for {needle:?} at {out_line}:{out_col}:\n{}", result.code)
        });
        assert_eq!(
            (token.get_dst_line(), token.get_dst_col()),
            (out_line, out_col),
            "{needle:?} at output {out_line}:{out_col} has no token of its own:\n{}",
            result.code
        );
        assert_eq!(
            (token.get_src_line(), token.get_src_col()),
            lf_position(source, src_offset),
            "{needle:?} at output {out_line}:{out_col} maps to the wrong place:\n{}",
            result.code
        );
    }
}

/// A component whose class body is split by `sep` in a few places.
fn component_with_separator(sep: &str) -> String {
    format!(
        "import {{ Component }} from '@angular/core';\n\
         \n\
         @Component({{ selector: 'app-test', template: '' }})\n\
         export class TestComponent {{{sep}  \
         total(items: number[]): number {{{sep}    \
         if (items.length < 0) {{ throw new Error('negative'); }}{sep}    \
         return items.length;{sep}  \
         }}\n\
         }}\n"
    )
}

const NEEDLES: &[&str] = &["throw new Error", "return items.length"];

#[test]
fn jit_sourcemap_lone_cr() {
    assert_jit_maps_needles(&component_with_separator("\r"), NEEDLES);
}

#[test]
fn jit_sourcemap_cr_only_file() {
    let source = component_with_separator("\n").replace('\n', "\r");
    assert_jit_maps_needles(&source, NEEDLES);
}

#[test]
fn jit_sourcemap_crlf_file() {
    let source = component_with_separator("\n").replace('\n', "\r\n");
    assert_jit_maps_needles(&source, NEEDLES);
}

#[test]
fn jit_sourcemap_mixed_line_endings() {
    let source = component_with_separator("\r\n").replacen("\r\n", "\r", 1);
    assert_jit_maps_needles(&source, NEEDLES);
}

#[test]
fn jit_sourcemap_line_and_paragraph_separators_between_statements() {
    assert_jit_maps_needles(&component_with_separator("\u{2028}"), NEEDLES);
    assert_jit_maps_needles(&component_with_separator("\u{2029}"), NEEDLES);
}

#[test]
fn jit_sourcemap_line_separator_in_a_string() {
    // A raw LS/PS is allowed in a string literal (ES2019).
    for sep in ["\u{2028}", "\u{2029}"] {
        let source =
            component_with_separator("\n").replace("'negative'", &format!("'neg{sep}ative'"));
        assert_jit_maps_needles(&source, &["throw new Error", "return items.length"]);
    }
}

#[test]
fn jit_sourcemap_line_separator_in_a_template_literal() {
    // The printer escapes LS/PS in strings but keeps them raw in a template
    // literal, so here the output itself has a line break the map must count.
    for sep in ["\u{2028}", "\u{2029}"] {
        let source = component_with_separator("\n")
            .replace("'negative'", &format!("`neg{sep}ative`"))
            .replace("    return", &format!("    const s = `a{sep}b`; return"));
        assert_jit_maps_needles(&source, &["throw new Error", "return items.length"]);
    }
}
