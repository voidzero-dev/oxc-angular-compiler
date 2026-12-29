//! What a declaration file (`.d.ts`) gives to decorator metadata: ngtsc's
//! evaluator reads the initializer of a `declare const`, else its type
//! (`StaticInterpreter.visitType`), the members of an enum and the static
//! members of a class. Every expected value and error is what ngtsc 22.3.4
//! gives for the same files, or the version named.

#![cfg(feature = "cross_file_elision")]

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    AngularVersion, TransformOptions, TransformResult, transform_angular_file,
};
use tempfile::TempDir;

/// `node_modules/consts/index.d.ts`, with what `tsc` writes and what a type can say.
const CONSTS: &str = r#"
export declare const INIT = "lib-foo";
export declare const NUM = 3;
export declare const TRUE = true;
export declare const TYPED: "lib-t";
export declare const STR: string;
export declare const OBJ: { readonly EVT: "evt" };
export declare const TUP: readonly ["a-one", "a-two"];
export declare const TUPN: [first: "n-one", second: "n-two"];
export declare const ARR: string[];
export declare const NUL: null;
export declare const TQ: typeof INIT;
export declare const TQ2: typeof Ns.INNER;
export declare const TQ3: typeof Ns.TYPED;
export declare const TQE: typeof E.A;
export declare const PAR: ("par-en");
export declare const INTER: { __brand: 1 } & "inter-b";
export declare const UNION: "u-a" | "u-b";
export declare const CLS: K;
export declare const CLST: typeof K;
export declare let LETV: "let-v";
export declare enum E { A = "e-a", B = "e-b" }
export declare enum N { A, B, C = 10, D }
export declare namespace Ns { const INNER = "ns-in"; const TYPED: "ns-t"; }
export declare class K { static readonly SEL = "k-sel"; static m(): string; static p: string; }
export declare function fn(a?: string): string;
export declare function over(a: string): string;
export declare function over(a: number): string;
export declare function gen<T>(a: T): T;
export declare const FNC: (v: unknown) => boolean;
declare const LOCAL: "lo-cal";
export { LOCAL as RENAMED };
export { FAR, FAR as FARTHER } from "./far";
export * from "./star";
export * as deep from "./star";
import { FAR as F2 } from "./far";
export { F2 };
import * as farNs from "./far";
export { farNs };
export declare const TIMP: typeof import("./far").FAR;
export declare const TNS: typeof farNs.FAR;
declare const _default: "de-fault";
export default _default;
"#;

fn write(dir: &TempDir, name: &str, content: &str) {
    let path = dir.path().join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, content).unwrap();
}

/// The package `consts`, with JavaScript that says something else.
fn consts() -> TempDir {
    let dir = TempDir::new().unwrap();
    write(&dir, "node_modules/consts/package.json", r#"{"name":"consts","main":"index.js"}"#);
    write(&dir, "node_modules/consts/index.js", "export const INIT = 'from-js';");
    write(&dir, "node_modules/consts/index.d.ts", CONSTS);
    write(&dir, "node_modules/consts/far.d.ts", "export declare const FAR = \"fa-r\";\n");
    write(&dir, "node_modules/consts/star.d.ts", "export declare const STAR: \"st-ar\";\n");
    dir
}

fn transform(dir: &TempDir, version: Option<&str>, source: &str) -> TransformResult {
    let source = format!(
        "import {{Component, Directive, HostBinding, HostListener, Input, Output, Pipe, ViewChild}} \
         from '@angular/core';\nimport D, * as ns from 'consts';\nimport {{{}}} from 'consts';\n{source}\n",
        "INIT, NUM, TRUE, TYPED, STR, OBJ, TUP, TUPN, ARR, NUL, TQ, TQ2, TQ3, TQE, PAR, INTER, UNION, \
         CLS, CLST, LETV, E, N, Ns, K, fn, over, gen, FNC, RENAMED, FAR, FARTHER, STAR, deep, F2, \
         farNs, TIMP, TNS"
    );
    write(dir, "src/a.ts", &source);
    let options = TransformOptions {
        resolve_imported_values: true,
        angular_version: version.and_then(AngularVersion::parse),
        ..Default::default()
    };
    let path = dir.path().join("src/a.ts");
    let allocator = Allocator::default();
    transform_angular_file(&allocator, path.to_str().unwrap(), &source, Some(&options), None)
}

fn errors(result: &TransformResult) -> Vec<String> {
    result.diagnostics.iter().map(|d| d.message.to_string()).collect()
}

fn compact(code: &str) -> String {
    code.chars().filter(|c| !c.is_whitespace()).collect()
}

/// `selector: {expr}` has the value `Ok`, or gives the error `Err` ends with.
fn assert_selector(dir: &TempDir, version: Option<&str>, expr: &str, expected: Result<&str, &str>) {
    let source = format!(
        "@Component({{selector: {expr}, template: ''}}) export class A {{ x = [{expr}]; }}"
    );
    let result = transform(dir, version, &source);
    match expected {
        Ok(value) => {
            assert_eq!(errors(&result), Vec::<String>::new(), "{expr} in {version:?}");
            let selectors = format!("selectors:[[\"{value}\"]]");
            assert!(compact(&result.code).contains(&selectors), "{expr}: {}", result.code);
        }
        Err(reason) => {
            let message = format!("selector must be a string {reason}");
            assert_eq!(errors(&result), [message], "{expr} in {version:?}");
        }
    }
}

const UNKNOWN: &str = "Value could not be determined statically.";

#[test]
fn a_declared_value_is_read_from_its_initializer_or_type() {
    let dir = consts();
    for (expr, value) in [
        ("INIT", "lib-foo"),
        ("TYPED", "lib-t"),
        ("LETV", "let-v"),
        ("TUP[0]", "a-one"),
        ("TUPN[1]", "n-two"),
        ("TQ", "lib-foo"),
        ("TQ2", "ns-in"),
        ("K.SEL", "k-sel"),
        ("CLST.SEL", "k-sel"),
        ("RENAMED", "lo-cal"),
        ("FAR", "fa-r"),
        ("FARTHER", "fa-r"),
        ("STAR", "st-ar"),
        ("deep.STAR", "st-ar"),
        ("F2", "fa-r"),
        ("farNs.FAR", "fa-r"),
        ("TNS", "fa-r"),
        ("D", "de-fault"),
        ("ns.INIT", "lib-foo"),
        ("ns.STAR", "st-ar"),
        ("ns.deep.STAR", "st-ar"),
        ("({...ns}).STAR", "st-ar"),
        ("`${INIT}-${NUM}-${TRUE}-${NUL}`", "lib-foo-3-true-null"),
        ("`${E.A}-${N.B}-${N.D}`", "e-a-1-3"),
        ("TRUE ? 'a-a' : 'b-b'", "a-a"),
        ("NUL || 'a-a'", "a-a"),
        ("INIT.concat('-c')", "lib-foo-c"),
        ("[...TUP][1]", "a-two"),
        ("({'lib-foo': 'v-v'})[INIT]", "v-v"),
        // What is only a reference is truthy.
        ("STR ? 'a-a' : 'b-b'", "a-a"),
        ("!K ? 'a-a' : 'b-b'", "b-b"),
        ("(fn && 'a-a')", "a-a"),
        ("[...ARR, 'x-y'][1]", "x-y"),
    ] {
        assert_selector(&dir, None, expr, Ok(value));
    }
}

#[test]
fn a_declaration_with_no_value_is_a_reference_to_it() {
    let dir = consts();
    for (expr, reason) in [
        ("STR", "Value is a reference to 'STR'."),
        ("OBJ", "Value is a reference to 'OBJ'."),
        ("ARR", "Value is a reference to 'ARR'."),
        ("UNION", "Value is a reference to 'UNION'."),
        ("TQE", "Value is a reference to 'A'."),
        ("CLS", "Value is a reference to 'K'."),
        ("CLST", "Value is a reference to 'K'."),
        ("K", "Value is a reference to 'K'."),
        ("K.m", "Value is a reference to 'm'."),
        ("K.p", "Value is a reference to 'p'."),
        ("Ns", "Value is a reference to 'Ns'."),
        ("fn", "Value is a reference to 'fn'."),
        ("ns.STR", "Value is a reference to 'STR'."),
        ("K.nope", "Value is of type 'undefined'."),
        // ngtsc looks for `declare` on the statement, not on the namespace.
        ("TQ3", "Value is of type 'undefined'."),
        ("ns.nope", "Value is of type 'undefined'."),
        ("deep", "Value is of type '(module)'."),
        ("ns", "Value is of type '(module)'."),
        ("NUM", "Value is of type 'number'."),
        ("NUL", "Value is of type 'null'."),
        ("TUP", "Value is of type '[string, string]'."),
        ("E", "Value is of type '{ A: E; B: E }'."),
        // An object type is not read, and a function has no body.
        ("OBJ.EVT", UNKNOWN),
        ("Ns.INNER", UNKNOWN),
        ("fn()", UNKNOWN),
        ("K.m()", UNKNOWN),
        ("`a${STR}`", UNKNOWN),
        ("STR + '-x'", UNKNOWN),
        ("'a'.concat(STR)", UNKNOWN),
        ("({'lib-foo': 'v-v'})[STR]", UNKNOWN),
        ("({...OBJ, a: 'b'}).a", UNKNOWN),
    ] {
        assert_selector(&dir, None, expr, Err(reason));
    }
}

/// `visitType` learned to read `typeof ns.X` in 21.0.7 and 21.1.0-rc.0,
/// references to classes and `import('...')` in 22.0.0-rc.2, and types in
/// parentheses and intersections in 22.3.0-next.0. An enum member without an
/// initializer has a value since 19.1.5 and 19.2.0-next.2.
#[test]
fn the_types_that_a_version_reads() {
    let dir = consts();
    for (version, expr, expected) in [
        ("22.3.4", "TIMP", Ok("fa-r")),
        ("22.0.0", "TIMP", Ok("fa-r")),
        ("21.2.0", "TIMP", Err("Value is a reference to 'TIMP'.")),
        ("22.0.0", "CLS", Err("Value is a reference to 'K'.")),
        ("21.2.0", "CLS", Err("Value is a reference to 'CLS'.")),
        ("22.3.4", "PAR", Ok("par-en")),
        ("22.2.0", "PAR", Err("Value is a reference to 'PAR'.")),
        ("22.3.4", "INTER", Ok("inter-b")),
        ("22.2.0", "INTER", Err("Value is a reference to 'INTER'.")),
        ("21.2.0", "TQ2", Ok("ns-in")),
        ("21.0.0", "TQ2", Err("Value is a reference to 'TQ2'.")),
        ("19.2.17", "`a-${N.D}`", Ok("a-3")),
        ("19.2.0-next.2", "`a-${N.D}`", Ok("a-3")),
        ("19.2.0-next.1", "`a-${N.D}`", Ok("a-undefined")),
        ("19.0.0", "`a-${N.D}`", Ok("a-undefined")),
        ("19.0.0", "TYPED", Ok("lib-t")),
        ("19.0.0", "TUPN[1]", Ok("n-two")),
        ("19.0.0", "CLST.SEL", Ok("k-sel")),
    ] {
        assert_selector(&dir, Some(version), expr, expected);
    }
}

#[test]
fn a_declared_value_works_in_every_option() {
    let dir = consts();
    let result = transform(
        &dir,
        None,
        r"@Directive({
  selector: `[${INIT}]`, exportAs: INIT, inputs: [INIT, {name: 'b', alias: TYPED}], outputs: TUP as any,
  host: {[INIT]: 'a', title: E.A as any},
})
export class A {
  @Input(INIT) c: any; @Input({alias: 'd-' + INIT, required: TRUE}) d: any; @Output(INIT) e: any;
  @HostBinding(INIT) f: any; @HostListener(INIT, TUP as any) g() {}
  @ViewChild(INIT, {static: TRUE}) h: any;
}
@Pipe({name: INIT}) export class P { transform() {} }
@Component({selector: 'a-c', template: INIT, styles: [INIT + '{color:red}']}) export class C {}",
    );
    assert_eq!(errors(&result), Vec::<String>::new());
    let code = compact(&result.code);
    for part in [
        r#"selectors:[["","lib-foo",""]]"#,
        r#"exportAs:["lib-foo"]"#,
        r#""lib-foo":"lib-foo",b:[0,"lib-t","b"],c:[0,"lib-foo","c"],d:[0,"d-lib-foo","d"]"#,
        r#"outputs:{"a-one":"a-one","a-two":"a-two",e:"lib-foo"}"#,
        r#"hostAttrs:["lib-foo","a","title","e-a"]"#,
        r#"i0.ɵɵlistener("lib-foo""#,
        "returnctx.g((ctx.a-ctx.one),(ctx.a-ctx.two))",
        r#"i0.ɵɵdomProperty("lib-foo",ctx.f)"#,
        r#"_c0=["lib-foo"]"#,
        "i0.ɵɵviewQuery(_c0,7)",
        r#"name:"lib-foo""#,
        r#"i0.ɵɵtext(0,"lib-foo")"#,
        r#"styles:["lib-foo[_ngcontent-%COMP%]{color:red}"]"#,
    ] {
        assert!(code.contains(part), "{part} in {}", result.code);
    }
}

#[test]
fn a_host_key_with_no_value_leaves_no_object() {
    let dir = consts();
    let result =
        transform(&dir, None, "@Directive({selector: 'a', host: {[STR]: 'a'}}) export class A {}");
    let message = format!("Decorator host metadata must be an object {UNKNOWN}");
    assert_eq!(errors(&result), [message]);
}

/// The value of an option that `STR`, a reference, isn't.
#[test]
fn a_reference_is_no_host_value() {
    let dir = consts();
    let result =
        transform(&dir, None, "@Directive({selector: 'a', host: {title: STR}}) export class A {}");
    assert_eq!(
        errors(&result),
        ["Decorator host metadata must be a string -> string object, but found unparseable value \
          Value is a reference to 'STR'."]
    );
}

#[test]
fn a_transform_of_a_package_is_checked() {
    let dir = consts();
    for (transform_expr, expected) in [
        ("fn", None),
        (
            "K.m",
            Some("Input transform function could not be referenced Value is a reference to 'm'."),
        ),
        (
            "over",
            Some(
                "Input transform function cannot have multiple signatures Value is a reference to 'over'.",
            ),
        ),
        ("gen", Some("Input transform function cannot be generic Value is a reference to 'gen'.")),
        ("FNC", Some("Input transform must be a function Value is a reference to 'FNC'.")),
        ("K", Some("Input transform must be a function Value is a reference to 'K'.")),
    ] {
        let source = format!(
            "@Directive({{selector: 'a'}}) export class A {{ @Input({{transform: {transform_expr} as any}}) x: any; }}"
        );
        let found = errors(&transform(&dir, None, &source));
        assert_eq!(found, expected.into_iter().collect::<Vec<_>>(), "{transform_expr}");
    }
}

#[test]
fn a_reference_of_a_package_stays_the_predicate_of_a_query() {
    let dir = consts();
    let result = transform(
        &dir,
        None,
        "@Component({selector: 'a', template: ''}) export class A { @ViewChild(K) k: any; }",
    );
    assert_eq!(errors(&result), Vec::<String>::new());
    assert!(compact(&result.code).contains("i0.ɵɵviewQuery(K,5)"), "{}", result.code);
}

/// A library built next to the app: the file is watched. What a package has is
/// not, and neither is the JavaScript that belongs to a declaration file.
#[test]
fn a_declaration_file_outside_a_package_is_a_dependency() {
    let dir = consts();
    write(&dir, "src/lib/c.d.ts", "export * from './d.js';");
    write(&dir, "src/lib/d.d.ts", "export declare const LIB: \"li-b\";");
    write(&dir, "src/lib/c.js", "export const LIB = 'from-js';");
    for path in ["./lib/c", "./lib/c.js"] {
        let result = transform(
            &dir,
            None,
            &format!(
                "import {{LIB}} from '{path}';\n\
                 @Component({{selector: LIB + INIT, template: ''}}) export class A {{}}"
            ),
        );
        assert_eq!(errors(&result), Vec::<String>::new());
        assert!(compact(&result.code).contains(r#"selectors:[["li-blib-foo"]]"#), "{path}");
        let mut files: Vec<_> = result
            .dependencies
            .iter()
            .filter_map(|file| std::path::Path::new(file).file_name()?.to_str())
            .collect();
        files.sort_unstable();
        assert_eq!(files, ["c.d.ts", "d.d.ts"], "{path}");
    }
}

/// `declare const` without `export` is an export of a declaration file that has
/// no `export {}` or `export default` of a value.
#[test]
fn a_declaration_file_exports_what_it_declares() {
    let dir = consts();
    write(&dir, "node_modules/all/star.d.ts", "export {};");
    let unknown = || Some(format!("selector must be a string {UNKNOWN}"));
    for (rest, expected) in [
        ("", None),
        ("export default class Q {}", None),
        ("export default function f(): void;", None),
        ("export default interface I {}", None),
        ("export {};", unknown()),
        ("export default A1;", unknown()),
        ("export * from './star';", unknown()),
    ] {
        let types =
            format!("declare const A1: \"a1-a\";\nexport declare const B1: \"b\";\n{rest}\n");
        write(&dir, "node_modules/all/index.d.ts", &types);
        let result = transform(
            &dir,
            None,
            "import {A1, B1} from 'all';\n\
             @Component({selector: A1 + B1, template: ''}) export class A {}",
        );
        assert_eq!(errors(&result), expected.into_iter().collect::<Vec<_>>(), "{rest}");
    }
}

/// ngtsc can't tell what a module with `export =`, or of JSON, doesn't export.
#[test]
fn a_module_that_is_one_value_has_no_known_exports() {
    let dir = consts();
    let types = "declare namespace N { const Z: \"z-z\"; }\nexport = N;\n";
    write(&dir, "node_modules/one/index.d.ts", types);
    write(&dir, "src/value.json", r#"{"sel": "j-j"}"#);
    write(&dir, "src/list.json", r#"["sel"]"#);
    for module in ["one", "./value.json", "./list.json"] {
        let source = format!(
            "import * as one from '{module}';\n\
             @Component({{selector: one.Z, template: ''}}) export class A {{}}"
        );
        let expected = [format!("selector must be a string {UNKNOWN}")];
        assert_eq!(errors(&transform(&dir, None, &source)), expected, "{module}");
    }
}
