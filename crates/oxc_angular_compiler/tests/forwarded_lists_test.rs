//! `forwardRef(() => [A, B])` in the `imports` of a component: ngtsc reads the classes of the list
//! (`dependencies: () => [A, B]`). `ɵɵgetComponentDepsFactory`, which finds them at run time here,
//! flattens `imports` before it resolves a `forwardRef`, so it has to get the list resolved.
//! `forwarded-lists-runtime.test.ts` of the package renders such components.
#![cfg(feature = "cross_file_elision")]

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    CompilationMode, TransformOptions, TransformResult, transform_angular_file,
};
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
export const Shared = [forwardRef(() => [X, Y])];
export const Fwd = forwardRef(() => [Y, X]);
export class Lists { static Of = Shared; static Get() { return Shared; } }
export const Holder = {List: [forwardRef(() => [Y])]};
export function GetList() { return [forwardRef(() => PLAIN)]; }
export {Shared as SharedImports, Shared as SharedComponents, Shared as SharedDirectives};
export {Shared as SharedPipes, Shared as SharedModules, Shared as SharedDeclarations};
export {X as Class, X as NoImports};
export * as Inner from './lists';
";

/// The component `Test` with `imports`, compiled in full and in partial mode.
fn compile(imports: &str) -> [TransformResult; 2] {
    let dir = TempDir::new().unwrap();
    std::fs::write(dir.path().join("lists.ts"), LISTS).unwrap();
    std::fs::write(dir.path().join("barrel.ts"), "export * from './lists';\n").unwrap();
    let source = format!(
        "import {{Component, Directive, forwardRef}} from '@angular/core';
import * as ng from '@angular/core';
import {{X, Y, PLAIN, FORWARDED, AGAIN, lazyClass, twice, ns, anyList, Static, Late}} from './lists';
import {{Shared, Fwd, Lists, Holder, GetList, Inner, Class, NoImports}} from './lists';
import {{FORWARDED as Renamed}} from './lists';
import {{SharedImports, SharedComponents, SharedDirectives, SharedPipes, SharedModules, SharedDeclarations,
  Class as OfBarrel}} from './barrel';
import * as lists from './lists';
const Own = SharedImports;
const OWN = Shared;
const EARLY = forwardRef(() => [A, B]);
const NESTED = {{all: [EARLY, [forwardRef(() => [X, EARLY])]]}};
function f(value: any) {{ return value; }}
function list() {{ return [forwardRef(() => LIST)]; }}
class Statics {{ static list = [forwardRef(() => [X])]; }}
class Others {{ static list = [Y]; }}
const CHAIN = [lists?.FORWARDED];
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
        result
    })
}

/// The `dependencies` of `Test` in full mode, and in partial mode the classes, without spaces.
fn dependencies(imports: &str) -> [String; 2] {
    let [full, partial] = compile(imports);
    [(full, true), (partial, false)].map(|(result, is_full)| {
        let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
        if is_full {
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
        // Names that a class could have, where there is none.
        ("[...Shared]", "", 1, "X,Y"),
        ("Fwd", "[Fwd]", 1, "Y,X"),
        ("(Shared as any)", "[(Shared)]", 1, "X,Y"),
        ("[forwardRef(() => Shared)]", "", 2, "X,Y"),
        ("[GetList()]", "", 1, "X,Y"),
        ("[Lists.Get()]", "", 1, "X,Y"),
        ("[lists.GetList()]", "", 1, "X,Y"),
        ("[Lists.Of]", "", 1, "X,Y"),
        ("[(Lists as any).Of]", "[(Lists).Of]", 1, "X,Y"),
        ("[Lists['Of']]", "[Lists[\"Of\"]]", 1, "X,Y"),
        ("[lists.Lists.Of]", "", 1, "X,Y"),
        ("[Holder.List]", "", 1, "Y"),
        ("[Inner.Shared]", "", 1, "X,Y"),
        ("[...OWN]", "", 1, "X,Y"),
        ("[OWN]", "", 1, "X,Y"),
        // `?.` is like `.` for ngtsc.
        ("[lists?.FORWARDED]", "", 1, "X,Y"),
        ("[lists?.Shared]", "", 1, "X,Y"),
        ("[lists?.SharedImports]", "", 1, "X,Y"),
        ("[...lists?.FORWARDED]", "", 1, "X,Y"),
        ("lists?.FORWARDED", "[lists?.FORWARDED]", 1, "X,Y"),
        ("[lists?.['FORWARDED']]", "[lists?.[\"FORWARDED\"]]", 1, "X,Y"),
        ("[lists?.FORWARDED!]", "[lists?.FORWARDED]", 1, "X,Y"),
        ("[(lists as any)?.FORWARDED]", "[(lists)?.FORWARDED]", 1, "X,Y"),
        ("[lists?.ns.twice.both]", "", 2, "X,Y"),
        ("[(lists.ns?.twice).both]", "", 2, "X,Y"),
        ("[lists.Static?.of]", "", 1, "Y,X"),
        ("[Static?.of]", "", 1, "Y,X"),
        ("[Holder?.List]", "", 1, "Y"),
        ("[Statics?.list]", "", 1, "X"),
        ("[NESTED?.all]", "", 2, "A,B,X"),
        ("[CHAIN]", "", 1, "X,Y"),
        ("[lists?.GetList()]", "", 1, "X,Y"),
        ("[Lists?.Get()]", "", 1, "X,Y"),
        ("[forwardRef(() => lists?.Shared)]", "", 2, "X,Y"),
        // Names that say it themselves.
        ("[SharedImports]", "", 1, "X,Y"),
        ("[SharedComponents]", "", 1, "X,Y"),
        ("[SharedDirectives]", "", 1, "X,Y"),
        ("[SharedPipes]", "", 1, "X,Y"),
        ("[SharedModules]", "", 1, "X,Y"),
        ("[SharedDeclarations]", "", 1, "X,Y"),
        ("[Own]", "", 1, "X,Y"),
        // Or that do so in the file that has the list.
        ("[Renamed]", "", 1, "X,Y"),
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
        ("[Class, NoImports, lists.Class, OfBarrel]", "Class"),
        ("[lists?.X, lists?.PLAIN]", "X,Y"),
        // A difference that the README names: the file of a name like that of a class is not read.
        // The file of the list has a warning.
        ("[Shared]", "X,Y"),
    ] {
        let written: String = imports.chars().filter(|c| !c.is_whitespace()).collect();
        let full = format!("i0.ɵɵgetComponentDepsFactory(Test,{written})");
        assert_eq!(dependencies(imports), [full, classes.to_string()], "{imports}");
    }
}

/// Another file matters to a component only when it can have a list: without one the component is
/// not compiled again when the file of a class changes.
#[test]
fn the_file_of_a_class_is_no_dependency() {
    for (imports, files) in [
        ("[A, Class, NoImports, OfBarrel, lists.X, lists?.Y]", &[][..]),
        ("[X, forwardRef(() => A), ...[lists.Class]]", &[]),
        ("[lists.PLAIN]", &["lists.ts"]),
        ("[...Shared]", &["lists.ts"]),
        ("[SharedImports]", &["barrel.ts", "lists.ts"]),
    ] {
        let [full, _] = compile(imports);
        let mut found: Vec<_> = full
            .dependencies
            .iter()
            .filter_map(|file| std::path::Path::new(file).file_name()?.to_str())
            .collect();
        found.sort_unstable();
        assert_eq!(found, files, "{imports}");
    }
}

/// The names in the warnings for the file `lists.ts`, compiled next to `classes.ts`.
fn warned(lists: &str, compilation_mode: CompilationMode) -> Vec<String> {
    let dir = TempDir::new().unwrap();
    let write = |name: &str, code: &str| {
        let path = dir.path().join(name);
        std::fs::write(&path, code).unwrap();
        path
    };
    write(
        "classes.ts",
        "import {Directive, Injectable, NgModule} from '@angular/core';
@Directive({selector: '[a]'}) export class A {}
@NgModule({}) export class M {}
@Injectable() export class Service {}
export class Plain {}
export const LIST = [A];
",
    );
    let path = write("lists.ts", lists);
    let options = TransformOptions {
        compilation_mode,
        resolve_imported_values: true,
        ..TransformOptions::default()
    };
    let path = path.to_str().unwrap();
    let result = transform_angular_file(&Allocator::default(), path, lists, Some(&options), None);
    assert!(!result.has_errors(), "{lists}: {:?}", result.diagnostics);
    let label = |diagnostic: &oxc_diagnostics::OxcDiagnostic| {
        assert!(diagnostic.message.contains("a 'forwardRef' around it"), "{diagnostic:?}");
        diagnostic.labels[0].span().source_text(lists).to_string()
    };
    result.diagnostics.iter().map(label).collect()
}

/// A component doesn't read `Shared`, so the file that has it tells of it.
#[test]
fn a_list_under_the_name_of_a_class_has_a_warning() {
    let core = "import {Directive, forwardRef} from '@angular/core';";
    let classes = "import {A, M, Service, Plain, LIST} from './classes';";
    for (list, is_warned) in [
        ("[forwardRef(() => [A, M])]", true),
        ("[forwardRef(() => [M])]", true),
        ("forwardRef(() => [Own])", true),
        ("[Own, [forwardRef(() => LIST)]]", true),
        ("[forwardRef(() => LATE)]", true),
        // The runtime resolves these.
        ("[forwardRef(() => A), forwardRef(() => Own)]", false),
        ("[A, LIST]", false),
        // `providers`
        ("[forwardRef(() => [Service, Plain])]", false),
        ("{provide: Plain, useExisting: forwardRef(() => Service)}", false),
        ("[forwardRef(() => unknown)]", false),
        // It may be one class, which the runtime resolves.
        ("[forwardRef(() => unknown), A, Own]", false),
        ("[forwardRef(() => unknown()), A]", false),
        ("[forwardRef(() => unknown['A']), [A]]", false),
    ] {
        let file = |name: &str| {
            format!(
                "{core}\n{classes}\nexport const {name} = {list};\n\
                 @Directive({{selector: '[own]'}}) export class Own {{}}\nconst LATE = [Own];\n"
            )
        };
        let expected: &[&str] = if is_warned { &["Shared"] } else { &[] };
        assert_eq!(warned(&file("Shared"), CompilationMode::Full), expected, "{list}");
        // Components read these.
        for name in ["SHARED", "sharedClasses", "SharedImports"] {
            assert!(warned(&file(name), CompilationMode::Full).is_empty(), "{name} = {list}");
        }
        assert!(warned(&file("Shared"), CompilationMode::Partial).is_empty(), "{list}");
    }
    // Also in a file without a decorator, and not for what other files can't have.
    let list = "Shared = [forwardRef(() => [A])], Other = [A];\n";
    let exported = format!("{core}\n{classes}\nexport const {list}");
    assert_eq!(warned(&exported, CompilationMode::Full), ["Shared"]);
    let own = format!("{core}\n{classes}\nconst {list}");
    assert!(warned(&own, CompilationMode::Full).is_empty());
    // `export { }` has the name that counts.
    for (exports, expected) in [
        ("export {Own, Other, Shared};", &["Shared"] as &[&str]),
        ("export {SHARED as Panel};", &["Panel"]),
        ("export {Shared as SHARED, SHARED as SharedImports};", &[]),
        ("export {Other as Shared};", &[]),
    ] {
        let file = format!("{own}const SHARED = Shared;\nclass Own {{}}\n{exports}\n");
        assert_eq!(warned(&file, CompilationMode::Full), expected, "{exports}");
    }
}
