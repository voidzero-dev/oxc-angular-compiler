//! CSS custom property namespacing (Angular v22.1.0-next.5+).
//!
//! Angular rewrites CSS variable names to carry a `%NS%` placeholder, which the
//! renderer replaces with the app's `CSS_VAR_NAMESPACE` (empty by default).
//! A `--global--` prefix opts out: the prefix is dropped and the name is left
//! as is.
//!
//! Ported from `namespaceCssVariable` in Angular's `compiler/src/util.ts` and
//! `namespaceCssVariables` in `compiler/src/shadow_css.ts`.

use std::borrow::Cow;

use crate::component::AngularVersion;

/// The placeholder Angular's renderer replaces with the CSS variable namespace.
pub const CSS_VAR_NAMESPACE_PLACEHOLDER: &str = "%NS%";

const GLOBAL_PREFIX: &str = "--global--";

/// Namespaces the name a `[style.x]` binding (template or host) binds.
///
/// A CSS variable is namespaced from v22.1.0-next.5 (`angular_version`
/// `None` = latest), as in Angular's binding parser and
/// `parseHostStyleProperties`; any other name is returned as is.
pub fn namespace_style_binding_name(
    name: &str,
    angular_version: Option<AngularVersion>,
) -> Cow<'_, str> {
    if name.starts_with("--") && angular_version.is_none_or(|v| v.namespaces_css_variables()) {
        Cow::Owned(namespace_css_variable(name))
    } else {
        Cow::Borrowed(name)
    }
}

/// Namespaces one CSS variable name that starts with `--`.
///
/// `--foo` becomes `--%NS%foo`; `--global--foo` becomes `--foo`.
fn namespace_css_variable(var_name: &str) -> String {
    if let Some(rest) = var_name.strip_prefix(GLOBAL_PREFIX) {
        format!("--{rest}")
    } else {
        let rest = var_name.strip_prefix("--").unwrap_or(var_name);
        format!("--{CSS_VAR_NAMESPACE_PLACEHOLDER}{rest}")
    }
}

/// Namespaces the CSS variables of a stylesheet.
///
/// Matches Angular's `_cssVariableRe`:
/// `/(var\(\s*|@property\s+)?(--(?:[a-zA-Z0-9_-]|[^\x00-\x7F])+)(\s*:)?/g`.
/// A name is rewritten only after `var(` or `@property`, or before a `:`,
/// which keeps `.foo--bar`, `[data---x]` and `"--x"` as they are.
///
/// The `:` check is only an approximation, and this port keeps its misses:
/// like Angular, it also rewrites a BEM class before a pseudo-class
/// (`.foo--bar:hover` to `.foo--%NS%bar:hover`) and a name in a media
/// feature (`@media (--x: 1)`).
///
/// `angular_version` (`None` = latest) picks the regex: nothing is namespaced
/// before v22.1.0-next.5, and the `@property\s+` branch exists only from
/// v22.1.6 / v22.2.0-next.6 (`angular/angular@9b80d4ce9e`).
pub fn namespace_css_variables(css: &str, angular_version: Option<AngularVersion>) -> Cow<'_, str> {
    if !css.contains("--") || angular_version.is_some_and(|v| !v.namespaces_css_variables()) {
        return Cow::Borrowed(css);
    }
    let property_rules = angular_version.is_none_or(|v| v.namespaces_property_rule_names());
    let mut out = String::with_capacity(css.len() + 16);
    let mut copied = 0;
    let mut i = 0;
    // A match starts with one of these: `--`, `var(` or `@property`.
    while let Some(text) = memchr::memchr3(b'-', b'v', b'@', &css.as_bytes()[i..]) {
        i += text;
        let Some(m) = match_at(css, i, property_rules) else {
            i += 1;
            continue;
        };
        if m.has_prefix || m.colon_end.is_some() {
            out.push_str(&css[copied..m.name_start]);
            out.push_str(&namespace_css_variable(&css[m.name_start..m.name_end]));
            copied = m.name_end;
        }
        // The match consumes the trailing `\s*:` too; an empty match cannot happen.
        i = m.colon_end.unwrap_or(m.name_end);
    }
    if copied == 0 {
        return Cow::Borrowed(css);
    }
    out.push_str(&css[copied..]);
    Cow::Owned(out)
}

struct VarMatch {
    has_prefix: bool,
    name_start: usize,
    name_end: usize,
    colon_end: Option<usize>,
}

/// Tries the regex at `start`: the optional prefix first, then without it.
fn match_at(css: &str, start: usize, property_rules: bool) -> Option<VarMatch> {
    match_prefix(css, start, property_rules)
        .and_then(|after_prefix| match_name(css, after_prefix, true))
        .or_else(|| match_name(css, start, false))
}

/// Matches `var\(\s*` or (with `property_rules`) `@property\s+` and returns
/// the end offset.
fn match_prefix(css: &str, start: usize, property_rules: bool) -> Option<usize> {
    let rest = &css[start..];
    if let Some(after) = rest.strip_prefix("var(") {
        Some(start + 4 + leading_whitespace_len(after))
    } else if let Some(after) = rest.strip_prefix("@property").filter(|_| property_rules) {
        let ws = leading_whitespace_len(after);
        (ws > 0).then_some(start + "@property".len() + ws)
    } else {
        None
    }
}

fn match_name(css: &str, start: usize, has_prefix: bool) -> Option<VarMatch> {
    let rest = css[start..].strip_prefix("--")?;
    let ident_len: usize = rest.chars().take_while(|&c| is_ident_char(c)).map(char::len_utf8).sum();
    if ident_len == 0 {
        return None;
    }
    let name_end = start + 2 + ident_len;
    let after = &css[name_end..];
    let ws = leading_whitespace_len(after);
    let colon_end = after[ws..].starts_with(':').then_some(name_end + ws + 1);
    Some(VarMatch { has_prefix, name_start: start, name_end, colon_end })
}

fn is_ident_char(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_' || c == '-' || !c.is_ascii()
}

/// Length in bytes of the JavaScript `\s*` run at the start of `s`.
fn leading_whitespace_len(s: &str) -> usize {
    s.chars().take_while(|&c| is_js_whitespace(c)).map(char::len_utf8).sum()
}

/// JavaScript's `\s`: Unicode `White_Space` without U+0085 (NEL), plus U+FEFF.
fn is_js_whitespace(c: char) -> bool {
    (c.is_whitespace() && c != '\u{85}') || c == '\u{FEFF}'
}

#[cfg(test)]
mod tests {
    use super::{namespace_css_variable, namespace_css_variables};
    use crate::component::AngularVersion;

    fn ns(css: &str) -> String {
        namespace_css_variables(css, None).into_owned()
    }

    fn ns_at(css: &str, version: &str) -> String {
        namespace_css_variables(css, AngularVersion::parse(version)).into_owned()
    }

    #[test]
    fn property_rule_names_need_22_1_6_or_22_2_next_6() {
        let css = "@property --x { inherits: false; } a { b: var(--x); }";
        let without = "@property --x { inherits: false; } a { b: var(--%NS%x); }";
        let with = "@property --%NS%x { inherits: false; } a { b: var(--%NS%x); }";
        for (version, expected) in [
            ("22.0.6", css),
            ("22.1.0-next.4", css),
            ("22.1.0-next.5", without),
            ("22.1.5", without),
            ("22.2.0-next.5", without),
            ("22.1.6", with),
            ("22.2.0-next.6", with),
            ("22.2.0", with),
            ("22.3.0", with),
        ] {
            assert_eq!(ns_at(css, version), expected, "{version}");
        }
    }

    #[test]
    fn namespaces_one_name() {
        assert_eq!(namespace_css_variable("--foo"), "--%NS%foo");
        assert_eq!(namespace_css_variable("--global--foo"), "--foo");
        // Only a double hyphen opts out (Angular plans to reject `--global-x` in v23).
        assert_eq!(namespace_css_variable("--global-foo"), "--%NS%global-foo");
    }

    // The cases below follow `shadow_css_spec.ts` (`namespaceCssVariables`).

    #[test]
    fn namespaces_declarations_and_usages() {
        assert_eq!(
            ns(":host { --my-color: red; color: var(--my-color, blue); }"),
            ":host { --%NS%my-color: red; color: var(--%NS%my-color, blue); }"
        );
    }

    #[test]
    fn global_prefix_opts_out() {
        assert_eq!(
            ns("div { --global--x: 1px; width: var(--global--x); }"),
            "div { --x: 1px; width: var(--x); }"
        );
    }

    #[test]
    fn leaves_lookalikes_alone() {
        for css in [
            ".foo--bar { color: red; }",
            "/* --foo */",
            "p { content: \"--foo\"; }",
            "[data---bar] {}",
            "[data-status=foo--bar] {}",
            "a { b: -- c; }",
            "@custom-media --bar (max-width: 30em);",
            "@custom-media --global--bar (max-width: 30em);",
        ] {
            assert_eq!(ns(css), css);
        }
        // NEL is not `\s` in JavaScript, so `var(` does not reach the name.
        assert_eq!(ns("a { b: var(\u{85}--x) }"), "a { b: var(\u{85}--x) }");
    }

    /// Upstream quirks of the `\s*:` check, kept for parity with ngtsc.
    #[test]
    fn rewrites_names_before_any_colon() {
        assert_eq!(ns(".foo--bar:hover { color: red; }"), ".foo--%NS%bar:hover { color: red; }");
        assert_eq!(ns("@media (--x: 1) {}"), "@media (--%NS%x: 1) {}");
    }

    #[test]
    fn handles_whitespace_property_and_unicode() {
        assert_eq!(ns("a { --x : 1; b: var( --x ) }"), "a { --%NS%x : 1; b: var( --%NS%x ) }");
        assert_eq!(
            ns("p {\n  color: var(\n    --bgc\n  );\n  --bgc\n  : red;\n}"),
            "p {\n  color: var(\n    --%NS%bgc\n  );\n  --%NS%bgc\n  : red;\n}"
        );
        assert_eq!(
            ns("@property --myColor { syntax: '<color>'; }"),
            "@property --%NS%myColor { syntax: '<color>'; }"
        );
        assert_eq!(
            ns("a { --🅰️ngular: red; color: var(--🅰️ngular); }"),
            "a { --%NS%🅰️ngular: red; color: var(--%NS%🅰️ngular); }"
        );
        // A nested fallback is matched by its own `var(`.
        assert_eq!(ns("a { b: var(--x, var(--y)) }"), "a { b: var(--%NS%x, var(--%NS%y)) }");
        // A declaration name in a comment ends in `:`, so it is rewritten too (as in Angular).
        assert_eq!(ns("/* --foo: x */"), "/* --%NS%foo: x */");
    }
}
