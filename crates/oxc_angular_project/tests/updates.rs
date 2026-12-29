//! An updated project is the same as a new one of the same files, and the files that an update does
//! not name need no new check file.

use std::borrow::Cow;
use std::collections::{BTreeMap, BTreeSet};
use std::fs;
use std::path::Path;
use std::sync::{Arc, PoisonError, RwLock};

use oxc_angular_project::host::{GlobalDeclaration, GlobalName, Host};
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
            [".ts", ".d.ts", ""].map(|end| format!("{directory}/{name}{end}")).to_vec()
        } else if let Some(name) = specifier.strip_prefix("../") {
            let directory = from.strip_prefix(ROOT)?.rsplitn(3, '/').nth(2)?;
            vec![format!("{directory}/{name}.d.ts")]
        } else {
            vec![format!("node_modules/{specifier}/index.d.ts")]
        };
        let name = names.into_iter().find(|name| texts.contains_key(name))?;
        Some(format!("{ROOT}{name}"))
    }

    fn global_name(&self, name: &str) -> GlobalName {
        let declaration = match name {
            "Infinity" => GlobalDeclaration::Library,
            _ => GlobalDeclaration::Unknown,
        };
        GlobalName { declaration, namespaces: Vec::new() }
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

/// Edits a file that only has a value, for each way in which the decorator of another file can take
/// it. That file has to be checked again, and what uses the class of it.
#[test]
fn a_file_depends_on_the_values_of_others() {
    // The value before and after, and the selector that has it.
    let cases = [
        ("a constant", "export const X = 'a';", "export const X = 'b';", "X"),
        (
            "a chain",
            "const y = 'a'; export const X = y;",
            "const y = 'b'; export const X = y;",
            "X",
        ),
        ("`export *`", "export const X = 'a';", "export const X = 'b';", "middle.X"),
        ("`export * as`", "export const X = 'a';", "export const X = 'b';", "middle.values.X"),
        ("a renamed export", "export const Y = 'a';", "export const Y = 'b';", "middle.Renamed"),
        (
            "a member of an enum",
            "export enum E { A = 'a' }",
            "export enum E { A = 'b' }",
            "`${E.A}`",
        ),
        ("an object", "export const O = { x: 'a' };", "export const O = { x: 'b' };", "O.x"),
        (
            "a spread",
            "export const O = { ...{ x: 'a' } };",
            "export const O = { ...{ x: 'b' } };",
            "{ ...O }.x",
        ),
        ("a list", "export const L = ['a'];", "export const L = ['b'];", "[...L][0]"),
        ("a length", "export const L = ['a'];", "export const L = ['a', 'b'];", "`x-${L.length}`"),
        (
            "a pattern",
            "export const { x: X } = { x: 'a' };",
            "export const { x: X } = { x: 'b' };",
            "X",
        ),
        (
            "a static property",
            "export class K { static x = 'a'; }",
            "export class K { static x = 'b'; }",
            "K.x",
        ),
        (
            "a static method",
            "export class K { static f(x: string) { return 'a' + x; } }",
            "export class K { static f(x: string) { return 'b' + x; } }",
            "K.f('')",
        ),
        (
            "the body of a function",
            "export function f(x: string) { return 'a' + x; }",
            "export function f(x: string) { return 'b' + x; }",
            "f('')",
        ),
        (
            "the default of a parameter",
            "export function f(x = 'a') { return x; }",
            "export function f(x = 'b') { return x; }",
            "f()",
        ),
        (
            "a function that is no longer to be evaluated",
            "export function f() { return 'a'; }",
            "export function f() { const x = 'a'; return x; }",
            "f()",
        ),
        (
            "a function that can be evaluated now",
            "export function f() { const x = 'a'; return x; }",
            "export function f() { return 'a'; }",
            "f()",
        ),
        (
            "a function that another file calls",
            "export function f() { return 'a'; }",
            "export function f() { return 'b'; }",
            "middle.calls()",
        ),
        (
            "a function that another file is given",
            "export const O = { f: () => 1, x: 'a' };",
            "export const O = { f: () => 1, x: 'b' };",
            "middle.through(O).x",
        ),
        ("a condition", "export const X = true;", "export const X = false;", "X ? 'a' : 'b'"),
        ("a value that comes", "export {};", "export const X = 'b';", "X"),
        ("a value that goes", "export const X = 'a';", "export {};", "X"),
    ];
    for (what, before, after, selector) in cases {
        let class = format!("@Component({{ selector: {selector}, template: '' }}) class Main {{}}");
        let [first, second] = edit_values(what, &class, before, after, &["main", "user"]);
        let selector_of = |known: &Known| {
            let class = &known.files["/project/src/main.ts"]["classes"][0];
            (class["own"]["selector"].clone(), known.all["structuralDiagnostics"].clone())
        };
        assert_ne!(selector_of(&first), selector_of(&second), "{what}: the edit has no effect");
    }
}

/// The same with a value that is only an error in its class, both ways.
#[test]
fn an_error_depends_on_the_values_of_others() {
    let cases = [
        (
            "the predicate of a query",
            "export const X: any = 'a';",
            "export const X: any = 1;",
            "@Component({ selector: 'a', template: '' }) class Main { @ViewChild(X) x: any; }",
        ),
        (
            "a predicate that is a class",
            "export class X {}",
            "export const X: any = 1;",
            "@Component({ selector: 'a', template: '' }) class Main { @ViewChildren(X) x: any; }",
        ),
        (
            "a predicate that a function returns",
            "export function f(x: any) { return x; }",
            "export function f(x: any): any { return [x, 1]; }",
            "@Component({ selector: 'a', template: '' })
            class Main { @ContentChildren(f('b')) x: any; }",
        ),
        (
            "a computed host value",
            "export function f(x: any) { return x; }",
            "export function f(x: any): any { return 1; }",
            "@Component({ selector: 'a', template: '', host: { a: f('b') } }) class Main {}",
        ),
        (
            "a block of deferred imports",
            "export const O: any = { x: [] };",
            "export const O: any = { x: [1] };",
            "@Component({ selector: 'a', template: '', deferredImports: { ...O } }) class Main {}",
        ),
    ];
    for (what, right, wrong, class) in cases {
        let errors = |known: &Known| {
            let errors = known.all["structuralDiagnostics"].as_array().into_iter().flatten();
            let files = errors.filter_map(|error| error["file"].as_str());
            files.filter(|file| file.ends_with("src/main.ts")).count()
        };
        let [first, second] = edit_values(what, class, right, wrong, &["main"]);
        assert_eq!((errors(&first), errors(&second)), (0, 1), "{what}");
        let [first, second] = edit_values(what, class, wrong, right, &["main"]);
        assert_eq!((errors(&first), errors(&second)), (1, 0), "{what}");
    }
}

/// Edits a class that takes a value of another file, which its own record can't have. What uses the
/// class is checked again by what the class is with that value.
#[test]
fn a_file_depends_on_a_class_with_values_of_others() {
    let values = "export const X = 'a'; export const Y = false; export const L: any[] = [];
        export const M = [{ name: 'other' }]; export const O = { title: 'a' };
        export function f(v: string) { return 1; }";
    // The class before and after.
    let cases = [
        (
            "the selector",
            "@Directive({ selector: '[a]', exportAs: X }) class Main {}",
            "@Directive({ selector: '[b]', exportAs: X }) class Main {}",
        ),
        (
            "a value that is no longer one of the other file",
            "@Directive({ selector: X }) class Main {}",
            "@Directive({ selector: 'b' }) class Main {}",
        ),
        (
            "an input",
            "@Directive({ selector: '[a]', host: O }) class Main { @Input() x = 1; }",
            "@Directive({ selector: '[a]', host: O }) class Main { @Input('y') x = 1; }",
        ),
        (
            "an input whose name the other file has",
            "@Directive({ selector: '[a]' }) class Main { @Input(X) x = 1; }",
            "@Directive({ selector: '[a]' }) class Main { @Input({ alias: X, required: true }) x = 1; }",
        ),
        (
            "an input in the decorator",
            "@Directive({ selector: '[a]', inputs: [{ name: 'x', alias: X }] }) class Main { x = 1; }",
            "@Directive({ selector: '[a]', inputs: [{ name: 'y', alias: X }] }) class Main { y = 1; }",
        ),
        (
            "an output",
            "@Directive({ selector: '[a]', exportAs: X }) class Main { @Output() x: any; }",
            "@Directive({ selector: '[a]', exportAs: X }) class Main { @Output() y: any; }",
        ),
        (
            "standalone",
            "@Directive({ selector: '[a]', exportAs: X }) class Main {}",
            "@Directive({ selector: '[a]', exportAs: X, standalone: false }) class Main {}",
        ),
        (
            "standalone by a value",
            "@Component({ selector: 'a', template: '', standalone: Y }) class Main {}",
            "@Component({ selector: 'a', template: '', standalone: !Y }) class Main {}",
        ),
        (
            "a component",
            "@Component({ selector: 'a', template: '', host: O }) class Main {}",
            "@Component({ selector: 'b', template: '', host: O }) class Main {}",
        ),
        (
            "the template of a component",
            "@Component({ selector: X, template: '' }) class Main {}",
            "@Component({ selector: X, template: '<ng-content select=\"b\"/>' }) class Main {}",
        ),
        (
            "the name of a pipe",
            "@Pipe({ name: X + 'y' }) class Main { transform(v: any) { return v; } }",
            "@Pipe({ name: X + 'z' }) class Main { transform(v: any) { return v; } }",
        ),
        (
            "an error",
            "@Directive({ selector: '[a]', exportAs: X }) class Main {}",
            "@Directive({ selector: '[a]', exportAs: [X] }) class Main {}",
        ),
        (
            "a class to inherit from",
            "@Directive() class Main { @Input(X) x = 1; }",
            "@Directive() class Main { @Input(X) y = 1; }",
        ),
        (
            "a transform",
            "@Directive({ selector: '[a]' }) class Main { @Input({ transform: f }) x = 1; }",
            "@Directive({ selector: '[a]' }) class Main { @Input({ transform: f, alias: X }) x = 1; }",
        ),
        (
            "the lists of an NgModule",
            "@Directive({ selector: '[a]', standalone: false }) class A {}
            @NgModule({ declarations: [A, ...L], exports: [A] }) class Main {}",
            "@Directive({ selector: '[a]', standalone: false }) class A {}
            @NgModule({ declarations: [A, ...L], exports: L }) class Main {}",
        ),
        (
            "a directive in the lists of an NgModule",
            "@Directive({ selector: '[a]', exportAs: X, standalone: false }) class A {}
            @NgModule({ declarations: [A], exports: [A] }) class Main {}",
            "@Directive({ selector: '[b]', exportAs: X, standalone: false }) class A {}
            @NgModule({ declarations: [A], exports: [A] }) class Main {}",
        ),
    ];
    let main = |class: &str| {
        format!(
            "import {{ Component, Directive, Input, NgModule, Output, Pipe }} from '@angular/core';
            import {{ f, L, M, O, X, Y }} from './values';
            {class}
            export {{ Main }};"
        )
    };
    let user = "import { Component } from '@angular/core';
        import { Main } from './main';
        @Component({ selector: 'user', imports: [Main], template: '<p a b></p>' })
        export class User extends Main {}";
    for (what, before, after) in cases {
        let [before, after] = [before, after].map(main);
        for [before, after] in [[&before, &after], [&after, &before]] {
            // Only the class, with the file that has the value, and with the one that uses it.
            for others in [&[][..], &["values"], &["user"], &["values", "user"]] {
                let comment = |name: &str, text: &str| {
                    let is_edited = others.contains(&name);
                    if is_edited { format!("// Edited.\n{text}") } else { text.to_owned() }
                };
                let first =
                    [("main", before.clone()), ("values", values.into()), ("user", user.into())];
                let second = [
                    ("main", after.clone()),
                    ("values", comment("values", values)),
                    ("user", comment("user", user)),
                ];
                let what = format!("{what}, with {others:?}");
                let [first, second] = edit_files(&what, &first, &second, &["main", "user"]);
                let user = "/project/src/user.ts";
                let errors = "structuralDiagnostics";
                let is_same = first.files[user] == second.files[user]
                    && first.all[errors] == second.all[errors];
                assert!(!is_same, "{what}: the edit has no effect");
            }
        }
    }
}

/// What a project says before and after the values that a class takes from another file change.
/// These files have to be checked again, and the updated project is the same as a new one.
fn edit_values(
    what: &str,
    class: &str,
    before: &str,
    after: &str,
    expected: &[&str],
) -> [Known; 2] {
    let main = format!(
        "import {{ Component, ContentChildren, ViewChild, ViewChildren }} from '@angular/core';
        import {{ E, f, K, L, O, X }} from './values';
        import * as middle from './middle';
        {class}
        export {{ Main }};"
    );
    let user = "import { Component } from '@angular/core';
        import { Main } from './main';
        @Component({ selector: 'user', imports: [Main], template: '' }) export class User {}";
    let middle = "import { f } from './values';
        export * from './values';
        export * as values from './values';
        export { Y as Renamed } from './values';
        export function calls() { return f(); }
        export function through<T>(value: T) { return value; }";
    let files = |values: &str| {
        [
            ("main", main.clone()),
            ("user", user.to_owned()),
            ("middle", middle.to_owned()),
            ("values", values.to_owned()),
        ]
    };
    let known = edit_files(what, &files(before), &files(after), expected);
    // The same if the file of the class or the one that uses it changes too.
    for others in [&["main"][..], &["user"], &["main", "user"]] {
        let mut after = files(after);
        for (_, text) in after.iter_mut().filter(|(name, _)| others.contains(name)) {
            text.insert_str(0, "// Edited.\n");
        }
        edit_files(&format!("{what}, with {others:?}"), &files(before), &after, expected);
    }
    known
}

/// What all of a file is changes with the file: a JSON file has other properties, and another one
/// becomes a module or gets an `export =`.
#[test]
fn a_file_depends_on_what_is_no_module() {
    let through = "import * as ns from './FILE'; import { x } from './FILE';
        export { default as all } from './FILE'; export const NS = ns; export const X = x; export const OF = ns.x;
        export * as star from './FILE'; export { x as re } from './FILE';";
    let main = "import { Component } from '@angular/core'; import * as through from './through';
        import * as ns from './FILE'; import { x } from './FILE';
        import d from './FILE';
        const { NS, X, OF, star, re, all: OfDefault } = through;
        @Component({ selector: 'a-1', template: '', host: { a: ns.x } }) class A {}
        @Component({ selector: 'a-2', template: '', host: { a: x } }) class B {}
        @Component({ selector: 'a-3', template: '', host: { a: ns } }) class C {}
        @Component({ selector: 'b-1', template: '', host: { a: OF } }) class D {}
        @Component({ selector: 'b-2', template: '', host: { a: X } }) class E {}
        @Component({ selector: 'b-3', template: '', host: { a: NS } }) class F {}
        @Component({ selector: 'c-1', template: '', host: { a: star.x } }) class G {}
        @Component({ selector: 'c-2', template: '', host: { a: re } }) class H {}
        @Component({ selector: 'c-3', template: '', host: { a: star } }) class I {}
        @Component({ selector: 'd-1', template: '', host: { a: d } }) class J {}
        @Component({ selector: 'd-2', template: '', host: { a: d.x } }) class K {}
        @Component({ selector: 'd-3', template: '', host: { a: OfDefault } }) class L {}
        export const all = [A, B, C, D, E, F, G, H, I, J, K, L];";
    let cases = [
        ("a property is added", "of.json", r#"{ "y": 1 }"#, r#"{ "y": 1, "x": 1 }"#),
        ("a property has another name", "of.json", r#"{ "x": 1 }"#, r#"{ "x1": 1 }"#),
        ("JSON that is no object any more", "of.json", r#"{ "x": 1 }"#, "[1]"),
        ("a script becomes a module", "of", "const x = 'a';", "export const x = 'a';"),
        ("a declaration", "of.d.ts", "declare const x: string;", "export declare const x: string;"),
        (
            "an `export =`",
            "of.d.ts",
            "export declare const x: string;",
            "declare const y: { x: string }; export = y;",
        ),
        (
            "a default export of its own",
            "of.d.ts",
            "export declare const x: string;",
            "export declare const x: string; declare const y: number; export default y;",
        ),
    ];
    for (what, file, before, after) in cases {
        let import = file.strip_suffix(".d.ts").unwrap_or(file);
        let [through, main] = [through, main].map(|text| text.replace("FILE", import));
        for [before, after] in [[before, after], [after, before]] {
            let files = |of: &str| {
                [("main", main.clone()), ("through", through.clone()), (file, of.to_owned())]
            };
            let [first, second] = edit_files(what, &files(before), &files(after), &["main"]);
            assert_ne!(first.all, second.all, "{what}: the edit has no effect");
        }
    }
}

/// `export default a.b` is what `b` is in another file.
#[test]
fn a_file_depends_on_what_a_default_export_names() {
    let of = "import { a } from './library'; export default a.b.c;";
    let main = "import { Component } from '@angular/core'; import of from './of';
        @Component({ selector: of, template: '' }) export class A {}
        @Component({ selector: 'app-b', template: '', host: { a: of } }) export class B {}";
    let cases = [
        ("a variable", "export namespace a { export namespace b { export const c = 'c'; } }"),
        ("an enum member", "export namespace a { export enum b { c = 'c' } }"),
        ("a static property", "class b { static c = 'c'; } export const a = { b };"),
        ("a property", "export const a = { b: { c: 'c' } };"),
        ("nothing", "export const a = { b: {} };"),
    ];
    for (before, before_text) in cases {
        for (after, after_text) in cases.iter().filter(|(after, _)| *after != before) {
            let files = |library: &str| {
                [("main", main), ("of", of), ("library", library)]
                    .map(|(name, text)| (name, text.to_owned()))
            };
            let what = format!("{before} becomes {after}");
            let [first, second] =
                edit_files(&what, &files(before_text), &files(after_text), &["main"]);
            assert_ne!(first.all, second.all, "{what}: the edit has no effect");
        }
    }
}

/// What a project says before and after some of its files change, all in one update. `expected` have
/// to be checked again, and the updated project is the same as a new one.
fn edit_files(
    what: &str,
    before: &[(&str, String)],
    after: &[(&str, String)],
    expected: &[&str],
) -> [Known; 2] {
    let core = "node_modules/@angular/core/types/core.d.ts";
    let core_text = RandomProject::new(0, 1, true).texts()[core].clone();
    let named = |name: &str| format!("src/{name}{}", if name.contains('.') { "" } else { ".ts" });
    let texts = |files: &[(&str, String)]| {
        let mut texts = BTreeMap::from([
            (core.to_owned(), core_text.clone()),
            ("src/other.ts".to_owned(), "export const other = 1;".to_owned()),
        ]);
        texts.extend(files.iter().map(|(name, text)| (named(name), text.clone())));
        texts
    };
    let path = |name: &str| format!("{ROOT}{}", named(name));
    let names = before.iter().map(|(name, _)| *name).filter(|name| !name.ends_with(".d.ts"));
    let sources: Vec<_> = names.chain(["other"]).map(path).collect();
    let open = |files: &[(&str, String)]| {
        let host = Memory::default();
        host.set(&texts(files));
        (Project::open(Box::new(host.clone()), Options::default(), &sources), host)
    };
    let (mut project, host) = open(before);
    let first = known(&project, project.sources());
    host.set(&texts(after));
    let changed = before.iter().zip(after).filter(|(before, after)| before != after);
    let changed: Vec<_> = changed.map(|((name, _), _)| path(name)).collect();
    let affected = project.update(&changed.iter().map(String::as_str).collect::<Vec<_>>()).affected;
    let affected_paths: Vec<_> = affected.iter().map(|&file| project.path(file)).collect();
    for name in expected {
        let path = path(name);
        assert!(affected_paths.contains(&path.as_str()), "{what}: {path} is not affected");
    }
    let other = path("other");
    assert!(!affected_paths.contains(&other.as_str()), "{what}: everything is affected");
    let second = known(&project, &affected);
    let new = known(&open(after).0, &[]);
    check(&format!("{what}: the project"), &second.all, &new.all);
    for (path, expected) in &new.files {
        check(&format!("{what}: {path}"), &second.files[path], expected);
    }
    [first, second]
}
