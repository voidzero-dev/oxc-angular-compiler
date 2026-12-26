//! The files of a project and their records.
//!
//! Owner: graph.
//!
//! # Memory and threads
//!
//! A [`Project`] owns one [`FileRecord`] for each source file, and for each declaration file that a
//! reference leads to: a few kilobytes each, without the text and the syntax tree. Everything that is
//! computed from more than one record is either cheap to compute again or in the
//! [`Registry`](crate::registry::Registry), which borrows the project and is dropped before the
//! next update. So the rule for a change is short: replace the records of the files that changed,
//! and what was derived does not exist any more. Nothing is invalidated piece by piece.
//!
//! *Reading is shared, changing is exclusive.* All queries take `&self` and return borrows of the
//! project, so no thread counts references and nothing is copied. [`Project::update`] takes
//! `&mut self`.
//!
//! *Locks.* The source files are read by one parallel loop in [`Project::open`], which writes to a
//! slot for each. After that, a query of a record is a load from a [`Slots`](crate::slots::Slots) table. The table of
//! the paths has a lock for each of its parts, which is only taken when a specifier of a file is
//! resolved for the first time.
//!
//! *Declaration files* are read when a reference first leads to them, by the thread that asks, and
//! other threads that ask for the same file wait for it. That is safe because reading a file asks for
//! nothing else ([`OnceLock::get_or_init`]). A value that can need another one of its kind must not
//! be made like that: two threads that each make one, and need that of the other, would wait for
//! ever. Such a value is computed first and then published (`publish`); if two threads compute it,
//! one of the results is dropped.
//!
//! *Threads.* The loops use the rayon pool that they are called in. The caller of a checker with a
//! pool of its own calls `pool.install(|| ..)`.

mod ambient;
mod exports;
mod files;
mod update;

use std::sync::OnceLock;

use oxc_allocator::Allocator;
use rayon::prelude::*;
use rustc_hash::FxHashMap;

use ambient::Ambient;
use files::Files;
use update::Changes;

pub(crate) use ambient::Found;
pub use exports::{ExportMap, ExportedSymbol, Symbol, SymbolKind};
pub use update::{Dependencies, FileChanges, Update};

use crate::host::Host;
use crate::ids::{ClassId, FileId};
use crate::options::Options;
use crate::record::{
    ClassRecord, FileContent, FileRecord, Name, NgContentSelectors, TemplateRecord, TemplateSource,
};
use crate::registry::declarations::Declarations;
use crate::slots::Texts;
use crate::sources::resources::resolve_resource;
use crate::sources::{complete_class, read_json, read_source, read_template};
use crate::typings::{read_block, read_typings};

/// The files of a project; see the [module's documentation](self).
pub struct Project {
    host: Box<dyn Host>,
    options: Options,
    /// The source files, in the order of the caller.
    sources: Vec<FileId>,
    /// The places of the source files in `sources`.
    source_places: FxHashMap<FileId, usize>,
    files: Files,
    /// Which NgModules declare the classes. A registry makes it, and [`Self::update`] compares it.
    declarations: OnceLock<Declarations>,
    /// The `declare module 'name'` of the files.
    ambient: OnceLock<Ambient>,
    /// The names that no record has.
    texts: Texts,
}

impl Project {
    /// A project without files.
    pub fn new(host: Box<dyn Host>, options: Options) -> Self {
        Self {
            host,
            options,
            sources: Vec::new(),
            source_places: FxHashMap::default(),
            files: Files::default(),
            declarations: OnceLock::new(),
            ambient: OnceLock::new(),
            texts: Texts::default(),
        }
    }

    /// Reads the source files of a project, in parallel.
    ///
    /// `sources` has all of them, also those that are only imported, in the order of the program:
    /// upstream visits the classes in this order, and some diagnostics depend on it. A program of
    /// TypeScript has the list.
    pub fn open(host: Box<dyn Host>, options: Options, sources: &[String]) -> Self {
        let mut project = Self::new(host, options);
        project.set_sources(sources);
        project
    }

    /// Changes which files are the source files, after files were added or removed. Reads those
    /// that were not read yet, in parallel.
    ///
    /// Returns the source files whose check file has to be made, in addition to those of
    /// [`Self::update`]: the new ones, and others with a class that an NgModule of a new one declares.
    pub fn set_sources(&mut self, sources: &[String]) -> Vec<FileId> {
        let declarations = self.declarations.take();
        self.read_sources(sources);
        let mut changes = Changes::default();
        self.compare_declarations(declarations, &mut changes);
        self.take_affected(&changes)
    }

    fn read_sources(&mut self, sources: &[String]) {
        let new = sources.iter().map(|path| self.file(path)).collect();
        let old = std::mem::replace(&mut self.sources, new);
        self.source_places = self.sources.iter().copied().zip(0..).collect();
        // Nobody keeps the check file of one that is no source any more.
        for file in old {
            if !self.source_places.contains_key(&file) {
                self.files.slot_mut(file).dependencies = OnceLock::new();
            }
        }
        let project = &*self;
        project.sources.par_iter().with_min_len(8).for_each_init(
            Allocator::default,
            |allocator, &file| {
                let slot = project.files.slot(file);
                slot.content.get_or_init(|| project.read(file, allocator));
                allocator.reset();
            },
        );
    }

    /// Adds a file with a record that is known, or replaces its record. This does not make it a
    /// source file: see [`Self::set_sources`].
    pub fn insert(&mut self, path: &str, content: FileContent) -> FileId {
        let file = self.file(path);
        *self.files.slot_mut(file) = files::FileSlot {
            content: OnceLock::from(Some(content)),
            ..files::FileSlot::default()
        };
        file
    }

    /// The options.
    pub fn options(&self) -> &Options {
        &self.options
    }

    /// The host.
    pub fn host(&self) -> &dyn Host {
        &*self.host
    }

    /// The source files.
    pub fn sources(&self) -> &[FileId] {
        &self.sources
    }

    /// The place of a file in [`Self::sources`]; the highest one for another file.
    pub(crate) fn source_place(&self, file: FileId) -> usize {
        self.source_places.get(&file).copied().unwrap_or(usize::MAX)
    }

    /// The id of a path. This does not read the file, and there may be none.
    pub fn file(&self, path: &str) -> FileId {
        self.files.id(path)
    }

    /// Whether there was a file at a path when somebody asked for what is in it. `None` if nobody
    /// has: then a change of it does not matter to the project.
    pub fn has_file(&self, path: &str) -> Option<bool> {
        self.files.slot(self.files.find(path)?).content.get().map(Option::is_some)
    }

    /// The files that somebody has asked for, whether or not there is one.
    pub fn asked_files(&self) -> impl Iterator<Item = &str> {
        let is_asked = |file: &FileId| {
            self.files.slot(*file).content.get().is_some() && self.files.place(*file).is_none()
        };
        self.files.all().filter(is_asked).map(|file| self.path(file))
    }

    /// The path of a file; for a block of a file, that of the file.
    pub fn path(&self, file: FileId) -> &str {
        self.files.path(file)
    }

    /// The record of a source file, declaration file or JSON file. `None` if there is no such file,
    /// or it is a template.
    pub fn record(&self, file: FileId) -> Option<&FileRecord> {
        match self.content(file)? {
            FileContent::Module(record) => Some(record),
            FileContent::Template(_) => None,
        }
    }

    /// The record of a template that is in a file of its own.
    pub fn template(&self, file: FileId) -> Option<&TemplateRecord> {
        match self.content(file)? {
            FileContent::Template(record) => Some(record),
            FileContent::Module(_) => None,
        }
    }

    /// A class. Its metadata is complete: what depends on the values of other files is evaluated.
    ///
    /// # Panics
    /// If the id is not that of a class. Ids are only valid until the next update.
    pub fn class(&self, class: ClassId) -> &ClassRecord {
        let record = self.incomplete_class(class);
        if !record.is_pending && !record.needs_others && record.injected.is_empty() {
            return record;
        }
        self.completed_class(class).unwrap_or(record)
    }

    /// A class that other files decide, if it is not what its file has.
    fn completed_class(&self, class: ClassId) -> Option<&ClassRecord> {
        let classes = self.record(class.file).map_or(0, |record| record.classes.len());
        let completed = &self.files.slot(class.file).completed;
        let completed =
            completed.get_or_init(|| std::iter::repeat_with(OnceLock::new).take(classes).collect());
        let completed = &completed[class.index as usize];
        publish(completed, || complete_class(self, class).map(Box::new)).as_deref()
    }

    /// A class as its file alone has it. Only what completes a class needs this.
    ///
    /// # Panics
    /// If the id is not that of a class.
    pub fn incomplete_class(&self, class: ClassId) -> &ClassRecord {
        let record = self.record(class.file).expect("a class is in a file that was read");
        &record.classes[class.index as usize]
    }

    /// The classes of a file, in the order of the text.
    ///
    /// # Panics
    /// If a file has more than 2^32 classes. The parser takes no text of that length.
    pub fn classes(&self, file: FileId) -> impl Iterator<Item = ClassId> + use<> {
        let count = self.record(file).map_or(0, |record| record.classes.len());
        (0..count).map(move |index| ClassId {
            file,
            index: u32::try_from(index).expect("fewer than 2^32 classes in a file"),
        })
    }

    /// The file that a specifier of a file leads to; `module` is its place in
    /// [`FileRecord::modules`]. It is resolved once.
    pub fn module(&self, file: FileId, module: u32) -> Option<FileId> {
        let record = self.record(file)?;
        let resolved = &self.files.slot(file).modules;
        let resolved =
            resolved.get_or_init(|| record.modules.iter().map(|_| OnceLock::new()).collect());
        let resolved = resolved.get(module as usize)?;
        *resolved.get_or_init(|| self.find_module(file, &record.modules[module as usize]))
    }

    /// The file of the template of a component, if it has one of its own.
    pub fn template_file(&self, class: ClassId) -> Option<FileId> {
        let component = self.class(class).directive.as_ref()?.component.as_ref()?;
        match &component.template.0 {
            Some(TemplateSource::External { url, .. }) => {
                Some(self.file(&self.resource(class.file, url)))
            }
            _ => None,
        }
    }

    /// The path of a template or style that a file names. If there is no such file it is where one
    /// is looked for first.
    pub(crate) fn resource(&self, file: FileId, url: &str) -> String {
        let from = self.path(file);
        self.host
            .resolve_resource(url, from)
            .unwrap_or_else(|| resolve_resource(url, from, &self.options, &*self.host))
    }

    /// The `select` of each `<ng-content>` of a component, if it is known.
    pub fn ng_content_selectors(&self, class: ClassId) -> Option<&[Name]> {
        match self.class(class).directive.as_ref()?.ng_content_selectors.as_ref()? {
            NgContentSelectors::Known(selectors) => Some(selectors),
            NgContentSelectors::InTemplateFile => {
                // A component without the file has an empty template.
                let template = self.template_file(class).and_then(|file| self.template(file));
                Some(template.map_or(&[], |template| &template.ng_content_selectors))
            }
        }
    }

    /// Keeps a text that was computed, for what borrows its texts from the project.
    pub(crate) fn keep(&self, text: &str) -> &str {
        self.texts.keep(text)
    }

    pub(crate) fn declarations_slot(&self) -> &OnceLock<Declarations> {
        &self.declarations
    }

    /// What a file is, read when it is first asked for.
    fn content(&self, file: FileId) -> Option<&FileContent> {
        let content = &self.files.slot(file).content;
        content.get_or_init(|| self.read(file, &Allocator::default())).as_ref()
    }

    fn read(&self, file: FileId, allocator: &Allocator) -> Option<FileContent> {
        let path = self.path(file);
        let options = &self.options;
        if let Some(place) = self.files.place(file) {
            // Who asks for a block depends on the file.
            self.content(self.file(path))?;
            let text = self.host.read(path)?;
            let block = read_block(path, &text, place, options, allocator)?;
            return Some(FileContent::Module(Box::new(block)));
        }
        let text = self.host.read(path)?;
        Some(match FileKind::of(path) {
            FileKind::Source => {
                FileContent::Module(Box::new(read_source(path, &text, options, allocator)))
            }
            FileKind::Typings => {
                FileContent::Module(Box::new(read_typings(path, &text, options, allocator)))
            }
            FileKind::Json => FileContent::Module(Box::new(read_json(&text, allocator))),
            FileKind::Template => FileContent::Template(read_template(&text, options, allocator)),
        })
    }
}

/// What a file is by its name.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum FileKind {
    Source,
    Typings,
    Json,
    Template,
}

impl FileKind {
    fn of(path: &str) -> Self {
        let name = path.rsplit('/').next().unwrap_or(path);
        let Some((stem, extension)) = name.rsplit_once('.') else { return Self::Template };
        match extension {
            // `a.d.ts`, and `a.d.css.ts` for `a.css`.
            "ts" | "mts" | "cts" if format!("{stem}.").contains(".d.") => Self::Typings,
            "ts" | "tsx" | "mts" | "cts" | "js" | "jsx" | "mjs" | "cjs" => Self::Source,
            "json" => Self::Json,
            _ => Self::Template,
        }
    }
}

/// The value of a slot, computed if there is none.
///
/// Unlike with [`OnceLock::get_or_init`], no thread waits for `compute`, so it can ask for the
/// values of other slots. Two threads can compute the same value; it must not depend on which.
pub(crate) fn publish<T>(slot: &OnceLock<T>, compute: impl FnOnce() -> T) -> &T {
    if let Some(value) = slot.get() {
        return value;
    }
    let value = compute();
    slot.get_or_init(move || value)
}

#[cfg(test)]
mod tests {
    use super::FileKind;

    #[test]
    fn knows_a_declaration_file_by_its_name() {
        for (path, kind) in [
            ("/a/b.ts", FileKind::Source),
            ("/a.d/b.ts", FileKind::Source),
            ("/a/b.tsx", FileKind::Source),
            ("/a/b.component.mts", FileKind::Source),
            ("/a/b.js", FileKind::Source),
            ("/a/b.d.cjs", FileKind::Source),
            ("/a/b.d.ts", FileKind::Typings),
            ("/a/b.d.cts", FileKind::Typings),
            ("/a/b.d.html.ts", FileKind::Typings),
            ("/a/b.json", FileKind::Json),
            ("/a/b.html", FileKind::Template),
            ("/a.ts/b", FileKind::Template),
        ] {
            assert_eq!(FileKind::of(path), kind, "{path}");
        }
    }
}
