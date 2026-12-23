//! Angular Build Optimizer for production builds.
//!
//! This module implements the Angular build optimizer, which applies JavaScript
//! AST transformations to pre-compiled Angular packages (`node_modules/@angular/*`)
//! to enable better tree-shaking.
//!
//! ## Transformations
//!
//! The optimizer applies 4 transformations:
//!
//! | Transformation | Purpose |
//! |----------------|---------|
//! | [`elide_metadata`] | Remove `ɵsetClassMetadata()`, `ɵsetClassMetadataAsync()`, `ɵsetClassDebugInfo()` calls |
//! | [`adjust_static_members`] | Wrap static fields (`ɵcmp`, `ɵdir`, `ɵfac`, etc.) in pure IIFE for tree-shaking |
//! | [`mark_top_level_pure`] | Add `/* @__PURE__ */` to top-level calls (except tslib/babel helpers) |
//! | [`adjust_typescript_enums`] | Optimize TS enum patterns to IIFEs |
//!
//! ## Usage
//!
//! ```ignore
//! use oxc_allocator::Allocator;
//! use oxc_angular_compiler::optimizer::{OptimizeOptions, optimize};
//!
//! let allocator = Allocator::default();
//! let code = r#"
//!     import * as i0 from "@angular/core";
//!     class MyComponent {}
//!     MyComponent.ɵcmp = i0.ɵɵdefineComponent({...});
//! "#;
//!
//! let result = optimize(&allocator, code, "component.js", OptimizeOptions::default());
//! println!("{}", result.code);
//! ```

mod adjust_static_members;
mod adjust_typescript_enums;
mod elide_metadata;
mod mark_top_level_pure;

use oxc_allocator::Allocator;
use oxc_parser::Parser;
use oxc_span::SourceType;

pub use adjust_static_members::AdjustStaticMembersTransformer;
pub use adjust_typescript_enums::AdjustTypeScriptEnumsTransformer;
pub use elide_metadata::ElideMetadataTransformer;
pub use mark_top_level_pure::MarkTopLevelPureTransformer;

/// Options for the build optimizer.
#[derive(Debug, Clone, Default)]
pub struct OptimizeOptions {
    /// Generate source maps.
    pub sourcemap: bool,

    /// Remove Angular metadata calls (`ɵsetClassMetadata`, etc.).
    /// Default: true
    pub elide_metadata: bool,

    /// Wrap Angular static members in pure IIFEs for tree-shaking.
    /// Default: true
    pub wrap_static_members: bool,

    /// Add `/* @__PURE__ */` annotations to top-level calls.
    /// Default: true
    pub mark_pure: bool,

    /// Optimize TypeScript enum patterns to IIFEs.
    /// Default: true
    pub adjust_enums: bool,
}

impl OptimizeOptions {
    /// Create options with all transformations enabled.
    pub fn all() -> Self {
        Self {
            sourcemap: false,
            elide_metadata: true,
            wrap_static_members: true,
            mark_pure: true,
            adjust_enums: true,
        }
    }
}

/// Result of optimizing an Angular package file.
#[derive(Debug, Clone, Default)]
pub struct OptimizeResult {
    /// The optimized code.
    pub code: String,

    /// Source map (if sourcemap option was enabled).
    pub map: Option<String>,
}

/// Optimize an Angular package file for better tree-shaking.
///
/// This function applies the Angular build optimizer transformations to
/// pre-compiled Angular packages. It parses the JavaScript, applies the
/// enabled transformations, and generates optimized output.
///
/// # Arguments
///
/// * `allocator` - Memory allocator for the AST
/// * `code` - The JavaScript source code to optimize
/// * `filename` - The filename (used for source maps and error messages)
/// * `options` - Optimization options
///
/// # Returns
///
/// An `OptimizeResult` containing the optimized code and optional source map.
pub fn optimize(
    allocator: &Allocator,
    code: &str,
    filename: &str,
    options: OptimizeOptions,
) -> OptimizeResult {
    // Parse JavaScript (Angular packages are pre-compiled JS, not TypeScript)
    let source_type = SourceType::from_path(filename).unwrap_or(SourceType::mjs());
    let parser_result = Parser::new(allocator, code, source_type).parse();

    // If parsing failed, return original code
    if parser_result.fatal_error || !parser_result.diagnostics.is_empty() {
        return OptimizeResult { code: code.to_string(), map: None };
    }

    let program = parser_result.program;

    // Build up a list of transformations to apply.
    // Each transformation produces a set of edits (deletions, replacements, insertions).
    // We'll collect them all, sort by position, and apply them in reverse order.
    let mut edits: Vec<Edit> = Vec::new();

    // Phase 1: Elide Angular metadata
    if options.elide_metadata {
        let transformer = ElideMetadataTransformer::new();
        edits.extend(transformer.transform(&program, code));
    }

    // Phase 2: Adjust static members (wrap in pure IIFE)
    if options.wrap_static_members {
        let transformer = AdjustStaticMembersTransformer::new();
        edits.extend(transformer.transform(&program, code));
    }

    // Phase 3: Mark top-level calls as pure
    if options.mark_pure {
        let transformer = MarkTopLevelPureTransformer::new();
        edits.extend(transformer.transform(&program, code));
    }

    // Phase 4: Adjust TypeScript enums
    if options.adjust_enums {
        let transformer = AdjustTypeScriptEnumsTransformer::new();
        edits.extend(transformer.transform(&program, code));
    }

    // Apply edits
    let (optimized_code, map) = if options.sourcemap {
        apply_edits_with_sourcemap(code, edits, filename)
    } else {
        (apply_edits(code, edits), None)
    };

    OptimizeResult { code: optimized_code, map }
}

/// A source code edit operation.
#[derive(Debug, Clone)]
pub struct Edit {
    /// Start byte offset in source
    pub start: u32,
    /// End byte offset in source
    pub end: u32,
    /// Replacement text (empty for deletions)
    pub replacement: String,
    /// Priority for ordering edits at the same position (higher = applied later)
    pub priority: i32,
    /// Where the replacement comes from, for the source map: from a byte offset in it on, each
    /// line maps to a source position. In ascending order. Unmapped if empty.
    pub origins: Vec<(usize, u32)>,
}

impl Edit {
    /// Create a deletion edit.
    pub fn delete(start: u32, end: u32) -> Self {
        Self { start, end, replacement: String::new(), priority: 0, origins: Vec::new() }
    }

    /// Create a replacement edit.
    pub fn replace(start: u32, end: u32, replacement: String) -> Self {
        Self { start, end, replacement, priority: 0, origins: Vec::new() }
    }

    /// Create an insertion edit (at a position, replacing nothing).
    pub fn insert(position: u32, text: String) -> Self {
        Self { start: position, end: position, replacement: text, priority: 0, origins: Vec::new() }
    }

    /// Set the priority for this edit.
    pub fn with_priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }

    /// Set the [`Edit::origins`].
    pub fn with_origins(mut self, origins: Vec<(usize, u32)>) -> Self {
        self.origins = origins;
        self
    }
}

/// Apply edits to source code.
///
/// Edits are sorted by position (descending) so that applying them
/// from the end doesn't invalidate earlier positions.
pub fn apply_edits(code: &str, mut edits: Vec<Edit>) -> String {
    if edits.is_empty() {
        return code.to_string();
    }

    // Sort edits by position (descending), then by priority (ascending)
    // This ensures we process from end to start, and lower priority edits first
    edits.sort_by(|a, b| match b.start.cmp(&a.start) {
        std::cmp::Ordering::Equal => a.priority.cmp(&b.priority),
        other => other,
    });

    let mut result = code.to_string();

    for edit in edits {
        let start = edit.start as usize;
        let end = edit.end as usize;

        // Bounds check
        if start > result.len() || end > result.len() || start > end {
            continue;
        }

        result = format!("{}{}{}", &result[..start], edit.replacement, &result[end..]);
    }

    result
}

/// Apply edits to source code and generate a source map.
///
/// Uses the same edit-application algorithm as `apply_edits`, then generates
/// a source map by finding where unchanged source segments appear in the
/// actual output — guaranteeing the sourcemap is consistent with the output
/// regardless of edit ordering.
pub fn apply_edits_with_sourcemap(
    code: &str,
    edits: Vec<Edit>,
    filename: &str,
) -> (String, Option<String>) {
    // Generate the output using the existing algorithm
    let output = apply_edits(code, edits.clone());

    // Generate sourcemap by finding unchanged source segments in the actual output
    let map = generate_sourcemap_from_edits(code, &output, edits, filename);
    (output, Some(map))
}

/// Generate a source map by finding unchanged source segments in the actual output.
///
/// Instead of independently modeling how edits transform positions (which could
/// diverge from `apply_edits`'s reverse-order mutating algorithm), this function:
/// 1. Computes which source byte ranges are untouched by any edit
/// 2. Locates each unchanged segment in the actual output string
/// 3. Generates identity mappings for those segments
///
/// This guarantees the sourcemap is always consistent with the actual output.
fn generate_sourcemap_from_edits(
    source: &str,
    output: &str,
    edits: Vec<Edit>,
    filename: &str,
) -> String {
    let mut builder = oxc_sourcemap::SourceMapBuilder::default();
    builder.set_source_and_content(filename, source);

    if edits.is_empty() {
        // Identity mapping — every line maps 1:1
        add_line_mappings_for_segment(&mut builder, source, (0, 0), (0, 0), None, None, false);
        return builder.into_sourcemap().to_json_string();
    }

    // 1. Collect all edit boundary positions.
    //    Every edit start/end position is a point where the output may differ from
    //    the source. We need to split unchanged ranges at ALL edit positions —
    //    including pure insertions (start == end) — because insertions embed new
    //    text within what would otherwise be a contiguous source segment, breaking
    //    `find(segment)` in step 3.
    let code_len = source.len() as u32;
    let mut boundary_points: Vec<u32> = Vec::new();
    let mut deleted_ranges: Vec<(u32, u32)> = Vec::new();

    for edit in &edits {
        if edit.start > code_len || edit.end > code_len || edit.start > edit.end {
            continue;
        }
        boundary_points.push(edit.start);
        boundary_points.push(edit.end);
        if edit.start < edit.end {
            deleted_ranges.push((edit.start, edit.end));
        }
    }

    boundary_points.push(0);
    boundary_points.push(code_len);
    boundary_points.sort_unstable();
    boundary_points.dedup();

    // Merge overlapping deleted ranges for quick overlap checks
    deleted_ranges.sort_by_key(|r| r.0);
    let mut merged_deleted: Vec<(u32, u32)> = Vec::new();
    for (s, e) in deleted_ranges {
        if let Some(last) = merged_deleted.last_mut() {
            if s <= last.1 {
                last.1 = last.1.max(e);
                continue;
            }
        }
        merged_deleted.push((s, e));
    }

    // 2. Compute unchanged source sub-ranges.
    //    A sub-range [boundary[i], boundary[i+1]) is unchanged if it doesn't
    //    overlap with any deletion range.
    let mut unchanged: Vec<(u32, u32)> = Vec::new();
    for window in boundary_points.windows(2) {
        let (start, end) = (window[0], window[1]);
        if start >= end {
            continue;
        }
        // Check if this sub-range overlaps with any merged deletion
        let overlaps = merged_deleted.iter().any(|(del_s, del_e)| start < *del_e && end > *del_s);
        if !overlaps {
            unchanged.push((start, end));
        }
    }

    // 3. Compute the output byte offset for each unchanged segment and generate mappings.
    //    Instead of using string search (which can false-match replacement text for
    //    short segments like `}`), we compute the exact output position using the
    //    edit shift formula:
    //      output_pos(S) = S + Σ (replacement.len() - (end - start))
    //                      for all edits where end <= S
    //    This is exact for non-overlapping edits.

    // Precompute edit shifts sorted by end position for efficient prefix-sum lookup
    let mut edit_shifts: Vec<(u32, i64)> = edits
        .iter()
        .filter(|e| e.start <= code_len && e.end <= code_len && e.start <= e.end)
        .map(|e| (e.end, e.replacement.len() as i64 - (e.end as i64 - e.start as i64)))
        .collect();
    edit_shifts.sort_by_key(|(end, _)| *end);

    // Source starts of edits that replace non-empty text with non-empty text. Such text maps
    // to the start of what it replaced, also when it starts a line.
    let mut replaced_starts: Vec<u32> = edits
        .iter()
        .filter(|e| e.start < e.end && e.end <= code_len && !e.replacement.is_empty())
        .filter(|e| e.origins.is_empty())
        .map(|e| e.start)
        .collect();
    replaced_starts.sort_unstable();
    replaced_starts.dedup();

    // The edits with origins, in output order, with the shift of the edits before each.
    let mut with_origins: Vec<(&Edit, i64)> = Vec::new();
    if edits.iter().any(|edit| !edit.origins.is_empty()) {
        let mut ordered: Vec<&Edit> = edits.iter().rev().collect();
        ordered.sort_by_key(|edit| (edit.start, std::cmp::Reverse(edit.priority)));
        let mut shift = 0;
        for edit in ordered {
            if !edit.origins.is_empty() {
                with_origins.push((edit, shift));
            }
            shift += edit.replacement.len() as i64 - (i64::from(edit.end) - i64::from(edit.start));
        }
    }
    let mut with_origins = with_origins.into_iter().peekable();
    let mut origin_cursor = LineColCursor::new(source);

    // `unchanged` is in ascending source order, so the edit-shift prefix sum and
    // both line/column cursors only move forward: linear in the input size
    // instead of rescanning from the start for every segment.
    let mut shift_idx = 0;
    let mut net_shift: i64 = 0;
    let mut src_cursor = LineColCursor::new(source);
    let mut out_cursor = LineColCursor::new(output);

    for (src_start, src_end) in &unchanged {
        let segment = &source[*src_start as usize..*src_end as usize];
        if segment.is_empty() {
            continue;
        }
        while let Some((edit, shift)) = with_origins.next_if(|(edit, _)| edit.start <= *src_start) {
            let out_start = (i64::from(edit.start) + shift) as usize;
            add_origin_mappings(&mut builder, edit, out_start, &mut out_cursor, &mut origin_cursor);
        }
        // Compute output byte offset: src_start + net shift from all edits ending at or before src_start
        while let Some((end, shift)) = edit_shifts.get(shift_idx) {
            if *end > *src_start {
                break;
            }
            net_shift += shift;
            shift_idx += 1;
        }
        let output_byte_pos = (*src_start as i64 + net_shift) as usize;

        debug_assert!(
            output_byte_pos + segment.len() <= output.len()
                && &output[output_byte_pos..output_byte_pos + segment.len()] == segment,
            "Sourcemap: computed output position {output_byte_pos} does not match \
             segment {:?} (src {}..{})",
            &segment[..segment.len().min(20)],
            src_start,
            src_end,
        );

        let src_pos = src_cursor.line_col(*src_start as usize);
        let out_pos = out_cursor.line_col(output_byte_pos);
        // What follows the segment can differ between the two sides, and decides
        // whether a `\r` that ends the segment ends a line.
        let src_after = source[*src_end as usize..].chars().next();
        let out_after = output[output_byte_pos + segment.len()..].chars().next();
        let map_trailing_line_start = replaced_starts.binary_search(src_end).is_ok();
        add_line_mappings_for_segment(
            &mut builder,
            segment,
            out_pos,
            src_pos,
            out_after,
            src_after,
            map_trailing_line_start,
        );
    }
    for (edit, shift) in with_origins {
        let out_start = (i64::from(edit.start) + shift) as usize;
        add_origin_mappings(&mut builder, edit, out_start, &mut out_cursor, &mut origin_cursor);
    }

    builder.into_sourcemap().to_json_string()
}

/// Map each line of an edit's replacement, which starts at `out_start`, to its
/// [origin](Edit::origins).
fn add_origin_mappings(
    builder: &mut oxc_sourcemap::SourceMapBuilder,
    edit: &Edit,
    out_start: usize,
    out_cursor: &mut LineColCursor<'_>,
    origin_cursor: &mut LineColCursor<'_>,
) {
    let ends = edit.origins.iter().skip(1).map(|(offset, _)| *offset);
    for (&(start, origin), end) in edit.origins.iter().zip(ends.chain([edit.replacement.len()])) {
        let (src_line, src_col) = origin_cursor.line_col(origin as usize);
        let (mut out_line, mut out_col) = out_cursor.line_col(out_start + start);
        let mut chars = edit.replacement[start..end].chars().peekable();
        let mut at_start = true;
        while let Some(ch) = chars.next() {
            if at_start {
                builder.add_token(out_line, out_col, src_line, src_col, Some(0), None);
            }
            at_start = is_line_break(ch, chars.peek().copied());
            if at_start {
                out_line += 1;
                out_col = 0;
            }
        }
    }
}

/// Whether `ch`, followed by `next`, ends a line. Lines end where a JS engine ends
/// them (ECMAScript `LineTerminatorSequence`): at `\n`, `\r`, U+2028 and U+2029, with
/// `\r\n` ending one line, at its `\n`.
fn is_line_break(ch: char, next: Option<char>) -> bool {
    match ch {
        '\n' | '\u{2028}' | '\u{2029}' => true,
        '\r' => next != Some('\n'),
        _ => false,
    }
}

/// Computes line and column (UTF-16 code units) for byte offsets in a string.
///
/// Lines end as [`is_line_break`] says.
///
/// Source map columns must be in UTF-16 code units per the spec and `oxc_sourcemap`
/// convention. For ASCII this equals byte offset; for multi-byte characters
/// (e.g., `ɵ` U+0275 = 2 UTF-8 bytes but 1 UTF-16 code unit) the values differ.
///
/// The cursor remembers where the previous lookup stopped, so ascending lookups
/// scan the string once in total. A lookup behind the cursor restarts from the
/// beginning.
struct LineColCursor<'a> {
    text: &'a str,
    /// Byte offset of the next unscanned character (always a char boundary).
    offset: usize,
    line: u32,
    col: u32,
}

impl<'a> LineColCursor<'a> {
    fn new(text: &'a str) -> Self {
        Self { text, offset: 0, line: 0, col: 0 }
    }

    /// Line and column after every character that starts before `offset`.
    fn line_col(&mut self, offset: usize) -> (u32, u32) {
        if offset < self.offset {
            *self = Self::new(self.text);
        }
        let mut chars = self.text[self.offset..].chars().peekable();
        while let Some(ch) = chars.next() {
            if self.offset >= offset {
                break;
            }
            if is_line_break(ch, chars.peek().copied()) {
                self.line += 1;
                self.col = 0;
            } else {
                self.col += ch.len_utf16() as u32;
            }
            self.offset += ch.len_utf8();
        }
        (self.line, self.col)
    }
}

/// Add source map mappings for an unchanged segment of source code.
///
/// Adds a mapping at the start of the segment, at the beginning of each new line inside it,
/// and at the start of each token within a line (a run of word characters, or a single
/// punctuation character). A position inside a line, such as a stack frame's, then maps to its
/// own column in the source rather than to the start of the line.
///
/// `out_after` and `src_after` are the characters right after the segment in the output and in
/// the source. They differ when an edit follows the segment, so a `\r` that ends the segment can
/// end a line on one side only (for example, an insertion between the `\r` and `\n` of `\r\n`).
/// Each side then moves on to its own next line or column.
///
/// A line break that ends the segment gets no line-start mapping, because that line starts with
/// whatever comes next: inserted text, which stays unmapped, or the next segment, which adds
/// its own start mapping. The exception is `map_trailing_line_start`, set when the next thing
/// is replacement text: it then maps to the start of the text it replaced, as it would in the
/// middle of a line.
fn add_line_mappings_for_segment(
    builder: &mut oxc_sourcemap::SourceMapBuilder,
    segment: &str,
    (mut out_line, mut out_col): (u32, u32),
    (mut src_line, mut src_col): (u32, u32),
    out_after: Option<char>,
    src_after: Option<char>,
    map_trailing_line_start: bool,
) {
    // Add mapping at the start of this segment
    builder.add_token(out_line, out_col, src_line, src_col, Some(0), None);
    // Whether the current position already has a mapping, so it is not added twice.
    let mut mapped_here = true;
    let mut previous_is_word = false;

    let mut chars = segment.chars().peekable();
    while let Some(ch) = chars.next() {
        let next = chars.peek().copied();
        let is_last = next.is_none();
        // Columns are UTF-16 code units, as `LineColCursor` counts them.
        let width = ch.len_utf16() as u32;
        // Inside the segment both sides hold the same text, so only the last character's
        // break can differ between them.
        let out_break = is_line_break(ch, if is_last { out_after } else { next });
        let src_break = is_line_break(ch, if is_last { src_after } else { next });
        if out_break || src_break {
            if out_break {
                out_line += 1;
                out_col = 0;
            } else {
                out_col += width;
            }
            if src_break {
                src_line += 1;
                src_col = 0;
            } else {
                src_col += width;
            }
            // A break that ends the segment starts a line owned by what comes next (see above).
            if is_last && !map_trailing_line_start {
                break;
            }
            // Add mapping at the start of each new line
            builder.add_token(out_line, out_col, src_line, src_col, Some(0), None);
            mapped_here = true;
            continue;
        }

        let is_word = ch.is_alphanumeric() || ch == '_' || ch == '$';
        if !(mapped_here || ch.is_whitespace() || (is_word && previous_is_word)) {
            builder.add_token(out_line, out_col, src_line, src_col, Some(0), None);
        }
        previous_is_word = is_word;
        mapped_here = false;
        out_col += width;
        src_col += width;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_apply_edits_empty() {
        let code = "hello world";
        let result = apply_edits(code, vec![]);
        assert_eq!(result, code);
    }

    #[test]
    fn test_apply_edits_single_replacement() {
        let code = "hello world";
        let edits = vec![Edit::replace(0, 5, "goodbye".to_string())];
        let result = apply_edits(code, edits);
        assert_eq!(result, "goodbye world");
    }

    #[test]
    fn test_apply_edits_multiple() {
        let code = "hello world";
        let edits = vec![
            Edit::replace(0, 5, "goodbye".to_string()),
            Edit::replace(6, 11, "universe".to_string()),
        ];
        let result = apply_edits(code, edits);
        assert_eq!(result, "goodbye universe");
    }

    #[test]
    fn test_apply_edits_deletion() {
        let code = "hello world";
        let edits = vec![Edit::delete(5, 11)];
        let result = apply_edits(code, edits);
        assert_eq!(result, "hello");
    }

    #[test]
    fn test_apply_edits_insertion() {
        let code = "hello world";
        let edits = vec![Edit::insert(5, " beautiful".to_string())];
        let result = apply_edits(code, edits);
        assert_eq!(result, "hello beautiful world");
    }

    #[test]
    fn test_sourcemap_maps_tokens_after_a_mid_line_edit() {
        // The replacement is longer than the text it replaces, and `ɵ` is two UTF-8 bytes but
        // one UTF-16 code unit, so the code after it sits at a different column in the output
        // than in the source.
        let code = "let a = f(x, yy);";
        let edits = vec![Edit::replace(8, 9, "ɵɵfoo".to_string())];
        let (output, map) = apply_edits_with_sourcemap(code, edits, "x.js");
        assert_eq!(output, "let a = ɵɵfoo(x, yy);");

        let json = map.expect("map requested");
        let map = oxc_sourcemap::SourceMap::from_json_string(&json).unwrap();
        let table = map.generate_lookup_table();
        let src_col_at = |out_col: u32| {
            let token = map.lookup_token(&table, 0, out_col).unwrap();
            (token.get_dst_col(), token.get_src_col())
        };
        // `(`, `x`, `,` and `yy` each map to their own source column.
        assert_eq!(src_col_at(13), (13, 9));
        assert_eq!(src_col_at(14), (14, 10));
        assert_eq!(src_col_at(15), (15, 11));
        assert_eq!(src_col_at(17), (17, 13));
        // Inside a word or on whitespace, a position resolves to the token it belongs to.
        assert_eq!(src_col_at(18), (17, 13));
        assert_eq!(src_col_at(16), (15, 11));
    }

    /// `(dst_line, dst_col, src)`, where `src` is the source `(line, col)` or `None` if unmapped.
    type DecodedToken = (u32, u32, Option<(u32, u32)>);

    /// Decodes `json` and returns every token.
    fn decoded_tokens(json: &str) -> Vec<DecodedToken> {
        let map = oxc_sourcemap::SourceMap::from_json_string(json).unwrap();
        map.get_tokens()
            .map(|t| {
                let src = t.get_source_id().map(|_| (t.get_src_line(), t.get_src_col()));
                (t.get_dst_line(), t.get_dst_col(), src)
            })
            .collect()
    }

    /// Asserts no two tokens share a generated position.
    fn assert_unique_dst(tokens: &[DecodedToken]) {
        let mut dst: Vec<_> = tokens.iter().map(|(l, c, _)| (*l, *c)).collect();
        dst.sort_unstable();
        let len = dst.len();
        dst.dedup();
        assert_eq!(dst.len(), len, "duplicate generated positions in {tokens:?}");
    }

    #[test]
    fn test_sourcemap_inserted_line_is_unmapped() {
        // The segment before the insertion ends with `\n`, so the inserted `X` starts a line.
        let (output, map) =
            apply_edits_with_sourcemap("a\nb\n", vec![Edit::insert(2, "X\n".to_string())], "x.js");
        assert_eq!(output, "a\nX\nb\n");
        let json = map.expect("map requested");
        let tokens = decoded_tokens(&json);
        assert_unique_dst(&tokens);

        let map = oxc_sourcemap::SourceMap::from_json_string(&json).unwrap();
        let table = map.generate_lookup_table();
        let src_at = |line: u32, col: u32| {
            map.lookup_token(&table, line, col)
                .filter(|t| t.get_source_id().is_some())
                .map(|t| (t.get_src_line(), t.get_src_col()))
        };
        assert_eq!(src_at(0, 0), Some((0, 0)));
        // The inserted `X` has no source, so it must not map to `b`.
        assert_eq!(src_at(1, 0), None);
        assert_eq!(src_at(2, 0), Some((1, 0)));
    }

    #[test]
    fn test_sourcemap_replacement_at_line_start_maps_to_replaced_text() {
        // `foo;` starts a line and is replaced, so `bar;` maps to where `foo;` was.
        let (output, map) = apply_edits_with_sourcemap(
            "a\nfoo;\nb\n",
            vec![Edit::replace(2, 6, "bar;".to_string())],
            "x.js",
        );
        assert_eq!(output, "a\nbar;\nb\n");
        let json = map.expect("map requested");
        let tokens = decoded_tokens(&json);
        assert_unique_dst(&tokens);

        let map = oxc_sourcemap::SourceMap::from_json_string(&json).unwrap();
        let table = map.generate_lookup_table();
        let src_at = |line: u32, col: u32| {
            map.lookup_token(&table, line, col)
                .filter(|t| t.get_source_id().is_some())
                .map(|t| (t.get_src_line(), t.get_src_col()))
        };
        assert_eq!(src_at(0, 0), Some((0, 0)));
        assert_eq!(src_at(1, 0), Some((1, 0)));
        assert_eq!(src_at(2, 0), Some((2, 0)));
    }

    #[test]
    fn test_sourcemap_line_after_removed_line_maps_to_its_own_source() {
        // Removing the decorator line leaves `export` at the start of output line 1.
        let code = "x;\n@C({})\nexport class A {}\n";
        let (output, map) =
            apply_edits_with_sourcemap(code, vec![Edit::replace(3, 10, String::new())], "x.js");
        assert_eq!(output, "x;\nexport class A {}\n");
        let json = map.expect("map requested");
        let tokens = decoded_tokens(&json);
        assert_unique_dst(&tokens);

        let map = oxc_sourcemap::SourceMap::from_json_string(&json).unwrap();
        let table = map.generate_lookup_table();
        let token = map.lookup_token(&table, 1, 0).unwrap();
        assert_eq!((token.get_src_line(), token.get_src_col()), (2, 0));
    }

    /// Line and UTF-16 column of byte `offset`, with lines split as a JS engine
    /// splits them: at `\n`, `\r`, U+2028 and U+2029, with `\r\n` counted once.
    fn js_position(text: &str, offset: usize) -> (u32, u32) {
        let (mut line, mut col) = (0, 0);
        for (i, ch) in text[..offset].char_indices() {
            match ch {
                // In `\r\n` the `\n` ends the line, also when it is at `offset`.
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

    /// Applies `edits` to `code` and checks the map: each needle in the output
    /// has a token of its own (at its JS line and column) that points at the
    /// needle's JS line and column in `code`. Each `unmapped` needle in the
    /// output resolves to no source.
    fn assert_needles_map(code: &str, edits: Vec<Edit>, needles: &[&str], unmapped: &[&str]) {
        let (output, map) = apply_edits_with_sourcemap(code, edits, "x.js");
        let json = map.expect("map requested");
        assert_unique_dst(&decoded_tokens(&json));
        let map = oxc_sourcemap::SourceMap::from_json_string(&json).unwrap();
        let table = map.generate_lookup_table();
        for needle in needles {
            let src = js_position(code, code.find(needle).expect("needle in source"));
            let out = js_position(&output, output.find(needle).expect("needle in output"));
            let token = map
                .lookup_token(&table, out.0, out.1)
                .unwrap_or_else(|| panic!("no token for {needle:?} at {out:?} in {output:?}"));
            assert_eq!(
                (
                    (token.get_dst_line(), token.get_dst_col()),
                    (token.get_src_line(), token.get_src_col())
                ),
                (out, src),
                "{needle:?} in {output:?}"
            );
        }
        for needle in unmapped {
            let out = js_position(&output, output.find(needle).expect("needle in output"));
            let src = map
                .lookup_token(&table, out.0, out.1)
                .filter(|t| t.get_source_id().is_some())
                .map(|t| (t.get_src_line(), t.get_src_col()));
            assert_eq!(src, None, "{needle:?} at {out:?} in {output:?} should be unmapped");
        }
    }

    const TERMINATORS: [&str; 5] = ["\n", "\r\n", "\r", "\u{2028}", "\u{2029}"];

    #[test]
    fn test_sourcemap_lines_split_at_every_js_line_terminator() {
        // `ɵ` is one UTF-16 code unit, so columns after it are UTF-16 columns.
        for sep in TERMINATORS {
            let code = format!("let a = 1;{sep}let ɵb = f(a);{sep}  throw ɵb;{sep}");
            // No edit: the identity map.
            assert_needles_map(&code, vec![], &["let ɵb", "f(a)", "a)", "throw", "ɵb;"], &[]);
            // A longer replacement on the first line.
            assert_needles_map(
                &code,
                vec![Edit::replace(4, 5, "aaaa".to_string())],
                &["let ɵb", "f(a)", "a)", "throw", "ɵb;"],
                &[],
            );
        }
    }

    #[test]
    fn test_sourcemap_cr_only_file() {
        let code = "import x from 'x';\r\rclass A {\r  f() {\r    throw x;\r  }\r}\r";
        let edits = vec![
            Edit::insert(19, "import y from 'y';\r".to_string()),
            Edit::replace(20, 27, "let A = class".to_string()),
        ];
        assert_needles_map(code, edits, &["f()", "throw x", "x;", "}\r}"], &["import y"]);
    }

    #[test]
    fn test_sourcemap_inserted_line_after_each_terminator_is_unmapped() {
        // The segment before the insertion ends with the terminator, so the
        // inserted `X` starts a line.
        for sep in TERMINATORS {
            let code = format!("a;{sep}b;{sep}");
            let at = (2 + sep.len()) as u32;
            assert_needles_map(
                &code,
                vec![Edit::insert(at, format!("X;{sep}"))],
                &["a;", "b;"],
                &["X;"],
            );
        }
    }

    #[test]
    fn test_sourcemap_replacement_after_each_terminator_maps_to_replaced_text() {
        for sep in TERMINATORS {
            let code = format!("a;{sep}foo;{sep}b;");
            let at = (2 + sep.len()) as u32;
            let (output, map) = apply_edits_with_sourcemap(
                &code,
                vec![Edit::replace(at, at + 4, "bar;".to_string())],
                "x.js",
            );
            let json = map.expect("map requested");
            let map = oxc_sourcemap::SourceMap::from_json_string(&json).unwrap();
            let table = map.generate_lookup_table();
            let token = map.lookup_token(&table, 1, 0).unwrap();
            assert_eq!(
                (token.get_dst_line(), token.get_src_line(), token.get_src_col()),
                (1, 1, 0),
                "{output:?}"
            );
            assert_needles_map(
                &code,
                vec![Edit::replace(at, at + 4, "bar;".to_string())],
                &["a;", "b;"],
                &[],
            );
        }
    }

    #[test]
    fn test_sourcemap_crlf_split_by_an_insertion() {
        // `X` goes between `\r` and `\n`: the output's `\r` is now a lone CR that
        // ends a line, while in the source it is part of a `\r\n`.
        let code = "a;\r\nthrow b;";
        let edits = vec![Edit::insert(3, "X".to_string())];
        assert_eq!(apply_edits(code, edits.clone()), "a;\rX\nthrow b;");
        assert_needles_map(code, edits, &["a;", "throw", "b;"], &["X"]);
    }

    #[test]
    fn test_sourcemap_crlf_made_by_a_deletion() {
        // Deleting `Z` joins a lone `\r` and a `\n` into one `\r\n` in the output.
        let code = "a;\rZ\nthrow b;";
        let edits = vec![Edit::delete(3, 4)];
        assert_eq!(apply_edits(code, edits.clone()), "a;\r\nthrow b;");
        assert_needles_map(code, edits, &["a;", "throw", "b;"], &[]);
    }

    #[test]
    fn test_sourcemap_cr_ends_a_line_on_one_side_before_a_replacement() {
        // (code, edit, output position of the replacement, source position it maps to)
        let cases = [
            // The `\n` of `\r\n` is replaced: only the output's `\r` ends a line, and
            // `X` maps to where the `\n` was, after the `\r`.
            ("a;\r\n  b;", Edit::replace(3, 4, "X\n".to_string()), (1, 0), (0, 3)),
            // A lone `\r` is followed by replaced text that starts with `\n`: only the
            // source's `\r` ends a line.
            ("a;\rZ  b;", Edit::replace(3, 4, "\n".to_string()), (0, 3), (1, 0)),
        ];
        for (code, edit, out, src) in cases {
            let (output, map) = apply_edits_with_sourcemap(code, vec![edit.clone()], "x.js");
            let json = map.expect("map requested");
            assert_unique_dst(&decoded_tokens(&json));
            let map = oxc_sourcemap::SourceMap::from_json_string(&json).unwrap();
            let table = map.generate_lookup_table();
            let token = map.lookup_token(&table, out.0, out.1).unwrap();
            assert_eq!(
                (
                    (token.get_dst_line(), token.get_dst_col()),
                    (token.get_src_line(), token.get_src_col())
                ),
                (out, src),
                "{output:?}"
            );
            assert_needles_map(code, vec![edit], &["a;", "b;"], &[]);
        }
    }

    #[test]
    fn test_sourcemap_crlf_split_by_a_replacement() {
        // The `\r` of a `\r\n` ends one segment and the `\n` starts the next.
        let code = "a;\r\n  b;";
        let edits = vec![Edit::replace(3, 4, "\n//\n".to_string())];
        assert_eq!(apply_edits(code, edits.clone()), "a;\r\n//\n  b;");
        assert_needles_map(code, edits, &["a;", "b;"], &["//"]);
    }
}
