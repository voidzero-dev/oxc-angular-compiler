//! Mark top-level calls as pure.
//!
//! This transformation adds `/* @__PURE__ */` annotations to top-level
//! function calls and `new` expressions. This hints to bundlers that
//! these calls have no side effects and can be removed if the result
//! is unused.
//!
//! ## What Gets Marked
//!
//! Every call and every `new` expression that runs when the module does, at any depth:
//! - `foo()` and `const x = foo()`
//! - `const X = { provide: A, useExisting: forwardRef(() => B) }`
//! - `const x = [bar(new Foo())]`
//!
//! ## What Gets Skipped
//!
//! - Calls inside functions and classes
//! - tslib helper calls (`__decorate`, `__extends`, etc.), also with a suffix (`__decorate$1`)
//! - The Babel helper `_defineProperty`
//! - Calls of a function expression with arguments
//! - Calls already marked with `/* @__PURE__ */`

use oxc_ast::ast::{CallExpression, Expression, NewExpression};

/// The Angular CLI's `tslibHelpers`: TypeScript helpers that should not be marked as pure.
const TSLIB_HELPERS: &[&str] = &[
    "__extends",
    "__assign",
    "__rest",
    "__decorate",
    "__param",
    "__esDecorate",
    "__runInitializers",
    "__propKey",
    "__setFunctionName",
    "__metadata",
    "__awaiter",
    "__generator",
    "__exportStar",
    "__values",
    "__read",
    "__privateGet",
    "__privateSet",
    "__privateMethod",
    "__addDisposableResource",
    "__disposeResources",
];

/// The Angular CLI's `babelHelpers`: Babel helpers that are called for their side effects.
const BABEL_HELPERS: &[&str] = &["_defineProperty"];

/// The Angular CLI's `sideEffectFreeConstructors`: classes whose construction is pure in any
/// file, also one that is not known to be free of side effects.
const SIDE_EFFECT_FREE_CONSTRUCTORS: &[&str] = &["InjectionToken"];

/// Whether `name` is a tslib helper, with or without the `$<number>` suffix a bundler adds to a
/// second copy of it.
fn is_tslib_helper(name: &str) -> bool {
    let name = match name.split_once('$') {
        Some((name, suffix))
            if !suffix.is_empty() && suffix.bytes().all(|byte| byte.is_ascii_digit()) =>
        {
            name
        }
        Some(_) => return false,
        None => name,
    };
    TSLIB_HELPERS.contains(&name)
}

/// Whether a call outside of any function or class may be marked as pure.
pub(super) fn is_markable_call(call: &CallExpression<'_>) -> bool {
    match call.callee.without_parentheses() {
        // An IIFE with arguments fills them in, like the ones of enums and namespaces.
        Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_) => {
            call.arguments.is_empty()
        }
        Expression::Identifier(id) => {
            !is_tslib_helper(&id.name) && !BABEL_HELPERS.contains(&id.name.as_str())
        }
        _ => true,
    }
}

/// Whether a `new` expression is pure whatever file it is in.
pub(super) fn is_side_effect_free_constructor(expr: &NewExpression<'_>) -> bool {
    matches!(&expr.callee, Expression::Identifier(id) if SIDE_EFFECT_FREE_CONSTRUCTORS.contains(&id.name.as_str()))
}

#[cfg(test)]
mod tests {
    use oxc_allocator::Allocator;

    use crate::optimizer::{OptimizeOptions, optimize};

    fn transform(code: &str) -> String {
        let options = OptimizeOptions { mark_pure: true, ..OptimizeOptions::default() };
        optimize(&Allocator::default(), code, "x.mjs", options).code
    }

    #[test]
    fn test_mark_call() {
        let code = "const x = foo();";
        let result = transform(code);
        assert!(result.contains("/* @__PURE__ */ foo()"));
    }

    #[test]
    fn test_mark_new() {
        let code = "const x = new Foo();";
        let result = transform(code);
        assert!(result.contains("/* @__PURE__ */ new Foo()"));
    }

    #[test]
    fn test_skip_tslib_helper() {
        let code = "const x = __decorate([Injectable()], MyClass);";
        let result = transform(code);
        // __decorate should not be marked, but Injectable() should
        assert!(!result.contains("/* @__PURE__ */ __decorate"));
    }

    #[test]
    fn test_skip_already_marked() {
        let code = "const x = /* @__PURE__ */ foo();";
        let result = transform(code);
        // Should not add a second annotation
        assert_eq!(result.matches("@__PURE__").count(), 1);
    }

    #[test]
    fn test_expression_statement() {
        let code = "foo();";
        let result = transform(code);
        assert!(result.contains("/* @__PURE__ */ foo()"));
    }

    #[test]
    fn test_member_call() {
        let code = "const x = i0.ɵɵdefineComponent({});";
        let result = transform(code);
        assert!(result.contains("/* @__PURE__ */"));
    }

    /// Every call and `new` that runs with the module, however deep: a `forwardRef()` in a
    /// provider would otherwise keep the class it names.
    #[test]
    fn marks_nested_calls() {
        for (code, expected) in [
            (
                "const X = { provide: A, useExisting: forwardRef(() => B) };",
                "const X = { provide: A, useExisting: /* @__PURE__ */ forwardRef(() => B) };",
            ),
            (
                "const y = [a().b(new C(`${d()}`))];",
                "const y = [/* @__PURE__ */ a().b(/* @__PURE__ */ new C(`${/* @__PURE__ */ d()}`))];",
            ),
            ("if (e) { f(); }", "if (e) { /* @__PURE__ */ f(); }"),
            ("export default new X();", "export default /* @__PURE__ */ new X();"),
            ("const a = (0, foo)(b);", "const a = /* @__PURE__ */ (0, foo)(b);"),
            ("(function (x) {})(foo());", "(function (x) {})(/* @__PURE__ */ foo());"),
        ] {
            assert_eq!(transform(code), expected);
        }
        for code in [
            "const f = (x = foo()) => { bar(); };",
            "class Z extends mixin() { [key()] = 1; static x = foo(); }",
            "const o = { get a() { return foo(); } };",
        ] {
            assert_eq!(transform(code), code);
        }
    }

    /// Called for their side effects, also under the name a bundler gives a second copy.
    #[test]
    fn keeps_helpers_impure() {
        for code in [
            "__extends(A, B);",
            "__extends$1(A, B);",
            "const r = __rest(a, ['b']);",
            "__decorate$12([d], A.prototype, 'x', void 0);",
            "__setFunctionName(A, 'x');",
            "_defineProperty(A, 'x', 1);",
        ] {
            assert_eq!(transform(code), code);
        }
        // not suffixes of a second copy
        for code in ["__extends$a(A, B);", "__extends$1$2(A, B);", "__extends$(A, B);"] {
            assert_eq!(transform(code), format!("/* @__PURE__ */ {code}"));
        }
    }

    /// `new InjectionToken()` is pure in any file, also one that may have side effects.
    #[test]
    fn marks_injection_tokens_in_any_file() {
        let options = OptimizeOptions { mark_injection_tokens: true, ..OptimizeOptions::default() };
        let code = "const t = new InjectionToken('a', { factory: () => new InjectionToken('b') }); const u = [new InjectionToken('c'), new Foo(), bar()];";
        assert_eq!(
            optimize(&Allocator::default(), code, "x.mjs", options).code,
            "const t = /* @__PURE__ */ new InjectionToken('a', { factory: () => new InjectionToken('b') }); const u = [/* @__PURE__ */ new InjectionToken('c'), new Foo(), bar()];"
        );
    }
}
