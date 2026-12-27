//! What the TypeScript that a project has installed gives to a program.
//!
//! ngc runs with the `lib.*.d.ts` of the TypeScript next to it, and tsrs has those of TypeScript 7 in
//! itself. The types in them differ between all versions: `Uint8Array` has a type parameter since
//! 5.7, and members of the DOM come and go. So a program is given the installed ones. Three things
//! have to be the way that tsrs knows them:
//!
//! - The names. A feature moves from `esnext` to a year when it is finished, and `lib: ["esnext.array"]`
//!   means `lib.es2026.array.d.ts` for TypeScript 7. If there is no such file, the one of the same
//!   feature is meant.
//! - `es2022.sharedmemory`, which `lib.es2022.d.ts` refers to before 5.7, is not known any more.
//! - `Iterable` and three others have type parameters for what an iterator returns and is given since
//!   5.6. The checker does not take an interface with fewer for the global one.
//!
//! The version also decides on what a package offers to some versions only: its `typesVersions`, and
//! conditions such as `types@<5.7` in its `exports`. tsrs asks whether they are for 7.1. Without this,
//! `@types/node` is one that expects the libraries of 5.7. And it decides on what `null` means there.

use std::cmp::Reverse;
use std::sync::Arc;
use std::time::SystemTime;

use tsrs_core::{semver, tspath};
use tsrs_module::packagejson::{self, ExportsOrImports, JSONValue, JSONValueType};
use tsrs_tsoptions::{CompilerOptionsValue, get_lib_file_name};
use tsrs_vfs::{Entries, FS, FileInfo};

use crate::overlay::{Overlay, OverlayFs};
use crate::source_text::SourceText;

/// The major and minor version of a TypeScript.
pub(crate) type TypeScriptVersion = (u32, u32);

/// A TypeScript that is not the one of the checker.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) struct InstalledTypeScript {
    pub version: TypeScriptVersion,
    /// The version with all of its parts, for which packages can have files.
    full_version: String,
    /// The directory of its libraries, if a program is to have these.
    pub library: Option<String>,
    /// Whether imports follow the `exports` of a package. They do not with `moduleResolution: node10`,
    /// with which a package cannot import itself by its name either. The options of tsrs have no way to
    /// say the latter.
    pub knows_exports: bool,
    /// The conditions in the `exports` of a package that count for imports.
    pub conditions: Vec<String>,
}

impl InstalledTypeScript {
    /// The TypeScript that a package in `directory` would import.
    pub fn find(directory: &str, fs: &dyn FS) -> Option<Self> {
        let (package, text) = tspath::for_each_ancestor_directory(directory, |directory| {
            let package = tspath::combine_paths(directory, &["node_modules", "typescript"]);
            let text = fs.read_file(&format!("{package}/package.json"))?;
            Some((package, text))
        })?;
        let path = format!("{package}/package.json");
        let key = tspath::to_path(&path, "", fs.use_case_sensitive_file_names());
        let (manifest, _) = tsrs_tsoptions::parse_config_file_text_to_json(&path, key, &text);
        let Some(CompilerOptionsValue::String(version)) = manifest.as_object()?.get("version")
        else {
            return None;
        };
        let mut numbers = version.split('.').map(str::parse);
        let full_version = version.clone();
        let version = (numbers.next()?.ok()?, numbers.next()?.ok()?);
        // Errors name the real path, as the one that Node.js runs.
        let library = format!("{}/lib", fs.realpath(&package));
        let has_library = version < (7, 0) && fs.file_exists(&format!("{library}/lib.d.ts"));
        let library = has_library.then_some(library);
        Some(Self { version, full_version, library, knows_exports: true, conditions: Vec::new() })
    }

    /// A `package.json` as this version reads it.
    fn package_json(&self, text: String) -> String {
        let text = package_json_for(&self.full_version, text);
        if self.knows_exports { self.without_null_targets(text) } else { without_exports(text) }
    }

    /// Writes into a `package.json` what `null` means for this version.
    ///
    /// For TypeScript 5, a `null` in `exports` or `imports` is a target that is not there: the next
    /// condition or the next one of a list counts. For TypeScript 6 there is no target then, but like
    /// 5 it goes on to `@types` and the directories above. TypeScript 7 ends at a `null`. What it has
    /// for a target that is not there is an empty list.
    fn without_null_targets(&self, mut text: String) -> String {
        if !text.contains("null") {
            return text;
        }
        let (Ok(fields), Some(end)) = (packagejson::parse(&text), text.rfind('}')) else {
            return text;
        };
        let ends = self.version >= (6, 0);
        let mut written = String::new();
        for (name, targets) in [("exports", &fields.exports), ("imports", &fields.imports)] {
            // An import of the package itself ends at a `null` with TypeScript 6 too.
            let is_read = name == "exports" || !ends;
            let targets = match targets.type_() {
                JSONValueType::Object if is_read && !targets.is_conditions() => {
                    let targets = targets.as_object().iter();
                    let targets = targets.map(|(name, target)| {
                        format!("{}: {}", json_string(name), Targets::json(target, self, ends))
                    });
                    format!("{{ {} }}", targets.collect::<Vec<_>>().join(", "))
                }
                JSONValueType::Object | JSONValueType::Array if is_read => {
                    Targets::json(targets, self, ends)
                }
                _ => continue,
            };
            // Of two members with one name, the last one counts.
            written.extend([", \"", name, "\": ", &targets]);
        }
        text.insert_str(end, &written);
        text
    }
}

/// The modes of imports, as a set: only one of the conditions `import` and `require` holds.
type Modes = u8;
const IMPORT: Modes = 1;
const REQUIRE: Modes = 2;

/// The targets of an import in a `package.json`, for a TypeScript that has another idea of `null`.
struct Targets<'a> {
    conditions: &'a [String],
    /// Whether nothing counts after a `null`.
    ends: bool,
    /// The modes that did not get to a `null` yet.
    open: Modes,
}

impl Targets<'_> {
    fn json(target: &ExportsOrImports, typescript: &InstalledTypeScript, ends: bool) -> String {
        let conditions = &typescript.conditions;
        Targets { conditions, ends, open: IMPORT | REQUIRE }.visit(target, IMPORT | REQUIRE)
    }

    /// The JSON of a target that `modes` get to.
    fn visit(&mut self, target: &ExportsOrImports, modes: Modes) -> String {
        let targets: Vec<_> = match target.type_() {
            JSONValueType::String => {
                let target = json_string(target.as_string());
                return match self.open {
                    IMPORT => format!("{{ \"import\": {target} }}"),
                    REQUIRE => format!("{{ \"require\": {target} }}"),
                    0 => "[]".to_string(),
                    _ => target,
                };
            }
            JSONValueType::Array => {
                target.as_array().iter().map(|target| self.visit(target, modes)).collect()
            }
            // The targets in a list are tried one after another, like the conditions of an object.
            JSONValueType::Object => {
                let targets = target.as_object().iter();
                let targets = targets.map(|(condition, target)| {
                    let modes = modes & self.modes_of(condition);
                    format!("{{ {}: {} }}", json_string(condition), self.visit(target, modes))
                });
                targets.collect()
            }
            JSONValueType::Null if self.ends => {
                self.open &= !modes;
                Vec::new()
            }
            // Other values are wrong, so they are skipped.
            _ => Vec::new(),
        };
        format!("[{}]", targets.join(", "))
    }

    /// The modes for which a condition holds.
    fn modes_of(&self, condition: &str) -> Modes {
        match condition {
            "import" => IMPORT,
            "require" => REQUIRE,
            "default" => IMPORT | REQUIRE,
            // See `package_json_for`.
            _ if condition.starts_with("types@*") => IMPORT | REQUIRE,
            _ if self.conditions.iter().any(|it| it == condition) => IMPORT | REQUIRE,
            _ => 0,
        }
    }
}

/// The files that imports are resolved with. Each `package.json` is there as an older version of
/// TypeScript reads it.
///
/// Nobody else is to see that text: a program can import a `package.json` too.
pub(crate) struct PackageFs {
    inner: Arc<dyn FS>,
    typescript: Arc<InstalledTypeScript>,
}

impl PackageFs {
    /// Nothing if a `package.json` is what it is to the checker.
    pub fn new(inner: &Arc<dyn FS>, typescript: Option<&Arc<InstalledTypeScript>>) -> Option<Self> {
        let typescript = typescript.filter(|typescript| typescript.version < (7, 0))?;
        Some(Self { inner: Arc::clone(inner), typescript: Arc::clone(typescript) })
    }
}

/// The files of an [`Overlay`], with the libraries of another version of TypeScript as the checker
/// can read them.
pub(crate) struct LibraryFs {
    pub inner: OverlayFs,
    pub typescript: Option<Arc<InstalledTypeScript>>,
}

impl LibraryFs {
    pub fn new(overlay: &Arc<Overlay>, typescript: Option<Arc<InstalledTypeScript>>) -> Self {
        Self { inner: OverlayFs(Arc::clone(overlay)), typescript }
    }

    /// The directory of the libraries, and which one a path is.
    fn library<'a>(&'a self, path: &'a str) -> Option<(&'a str, &'a str)> {
        let directory = self.typescript.as_ref()?.library.as_deref()?;
        let name = path.strip_prefix(directory)?.strip_prefix('/')?;
        (name.starts_with("lib.") && !name.contains('/')).then_some((directory, name))
    }

    /// The name of the library that is there for one that is not.
    fn stand_in(&self, path: &str) -> Option<String> {
        let (directory, name) = self.library(path)?;
        if self.inner.file_exists(path) {
            return None;
        }
        let feature = feature_of(name)?.1;
        let entries = self.inner.get_accessible_entries(directory);
        entries
            .files
            .into_iter()
            .filter(|name| feature_of(name).is_some_and(|(_, other)| other == feature))
            // The newest one: `esnext` is after the years.
            .max_by(|a, b| feature_of(a).cmp(&feature_of(b)))
    }

    fn read_library(&self, path: &str) -> Option<String> {
        if let Some(name) = self.stand_in(path) {
            // The name can be known as another library, which must not be there twice.
            return if get_lib_file_name(&name).is_some() {
                Some(format!("/// <reference lib=\"{name}\" />\n"))
            } else {
                let (directory, _) = self.library(path)?;
                self.inner.read_file(&format!("{directory}/{name}"))
            };
        }
        let mut text = self.inner.read_file(path)?;
        const REFERENCE: &str = "<reference lib=\"";
        let mut unknown: Vec<_> = text
            .match_indices(REFERENCE)
            .filter_map(|(start, _)| {
                let name = text[start + REFERENCE.len()..].split_once('"')?.0;
                let is_unknown = get_lib_file_name(name).is_none();
                is_unknown.then(|| (start, name.to_string()))
            })
            .collect();
        unknown.sort_unstable_by_key(|(start, _)| Reverse(*start));
        for (start, name) in unknown {
            let end = start + REFERENCE.len() + name.len();
            text.replace_range(start..end, &format!("<reference path=\"lib.{name}.d.ts"));
        }
        if self.typescript.as_ref()?.version < (5, 6) {
            complete_iterables(&mut text);
        }
        Some(text)
    }

    /// The text of a file of the program for errors. A library is as it is on the disk there, with its
    /// own name.
    pub fn text_for_errors(&self, path: &str, text: &str) -> SourceText {
        let Some((directory, _)) = self.library(path) else { return SourceText::new(path, text) };
        let own_path = self.stand_in(path).map(|name| format!("{directory}/{name}"));
        let own_path = own_path.as_deref().unwrap_or(path);
        let own = self.inner.read_file(own_path);
        own.and_then(|own| SourceText::with_insertions(own_path, &own, text))
            .unwrap_or_else(|| SourceText::new(own_path, text))
    }
}

/// Gives the interfaces that something can be iterated with the type parameters that they have since
/// TypeScript 5.6, with the types that `Iterator<T>` stands for before.
fn complete_iterables(text: &mut String) {
    for (name, iterator) in [
        ("Iterable", "Iterator"),
        ("IterableIterator", "Iterator"),
        ("AsyncIterable", "AsyncIterator"),
        ("AsyncIterableIterator", "AsyncIterator"),
    ] {
        let Some(start) = text.find(&format!("interface {name}<T>")) else { continue };
        let Some(length) = text[start..].find("\n}") else { continue };
        let declaration = text[start..start + length]
            .replace(&format!(" {iterator}<T>"), &format!(" {iterator}<T, TReturn, TNext>"))
            .replace(&format!("): {name}<T>"), &format!("): {name}<T, TReturn, TNext>"))
            .replacen(
                &format!("interface {name}<T>"),
                &format!("interface {name}<T, TReturn = any, TNext = undefined>"),
                1,
            );
        text.replace_range(start..start + length, &declaration);
    }
}

/// The year of a library and its feature: `es2024` and `array` of `lib.es2024.array.d.ts`.
fn feature_of(name: &str) -> Option<(&str, &str)> {
    let name = name.strip_prefix("lib.")?.strip_suffix(".d.ts")?;
    name.split_once('.').filter(|(year, _)| year.starts_with("es"))
}

/// Writes into a `package.json` what of it is for a version of TypeScript.
fn package_json_for(version: &str, mut text: String) -> String {
    let has_versions = text.contains("\"typesVersions\"");
    let has_conditions = text.contains("\"types@");
    if !has_versions && !has_conditions {
        return text;
    }
    let Ok(version) = semver::try_parse_version(version) else {
        return text;
    };
    let is_for = |range: &str| {
        semver::try_parse_version_range(range).is_some_and(|range| range.test(&version))
    };
    if has_conditions {
        let mut parts = text.split("\"types@");
        let mut written = parts.next().unwrap_or_default().to_string();
        for (index, part) in parts.enumerate() {
            let (range, rest) = part.split_once('"').unwrap_or((part, ""));
            let range = if is_for(range) { "*" } else { "<0" };
            // Each keeps a name of its own: of two that are for the version, the first one counts.
            written.extend(["\"types@", range, &" ".repeat(index), "\"", rest]);
        }
        text = written;
    }
    if has_versions
        && let Ok(fields) = packagejson::parse(&text)
        && fields.types_versions.type_() == JSONValueType::Object
        && let Some(end) = text.rfind('}')
    {
        let mut versions = fields.types_versions.as_object().iter();
        let own = versions.find(|(range, _)| is_for(range));
        let own = own.map(|(_, paths)| format!("\"*\": {}", json_of(paths)));
        // Of two members with one name, the last one counts.
        text.insert_str(end, &format!(", \"typesVersions\": {{ {} }}", own.unwrap_or_default()));
    }
    text
}

/// Takes the `exports` out of a `package.json`.
fn without_exports(mut text: String) -> String {
    if text.contains("\"exports\"")
        && let Some(end) = text.rfind('}')
    {
        // Of two members with one name, the last one counts.
        text.insert_str(end, ", \"exports\": null");
    }
    text
}

fn json_string(text: &str) -> String {
    let mut json = String::from("\"");
    for c in text.chars() {
        match c {
            '"' | '\\' => json.extend(['\\', c]),
            c if c < ' ' => json.extend(format!("\\u{:04x}", u32::from(c)).chars()),
            c => json.push(c),
        }
    }
    json.push('"');
    json
}

/// The paths of a version as JSON, which are lists in an object. Other values mean nothing there.
fn json_of(value: &JSONValue) -> String {
    match value.type_() {
        JSONValueType::Object => {
            let members = value.as_object().iter();
            let members =
                members.map(|(name, value)| format!("{}: {}", json_string(name), json_of(value)));
            format!("{{ {} }}", members.collect::<Vec<_>>().join(", "))
        }
        JSONValueType::Array => {
            let items: Vec<_> = value.as_array().iter().map(json_of).collect();
            format!("[{}]", items.join(", "))
        }
        JSONValueType::String => json_string(value.as_string()),
        _ => "null".to_string(),
    }
}

impl FS for LibraryFs {
    fn use_case_sensitive_file_names(&self) -> bool {
        self.inner.use_case_sensitive_file_names()
    }
    fn file_exists(&self, path: &str) -> bool {
        self.inner.file_exists(path) || self.stand_in(path).is_some()
    }
    fn directory_exists(&self, path: &str) -> bool {
        self.inner.directory_exists(path)
    }
    fn get_accessible_entries(&self, path: &str) -> Entries {
        self.inner.get_accessible_entries(path)
    }
    fn stat(&self, path: &str) -> Option<FileInfo> {
        self.inner.stat(path).or_else(|| {
            let name = self.stand_in(path)?;
            self.inner.stat(&format!("{}/{name}", self.library(path)?.0))
        })
    }
    fn realpath(&self, path: &str) -> String {
        self.inner.realpath(path)
    }
    fn read_file(&self, path: &str) -> Option<String> {
        if self.library(path).is_some() {
            return self.read_library(path);
        }
        self.inner.read_file(path)
    }
    fn write_file(&self, path: &str, data: &str) -> Result<(), String> {
        self.inner.write_file(path, data)
    }
    fn append_file(&self, path: &str, data: &str) -> Result<(), String> {
        self.inner.append_file(path, data)
    }
    fn remove(&self, path: &str) -> Result<(), String> {
        self.inner.remove(path)
    }
    fn chtimes(
        &self,
        path: &str,
        accessed: SystemTime,
        modified: SystemTime,
    ) -> Result<(), String> {
        self.inner.chtimes(path, accessed, modified)
    }
}

impl FS for PackageFs {
    fn use_case_sensitive_file_names(&self) -> bool {
        self.inner.use_case_sensitive_file_names()
    }
    fn file_exists(&self, path: &str) -> bool {
        self.inner.file_exists(path)
    }
    fn directory_exists(&self, path: &str) -> bool {
        self.inner.directory_exists(path)
    }
    fn get_accessible_entries(&self, path: &str) -> Entries {
        self.inner.get_accessible_entries(path)
    }
    fn stat(&self, path: &str) -> Option<FileInfo> {
        self.inner.stat(path)
    }
    fn realpath(&self, path: &str) -> String {
        self.inner.realpath(path)
    }
    fn read_file(&self, path: &str) -> Option<String> {
        let text = self.inner.read_file(path)?;
        let is_package = path.ends_with("/package.json");
        Some(if is_package { self.typescript.package_json(text) } else { text })
    }
    fn write_file(&self, path: &str, data: &str) -> Result<(), String> {
        self.inner.write_file(path, data)
    }
    fn append_file(&self, path: &str, data: &str) -> Result<(), String> {
        self.inner.append_file(path, data)
    }
    fn remove(&self, path: &str) -> Result<(), String> {
        self.inner.remove(path)
    }
    fn chtimes(
        &self,
        path: &str,
        accessed: SystemTime,
        modified: SystemTime,
    ) -> Result<(), String> {
        self.inner.chtimes(path, accessed, modified)
    }
}

#[cfg(test)]
mod tests {
    use std::sync::Arc;

    use tsrs_vfs::FS;

    use super::{InstalledTypeScript, LibraryFs, package_json_for};
    use crate::overlay::{Overlay, OverlayFs};

    #[test]
    fn has_the_libraries_of_another_version() {
        let overlay = Overlay::in_memory();
        for (name, text) in [
            ("package.json", r#"{ "version": "5.6.3" }"#),
            ("lib/lib.d.ts", ""),
            (
                "lib/lib.es2022.d.ts",
                "/// <reference lib=\"es2021\" />\n/// <reference lib=\"es2022.sharedmemory\" />\n",
            ),
            ("lib/lib.es2024.promise.d.ts", "promise"),
            ("lib/lib.es2023.array.d.ts", "array of 2023"),
            ("lib/lib.esnext.array.d.ts", "array of esnext"),
            ("lib/lib.esnext.arrays.d.ts", "another"),
        ] {
            overlay.set(&format!("/w/node_modules/typescript/{name}"), text);
        }
        let own = OverlayFs(Arc::clone(&overlay));
        let typescript = InstalledTypeScript::find("/w/app/src", &own).unwrap();
        let library = "/w/node_modules/typescript/lib";
        assert_eq!((typescript.version, typescript.library.as_deref()), ((5, 6), Some(library)));
        assert_eq!(InstalledTypeScript::find("/other", &own), None);

        let fs = LibraryFs::new(&overlay, Some(Arc::new(typescript)));
        let read = |name: &str| fs.read_file(&format!("{library}/lib.{name}.d.ts"));
        assert_eq!(
            read("es2022").as_deref(),
            Some(
                "/// <reference lib=\"es2021\" />\n\
                 /// <reference path=\"lib.es2022.sharedmemory.d.ts\" />\n"
            )
        );
        // The file of the same feature. One that TypeScript 7 also has is not there twice.
        assert_eq!(read("es2023.array").as_deref(), Some("array of 2023"));
        assert_eq!(read("es2026.array").as_deref(), Some("array of esnext"));
        let promise = "/// <reference lib=\"lib.es2024.promise.d.ts\" />\n";
        assert_eq!(read("esnext.promise").as_deref(), Some(promise));
        assert_eq!((read("es2026.math"), read("es2026")), (None, None));
        assert!(fs.stat(&format!("{library}/lib.es2026.array.d.ts")).is_some());
        assert!(!fs.file_exists(&format!("{library}/lib.es2026.d.ts")));

        // Those of TypeScript 7 are in the checker.
        overlay.set("/w/node_modules/typescript/package.json", r#"{ "version": "7.0.2" }"#);
        assert_eq!(InstalledTypeScript::find("/w", &own).unwrap().library, None);
    }

    #[test]
    fn iterables_have_the_type_parameters_of_newer_versions() {
        let old = "interface Iterable<T> {
    [Symbol.iterator](): Iterator<T>;
}

interface IterableIterator<T> extends Iterator<T> {
    [Symbol.iterator](): IterableIterator<T>;
}

interface Array<T> {
    [Symbol.iterator](): IterableIterator<T>;
}
";
        let mut text = old.to_string();
        super::complete_iterables(&mut text);
        let new = "interface Iterable<T, TReturn = any, TNext = undefined> {
    [Symbol.iterator](): Iterator<T, TReturn, TNext>;
}

interface IterableIterator<T, TReturn = any, TNext = undefined> extends Iterator<T, TReturn, TNext> {
    [Symbol.iterator](): IterableIterator<T, TReturn, TNext>;
}

interface Array<T> {
    [Symbol.iterator](): IterableIterator<T>;
}
";
        assert_eq!(text, new);
    }

    #[test]
    fn takes_what_packages_have_for_another_version() {
        let text = r#"{ "typesVersions": { "<=5.6": { "*": ["ts5.6/*"] }, "<5.8": { "\"\\": ["b", 1] } } }"#;
        let versions = |version| {
            let text = package_json_for(version, text.to_string());
            let fields = tsrs_module::packagejson::parse(&text).unwrap();
            super::json_of(&fields.types_versions)
        };
        assert_eq!(versions("5.6.3"), r#"{ "*": { "*": ["ts5.6/*"] } }"#);
        assert_eq!(versions("5.7.0"), r#"{ "*": { "\"\\": ["b", null] } }"#);
        assert_eq!(versions("5.8.0"), "{  }");
        let text = r#"{ "exports": { "types@<5.7": "a", "types@>=5.7": "b", "types": "c" } }"#;
        assert_eq!(
            package_json_for("5.6.3", text.to_string()),
            r#"{ "exports": { "types@*": "a", "types@<0 ": "b", "types": "c" } }"#
        );
        // The first one that is for the version counts.
        let text = r#"{ "exports": { "types@>=5.0": "a", "types@>=5.6": "b" } }"#;
        let text = package_json_for("5.7.3", text.to_string());
        let exports = tsrs_module::packagejson::parse(&text).unwrap().exports;
        assert_eq!(exports.as_object().values().next().unwrap().as_string(), "a");
        for text in [r#"{ "types": "a" }"#, r#"{ "typesVersions": 1 }"#, r#""typesVersions""#] {
            assert_eq!(package_json_for("5.6.3", text.to_string()), text);
        }
    }
}
