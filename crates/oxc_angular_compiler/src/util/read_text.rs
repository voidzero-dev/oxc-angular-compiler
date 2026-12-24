//! Reading a source file like TypeScript does.

use std::io;
use std::path::Path;

/// The text of the file at `path` as TypeScript's `sys.readFile` reads it: UTF-16 with a
/// byte order mark, else UTF-8 with U+FFFD for what is none, like a comment with an umlaut
/// in a file saved as Windows-1252.
pub(crate) fn read_text(path: impl AsRef<Path>) -> io::Result<String> {
    let bytes = std::fs::read(path)?;
    // No byte order mark of UTF-16 is valid UTF-8.
    Ok(String::from_utf8(bytes).unwrap_or_else(|error| decode(error.as_bytes())))
}

#[cold]
fn decode(bytes: &[u8]) -> String {
    let utf_16 = |text: &[u8], unit: fn([u8; 2]) -> u16| {
        let units = text.as_chunks::<2>().0.iter().map(|&bytes| unit(bytes));
        char::decode_utf16(units).map(|c| c.unwrap_or(char::REPLACEMENT_CHARACTER)).collect()
    };
    match bytes {
        [0xFE, 0xFF, text @ ..] => utf_16(text, u16::from_be_bytes),
        [0xFF, 0xFE, text @ ..] => utf_16(text, u16::from_le_bytes),
        _ => String::from_utf8_lossy(bytes).into_owned(),
    }
}
