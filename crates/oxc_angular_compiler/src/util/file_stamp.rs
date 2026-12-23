//! What tells that a file on disk changed since it was read.

use std::fs::Metadata;
use std::path::Path;
use std::time::SystemTime;

/// A file's modification time and size, and on Unix its inode with the time that last
/// changed. A tool can write a file and set its modification time back (`cp -p`, `rsync`,
/// a sandboxed build), but not that one.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) struct FileStamp {
    modified: Option<SystemTime>,
    len: u64,
    #[cfg(unix)]
    inode: (u64, i64, i64),
}

impl FileStamp {
    /// The stamp of the file at `path`. `None` when it can't be read.
    pub(crate) fn of(path: &Path) -> Option<Self> {
        std::fs::metadata(path).ok().map(|metadata| Self::of_metadata(&metadata))
    }

    fn of_metadata(metadata: &Metadata) -> Self {
        #[cfg(unix)]
        use std::os::unix::fs::MetadataExt;
        Self {
            modified: metadata.modified().ok(),
            len: metadata.len(),
            #[cfg(unix)]
            inode: (metadata.ino(), metadata.ctime(), metadata.ctime_nsec()),
        }
    }
}
