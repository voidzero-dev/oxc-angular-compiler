//! The errors of small projects whose files are in the tests.

use std::collections::BTreeMap;
use std::fs;
use std::path::Path;
use std::thread;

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

fn diagnostics(options: &Options, files: &[(&str, &str)]) -> Vec<String> {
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
