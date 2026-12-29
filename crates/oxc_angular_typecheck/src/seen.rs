//! What the programs of a session have asked the file system.
//!
//! The answers are kept for later programs, which ask the same again: where imports lead is found
//! by looking for files at thousands of places. And they say whether a file that was added or
//! removed can matter to a program: only if it changes an answer.
//!
//! Someone has to say which files changed: see [`Seen::is_outdated`].

use std::borrow::Cow;
use std::sync::Arc;
use std::time::SystemTime;

use rayon::prelude::*;
use rustc_hash::FxHashSet;
use tsrs_core::collections::SyncMap;
use tsrs_core::tspath;
use tsrs_vfs::{Entries, FS, FileInfo};

use crate::additions::Additions;
use crate::library::LibraryFs;
use crate::overlay::{Overlay, OverlayFs, trimmed};
use crate::session::on_workers;

/// Decides where the imports of a package lead.
const PACKAGE: &str = "/package.json";

/// The answers of a file system by path, whose case only counts if it does there.
pub struct Seen {
    is_case_sensitive: bool,
    files: SyncMap<String, bool>,
    directories: SyncMap<String, bool>,
    entries: SyncMap<String, Arc<Entries>>,
    stats: SyncMap<String, Option<FileInfo>>,
    real_paths: SyncMap<String, String>,
}

impl Seen {
    pub fn new(is_case_sensitive: bool) -> Self {
        Self {
            is_case_sensitive,
            files: SyncMap::default(),
            directories: SyncMap::default(),
            entries: SyncMap::default(),
            stats: SyncMap::default(),
            real_paths: SyncMap::default(),
        }
    }

    fn key<'p>(&self, path: &'p str) -> Cow<'p, str> {
        let path = trimmed(path);
        if self.is_case_sensitive {
            Cow::Borrowed(path)
        } else {
            Cow::Owned(tspath::get_canonical_file_name(path, false))
        }
    }

    fn known<T: Clone>(&self, answers: &SyncMap<String, T>, path: &str) -> Option<T> {
        answers.load(&*self.key(path))
    }

    /// The known answer, or the one that `ask` gives.
    fn answer<T: Clone>(
        &self,
        answers: &SyncMap<String, T>,
        path: &str,
        ask: impl FnOnce() -> T,
    ) -> T {
        let key = self.key(path);
        answers.load(&*key).unwrap_or_else(|| {
            let answer = ask();
            answers.store(key.into_owned(), answer.clone());
            answer
        })
    }

    /// Whether there is an answer that a file or directory at this path would get another one to
    /// now.
    pub fn is_outdated(&self, path: &str, overlay: &Arc<Overlay>) -> bool {
        let fs = OverlayFs(Arc::clone(overlay));
        let path = trimmed(path);
        let is_file = fs.file_exists(path);
        let is_other = |known: Option<bool>, now: bool| known.is_some_and(|known| known != now);
        if is_other(self.known(&self.files, path), is_file)
            || is_other(
                self.known(&self.stats, path).map(|it| it.is_some()),
                fs.stat(path).is_some(),
            )
            || self.known(&self.real_paths, path).is_some_and(|known| known != fs.realpath(path))
        {
            return true;
        }
        // The file can be the first one or the last one in its directories.
        let mut child = path;
        let mut is_child_file = is_file;
        loop {
            let is_directory = !is_child_file && fs.directory_exists(child);
            if is_other(self.known(&self.directories, child), is_directory) {
                return true;
            }
            let Some((directory, name)) = crate::overlay::split(child) else { return false };
            if let Some(entries) = self.known(&self.entries, directory) {
                let has =
                    |names: &[String]| names.iter().any(|known| self.key(known) == self.key(name));
                if has(&entries.files) != is_child_file
                    || has(&entries.directories) != is_directory
                    // It can have a name in another case now, which only the directory knows.
                    || !self.is_case_sensitive && *entries != fs.get_accessible_entries(directory)
                {
                    return true;
                }
            }
            child = directory;
            is_child_file = false;
        }
    }

    /// Whether a file was the real path of something, and is written in another case now. Windows corrects
    /// the case, so an import by a link leads to a file by the name that the disk has for it. The program
    /// can have the file by the name of another import, so all names for it count.
    pub fn has_other_real_path(&self, name: &str, fs: &LibraryFs) -> bool {
        if self.is_case_sensitive {
            return false;
        }
        let mut is_other = false;
        self.real_paths.range(|_, real_path| {
            is_other = is_same_from_end(real_path, name) && fs.realpath(real_path) != *real_path;
            !is_other
        });
        is_other
    }

    /// Whether something is there that was not there. A new file can have been asked about by the path
    /// of a link to it or to a directory that it is in. `is_outdated` does not know that, as a link to
    /// nowhere is no file, and nobody says that a link has changed.
    ///
    /// This looks at everything that was missing, so it is only for files that nothing else is known
    /// of.
    pub fn has_new(&self, fs: &LibraryFs) -> bool {
        // Nobody looks for files in a directory that is not there.
        let directories = names_with(&self.directories, false, |_| true);
        let files = names_with(&self.files, false, |_| true);
        self.has_other_entries(fs) || has_other(fs, directories, files, false)
    }

    /// Whether a package is gone, or a directory of packages. It can be a link, or behind one, and
    /// then nobody tells of a file that is known. Of the files that a program has, all are known.
    pub fn has_lost(&self, fs: &LibraryFs) -> bool {
        let directories =
            names_with(&self.directories, true, |name| name.contains("/node_modules/"));
        let files = names_with(&self.files, true, |name| name.ends_with(PACKAGE));
        self.has_other_entries(fs) || has_other(fs, directories, files, true)
    }

    /// Those of a few directories, such as `node_modules/@types`.
    fn has_other_entries(&self, fs: &LibraryFs) -> bool {
        let mut is_other = false;
        self.entries.range(|name, known| {
            is_other = fs.get_accessible_entries(name) != **known;
            !is_other
        });
        is_other
    }

    /// Where each `package.json` is that was found, as [`Overlay::canonical`] has it; nothing if one of
    /// them is gone. The case that they were asked for in is not known any more.
    pub fn packages(&self, fs: &LibraryFs) -> Option<FxHashSet<String>> {
        let packages = names_with(&self.files, true, |name| name.ends_with(PACKAGE));
        let real_path = |name: String| {
            fs.file_exists(&name).then(|| fs.inner.0.make_canonical(fs.realpath(&name)))
        };
        on_workers(|| packages.into_par_iter().map(real_path).collect())
    }

    /// Whether there was a file at a path when that was asked.
    pub fn has_seen_file(&self, path: &str) -> bool {
        self.known(&self.files, path) == Some(true)
            || self.known(&self.stats, path).is_some_and(|known| known.is_some())
    }

    /// Forgets the size and time of a file.
    pub fn forget_file(&self, path: &str) {
        self.stats.delete(&self.key(path).into_owned());
    }
}

/// Whether two paths are the same but for the case. Most of a project have the same beginning.
fn is_same_from_end(a: &str, b: &str) -> bool {
    let [a, b] = [a, b].map(|path| path.chars().rev().flat_map(char::to_lowercase));
    a.eq(b)
}

/// The names that have an answer.
fn names_with(
    answers: &SyncMap<String, bool>,
    answer: bool,
    filter: impl Fn(&str) -> bool,
) -> Vec<String> {
    let mut names = Vec::new();
    answers.range(|name, &known| {
        if known == answer && filter(name) {
            names.push(name.clone());
        }
        true
    });
    names
}

/// Whether one of those that were there, or of those that were not, is another one now.
fn has_other(
    fs: &LibraryFs,
    directories: Vec<String>,
    files: Vec<String>,
    was_there: bool,
) -> bool {
    on_workers(|| {
        directories.into_par_iter().any(|name| fs.directory_exists(&name) != was_there)
            || files.into_par_iter().any(|name| fs.file_exists(&name) != was_there)
    })
}

/// The file system of the programs of a session.
///
/// Files in memory are answered for by the [`Overlay`]: type-check files come and go without anyone
/// who says so.
pub(crate) struct SeenFs {
    pub overlay: Arc<Overlay>,
    pub inner: LibraryFs,
    pub additions: Arc<Additions>,
    pub seen: Arc<Seen>,
}

impl FS for SeenFs {
    fn use_case_sensitive_file_names(&self) -> bool {
        self.inner.use_case_sensitive_file_names()
    }
    fn file_exists(&self, path: &str) -> bool {
        self.overlay.is_generated(path)
            || self.seen.answer(&self.seen.files, path, || self.inner.file_exists(path))
    }
    fn directory_exists(&self, path: &str) -> bool {
        self.seen.answer(&self.seen.directories, path, || self.inner.directory_exists(path))
    }
    fn get_accessible_entries(&self, path: &str) -> Entries {
        let entries = self
            .seen
            .answer(&self.seen.entries, path, || Arc::new(self.inner.get_accessible_entries(path)));
        Entries::clone(&entries)
    }
    fn stat(&self, path: &str) -> Option<FileInfo> {
        if self.overlay.is_generated(path) {
            return self.inner.stat(path);
        }
        self.seen.answer(&self.seen.stats, path, || self.inner.stat(path))
    }
    fn realpath(&self, path: &str) -> String {
        if self.overlay.is_generated(path) {
            return path.to_string();
        }
        self.seen.answer(&self.seen.real_paths, path, || self.inner.realpath(path))
    }
    fn read_file(&self, path: &str) -> Option<String> {
        Some(self.additions.add_to(path, self.inner.read_file(path)?))
    }
    fn write_file(&self, path: &str, data: &str) -> Result<(), String> {
        self.inner.write_file(path, data)
    }
    fn append_file(&self, path: &str, data: &str) -> Result<(), String> {
        self.inner.append_file(path, data)
    }
    fn remove(&self, path: &str) -> Result<(), String> {
        self.inner.remove(path)
    }
    fn chtimes(
        &self,
        path: &str,
        accessed: SystemTime,
        modified: SystemTime,
    ) -> Result<(), String> {
        self.inner.chtimes(path, accessed, modified)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tsrs_vfs::FS;

    use super::{Seen, SeenFs};
    use crate::additions::Additions;
    use crate::library::LibraryFs;
    use crate::overlay::Overlay;

    #[test]
    fn knows_which_files_matter() {
        let overlay = Overlay::in_memory();
        overlay.set("/a/b.ts", "");
        let seen = Arc::new(Seen::new(true));
        let inner = LibraryFs::new(&overlay, None);
        let additions = Arc::new(Additions::new(true));
        let fs = SeenFs {
            overlay: Arc::clone(&overlay),
            inner,
            additions: Arc::clone(&additions),
            seen: Arc::clone(&seen),
        };
        assert!(fs.file_exists("/a/b.ts") && !fs.file_exists("/a/c.ts"));
        assert!(!fs.directory_exists("/a/node_modules/"));
        assert_eq!(fs.get_accessible_entries("/a/").files, ["b.ts"]);

        let is_outdated = |path| seen.is_outdated(path, &overlay);
        assert!(!is_outdated("/a/b.ts") && !is_outdated("/a/c.ts") && !is_outdated("/other.ts"));
        // Nobody has looked for it, but in its directory.
        overlay.set("/a/d.ts", "");
        assert!(is_outdated("/a/d.ts"));
        overlay.remove("/a/d.ts");
        assert!(!is_outdated("/a/d.ts"));
        // The directory is new.
        overlay.set("/a/node_modules/x/index.d.ts", "");
        assert!(is_outdated("/a/node_modules/x/index.d.ts"));
        overlay.remove("/a/node_modules/x/index.d.ts");
        overlay.set("/x/y.ts", "");
        assert!(!is_outdated("/x/y.ts"));
        overlay.set("/a/c.ts", "");
        assert!(is_outdated("/a/c.ts"));
        overlay.remove("/a/b.ts");
        assert!(is_outdated("/a/b.ts"));
        // The answers stay until they are forgotten, but for files that only a program has.
        assert!(fs.file_exists("/a/b.ts"));
        assert!(!fs.file_exists("/a/b.ngtypecheck.ts"));
        overlay.set_generated("/a/b.ngtypecheck.ts", "");
        assert!(fs.file_exists("/a/b.ngtypecheck.ts"));
    }
}
