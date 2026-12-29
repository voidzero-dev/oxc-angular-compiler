//! End-to-end tests for `TransformOptions::resolve_imported_values`
//! (#518): decorator metadata that references values exported from other
//! files (`inputs: INPUTS`, `@Input(OPTS)`) must evaluate like ngtsc's
//! program-wide checker instead of erroring with "imported from another
//! module". What can't be resolved gives ngtsc's error.

#![cfg(feature = "cross_file_elision")]

use oxc_allocator::Allocator;
use oxc_angular_compiler::parser::{DepthLimits, on_large_stack, with_depth_limits};
use oxc_angular_compiler::{
    AngularVersion, ModuleCache, TransformOptions, TransformResult, transform_angular_file,
};
use tempfile::TempDir;

fn create_test_file(dir: &std::path::Path, name: &str, content: &str) -> std::path::PathBuf {
    let path = dir.join(name);
    if let Some(parent) = path.parent() {
        std::fs::create_dir_all(parent).unwrap();
    }
    std::fs::write(&path, content).unwrap();
    path
}

/// The whitespace-free `ɵɵdefineDirective` call for `class_name`.
fn define_call(code: &str, class_name: &str) -> String {
    let compact: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    let start = compact.find(&format!("({{type:{class_name},")).expect("define call");
    let end = compact[start..].find("});").map_or(compact.len(), |i| start + i);
    compact[start..end].to_string()
}

fn transform(dir: &TempDir, source: &str, options: &TransformOptions) -> TransformResult {
    let path = create_test_file(dir.path(), "app/test.ts", source);
    let allocator = Allocator::default();
    transform_angular_file(&allocator, path.to_str().unwrap(), source, Some(options), None)
}

fn resolve_options() -> TransformOptions {
    TransformOptions { resolve_imported_values: true, ..Default::default() }
}

fn error_messages(result: &TransformResult) -> String {
    result.diagnostics.iter().map(|d| d.to_string()).collect::<Vec<_>>().join("\n")
}

/// Whether the only diagnostic is the warning that `inputs` depends on `name`, whose file isn't
/// found.
fn assert_inputs_not_found(result: &TransformResult, name: &str) {
    let [warning] = &result.diagnostics[..] else { panic!("{}", error_messages(result)) };
    assert_eq!(warning.severity, oxc_diagnostics::Severity::Warning);
    assert_eq!(
        warning.message,
        format!(
            "@Directive.inputs depends on '{name}', whose value could not be read from the module \
             it is imported from."
        )
    );
}

/// ngtsc's error for `inputs` that no declaration is found for.
const UNKNOWN_INPUTS: &str =
    "Failed to resolve @Directive.inputs to an array Value could not be determined statically.";

#[test]
fn imported_inputs_array_evaluates() {
    let dir = TempDir::new().unwrap();
    create_test_file(dir.path(), "app/meta.ts", "export const INPUTS = ['x', 'y: why'];");
    let result = transform(
        &dir,
        r#"import { Directive } from '@angular/core';
import { INPUTS } from './meta';
@Directive({ selector: 'a', inputs: INPUTS })
export class A {}
"#,
        &resolve_options(),
    );
    assert!(!result.has_errors(), "{}", error_messages(&result));
    assert!(
        define_call(&result.code, "A").contains(r#"inputs:{x:"x",y:[0,"why","y"]}"#),
        "{}",
        define_call(&result.code, "A")
    );
}

#[test]
fn input_member_options_object_evaluates() {
    let dir = TempDir::new().unwrap();
    create_test_file(
        dir.path(),
        "app/meta.ts",
        "export const OPTS = { alias: 'r', required: true };",
    );
    let result = transform(
        &dir,
        r#"import { Directive, Input } from '@angular/core';
import { OPTS } from './meta';
@Directive({ selector: 'a' })
export class A { @Input(OPTS) prop?: string; }
"#,
        &resolve_options(),
    );
    assert!(!result.has_errors(), "{}", error_messages(&result));
    assert!(
        define_call(&result.code, "A").contains(r#"inputs:{prop:[0,"r","prop"]}"#),
        "{}",
        define_call(&result.code, "A")
    );
}

#[test]
fn namespace_import_member_evaluates() {
    let dir = TempDir::new().unwrap();
    create_test_file(dir.path(), "app/meta.ts", "export const X = { alias: 'x-x' };");
    let result = transform(
        &dir,
        r#"import { Directive, Input } from '@angular/core';
import * as meta from './meta';
@Directive({ selector: 'a' })
export class A { @Input(meta.X) prop?: string; }
"#,
        &resolve_options(),
    );
    assert!(!result.has_errors(), "{}", error_messages(&result));
    assert!(
        define_call(&result.code, "A").contains(r#"inputs:{prop:[0,"x-x","prop"]}"#),
        "{}",
        define_call(&result.code, "A")
    );
}

#[test]
fn imported_values_follow_re_export_chain() {
    let dir = TempDir::new().unwrap();
    create_test_file(dir.path(), "app/impl.ts", "export const INPUTS = ['x'];");
    create_test_file(dir.path(), "app/inner.ts", "export { INPUTS as X } from './impl';");
    create_test_file(dir.path(), "app/outer.ts", "export * from './inner';");
    let result = transform(
        &dir,
        r#"import { Directive } from '@angular/core';
import { X } from './outer';
@Directive({ selector: 'a', inputs: X })
export class A {}
"#,
        &resolve_options(),
    );
    assert!(!result.has_errors(), "{}", error_messages(&result));
    assert!(
        define_call(&result.code, "A").contains(r#"inputs:{x:"x"}"#),
        "{}",
        define_call(&result.code, "A")
    );
}

#[test]
fn read_files_are_reported_as_dependencies() {
    let dir = TempDir::new().unwrap();
    let meta = create_test_file(dir.path(), "app/meta.ts", "export const INPUTS = ['x'];");
    let result = transform(
        &dir,
        r#"import { Directive } from '@angular/core';
import { INPUTS } from './meta';
@Directive({ selector: 'a', inputs: INPUTS })
export class A {}
"#,
        &resolve_options(),
    );
    assert!(!result.has_errors(), "{}", error_messages(&result));
    // Compare canonicalized paths: the resolver's `full_path()` can differ
    // from `tempdir`'s form (macOS /var -> /private/var, Windows `\\?\`
    // verbatim prefixes and 8.3 short names like RUNNER~1).
    let meta = std::fs::canonicalize(&meta).unwrap();
    assert!(
        result.dependencies.iter().any(|d| std::fs::canonicalize(d).is_ok_and(|c| c == meta)),
        "dependencies {:?} should contain {}",
        result.dependencies,
        meta.display()
    );
}

/// `./other` doesn't exist. Without a tsconfig, ngtsc can have `rootDirs` that find it.
#[test]
fn an_unresolvable_import_is_not_statically_known() {
    let dir = TempDir::new().unwrap();
    let tsconfig = create_test_file(dir.path(), "tsconfig.json", "{}");
    for (meta, import) in [
        ("import { OTHER } from './other';\nexport const INPUTS = OTHER;", "{ INPUTS }"),
        ("export { INPUTS } from './other';", "{ INPUTS }"),
        ("export * from './other';", "{ INPUTS }"),
        ("export { default } from './other.js';", "INPUTS"),
    ] {
        create_test_file(dir.path(), "app/meta.ts", meta);
        let source = format!(
            "import {{ Directive }} from '@angular/core';
import {import} from './meta';
@Directive({{ selector: 'a', inputs: INPUTS }})
export class A {{}}
"
        );
        let result = transform(&dir, &source, &resolve_options());
        assert_inputs_not_found(&result, "INPUTS");
        let options =
            TransformOptions { tsconfig_path: Some(tsconfig.clone()), ..resolve_options() };
        assert_eq!(error_messages(&transform(&dir, &source, &options)), UNKNOWN_INPUTS, "{meta}");
    }
}

/// The imports of a file that isn't there, and of what another file of the program can declare.
#[test]
fn an_import_without_a_file_has_no_value() {
    let dir = TempDir::new().unwrap();
    let tsconfig = create_test_file(dir.path(), "tsconfig.json", "{}");
    let options = TransformOptions { tsconfig_path: Some(tsconfig), ..resolve_options() };
    let compile = |import: &str, value: &str| {
        let source = format!(
            "import {{ Directive }} from '@angular/core';
{import};
@Directive({{ selector: 'x', exportAs: {value} }})
export class A {{}}
"
        );
        transform(&dir, &source, &options)
    };
    for (import, value) in [
        ("import { a } from './other'", "a"),
        ("import a from '../other/other'", "a"),
        ("import { a } from './other.js'", "a"),
        ("import { a } from './other'", "a()"),
        ("import * as ns from './other'", "ns"),
        ("import * as ns from './other'", "ns.a"),
        ("import ns = require('./other')", "ns.a"),
    ] {
        assert_eq!(
            error_messages(&compile(import, value)),
            "exportAs must be a string Value could not be determined statically.",
            "{import}"
        );
    }
    // `declare module 'other' { export const a = 'x'; }`, and the same for `*.svg` and `*?raw`.
    for import in [
        "import { a } from 'other'",
        "import { a } from './other.svg'",
        "import { a } from './other?raw'",
    ] {
        let result = compile(import, "a");
        assert_eq!(
            error_messages(&result),
            "@Directive.exportAs depends on 'a', whose value could not be read from the module it \
             is imported from.",
            "{import}"
        );
        assert!(!result.has_errors(), "{import}");
    }
}

#[test]
fn a_missing_export_is_not_statically_known() {
    let dir = TempDir::new().unwrap();
    create_test_file(dir.path(), "app/meta.ts", "export const OTHER = ['x'];");
    let result = transform(
        &dir,
        r#"import { Directive } from '@angular/core';
import { INPUTS } from './meta';
@Directive({ selector: 'a', inputs: INPUTS })
export class A {}
"#,
        &resolve_options(),
    );
    assert!(result.has_errors());
    assert!(error_messages(&result).contains(UNKNOWN_INPUTS), "{}", error_messages(&result));
}

#[test]
fn feature_off_keeps_diagnostic() {
    let dir = TempDir::new().unwrap();
    create_test_file(dir.path(), "app/meta.ts", "export const INPUTS = ['x'];");
    let result = transform(
        &dir,
        r#"import { Directive } from '@angular/core';
import { INPUTS } from './meta';
@Directive({ selector: 'a', inputs: INPUTS })
export class A {}
"#,
        &TransformOptions::default(),
    );
    assert!(result.has_errors());
    assert!(
        error_messages(&result).contains("'INPUTS', which is imported from another module"),
        "{}",
        error_messages(&result)
    );
}

#[test]
fn a_missing_package_is_told() {
    let dir = TempDir::new().unwrap();
    let result = transform(
        &dir,
        r#"import { Directive } from '@angular/core';
import { INPUTS } from 'some-pkg';
@Directive({ selector: 'a', inputs: INPUTS })
export class A {}
"#,
        &resolve_options(),
    );
    assert_inputs_not_found(&result, "INPUTS");
}

// `styles` in `@Component` resolves through the same imported bindings.

#[test]
fn imported_styles_array_evaluates() {
    let dir = TempDir::new().unwrap();
    create_test_file(dir.path(), "app/meta.ts", "export const STYLES = ['.a { color: red }'];");
    let result = transform(
        &dir,
        r#"import { Component } from '@angular/core';
import { STYLES } from './meta';
@Component({ selector: 'x', template: '', styles: STYLES })
export class X {}
"#,
        &resolve_options(),
    );
    assert!(!result.has_errors(), "{}", error_messages(&result));
    assert!(
        define_call(&result.code, "X").contains(r#"styles:[".a[_ngcontent-%COMP%]{color:red}"]"#),
        "{}",
        define_call(&result.code, "X")
    );
}

/// ngtsc keeps `EnumValue` identity across module resolution: an imported
/// enum member in `styles` is the same `Value is of type 'E'` error a
/// same-file one reports, not a string silently unwrapped to its value.
#[test]
fn imported_enum_member_is_not_a_string() {
    let dir = TempDir::new().unwrap();
    create_test_file(dir.path(), "app/meta.ts", "export enum E { A = '.a { color: red }' }");
    let result = transform(
        &dir,
        r#"import { Component } from '@angular/core';
import { E } from './meta';
@Component({ selector: 'x', template: '', styles: [E.A] })
export class X {}
"#,
        &resolve_options(),
    );
    assert!(result.has_errors());
    assert!(
        error_messages(&result)
            .contains("Failed to resolve styles at position 0 to a string Value is of type 'E'."),
        "{}",
        error_messages(&result)
    );
}

/// `host` goes through the same evaluator, so an imported object or string resolves
/// in a spread, as the whole host and as an entry's value.
#[test]
fn imported_host_metadata_evaluates() {
    let dir = TempDir::new().unwrap();
    create_test_file(
        dir.path(),
        "app/meta.ts",
        "export const SHARED = { '(press)': 'go()' };\nexport const NAME = 'button';",
    );
    let listener =
        r#"i0.ɵɵlistener("press",functionA_press_HostBindingHandler(){returnctx.go();})"#;
    for (host, attrs) in
        [("{ ...SHARED, role: NAME }", Some(r#"hostAttrs:["role","button"]"#)), ("SHARED", None)]
    {
        let source = format!(
            "import {{ Directive }} from '@angular/core';
import {{ SHARED, NAME }} from './meta';
@Directive({{ selector: '[a]', host: {host} }})
export class A {{ go() {{}} }}
"
        );
        let result = transform(&dir, &source, &resolve_options());
        assert!(!result.has_errors(), "{}", error_messages(&result));
        let compact: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(compact.contains(listener), "`host: {host}`:\n{compact}");
        if let Some(attrs) = attrs {
            assert!(compact.contains(attrs), "`host: {host}`:\n{compact}");
        }
    }
}

/// Without the option the import is not read, and the host is reported, not dropped.
#[test]
fn imported_host_metadata_without_the_option_is_reported() {
    let dir = TempDir::new().unwrap();
    create_test_file(dir.path(), "app/meta.ts", "export const SHARED = { '(press)': 'go()' };");
    let result = transform(
        &dir,
        r#"import { Directive } from '@angular/core';
import { SHARED } from './meta';
@Directive({ selector: '[a]', host: { ...SHARED } })
export class A { go() {} }
"#,
        &TransformOptions::default(),
    );
    assert!(
        error_messages(&result).contains(
            "@Directive.host depends on 'SHARED', which is imported from another module."
        ),
        "{}",
        error_messages(&result)
    );

    // All exports of a module.
    let result = transform(
        &dir,
        r#"import { Directive } from '@angular/core';
import * as meta from './meta';
@Directive({ selector: '[a]', host: { ...meta } })
export class A { go() {} }
"#,
        &TransformOptions::default(),
    );
    assert!(
        error_messages(&result)
            .contains("@Directive.host depends on 'meta', which is imported from another module."),
        "{}",
        error_messages(&result)
    );
}

/// `import * as ns` spreads all of the module's exports into the host map,
/// like ngtsc's `ResolvedModule.getExports()` — direct exports and ones a
/// star export forwards. An export whose value can't be read is an error on
/// its entry, not a dropped key.
#[test]
fn namespace_import_spreads_into_host() {
    let dir = TempDir::new().unwrap();
    create_test_file(dir.path(), "app/impl.ts", "export const VIA = 'v';");
    create_test_file(dir.path(), "app/barrel.ts", "export * from './impl';");
    create_test_file(
        dir.path(),
        "app/meta.ts",
        "export const ROLE = 'button';\nexport const TITLE = 't';",
    );
    create_test_file(
        dir.path(),
        "app/outer.ts",
        "import * as inner from './meta';\nimport * as barrel from './barrel';\n\
         export { inner };\nexport * as star from './meta';\nexport const OBJECT = { barrel: barrel };",
    );
    for (source, want) in [
        (
            r#"import { Directive } from '@angular/core';
import * as meta from './meta';
@Directive({ selector: '[a]', host: { ...meta } })
export class A { go() {} }
"#,
            [r#""ROLE","button""#, r#""TITLE","t""#].as_slice(),
        ),
        (
            r#"import { Directive } from '@angular/core';
import * as barrel from './barrel';
@Directive({ selector: '[a]', host: { ...barrel } })
export class A { go() {} }
"#,
            [r#""VIA","v""#].as_slice(),
        ),
        // A namespace that another file exports.
        (
            r"import { Directive } from '@angular/core';
import { inner } from './outer';
@Directive({ selector: '[a]', host: { ...inner } })
export class A { go() {} }
",
            [r#""ROLE","button""#, r#""TITLE","t""#].as_slice(),
        ),
        (
            r"import { Directive } from '@angular/core';
import * as outer from './outer';
@Directive({ selector: '[a]', host: { ...outer.star, ...outer.OBJECT.barrel } })
export class A { go() {} }
",
            [r#""ROLE","button""#, r#""TITLE","t""#, r#""VIA","v""#].as_slice(),
        ),
    ] {
        let result = transform(&dir, source, &resolve_options());
        assert!(!result.has_errors(), "{}", error_messages(&result));
        let compact: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
        for needle in want {
            assert!(compact.contains(needle), "missing `{needle}` in:\n{compact}");
        }
    }

    // An export that can't be read statically reports the entry: upstream
    // emits its expression for a plain attribute, which is written in the
    // other file and can't be emitted in this one (a declared divergence).
    create_test_file(
        dir.path(),
        "app/bad.ts",
        "declare function make(): string;\nexport const F = make();",
    );
    let result = transform(
        &dir,
        r#"import { Directive } from '@angular/core';
import * as bad from './bad';
@Directive({ selector: '[a]', host: { ...bad } })
export class A { go() {} }
"#,
        &resolve_options(),
    );
    assert!(
        error_messages(&result).contains("value of 'F' could not be determined statically"),
        "{}",
        error_messages(&result)
    );
}

/// A file that is no ES module has no exports that could be told (`getExportsOfModule`). With
/// `export =`, the namespace is that value.
#[test]
fn a_spread_namespace_of_a_file_without_exports() {
    let dir = TempDir::new().unwrap();
    let source = "import { Directive } from '@angular/core';\nimport * as ns from './other';\n\
                  @Directive({ selector: '[a]', host: { ...ns } })\nexport class A {}\n";
    for (other, is_known) in [
        ("export {};", true),
        ("const a = '1';", false),
        ("const o = { a: '1' };\nexport = o;", true),
    ] {
        create_test_file(dir.path(), "app/other.ts", other);
        let result = transform(&dir, source, &resolve_options());
        assert_eq!(result.has_errors(), !is_known, "{other}: {}", error_messages(&result));
    }
}

/// Where a same-file enum member acts as its value (a string operand of
/// `+`), an imported one does too.
#[test]
fn imported_enum_member_in_concatenation() {
    let dir = TempDir::new().unwrap();
    create_test_file(dir.path(), "app/meta.ts", "export enum E { A = '.a' }");
    let result = transform(
        &dir,
        r#"import { Component } from '@angular/core';
import { E } from './meta';
@Component({ selector: 'x', template: '', styles: [E.A + ' { color: red }'] })
export class X {}
"#,
        &resolve_options(),
    );
    assert!(!result.has_errors(), "{}", error_messages(&result));
    assert!(
        define_call(&result.code, "X").contains(r#"styles:[".a[_ngcontent-%COMP%]{color:red}"]"#),
        "{}",
        define_call(&result.code, "X")
    );
}

/// A host attribute computed from an import ngtsc can't evaluate either is
/// emitted as written (ngtsc_spec.ts: "should accept dynamic host attribute
/// bindings").
#[test]
fn dynamic_host_attribute_from_an_unreadable_import() {
    let dir = TempDir::new().unwrap();
    create_test_file(dir.path(), "app/other.d.ts", "export declare const foo: any;");
    let result = transform(
        &dir,
        r#"import { Component } from '@angular/core';
import { foo } from './other';
const test = foo.bar();
@Component({ selector: 'test', template: '', host: { 'test': test } })
export class TestCmp {}
"#,
        &resolve_options(),
    );
    assert!(!result.has_errors(), "{}", error_messages(&result));
    let definition = define_call(&result.code, "TestCmp");
    assert!(definition.contains(r#"hostAttrs:["test",test]"#), "{definition}");
}

/// Declarations for the tests of imported classes and functions.
const V: &str = r"
import { InjectionToken } from '@angular/core';
import * as d from './d';
import { base, wrap, Other, twice } from './d';
export { d };
export * as all from './d';
export class K { static sel = 'k' + base; static readonly N = { a: 'ka' }; static make(x: string) { return wrap(x); } static cls = Other; static o = Other.sel; }
export function hf(x: string, y = 'dflt') { return x + y; }
export const arrow = (x: string) => x + '!';
export const lists = { ins: ['a', 'b: c'], tok: new InjectionToken<any>('x'), cls: K, ns: d };
export const mixed = ['a', Date.now() + '', 'c'];
export const viaCall = twice('q');
export function loop(n: number): any { return loop2(n); }
export function loop2(n: number): any { return loop(n); }
export default class Def { static sel = 'def'; }
export const [arr0, { deepv }] = ['x0', { deepv: 'dv' }];
export function ident(x: any) { return x; }
export function rest(...xs: string[]) { return xs; }
";
const D: &str = r"
import { K } from './v';
export const base = 'base';
export function wrap(x: string) { return { sel: '[' + x + ']', k: K.sel }; }
export class Other { static sel = 'other'; static back = K.sel; }
export function twice(x: string) { return x + x; }
export default function (x: string) { return 'def-' + x; }
";

/// ngtsc's checker reads any declaration of the program: a static member of an
/// imported class, a call of an imported function, one member of an object
/// that also holds a class or an instance. The definitions are ngtsc 22.3.3's.
#[test]
fn members_and_calls_of_imported_declarations() {
    let dir = TempDir::new().unwrap();
    create_test_file(dir.path(), "app/v.ts", V);
    create_test_file(dir.path(), "app/d.ts", D);
    let result = transform(
        &dir,
        r"import { Directive, Input, HostBinding } from '@angular/core';
import Def, { K, hf, lists, mixed, viaCall, d, all, arr0, deepv, ident, rest } from './v';
import * as v from './v';
import df from './d';
@Directive({ selector: K.sel }) export class A1 {}
@Directive({ selector: K.make('q').sel, exportAs: K.make('z').k }) export class A2 {}
@Directive({ selector: hf('h'), exportAs: hf('h', 'i') }) export class A3 {}
@Directive({ selector: K.N.a, inputs: lists.ins, exportAs: K.cls.sel }) export class A4 { a: any; b: any; }
@Directive({ selector: viaCall, exportAs: lists.cls.sel, inputs: [lists.ns.base] }) export class A5 { base: any; }
@Directive({ selector: d.base, exportAs: all.Other.sel, inputs: [all.Other.back] }) export class A6 { kbase: any; }
@Directive({ selector: v.K.sel, exportAs: v.d.Other.sel, inputs: [v.all.base, v.hf('m')] }) export class A7 { base: any; mdflt: any }
@Directive({ selector: Def.sel, exportAs: df('e'), inputs: [mixed[0], mixed[2]] }) export class A8 { a: any; c: any; }
@Directive({ selector: arr0, exportAs: deepv, inputs: rest('u', 'w') }) export class A9 { u: any; w: any; }
@Directive({ selector: ident({ s: 'ids' }).s, exportAs: ident(Def).sel }) export class A10 { @Input({ alias: K.o }) x: any; @HostBinding(hf('attr.', 'zz')) y: any; }
@Directive({ selector: `${K.N.a}-${hf('p')}`, host: { [K.sel]: hf('v'), ...{ class: d.base } } }) export class A11 {}
",
        &resolve_options(),
    );
    assert!(!result.has_errors(), "{}", error_messages(&result));
    for (class, expected) in [
        ("A1", r#"selectors:[["kbase"]]"#),
        ("A2", r#"selectors:[["","q",""]],exportAs:["kbase"]"#),
        ("A3", r#"selectors:[["hdflt"]],exportAs:["hi"]"#),
        ("A4", r#"selectors:[["ka"]],inputs:{a:"a",b:[0,"c","b"]},exportAs:["other"]"#),
        ("A5", r#"selectors:[["qq"]],inputs:{base:"base"},exportAs:["kbase"]"#),
        ("A6", r#"selectors:[["base"]],inputs:{kbase:"kbase"},exportAs:["other"]"#),
        ("A7", r#"selectors:[["kbase"]],inputs:{base:"base",mdflt:"mdflt"},exportAs:["other"]"#),
        ("A8", r#"selectors:[["def"]],inputs:{a:"a",c:"c"},exportAs:["def-e"]"#),
        ("A9", r#"selectors:[["x0"]],inputs:{u:"u",w:"w"},exportAs:["dv"]"#),
        (
            "A10",
            r#"selectors:[["ids"]],hostVars:1,hostBindings:functionA10_HostBindings(rf,ctx){if((rf&2)){i0.ɵɵattribute("zz",ctx.y);}},inputs:{x:[0,"other","x"]},exportAs:["def"]"#,
        ),
        ("A11", r#"selectors:[["ka-pdflt"]],hostAttrs:["kbase","vdflt",1,"base"]"#),
    ] {
        let define = define_call(&result.code, class);
        assert_eq!(define, format!("({{type:{class},{expected}"), "{}", result.code);
    }
}

/// What a function of another file is called with is known here, whatever it is: a global, a class
/// or a function of this file, or one of a third file. Compared with ngtsc 19.2 and 22.3.
#[test]
fn functions_of_other_files_get_references_of_this_file() {
    let dir = TempDir::new().unwrap();
    create_test_file(
        dir.path(),
        "app/lib.ts",
        "export function own(p: any): any { return p; }
export function wrap(p: any): any { return [p]; }
export function short(p: any): any { return { p }; }
export function pick(c: any, a: any, b: any): any { return c ? a : b; }
",
    );
    create_test_file(
        dir.path(),
        "app/tr.ts",
        "export function tr(v: string): string { return v; }
function hidden(v: string): string { return v; }
export const viaMember = { tr }.tr;
export const lost = { hidden };
",
    );
    let source = |class: &str| {
        format!(
            "import {{ Component, Directive, Input, forwardRef }} from '@angular/core';
import {{ own, wrap, short, pick }} from './lib';
import {{ viaMember, lost }} from './tr';
import * as lib from './lib';
declare const ENV: any;
export function mine(p: any): any {{ return p; }}
@Directive({{ selector: '[l]' }}) export class Local {{}}
{class}
"
        )
    };
    for class in [
        "@Component({ template: pick(ENV, '{{ x }}', 1) }) export class A { x: any }",
        "@Component({ template: pick(window, '{{ x }}', 1) }) export class A { x: any }",
        "@Component({ template: pick(Local, '{{ x }}', 1) }) export class A { x: any }",
        "@Component({ template: pick(mine, '{{ x }}', 1) }) export class A { x: any }",
        "@Component({ template: pick(own(Local), '{{ x }}', 1) }) export class A { x: any }",
        "@Component({ template: pick([ENV], '{{ x }}', 1) }) export class A { x: any }",
        "@Component({ template: '<b l></b>', imports: [own(Local)] }) export class A {}",
        "@Component({ template: '<b l></b>', imports: wrap(Local) }) export class A {}",
        "@Component({ template: '<b l></b>', imports: [short(Local).p] }) export class A {}",
        "@Component({ template: '<b l></b>', imports: own([...wrap(Local)]) }) export class A {}",
        "@Directive({ selector: 'a' }) export class A { @Input({ transform: own(viaMember) }) x: any }",
        "@Directive({ selector: 'a' }) export class A { @Input({ transform: lib.short(viaMember).p }) x: any }",
        "@Directive({ selector: 'a' }) export class A { @Input({ transform: own(mine) }) x: any }",
    ] {
        let result = transform(&dir, &source(class), &resolve_options());
        assert_eq!(error_messages(&result), "", "{class}");
    }
    for (class, message) in [
        (
            "@Component({ template: pick(ENV, 1, '{{ x }}') }) export class A { x: any }",
            "template must be a string Value is of type 'number'.",
        ),
        (
            "@Component({ template: own(Local) }) export class A {}",
            "template must be a string Value is a reference to 'Local'.",
        ),
        (
            "@Directive({ selector: 'a' }) export class A { @Input({ transform: own(Local) }) x: any }",
            "Input transform must be a function Value is a reference to 'Local'.",
        ),
        (
            "@Directive({ selector: 'a' }) export class A { @Input({ transform: own(lost.hidden) }) x: any }",
            "Input transform function could not be referenced Value is a reference to 'hidden'.",
        ),
    ] {
        let result = transform(&dir, &source(class), &resolve_options());
        assert_eq!(error_messages(&result), message, "{class}");
    }
}

/// `{ transform }` in a function of another file is the function expression that it is called with:
/// ngtsc looks up a shorthand by its declaration. The name in `{ transform: transform }` is opaque.
#[test]
fn functions_of_other_files_get_function_expressions() {
    let dir = TempDir::new().unwrap();
    create_test_file(
        dir.path(),
        "app/lib.ts",
        "export function own(p: any): any { return p; }
export function short(alias: string, transform: any): any { return { alias, transform }; }
export function named(transform: any): any { return { transform: transform }; }
export function all(...options: any): any { return { ...options[0], alias: 'z' }; }
export function again(transform: any): any { return short('a', transform); }
",
    );
    let source = |option: &str| {
        format!(
            "import {{ Directive, Input }} from '@angular/core';
import {{ own, short, named, all, again }} from './lib';
@Directive({{ selector: 'a' }}) export class A {{ @Input({option}) x: any }}
"
        )
    };
    for (option, input) in [
        ("short('y', (v: string) => v.length)", r#"x:[2,"y","x",(v)=>v.length]"#),
        ("short('y', function (v: string) { return v })", r#"x:[2,"y","x",function(v){returnv}]"#),
        ("{ ...short('y', (v: string) => v), alias: 'w' }", r#"x:[2,"w","x",(v)=>v]"#),
        ("all({ transform: (v: string) => v })", r#"x:[2,"z","x",(v)=>v]"#),
    ] {
        let result = transform(&dir, &source(option), &resolve_options());
        assert_eq!(error_messages(&result), "", "{option}");
        let code = define_call(&result.code, "A");
        assert!(code.replace([' ', '\n', '\t', ';'], "").contains(input), "{option}: {code}");
    }
    for option in [
        "named((v: string) => v)",
        "again((v: string) => v)",
        "{ transform: own((v: string) => v) }",
        "short('y', 'text')",
    ] {
        let result = transform(&dir, &source(option), &resolve_options());
        let message = error_messages(&result);
        assert!(message.starts_with("Input transform must be a function"), "{option}: {message}");
    }
}

/// ngtsc reads what is in `forwardRef` before it asks what an import is.
#[test]
fn calls_in_a_forward_ref_of_imports_are_read() {
    let dir = TempDir::new().unwrap();
    create_test_file(
        dir.path(),
        "node_modules/@angular/core/index.d.ts",
        "export declare interface Type<T> extends Function { new (...args: any[]): T; }
export declare function forwardRef(fn: () => any): Type<any>;
",
    );
    create_test_file(
        dir.path(),
        "app/lib.ts",
        "export function own(p: any): any { return p; }
export function wrap(p: any): any { return [p]; }
export declare function outside(p: any): any;
",
    );
    for (imports, message) in [
        ("[forwardRef(() => own(Local))]", ""),
        ("[(forwardRef(() => lib.own(Local)))]", ""),
        ("[forwardRef(() => mine(Local))]", ""),
        ("[forwardRef(() => wrap(Local))]", ""),
        ("[LATE]", ""),
        (
            "[forwardRef(() => outside(Local))]",
            "'imports' must be an array of components, directives, pipes, or NgModules. Value \
             could not be determined statically.",
        ),
    ] {
        let source = format!(
            "import {{ Component, Directive, forwardRef }} from '@angular/core';
import {{ own, wrap, outside }} from './lib';
import * as lib from './lib';
export function mine(p: any): any {{ return p; }}
@Directive({{ selector: '[l]' }}) export class Local {{}}
const LATE = forwardRef(() => own(Local));
@Component({{ template: '<b l></b>', imports: {imports} }}) export class A {{}}
"
        );
        let result = transform(&dir, &source, &resolve_options());
        assert_eq!(error_messages(&result), message, "{imports}");
    }
}

/// Only the part that's read has to be known. ngtsc rejects each of these with
/// the same text.
#[test]
fn unknown_parts_of_imported_values_are_reported() {
    let dir = TempDir::new().unwrap();
    create_test_file(dir.path(), "app/v.ts", V);
    create_test_file(dir.path(), "app/d.ts", D);
    for (selector, message) in [
        ("arrow('x')", "selector must be a string Value could not be determined statically."),
        ("mixed[1]", "selector must be a string Value could not be determined statically."),
        ("lists.tok", "selector must be a string Value could not be determined statically."),
        ("lists.cls", "selector must be a string Value is a reference to 'K'."),
        ("K.nope", "selector must be a string Value is of type 'undefined'."),
        ("hf", "selector must be a string Value is a reference to 'hf'."),
        ("K.make", "selector must be a string Value is a reference to 'make'."),
        ("K.make('a')", "selector must be a string Value is of type '{ sel: string; k: string }'."),
        // Two functions that call each other come to an end.
        ("loop(1)", "RangeError: Maximum call stack size exceeded"),
    ] {
        let result = transform(
            &dir,
            &format!(
                "import {{ Directive }} from '@angular/core';
import {{ K, arrow, mixed, lists, loop, hf }} from './v';
@Directive({{ selector: {selector} }}) export class B {{}}
"
            ),
            &resolve_options(),
        );
        let errors = error_messages(&result);
        assert_eq!(result.diagnostics.len(), 1, "{selector}: {errors}");
        assert!(errors.contains(message), "{selector}: {errors}");
    }
}

/// ngtsc refers to a host directive by its export from the file that declares
/// it, however the metadata reaches the class. Since 22.3.2, only when this file
/// has no name for it. Compared with ngtsc 22.3.0 and 22.3.4.
#[test]
fn host_directives_name_the_declaring_file() {
    let dir = TempDir::new().unwrap();
    create_test_file(
        dir.path(),
        "app/defs.ts",
        "import { Directive, Input } from '@angular/core';
@Directive({ selector: '[tip]' }) export class Tip { @Input() tip: any; }
@Directive({ selector: '[d2]' }) class Hidden {}
export { Hidden as Shown };
export const H = { hidden: Hidden };
",
    );
    create_test_file(
        dir.path(),
        "app/barrel.ts",
        "import { forwardRef } from '@angular/core';
import * as im from './defs';
export * as deep from './defs';
export * from './defs';
export { im };
export { Tip as ReTip } from './defs';
export const G = { Tip: im.Tip };
export const K = im.Tip;
export const LIST = [im.Tip, { directive: im.Tip, inputs: ['tip: t'] }];
export function pick() { return im.Tip; }
export const FWD = forwardRef(() => im.Tip);
",
    );
    for (expr, before, expected) in [
        ("[deep.Tip]", "[i1.Tip]", None),
        ("[im.Tip]", "[i1.Tip]", None),
        ("[G.Tip]", "[i1.Tip]", None),
        ("[K]", "[i1.Tip]", Some("[K]")),
        ("[Tip]", "[i1.Tip]", Some("[Tip]")),
        ("[ReTip]", "[i1.Tip]", Some("[ReTip]")),
        ("[b.deep.Tip, b.K]", "[i1.Tip,i1.Tip]", Some("[i1.Tip,b.K]")),
        ("[b.Tip, b.ReTip]", "[i1.Tip,i1.Tip]", Some("[b.Tip,b.ReTip]")),
        ("LIST", r#"[i1.Tip,{directive:i1.Tip,inputs:["tip","t"]}]"#, None),
        ("[...LIST]", r#"[i1.Tip,{directive:i1.Tip,inputs:["tip","t"]}]"#, None),
        ("[pick()]", "[i1.Tip]", None),
        ("[H.hidden]", "[i1.Shown]", None),
        ("[forwardRef(() => deep.Tip)]", "function(){return[i1.Tip];}", None),
        ("[FWD]", "function(){return[i1.Tip];}", None),
        ("[{ directive: K }]", "[i1.Tip]", Some("[K]")),
    ] {
        for (version, expected) in [("22.3.0", before), ("22.3.2", expected.unwrap_or(before))] {
            for decorator in ["Directive", "Component"] {
                let result = transform(
                    &dir,
                    &format!(
                        "import {{ Component, Directive, forwardRef }} from '@angular/core';
import * as b from './barrel';
import {{ deep, im, G, K, Tip, ReTip, LIST, pick, H, FWD }} from './barrel';
@{decorator}({{ selector: 'c', template: '', hostDirectives: {expr} }}) export class C {{}}
"
                    ),
                    &TransformOptions {
                        angular_version: AngularVersion::parse(version),
                        ..resolve_options()
                    },
                );
                assert!(!result.has_errors(), "{expr}: {}", error_messages(&result));
                let compact: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
                assert!(
                    compact.contains(&format!("i0.ɵɵHostDirectivesFeature({expected})")),
                    "{version} {decorator} {expr}: {}",
                    result.code
                );
                assert_eq!(
                    result.code.contains("import * as i1 from './defs'"),
                    expected.contains("i1."),
                    "{}",
                    result.code
                );
                assert!(!result.code.contains("import * as i2"), "{}", result.code);
                assert!(result.dts_declarations[0].members.contains("directive: typeof i1."));
            }
        }
    }
}

/// NG3004: ngtsc's `assertEmittableInputType` for a function of another file.
/// The error is at the type there.
#[test]
fn types_of_imported_transforms_are_exported() {
    let dir = TempDir::new().unwrap();
    let util = "import {Other} from './other';
interface Internal { foo: boolean; }
class Klass { foo = 1; }
interface Listed { foo: boolean; }
interface Aliased { foo: boolean; }
export {Listed, Aliased as Renamed};
export interface Wrap<T> { value: T; }
export function plain(val: Internal) { return 1; }
export function inner(val: {value: Internal}) { return 1; }
export function generic(val: Wrap<Internal>) { return 1; }
export function listed(val: Listed | Aliased) { return 1; }
export function other(val: Other) { return 1; }
export function klass(val: Klass) { return 1; }
export function typeParam(val: <T>(x: T) => void) { return 1; }
export function indexed(val: Internal['foo']) { return 1; }
export function mapped(val: {[K in 'a' | 'b']: K}) { return 1; }
export function query(val: typeof Klass) { return 1; }
export function global(val: Partial<Wrap<string>>) { return 1; }
export function self(this: Internal, val: string) { return 1; }
export default function(val: Internal) { return 1; }
";
    create_test_file(dir.path(), "app/util.ts", util);
    create_test_file(dir.path(), "app/other.ts", "export interface Other { x: 1 }");
    for (transform_text, name) in [
        ("plain", "Internal"),
        ("inner", "Internal"),
        ("generic", "Internal"),
        ("listed", ""),
        ("other", ""),
        ("klass", "Klass"),
        ("typeParam", "T"),
        ("indexed", "Internal"),
        ("mapped", "K"),
        ("query", ""),
        ("global", ""),
        ("self", ""),
        ("def", "Internal"),
        ("util.plain", "Internal"),
    ] {
        let source = format!(
            "import {{Directive, Input}} from '@angular/core';
import * as util from './util';
import def, {{plain, inner, generic, listed, other, klass, typeParam, indexed, mapped, query, global, \
             self}} from './util';
@Directive() export class A {{ @Input({{transform: {transform_text}}}) v!: number; }}
"
        );
        let result = transform(&dir, &source, &resolve_options());
        let errors: Vec<_> = result
            .diagnostics
            .iter()
            .map(|d| {
                let code = d.code.to_string();
                let label = &d.labels.as_slice()[0];
                let start = label.offset() as usize;
                let text = &source[start..start + label.len() as usize];
                // Where the temporary directory is a link (macOS), the path starts differently.
                let help = d.help.as_ref().unwrap();
                let folder = dir.path().file_name().unwrap().to_str().unwrap();
                let file = help.split_once(folder).map(|(_, file)| file.to_string());
                assert!(help.starts_with("The symbol is not exported from "), "{help}");
                (code, d.message.to_string(), file.unwrap_or_default(), text)
            })
            .collect();
        let expected = (
            "NG3004".to_string(),
            format!("Unable to import type {name}."),
            "/app/util.ts.".to_string(),
            transform_text,
        );
        let expected = if name.is_empty() { vec![] } else { vec![expected] };
        assert_eq!(errors, expected, "{transform_text}");
    }
}

/// The checks of ngtsc's `parseDecoratorInputTransformFunction` on a function
/// of another file. ngtsc points at the function there, Oxc at the use.
#[test]
fn imported_transforms_are_checked() {
    let dir = TempDir::new().unwrap();
    create_test_file(
        dir.path(),
        "app/tr.ts",
        "export function fn(v: string) { return +v; }
export const arrow = (v: string) => +v;
export default (v: string) => +v;
export const expression = function (v: string) { return +v; };
export const T = { num: (v: string) => +v, fn, a: { St: class { static s(v: string) {} } } };
export class St { static s(v: string) { return v; } }
export const statics = { s: St.s };
export const bool = Boolean;
export const five = 5;
export function generic<T>(v: T) { return +v; }
export function overloaded(v: string): any;
export function overloaded(v: number): any;
export function overloaded(v: any) { return v; }
export function untyped(v) { return v; }
export function rest(...v: string[]) { return v; }
export function none() { return 1; }
export function call() { return (v: string) => v; }
",
    );
    let dynamic = "Input transform must be a function Value could not be determined statically.";
    let reference = "Input transform function could not be referenced Value is a reference to";
    for (transform_text, message) in [
        ("fn", ""),
        ("none", ""),
        ("arrow", dynamic),
        ("dflt", dynamic),
        ("expression", dynamic),
        ("tr.arrow", dynamic),
        ("T.num", dynamic),
        ("tr.T.num", dynamic),
        ("call()", dynamic),
        ("tr.fn", ""),
        ("T.fn", &format!("{reference} 'fn'.")),
        ("statics.s", &format!("{reference} 's'.")),
        ("St", "Input transform must be a function Value is a reference to 'St'."),
        ("bool", "Input transform must be a function Value is a reference to 'Boolean'."),
        ("five", "Input transform must be a function Value is of type 'number'."),
        (
            "generic",
            "Input transform function cannot be generic Value is a reference to 'generic'.",
        ),
        (
            "overloaded",
            "Input transform function cannot have multiple signatures Value is a reference to \
             'overloaded'.",
        ),
        (
            "untyped",
            "Input transform function first parameter must have a type Value is a reference to \
             'untyped'.",
        ),
        (
            "rest",
            "Input transform function first parameter cannot be a spread parameter Value is a \
             reference to 'rest'.",
        ),
    ] {
        let source = format!(
            "import {{ Directive, Input }} from '@angular/core';
import dflt, {{ fn, arrow, expression, T, St, statics, bool, five, generic, overloaded, untyped, \
             rest, none, call }} from './tr';
import * as tr from './tr';
@Directive({{ selector: 'a' }}) export class A {{ @Input({{ transform: {transform_text} }}) a: any; }}
"
        );
        let errors = error_messages(&transform(&dir, &source, &resolve_options()));
        assert_eq!(errors, message, "{transform_text}");
    }
    // A static member of the same name comes after what the function is, and
    // before what its parameter is.
    for (transform_text, message) in [
        (
            "generic",
            "Input transform function cannot be generic Value is a reference to 'generic'.",
        ),
        (
            "untyped",
            "Class cannot have both a transform function on Input a and a static member called \
             ngAcceptInputType_a",
        ),
    ] {
        let source = format!(
            "import {{ Directive, Input }} from '@angular/core';
import {{ generic, untyped }} from './tr';
@Directive({{ selector: 'a' }}) export class A {{
  static ngAcceptInputType_a: any;
  @Input({{ transform: {transform_text} }}) a: any;
}}
"
        );
        let errors = error_messages(&transform(&dir, &source, &resolve_options()));
        assert_eq!(errors, message, "{transform_text}");
    }
}

/// A type shares its name with a value (`export const X` and `export type X`),
/// and is no other value of it, whichever comes first.
#[test]
fn a_type_does_not_hide_the_value_it_shares_its_name_with() {
    let size = "export const Size = { Small: 'app-s' } as const;";
    let size_type = "export type Size = (typeof Size)[keyof typeof Size];";
    let size_interface = "export interface Size { a: 1 }";
    for (first, second) in [
        (size, size_type),
        (size_type, size),
        (size, size_interface),
        (size_interface, size),
        ("export class Size { static Small = 'no'; static readonly B = 1; }", size_interface),
    ] {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "app/size.ts", &format!("{first}\n{second}\n"));
        create_test_file(dir.path(), "app/barrel.ts", "export * from './size';");
        for module in ["./size", "./barrel"] {
            let is_class = first.starts_with("export class");
            let (selector, expected) =
                if is_class { ("`b-${Size.B}`", "b-1") } else { ("Size.Small", "app-s") };
            let result = transform(
                &dir,
                &format!(
                    "import {{ Component }} from '@angular/core';
import {{ Size }} from '{module}';
@Component({{ selector: {selector}, template: '' }}) export class A {{}}
"
                ),
                &resolve_options(),
            );
            assert!(!result.has_errors(), "{first} {second}: {}", error_messages(&result));
            let call = define_call(&result.code, "A");
            assert!(call.contains(&format!(r#"selectors:[["{expected}"]]"#)), "{call}");
        }
    }
}

/// The same for `export default`.
#[test]
fn a_default_interface_does_not_hide_the_default_class() {
    let class = "export default class Size { static readonly B = 1; }";
    let interface = "export default interface Size { a: 1 }";
    for source in [format!("{class}\n{interface}\n"), format!("{interface}\n{class}\n")] {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "app/size.ts", &source);
        let result = transform(
            &dir,
            "import { Component } from '@angular/core';
import Size from './size';
@Component({ selector: `b-${Size.B}`, template: '' }) export class A {}
",
            &resolve_options(),
        );
        assert!(!result.has_errors(), "{source}: {}", error_messages(&result));
        assert!(define_call(&result.code, "A").contains(r#"selectors:[["b-1"]]"#), "{source}");
    }
}

/// A specifier with the extension of the JavaScript file TypeScript writes
/// (`./v.js`, which `moduleResolution: "nodenext"` asks for) names the
/// TypeScript file, like `tryAddingExtensions` in TypeScript.
#[test]
fn a_specifier_of_the_javascript_file_names_its_source() {
    let v = "export const S = 'a-b';";
    let other = "export const S = 'x-x';";
    let barrel = "export * from './v.js';";
    let named = "export { S } from './v.js';";
    for (specifier, files, read) in [
        ("./v.js", &[("v.ts", v)][..], &["v.ts"][..]),
        ("./v.js", &[("v.tsx", v)], &["v.tsx"]),
        ("./v.js", &[("v.ts", v), ("v.tsx", other), ("v.js", other)], &["v.ts"]),
        ("./v.js", &[("v.js", v)], &["v.js"]),
        ("./v.js", &[("v.js/index.ts", v)], &["v.js/index.ts"]),
        ("./v.js", &[("v.js.ts", v)], &["v.js.ts"]),
        ("./v.jsx", &[("v.tsx", v), ("v.ts", other)], &["v.tsx"]),
        ("./v.jsx", &[("v.ts", v), ("v.jsx", other)], &["v.ts"]),
        ("./v.mjs", &[("v.mts", v), ("v.mjs", other)], &["v.mts"]),
        ("./v.mjs", &[("v.mjs", v), ("v.ts", other)], &["v.mjs"]),
        ("./v.cjs", &[("v.cts", v), ("v.ts", other)], &["v.cts"]),
        ("./v.service.js", &[("v.service.ts", v)], &["v.service.ts"]),
        ("./b.js", &[("b.ts", barrel), ("v.ts", v)], &["b.ts", "v.ts"]),
        ("./b.js", &[("b.ts", named), ("v.ts", v)], &["b.ts", "v.ts"]),
    ] {
        let dir = TempDir::new().unwrap();
        for (name, content) in files {
            create_test_file(&dir.path().join("app"), name, content);
        }
        let result = transform(
            &dir,
            &format!(
                "import {{ Component }} from '@angular/core';
import {{ S }} from '{specifier}';
@Component({{ selector: S, template: '' }}) export class A {{}}
"
            ),
            &resolve_options(),
        );
        assert!(!result.has_errors(), "{specifier} {files:?}: {}", error_messages(&result));
        let call = define_call(&result.code, "A");
        assert!(call.contains(r#"selectors:[["a-b"]]"#), "{specifier} {files:?}: {call}");
        // The files a dev server has to watch: the sources, by their names.
        let dependencies: Vec<_> = result
            .dependencies
            .iter()
            .map(|file| {
                let app = std::fs::canonicalize(dir.path().join("app")).unwrap();
                let file = std::fs::canonicalize(file).unwrap();
                file.strip_prefix(app).unwrap().to_str().unwrap().replace('\\', "/")
            })
            .collect();
        assert_eq!(dependencies, *read, "{specifier} {files:?}");
    }
}

/// The same through an alias of the tsconfig's `paths`.
#[test]
fn an_alias_of_the_javascript_file_names_its_source() {
    let dir = TempDir::new().unwrap();
    create_test_file(dir.path(), "lib/v.ts", "export const S = 'a-b';");
    let tsconfig = create_test_file(
        dir.path(),
        "tsconfig.json",
        r#"{ "compilerOptions": { "paths": { "@lib/*": ["./lib/*"] } } }"#,
    );
    let result = transform(
        &dir,
        "import { Component } from '@angular/core';
import { S } from '@lib/v.js';
@Component({ selector: S, template: '' }) export class A {}
",
        &TransformOptions { tsconfig_path: Some(tsconfig), ..resolve_options() },
    );
    assert!(!result.has_errors(), "{}", error_messages(&result));
    assert!(define_call(&result.code, "A").contains(r#"selectors:[["a-b"]]"#));
}

/// A file is read like TypeScript reads one: a byte that is no UTF-8 is
/// U+FFFD, so a comment with an umlaut in a file saved as Windows-1252 hides
/// nothing, and a byte order mark tells UTF-16.
#[test]
fn a_file_that_is_not_utf_8_is_read() {
    let utf_16 = "\u{feff}// größe\nexport const TEXT = 'aé';\n".encode_utf16();
    let little: Vec<u8> = utf_16.clone().flat_map(u16::to_le_bytes).collect();
    let big: Vec<u8> = utf_16.flat_map(u16::to_be_bytes).collect();
    for (bytes, text) in [
        (b"// gr\xf6\xdfe\nexport const TEXT = 'a\xe9';\n".as_slice(), r"a\uFFFD"),
        ("\u{feff}export const TEXT = 'aé';".as_bytes(), r"a\u00E9"),
        (&little, r"a\u00E9"),
        (&big, r"a\u00E9"),
    ] {
        let dir = TempDir::new().unwrap();
        let file = create_test_file(dir.path(), "app/size.ts", "");
        std::fs::write(&file, bytes).unwrap();
        let result = transform(
            &dir,
            "import { Component } from '@angular/core';
import { TEXT } from './size';
@Component({ selector: 'a-a', template: TEXT }) export class A {}
",
            &resolve_options(),
        );
        assert!(!result.has_errors(), "{text}: {}", error_messages(&result));
        let call = define_call(&result.code, "A");
        assert!(call.contains(&format!("ɵɵtext(0,\"{text}\")")), "{text}: {call}");
    }
}

/// The same for the JSON files that say where a module is.
#[test]
fn a_config_that_is_not_utf_8_is_read() {
    let dir = TempDir::new().unwrap();
    for (name, bytes) in [
        ("tsconfig.json", b"{ /* gr\xf6\xdfe */ \"extends\": \"./base.json\" }".as_slice()),
        (
            "base.json",
            b"{ // gr\xf6\xdfe\n\"compilerOptions\": { \"paths\": { \"@l/*\": [\"./lib/*\"] } } }",
        ),
        ("lib/s.ts", b"export const S = 'a-b';"),
        (
            "node_modules/pkg/package.json",
            b"{ \"name\": \"pkg\", \"author\": \"M\xfcller\", \"types\": \"t.d.ts\" }",
        ),
        ("node_modules/pkg/t.d.ts", b"export declare const T: 'c-d';"),
    ] {
        let file = create_test_file(dir.path(), name, "");
        std::fs::write(&file, bytes).unwrap();
    }
    let tsconfig = Some(dir.path().join("tsconfig.json"));
    let result = transform(
        &dir,
        "import { Component } from '@angular/core';
import { S } from '@l/s';
import { T } from 'pkg';
@Component({ selector: S, template: T }) export class A {}
",
        &TransformOptions { tsconfig_path: tsconfig, ..resolve_options() },
    );
    assert!(!result.has_errors(), "{}", error_messages(&result));
    let call = define_call(&result.code, "A");
    assert!(call.contains(r#"selectors:[["a-b"]]"#), "{call}");
    assert!(call.contains(r#"ɵɵtext(0,"c-d")"#), "{call}");
}

/// The selector that `v` of the first of `count` files gives a component. Each file has it from
/// the next one, as `link` writes that; the last one declares it.
fn value_through(count: usize, link: &str, last: &str, read: &str) -> TransformResult {
    let dir = TempDir::new().unwrap();
    for file in 0..count {
        let text = link.replace("NEXT", &format!("./f{}", file + 1));
        let text = if file + 1 == count { last.to_string() } else { text };
        create_test_file(dir.path(), &format!("app/f{file}.ts"), &text);
    }
    let source = format!(
        "import {{ Component }} from '@angular/core';\nimport {{ v }} from './f0';\n\
         @Component({{ selector: {read}, template: '' }}) export class A {{}}\n"
    );
    transform(&dir, &source, &resolve_options())
}

const CONSTANT: &str = "export const v = 'x-app';";
const FUNCTION: &str = "export function v() { return 'x-app'; }";

/// How files lead to each other, what the last one has, and how it is read.
const LINKS: [(&str, &str, &str); 6] = [
    ("import { v as next } from 'NEXT'; export const v = next;", CONSTANT, "v"),
    ("import { v as next } from 'NEXT'; export const v = `${next}`;", CONSTANT, "v"),
    ("import { v as next } from 'NEXT'; export const v = { a: next }.a;", CONSTANT, "v"),
    ("import { v as next } from 'NEXT'; export function v() { return next(); }", FUNCTION, "v()"),
    ("export { v } from 'NEXT';", CONSTANT, "v"),
    ("export * from 'NEXT';", CONSTANT, "v"),
];

/// ngtsc reads a value through 1,200 files, however they lead to each other.
#[test]
fn a_value_is_read_through_many_files() {
    for (link, last, read) in LINKS {
        let result = on_large_stack(|| {
            let result = value_through(300, link, last, read);
            (error_messages(&result), result.code)
        });
        let (errors, code) = result.unwrap();
        assert_eq!(errors, "", "{link}");
        let call = define_call(&code, "A");
        assert!(call.contains(r#"selectors:[["x-app"]]"#), "{link}: {call}");
    }
}

/// A value that leads from file to file takes a part of the stack for each. A caller with a small
/// stack learns that it wasn't enough, and that the value isn't one that can't be read.
#[test]
fn a_value_that_needs_a_larger_stack_is_told() {
    let limits = DepthLimits { value_stack: 64 << 10, ..DepthLimits::MAX };
    for (link, last, read) in LINKS {
        let compile = |count| with_depth_limits(limits, || value_through(count, link, last, read));
        let near = compile(2).unwrap_or_else(|_| panic!("2 files: {link}"));
        assert!(!near.has_errors(), "{link}: {}", error_messages(&near));
        match compile(100) {
            // These are followed in a loop.
            Ok(result) => {
                assert!(link.starts_with("export {") || link.starts_with("export *"), "{link}");
                assert!(!result.has_errors(), "{link}: {}", error_messages(&result));
            }
            Err(result) => assert_eq!(
                error_messages(&result),
                "RangeError: Maximum call stack size exceeded",
                "{link}"
            ),
        }
    }
}

/// ngtsc reads each of these values. One that nests deeper than any in a program is not known here:
/// what takes it from file to file recurses, and the thread of a test has a stack of 2 MB.
#[test]
fn a_value_of_another_file_can_nest_deeply() {
    for (levels, is_read) in [(400, true), (3_900, false)] {
        let dir = TempDir::new().unwrap();
        // Ten levels for each constant
        let (open, close) = ("[".repeat(10), "]".repeat(10));
        let links = levels / 10;
        let chain = |link: &dyn Fn(usize) -> String| (1..=links).map(link).collect::<String>();
        let values = chain(&|i| format!("const v{i}: any = {open}v{}{close};\n", i - 1));
        let text = format!(
            "const v0: any = 'x-app';\n{values}export const v: any = v{links};\n\
             export function pass(value: any): any {{ return value; }}\n"
        );
        create_test_file(dir.path(), "app/f.ts", &text);
        let items = "[0]".repeat(10);
        let parts = chain(&|i| format!("const p{i}: any = p{}{items};\n", i - 1));
        for read in ["v", "pass(v)"] {
            let source = format!(
                "import {{ Directive }} from '@angular/core';\nimport {{ pass, v }} from './f';\n\
                 const p0: any = {read};\n{parts}\
                 @Directive({{ selector: p{links} }}) export class A {{}}\n"
            );
            let result = transform(&dir, &source, &resolve_options());
            assert!(!result.has_errors(), "{levels} {read}: {}", error_messages(&result));
            let is_known = result.code.contains(r#"selectors:[["x-app"]]"#);
            assert_eq!((is_known, result.diagnostics.is_empty()), (is_read, is_read), "{levels}");
        }
    }
}

/// What a caller with a small stack can't read of a package isn't kept as a value that can't be
/// read.
#[test]
fn a_package_that_needs_a_larger_stack_is_read_with_one() {
    let dir = TempDir::new().unwrap();
    let deep = format!("export declare const deep: {}{};\n", "[".repeat(40), "]".repeat(40));
    let typings = deep + "export declare const NAME: \"x-app\";\n";
    create_test_file(dir.path(), "node_modules/dep/index.d.ts", &typings);
    let manifest = r#"{ "name": "dep", "version": "1.0.0", "types": "./index.d.ts" }"#;
    create_test_file(dir.path(), "node_modules/dep/package.json", manifest);
    let options =
        TransformOptions { module_cache: Some(ModuleCache::default()), ..resolve_options() };
    let compile = || {
        let source = "import { Component } from '@angular/core';\nimport { NAME } from 'dep';\n\
             @Component({ selector: NAME, template: '' }) export class A {}\n";
        transform(&dir, source, &options)
    };
    let limits = DepthLimits { source: 32, ..DepthLimits::MAX };
    assert!(with_depth_limits(limits, compile).is_err());
    let result = compile();
    assert!(!result.has_errors(), "{}", error_messages(&result));
    let call = define_call(&result.code, "A");
    assert!(call.contains(r#"selectors:[["x-app"]]"#), "{call}");
}

/// Names that files only pass to each other have no value, and end.
#[test]
fn a_circle_of_re_exports_has_no_value() {
    for link in ["export { v } from './g';", "export * from './g';"] {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), "app/f.ts", link);
        create_test_file(dir.path(), "app/g.ts", &link.replace("./g", "./f"));
        let source = "import { Component } from '@angular/core';\nimport { v } from './f';\n\
             @Component({ selector: v, template: '' }) export class A {}\n";
        let result = transform(&dir, source, &resolve_options());
        let errors = error_messages(&result);
        assert!(errors.starts_with("selector must be a string"), "{link}: {errors}");
    }
}

/// Of the `export *`s that have the name, TypeScript takes the first. Another one can have the same
/// declaration by a name that has no value, or that leads back to the barrel, and be the one whose
/// file is named like the export. TypeScript has no error for the first seven, and ngtsc 22.3.4,
/// 21.0.9, 20.3.36 and 19.0.7 give all of them this selector and this error.
#[test]
fn an_export_star_that_only_has_the_type_does_not_hide_the_value() {
    let names = "FOO_SELECTOR, FooService";
    let others = [
        "export type { NAMES } from './impl';",
        "import type { NAMES } from './impl';\nexport type { NAMES };",
        "import { NAMES } from './impl';\nexport { TYPES };",
        "export { TYPES } from './impl';",
        "export { NAMES } from './types';",
        "import { NAMES } from './types';\nexport { NAMES };",
        "export * from './types';",
        // These are circular for TypeScript.
        "import { NAMES } from './index';\nexport { NAMES };",
        "export { NAMES } from './index';",
        "export { NAMES } from './circle';",
        "export { FOO_SELECTOR } from './index';\nexport { default as FooService } from './default';",
    ];
    for other in others {
        let dir = TempDir::new().unwrap();
        let other =
            other.replace("NAMES", names).replace("TYPES", "type FOO_SELECTOR, type FooService");
        for (name, content) in [
            (
                "impl.ts",
                "export const FOO_SELECTOR = 'x-foo';\nexport class FooService { constructor(a: Date) {} }",
            ),
            ("types.ts", "export type { FOO_SELECTOR, FooService } from './impl';"),
            ("circle.ts", "export { FOO_SELECTOR, FooService } from './foo-selector-service';"),
            ("default.ts", "import { FooService } from './index';\nexport default FooService;"),
            ("foo-selector-service.ts", &other),
            ("index.ts", "export * from './impl';\nexport * from './foo-selector-service';"),
        ] {
            create_test_file(dir.path(), &format!("app/{name}"), content);
        }
        let source = "import { Component } from '@angular/core';
import { FOO_SELECTOR, FooService } from './index';
@Component({ selector: FOO_SELECTOR, template: '' }) export class A {}
@Component({ selector: 'b', template: '', providers: [FooService] }) export class B {}
";
        let result = transform(&dir, source, &resolve_options());
        let [error] = &result.diagnostics[..] else {
            panic!("{other}: {}", error_messages(&result));
        };
        assert_eq!(error.code.to_string(), "NG2005", "{other}: {error}");
        assert!(error.message.starts_with("The class 'FooService' cannot be created"), "{error}");
        let call = define_call(&result.code, "A");
        assert!(call.contains(r#"selectors:[["x-foo"]]"#), "{other}: {call}");
    }
}

/// `{ ...ns }` has the exports of a module in the order TypeScript's `getExportsOfModule` gives
/// them to ngtsc: as the file writes them, then those of each `export *`. The expected values are
/// the `hostAttrs` of ngtsc 22.3.4.
#[test]
fn a_spread_module_keeps_the_order_of_its_exports() {
    let more = "export const q = '5'; export * from './deep'; export const c = '6';
export const zeta = 'no';";
    let deep = "export const y = '7'; export * from './attrs'; export const a = '8';";
    let rows = [
        (
            "attrs.ts",
            "export * from './more'; export const zeta = '1'; export const alpha = '2';
const last = '3'; export { last as b }; export default 'd';",
            r#"["zeta","1","alpha","2","b","3","default","d","q","5","c","6","y","7","a","8"]"#,
        ),
        // A name has the place of its first declaration, also when that is a type.
        (
            "attrs.ts",
            "export interface zeta {} export const alpha = '1'; export const zeta = '2';",
            r#"["zeta","2","alpha","1"]"#,
        ),
        // A module it augments and a namespace of its own have other exports.
        (
            "attrs.ts",
            "export const b = '1'; namespace N { export const inner = 2; } export const a = '3';
declare module './more' { export const other: 4; }",
            r#"["b","1","a","3"]"#,
        ),
        // A declaration file exports what it declares, with or without `export`.
        (
            "attrs.d.ts",
            "declare const z: '1'; export declare const a: '2'; declare const l: '3';",
            r#"["z","1","a","2","l","3"]"#,
        ),
    ];
    let source = "import { Component } from '@angular/core';
import * as attrs from './attrs';
@Component({ selector: 'a-a', host: { ...attrs }, template: '' }) export class A {}
";
    for (file, module, expected) in rows {
        let dir = TempDir::new().unwrap();
        create_test_file(dir.path(), &format!("app/{file}"), module);
        create_test_file(dir.path(), "app/more.ts", more);
        create_test_file(dir.path(), "app/deep.ts", deep);
        let result = transform(&dir, source, &resolve_options());
        assert!(!result.has_errors(), "{module}: {}", error_messages(&result));
        let call = define_call(&result.code, "A");
        assert!(call.contains(expected), "{module}: {call}");
    }
}

/// The value of a spread module that is no string: the first one, where a function comes before
/// all else, as TypeScript binds the functions of a file first.
#[test]
fn a_spread_module_has_its_functions_first() {
    let dir = TempDir::new().unwrap();
    let module = "function a() {} export { a }; export const b = 1; export function c() {}";
    create_test_file(dir.path(), "app/attrs.ts", module);
    let source = "import { Component } from '@angular/core';
import * as attrs from './attrs';
@Component({ selector: 'a-a', host: { ...attrs }, template: '' }) export class A {}
";
    let result = transform(&dir, source, &resolve_options());
    let errors = error_messages(&result);
    assert!(errors.contains("Value is a reference to 'c'."), "{errors}");
}

/// The errors were recorded from ngc 22.3.4.
#[test]
fn schemas_of_other_files_are_checked() {
    let dir = TempDir::new().unwrap();
    create_test_file(
        dir.path(),
        "app/b.ts",
        "import { CUSTOM_ELEMENTS_SCHEMA, NO_ERRORS_SCHEMA } from '@angular/core';
export const SCHEMA = CUSTOM_ELEMENTS_SCHEMA;
export const SCHEMAS = [CUSTOM_ELEMENTS_SCHEMA, NO_ERRORS_SCHEMA];
export const WRONG: any = { name: 'x' };
export function same(value: any): any { return value; }
",
    );
    let result = transform(
        &dir,
        "import { Component, CUSTOM_ELEMENTS_SCHEMA, NgModule } from '@angular/core';
import { same, SCHEMA, SCHEMAS, WRONG } from './b';
@Component({ selector: 'a', template: '', schemas: [SCHEMA] }) export class One {}
@Component({ selector: 'b', template: '', schemas: SCHEMAS }) export class Many {}
@Component({ selector: 'c', template: '', schemas: [same(SCHEMA)] }) export class Called {}
@Component({ selector: 'd', template: '', schemas: [CUSTOM_ELEMENTS_SCHEMA, WRONG] })
export class WrongOne {}
@NgModule({ schemas: [WRONG] }) export class WrongModule {}
@NgModule({ schemas: [same(WRONG)] }) export class WrongCall {}
@NgModule({ schemas: WRONG }) export class WrongList {}
",
        &resolve_options(),
    );
    let messages: Vec<_> =
        result.diagnostics.iter().map(|it| it.message.replace("\n  ", " ")).collect();
    assert_eq!(
        messages,
        [
            "Component.schemas must be an array of schemas Value is of type \
             '[CUSTOM_ELEMENTS_SCHEMA, object]'.",
            "NgModule.schemas must be an array of schemas Value is of type '[object]'.",
            "NgModule.schemas must be an array of schemas Value is of type '[object]'.",
            "NgModule.schemas must be an array Value is of type '{ name: string }'.",
        ]
    );
}
