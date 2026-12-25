//! Serializes a binding expression into a normalized string.
//!
//! Ported from Angular's `expression_parser/serializer.ts`.

use std::fmt::Write;

use oxc_allocator::Vec;

use crate::ast::expression::{AngularExpression, LiteralMapKey, LiteralValue, TemplateLiteral};
use crate::component::AngularVersion;
use crate::output::emitter::format_number_like_js;

/// Serializes `expression` without the whitespace, comments and quotes it was written with, as
/// the given version of Angular does (`None` is the latest).
pub fn serialize_expression(
    expression: &AngularExpression<'_>,
    angular_version: Option<AngularVersion>,
) -> String {
    let mut serializer = Serializer {
        out: String::new(),
        keeps_parentheses: angular_version.is_none_or(|v| v.keeps_parenthesized_expressions()),
        separates_unary_operators: angular_version.is_none_or(|v| v.separates_unary_operators()),
    };
    serializer.expression(expression);
    serializer.out
}

struct Serializer {
    out: String,
    keeps_parentheses: bool,
    separates_unary_operators: bool,
}

impl Serializer {
    fn expression(&mut self, expression: &AngularExpression<'_>) {
        match expression {
            AngularExpression::Empty(_) | AngularExpression::ImplicitReceiver(_) => {}
            AngularExpression::ThisReceiver(_) => self.out.push_str("this"),
            AngularExpression::Chain(e) => self.list(&e.expressions, "; "),
            AngularExpression::Conditional(e) => {
                self.expression(&e.condition);
                self.out.push_str(" ? ");
                self.expression(&e.true_exp);
                self.out.push_str(" : ");
                self.expression(&e.false_exp);
            }
            AngularExpression::PropertyRead(e) => {
                if !matches!(
                    e.receiver,
                    AngularExpression::ImplicitReceiver(_) | AngularExpression::ThisReceiver(_)
                ) {
                    self.expression(&e.receiver);
                    self.out.push('.');
                }
                self.out.push_str(e.name.as_str());
            }
            AngularExpression::SafePropertyRead(e) => {
                self.expression(&e.receiver);
                self.out.push_str("?.");
                self.out.push_str(e.name.as_str());
            }
            AngularExpression::KeyedRead(e) => {
                self.expression(&e.receiver);
                self.out.push('[');
                self.expression(&e.key);
                self.out.push(']');
            }
            AngularExpression::SafeKeyedRead(e) => {
                self.expression(&e.receiver);
                self.out.push_str("?.[");
                self.expression(&e.key);
                self.out.push(']');
            }
            // Without the arguments, as in Angular.
            AngularExpression::BindingPipe(e) => {
                self.expression(&e.exp);
                self.out.push_str(" | ");
                self.out.push_str(e.name.as_str());
            }
            AngularExpression::LiteralPrimitive(e) => match &e.value {
                LiteralValue::String(value) => {
                    self.out.push('\'');
                    self.out.push_str(&value.as_str().replace('\'', "\\'"));
                    self.out.push('\'');
                }
                LiteralValue::Number(value) => self.out.push_str(&format_number_like_js(*value)),
                LiteralValue::Boolean(value) => {
                    self.out.push_str(if *value { "true" } else { "false" });
                }
                LiteralValue::Null => self.out.push_str("null"),
                LiteralValue::Undefined => self.out.push_str("undefined"),
            },
            AngularExpression::LiteralArray(e) => {
                self.out.push('[');
                self.list(&e.expressions, ", ");
                self.out.push(']');
            }
            AngularExpression::LiteralMap(e) => {
                self.out.push('{');
                for (index, (key, value)) in e.keys.iter().zip(e.values.iter()).enumerate() {
                    if index > 0 {
                        self.out.push_str(", ");
                    }
                    match key {
                        LiteralMapKey::Spread(_) => self.out.push_str("..."),
                        LiteralMapKey::Property(key) if key.quoted => {
                            let _ = write!(self.out, "'{}'", key.key);
                        }
                        LiteralMapKey::Property(key) => self.out.push_str(key.key.as_str()),
                    }
                    self.out.push_str(": ");
                    self.expression(value);
                }
                self.out.push('}');
            }
            AngularExpression::Interpolation(e) => {
                for index in 0..e.strings.len().max(e.expressions.len()) {
                    if let Some(string) = e.strings.get(index) {
                        self.out.push_str(string.as_str());
                    }
                    if let Some(expression) = e.expressions.get(index) {
                        self.expression(expression);
                    }
                }
            }
            AngularExpression::Binary(e) => {
                self.expression(&e.left);
                let _ = write!(self.out, " {} ", e.operation.as_str());
                self.expression(&e.right);
            }
            AngularExpression::Unary(e) => {
                let operator = e.operator.as_str();
                if !e.is_prefix {
                    self.expression(&e.expr);
                    self.out.push_str(operator);
                    return;
                }
                self.out.push_str(operator);
                let operand = self.out.len();
                self.expression(&e.expr);
                // `+ ++a`
                if self.separates_unary_operators
                    && self.out.as_bytes().get(operand) == operator.as_bytes().first()
                {
                    self.out.insert(operand, ' ');
                }
            }
            AngularExpression::PrefixNot(e) => {
                self.out.push('!');
                self.expression(&e.expression);
            }
            AngularExpression::TypeofExpression(e) => {
                self.out.push_str("typeof ");
                self.expression(&e.expression);
            }
            AngularExpression::VoidExpression(e) => {
                self.out.push_str("void ");
                self.expression(&e.expression);
            }
            AngularExpression::NonNullAssert(e) => {
                self.expression(&e.expression);
                self.out.push('!');
            }
            AngularExpression::Call(e) => {
                self.expression(&e.receiver);
                self.out.push('(');
                self.list(&e.args, ", ");
                self.out.push(')');
            }
            AngularExpression::SafeCall(e) => {
                self.expression(&e.receiver);
                self.out.push_str("?.(");
                self.list(&e.args, ", ");
                self.out.push(')');
            }
            AngularExpression::TaggedTemplateLiteral(e) => {
                self.expression(&e.tag);
                self.template_literal(&e.template);
            }
            AngularExpression::TemplateLiteral(e) => self.template_literal(e),
            AngularExpression::ParenthesizedExpression(e) if !self.keeps_parentheses => {
                self.expression(&e.expression);
            }
            AngularExpression::ParenthesizedExpression(e) => {
                self.out.push('(');
                self.expression(&e.expression);
                self.out.push(')');
            }
            AngularExpression::RegularExpressionLiteral(e) => {
                let _ = write!(self.out, "/{}/", e.body);
                if let Some(flags) = &e.flags {
                    self.out.push_str(flags.as_str());
                }
            }
            AngularExpression::SpreadElement(e) => {
                self.out.push_str("...");
                self.expression(&e.expression);
            }
            AngularExpression::ArrowFunction(e) => {
                let parenthesized = e.parameters.len() != 1;
                if parenthesized {
                    self.out.push('(');
                }
                for (index, parameter) in e.parameters.iter().enumerate() {
                    if index > 0 {
                        self.out.push_str(", ");
                    }
                    self.out.push_str(parameter.name.as_str());
                }
                if parenthesized {
                    self.out.push(')');
                }
                self.out.push_str(" => ");
                self.expression(&e.body);
            }
        }
    }

    fn list(&mut self, expressions: &Vec<'_, AngularExpression<'_>>, separator: &str) {
        for (index, expression) in expressions.iter().enumerate() {
            if index > 0 {
                self.out.push_str(separator);
            }
            self.expression(expression);
        }
    }

    fn template_literal(&mut self, literal: &TemplateLiteral<'_>) {
        self.out.push('`');
        for (index, element) in literal.elements.iter().enumerate() {
            self.out.push_str(element.text.as_str());
            if let Some(expression) = literal.expressions.get(index) {
                self.out.push_str("${");
                self.expression(expression);
                self.out.push('}');
            }
        }
        self.out.push('`');
    }
}

#[cfg(test)]
mod tests {
    use oxc_allocator::Allocator;
    use oxc_span::Span;

    use super::*;
    use crate::parser::expression::BindingParser;

    /// The cases of Angular's `serializer_spec.ts` that are bindings, and what the `serialize` of
    /// `@angular/compiler` 22.3 gives for the kinds of expression it does not test.
    #[test]
    fn serializes_as_angular() {
        let cases = [
            (" + 1234 ", "+1234"),
            (" - 1234 ", "-1234"),
            (" 1234   +   4321 ", "1234 + 4321"),
            (" 1  *  2  **  3 ", "1 * 2 ** 3"),
            (" cond   ?   1234   :   4321 ", "cond ? 1234 : 4321"),
            (" this ", "this"),
            (" foo   [bar] ", "foo[bar]"),
            (" [   foo,   bar,   baz   ] ", "[foo, bar, baz]"),
            (" {   foo:   bar,   baz:   test   } ", "{foo: bar, baz: test}"),
            (" 'test' ", "'test'"),
            (" \"test\" ", "'test'"),
            (" true ", "true"),
            (" false ", "false"),
            (" 1234 ", "1234"),
            (" null ", "null"),
            (" undefined ", "undefined"),
            (r" 'Hello, \'World\'...' ", r"'Hello, \'World\'...'"),
            (r#" 'Hello, \"World\"...' "#, r#"'Hello, "World"...'"#),
            (" foo   |   pipe ", "foo | pipe"),
            (" !   foo ", "!foo"),
            (" foo   ! ", "foo!"),
            (" foo   .   bar ", "foo.bar"),
            (" foo   ?.   bar ", "foo?.bar"),
            (" foo   ?.   [   bar   ] ", "foo?.[bar]"),
            (" foo   (   ) ", "foo()"),
            (" foo   (   bar   ) ", "foo(bar)"),
            (" foo   (   bar   ,   baz   ) ", "foo(bar, baz)"),
            (" foo   ?.   (   ) ", "foo?.()"),
            (" foo   ?.   (   bar   ,   baz   ) ", "foo?.(bar, baz)"),
            (" void   0 ", "void 0"),
            (" foo   in   bar ", "foo in bar"),
            (" foo   instanceof   Bar ", "foo instanceof Bar"),
        ];
        let allocator = Allocator::default();
        for (input, expected) in cases {
            let parsed = BindingParser::new(&allocator).parse_binding(input, Span::default());
            assert_eq!(serialize_expression(&parsed.ast, None), expected, "{input}");
        }
    }

    #[test]
    fn serializes_as_the_version_of_angular() {
        let allocator = Allocator::default();
        let serialize = |input, version| {
            let parsed = BindingParser::new(&allocator).parse_binding(input, Span::default());
            serialize_expression(&parsed.ast, AngularVersion::parse(version))
        };
        for (version, parentheses, unary) in [
            ("19.2.14", "a + b * c", "--a"),
            ("20.3.7", "(a + b) * c", "--a"),
            ("22.2.4", "(a + b) * c", "--a"),
            ("22.3.0", "(a + b) * c", "- -a"),
        ] {
            assert_eq!(serialize("( a + b ) * c", version), parentheses, "{version}");
            assert_eq!(serialize("- -a", version), unary, "{version}");
        }
    }
}
