//! Changes of files.
//!
//! Owner: graph. There is no upstream file for this: ngtsc makes a new program and finds out by its
//! `incremental/semantic_graph` what is still valid.

use std::sync::OnceLock;

use oxc_allocator::Allocator;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use super::{FileKind, Project};
use crate::ids::{ClassId, FileId};
use crate::record::{ClassRecord, FileContent, TemplateSource};
use crate::registry::Registry;
use crate::registry::declarations::Declarations;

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
    /// [`Project::sources`]: those that changed, those with [`Dependencies`] that mean something
    /// else now, and those whose dependencies are not known.
    pub affected: Vec<FileId>,
    /// Whether a file means something else to others now, or there are other source files. If not,
    /// [`Registry::class_diagnostics`] finds the same in all classes of files that are not
    /// affected, but for the places in files that changed.
    pub has_other_meaning: bool,
}

/// What happened to the files of a project.
#[derive(Clone, Copy, Debug, Default)]
pub struct FileChanges<'c> {
    /// The files that were changed, added or removed.
    pub paths: &'c [&'c str],
    /// The source files, if there can be other ones or an import can lead elsewhere: see
    /// [`Project::set_sources`].
    pub sources: Option<&'c [String]>,
    /// Whether every check file has to be made again, since something may have changed that is in no
    /// record, such as the place where a `templateUrl` leads.
    pub all_check_files: bool,
}

/// The files that changed, while an update finds out what that means.
#[derive(Default)]
pub(super) struct Changes {
    /// The files that were read again.
    changed: FxHashSet<FileId>,
    /// The files whose record means something else to other files: it is another one, or a name in
    /// it leads elsewhere.
    altered: FxHashSet<FileId>,
    /// The other files with a class that was completed again. What only its own check file shows of
    /// it, such as its template, may be something else now.
    completed: FxHashSet<FileId>,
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
    ///
    /// # What is compared
    ///
    /// The dependencies of a check file name the files whose records it was made from. That a
    /// record is the same is not enough, if what it says is only half of an answer:
    ///
    /// - an import can lead to another file, once files were added or removed;
    /// - another file can declare a global name, or a `declare module` with the same name;
    /// - a name that a file re-exports can be something else, though only the file that has the
    ///   `export *` to it has changed;
    /// - a class can be computed with the constant of another file
    ///   ([`ClassRecord::is_pending`](crate::record::ClassRecord::is_pending)), or with the names in
    ///   its template, and the record of its own file does not have what comes of that;
    /// - another NgModule can declare a class, or the list of one can have an error now, which is
    ///   not said by any file that the class leads to.
    ///
    /// Each of these was computed before and is computed again here, and a file for which it
    /// is different counts as one whose record changed.
    pub fn update(&mut self, paths: &[&str]) -> Update {
        self.update_files(FileChanges { paths, ..FileChanges::default() })
    }

    /// The same as [`Self::update`], and [`Self::set_sources`] in one step.
    pub fn update_files(&mut self, happened: FileChanges<'_>) -> Update {
        let FileChanges { paths, sources, all_check_files } = happened;
        let mut update = Update::default();
        let mut changes = Changes::default();
        let (mut has_other_files, mut is_reordered) = (false, false);
        let mut allocator = Allocator::default();
        let files: Vec<FileId> = paths.iter().map(|path| self.file(path)).collect();
        // The files come first, since a block is only read if there is its file.
        let is_changed = |block: &FileId| {
            self.is_block(*block)
                && self.files.slot(*block).content.get().is_some()
                && self.files.find(self.path(*block)).is_some_and(|file| files.contains(&file))
        };
        let blocks: Vec<FileId> = self.files.all().filter(is_changed).collect();
        for file in files.into_iter().chain(blocks) {
            let content = self.read(file, &allocator);
            allocator.reset();
            let is_block = self.is_block(file);
            let is_template = FileKind::of(self.path(file)) == FileKind::Template;
            let decides_modules =
                !is_block && (!is_template || self.path(file).ends_with("/package.json"));
            if !is_block {
                changes.changed.insert(file);
            }
            let slot = self.files.slot_mut(file);
            let known = slot.content.take();
            // A specifier can lead to a file that nobody has read: then this is not known.
            let was_there = known.as_ref().map(Option::is_some);
            has_other_files |= was_there != Some(content.is_some()) && decides_modules;
            let is_same = known.as_ref().is_some_and(|known| {
                *known == content
                    && template_urls(known.as_ref()).eq(template_urls(content.as_ref()))
            });
            if !is_same {
                slot.modules = OnceLock::new();
                slot.completed = OnceLock::new();
                // Nobody has asked for a file that was not read.
                if known.is_some() && changes.altered.insert(file) {
                    update.changed_records.push(file);
                }
            }
            // What is known of its completed classes stays for now, to be compared.
            slot.content = OnceLock::from(content);
        }
        let mut can_lead_elsewhere = has_other_files || sources.is_some();
        if can_lead_elsewhere {
            self.host.files_changed();
        }
        let (altered, has_other_modules) = self.ask_again();
        changes.altered.extend(altered);
        can_lead_elsewhere |= has_other_modules;
        if can_lead_elsewhere {
            self.resolve_again(&mut changes);
        }
        if !changes.altered.is_empty() {
            self.export_again(&mut changes);
        }
        self.complete_again(&mut changes, all_check_files);
        self.forget_places(&changes);
        let is_same = |known: &[FileId], sources: &[String]| {
            let known = known.iter().map(|&file| self.path(file));
            known.eq(sources.iter().map(String::as_str))
        };
        let sources = sources.filter(|sources| !is_same(&self.sources, sources));
        let has_other_sources = sources.is_some();
        if !changes.altered.is_empty() || has_other_sources {
            let declarations = self.declarations.take();
            if let Some(sources) = sources {
                let known: Vec<FileId> = self.sources.clone();
                self.read_sources(sources);
                // The order of the classes in a scope is that of their files.
                let mut places = known.iter().map(|&file| self.source_place(file));
                is_reordered = !places.by_ref().filter(|&place| place != usize::MAX).is_sorted();
            }
            self.compare_declarations(declarations, &mut changes);
        }
        if all_check_files || is_reordered {
            for file in self.sources.clone() {
                self.files.slot_mut(file).dependencies = OnceLock::new();
            }
        }
        update.has_other_meaning = !changes.altered.is_empty()
            || !changes.completed.is_empty()
            || has_other_sources
            || all_check_files;
        update.affected = self.take_affected(&changes);
        update
    }

    /// Resolves all specifiers again that were resolved before.
    fn resolve_again(&mut self, changes: &mut Changes) {
        let project = &*self;
        let files: Vec<_> = self.files.all().collect();
        let found = files.par_iter().with_min_len(64).filter_map(|&file| {
            let known = project.files.slot(file).modules.get()?;
            let record = project.record(file)?;
            let mut is_other = false;
            let modules = known.iter().zip(&record.modules).map(|(known, specifier)| {
                let Some(known) = known.get() else { return OnceLock::new() };
                let found = project.find_module(file, specifier);
                is_other |= found != *known;
                OnceLock::from(found)
            });
            let modules: Box<[_]> = modules.collect();
            is_other.then_some((file, modules))
        });
        for (file, modules) in found.collect::<Vec<_>>() {
            self.files.slot_mut(file).modules = OnceLock::from(modules);
            changes.altered.insert(file);
        }
    }

    /// Makes the exports of all files again that re-export something of one that changed.
    fn export_again(&mut self, changes: &mut Changes) {
        let known = self.files.all().filter(|&file| {
            let slot = self.files.slot(file);
            slot.exports.get().is_some() || slot.global.get().is_some()
        });
        let known: Vec<_> = known.map(|file| (file, self.re_exports(file))).collect();
        let reached = reaching(&changes.altered, known.iter().map(|(file, to)| (*file, &**to)));
        let mut old = Vec::new();
        for file in reached {
            let exports = self.files.slot_mut(file).exports.take();
            old.extend(exports.filter(|_| !changes.altered.contains(&file)).map(|old| (file, old)));
        }
        changes.altered.extend(
            old.into_iter().filter(|(file, old)| self.exports(*file) != old).map(|(file, _)| file),
        );
    }

    /// Completes the classes again that were completed with values of a file that changed, those of
    /// the changed files, or all.
    fn complete_again(&mut self, changes: &mut Changes, all: bool) {
        let is_completed = |file: &FileId| self.files.slot(*file).completed.get().is_some();
        let completed: Vec<FileId> = self.files.all().filter(is_completed).collect();
        if completed.is_empty() {
            return;
        }
        let is_template = |file: &FileId| FileKind::of(self.path(*file)) == FileKind::Template;
        let reached = if all || changes.altered.iter().any(is_template) {
            // Which class has which template is not known if there is something wrong with it. That
            // the record of a template changes is rare.
            completed
        } else if changes.altered.is_empty() {
            completed.into_iter().filter(|file| changes.changed.contains(file)).collect()
        } else {
            let imported = self.files.all().map(|file| {
                let modules = self.files.slot(file).modules.get().into_iter().flatten();
                let modules = modules.filter_map(|module| *module.get()?);
                (file, modules.chain(self.ambient_edges(file)).collect::<Vec<_>>())
            });
            let imported: Vec<_> = imported.collect();
            let imported = imported.iter().map(|(file, to)| (*file, &**to));
            let reached = reaching(&changes.altered, imported);
            let is_reached =
                |file: &FileId| reached.contains(file) || changes.changed.contains(file);
            completed.into_iter().filter(is_reached).collect()
        };
        for file in reached {
            let Some(old) = self.files.slot_mut(file).completed.take() else { continue };
            if !changes.changed.contains(&file) {
                changes.completed.insert(file);
            }
            let is_same = (0..).zip(&old).all(|(index, old)| {
                let new = || self.completed_class(ClassId { file, index });
                old.get().is_none_or(|old| {
                    let (old, new) = (old.as_deref(), new());
                    old == new && old.and_then(template_url) == new.and_then(template_url)
                })
            });
            if !is_same {
                changes.altered.insert(file);
            }
        }
    }

    /// Completes the classes again whose errors point to a file that changed. A place is no part of
    /// what a record says, and the classes are the same.
    fn forget_places(&mut self, changes: &Changes) {
        if changes.changed.is_empty() {
            return;
        }
        let has_changed =
            |file: Option<FileId>| file.is_some_and(|it| changes.changed.contains(&it));
        let points_to_changed = |file: &FileId| {
            let classes = self.files.slot(*file).completed.get().into_iter().flatten();
            let records = classes.filter_map(|class| class.get()?.as_deref());
            let errors = records.flat_map(|record| {
                let of_injectable = record.injectable.iter().flat_map(|it| &it.errors.0);
                record.errors.0.iter().chain(of_injectable)
            });
            let mut files =
                errors.flat_map(|error| error.related.iter().map(|it| it.file).chain([error.file]));
            files.any(has_changed)
        };
        // Those that were just completed have the places of now.
        let is_new =
            |file: &FileId| changes.changed.contains(file) || changes.completed.contains(file);
        let points_to_changed = |file: &FileId| !is_new(file) && points_to_changed(file);
        let files: Vec<FileId> = self.files.all().filter(points_to_changed).collect();
        for file in files {
            self.files.slot_mut(file).completed = OnceLock::new();
        }
    }

    /// Finds the classes that another NgModule declares now, and those whose lists have an error now
    /// or have none any more. `known` is what was known of that before, if somebody asked.
    pub(super) fn compare_declarations(&self, known: Option<Declarations>, changes: &mut Changes) {
        let Some(known) = known else { return };
        let registry = Registry::new(self);
        registry.declarations().differences(&known, &mut |class| {
            changes.altered.insert(class.file);
        });
    }

    /// The source files whose check file has to be made again. Their dependencies are forgotten.
    pub(super) fn take_affected(&mut self, changes: &Changes) -> Vec<FileId> {
        let Changes { changed, altered, completed } = changes;
        let is_affected = |file: &FileId| {
            let dependencies = self.files.slot(*file).dependencies.get();
            changed.contains(file)
                || completed.contains(file)
                || dependencies.is_none_or(|dependencies| {
                    dependencies.templates.iter().any(|file| changed.contains(file))
                        || dependencies.records.iter().any(|file| altered.contains(file))
                })
        };
        let affected: Vec<_> = self.sources.iter().copied().filter(is_affected).collect();
        for &file in &affected {
            self.files.slot_mut(file).dependencies = OnceLock::new();
        }
        affected
    }
}

/// The `templateUrl` of a component. A record leaves it out of the comparison, like all that only a
/// component itself uses. But what uses the component depends on whether the file is there, and on
/// the `<ng-content>`s in it.
fn template_url(class: &ClassRecord) -> Option<&str> {
    match &class.directive.as_ref()?.component.as_ref()?.template.0 {
        Some(TemplateSource::External { url, .. }) => Some(url),
        _ => None,
    }
}

/// That of each class of a file.
fn template_urls(content: Option<&FileContent>) -> impl Iterator<Item = Option<&str>> {
    let classes = match content {
        Some(FileContent::Module(module)) => &*module.classes,
        _ => &[],
    };
    classes.iter().map(template_url)
}

/// The files that lead to one of `targets`, with these. `edges` has the files that each file leads
/// to by itself.
fn reaching<'e>(
    targets: &FxHashSet<FileId>,
    edges: impl Iterator<Item = (FileId, &'e [FileId])>,
) -> FxHashSet<FileId> {
    let mut sources: FxHashMap<FileId, Vec<FileId>> = FxHashMap::default();
    for (file, to) in edges {
        for &to in to {
            sources.entry(to).or_default().push(file);
        }
    }
    let mut reached = targets.clone();
    let mut queue: Vec<_> = targets.iter().copied().collect();
    while let Some(file) = queue.pop() {
        for &source in sources.get(&file).into_iter().flatten() {
            if reached.insert(source) {
                queue.push(source);
            }
        }
    }
    reached
}

#[cfg(test)]
mod tests {
    use std::borrow::Cow;
    use std::collections::BTreeMap;
    use std::sync::{Arc, Mutex, PoisonError};

    use super::{Dependencies, FileChanges, Project};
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
            self.read(specifier).map(|_| specifier.to_owned())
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
        // Nothing is known of the last one yet.
        assert_eq!(project.update(&[]).affected, [c]);
        project.set_dependencies(c, uses(&[], &[c]));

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

    #[test]
    fn follows_the_source_files() {
        let files = Files::default();
        let sources = ["/a.ts", "/b.ts", "/c.ts"].map(str::to_owned);
        for path in &sources {
            files.write(path, "import '/d.ts';");
        }
        let mut project = Project::open(Box::new(files.clone()), Options::default(), &sources);
        let [a, b, c] = sources.each_ref().map(|path| project.file(path));
        let know_all = |project: &Project| {
            for &file in project.sources() {
                let records = [file].into();
                project.set_dependencies(file, Dependencies { records, ..Dependencies::default() });
            }
        };
        let follow = |project: &mut Project, paths: &[&str], sources: &[&str], all: bool| {
            let sources: Vec<String> = sources.iter().map(|path| (*path).to_owned()).collect();
            let sources = Some(&*sources);
            project.update_files(FileChanges { paths, sources, all_check_files: all }).affected
        };
        know_all(&project);
        assert_eq!(project.has_file("/d.ts"), None);
        assert_eq!(project.module(a, 0), None);
        let known = ["/a.ts", "/b.ts", "/c.ts"];
        assert_eq!(follow(&mut project, &[], &known, false), []);
        assert_eq!(follow(&mut project, &[], &known, true), [a, b, c]);
        know_all(&project);
        // Now the import of the first one leads to a file. Nobody has asked for the others.
        files.write("/d.ts", "");
        let added = ["/d.ts", "/a.ts", "/b.ts", "/c.ts"];
        let affected = follow(&mut project, &["/d.ts"], &added, false);
        let d = project.file("/d.ts");
        assert_eq!((affected, project.has_file("/d.ts")), (vec![d, a], Some(true)));
        know_all(&project);
        assert_eq!(follow(&mut project, &[], &["/a.ts", "/c.ts"], false), []);
        assert_eq!(follow(&mut project, &[], &["/c.ts", "/a.ts"], false), [c, a]);
    }

    #[test]
    fn a_file_that_was_not_read_can_come_and_go() {
        let files = Files::default();
        let sources = ["/a.ts".to_owned()];
        files.write("/a.ts", "import { b } from '/b.ts'; export { b };");
        files.write("/b.ts", "export const b = 1;");
        let mut project = Project::open(Box::new(files.clone()), Options::default(), &sources);
        let a = project.file("/a.ts");
        // This only asks the host where the file is.
        assert!(project.module(a, 0).is_some());
        files.0.lock().unwrap_or_else(PoisonError::into_inner).remove("/b.ts");
        project.update(&["/b.ts"]);
        assert_eq!(project.module(a, 0), None);
        files.write("/b.ts", "export const b = 1;");
        project.update(&["/b.ts"]);
        assert!(project.module(a, 0).is_some());
    }
}
