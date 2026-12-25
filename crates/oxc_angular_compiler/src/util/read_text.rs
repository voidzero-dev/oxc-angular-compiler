//! Reading files like TypeScript does.

use std::io;
use std::path::{Path, PathBuf};

use oxc_resolver::{FileMetadata, FileSystem, FileSystemOs, ResolveError, ResolverGeneric};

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

/// The resolver of `oxc_resolver`, which reads a `tsconfig.json` and a
/// `package.json` with [`read_text`]. Its own takes only UTF-8.
pub(crate) type Resolver = ResolverGeneric<Files>;

/// The files on disk. (`FileSystem::new` has an argument when `oxc_resolver` is built with its
/// feature `yarn_pnp`, which nothing here enables.)
pub(crate) struct Files;

impl FileSystem for Files {
    fn new() -> Self {
        Self
    }

    fn read(&self, path: &Path) -> io::Result<Vec<u8>> {
        read_text(path).map(String::into_bytes)
    }

    fn read_to_string(&self, path: &Path) -> io::Result<String> {
        read_text(path)
    }

    fn metadata(&self, path: &Path) -> io::Result<FileMetadata> {
        FileSystemOs::metadata(path)
    }

    fn symlink_metadata(&self, path: &Path) -> io::Result<FileMetadata> {
        FileSystemOs::symlink_metadata(path)
    }

    fn read_link(&self, path: &Path) -> Result<PathBuf, ResolveError> {
        FileSystemOs::read_link(path)
    }

    fn canonicalize(&self, path: &Path) -> io::Result<PathBuf> {
        FileSystemOs::canonicalize(path)
    }
}
