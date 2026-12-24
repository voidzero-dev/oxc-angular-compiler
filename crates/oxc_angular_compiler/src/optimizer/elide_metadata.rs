//! Elide Angular metadata calls.
//!
//! This transformation removes Angular metadata calls that are only needed
//! for debugging and development. Removing them in production builds
//! reduces bundle size and enables better tree-shaking.
//!
//! ## Removed Calls
//!
//! - `ɵsetClassMetadata(Component, [...], null, null)` - Component metadata
//! - `ɵsetClassMetadataAsync(Component, () => [...], (deps) => {...})` - Async metadata
//! - `ɵsetClassDebugInfo(Component, {...})` - Debug info
//!
//! These calls are typically wrapped in IIFEs that check `ngDevMode`:
//!
//! ```javascript
//! (function () {
//!     (typeof ngDevMode === "undefined" || ngDevMode) && i0.ɵsetClassMetadata(MyComponent, [...]);
//! })();
//! ```
//!
//! The optimizer replaces the metadata call with `void 0`, preserving
//! the IIFE structure and any ngDevMode/ngJitMode checks. As in the Angular CLI, only calls whose
//! innermost function is a function expression or an arrow function are replaced.

use oxc_ast::ast::{CallExpression, Expression};

/// Names of Angular metadata functions to elide.
const METADATA_FUNCTIONS: &[&str] =
    &["ɵsetClassMetadata", "ɵsetClassMetadataAsync", "ɵsetClassDebugInfo"];

/// Whether `call` calls a metadata function, by its name or as a member (`i0.ɵsetClassMetadata`).
pub(super) fn is_metadata_call(call: &CallExpression<'_>) -> bool {
    let name = match &call.callee {
        Expression::Identifier(id) => id.name.as_str(),
        Expression::StaticMemberExpression(member) => member.property.name.as_str(),
        _ => return false,
    };
    METADATA_FUNCTIONS.contains(&name)
}

#[cfg(test)]
mod tests {
    use oxc_allocator::Allocator;

    use crate::optimizer::{OptimizeOptions, optimize};

    fn transform(code: &str) -> String {
        let options = OptimizeOptions { elide_metadata: true, ..OptimizeOptions::default() };
        optimize(&Allocator::default(), code, "x.mjs", options).code
    }

    #[test]
    fn test_direct_metadata_call() {
        let code = "(() => { ɵsetClassMetadata(MyComponent, [], null, null); })();";
        assert_eq!(transform(code), "(() => { void 0; })();");
    }

    #[test]
    fn test_iife_with_ngdevmode_check() {
        let code = r#"(function () {
            (typeof ngDevMode === "undefined" || ngDevMode) && i0.ɵsetClassMetadata(MyComponent, []);
        })();"#;
        assert_eq!(
            transform(code),
            r#"(function () {
            (typeof ngDevMode === "undefined" || ngDevMode) && void 0;
        })();"#
        );
    }

    #[test]
    fn test_arrow_iife_with_metadata() {
        let code = r#"(() => {
            (typeof ngDevMode === "undefined" || ngDevMode) && i0.ɵsetClassMetadata(MyComponent, []);
        })();"#;
        assert_eq!(
            transform(code),
            r#"(() => {
            (typeof ngDevMode === "undefined" || ngDevMode) && void 0;
        })();"#
        );
    }

    #[test]
    fn test_set_class_debug_info() {
        let code = "(() => { i0.ɵsetClassDebugInfo(MyComponent, {}); })();";
        assert_eq!(transform(code), "(() => { void 0; })();");
    }

    #[test]
    fn test_set_class_metadata_async() {
        let code = "(() => { i0.ɵsetClassMetadataAsync(MyComponent, () => [], (Dep) => { i0.ɵsetClassMetadata(MyComponent, []); }); })();";
        assert_eq!(transform(code), "(() => { void 0; })();");
    }

    #[test]
    fn test_no_metadata_call() {
        let code = r#"(() => { console.log("hello"); })();"#;
        assert_eq!(transform(code), code);
    }

    /// In any function expression, however deep: the CLI looks at the innermost function only.
    #[test]
    fn elides_nested_metadata_calls() {
        let code = "function f() { if (x) { const g = () => i0.ɵsetClassMetadata(A, []); } }";
        assert_eq!(transform(code), "function f() { if (x) { const g = () => void 0; } }");
        let code = "const o = { m() { return [i0.ɵsetClassMetadata(A, [])]; } };";
        assert_eq!(transform(code), "const o = { m() { return [void 0]; } };");
    }

    /// The CLI keeps a call that is not in a function expression, and one by a computed name.
    #[test]
    fn keeps_metadata_calls_outside_a_function_expression() {
        for code in [
            "ɵsetClassMetadata(MyComponent, [], null, null);",
            r#"(typeof ngDevMode === "undefined" || ngDevMode) && i0.ɵsetClassMetadata(MyComponent, []);"#,
            "function f() { i0.ɵsetClassMetadata(MyComponent, []); }",
            r#"(() => { i0["ɵsetClassMetadata"](MyComponent, []); })();"#,
        ] {
            assert_eq!(transform(code), code);
        }
    }
}
