//! Which files a configuration was read from.
//!
//! A tsconfig is made of itself, of those that it extends, and of the packages on the way there. An
//! edit of one of them can matter in more ways than anybody lists: an option that has no effect any
//! more is still an error. So all that the reader was told is kept, and compared.

use std::collections::{BTreeMap, BTreeSet};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::SystemTime;

use tsrs_ast::{
    Kind, is_object_literal_expression, is_property_assignment, try_get_text_of_property_name,
};
use tsrs_core::{CompilerOptions, ModuleKind, ModuleResolutionKind, tspath};
use tsrs_module::get_conditions;
use tsrs_scanner::skip_trivia;
use tsrs_tsoptions::new_tsconfig_source_file_from_file_path;
use tsrs_vfs::{Entries, FS, FileInfo};

use crate::library::InstalledTypeScript;
use crate::overlay::trimmed;

/// The files that the reader of a tsconfig asked for. If it is told the same again, it finds the same
/// options and errors.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub(crate) struct ConfigFiles {
    ignores_case: bool,
    files: BTreeMap<String, ConfigFile>,
    /// Where those are that were read by the path of a symbolic link.
    real_paths: BTreeSet<String>,
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct ConfigFile {
    /// What the reader calls it.
    name: String,
    /// It is empty if only the presence of the file was asked for, and `None` if it is not there.
    text: Option<String>,
}

impl ConfigFiles {
    /// The files that are there, by the names that the reader has for them.
    pub fn names(&self) -> impl Iterator<Item = &str> {
        let files = self.files.values().filter(|file| file.text.is_some());
        files.map(|file| file.name.as_str())
    }

    fn key(&self, path: &str) -> String {
        tspath::get_canonical_file_name(trimmed(path), !self.ignores_case)
    }

    /// Whether the reader asked for this file, or for one in this directory.
    pub fn depend_on(&self, path: &str) -> bool {
        let mut key = self.key(path);
        if self.files.contains_key(&key) || self.real_paths.contains(&key) {
            return true;
        }
        key.push('/');
        let next = self.files.range(key.clone()..).map(|(file, _)| file).next();
        let next = next.into_iter().chain(self.real_paths.range(key.clone()..).next());
        next.into_iter().any(|file| file.starts_with(&key))
    }
}

/// Renames `files`, `include` and `exclude` in the text of a tsconfig if they are `null`, and leaves
/// all else where it is.
///
/// To TypeScript 5 and 6, `null` is as good as no list, so there is the one of an extended tsconfig.
/// In 7, it hides that one.
fn without_null_lists(path: &str, mut text: String) -> String {
    if !text.contains("null") {
        return text;
    }
    let key = tspath::to_path(path, "", true);
    let file = new_tsconfig_source_file_from_file_path(path, key, &text).source_file;
    // Nobody reads the lists of a file with a syntax error.
    if !file.diagnostics().is_empty() {
        return text;
    }
    let root = file.as_node().statements().first().and_then(|statement| statement.expression());
    let Some(root) = root.filter(|&root| is_object_literal_expression(root)) else { return text };
    for list in ["files", "include", "exclude"] {
        let named = root.properties().iter().filter(|&&property| {
            let name = property.name().and_then(try_get_text_of_property_name);
            is_property_assignment(property) && name.is_some_and(|name| name == list)
        });
        // Of two members with one name, the last one counts.
        let value = named.clone().next_back().and_then(|property| property.initializer());
        if value.is_none_or(|value| value.kind() != Kind::NullKeyword) {
            continue;
        }
        for name in named.filter_map(|property| property.name()) {
            let (start, end) = (name.pos().source_offset(), name.end().source_offset());
            let Some((start, end)) = start.zip(end) else { continue };
            let range = skip_trivia(&text, start) as usize..end as usize;
            // TypeScript says nothing about a name that it does not know there.
            let unknown = text[range.clone()].bytes().map(|byte| match byte {
                b'"' | b'\'' | b'[' | b']' => char::from(byte),
                _ => '_',
            });
            let unknown: String = unknown.collect();
            text.replace_range(range, &unknown);
        }
    }
    text
}

/// The file system for the reader of a tsconfig, which knows what it was asked for.
pub(crate) struct ConfigFs {
    inner: Arc<dyn FS>,
    files: Mutex<ConfigFiles>,
    /// See [`Self::set_typescript`].
    typescript: Option<InstalledTypeScript>,
}

impl ConfigFs {
    pub fn new(inner: Arc<dyn FS>) -> Self {
        let ignores_case = !inner.use_case_sensitive_file_names();
        let files = ConfigFiles { ignores_case, ..ConfigFiles::default() };
        Self { inner, files: Mutex::new(files), typescript: None }
    }

    /// Has the tsconfig that a package offers be the one that this TypeScript finds.
    pub fn set_typescript(&mut self, typescript: Option<&InstalledTypeScript>) {
        self.typescript = typescript.cloned().map(|mut typescript| {
            let module_resolution = ModuleResolutionKind::NODE_NEXT;
            let options = CompilerOptions { module_resolution, ..CompilerOptions::default() };
            typescript.conditions = get_conditions(&options, ModuleKind::COMMON_JS);
            typescript.knows_exports = true;
            typescript
        });
    }

    /// The text of a file that was read, as it is. The one for the parser of TypeScript can have other
    /// names in it.
    pub fn text(&self, path: &str) -> Option<String> {
        let files = self.files.lock().unwrap_or_else(PoisonError::into_inner);
        files.files.get(&files.key(path))?.text.clone()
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
        files.files.entry(key).or_insert_with(|| ConfigFile {
            name: path.to_string(),
            text: exists.then(String::new),
        });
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
        files.files.insert(key, ConfigFile { name: path.to_string(), text: text.clone() });
        let text = text?;
        Some(match &self.typescript {
            Some(typescript) if path.ends_with("/package.json") => typescript.package_json(text),
            _ => without_null_lists(path, text),
        })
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
    /// The host that ngtsc gives TypeScript for a tsconfig has no `realpath`. So what a tsconfig
    /// extends keeps the path of a link to its package, and all that it names starts there. Only the
    /// matching of `include` asks where a directory is.
    fn realpath(&self, path: &str) -> String {
        if self.inner.file_exists(path) { path.to_owned() } else { self.inner.realpath(path) }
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
