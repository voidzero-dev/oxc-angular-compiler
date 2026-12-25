//! `hostDirectives` references and mappings, compared with ngtsc (#702).
//!
//! Expected text is what `@angular/compiler-cli` 22.2.4 writes for the same
//! sources (full and partial JS, and the `.d.ts`), compared with whitespace
//! removed; the tests of the names the file has for the classes are about 22.3.2
//! and later. Two known differences:
//! - ngtsc writes `forwardRef(() => X)` in partial output, oxc writes
//!   `forwardRef(() => X)`.
//! - For a string export name (`export { X as "s-dir" }`) ngtsc writes
//!   `i1.s-dir`, which does not parse; oxc writes `i1["s-dir"]`.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    AngularVersion, CompilationMode, TransformOptions, TransformResult, transform_angular_file,
};

const MODES: [CompilationMode; 2] = [CompilationMode::Full, CompilationMode::Partial];

const HEADER: &str = "import { Component, Directive, forwardRef, Input, Output, EventEmitter } from '@angular/core';\n";

fn transform(source: &str, mode: CompilationMode) -> TransformResult {
    transform_for(source, mode, Some("22.2.4"))
}

fn transform_for(source: &str, mode: CompilationMode, version: Option<&str>) -> TransformResult {
    let allocator = Allocator::default();
    let source = format!("{HEADER}{source}");
    let options = TransformOptions {
        compilation_mode: mode,
        angular_version: version.map(|version| AngularVersion::parse(version).unwrap()),
        ..Default::default()
    };
    let result = transform_angular_file(&allocator, "src/test.ts", &source, Some(&options), None);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    result
}

fn squash(text: &str) -> String {
    text.chars().filter(|c| !c.is_whitespace()).collect()
}

#[track_caller]
fn assert_has(code: &str, expected: &str) {
    assert!(squash(code).contains(&squash(expected)), "expected `{expected}` in:\n{code}");
}

/// The `iN` → module pairs the JS imports as a namespace, in order.
fn js_namespace_imports(code: &str) -> Vec<(String, String)> {
    code.lines()
        .filter_map(|line| line.strip_prefix("import * as i"))
        .filter_map(|rest| {
            let (number, module) = rest.split_once(" from ")?;
            if !number.bytes().all(|b| b.is_ascii_digit()) {
                return None;
            }
            let alias = format!("i{number}");
            let module = module.trim_end_matches(';').trim_matches(['\'', '"']);
            Some((alias.to_string(), module.to_string()))
        })
        .collect()
}

#[track_caller]
fn assert_imports(code: &str, expected: &[(&str, &str)]) {
    let expected: Vec<(String, String)> =
        expected.iter().map(|(a, m)| ((*a).to_string(), (*m).to_string())).collect();
    assert_eq!(js_namespace_imports(code), expected, "{code}");
}

/// The `.d.ts` members of `class_name`.
fn dts<'r>(result: &'r TransformResult, class_name: &str) -> &'r str {
    &result
        .dts_declarations
        .iter()
        .find(|decl| decl.class_name == class_name)
        .unwrap_or_else(|| panic!("no .d.ts for {class_name}"))
        .members
}

/// The `.d.ts` namespace import of `alias` for `class_name`.
fn dts_import<'r>(result: &'r TransformResult, class_name: &str, alias: &str) -> &'r str {
    result
        .dts_declarations
        .iter()
        .find(|decl| decl.class_name == class_name)
        .and_then(|decl| decl.namespace_imports.get(alias))
        .map_or("", String::as_str)
}

// ---- input / output pairs ---------------------------------------------------

#[test]
fn partial_writes_field_then_alias() {
    let source = r"import { H } from './dep';
@Component({ selector: 'c', template: '', hostDirectives: [{ directive: H, inputs: ['color: c'], outputs: ['changed: ch'] }] }) export class Cmp {}
@Directive({ selector: '[d]', hostDirectives: [{ directive: H, inputs: ['color: c'], outputs: ['changed: ch'] }] }) export class Dir {}";
    let full = transform(source, CompilationMode::Full);
    assert_has(
        &full.code,
        r#"i0.ɵɵHostDirectivesFeature([{ directive: i1.H, inputs: ["color", "c"], outputs: ["changed", "ch"] }])"#,
    );
    let partial = transform(source, CompilationMode::Partial);
    assert_eq!(
        squash(&partial.code)
            .matches(&squash(
                r#"hostDirectives: [{ directive: i1.H, inputs: ["color", "c"], outputs: ["changed", "ch"] }]"#
            ))
            .count(),
        2,
        "{}",
        partial.code
    );
}

#[test]
fn a_mapping_that_is_no_array_is_left_out() {
    let source = r"@Directive() export class H { @Input() color: any; }
@Component({ selector: 'c', template: '', hostDirectives: [{ directive: H, inputs: 'color' as any }] }) export class Cmp {}
@Directive({ hostDirectives: [{ directive: H, inputs: 1 as any, outputs: [] }] }) export class Dir {}";
    let full = transform(source, CompilationMode::Full);
    assert_has(&full.code, "i0.ɵɵHostDirectivesFeature([H])");
    assert_has(&full.code, "i0.ɵɵHostDirectivesFeature([{ directive: H }])");
    let partial = transform(source, CompilationMode::Partial);
    let written = squash("hostDirectives: [{ directive: H }]");
    assert_eq!(squash(&partial.code).matches(&written).count(), 2, "{}", partial.code);
}

#[test]
fn partial_mapping_duplicates_and_several_pairs() {
    let source = r"@Directive({ selector: '[l]' }) export class L { @Input() color: string; @Input() x: string; @Output() changed = new EventEmitter(); }
@Component({ selector: 'c', template: '', hostDirectives: [{ directive: L, inputs: ['color: c', 'x: y'], outputs: ['changed'] }] }) export class Cmp {}
@Directive({ selector: '[d]', hostDirectives: [{ directive: L, inputs: ['color: c', 'color'], outputs: ['changed: ch'] }] }) export class Dir {}";
    let partial = transform(source, CompilationMode::Partial);
    assert_has(
        &partial.code,
        r#"hostDirectives: [{ directive: L, inputs: ["color", "c", "x", "y"], outputs: ["changed", "changed"] }]"#,
    );
    assert_has(
        &partial.code,
        r#"hostDirectives: [{ directive: L, inputs: ["color", "color"], outputs: ["changed", "ch"] }]"#,
    );
}

#[test]
fn dts_mapping_is_keyed_by_field() {
    let source = r"import { H } from './dep';
@Directive({ selector: '[l]' }) export class L { @Input() color: any; @Output() changed = new EventEmitter(); }
@Component({ selector: 'c', template: '', hostDirectives: [{ directive: H, inputs: ['color: c', 'x: y'], outputs: ['changed'] }] }) export class Cmp {}
@Directive({ selector: '[d]', hostDirectives: [{ directive: L, inputs: ['color: c', 'color'], outputs: ['changed: ch'] }] }) export class Dir {}";
    for mode in MODES {
        let result = transform(source, mode);
        assert!(
            dts(&result, "Cmp").contains(
                r#"[{ directive: typeof i1.H; inputs: { "color": "c"; "x": "y"; }; outputs: { "changed": "changed"; }; }]"#
            ),
            "{mode:?}: {}",
            dts(&result, "Cmp")
        );
        assert!(
            dts(&result, "Dir").contains(
                r#"[{ directive: typeof L; inputs: { "color": "color"; }; outputs: { "changed": "ch"; }; }]"#
            ),
            "{mode:?}: {}",
            dts(&result, "Dir")
        );
    }
}

// ---- references by the module's export name ----------------------------------

#[test]
fn aliased_import_uses_export_name() {
    let source = r"import { H as P } from './dep';
@Component({ selector: 'c', template: '', hostDirectives: [P, { directive: P, inputs: ['color: c'] }] }) export class Cmp {}
@Directive({ selector: '[d]', hostDirectives: [P, { directive: P, inputs: ['color: c'] }] }) export class Dir {}";
    let full = transform(source, CompilationMode::Full);
    assert_eq!(
        squash(&full.code)
            .matches(&squash(
                r#"ɵɵHostDirectivesFeature([i1.H, { directive: i1.H, inputs: ["color", "c"] }])"#
            ))
            .count(),
        2,
        "{}",
        full.code
    );
    let partial = transform(source, CompilationMode::Partial);
    assert_eq!(
        squash(&partial.code)
            .matches(&squash(r#"hostDirectives: [{ directive: i1.H }, { directive: i1.H, inputs: ["color", "c"] }]"#))
            .count(),
        2,
        "{}",
        partial.code
    );
    assert!(!squash(&full.code).contains("i1.P"), "{}", full.code);
}

#[test]
fn default_import_uses_default_export() {
    let source = r"import DD from './dep2';
import { default as DE } from './dep2';
@Component({ selector: 'c', template: '', hostDirectives: [DD, DE] }) export class Cmp {}
@Directive({ selector: '[d]', hostDirectives: [DD, DE] }) export class Dir {}";
    let full = transform(source, CompilationMode::Full);
    assert_eq!(
        squash(&full.code).matches("ɵɵHostDirectivesFeature([i1.default,i1.default])").count(),
        2,
        "{}",
        full.code
    );
    let partial = transform(source, CompilationMode::Partial);
    assert_eq!(
        squash(&partial.code)
            .matches("hostDirectives:[{directive:i1.default},{directive:i1.default}]")
            .count(),
        2,
        "{}",
        partial.code
    );
}

#[test]
fn forward_ref_to_aliased_and_namespace_member() {
    let source = r"import { H as P } from './dep';
import * as dep from './dep';
@Component({ selector: 'c', template: '', hostDirectives: [forwardRef(() => P), { directive: forwardRef(() => dep.H), outputs: ['changed: ch'] }] }) export class Cmp {}
@Directive({ selector: '[d]', hostDirectives: [forwardRef(() => P)] }) export class Dir {}";
    let full = transform(source, CompilationMode::Full);
    assert_has(
        &full.code,
        r#"i0.ɵɵHostDirectivesFeature(function () { return [i1.H, { directive: i1.H, outputs: ["changed", "ch"] }]; })"#,
    );
    assert_has(&full.code, "i0.ɵɵHostDirectivesFeature(function () { return [i1.H]; })");
    let result = transform(source, CompilationMode::Partial);
    assert_has(
        &result.code,
        r#"hostDirectives: [{ directive: i0.forwardRef(() => i1.H) }, { directive: i0.forwardRef(() => i1.H), outputs: ["changed", "ch"] }]"#,
    );
    assert!(dts(&result, "Cmp").contains(
        r#"[{ directive: typeof i1.H; inputs: {}; outputs: {}; }, { directive: typeof i1.H; inputs: {}; outputs: { "changed": "ch"; }; }]"#
    ));
}

// ---- namespace members --------------------------------------------------------

#[test]
fn namespace_member() {
    let source = r"import * as dep from './dep';
@Component({ selector: 'c', template: '', hostDirectives: [dep.H, { directive: dep.H, inputs: ['color: c'] }] }) export class Cmp {}
@Directive({ selector: '[d]', hostDirectives: [dep.H, { directive: dep.H, inputs: ['color: c'] }] }) export class Dir {}";
    let full = transform(source, CompilationMode::Full);
    assert_eq!(
        squash(&full.code)
            .matches(&squash(
                r#"ɵɵHostDirectivesFeature([i1.H, { directive: i1.H, inputs: ["color", "c"] }])"#
            ))
            .count(),
        2,
        "{}",
        full.code
    );
    assert_imports(&full.code, &[("i0", "@angular/core"), ("i1", "./dep")]);
    let partial = transform(source, CompilationMode::Partial);
    assert_eq!(
        squash(&partial.code)
            .matches(&squash(r#"hostDirectives: [{ directive: i1.H }, { directive: i1.H, inputs: ["color", "c"] }]"#))
            .count(),
        2,
        "{}",
        partial.code
    );
    for mode in MODES {
        let result = transform(source, mode);
        for class in ["Cmp", "Dir"] {
            assert!(
                dts(&result, class).contains(
                    r#"[{ directive: typeof i1.H; inputs: {}; outputs: {}; }, { directive: typeof i1.H; inputs: { "color": "c"; }; outputs: {}; }]"#
                ),
                "{mode:?} {class}: {}",
                dts(&result, class)
            );
            assert_eq!(dts_import(&result, class, "i1"), "./dep");
        }
    }
}

#[test]
fn namespace_member_in_constant_list() {
    let source = r"import * as dep from './dep';
import { H as P } from './dep';
const HD = [dep.H, { directive: P, inputs: ['color: c'] }];
@Component({ selector: 'c', template: '', hostDirectives: HD }) export class Cmp {}
@Directive({ selector: '[d]', hostDirectives: [...HD] }) export class Dir {}";
    let full = transform(source, CompilationMode::Full);
    assert_eq!(
        squash(&full.code)
            .matches(&squash(
                r#"ɵɵHostDirectivesFeature([i1.H, { directive: i1.H, inputs: ["color", "c"] }])"#
            ))
            .count(),
        2,
        "{}",
        full.code
    );
    for class in ["Cmp", "Dir"] {
        assert!(dts(&full, class).contains(
            r#"[{ directive: typeof i1.H; inputs: {}; outputs: {}; }, { directive: typeof i1.H; inputs: { "color": "c"; }; outputs: {}; }]"#
        ));
    }
}

/// The export name of `dep.H` is never looked up as a local name: here `H`
/// is also a named import from another module.
#[test]
fn namespace_member_named_like_another_import() {
    let source = r"import * as dep from './dep';
import { H } from './dep3';
@Component({ selector: 'c', template: '', hostDirectives: [dep.H, H] }) export class Cmp {}
@Directive({ selector: '[d]', hostDirectives: [dep.H, H] }) export class Dir {}";
    let full = transform(source, CompilationMode::Full);
    assert_eq!(
        squash(&full.code).matches("ɵɵHostDirectivesFeature([i1.H,i2.H])").count(),
        2,
        "{}",
        full.code
    );
    assert_imports(&full.code, &[("i0", "@angular/core"), ("i1", "./dep"), ("i2", "./dep3")]);
    let partial = transform(source, CompilationMode::Partial);
    assert_eq!(
        squash(&partial.code).matches("hostDirectives:[{directive:i1.H},{directive:i2.H}]").count(),
        2,
        "{}",
        partial.code
    );
    for mode in MODES {
        let result = transform(source, mode);
        for class in ["Cmp", "Dir"] {
            assert!(
                dts(&result, class).contains(
                    "[{ directive: typeof i1.H; inputs: {}; outputs: {}; }, { directive: typeof i2.H; inputs: {}; outputs: {}; }]"
                ),
                "{mode:?} {class}: {}",
                dts(&result, class)
            );
            assert_eq!(dts_import(&result, class, "i1"), "./dep");
            assert_eq!(dts_import(&result, class, "i2"), "./dep3");
        }
    }
}

#[test]
fn namespace_member_named_like_a_local_class() {
    let source = r"import * as dep from './dep';
@Directive({ selector: '[hl]' }) export class H {}
@Component({ selector: 'c', template: '', hostDirectives: [dep.H, H] }) export class Cmp {}
@Directive({ selector: '[d]', hostDirectives: [dep.H, H] }) export class Dir {}";
    let full = transform(source, CompilationMode::Full);
    assert_eq!(
        squash(&full.code).matches("ɵɵHostDirectivesFeature([i1.H,H])").count(),
        2,
        "{}",
        full.code
    );
    for class in ["Cmp", "Dir"] {
        assert!(dts(&full, class).contains(
            "[{ directive: typeof i1.H; inputs: {}; outputs: {}; }, { directive: typeof H; inputs: {}; outputs: {}; }]"
        ));
    }
}

// ---- string export names ------------------------------------------------------

#[test]
fn string_export_name() {
    for source in [
        r#"import { "s-dir" as SDir } from './dep';
@Component({ selector: 'c', template: '', hostDirectives: [SDir] }) export class Cmp {}
@Directive({ selector: '[d]', hostDirectives: [SDir] }) export class Dir {}"#,
        r#"import * as dep from './dep';
@Component({ selector: 'c', template: '', hostDirectives: [dep["s-dir"]] }) export class Cmp {}
@Directive({ selector: '[d]', hostDirectives: [dep["s-dir"]] }) export class Dir {}"#,
    ] {
        let full = transform(source, CompilationMode::Full);
        assert_eq!(
            squash(&full.code).matches(r#"ɵɵHostDirectivesFeature([i1["s-dir"]])"#).count(),
            2,
            "{}",
            full.code
        );
        let partial = transform(source, CompilationMode::Partial);
        assert_eq!(
            squash(&partial.code).matches(r#"hostDirectives:[{directive:i1["s-dir"]}]"#).count(),
            2,
            "{}",
            partial.code
        );
        for class in ["Cmp", "Dir"] {
            assert!(
                dts(&full, class)
                    .contains(r#"[{ directive: typeof i1["s-dir"]; inputs: {}; outputs: {}; }]"#),
                "{class}: {}",
                dts(&full, class)
            );
        }
    }
}

// ---- namespace numbering --------------------------------------------------------

/// ngtsc emits `ɵfac` before `ɵcmp`, so a constructor dependency's module
/// takes `i1` before the host directive's.
#[test]
fn partial_numbers_factory_deps_first() {
    for source in [
        r"import { H as P } from './dep';
import { Svc } from './svc';
@Component({ selector: 'c', template: '', hostDirectives: [P] }) export class Cmp { constructor(s: Svc) {} }",
        r"import { Svc } from './svc';
import * as dep from './dep';
@Component({ selector: 'c', template: '', hostDirectives: [dep.H] }) export class Cmp { constructor(s: Svc) {} }",
    ] {
        for mode in MODES {
            let result = transform(source, mode);
            assert_imports(
                &result.code,
                &[("i0", "@angular/core"), ("i1", "./svc"), ("i2", "./dep")],
            );
        }
        let partial = transform(source, CompilationMode::Partial);
        assert_has(&partial.code, "deps: [{ token: i1.Svc }]");
        assert_has(&partial.code, "hostDirectives: [{ directive: i2.H }]");
    }
}

// ---- forward references, unnamed classes and errors -----------------------------

/// ngtsc's forward-ref resolver sees a `forwardRef` wherever the evaluator
/// reads it.
#[test]
fn forward_refs_in_constants() {
    let source = r"const FWD = forwardRef(() => D1);
const LIST = [D0, forwardRef(() => D1), { directive: forwardRef(() => D1), inputs: ['x'] }];
@Directive({ selector: '[d0]' }) export class D0 {}
@Directive({ selector: '[c1]', hostDirectives: [FWD] }) export class C1 {}
@Component({ selector: 'c2', template: '', hostDirectives: LIST }) export class C2 {}
@Directive({ selector: '[c3]', hostDirectives: [...LIST, D0] }) export class C3 {}
@Directive({ selector: '[d1]' }) export class D1 { @Input() x: any; }";
    let result = transform(source, CompilationMode::Full);
    for expected in [
        "type: C1, selectors: [['', 'c1', '']], features: [i0.ɵɵHostDirectivesFeature(function() { return [D1]; })]",
        "type: C2, selectors: [['c2']], features: [i0.ɵɵHostDirectivesFeature(function() { return [D0, D1, { directive: D1, inputs: ['x', 'x'] }]; })]",
        "type: C3, selectors: [['', 'c3', '']], features: [i0.ɵɵHostDirectivesFeature(function() { return [D0, D1, { directive: D1, inputs: ['x', 'x'] }, D0]; })]",
    ] {
        assert_has(&result.code, &expected.replace('\'', "\""));
    }
}

/// A member of an imported object has no name here and can't be looked up in
/// one file: it's read as it's written, like in ngtsc's local compilation.
#[test]
fn members_of_imported_objects() {
    let source = r"import * as b from './barrel';
import { deep, im as al } from './barrel';
@Directive({ selector: '[c1]', hostDirectives: [deep.Tip, al['a-b'].Tip, b.deep.Tip] }) export class C1 {}
@Component({ selector: 'c2', template: '', hostDirectives: [forwardRef(() => deep.Tip), { directive: b.G.Tip, inputs: ['x'] }] }) export class C2 {}";
    let result = transform(source, CompilationMode::Full);
    assert_imports(&result.code, &[("i0", "@angular/core"), ("i1", "./barrel")]);
    assert_has(
        &result.code,
        r#"ɵɵHostDirectivesFeature([i1.deep.Tip, i1.im["a-b"].Tip, i1.deep.Tip])"#,
    );
    assert_has(
        &result.code,
        r#"ɵɵHostDirectivesFeature(function() { return [i1.deep.Tip, { directive: i1.G.Tip, inputs: ["x", "x"] }]; })"#,
    );
    assert_has(dts(&result, "C1"), r#"directive: typeof i1.im["a-b"].Tip;"#);
    assert_has(dts(&result, "C2"), "directive: typeof i1.G.Tip;");

    let partial = transform(source, CompilationMode::Partial);
    assert_has(
        &partial.code,
        r#"hostDirectives: [{ directive: i1.deep.Tip }, { directive: i1.im["a-b"].Tip }, { directive: i1.deep.Tip }]"#,
    );
}

/// The messages of ngtsc's `extractHostDirectives`, at the whole expression.
#[test]
fn entries_that_are_no_class_references() {
    const NOT_AN_ARRAY: &str = "hostDirectives must be an array";
    const NO_REFERENCE: &str = "Host directive must be a reference";
    const NO_CLASS: &str = "Host directive reference must be a class";
    const DYNAMIC: &str = "Value could not be determined statically.";
    for (expr, message, value) in [
        ("D0", NOT_AN_ARRAY, "Value is a reference to 'D0'."),
        ("null", NOT_AN_ARRAY, "Value is of type 'null'."),
        ("u", NOT_AN_ARRAY, DYNAMIC),
        ("[f]", NO_CLASS, "Value is a reference to 'f'."),
        ("[Math]", NO_CLASS, "Value is a reference to 'Math'."),
        ("['x']", NO_REFERENCE, "Value is of type 'string'."),
        ("[E.A]", NO_REFERENCE, "Value is of type 'E'."),
        ("[{ inputs: ['a'] }]", NO_REFERENCE, "Value is of type 'undefined'."),
        ("[D0,,]", NO_REFERENCE, "Value is of type 'undefined'."),
        ("[u]", NO_REFERENCE, DYNAMIC),
        ("[...u]", NO_REFERENCE, DYNAMIC),
        ("[class {}]", NO_REFERENCE, DYNAMIC),
        // Oxc's own error: ngtsc reads the other file.
        ("LIST", "@Directive.hostDirectives depends on 'LIST'", ""),
        ("[...LIST]", "@Directive.hostDirectives depends on 'LIST'", ""),
        ("[pick()]", "@Directive.hostDirectives depends on 'pick'", ""),
    ] {
        let allocator = Allocator::default();
        let source = format!(
            "{HEADER}import {{ LIST, pick }} from './lists';
@Directive({{ selector: '[d0]' }}) export class D0 {{}}
function f() {{ return D0 }}
enum E {{ A }}
const u = Date.now();
@Directive({{ selector: '[c]', hostDirectives: {expr} }}) export class C {{}}"
        );
        let result = transform_angular_file(&allocator, "src/test.ts", &source, None, None);
        let [error] = result.diagnostics.as_slice() else {
            panic!("{expr}: {:?}", result.diagnostics)
        };
        assert!(error.message.starts_with(message), "{expr}: {error}");
        assert!(error.message.ends_with(value), "{expr}: {error}");
        let label = &error.labels[0];
        let start = source.find("hostDirectives: ").unwrap() + "hostDirectives: ".len();
        assert_eq!((label.offset() as usize, label.len() as usize), (start, expr.len()), "{expr}");
    }
}

// ---- names of the file, 22.3.2 ------------------------------------------------

/// Since 22.3.2 (there is no 22.3.1) the JavaScript names a class like the file does; the `.d.ts`
/// still imports it. Compared with ngtsc 22.3.0, 22.3.2 and 22.3.4.
#[test]
fn classes_are_named_as_in_the_file_since_22_3_2() {
    let source = r"import { H, G as Ren } from './dep';
import Dflt from './dflt';
import * as ns from './dep';
const LOCAL = [H, { directive: Ren }];
const V = ns.H;
const W = V;
@Directive({ selector: 'loc' }) export class Loc {}
@Component({ selector: 'a', template: '', hostDirectives: LOCAL }) export class A {}
@Component({ selector: 'b', template: '', hostDirectives: [Dflt, ...LOCAL, V, W, Loc] }) export class B {}
@Directive({ selector: 'c', hostDirectives: [{ directive: forwardRef(() => Ren) }] }) export class C {}
@Directive({ selector: 'd', hostDirectives: [Dflt, ns.H, { directive: ns.G, inputs: ['a: b'] }] }) export class D {}";
    for version in [None, Some("22.3.2"), Some("22.3.4")] {
        let full = transform_for(source, CompilationMode::Full, version);
        assert_has(&full.code, "i0.ɵɵHostDirectivesFeature([H, Ren])");
        assert_has(&full.code, "i0.ɵɵHostDirectivesFeature([Dflt, H, Ren, V, V, Loc])");
        assert_has(&full.code, "i0.ɵɵHostDirectivesFeature(function() { return [Ren]; })");
        assert_has(
            &full.code,
            r#"i0.ɵɵHostDirectivesFeature([Dflt, ns.H, { directive: ns.G, inputs: ["a", "b"] }])"#,
        );
        let partial = transform_for(source, CompilationMode::Partial, version);
        assert_has(&partial.code, "hostDirectives: [{ directive: H }, { directive: Ren }]");
        assert_has(&partial.code, "hostDirectives: [{ directive: i0.forwardRef(() => Ren) }]");
        assert_has(&partial.code, "hostDirectives: [{ directive: Dflt }, { directive: ns.H }, {");
        for result in [&full, &partial] {
            assert_imports(&result.code, &[("i0", "@angular/core")]);
            for import in ["{ H, G as Ren } from './dep'", "Dflt from './dflt'", "* as ns from"] {
                assert_has(&result.code, &format!("import {import}"));
            }
            assert_has(
                dts(result, "D"),
                "[{ directive: typeof i2.default; inputs: {}; outputs: {}; }, { directive: typeof i1.H; inputs: {}; outputs: {}; }, { directive: typeof i1.G; inputs: {",
            );
            assert_eq!(dts_import(result, "D", "i1"), "./dep");
        }
    }
    let full = transform_for(source, CompilationMode::Full, Some("22.3.0"));
    assert_has(&full.code, "i0.ɵɵHostDirectivesFeature([i1.H, i1.G])");
    assert_has(&full.code, "i0.ɵɵHostDirectivesFeature([i2.default, i1.H, i1.G, i1.H, i1.H, Loc])");
    assert_has(&full.code, "i0.ɵɵHostDirectivesFeature(function() { return [i1.G]; })");
    let partial = transform_for(source, CompilationMode::Partial, Some("22.3.0"));
    assert_has(&partial.code, "hostDirectives: [{ directive: i1.H }, { directive: i1.G }]");
}

/// Without class metadata only the feature names the classes: their imports stay.
#[test]
fn imports_of_the_named_classes_stay_without_class_metadata() {
    let source = "import { Component } from '@angular/core';
import { H } from './dep';
import Dflt, { G } from './dflt';
import * as ns from './ns';
import { T } from './t';
@Component({ selector: 'a', template: '', hostDirectives: [H, Dflt, { directive: ns.N }] }) export class A { t?: T; g?: G }";
    let allocator = Allocator::default();
    let options = TransformOptions { emit_class_metadata: false, ..Default::default() };
    let result = transform_angular_file(&allocator, "src/test.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    assert_has(&result.code, "i0.ɵɵHostDirectivesFeature([H, Dflt, ns.N])");
    let code = result.code.replace('"', "'");
    for import in ["{ H } from './dep'", "Dflt from './dflt'", "* as ns from './ns'"] {
        assert_has(&code, &format!("import {import}"));
    }
    assert!(!result.code.contains("./t"), "{}", result.code);
}
