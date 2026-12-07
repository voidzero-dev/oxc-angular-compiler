//! Minified booleans in partial declarations.
//!
//! Minifiers (Rolldown, Terser, esbuild) rewrite `true` / `false` to `!0` / `!1`
//! in published libraries. Angular's linker reads both (`isMinifiedBooleanLiteral`
//! in `@angular/compiler-cli/linker/babel`: a prefix `!` on the number `0` or
//! `1`), so a minified declaration must link exactly like the plain one.

use oxc_allocator::Allocator;
use oxc_angular_compiler::linker::link;

/// The declaration with `true` / `false` written as `!0` / `!1`.
fn minify(code: &str) -> String {
    let minified = code.replace(": true", ": !0").replace(": false", ": !1");
    assert_ne!(minified, code, "the test source has no boolean to minify");
    minified
}

/// Link the plain and the minified declaration, check both link the same, and
/// return the linked code.
fn link_plain_and_minified(code: &str) -> String {
    let plain = {
        let allocator = Allocator::default();
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "plain source did not link:\n{}", result.code);
        assert!(result.errors.is_empty(), "plain source has errors: {:?}", result.errors);
        result.code
    };
    let minified_code = minify(code);
    let minified = {
        let allocator = Allocator::default();
        let result = link(&allocator, &minified_code, "test.mjs");
        assert!(result.linked, "minified source did not link:\n{}", result.code);
        assert!(result.errors.is_empty(), "minified source has errors: {:?}", result.errors);
        result.code
    };
    assert_eq!(
        minified, plain,
        "minified source linked differently.\nminified input:\n{minified_code}"
    );
    plain
}

#[test]
fn pipe_is_standalone_and_pure() {
    let code = r#"import * as i0 from "@angular/core";
export class MyPipe {}
MyPipe.ɵpipe = i0.ɵɵngDeclarePipe({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyPipe, isStandalone: false, name: "my", pure: false });
"#;
    let linked = link_plain_and_minified(code);
    assert!(linked.contains("pure: false, standalone: false"), "{linked}");
}

#[test]
fn directive_flags_queries_and_inputs() {
    let code = r#"import * as i0 from "@angular/core";
export class MyDir {}
MyDir.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "17.1.0", version: "20.0.0", type: MyDir, isStandalone: false, selector: "[myDir]", inputs: { value: { classPropertyName: "value", publicName: "value", isSignal: true, isRequired: true, transformFunction: null }, plain: { classPropertyName: "plain", publicName: "plainAlias", isSignal: false, isRequired: false, transformFunction: null } }, queries: [{ propertyName: "child", first: true, predicate: ["ref"], descendants: true, static: true, emitDistinctChangesOnly: false }, { propertyName: "children", predicate: ["item"], isSignal: true }], viewQueries: [{ propertyName: "view", first: true, predicate: ["v"], static: true }], usesInheritance: true, usesOnChanges: true, isSignal: true, ngImport: i0 });
"#;
    let linked = link_plain_and_minified(code);
    for expected in [
        "standalone: false",
        "signals: true",
        "InheritDefinitionFeature",
        "NgOnChangesFeature",
        "value: [1, \"value\", \"value\"]",
        // first + static + descendants, no emitDistinctChangesOnly
        "contentQuery(dirIndex, _c0, 3)",
        // a signal content query
        "contentQuerySignal(dirIndex, ctx.children, _c1, 4)",
        // a static view query: descendants + static + emitDistinctChangesOnly
        "viewQuery(_c2, 7)",
    ] {
        assert!(linked.contains(expected), "missing {expected:?} in:\n{linked}");
    }
}

#[test]
fn factory_dep_flags() {
    let code = r#"import * as i0 from "@angular/core";
export class MyDir {}
MyDir.ɵfac = i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyDir, deps: [{ token: A, optional: true }, { token: B, self: true, skipSelf: false }, { token: C, skipSelf: true, host: true }, { token: "title", attribute: true }], target: i0.ɵɵFactoryTarget.Directive });
"#;
    let linked = link_plain_and_minified(code);
    for expected in [
        "ɵɵdirectiveInject(A, 8)",
        "ɵɵdirectiveInject(B, 2)",
        "ɵɵdirectiveInject(C, 5)",
        "ɵɵinjectAttribute(\"title\")",
    ] {
        assert!(linked.contains(expected), "missing {expected:?} in:\n{linked}");
    }
}

#[test]
fn component_is_standalone_signal_and_preserve_whitespaces() {
    let code = r#"import * as i0 from "@angular/core";
export class MyCmp {}
MyCmp.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "20.0.0", type: MyCmp, isStandalone: false, isSignal: true, selector: "my-cmp", usesInheritance: true, ngImport: i0, template: "<span>a</span>   <span>b</span>", isInline: true, preserveWhitespaces: true });
"#;
    let linked = link_plain_and_minified(code);
    for expected in ["standalone: false", "signals: true", "InheritDefinitionFeature", "\"   \""] {
        assert!(linked.contains(expected), "missing {expected:?} in:\n{linked}");
    }
}

#[test]
fn service_auto_provided_false() {
    let code = r#"import * as i0 from "@angular/core";
export class MyService {}
MyService.ɵprov = i0.ɵɵngDeclareService({ minVersion: "22.0.0", version: "0.0.0-PLACEHOLDER", ngImport: i0, type: MyService, autoProvided: false });
"#;
    let linked = link_plain_and_minified(code);
    assert!(linked.contains("autoProvided: false"), "{linked}");
}

/// Only `!0` and `!1` are booleans, as in Angular's `isMinifiedBooleanLiteral`:
/// `!2` is not read as `false`, so the version default (standalone) applies.
#[test]
fn other_negations_are_not_booleans() {
    let link_code = |code: &str| {
        let allocator = Allocator::default();
        link(&allocator, code, "test.mjs").code
    };
    let declaration = |is_standalone: &str| {
        format!(
            r#"import * as i0 from "@angular/core";
export class MyPipe {{}}
MyPipe.ɵpipe = i0.ɵɵngDeclarePipe({{ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyPipe, {is_standalone}name: "my" }});
"#
        )
    };
    let default = link_code(&declaration(""));
    assert!(!default.contains("standalone: false"), "{default}");
    for value in ["!2", "!\"0\"", "!x", "-1"] {
        let linked = link_code(&declaration(&format!("isStandalone: {value}, ")));
        assert_eq!(linked, default, "isStandalone: {value}");
    }
    assert!(link_code(&declaration("isStandalone: !1, ")).contains("standalone: false"));
    assert!(link_code(&declaration("isStandalone: (!1), ")).contains("standalone: false"));
}
