//! NG2005 for a provider that is a class of another file: ngtsc's
//! `resolveProvidersRequiringFactory` and `getProviderDiagnostics`
//! (annotations/common/src) evaluate `providers` through the whole program. oxc
//! does it when `resolve_imported_values` is on (the Vite plugin always sets it).
//!
//! Every expectation was checked against @angular/compiler-cli 22.3.4, with the
//! same result in full and partial mode.

#![cfg(feature = "cross_file_elision")]

use oxc_allocator::Allocator;
use oxc_angular_compiler::{CompilationMode, TransformOptions, transform_angular_file};
use tempfile::TempDir;

const SERVICES: &str = "import { Component, Directive, ElementRef, forwardRef, Injectable, Service } from '@angular/core';
export class Plain { constructor(readonly el: ElementRef) {} }
export class Rest { constructor(...rest: any[]) {} }
export class NoCtor { x = 1; }
export class EmptyCtor { constructor() {} }
@Injectable() export class Good { constructor(readonly el: ElementRef) {} }
@Service() export class Svc { constructor(readonly el: ElementRef) {} }
@Component({ selector: 'j-j', template: '', jit: true }) export class Jit { constructor(readonly el: ElementRef) {} }
@Directive({ selector: '[d]' }) export class Dir { constructor(readonly el: ElementRef) {} }
export class Fields { static ɵprov: any; constructor(readonly el: ElementRef) {} }
export class Derived extends Plain { y = 1; }
export default class Def { constructor(readonly el: ElementRef) {} }
export const Alias = Plain;
export const LIST = [Good, Plain];
export const NESTED = [[Rest], { provide: Good, useClass: Plain }];
export const PROVIDER = { provide: Good, useClass: Plain };
export const WITH_DEPS = { provide: Good, useClass: Plain, deps: [ElementRef] };
export const LATER = [forwardRef(() => Plain)];
export const Expr = class { constructor(readonly el: ElementRef) {} };
export function providers() { return [Plain]; }
";
const FOREIGN: &str = "import { Injectable } from './other';
import * as core from '@angular/core';
import { Injectable as Inj } from '@angular/core';
@Injectable() export class Foreign { constructor(readonly el: core.ElementRef) {} }
@core.Injectable() export class Ns { constructor(readonly el: core.ElementRef) {} }
@Inj() export class Aliased { constructor(readonly el: core.ElementRef) {} }
";
/// Classes whose own decorators have errors, but for `Fine` and `Both`.
const FAILED: &str = "import { Component, Directive, ElementRef, Injectable, NgModule, Pipe } from '@angular/core';
declare const options: any; const deps = [ElementRef];
@Injectable(options) export class Options { constructor(readonly el: ElementRef) {} }
@Injectable(({ providedIn: 'root' })) export class Parens { constructor(readonly el: ElementRef) {} }
@Injectable export class NotCalled { constructor(readonly el: ElementRef) {} }
@Injectable({ useFactory: () => 1, deps }) export class Deps { constructor(readonly el: ElementRef) {} }
@(Injectable()) export class NoDecorator { constructor(readonly el: ElementRef) {} }
@Component(options) export class Cmp { constructor(readonly el: ElementRef) {} }
@Directive({ selector: 'd' }, 1) export class Arity { constructor(readonly el: ElementRef) {} }
@Pipe(options) export class PipeOptions { constructor(readonly el: ElementRef) {} }
@NgModule export class Mod { constructor(readonly el: ElementRef) {} }
@Directive() @Pipe({ name: 'x' }) export class Two { constructor(readonly el: ElementRef) {} }
@Directive export class Fine { constructor(readonly el: ElementRef) {} }
@Injectable() @Directive(options) export class Both { constructor(readonly el: ElementRef) {} }
";
const FILES: [(&str, &str); 6] = [
    ("failed.ts", FAILED),
    ("services.ts", SERVICES),
    ("foreign.ts", FOREIGN),
    ("other.ts", "export function Injectable(): any { return (x: any) => x; }\n"),
    (
        "barrel.ts",
        "export * from './services';
export { Foreign as Renamed } from './foreign';
export { default as Def } from './services';
",
    ),
    ("compiled.d.ts", "export declare class Compiled { constructor(a: number); }\n"),
];

/// The class each NG2005 names, and the text that it is about, for `source`
/// next to [`FILES`].
fn errors_of(source: &str, options: &TransformOptions) -> Vec<(String, String)> {
    let dir = TempDir::new().unwrap();
    for (name, content) in FILES {
        std::fs::write(dir.path().join(name), content).unwrap();
    }
    let path = dir.path().join("main.ts");
    std::fs::write(&path, source).unwrap();
    let allocator = Allocator::default();
    let path = path.to_str().unwrap();
    let result = transform_angular_file(&allocator, path, source, Some(options), None);
    let errors = result.diagnostics.iter().map(|error| {
        let message = error.message.to_string();
        let name = message
            .strip_prefix("The class '")
            .and_then(|rest| rest.split_once("' cannot be created via dependency injection, "))
            .unwrap_or_else(|| panic!("{message}"))
            .0;
        assert_eq!(error.code.to_string(), "NG2005");
        let label = &error.labels.as_slice()[0];
        let text = &source[label.offset() as usize..][..label.len() as usize];
        (name.to_string(), text.to_string())
    });
    errors.collect()
}

fn reads_imports(mode: CompilationMode) -> TransformOptions {
    TransformOptions { compilation_mode: mode, resolve_imported_values: true, ..Default::default() }
}

/// [`errors_of`] a component with these `imports` and `providers`, the same in
/// full and partial mode.
fn provider_errors(imports: &str, providers: &str) -> Vec<(String, String)> {
    let source = format!(
        "import {{ Component }} from '@angular/core';\n{imports}\n@Component({{ selector: 'c-c', template: '', providers: {providers} }}) export class C {{}}\n"
    );
    let errors = errors_of(&source, &reads_imports(CompilationMode::Full));
    assert_eq!(errors, errors_of(&source, &reads_imports(CompilationMode::Partial)));
    // Without the option, no other file is read.
    assert_eq!(errors_of(&source, &TransformOptions::default()), []);
    errors
}

#[test]
fn a_provider_without_a_decorator_is_an_error() {
    let services = |names: &str| format!("import {{ {names} }} from './services';");
    for (imports, providers, expected) in [
        (services("Plain"), "[Plain]", vec![("Plain", "Plain")]),
        (services("Rest"), "[Rest]", vec![("Rest", "Rest")]),
        (services("Jit"), "[Jit]", vec![("Jit", "Jit")]),
        (services("Svc"), "[Svc]", vec![("Svc", "Svc")]),
        (services("default as Def"), "[Def]", vec![("Def", "Def")]),
        (services("Alias"), "[Alias]", vec![("Plain", "Alias")]),
        (services("LIST"), "LIST", vec![("Plain", "LIST")]),
        (
            services("LIST"),
            "[...LIST, LIST]",
            vec![("Plain", "[...LIST, LIST]"), ("Plain", "[...LIST, LIST]")],
        ),
        (services("NESTED"), "[NESTED]", vec![("Rest", "[NESTED]"), ("Plain", "[NESTED]")]),
        (
            services("PROVIDER, WITH_DEPS"),
            "[PROVIDER, WITH_DEPS]",
            vec![("Plain", "[PROVIDER, WITH_DEPS]")],
        ),
        (
            services("Plain, Good"),
            "[{ provide: Good, useClass: Plain }, { provide: Plain, useExisting: Good }, { provide: Good, useClass: Plain, deps: [] }]",
            vec![("Plain", "Plain")],
        ),
        (services("providers"), "[providers()]", vec![("Plain", "[providers()]")]),
        (
            "import * as s from './services';".into(),
            "[s.Plain, s.LIST]",
            vec![("Plain", "[s.Plain, s.LIST]"), ("Plain", "[s.Plain, s.LIST]")],
        ),
        (
            "import { Foreign, Ns, Aliased } from './foreign';".into(),
            "[Foreign, Ns, Aliased]",
            vec![("Foreign", "Foreign")],
        ),
        (
            "import { Renamed, Def, Plain as P } from './barrel';".into(),
            "[Renamed, Def, P]",
            vec![("Foreign", "Renamed"), ("Def", "Def"), ("Plain", "P")],
        ),
        (
            services("Plain") + " const L = [Plain]; const Q = { provide: 'x', useClass: Plain };",
            "[L, Q]",
            vec![("Plain", "[L, Q]"), ("Plain", "[L, Q]")],
        ),
    ] {
        let expected: Vec<_> =
            expected.into_iter().map(|(class, text)| (class.to_string(), text.into())).collect();
        assert_eq!(provider_errors(&imports, providers), expected, "{imports} {providers}");
    }
}

/// ngtsc has nothing from a decorator that has an error in the file of the class.
#[test]
fn a_provider_whose_decorator_has_an_error_is_one() {
    let names = "Options, Parens, NotCalled, Deps, NoDecorator, Cmp, Arity, PipeOptions, Mod, Two";
    let import = format!("import {{ {names}, Fine, Both }} from './failed';");
    let expected: Vec<_> = names.split(", ").map(|name| (name.into(), name.into())).collect();
    assert_eq!(provider_errors(&import, &format!("[{names}, Fine, Both]")), expected);
}

#[test]
fn other_providers_are_not() {
    for (imports, providers) in [
        (
            "import { NoCtor, EmptyCtor, Good, Dir, Fields, Derived } from './services';",
            "[NoCtor, EmptyCtor, Good, Dir, Fields, Derived]",
        ),
        ("import { LATER } from './services';", "[LATER]"),
        ("import { Expr } from './services';", "[Expr]"),
        ("import { Compiled } from './compiled';", "[Compiled]"),
        ("import { Missing } from './missing';", "[Missing]"),
        ("import { Good, Plain } from './services';", "[Good, { provide: Plain, useValue: 1 }]"),
    ] {
        assert_eq!(provider_errors(imports, providers), [], "{imports} {providers}");
    }
}

#[test]
fn every_class_with_providers_is_checked() {
    let options = reads_imports(CompilationMode::Full);
    for (decorator, count) in [
        (
            "Component({ selector: 'c-c', template: '', viewProviders: [Plain], providers: [Plain] })",
            2,
        ),
        ("Directive({ selector: '[c]', providers: [Plain] })", 1),
        ("NgModule({ providers: [Plain] })", 1),
    ] {
        let source = format!(
            "import {{ Component, Directive, NgModule }} from '@angular/core';\nimport {{ Plain }} from './services';\n@{decorator} export class C {{}}\n"
        );
        let expected = vec![("Plain".to_string(), "Plain".to_string()); count];
        assert_eq!(errors_of(&source, &options), expected, "{decorator}");
        // The browser runs the decorators then.
        let jit = TransformOptions { jit: true, ..options.clone() };
        assert_eq!(errors_of(&source, &jit), []);
    }
}
