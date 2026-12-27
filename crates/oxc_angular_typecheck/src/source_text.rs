//! The text of a file, with positions as TypeScript counts them.
//!
//! TypeScript and ngtsc count UTF-16 units; Rust text and tsrs count UTF-8 bytes. Every position in
//! this crate is in UTF-16 units, except where a tsrs value is at hand. [`SourceText`] converts.

use std::sync::{Arc, OnceLock};

/// The name and text of a source file or template (the part of `ts.SourceFile` that diagnostics
/// need).
#[derive(Debug)]
pub struct SourceText {
    /// The path of a file, or what stands for one, such as `/a.ts (Cmp template)`.
    pub name: String,
    /// The text, without a byte order mark.
    pub text: Arc<str>,
    /// Where characters end that are longer in UTF-8 than in UTF-16. Empty for ASCII.
    wide: OnceLock<Vec<WideCharacter>>,
    /// Where lines start, in UTF-16 units.
    lines: OnceLock<Vec<u32>>,
    /// What only the checker has in the text: where, in its bytes, and how long. See
    /// [`Self::with_insertions`].
    insertions: Vec<(u32, u32)>,
}

impl PartialEq for SourceText {
    fn eq(&self, other: &Self) -> bool {
        // The rest is made from the text.
        self.name == other.name && self.text == other.text
    }
}

impl Eq for SourceText {}

#[derive(Clone, Copy, Debug)]
struct WideCharacter {
    byte_end: u32,
    utf16_end: u32,
}

fn offset(length: usize) -> u32 {
    u32::try_from(length).unwrap_or(u32::MAX)
}

impl SourceText {
    /// Takes the text of a file.
    pub fn new(name: impl Into<String>, text: impl Into<Arc<str>>) -> Self {
        Self {
            name: name.into(),
            text: text.into(),
            wide: OnceLock::new(),
            lines: OnceLock::new(),
            insertions: Vec::new(),
        }
    }

    /// Takes the text of a file that has more in it for the checker. Nothing if there are other
    /// differences.
    pub(crate) fn with_insertions(name: &str, text: &str, checked: &str) -> Option<Self> {
        let (own, seen) = (text.as_bytes(), checked.as_bytes());
        let mut insertions = Vec::new();
        let (mut at, mut seen_at) = (0, 0);
        while seen_at < seen.len() {
            // Up to where the text goes on.
            let length = seen[seen_at..].iter().position(|byte| Some(byte) == own.get(at))?;
            if length > 0 {
                insertions.push((offset(seen_at), offset(length)));
                seen_at += length;
            }
            at += 1;
            seen_at += 1;
        }
        (at == own.len()).then(|| Self { insertions, ..Self::new(name, text) })
    }

    /// The UTF-16 position of a position of the checker.
    pub(crate) fn utf16_of_checked(&self, byte: u32) -> u32 {
        let insertions = self.insertions.iter().take_while(|(start, _)| *start < byte);
        let inserted: u32 = insertions.map(|&(start, length)| length.min(byte - start)).sum();
        self.utf16(byte - inserted)
    }

    fn wide(&self) -> &[WideCharacter] {
        self.wide.get_or_init(|| {
            if self.text.is_ascii() {
                return Vec::new();
            }
            let mut wide = Vec::new();
            let mut utf16 = 0;
            for (byte, character) in self.text.char_indices() {
                utf16 += character.len_utf16();
                if !character.is_ascii() {
                    wide.push(WideCharacter {
                        byte_end: offset(byte + character.len_utf8()),
                        utf16_end: offset(utf16),
                    });
                }
            }
            wide
        })
    }

    /// The UTF-16 position of a byte position. A position inside a character is that of its end.
    pub fn utf16(&self, byte: u32) -> u32 {
        let wide = self.wide();
        let index = wide.partition_point(|character| character.byte_end <= byte);
        let from_last = match index.checked_sub(1).map(|index| wide[index]) {
            Some(last) => last.utf16_end + (byte - last.byte_end),
            None => byte,
        };
        match wide.get(index) {
            // Not past the character that `byte` is in.
            Some(next) => from_last.min(next.utf16_end),
            None => from_last,
        }
    }

    /// The byte position of a UTF-16 position. It is always the boundary of a character in the
    /// text.
    pub fn byte(&self, utf16: u32) -> usize {
        let wide = self.wide();
        let index = wide.partition_point(|character| character.utf16_end <= utf16);
        let byte = match index.checked_sub(1).map(|index| wide[index]) {
            Some(last) => last.byte_end + (utf16 - last.utf16_end),
            None => utf16,
        };
        let mut byte = (byte as usize).min(self.text.len());
        while !self.text.is_char_boundary(byte) {
            byte -= 1;
        }
        byte
    }

    /// The length of the text in UTF-16 units.
    pub fn utf16_len(&self) -> u32 {
        self.utf16(offset(self.text.len()))
    }

    /// The text between two UTF-16 positions.
    pub fn slice(&self, start: u32, end: u32) -> &str {
        let start = self.byte(start);
        &self.text[start..self.byte(end).max(start)]
    }

    /// `ts.computeLineStarts`: a line ends with CR, LF, CR LF, U+2028 or U+2029.
    pub fn line_starts(&self) -> &[u32] {
        self.lines.get_or_init(|| {
            let mut starts = vec![0];
            let mut utf16 = 0;
            let mut characters = self.text.chars().peekable();
            while let Some(character) = characters.next() {
                utf16 += character.len_utf16();
                let ends_line = match character {
                    '\r' => characters.peek() != Some(&'\n'),
                    '\n' | '\u{2028}' | '\u{2029}' => true,
                    _ => false,
                };
                if ends_line {
                    starts.push(offset(utf16));
                }
            }
            starts
        })
    }

    /// `ts.getLineAndCharacterOfPosition`: both count from 0.
    pub fn line_and_character(&self, position: u32) -> (u32, u32) {
        let starts = self.line_starts();
        let line = starts.partition_point(|&start| start <= position) - 1;
        (offset(line), position - starts[line])
    }
}

#[cfg(test)]
mod tests {
    use super::SourceText;

    #[test]
    fn leaves_out_what_only_the_checker_has() {
        let text =
            SourceText::with_insertions("a", "A<T>(): B<T>;", "A<T, U>(): B<T, U>;").unwrap();
        assert_eq!(&*text.text, "A<T>(): B<T>;");
        let positions: Vec<u32> = (0..=19).map(|byte| text.utf16_of_checked(byte)).collect();
        assert_eq!(positions, [0, 1, 2, 3, 3, 3, 3, 4, 5, 6, 7, 8, 9, 10, 11, 11, 11, 11, 12, 13]);
        for (own, checked) in [("ab", "a"), ("a", "ab"), ("ab", "ac")] {
            assert_eq!(SourceText::with_insertions("a", own, checked), None);
        }
    }

    #[test]
    fn converts_positions() {
        let ascii = SourceText::new("a", "abc\r\nd\re\nf");
        assert_eq!(ascii.utf16(4), 4);
        assert_eq!(ascii.byte(4), 4);
        assert_eq!(ascii.line_starts(), [0, 5, 7, 9]);
        assert_eq!(ascii.line_and_character(4), (0, 4));
        assert_eq!(ascii.line_and_character(5), (1, 0));

        // 2, 3 and 4 bytes; 1, 1 and 2 units.
        let wide = SourceText::new("a", "a\u{e9}b\u{20ac}c\u{1f600}d\u{2028}e");
        let units: Vec<u32> = wide
            .text
            .char_indices()
            .map(|(byte, _)| wide.utf16(byte.try_into().unwrap()))
            .collect();
        assert_eq!(units, [0, 1, 2, 3, 4, 5, 7, 8, 9]);
        let bytes: Vec<usize> = units.iter().map(|&unit| wide.byte(unit)).collect();
        assert_eq!(bytes, wide.text.char_indices().map(|(byte, _)| byte).collect::<Vec<_>>());
        assert_eq!(wide.byte(6), wide.byte(5), "the second half of a surrogate pair");
        assert_eq!(wide.utf16_len(), 10);
        assert_eq!(wide.byte(99), wide.text.len());
        assert_eq!(wide.slice(1, 4), "\u{e9}b\u{20ac}");
        assert_eq!(wide.line_and_character(9), (1, 0));
    }
}
