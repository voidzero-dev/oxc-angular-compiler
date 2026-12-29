//! A file while its record is made.

use oxc_allocator::Allocator;
use oxc_angular_binder::offsets::SourceRange;
use oxc_angular_compiler::parser::source_fits;
use oxc_ast::ast::Program;
use oxc_parser::Parser;
use oxc_span::{SourceType, Span};

use crate::record::{Local, Place};

/// Modifiers as some declaration files have them, and as they should be. Both have the same length.
const WRONG_ORDER: &str = "declare export ";
const RIGHT_ORDER: &str = "export declare ";

/// A file with its syntax tree. It lives as long as the arena is not reset.
pub struct ParsedFile<'a> {
    /// The absolute path.
    pub path: &'a str,
    /// The text.
    pub text: &'a str,
    /// The tree. After most syntax errors it has what could be parsed.
    pub program: &'a Program<'a>,
    /// Where the parser stopped, and why. Then the tree is empty.
    pub fatal_error: Option<(Span, &'a str)>,
    /// Where the offsets of the text are.
    pub units: Units<'a>,
}

impl<'a> ParsedFile<'a> {
    /// Parses a source file or declaration file. `None` if it nests so deep that the parser would
    /// overflow the stack.
    pub fn parse(path: &'a str, text: &'a str, allocator: &'a Allocator) -> Option<Self> {
        if !source_fits(text) {
            return None;
        }
        let source_type = SourceType::from_path(path).unwrap_or_default();
        let mut parsed = Parser::new(allocator, text, source_type).parse();
        if !parsed.diagnostics.is_empty() && text.contains(WRONG_ORDER) {
            // For TypeScript the class is exported all the same. The parser drops the `export`.
            let text = allocator.alloc_str(&text.replace(WRONG_ORDER, RIGHT_ORDER));
            parsed = Parser::new(allocator, text, source_type).parse();
        }
        let fatal_error = parsed.fatal_error.then(|| {
            let error = parsed.diagnostics.last();
            let label = error.and_then(|error| error.labels.first());
            let span = label.map(|label| Span::sized(label.offset(), label.len()));
            let message = error.map(ToString::to_string).unwrap_or_default();
            (span.unwrap_or_default(), allocator.alloc_str(&message))
        });
        Some(Self {
            path,
            text,
            program: allocator.alloc(parsed.program),
            fatal_error,
            units: Units::new(text, allocator),
        })
    }

    /// The place of a node, for a record.
    pub fn place(&self, span: Span) -> Place {
        Local(self.range(span))
    }

    /// A span of the text in UTF-16 units.
    pub fn range(&self, span: Span) -> SourceRange {
        SourceRange { start: self.units.at(span.start), end: self.units.at(span.end) }
    }
}

/// Turns offsets in bytes into UTF-16 units.
#[derive(Clone, Copy, Debug, Default)]
pub struct Units<'a> {
    /// For each character that is not ASCII, the byte after it and how many more bytes than units
    /// there are up to there. Empty for most files.
    wide: &'a [(u32, u32)],
}

impl<'a> Units<'a> {
    /// The offsets of a text.
    pub fn new(text: &str, allocator: &'a Allocator) -> Self {
        let mut wide = Vec::new();
        if !text.is_ascii() {
            let mut difference = 0;
            for (at, c) in text.char_indices().filter(|(_, c)| !c.is_ascii()) {
                difference += c.len_utf8() - c.len_utf16();
                wide.push((to_u32(at + c.len_utf8()), to_u32(difference)));
            }
        }
        Self { wide: allocator.alloc_slice_copy(&wide) }
    }

    /// The offset of a byte in UTF-16 units. The byte starts a character or is the end.
    pub fn at(&self, byte: u32) -> u32 {
        match self.wide.partition_point(|&(after, _)| after <= byte) {
            0 => byte,
            before => byte - self.wide[before - 1].1,
        }
    }
}

/// An offset in a text. The parser takes no text that is longer.
fn to_u32(offset: usize) -> u32 {
    u32::try_from(offset).expect("a file is shorter than 4 GB")
}

#[cfg(test)]
mod tests {
    use oxc_allocator::Allocator;

    use super::Units;

    #[test]
    fn counts_utf16_units() {
        let allocator = Allocator::default();
        let text = "aé€𝒳b";
        let units = Units::new(text, &allocator);
        for (byte, _) in text.char_indices() {
            let expected = text[..byte].encode_utf16().count();
            assert_eq!(units.at(super::to_u32(byte)) as usize, expected);
        }
        assert_eq!(units.at(super::to_u32(text.len())) as usize, text.encode_utf16().count());
        assert_eq!(Units::new("abc", &allocator).at(2), 2);
    }
}
