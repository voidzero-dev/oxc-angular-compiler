//! `forwardRef(() => [A, B])` in the `imports` of a component: ngtsc reads the classes of the list
//! (`dependencies: () => [A, B]`). `ɵɵgetComponentDepsFactory`, which finds them at run time here,
//! flattens `imports` before it resolves a `forwardRef`, so it has to get the list resolved.
//! `forwarded-lists-runtime.test.ts` of the package renders such components.
#![cfg(feature = "cross_file_elision")]

use oxc_allocator::Allocator;
use oxc_angular_compiler::{CompilationMode, TransformOptions, transform_angular_file};
use tempfile::TempDir;

const LISTS: &str = "import {Directive, forwardRef} from '@angular/core';
@Directive({selector: '[x]'}) export class X {}
@Directive({selector: '[y]'}) export class Y {}
export const PLAIN = [X, Y];
export const FORWARDED = [forwardRef(() => [X, Y])];
export const AGAIN = [Y, FORWARDED];
export const lazyClass = [forwardRef(() => X)];
export const Late = forwardRef(() => X);
export const twice = {both: [forwardRef(() => FORWARDED)]};
export * as ns from './lists';
export function anyList() { return [forwardRef(() => PLAIN)]; }
export class Static { static of = [forwardRef(() => [Y, X])]; }
";

/// The `dependencies` of `Test` in full mode, and in partial mode the classes, without spaces.
fn dependencies(imports: &str) -> [String; 2] {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("lists.ts"), LISTS).unwrap();
    let source = format!(
        "import {{Component, Directive, forwardRef}} from '@angular/core';
import * as ng from '@angular/core';
import {{X, Y, PLAIN, FORWARDED, AGAIN, lazyClass, twice, ns, anyList, Static, Late}} from './lists';
import * as lists from './lists';
const EARLY = forwardRef(() => [A, B]);
const NESTED = {{all: [EARLY, [forwardRef(() => [X, EARLY])]]}};
function f(value: any) {{ return value; }}
function list() {{ return [forwardRef(() => LIST)]; }}
class Statics {{ static list = [forwardRef(() => [X])]; }}
class Others {{ static list = [Y]; }}
@Component({{template: '<a a b x y></a>', imports: {imports}}}) export class Test {{}}
@Directive({{selector: '[a]'}}) export class A {{}}
@Directive({{selector: '[b]'}}) export class B {{}}
const LIST = [A, B];
"
    );
    [CompilationMode::Full, CompilationMode::Partial].map(|compilation_mode| {
        let options = TransformOptions {
            compilation_mode,
            resolve_imported_values: true,
            ..TransformOptions::default()
        };
        let path = dir.path().join("a.ts");
        let result = transform_angular_file(
            &Allocator::default(),
            path.to_str().unwrap(),
            &source,
            Some(&options),
            None,
        );
        assert!(result.diagnostics.is_empty(), "{imports}: {:?}", result.diagnostics);
        let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
        if compilation_mode == CompilationMode::Full {
            return code
                .split_once("dependencies:")
                .and_then(|(_, rest)| rest.split_once(",encapsulation:"))
                .map_or_else(|| panic!("{imports}\n{code}"), |(it, _)| it.to_string());
        }
        code.split("kind:\"directive\",type:")
            .skip(1)
            .map(|rest| rest.split_once(',').unwrap().0)
            // `A`, `i1.A`, `i0.forwardRef(()=>A)`
            .map(|class| class.trim_end_matches(')').rsplit(['.', '>']).next().unwrap())
            .collect::<Vec<_>>()
            .join(",")
    })
}

/// How the dependencies of `imports` are resolved, with `count` lists around each other in a
/// `forwardRef`.
fn resolved(imports: &str, count: usize) -> String {
    let resolved = ".flat(Infinity).map(i0.resolveForwardRef)".repeat(count);
    format!("function(){{returni0.ɵɵgetComponentDepsFactory(Test,{imports}{resolved})();}}")
}

#[test]
fn a_list_in_a_forward_ref_is_resolved_before_the_runtime_reads_it() {
    for (imports, full, count, classes) in [
        ("[forwardRef(() => LIST)]", "", 1, "A,B"),
        ("[forwardRef(() => [A, B])]", "", 1, "A,B"),
        ("[X, [forwardRef(() => LIST)]]", "", 1, "X,A,B"),
        ("[...[forwardRef(() => LIST)]]", "", 1, "A,B"),
        ("[forwardRef(() => [A, forwardRef(() => [B])])]", "", 2, "A,B"),
        ("[forwardRef(() => [forwardRef(() => A)])]", "", 1, "A"),
        ("[ng.forwardRef(function() { return LIST; })]", "", 1, "A,B"),
        ("[EARLY]", "", 1, "A,B"),
        ("[NESTED.all]", "", 2, "A,B,X"),
        ("NESTED.all", "[NESTED.all]", 2, "A,B,X"),
        ("forwardRef(() => LIST)", "[forwardRef(()=>LIST)]", 1, "A,B"),
        ("[f(forwardRef(() => LIST))]", "", 1, "A,B"),
        ("[forwardRef(() => PLAIN)]", "", 1, "X,Y"),
        ("[forwardRef(() => lists.PLAIN)]", "", 1, "X,Y"),
        ("[FORWARDED]", "", 1, "X,Y"),
        ("FORWARDED", "[FORWARDED]", 1, "X,Y"),
        ("[...FORWARDED]", "", 1, "X,Y"),
        ("[AGAIN]", "", 1, "Y,X"),
        ("[lists.FORWARDED]", "", 1, "X,Y"),
        ("[forwardRef(() => FORWARDED)]", "", 2, "X,Y"),
        ("[twice.both]", "", 2, "X,Y"),
        ("[ns.FORWARDED]", "", 1, "X,Y"),
        ("[lists.ns.twice.both]", "", 2, "X,Y"),
        ("[list(), Statics.list]", "", 1, "A,B,X"),
        ("[Others.list, Statics.list]", "", 1, "Y,X"),
        ("[anyList(), Static.of]", "", 1, "X,Y"),
        ("[forwardRef(() => Late)]", "", 1, "X"),
    ] {
        let written: String = imports.chars().filter(|c| !c.is_whitespace()).collect();
        let full = if full.is_empty() { &written } else { full };
        assert_eq!(
            dependencies(imports),
            [resolved(full, count), classes.to_string()],
            "{imports}"
        );
    }
}

/// The runtime resolves these.
#[test]
fn a_class_in_a_forward_ref_stays_as_written() {
    for (imports, classes) in [
        ("[forwardRef(() => A)]", "A"),
        ("[forwardRef(() => X), Y]", "X,Y"),
        ("[forwardRef(() => lists.X)]", "X"),
        ("[PLAIN]", "X,Y"),
        ("[lazyClass]", "X"),
        ("[X, ...PLAIN]", "X,Y"),
        ("[lists.PLAIN]", "X,Y"),
        ("[Late, lists.Late]", "X"),
    ] {
        let written: String = imports.chars().filter(|c| !c.is_whitespace()).collect();
        let full = format!("i0.ɵɵgetComponentDepsFactory(Test,{written})");
        assert_eq!(dependencies(imports), [full, classes.to_string()], "{imports}");
    }
}
