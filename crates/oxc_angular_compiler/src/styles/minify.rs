use lightningcss::stylesheet::{MinifyOptions, ParserOptions, PrinterOptions, StyleSheet};

use super::replace::replace_all;
use crate::component::AngularVersion;
use crate::parser::{depth_limit_reached, depth_limits};

/// The oldest browser versions to support, as `major << 16 | minor << 8 | patch`.
pub use lightningcss::targets::Browsers as StyleBrowsers;
/// The syntax to lower always, or never, whatever the browsers support.
pub use lightningcss::targets::Features as StyleFeatures;
/// What minified styles are lowered for.
pub use lightningcss::targets::Targets as StyleTargets;

const COMPONENT_PLACEHOLDER: &str = "%COMP%";
const MINIFY_PLACEHOLDER: &str = "OXCANGULARCOMPONENT";
/// `--%NS%x` is not a valid custom property name, so lightningcss would drop it.
const NS_MINIFY_PLACEHOLDER: &str = "OXCANGULARCSSNS";

/// Namespace CSS variables, apply Angular style encapsulation and optionally
/// minify the final CSS.
///
/// `angular_version` selects which Angular release's `ShadowCss` to match
/// (`None` = latest). Like Angular's `compileComponentFromMetadata`, CSS
/// variables are namespaced before encapsulation, in every encapsulation mode.
///
/// The minifier lowers syntax `targets` do not support. Without browsers in them it uses the latest
/// one, also where the CSS has the older equivalent (`max-width: 1px` becomes `width<=1px`).
pub fn finalize_component_style(
    style: &str,
    encapsulate: bool,
    content_attr: &str,
    host_attr: &str,
    minify: bool,
    targets: Option<StyleTargets>,
    angular_version: Option<AngularVersion>,
) -> String {
    let style = super::namespace_css_variables(style, angular_version);
    let style = if encapsulate {
        super::shim_css_text_for_version(&style, content_attr, host_attr, angular_version)
    } else {
        style.into_owned()
    };

    if !minify || style.trim().is_empty() {
        return style;
    }

    minify_component_style(&style, targets).unwrap_or(style)
}

/// The nesting depth up to which CSS is minified. lightningcss counts the indentation of the blocks
/// it prints in a `u8`, two per block, which overflows at 128.
const MAX_MINIFIED_DEPTH: usize = 120;

/// How deep the blocks, parentheses and brackets of `css` nest. Those in comments and strings
/// count too.
fn nesting_depth(css: &str) -> usize {
    let mut depth = 0_usize;
    let mut deepest = 0;
    for byte in css.bytes() {
        match byte {
            b'{' | b'(' | b'[' => {
                depth += 1;
                deepest = deepest.max(depth);
            }
            b'}' | b')' | b']' => depth = depth.saturating_sub(1),
            _ => {}
        }
    }
    deepest
}

/// Minify a final component CSS string while preserving Angular's `%COMP%` placeholder.
///
/// A rule at the top level that lightningcss refuses stays as written, and the others are minified:
/// browsers skip what they do not know, and may know what lightningcss does not.
///
/// `None` when it nests deeper than [`MAX_MINIFIED_DEPTH`] or the limit of [`depth_limits`]: the
/// parser recurses into each level.
pub fn minify_component_style(style: &str, targets: Option<StyleTargets>) -> Option<String> {
    // A placeholder already in the CSS would be restored as `%COMP%` / `%NS%`.
    if style.contains(MINIFY_PLACEHOLDER) || style.contains(NS_MINIFY_PLACEHOLDER) {
        return None;
    }
    let depth = nesting_depth(style);
    if depth > depth_limits().css {
        depth_limit_reached();
        return None;
    }
    if depth > MAX_MINIFIED_DEPTH {
        return None;
    }
    let css = replace_all(style, COMPONENT_PLACEHOLDER, MINIFY_PLACEHOLDER);
    let css = replace_all(&css, super::CSS_VAR_NAMESPACE_PLACEHOLDER, NS_MINIFY_PLACEHOLDER);
    let targets = targets.unwrap_or_default();
    let code = minify_css(&css, targets).unwrap_or_else(|| {
        let mut code = String::with_capacity(css.len());
        minify_rules(&css, 0, &rule_ends(&css), targets, &mut code);
        code
    });

    let code = replace_all(&code, MINIFY_PLACEHOLDER, COMPONENT_PLACEHOLDER);
    Some(replace_all(&code, NS_MINIFY_PLACEHOLDER, super::CSS_VAR_NAMESPACE_PLACEHOLDER))
}

/// `css` minified. `None` when lightningcss refuses it.
fn minify_css(css: &str, targets: StyleTargets) -> Option<String> {
    let mut stylesheet = StyleSheet::parse(css, ParserOptions::default()).ok()?;
    stylesheet.minify(MinifyOptions { targets, ..MinifyOptions::default() }).ok()?;
    let options = PrinterOptions { minify: true, targets, ..PrinterOptions::default() };
    Some(stylesheet.to_css(options).ok()?.code)
}

/// Adds the rules of `css` from `start` to `code`, which end at `ends` and which lightningcss
/// refuses together. Halved until the refused ones are alone: mostly it is one of many.
fn minify_rules(css: &str, start: usize, ends: &[usize], targets: StyleTargets, code: &mut String) {
    let &[.., end] = ends else { return };
    if ends.len() == 1 {
        return code.push_str(css[start..end].trim());
    }
    let (first, second) = ends.split_at(ends.len() / 2);
    for (start, ends) in [(start, first), (first[first.len() - 1], second)] {
        match minify_css(&css[start..ends[ends.len() - 1]], targets) {
            Some(minified) => code.push_str(&minified),
            None => minify_rules(css, start, ends, targets, code),
        }
    }
}

/// Where the rules at the top level of `css` end, as browsers read them. The last end is that of
/// `css`.
fn rule_ends(css: &str) -> Vec<usize> {
    let bytes = css.as_bytes();
    let mut ends = Vec::new();
    // The brackets that close the open ones. Others are text there.
    let mut closing = Vec::new();
    // The first byte of the rule. Only one that starts with `@` can end with a `;`.
    let mut first = None;
    let mut at = 0;
    while let Some(&byte) = bytes.get(at) {
        let start = at;
        at = token_end(css, at);
        if byte.is_ascii_whitespace() || bytes[start..at].starts_with(b"/*") {
            continue;
        }
        let first_byte = *first.get_or_insert(byte);
        let mut is_end = false;
        match byte {
            b'{' => closing.push(b'}'),
            b'(' => closing.push(b')'),
            b'[' => closing.push(b']'),
            b';' => is_end = closing.is_empty() && first_byte == b'@',
            _ if closing.last() == Some(&byte) => {
                closing.pop();
                is_end = byte == b'}' && closing.is_empty();
            }
            _ => {}
        }
        if is_end {
            ends.push(at);
            first = None;
        }
    }
    if ends.last() != Some(&css.len()) {
        ends.push(css.len());
    }
    ends
}

/// The end of the token of `css` that starts at `at`. Only those that can have brackets, quotes or
/// a `;` in them are read as a whole.
fn token_end(css: &str, at: usize) -> usize {
    let bytes = css.as_bytes();
    let is_name = |byte: u8| byte.is_ascii_alphanumeric() || matches!(byte, b'-' | b'_' | 0x80..);
    match bytes[at] {
        b'\\' => (at + 2).min(bytes.len()),
        b'/' if bytes.get(at + 1) == Some(&b'*') => {
            css[at + 2..].find("*/").map_or(bytes.len(), |end| at + 2 + end + 2)
        }
        quote @ (b'"' | b'\'') => {
            // A line end breaks a string off, and is not part of it.
            let end = find_unescaped(bytes, at + 1, |byte| {
                byte == quote || matches!(byte, b'\n' | b'\r' | 0x0c)
            });
            if bytes.get(end) == Some(&quote) { end + 1 } else { end }
        }
        byte if is_name(byte) || matches!(byte, b'@' | b'#') => {
            let end = find_unescaped(bytes, at + 1, |byte| !is_name(byte));
            if !bytes[at..end].eq_ignore_ascii_case(b"url") || bytes.get(end) != Some(&b'(') {
                return end;
            }
            match bytes[end + 1..].trim_ascii_start().first() {
                // A function
                Some(b'"' | b'\'') => end,
                _ => (find_unescaped(bytes, end + 1, |byte| byte == b')') + 1).min(bytes.len()),
            }
        }
        _ => at + 1,
    }
}

/// Where the first byte from `at` is that `is_wanted` and has no backslash before it, or the end.
fn find_unescaped(bytes: &[u8], mut at: usize, is_wanted: impl Fn(u8) -> bool) -> usize {
    while let Some(&byte) = bytes.get(at) {
        at += match byte {
            // One line end
            b'\\' if bytes[at + 1..].starts_with(b"\r\n") => 3,
            b'\\' => 2,
            _ if is_wanted(byte) => return at,
            _ => 1,
        };
    }
    bytes.len()
}

#[cfg(test)]
mod tests {
    use super::{
        StyleBrowsers, StyleFeatures, StyleTargets, finalize_component_style,
        minify_component_style, rule_ends,
    };
    use crate::parser::{DepthLimits, with_depth_limits};

    fn safari(major: u32) -> Option<StyleTargets> {
        Some(StyleBrowsers { safari: Some(major << 16), ..StyleBrowsers::default() }.into())
    }

    #[test]
    fn minifies_css_with_component_placeholders() {
        let minified = minify_component_style(
            "[_ngcontent-%COMP%] {\n  color: red;\n  background: transparent;\n}\n",
            None,
        )
        .expect("style should minify");

        assert_eq!(minified, "[_ngcontent-%COMP%]{color:red;background:0 0}");
    }

    #[test]
    fn finalizes_emulated_styles_before_minifying() {
        let finalized = finalize_component_style(
            ":host {\n  display: block;\n}\n.button {\n  color: red;\n}\n",
            true,
            "_ngcontent-%COMP%",
            "_nghost-%COMP%",
            true,
            None,
            None,
        );

        assert_eq!(
            finalized,
            "[_nghost-%COMP%]{display:block}.button[_ngcontent-%COMP%]{color:red}"
        );
    }

    #[test]
    fn namespaces_css_variables_in_every_encapsulation_mode() {
        let css = ".a { --x: 1px; width: var(--x); --global--y: 0; }";
        assert_eq!(
            finalize_component_style(css, false, "c", "h", false, None, None),
            ".a { --%NS%x: 1px; width: var(--%NS%x); --y: 0; }"
        );
        assert_eq!(
            finalize_component_style(
                css,
                true,
                "_ngcontent-%COMP%",
                "_nghost-%COMP%",
                false,
                None,
                None
            ),
            ".a[_ngcontent-%COMP%] { --%NS%x: 1px; width: var(--%NS%x); --y: 0; }"
        );
    }

    /// What Vite's minifier gives for the same CSS with `cssTarget: 'safari15'`, scoped.
    #[test]
    fn minifies_for_the_targets() {
        let css = "@media (max-width: 600px) { .a { top:0;right:0;bottom:0;left:0; color: rgba(0,0,0,.5) } } .b { height: 100vh; height: 100dvh } .c{ .d{color:red} }";
        let minify = |targets| {
            finalize_component_style(
                css,
                true,
                "_ngcontent-%COMP%",
                "_nghost-%COMP%",
                true,
                targets,
                None,
            )
        };
        assert_eq!(
            minify(safari(15)),
            "@media (max-width:600px){.a[_ngcontent-%COMP%]{color:#00000080;inset:0}}.b[_ngcontent-%COMP%]{height:100vh;height:100dvh}.c[_ngcontent-%COMP%] .d[_ngcontent-%COMP%]{color:red}"
        );
        assert_eq!(
            minify(safari(26)),
            "@media (width<=600px){.a[_ngcontent-%COMP%]{color:#00000080;inset:0}}.b[_ngcontent-%COMP%]{height:100dvh}.c[_ngcontent-%COMP%]{& .d[_ngcontent-%COMP%]{color:red}}"
        );
    }

    /// `css.lightningcss.include` and `exclude` of Vite.
    #[test]
    fn lowers_the_features_that_are_named_and_not_the_excluded_ones() {
        let css = ".a { color: light-dark(red, #0000ff80); inset: 0 } @media (width <= 1px) { .b { top: 0 } }";
        let minify = |targets: Option<StyleTargets>, include, exclude| {
            let targets = StyleTargets { include, exclude, ..targets.unwrap_or_default() };
            minify_component_style(css, Some(targets)).unwrap()
        };
        let (none, light_dark) = (StyleFeatures::empty(), StyleFeatures::LightDark);
        assert_eq!(
            minify(safari(14), none, none),
            ".a{color:var(--lightningcss-light,red)var(--lightningcss-dark,#0000ff80);top:0;bottom:0;left:0;right:0}@media (max-width:1px){.b{top:0}}"
        );
        assert_eq!(
            minify(safari(14), none, light_dark),
            ".a{color:light-dark(red,#0000ff80);top:0;bottom:0;left:0;right:0}@media (max-width:1px){.b{top:0}}"
        );
        assert_eq!(
            minify(None, StyleFeatures::MediaRangeSyntax, none),
            ".a{color:light-dark(red,#0000ff80);inset:0}@media (max-width:1px){.b{top:0}}"
        );
    }

    /// What lightningcss refuses may be new syntax, which some browsers know.
    #[test]
    fn a_refused_rule_stays_as_written_and_the_others_are_minified() {
        let minify =
            |css: &str| finalize_component_style(css, true, "c", "h", true, safari(14), None);
        let a = ".a[c]{color:red;top:0;bottom:0;left:0;right:0}";
        for (refused, written) in [
            // Without a selector after the encapsulation
            ("::ng-deep {\n  color: blue;\n}", "{\n  color: blue;\n}"),
            (".b { color: var(#123456, blue); }", ".b[c] { color: var(#123456, blue); }"),
            (
                ".b { inset: 0; color: var(#1, \"}\"); }",
                ".b[c] { inset: 0; color: var(#1, \"}\"); }",
            ),
            ("@media print { .b { color: var(#1) } }", "@media print { .b[c] { color: var(#1) } }"),
        ] {
            let (rule, last) = (".a { inset: 0; color: red; }", ".z { color: #ff0000; }\n");
            assert_eq!(minify(&format!("{rule}\n{refused}")), format!("{a}{written}"));
            assert_eq!(
                minify(&format!("{rule}\n{refused}\n{last}")),
                format!("{a}{written}.z[c]{{color:red}}")
            );
            assert_eq!(minify(refused), written);
            // Each alone, also when there are many.
            let all = format!("{refused}\n{}{refused}\n", format!("{rule}\n").repeat(5));
            let minified = minify(&all);
            assert!(minified.starts_with(written) && minified.ends_with(written), "{minified}");
            assert!(
                minified.contains(a) && !minified.contains("inset: 0; color: red"),
                "{minified}"
            );
        }
    }

    #[test]
    fn rules_end_where_browsers_end_them() {
        for rules in [
            &["a{}", " b { c { } }", "\n"][..],
            &["@import 'a;b';", "@layer a, b;", "@media x { a{} }", "a{}"],
            // Only a rule with an `@` can end with a `;`, and a `}` more is text.
            &["a;b{}", "} c{}", "/* ; } */ @x;", "@y"],
            &["a[b='}']{c:'\\'}'}", "a{b:\"}\\\r\n}\"}", "a{b:'\n}", "' c{}"],
            &["a:not({;}){}", "a[{]}]{}", "a{b:(})}", "a{b:]}", "c{}"],
            &["a{b:url(}/*'{)}", "a{b:URL( \"}\" )}", "a{b:url(\\)})}", "a{b:curl(/*)*/)}", "c{}"],
            &["\\{a{}", "a{b:\\}}", ".é\\é{}", ".\\é{}", "a{/*}*/}", "a{/*}"],
        ] {
            let css = rules.concat();
            let mut start = 0;
            let mut found = Vec::new();
            for end in rule_ends(&css) {
                found.push(&css[start..end]);
                start = end;
            }
            assert_eq!(found, rules);
        }
    }

    #[test]
    fn minify_does_not_recurse_past_the_depth_limits() {
        let nested = |depth: usize| {
            ".a{".to_string() + &"& .a{".repeat(depth - 1) + "color:red" + &"}".repeat(depth)
        };
        let limits = DepthLimits { css: 8, ..DepthLimits::MAX };
        assert_eq!(
            with_depth_limits(limits, || minify_component_style(&nested(8), None)).ok().unwrap(),
            Some(nested(8))
        );
        for css in [nested(9), format!("a{{width:{}1px{}}}", "calc(".repeat(8), ")".repeat(8))] {
            assert!(with_depth_limits(limits, || minify_component_style(&css, None)).is_err());
        }
        assert_eq!(minify_component_style(&nested(120), None), Some(nested(120)));
        // Without a limit these abort the process.
        for depth in [121, 128, 1000, 100_000] {
            assert_eq!(minify_component_style(&nested(depth), None), None);
        }
    }

    #[test]
    fn minify_skips_css_that_contains_a_placeholder() {
        assert_eq!(minify_component_style(".a { content: \"OXCANGULARCSSNS\"; }", None), None);
    }

    #[test]
    fn minify_keeps_namespaced_css_variables() {
        assert_eq!(
            finalize_component_style(
                ".a { --x: 1px; width: var(--x); }\n@property --x { syntax: '<length>'; inherits: false; initial-value: 0px; }",
                true,
                "_ngcontent-%COMP%",
                "_nghost-%COMP%",
                true,
                None,
                None,
            ),
            ".a[_ngcontent-%COMP%]{--%NS%x:1px;width:var(--%NS%x)}@property --%NS%x{syntax:\"<length>\";inherits:false;initial-value:0}"
        );
    }
}
