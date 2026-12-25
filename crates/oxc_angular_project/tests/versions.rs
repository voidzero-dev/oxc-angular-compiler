//! What the versions of Angular say of the same values. The expected errors are those of `ngc
//! --noEmit` of 19.2.25, 20.3.36, 21.2.28 and 22.3.4.

use std::borrow::Cow;

use oxc_angular_binder::changes::Changes;
use oxc_angular_compiler::AngularVersion;
use oxc_angular_project::host::Host;
use oxc_angular_project::options::Options;
use oxc_angular_project::project::Project;
use oxc_angular_project::registry::{Registry, TemplateErrors};

use crate::random::RandomProject;

type Texts = &'static [(&'static str, &'static str)];

const FILES: Texts = &[
    (
        "/a.ts",
        "import { Component, NgModule } from '@angular/core';
import * as types from './types';
const n: any = 1;
const s: any = 's';
@Component({ selector: 'a', template: n, imports: [s] }) export class Template {}
@Component({ selector: 'b', template: '', imports: [Template] }) export class UsesTemplate {}
@NgModule({ schemas: n, bootstrap: [Template] }) export class Schemas {}
@NgModule({ imports: [Schemas] }) export class UsesSchemas {}
@Component({ selector: 'c', template: '', imports: [types.LIST] }) export class Typed {}
@NgModule({ schemas: n, exports: types.HIDDEN }) export class Unnamed {}
",
    ),
    (
        "/types.d.ts",
        "import * as other from './other';
export declare const LIST: [typeof other.X];
declare class Hidden {}
export declare const HIDDEN: [typeof Hidden];
export {};
",
    ),
    ("/other.d.ts", "export declare const X: 1;\n"),
];

struct Files {
    core: String,
    texts: Texts,
}

impl Host for Files {
    fn read(&self, path: &str) -> Option<Cow<'_, str>> {
        if path == "/core.d.ts" {
            return Some(Cow::Borrowed(&self.core));
        }
        let mut texts = self.texts.iter();
        texts.find(|(name, _)| *name == path).map(|(_, text)| Cow::Borrowed(*text))
    }

    fn resolve_module(&self, specifier: &str, _from: &str) -> Option<String> {
        match specifier {
            "@angular/core" => Some("/core.d.ts".to_owned()),
            _ => {
                let name = specifier.strip_prefix('.').or_else(|| specifier.strip_prefix("app"))?;
                let source = format!("{name}.ts");
                let is_source = self.texts.iter().any(|(path, _)| *path == source);
                Some(if is_source { source } else { format!("{name}.d.ts") })
            }
        }
    }
}

fn open(version: &str, texts: Texts) -> Project {
    let core = "node_modules/@angular/core/types/core.d.ts";
    let core = RandomProject::new(0, 1, true).texts()[core].clone();
    let angular_version = AngularVersion::parse(version);
    let changes = Changes::of(angular_version);
    let options = Options { angular_version, changes, ..Options::default() };
    Project::open(Box::new(Files { core, texts }), options, &["/a.ts".to_owned()])
}

/// Each error with its place, and the last of its related messages.
fn errors(version: &str) -> Vec<String> {
    let project = open(version, FILES);
    let registry = Registry::new(&project);
    let classes = project.classes(project.file("/a.ts"));
    let errors = classes.flat_map(|it| registry.class_diagnostics(it, TemplateErrors::default()));
    let errors = errors.map(|error| {
        let path = project.path(error.file);
        let (_, text) = FILES.iter().find(|(name, _)| *name == path).expect("it is one of them");
        let place = &text[error.range.start as usize..error.range.end as usize];
        let related = error.related.last().map_or("", |related| &related.message);
        let mut lines = error.message.split('\n');
        let (first, value) = (lines.next().unwrap_or_default(), lines.next().unwrap_or_default());
        let first = first.split_inclusive(['.', ',']).next().unwrap_or_default();
        format!("{path} {place} NG{}: {first}{value} {related}", error.code).trim_end().to_owned()
    });
    errors.collect()
}

const LIST: &str = "'imports' must be an array of components,";

#[test]
fn an_error_ends_the_analysis_before_it_was_recovered_from() {
    // An error in a template lost those before it and the metadata until 20.0.0-next.2, and one in
    // the `schemas` of an NgModule until 20.0.0-rc.1. Since then a class that has no name is what
    // ends the analysis. `typeof ns.X` was read later.
    let recovered = [
        format!("/a.ts s NG1010: {LIST}  Value is of type 'string'."),
        "/a.ts n NG1010: template must be a string  Value is of type 'number'.".to_owned(),
        "/a.ts Template NG6009: The `Template` class is a standalone component, The 'bootstrap' \
         array is present on this NgModule."
            .to_owned(),
        "/a.ts n NG1010: NgModule.".to_owned() + "  Value is of type 'number'.",
    ];
    let unread = format!(
        "/types.d.ts typeof other.X NG1010: {LIST}  Value could not be determined statically. \
         Unable to evaluate statically."
    );
    let read = format!("/a.ts types.LIST NG1010: {LIST}  Value is of type '[number]'.");
    let fatal = [
        recovered[1].clone(),
        "/a.ts Template NG2012: Component imports must be standalone components,".to_owned(),
        recovered[3].clone(),
        "/a.ts Schemas NG6002: 'Schemas' does not appear to be an NgModule class. Is it missing \
         an @NgModule annotation?"
            .to_owned(),
        unread.clone(),
        recovered[3].clone(),
    ];
    let unnamed = "/a.ts Unnamed NG3004: Unable to import class Hidden.  The symbol is not \
                   exported from /types.d.ts. The class is declared here.";
    let unnamed = unnamed.to_owned();
    assert_eq!(errors("19.2.25"), fatal);
    assert_eq!(errors("20.3.36"), [&recovered[..], &[unread, unnamed.clone()]].concat());
    let last = [&recovered[..], &[read, unnamed]].concat();
    assert_eq!(errors("21.2.28"), last);
    assert_eq!(errors("22.3.4"), last);
}

#[test]
fn a_pipe_is_imported_after_the_directives() {
    // Until 20.0.0-next.9 a pipe had its place between them.
    let texts: Texts = &[
        (
            "/a.ts",
            "import { Component } from '@angular/core';
import { LIST } from './types';
@Component({ template: '{{ 1 | p }}<i d></i>', imports: [LIST] }) export class Uses {}
",
        ),
        (
            "/types.d.ts",
            "import * as i0 from '@angular/core';
declare class P {
  static ɵpipe: i0.ɵɵPipeDeclaration<P, \"p\", true>;
}
declare class D {
  static ɵdir: i0.ɵɵDirectiveDeclaration<D, \"[d]\", never, {}, {}, never, never, true, never>;
}
export declare const LIST: [typeof P, typeof D];
export {};
",
        ),
    ];
    let error = |version: &str| {
        let project = open(version, texts);
        let class = project.classes(project.file("/a.ts")).next().expect("there is one");
        let error = Registry::new(&project).import_error(class, &|_| true);
        error.map(|error| error.message.lines().next().unwrap_or_default().to_owned())
    };
    let is = |error: Option<String>, name: &str| {
        assert_eq!(error, Some(format!("Unable to import {name}.")));
    };
    is(error("19.2.25"), "pipe P");
    is(error("20.0.0-next.8"), "pipe P");
    is(error("20.0.0-next.9"), "directive D");
    is(error("22.3.4"), "directive D");
}

#[test]
fn a_file_can_use_a_member_of_a_namespace_for_a_class() {
    // The module of the list does not export the pipe. Its own name for it was no name for ngtsc
    // until 22.3.2.
    let texts: Texts = &[
        (
            "/a.ts",
            "import { Component } from '@angular/core';
import * as pipes from './pipes';
import { through } from './through';
export const list = [pipes.Shout];
@Component({ template: '{{ 1 | shout }}', imports: through }) export class Uses {}
",
        ),
        ("/through.ts", "import { list } from 'app/a';\nexport const through = list;\n"),
        (
            "/pipes.ts",
            "import { Pipe } from '@angular/core';
@Pipe({ name: 'shout' }) export class Shout { transform(text: string) { return text } }
",
        ),
    ];
    let error = |version: &str| {
        let project = open(version, texts);
        let class = project.classes(project.file("/a.ts")).next().expect("there is one");
        Registry::new(&project).import_error(class, &|_| true).map(|error| error.message)
    };
    let unknown = "Unable to import pipe Shout.
  The symbol is not exported from /a.ts (module 'app/a').";
    assert_eq!(error("19.2.25").as_deref(), Some(unknown));
    assert_eq!(error("22.3.1").as_deref(), Some(unknown));
    assert_eq!(error("22.3.4"), None);
}
