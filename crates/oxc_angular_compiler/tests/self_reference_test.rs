//! Decorators whose values need themselves: `const L1 = [...L2]; const L2 = [...L1];`. ngtsc's
//! evaluator overflows its stack on them (`RangeError: Maximum call stack size exceeded`), and
//! TypeScript reports TS2448 or TS7022. Here each compilation ends, with an error or, in JIT mode,
//! where ngtsc doesn't evaluate the decorators, with a warning when the module fails as it runs.

use oxc_allocator::Allocator;
use oxc_angular_compiler::parser::on_large_stack;
use oxc_angular_compiler::{
    AngularVersion, CompilationMode, ComponentHmrUpdateInput, TransformOptions,
    compile_component_hmr_update, extract_component_resource_urls, transform_angular_file,
};
use oxc_diagnostics::Severity;

const RANGE_ERROR: &str = "RangeError: Maximum call stack size exceeded";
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

/// All shapes of 2 steps, and those that `is_known` takes of 1, 3 and 4, but not what ngtsc has no
/// error for, like what waits in a `forwardRef` that is not looked into.
fn all_cases(is_known: impl Fn(&str) -> bool) -> impl Iterator<Item = (String, String)> {
    let others = [1, 3, 4].into_iter().flat_map(cases).filter(move |(name, _)| is_known(name));
    cases(2).chain(others).filter(|(name, _)| !is_fine(name))
}

/// ngtsc evaluates `providers` without its forward-ref resolver. An alias of itself ends, with no
/// value (TypeScript has TS2303 for it), which these fields can have.
fn is_fine(name: &str) -> bool {
    let is_alias = name.starts_with("alias of a namespace,");
    let mut fields = vec!["providers: ", "viewProviders: ", "animations: "];
    if is_alias {
        fields.push("ViewChild($)");
    }
    (is_alias || name.starts_with("forwardRef,"))
        && fields.iter().any(|field| name.contains(field))
        && !name.contains("schemas: ")
}

#[test]
fn a_value_that_ngtsc_does_not_need_is_no_error() {
    for (name, source) in cases(2).filter(|(name, _)| is_fine(name)) {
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

/// What the module throws when it runs, and where in the decorator. A `forwardRef` waits, and an
/// alias of itself is a type for the emitted code.
#[test]
fn jit_mode_tells_of_a_value_that_needs_itself() {
    let options = TransformOptions { jit: true, ..Default::default() };
    for (name, source) in all_cases(|name| name.starts_with("spread,")) {
        let found = diagnostics("a.ts", &source, &options);
        if name.starts_with("forwardRef,") || name.starts_with("alias of a namespace,") {
            assert_eq!(found, [], "{name}");
            continue;
        }
        let [(Severity::Warning, message)] = &found[..] else { panic!("{name}: {found:?}") };
        let is_call = ["function", "argument"].iter().any(|shape| name.starts_with(shape));
        if is_call {
            assert_eq!(message, RANGE_ERROR, "{name}");
        } else {
            assert!(message.starts_with("ReferenceError: Cannot access '"), "{name}: {message}");
        }
    }
}

/// The messages are those that Node.js 22 has for the compiled module or, for the parameter of a
/// constructor, when Angular reads it. ngtsc's evaluator has no value for the first nine, or doesn't
/// end.
#[test]
fn jit_mode_tells_only_what_fails_at_run_time() {
    let cannot_access =
        |name: &str| Some(format!("ReferenceError: Cannot access '{name}' before initialization"));
    let cases = [
        ("enum E { A = 1, B = E.A }", "E.B", None),
        ("enum E { A = 'a', B = `${E.A}b` }", "[E, E.B]", None),
        ("const L: any = [forwardRef(() => L), D];", "L", None),
        ("const L: any = () => [L, D];", "L", None),
        ("const L: any = true ? [D] : [...L];", "L", None),
        ("const L: any = [D] || [...L];", "L", None),
        ("var L: any = [...(L ?? []), D];", "L", None),
        ("namespace N { export const L: any = [N.L, D]; }", "N.L", None),
        ("class K { static l: any = [K.l, D]; }", "K.l", None),
        ("function f(n: number): any { return n ? [D, ...f(n - 1)] : []; }", "f(400)", None),
        ("function f(L: any): any { return [...L]; }\nconst L: any = f([D]);", "L", None),
        ("const L: any = {l: {get l(): any { return L; }}};", "L.l", None),
        ("const L: any = [L, D];", "L", cannot_access("L")),
        ("const L: any = {l: D, m: L.l};", "L", cannot_access("L")),
        ("const L: any = [M]; const M: any = [N]; const N: any = [L];", "N", cannot_access("M")),
        ("let L: any = L ? [D] : [];", "L", cannot_access("L")),
        ("const f = 1, L: any = [L as any, f];", "L", cannot_access("L")),
        ("class K { static l: any = [J.l]; } class J { static l: any = [K.l]; }", "K.l", {
            cannot_access("J")
        }),
        ("function f(): any { return [f()]; }", "f()", Some(RANGE_ERROR.to_string())),
        ("function f(x: any = f()): any { return x; }", "f()", Some(RANGE_ERROR.to_string())),
        ("function f(x: any = f()): any { return x; }", "f(1)", None),
        ("function f(): any { return L; } const L: any = [f()];", "f()", cannot_access("L")),
    ];
    for (declarations, value, expected) in cases {
        for (decorator, member) in [
            ("@Component({selector: 'a-a', template: '', imports: $})", ""),
            ("@Directive({selector: '[a]'})", "@Input({transform: $} as any) a: any;"),
            ("@Injectable()", "constructor(@Inject($) a: any) {}"),
        ] {
            let source = format!(
                "{IMPORTS}import {{Inject}} from '@angular/core';\n\
                 @Directive({{selector: '[d]'}}) export class D {{}}\n{declarations}\n\
                 {}\nexport class A {{ {} }}\n",
                decorator.replace('$', value),
                member.replace('$', value),
            );
            let allocator = Allocator::default();
            let options = TransformOptions { jit: true, ..Default::default() };
            let result = transform_angular_file(&allocator, "a.ts", &source, Some(&options), None);
            let found: Vec<_> =
                result.diagnostics.iter().map(|d| (d.severity, d.message.to_string())).collect();
            let expected = expected.clone().map(|message| (Severity::Warning, message));
            assert_eq!(found, Vec::from_iter(expected), "{source}");
            for warning in &result.diagnostics {
                let at = warning.labels[0].span().source_text(&source);
                assert!(at.contains(value), "{at}: {source}");
            }
        }
    }
}

/// ngtsc stops at the first value that doesn't end, before it can look at what it reads.
#[test]
fn a_value_that_needs_itself_is_one_error_for_each_decorator() {
    let circle = "const L: any = [...L, D];";
    let two = "const L: any = [...M, D]; const M: any = [...L];";
    for (declarations, classes, places) in [
        (circle, "@Component({template: '', imports: L}) class A {}", &["L"][..]),
        (circle, "@Component({template: '', imports: [L, D]}) class A {}", &["[L, D]"]),
        (two, "@Component({template: '', imports: [L, M]}) class A {}", &["[L, M]"]),
        (circle, "@Component({template: '', imports: L, providers: L}) class A {}", &["L"]),
        (circle, "@Component({template: '', deferredImports: L}) class A {}", &["L"]),
        (circle, "@Component({template: '', hostDirectives: L}) class A {}", &["L"]),
        (circle, "@Component({template: '', schemas: L}) class A {}", &["L"]),
        (circle, "@NgModule({imports: L, exports: L, declarations: L}) class A {}", &["L"]),
        (circle, "@Directive({inputs: L}) class A { @Input(L) a: any; }", &["L"]),
        (circle, "@Pipe({name: L}) class A {}", &["L"]),
        (
            circle,
            "@Component({template: '', imports: L}) class A {}\n\
             @Component({template: '', imports: [L]}) class B {}",
            &["L", "[L]"],
        ),
        (
            "function f(): any { return [...f(), D]; }",
            "@Component({template: '', imports: f()}) class A {}",
            &["f()"],
        ),
    ] {
        let source = format!(
            "{IMPORTS}@Directive({{selector: '[d]'}}) class D {{}}\n{declarations}\n{classes}\n"
        );
        for compilation_mode in [CompilationMode::Full, CompilationMode::Partial] {
            let options = TransformOptions { compilation_mode, ..Default::default() };
            let allocator = Allocator::default();
            let result = transform_angular_file(&allocator, "a.ts", &source, Some(&options), None);
            let found: Vec<_> = result
                .diagnostics
                .iter()
                .map(|d| (d.message.as_ref(), d.labels[0].span().source_text(&source)))
                .collect();
            let expected: Vec<_> = places.iter().map(|place| (RANGE_ERROR, *place)).collect();
            assert_eq!(found, expected, "{source}");
        }
    }
}

#[test]
fn a_parameter_that_needs_itself_is_an_error() {
    let functions = chain(2, |i, j| format!("function f{i}(x: any = f{j}()): any {{ return x; }}"));
    let source = format!(
        "{IMPORTS}{functions}@Component({{selector: 'a-a', template: '', providers: f1()}}) \
         export class A {{}}\n"
    );
    let found = diagnostics("a.ts", &source, &TransformOptions::default());
    assert_eq!(found, [(Severity::Error, RANGE_ERROR.to_string())]);
}

/// The diagnostics and the code of a component with `field` after `declarations`.
fn compile_component(declarations: &str, field: &str, jit: bool) -> (Vec<String>, String) {
    let source = format!(
        "{IMPORTS}{declarations}\n@Component({{selector: 'a-a', {field}}}) export class A {{}}\n"
    );
    let compile = || {
        let options = TransformOptions { jit, ..Default::default() };
        let allocator = Allocator::default();
        let result = transform_angular_file(&allocator, "a.ts", &source, Some(&options), None);
        (result.diagnostics.iter().map(ToString::to_string).collect(), result.code)
    };
    on_large_stack(compile).unwrap()
}

/// A template with a string for each line.
#[test]
fn a_sum_of_many_strings_is_a_value() {
    const LINES: usize = 1_000;
    let sum = vec!["'t'"; LINES].join(" + ");
    for (declarations, field) in [
        (format!("const T = {sum};"), "template: T"),
        (String::new(), &*format!("template: {sum}")),
    ] {
        let (found, code) = compile_component(&declarations, field, false);
        assert_eq!(found, [""; 0]);
        assert!(code.contains(&"t".repeat(LINES)), "{code}");
        assert_eq!(compile_component(&declarations, field, true).0, [""; 0]);
    }
}

/// Code that nests deep needs nothing twice.
#[test]
fn a_deep_value_is_no_error() {
    let deep = format!("const L: any = {}{};", "[".repeat(1_000), "]".repeat(1_000));
    let calls = format!("declare const f: any;\nconst L = [f(1){}];", ".x(2)".repeat(400));
    for declarations in [deep, calls] {
        for jit in [false, true] {
            let field = "template: '', providers: L";
            let (found, _) = compile_component(&declarations, field, jit);
            assert_eq!(found, [""; 0], "{}", &declarations[..80]);
        }
    }
}

/// ngtsc has a `RangeError` for 40 constants that nest 100 arrays each, but not for 30.
#[test]
fn constants_can_nest_a_value_up_to_a_limit() {
    for (constants, message) in [
        (30, "array can only contain strings or object literals"),
        (200, "@Directive.inputs has a value that OXC can't evaluate."),
    ] {
        let (open, close) = ("[".repeat(100), "]".repeat(100));
        let declarations: String = (1..=constants)
            .map(|i| format!("const L{i}: any = {open}L{}{close};\n", i - 1))
            .chain(["const L0: any = 'a';".to_string()])
            .collect();
        let inputs = format!("template: '', inputs: L{constants}");
        let (found, _) = compile_component(&declarations, &inputs, false);
        assert!(found.len() == 1 && found[0].contains(message), "{found:?}");
        let providers = format!("template: '', providers: L{constants}");
        assert_eq!(compile_component(&declarations, &providers, false).0, [""; 0]);
    }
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
        if source.contains("@Component") && !is_fine(&name) {
            assert!(!update.diagnostics.is_empty(), "{source}");
        }
    }
}

/// ngtsc follows such bases forever. TypeScript has the error.
#[test]
fn a_class_that_extends_itself_is_an_error() {
    for (decorator, first) in [
        ("@Component({selector: 'a-a', template: ''}) ", "A"),
        ("@Directive({selector: '[a]'}) ", "E1"),
        ("@Injectable() ", "(E1 as any)"),
    ] {
        for steps in 1..=4 {
            let bases = chain(steps, |i, j| format!("class E{i} extends E{j} {{}}"));
            let source = format!("{IMPORTS}{bases}{decorator}class A extends {first} {{}}\n");
            let found = diagnostics("a.ts", &source, &TransformOptions::default());
            let [(Severity::Error, message)] = &found[..] else { panic!("{source}{found:?}") };
            let text = "' is referenced directly or indirectly in its own base expression.";
            assert!(message.ends_with(text), "{message}");
        }
    }
}

/// ngtsc's stack ends in `HostDirectivesResolver`: from v21 for each of these directives,
/// before that only for a component that uses one.
#[test]
fn host_directives_that_lead_back_to_themselves_are_an_error() {
    let hosts = |steps: usize| {
        chain(steps, |i, next| {
            format!(
                "@Directive({{selector: '[e{i}]', hostDirectives: [forwardRef(() => E{next})]}}) \
                 export class E{i} {{}}"
            )
        })
    };
    let by_its_base = "@Directive({selector: '[b]', hostDirectives: [forwardRef(() => E1)]}) \
                       export class B {}\n\
                       @Directive({selector: '[e]'}) export class E1 extends B {}\n";
    let used = "@Directive({selector: '[u]', hostDirectives: [E1]}) export class U {}\n";
    for (code, count) in [
        (hosts(1), 1),
        (hosts(2), 2),
        (hosts(3), 3),
        (hosts(4), 4),
        (hosts(3) + used, 4),
        (by_its_base.into(), 1),
        ("@Directive({selector: '[a]'}) export class E1 {}\n".to_string() + used, 0),
    ] {
        let source = format!("{IMPORTS}{code}");
        for (major, severity) in
            [(19, Severity::Warning), (20, Severity::Warning), (21, Severity::Error)]
        {
            let options = TransformOptions {
                angular_version: Some(AngularVersion::new(major, 0, 0)),
                ..Default::default()
            };
            let allocator = Allocator::default();
            let result = transform_angular_file(&allocator, "a.ts", &source, Some(&options), None);
            let found: Vec<_> =
                result.diagnostics.iter().map(|e| (e.severity, &*e.message)).collect();
            assert_eq!(found, vec![(severity, RANGE_ERROR); count], "{major} {source}");
        }
    }
}

/// Each class of 40 has the two after it: there are 2^40 ways to the last one.
#[test]
fn host_directives_with_many_ways_to_a_class_are_read_once() {
    let classes = chain(40, |i, next| {
        let next = if next > i { format!("P{next}, Q{next}") } else { String::new() };
        ["P", "Q"]
            .map(|class| {
                format!("@Directive({{hostDirectives: [{next}]}}) export class {class}{i} {{}}\n")
            })
            .concat()
    });
    let source = format!("{IMPORTS}{classes}");
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "a.ts", &source, None, None);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
}

#[test]
fn a_list_behind_many_others_is_read() {
    for steps in [3, 20, 400, 1_000] {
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
        ("@Component({selector: 'a-a', template: '', providers: $}) export class A {}", "T"),
        (
            "@Component({selector: 'a-a', template: '', viewProviders: [...$]}) export class A {}",
            "T",
        ),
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

    #[test]
    fn a_class_that_extends_itself_through_other_files_is_an_error() {
        for steps in 1..=4 {
            let files = modules(steps, |i| {
                let next = i % steps + 1;
                format!("import {{E as F}} from './f{next}';\nexport class E extends F {{}}\n")
            });
            let source = format!(
                "{IMPORTS}import {{E}} from './f1';\n\
                 @Directive({{selector: '[a]'}}) export class A extends E {{}}\n"
            );
            let message = "'E' is referenced directly or indirectly in its own base expression.";
            assert_eq!(compile(&files, &source, CompilationMode::Full), [message], "{steps}");
        }
    }

    #[test]
    fn host_directives_that_lead_back_through_other_files_are_an_error() {
        // The last module of the third shape has a base class with the host directive.
        let shapes: [fn(usize, usize) -> String; 3] = [
            |_, _| "@Directive({hostDirectives: [forwardRef(() => F)]}) export class E {}".into(),
            |_, _| "@Directive({hostDirectives: [{directive: F}]}) export class E {}".into(),
            |i, steps| {
                let base = "@Directive({hostDirectives: [F]}) class B {}\n\
                            @Directive() export class E extends B {}";
                let first = "@Directive({hostDirectives: [F]}) export class E {}";
                if i == steps { base.into() } else { first.into() }
            },
        ];
        let source = format!(
            "{IMPORTS}import {{E}} from './f1';\n\
             @Directive({{hostDirectives: [E]}}) export class A {{}}\n"
        );
        for shape in shapes {
            for steps in 1..=4 {
                let files = modules(steps, |i| {
                    let next = i % steps + 1;
                    format!("{IMPORTS}import {{E as F}} from './f{next}';\n{}\n", shape(i, steps))
                });
                let found = compile(&files, &source, CompilationMode::Full);
                assert_eq!(found, [RANGE_ERROR], "{steps} {files:?}");
            }
        }
        // Two ways lead from each of 40 to the next one, and none back.
        let files = modules(40, |i| match i {
            40 => format!("{IMPORTS}@Directive() export class E {{}}\nexport {{E as G}};\n"),
            _ => format!(
                "{IMPORTS}import {{E as F, G}} from './f{}';\n\
                 @Directive({{hostDirectives: [F, H]}}) export class E {{}}\n\
                 @Directive({{hostDirectives: [F, G]}}) class H {{}}\nexport {{H as G}};\n",
                i + 1
            ),
        });
        assert_eq!(compile(&files, &source, CompilationMode::Full), [""; 0]);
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
                    // Names that lead to each other have no value, which `providers` can have.
                    let is_fine =
                        module(1, item).starts_with("export {") && field.contains("roviders: ");
                    assert_eq!(found.is_empty(), is_fine, "{name}");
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
