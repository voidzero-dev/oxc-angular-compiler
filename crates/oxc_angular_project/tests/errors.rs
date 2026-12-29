//! The errors of small projects whose files are in the tests.

use std::borrow::Cow;
use std::collections::BTreeMap;
use std::fmt::Write;
use std::fs;
use std::path::Path;
use std::sync::{Arc, Mutex, PoisonError};
use std::thread;

use oxc_angular_binder::changes::Changes;
use oxc_angular_compiler::AngularVersion;
use oxc_angular_project::host::Host;
use oxc_angular_project::options::Options;
use oxc_angular_project::project::Project;
use oxc_angular_project::registry::Registry;

use crate::updates::Memory;

/// What each source file starts with.
const IMPORT: &str = "import {Attribute, Component, Directive, HostBinding, HostListener, Inject, \
    Injectable, Input, NgModule, Output, Pipe, Service, ViewChild, forwardRef, input, model, \
    output, viewChild} from '@angular/core';\n";

/// The errors of a project: "file: code `text at the place` message".
pub fn errors(files: &[(&str, &str)]) -> Vec<String> {
    errors_with(&Options::default(), files)
}

pub fn errors_with(options: &Options, files: &[(&str, &str)]) -> Vec<String> {
    // The threads that check a project have a larger stack than those of the tests.
    thread::scope(|scope| {
        let thread = thread::Builder::new().stack_size(16 << 20);
        thread.spawn_scoped(scope, || diagnostics(options, files)).unwrap().join().unwrap()
    })
}

pub fn diagnostics(options: &Options, files: &[(&str, &str)]) -> Vec<String> {
    let core = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/packages/@angular/core");
    let mut texts = BTreeMap::new();
    for name in ["types/core.d.ts", "types/_signals-chunk.d.ts"] {
        let text = fs::read_to_string(core.join(name)).expect("the fixture is there");
        texts.insert(format!("node_modules/@angular/core/{name}"), text);
    }
    for (name, text) in files {
        let import = if name.ends_with(".d.ts") { "" } else { IMPORT };
        texts.insert(format!("src/{name}"), format!("{import}{text}"));
    }
    let host = Memory::default();
    host.set(&texts);
    let sources = files.iter().filter(|(name, _)| !name.ends_with(".d.ts"));
    let sources: Vec<_> = sources.map(|(name, _)| format!("/project/src/{name}")).collect();
    let project = Project::open(Box::new(host), options.clone(), &sources);
    let registry = Registry::new(&project);
    let diagnostics = project.sources().iter().flat_map(|&file| registry.diagnostics(file));
    let described = diagnostics.map(|error| {
        let name = project.path(error.file).trim_start_matches("/project/src/");
        let text =
            &texts[&format!("src/{name}")][error.range.start as usize..error.range.end as usize];
        let message = error.message.lines().next().unwrap_or_default();
        format!("{name}: {} `{text}` {message}", error.code)
    });
    described.collect()
}

/// Before Angular 21.0.7 the error is at what is wrong in the list, which is outside of the
/// decorator here.
#[test]
fn the_imports_of_a_component_are_reported_once() {
    let text = "@Directive({selector: '[d]'}) export class D {}\n\
                export function f({a}: any): any { return a; }\n\
                const LIST = [D, f(1)];\n\
                @Component({imports: LIST, template: ''}) export class A {}\n";
    let message = "'imports' must be an array of components, directives, pipes, or NgModules.";
    for (version, place) in
        [("19.2.25", "f(1)"), ("20.3.36", "f(1)"), ("21.2.28", "LIST"), ("22.3.4", "LIST")]
    {
        let angular_version = AngularVersion::parse(version);
        let changes = Changes::of(angular_version);
        let options = Options { angular_version, changes, ..Options::default() };
        let found = errors_with(&options, &[("a.ts", text)]);
        assert_eq!(found, [format!("a.ts: 1010 `{place}` {message}")], "{version}");
    }
}

/// A function of another file can call one that its own file does not export.
#[test]
fn a_function_is_given_to_one_of_another_file() {
    let other = "export function apply(f: any, x: any): any { return f(x); }\n";
    let text = "import {apply} from './b';\n\
                function own(x: any): any { return x; }\n\
                const OWN = {own};\n\
                @Component({selector: apply(own, 'x-a'), template: ''}) export class A {}\n\
                @Directive({exportAs: apply(OWN.own, 'b')}) export class B {}\n\
                @Directive({host: {[apply(own, 'title')]: 'c'}}) export class C {\n\
                  @Input(apply(own, {alias: 'd'})) d: any;\n\
                  @HostBinding(apply(own, 1)) e: any;\n\
                }\n";
    let expected =
        "a.ts: 1010 `@HostBinding(apply(own, 1))` @HostBinding's argument must be a string";
    assert_eq!(errors(&[("a.ts", text), ("b.ts", other)]), [expected]);
}

/// Upstream does not look at `schemas` in the local compilation mode.
#[test]
fn schemas_of_local_compilations() {
    let files = [
        ("a.ts", "export const TEXT = 'a';\n"),
        (
            "b.ts",
            "import {TEXT} from './a';\n@NgModule({schemas: 1}) export class One {}\n\
             @NgModule({schemas: TEXT}) export class Two {}\n\
             @Component({schemas: [1], template: ''}) export class Three {}\n",
        ),
    ];
    let local = Options { is_local: true, ..Options::default() };
    assert_eq!(errors_with(&local, &files), Vec::<String>::new());
    let expected = [
        "b.ts: 1010 `1` NgModule.schemas must be an array",
        "b.ts: 1010 `TEXT` NgModule.schemas must be an array",
        "b.ts: 1010 `[1]` Component.schemas must be an array of schemas",
    ];
    assert_eq!(errors(&files), expected);
}

/// Upstream does not look at the function of a `transform` in the local compilation mode, or at the
/// members of enums.
#[test]
fn values_of_local_compilations() {
    let own = "import {Nope} from './none';\nimport {NUMBER, make} from './b';\n\
         @Component({changeDetection: Nope.x, encapsulation: Nope.y, template: ''})\
         export class One {}\n\
         @Component({changeDetection: 7, template: ''}) export class Two {}\n\
         @Component({encapsulation: 'a', template: ''}) export class Three {}\n\
         @Directive({inputs: [{name: 'a', transform: Nope.t}]}) export class Four { a = 1; }\n\
         @Directive() export class Five { @Input({transform: Nope}) a = 1; }\n\
         @Directive() export class Six { @Input({transform: One}) a = 1; }\n\
         @Directive() export class Seven { @Input({transform: make}) a = 1; }\n\
         @Directive() export class Eight { @Input({transform: <T>(a: T) => a}) a = 1; }\n\
         @Directive() export class Nine { @Input({transform: (a) => a}) a = 1;\
         static ngAcceptInputType_a: number; }\n\
         @Directive() export class Ten { @Input({transform: NUMBER}) a = 1; }\n\
         @Directive({inputs: [{name: 'a', transform: 1}]}) export class Eleven { a = 1; }\n";
    let other = "export const NUMBER = 1;\nexport function make<T>(a: T) { return a; }\n";
    let local = Options { is_local: true, ..Options::default() };
    let expected = [
        "a.ts: 1010 `{transform: NUMBER}` Input transform must be a function",
        "a.ts: 1010 `[{name: 'a', transform: 1}]` Transform of value at position 0 of \
         @Directive.inputs array must be a function",
    ];
    assert_eq!(errors_with(&local, &[("a.ts", own), ("b.ts", other)]), expected);
}

/// A `forwardRef` has no value in what lists no classes. The outer one of a query has.
#[test]
fn forward_refs_in_other_fields() {
    let own = "const V: any = forwardRef(() => V);\nconst W: any = [forwardRef(() => W)];\n\
         @NgModule({schemas: V}) export class One {}\n\
         @NgModule({schemas: W}) export class Two {}\n\
         @Directive({queries: {a: new ViewChild(V)}}) export class Three {}\n\
         @Directive({queries: {a: new ViewChild(forwardRef(() => W))}}) export class Four {}\n\
         @Directive({queries: {a: new ViewChild(forwardRef(() => forwardRef(() => 1)))}})\
         export class Five {}\n";
    let expected = [
        "a.ts: 1010 `V` NgModule.schemas must be an array",
        "a.ts: 1010 `W` NgModule.schemas must be an array of schemas",
        "a.ts: 1010 `W` Failed to resolve @ViewChild predicate at position 0 to a string",
    ];
    assert_eq!(errors(&[("a.ts", own)]), expected);
    let (values, classes) = own.split_at(own.find("@NgModule").unwrap());
    let values = values.replace("const", "export const");
    let classes = format!("import {{V, W}} from './b';\n{classes}");
    assert_eq!(errors(&[("a.ts", &classes), ("b.ts", &values)]), expected);
}

/// `forwardRef(() => X)` has no value but in a list of classes, whatever `X` is.
#[test]
fn forward_refs_of_values() {
    let own = "const T: any = forwardRef(() => 'text');\nconst L: any = forwardRef(() => ['p {}']);\n\
         const O: any = forwardRef(() => ({a: 'b'}));\n\
         @Component({selector: T, template: ''}) export class One {}\n\
         @Component({styles: L, template: ''}) export class Two {}\n\
         @Component({host: O, template: ''}) export class Three {}\n\
         @Component({host: {[T]: 'a'}, template: ''}) export class Four {}\n\
         @Component({imports: L, template: ''}) export class Five {}\n";
    let expected = [
        "a.ts: 1010 `T` selector must be a string",
        "a.ts: 1010 `L` Failed to resolve @Component.styles to a string or an array of strings",
        "a.ts: 1010 `O` Decorator host metadata must be an object",
        "a.ts: 1010 `{[T]: 'a'}` Decorator host metadata must be an object",
        "a.ts: 1010 `L` 'imports' must be an array of components, directives, pipes, or NgModules.",
    ];
    assert_eq!(errors(&[("a.ts", own)]), expected);
    let (values, classes) = own.split_at(own.find("@Component").unwrap());
    let values = values.replace("const", "export const");
    let classes = format!("import {{T, L, O}} from './b';\n{classes}");
    assert_eq!(errors(&[("a.ts", &classes), ("b.ts", &values)]), expected);
}

/// Files that tell how often each was read.
struct Counted {
    files: Memory,
    reads: Arc<Mutex<BTreeMap<String, usize>>>,
}

impl Host for Counted {
    fn read(&self, path: &str) -> Option<Cow<'_, str>> {
        let mut reads = self.reads.lock().unwrap_or_else(PoisonError::into_inner);
        *reads.entry(path.to_owned()).or_default() += 1;
        self.files.read(path)
    }

    fn resolve_module(&self, specifier: &str, from: &str) -> Option<String> {
        self.files.resolve_module(specifier, from)
    }
}

/// Why a value is wrong is in the texts of the files that it is from. More errors do not read them
/// more often.
#[test]
fn reads_files_once_for_all_errors() {
    let reads = |classes: usize| {
        let mut text = "import {Component, Directive} from '@angular/core';\n\
             import {LIST, TEXT} from './values';\n"
            .to_owned();
        for at in 0..classes {
            let list = "imports: [LIST], template: ''";
            write!(text, "@Directive({{selector: [TEXT]}}) export class A{at} {{}}\n").unwrap();
            write!(text, "@Component({{{list}}}) export class B{at} {{}}\n").unwrap();
        }
        let values = "export const TEXT = other();\nexport const LIST = [1];\n";
        let files = [("src/classes.ts", text), ("src/values.ts", values.to_owned())];
        let host = Memory::default();
        host.set(&files.map(|(name, text)| (name.to_owned(), text)).into());
        let reads = Arc::default();
        let host = Counted { files: host, reads: Arc::clone(&reads) };
        let source = "/project/src/classes.ts".to_owned();
        let project = Project::open(Box::new(host), Options::default(), &[source]);
        let registry = Registry::new(&project);
        let errors = project.sources().iter().map(|&file| registry.diagnostics(file).len());
        assert_eq!(errors.sum::<usize>(), 2 * classes);
        reads.lock().unwrap().clone()
    };
    assert_eq!(reads(1), reads(9));
}
