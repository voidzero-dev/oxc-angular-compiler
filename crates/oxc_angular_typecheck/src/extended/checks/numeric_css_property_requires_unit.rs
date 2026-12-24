//! Ensures that numeric CSS properties that require units have a unit suffix.
//! For example, `[style.width]="10"` should be `[style.width.px]="10"` or
//! `[style.width]="'10px'"`.

use std::borrow::Cow;

use oxc_angular_compiler::ast::expression::{
    AngularExpression, BindingType, LiteralValue, UnaryOperator,
};
use oxc_angular_compiler::output::emitter::format_number_like_js;

use crate::extended::api::{TemplateContext, VisitedNode};

/// CSS properties that take a length, sorted.
const CSS_LENGTH_PROPERTIES: [&str; 120] = [
    "background-position",
    "background-position-x",
    "background-position-y",
    "background-size",
    "block-size",
    "border-block-end-width",
    "border-block-start-width",
    "border-block-width",
    "border-bottom-left-radius",
    "border-bottom-right-radius",
    "border-bottom-width",
    "border-end-end-radius",
    "border-end-start-radius",
    "border-inline-end-width",
    "border-inline-start-width",
    "border-inline-width",
    "border-left-width",
    "border-radius",
    "border-right-width",
    "border-spacing",
    "border-start-end-radius",
    "border-start-start-radius",
    "border-top-left-radius",
    "border-top-right-radius",
    "border-top-width",
    "border-width",
    "bottom",
    "column-gap",
    "column-rule-width",
    "column-width",
    "flex-basis",
    "font-size",
    "gap",
    "grid-auto-columns",
    "grid-auto-rows",
    "grid-gap",
    "grid-template-columns",
    "grid-template-rows",
    "height",
    "inline-size",
    "inset",
    "inset-block-end",
    "inset-block-start",
    "inset-inline-end",
    "inset-inline-start",
    "left",
    "letter-spacing",
    "margin",
    "margin-block",
    "margin-block-end",
    "margin-block-start",
    "margin-bottom",
    "margin-inline",
    "margin-inline-end",
    "margin-inline-start",
    "margin-left",
    "margin-right",
    "margin-top",
    "max-block-size",
    "max-height",
    "max-inline-size",
    "max-width",
    "min-block-size",
    "min-height",
    "min-inline-size",
    "min-width",
    "object-position",
    "offset-anchor",
    "offset-distance",
    "offset-position",
    "outline-offset",
    "outline-width",
    "padding",
    "padding-block",
    "padding-block-end",
    "padding-block-start",
    "padding-bottom",
    "padding-inline",
    "padding-inline-end",
    "padding-inline-start",
    "padding-left",
    "padding-right",
    "padding-top",
    "perspective",
    "perspective-origin",
    "right",
    "row-gap",
    "scroll-margin",
    "scroll-margin-block",
    "scroll-margin-block-end",
    "scroll-margin-block-start",
    "scroll-margin-bottom",
    "scroll-margin-inline",
    "scroll-margin-inline-end",
    "scroll-margin-inline-start",
    "scroll-margin-left",
    "scroll-margin-right",
    "scroll-margin-top",
    "scroll-padding",
    "scroll-padding-block",
    "scroll-padding-block-end",
    "scroll-padding-block-start",
    "scroll-padding-bottom",
    "scroll-padding-inline",
    "scroll-padding-inline-end",
    "scroll-padding-inline-start",
    "scroll-padding-left",
    "scroll-padding-right",
    "scroll-padding-top",
    "shape-margin",
    "text-decoration-thickness",
    "text-indent",
    "text-underline-offset",
    "top",
    "transform-origin",
    "translate",
    "vertical-align",
    "view-timeline-inset",
    "width",
    "word-spacing",
];

pub fn visit_node(ctx: &mut TemplateContext<'_, '_, '_>, node: VisitedNode<'_, '_>) {
    let VisitedNode::BoundAttribute(attribute) = node else { return };
    let node = attribute.node;
    // Only check style property bindings.
    // Skip if the property already has a unit (e.g., [style.width.px]).
    if node.binding_type != BindingType::Style
        || node.unit.as_ref().is_some_and(|unit| !unit.is_empty())
    {
        return;
    }
    // Check if this is a CSS length property that requires units.
    if CSS_LENGTH_PROPERTIES.binary_search(&&*hyphenate(&node.name)).is_err() {
        return;
    }
    // Only non-zero numbers need a unit.
    let Some(value) = get_numeric_value(&node.value).filter(|&value| value != 0.0) else { return };
    let (name, value) = (node.name.as_str(), format_number_like_js(value));
    let span = ctx.template.attribute_span(attribute, node.key_span);
    ctx.report(
        span,
        &format!(
            "Binding a number to the CSS property '{name}' will have no effect. \
         CSS requires units for length values. \
         For example, use [style.{name}.px]=\"{value}\" or \
         [style.{name}]=\"'{value}px'\" instead."
        ),
    );
}

/// Converts a camelCase style property name to its hyphenated form, e.g. `fontSize` to `font-size`.
fn hyphenate(name: &str) -> Cow<'_, str> {
    if name.chars().all(|c| !c.is_uppercase()) {
        return Cow::Borrowed(name);
    }
    let mut result = String::with_capacity(name.len() + 2);
    let mut after_lowercase = false;
    for c in name.chars() {
        if after_lowercase && c.is_ascii_uppercase() {
            result.push('-');
        }
        after_lowercase = c.is_ascii_lowercase();
        result.push(c);
    }
    Cow::Owned(result.to_lowercase())
}

/// Reads the numeric value out of an expression, if it is a literal that is a number.
fn get_numeric_value(ast: &AngularExpression<'_>) -> Option<f64> {
    match ast {
        // Signed numbers such as `-10` are parsed as a unary expression wrapping the literal.
        AngularExpression::Unary(unary) => match unary.operator {
            UnaryOperator::Minus => get_numeric_value(&unary.expr).map(|value| -value),
            UnaryOperator::Plus => get_numeric_value(&unary.expr),
            _ => None,
        },
        AngularExpression::LiteralPrimitive(literal) => match &literal.value {
            LiteralValue::Number(value) => Some(*value),
            // Empty strings are used to reset a style, so they are not treated as numbers.
            LiteralValue::String(value) => string_to_number(value),
            _ => None,
        },
        _ => None,
    }
}

/// `Number(text)`, or `None` for `NaN` and a blank text.
fn string_to_number(text: &str) -> Option<f64> {
    let text = text.trim_matches(|c: char| c.is_whitespace() || c == '\u{feff}');
    #[expect(clippy::cast_precision_loss, reason = "a number of JavaScript is no more exact")]
    let radix = |digits: &str, radix| {
        digits.chars().all(|c| c.is_digit(radix)).then_some(())?;
        u64::from_str_radix(digits, radix).ok().map(|value| value as f64)
    };
    match text.get(..2) {
        Some("0x" | "0X") => return radix(&text[2..], 16),
        Some("0o" | "0O") => return radix(&text[2..], 8),
        Some("0b" | "0B") => return radix(&text[2..], 2),
        _ => {}
    }
    match text.trim_start_matches(['+', '-']) {
        "Infinity" => {}
        // Rust also reads `inf` and `nan`.
        digits
            if digits.contains(|c: char| !matches!(c, '0'..='9' | '.' | 'e' | 'E' | '+' | '-')) =>
        {
            return None;
        }
        _ => {}
    }
    text.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::{CSS_LENGTH_PROPERTIES, hyphenate, string_to_number};

    #[test]
    fn reads_names_and_numbers() {
        assert!(CSS_LENGTH_PROPERTIES.is_sorted());
        assert_eq!(hyphenate("borderTopWidth"), "border-top-width");
        assert_eq!(hyphenate("font-size"), "font-size");
        for (text, value) in [
            ("10", Some(10.0)),
            (" -1.5e2 ", Some(-150.0)),
            (".5", Some(0.5)),
            ("5.", Some(5.0)),
            ("0x10", Some(16.0)),
            ("Infinity", Some(f64::INFINITY)),
            ("inf", None),
            ("nan", None),
            ("", None),
            ("  ", None),
            ("0x", None),
            ("10px", None),
            ("--1", None),
            ("1 2", None),
        ] {
            assert_eq!(string_to_number(text), value, "{text}");
        }
    }
}
