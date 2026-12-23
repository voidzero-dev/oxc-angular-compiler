//! The line and column of many offsets in one text.

use std::cell::OnceCell;

use super::{is_line_break, plain_run};

/// How far from the start an offset is counted without reading the rest of the text.
const NEAR: usize = 1024;

/// Answers [`line_and_column`](super::line_and_column) for many offsets of the same text, which it
/// reads once, at the first offset that is not near the start.
pub struct LineIndex<'t> {
    text: &'t str,
    /// Where counting starts: past the BOM of a file.
    start: usize,
    lines: OnceCell<Lines>,
}

struct Lines {
    /// Where each line starts.
    starts: Vec<usize>,
    /// The end of each character with more UTF-8 bytes than UTF-16 code units, and how many more
    /// the text up to there has.
    wide: Vec<(usize, usize)>,
}

impl<'t> LineIndex<'t> {
    /// An index for [`line_and_column`](super::line_and_column).
    pub fn of_text(text: &'t str) -> Self {
        Self { text, start: 0, lines: OnceCell::new() }
    }

    /// An index for [`file_line_and_column`](super::file_line_and_column).
    pub fn of_file(text: &'t str) -> Self {
        let start = if text.starts_with('\u{FEFF}') { 3 } else { 0 };
        Self { text, start, lines: OnceCell::new() }
    }

    /// The indexed text.
    pub fn text(&self) -> &'t str {
        self.text
    }

    /// The 1-based line and column of a byte offset in the text.
    pub fn line_and_column(&self, offset: u32) -> (usize, usize) {
        let mut offset = (offset as usize).min(self.text.len());
        while !self.text.is_char_boundary(offset) {
            offset -= 1;
        }
        let offset = offset.max(self.start);
        let near = offset - self.start;
        if near <= NEAR && self.lines.get().is_none() {
            return super::line_and_column(&self.text[self.start..], near as u32);
        }
        let lines = self.lines.get_or_init(|| Lines::new(self.text, self.start));
        let line = lines.starts.partition_point(|start| *start <= offset);
        (line, lines.units(offset) - lines.units(lines.starts[line - 1]) + 1)
    }
}

impl Lines {
    fn new(text: &str, start: usize) -> Self {
        let mut lines = Self { starts: vec![start], wide: Vec::new() };
        let mut offset = start;
        let mut surplus = 0;
        loop {
            // Most characters are one column wide and end no line.
            offset += plain_run(&text.as_bytes()[offset..]);
            let mut chars = text[offset..].chars();
            let Some(ch) = chars.next() else { return lines };
            offset += ch.len_utf8();
            if ch.len_utf8() > ch.len_utf16() {
                surplus += ch.len_utf8() - ch.len_utf16();
                lines.wide.push((offset, surplus));
            }
            if is_line_break(ch, chars.next()) {
                lines.starts.push(offset);
            }
        }
    }

    /// The UTF-16 code units before `offset`.
    fn units(&self, offset: usize) -> usize {
        let wide = self.wide.partition_point(|(end, _)| *end <= offset);
        offset - wide.checked_sub(1).map_or(0, |last| self.wide[last].1)
    }
}

#[cfg(test)]
mod tests {
    use super::super::{file_line_and_column, line_and_column};
    use super::*;

    #[test]
    fn finds_lines_and_utf16_columns() {
        let text = "aɵb\r\n😀c\u{2028}d\re\n";
        let index = LineIndex::of_text(text);
        let at = |needle: &str| {
            index.line_and_column(u32::try_from(text.find(needle).unwrap()).unwrap())
        };
        assert_eq!(at("a"), (1, 1));
        assert_eq!(at("b"), (1, 3));
        assert_eq!(at("\n"), (1, 5), "the CR of a CRLF ends no line");
        assert_eq!(at("😀"), (2, 1));
        assert_eq!(at("c"), (2, 3), "a surrogate pair is two columns wide");
        assert_eq!(at("d"), (3, 1));
        assert_eq!(at("e"), (4, 1));
        assert_eq!(index.line_and_column(u32::MAX), (5, 1));
    }

    #[test]
    fn an_index_counts_like_a_scan_from_the_start() {
        let line = "a\u{1F600}b\u{E9}\r\nc\rd\u{2028}e\n";
        let long_line = "x\u{20AC}".repeat(2000);
        for text in [
            String::new(),
            "ab".to_string(),
            line.repeat(700),
            format!("\u{FEFF}{}{long_line}\r\n{}", line.repeat(90), line.repeat(90)),
        ] {
            let (of_text, of_file) = (LineIndex::of_text(&text), LineIndex::of_file(&text));
            // In an order that is not ascending.
            for offset in (0..=text.len() + 2).map(|i| i * 7919 % (text.len() + 3)) {
                let at = u32::try_from(offset).unwrap();
                assert_eq!(of_file.line_and_column(at), file_line_and_column(&text, at), "{at}");
                if text.is_char_boundary(offset.min(text.len())) {
                    assert_eq!(of_text.line_and_column(at), line_and_column(&text, at), "{at}");
                }
            }
        }
    }
}
