//! A recording of the oracle, `tools/oracle/main.cjs`, and the files that it was made from.

use std::borrow::Cow;
use std::fs;
use std::path::Path;

use oxc_angular_project::host::{Host, typescript_path};
use rustc_hash::{FxHashMap, FxHashSet};
use serde_json::{Map, Value};

/// A recording: an object of the parts that `tools/oracle/main.cjs` writes.
pub struct Golden {
    /// The directory that the names of the files are relative to, with a `/` at its end.
    pub root: String,
    parts: Value,
}

impl Golden {
    /// Reads a recording of a project in `root`.
    pub fn read(file: &Path, root: &Path) -> Self {
        let text = fs::read_to_string(file)
            .unwrap_or_else(|error| panic!("cannot read {}: {error}", file.display()));
        let parts = serde_json::from_str(&text).expect("the oracle writes JSON");
        let root = root.canonicalize().expect("the project is there");
        let root = root.to_str().expect("the path is valid UTF-8");
        Self { root: format!("{}/", typescript_path(root)), parts }
    }

    /// A part whose entries have a name: a file or class.
    pub fn part(&self, name: &str) -> &Map<String, Value> {
        self.parts[name].as_object().unwrap_or_else(|| panic!("there is no part `{name}`"))
    }

    /// A part that is a list.
    pub fn list(&self, name: &str) -> &[Value] {
        self.parts[name].as_array().unwrap_or_else(|| panic!("there is no list `{name}`"))
    }

    /// The path of a file by its name in the recording.
    pub fn path(&self, name: &str) -> String {
        format!("{}{name}", self.root)
    }

    /// The source files of the project in the order of the program, by their name in the recording.
    pub fn sources(&self) -> impl Iterator<Item = &str> {
        self.list("sources").iter().filter_map(Value::as_str)
    }

    /// The host that resolves modules as TypeScript did when the recording was made.
    pub fn host(&self) -> GoldenHost {
        let mut modules = FxHashMap::default();
        let mut packages = FxHashMap::default();
        let sources: FxHashSet<&str> = self.sources().collect();
        let is_script =
            |file: &str| Path::new(file).extension().is_some_and(|it| it == "js" || it == "mjs");
        for (file, entry) in self.part("files") {
            for (specifier, target) in entry["imports"].as_object().into_iter().flatten() {
                // TypeScript finds a JavaScript file that is not in the program.
                let target = target.as_str();
                if let Some(target) = target.filter(|it| !is_script(it) || sources.contains(it)) {
                    modules.insert((self.path(file), specifier.clone()), self.path(target));
                    if !specifier.starts_with('.') {
                        packages.insert(specifier.clone(), self.path(target));
                    }
                }
            }
        }
        GoldenHost { modules, packages }
    }
}

/// Reads files from the disk, and resolves modules by a recording.
pub struct GoldenHost {
    modules: FxHashMap<(String, String), String>,
    /// The absolute specifiers. A class can be known by one that its own file does not import.
    packages: FxHashMap<String, String>,
}

impl Host for GoldenHost {
    fn read(&self, path: &str) -> Option<Cow<'_, str>> {
        fs::read_to_string(path).ok().map(Cow::Owned)
    }

    fn resolve_module(&self, specifier: &str, from: &str) -> Option<String> {
        // The records that are made from a recording import some files by their path.
        if Path::new(specifier).is_absolute() {
            return Some(specifier.to_owned());
        }
        let known = self.modules.get(&(from.to_owned(), specifier.to_owned()));
        known.or_else(|| self.packages.get(specifier)).cloned()
    }
}
