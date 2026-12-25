//! An updated project is the same as a new one of the same files, and the files that an update does
//! not name need no new check file.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::{Arc, PoisonError, RwLock};

use oxc_angular_project::host::Host;
use oxc_angular_project::ids::FileId;
use oxc_angular_project::options::Options;
use oxc_angular_project::project::{Dependencies, Project};
use oxc_angular_project::registry::Registry;
use oxc_angular_project::scope::TypeCheckScopes;
use oxc_str::CompactStr;
use serde_json::{Value, json};

use crate::random::RandomProject;
use crate::support::describe::Describer;

const ROOT: &str = "/project/";

/// Files in memory, with the modules of a [`RandomProject`].
#[derive(Clone, Default)]
pub struct Memory(Arc<RwLock<BTreeMap<String, String>>>);

impl Memory {
    pub fn set(&self, texts: &BTreeMap<String, String>) {
        texts.clone_into(&mut self.0.write().unwrap_or_else(PoisonError::into_inner));
    }
}

impl Host for Memory {
    fn read(&self, path: &str) -> Option<Cow<'_, str>> {
        let texts = self.0.read().unwrap_or_else(PoisonError::into_inner);
        texts.get(path.strip_prefix(ROOT)?).cloned().map(Cow::Owned)
    }

    fn resolve_module(&self, specifier: &str, from: &str) -> Option<String> {
        let texts = self.0.read().unwrap_or_else(PoisonError::into_inner);
        let names = if specifier == "@angular/core" {
            vec!["node_modules/@angular/core/types/core.d.ts".into()]
        } else if let Some(name) = specifier.strip_prefix("./") {
            let directory = from.strip_prefix(ROOT)?.rsplit_once('/')?.0;
            vec![format!("{directory}/{name}.ts"), format!("{directory}/{name}.d.ts")]
        } else if let Some(name) = specifier.strip_prefix("../") {
            let directory = from.strip_prefix(ROOT)?.rsplitn(3, '/').nth(2)?;
            vec![format!("{directory}/{name}.d.ts")]
        } else {
            vec![format!("node_modules/{specifier}/index.d.ts")]
        };
        let name = names.into_iter().find(|name| texts.contains_key(name))?;
        Some(format!("{ROOT}{name}"))
    }
}

/// What a project says, all of it and what the check file of each source file is made from.
struct Known {
    all: Value,
    files: BTreeMap<String, Value>,
}

/// Describes a project, and sets the dependencies of the files that need a check file.
fn known(project: &Project, affected: &[FileId]) -> Known {
    let registry = Registry::new(project);
    let describer = Describer::new(&registry, ROOT);
    let scopes = TypeCheckScopes::new(&registry);
    let mut files = BTreeMap::new();
    for &file in project.sources() {
        let mut dependencies = Dependencies::default();
        let mut records = BTreeSet::from([file]);
        let mut templates = BTreeSet::new();
        let mut classes = Vec::new();
        for class in project.classes(file) {
            if registry.own_directive(class).is_none() {
                continue;
            }
            let scope = scopes.of(class);
            records.extend(&scope.files);
            templates.extend(project.template_file(class));
            let directives = scope.directives.iter().map(|directive| {
                let mut directive = describer.flattened(directive.reference.class);
                // A check file has nothing of where another class is in its file, or of the scope of
                // another component.
                if let Some(Value::Object(fields)) = &mut directive {
                    fields.retain(|name, _| {
                        name != "decorator" && name != "rawImports" && name != "imports"
                    });
                    // The describer has them by the module that leads to the directive first in the
                    // whole project. That of this scope is in `scope`.
                    let hosts = fields.get_mut("hostDirectives").and_then(Value::as_array_mut);
                    for host in hosts.into_iter().flatten() {
                        let class = host["directive"].as_str().unwrap_or_default();
                        host["directive"] = class.split(' ').next().into();
                    }
                }
                directive
            });
            classes.push(json!({
                "class": describer.key(class),
                "scope": describer.component_scope(class),
                "own": describer.flattened(class),
                "ngContent": project.ng_content_selectors(class).map(|selectors| {
                    selectors.iter().map(CompactStr::as_str).collect::<Vec<_>>()
                }),
                "directives": directives.collect::<Vec<_>>(),
            }));
        }
        dependencies.records = records.into_iter().collect();
        dependencies.templates = templates.into_iter().collect();
        if affected.contains(&file) {
            project.set_dependencies(file, dependencies);
        }
        let value = json!({"classes": classes, "references": describer.references(file)});
        files.insert(project.path(file).to_owned(), value);
    }
    Known { all: describer.all(), files }
}

/// The places where two values are different.
fn differences(place: &str, actual: &Value, expected: &Value, found: &mut Vec<String>) {
    match (actual, expected) {
        (Value::Object(actual), Value::Object(expected)) => {
            let names: BTreeSet<_> = actual.keys().chain(expected.keys()).collect();
            for name in names {
                let [actual, expected] =
                    [actual, expected].map(|entries| entries.get(name).unwrap_or(&Value::Null));
                differences(&format!("{place}/{name}"), actual, expected, found);
            }
        }
        (Value::Array(actual), Value::Array(expected)) if actual.len() == expected.len() => {
            for (number, (actual, expected)) in actual.iter().zip(expected).enumerate() {
                differences(&format!("{place}/{number}"), actual, expected, found);
            }
        }
        _ if actual == expected => {}
        _ => found.push(format!("{place}\n    {actual}\n    is not {expected}")),
    }
}

fn check(what: &str, actual: &Value, expected: &Value) {
    if actual == expected {
        return;
    }
    let mut found = Vec::new();
    differences("", actual, expected, &mut found);
    found.truncate(4);
    panic!("{what}:\n{}", found.join("\n"));
}

/// Edits a random project some times.
fn edit(seed: u64, count: usize, edits: usize) {
    let mut random = RandomProject::new(seed, count, true);
    let host = Memory::default();
    let open = |random: &RandomProject| {
        let host = Memory::default();
        host.set(random.texts());
        let sources: Vec<_> = random.sources().map(|name| format!("{ROOT}{name}")).collect();
        Project::open(Box::new(host), Options::default(), &sources)
    };
    host.set(random.texts());
    let sources: Vec<_> = random.sources().map(|name| format!("{ROOT}{name}")).collect();
    let mut project = Project::open(Box::new(host.clone()), Options::default(), &sources);
    let mut before = known(&project, project.sources());
    for step in 0..edits {
        let what = format!("seed {seed}, step {step}");
        let changed = random.edit();
        host.set(random.texts());
        let paths: Vec<_> = changed.iter().map(|name| format!("{ROOT}{name}")).collect();
        let sources: Vec<_> = random.sources().map(|name| format!("{ROOT}{name}")).collect();
        let update = project.update(&paths.iter().map(String::as_str).collect::<Vec<_>>());
        let mut affected = update.affected;
        affected.extend(project.set_sources(&sources));
        let after = known(&project, &affected);
        let new = known(&open(&random), &[]);
        check(&format!("{what} ({changed:?}): the project"), &after.all, &new.all);
        for (path, expected) in &new.files {
            let what = format!("{what} ({changed:?}): {path}");
            check(&what, &after.files[path], expected);
            let is_affected = affected.iter().any(|&file| project.path(file) == path);
            if let Some(before) = before.files.get(path).filter(|_| !is_affected) {
                check(&format!("{what} is not affected, but"), &after.files[path], before);
            }
        }
        before = after;
    }
}

/// By which module an NgModule of a package is known decides the first component of the program that
/// uses it, which no other file refers to.
#[test]
fn finds_the_users_of_a_module_that_is_known_by_another_name() {
    let packages = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/packages");
    let mut texts = BTreeMap::new();
    for name in [
        "@angular/core/types/core.d.ts",
        "@angular/core/types/_signals-chunk.d.ts",
        "lib/dialog/index.d.ts",
        "lib/portal/index.d.ts",
    ] {
        let text = fs::read_to_string(packages.join(name)).expect("the fixture is there");
        texts.insert(format!("node_modules/{name}"), text);
    }
    let first = "import {Component} from '@angular/core';
        import {DialogModule} from 'lib/dialog';
        @Component({selector: 'app-first', imports: [], template: ''})
        export class First {}";
    let second = "import {Component} from '@angular/core';
        import {OverlayModule} from 'lib/portal';
        @Component({selector: 'app-second', imports: [OverlayModule], template: ''})
        export class Second {}";
    texts.insert("first.ts".into(), first.into());
    texts.insert("second.ts".into(), second.into());

    let host = Memory::default();
    host.set(&texts);
    let paths = ["first.ts", "second.ts"].map(|name| format!("{ROOT}{name}"));
    let mut project = Project::open(Box::new(host.clone()), Options::default(), &paths);
    let overlay = |project: &Project, affected: &[FileId]| {
        let known = known(project, affected);
        let references = known.files[&paths[1]]["references"].as_object().unwrap().clone();
        let (_, overlay) =
            references.into_iter().find(|(key, _)| key.contains("#Overlay ")).unwrap();
        format!("{}: {}", overlay["module"], overlay["name"])
    };
    let all = project.sources().to_vec();
    assert_eq!(overlay(&project, &all), "\"lib/portal\": \"Overlay\"");
    for (first, expected) in [
        (first.replace("[]", "[DialogModule]"), "\"lib/dialog\": \"ɵɵOverlay\""),
        (first.to_owned(), "\"lib/portal\": \"Overlay\""),
    ] {
        texts.insert("first.ts".into(), first);
        host.set(&texts);
        let affected = project.update(&[&paths[0]]).affected;
        assert_eq!(affected, all);
        assert_eq!(overlay(&project, &affected), expected);
    }
    // The first one uses it as before.
    texts.insert("first.ts".into(), format!("{first}\nexport class Other {{}}"));
    host.set(&texts);
    assert_eq!(project.update(&[&paths[0]]).affected, all[..1]);
}

/// The projects of some seeds. `RANDOM_PROJECTS` is how many of them there are, if it is set.
fn edit_all(part: u64) {
    let count = std::env::var("RANDOM_PROJECTS").ok().and_then(|count| count.parse().ok());
    for seed in (0..count.unwrap_or(16)).filter(|seed| seed % 4 == part) {
        edit(seed, 4 + usize::try_from(seed % 12).expect("it is small"), 12);
    }
}

#[test]
fn an_updated_project_is_like_a_new_one() {
    edit_all(0);
}

#[test]
fn an_updated_project_is_like_a_new_one_1() {
    edit_all(1);
}

#[test]
fn an_updated_project_is_like_a_new_one_2() {
    edit_all(2);
}

#[test]
fn an_updated_project_is_like_a_new_one_3() {
    edit_all(3);
}
