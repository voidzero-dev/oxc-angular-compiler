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
