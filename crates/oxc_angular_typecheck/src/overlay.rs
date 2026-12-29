//! The file system of a session: files in memory in front of the disk, or on their own.
//!
//! Type-check files (`foo.ngtypecheck.ts`) and the text of source files with inline type-check code
//! never reach the disk. ngtsc serves them from its `ProgramDriver`. tsrs reads every file through
//! [`FS`], so a file system that answers for them first is all it needs. A dev server can put the
//! texts that it has not written yet here as well.

use std::borrow::Cow;
use std::collections::BTreeSet;
use std::io::ErrorKind;
use std::sync::{Arc, Mutex, PoisonError, RwLock};
use std::time::{Duration, SystemTime};

use oxc_angular_project::host::path_in;
use rustc_hash::FxHashMap;
use tsrs_core::tspath;
use tsrs_vfs::{Entries, FS, FileInfo, FileMode, osvfs};

/// One in-memory file. `version` stands in for the modification time.
struct File {
    text: Arc<str>,
    version: u64,
    /// See [`Overlay::set_generated`].
    is_generated: bool,
}

#[derive(Default)]
struct Directory {
    files: BTreeSet<String>,
    directories: BTreeSet<String>,
}

#[derive(Default)]
struct Files {
    /// By [`Overlay::key`].
    by_path: FxHashMap<String, File>,
    /// The directories of `by_path`, by [`Overlay::key`].
    directories: FxHashMap<String, Directory>,
    /// The version of the file that was set last. Never the same for two texts of one path, also
    /// if the path was removed in between.
    version: u64,
}

/// In-memory files, keyed by their absolute path with `/` as separator.
pub struct Overlay {
    /// The file system behind the files.
    base: Option<&'static dyn FS>,
    /// Whether that is the disk, which can say more than an [`FS`].
    is_on_disk: bool,
    case_sensitive: bool,
    files: RwLock<Files>,
    /// See [`Overlay::take_forbidden_directory`].
    forbidden: Mutex<BTreeSet<String>>,
}

/// Whether a path, with slashes, leads to the same file from everywhere. TypeScript cannot ask the
/// system for others.
pub fn is_absolute(path: &str) -> bool {
    tspath::path_is_absolute(path)
}

/// `path` without the slashes at its end. The root keeps its own.
pub(crate) fn trimmed(path: &str) -> &str {
    let root = tspath::get_root_length(path);
    &path[..path.trim_end_matches('/').len().max(root)]
}

/// The directory that a path is in, and its name there; `None` for a root.
pub(crate) fn split(path: &str) -> Option<(&str, &str)> {
    let (directory, name) = path.trim_end_matches('/').rsplit_once('/')?;
    if name.is_empty() {
        return None;
    }
    // The root keeps its slash: `/`, `c:/`.
    let directory = if directory.len() < tspath::get_root_length(path) {
        &path[..=directory.len()]
    } else {
        directory
    };
    Some((directory, name))
}

impl Overlay {
    /// Files in front of the disk.
    pub fn on_disk() -> Arc<Self> {
        Arc::new(Self { is_on_disk: true, ..Self::over(Some(osvfs::fs())) })
    }

    /// Files in front of another file system, which decides whether the case of a name counts.
    pub fn on(base: &'static dyn FS) -> Arc<Self> {
        Arc::new(Self::over(Some(base)))
    }

    /// Files without a disk behind them. Their names are case-sensitive.
    pub fn in_memory() -> Arc<Self> {
        Arc::new(Self::over(None))
    }

    fn over(base: Option<&'static dyn FS>) -> Self {
        Self {
            case_sensitive: base.is_none_or(FS::use_case_sensitive_file_names),
            is_on_disk: false,
            base,
            files: RwLock::default(),
            forbidden: Mutex::default(),
        }
    }

    /// What all spellings of a path have in common, which is itself if the case counts.
    pub(crate) fn canonical<'p>(&self, path: &'p str) -> Cow<'p, str> {
        if self.case_sensitive {
            Cow::Borrowed(path)
        } else {
            Cow::Owned(tspath::get_canonical_file_name(path, false))
        }
    }

    /// The same for a path that is not needed any more.
    pub(crate) fn make_canonical(&self, path: String) -> String {
        if self.case_sensitive { path } else { tspath::get_canonical_file_name(&path, false) }
    }

    /// Whether a path leads to something in a directory.
    pub(crate) fn is_in(&self, path: &str, directory: &str) -> bool {
        path_in(directory, path, self.case_sensitive).is_some()
    }

    fn key(&self, path: &str) -> String {
        tspath::get_canonical_file_name(path, self.case_sensitive)
    }

    fn find<'f>(&self, files: &'f Files, path: &str) -> Option<&'f File> {
        if self.case_sensitive {
            files.by_path.get(path)
        } else {
            files.by_path.get(&self.key(path))
        }
    }

    /// Adds or replaces a file. Returns whether its text changed.
    pub fn set(&self, path: &str, text: impl Into<Arc<str>> + AsRef<str>) -> bool {
        self.insert(path, text, true)
    }

    /// Adds or replaces a file that only a program has, such as a type-check file. A tsconfig that
    /// includes its directory does not find it.
    pub fn set_generated(&self, path: &str, text: impl Into<Arc<str>> + AsRef<str>) -> bool {
        self.insert(path, text, false)
    }

    fn insert(&self, path: &str, text: impl Into<Arc<str>> + AsRef<str>, is_listed: bool) -> bool {
        let mut files = write(&self.files);
        let key = self.key(path);
        let known = files.by_path.get_mut(&key);
        let was_listed = known.as_ref().is_some_and(|file| !file.is_generated);
        if let Some(file) = known
            && *file.text == *text.as_ref()
            && was_listed == is_listed
        {
            return false;
        }
        let is_new = !was_listed && is_listed;
        files.version += 1;
        let version = files.version;
        files.by_path.insert(key, File { text: text.into(), version, is_generated: !is_listed });
        if is_new && let Some((directory, name)) = split(path) {
            let is_new = !files.directories.contains_key(&self.key(directory));
            files
                .directories
                .entry(self.key(directory))
                .or_default()
                .files
                .insert(name.to_string());
            if is_new {
                self.add_to_parents(&mut files, directory);
            }
        }
        true
    }

    fn add_to_parents(&self, files: &mut Files, mut path: &str) {
        while let Some((directory, name)) = split(path) {
            let known = files.directories.contains_key(&self.key(directory));
            let entry = files.directories.entry(self.key(directory)).or_default();
            entry.directories.insert(name.to_string());
            if known {
                break;
            }
            path = directory;
        }
    }

    /// Removes a file. What is on the disk at the path, if anything, is visible again.
    pub fn remove(&self, path: &str) -> bool {
        let mut files = write(&self.files);
        if files.by_path.remove(&self.key(path)).is_none() {
            return false;
        }
        let mut path = path;
        let mut is_file = true;
        while let Some((directory, name)) = split(path) {
            let key = self.key(directory);
            let Some(entry) = files.directories.get_mut(&key) else { break };
            self.remove_name(if is_file { &mut entry.files } else { &mut entry.directories }, name);
            if !entry.files.is_empty() || !entry.directories.is_empty() {
                break;
            }
            files.directories.remove(&key);
            path = directory;
            is_file = false;
        }
        true
    }

    /// Removes a name of a directory, which can have it in another case.
    fn remove_name(&self, names: &mut BTreeSet<String>, name: &str) {
        if !names.remove(name) && !self.case_sensitive {
            let key = self.key(name);
            names.retain(|known| self.key(known) != key);
        }
    }

    /// The text of an in-memory file.
    pub fn text(&self, path: &str) -> Option<Arc<str>> {
        self.find(&read(&self.files), path).map(|file| Arc::clone(&file.text))
    }

    /// The text of a file, in memory or on the disk.
    pub fn read(&self, path: &str) -> Option<String> {
        match self.text(path) {
            Some(text) => Some(text.to_string()),
            None => self.base?.read_file(path),
        }
    }

    /// A directory of the disk that had to be listed since the last call, but may not be. For tsrs
    /// such a directory is empty.
    pub(crate) fn take_forbidden_directory(&self) -> Option<String> {
        let mut forbidden = self.forbidden.lock().unwrap_or_else(PoisonError::into_inner);
        std::mem::take(&mut *forbidden).pop_first()
    }

    /// Whether a file was added by [`Self::set_generated`].
    pub(crate) fn is_generated(&self, path: &str) -> bool {
        self.find(&read(&self.files), path).is_some_and(|file| file.is_generated)
    }

    /// Whether there is a file, in memory or on the disk.
    pub fn exists(&self, path: &str) -> bool {
        self.find(&read(&self.files), path).is_some()
            || self.base.is_some_and(|base| base.file_exists(path))
    }

    /// Whether [`Self::read`] would find a text, which it does not read.
    pub fn is_readable(&self, path: &str) -> bool {
        self.find(&read(&self.files), path).is_some()
            || self.base.is_some_and(|base| base.file_exists(path))
                && (!self.is_on_disk || std::fs::File::open(path).is_ok())
    }

    /// Whether names that only differ in their case are different files.
    pub fn is_case_sensitive(&self) -> bool {
        self.case_sensitive
    }
}

/// A panic while the lock is held leaves the maps usable: nothing in between can panic but the
/// allocator.
fn read<T>(lock: &RwLock<T>) -> std::sync::RwLockReadGuard<'_, T> {
    lock.read().unwrap_or_else(PoisonError::into_inner)
}

fn write<T>(lock: &RwLock<T>) -> std::sync::RwLockWriteGuard<'_, T> {
    lock.write().unwrap_or_else(PoisonError::into_inner)
}

/// An [`Overlay`] as a file system of tsrs.
pub struct OverlayFs(pub Arc<Overlay>);

impl FS for OverlayFs {
    fn use_case_sensitive_file_names(&self) -> bool {
        self.0.case_sensitive
    }
    fn file_exists(&self, path: &str) -> bool {
        self.0.exists(path)
    }
    fn read_file(&self, path: &str) -> Option<String> {
        self.0.read(path)
    }
    fn write_file(&self, path: &str, _data: &str) -> Result<(), String> {
        Err(format!("the type checker does not write files: {path}"))
    }
    fn append_file(&self, path: &str, _data: &str) -> Result<(), String> {
        Err(format!("the type checker does not write files: {path}"))
    }
    fn remove(&self, path: &str) -> Result<(), String> {
        Err(format!("the type checker does not remove files: {path}"))
    }
    fn chtimes(&self, path: &str, _: SystemTime, _: SystemTime) -> Result<(), String> {
        Err(format!("the type checker does not touch files: {path}"))
    }
    fn directory_exists(&self, path: &str) -> bool {
        read(&self.0.files).directories.contains_key(&self.0.key(trimmed(path)))
            || self.0.base.is_some_and(|base| base.directory_exists(path))
    }
    fn get_accessible_entries(&self, path: &str) -> Entries {
        let files = read(&self.0.files);
        let own = files.directories.get(&self.0.key(trimmed(path)));
        let Some(base) = self.0.base else {
            return own.map_or_else(Entries::default, |directory| Entries {
                files: directory.files.iter().cloned().collect(),
                directories: directory.directories.iter().cloned().collect(),
                symlinks: Some(rustc_hash::FxHashSet::default()),
            });
        };
        let mut entries = base.get_accessible_entries(path);
        if entries.files.is_empty()
            && entries.directories.is_empty()
            && std::fs::read_dir(path).is_err_and(|it| it.kind() == ErrorKind::PermissionDenied)
        {
            let mut forbidden = self.0.forbidden.lock().unwrap_or_else(PoisonError::into_inner);
            forbidden.insert(trimmed(path).to_string());
        }
        if let Some(own) = own {
            // A file that the disk does not have yet.
            for (known, own) in
                [(&mut entries.files, &own.files), (&mut entries.directories, &own.directories)]
            {
                let before = known.len();
                let names: rustc_hash::FxHashSet<String> =
                    known.iter().map(|name| self.0.key(name)).collect();
                known.extend(own.iter().filter(|name| !names.contains(&self.0.key(name))).cloned());
                if known.len() > before {
                    known.sort_unstable();
                }
            }
        }
        entries
    }
    fn stat(&self, path: &str) -> Option<FileInfo> {
        {
            let files = read(&self.0.files);
            if let Some(file) = self.0.find(&files, path) {
                return Some(FileInfo {
                    name: path.to_string(),
                    size: i64::try_from(file.text.len()).unwrap_or(i64::MAX),
                    mode: FileMode::None,
                    mod_time: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(file.version)),
                });
            }
        }
        self.0.base?.stat(path)
    }
    fn realpath(&self, path: &str) -> String {
        match self.0.base {
            Some(base) if self.0.text(path).is_none() => base.realpath(path),
            _ => path.to_string(),
        }
    }
}

#[cfg(test)]
mod tests {
    use tsrs_vfs::FS;

    use super::{Overlay, OverlayFs, trimmed};

    #[test]
    fn adds_files_to_directories_of_the_disk() {
        let overlay = Overlay::on_disk();
        let fs = OverlayFs(std::sync::Arc::clone(&overlay));
        let directory = env!("CARGO_MANIFEST_DIR").replace('\\', "/");
        let list = || fs.get_accessible_entries(&directory);
        let before = list();
        overlay.set(&format!("{directory}/Cargo.toml"), "");
        overlay.set(&format!("{directory}/abc.ts"), "");
        overlay.set(&format!("{directory}/drafts/a/b.ts"), "");
        let after = list();
        let added: Vec<_> = after.files.iter().filter(|it| !before.files.contains(it)).collect();
        assert_eq!(
            (added, after.files.len()),
            (vec![&"abc.ts".to_string()], before.files.len() + 1)
        );
        assert_eq!(after.directories.len(), before.directories.len() + 1);
        assert!(after.directories.is_sorted());
        assert_eq!(fs.get_accessible_entries(&format!("{directory}/drafts/a")).files, ["b.ts"]);
    }

    #[test]
    fn removes_files_by_their_names_in_another_case() {
        let disk = tsrs_vfs::vfstest::from_map([("/Users/me/a.ts", "")], false);
        let overlay = Overlay::on(Box::leak(Box::new(disk)));
        let fs = OverlayFs(std::sync::Arc::clone(&overlay));
        let list = |path| {
            let entries = fs.get_accessible_entries(path);
            [entries.files, entries.directories].concat()
        };
        overlay.set("/Users/me/New/B.ts", "");
        overlay.set("/users/me/new/b.ts", "1");
        assert_eq!(
            (list("/Users/me"), list("/Users/me/new")),
            (vec!["a.ts".into(), "New".into()], vec!["B.ts".into()])
        );
        assert!(overlay.remove("/users/ME/new/b.TS"));
        assert_eq!((list("/Users/me"), list("/Users/me/new")), (vec!["a.ts".into()], vec![]));
        // A text of a file of the disk has no name of its own.
        overlay.set("/Users/me/A.ts", "");
        assert_eq!(list("/Users/me"), ["a.ts"]);
        assert!(overlay.remove("/Users/me/a.ts"));
        assert_eq!(list("/Users/me"), ["a.ts"]);
    }

    #[test]
    fn keeps_the_slash_of_a_root() {
        for (path, expected) in
            [("/a/", "/a"), ("/a//", "/a"), ("/a", "/a"), ("/", "/"), ("c:/a/", "c:/a")]
        {
            assert_eq!(trimmed(path), expected);
        }
        for path in ["//", "///", "c:/", "c://"] {
            assert!(trimmed(path).ends_with('/'), "{path}");
        }
    }

    #[test]
    fn knows_its_directories() {
        let overlay = Overlay::in_memory();
        let fs = OverlayFs(std::sync::Arc::clone(&overlay));
        assert!(overlay.set("/a/b/c.ts", "1"));
        assert!(!overlay.set("/a/b/c.ts", "1"), "the same text");
        assert!(overlay.set("/a/d.ts", "2"));
        for path in ["/", "/a", "/a/", "/a/b"] {
            assert!(fs.directory_exists(path), "{path}");
        }
        assert!(!fs.directory_exists("/a/b/c.ts"));
        assert!(!fs.directory_exists("/a/bb"));
        let entries = fs.get_accessible_entries("/a");
        assert_eq!((entries.files, entries.directories), (vec!["d.ts".into()], vec!["b".into()]));

        assert!(
            overlay.set_generated("/a/d.ngtypecheck.ts", "3")
                && overlay.exists("/a/d.ngtypecheck.ts")
        );
        assert_eq!(fs.get_accessible_entries("/a").files, ["d.ts"]);
        assert!(overlay.remove("/a/d.ngtypecheck.ts"));

        let version = |path| fs.stat(path).and_then(|info| info.mod_time());
        let first = version("/a/b/c.ts");
        assert!(overlay.remove("/a/b/c.ts"));
        assert!(!fs.directory_exists("/a/b"));
        assert!(fs.directory_exists("/a"));
        assert!(overlay.set("/a/b/c.ts", "3"));
        assert_ne!(version("/a/b/c.ts"), first);
        assert!(overlay.remove("/a/b/c.ts") && overlay.remove("/a/d.ts"));
        assert!(!fs.directory_exists("/"));
    }
}
