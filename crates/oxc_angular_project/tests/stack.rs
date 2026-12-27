//! Long chains of constants, and how much of the stack the deepest evaluations take. An overflow
//! ends the process. The threads that make a project for a type check have 256 MB, those of a test
//! 2 MB.

use std::process::Command;

use oxc_angular_project::options::Options;
use rayon::ThreadPoolBuilder;

use crate::errors::diagnostics;

/// Without optimizations, the deepest case takes 56 MB on Linux. On Windows it is up to a quarter
/// more: each frame has 32 bytes for the registers of what it calls, and what it saves is larger.
const STACK: usize = 96 << 20;

/// The errors of a project that is read with this stack.
fn errors(files: &[(&str, &str)]) -> Vec<String> {
    let threads = ThreadPoolBuilder::new().num_threads(1).stack_size(STACK);
    threads.build().unwrap().install(|| diagnostics(&Options::default(), files))
}

/// `link` for each `$i` below `n`, where `$j` is the number after it.
fn chain(n: usize, link: &str) -> String {
    let link = |i: usize| link.replace("$i", &i.to_string()).replace("$j", &(i + 1).to_string());
    (0..n).map(|i| link(i) + "\n").collect()
}

/// ngtsc has the stack for chains of 700 constants, whatever each is.
#[test]
fn a_constant_can_lead_far() {
    for link in [
        "const V$j: any = V$i;",
        "const V$j: any = [...V$i];",
        "const V$j: any = [V$i];",
        "const V$j: any = true ? V$i : 0;",
        "const V$j: any = {a: V$i}.a;",
        "const V$j: any = V$i || 0;",
        "const V$j: any = (V$i as any)!;",
    ] {
        let values = format!(
            "@Directive({{selector: '[d]'}}) export class D {{}}\n\
             const V0: any = [D];\n{}export {{V700}};\n",
            chain(700, link)
        );
        let class = "@Component({imports: V700, template: ''}) export class A {}\n";
        let import = format!("import {{V700}} from './b';\n{class}");
        let own = format!("{values}{class}");
        assert_eq!(errors(&[("a.ts", &own)]), [""; 0], "{link}");
        assert_eq!(errors(&[("a.ts", &import), ("b.ts", &values)]), [""; 0], "{link}");
    }
}

/// What each kind of recursion is called, two files, and the value that needs them.
fn kinds() -> Vec<(&'static str, [String; 2], &'static str)> {
    // Functions that call each other, in one file and through two.
    let mut kinds = Vec::new();
    for (name, one, other) in [
        ("calls", "g(x)", "f(x)"),
        ("lists", "[...g([x])]", "{a: f([x])}"),
        ("values", "x ? {a: [[[g([x])]]]} : 1", "x ? {a: [[[f([x])]]]} : 1"),
        ("operators", "`${g(x) + 1}`.concat(g([x]).a)", "(x ? f(x) : 1) || !f(x)[0]"),
        ("arguments", "g(g(x), ...g(x))", "f(...f(x), f(x))"),
        ("forward references", "forwardRef(() => g(x))", "forwardRef(() => f(x))"),
    ] {
        let function =
            |name, body| format!("export function {name}(x: any): any {{ return {body}; }}\n");
        kinds.push((name, [function("f", one) + &function("g", other), String::new()], "f(1)"));
        let files = [
            format!("import {{g}} from './c';\n{}", function("f", one)),
            format!("import {{f}} from './b';\n{}", function("g", other)),
        ];
        kinds.push((name, files, "f(1)"));
    }
    kinds.push((
        "static members",
        [
            "import {L} from './c';\nexport class K { static a: any = [...L.b]; }\n".to_string(),
            "import {K} from './b';\nexport class L { static b: any = {a: K.a}; }\n".to_string(),
        ],
        "K.a",
    ));
    for (name, link) in [
        ("constants", "const X$i: any = X$j;"),
        ("constants in lists", "const X$i: any = [X$j];"),
        ("constants in conditions", "const X$i: any = {...{a: [X$j]}}.a;"),
        ("types", "declare const X$i: typeof X$j;"),
        ("types in tuples", "declare const X$i: readonly [typeof X$j];"),
        ("functions and constants", "function f$i(): any { return X$j; } const X$i: any = f$i();"),
    ] {
        kinds.push((name, [chain(3_990, link) + "export {X0};", String::new()], "X0"));
    }
    let links = [
        "export {Y$i};\nimport {X$j} from './c';\nconst Y$i: any = [X$j];",
        "import {Y$i} from './b';\nexport const X$i: any = {a: Y$i}.a;",
    ];
    kinds.push(("constants of two files", links.map(|link| chain(700, link)), "Y0"));
    kinds
}

#[test]
fn the_deepest_evaluation_leaves_room_on_the_stack() {
    const IS_CHILD: &str = "OXC_ANGULAR_STACK_TEST";
    const DONE: &str = "each kind has room";
    if std::env::var_os(IS_CHILD).is_some() {
        for (kind, [b, c], value) in kinds() {
            println!("{kind}");
            let name = value.split_once(['.', '(']).map_or(value, |(name, _)| name);
            let class = format!(
                "import {{{name}}} from './b';\n\
                 @Component({{selector: {value}, template: ''}}) export class A {{}}\n\
                 @Component({{imports: [{value}], template: ''}}) export class B {{}}\n\
                 @Directive({{inputs: {value}, host: {value}}}) export class C {{}}\n\
                 @NgModule({{declarations: {value}, exports: [{value}]}}) export class D {{}}\n"
            );
            let errors = errors(&[("a.ts", &class), ("b.ts", &b), ("c.ts", &c)]);
            assert!(
                errors.len() >= 4,
                "{kind}: it is not as deep as the evaluator goes: {errors:?}"
            );
        }
        println!("{DONE}");
        return;
    }
    // In a process of its own, so that an overflow fails only this test, after the name of the kind.
    let test = "stack::the_deepest_evaluation_leaves_room_on_the_stack";
    let child = Command::new(std::env::current_exe().unwrap())
        .args([test, "--exact", "--nocapture"])
        .env(IS_CHILD, "1")
        .output()
        .unwrap();
    let (output, errors) =
        (String::from_utf8_lossy(&child.stdout), String::from_utf8_lossy(&child.stderr));
    assert!(child.status.success() && output.contains(DONE), "{output}\n{errors}");
}
