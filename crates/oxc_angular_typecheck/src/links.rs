//! The files that a program knows by the path of a symbolic link.
//!
//! A file can be in a program under several names, if a link leads to it or to one of its
//! directories. Who tells of changes only knows one of them, which is mostly the real path.

use std::collections::BTreeMap;
use std::path::Path;

use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use tsrs_vfs::FS;

use crate::library::LibraryFs;
use crate::overlay::split;
use crate::session::on_workers;

/// The names of files that are not their real paths.
#[derive(Default)]
pub(crate) struct Links {
    /// All names that were looked at.
    known: FxHashSet<String>,
    /// The other names of a file by its real path.
    names: BTreeMap<String, Vec<String>>,
    /// Whether a link or a directory was not there any more, or led nowhere. Nobody knows then what it
    /// led to.
    has_lost: bool,
}

/// What is known of a directory.
struct Directory {
    real_path: String,
    exists: bool,
}

impl Links {
    /// Looks at the names that are new.
    pub fn learn<'n>(&mut self, names: impl Iterator<Item = &'n str>, fs: &LibraryFs) {
        let is_new = |name: &&str| !self.known.contains(*name) && !name.starts_with("bundled:");
        let names: Vec<&str> = names.filter(is_new).collect();
        if names.is_empty() {
            return;
        }
        let directories: FxHashSet<&str> =
            names.iter().filter_map(|name| Some(split(name)?.0)).collect();
        let directory = |path: &'n str| {
            let real_path = fs.realpath(path);
            let exists = real_path != path || fs.directory_exists(path);
            (path, Directory { real_path, exists })
        };
        let (directories, own) = on_workers(|| {
            let directories: Vec<_> = directories.into_par_iter().map(directory).collect();
            // Most files are no links, and it is less work to see that than to find the real path.
            let is_link = |name: &&str| Path::new(name).is_symlink();
            let own: Vec<&str> = names.par_iter().copied().filter(is_link).collect();
            (directories, own)
        });
        self.has_lost |= directories.iter().any(|(_, directory)| !directory.exists);
        let directories: FxHashMap<&str, Directory> = directories.into_iter().collect();
        let own: FxHashSet<&str> = own.into_iter().collect();
        for name in names {
            let Some((directory, base)) = split(name) else { continue };
            let real_path = if own.contains(name) {
                let real_path = fs.realpath(name);
                // It can lead to a file later.
                if real_path == name {
                    self.has_lost = true;
                    continue;
                }
                real_path
            } else {
                let real_directory = directories[directory].real_path.trim_end_matches('/');
                if real_directory == directory.trim_end_matches('/') {
                    self.known.insert(name.to_string());
                    continue;
                }
                format!("{real_directory}/{base}")
            };
            self.known.insert(name.to_string());
            self.names.entry(real_path).or_default().push(name.to_string());
        }
    }

    /// Has a name looked at again, which can be another link now.
    pub fn forget(&mut self, name: &str) {
        if self.known.remove(name) {
            self.names.retain(|_, names| {
                names.retain(|known| known != name);
                !names.is_empty()
            });
        }
    }

    /// The other names of a file, by its real path.
    pub fn names_of(&self, real_path: &str) -> &[String] {
        self.names.get(real_path).map_or(&[], Vec::as_slice)
    }

    /// The other names of the files in a directory, by its real path.
    pub fn names_in(&self, real_path: &str) -> impl Iterator<Item = &String> {
        let below = format!("{}/", real_path.trim_end_matches('/'));
        let files = self.names.range(below.clone()..);
        files.take_while(move |(path, _)| path.starts_with(&below)).flat_map(|(_, names)| names)
    }

    /// Whether a file can be known by another name than its real path.
    pub fn is_empty(&self) -> bool {
        self.names.is_empty() && !self.has_lost
    }
}
