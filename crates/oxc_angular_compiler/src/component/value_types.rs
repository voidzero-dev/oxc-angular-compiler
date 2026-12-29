//! What the declaration of a variable tells about the type that TypeScript's checker gives it,
//! for `emitDecoratorMetadata`.

use oxc_ast::ast::{
    Argument, Expression, ObjectExpression, ObjectPropertyKind, PropertyKey, TSSignature, TSType,
    TSTypeName, UnaryOperator, VariableDeclarator,
};

/// Whether the type of the variable may have a construct signature: `false` for one that can't
/// (`const X = new InjectionToken<X>('x')`), `true` for a class and where only a checker knows
/// (`const X = mixin()`).
pub(super) fn may_be_class(variable: &VariableDeclarator<'_>) -> bool {
    if let Some(annotation) = &variable.type_annotation {
        return type_may_be_class(&annotation.type_annotation);
    }
    variable.init.as_ref().is_some_and(expression_may_be_class)
}

fn type_may_be_class(ty: &TSType<'_>) -> bool {
    match ty.without_parenthesized() {
        TSType::TSTypeLiteral(literal) => literal
            .members
            .iter()
            .any(|member| matches!(member, TSSignature::TSConstructSignatureDeclaration(_))),
        TSType::TSTypeReference(reference) => {
            let name = match &reference.type_name {
                TSTypeName::IdentifierReference(name) => name.name.as_str(),
                TSTypeName::QualifiedName(name) => name.right.name.as_str(),
                TSTypeName::ThisExpression(_) => return true,
            };
            name != "InjectionToken"
        }
        TSType::TSConstructorType(_)
        | TSType::TSTypeQuery(_)
        | TSType::TSImportType(_)
        | TSType::TSIntersectionType(_)
        | TSType::TSConditionalType(_)
        | TSType::TSIndexedAccessType(_) => true,
        _ => false,
    }
}

fn expression_may_be_class(value: &Expression<'_>) -> bool {
    match value {
        Expression::ParenthesizedExpression(inner) => expression_may_be_class(&inner.expression),
        Expression::TSSatisfiesExpression(inner) => expression_may_be_class(&inner.expression),
        Expression::TSNonNullExpression(inner) => expression_may_be_class(&inner.expression),
        Expression::TSAsExpression(cast) if cast.type_annotation.is_const_type_reference() => {
            expression_may_be_class(&cast.expression)
        }
        Expression::TSAsExpression(cast) => type_may_be_class(&cast.type_annotation),
        Expression::TSTypeAssertion(cast) => type_may_be_class(&cast.type_annotation),
        // An instance of a class. `new Proxy(X, {})` has the type of `X`.
        Expression::NewExpression(new) => {
            matches!(&new.callee, Expression::Identifier(callee) if callee.name == "Proxy")
        }
        Expression::CallExpression(call) => {
            !matches!(&call.callee, Expression::Identifier(callee) if callee.name == "Symbol")
        }
        Expression::ObjectExpression(_)
        | Expression::ArrayExpression(_)
        | Expression::ArrowFunctionExpression(_)
        | Expression::FunctionExpression(_)
        | Expression::TemplateLiteral(_)
        | Expression::UnaryExpression(_)
        | Expression::BinaryExpression(_) => false,
        value => !value.is_literal(),
    }
}

/// The primitive type (`String`) that all values of `variable` have, a constant with an object or
/// an array of literals: `(typeof X)[keyof typeof X]` and `(typeof X)[number]`.
pub(super) fn type_of_values(
    variable: &VariableDeclarator<'_>,
    of_array: bool,
) -> Option<&'static str> {
    match constant_value(variable)? {
        Expression::ObjectExpression(object) if !of_array => {
            common(object.properties.iter().map(|property| match property {
                ObjectPropertyKind::ObjectProperty(property) => type_of_literal(&property.value),
                _ => None,
            }))
        }
        Expression::ArrayExpression(array) if of_array => {
            common(array.elements.iter().map(|element| type_of_literal(element.as_expression()?)))
        }
        _ => None,
    }
}

/// [`type_of_values`] for `keyof typeof X`.
pub(super) fn type_of_keys(variable: &VariableDeclarator<'_>) -> Option<&'static str> {
    let Expression::ObjectExpression(object) = constant_value(variable)? else { return None };
    let ObjectExpression { properties, .. } = &**object;
    common(properties.iter().map(|property| match property {
        ObjectPropertyKind::ObjectProperty(property) => match &property.key {
            PropertyKey::StaticIdentifier(_) | PropertyKey::StaticStringLiteral(_) => {
                Some("String")
            }
            PropertyKey::StaticNumericLiteral(_) => Some("Number"),
            _ => None,
        },
        _ => None,
    }))
}

/// The value of a variable without a type annotation, in `as const` and `Object.freeze()`.
fn constant_value<'v, 'a>(variable: &'v VariableDeclarator<'a>) -> Option<&'v Expression<'a>> {
    if variable.type_annotation.is_some() {
        return None;
    }
    let mut value = variable.init.as_ref()?;
    loop {
        value = match value {
            Expression::ParenthesizedExpression(inner) => &inner.expression,
            Expression::TSSatisfiesExpression(inner) => &inner.expression,
            Expression::TSAsExpression(cast) if cast.type_annotation.is_const_type_reference() => {
                &cast.expression
            }
            Expression::CallExpression(call)
                if call.callee.is_specific_member_access("Object", "freeze") =>
            {
                call.arguments.first().and_then(Argument::as_expression)?
            }
            value => return Some(value),
        }
    }
}

fn type_of_literal(value: &Expression<'_>) -> Option<&'static str> {
    Some(match value {
        Expression::ParenthesizedExpression(inner) => return type_of_literal(&inner.expression),
        Expression::TSAsExpression(cast) if cast.type_annotation.is_const_type_reference() => {
            return type_of_literal(&cast.expression);
        }
        Expression::StringLiteral(_) | Expression::TemplateLiteral(_) => "String",
        Expression::NumericLiteral(_) => "Number",
        Expression::BooleanLiteral(_) => "Boolean",
        Expression::BigIntLiteral(_) => "BigInt",
        Expression::UnaryExpression(unary)
            if unary.operator == UnaryOperator::UnaryNegation
                && matches!(unary.argument, Expression::NumericLiteral(_)) =>
        {
            "Number"
        }
        _ => return None,
    })
}

/// The one type that all of `types` are.
fn common(mut types: impl Iterator<Item = Option<&'static str>>) -> Option<&'static str> {
    let first = types.next()??;
    types.all(|ty| ty == Some(first)).then_some(first)
}
