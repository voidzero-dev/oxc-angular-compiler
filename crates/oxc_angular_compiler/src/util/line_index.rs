//! The line and column of many offsets in one text.

use std::cell::OnceCell;

/// The bytes between two positions the index remembers.
const STEP: usize = 1024;

/// Answers [`line_and_column`](super::line_and_column) for many offsets of the same text, each by reading at most
/// about [`STEP`] bytes of it.
pub struct LineIndex<'t> {
    text: &'t str,
    /// Where counting starts: past the BOM of a file.
    start: usize,
    /// The offset, line and column of a character in each `STEP` bytes, in order. None before
    /// the first long lookup.
    marks: OnceCell<Vec<(usize, usize, usize)>>,
}

impl<'t> LineIndex<'t> {
    /// An index for [`line_and_column`](super::line_and_column).
    pub fn of_text(text: &'t str) -> Self {
        Self { text, start: 0, marks: OnceCell::new() }
    }

    /// An index for [`file_line_and_column`](super::file_line_and_column).
    pub fn of_file(text: &'t str) -> Self {
        let start = if text.starts_with('\u{FEFF}') { 3 } else { 0 };
        Self { text, start, marks: OnceCell::new() }
    }

    /// The indexed text.
    pub fn text(&self) -> &'t str {
        self.text
    }

    /// The 1-based line and column of a byte offset in the text.
    pub fn line_and_column(&self, offset: u32) -> (usize, usize) {
        let mut end = (offset as usize).min(self.text.len());
        while !self.text.is_char_boundary(end) {
            end -= 1;
        }
        let end = end.max(self.start);
        if end - self.start <= STEP {
            return count(self.text, self.start, end, (1, 1));
        }
        let marks = self.marks.get_or_init(|| self.marks());
        let after = marks.partition_point(|(mark, ..)| *mark <= end);
        let (mark, line, column) = marks[after - 1];
        count(self.text, mark, end, (line, column))
    }

    fn marks(&self) -> Vec<(usize, usize, usize)> {
        let mut marks = Vec::with_capacity(self.text.len() / STEP + 1);
        let (mut at, mut position) = (self.start, (1, 1));
        loop {
            marks.push((at, position.0, position.1));
            let mut next = at + STEP;
            if next >= self.text.len() {
                return marks;
            }
            while !self.text.is_char_boundary(next) {
                next += 1;
            }
            position = count(self.text, at, next, position);
            at = next;
        }
    }
}

/// The line and column of `end`, counted from `start`, which is at `position`.
pub(super) fn count(
    text: &str,
    start: usize,
    end: usize,
    (mut line, mut column): (usize, usize),
) -> (usize, usize) {
    for (i, ch) in text[start..end].char_indices() {
        match ch {
            // The LF of a CRLF ends the line.
            '\r' if text[start + i + 1..].starts_with('\n') => column += 1,
            '\n' | '\r' | '\u{2028}' | '\u{2029}' => (line, column) = (line + 1, 1),
            _ => column += ch.len_utf16(),
        }
    }
    (line, column)
}

#[cfg(test)]
mod tests {
    use super::super::{file_line_and_column, line_and_column};
    use super::*;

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
