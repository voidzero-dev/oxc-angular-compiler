use lightningcss::stylesheet::{MinifyOptions, ParserOptions, PrinterOptions, StyleSheet};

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
/// `None` when it cannot be parsed, or nests deeper than [`MAX_MINIFIED_DEPTH`] or the limit of
/// [`depth_limits`]: the parser recurses into each level.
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
    let css = style
        .replace(COMPONENT_PLACEHOLDER, MINIFY_PLACEHOLDER)
        .replace(super::CSS_VAR_NAMESPACE_PLACEHOLDER, NS_MINIFY_PLACEHOLDER);
    let targets = targets.unwrap_or_default();
    let mut stylesheet = StyleSheet::parse(&css, ParserOptions::default()).ok()?;
    stylesheet.minify(MinifyOptions { targets, ..MinifyOptions::default() }).ok()?;

    let code = stylesheet
        .to_css(PrinterOptions { minify: true, targets, ..PrinterOptions::default() })
        .ok()?
        .code;

    Some(
        code.replace(MINIFY_PLACEHOLDER, COMPONENT_PLACEHOLDER)
            .replace(NS_MINIFY_PLACEHOLDER, super::CSS_VAR_NAMESPACE_PLACEHOLDER),
    )
}

#[cfg(test)]
mod tests {
    use super::{
        StyleBrowsers, StyleFeatures, StyleTargets, finalize_component_style,
        minify_component_style,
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
