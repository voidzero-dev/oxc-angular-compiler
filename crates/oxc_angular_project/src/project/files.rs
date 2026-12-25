//! The table of the files.
//!
//! Owner: graph.

use std::hash::BuildHasher;
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, OnceLock, PoisonError, RwLock};

use rustc_hash::{FxBuildHasher, FxHashMap};

use super::{Dependencies, ExportMap};
use crate::ids::FileId;
use crate::record::{ClassRecord, FileContent};
use crate::slots::Slots;

/// How many parts the table of the paths has, each with a lock.
const PARTS: usize = 16;

/// A class with what other files decide; `None` if it is what its file has.
pub(super) type CompletedClass = OnceLock<Option<Box<ClassRecord>>>;

/// What is known of a file. All but the path is empty until it is asked for.
#[derive(Default)]
pub(super) struct FileSlot {
    /// The content; `None` if there is no such file.
    pub content: OnceLock<Option<FileContent>>,
    /// The files that the `modules` of the record lead to.
    pub modules: OnceLock<Box<[OnceLock<Option<FileId>>]>>,
    /// All exports by their name, with what they are.
    pub exports: OnceLock<ExportMap>,
    /// The classes that are complete only with the values of other files.
    pub completed: OnceLock<Box<[CompletedClass]>>,
    /// What the check file of this file was made from.
    pub dependencies: OnceLock<Dependencies>,
}

/// The files of a project by their id and path.
#[derive(Default)]
pub(super) struct Files {
    ids: [RwLock<FxHashMap<Arc<str>, FileId>>; PARTS],
    count: AtomicU32,
    paths: Slots<OnceLock<Arc<str>>>,
    slots: Slots<FileSlot>,
}

impl Files {
    /// The id of a path.
    pub fn id(&self, path: &str) -> FileId {
        let hash = FxBuildHasher.hash_one(path);
        // The table uses the low bits and the seven highest.
        let ids = &self.ids[(hash >> 48) as usize % PARTS];
        if let Some(&id) = ids.read().unwrap_or_else(PoisonError::into_inner).get(path) {
            return id;
        }
        let mut ids = ids.write().unwrap_or_else(PoisonError::into_inner);
        // Another thread may have added it.
        if let Some(&id) = ids.get(path) {
            return id;
        }
        let id = FileId(self.count.fetch_add(1, Ordering::Relaxed));
        let path = Arc::<str>::from(path);
        self.paths.get(id.0).get_or_init(|| Arc::clone(&path));
        ids.insert(path, id);
        id
    }

    /// The id of a path, if it has one.
    pub fn find(&self, path: &str) -> Option<FileId> {
        let hash = FxBuildHasher.hash_one(path);
        let ids = &self.ids[(hash >> 48) as usize % PARTS];
        ids.read().unwrap_or_else(PoisonError::into_inner).get(path).copied()
    }

    /// The path of a file.
    pub fn path(&self, file: FileId) -> &str {
        self.paths.get(file.0).get().expect("an id is given with its path")
    }

    pub fn slot(&self, file: FileId) -> &FileSlot {
        self.slots.get(file.0)
    }

    pub fn slot_mut(&mut self, file: FileId) -> &mut FileSlot {
        self.slots.get_mut(file.0)
    }

    /// All files.
    pub fn all(&self) -> impl Iterator<Item = FileId> + use<> {
        (0..self.count.load(Ordering::Relaxed)).map(FileId)
    }
}

#[cfg(test)]
mod tests {
    use super::Files;

    #[test]
    fn gives_a_path_one_id() {
        let files = Files::default();
        let paths: Vec<_> = (0..500).map(|index| format!("/src/{index}.ts")).collect();
        let ids = std::thread::scope(|scope| {
            let ids = || paths.iter().map(|path| files.id(path)).collect::<Vec<_>>();
            let threads = [(); 4].map(|()| scope.spawn(ids));
            threads.into_iter().map(|thread| thread.join().unwrap()).collect::<Vec<_>>()
        });
        assert!(ids.iter().all(|other| *other == ids[0]));
        assert_eq!(files.all().count(), paths.len());
        assert!(ids[0].iter().zip(&paths).all(|(&id, path)| files.path(id) == path));
    }
}
