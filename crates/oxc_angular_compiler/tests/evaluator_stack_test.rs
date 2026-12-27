//! How much of the stack the evaluator of decorator metadata, and what reads its values, take for
//! what is as deep as they go. An overflow ends the process, and the thread of a test has 2 MB, a
//! worker of Node.js 4 MB and its main thread 8 MB.

use std::process::Command;
use std::thread;

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, transform_angular_file};

/// Without optimizations, the deepest case takes 1.1 MB on Linux. On Windows it is up to a quarter
/// more: each frame has 32 bytes for the registers of what it calls, and what it saves is larger.
const STACK: usize = 1536 << 10;

/// `link(i, i + 1)` for each `i` below `n`.
fn chain(n: usize, link: impl Fn(usize, usize) -> String) -> String {
    (0..n).map(|i| link(i, i + 1) + "\n").collect()
}

/// What each kind of recursion is called, declarations, and the value that needs them.
fn kinds() -> Vec<(String, String, String)> {
    let mut kinds = Vec::new();
    let mut add = |name: &str, declarations: &str, value: &str| {
        kinds.push((name.to_string(), declarations.to_string(), value.to_string()));
    };
    // Functions that call themselves.
    for body in [
        "f()",
        "f(f(x))",
        "f(...f(x))",
        "f(() => x)",
        "f(x)(x)",
        "f?.(x)",
        "x ? f(x) : f(x)",
        "f(x) ? 1 : 2",
        "[f(x)]",
        "[...f(x)]",
        "{a: f(x)}",
        "{...f(x)}",
        "{[f(x)]: 1}",
        "f(x).a",
        "f(x)?.a!",
        "f(x)[0]",
        "[1, 2][f(x)]",
        "`a${f(x)}`",
        "f(x) + 1",
        "1 + f(x)",
        "f(x) || 1",
        "1 && f(x)",
        "!f(x)",
        "((f(x) as any)!)",
        "[1].concat(f(x))",
        "[1].concat(...f(x))",
        "'a'.concat(f(x))",
        "f(x).slice()",
    ] {
        add(body, &format!("function f(x: any): any {{ return {body}; }}"), "f(1)");
    }
    for (parameters, body) in [
        ("x: any = f()", "x"),
        ("x: any = [...f()]", "x"),
        ("x: any = {a: f()}", "x"),
        ("...x: any[]", "f(...x)"),
        ("{a}: any = {}, [b]: any = []", "f({a: 1}, [2])"),
    ] {
        let function = format!("function f({parameters}): any {{ return {body}; }}");
        add(parameters, &function, "f()");
    }
    // Members of a class, a namespace and an enum.
    for member in [
        "U.a",
        "U['a']",
        "U.a.b",
        "[...U.a]",
        "{a: U.a}",
        "{...U.a}",
        "`${U.a}`",
        "U.a + 1",
        "1 && U.a",
        "[1].concat(U.a)",
    ] {
        add(member, &format!("class U {{ static a: any = {member}; }}"), "U.a");
    }
    add("U.f", "class U { static f(x: any): any { return U.f(x); } }", "U.f(1)");
    add("N.f", "namespace N { export function f(): any { return g(); } } import g = N.f;", "g()");
    add(
        "aliases",
        &chain(600, |i, j| format!("namespace N{i} {{ export import a = N{j}.a; }}")),
        "N0.a",
    );
    // Variables are evaluated before what needs them, but not those that a function, a class or a
    // type needs.
    for (name, link) in [
        ("function and const", "function f$i(): any { return X$j; } const X$i: any = f$i();"),
        (
            "function and pattern",
            "function f$i(): any { return {a: X$j}; } const {a: X$i}: any = f$i();",
        ),
        (
            "function and shorthand",
            "function f$i(): any { return {X$j}; } const X$i: any = f$i().X$j;",
        ),
        ("static and const", "class U$i { static a: any = X$j; } const X$i: any = U$i.a;"),
        ("typeof", "declare const X$i: typeof X$j;"),
        ("typeof in a tuple", "declare const X$i: readonly [typeof X$j];"),
        ("typeof and const", "declare const Y$i: typeof X$j; const X$i: any = Y$i;"),
        ("typeof and spread", "declare const Y$i: [typeof X$j]; const X$i: any = [...Y$i];"),
    ] {
        let link =
            |i: usize, j: usize| link.replace("$i", &i.to_string()).replace("$j", &j.to_string());
        add(name, &format!("{}const X600: any = ['a'];", chain(600, link)), "X0");
    }
    for (name, link) in [
        ("function and enum", "function f$i(): any { return E$j.A; } enum E$i { A = f$i() }"),
        ("static and enum", "class U$i { static a: any = E$j.A; } enum E$i { A = U$i.a }"),
        ("typeof and enum", "declare const Y$i: typeof E$j; enum E$i { A = Y$i.A }"),
    ] {
        let link =
            |i: usize, j: usize| link.replace("$i", &i.to_string()).replace("$j", &j.to_string());
        add(name, &format!("{}enum E600 {{ A = 'a' }}", chain(600, link)), "[`${E0.A}`]");
    }
    // Each variable is evaluated on its own, but the value of the last one has those of the others:
    // 3,800 arrays and objects, and more than are read.
    for links in [76, 580] {
        let (open, close) = ("[{a: ".repeat(25), "}]".repeat(25));
        let chain = chain(links, |i, j| format!("const X{j}: any = {open}X{i}{close};"));
        add("values in values", &format!("const X0: any = ['a'];{chain}"), &format!("X{links}"));
    }
    // What looks for a list in a `forwardRef` goes through all that the names stand for.
    for (name, link, value) in [
        ("lists by name", "const X$j: any = [X$i];", "X1000"),
        ("lists of functions", "function X$j(): any { return [X$i()]; }", "X1000()"),
        ("lists of classes", "class X$j { static a: any = [X$i.a]; }", "X1000.a"),
        ("lists in forward refs", "const X$j: any = [X$i, forwardRef(() => X$i)];", "X1000"),
    ] {
        let link =
            |i: usize, j: usize| link.replace("$i", &i.to_string()).replace("$j", &j.to_string());
        add(name, &format!("const X0: any = ['a'];{}", chain(1_000, link)), value);
    }
    // What reads the lists goes through the arrays in them.
    let (open, close) = ("[".repeat(50), "]".repeat(50));
    let arrays = chain(76, |i, j| format!("const X{j}: any = {open}X{i}{close};"));
    let lists = "\
        @Component({selector: 'c-c', template: '', providers: X76, deferredImports: X76}) \
        export class C {}\n\
        @NgModule({declarations: X76, imports: X76, providers: X76}) export class M {}";
    add("lists in lists", &format!("class E {{}} const X0: any = [E];{arrays}{lists}"), "X76");
    kinds
}

/// Compiles classes whose metadata have `value`, with a small stack. An overflow ends the process,
/// and names the thread.
fn compile(kind: &str, declarations: &str, value: &str) {
    let source = format!(
        "import {{Component, Directive, NgModule, forwardRef}} from '@angular/core';\n\
         {declarations}\n\
         @Directive({{selector: '[a]', inputs: {value}}}) export class A {{}}\n\
         @Component({{selector: 'b-b', template: '', imports: [{value}]}}) export class B {{}}\n"
    );
    let compile = move || {
        let allocator = Allocator::default();
        let options = TransformOptions::default();
        let result = transform_angular_file(&allocator, "a.ts", &source, Some(&options), None);
        assert!(!result.diagnostics.is_empty(), "it is not as deep as the evaluator goes");
    };
    let thread = thread::Builder::new().name(kind.to_string()).stack_size(STACK).spawn(compile);
    assert!(thread.unwrap().join().is_ok(), "{kind}");
}

#[test]
fn the_deepest_evaluation_leaves_room_on_the_stack() {
    const IS_CHILD: &str = "OXC_ANGULAR_STACK_TEST";
    const DONE: &str = "each kind has room";
    if std::env::var_os(IS_CHILD).is_some() {
        for (kind, declarations, value) in kinds() {
            compile(&kind, &declarations, &value);
        }
        println!("{DONE}");
        return;
    }
    // In a process of its own, so that an overflow fails only this test, with what overflowed.
    let test = "the_deepest_evaluation_leaves_room_on_the_stack";
    let test = module_path!().split_once("::").map_or(test.into(), |(_, m)| format!("{m}::{test}"));
    let child = Command::new(std::env::current_exe().unwrap())
        .args([&test, "--exact", "--nocapture"])
        .env(IS_CHILD, "1")
        .output()
        .unwrap();
    let (output, errors) =
        (String::from_utf8_lossy(&child.stdout), String::from_utf8_lossy(&child.stderr));
    assert!(child.status.success() && output.contains(DONE), "{}\n{errors}", child.status);
}
