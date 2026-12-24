//! What ngtsc reports for the classes of `@Component.deferredImports`: an import that `@defer`
//! can't replace and a class that `imports` has too (NG8014), a class that can't be deferred
//! (NG2022), and a use outside of the `@defer` block (NG8012, NG8013). Expected errors are
//! ngtsc's, of 22.3.4 unless a test names a version.
#![cfg(feature = "cross_file_elision")]

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    AngularVersion, ResolvedResources, TransformOptions, TransformResult, transform_angular_file,
};
use tempfile::TempDir;

const LIB: &str = "import {Component, Directive, NgModule, Pipe} from '@angular/core';
@Component({selector: 'a-cmp', template: ''}) export class A {}
@Directive({selector: '[b-dir]'}) export class B {}
@Pipe({name: 'p'}) export class P {transform(x: any) {return x}}
@NgModule({imports: [A], exports: [A]}) export class M {}
export class Plain {}
export const LIST = [A, [B]];
";

fn compile(source: &str, options: &TransformOptions) -> TransformResult {
    let dir = TempDir::new().unwrap();
    for (name, text) in [("a.ts", LIB), ("b.ts", "export {A as Renamed} from './a';\n")] {
        std::fs::write(dir.path().join(name), text).unwrap();
    }
    let path = dir.path().join("app.ts");
    std::fs::write(&path, source).unwrap();
    let options = TransformOptions {
        cross_file_elision: true,
        resolve_imported_values: true,
        base_dir: Some(dir.path().to_path_buf()),
        ..options.clone()
    };
    transform_angular_file(
        &Allocator::default(),
        &path.to_string_lossy(),
        source,
        Some(&options),
        None,
    )
}

/// The errors as `<code> <the marked text>: <message>`.
fn errors_with(source: &str, options: &TransformOptions) -> Vec<String> {
    let result = compile(source, options);
    let errors = result.diagnostics.iter().map(|error| {
        let label = error.labels.first();
        let marked =
            label.map_or("", |label| &source[label.offset() as usize..][..label.len() as usize]);
        let code = error.code.number.as_deref().unwrap_or_default();
        format!("{code} {marked}: {}", error.message.lines().next().unwrap_or_default())
    });
    errors.collect()
}

fn errors(source: &str) -> Vec<String> {
    errors_with(source, &TransformOptions::default())
}

fn version(version: &str) -> TransformOptions {
    TransformOptions { angular_version: AngularVersion::parse(version), ..Default::default() }
}

fn app(imports: &str, config: &str, template: &str) -> String {
    format!(
        "import {{Component}} from '@angular/core';\n{imports}\n@Component({{selector: 'app', \
         template: `{template}`, {config}}})\nexport class App {{}}\n"
    )
}

fn stays(import: &str) -> String {
    format!(
        "NG8014 {import}: This import contains symbols that are used both inside and outside of the \
         `@Component.deferredImports` fields in the file. This renders all these defer imports \
         useless as this import remains and its module is eagerly loaded. To fix this, make sure \
         that all symbols from the import are *only* used within `@Component.deferredImports` \
         arrays and there are no other references to those symbols present in this file."
    )
}

fn overlap(marked: &str, name: &str) -> String {
    format!(
        "NG8014 {marked}: `The `{name}`` is imported via both `@Component.imports` and \
         `@Component.deferredImports`. To fix this, make sure that dependencies are imported only \
         once."
    )
}

fn component_use(marked: &str, class: &str, element: &str) -> String {
    format!(
        "NG8013 {marked}: Component '{class}' (used as element '{element}') was imported via \
         `@Component.deferredImports`, but was used outside of a `@defer` block in a template. To \
         fix this, either use the '{element}' element inside of a `@defer` block or import \
         '{class}' using the `@Component.imports` field."
    )
}

#[test]
fn an_import_the_file_also_uses_eagerly_is_an_error() {
    let import = "import {A} from './a';";
    let config = "deferredImports: {b: [A]}";
    let template = "@defer (name b) {<a-cmp/>}";
    for used in ["console.log(A);", "class X extends A {}", "export {A as X};", "export default A;"]
    {
        let source = format!("{}{used}\n", app(import, config, template));
        assert_eq!(errors(&source), [stays(import)], "{used}");
    }
    // Types, and the shorthands TypeScript gives another symbol, use nothing.
    for used in [
        "let a: A;",
        "class X implements A {}",
        "let a: typeof A;",
        "export {A};",
        "interface X extends A {}",
        "class X {constructor(a: A) {}}",
    ] {
        let source = format!("{}{used}\n", app(import, config, template));
        assert_eq!(errors(&source), Vec::<String>::new(), "{used}");
    }
}

#[test]
fn every_name_of_the_import_has_to_be_deferred() {
    let import = "import {A, B} from './a';";
    let source = app(import, "deferredImports: {b: [A]}", "@defer (name b) {<a-cmp/>}");
    assert_eq!(errors(&source), [stays(import)]);
    let source = app(import, "deferredImports: {b: [A], c: [B]}", "@defer (name b) {<a-cmp/>}");
    assert_eq!(errors(&source), Vec::<String>::new());
}

#[test]
fn an_import_that_stays_is_the_only_error() {
    let import = "import {A, B} from './a';";
    let config = "imports: [A], deferredImports: {b: [A]}";
    let source = app(import, config, "@defer (name c) {<a-cmp/>} <a-cmp/> <b #x #x></b>");
    assert_eq!(errors(&source), [stays(import)]);
}

#[test]
fn extends_uses_an_import_since_22_1_2() {
    let import = "import {A} from './a';";
    let source =
        app(import, "deferredImports: [A]", "@defer {<a-cmp/>}") + "class X extends A {}\n";
    assert_eq!(errors_with(&source, &version("22.1.0")), Vec::<String>::new());
    assert_eq!(errors_with(&source, &version("22.1.8")), [stays(import)]);
}

#[test]
fn a_class_of_imports_under_another_name_overlaps() {
    let template = "@defer (name b) {<a-cmp/>}";
    let eager_then = |imports: &str, config: &str| errors(&app(imports, config, template));
    let found = eager_then(
        "import {A} from './a';\nimport {Renamed} from './b';",
        "imports: [A], deferredImports: {b: [Renamed]}",
    );
    assert_eq!(found, [overlap("Renamed", "A")]);
    // Through an NgModule, and through a list.
    let found = eager_then(
        "import {M} from './a';\nimport {Renamed} from './b';",
        "imports: [M], deferredImports: {b: [Renamed]}",
    );
    assert_eq!(found, [overlap("Renamed", "A")]);
    let found = eager_then(
        "import {LIST} from './a';\nimport {Renamed} from './b';",
        "imports: [LIST], deferredImports: {b: [Renamed]}",
    );
    assert_eq!(found, [overlap("Renamed", "A")]);
    // Without a name for it in the field, the whole field is marked.
    let found = eager_then(
        "import {A} from './a';\nimport * as ns from './b';",
        "imports: [A], deferredImports: {b: [ns.Renamed]}",
    );
    assert_eq!(found, [overlap("{b: [ns.Renamed]}", "A")]);
}

#[test]
fn an_overlap_comes_with_the_errors_of_the_block_names() {
    let source = app(
        "import {A} from './a';\nimport {Renamed} from './b';",
        "imports: [A], deferredImports: {b: [Renamed]}",
        "@defer (name c) {<a-cmp/>} <b #x #x></b>",
    );
    let missing = "NG11101 {b: [Renamed]}: The 'name' parameter references block 'c' which is \
                   missing from '@Component.deferredImports'.";
    assert_eq!(errors(&source), [overlap("Renamed", "A"), missing.to_string()]);
}

#[test]
fn only_standalone_classes_can_be_deferred() {
    let source = app(
        "import {M, Plain} from './a';",
        "deferredImports: {b: [M], c: [Plain]}",
        "@defer (name b) {}",
    );
    let error = |marked: &str| {
        format!(
            "NG2022 {marked}: Component deferred imports must be standalone components, directives \
             or pipes."
        )
    };
    assert_eq!(errors(&source), [error("M"), error("Plain")]);
}

#[test]
fn a_use_outside_of_the_block_is_an_error() {
    let import = "import {A, B, P} from './a';";
    let config = "deferredImports: {b: [A, B], c: [P]}";
    let source = app(
        import,
        config,
        "@defer (name b) {<a-cmp b-dir/>} @placeholder {<a-cmp id=\"1\"/>} \
         @defer (name c) {{{1|p}} @defer (name b) {<a-cmp/>{{2|p}}}} <b b-dir>{{3|p}}</b>",
    );
    let directive = "NG8013 <b b-dir>: Directive 'B' (used on element 'b') was imported via \
                     `@Component.deferredImports`, but was used outside of a `@defer` block in a \
                     template. To fix this, either use the 'b' element inside of a `@defer` block \
                     or import 'B' using the `@Component.imports` field.";
    let pipe = "NG8012 p: Pipe 'p' was imported via `@Component.deferredImports`, but was used \
                outside of a `@defer` block in a template. To fix this, either use the 'p' pipe \
                inside of a `@defer` block or import this dependency using the \
                `@Component.imports` field.";
    assert_eq!(
        errors(&source),
        [component_use("<a-cmp id=\"1\"/>", "A", "a-cmp"), directive.to_string(), pipe.to_string()]
    );
}

#[test]
fn a_use_in_the_block_of_another_list_is_an_error() {
    let source = app(
        "import {A, B} from './a';",
        "deferredImports: {b: [A], c: [B]}",
        "@defer (name c) {<a-cmp/>}",
    );
    assert_eq!(
        errors(&source),
        ["NG8013 <a-cmp/>: Component 'A' (used as element 'a-cmp') was imported via \
          `@Component.deferredImports` under block 'b', but is used in a `@defer` block configured \
          for 'c'. To fix this, add 'A' to 'deferredImports.c'."]
    );
}

#[test]
fn uses_come_with_the_parse_errors_of_the_template() {
    let source =
        app("import {A} from './a';", "deferredImports: {b: [A]}", "<a-cmp/> <b #x #x></b>");
    let duplicate = "NG5002 #x: Reference \"#x\" is defined more than once";
    assert_eq!(errors(&source), [duplicate.to_string(), component_use("<a-cmp/>", "A", "a-cmp")]);
}

#[test]
fn template_bodies_are_checked_as_the_type_check_options_say() {
    let old = |options: TransformOptions| {
        let source = app(
            "import {A} from './a';",
            "deferredImports: [A]",
            "<ng-template><a-cmp/></ng-template> @if (true) {<a-cmp/>} @defer {<a-cmp/>}",
        );
        errors_with(&source, &options).len()
    };
    assert_eq!(old(version("21.2.0")), 0);
    let strict = TransformOptions { strict_templates: Some(true), ..version("21.2.0") };
    assert_eq!(old(strict), 2);
    let full = TransformOptions { full_template_type_check: true, ..version("21.2.0") };
    assert_eq!(old(full), 2);
    assert_eq!(old(version("22.1.0")), 2);
    let basic = TransformOptions { strict_templates: Some(false), ..version("22.1.0") };
    assert_eq!(old(basic), 0);
}

#[test]
fn before_22_2_an_element_gives_one_error() {
    let source = app(
        "import {A, B, P} from './a';",
        "deferredImports: [A, B, P]",
        "<a-cmp b-dir/>{{1|p}} @defer {<a-cmp/>{{2|p}}}",
    );
    let pipe = "NG8012 p: Pipe 'p' was imported  via `@Component.deferredImports`, but was used \
                outside of a `@defer` block in a template. To fix this, either use the 'p' pipe \
                inside of a `@defer` block or import this dependency using the \
                `@Component.imports` field.";
    // A pipe used eagerly once is reported everywhere.
    assert_eq!(
        errors_with(&source, &version("22.1.0")),
        [
            "NG8013 <a-cmp b-dir/>: Element 'a-cmp' contains a component or a directive that was \
             imported  via `@Component.deferredImports`, but the element itself is located outside \
             of a `@defer` block in a template. To fix this, either use the 'a-cmp' element inside \
             of a `@defer` block or import referenced component/directive dependency using the \
             `@Component.imports` field.",
            pipe,
            pipe,
        ]
    );
}

#[test]
fn a_const_list_gives_its_block_the_classes_eagerly() {
    let source = app(
        "import {A} from './a';\nconst LIST = [A];",
        "deferredImports: {b: LIST, ...{['c']: [LIST]}}",
        "@defer (name b) {<a-cmp/>} @defer (name c) {<a-cmp/>}",
    );
    let result = compile(&source, &TransformOptions::default());
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(result.code.contains("App_Defer_1_DepsFn = () =>[A]"), "{}", result.code);
    assert!(result.code.contains("ɵɵdefer(4,3,App_Defer_1_DepsFn)"), "{}", result.code);
    assert!(result.code.contains("import { A } from './a'") || result.code.contains("import {A}"));
}

#[test]
fn a_missing_template_comes_before_the_errors_of_the_imports() {
    let source = "import {Component} from '@angular/core';
@Component({selector: 'a-cmp', template: '', standalone: false}) export class A {}
@Component({selector: 'app', templateUrl: './app.html', imports: [A]}) export class App {}
@Component({selector: 'app2', template: '', styleUrl: './app.css', imports: [A]}) export class App2 {}
";
    let resources = ResolvedResources::default();
    let result = transform_angular_file(
        &Allocator::default(),
        "app.ts",
        source,
        Some(&TransformOptions::default()),
        Some(&resources),
    );
    let codes: Vec<_> =
        result.diagnostics.iter().filter_map(|error| error.code.number.as_deref()).collect();
    assert_eq!(codes, ["NG2008", "NG2008", "NG2011"]);
}
