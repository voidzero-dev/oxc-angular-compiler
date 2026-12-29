//! Which classes of `@Component.deferredImports` the function of each `@defer` block loads: those
//! that the block's own content uses, in ngtsc's order. Expected lists are ngtsc's, of 22.3.4
//! unless a test names a version.
#![cfg(feature = "cross_file_elision")]

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    AngularVersion, CompilationMode, TransformOptions, transform_angular_file,
};
use tempfile::TempDir;

const LIB: &str = "import {Component, Directive, Pipe} from '@angular/core';
@Component({selector: 'a-x', template: ''}) export class A {}
@Component({selector: 'b-x', template: ''}) export class B {}
@Directive({selector: '[d]'}) export class D {}
@Pipe({name: 'p'}) export class P { transform(x: any) { return x; } }
@Pipe({name: 'q'}) export class Q { transform(x: any) { return x; } }
@Directive({}) export class N {}
@Pipe({name: 'p'}) export class R { transform(x: any) { return x; } }
export const LIST = [P, B, A];
export {A as A2};
";

/// The output for `source` without whitespace and with `A~` for `import(\"./l\").then((m) => m.A)`.
fn compile(source: &str, mode: CompilationMode, version: &str) -> String {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("l.ts"), LIB).unwrap();
    let path = dir.path().join("app.ts");
    std::fs::write(&path, source).unwrap();
    let options = TransformOptions {
        cross_file_elision: true,
        resolve_imported_values: true,
        base_dir: Some(dir.path().to_path_buf()),
        compilation_mode: mode,
        angular_version: AngularVersion::parse(version),
        ..Default::default()
    };
    let path = path.to_string_lossy();
    let result = transform_angular_file(&Allocator::default(), &path, source, Some(&options), None);
    assert!(!result.has_errors(), "unexpected errors: {:?}", result.diagnostics);
    let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    let mut code = code.replace("/*@ts-ignore*/", "");
    for class in ["A", "B", "D", "P", "Q", "N", "R", "A2"] {
        let import = format!("import(\"./l\").then((m)=>m.{class})");
        code = code.replace(&import, &format!("{class}~"));
    }
    code
}

fn app(imports: &str, config: &str, template: &str) -> String {
    format!(
        "import {{Component}} from '@angular/core';\n{imports}\n@Component({{selector: 'app-a', \
         template: `{template}`, {config}}})\nexport class App {{}}\n"
    )
}

/// The functions of the blocks and the classes that `ɵsetClassMetadataAsync` waits for.
fn loaded(source: &str, version: &str) -> (String, String) {
    let field = |code: &str, name: &str, end: &str| {
        code.split_once(name)
            .and_then(|(_, rest)| rest.split_once(end))
            .map_or(String::new(), |(value, _)| value.to_string())
    };
    let partial = compile(source, CompilationMode::Partial, version);
    let functions = field(&partial, "deferBlockDependencies:[", "]})");
    let classes = field(&partial, "resolveDeferredDeps:()=>[", "],");
    // Full mode has the same functions.
    let full = compile(source, CompilationMode::Full, version);
    for function in functions.split_inclusive(']').filter(|function| function.contains('[')) {
        assert!(full.contains(function.trim_start_matches(',')), "{function} in {full}");
    }
    assert_eq!(field(&full, "ɵsetClassMetadataAsync(App,()=>[", "],"), classes);
    (functions, classes)
}

#[track_caller]
fn assert_loaded(source: &str, version: &str, functions: &str, classes: &str) {
    assert_eq!(loaded(source, version), (functions.to_string(), classes.to_string()), "{source}");
}

const ABDP: &str = "import {P, D, A, B} from './l';";

#[test]
fn a_block_loads_what_its_content_uses() {
    let config = "deferredImports: {m: [P, D, A, B]}";
    let source = app(ABDP, config, "@defer (name m) {<a-x d/>{{1 | p}}}");
    assert_loaded(&source, "22.3.4", "()=>[D~,A~,P~]", "D~,A~,P~,B~");
    // The order is that of the field, not of the block's list.
    let config = "deferredImports: {n: [P, B, A], m: [A, B], other: [D]}";
    let template = "@defer (name m) {<a-x/><b-x/> @defer (name n) {<b-x/>{{1 | p}}}}";
    assert_loaded(&app(ABDP, config, template), "22.3.4", "()=>[B~,A~],()=>[B~,P~]", "B~,A~,P~,D~");
}

/// The outer block would load the class that only the nested one waits for.
#[test]
fn a_class_of_a_nested_block_is_loaded_there() {
    let import = "import {A, B} from './l';";
    let config = "deferredImports: {m: [A, B]}";
    let template = "@defer (name m) {<a-x/> @defer (name m) {<b-x/>}}";
    assert_loaded(&app(import, config, template), "22.3.4", "()=>[A~],()=>[B~]", "A~,B~");
    let template = "@defer {<a-x/> @defer {<b-x/>}}";
    let source = app(import, "deferredImports: [A, B]", template);
    assert_loaded(&source, "21.2.0", "()=>[A~],()=>[B~]", "A~,B~");
    // What a nested block shows until then belongs to the outer one.
    let template = "@defer {<a-x/> @defer {<i></i>} @placeholder {<b-x/>}}";
    let source = app(import, "deferredImports: [B, A]", template);
    assert_loaded(&source, "21.2.0", "()=>[B~,A~],null", "B~,A~");
}

/// ngtsc's class metadata doesn't wait for such a class, and then fails to read its name, as the
/// import is gone.
#[test]
fn a_class_that_no_block_uses_is_not_loaded() {
    let import = "import {A, B} from './l';";
    for (config, version) in
        [("deferredImports: {m: [A, B]}", "22.3.4"), ("deferredImports: [A, B]", "21.2.0")]
    {
        let start = if version == "21.2.0" { "@defer" } else { "@defer (name m)" };
        let source = app(import, config, &format!("{start} {{<i></i>}}"));
        assert_loaded(&source, version, "", "A~,B~");
        let source = app(import, config, &format!("{start} {{<b-x/>}}"));
        assert_loaded(&source, version, "()=>[B~]", "B~,A~");
        assert!(!compile(&source, CompilationMode::Full, version).contains("from'./l'"));
    }
}

/// An array gives a block the classes of `imports` too, as does the component itself.
#[test]
fn an_array_adds_to_the_classes_of_imports() {
    let imports = "import {A, P} from './l';\nimport {B, D, Q} from './l';";
    let config = "imports: [Q, D, B], deferredImports: [P, A]";
    let source = app(imports, config, "@defer {<a-x d/><b-x/>{{1 | p | q}}}");
    assert_loaded(&source, "21.2.0", "()=>[A~,D~,B~,Q~,P~]", "A~,D~,B~,Q~,P~");
    assert_loaded(&source, "20.0.7", "()=>[P~,A~,Q~,D~,B~]", "P~,A~,Q~,D~,B~");
    let source = app(imports, config, "<b-x/> @defer {<a-x d/><b-x/>{{1 | p | q}}}");
    assert_loaded(&source, "21.2.0", "()=>[A~,D,B,Q,P~]", "A~,P~");
    let source = app("import {A} from './l';", "deferredImports: [A]", "@defer {<a-x/><app-a/>}");
    assert_loaded(&source, "21.2.0", "()=>[A~,App]", "A~");
}

/// Two names of one class are one class, and one that can't be read is always loaded.
#[test]
fn names_and_unknown_classes() {
    let import = "import {A as X, A as Y, B} from './l';";
    let config = "deferredImports: {m: [X, B, Y]}";
    let source = app(import, config, "@defer (name m) {<a-x/>}");
    assert_loaded(&source, "22.3.4", "()=>[A~]", "A~,A~,B~");
    let import = "import {A, B} from './l';\nimport {C} from './missing';";
    let config = "deferredImports: {m: [C, B, A]}";
    let source = app(import, config, "@defer (name m) {<a-x/>}");
    let unread = "import(\"./missing\").then((m)=>m.C)";
    assert_loaded(&source, "22.3.4", &format!("()=>[A~,{unread}]"), &format!("A~,{unread},B~"));
}

/// Of the names of a class the last one that is imported and in the field itself counts.
#[test]
fn a_class_is_loaded_by_its_last_name() {
    for (names, list, functions, classes) in [
        ("A, A2", "[A, A2]", "()=>[A2~]", "A2~,A~"),
        ("A, A2", "[A2, A]", "()=>[A~]", "A~,A2~"),
        ("A, A2, B", "[A, B, A2, A]", "()=>[A~,B~]", "A~,B~,A2~"),
        ("A", "[A, ns.A2]", "()=>[A~]", "A~"),
        ("A", "[ns.A2, A]", "()=>[A~]", "A~"),
        ("A, B", "[...ns.LIST, B, A]", "()=>[B~,A~]", "B~,A~"),
    ] {
        let import = format!("import {{{names}}} from './l';\nimport * as ns from './l';");
        let config = format!("deferredImports: {{m: {list}}}");
        let b = if list.contains('B') { "<b-x/>" } else { "" };
        let source = app(&import, &config, &format!("@defer (name m) {{<a-x/>{b}}}"));
        assert_loaded(&source, "22.3.4", functions, classes);
    }
}

/// The last pipe of a name counts. It has the place of the first one since v20.1.
#[test]
fn the_last_pipe_of_a_name_is_loaded() {
    for (list, functions, classes, old_functions) in [
        ("[P, R]", "()=>[R~]", "R~,P~", "()=>[R~]"),
        ("[R, P]", "()=>[P~]", "P~,R~", "()=>[P~]"),
        ("[P, Q, R]", "()=>[R~,Q~]", "R~,Q~,P~", "()=>[Q~,R~]"),
        ("[R, Q, P, Q]", "()=>[P~,Q~]", "P~,Q~,R~", "()=>[Q~,P~]"),
    ] {
        let (import, q) = if list.contains('Q') {
            ("import {P, R, Q} from './l';", "{{1 | q}}")
        } else {
            ("import {P, R} from './l';", "")
        };
        let template = format!("{{{q}{{{{1 | p}}}}}}");
        let config = format!("deferredImports: {{m: {list}}}");
        let source = app(import, &config, &format!("@defer (name m) {template}"));
        assert_loaded(&source, "22.3.4", functions, classes);
        let source =
            app(import, &format!("deferredImports: {list}"), &format!("@defer {template}"));
        assert_loaded(&source, "21.2.0", functions, classes);
        assert_eq!(loaded(&source, "19.2.17").0, old_functions, "{list}");
        // The import of the other one stays, and with it that of this one.
        let source = app(import, &format!("imports: {list}"), &format!("@defer {template}"));
        assert_loaded(&source, "22.3.4", &functions.replace('~', ""), "");
    }
}

/// No template uses a directive without a selector.
#[test]
fn a_directive_without_a_selector_is_not_loaded() {
    let config = "deferredImports: {m: [N, A]}";
    let source = app("import {A, N} from './l';", config, "@defer (name m) {<a-x/>}");
    assert_loaded(&source, "22.3.4", "()=>[A~]", "A~,N~");
    let source = app("import {N} from './l';", "deferredImports: [N]", "@defer {<a-x/>}");
    assert_loaded(&source, "21.2.0", "", "N~");
}
