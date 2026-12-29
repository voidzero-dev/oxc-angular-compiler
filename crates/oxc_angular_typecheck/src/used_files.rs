//! The files that a result depends on, for one who watches them.

use std::sync::Arc;

use rustc_hash::{FxHashMap, FxHashSet};
use tsrs_core::tspath;
use tsrs_vfs::FS;

use crate::overlay::{Overlay, OverlayFs};

const PACKAGES: &str = "/node_modules/";

/// Files by the names that diagnostics have for them, each once.
///
/// Those in `node_modules` are left out, but for those of a package that a link leads to, as in a
/// workspace. These have their real path, which is where someone edits them.
pub struct UsedFiles {
    fs: OverlayFs,
    /// The directory of the tsconfig, or the package that it is in.
    directory: String,
    names: Vec<String>,
    /// The names as [`Overlay::canonical`] has them.
    known: FxHashSet<String>,
    /// The real path of each package in `node_modules`, if it is not in one too.
    packages: FxHashMap<String, Option<String>>,
}

impl UsedFiles {
    /// `project` is the path of the tsconfig.
    pub fn new(overlay: &Arc<Overlay>, project: &str) -> Self {
        let mut directory = tspath::get_directory_path(project);
        if let Some(start) = directory.rfind(PACKAGES) {
            directory.truncate(package_end(&directory, start + PACKAGES.len()));
        }
        Self {
            fs: OverlayFs(Arc::clone(overlay)),
            directory,
            names: Vec::new(),
            known: FxHashSet::default(),
            packages: FxHashMap::default(),
        }
    }

    /// Adds a file that is there. Returns whether it is one that is not left out.
    pub fn add(&mut self, name: &str) -> bool {
        let real_path = match self.package_start(name) {
            Some(start) => {
                let (package, rest) = name.split_at(package_end(name, start));
                if !self.packages.contains_key(package) {
                    let real_path = self.fs.realpath(package);
                    let real_path =
                        Some(real_path).filter(|path| self.package_start(path).is_none());
                    self.packages.insert(package.to_string(), real_path);
                }
                let Some(package) = &self.packages[package] else { return false };
                format!("{package}{rest}")
            }
            None => name.to_string(),
        };
        if self.known.insert(self.fs.0.canonical(&real_path).into_owned()) {
            self.names.push(real_path);
        }
        true
    }

    /// Adds the `package.json` of a directory.
    pub fn add_package(&mut self, directory: &str) {
        self.add(&tspath::combine_paths(directory, &["package.json"]));
    }

    /// Where the name of the package starts that a file is in, if it is in one of those that the
    /// project uses.
    fn package_start(&self, path: &str) -> Option<usize> {
        let start = path.rfind(PACKAGES)?;
        let is_of_project =
            start + 1 < self.directory.len() && self.fs.0.is_in(path, &self.directory);
        (!is_of_project).then_some(start + PACKAGES.len())
    }

    pub fn into_names(self) -> Vec<String> {
        self.names
    }
}

/// Where the name of a package ends that starts at `start`: `@scope/name` or `name`.
fn package_end(path: &str, start: usize) -> usize {
    let slashes = usize::from(path[start..].starts_with('@'));
    let end = path[start..].match_indices('/').nth(slashes);
    end.map_or(path.len(), |(end, _)| start + end)
}
