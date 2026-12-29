//! Real-world inputs, read into memory before anything is timed.

use std::path::{Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_angular_compiler::{ResolvedResources, extract_component_resource_urls};

/// One file handed to an entry point.
pub struct Input {
    pub path: String,
    pub text: String,
    /// The external templates and styles a component file names.
    pub resources: ResolvedResources,
}

impl Input {
    pub fn new(path: impl Into<String>, text: impl Into<String>) -> Self {
        Self { path: path.into(), text: text.into(), resources: ResolvedResources::default() }
    }

    /// Bytes of source, templates and styles.
    pub fn bytes(&self) -> usize {
        self.text.len()
            + self.resources.templates.values().map(String::len).sum::<usize>()
            + self.resources.styles.values().flatten().map(String::len).sum::<usize>()
    }
}

/// Every file below `root` that `keep` takes, sorted by path. Installed
/// packages, build output and hidden directories are skipped, except below a
/// `root` that is itself in one.
pub fn walk(root: &Path, keep: &dyn Fn(&str) -> bool) -> Vec<PathBuf> {
    let mut files = Vec::new();
    let mut pending = vec![root.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let path = entry.path();
            let Some(name) = path.file_name().and_then(|name| name.to_str()) else { continue };
            let Ok(kind) = entry.file_type() else { continue };
            if kind.is_dir() {
                if !name.starts_with('.') && name != "node_modules" && name != "dist" {
                    pending.push(path);
                }
            } else if keep(name) {
                files.push(path);
            }
        }
    }
    files.sort_unstable();
    files
}

fn has_extension(name: &str, extension: &str) -> bool {
    Path::new(name).extension().is_some_and(|found| found == extension)
}

/// Like the Vite plugin, only a file that spells an Angular decorator is
/// compiled.
fn has_angular_decorator(source: &str) -> bool {
    ["@Component", "@Directive", "@NgModule", "@Injectable", "@Pipe", "@Service"]
        .iter()
        .any(|decorator| source.contains(decorator))
}

/// The TypeScript files of a project that the compiler transforms, with their
/// external templates and styles. A stylesheet that needs Sass is passed as it
/// is written.
pub fn components(root: &Path) -> Vec<Input> {
    let files = walk(root, &|name| {
        has_extension(name, "ts")
            && !name.ends_with(".d.ts")
            && !name.ends_with(".spec.ts")
            && !name.ends_with(".stories.ts")
    });
    let mut inputs = Vec::new();
    for file in files {
        let Ok(text) = std::fs::read_to_string(&file) else { continue };
        if !has_angular_decorator(&text) {
            continue;
        }
        let dir = file.parent().unwrap_or(root);
        let mut input = Input::new(file.to_string_lossy(), text);
        let allocator = Allocator::default();
        let urls = extract_component_resource_urls(&allocator, &input.path, &input.text, None);
        for url in urls.template_urls {
            if let Ok(template) = std::fs::read_to_string(dir.join(&url)) {
                input.resources.templates.insert(url, template);
            }
        }
        for url in urls.style_urls {
            let path = dir.join(&url);
            // `angular/components` names the `.css` its build makes from the `.scss`.
            let style = std::fs::read_to_string(&path)
                .or_else(|_| std::fs::read_to_string(path.with_extension("scss")));
            if let Ok(style) = style {
                input.resources.styles.insert(url, vec![style]);
            }
        }
        inputs.push(input);
    }
    inputs
}

/// The stylesheets of a project, as they are written.
pub fn styles(root: &Path) -> Vec<Input> {
    read(walk(root, &|name| has_extension(name, "css") || has_extension(name, "scss")))
}

/// The published bundles below `root` (a package manager's store or a
/// `node_modules`): every `@angular` package's `fesm2022/*.mjs`.
pub fn bundles(root: &Path) -> Vec<Input> {
    let mut files = Vec::new();
    for package in angular_packages(root) {
        files.extend(walk(&package.join("fesm2022"), &|name| has_extension(name, "mjs")));
    }
    read(files)
}

/// The published typings of the packages [`bundles`] reads.
pub fn typings(root: &Path) -> Vec<Input> {
    let mut files = Vec::new();
    for package in angular_packages(root) {
        files.extend(walk(&package.join("types"), &|name| name.ends_with(".d.ts")));
    }
    read(files)
}

fn read(files: Vec<PathBuf>) -> Vec<Input> {
    files
        .into_iter()
        .filter_map(|file| {
            let text = std::fs::read_to_string(&file).ok()?;
            Some(Input::new(file.to_string_lossy(), text))
        })
        .collect()
}

/// The directory of each `@angular/*` package below `root`, one per name and
/// version: a pnpm store holds a copy for each set of peers.
fn angular_packages(root: &Path) -> Vec<PathBuf> {
    let mut candidates = Vec::new();
    let list = |dir: &Path| {
        let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
            .into_iter()
            .flatten()
            .flatten()
            .map(|entry| entry.path())
            .collect();
        entries.sort_unstable();
        entries
    };
    candidates.extend(list(&root.join("@angular")));
    for stored in list(root) {
        let stored_name = stored.file_name().and_then(|name| name.to_str()).unwrap_or_default();
        // `@angular+core@22.3.0_<peers>` holds `node_modules/@angular/core`.
        if let Some(package) = stored_name.strip_prefix("@angular+") {
            let name = package.split('@').next().unwrap_or(package);
            candidates.push(stored.join("node_modules/@angular").join(name));
        }
    }
    let mut seen = rustc_hash::FxHashSet::default();
    candidates.retain(|package| {
        let Ok(manifest) = std::fs::read_to_string(package.join("package.json")) else {
            return false;
        };
        let version = manifest
            .split_once("\"version\":")
            .and_then(|(_, rest)| rest.split('"').nth(1))
            .unwrap_or_default()
            .to_string();
        seen.insert((package.file_name().map(std::ffi::OsStr::to_os_string), version))
    });
    candidates
}
