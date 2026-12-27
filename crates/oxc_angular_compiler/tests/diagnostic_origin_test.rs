//! Where an error about a class in a list of classes is: ngtsc's
//! `Reference.getOriginForDiagnostics`, the identifier in the list that names the class, or the
//! whole list when none does.
//!
//! Every expectation was checked against @angular/compiler-cli 22.3.4, 21.2.28, 20.3.36 and
//! 19.2.25.
#![cfg(feature = "cross_file_elision")]

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, transform_angular_file};
use tempfile::TempDir;

const LIB: &str = "import { Directive, Injectable, NgModule } from '@angular/core';
export class Dep {}
export class Bad { constructor(d: Dep) {} }
@Injectable() export class Good { constructor(d: Dep) {} }
@Directive({ selector: 'x' }) export class New {}
@NgModule({}) export class Mod {}
export class Statics { static Bad = Bad; }
export const on = true, LIST = [Good];
export function id(x: any) { return x; }
export function use(c: any) { return { provide: 'x', useClass: c }; }
export function list(...c: any[]) { return [Good, c]; }
export function second(a: any, b: any) { return b; }
export function both(a: any) { return [a, Bad]; }
export function own(a: any) { return Bad; }
export function useAs(a: any, b: any) { return { provide: a, useClass: b }; }
export function useOf(a: any, o: any) { return { provide: a, useClass: o.a }; }
export * from './nested';
";
/// Functions that call those of another file.
const NESTED: &str = "import { Bad, both, second } from './lib';
export function second2(a: any, b: any) { return second(a, b); }
export function both2(a: any) { return [...both(a), Bad]; }
";
const LOCAL: &str =
    "import { Component, Directive, forwardRef, NgModule, Pipe } from '@angular/core';
import { Dep, Bad, Good, New, Mod, Statics, on, LIST, id, use, list, second } from './lib';
import { both, own, useAs, useOf, second2, both2 } from './lib';
import * as ns from './lib';
class Local { constructor(d: Dep) {} }
@Directive({ selector: 'y', standalone: false }) class Old {}
const useClass = Local, LOCALS = [Local, Bad], O = { p: Local };
const Alias = Local, OldAlias = Old;
const Lazy = forwardRef(() => Old), LazyNew = forwardRef(() => New);
function keep(c: any) { return c; }
function first(a: any, b: any) { return a; }
function rest(...c: any[]) { return c; }
function mix(c: any) { return [c, Local]; }
";

/// The parts of `list` that are marked `«like this»`.
fn marked(list: &str) -> (String, Vec<(usize, String)>) {
    let mut plain = String::new();
    let mut open = vec![];
    let mut found = vec![];
    for char in list.chars() {
        match char {
            '«' => open.push(plain.len()),
            '»' => {
                let start = open.pop().unwrap();
                found.push((start, plain[start..].to_string()));
            }
            char => plain.push(char),
        }
    }
    found.sort();
    (plain, found)
}

/// Compiles `class` with each of the `lists` for its `$`, whose errors are at the marks. A list in
/// more than one mark has more than one error.
fn assert_origins(class: &str, lists: &[&str]) {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("lib.ts"), LIB).unwrap();
    std::fs::write(dir.path().join("nested.ts"), NESTED).unwrap();
    let path = dir.path().join("a.ts");
    let options = TransformOptions { resolve_imported_values: true, ..Default::default() };
    for list in lists {
        let (list, expected) = marked(list);
        let (before, after) = class.split_once('$').unwrap();
        let source = format!("{LOCAL}{before}{list}{after}\n");
        std::fs::write(&path, &source).unwrap();
        let allocator = Allocator::default();
        let path = path.to_string_lossy();
        let result = transform_angular_file(&allocator, &path, &source, Some(&options), None);
        let start = LOCAL.len() + before.len();
        let mut found: Vec<_> = result
            .diagnostics
            .iter()
            .map(|error| {
                let label = &error.labels.as_slice()[0];
                let (at, len) = (label.offset() as usize, label.len() as usize);
                (at.checked_sub(start).unwrap(), source[at..at + len].to_string())
            })
            .collect();
        found.sort();
        assert_eq!(found, expected, "{list}: {:?}", result.diagnostics);
    }
}

#[test]
fn the_class_of_a_provider_is_marked() {
    let lists = [
        "[«Local», («Bad»), «Local»!, «Local» as any]",
        // The class is what an expression gives.
        "[on ? «Local» : []]",
        "[on ? «Bad» : []]",
        "[on && «Local», on || Local]",
        "[id(«Local»), id(«Bad»), keep(«Local»), (id as any)(«Bad»), id<typeof Local>(«Local»)]",
        "[second(Good, «Bad»), [Good, «Bad»][1], ({ a: «Local» }).a]",
        // Nothing is known of this one.
        "[forwardRef(() => Local)]",
        // It is in a list that one gives.
        "[Good, ...list(«Bad», «Local»), «Bad»]",
        "[[].concat([«Local»] as any), LIST.concat([Good, «Bad»] as any)]",
        "[on ? [Good, «Local»] : [], ...(on ? [Good, [«Bad»]] : [])]",
        "on ? [«Local», Good, «Bad»] : []",
        // It is the `useClass` of a provider, also of one that a function makes.
        "[{ provide: Bad, useClass: «Bad» }, { provide: 'x', useClass: on ? «Bad» : Good }]",
        "[on ? { provide: Bad, useClass: «Bad» } : [], use(«Bad»), use(«Local»)]",
        "[{ ...{ provide: 'x', useClass: «Bad» } }, { provide: 'x', ...{ useClass: «Local» } }]",
    ];
    assert_origins("@Component({ selector: 'a', template: '', providers: $ }) class A {}", &lists);
    let lists = ["[on ? «Bad» : [], on || Good, id([«Local»])]"];
    assert_origins("@NgModule({ providers: $ }) class A {}", &lists);
}

/// Nothing in the list is a name of the class itself.
#[test]
fn a_list_that_does_not_name_the_class_is_marked() {
    let lists = [
        "«[ns.Bad]»",
        "«[Statics.Bad]»",
        "«[O.p, Good]»",
        "«««[ns.Bad, LOCALS]»»»",
        "««LOCALS»»",
        "«[on ? ns.Bad : Good]»",
        "«[use(ns.Bad)]»",
        "«[...LIST.concat([ns.Bad] as any)]»",
        // ngtsc looks a shorthand up by its declaration.
        "«[{ provide: 'x', useClass }]»",
        "«[on ? { provide: Local, useClass } : []]»",
    ];
    assert_origins("@Component({ selector: 'a', template: '', providers: $ }) class A {}", &lists);
}

#[test]
fn the_class_in_other_lists_is_marked() {
    assert_origins(
        "@Component({ selector: 'a', template: '', imports: $ }) class A {}",
        &[
            "[New, on ? «Old» : []]",
            "[id(«Local»), forwardRef(() => on ? «Old» : New)]",
            "[New, ...id([New, «Old»])]",
            "[[New].concat([«Old»] as any), on && «Local»]",
            "on ? [«Old», New] : []",
        ],
    );
    assert_origins(
        "@Directive({ selector: 'h', hostDirectives: $ }) class A {}",
        &[
            "[on ? «Old» : New]",
            "[{ directive: on ? «Old» : New }]",
            "[id(«Bad»), id({ directive: «Local» })]",
            "on ? [New, «Old»] : []",
            "«[ns.Bad]»",
        ],
    );
    assert_origins(
        "@NgModule({ declarations: $ }) class A {}",
        &["[on ? «New» : []]", "[id(«Bad»), id(«Local»)]", "on ? [«New», «Local»] : []"],
    );
    assert_origins(
        "@NgModule({ imports: $ }) class A {}",
        &[
            "[on ? «Old» : [], on && «Local», on && «Bad»]",
            "[{ ngModule: on ? «Local» : Mod } as any]",
            "[].concat([«Old», New] as any)",
        ],
    );
    assert_origins("@NgModule({ exports: $ }) class A {}", &["[on && «Local», id(«Bad»)]"]);
    assert_origins("@NgModule({ bootstrap: $ }) class A {}", &["[on ? «New» : []]"]);
}

/// The class has more than one name in the list, and one of them has given it.
#[test]
fn the_name_that_gives_the_class_is_marked() {
    let lists = [
        "[on ? «Local» : Local, !on ? Local : «Local», !on ? Bad : id(«Bad»)]",
        "[...(on ? [Good, «Bad»] : [Bad, Good]), ...(!on ? [Good, Bad] : [«Bad», Good])]",
        "[second(Bad, «Bad»), second(Local, id(«Local»)), second(Bad, Good)]",
        "[second2(Bad, «Bad»), second2(Local, Good), second2(Good, «Local»)]",
        "[...list(«Bad», «Bad»), first(«Local», Local), rest(«Bad», «Local», «Bad»)]",
        "[(Good, Bad), Bad && «Local», [Bad, «Bad»][1], { a: Local, b: «Local» }.b]",
        "[{ provide: Bad, useClass: !on ? Bad : «Bad» }]",
        "[{ useClass: Bad, provide: 'x', ...{ useClass: «Bad» } }]",
        "[useAs(Bad, «Bad»), useAs(Good, «Local»), useAs(Local, Good)]",
        "[useOf(Bad, { a: «Bad» }), useOf(Local, { a: «Local» })]",
        "id([«Local», «Local»])",
        // It's a variable that has the class.
        "[«Alias», «Local», id(«Alias»), id(on ? «Alias» : Local), second(Alias, «Alias»)]",
        "[{ provide: 'x', useClass: «Alias» }]",
    ];
    assert_origins("@Component({ selector: 'a', template: '', providers: $ }) class A {}", &lists);
    assert_origins(
        "@Component({ selector: 'a', template: '', imports: $ }) class A {}",
        &[
            "[on ? «Old» : Old, forwardRef(() => on ? «Old» : Old), «OldAlias»]",
            "[[«Old», «Old»], id([New, «Old»]), first(«Local», Local)]",
            "on ? [[«Old»], New] : [Old]",
            // Neither is a class.
            "[id(«keep»), on ? «keep» : keep, id(«Math»)]",
        ],
    );
    // From 22.2, it can be an object of blocks.
    assert_origins(
        "@Component({ selector: 'a', template: '', deferredImports: $ }) class A {}",
        &[
            "{ a: [on ? «Old» : Old], b: [«Local»] }",
            "on ? { a: [«Old»] } : { b: [Old] }",
            "id({ a: [New, «Old»] })",
            "{ ...{ a: id([«Old»]) } }",
        ],
    );
    assert_origins(
        "@Directive({ selector: 'h', hostDirectives: $ }) class A {}",
        &[
            "[on ? «Old» : Old, { directive: !on ? Old : «Old» }]",
            "[{ directive: second(Bad, «Bad») }, { directive: «OldAlias» }]",
        ],
    );
    assert_origins(
        "@NgModule({ declarations: $ }) class A {}",
        &["[on ? «New» : New]", "[id(forwardRef(() => «New»))]"],
    );
    assert_origins(
        "@NgModule({ imports: $ }) class A {}",
        &["[on ? «Old» : Old]", "[{ ngModule: on ? «Local» : Local }]", "[{ ngModule: «Alias» }]"],
    );
    assert_origins(
        "@NgModule({ exports: $ }) class A {}",
        &["[on ? «Local» : Local, { ngModule: «Local» }]"],
    );
    assert_origins(
        "@NgModule({ bootstrap: $ }) class A {}",
        &["[on ? «New» : New, second(New, «New»)]"],
    );
}

/// What a function has added isn't what the list names, though it's the same class. The same goes
/// for what a `forwardRef` elsewhere has.
#[test]
fn a_name_that_does_not_give_the_class_is_not_marked() {
    let lists = [
        "«[both(«Bad»)]»",
        "«[both(«Local»)]»",
        "««[both2(«Bad»)]»»",
        "«[own(Bad)]»",
        "«[own(Local)]»",
        "«[mix(«Local»)]»",
        "«[on ? «Bad» : Bad, both(«Bad»)]»",
    ];
    assert_origins("@Component({ selector: 'a', template: '', providers: $ }) class A {}", &lists);
    assert_origins("@NgModule({ providers: $ }) class A {}", &lists);
    let lists = ["«[Lazy]»", "«[id(Lazy)]»"];
    assert_origins("@Component({ selector: 'a', template: '', imports: $ }) class A {}", &lists);
    assert_origins("@NgModule({ imports: $ }) class A {}", &lists);
    let lists = ["«[Lazy]»", "«[LazyNew]»"];
    assert_origins("@Directive({ selector: 'h', hostDirectives: $ }) class A {}", &lists[..1]);
    assert_origins("@NgModule({ declarations: $ }) class A {}", &lists[1..]);
    assert_origins("@NgModule({ bootstrap: $ }) class A {}", &lists[1..]);
}
