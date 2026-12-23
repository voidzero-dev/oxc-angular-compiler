//! A file system with in-memory files on top of the disk.
//!
//! Type-check shims (`foo.ngtypecheck.ts`) and the modified text of source files that need inline type-check code never
//! reach the disk. ngtsc serves them from its `ProgramDriver`; tsrs reads every file through `tsrs_vfs::FS`, so a file
//! system that answers for them first is all the embedding needs.

use std::sync::{Arc, RwLock};
use std::time::{Duration, SystemTime};

use rustc_hash::FxHashMap;
use tsrs_vfs::{Entries, FS, FileInfo, FileMode, osvfs};

/// One in-memory file. `version` stands in for the modification time.
struct OverlayFile {
    text: Arc<str>,
    version: u64,
}

/// In-memory files keyed by their absolute, slash-separated path.
#[derive(Default)]
pub struct Overlay {
    files: RwLock<FxHashMap<String, OverlayFile>>,
}

impl Overlay {
    /// Adds or replaces a file. Returns whether its text changed.
    pub fn set(&self, path: &str, text: &str) -> bool {
        let mut files = self.files.write().unwrap();
        let version = match files.get(path) {
            Some(old) if &*old.text == text => return false,
            Some(old) => old.version + 1,
            None => 1,
        };
        files.insert(path.to_string(), OverlayFile { text: text.into(), version });
        true
    }

    pub fn remove(&self, path: &str) -> bool {
        self.files.write().unwrap().remove(path).is_some()
    }

    pub fn paths(&self) -> Vec<String> {
        self.files.read().unwrap().keys().cloned().collect()
    }

    fn has_directory(&self, path: &str) -> bool {
        let path = path.trim_end_matches('/');
        self.files
            .read()
            .unwrap()
            .keys()
            .any(|file| file.strip_prefix(path).is_some_and(|rest| rest.starts_with('/')))
    }

    fn text(&self, path: &str) -> Option<Arc<str>> {
        self.files.read().unwrap().get(path).map(|file| Arc::clone(&file.text))
    }
}

/// The disk with an [`Overlay`] in front of it.
pub struct OverlayFs {
    base: &'static dyn FS,
    overlay: Arc<Overlay>,
}

impl OverlayFs {
    pub fn new(overlay: Arc<Overlay>) -> Self {
        Self { base: osvfs::fs(), overlay }
    }
}

impl FS for OverlayFs {
    fn use_case_sensitive_file_names(&self) -> bool {
        self.base.use_case_sensitive_file_names()
    }
    fn file_exists(&self, path: &str) -> bool {
        self.overlay.text(path).is_some() || self.base.file_exists(path)
    }
    fn read_file(&self, path: &str) -> Option<String> {
        match self.overlay.text(path) {
            Some(text) => Some(text.to_string()),
            None => self.base.read_file(path),
        }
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
        self.base.directory_exists(path) || self.overlay.has_directory(path)
    }
    fn get_accessible_entries(&self, path: &str) -> Entries {
        // Shims are added as root files by name, never found by an `include` pattern.
        self.base.get_accessible_entries(path)
    }
    fn stat(&self, path: &str) -> Option<FileInfo> {
        let files = self.overlay.files.read().unwrap();
        let Some(file) = files.get(path) else {
            drop(files);
            return self.base.stat(path);
        };
        Some(FileInfo {
            name: path.to_string(),
            size: i64::try_from(file.text.len()).unwrap_or(i64::MAX),
            mode: FileMode::None,
            mod_time: Some(SystemTime::UNIX_EPOCH + Duration::from_secs(file.version)),
        })
    }
    fn realpath(&self, path: &str) -> String {
        if self.overlay.text(path).is_some() { path.to_string() } else { self.base.realpath(path) }
    }
}
