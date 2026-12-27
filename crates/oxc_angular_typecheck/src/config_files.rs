//! Which files a configuration was read from.
//!
//! A tsconfig is made of itself, of those that it extends, and of the packages on the way there. An
//! edit of one of them can matter in more ways than anybody lists: an option that has no effect any
//! more is still an error. So all that the reader was told is kept, and compared.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use tsrs_core::tspath;
use tsrs_vfs::{Entries, FS, FileInfo};

use crate::overlay::trimmed;

/// The files that the reader of a tsconfig asked for. If it is told the same again, it finds the same
/// options and errors.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ConfigFiles {
    ignores_case: bool,
    /// The text of each file, which is empty if only its presence was asked for; `None` if it is not
    /// there.
    texts: BTreeMap<String, Option<String>>,
    /// Where those are that were read by the path of a symbolic link.
    real_paths: BTreeSet<String>,
}

impl ConfigFiles {
    fn key(&self, path: &str) -> String {
        tspath::get_canonical_file_name(trimmed(path), !self.ignores_case)
    }

    /// Whether the reader asked for this file, or for one in this directory.
    pub fn depend_on(&self, path: &str) -> bool {
        let mut key = self.key(path);
        if self.texts.contains_key(&key) || self.real_paths.contains(&key) {
            return true;
        }
        key.push('/');
        let next = self.texts.range(key.clone()..).map(|(file, _)| file).next();
        let next = next.into_iter().chain(self.real_paths.range(key.clone()..).next());
        next.into_iter().any(|file| file.starts_with(&key))
    }
}

/// A file system that knows what it was asked for.
pub(crate) struct ConfigFs {
    inner: Arc<dyn FS>,
    files: Mutex<ConfigFiles>,
}

impl ConfigFs {
    pub fn new(inner: Arc<dyn FS>) -> Self {
        let ignores_case = !inner.use_case_sensitive_file_names();
        let files = ConfigFiles { ignores_case, ..ConfigFiles::default() };
        Self { inner, files: Mutex::new(files) }
    }

    pub fn into_files(self) -> ConfigFiles {
        self.files.into_inner().unwrap_or_else(PoisonError::into_inner)
    }
}

impl FS for ConfigFs {
    fn use_case_sensitive_file_names(&self) -> bool {
        self.inner.use_case_sensitive_file_names()
    }
    fn file_exists(&self, path: &str) -> bool {
        let exists = self.inner.file_exists(path);
        let mut files = self.files.lock().unwrap_or_else(PoisonError::into_inner);
        let key = files.key(path);
        files.texts.entry(key).or_insert_with(|| exists.then(String::new));
        exists
    }
    fn read_file(&self, path: &str) -> Option<String> {
        let text = self.inner.read_file(path);
        let real_path = self.inner.realpath(path);
        let mut files = self.files.lock().unwrap_or_else(PoisonError::into_inner);
        let (key, real_key) = (files.key(path), files.key(&real_path));
        if real_key != key {
            files.real_paths.insert(real_key);
        }
        files.texts.insert(key, text.clone());
        text
    }
    fn directory_exists(&self, path: &str) -> bool {
        self.inner.directory_exists(path)
    }
    fn get_accessible_entries(&self, path: &str) -> Entries {
        self.inner.get_accessible_entries(path)
    }
    fn stat(&self, path: &str) -> Option<FileInfo> {
        self.inner.stat(path)
    }
    fn realpath(&self, path: &str) -> String {
        self.inner.realpath(path)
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
