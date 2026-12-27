//! Angular Build Optimizer for production builds.
//!
//! This module implements the Angular build optimizer: JavaScript transformations that let a
//! bundler drop unused Angular code. It is a port of the "advanced optimizations" of the Angular
//! CLI (`@angular/build`, `src/tools/oxc/oxc-transform.ts`), for pre-compiled packages
//! (`node_modules/@angular/*`) as well as the compiled code of an application.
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
mod purity;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    ArrowFunctionExpression, BlockStatement, CallExpression, Class, Function, FunctionBody,
    FunctionType, NewExpression, Program, Statement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_parser::Parser;
use oxc_span::SourceType;
use oxc_syntax::scope::ScopeFlags;

use adjust_static_members::adjust_static_members;
use adjust_typescript_enums::adjust_typescript_enums;
use elide_metadata::is_metadata_call;
use mark_top_level_pure::{is_markable_call, is_side_effect_free_constructor};
use purity::SourceText;

use crate::output::source_map::{EmittedCode, MapFiles, Mark, MarkTokens, SourcePositions};
use crate::util::{is_line_break, plain_run};

/// The pure annotation string.
const PURE_ANNOTATION: &str = "/* @__PURE__ */ ";

/// The pure annotation for IIFEs (uses #__PURE__ format to match Angular's output).
const PURE_IIFE_ANNOTATION: &str = "/*#__PURE__*/";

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

    /// Also wrap classes that TypeScript's `__decorate` helper is called for. Decorators can have
    /// side effects, so set it only for files known to have none (`sideEffects: false` in their
    /// `package.json`).
    pub wrap_decorators: bool,

    /// Add `/* @__PURE__ */` annotations to top-level calls. Any call can have side effects, so
    /// set it only for `@angular/*` files known to have none.
    /// Default: true
    pub mark_pure: bool,

    /// Add `/* @__PURE__ */` annotations to top-level `new InjectionToken()` expressions, which
    /// are free of side effects in any file.
    /// Default: true
    pub mark_injection_tokens: bool,

    /// Optimize TypeScript enum patterns to IIFEs.
    /// Default: true
    pub adjust_enums: bool,
}

impl OptimizeOptions {
    /// Create options with all transformations enabled, for a file without side effects.
    pub fn all() -> Self {
        Self {
            sourcemap: false,
            elide_metadata: true,
            wrap_static_members: true,
            wrap_decorators: true,
            mark_pure: true,
            mark_injection_tokens: true,
            adjust_enums: true,
        }
    }
}

/// Result of optimizing a JavaScript file.
#[derive(Debug, Clone, Default)]
pub struct OptimizeResult {
    /// The optimized code.
    pub code: String,

    /// Source map (if sourcemap option was enabled and the code changed).
    pub map: Option<String>,
}

/// Optimize a compiled Angular file for better tree-shaking.
///
/// This function applies the Angular build optimizer transformations to
/// compiled Angular code. It parses the JavaScript, applies the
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
    // Too deep to parse: return original code, as if parsing failed
    if !crate::parser::source_fits(code) {
        return OptimizeResult { code: code.to_string(), map: None };
    }

    // An application's `.ts` file is compiled to JavaScript already, where `a < b, c > (d)` is no
    // call with type arguments.
    let source_type = SourceType::from_path(filename)
        .ok()
        .filter(|source_type| !source_type.is_typescript())
        .unwrap_or(SourceType::mjs());
    let parser_result = Parser::new(allocator, code, source_type).parse();

    // If parsing failed, return original code
    if parser_result.fatal_error || !parser_result.diagnostics.is_empty() {
        return OptimizeResult { code: code.to_string(), map: None };
    }

    let sourcemap = options.sourcemap;
    let mut optimizer = Optimizer {
        source: SourceText { text: code, comments: &parser_result.program.comments },
        options,
        edits: Vec::new(),
        function_depth: 0,
        class_depth: 0,
        in_function_expression: false,
    };
    optimizer.visit_program(&parser_result.program);
    let edits = optimizer.edits;

    let (code, map) = if edits.is_empty() {
        (code.to_string(), None)
    } else if sourcemap {
        apply_edits_with_sourcemap(code, edits, filename)
    } else {
        (apply_edits(code, edits), None)
    };
    OptimizeResult { code, map }
}

/// Collects the edits of all enabled transformations in one walk over the program.
struct Optimizer<'s> {
    source: SourceText<'s>,
    options: OptimizeOptions,
    edits: Vec<Edit>,
    /// Number of functions around the current node.
    function_depth: u32,
    /// Number of classes around the current node.
    class_depth: u32,
    /// Whether the innermost function around the current node is a function expression (or
    /// method) or an arrow function, not a function declaration.
    in_function_expression: bool,
}

impl Optimizer<'_> {
    /// The body of the program, a function or a block.
    fn adjust_statements(&mut self, statements: &[Statement<'_>]) {
        if self.options.adjust_enums {
            adjust_typescript_enums(statements, self.source.text, &mut self.edits);
        }
        if self.options.wrap_static_members {
            adjust_static_members(
                statements,
                self.source,
                self.options.wrap_decorators,
                &mut self.edits,
            );
        }
    }

    /// Whether the current node runs when the module does. The CLI counts all of a class out,
    /// also what runs when the class is defined.
    fn at_top_level(&self) -> bool {
        self.function_depth == 0 && self.class_depth == 0
    }

    fn mark_pure(&mut self, position: u32, annotation: &str) {
        // `a()` and `a().b()` start at one place, where one annotation is enough
        let marked = self.edits.last().is_some_and(|edit| {
            edit.start == position && edit.end == position && edit.priority == 0
        });
        if !marked && !self.source.has_pure_comment(position) {
            self.edits.push(Edit::insert(position, annotation.to_string()));
        }
    }

    fn in_function(&mut self, is_expression: bool, walk: impl FnOnce(&mut Self)) {
        let outer = std::mem::replace(&mut self.in_function_expression, is_expression);
        self.function_depth += 1;
        walk(self);
        self.function_depth -= 1;
        self.in_function_expression = outer;
    }
}

impl<'a> Visit<'a> for Optimizer<'_> {
    fn visit_program(&mut self, program: &Program<'a>) {
        self.adjust_statements(&program.body);
        walk::walk_program(self, program);
    }

    fn visit_function_body(&mut self, body: &FunctionBody<'a>) {
        self.adjust_statements(&body.statements);
        walk::walk_function_body(self, body);
    }

    fn visit_block_statement(&mut self, block: &BlockStatement<'a>) {
        self.adjust_statements(&block.body);
        walk::walk_block_statement(self, block);
    }

    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        let is_expression = function.r#type == FunctionType::FunctionExpression;
        self.in_function(is_expression, |visitor| walk::walk_function(visitor, function, flags));
    }

    fn visit_arrow_function_expression(&mut self, function: &ArrowFunctionExpression<'a>) {
        self.in_function(true, |visitor| walk::walk_arrow_function_expression(visitor, function));
    }

    fn visit_class(&mut self, class: &Class<'a>) {
        self.class_depth += 1;
        walk::walk_class(self, class);
        self.class_depth -= 1;
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if self.options.elide_metadata && self.in_function_expression && is_metadata_call(call) {
            self.edits.push(Edit::replace(call.span.start, call.span.end, "void 0".to_string()));
            return;
        }
        if self.options.mark_pure && self.at_top_level() && is_markable_call(call) {
            let annotation = if call.callee.without_parentheses().is_function() {
                PURE_IIFE_ANNOTATION
            } else {
                PURE_ANNOTATION
            };
            self.mark_pure(call.span.start, annotation);
        }
        walk::walk_call_expression(self, call);
    }

    fn visit_new_expression(&mut self, expr: &NewExpression<'a>) {
        if (self.options.mark_pure
            || (self.options.mark_injection_tokens && is_side_effect_free_constructor(expr)))
            && self.at_top_level()
        {
            self.mark_pure(expr.span.start, PURE_ANNOTATION);
        }
        walk::walk_new_expression(self, expr);
    }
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
    /// Priority for ordering edits at the same position (higher = earlier in the output)
    pub priority: i32,
    /// Where the replacement comes from, for the source map. Unmapped if empty.
    pub marks: Vec<Mark>,
}

impl Edit {
    /// Create a deletion edit.
    pub fn delete(start: u32, end: u32) -> Self {
        Self::replace(start, end, String::new())
    }

    /// Create a replacement edit.
    pub fn replace(start: u32, end: u32, replacement: String) -> Self {
        Self { start, end, replacement, priority: 0, marks: Vec::new() }
    }

    /// Create an insertion edit (at a position, replacing nothing).
    pub fn insert(position: u32, text: String) -> Self {
        Self::replace(position, position, text)
    }

    /// Create a replacement edit of generated code.
    pub fn replace_with_code(start: u32, end: u32, code: EmittedCode) -> Self {
        Self { marks: code.marks, ..Self::replace(start, end, code.code) }
    }

    /// Create an insertion edit of generated code.
    pub fn insert_code(position: u32, code: EmittedCode) -> Self {
        Self::replace_with_code(position, position, code)
    }

    /// Set the priority for this edit.
    pub fn with_priority(mut self, priority: i32) -> Self {
        self.priority = priority;
        self
    }
}

/// Order edits as their texts appear in the output, and drop the ones that cannot apply: out of
/// bounds, or inside a range that another edit replaces.
///
/// At one position, what is inserted there comes before what replaces the text behind it. Then the
/// edit with the highest priority comes first, and of equal ones the last.
fn resolve_edits(code: &str, mut edits: Vec<Edit>) -> Vec<Edit> {
    edits.reverse();
    // `(edit.start, edit.start != edit.end, Reverse(edit.priority))` in one number
    edits.sort_by_key(|edit| {
        let replaces = u128::from(edit.start != edit.end);
        let priority = i32::MAX.wrapping_sub(edit.priority) as u32;
        (u128::from(edit.start) << 64) | (replaces << 32) | u128::from(priority)
    });
    let mut replaced_until = 0;
    edits.retain(|edit| {
        let applies = edit.start >= replaced_until
            && edit.start <= edit.end
            && edit.end as usize <= code.len();
        if applies {
            replaced_until = edit.end;
        }
        applies
    });
    edits
}

/// Apply edits to source code.
pub fn apply_edits(code: &str, edits: Vec<Edit>) -> String {
    if edits.is_empty() {
        return code.to_string();
    }
    apply_resolved_edits(code, &resolve_edits(code, edits))
}

fn apply_resolved_edits(code: &str, edits: &[Edit]) -> String {
    let inserted: usize = edits.iter().map(|edit| edit.replacement.len()).sum();
    let mut result = String::with_capacity(code.len() + inserted);
    let mut position = 0;
    for edit in edits {
        result.push_str(&code[position..edit.start as usize]);
        result.push_str(&edit.replacement);
        position = edit.end as usize;
    }
    result.push_str(&code[position..]);
    result
}

/// Apply edits to source code and generate a source map: the segments of the source that no edit
/// touches map to where they came from.
pub fn apply_edits_with_sourcemap(
    code: &str,
    edits: Vec<Edit>,
    filename: &str,
) -> (String, Option<String>) {
    apply_edits_with_map_files(code, edits, filename, &MapFiles::default())
}

/// A source with its edits applied, which can tell where a position of the result comes from.
pub(crate) struct EditedSource<'s> {
    pub code: String,
    /// The source map, for the `filename` it was asked with.
    pub map: Option<oxc_sourcemap::SourceMap<'s>>,
    edits: Vec<Edit>,
}

impl<'s> EditedSource<'s> {
    pub fn new(source: &'s str, edits: Vec<Edit>, sourcemap_for: Option<&'s str>) -> Self {
        let edits = resolve_edits(source, edits);
        let code = apply_resolved_edits(source, &edits);
        let map = sourcemap_for
            .map(|filename| generate_sourcemap_from_edits(source, &code, &edits, filename, None));
        Self { code, map, edits }
    }

    /// The offset in the source of `offset` in [`Self::code`]: for one in the text of an edit,
    /// where that edit starts.
    pub fn source_offset(&self, offset: u32) -> u32 {
        // The ends of the last edit before `offset`, in the code and in the source.
        let (mut code_end, mut source_end) = (0, 0);
        for edit in &self.edits {
            let edit_start = code_end + (edit.start - source_end);
            if offset < edit_start {
                break;
            }
            let len = u32::try_from(edit.replacement.len()).unwrap_or(u32::MAX);
            (code_end, source_end) = (edit_start.saturating_add(len), edit.end);
            if offset < code_end {
                return edit.start;
            }
        }
        source_end + (offset - code_end)
    }
}

/// [`apply_edits_with_sourcemap`] with marks that point into `files`, too.
pub fn apply_edits_with_map_files(
    code: &str,
    edits: Vec<Edit>,
    filename: &str,
    files: &MapFiles,
) -> (String, Option<String>) {
    let edits = resolve_edits(code, edits);
    let output = apply_resolved_edits(code, &edits);
    let map = generate_sourcemap_from_edits(code, &output, &edits, filename, Some(files));
    (output, Some(map.to_json_string()))
}

/// Generate the source map of `output`, which is `source` with `edits` applied. The edits are
/// resolved ([`resolve_edits`]): in source order, none inside another.
fn generate_sourcemap_from_edits<'s>(
    source: &'s str,
    output: &str,
    edits: &[Edit],
    filename: &'s str,
    files: Option<&'s MapFiles>,
) -> oxc_sourcemap::SourceMap<'s> {
    let mut builder = oxc_sourcemap::SourceMapBuilder::default();
    builder.set_source_and_content(filename, source);
    let mark_positions = edits.iter().any(|edit| !edit.marks.is_empty()).then(|| match files {
        Some(files) => files.register(&mut builder, source),
        None => SourcePositions::of(source),
    });

    // Both positions only move forward, so both cursors scan their string at most once.
    let mut src_cursor = LineColCursor::new(source);
    let mut out_cursor = LineColCursor::new(output);
    let mut src_start = 0;
    let mut out_start = 0;
    let mut tokens = MarkTokens::default();
    for index in 0..=edits.len() {
        let src_end = edits.get(index).map_or(source.len(), |edit| edit.start as usize);
        let segment = &source[src_start..src_end];
        let out_end = out_start + segment.len();
        if !segment.is_empty() || edits.is_empty() {
            let src_pos = src_cursor.line_col(src_start);
            let out_pos = out_cursor.line_col(out_start);
            tokens.finish_before(&mut builder, out_pos);
            // What follows the segment can differ between the two sides, and decides
            // whether a `\r` that ends the segment ends a line.
            let src_after = source[src_end..].chars().next();
            let out_after = output[out_end..].chars().next();
            // Text that replaces other text maps to the start of what it replaced, also when it
            // starts a line, unless it has marks of its own.
            let map_trailing_line_start = edits[index..]
                .iter()
                .take_while(|edit| edit.start as usize == src_end)
                .any(|edit| {
                    edit.start < edit.end && !edit.replacement.is_empty() && edit.marks.is_empty()
                });
            let (out_pos, src_pos) = add_line_mappings_for_segment(
                &mut builder,
                segment,
                out_pos,
                src_pos,
                out_after,
                src_after,
                map_trailing_line_start,
            );
            out_cursor.skip_to(out_end, out_pos);
            src_cursor.skip_to(src_end, src_pos);
        }
        if let Some(edit) = edits.get(index) {
            if let Some(positions) = &mark_positions {
                for mark in &edit.marks {
                    let generated = out_cursor.line_col(out_end + mark.offset as usize);
                    tokens.add(&mut builder, generated, positions.find(mark.position));
                }
            }
            src_start = edit.end as usize;
            out_start = out_end + edit.replacement.len();
        }
    }
    tokens.finish(&mut builder);

    builder.into_sourcemap()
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

    /// Moves to `offset`, whose line and column are known, without a scan.
    fn skip_to(&mut self, offset: usize, (line, col): (u32, u32)) {
        (self.offset, self.line, self.col) = (offset, line, col);
    }

    /// Line and column after every character that starts before `offset`.
    #[expect(clippy::cast_possible_truncation, reason = "a source is under 4 GiB")]
    fn line_col(&mut self, offset: usize) -> (u32, u32) {
        if offset < self.offset {
            *self = Self::new(self.text);
        }
        let end = offset.min(self.text.len());
        while self.offset < end {
            // Most characters are one column wide and end no line.
            let plain = plain_run(&self.text.as_bytes()[self.offset..end]);
            self.offset += plain;
            self.col += plain as u32;
            if self.offset >= end {
                break;
            }
            let mut chars = self.text[self.offset..].chars();
            let Some(ch) = chars.next() else { break };
            if is_line_break(ch, chars.next()) {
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

/// What an ASCII character is for the mappings of a segment.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Character {
    Word,
    Space,
    Punctuation,
    /// One that ends a line, and any that is not ASCII.
    Other,
}

const CHARACTERS: [Character; 256] = {
    let mut characters = [Character::Other; 256];
    let mut byte = 0u8;
    while byte.is_ascii() {
        characters[byte as usize] = match byte {
            b'\n' | b'\r' => Character::Other,
            b'_' | b'$' => Character::Word,
            b' ' | b'\t' | b'\x0B' | b'\x0C' => Character::Space,
            _ if byte.is_ascii_alphanumeric() => Character::Word,
            _ => Character::Punctuation,
        };
        byte += 1;
    }
    characters
};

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
///
/// Returns the output and source positions of the end of the segment.
fn add_line_mappings_for_segment(
    builder: &mut oxc_sourcemap::SourceMapBuilder,
    segment: &str,
    (mut out_line, mut out_col): (u32, u32),
    (mut src_line, mut src_col): (u32, u32),
    out_after: Option<char>,
    src_after: Option<char>,
    map_trailing_line_start: bool,
) -> ((u32, u32), (u32, u32)) {
    // Add mapping at the start of this segment
    builder.add_token(out_line, out_col, src_line, src_col, Some(0), None);
    // Whether the current position already has a mapping, so it is not added twice.
    let mut mapped_here = true;
    let mut previous_is_word = false;

    let bytes = segment.as_bytes();
    let mut at = 0;
    while at < bytes.len() {
        // ASCII characters that end no line, which most are: one column wide.
        let class = CHARACTERS[bytes[at] as usize];
        if class != Character::Other {
            let is_word = class == Character::Word;
            let is_space = class == Character::Space;
            if !(mapped_here || is_space || (is_word && previous_is_word)) {
                builder.add_token(out_line, out_col, src_line, src_col, Some(0), None);
            }
            previous_is_word = is_word;
            mapped_here = false;
            // The rest of a word or of white space has no mapping.
            let start = at;
            at += 1;
            if is_word || is_space {
                while bytes.get(at).is_some_and(|&byte| CHARACTERS[byte as usize] == class) {
                    at += 1;
                }
            }
            let width = (at - start) as u32;
            out_col += width;
            src_col += width;
            continue;
        }

        let mut chars = segment[at..].chars();
        let Some(ch) = chars.next() else { break };
        at += ch.len_utf8();
        let next = chars.next();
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
    ((out_line, out_col), (src_line, src_col))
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

    /// Edits at one position: the highest priority first, then the last one added. An edit inside
    /// a replaced range has nothing to apply to.
    #[test]
    fn test_edited_source_offsets() {
        let edits = vec![
            Edit::insert(0, "++".to_string()),
            Edit::delete(2, 4),
            Edit::replace(6, 7, "xyz".to_string()),
        ];
        let edited = EditedSource::new("0123456789", edits, None);
        assert_eq!(edited.code, "++0145xyz789");
        let offsets: Vec<_> = (0..=12).map(|offset| edited.source_offset(offset)).collect();
        assert_eq!(offsets, [0, 0, 0, 1, 4, 5, 6, 6, 6, 7, 8, 9, 10]);
    }

    #[test]
    fn test_apply_edits_order_and_nesting() {
        let edits = vec![
            Edit::insert(5, "a".to_string()),
            Edit::insert(5, "b".to_string()),
            Edit::insert(5, "c".to_string()).with_priority(1),
            Edit::replace(6, 11, "x".to_string()),
            Edit::insert(8, "lost".to_string()),
            Edit::replace(7, 9, "lost".to_string()),
            Edit::insert(11, "!".to_string()),
            Edit::insert(12, "out of bounds".to_string()),
        ];
        assert_eq!(apply_edits("hello world", edits.clone()), "hellocba x!");
        assert_eq!(apply_edits_with_sourcemap("hello world", edits, "x.js").0, "hellocba x!");
    }

    /// What is inserted where another edit starts to replace text is no part of that text.
    #[test]
    fn test_apply_edits_keeps_an_insertion_ahead_of_a_replacement() {
        for priority in [-1, 0, 1] {
            let edits = [
                Edit::insert(5, ";".to_string()),
                Edit::replace(5, 6, "\n".to_string()).with_priority(priority),
                Edit::delete(6, 11),
            ];
            let reversed = edits.iter().rev().cloned().collect();
            assert_eq!(apply_edits("hello world!", edits.to_vec()), "hello;\n!");
            assert_eq!(apply_edits("hello world!", reversed), "hello;\n!");
        }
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
