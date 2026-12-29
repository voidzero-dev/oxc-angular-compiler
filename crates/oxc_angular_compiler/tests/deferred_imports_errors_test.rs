//! What ngtsc reports for the classes of `@Component.deferredImports`: an import that `@defer`
//! can't replace and a class that `imports` has too (NG8014), a class that can't be deferred
//! (NG2022), and a use outside of the `@defer` block (NG8012, NG8013). Expected errors are
//! ngtsc's, of 22.3.4 unless a test names a version.
#![cfg(feature = "cross_file_elision")]

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    AngularVersion, CompilationMode, ResolvedResources, TransformOptions, TransformResult,
    transform_angular_file,
};
use tempfile::TempDir;

const LIB: &str = "import {Component, Directive, NgModule, Pipe} from '@angular/core';
@Component({selector: 'a-cmp', template: ''}) export class A {}
@Directive({selector: '[b-dir]'}) export class B {}
@Pipe({name: 'p'}) export class P {transform(x: any) {return x}}
@NgModule({imports: [A], exports: [A]}) export class M {}
export class Plain {}
export const LIST = [A, [B]];
export const MIXED = [A, 1];
export const MODULES = [M];
export const VALUES = {of: A, text: 'a', list: [A]};
export const ON = true;
export function use() { return 1; }
";

fn compile(source: &str, options: &TransformOptions) -> TransformResult {
    let dir = TempDir::new().unwrap();
    for (name, text) in [
        ("a.ts", LIB),
        ("b.ts", "import {A} from './a';\nexport {A as Renamed};\nexport const MORE = [A];\n"),
    ] {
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
        "let a = {A};",
    ] {
        let source = format!("{}{used}\n", app(import, config, template));
        assert_eq!(errors(&source), Vec::<String>::new(), "{used}");
    }
}

/// The class has a namespace too: without one, TypeScript has an error for `import C = A.b`.
#[test]
fn an_alias_of_a_member_uses_the_import() {
    let import = "import {A} from './a';";
    for used in ["import C = A.b;", "export import C = A.b.c;", "import C = A;"] {
        let source =
            format!("{}{used}\n", app(import, "deferredImports: [A]", "@defer {<a-cmp/>}"));
        assert_eq!(errors_with(&source, &version("21.2.0")), [stays(import)], "{used}");
    }
}

/// The names of the module come before those of the file.
#[test]
fn a_declare_module_has_the_class_of_its_module() {
    let import = "import {A} from './a';";
    let source = app(import, "deferredImports: {b: [A]}", "@defer (name b) {<a-cmp/>}");
    let augments = |module: &str| {
        let used = format!("declare module '{module}' {{ interface I {{ [A.key]: 1 }} }}\n");
        errors(&format!("{source}{used}"))
    };
    for module in ["./a", "./a.js", "././a"] {
        assert_eq!(augments(module), Vec::<String>::new(), "{module}");
    }
    assert_eq!(augments("./other"), [stays(import)]);
}

#[test]
fn every_name_of_the_import_has_to_be_deferred() {
    let import = "import {A, B} from './a';";
    let source = app(import, "deferredImports: {b: [A]}", "@defer (name b) {<a-cmp/>}");
    assert_eq!(errors(&source), [stays(import)]);
    let source = app(import, "deferredImports: {b: [A], c: [B]}", "@defer (name b) {<a-cmp/>}");
    assert_eq!(errors(&source), Vec::<String>::new());
}

/// ngtsc knows a block by an identifier or a string.
#[test]
fn a_block_can_have_a_name_in_quotes() {
    let import = "import {A} from './a';";
    let template = "@defer (name b) {<a-cmp/>}";
    let used = |blocks: &str| app(import, &format!("deferredImports: {blocks}"), template) + "A;\n";
    assert_eq!(errors(&used("{'b': [A]}")), [stays(import)]);
    assert_eq!(errors(&used("{['b']: [A]}")), Vec::<String>::new());
}

#[test]
fn an_import_that_stays_is_the_only_error() {
    let import = "import {A, B} from './a';";
    let config = "imports: [A], deferredImports: {b: [A]}";
    let source = app(import, config, "@defer (name c) {<a-cmp/>} <a-cmp/> <b #x #x></b>");
    assert_eq!(errors(&source), [stays(import)]);
}

/// The use in the `imports` of a component before can be deferred too, unless only
/// `deferredImports` is.
#[test]
fn an_import_that_an_earlier_component_defers_stays_with_the_option() {
    let import = "import {A, B} from './a';";
    let source = format!(
        "import {{Component}} from '@angular/core';\n{import}
@Component({{template: '@defer {{<a-cmp/>}}', imports: [A]}}) export class First {{}}
@Component({{template: '@defer (name b) {{<i b-dir></i>}}', deferredImports: {{b: [B]}}}})
export class Second {{}}
"
    );
    assert_eq!(errors(&source), Vec::<String>::new());
    let options =
        TransformOptions { only_explicit_defer_dependency_imports: true, ..Default::default() };
    assert_eq!(errors_with(&source, &options), [stays(import)]);
}

#[test]
fn extends_uses_an_import_since_22_1_2() {
    let import = "import {A} from './a';";
    let source =
        app(import, "deferredImports: [A]", "@defer {<a-cmp/>}") + "class X extends A {}\n";
    for before in ["22.1.0", "22.2.0-next.1"] {
        assert_eq!(errors_with(&source, &version(before)), Vec::<String>::new(), "{before}");
    }
    for since in ["22.1.8", "22.2.0-next.2"] {
        assert_eq!(errors_with(&source, &version(since)), [stays(import)], "{since}");
    }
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
    // Through what is computed from another file.
    for imports in [
        "[...LIST]",
        "[...lib.LIST]",
        "[VALUES.list]",
        "[...MODULES]",
        "lib.VALUES.list",
        "[ON && A]",
        "ON ? LIST : []",
    ] {
        let found = eager_then(
            "import {LIST, MODULES, VALUES, ON} from './a';\nimport * as lib from './a';\n\
             import {A} from './a';\nimport {Renamed} from './b';",
            &format!("imports: {imports}, deferredImports: {{b: [Renamed]}}"),
        );
        assert_eq!(found, [overlap("Renamed", "A")], "{imports}");
    }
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

/// The code of a component without errors, without white space.
fn code(source: &str, options: &TransformOptions) -> String {
    let result = compile(source, options);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    result.code.split_whitespace().collect()
}

#[test]
fn a_list_of_another_file_gives_its_block_the_classes_eagerly() {
    let template = "@defer (name b) {<a-cmp b-dir/>}";
    for (import, list) in [
        ("import {LIST} from './a';", "LIST"),
        ("import {LIST} from './a';", "[LIST]"),
        ("import {LIST as L} from './a';", "[...L]"),
        ("import * as a from './a';", "a.LIST"),
        ("import {LIST} from './a';\nconst MINE = [LIST];", "MINE"),
    ] {
        let source = app(import, &format!("deferredImports: {{b: {list}}}"), template);
        for compilation_mode in [CompilationMode::Full, CompilationMode::Partial] {
            let options = TransformOptions { compilation_mode, ..TransformOptions::default() };
            let code = code(&source, &options);
            assert!(code.contains("import*asi1from'./a';"), "{code}");
            assert!(code.contains("()=>[i1.A,i1.B]"), "{code}");
        }
    }
    // A class that the list itself names is lazy.
    let source = app(
        "import {MORE} from './b';\nimport {P} from './a';",
        "deferredImports: {b: [...MORE, P]}",
        "@defer (name b) {<a-cmp>{{1 | p}}</a-cmp>}",
    );
    let code = code(&source, &TransformOptions::default());
    assert!(code.contains("()=>[i1.A,/*@ts-ignore*/import(\"./a\").then((m)=>m.P)]"), "{code}");
}

#[test]
fn a_list_before_22_2_gives_each_block_the_classes_eagerly() {
    let template = "@defer {<a-cmp b-dir/>} @defer {<a-cmp b-dir></a-cmp>}";
    for (import, list, classes) in [
        ("import {LIST} from './a';", "LIST", "i1.A,i1.B"),
        ("import {LIST} from './a';", "[...LIST]", "i1.A,i1.B"),
        ("import {A} from './a';\nconst MINE = [A];", "MINE", "A"),
        ("import * as a from './a';", "[a.A, a.B]", "a.A,a.B"),
    ] {
        let source = app(import, &format!("deferredImports: {list}"), template);
        let full = code(&source, &version("21.2.0"));
        assert!(full.contains(&format!("constApp_Defer_1_DepsFn=()=>[{classes}];")), "{full}");
        assert!(full.contains("ɵɵdefer(4,3,App_Defer_1_DepsFn)"), "{full}");
        let partial =
            TransformOptions { compilation_mode: CompilationMode::Partial, ..version("21.2.0") };
        let partial = code(&source, &partial);
        let blocks = format!("deferBlockDependencies:[()=>[{classes}],()=>[{classes}]]");
        assert!(partial.contains(&blocks), "{partial}");
    }
}

#[test]
fn what_a_list_of_another_file_has_wrong() {
    for (list, error) in [
        (
            "LIST",
            "NG1010 LIST: 'deferredImports' must be an object mapping block names to dependency \
             arrays. Value is of type '[A, Array]'.",
        ),
        (
            "{b: MIXED}",
            "NG1010 MIXED: 'imports' must be an array of components, directives, pipes, or \
             NgModules. Value is of type '[A, number]'.",
        ),
        (
            "{b: MODULES}",
            "NG2022 {b: MODULES}: Component deferred imports must be standalone components, \
             directives or pipes.",
        ),
    ] {
        let source = app(
            "import {LIST, MIXED, MODULES} from './a';",
            &format!("deferredImports: {list}"),
            "@defer (name b) {<a-cmp/>}",
        );
        assert_eq!(errors(&source), [error]);
    }
}

/// A class or another value of a file where ngtsc wants an array, also in `imports`.
#[test]
fn a_class_is_no_list() {
    const IMPORTS: &str =
        "'imports' must be an array of components, directives, pipes, or NgModules.";
    const BLOCKS: &str =
        "'deferredImports' must be an object mapping block names to dependency arrays.";
    let import = "import {forwardRef} from '@angular/core';\nimport {A, Plain, use, VALUES} from \
                  './a';\nimport * as a from './a';";
    let error = |marked: &str, expected: &str, value: &str| {
        format!("NG1010 {marked}: {expected} Value is {value}.")
    };
    for (value, is) in [
        ("A", "a reference to 'A'"),
        ("a.A", "a reference to 'A'"),
        ("Plain", "a reference to 'Plain'"),
        ("use", "a reference to 'use'"),
        ("VALUES.of", "a reference to 'A'"),
        ("forwardRef(() => A)", "a reference to 'A'"),
        ("App", "a reference to 'App'"),
        ("VALUES.text", "of type 'string'"),
    ] {
        let source = app(import, &format!("deferredImports: {value}"), "");
        assert_eq!(errors(&source), [error(value, BLOCKS, is)]);
        let older = "'deferredImports' must be an array of components, directives, or pipes.";
        assert_eq!(errors_with(&source, &version("21.2.0")), [error(value, older, is)]);

        let source =
            app(import, &format!("deferredImports: {{b: {value}}}"), "@defer (name b) {<i></i>}");
        assert_eq!(errors(&source), [error(value, IMPORTS, is)]);

        let source = app(import, &format!("imports: {value}"), "");
        assert_eq!(errors(&source), [error(value, IMPORTS, is)]);
    }
    // Inside of a value too, `forwardRef` is the class.
    let source = app(import, "deferredImports: [forwardRef(() => A)]", "");
    let is = "of type '[A]'";
    assert_eq!(errors(&source), [error("[forwardRef(() => A)]", BLOCKS, is)]);
    let source = app(import, "deferredImports: {b: forwardRef(() => A)}", "");
    let older = "'deferredImports' must be an array of components, directives, or pipes.";
    let is = "of type '{ b: A }'";
    let expected = [error("{b: forwardRef(() => A)}", older, is)];
    assert_eq!(errors_with(&source, &version("21.2.0")), expected);
    for value in ["a.LIST", "LIST", "VALUES.list"] {
        let import = "import {LIST, VALUES} from './a';\nimport * as a from './a';";
        assert_eq!(errors(&app(import, &format!("imports: {value}"), "")), [""; 0]);
    }
}

/// They are left out with a warning.
#[test]
fn deferred_imports_that_cannot_be_read_have_no_error() {
    let import = "import {BLOCKS} from './missing';\nimport {A} from './a';";
    for (value, warned) in [
        ("BLOCKS", true),
        ("EXTRA", true),
        ("EXTRA ? {b: [A]} : {}", true),
        ("{b: BLOCKS}", true),
        ("{b: [...BLOCKS]}", true),
        ("{b: [A, ...(EXTRA ? BLOCKS : [])]}", true),
        ("{b: [BLOCKS]}", false),
        ("{b: [A]}", false),
    ] {
        let config = format!("deferredImports: {value}");
        let result = compile(
            &app(import, &config, "@defer (name b) {<a-cmp/>}"),
            &TransformOptions::default(),
        );
        assert!(!result.has_errors(), "{value}: {:?}", result.diagnostics);
        let expected = if warned { &["@Component.deferredImports depends on "][..] } else { &[] };
        let found: Vec<_> = result.diagnostics.iter().map(|d| d.message.to_string()).collect();
        assert!(
            found.len() == expected.len()
                && found.iter().zip(expected).all(|(found, start)| found.starts_with(start)),
            "{value}: {found:?}"
        );
    }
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
