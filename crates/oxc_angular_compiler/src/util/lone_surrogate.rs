//! Strings with lone surrogates (`'\uD800'`).
//!
//! A JavaScript string can hold a lone surrogate code unit, which a Rust
//! `&str` can't. ngtsc reads such a string like any other and prints it as a
//! `\uXXXX` escape. To carry one through the compiler's `&str` names, each lone
//! code unit `0xD800 + k` is stored as two characters: the noncharacter
//! U+FDD0, which Unicode reserves for a program's internal use, then the
//! private-use character `U+10F800 + k`. The string printers turn that pair
//! back into `\uXXXX`; either character on its own is printed as itself.
//!
//! A source string that really holds U+FDD0 followed by a character from
//! U+10F800 to U+10FFFF reads as a stored lone surrogate too. Both are
//! reserved code points, so no real name is expected to have that pair.

use std::borrow::Cow;

use oxc_allocator::Allocator;
use oxc_str::{Ident, JSStr};

/// The first character of a stored lone surrogate.
const MARK: char = '\u{FDD0}';
/// The first byte of [`MARK`].
const MARK_BYTE: u8 = 0xEF;
/// The second character of a stored lone code unit `0xD800`.
const BASE: u32 = 0x10_F800;
/// The length in bytes of a stored lone surrogate: every second character takes four.
pub const STORED_LEN: usize = MARK.len_utf8() + 4;

/// `value` as a `&str`, with each lone surrogate stored as described above.
pub(crate) fn js_str_to_str(value: JSStr<'_>) -> Cow<'_, str> {
    if let Some(value) = value.as_str() {
        return Cow::Borrowed(value);
    }
    let mut out = String::with_capacity(value.len() + 4);
    for c in value.chars() {
        match c.to_char() {
            Some(c) => out.push(c),
            None => {
                out.push(MARK);
                out.push(char::from_u32(BASE + (c.to_u32() - 0xD800)).unwrap_or(MARK));
            }
        }
    }
    Cow::Owned(out)
}

/// Lone surrogate code unit `unit` as it is stored in a `&str`.
pub fn stored(unit: u16) -> String {
    let offset = u32::from(unit).saturating_sub(0xD800);
    [MARK, char::from_u32(BASE + offset).unwrap_or(MARK)].into_iter().collect()
}

/// [`js_str_to_str`] as an [`Ident`].
pub(crate) fn js_str_to_ident<'a>(value: JSStr<'a>, allocator: &'a Allocator) -> Ident<'a> {
    match js_str_to_str(value) {
        Cow::Borrowed(value) => Ident::from(value),
        Cow::Owned(value) => Ident::from(allocator.alloc_str(&value)),
    }
}

/// A character of a string, or a stored lone surrogate.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Piece {
    Char(char),
    Lone(u16),
}

/// The pieces of `s`: its characters, with each stored lone surrogate as one
/// [`Piece::Lone`].
pub(crate) fn pieces(s: &str) -> impl Iterator<Item = Piece> + '_ {
    let mut rest = s;
    std::iter::from_fn(move || {
        let piece;
        (piece, rest) = split_first_piece(rest)?;
        Some(piece)
    })
}

/// The first of the [`pieces`] of `s`, and the text after it.
pub fn split_first_piece(s: &str) -> Option<(Piece, &str)> {
    let mut chars = s.chars();
    let c = chars.next()?;
    let rest = chars.as_str();
    if c == MARK
        && let Some(unit) = chars.next().and_then(stored_unit)
    {
        return Some((Piece::Lone(unit), chars.as_str()));
    }
    Some((Piece::Char(c), rest))
}

/// Whether `s` has a [`MARK`]. Hardly any string even has its first byte.
fn has_mark(s: &str) -> bool {
    memchr::memchr(MARK_BYTE, s.as_bytes()).is_some() && s.contains(MARK)
}

/// Whether `s` stores a lone surrogate.
pub(crate) fn has_lone_surrogate(s: &str) -> bool {
    has_mark(s) && pieces(s).any(|piece| matches!(piece, Piece::Lone(_)))
}

/// The UTF-16 code units of `s`, with each stored lone surrogate as its unit.
///
/// The NAPI binding uses it to hand such a string to JavaScript as it is.
pub fn encode_utf16(s: &str) -> impl Iterator<Item = u16> + '_ {
    pieces(s)
        .flat_map(|piece| match piece {
            Piece::Lone(unit) => [Some(unit), None],
            Piece::Char(c) => {
                let mut buf = [0; 2];
                let units = c.encode_utf16(&mut buf);
                [Some(units[0]), units.get(1).copied()]
            }
        })
        .flatten()
}

/// Adds the lone surrogate `unit` (`0xD800..=0xDFFF`) to `out`, stored as described above.
pub fn push_lone_surrogate(out: &mut String, unit: u16) {
    out.push(MARK);
    out.push(char::from_u32(BASE + u32::from(unit.saturating_sub(0xD800))).unwrap_or(MARK));
}

/// Appends `text` to `out` as JavaScript's `+` does: a high surrogate that ends `out` and a low one that
/// starts `text` make their character.
pub fn push_joined(out: &mut String, text: &str) {
    match joined(out, text) {
        Some((character, rest)) => {
            out.truncate(out.len() - STORED_LEN);
            out.push(character);
            out.push_str(rest);
        }
        None => out.push_str(text),
    }
}

/// Whether [`push_joined`] makes one character of the end of `before` and the start of `after`.
pub fn is_joined(before: &str, after: &str) -> bool {
    joined(before, after).is_some()
}

/// The character a high surrogate at the end of `before` and a low one at the start of `after` make, and the rest
/// of `after`.
fn joined<'s>(before: &str, after: &'s str) -> Option<(char, &'s str)> {
    let rest = after.strip_prefix(MARK)?;
    let low = rest.chars().next().and_then(stored_unit)?;
    let high = before.get(before.len().checked_sub(STORED_LEN)?..)?;
    let high = high.strip_prefix(MARK)?.chars().next().and_then(stored_unit)?;
    let character = char::decode_utf16([high, low]).next()?.ok()?;
    Some((character, &after[STORED_LEN..]))
}

/// The length of `s` in UTF-16 code units, a stored lone surrogate counting
/// as the one unit it stands for (as JavaScript's `length`).
pub fn utf16_len(s: &str) -> usize {
    if has_mark(s) { encode_utf16(s).count() } else { s.encode_utf16().count() }
}

/// Whether `first` followed by `second` is a stored lone surrogate.
pub fn is_stored(first: char, second: char) -> bool {
    first == MARK && stored_unit(second).is_some()
}

/// `s` with each stored lone surrogate as U+FFFD, the character a lone
/// surrogate turns into when JavaScript writes the string as UTF-8 (as
/// `TextEncoder` and a terminal do).
pub fn lossy(s: &str) -> Cow<'_, str> {
    if !has_lone_surrogate(s) {
        return Cow::Borrowed(s);
    }
    Cow::Owned(
        pieces(s)
            .map(|piece| match piece {
                Piece::Char(c) => c,
                Piece::Lone(_) => char::REPLACEMENT_CHARACTER,
            })
            .collect(),
    )
}

/// The lone code unit the second character `c` of a stored one stands for.
fn stored_unit(c: char) -> Option<u16> {
    // `BASE + 0x7FF` is `U+10FFFF`, the last code point.
    let offset = u16::try_from((c as u32).checked_sub(BASE)?).ok()?;
    Some(0xD800 + offset)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn joins_the_halves_of_a_character() {
        let join = |a: &str, b: &str| {
            let mut out = a.to_string();
            push_joined(&mut out, b);
            assert_eq!(is_joined(a, b), out.len() != a.len() + b.len());
            out
        };
        let (high, low) = (stored(0xD83D), stored(0xDE00));
        assert_eq!(join(&format!("a{high}"), &format!("{low}b")), "a\u{1F600}b");
        assert_eq!(join(&low, &high), format!("{low}{high}"));
        assert_eq!(join(&high, "b"), format!("{high}b"));
        assert_eq!(join("", &low), low);
        assert_eq!(join("\u{1F600}", &low), format!("\u{1F600}{low}"));
    }

    #[test]
    fn round_trips_lone_surrogates() {
        let allocator = Allocator::default();
        let mut builder = oxc_str::JSStrBuilder::new_in(&&allocator);
        builder.push_str("x-");
        builder.push_code_unit(0xD800);
        builder.push('-');
        builder.push_code_unit(0xDFFF);
        let value = builder.into_js_str();
        let text = js_str_to_str(value);
        assert!(has_lone_surrogate(&text));
        assert_eq!(encode_utf16(&text).collect::<Vec<_>>(), [0x78, 0x2D, 0xD800, 0x2D, 0xDFFF]);
    }

    #[test]
    fn counts_and_prints_a_lone_surrogate_as_one_unit() {
        let text = format!("a{}😀", stored(0xD83D));
        assert_eq!(utf16_len(&text), 4);
        assert_eq!(lossy(&text), "a\u{FFFD}😀");
        let mut chars = text.chars().skip(1);
        assert!(is_stored(chars.next().unwrap(), chars.next().unwrap()));
        assert!(!is_stored(MARK, 'a'));
        assert_eq!(utf16_len("a😀"), 3);
        assert!(matches!(lossy("\u{FDD0}a"), Cow::Borrowed("\u{FDD0}a")));
    }

    #[test]
    fn leaves_other_strings_alone() {
        assert!(matches!(js_str_to_str(JSStr::from("a😀\u{FFFD}")), Cow::Borrowed("a😀\u{FFFD}")));
        // Either character on its own, or in the other order, is itself.
        for text in
            ["\u{10F800}", "\u{FDD0}", "\u{FDD0}a", "\u{10F800}\u{FDD0}", "\u{FDD0}\u{10F7FF}"]
        {
            assert!(!has_lone_surrogate(text), "{text:?}");
            assert_eq!(
                encode_utf16(text).collect::<Vec<_>>(),
                text.encode_utf16().collect::<Vec<_>>()
            );
        }
    }
}
