//! ShadowCss conformance tests.
//!
//! These tests are ported from Angular's shadow_css test suite:
//! - packages/compiler/test/shadow_css/shadow_css_spec.ts
//! - packages/compiler/test/shadow_css/host_and_host_context_spec.ts
//! - packages/compiler/test/shadow_css/ng_deep_spec.ts
//! - packages/compiler/test/shadow_css/keyframes_spec.ts
//! - packages/compiler/test/shadow_css/at_rules_spec.ts
//! - packages/compiler/test/shadow_css/nesting_spec.ts
//!
//! The goal is to have 1:1 compatibility with Angular's ShadowCss implementation.

#[path = "utils/scaling.rs"]
mod scaling;

use std::time::Instant;

use oxc_angular_compiler::AngularVersion;
use oxc_angular_compiler::styles::{
    finalize_component_style, shim_css_text, shim_css_text_for_version,
};

/// Normalize CSS for comparison (matches Angular's toEqualCss behavior).
/// - Removes leading/trailing whitespace
/// - Collapses multiple whitespace to single space
/// - Removes space after colons
/// - Removes space before/after braces
fn normalize_css(css: &str) -> String {
    css.split_whitespace()
        .collect::<Vec<_>>()
        .join(" ")
        .replace(": ", ":")
        .replace(" }", "}")
        .replace(" {", "{")
}

/// Helper to shim CSS (matches Angular's shim() helper).
/// Angular uses:
/// - `contentAttr` for element scoping (e.g., "_ngcontent-xxx" or "contenta" in tests)
/// - `hostAttr` for host element scoping (e.g., "_nghost-xxx" or "a-host" in tests)
fn shim(css: &str, content_attr: &str) -> String {
    shim_css_text(css, content_attr, "")
}

/// Helper with both content and host attributes.
fn shim_with_host(css: &str, content_attr: &str, host_attr: &str) -> String {
    shim_css_text(css, content_attr, host_attr)
}

/// The last Angular line that still runs the legacy polyfill passes.
const V21: Option<AngularVersion> = Some(AngularVersion::new(21, 2, 0));

/// The versions whose `ShadowCss` passes differ: latest and pre-v22.
const SHIM_VERSIONS: [Option<AngularVersion>; 2] = [None, V21];

/// Assert CSS equality with normalization.
macro_rules! assert_css_eq {
    ($actual:expr, $expected:expr) => {
        let actual_normalized = normalize_css(&$actual);
        let expected_normalized = normalize_css($expected);
        assert_eq!(
            actual_normalized, expected_normalized,
            "\n\nActual (normalized):\n{}\n\nExpected (normalized):\n{}\n\nActual (raw):\n{}\n\nExpected (raw):\n{}",
            actual_normalized, expected_normalized, $actual, $expected
        );
    };
}

// ============================================================================
// Basic Element Tests (from shadow_css_spec.ts)
// ============================================================================

#[test]
fn test_handle_empty_string() {
    assert_css_eq!(shim("", "contenta"), "");
}

#[test]
fn test_add_attribute_to_every_rule() {
    let css = "one {color: red;}two {color: red;}";
    let expected = "one[contenta] {color:red;}two[contenta] {color:red;}";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_handle_invalid_css() {
    let css = "one {color: red;}garbage";
    let expected = "one[contenta] {color:red;}garbage";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_add_attribute_to_every_selector() {
    let css = "one, two {color: red;}";
    let expected = "one[contenta], two[contenta] {color:red;}";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_support_newlines_in_selector_and_content() {
    let css = "
      one,
      two {
        color: red;
      }
    ";
    let expected = "
      one[contenta],
      two[contenta] {
        color: red;
      }
    ";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_handle_complicated_selectors_pseudo_before() {
    assert_css_eq!(shim("one::before {}", "contenta"), "one[contenta]::before {}");
}

#[test]
fn test_handle_complicated_selectors_descendant() {
    assert_css_eq!(shim("one two {}", "contenta"), "one[contenta] two[contenta] {}");
}

#[test]
fn test_handle_complicated_selectors_child() {
    assert_css_eq!(shim("one > two {}", "contenta"), "one[contenta] > two[contenta] {}");
}

#[test]
fn test_handle_complicated_selectors_adjacent() {
    assert_css_eq!(shim("one + two {}", "contenta"), "one[contenta] + two[contenta] {}");
}

#[test]
fn test_handle_complicated_selectors_sibling() {
    assert_css_eq!(shim("one ~ two {}", "contenta"), "one[contenta] ~ two[contenta] {}");
}

#[test]
fn test_handle_compound_class_selectors() {
    assert_css_eq!(
        shim(".one.two > three {}", "contenta"),
        ".one.two[contenta] > three[contenta] {}"
    );
}

#[test]
fn test_handle_attribute_selectors() {
    assert_css_eq!(shim("one[attr=\"value\"] {}", "contenta"), "one[attr=\"value\"][contenta] {}");
}

#[test]
fn test_handle_attribute_selectors_no_quotes() {
    assert_css_eq!(shim("one[attr=value] {}", "contenta"), "one[attr=value][contenta] {}");
}

#[test]
fn test_handle_attribute_selectors_caret() {
    assert_css_eq!(
        shim("one[attr^=\"value\"] {}", "contenta"),
        "one[attr^=\"value\"][contenta] {}"
    );
}

#[test]
fn test_handle_attribute_selectors_dollar() {
    assert_css_eq!(
        shim("one[attr$=\"value\"] {}", "contenta"),
        "one[attr$=\"value\"][contenta] {}"
    );
}

#[test]
fn test_handle_attribute_selectors_star() {
    assert_css_eq!(
        shim("one[attr*=\"value\"] {}", "contenta"),
        "one[attr*=\"value\"][contenta] {}"
    );
}

#[test]
fn test_handle_standalone_attribute_selector() {
    assert_css_eq!(shim("[attr] {}", "contenta"), "[attr][contenta] {}");
}

// ============================================================================
// Pseudo Element Tests
// ============================================================================

#[test]
fn test_handle_pseudo_elements() {
    assert_css_eq!(
        shim(".button::before { content: ''; }", "contenta"),
        ".button[contenta]::before { content:''; }"
    );
}

// ============================================================================
// Media Query Tests (from at_rules_spec.ts)
// ============================================================================

#[test]
fn test_handle_media_query() {
    let css = "@media (max-width: 600px) { .button { color: red; } }";
    let expected = "@media (max-width: 600px) { .button[contenta] { color: red; } }";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_preserve_keyframe_selectors() {
    // Keyframe selectors (from, to, percentages) should NOT be scoped
    let css = "@keyframes foo { from { opacity: 0; } to { opacity: 1; } }";
    // The keyframe selectors should remain unchanged
    let result = shim(css, "contenta");
    assert!(
        result.contains("from {") || result.contains("from{"),
        "Should preserve 'from' selector"
    );
    assert!(result.contains("to {") || result.contains("to{"), "Should preserve 'to' selector");
}

// ============================================================================
// :host Tests (from host_and_host_context_spec.ts)
// ============================================================================

#[test]
fn test_host_no_context() {
    let result = shim_with_host(":host {}", "contenta", "a-host");
    assert_css_eq!(result, "[a-host] {}");
}

#[test]
fn test_host_with_tag() {
    let result = shim_with_host(":host(ul) {}", "contenta", "a-host");
    assert_css_eq!(result, "ul[a-host] {}");
}

#[test]
fn test_host_with_class() {
    let result = shim_with_host(":host(.x) {}", "contenta", "a-host");
    assert_css_eq!(result, ".x[a-host] {}");
}

#[test]
fn test_host_with_attribute() {
    let result = shim_with_host(":host([a=\"b\"]) {}", "contenta", "a-host");
    assert_css_eq!(result, "[a=\"b\"][a-host] {}");
}

#[test]
fn test_host_with_descendant() {
    let result = shim_with_host(":host .child {}", "contenta", "a-host");
    // :host becomes [a-host], .child gets scoped with [contenta]
    assert!(result.contains("[a-host]"), "Should contain host attr: {result}");
    assert!(result.contains(".child[contenta]"), "Should scope child: {result}");
    assert!(!result.contains(":host"), "Should not contain :host: {result}");
}

// ============================================================================
// ::ng-deep Tests (from ng_deep_spec.ts)
// ============================================================================

#[test]
fn test_ng_deep_removal() {
    let css = "::ng-deep .child { color: blue; }";
    let result = shim(css, "contenta");
    // ::ng-deep should be removed
    assert!(!result.contains("::ng-deep"), "Should remove ::ng-deep");
    assert!(result.contains(".child"), "Should preserve .child");
}

#[test]
fn test_ng_deep_with_host() {
    let css = ":host ::ng-deep .child { color: blue; }";
    let result = shim(css, "contenta");
    // Both :host and ::ng-deep should be handled
    assert!(!result.contains("::ng-deep"), "Should remove ::ng-deep");
    assert!(result.contains(".child"), "Should preserve .child");
}

// ============================================================================
// Complex Selector Tests
// ============================================================================

#[test]
fn test_leave_calc_unchanged() {
    let css = "div {height:calc(100% - 55px);}";
    let expected = "div[contenta] {height:calc(100% - 55px);}";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_shim_rules_with_quoted_content() {
    let css = "div {background-image: url(\"a.jpg\"); color: red;}";
    let expected = "div[contenta] {background-image:url(\"a.jpg\"); color:red;}";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_handle_curly_braces_in_quoted_content() {
    let css = "div::after { content: \"{}\" }";
    let expected = "div[contenta]::after { content:\"{}\" }";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_unicode_in_content_property() {
    // Issue #191: unicode characters in :after CSS content property
    // Raw CSS escape sequence (as from inline styles)
    let css = r".test-div:after { content: '\2022'; }";
    assert_css_eq!(shim(css, "contenta"), r".test-div[contenta]:after { content: '\2022'; }");

    // After Sass compilation - Sass converts \2022 to actual bullet char
    let css = ".test-div:after { content: \"\u{2022}\"; }";
    assert_css_eq!(shim(css, "contenta"), ".test-div[contenta]:after { content:\"\u{2022}\"; }");
}

#[test]
fn test_multibyte_utf8_preserved_in_css_values() {
    // Various multi-byte UTF-8 characters in CSS content property
    // 2-byte: ¢ (U+00A2), © (U+00A9)
    let css = ".a:after { content: \"\u{00A2}\u{00A9}\"; }";
    let result = shim(css, "contenta");
    assert!(result.contains("\u{00A2}\u{00A9}"), "2-byte UTF-8 chars corrupted: {result}");

    // 3-byte: • (U+2022), — (U+2014), → (U+2192)
    let css = ".a:after { content: \"\u{2022}\u{2014}\u{2192}\"; }";
    let result = shim(css, "contenta");
    assert!(result.contains("\u{2022}\u{2014}\u{2192}"), "3-byte UTF-8 chars corrupted: {result}");

    // 4-byte: 😀 (U+1F600)
    let css = ".a:after { content: \"\u{1F600}\"; }";
    let result = shim(css, "contenta");
    assert!(result.contains('\u{1F600}'), "4-byte UTF-8 char corrupted: {result}");

    // Non-ASCII in selector (e.g. class name with accented chars)
    let css = ".caf\u{00E9} { color: red; }";
    let result = shim(css, "contenta");
    assert!(result.contains("caf\u{00E9}"), "Non-ASCII in selector corrupted: {result}");
}

#[test]
fn test_finalize_preserves_unicode() {
    // Full pipeline with Sass-compiled CSS containing actual bullet character
    let css = ".test:after { content: \"\u{2022}\"; }";
    let result = finalize_component_style(
        css,
        true,
        "_ngcontent-%COMP%",
        "_nghost-%COMP%",
        true,
        None,
        None,
    );
    assert!(result.contains('\u{2022}'), "Bullet lost in full pipeline: {result}");

    // With @charset prefix from Sass
    let css = "@charset \"UTF-8\";\n.test:after { content: \"\u{2022}\"; }";
    let result = finalize_component_style(
        css,
        true,
        "_ngcontent-%COMP%",
        "_nghost-%COMP%",
        true,
        None,
        None,
    );
    assert!(result.contains('\u{2022}'), "Bullet lost with @charset: {result}");
}

// ============================================================================
// Playground CSS Test (real-world case)
// ============================================================================

#[test]
fn test_playground_css() {
    // This is from napi/angular-compiler/playground/src/app/app.css
    let css = r"
:host {
  display: block;
  min-height: 100vh;
  background: linear-gradient(135deg, #667eea 0%, #764ba2 100%);
}

.app-container {
  padding: 2rem;
  color: white;
}

.app-title {
  font-size: 2.5rem;
  font-weight: bold;
  margin-bottom: 1rem;
}
";

    let result = shim_with_host(css, "contenta", "a-host");

    // :host should be transformed to [a-host]
    assert!(!result.contains(":host"), "Should not contain :host: {result}");
    assert!(result.contains("[a-host]"), "Should contain host attr: {result}");

    // Regular selectors should be scoped with [contenta]
    assert!(result.contains(".app-container[contenta]"), "Should scope .app-container: {result}");
    assert!(result.contains(".app-title[contenta]"), "Should scope .app-title: {result}");

    // CSS properties should be preserved
    assert!(
        result.contains("display: block") || result.contains("display:block"),
        "Should preserve display property"
    );
    assert!(
        result.contains("padding: 2rem") || result.contains("padding:2rem"),
        "Should preserve padding property"
    );
}

// ============================================================================
// Keyframes and Animations Tests (from keyframes_spec.ts)
// ============================================================================

#[test]
fn test_scope_keyframes_rules() {
    let css = "@keyframes foo {0% {transform:translate(-50%) scaleX(0);}}";
    let expected = "@keyframes host-a_foo {0% {transform:translate(-50%) scaleX(0);}}";
    assert_eq!(shim(css, "host-a"), expected);
}

#[test]
fn test_scope_webkit_keyframes_rules() {
    let css = "@-webkit-keyframes foo {0% {-webkit-transform:translate(-50%) scaleX(0);}}";
    let expected =
        "@-webkit-keyframes host-a_foo {0% {-webkit-transform:translate(-50%) scaleX(0);}}";
    assert_css_eq!(shim(css, "host-a"), expected);
}

#[test]
fn test_scope_animations_using_local_keyframes() {
    let css = r"
        button {
            animation: foo 10s ease;
        }
        @keyframes foo {
            0% {
            transform: translate(-50%) scaleX(0);
            }
        }
    ";
    let result = shim(css, "host-a");
    assert!(
        result.contains("animation: host-a_foo 10s ease;")
            || result.contains("animation:host-a_foo 10s ease"),
        "Should scope animation name: {result}"
    );
}

#[test]
fn test_not_scope_animations_using_nonlocal_keyframes() {
    let css = r"
        button {
            animation: foo 10s ease;
        }
    ";
    let result = shim(css, "host-a");
    assert!(
        result.contains("animation: foo 10s ease;") || result.contains("animation:foo 10s ease"),
        "Should NOT scope non-local animation name: {result}"
    );
}

#[test]
fn test_scope_animation_name_using_local_keyframes() {
    let css = r"
        button {
            animation-name: foo;
        }
        @keyframes foo {
            0% {
            transform: translate(-50%) scaleX(0);
            }
        }
    ";
    let result = shim(css, "host-a");
    assert!(
        result.contains("animation-name: host-a_foo;")
            || result.contains("animation-name:host-a_foo"),
        "Should scope animation-name: {result}"
    );
}

// ============================================================================
// Pseudo-function Tests (from shadow_css_spec.ts)
// ============================================================================

#[test]
fn test_where_selector_scoping() {
    let result = shim_with_host(":where(.one) {}", "contenta", "hosta");
    assert_css_eq!(result, ":where(.one[contenta]) {}");
}

#[test]
fn test_where_with_multiple_selectors() {
    let result = shim_with_host(":where(.one, .two) {}", "contenta", "hosta");
    assert_css_eq!(result, ":where(.one[contenta], .two[contenta]) {}");
}

#[test]
fn test_where_with_descendant_selectors() {
    let result = shim_with_host(":where(div.one span.two) {}", "contenta", "hosta");
    assert_css_eq!(result, ":where(div.one[contenta] span.two[contenta]) {}");
}

#[test]
fn test_where_with_host() {
    let result = shim_with_host(":where(:host) {}", "contenta", "hosta");
    assert_css_eq!(result, ":where([hosta]) {}");
}

#[test]
fn test_is_selector_scoping() {
    let result = shim_with_host("div:is(.foo) {}", "contenta", "a-host");
    assert_css_eq!(result, "div[contenta]:is(.foo) {}");
}

#[test]
fn test_is_with_multiple_selectors() {
    let result = shim_with_host(":is(.foo, .bar, .baz) {}", "contenta", "a-host");
    assert_css_eq!(result, ":is(.foo[contenta], .bar[contenta], .baz[contenta]) {}");
}

#[test]
fn test_has_selector_scoping() {
    // :has() places attribute BEFORE :has(), not inside
    let result = shim_with_host("div:has(a) {}", "contenta", "hosta");
    assert_css_eq!(result, "div[contenta]:has(a) {}");
}

#[test]
fn test_has_with_multiple_selectors() {
    let result = shim_with_host(":has(a, b) {}", "contenta", "hosta");
    assert_css_eq!(result, "[contenta]:has(a, b) {}");
}

#[test]
fn test_not_selector() {
    let result = shim_with_host(".header:not(.admin) {}", "contenta", "hosta");
    assert_css_eq!(result, ".header[contenta]:not(.admin) {}");
}

// ============================================================================
// Comment Tests (from shadow_css_spec.ts)
// ============================================================================

#[test]
fn test_replace_comments_without_adding_lines() {
    // Angular v22 removes inline comments without inserting an extra newline.
    let result = shim("/* b {c} */ b {c}", "contenta");
    assert_eq!(result, " b[contenta] {c}");
}

#[test]
fn test_keep_sourcemapping_url_comments() {
    let result = shim("b {c} /*# sourceMappingURL=data:x */", "contenta");
    assert_eq!(result, "b[contenta] {c} /*# sourceMappingURL=data:x */");
}

#[test]
fn test_keep_only_sourcemap_comments() {
    for (css, expected) in [
        ("/*#source*/.a{b:c}", ".a[_ngcontent-%COMP%]{b:c}"),
        ("/* # source: internal notes */.a{b:c}", ".a[_ngcontent-%COMP%]{b:c}"),
        ("/*# sourceMapURL=y */.a{b:c}", ".a[_ngcontent-%COMP%]{b:c}"),
        ("/*# sourceURL=y */.a{b:c}", "/*# sourceURL=y */.a[_ngcontent-%COMP%]{b:c}"),
        // Angular looks for `/*#` in the whole comment.
        (".a{b:c}/*/*#sourceURL=*/", ".a[_ngcontent-%COMP%]{b:c}/*/*#sourceURL=*/"),
        (
            "/* x /*\n#\tsourceMappingURL=y */.a{b:c}",
            "/* x /*\n#\tsourceMappingURL=y */.a[_ngcontent-%COMP%]{b:c}",
        ),
        // The line breaks of any other comment stay as they are.
        ("/* a\r\nb\nc\r */.a{b:c}", "\r\n\n.a[_ngcontent-%COMP%]{b:c}"),
    ] {
        assert_eq!(ng_shim(css), expected, "{css:?}");
    }
}

#[test]
fn test_handle_adjacent_comments() {
    let result = shim("/* comment 1 */ /* comment 2 */ b {c}", "contenta");
    assert_eq!(result, "  b[contenta] {c}");
}

// ============================================================================
// Additional Attribute Selector Tests
// ============================================================================

#[test]
fn test_attribute_selector_pipe() {
    assert_css_eq!(
        shim("one[attr|=\"value\"] {}", "contenta"),
        "one[attr|=\"value\"][contenta] {}"
    );
}

#[test]
fn test_attribute_selector_tilde() {
    assert_css_eq!(
        shim("one[attr~=\"value\"] {}", "contenta"),
        "one[attr~=\"value\"][contenta] {}"
    );
}

#[test]
fn test_attribute_with_space_in_value() {
    assert_css_eq!(
        shim("one[attr=\"va lue\"] {}", "contenta"),
        "one[attr=\"va lue\"][contenta] {}"
    );
}

#[test]
fn test_is_attribute_selector() {
    assert_css_eq!(shim("[is=\"one\"] {}", "contenta"), "[is=\"one\"][contenta] {}");
}

// ============================================================================
// :host advanced tests
// ============================================================================

#[test]
fn test_host_with_attr_selector() {
    let result = shim_with_host(":host [attr] {}", "contenta", "hosta");
    assert_css_eq!(result, "[hosta] [attr][contenta] {}");
}

#[test]
fn test_host_adjacent_attr() {
    let result = shim_with_host(":host[attr] {}", "contenta", "hosta");
    assert_css_eq!(result, "[attr][hosta] {}");
}

#[test]
fn test_host_with_element() {
    let result = shim_with_host(":host(create-first-project) {}", "contenta", "hosta");
    assert_css_eq!(result, "create-first-project[hosta] {}");
}

// ============================================================================
// :host-context() tests
// ============================================================================

#[test]
fn test_host_context_single() {
    // Single :host-context() should generate two variants
    let result = shim_with_host(":host-context(.dark) {}", "contenta", "hosta");
    // Generates: .dark[hosta], .dark [hosta]. The descendant form keeps the
    // spaces Angular's combinator split emits.
    assert_eq!(result, ".dark[hosta], .dark   [hosta] {}");
}

#[test]
fn test_host_context_multiple_permutations() {
    // Multiple :host-context() should generate permutations
    let result = shim_with_host(":host-context(.one):host-context(.two) {}", "contenta", "hosta");

    // 3 permutations (.one.two, .one .two, .two .one) x 2 variants, exactly
    // as `@angular/compiler` 22.2.2 emits them.
    assert_eq!(
        result,
        ".one.two[hosta], .one.two   [hosta], .one   .two[hosta], .one   .two   [hosta], \
         .two   .one[hosta], .two   .one   [hosta] {}"
    );
}

#[test]
fn test_host_context_brace_in_attribute_value() {
    // Expected value from the ShadowCss of 22.3.4.
    let result = shim_with_host(":host-context([x=\"{\"], .b) a {}", "contenta", "hosta");
    assert_css_eq!(
        result,
        "[x=\"{\"][hosta] a[contenta], [x=\"{\"] [hosta] a[contenta], .b[hosta] a[contenta], .b [hosta] a[contenta] {}"
    );
}

#[test]
fn test_host_context_comma_separated() {
    // Comma-separated selectors inside :host-context()
    let result = shim_with_host(":host-context(.one,.two) .inner {}", "contenta", "hosta");

    // Should generate both .one and .two as separate selectors
    // This should produce something like:
    // .one[hosta] .inner[contenta], .one [hosta] .inner[contenta],
    // .two[hosta] .inner[contenta], .two [hosta] .inner[contenta]
    println!("Result: {result}");

    assert!(result.contains(".one[hosta]") || result.contains(".one [hosta]"));
    assert!(result.contains(".two[hosta]") || result.contains(".two [hosta]"));
}

#[test]
fn test_sidebar_row_layout_css_regression() {
    // This CSS caused a hang in the comparison test at file 1977/5846
    // Testing to identify the problematic pattern
    let css = r"
:host {
  height: var(--sidebar-tree-item-height);
  display: flex;
  align-items: center;
  position: relative;
}

:host:not(.active):has(:is(.row-body:focus-visible, .row-body:hover)) {
  background: var(--hover-background, var(--cu-background-main-hover-strong));
}

:host-context(.sidebar-category-row_editor) :host {
  pointer-events: none;
}

:host-context(.sidebar-everything-row),
:host-context(.sidebar-all-tasks-shared-row),
:host-context(.cu-shared-tasks-row) {
  .row-left {
    padding-left: var(--sidebar-icon-x-spacing);
  }
}

:host-context(.active-hierarchy-item) {
  .everything-row__icon {
    color: var(--cu-content-primary);
  }
}

.row-actions {
  :host-context(.menu-opened-hierarchy-item) &,
  :host-context(.expanded) &,
  :host-context(.tree-node:hover) & {
    visibility: visible;
  }
}
";
    println!("Starting test_sidebar_row_layout_css_regression...");
    let result = shim_with_host(css, "contenta", "hosta");
    println!("Result length: {}", result.len());
    assert!(!result.is_empty());
}

#[test]
fn test_sidebar_row_layout_full_css_regression() {
    // Full CSS from sidebar-row-layout.component.scss that caused a hang
    let css = r"
:host {
  height: var(--sidebar-tree-item-height);
  display: flex;
  align-items: center;
  position: relative;
}

:host:not(.active):has(:is(.row-body:focus-visible, .row-body:hover)) {
  background: var(--hover-background, var(--cu-background-main-hover-strong));
}

:host.expanded .row-toggle-icon {
  transform: rotate(90deg);
}

:host-context(.sidebar-category-row_editor) :host {
  pointer-events: none;
}

:host-context(.sidebar-everything-row),
:host-context(.sidebar-all-tasks-shared-row),
:host-context(.cu-shared-tasks-row) {
  .row-left {
    padding-left: var(--sidebar-icon-x-spacing);
    pointer-events: none;
    position: absolute;
  }
}

:host-context(.sidebar-everything-row),
:host-context(.sidebar-all-tasks-shared-row),
:host-context(.sidebar-create-project-row),
:host-context(.sidebar-shared-row),
:host-context(.cu-shared-tasks-row) {
  .row-avatar {
    font-size: var(--sidebar-icon-dimensions);
    height: var(--sidebar-icon-dimensions);
  }
}

:host-context(.active-hierarchy-item) {
  .everything-row__icon,
  .everything-row__text,
  .shared-row__icon,
  .shared-row__text {
    color: var(--cu-content-primary);
  }

  .row-toggle-icon {
    --button-color: var(--cu-global-sidebar-row-content-active);
  }
}

:host-context(.tree-node:hover .expandable) .row-avatar {
  display: var(--avatar-display, none);
}

:host-context([aria-expanded='true']) :host(.sidebar-with-chat) .row-avatar {
  display: none;
}

:host-context(.sidebar-category-row_editor:hover .expandable) .row-avatar {
  display: flex;
}

.row-left {
  padding-left: var(--sidebar-icon-x-spacing);
  width: var(--sidebar-row-left-width);
}

:host-context(.sidebar-everything-row) .row-left,
:host-context(.sidebar-all-tasks-shared-row) .row-left,
:host-context(.sidebar-shared-row) .row-left,
:host-context(.sidebar-project-row) .row-left {
  padding-left: calc(var(--sidebar-icon-x-spacing) - var(--2px));
}

:host-context(.sidebar-all-projects-row) .row-left {
  display: none;
}

.row-avatar {
  display: flex;
}

.row-toggle-icon {
  /*rtl:raw:
  rotate: 180deg;
  */
}

.row-body {
  flex: 1;
  line-height: var(--sidebar-tree-item-height);
  text-overflow: ellipsis;
  overflow: hidden;
}

:host-context(.active-hierarchy-item) .row-body {
  cursor: default;
}

:host-context(.cdk-drag-preview) .row-body {
  line-height: var(--cu-label-small-line-height);
}

:host-context(.clickable) .row-body {
  cursor: pointer;
}

:host-context(.cu-shared-tasks__inner.home-sidebar) .row-body {
  min-width: 100%;
}

.row-actions {
  display: inline-flex;
  justify-content: flex-end;
  visibility: hidden;
  overflow: clip;
  width: 0;
}

.row-actions:empty {
  margin-inline: revert;
}

:host-context(.menu-opened-hierarchy-item) .row-actions,
:host-context(.expanded) .row-actions,
:host-context(.tree-node:hover) .row-actions,
:host-context(.everything-row) .row-actions,
.row-actions:has(.cu-dropdown_open) {
  visibility: var(--item-visibility, visible);
  overflow: revert;
  width: auto;
  margin-inline: 4px;
}

:host-context(.home-sidebar) :host-context(.menu-opened-hierarchy-item) .row-actions,
:host-context(.home-sidebar) :host-context(.expanded) .row-actions,
:host-context(.home-sidebar) :host-context(.tree-node:hover) .row-actions,
:host-context(.home-sidebar) :host-context(.everything-row) .row-actions,
:host-context(.home-sidebar) .row-actions:has(.cu-dropdown_open) {
  margin-right: 8px;
}

:host-context(.cu-my-work-row) :host-context(.menu-opened-hierarchy-item) .row-actions,
:host-context(.cu-my-work-row) :host-context(.expanded) .row-actions,
:host-context(.cu-my-work-row) :host-context(.tree-node:hover) .row-actions,
:host-context(.cu-my-work-row) :host-context(.everything-row) .row-actions,
:host-context(.cu-my-work-row) .row-actions:has(.cu-dropdown_open) {
  margin-right: 0;
  margin-inline: 0;
}

:host-context(.sidebar-category-row_editor) .row-actions,
:host-context(.sidebar-category-row_editor:hover) .row-actions,
:host-context(.sidebar-category-row_editor .expanded) .row-actions {
  visibility: hidden;
  overflow: clip;
  width: 0;
}

.row-count {
  color: var(--cu-content-tertiary);
  font-size: var(--cu-label-xsmall-font-size);
  margin: 0 var(--cu-size-3) 0 var(--cu-size-2);
}

:host-context(.active-hierarchy-item) .row-count {
  color: var(--cu-global-sidebar-row-content-active, var(--cu-content-primary));
}

:host.highlight-count:not(.home-sidebar) .row-count {
  display: flex;
  align-items: center;
  justify-content: center;
  font-size: var(--cu-font-size-2);
  border-radius: var(--cu-radii-round);
  background-color: var(--cu-background-notification);
  color: var(--cu-content-on-dark);
  border: var(--cu-border-size-2) var(--cu-background-subtle) solid;
  height: var(--cu-size-4);
  min-width: var(--cu-size-4);
  padding: 0 var(--3px);
  margin-right: var(--8px);
}

.row-count.highlight {
  margin-right: var(--11px);
}

:host-context(.menu-opened-hierarchy-item) .row-count,
:host-context(.tree-node:hover) .row-count,
:host-context(.tree-node:has(.cu-dropdown_open)) .row-count,
:host-context(.sidebar-category-row_editor) .row-count {
  display: none !important;
}

:host-context(.tree-node:hover) :host.highlight-count .row-count {
  border-color: var(--cu-background-subtle-hover-offset);
}

:host-context(.active-hierarchy-item) :host.highlight-count .row-count,
:host-context(.active-hierarchy-item):hover :host.highlight-count .row-count {
  border-color: var(--cu-background-primary-on-subtle);
}

:host(.home-sidebar) .row-count {
  margin-left: 2px;
}

.row-toggle {
  --button-background-hover: var(--cu-background-on-subtle-hover);
  --button-background-active: transparent;
  display: none;
  margin-left: var(--negative-2px);
  padding-top: var(--2px);
}

:host-context(.show-toggle-always) .row-toggle {
  display: inline-flex;
}

:host-context([aria-expanded='true']) :host(.sidebar-with-chat) .row-toggle {
  display: inline-flex;
  background-color: var(--cu-background-on-subtle-hover);
}

:host-context(.active-hierarchy-item) .row-toggle {
  --button-background-hover: var(--cu-global-sidebar-row-ellipsis-hover, var(--cu-background-primary-on-subtle-hover));
}

:host-context(.sidebar-category-row) .row-toggle {
  margin-left: var(--negative-3px);
}

:host-context(.tree-node:hover) .row-toggle {
  display: var(--button-display, inline-flex);
}

:host-context(.sidebar-category-row_editor:hover) .row-toggle {
  display: none;
}

:host-context(.sidebar-category-row) :host(.home-sidebar) .row-toggle,
:host(.cu-my-work-row__inner.expandable.home-sidebar) .row-toggle {
  margin-left: var(--negative-2px);
}

:host(.home-sidebar) .row-toggle {
  margin-left: 0;
  padding-top: var(--1px);
  position: relative;
}

:host(.home-sidebar) .row-toggle::before {
  content: '';
  position: absolute;
  inset: -4px -8px -4px -7px;
  width: calc(100% + 15px);
  height: calc(100% + 8px);
}
";
    println!("Starting test_sidebar_row_layout_full_css_regression...");
    let result = shim_with_host(css, "contenta", "hosta");
    println!("Result length: {}", result.len());
    assert!(!result.is_empty());
}

// ============================================================================
// Regression: CSS comments before first selector must not break scoping
// ============================================================================

#[test]
fn test_scope_first_selector_after_comment_with_space() {
    // Comment followed by space then selector
    let css = "/* comment */ .foo { color: red; }";
    let expected = ".foo[contenta] { color: red; }";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_scope_first_selector_after_comment_with_newline() {
    // Comment followed by newline then selector (the SCSS @import case)
    let css = "/* comment */\n.container { border-radius: 2px; }\n.container .tabs-group { width: 100%; }";
    let expected = ".container[contenta] { border-radius: 2px; }\n.container[contenta] .tabs-group[contenta] { width: 100%; }";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_scope_first_selector_after_multiline_comment() {
    // Multi-line comment followed by selector
    let css = "/* multi\nline\ncomment */\n.root { padding: 16px; }\n.root .child { color: red; }";
    let expected =
        ".root[contenta] { padding: 16px; }\n.root[contenta] .child[contenta] { color: red; }";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_scope_first_selector_after_multiple_comments() {
    // Multiple comments before first selector
    let css = "/* comment 1 */ /* comment 2 */ .foo { color: red; }";
    let expected = ".foo[contenta] { color: red; }";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_scope_selector_glued_directly_to_preceding_comment() {
    // A comment with NO whitespace before the next selector. Nobody writes
    // this by hand, but it's what PostCSS's AST reprint produces when a Vite
    // consumer runs a `styleUrl` file through `preprocessCSS` (e.g. for
    // Tailwind) before it reaches `shim_css_text`. Bailing out here shipped
    // `.foo` with no content attribute at all - a global rule that clobbers
    // any other component's `.foo`, with no console error.
    assert_css_eq!(
        shim("/* comment */.foo { color: red; }", "contenta"),
        ".foo[contenta] { color: red; }"
    );
}

#[test]
fn test_scope_selector_glued_directly_to_multiple_preceding_comments() {
    assert_css_eq!(
        shim("/* one *//* two */.foo { color: red; }", "contenta"),
        ".foo[contenta] { color: red; }"
    );
}

#[test]
fn test_scope_selector_glued_directly_to_trailing_comment() {
    // Comment glued to the END of a selector, immediately before `{`.
    assert_css_eq!(
        shim(".foo/* comment */{ color: red; }", "contenta"),
        ".foo[contenta]{ color: red; }"
    );
}

#[test]
fn test_scope_selector_with_interior_glued_comment() {
    // Placeholder *inside* the compound selector rather than at either end.
    // These must scope too - an unscoped rule leaks globally either way.
    assert_css_eq!(
        shim(".foo/* c */:hover { color: red; }", "contenta"),
        ".foo[contenta]:hover { color: red; }"
    );
    assert_css_eq!(
        shim(".foo/* c */.bar { color: red; }", "contenta"),
        ".foo.bar[contenta] { color: red; }"
    );
    assert_css_eq!(
        shim("/* a */.foo/* b */.bar/* c */ { color: red; }", "contenta"),
        ".foo.bar[contenta] { color: red; }"
    );
}

#[test]
fn test_comment_only_selector_is_not_scoped() {
    // A lone comment where a selector would go must stay a no-op - scoping it
    // would emit a bare `[contenta]` matching every element in the component.
    assert!(!shim("/* c */ { color: red; }", "contenta").contains("contenta"));
    assert!(!shim("/* a */ /* b */ { color: red; }", "contenta").contains("contenta"));
}

#[test]
fn test_scope_multiple_rules_after_comment_glued_selectors() {
    // Several rules in one stylesheet, each with its comment glued on by
    // PostCSS - all must scope, not just the first.
    let css = "/* first */.foo { width: 1px; }/* second */.bar { height: 2px; }";
    let expected = ".foo[contenta] { width: 1px; }.bar[contenta] { height: 2px; }";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_scope_comment_glued_selectors_in_descendant_chain_and_comma_list() {
    // The comment glues only to the *first* compound selector - every other
    // part still needs its own attribute.
    assert_css_eq!(
        shim("/* c */.container .tabs-group { color: red; }", "contenta"),
        ".container[contenta] .tabs-group[contenta] { color: red; }"
    );
    assert_css_eq!(
        shim("/* c */.a, .b { color: red; }", "contenta"),
        ".a[contenta], .b[contenta] { color: red; }"
    );
}

#[test]
fn test_scope_comment_glued_to_host_and_host_context() {
    assert_css_eq!(
        shim_with_host("/* c */:host { color: red; }", "contenta", "hosta"),
        "[hosta] { color: red; }"
    );
    assert_css_eq!(
        shim_with_host("/* c */:host-context(.dark) { color: red; }", "contenta", "hosta"),
        ".dark[hosta], .dark [hosta] { color: red; }"
    );
    assert_css_eq!(
        shim_with_host(":host/* c */.a { color: red; }", "contenta", "hosta"),
        ".a[hosta] { color: red; }"
    );
}

#[test]
fn test_comment_glued_keyframe_selectors_stay_unscoped() {
    // `%COMMENT0%from` must still be recognised as a keyframe selector after
    // the placeholders are stripped - scoping it would break the animation.
    assert_css_eq!(
        shim("@keyframes k {/* c */from { opacity: 0; }/* d */50% { opacity: 1; } }", "contenta"),
        "@keyframes contenta_k {from { opacity: 0; }50% { opacity: 1; }}"
    );
}

#[test]
fn test_comment_glued_selector_preserves_comment_newlines() {
    // Comments restore as the newlines they contained, so the shimmed output
    // keeps its line count and component sourcemaps don't shift. Stripping
    // placeholders out of a selector must not drop any of them. Their exact
    // position within the selector doesn't matter (they're blank text) - they
    // come back out in front of it.
    assert_eq!(
        shim("/* multi\nline */.foo { color: red; }", "contenta"),
        "\n.foo[contenta] { color: red; }"
    );
    assert_eq!(
        shim(".foo/* multi\nline */{ color: red; }", "contenta"),
        "\n.foo[contenta]{ color: red; }"
    );
    // An interior comment's newline must not land mid-compound-selector, where
    // it would silently become a descendant combinator (`.foo :hover`).
    assert_eq!(
        shim(".foo/* multi\nline */:hover { color: red; }", "contenta"),
        "\n.foo[contenta]:hover { color: red; }"
    );
}

#[test]
fn test_comment_glued_stylesheet_stays_scoped_through_finalize() {
    // End-to-end shape that surfaced this: a whole component stylesheet as
    // PostCSS reprints it, with every documenting comment glued to the rule
    // it documents. Run through the minifying entry point too, since that
    // re-parses the shimmed output.
    let css = "\
:host { position: relative; }\
/* Contributes width but no height. */\
.probe { display: grid; height: 0; }\
:host:has(.widget) { padding-left: 21px; }\
/* This rule positions the widget precisely. */\
.widget { width: 9px; position: absolute; }\
.widget:hover { background-color: red; }\
/* Sticky variant used when scrolling. */\
.container.sticky-header { display: flex; }\
";

    for minify in [false, true] {
        let result = finalize_component_style(
            css,
            true,
            "_ngcontent-%COMP%",
            "_nghost-%COMP%",
            minify,
            None,
            None,
        );
        assert!(!result.contains("%COMMENT"), "placeholder leaked (minify={minify}):\n{result}");
        for selector in [".probe", ".widget", ".container.sticky-header"] {
            assert!(
                result.contains(&format!("{selector}[_ngcontent-%COMP%]")),
                "`{selector}` lost its content attribute (minify={minify}):\n{result}"
            );
        }
    }
}

// ============================================================================
// Regression: comment placeholders must never survive into the shipped CSS
// ============================================================================

/// Inputs that exercise every pass which duplicates, drops or reorders the
/// selector text a comment placeholder can be embedded in.
const PLACEHOLDER_STRESS_CASES: &[&str] = &[
    // `:host-context()` emits its trailing selector text once per permutation,
    // duplicating any placeholder inside it.
    ":host-context(.d) /* c */ .e { color: red; }",
    ":host-context(.d)/* c */ .e { color: red; }",
    ":host-context(.d) .e/* c */ { color: red; }",
    ":host-context(/* c */.d) .e { color: red; }",
    ":host-context(.a, .b) /* c */ .e { color: red; }",
    ":host-context(.a):host-context(.b) /* c */ .e { color: red; }",
    ":where(:host-context(.d)) /* c */ .e { color: red; }",
    "/* pre */:host-context(.d) /* c */ .e { color: red; }",
    ":host-context(.a) /* c */ :host { color: red; }",
    // Passes that discard selector text, dropping placeholders.
    "polyfill-next-selector { content: ':host .a'; }/* c */::content .b { color: red; }",
    "polyfill-rule { content: ':host .a'; color: red; }/* c */.z { color: blue; }",
    "polyfill-unscoped-rule { content: '.a'; color: red; }/* c */.z { color: blue; }",
    ".a ::ng-deep /* c */ .b { color: red; }",
    // Ordinary shapes, glued and unglued.
    "/* c */.foo/* d */.bar/* e */ { color: red; }",
    "@media screen { /* c */.foo { color: red; } }",
    "@keyframes k {/* c */from { opacity: 0; } }",
    "/* c */ { color: red; }",
];

#[test]
fn test_comment_placeholder_never_leaks_into_output() {
    // A literal `%COMMENT<n>%` in shipped CSS is a corrupt selector. Before
    // placeholders carried their comment index, every `:host-context()` case
    // below leaked one: each duplicated placeholder consumed the *next*
    // comment, so the last one ran out and was left in the output verbatim.
    for (css, version) in
        PLACEHOLDER_STRESS_CASES.iter().flat_map(|c| SHIM_VERSIONS.map(|v| (c, v)))
    {
        let result = shim_css_text_for_version(css, "contenta", "hosta", version);
        assert!(!result.contains("%COMMENT"), "placeholder leaked for {css:?}:\n{result}");
    }
}

#[test]
fn test_sourcemap_comment_survives_placeholder_duplication() {
    // Sourcemap comments are the one kind restored verbatim, so a mis-mapped
    // placeholder is directly visible: before the fix the duplicated
    // `:host-context()` placeholder consumed this comment and teleported it
    // into the middle of a selector, leaving `%COMMENT%` at the real position.
    for (css, version) in
        PLACEHOLDER_STRESS_CASES.iter().flat_map(|c| SHIM_VERSIONS.map(|v| (c, v)))
    {
        let with_map = format!("{css}\n/*# sourceMappingURL=x.map */");
        let result = shim_css_text_for_version(&with_map, "contenta", "hosta", version);
        // It must still occupy its own line - the teleport spliced it into the
        // middle of a selector. (`polyfill-unscoped-rule` legitimately appends
        // its rule after this line, so don't require it to be last.)
        assert!(
            result.lines().any(|line| line.trim() == "/*# sourceMappingURL=x.map */"),
            "sourcemap comment moved for {css:?}:\n{result}"
        );
        assert_eq!(
            result.matches("sourceMappingURL").count(),
            1,
            "sourcemap comment duplicated for {css:?}:\n{result}"
        );
    }
}

#[test]
fn test_placeholder_shaped_text_in_source_css_is_left_alone() {
    // Author-written text that merely looks like a placeholder must survive.
    // Every placeholder we generate resolves (`extract_comments` only emits
    // in-range indices and the duplicating passes copy the index with the
    // text), so an index that doesn't resolve is the author's, not ours.
    for css in [
        ".label { content: \"%COMMENT0%\"; }",
        ".label { content: \"%COMMENT99%\"; }",
        "/* c */.label { content: \"%COMMENT7%\"; }",
    ] {
        let result = shim(css, "contenta");
        assert!(result.contains("content: \"%COMMENT"), "declaration text was eaten: {result}");
        assert!(result.contains(".label[contenta]"), "{result}");
    }
}

#[test]
fn test_comment_glued_to_pure_pseudo_function_scopes_inside_it() {
    // `:where()` contributes no specificity, so scoping to `[contenta]:where(.one)`
    // instead of `:where(.one[contenta])` silently changes the cascade. A glued
    // comment must not make the part stop looking like a pure pseudo-function.
    assert_css_eq!(
        shim("/* c */:where(.one) { color: red; }", "contenta"),
        ":where(.one[contenta]) { color: red; }"
    );
    assert_css_eq!(
        shim(":where(.one)/* c */ { color: red; }", "contenta"),
        ":where(.one[contenta]) { color: red; }"
    );
    assert_css_eq!(
        shim("/* c */:is(.a, .b) { color: red; }", "contenta"),
        ":is(.a[contenta], .b[contenta]) { color: red; }"
    );
    assert_css_eq!(
        shim("/* c */:where(.a):is(.b) { color: red; }", "contenta"),
        ":where(.a[contenta]):is(.b[contenta]) { color: red; }"
    );
}

#[test]
fn test_host_context_permutations_share_one_comment() {
    // Every permutation gets a copy of the placeholder; each must restore to
    // the same (blank) comment rather than eating a later one.
    assert_css_eq!(
        shim_with_host(":host-context(.a, .b) /* c */ .e { color: red; }", "contenta", "hosta"),
        ".a[hosta] .e[contenta], .a [hosta] .e[contenta], \
         .b[hosta] .e[contenta], .b [hosta] .e[contenta] { color: red; }"
    );
    assert_css_eq!(
        shim_with_host(":host-context(/* c */.d) .e { color: red; }", "contenta", "hosta"),
        ".d[hosta] .e[contenta], .d [hosta] .e[contenta] { color: red; }"
    );
}

#[test]
fn test_comment_placeholder_indices_are_independent_of_position() {
    // Restoration is by index, so a dropped placeholder earlier in the file
    // must not shift the comments that follow it onto the wrong placeholders.
    let css = "polyfill-next-selector { content: ':host .a'; }/* dropped */::content .b { color: red; }\n\
               /*# sourceMappingURL=x.map */";
    let result = shim_css_text_for_version(css, "contenta", "hosta", V21);
    assert!(result.contains("/*# sourceMappingURL=x.map */"), "{result}");
    assert!(!result.contains("%COMMENT"), "{result}");
}

#[test]
fn test_newline_as_descendant_combinator() {
    // Newline between selectors is a valid CSS descendant combinator
    let css = ".foo\n.bar { color: red; }";
    let expected = ".foo[contenta] .bar[contenta] { color: red; }";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_host_pseudo_with_newline_combinator() {
    // :host with pseudo-selector followed by newline combinator to child
    let css = ":host(:hover)\n.child { color: red; }";
    let expected = "[hosta]:hover .child[contenta] { color: red; }";
    assert_css_eq!(shim_with_host(css, "contenta", "hosta"), expected);
}

// ============================================================================
// Alignment with Angular v22 `shadow_css.ts`. Expected strings are the exact
// output of `@angular/compiler`'s `encapsulateStyle` (22.2.2), not normalized.
// ============================================================================

const NG_CONTENT: &str = "_ngcontent-%COMP%";
const NG_HOST: &str = "_nghost-%COMP%";

fn ng_shim(css: &str) -> String {
    shim_css_text(css, NG_CONTENT, NG_HOST)
}

#[test]
fn test_output_is_trimmed() {
    assert_eq!(ng_shim("  .a { color: red; }  \n\n"), ".a[_ngcontent-%COMP%] { color: red; }");
    assert_eq!(ng_shim("\n\n.a {}\n"), ".a[_ngcontent-%COMP%] {}");
    assert_eq!(ng_shim("   "), "");
    // Angular trims before restoring comments, so newlines kept from a
    // trailing comment survive the trim.
    assert_eq!(ng_shim(".a { } \n/* trailing */\n"), ".a[_ngcontent-%COMP%] { } \n");
    assert_eq!(ng_shim("\n\n/*# sourceMappingURL=x.map */"), "/*# sourceMappingURL=x.map */");
}

#[test]
fn test_whitespace_before_closing_brace_is_kept() {
    // The whitespace between a rule's `}` and its at-rule's `}` was dropped.
    assert_eq!(
        ng_shim("@media screen { .a { color: red; } }"),
        "@media screen { .a[_ngcontent-%COMP%] { color: red; } }"
    );
    assert_eq!(
        ng_shim("@keyframes foo { 0% { opacity: 0 } 100% { opacity: 1 } }"),
        "@keyframes _ngcontent-%COMP%_foo { 0% { opacity: 0 } 100% { opacity: 1 } }"
    );
}

#[test]
fn test_text_before_closing_brace_stays_in_place() {
    // Text with no `{` before a `}` is not a rule. It used to be carried into
    // the next selector (`b c {}`); Angular leaves it unscoped where it was.
    assert_eq!(
        ng_shim("@media screen { .a {} b } c {}"),
        "@media screen { .a[_ngcontent-%COMP%] {} b } c[_ngcontent-%COMP%] {}"
    );
    assert_eq!(ng_shim(".a {} b } c {}"), ".a[_ngcontent-%COMP%] {} b } c[_ngcontent-%COMP%] {}");
    assert_eq!(
        ng_shim("@media screen { .a { color: red; } .b }"),
        "@media screen { .a[_ngcontent-%COMP%] { color: red; } .b }"
    );
}

#[test]
fn test_escaped_quote_does_not_end_string() {
    // An escaped quote used to end the string early, so the rest of the
    // stylesheet was read as one string and left unscoped.
    assert_eq!(
        ng_shim(".a { content: \"\\\"\"; } .b { color: red; }"),
        ".a[_ngcontent-%COMP%] { content: \"\\\"\"; } .b[_ngcontent-%COMP%] { color: red; }"
    );
    assert_eq!(
        ng_shim(".a { content: '\\''; } .b { color: red; }"),
        ".a[_ngcontent-%COMP%] { content: '\\''; } .b[_ngcontent-%COMP%] { color: red; }"
    );
    assert_eq!(
        ng_shim(".a { content: \"\\\\\"; } .b {}"),
        ".a[_ngcontent-%COMP%] { content: \"\\\\\"; } .b[_ngcontent-%COMP%] {}"
    );
    assert_eq!(
        ng_shim(".a[title=\"x\\\"y\"] { color: red; } .b {}"),
        ".a[title=\"x\\\"y\"][_ngcontent-%COMP%] { color: red; } .b[_ngcontent-%COMP%] {}"
    );
    // The `:host-context()` pass has its own string scanner.
    assert_eq!(
        normalize_css(&ng_shim(":host-context(.a) { content: \"\\\"\"; } .b {}")),
        normalize_css(
            ".a[_nghost-%COMP%], .a [_nghost-%COMP%] { content: \"\\\"\"; } \
             .b[_ngcontent-%COMP%] {}"
        )
    );
}

#[test]
fn test_escaped_quote_outside_string_opens_no_string() {
    // Like Angular's `escapeInStrings`/`escapeBlocks`, a backslash outside a
    // string escapes the next character. An escaped quote in a selector used
    // to open a string that the in-string escape handling then never closed,
    // so the rule and every later one were left unscoped. Expected values are
    // @angular/compiler 22.2.2's `encapsulateStyle` output.
    assert_eq!(
        ng_shim(".x\\'y\\'{ color: red; }.b{ color: blue; }"),
        ".x\\'y\\'[_ngcontent-%COMP%]{ color: red; }.b[_ngcontent-%COMP%]{ color: blue; }"
    );
    assert_eq!(
        ng_shim(":host .x\\'y{ color: red; } :host .b{ color: blue; }"),
        "[_nghost-%COMP%]   .x\\'y[_ngcontent-%COMP%]{ color: red; } \
         [_nghost-%COMP%]   .b[_ngcontent-%COMP%]{ color: blue; }"
    );
    assert_eq!(
        ng_shim("@media screen{.x\\'y{ color: red; }} .b{ color: blue; }"),
        "@media screen{.x\\'y[_ngcontent-%COMP%]{ color: red; }} .b[_ngcontent-%COMP%]{ color: blue; }"
    );
    assert_eq!(
        ng_shim("@font-face{ font-family: \\'x; } .b{ color: blue; }"),
        "@font-face{ font-family: \\'x; } .b[_ngcontent-%COMP%]{ color: blue; }"
    );
    assert_eq!(
        ng_shim("@keyframes k{from\\'{ a: b; }} .b{ color: blue; }"),
        "@keyframes _ngcontent-%COMP%_k{from\\'{ a: b; }} .b[_ngcontent-%COMP%]{ color: blue; }"
    );
    assert_eq!(
        ng_shim(".a\\\\{ color: red; } .b{ color: blue; }"),
        ".a\\\\[_ngcontent-%COMP%]{ color: red; } .b[_ngcontent-%COMP%]{ color: blue; }"
    );
    assert_eq!(ng_shim(".a{} .b\\"), ".a[_ngcontent-%COMP%]{} .b\\");
}

#[test]
fn test_tailwind_escaped_quotes_in_class_names() {
    // Tailwind arbitrary values escape their quotes and brackets. Angular's
    // `SafeSelector` turns the `[...]` into a placeholder before the `\_`
    // escape is taken, so `__ph-0__` is never restored; Oxc matches that.
    assert_eq!(
        ng_shim(".font-\\[\\'Inter\\'\\]{ font-family: Inter; } .b{ color: blue; }"),
        ".font-\\__ph-0__[_ngcontent-%COMP%]{ font-family: Inter; } .b[_ngcontent-%COMP%]{ color: blue; }"
    );
    assert_eq!(
        ng_shim(".font-\\[\\\"Inter\\\"\\]{ font-family: Inter; } .b{ color: blue; }"),
        ".font-\\__ph-0__[_ngcontent-%COMP%]{ font-family: Inter; } .b[_ngcontent-%COMP%]{ color: blue; }"
    );
}

#[test]
fn test_escaped_brace_and_at_outside_string() {
    // `\{`, `\}` and `\@` open or close no block and start no at-rule.
    assert_eq!(
        ng_shim(".a\\{b{ color: red; } .c{ color: blue; }"),
        ".a\\{b[_ngcontent-%COMP%]{ color: red; } .c[_ngcontent-%COMP%]{ color: blue; }"
    );
    assert_eq!(
        ng_shim(".a\\}b{ color: red; } .c{ color: blue; }"),
        ".a\\}b[_ngcontent-%COMP%]{ color: red; } .c[_ngcontent-%COMP%]{ color: blue; }"
    );
    assert_eq!(
        ng_shim(".a{ content: \\}; } .c{ color: blue; }"),
        ".a[_ngcontent-%COMP%]{ content: \\}; } .c[_ngcontent-%COMP%]{ color: blue; }"
    );
    assert_eq!(
        ng_shim(".a\\@media{ color: red; } .c{ color: blue; }"),
        ".a\\@media[_ngcontent-%COMP%]{ color: red; } .c[_ngcontent-%COMP%]{ color: blue; }"
    );
    // `_ruleRe` still reads no brace into a selector, so the text up to an
    // escaped one is left unscoped, as Angular leaves it.
    assert_eq!(ng_shim(".a\\{ .b{}"), ".a\\{ .b[_ngcontent-%COMP%]{}");
    assert_eq!(ng_shim(".a\\} .b{}"), ".a\\} .b[_ngcontent-%COMP%]{}");
    assert_eq!(
        ng_shim(".a, .b\\{ .c, .d{ color: red; } .e{}"),
        ".a, .b\\{ .c[_ngcontent-%COMP%], .d[_ngcontent-%COMP%]{ color: red; } .e[_ngcontent-%COMP%]{}"
    );
    assert_eq!(
        ng_shim("@media x{.a\\{ .b{}} .c{}"),
        "@media x{.a\\{ .b[_ngcontent-%COMP%]{}} .c[_ngcontent-%COMP%]{}"
    );
    // An escaped brace ends an at-rule header the same way, so the next rule
    // is scoped on its own.
    assert_eq!(
        ng_shim("@media x\\{ .a{} } .b{}"),
        "@media x\\{ .a[_ngcontent-%COMP%]{} } .b[_ngcontent-%COMP%]{}"
    );
    assert_eq!(ng_shim("@media x\\{ .a{}"), "@media x\\{ .a[_ngcontent-%COMP%]{}");
    // Angular leaves the host marker in that unscoped text too.
    assert_eq!(
        ng_shim(":host .a\\{b{}"),
        "-shadowcsshost-no-combinator .a\\{b[_ngcontent-%COMP%]{}"
    );
}

#[test]
fn test_long_selector_list_scopes_in_linear_time() {
    // Finding whether a comma or combinator sits inside parentheses used to
    // scan to the end of the selector each time, quadratic in its length: a
    // list of 10000 took 3.6s in a debug build, and takes about 0.1s now.
    scaling::assert_linear_time(500, |count| {
        let selector =
            (0..count).map(|i| format!(".a{i} > .b:not(.x, .y)")).collect::<Vec<_>>().join(", ");
        let expected = (0..count)
            .map(|i| format!(".a{i}[_ngcontent-%COMP%]    > .b[_ngcontent-%COMP%]:not(.x, .y)"))
            .collect::<Vec<_>>()
            .join(", ");
        let css = format!("{selector} {{}}");
        let start = Instant::now();
        let scoped = ng_shim(&css);
        let elapsed = start.elapsed();
        assert_eq!(scoped, format!("{expected} {{}}"));
        elapsed
    });
}

#[test]
fn test_host_context_inside_conditional_at_rules() {
    // `:host-context()` was only rewritten at the top level, leaving a
    // literal `[_ngcontent-%COMP%]:host-context(.dark)` inside `@media`.
    // (Angular keeps the three spaces around the descendant combinator; the
    // shim collapses them, see `assert_css_eq!`.)
    assert_css_eq!(
        ng_shim("@media screen { :host-context(.dark) .a { color: red; } }"),
        "@media screen { .dark[_nghost-%COMP%] .a[_ngcontent-%COMP%], \
         .dark [_nghost-%COMP%] .a[_ngcontent-%COMP%] { color: red; } }"
    );
    assert_css_eq!(
        ng_shim("@supports (display: grid) { :host-context(.dark) { color: red; } }"),
        "@supports (display: grid) { .dark[_nghost-%COMP%], .dark [_nghost-%COMP%] { color: red; } }"
    );
    assert_css_eq!(
        ng_shim("@media screen { @supports (x: y) { :host-context(.a, .b) p { color: red; } } }"),
        "@media screen { @supports (x: y) { \
         .a[_nghost-%COMP%] p[_ngcontent-%COMP%], .a [_nghost-%COMP%] p[_ngcontent-%COMP%], \
         .b[_nghost-%COMP%] p[_ngcontent-%COMP%], .b [_nghost-%COMP%] p[_ngcontent-%COMP%] \
         { color: red; } } }"
    );
    assert_css_eq!(
        ng_shim("@media screen { :host-context(.a):host-context(.b) .c {} }"),
        "@media screen { \
         .a.b[_nghost-%COMP%] .c[_ngcontent-%COMP%], .a.b [_nghost-%COMP%] .c[_ngcontent-%COMP%], \
         .a .b[_nghost-%COMP%] .c[_ngcontent-%COMP%], .a .b [_nghost-%COMP%] .c[_ngcontent-%COMP%], \
         .b .a[_nghost-%COMP%] .c[_ngcontent-%COMP%], .b .a [_nghost-%COMP%] .c[_ngcontent-%COMP%] {} }"
    );
    assert_css_eq!(
        ng_shim("@layer base { :host-context([dir=rtl]) .a { margin-left: 0; } }"),
        "@layer base { [dir=rtl][_nghost-%COMP%] .a[_ngcontent-%COMP%], \
         [dir=rtl] [_nghost-%COMP%] .a[_ngcontent-%COMP%] { margin-left: 0; } }"
    );
}

#[test]
fn test_unscoped_at_rule_bodies_are_copied_unchanged() {
    // Only `@media`, `@supports`, `@document`, `@layer`, `@container`,
    // `@scope` and `@starting-style` have their body scoped. A declaration
    // body used to be read as a selector and split off the at-rule
    // (`@property --x {} syntax: ...`).
    for css in [
        "@property --x { syntax: '<length>'; inherits: false; initial-value: 0px; }",
        "@counter-style thumbs { system: cyclic; symbols: \"\u{1F44D}\"; suffix: \" \"; }",
        "@font-feature-values Font One { @styleset { nice-style: 12; } }",
        "@view-transition { navigation: auto; }",
        "@position-try --custom { top: anchor(bottom); }",
        "@font-face { font-family: X; src: url(x.woff); }",
        "@unknown-rule foo { .a { color: red; } }",
        // The header is matched case-sensitively, like Angular.
        "@MEDIA screen { .a { color: red; } }",
    ] {
        assert_eq!(ng_shim(css), css);
    }
    assert_eq!(
        ng_shim("@property --x { initial-value: \"}\"; } .a {}"),
        "@property --x { initial-value: \"}\"; } .a[_ngcontent-%COMP%] {}"
    );
    assert_eq!(
        ng_shim("@font-feature-values Font One { @styleset { nice-style: 12; } } .a {}"),
        "@font-feature-values Font One { @styleset { nice-style: 12; } } .a[_ngcontent-%COMP%] {}"
    );
    // Scoped at-rules still are.
    for (css, expected) in [
        (
            "@container (min-width: 1px) { .a { color: red; } }",
            "@container (min-width: 1px) { .a[_ngcontent-%COMP%] { color: red; } }",
        ),
        (
            "@scope (.card) { img { border: 1px; } }",
            "@scope (.card) { img[_ngcontent-%COMP%] { border: 1px; } }",
        ),
        (
            "@starting-style { .a { opacity: 0; } }",
            "@starting-style { .a[_ngcontent-%COMP%] { opacity: 0; } }",
        ),
        (
            "@document url(http://x) { .a { color: red; } }",
            "@document url(http://x) { .a[_ngcontent-%COMP%] { color: red; } }",
        ),
        (
            "@media screen { @font-face { font-family: X; } .a {} }",
            "@media screen { @font-face { font-family: X; } .a[_ngcontent-%COMP%] {} }",
        ),
    ] {
        assert_eq!(ng_shim(css), expected);
    }
}

#[test]
fn test_at_sign_in_values_does_not_start_an_at_rule() {
    // An unquoted `@` in the last declaration of a rule (`url(a@2x.png)`,
    // common in minified CSS) opened an at-rule header that swallowed the
    // rule's `}` and left every later rule unscoped.
    for (css, expected) in [
        (
            ".a{background:url(a@2x.png)}.b{color:red}.c{color:blue}.d{x:y}",
            ".a[_ngcontent-%COMP%]{background:url(a@2x.png)}.b[_ngcontent-%COMP%]{color:red}.c[_ngcontent-%COMP%]{color:blue}.d[_ngcontent-%COMP%]{x:y}",
        ),
        (
            ".a{background:url(#m@x)}.b{}.c{}",
            ".a[_ngcontent-%COMP%]{background:url(#m@x)}.b[_ngcontent-%COMP%]{}.c[_ngcontent-%COMP%]{}",
        ),
        (
            ".a{b:image-set(url(a@1x.png) 1x, url(a@2x.png) 2x)}.b{c:d}",
            ".a[_ngcontent-%COMP%]{b:image-set(url(a@1x.png) 1x, url(a@2x.png) 2x)}.b[_ngcontent-%COMP%]{c:d}",
        ),
        (
            "@media (min-width: 1px) { .a{background:url(a@2x.png)} .b{c:d} } .c{e:f}",
            "@media (min-width: 1px) { .a[_ngcontent-%COMP%]{background:url(a@2x.png)} .b[_ngcontent-%COMP%]{c:d} } .c[_ngcontent-%COMP%]{e:f}",
        ),
        // An `@` in an at-rule header does not restart the header.
        (
            "@supports (background: url(a@2x.png)) { .a{c:d} } .b{c:d}",
            "@supports (background: url(a@2x.png)) { .a[_ngcontent-%COMP%]{c:d} } .b[_ngcontent-%COMP%]{c:d}",
        ),
        // Nested at-rules inside a rule body are copied unchanged.
        (
            ".a{@media x{color:red}} .b{c:d}",
            ".a[_ngcontent-%COMP%]{@media x{color:red}} .b[_ngcontent-%COMP%]{c:d}",
        ),
    ] {
        assert_eq!(ng_shim(css), expected);
    }
}

#[test]
fn test_legacy_polyfills_follow_angular_version() {
    // Angular v22.0.0-rc.0 removed the polyfill passes.
    let css = "polyfill-next-selector {content: 'x > y'} z {}";
    assert_eq!(
        ng_shim(css),
        "polyfill-next-selector[_ngcontent-%COMP%] {content: 'x > y'} z[_ngcontent-%COMP%] {}"
    );
    assert_css_eq!(
        shim_css_text_for_version(css, NG_CONTENT, NG_HOST, V21),
        "x[_ngcontent-%COMP%] > y[_ngcontent-%COMP%] {}"
    );

    let css = "polyfill-unscoped-rule {content: '#menu > .bar';color: blue;}";
    assert_eq!(
        ng_shim(css),
        "polyfill-unscoped-rule[_ngcontent-%COMP%] {content: '#menu > .bar';color: blue;}"
    );
    // Angular keeps the rule itself too.
    assert_eq!(
        shim_css_text_for_version(css, NG_CONTENT, NG_HOST, V21),
        "polyfill-unscoped-rule[_ngcontent-%COMP%] {content: '#menu > .bar';color: blue;}\n#menu > .bar {;color: blue;}"
    );

    assert_eq!(
        ng_shim("x::content y {}"),
        "x[_ngcontent-%COMP%]::content   y[_ngcontent-%COMP%] {}"
    );
    assert_css_eq!(
        shim_css_text_for_version("x::shadow > y {}", NG_CONTENT, NG_HOST, V21),
        "x[_ngcontent-%COMP%] > y[_ngcontent-%COMP%] {}"
    );

    // v22 prereleases before rc.0 still had them.
    let next_12 = AngularVersion::parse("22.0.0-next.12");
    assert_css_eq!(
        shim_css_text_for_version("x::content y {}", NG_CONTENT, NG_HOST, next_12),
        "x[_ngcontent-%COMP%] y[_ngcontent-%COMP%] {}"
    );
    let rc_0 = AngularVersion::parse("22.0.0-rc.0");
    assert_eq!(
        shim_css_text_for_version("x::content y {}", NG_CONTENT, NG_HOST, rc_0),
        "x[_ngcontent-%COMP%]::content   y[_ngcontent-%COMP%] {}"
    );
}

#[test]
fn test_finalize_component_style_threads_angular_version() {
    let css = "x::content y {}";
    assert_eq!(
        finalize_component_style(css, true, NG_CONTENT, NG_HOST, false, None, None),
        "x[_ngcontent-%COMP%]::content   y[_ngcontent-%COMP%] {}"
    );
    assert_css_eq!(
        finalize_component_style(css, true, NG_CONTENT, NG_HOST, false, None, V21),
        "x[_ngcontent-%COMP%] y[_ngcontent-%COMP%] {}"
    );
}

// ============================================================================
// Selector whitespace, exactly as `@angular/compiler` 22.2.2 (and 22.1.8 where
// the versions differ) emits it. `_applySelectorScope` writes each part as
// `${scopedPart} ${separator} ` and `_scopeSelector` joins the parts around a
// `::ng-deep` with a space, so runs of spaces are part of Angular's output.
// ============================================================================

/// The last release before `ShadowCss` gained its CSS nesting support.
const V22_1: Option<AngularVersion> = Some(AngularVersion::new(22, 1, 8));

fn ng_shim_for(css: &str, version: Option<AngularVersion>) -> String {
    shim_css_text_for_version(css, NG_CONTENT, NG_HOST, version)
}

#[test]
fn test_combinators_keep_angular_spacing() {
    for version in [None, V22_1] {
        assert_eq!(
            ng_shim_for("one two {}", version),
            "one[_ngcontent-%COMP%]   two[_ngcontent-%COMP%] {}"
        );
        assert_eq!(
            ng_shim_for("one > two {}", version),
            "one[_ngcontent-%COMP%]    > two[_ngcontent-%COMP%] {}"
        );
        assert_eq!(
            ng_shim_for("one + two {} one ~ two {}", version),
            "one[_ngcontent-%COMP%]    + two[_ngcontent-%COMP%] {} \
             one[_ngcontent-%COMP%]    ~ two[_ngcontent-%COMP%] {}"
        );
        assert_eq!(
            ng_shim_for("li:nth-child(2n + 1) a {}", version),
            "li[_ngcontent-%COMP%]:nth-child(2n + 1)   a[_ngcontent-%COMP%] {}"
        );
        // A space ending a hex escape is not a combinator.
        assert_eq!(ng_shim_for(".\\fc ber {}", version), ".\\fc ber[_ngcontent-%COMP%] {}");
    }
}

#[test]
fn test_deep_combinators_keep_angular_spacing() {
    assert_eq!(
        ng_shim("x >>> y {} x /deep/ y {} x ::ng-deep y {}"),
        "x[_ngcontent-%COMP%]     y {} x[_ngcontent-%COMP%]     y {} x[_ngcontent-%COMP%]     y {}"
    );
    assert_eq!(ng_shim(":host ::ng-deep .x {}"), "[_nghost-%COMP%]     .x {}");
}

#[test]
fn test_selector_list_keeps_whitespace_around_commas() {
    // `_selectorSplitRe` only takes one space on each side of the comma.
    assert_eq!(ng_shim(".foo,\n.bar {}"), ".foo[_ngcontent-%COMP%], \n.bar[_ngcontent-%COMP%] {}");
    assert_eq!(
        ng_shim(".a , .b,.c {}"),
        ".a[_ngcontent-%COMP%], .b[_ngcontent-%COMP%], .c[_ngcontent-%COMP%] {}"
    );
    // A comma inside a string does not split the list.
    assert_eq!(
        ng_shim("a[title=\"a,b\"], c {}"),
        "a[title=\"a,b\"][_ngcontent-%COMP%], c[_ngcontent-%COMP%] {}"
    );
}

#[test]
fn test_host_context_permutations_in_angular_order() {
    assert_eq!(
        ng_shim(":host-context(.X):host-context(.Y):host-context(.Z) {}"),
        ".X.Y.Z[_nghost-%COMP%], .X.Y.Z   [_nghost-%COMP%], .X.Y   .Z[_nghost-%COMP%], \
         .X.Y   .Z   [_nghost-%COMP%], .X.Z   .Y[_nghost-%COMP%], .X.Z   .Y   [_nghost-%COMP%], \
         .X   .Y.Z[_nghost-%COMP%], .X   .Y.Z   [_nghost-%COMP%], .X   .Y   .Z[_nghost-%COMP%], \
         .X   .Y   .Z   [_nghost-%COMP%], .X   .Z   .Y[_nghost-%COMP%], .X   .Z   .Y   [_nghost-%COMP%], \
         .Y.Z   .X[_nghost-%COMP%], .Y.Z   .X   [_nghost-%COMP%], .Y   .Z   .X[_nghost-%COMP%], \
         .Y   .Z   .X   [_nghost-%COMP%], .Z   .Y   .X[_nghost-%COMP%], .Z   .Y   .X   [_nghost-%COMP%] {}"
    );
    assert_eq!(
        ng_shim(":host-context(.a) .b, .c {}"),
        ".a[_nghost-%COMP%]   .b[_ngcontent-%COMP%], .a   [_nghost-%COMP%]   .b[_ngcontent-%COMP%], \
         .c[_ngcontent-%COMP%] {}"
    );
    assert_eq!(
        ng_shim(":where(:host-context(.a)) {}"),
        ":where(.a[_nghost-%COMP%]), :where(.a   [_nghost-%COMP%]) {}"
    );
}

#[test]
fn test_host_matches_case_insensitively() {
    assert_eq!(
        ng_shim(":HOST(.a) :Host-Context(.b) {}"),
        ".a[_nghost-%COMP%]   .b[_nghost-%COMP%], .b   [_nghost-%COMP%] {}"
    );
    // A selector list inside `:host()` is put back as a literal `:host(...)`.
    assert_eq!(
        ng_shim(":host(.a, .b) .c {}"),
        "[_ngcontent-%COMP%]:host(.a, .b)   .c[_ngcontent-%COMP%] {}"
    );
}

#[test]
fn test_css_nesting_era_selectors() {
    // v22.2 leaves `&` and rules without a block unscoped.
    assert_eq!(
        ng_shim("& .a {} .b & {}"),
        "&   .a[_ngcontent-%COMP%] {} .b[_ngcontent-%COMP%]   & {}"
    );
    assert_eq!(
        ng_shim_for("& .a {} .b & {}", V22_1),
        "&[_ngcontent-%COMP%]   .a[_ngcontent-%COMP%] {} .b[_ngcontent-%COMP%]   &[_ngcontent-%COMP%] {}"
    );
    assert_eq!(ng_shim(".a; .b {}"), ".a; .b[_ngcontent-%COMP%] {}");
    assert_eq!(ng_shim_for(".a; .b {}", V22_1), ".a[_ngcontent-%COMP%]; .b[_ngcontent-%COMP%] {}");
}

#[test]
fn test_css_nesting_era_strips_rule_bodies() {
    // v22.2 strips the host marker and deep combinators from a rule body.
    let css = ".a { content: \":host.foo .bar\"; color: red; }";
    assert_eq!(ng_shim(css), ".a[_ngcontent-%COMP%] { content: \"  .bar\"; color: red; }");
    assert_eq!(
        ng_shim_for(css, V22_1),
        ".a[_ngcontent-%COMP%] { content: \"-shadowcsshost-no-combinator.foo .bar\"; color: red; }"
    );
    let css = ".a ::ng-deep .b { content: \">>> x\"; }";
    assert_eq!(ng_shim(css), ".a[_ngcontent-%COMP%]     .b { content: \"  x\"; }");
    assert_eq!(ng_shim_for(css, V22_1), ".a[_ngcontent-%COMP%]     .b { content: \">>> x\"; }");
    // `22.2.0-next.1` predates the change, `next.2` has it.
    let next_1 = AngularVersion::parse("22.2.0-next.1");
    let next_2 = AngularVersion::parse("22.2.0-next.2");
    assert_eq!(ng_shim_for(css, next_1), ng_shim_for(css, V22_1));
    assert_eq!(ng_shim_for(css, next_2), ng_shim(css));
    // `@font-face` bodies are stripped in every version.
    for version in [None, V22_1] {
        assert_eq!(
            ng_shim_for("@font-face { :host ::ng-deep font-family {} }", version),
            "@font-face {     font-family {} }"
        );
    }
}

#[test]
fn test_newline_combinator_scopes_both_sides() {
    // Oxc deviation: Angular only splits on a space and emits `.foo\n.bar[c]`
    // and `[h]:hover\n.child`, leaving `.foo` and `.child` unscoped. An app
    // built by the Angular CLI has these results, too: its stylesheet bundler
    // prints the selector as `.foo .bar` before the compiler reads it.
    assert_eq!(ng_shim(".foo\n.bar {}"), ".foo[_ngcontent-%COMP%]   .bar[_ngcontent-%COMP%] {}");
    assert_eq!(
        ng_shim(":host:hover\n.child {}"),
        "[_nghost-%COMP%]:hover   .child[_ngcontent-%COMP%] {}"
    );
}

#[test]
fn test_newline_does_not_split_host_markers_angular_scopes_together() {
    // A later `:host` is folded into the first `:host(...)` match as a bare
    // marker, which Angular only turns into the host attribute while it is in
    // the same part. A marker inside `:where()` alone would get the content
    // attribute in front. So the newline split is skipped there, matching
    // @angular/compiler 22.2.2 exactly.
    assert_eq!(ng_shim(":host(.h)\n:host {}"), ".h[_nghost-%COMP%]\n[_nghost-%COMP%] {}");
    assert_eq!(
        ng_shim(":host(.a)\n:not(:host) {}"),
        ".a[_nghost-%COMP%]\n:not([_nghost-%COMP%]) {}"
    );
    assert_eq!(
        ng_shim(":host(.h)\n:where(:host) {}"),
        ".h[_nghost-%COMP%]\n:where([_nghost-%COMP%]) {}"
    );
    assert_eq!(
        ng_shim(".x, :where(:host)\t:host-context(.k) {}"),
        ".x[_ngcontent-%COMP%], :where([_nghost-%COMP%])\t.k[_nghost-%COMP%], .k   [_nghost-%COMP%] {}"
    );
    // Other parts of the same selector still split on a newline, as if it
    // were a space (`.p .q :host(.h)` leaves `.p` and `.q` unscoped too).
    assert_eq!(
        ng_shim(".p\n.q :host(.h)\n:host {}"),
        ".p   .q   .h[_nghost-%COMP%]\n[_nghost-%COMP%] {}"
    );
}

// ============================================================================
// CSS Nesting Tests (from nesting_spec.ts)
// ============================================================================

#[test]
fn test_nesting_shim_simple_nested_selector() {
    let css = "
      .parent {
        color: blue;
        background: red;

        .child {
          color: red;
          background: blue;
        }
      }
    ";
    let expected = "
      .parent[contenta] {
        color: blue;
        background: red;

        .child[contenta] {
          color: red;
          background: blue;
        }
      }
    ";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_nesting_shim_nested_selector_with_ampersand() {
    let css = "
      .parent {
        color: blue;
        background: red;

        & .child {
          color: red;
          background: blue;
        }
      }
    ";
    let expected = "
      .parent[contenta] {
        color: blue;
        background: red;

        & .child[contenta] {
          color: red;
          background: blue;
        }
      }
    ";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_nesting_shim_selector_with_modifier_applying_to_ampersand() {
    let css = "
      .parent {
        color: blue;

        &.modifier {
          color: red;
        }
      }
    ";
    let expected = "
      .parent[contenta] {
        color: blue;

        &.modifier[contenta] {
          color: red;
        }
      }
    ";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_nesting_shim_selector_with_multiple_ampersands() {
    let css = "
      .parent {
        color: blue;

        & ~ & {
          color: red;
        }
      }
    ";
    let expected = "
      .parent[contenta] {
        color: blue;

        & ~ & {
          color: red;
        }
      }
    ";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_nesting_shim_nested_selector_with_multiple_child_selectors() {
    let css = "
      .parent {
        color: blue;
        background: red;

        .child {
          color: red;
          background: blue;
        }

        .other-child {
          color: green;
          background: yellow;
        }
      }
    ";
    let expected = "
      .parent[contenta] {
        color: blue;
        background: red;

        .child[contenta] {
          color: red;
          background: blue;
        }

        .other-child[contenta] {
          color: green;
          background: yellow;
        }
      }
    ";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_nesting_shim_nested_selector_followed_by_declarations() {
    let css = "
      .parent {
        color: blue;

        .child {
          color: red;
          background: blue;
        }

        background: red;

        .other-child {
          color: green;
          background: yellow;
        }

        font-family: sans-serif;
      }
    ";
    let expected = "
      .parent[contenta] {
        color: blue;

        .child[contenta] {
          color: red;
          background: blue;
        }

        background: red;

        .other-child[contenta] {
          color: green;
          background: yellow;
        }

        font-family: sans-serif;
      }
    ";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_nesting_shim_nested_selector_with_comma_separated_child_selectors() {
    let css = "
      .parent {
        color: blue;
        background: red;

        .child, .other-child {
          color: red;
          background: blue;
        }
      }
    ";
    let expected = "
      .parent[contenta] {
        color: blue;
        background: red;

        .child[contenta], .other-child[contenta] {
          color: red;
          background: blue;
        }
      }
    ";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_nesting_shim_nested_selector_targeting_a_direct_descendant() {
    let css = "
      .parent {
        color: blue;
        background: red;

        > .child {
          color: red;
          background: blue;
        }
      }
    ";
    let expected = "
      .parent[contenta] {
        color: blue;
        background: red;

        > .child[contenta] {
          color: red;
          background: blue;
        }
      }
    ";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_nesting_shim_multiple_levels_of_nested_selectors() {
    let css = "
      .parent {
        color: blue;
        background: red;

        > .child {
          color: red;
          background: blue;

          > .grand-child {
            color: green;
            background: orange;

            .great-grand-child {
              color: orange;
              background: green;
            }
          }
        }
      }
    ";
    let expected = "
      .parent[contenta] {
        color: blue;
        background: red;

        > .child[contenta] {
          color: red;
          background: blue;

          > .grand-child[contenta] {
            color: green;
            background: orange;

            .great-grand-child[contenta] {
              color: orange;
              background: green;
            }
          }
        }
      }
    ";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_nesting_shim_selectors_nested_in_host() {
    let css = "
      :host(.foo) {
        color: blue;
        background: red;

        .child {
          color: red;
          background: blue;
        }
      }
    ";
    let expected = "
      .foo[a-host] {
        color: blue;
        background: red;

        .child[contenta] {
          color: red;
          background: blue;
        }
      }
    ";
    assert_css_eq!(shim_with_host(css, "contenta", "a-host"), expected);
}

#[test]
fn test_nesting_shim_selectors_nested_in_host_context() {
    let css = "
      :host-context(.foo) {
        color: blue;
        background: red;

        .child {
          color: red;
          background: blue;
        }
      }
    ";
    let expected = "
      .foo[a-host], .foo [a-host] {
        color: blue;
        background: red;

        .child[contenta] {
          color: red;
          background: blue;
        }
      }
    ";
    assert_css_eq!(shim_with_host(css, "contenta", "a-host"), expected);
}

#[test]
fn test_nesting_shim_a_selector_with_a_nested_media_query() {
    let css = "
      .parent {
        color: red;

        @media (width >= 1024px) {
          color: blue;
        }
      }
    ";
    let expected = "
      .parent[contenta] {
        color: red;

        @media (width >= 1024px) {
          color: blue;
        }
      }
    ";
    assert_css_eq!(shim(css, "contenta"), expected);
}

#[test]
fn test_nesting_shim_a_selector_with_a_nested_media_query_and_an_ampersand() {
    let css = "
      .parent {
        color: red;

        @media (width >= 1024px) {
          &.modifier {
            color: blue;
          }
        }
      }
    ";
    let expected = "
      .parent[contenta] {
        color: red;

        @media (width >= 1024px) {
          &.modifier[contenta] {
            color: blue;
          }
        }
      }
    ";
    assert_css_eq!(shim(css, "contenta"), expected);
}

// ============================================================================
// Unclosed comments and quotes at the end of the stylesheet. Unless a test
// says otherwise, expected strings are the exact output of `@angular/compiler`'s
// `encapsulateStyle` (21.2.27, 22.1.8, 22.2.0-next.2, 22.2.1, 22.3.2 and 22.3.3
// all agree).
// ============================================================================

#[test]
fn test_unclosed_comment_stays_as_text() {
    let cases = [
        // A multibyte last character used to panic.
        ("/*é", "/*é"),
        ("/*中", "/*中"),
        ("a{ b: c }/*😀", "a[_ngcontent-%COMP%]{ b: c }/*😀"),
        // The text used to be dropped like a comment.
        ("/*abc", "/*abc"),
        ("a{}/*b", "a[_ngcontent-%COMP%]{}/*b"),
        ("/*", "/*"),
        ("/**", "/**"),
        ("/*/", "/*/"),
        // And the rules after it are scoped.
        (".a{ color: red }/*x{", ".a[_ngcontent-%COMP%]{ color: red }/*x[_ngcontent-%COMP%]{"),
        ("x/*y{}", "x/*y[_ngcontent-%COMP%]{}"),
        (".a /*y{}", ".a[_ngcontent-%COMP%]   /*y[_ngcontent-%COMP%]{}"),
        // Unchanged: an unclosed sourcemap-like comment.
        ("/* # sourceMappingURL=x", "/* # sourceMappingURL=x"),
        ("/*# sourceMappingURL=x", "/*# sourceMappingURL=x"),
    ];
    for version in SHIM_VERSIONS {
        for (css, expected) in cases {
            assert_eq!(
                shim_css_text_for_version(css, NG_CONTENT, NG_HOST, version),
                expected,
                "{css:?} at {version:?}"
            );
        }
    }
    // Before 21.2.6 a closed comment leaves a newline (checked with 21.2.0).
    for (version, expected) in [
        (None, "a[_ngcontent-%COMP%]{}  b[_ngcontent-%COMP%]{} /*"),
        (V21, "a[_ngcontent-%COMP%]{} \n b[_ngcontent-%COMP%]{} /*"),
    ] {
        assert_eq!(
            shim_css_text_for_version("a{} /*a*/ b{} /*", NG_CONTENT, NG_HOST, version),
            expected,
            "{version:?}"
        );
    }
}

#[test]
fn test_unclosed_comment_text_names_no_keyframes() {
    // The text of an unclosed comment is CSS, but `@keyframes` there starts
    // no rule, so a global `pulse` keeps its name. A local keyframes is
    // still scoped in an animation after the `/*`.
    let cases = [
        (
            ".live { animation: pulse 1s; } /* TODO: use @keyframes pulse",
            ".live[_ngcontent-%COMP%] { animation: pulse 1s; } /* TODO: use @keyframes pulse",
        ),
        (
            "@keyframes p {} a{animation: p 1s} /* b{animation: p 2s}",
            "@keyframes _ngcontent-%COMP%_p {} a[_ngcontent-%COMP%]{animation: _ngcontent-%COMP%_p 1s} /*[_ngcontent-%COMP%]   b[_ngcontent-%COMP%]{animation: _ngcontent-%COMP%_p 2s}",
        ), // A `/*` in a string opens no comment: the keyframes after it is local.
        (
            ".l::before{content:\"/*\"} @keyframes pulse{to{opacity:0}} .i{animation:pulse 1s}",
            ".l[_ngcontent-%COMP%]::before{content:\"/*\"} @keyframes _ngcontent-%COMP%_pulse{to{opacity:0}} .i[_ngcontent-%COMP%]{animation:_ngcontent-%COMP%_pulse 1s}",
        ),
    ];
    for version in SHIM_VERSIONS {
        for (css, expected) in cases {
            assert_eq!(
                shim_css_text_for_version(css, NG_CONTENT, NG_HOST, version),
                expected,
                "{css:?} at {version:?}"
            );
        }
    }
}

#[test]
fn test_unclosed_quote_at_end_does_not_panic() {
    let cases = [
        ("a{animation-name: '}", "a[_ngcontent-%COMP%]{animation-name: '}"),
        ("polyfill-rule {content: \"x", "polyfill-rule[_ngcontent-%COMP%] {content: \"x"),
        (
            "polyfill-next-selector {content: \"z",
            "polyfill-next-selector[_ngcontent-%COMP%] {content: \"z",
        ),
    ];
    for version in SHIM_VERSIONS {
        for (css, expected) in cases {
            assert_eq!(
                shim_css_text_for_version(css, NG_CONTENT, NG_HOST, version),
                expected,
                "{css:?} at {version:?}"
            );
        }
    }
    // An unclosed `@keyframes` name quote. Angular 21.2.27 and 22.1.8 give the
    // first, 22.2.0-next.2 and later the second.
    let css = "a{} @keyframes \"é";
    assert_eq!(
        shim_css_text_for_version(css, NG_CONTENT, NG_HOST, V21),
        "a[_ngcontent-%COMP%]{} @keyframes \"é"
    );
    assert_eq!(
        shim_css_text_for_version(css, NG_CONTENT, NG_HOST, None),
        "a[_ngcontent-%COMP%]{} @keyframes _ngcontent-%COMP%_\"é"
    );
    // Angular 21.2.27 gives `x[_ngcontent-%COMP%]{}`.
    assert_css_eq!(
        shim_css_text_for_version(
            "polyfill-next-selector {é content: 'x'} y {}",
            NG_CONTENT,
            NG_HOST,
            V21
        ),
        "x[_ngcontent-%COMP%]{}"
    );
}

// ============================================================================
// Keyframes detection. Expected strings are the exact output of
// `@angular/compiler`'s `encapsulateStyle` at 21.2.27, 22.1.8, 22.2.0-next.1,
// 22.2.0-next.2, 22.2.1, 22.3.2, 22.3.3 and 22.4.0-next.0, which all agree
// unless a test says otherwise.
// ============================================================================

/// The versions the keyframes tests run at (`None` is the latest).
const KEYFRAMES_VERSIONS: [&str; 7] =
    ["latest", "22.3.2", "22.2.1", "22.2.0-next.2", "22.2.0-next.1", "22.1.8", "21.2.27"];

fn ng_shim_at(css: &str, version: &str) -> String {
    let version = if version == "latest" { None } else { AngularVersion::parse(version) };
    shim_css_text_for_version(css, NG_CONTENT, NG_HOST, version)
}

#[test]
fn test_keyframes_name_in_a_comment_is_not_collected() {
    // The `@keyframes` is in an unclosed comment, which Angular reads as text
    // that is no rule: a global `pulse` must keep its name.
    let css = ".live { animation: pulse 1s; } /* TODO: use @keyframes pulse";
    for version in KEYFRAMES_VERSIONS {
        assert_eq!(
            ng_shim_at(css, version),
            ".live[_ngcontent-%COMP%] { animation: pulse 1s; } /* TODO: use @keyframes pulse",
            "{version}"
        );
    }
}

#[test]
fn test_keyframes_that_start_no_rule_selector_are_not_collected() {
    let cases = [
        // In an `@media` body: `processRules` only reads top-level rules.
        (
            "@media (min-width: 1px) { @keyframes pulse {} .a { animation: pulse 1s; } }",
            "@media (min-width: 1px) { @keyframes pulse {} .a[_ngcontent-%COMP%] { animation: pulse 1s; } }",
        ),
        // In a string of a selector, or of a declaration.
        (
            "a[title=\"@keyframes pulse\"] { animation: pulse 1s; }",
            "a[title=\"@keyframes pulse\"][_ngcontent-%COMP%] { animation: pulse 1s; }",
        ),
        (
            ".a { content: \"@keyframes pulse\"; animation: pulse 1s; }",
            ".a[_ngcontent-%COMP%] { content: \"@keyframes pulse\"; animation: pulse 1s; }",
        ),
        // In a rule body.
        (
            ".a { @keyframes pulse {} animation: pulse 1s; }",
            ".a[_ngcontent-%COMP%] { @keyframes pulse {} animation: pulse 1s; }",
        ),
        // In an unclosed sourcemap-like comment, where a line break ends `.+`.
        (
            "@keyframes /*# sourceMappingURL=x /*\nanimation: pulse 1s;",
            "@keyframes /*# sourceMappingURL=x /*\nanimation: pulse 1s;",
        ),
    ];
    for version in KEYFRAMES_VERSIONS {
        for (css, expected) in cases {
            assert_eq!(ng_shim_at(css, version), expected, "{css:?} at {version}");
        }
    }
}

#[test]
fn test_keyframes_after_other_selector_text_are_not_collected() {
    // Angular gives
    // `.live[_ngcontent-%COMP%] { animation: pulse 1s; } x[_ngcontent-%COMP%]   @keyframes[_ngcontent-%COMP%]   pulse[_ngcontent-%COMP%] {}`.
    // Known difference: Oxc reads an `@` after other selector text at the top
    // level as an at-rule, so it keeps `x @keyframes pulse {}` unscoped. The
    // keyframes name is left alone, as in Angular.
    let css = ".live { animation: pulse 1s; } x @keyframes pulse {}";
    for version in KEYFRAMES_VERSIONS {
        assert_eq!(
            ng_shim_at(css, version),
            ".live[_ngcontent-%COMP%] { animation: pulse 1s; } x @keyframes pulse {}",
            "{version}"
        );
    }
}

#[test]
fn test_keyframes_rules_are_still_scoped() {
    let cases = [
        (
            "@keyframes pulse { from { opacity: 0 } } .live { animation: pulse 1s; }",
            "@keyframes _ngcontent-%COMP%_pulse { from { opacity: 0 } } .live[_ngcontent-%COMP%] { animation: _ngcontent-%COMP%_pulse 1s; }",
        ),
        (
            "@-webkit-keyframes pulse { from { opacity: 0 } } .live { -webkit-animation: pulse 1s; animation-name: pulse; }",
            "@-webkit-keyframes _ngcontent-%COMP%_pulse { from { opacity: 0 } } .live[_ngcontent-%COMP%] { -webkit-animation: _ngcontent-%COMP%_pulse 1s; animation-name: _ngcontent-%COMP%_pulse; }",
        ),
        // Quoted names, a name with a space, and a name `[A-Za-z_]` does not start.
        (
            "@keyframes \"pulse\" {} @keyframes 'a b' {} .a { animation-name: \"pulse\", 'a b', pulse; }",
            "@keyframes \"_ngcontent-%COMP%_pulse\" {} @keyframes '_ngcontent-%COMP%_a b' {} .a[_ngcontent-%COMP%] { animation-name: \"_ngcontent-%COMP%_pulse\", '_ngcontent-%COMP%_a b', _ngcontent-%COMP%_pulse; }",
        ),
        (
            "@keyframes 'a b' {} .a { animation: 'a b' 1s, x; }",
            "@keyframes '_ngcontent-%COMP%_a b' {} .a[_ngcontent-%COMP%] { animation: '_ngcontent-%COMP%_a b' 1s, x; }",
        ),
        (
            "@keyframes 1abc {} .a{animation-name:1abc}",
            "@keyframes _ngcontent-%COMP%_1abc {} .a[_ngcontent-%COMP%]{animation-name:_ngcontent-%COMP%_1abc}",
        ),
        // A comment before the name stays in it.
        (
            "@keyframes /*c*/ pulse {} .a { animation: pulse; }",
            "@keyframes _ngcontent-%COMP%_ pulse {} .a[_ngcontent-%COMP%] { animation: pulse; }",
        ),
        // A rule with no block.
        (
            ".a{} @keyframes pulse; .b{animation: pulse 1s}",
            ".a[_ngcontent-%COMP%]{} @keyframes _ngcontent-%COMP%_pulse; .b[_ngcontent-%COMP%]{animation: _ngcontent-%COMP%_pulse 1s}",
        ),
    ];
    for version in KEYFRAMES_VERSIONS {
        for (css, expected) in cases {
            assert_eq!(ng_shim_at(css, version), expected, "{css:?} at {version}");
        }
    }
}

#[test]
fn test_keyframes_text_after_the_last_rule_from_v22_2() {
    // Only from v22.2.0-next.2 is the text after the last rule a rule.
    let css = ".a { animation: pulse 1s; } @keyframes pulse";
    for version in ["latest", "22.3.2", "22.2.1", "22.2.0-next.2"] {
        assert_eq!(
            ng_shim_at(css, version),
            ".a[_ngcontent-%COMP%] { animation: _ngcontent-%COMP%_pulse 1s; } @keyframes _ngcontent-%COMP%_pulse",
            "{version}"
        );
    }
    for version in ["22.2.0-next.1", "22.1.8", "21.2.27"] {
        assert_eq!(
            ng_shim_at(css, version),
            ".a[_ngcontent-%COMP%] { animation: pulse 1s; } @keyframes pulse",
            "{version}"
        );
    }
}

#[test]
fn test_animation_declarations_follow_each_version() {
    // Before v22.0.0-rc.0 the commas before an `animation` value are dropped.
    let css = "@keyframes pulse {} .a{animation: ,,pulse 1s}";
    for version in ["latest", "22.2.1", "22.2.0-next.2", "22.1.8"] {
        assert_eq!(
            ng_shim_at(css, version),
            "@keyframes _ngcontent-%COMP%_pulse {} .a[_ngcontent-%COMP%]{animation: ,,_ngcontent-%COMP%_pulse 1s}",
            "{version}"
        );
    }
    assert_eq!(
        ng_shim_at(css, "21.2.27"),
        "@keyframes _ngcontent-%COMP%_pulse {} .a[_ngcontent-%COMP%]{animation: _ngcontent-%COMP%_pulse 1s}"
    );
    // A declaration after a `{` is scoped from v22.1.4 and v22.2.0-next.4.
    let css = "a{animation: pulse} @media x { b{animation: pulse} } @keyframes pulse {}";
    for version in ["latest", "22.3.2", "22.2.1", "22.1.8"] {
        assert_eq!(
            ng_shim_at(css, version),
            "a[_ngcontent-%COMP%]{animation: _ngcontent-%COMP%_pulse} @media x { b[_ngcontent-%COMP%]{animation: _ngcontent-%COMP%_pulse} } @keyframes _ngcontent-%COMP%_pulse {}",
            "{version}"
        );
    }
    for version in ["22.2.0-next.2", "22.2.0-next.1", "21.2.27"] {
        assert_eq!(
            ng_shim_at(css, version),
            "a[_ngcontent-%COMP%]{animation: _ngcontent-%COMP%_pulse} @media x { b[_ngcontent-%COMP%]{animation: pulse} } @keyframes _ngcontent-%COMP%_pulse {}",
            "{version}"
        );
    }
    // A quoted name in a value that runs past an unclosed brace.
    assert_eq!(
        ng_shim_at("@keyframes k{animation:{@keyframes \"k\" {from{}}", "latest"),
        "@keyframes _ngcontent-%COMP%_k{animation:{@keyframes \"_ngcontent-%COMP%_k\" {from{}}"
    );
}

#[test]
fn test_keyframes_names_compare_hidden_string_characters() {
    // `escapeInStrings` hides the `,` and `:` inside strings in both passes, so
    // a quoted animation name only matches a keyframes name that hid the same
    // characters: `"a,b"` is not the unquoted `a,b`.
    let cases = [
        (
            ".x{animation:\"a,b\" 1s}@keyframes a,b {}",
            ".x[_ngcontent-%COMP%]{animation:\"a,b\" 1s}@keyframes _ngcontent-%COMP%_a,b {}",
        ),
        (
            "@keyframes a:b {} .x { animation-name: \"a:b\"; }",
            "@keyframes _ngcontent-%COMP%_a:b {} .x[_ngcontent-%COMP%] { animation-name: \"a:b\"; }",
        ),
        (
            "@keyframes \"a:b\" {} .x{animation-name:a:b}",
            "@keyframes \"_ngcontent-%COMP%_a:b\" {} .x[_ngcontent-%COMP%]{animation-name:a:b}",
        ),
        // Both quoted, or the same string inside both names: they match.
        (
            "@keyframes \"a,b\" {} .x { animation-name: \"a,b\"; }",
            "@keyframes \"_ngcontent-%COMP%_a,b\" {} .x[_ngcontent-%COMP%] { animation-name: \"_ngcontent-%COMP%_a,b\"; }",
        ),
        (
            "@keyframes \"a,b\" {} .x { animation: \"a,b\" 1s; }",
            "@keyframes \"_ngcontent-%COMP%_a,b\" {} .x[_ngcontent-%COMP%] { animation: \"_ngcontent-%COMP%_a,b\" 1s; }",
        ),
        (
            "@keyframes a\"x,y\"b {} .x{animation-name: a\"x,y\"b}",
            "@keyframes _ngcontent-%COMP%_a\"x,y\"b {} .x[_ngcontent-%COMP%]{animation-name: _ngcontent-%COMP%_a\"x,y\"b}",
        ),
    ];
    for (css, expected) in cases {
        for version in KEYFRAMES_VERSIONS {
            assert_eq!(ng_shim_at(css, version), expected, "{version}: {css}");
        }
    }
}

#[test]
fn test_keyframes_text_in_strings_names_nothing() {
    // `@keyframes` in a string starts no rule, so a global `pulse` keeps its
    // name; a quoted keyframes name is scoped in the shorthand too.
    let cases = [
        (
            ".demo::before{content:\"Try @keyframes pulse here\"}.live{animation:pulse 1s}",
            ".demo[_ngcontent-%COMP%]::before{content:\"Try @keyframes pulse here\"}.live[_ngcontent-%COMP%]{animation:pulse 1s}",
        ),
        (
            ".demo::before{content:\"/* Try @keyframes pulse here\"}.live{animation:pulse 1s}",
            ".demo[_ngcontent-%COMP%]::before{content:\"/* Try @keyframes pulse here\"}.live[_ngcontent-%COMP%]{animation:pulse 1s}",
        ),
        (
            "@keyframes \"pulse\"{to{opacity:0}}.live{animation:1s \"pulse\"}",
            "@keyframes \"_ngcontent-%COMP%_pulse\"{to{opacity:0}}.live[_ngcontent-%COMP%]{animation:1s \"_ngcontent-%COMP%_pulse\"}",
        ),
        (
            "@keyframes \"pulse/*\"{to{opacity:0}}.live{animation:1s \"pulse/*\"}",
            "@keyframes \"_ngcontent-%COMP%_pulse/*\"{to{opacity:0}}.live[_ngcontent-%COMP%]{animation:1s \"_ngcontent-%COMP%_pulse/*\"}",
        ),
    ];
    for version in SHIM_VERSIONS {
        for (css, expected) in cases {
            assert_eq!(
                shim_css_text_for_version(css, NG_CONTENT, NG_HOST, version),
                expected,
                "{css:?} at {version:?}"
            );
        }
    }
}
