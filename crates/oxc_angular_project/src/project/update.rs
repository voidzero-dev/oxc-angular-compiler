//! Changes of files.
//!
//! Owner: graph. There is no upstream file for this: ngtsc makes a new program and finds out by its
//! `incremental/semantic_graph` what is still valid.

use std::sync::OnceLock;

use oxc_allocator::Allocator;
use rustc_hash::FxHashSet;

use super::Project;
use crate::ids::FileId;

/// The files that the check file of a source file is made from.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Dependencies {
    /// The templates of its components. Any change of one matters.
    pub templates: Box<[FileId]>,
    /// The files whose records were used, sorted. A change matters if the record is another one.
    pub records: Box<[FileId]>,
}

/// What a change of files means.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Update {
    /// The files whose record is another one now.
    pub changed_records: Vec<FileId>,
    /// The source files whose check file has to be made again, in the order of
    /// [`Project::sources`]. Files whose check file was never made are not among them.
    pub affected: Vec<FileId>,
}

impl Project {
    /// Keeps what the check file of a file was made from, for the next update.
    ///
    /// The one who makes the check file calls this, once for each file after an update that has it in
    /// [`Update::affected`].
    pub fn set_dependencies(&self, file: FileId, dependencies: Dependencies) {
        self.files.slot(file).dependencies.get_or_init(|| dependencies);
    }

    /// Reads files again that were changed, added or removed.
    ///
    /// Everything else stays: an edit costs the parse of one file, one comparison of records and a
    /// pass over the dependencies of the source files, whatever the size of the project. The added
    /// files are not source files yet: see [`Self::set_sources`].
    pub fn update(&mut self, paths: &[&str]) -> Update {
        let mut update = Update::default();
        let mut changed = FxHashSet::default();
        let mut has_other_files = false;
        let mut allocator = Allocator::default();
        for path in paths {
            let file = self.file(path);
            changed.insert(file);
            let content = self.read(file, &allocator);
            allocator.reset();
            let slot = self.files.slot_mut(file);
            let known = slot.content.take();
            let was_there = matches!(known, Some(Some(_)));
            has_other_files |= was_there != content.is_some();
            if known.is_some_and(|known| known != content) {
                update.changed_records.push(file);
            }
            slot.content = OnceLock::from(content);
            slot.modules = OnceLock::new();
        }
        let changed_records: FxHashSet<_> = update.changed_records.iter().copied().collect();

        for file in self.files.all() {
            let slot = self.files.slot_mut(file);
            if !changed_records.is_empty() {
                // Of the records, only the declaration files and what they import stay as they are.
                slot.exports = OnceLock::new();
                slot.completed = OnceLock::new();
            }
            if has_other_files {
                slot.modules = OnceLock::new();
            }
        }

        // Not ported yet: with an added or removed file, the files whose specifiers lead to another
        // file now, and with a changed NgModule, the components that it declares now or declared
        // before. No check file depended on a module that was not there.
        for &file in &self.sources {
            let slot = self.files.slot(file);
            let is_affected = changed.contains(&file)
                || slot.dependencies.get().is_some_and(|dependencies| {
                    dependencies.templates.iter().any(|file| changed.contains(file))
                        || dependencies.records.iter().any(|file| changed_records.contains(file))
                });
            if is_affected {
                update.affected.push(file);
            }
        }
        for &file in &update.affected {
            self.files.slot_mut(file).dependencies = OnceLock::new();
        }
        update
    }
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex, PoisonError};

    use super::{Dependencies, Project};
    use crate::host::Host;
    use crate::options::Options;

    /// Files in memory.
    #[derive(Clone, Default)]
    struct Files(Arc<Mutex<BTreeMap<String, String>>>);

    impl Files {
        fn write(&self, path: &str, text: &str) {
            let mut files = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            files.insert(path.to_owned(), text.to_owned());
        }
    }

    impl Host for Files {
        fn read(&self, path: &str) -> Option<Cow<'_, str>> {
            let files = self.0.lock().unwrap_or_else(PoisonError::into_inner);
            files.get(path).cloned().map(Cow::Owned)
        }

        fn resolve_module(&self, specifier: &str, _from: &str) -> Option<String> {
            Some(specifier.to_owned())
        }
    }

    #[test]
    fn a_change_affects_what_was_made_from_the_file() {
        let files = Files::default();
        let sources = ["/a.ts", "/b.ts", "/c.ts"].map(str::to_owned);
        for path in &sources {
            files.write(path, "export {}");
        }
        files.write("/a.html", "");
        let mut project = Project::open(Box::new(files.clone()), Options::default(), &sources);
        let [a, b, c] = sources.each_ref().map(|path| project.file(path));
        let template = project.file("/a.html");
        assert!(project.template(template).is_some());
        let uses = |templates: &[_], records: &[_]| Dependencies {
            templates: templates.into(),
            records: records.into(),
        };
        project.set_dependencies(a, uses(&[template], &[a, b]));
        project.set_dependencies(b, uses(&[], &[b]));

        // The template of a component, whatever its record is.
        assert_eq!(project.update(&["/a.html"]).affected, [a]);
        project.set_dependencies(a, uses(&[template], &[a, b]));
        // A file whose record is the same.
        assert_eq!(project.update(&["/b.ts"]).affected, [b]);
        project.set_dependencies(b, uses(&[], &[b]));
        // One that is not there any more.
        files.0.lock().unwrap_or_else(PoisonError::into_inner).remove("/b.ts");
        let update = project.update(&["/b.ts"]);
        assert_eq!((update.changed_records, update.affected), (vec![b], vec![a, b]));
        assert!(project.record(b).is_none());
        project.set_sources(&[sources[0].clone(), sources[2].clone()]);
        assert_eq!(project.sources(), [a, c]);
    }
}
