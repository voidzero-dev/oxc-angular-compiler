use lightningcss::stylesheet::{MinifyOptions, ParserOptions, PrinterOptions, StyleSheet};
use lightningcss::targets::Targets;

use crate::component::AngularVersion;

/// The oldest browser versions to support, as `major << 16 | minor << 8 | patch`.
pub type StyleTargets = lightningcss::targets::Browsers;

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
/// The minifier lowers syntax `targets` do not support. Without targets it uses the latest one,
/// also where the CSS has the older equivalent (`max-width: 1px` becomes `width<=1px`).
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

/// Minify a final component CSS string while preserving Angular's `%COMP%` placeholder.
pub fn minify_component_style(style: &str, targets: Option<StyleTargets>) -> Option<String> {
    // A placeholder already in the CSS would be restored as `%COMP%` / `%NS%`.
    if style.contains(MINIFY_PLACEHOLDER) || style.contains(NS_MINIFY_PLACEHOLDER) {
        return None;
    }
    let css = style
        .replace(COMPONENT_PLACEHOLDER, MINIFY_PLACEHOLDER)
        .replace(super::CSS_VAR_NAMESPACE_PLACEHOLDER, NS_MINIFY_PLACEHOLDER);
    let mut stylesheet = StyleSheet::parse(&css, ParserOptions::default()).ok()?;
    let targets = Targets::from(targets);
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
    use super::{StyleTargets, finalize_component_style, minify_component_style};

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
            minify(Some(StyleTargets { safari: Some(15 << 16), ..StyleTargets::default() })),
            "@media (max-width:600px){.a[_ngcontent-%COMP%]{color:#00000080;inset:0}}.b[_ngcontent-%COMP%]{height:100vh;height:100dvh}.c[_ngcontent-%COMP%] .d[_ngcontent-%COMP%]{color:red}"
        );
        assert_eq!(
            minify(Some(StyleTargets { safari: Some(26 << 16), ..StyleTargets::default() })),
            "@media (width<=600px){.a[_ngcontent-%COMP%]{color:#00000080;inset:0}}.b[_ngcontent-%COMP%]{height:100dvh}.c[_ngcontent-%COMP%]{& .d[_ngcontent-%COMP%]{color:red}}"
        );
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
