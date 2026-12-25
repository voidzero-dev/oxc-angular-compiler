//! Declarations that source files have for the type checker only.
//!
//! ngtsc writes a type constructor into the class of a directive if a type-check file cannot name
//! the types in the bounds of its type parameters. That moves all that comes after it, so ngtsc has
//! found the errors of the file before, in a program of its own. Here there is one program for both.
//! So what is added is at the very end of the text, where nothing moves, and it is a type, which is no
//! property of the module
//! ([`added_type_ctors`](oxc_angular_tcb::ngtsc::project::added_type_ctors)). What the type checker
//! says about it is not reported.

use std::sync::{Arc, PoisonError, RwLock};

use rustc_hash::FxHashMap;
use tsrs_ast::SourceFile;
use tsrs_core::{P, tspath};

/// What is added to the texts of files, by path.
pub(crate) struct Additions {
    is_case_sensitive: bool,
    by_path: RwLock<FxHashMap<String, Arc<str>>>,
}

impl Additions {
    pub fn new(is_case_sensitive: bool) -> Self {
        Self { is_case_sensitive, by_path: RwLock::default() }
    }

    fn key(&self, path: &str) -> String {
        tspath::get_canonical_file_name(path, self.is_case_sensitive)
    }

    fn of(&self, path: &str) -> Option<Arc<str>> {
        let known = self.by_path.read().unwrap_or_else(PoisonError::into_inner);
        // Most programs have none.
        if known.is_empty() { None } else { known.get(&self.key(path)).cloned() }
    }

    /// Puts these in place of all that there are. Returns the paths with another one than before.
    pub fn set_all(&self, additions: &[(&str, &str)]) -> Vec<String> {
        let mut known = self.by_path.write().unwrap_or_else(PoisonError::into_inner);
        let mut old = std::mem::take(&mut *known);
        let mut changed = Vec::new();
        for &(path, text) in additions {
            let key = self.key(path);
            let same = old.remove(&key).filter(|old| **old == *text);
            if same.is_none() {
                changed.push(path.to_string());
            }
            known.insert(key, same.unwrap_or_else(|| text.into()));
        }
        changed.extend(old.into_keys());
        changed
    }

    /// The text of a file with what is added to it.
    pub fn add_to(&self, path: &str, mut text: String) -> String {
        if let Some(addition) = self.of(path) {
            text.push_str(&addition);
        }
        text
    }

    /// The text of a file of the program without what was added to it.
    pub fn own_text(&self, file: P<SourceFile>) -> &'static str {
        let text = file.get().text();
        let addition = self.of(file.get().file_name());
        addition.and_then(|addition| text.strip_suffix(&*addition)).unwrap_or(text)
    }

    /// Leaves out the diagnostics of a file that are about what was added to it.
    pub fn retain_own(&self, file: P<SourceFile>, found: &mut Vec<P<tsrs_ast::Diagnostic>>) {
        if found.is_empty() {
            return;
        }
        let (own, all) = (self.own_text(file).len(), file.text().len());
        if own < all {
            found.retain(|diagnostic| diagnostic.pos().is_none_or(|start| start as usize <= own));
        }
    }
}
