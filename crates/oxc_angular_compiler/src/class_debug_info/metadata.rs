//! Class debug info structures.
//!
//! Ported from Angular's `render3/r3_class_debug_info_compiler.ts`.

use memchr::{memchr_iter, memchr2};
use oxc_str::Ident;

use crate::output::ast::OutputExpression;

/// Info needed for runtime errors related to a class, such as the location
/// in which the class is defined.
///
/// Corresponds to Angular's `R3ClassDebugInfo` interface.
#[derive(Debug)]
pub struct R3ClassDebugInfo<'a> {
    /// The class type for which debug info is captured.
    pub r#type: OutputExpression<'a>,

    /// The original class name as it appears in its definition.
    pub class_name: Ident<'a>,

    /// The relative path of the file in which the class is defined.
    ///
    /// The path is relative to the project root. For security reasons,
    /// absolute file paths are never shown. If the relative path cannot
    /// be computed, this should be `None`, and downstream consumers will
    /// typically ignore the `line_number` field as well.
    pub file_path: Option<Ident<'a>>,

    /// The line number in which this class is defined (1-indexed).
    pub line_number: u32,

    /// Whether to check if this component is being rendered without its
    /// NgModule being loaded into the browser. Such checks are only
    /// carried out in dev mode.
    pub forbid_orphan_rendering: bool,
}

impl<'a> R3ClassDebugInfo<'a> {
    /// Creates a new `R3ClassDebugInfo` with the given type and class name.
    ///
    /// File path and line number default to `None`/`0`, and
    /// `forbid_orphan_rendering` defaults to `false`.
    pub fn new(r#type: OutputExpression<'a>, class_name: Ident<'a>) -> Self {
        Self { r#type, class_name, file_path: None, line_number: 0, forbid_orphan_rendering: false }
    }

    /// Sets the file path for this debug info.
    pub fn with_file_path(mut self, file_path: Ident<'a>) -> Self {
        self.file_path = Some(file_path);
        self
    }

    /// Sets the line number for this debug info.
    pub fn with_line_number(mut self, line_number: u32) -> Self {
        self.line_number = line_number;
        self
    }

    /// Sets whether orphan rendering should be forbidden.
    pub fn with_forbid_orphan_rendering(mut self, forbid: bool) -> Self {
        self.forbid_orphan_rendering = forbid;
        self
    }
}

/// The 1-indexed line of byte `offset` in `source`, counting line breaks the
/// way TypeScript's `computeLineStarts` does: `\r\n`, `\r`, `\n`, U+2028 and
/// U+2029 each end a line.
///
/// ngtsc computes `ɵsetClassDebugInfo`'s `lineNumber` with
/// `getLineAndCharacterOfPosition`, which uses those line starts.
pub fn line_number_at(source: &str, offset: usize) -> u32 {
    let bytes = &source.as_bytes()[..offset.min(source.len())];
    // In most files every line ends at a `\n`.
    if memchr2(b'\r', 0xE2, bytes).is_none() {
        let line = 1 + memchr_iter(b'\n', bytes).count();
        return u32::try_from(line).unwrap_or(u32::MAX);
    }
    let mut line = 1u32;
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'\r' => {
                line += 1;
                if bytes.get(i + 1) == Some(&b'\n') {
                    i += 1;
                }
            }
            b'\n' => line += 1,
            // U+2028 LINE SEPARATOR and U+2029 PARAGRAPH SEPARATOR are
            // E2 80 A8 / E2 80 A9 in UTF-8.
            0xE2 if bytes.get(i + 1) == Some(&0x80)
                && matches!(bytes.get(i + 2), Some(&(0xA8 | 0xA9))) =>
            {
                line += 1;
                i += 2;
            }
            _ => {}
        }
        i += 1;
    }
    line
}

/// TypeScript's `pos` of `class`'s name: the end of the `class` keyword.
///
/// The class span starts at the decorators of a class with no `export`, so
/// ngtsc's `lineNumber` is not the span start's line. Only modifiers, the
/// keyword, whitespace and comments sit between the last decorator and the
/// name.
pub fn class_name_pos(source: &str, class: &oxc_ast::ast::Class<'_>) -> u32 {
    let Some(name) = &class.id else { return class.span.start };
    let start = class.decorators.last().map_or(class.span.start, |d| d.span.end) as usize;
    let text = &source[..name.span.start as usize];
    let mut pos = start;
    let mut i = start;
    while i < text.len() {
        let rest = &text[i..];
        if rest.starts_with("//") {
            i += rest.find(['\n', '\r', '\u{2028}', '\u{2029}']).unwrap_or(rest.len());
        } else if let Some(comment) = rest.strip_prefix("/*") {
            i += comment.find("*/").map_or(rest.len(), |end| end + 4);
        } else if rest.starts_with(|c: char| c.is_ascii_alphabetic()) {
            i += rest.find(|c: char| !c.is_ascii_alphabetic()).unwrap_or(rest.len());
            pos = i;
        } else {
            i += rest.chars().next().map_or(1, char::len_utf8);
        }
    }
    u32::try_from(pos).unwrap_or(name.span.start)
}

#[cfg(test)]
mod tests {
    use super::line_number_at;

    #[test]
    fn counts_typescript_line_breaks() {
        assert_eq!(line_number_at("class A {}", 0), 1);
        assert_eq!(line_number_at("a\nb\nclass", 4), 3);
        // `\r\n` is one line break, a lone `\r` is another.
        assert_eq!(line_number_at("a\r\nb\rclass", 6), 3);
        // U+2028 and U+2029 end lines too.
        let src = "a\u{2028}b\u{2029}class";
        assert_eq!(line_number_at(src, src.find("class").unwrap()), 3);
        // Other non-ASCII characters do not.
        let src = "é\u{2027}class";
        assert_eq!(line_number_at(src, src.find("class").unwrap()), 1);
    }

    #[test]
    fn counts_line_breaks_of_a_long_text() {
        let breaks = ["\n", "\r\n", "\r", "\u{2028}", "\u{2029}", "\n\n"];
        for shift in 0..40 {
            let mut src = "x".repeat(shift);
            let mut lines = 1;
            for i in 0..60 {
                let line_break = breaks[(i / 7) % breaks.len()];
                src.push_str(line_break);
                src.push_str(&"é = 1;".repeat(i % 9));
                lines += if line_break == "\n\n" { 2 } else { 1 };
            }
            src.push_str("class");
            assert_eq!(line_number_at(&src, src.find("class").unwrap()), lines, "shift {shift}");
        }
    }
}
