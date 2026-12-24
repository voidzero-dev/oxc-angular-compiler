//! Compares what this crate knows of a project with a recording of the oracle.
//!
//! Each function compares one part and returns the differences, so that a test fails for one reason
//! and names it. All start from the entries of the recording; that this crate knows of nothing more
//! is checked for the classes with metadata.

use std::collections::BTreeMap;

use oxc_angular_project::ids::{ClassId, FileId};
use oxc_angular_project::project::Project;
use oxc_angular_project::record::ClassRecord;
use serde_json::{Map, Value};

use super::describe::{Describer, compact};
use super::golden::Golden;

/// The files whose classes are compared.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Files {
    /// Those that `sources` reads.
    Sources,
    /// Those that `typings` reads.
    Declarations,
}

impl Files {
    fn has(self, key: &str) -> bool {
        let file = key.split_once('#').map_or(key, |(file, _)| file);
        file.ends_with(".d.ts") == (self == Self::Declarations)
    }
}

/// The fields of a directive that name classes, for which its lists are followed.
const DIRECTIVE_LISTS: [&str; 6] = [
    "baseClass",
    "imports",
    "deferredImports",
    "deferredImportsByBlock",
    "hostDirectives",
    "isPoisoned",
];
/// Those of an NgModule.
const NG_MODULE_LISTS: [&str; 4] = ["declarations", "imports", "exports", "isPoisoned"];

/// What is compared, and how many entries were.
#[derive(Default)]
pub struct Comparison {
    /// The entries of the recording.
    pub entries: usize,
    /// Those that are different, with both sides.
    pub differences: Vec<String>,
}

impl Comparison {
    fn add(&mut self, key: &str, expected: Option<&Value>, actual: Option<&Value>) {
        self.entries += 1;
        if expected == actual {
            return;
        }
        let mut difference = key.to_owned();
        match (expected, actual) {
            // Only the fields that are different.
            (Some(Value::Object(expected)), Some(Value::Object(actual))) => {
                let mut names: Vec<_> = expected.keys().chain(actual.keys()).collect();
                names.sort_unstable();
                names.dedup();
                for name in names {
                    let (expected, actual) = (expected.get(name), actual.get(name));
                    if expected != actual {
                        difference += &sides(&format!("  {name}: "), expected, actual);
                    }
                }
            }
            (expected, actual) => difference += &sides("  ", expected, actual),
        }
        self.differences.push(difference);
    }
}

fn sides(name: &str, expected: Option<&Value>, actual: Option<&Value>) -> String {
    let text = |value: Option<&Value>| value.map_or_else(|| "nothing".into(), Value::to_string);
    format!("\n{name}{}\n    is not {}", text(actual), text(expected))
}

fn without(value: Option<&Value>, fields: &[&str]) -> Option<Value> {
    let mut value = value.cloned()?;
    if let Some(entries) = value.as_object_mut() {
        entries.retain(|name, _| !fields.contains(&name.as_str()));
    }
    Some(value)
}

fn only(value: Option<&Value>, fields: &[&str]) -> Option<Value> {
    let entries = value?.as_object()?.iter();
    let entries = entries.filter(|(name, _)| fields.contains(&name.as_str()));
    Some(entries.map(|(name, value)| (name.clone(), value.clone())).collect::<Map<_, _>>().into())
}

/// Removes the fields of some names, at any depth.
fn strip(mut value: Value, fields: &[&str]) -> Value {
    match &mut value {
        Value::Object(entries) => {
            entries.retain(|name, _| !fields.contains(&name.as_str()));
            for value in entries.values_mut() {
                *value = strip(value.take(), fields);
            }
        }
        Value::Array(values) => {
            for value in values {
                *value = strip(value.take(), fields);
            }
        }
        _ => {}
    }
    value
}

/// The describer of a project with its recording.
pub struct Comparer<'r> {
    /// The recording.
    pub golden: &'r Golden,
    /// What this crate knows.
    pub describer: Describer<'r>,
    /// The project.
    pub project: &'r Project,
    /// Whether the records are made from the recording. They have no types of transforms then.
    pub is_from_recording: bool,
}

impl Comparer<'_> {
    fn file(&self, name: &str) -> FileId {
        self.project.file(&self.golden.path(name))
    }

    /// Compares a part of the entry of each class in some files.
    fn classes(
        &self,
        files: impl Fn(&str) -> bool,
        expected: impl Fn(&Value) -> Option<Value>,
        actual: impl Fn(ClassId) -> Option<Value>,
    ) -> Comparison {
        let mut comparison = Comparison::default();
        for (key, entry) in self.golden.part("classes").iter().filter(|(key, _)| files(key)) {
            let expected = expected(entry);
            let actual = self.describer.class(key).and_then(&actual);
            if expected.is_some() || actual.is_some() {
                comparison.add(key, expected.as_ref(), actual.as_ref());
            }
        }
        comparison
    }

    /// Where the classes are, and their type parameters.
    pub fn declarations(&self, files: Files) -> Comparison {
        let fields = ["pos", "span", "name", "typeParameters"];
        self.classes(
            |key| files.has(key),
            |entry| only(Some(entry), &fields),
            |class| Some(self.describer.declaration(class)),
        )
    }

    /// The directives and components, but for the classes that they name.
    pub fn directives(&self, files: Files) -> Comparison {
        self.classes(
            |key| files.has(key),
            |entry| without(entry.get("directive"), &DIRECTIVE_LISTS),
            |class| without(self.describer.directive(class).as_ref(), &DIRECTIVE_LISTS),
        )
    }

    /// The pipes.
    pub fn pipes(&self, files: Files) -> Comparison {
        self.classes(
            |key| files.has(key),
            |entry| entry.get("pipe").cloned(),
            |class| self.describer.pipe(class),
        )
    }

    /// The NgModules, but for the classes that they name.
    pub fn ng_modules(&self, files: Files) -> Comparison {
        self.classes(
            |key| files.has(key),
            |entry| without(entry.get("ngModule"), &NG_MODULE_LISTS),
            |class| without(self.describer.ng_module(class).as_ref(), &NG_MODULE_LISTS),
        )
    }

    /// What the records themselves have, if they were made from the recording: all of the metadata but
    /// the names of other classes and the types of transforms. This is a test of the tests.
    pub fn records(&self) -> Comparison {
        let parts = |entry: &Value| {
            let mut entry = entry.clone();
            for (part, lists) in
                [("directive", &DIRECTIVE_LISTS[..]), ("ngModule", &NG_MODULE_LISTS[..])]
            {
                if let Some(part) = entry.get_mut(part) {
                    *part = without(Some(part), lists).unwrap_or_default();
                }
            }
            let parts = ["pos", "span", "name", "typeParameters", "directive", "pipe", "ngModule"];
            only(Some(&strip(entry, &["references", "transform"])), &parts)
        };
        self.classes(
            |_| true,
            parts,
            |class| {
                let mut entry = self.describer.declaration(class);
                let described = [
                    ("directive", self.describer.directive(class)),
                    ("pipe", self.describer.pipe(class)),
                    ("ngModule", self.describer.ng_module(class)),
                ];
                for (name, part) in described {
                    if let Some(part) = part {
                        entry[name] = part;
                    }
                }
                parts(&entry)
            },
        )
    }

    /// The source files' classes that have metadata here and not in the recording.
    pub fn no_other_classes(&self) -> Comparison {
        let mut comparison = Comparison::default();
        for &class in self.describer.reachable() {
            let key = self.describer.key(class);
            let is_known = self.golden.part("classes").contains_key(&key);
            comparison.add(&key, Some(&true.into()), Some(&is_known.into()));
        }
        comparison
    }

    /// The exports of the files, without those that lead nowhere.
    pub fn exports(&self) -> Comparison {
        let mut comparison = Comparison::default();
        for (name, entry) in self.golden.part("files") {
            let expected = entry.get("exports").cloned().map(compact);
            let actual = self.describer.file(self.file(name));
            comparison.add(name, expected.as_ref(), actual.get("exports"));
        }
        comparison
    }

    /// The classes that directives and NgModules name.
    pub fn lists(&self) -> Comparison {
        let mut comparison = self.classes(
            |_| true,
            |entry| only(entry.get("directive"), &DIRECTIVE_LISTS),
            |class| only(self.describer.directive(class).as_ref(), &DIRECTIVE_LISTS),
        );
        let ng_modules = self.classes(
            |_| true,
            |entry| only(entry.get("ngModule"), &NG_MODULE_LISTS),
            |class| only(self.describer.ng_module(class).as_ref(), &NG_MODULE_LISTS),
        );
        comparison.entries += ng_modules.entries;
        comparison.differences.extend(ng_modules.differences);
        comparison
    }

    /// The directives with what they inherit. The recording has the fields that this changes.
    pub fn flattened(&self) -> Comparison {
        let fields = if self.is_from_recording { &["transform"][..] } else { &[] };
        self.classes(
            |_| true,
            |entry| {
                let mut directive = entry.get("directive")?.clone();
                let changed = entry.get("flattened").and_then(Value::as_object);
                if let (Some(directive), Some(changed)) = (directive.as_object_mut(), changed) {
                    directive.extend(changed.clone());
                }
                Some(strip(compact(directive), fields))
            },
            |class| Some(strip(self.describer.flattened(class)?, fields)),
        )
    }

    /// The host directives that apply to each directive.
    pub fn host_directives(&self) -> Comparison {
        self.classes(
            |_| true,
            |entry| entry.get("resolvedHostDirectives").cloned(),
            |class| self.describer.resolved_host_directives(class),
        )
    }

    /// The scopes of the NgModules.
    pub fn ng_module_scopes(&self) -> Comparison {
        self.classes(
            |_| true,
            |entry| entry.get("scope").cloned(),
            |class| self.describer.ng_module_scope(class),
        )
    }

    /// The scopes that the components are checked in.
    pub fn component_scopes(&self) -> Comparison {
        let mut comparison = Comparison::default();
        for (key, expected) in self.golden.part("scopes") {
            let actual = self.describer.class(key).map(|c| self.describer.component_scope(c));
            comparison.add(key, Some(expected), actual.as_ref());
        }
        comparison
    }

    /// How the check files refer to classes.
    pub fn references(&self) -> Comparison {
        let mut comparison = Comparison::default();
        for (name, expected) in self.golden.part("references") {
            let actual = self.describer.references(self.file(name)).into();
            comparison.add(name, Some(expected), Some(&actual));
        }
        comparison
    }

    /// The errors in the lists of the decorators, by their file.
    pub fn diagnostics(&self) -> Comparison {
        /// `COMPONENT_NOT_STANDALONE` up to the last code of host directives, and those of NgModules
        /// from `NGMODULE_INVALID_DECLARATION` on. A list that is no list of classes is
        /// `VALUE_HAS_WRONG_TYPE`, which `oxc_angular_compiler` has for other values too, so it is
        /// not compared.
        const CODES: [std::ops::RangeInclusive<i64>; 3] =
            [-992_026..=-992_010, CANNOT_IMPORT..=CANNOT_IMPORT, -996_999..=-996_001];
        /// `IMPORT_GENERATION_FAILURE`: the last error of a component. Only the recording says which
        /// components have it, because it depends on what the template uses.
        const CANNOT_IMPORT: i64 = -993_004;
        let is_compared = |diagnostic: &&Value| {
            let code = diagnostic["code"].as_i64().unwrap_or_default();
            CODES.iter().any(|codes| codes.contains(&code))
        };
        // A class of a cycle of NgModules has an error that is in the file of another one.
        let mut by_file: BTreeMap<String, Vec<Value>> = BTreeMap::new();
        for name in self.golden.sources() {
            let cannot_import = |class: &ClassRecord| {
                self.golden.list("structuralDiagnostics").iter().any(|diagnostic| {
                    diagnostic["code"] == CANNOT_IMPORT
                        && diagnostic["file"] == name
                        && diagnostic["start"] == class.place.0.name.start
                })
            };
            let actual = self.describer.diagnostics(self.file(name), &cannot_import);
            for diagnostic in actual.iter().filter(is_compared) {
                let file = diagnostic["file"].as_str().unwrap_or_default().to_owned();
                by_file.entry(file).or_default().push(diagnostic.clone());
            }
        }
        let mut comparison = Comparison::default();
        for name in self.golden.sources() {
            let recorded = self.golden.list("structuralDiagnostics").iter();
            let recorded = recorded.filter(|diagnostic| diagnostic["file"] == name);
            let expected: Value = recorded.filter(is_compared).cloned().collect();
            let actual = Value::from(by_file.remove(name).unwrap_or_default());
            comparison.add(name, Some(&expected), Some(&actual));
        }
        comparison
    }
}
