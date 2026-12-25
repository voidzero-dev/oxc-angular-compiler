//! Decorators whose values need themselves: `const L1 = [...L2]; const L2 = [...L1];`. ngtsc's
//! evaluator overflows its stack on them (`RangeError: Maximum call stack size exceeded`), and
//! TypeScript reports TS2448 or TS7022. Here each compilation ends, with an error or, in JIT mode,
//! where ngtsc doesn't evaluate the decorators, with a warning.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    CompilationMode, ComponentHmrUpdateInput, TransformOptions, compile_component_hmr_update,
    extract_component_resource_urls, transform_angular_file,
};
use oxc_diagnostics::Severity;

const IMPORTS: &str = "import {Component, Directive, NgModule, Pipe, Injectable, Input, ViewChild, forwardRef} from '@angular/core';\n";

/// `shape(i, j)` for each of the `steps`, where `j` is the step after `i`, and the first after the
/// last.
fn chain(steps: usize, shape: impl Fn(usize, usize) -> String) -> String {
    (1..=steps).map(|i| shape(i, i % steps + 1) + "\n").collect()
}

/// Declarations of `steps` values that lead to each other and hold `item`, and the first value.
fn values(steps: usize, item: &str) -> Vec<(&'static str, String, &'static str)> {
    let c = |shape: &dyn Fn(usize, usize) -> String| chain(steps, shape);
    vec![
        ("spread", c(&|i, j| format!("const L{i}: any = [...L{j}, {item}];")), "L1"),
        ("spread twice", c(&|i, j| format!("const L{i}: any = [...L{j}, ...L{j}];")), "L1"),
        ("entry", c(&|i, j| format!("const L{i}: any = [L{j}, {item}];")), "[L1]"),
        ("alias", c(&|i, j| format!("const L{i}: any = L{j};")), "L1"),
        ("cast", c(&|i, j| format!("const L{i}: any = [...(L{j} as any)!, {item}];")), "L1"),
        ("condition", c(&|i, j| format!("const L{i}: any = L{j} ? [{item}] : [];")), "L1"),
        ("index", c(&|i, j| format!("const L{i}: any = [[...L{j}[0], {item}]];")), "L1[0]"),
        ("property", c(&|i, j| format!("const L{i}: any = {{l: [...L{j}.l, {item}]}};")), "L1.l"),
        ("key", c(&|i, j| format!("const L{i}: any = {{l: [...L{j}['l']]}};")), "L1['l']"),
        (
            "object spread",
            c(&|i, j| format!("const L{i}: any = {{...L{j}, l: [{item}]}};")),
            "L1.l",
        ),
        (
            "destructured",
            c(&|i, j| format!("const {{l: L{i}}}: any = {{l: [...L{j}, {item}]}};")),
            "L1",
        ),
        ("shorthand", c(&|i, j| format!("const {{L{j}: L{i}}}: any = {{L{j}}};")), "L1"),
        (
            "destructured array",
            c(&|i, j| format!("const [L{i}]: any = [[...L{j}, {item}]];")),
            "L1",
        ),
        (
            "function",
            c(&|i, j| format!("function f{i}(): any {{ return [...f{j}(), {item}]; }}")),
            "f1()",
        ),
        (
            "function twice",
            c(&|i, j| format!("function f{i}(): any {{ return [...f{j}(), ...f{j}()]; }}")),
            "f1()",
        ),
        (
            "argument",
            c(&|i, j| format!("function f{i}(x: any): any {{ return f{j}([...x, {item}]); }}")),
            "f1([])",
        ),
        (
            "static",
            c(&|i, j| format!("class K{i} {{ static l: any = [...K{j}.l, {item}]; }}")),
            "K1.l",
        ),
        (
            "static twice",
            c(&|i, j| format!("class K{i} {{ static l: any = [...K{j}.l, ...K{j}.l]; }}")),
            "K1.l",
        ),
        ("concat", c(&|i, j| format!("const L{i}: any = [{item}].concat(L{j});")), "L1"),
        (
            "forwardRef",
            c(&|i, j| format!("const L{i}: any = [forwardRef(() => L{j}), {item}];")),
            "L1",
        ),
        ("alias of a namespace", c(&|i, j| format!("import N{i} = N{j};")), "(N1 as any).l"),
        (
            "empty lists",
            c(&|i, j| format!("const L{i}: any = [...E, ...L{j}, ...E];")) + "const E: any = [];\n",
            "L1",
        ),
    ]
}

/// The place of a value in a decorator, for `$`, and what a list there holds.
const FIELDS: &[(&str, &str)] = &[
    ("@Component({selector: 'a-a', template: '<p></p>', imports: $}) export class A {}", "D"),
    (
        "@Component({selector: 'a-a', template: '<p></p>', imports: [$, ...$]}) export class A {}",
        "D",
    ),
    (
        "@Component({selector: 'a-a', template: '@defer { <p d></p> }', deferredImports: $}) export class A {}",
        "D",
    ),
    ("@Component({selector: 'a-a', template: '', hostDirectives: $}) export class A {}", "D"),
    ("@Component({selector: 'a-a', template: '', providers: $}) export class A {}", "D"),
    ("@Component({selector: 'a-a', template: '', viewProviders: [...$]}) export class A {}", "D"),
    ("@Component({selector: 'a-a', template: '', styles: $}) export class A {}", "'a{}'"),
    ("@Component({selector: 'a-a', template: '', styleUrls: $}) export class A {}", "'a.css'"),
    ("@Component({selector: 'a-a', template: '', animations: $}) export class A {}", "D"),
    ("@Component({selector: $, template: ''}) export class A {}", "'a-a'"),
    ("@Component({selector: 'a-a', template: $}) export class A {}", "'a'"),
    ("@Component({selector: 'a-a', templateUrl: $}) export class A {}", "'a.html'"),
    ("@Component({selector: 'a-a', template: '', encapsulation: $}) export class A {}", "2"),
    ("@Directive({selector: '[a]', inputs: $}) export class A { a: any; }", "'a'"),
    ("@Directive({selector: '[a]', host: $}) export class A {}", "'a'"),
    ("@Directive({selector: '[a]', queries: {q: new ViewChild($)}}) export class A {}", "'a'"),
    ("@Directive({selector: '[a]'}) export class A { @Input($) a: any; }", "'a'"),
    (
        "@Directive({selector: '[a]'}) export class A { @Input({alias: 'b', transform: $}) a: any; }",
        "'a'",
    ),
    ("@Directive({selector: '[a]'}) export class A { @ViewChild($) a: any; }", "'a'"),
    ("@Pipe({name: $}) export class A { transform() {} }", "'a'"),
    ("@NgModule({declarations: $}) export class A {}", "D"),
    ("@NgModule({imports: $}) export class A {}", "D"),
    ("@NgModule({imports: [D], exports: $}) export class A {}", "D"),
    ("@NgModule({bootstrap: $, providers: [$], schemas: $}) export class A {}", "D"),
];

fn cases(steps: usize) -> impl Iterator<Item = (String, String)> {
    FIELDS.iter().flat_map(move |(field, item)| {
        values(steps, item).into_iter().map(move |(shape, declarations, value)| {
            let class = field.replace('$', value);
            let source = format!(
                "{IMPORTS}@Directive({{selector: '[d]'}}) export class D {{}}\n{declarations}{class}\n"
            );
            (format!("{shape}, {steps} steps, {field}"), source)
        })
    })
}

fn diagnostics(path: &str, source: &str, options: &TransformOptions) -> Vec<(Severity, String)> {
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, path, source, Some(options), None);
    result.diagnostics.into_iter().map(|d| (d.severity, d.message.to_string())).collect()
}

/// All shapes of 2 steps, and those that `is_known` takes of 1, 3 and 4, but not what waits in a
/// `forwardRef` that is not looked into.
fn all_cases(is_known: impl Fn(&str) -> bool) -> impl Iterator<Item = (String, String)> {
    let others = [1, 3, 4].into_iter().flat_map(cases).filter(move |(name, _)| is_known(name));
    cases(2).chain(others).filter(|(name, _)| !waits(name))
}

/// ngtsc evaluates these fields without its forward-ref resolver.
fn waits(name: &str) -> bool {
    let fields = ["providers: ", "viewProviders: ", "animations: "];
    name.starts_with("forwardRef,")
        && fields.iter().any(|field| name.contains(field))
        && !name.contains("schemas: ")
}

#[test]
fn a_forward_ref_in_providers_is_not_looked_into() {
    for (name, source) in cases(2).filter(|(name, _)| waits(name)) {
        let found = diagnostics("a.ts", &source, &TransformOptions::default());
        assert!(found.is_empty(), "{name}: {found:?}");
    }
}

/// Those of `cases` without a diagnostic that `is_told` takes.
fn silent(
    cases: impl Iterator<Item = (String, String)>,
    options: &TransformOptions,
    is_told: impl Fn(Severity) -> bool,
) -> Vec<String> {
    let silent = cases.filter(|(_, source)| {
        !diagnostics("a.ts", source, options).iter().any(|(severity, _)| is_told(*severity))
    });
    silent.map(|(name, _)| name).collect()
}

#[test]
fn a_value_that_needs_itself_is_an_error() {
    let cases = all_cases(|name| {
        ["spread,", "shorthand,", "static,"].iter().any(|shape| name.starts_with(shape))
    });
    let is_error = |severity| severity == Severity::Error;
    let silent = silent(cases, &TransformOptions::default(), is_error);
    assert!(silent.is_empty(), "{silent:#?}");
}

#[test]
fn a_value_that_needs_itself_is_an_error_in_partial_mode() {
    let options =
        TransformOptions { compilation_mode: CompilationMode::Partial, ..Default::default() };
    let cases = all_cases(|name| name.starts_with("spread,"))
        .filter(|(name, _)| name.starts_with("spread") || name.starts_with("static"));
    let silent = silent(cases, &options, |severity| severity == Severity::Error);
    assert!(silent.is_empty(), "{silent:#?}");
}

#[test]
fn jit_mode_tells_of_a_value_that_needs_itself() {
    let options = TransformOptions { jit: true, ..Default::default() };
    let silent = silent(all_cases(|name| name.starts_with("spread,")), &options, |_| true);
    assert!(silent.is_empty(), "{silent:#?}");
}

/// These have no diagnostics of their own, or report what only the whole file tells elsewhere.
#[test]
fn the_other_entries_end_for_a_value_that_needs_itself() {
    let input = ComponentHmrUpdateInput {
        class_name: "A",
        source_fingerprint: None,
        compiled_class_names: None,
    };
    for (name, source) in cases(1) {
        let allocator = Allocator::default();
        extract_component_resource_urls(&allocator, "a.ts", &source, None);
        let update = compile_component_hmr_update(&allocator, "a.ts", &source, &input, None, None);
        if source.contains("@Component") && !waits(&name) {
            assert!(!update.diagnostics.is_empty(), "{source}");
        }
    }
}

#[test]
fn a_list_behind_many_others_is_read() {
    for steps in [3, 20, 400] {
        let lists = chain(steps, |i, next| {
            format!(
                "const L{i}: any = [{}];",
                if next > i { format!("...L{next}") } else { "D".into() }
            )
        });
        let source = format!(
            "{IMPORTS}@Directive({{selector: '[d]'}}) export class D {{}}\n\
             {lists}@Component({{selector: 'a-a', template: '<p d></p>', imports: L1}}) \
             export class A {{}}\n"
        );
        let options =
            TransformOptions { compilation_mode: CompilationMode::Partial, ..Default::default() };
        let allocator = Allocator::default();
        let result = transform_angular_file(&allocator, "a.ts", &source, Some(&options), None);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let code: String = result.code.split_whitespace().collect();
        assert!(code.contains("dependencies:[{kind:\"directive\",type:D,"), "{steps} {code}");
    }
}

#[cfg(feature = "cross_file_elision")]
mod files {
    use super::*;
    use oxc_angular_compiler::parser::on_large_stack;
    use tempfile::TempDir;

    /// What the decorators of `a.ts` and the module `i` of `steps` declare, where `j` is the
    /// module after `i`, and the first after the last.
    type Shape = (&'static str, &'static str, fn(usize, &str) -> String);

    const SHAPES: &[Shape] = &[
        ("import {L} from './f1';", "L", |j, item| {
            format!("import {{L as M}} from './f{j}';\nexport const L: any = [...M, {item}];\n")
        }),
        ("import {L} from './f1';", "L", |j, item| {
            format!(
                "import {{L as M}} from './f{j}';\nexport const L: any = [...M, ...M, {item}];\n"
            )
        }),
        ("import {L} from './f1';", "L", |j, _| {
            format!("import {{L as M}} from './f{j}';\nexport const L: any = M;\n")
        }),
        ("import {L} from './f1';", "L", |j, _| format!("export {{L}} from './f{j}';\n")),
        ("import L from './f1';", "L", |j, item| {
            format!("import M from './f{j}';\nexport default [...(M as any), {item}];\n")
        }),
        ("import * as ns from './f1';", "ns.L", |j, item| {
            format!("import * as m from './f{j}';\nexport const L: any = [...m.L, {item}];\n")
        }),
        ("import {K} from './f1';", "K.l", |j, item| {
            format!(
                "import {{K as M}} from './f{j}';\n\
                 export class K {{ static l: any = [...M.l, {item}]; }}\n"
            )
        }),
        ("import {f} from './f1';", "f()", |j, item| {
            format!(
                "import {{f as g}} from './f{j}';\n\
                 export function f(): any {{ return [...g(), {item}]; }}\n"
            )
        }),
        ("import {f} from './f1';", "f()", |j, _| {
            format!(
                "import {{f as g}} from './f{j}';\n\
                 export function f(): any {{ return [...g(), ...g()]; }}\n"
            )
        }),
    ];

    const FIELDS: &[(&str, &str)] = &[
        ("@Component({selector: 'a-a', template: '<p></p>', imports: $}) export class A {}", "T"),
        ("@Component({selector: 'a-a', template: '', styles: $}) export class A {}", "'a{}'"),
        ("@Component({selector: $, template: ''}) export class A {}", "'a'"),
        ("@Directive({selector: '[a]', inputs: $}) export class A {}", "'a'"),
        ("@NgModule({imports: $}) export class A {}", "T"),
        ("@NgModule({imports: [T], exports: [$]}) export class A {}", "T"),
    ];

    /// The diagnostics of `a.ts`, next to `files`.
    fn compile(files: &[(String, String)], source: &str, mode: CompilationMode) -> Vec<String> {
        let dir = TempDir::new().unwrap();
        for (name, text) in files {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        let path = dir.path().join("a.ts");
        std::fs::write(&path, source).unwrap();
        let options = TransformOptions {
            cross_file_elision: true,
            resolve_imported_values: true,
            declaration: true,
            compilation_mode: mode,
            base_dir: Some(dir.path().to_path_buf()),
            ..Default::default()
        };
        // Functions that call each other nest deep before they are given up.
        let found = || diagnostics(path.to_str().unwrap(), source, &options);
        let found = on_large_stack(found).unwrap().into_iter();
        found.filter(|(severity, _)| *severity == Severity::Error).map(|(_, text)| text).collect()
    }

    /// The modules `f1.ts` to `f{steps}.ts`.
    fn modules(steps: usize, module: impl Fn(usize) -> String) -> Vec<(String, String)> {
        (1..=steps).map(|i| (format!("f{i}.ts"), module(i))).collect()
    }

    /// Two ways lead from each module to the next one, and none to `T`.
    #[test]
    fn modules_that_double_are_read_once() {
        const STEPS: usize = 40;
        let next = |i| format!("export * from './f{0}';\nexport * from './g{0}';\n", i % STEPS + 1);
        let mut files = modules(STEPS, next);
        files.extend((1..=STEPS).map(|i| (format!("g{i}.ts"), next(i))));
        let transform = "import {T} from './f1';\nexport function to(v: T): any { return v; }\n";
        files.push(("to.ts".into(), transform.into()));
        let source = format!(
            "{IMPORTS}import {{to}} from './to';\n@Directive({{selector: '[a]'}}) \
             export class A {{ @Input({{transform: to}}) a: any; }}\n"
        );
        compile(&files, &source, CompilationMode::Partial);
    }

    #[test]
    fn a_value_that_needs_itself_through_other_files_is_an_error() {
        for steps in 1..=4 {
            for (import, value, module) in SHAPES {
                // A call is given up after 500 others: one field is enough.
                let fields = if *value == "f()" { &FIELDS[steps..=steps] } else { FIELDS };
                for (field, item) in fields {
                    let mut files = modules(steps, |i| {
                        format!("import {{T}} from './t';\n{}", module(i % steps + 1, item))
                    });
                    let t = "import {Directive} from '@angular/core';\n\
                             @Directive({selector: '[t]'}) export class T {}\n";
                    files.push(("t.ts".into(), t.into()));
                    let class = field.replace('$', value);
                    let source = format!("{IMPORTS}import {{T}} from './t';\n{import}\n{class}\n");
                    let found = compile(&files, &source, CompilationMode::Full);
                    let name = format!("{steps} steps of {}\n{source}", module(1, item));
                    assert!(!found.is_empty(), "{name}");
                }
            }
        }
    }
}

/// A namespace without values, or an alias of itself, isn't evaluated: ngtsc tells what it can't
/// read, and where.
#[test]
fn an_alias_of_itself_has_no_value() {
    const CAST: &str = "Unable to evaluate this expression statically.";
    let cases: [(&str, &str, &[&str], &[&str]); 4] = [
        (
            "namespace N { export type T = string }",
            "[(N as any).l]",
            &["(N as any).l", "N as any", "N"],
            &[CAST, "Unknown reference."],
        ),
        (
            "import N1 = N2; import N2 = N1;",
            "[(N1 as any).l]",
            &["(N1 as any).l", "N1 as any", "N1"],
            &[CAST, "Unknown reference."],
        ),
        (
            "namespace N1 { export import l = N2.l; } namespace N2 { export import l = N1.l; }",
            "N1.l",
            &["N1.l", "N1.l"],
            &["Unable to evaluate statically."],
        ),
        (
            "namespace Z { export import N1 = Z.N2; export import N2 = Z.N1; }",
            "Z.N1.l",
            &["Z.N1.l", "Z.N1"],
            &["Unable to evaluate statically."],
        ),
    ];
    for (declarations, value, places, reasons) in cases {
        let source = format!(
            "{IMPORTS}{declarations}\n\
             @Component({{selector: 'a-a', template: '', imports: {value}}}) export class A {{}}\n"
        );
        let allocator = Allocator::default();
        let result = transform_angular_file(&allocator, "a.ts", &source, None, None);
        let [error] = &result.diagnostics[..] else { panic!("{source}{:?}", result.diagnostics) };
        let labels = &error.labels;
        let found: Vec<_> = labels.iter().map(|label| label.span().source_text(&source)).collect();
        assert_eq!(found, places, "{source}");
        let found: Vec<_> = labels.iter().filter_map(|label| label.label()).collect();
        assert_eq!(found, reasons, "{source}");
        assert!(error.message.starts_with("'imports' must be an array of"), "{}", error.message);
        assert!(error.message.ends_with("Value could not be determined statically."), "{source}");
    }
}
