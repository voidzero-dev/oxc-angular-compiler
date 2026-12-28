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
    /// The other names of a file by its real path, as `Overlay::canonical` has it: macOS writes that
    /// as the link does.
    names: BTreeMap<String, Vec<String>>,
    /// Whether a link or a directory was not there any more, or led nowhere. Nobody knows then what it
    /// led to.
    has_lost: bool,
}

/// What is known of a directory.
struct Directory {
    real_path: String,
    exists: bool,
    /// Whether its files are known by another name than their real paths. The case is none: a drive can
    /// be `c:/` for a program, and `C:/` in all real paths.
    is_link: bool,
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
        let overlay = &fs.inner.0;
        let directory = |path: &'n str| {
            let real_path = fs.realpath(path);
            let is_other = real_path != path;
            let exists = is_other || fs.directory_exists(path);
            let is_link = is_other && overlay.canonical(&real_path) != overlay.canonical(path);
            (path, Directory { real_path, exists, is_link })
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
                let Directory { real_path, is_link, .. } = &directories[directory];
                if !is_link {
                    self.known.insert(name.to_string());
                    continue;
                }
                format!("{}/{base}", real_path.trim_end_matches('/'))
            };
            self.known.insert(name.to_string());
            let real_path = overlay.make_canonical(real_path);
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

    /// The other names of a file, by its canonical real path.
    pub fn names_of(&self, real_path: &str) -> &[String] {
        self.names.get(real_path).map_or(&[], Vec::as_slice)
    }

    /// The other names of the files in a directory, by its canonical real path.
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

#[cfg(test)]
mod tests {
    use tsrs_vfs::vfstest::{MapFile, from_map, symlink};

    use super::Links;
    use crate::library::LibraryFs;
    use crate::overlay::Overlay;

    #[test]
    fn takes_a_name_in_another_case_for_no_link() {
        let files: [(&str, MapFile); 2] =
            [("C:/App/src/a.ts", "".into()), ("C:/App/link", symlink("C:/App/src"))];
        let disk = Box::leak(Box::new(from_map(files, false)));
        let fs = LibraryFs::new(&Overlay::on(disk), None);
        let mut links = Links::default();
        links.learn(["c:/App/src/a.ts", "C:/app/SRC/a.ts"].into_iter(), &fs);
        assert!(links.is_empty());
        links.learn(std::iter::once("c:/App/link/a.ts"), &fs);
        assert_eq!(links.names_of("c:/app/src/a.ts"), ["c:/App/link/a.ts"]);
    }
}
