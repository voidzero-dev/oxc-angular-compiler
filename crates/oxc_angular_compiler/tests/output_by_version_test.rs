//! Output that differs between Angular versions without an effect at runtime.
//! The expected text is what each version's `@angular/compiler-cli` writes.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    AngularVersion, CompilationMode, Prerelease, TransformOptions, transform_angular_file,
};

fn compile(path: &str, source: &str, options: &TransformOptions) -> String {
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, path, source, Some(options), None);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    result.code
}

fn partial(source: &str, angular_version: Option<AngularVersion>) -> String {
    let options = TransformOptions {
        compilation_mode: CompilationMode::Partial,
        angular_version,
        ..TransformOptions::default()
    };
    compile("a.ts", source, &options)
}

/// `createComponentDefinitionMap` sets `minVersion` to 17.0.0 for a template
/// with a block, also when signal queries or inputs had set a newer one.
#[test]
fn a_block_sets_the_min_version() {
    for (template, fields, min_version) in [
        ("<b></b>", "", "14.0.0"),
        ("{{ 'a@if' }} me&#64;iframe.org", "", "14.0.0"),
        ("@let x = 1; {{x}}", "", "14.0.0"),
        ("<b></b>", "x = input(1);", "17.1.0"),
        ("<b></b>", "x = viewChild('x');", "17.2.0"),
        ("@if (a) {}", "", "17.0.0"),
        ("<b><i>@for (a of []; track a) {}</i></b>", "", "17.0.0"),
        ("<ng-content>@switch (1) { @case (1) {} }</ng-content>", "", "17.0.0"),
        ("<b *ngIf=\"a\">@defer {}</b>", "x = input(1);", "17.0.0"),
        ("@if (a) {}", "x = viewChild('x');", "17.0.0"),
    ] {
        let code = partial(
            &format!(
                "import {{Component, input, viewChild}} from '@angular/core';
@Component({{selector: 'a', template: `{template}`}}) export class A {{ a; {fields} }}"
            ),
            None,
        );
        let (_, declaration) = code.split_once("ɵɵngDeclareComponent(").unwrap();
        let expected = format!("{{minVersion:\"{min_version}\",");
        let declaration: String = declaration.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(declaration.starts_with(&expected), "{template} {fields}: {declaration}");
    }
}

/// The name is `ChangeDetectionStrategy[1]`, the last name of that value.
#[test]
fn change_detection_is_named_by_its_value() {
    let next = |n| Some(AngularVersion::new(21, 2, 0).with_prerelease(Prerelease::Next(n)));
    for (version, expected) in [
        (None, "Eager"),
        (Some(AngularVersion::new(22, 0, 0)), "Eager"),
        (next(2), "Eager"),
        (next(1), "Default"),
        (Some(AngularVersion::new(19, 2, 25)), "Default"),
    ] {
        let code = partial(
            "import {Component, ChangeDetectionStrategy} from '@angular/core';
@Component({selector: 'a', template: '', changeDetection: ChangeDetectionStrategy.Default}) export class A {}",
            version,
        );
        let expected = format!("changeDetection:i0.ChangeDetectionStrategy.{expected}}});");
        assert!(code.contains(&expected), "{version:?}\n{code}");
    }
}

/// A message's Closure name comes from the path relative to the root dir, so
/// the output doesn't depend on where the project is.
#[test]
fn closure_messages_are_named_by_the_relative_path() {
    let source = "import {Component} from '@angular/core';
@Component({selector: 'a', template: '<b i18n>x</b>'}) export class A {}";
    let name = |path: &str, root_dirs: Option<&[&str]>| {
        let options = TransformOptions {
            root_dirs: root_dirs.map(|roots| roots.iter().map(ToString::to_string).collect()),
            ..TransformOptions::default()
        };
        let code = compile(path, source, &options);
        let (_, name) = code.split_once("$$").unwrap();
        name.split_once(' ').unwrap().0.to_string()
    };
    assert_eq!(name("/work/app/src/a.b.ts", Some(&["/work/app"])), "SRC_A_B_TS_0");
    assert_eq!(name("/work/app/src/a.ts", Some(&["/work", "/work/app/src"])), "A_TS_0");
    assert_eq!(name("/work/lib/a.ts", Some(&["/work/app"])), "___LIB_A_TS_0");
    assert_eq!(name("/work/a.ts", None), "_WORK_A_TS_0");
}
