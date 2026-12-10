use lightningcss::stylesheet::{MinifyOptions, ParserOptions, PrinterOptions, StyleSheet};

use crate::component::AngularVersion;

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
pub fn finalize_component_style(
    style: &str,
    encapsulate: bool,
    content_attr: &str,
    host_attr: &str,
    minify: bool,
    angular_version: Option<AngularVersion>,
) -> String {
    let style = if angular_version.is_none_or(|v| v.namespaces_css_variables()) {
        super::namespace_css_variables(style)
    } else {
        std::borrow::Cow::Borrowed(style)
    };
    let style = if encapsulate {
        super::shim_css_text_for_version(&style, content_attr, host_attr, angular_version)
    } else {
        style.into_owned()
    };

    if !minify || style.trim().is_empty() {
        return style;
    }

    minify_component_style(&style).unwrap_or(style)
}

/// Minify a final component CSS string while preserving Angular's `%COMP%` placeholder.
pub fn minify_component_style(style: &str) -> Option<String> {
    // A placeholder already in the CSS would be restored as `%COMP%` / `%NS%`.
    if style.contains(MINIFY_PLACEHOLDER) || style.contains(NS_MINIFY_PLACEHOLDER) {
        return None;
    }
    let css = style
        .replace(COMPONENT_PLACEHOLDER, MINIFY_PLACEHOLDER)
        .replace(super::CSS_VAR_NAMESPACE_PLACEHOLDER, NS_MINIFY_PLACEHOLDER);
    let mut stylesheet = StyleSheet::parse(&css, ParserOptions::default()).ok()?;
    stylesheet.minify(MinifyOptions::default()).ok()?;

    let code =
        stylesheet.to_css(PrinterOptions { minify: true, ..PrinterOptions::default() }).ok()?.code;

    Some(
        code.replace(MINIFY_PLACEHOLDER, COMPONENT_PLACEHOLDER)
            .replace(NS_MINIFY_PLACEHOLDER, super::CSS_VAR_NAMESPACE_PLACEHOLDER),
    )
}

#[cfg(test)]
mod tests {
    use super::{finalize_component_style, minify_component_style};
    use crate::component::AngularVersion;

    #[test]
    fn minifies_css_with_component_placeholders() {
        let minified = minify_component_style(
            "[_ngcontent-%COMP%] {\n  color: red;\n  background: transparent;\n}\n",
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
            finalize_component_style(css, false, "c", "h", false, None),
            ".a { --%NS%x: 1px; width: var(--%NS%x); --y: 0; }"
        );
        assert_eq!(
            finalize_component_style(css, true, "_ngcontent-%COMP%", "_nghost-%COMP%", false, None),
            ".a[_ngcontent-%COMP%] { --%NS%x: 1px; width: var(--%NS%x); --y: 0; }"
        );
        // Before v22.1.0-next.5 the names stay as written.
        for version in ["22.0.5", "22.1.0-next.4"] {
            assert_eq!(
                finalize_component_style(
                    css,
                    false,
                    "c",
                    "h",
                    false,
                    AngularVersion::parse(version)
                ),
                css
            );
        }
        assert_eq!(
            finalize_component_style(
                css,
                false,
                "c",
                "h",
                false,
                AngularVersion::parse("22.1.0-next.5")
            ),
            ".a { --%NS%x: 1px; width: var(--%NS%x); --y: 0; }"
        );
    }

    #[test]
    fn minify_skips_css_that_contains_a_placeholder() {
        assert_eq!(minify_component_style(".a { content: \"OXCANGULARCSSNS\"; }"), None);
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
            ),
            ".a[_ngcontent-%COMP%]{--%NS%x:1px;width:var(--%NS%x)}@property --%NS%x{syntax:\"<length>\";inherits:false;initial-value:0}"
        );
    }
}
