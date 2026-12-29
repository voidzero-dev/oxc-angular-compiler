//! Reads files again for what their records do not have.
//!
//! Owner: sources. Only errors need that. Those of a file are found one after the other, and most
//! of them are about the same few files: [`Project::keep_files`] keeps these for so long.

use std::cell::RefCell;
use std::rc::Rc;

use oxc_allocator::Allocator;
use rustc_hash::FxHashMap;
use self_cell::self_cell;

use super::ambient::ambient_block;
use super::names::Names;
use crate::ids::FileId;
use crate::parsed::ParsedFile;
use crate::project::Project;

/// What a file is parsed from, and where its tree goes.
struct Source {
    path: String,
    text: String,
    allocator: Allocator,
}

/// The names of a file or block. `None` if it cannot be parsed, or is not there any more.
type FileNames<'a> = Option<Names<'a, 'a>>;

self_cell! {
    /// A file or block that was parsed.
    struct Parsed {
        owner: Source,
        #[not_covariant]
        dependent: FileNames,
    }
}

/// The files that the errors of one file are about.
struct Kept {
    /// The project that has the files, by its address. It is borrowed for as long.
    project: usize,
    /// `None` for one that cannot be read.
    files: FxHashMap<FileId, Option<Rc<Parsed>>>,
}

thread_local! {
    /// What [`Project::keep_files`] keeps on this thread. A tree cannot be shared with others.
    static KEPT: RefCell<Option<Kept>> = const { RefCell::new(None) };
}

/// Puts back what was kept before, also after a panic.
struct Restore(Option<Kept>);

impl Drop for Restore {
    fn drop(&mut self) {
        KEPT.replace(self.0.take());
    }
}

impl Project {
    /// Does something that can find many errors on this thread, such as all of those of a file. The
    /// files that are parsed again for these are kept until it is done.
    pub fn keep_files<T>(&self, work: impl FnOnce() -> T) -> T {
        let project = self.address();
        if KEPT.with_borrow(|kept| kept.as_ref().is_some_and(|kept| kept.project == project)) {
            return work();
        }
        let _restore = Restore(KEPT.replace(Some(Kept { project, files: FxHashMap::default() })));
        work()
    }

    fn address(&self) -> usize {
        std::ptr::from_ref(self).addr()
    }
}

/// Reads a file or block again for something that its record does not have.
pub fn in_file<T>(
    project: &Project,
    file: FileId,
    read: impl for<'f, 'a> FnOnce(&Names<'f, 'a>) -> T,
) -> Option<T> {
    let address = project.address();
    let known = KEPT.with_borrow(|kept| {
        let kept = kept.as_ref().filter(|kept| kept.project == address)?;
        kept.files.get(&file).cloned()
    });
    let parsed = known.unwrap_or_else(|| {
        let parsed = parse(project, file).map(Rc::new);
        KEPT.with_borrow_mut(|kept| {
            if let Some(kept) = kept.as_mut().filter(|kept| kept.project == address) {
                kept.files.insert(file, parsed.clone());
            }
        });
        parsed
    });
    parsed?.with_dependent(|_, names| names.as_ref().map(read))
}

fn parse(project: &Project, file: FileId) -> Option<Parsed> {
    let path = project.path(file).to_owned();
    let text = project.host().read(&path)?;
    let source = Source { path, text: text.to_string(), allocator: Allocator::default() };
    Some(Parsed::new(source, |source| {
        let Source { path, text, allocator } = source;
        let parsed = &*allocator.alloc(ParsedFile::parse(path, text, allocator)?);
        Some(if let Some(place) = project.block(file) {
            Names::of_block(parsed, &ambient_block(parsed.program, place)?)
        } else {
            let record = project.record(file);
            Names::new(parsed, record.is_some_and(|record| record.is_declaration_file))
        })
    }))
}
