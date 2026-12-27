//! Which expressions the optimizer may take as free of side effects.

use oxc_ast::ast::{
    ArrayExpressionElement, Class, ClassElement, Comment, Expression, ObjectMethodKind,
    ObjectPropertyKind, PropertyKey,
};

/// The Angular CLI's `isPure`: literals, identifiers, and operators, member reads, arrays and
/// objects made of those. Unlike the CLI, a computed key of an object literal has to be pure too.
pub(super) fn is_pure(expr: &Expression<'_>) -> bool {
    is_pure_with(expr, false)
}

/// [`is_pure`], and what creates a function, a class or a string without running any code of the
/// program. The CLI does not take these as pure, so it leaves a class with `static f = () => 1`
/// (or a runtime type such as `['x', () => T]`) in the bundle.
pub(super) fn is_pure_static_value(expr: &Expression<'_>) -> bool {
    is_pure_with(expr, true)
}

fn is_pure_with(expr: &Expression<'_>, definitions: bool) -> bool {
    let pure = |expr: &Expression<'_>| is_pure_with(expr, definitions);
    match expr {
        Expression::Identifier(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::RegExpLiteral(_)
        | Expression::StringLiteral(_) => true,
        Expression::BinaryExpression(binary) => pure(&binary.left) && pure(&binary.right),
        Expression::LogicalExpression(logical) => pure(&logical.left) && pure(&logical.right),
        Expression::UnaryExpression(unary) => pure(&unary.argument),
        Expression::StaticMemberExpression(member) => pure(&member.object),
        Expression::PrivateFieldExpression(member) => pure(&member.object),
        Expression::ComputedMemberExpression(member) => {
            pure(&member.object) && pure(&member.expression)
        }
        Expression::ObjectExpression(object) => object.properties.iter().all(|prop| match prop {
            ObjectPropertyKind::ObjectProperty(prop) => {
                is_pure_property_key(&prop.key, definitions) && pure(&prop.value)
            }
            // `a() {}` only creates a function; `get a() {}` runs when the object is read
            ObjectPropertyKind::MethodProperty(method) => {
                definitions
                    && method.kind == ObjectMethodKind::Method
                    && is_pure_property_key(&method.key, definitions)
            }
            ObjectPropertyKind::SpreadProperty(_) => false,
        }),
        Expression::ArrayExpression(array) => array.elements.iter().all(|element| match element {
            ArrayExpressionElement::SpreadElement(_) => false,
            ArrayExpressionElement::Elision(_) => true,
            element => element.as_expression().is_some_and(pure),
        }),
        Expression::ParenthesizedExpression(paren) => pure(&paren.expression),
        Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_) => definitions,
        Expression::TemplateLiteral(template) => {
            definitions && template.expressions.iter().all(pure)
        }
        Expression::ClassExpression(class) => definitions && is_pure_class(class),
        _ => false,
    }
}

fn is_pure_property_key(key: &PropertyKey<'_>, definitions: bool) -> bool {
    !key.is_computed() || key.as_expression().is_some_and(|key| is_pure_with(key, definitions))
}

fn is_pure_class(class: &Class<'_>) -> bool {
    class.decorators.is_empty()
        && class.heritage.as_ref().is_none_or(|heritage| is_pure_superclass(&heritage.expression))
        && class.body.body.iter().all(|element| match element {
            ClassElement::MethodDefinition(method) => {
                !method.key.is_computed() && method.decorators.is_empty()
            }
            ClassElement::PropertyDefinition(prop) => {
                !prop.key.is_computed()
                    && prop.decorators.is_empty()
                    && prop.value.as_ref().is_none_or(is_pure_static_value)
            }
            _ => false,
        })
}

/// A superclass that runs no code when the class is defined: a name, `null` or a pure class
/// expression. The CLI does not check superclasses at all. A member read could run a getter, so
/// `ns.Base` does not count.
pub(super) fn is_pure_superclass(expr: &Expression<'_>) -> bool {
    match expr {
        Expression::Identifier(_) | Expression::NullLiteral(_) => true,
        Expression::ClassExpression(class) => is_pure_class(class),
        Expression::ParenthesizedExpression(paren) => is_pure_superclass(&paren.expression),
        _ => false,
    }
}

/// A computed class member key that runs no code when the class is defined. The CLI does not
/// check them at all. The key is turned into a property key, which can call `toString` on an
/// object, so only literals, names (such as a `const` holding a `Symbol()`) and well-known
/// symbols such as `Symbol.iterator` count.
pub(super) fn is_pure_member_key(expr: &Expression<'_>) -> bool {
    match expr {
        Expression::StringLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::Identifier(_) => true,
        Expression::TemplateLiteral(template) => template.expressions.is_empty(),
        Expression::StaticMemberExpression(member) => {
            matches!(&member.object, Expression::Identifier(id) if id.name == "Symbol")
        }
        Expression::ParenthesizedExpression(paren) => is_pure_member_key(&paren.expression),
        _ => false,
    }
}

/// The text of a file, and its comments. The CLI looks for a comment in the text, where a string or
/// code between two comments can look like one.
#[derive(Clone, Copy)]
pub(super) struct SourceText<'s> {
    pub(super) text: &'s str,
    /// In source order.
    pub(super) comments: &'s [Comment],
}

impl<'s> SourceText<'s> {
    /// The block comments right before the byte offset `position`, the last one first.
    fn comments_before(self, position: u32) -> impl Iterator<Item = &'s str> {
        let before = self.comments.partition_point(|comment| comment.span.end <= position);
        let mut end = position;
        self.comments[..before].iter().rev().map_while(move |comment| {
            let gap = &self.text[comment.span.end as usize..end as usize];
            end = comment.span.start;
            (comment.is_block() && gap.trim().is_empty())
                .then(|| comment.span.source_text(self.text))
        })
    }

    /// Whether a `/* @__PURE__ */` or `/* #__PURE__ */` comment is right before `position`.
    pub(super) fn has_pure_comment(self, position: u32) -> bool {
        self.comments_before(position).next().is_some_and(is_pure_comment)
    }

    /// Whether the value at `position` is marked as pure for a static member, by one of the
    /// comments before it: as for a call, or with `/* @pureOrBreakMyCode */`.
    pub(super) fn has_static_pure_comment(self, position: u32) -> bool {
        self.comments_before(position)
            .any(|comment| is_pure_comment(comment) || comment.contains("@pureOrBreakMyCode"))
    }
}

fn is_pure_comment(comment: &str) -> bool {
    comment.contains("@__PURE__") || comment.contains("#__PURE__")
}
