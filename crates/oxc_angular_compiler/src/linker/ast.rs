//! The metadata of a partial declaration, read as Angular's linker reads it.
//!
//! [`AstObject`] and [`AstValue`] are the classes of the same names in
//! `@angular/compiler-cli/linker` (`ast/ast_value.ts`) over its `BabelAstHost`:
//! a property has a name, a quoted or a numeric key, the last of two equal keys
//! counts, and parentheses are no part of a value (Babel's AST has none). What
//! doesn't have the expected shape is a [`LinkError`] with Angular's message.
//!
//! One thing is accepted that Angular rejects: a template literal without
//! expressions reads as the string it is, since bundlers rewrite strings so.

use std::borrow::Cow;

use oxc_ast::ast::{
    ArrayExpressionElement, BindingPattern, Expression, ObjectExpression, ObjectPropertyKind,
    PropertyKey, Statement,
};
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::UnaryOperator;

use crate::util::lone_surrogate::js_str_to_str;

/// Why a declaration can't be linked, like Angular's `FatalLinkerError`.
#[derive(Debug)]
pub(super) struct LinkError {
    pub message: Cow<'static, str>,
    /// What the error is about, if it's a part of the code.
    pub span: Option<Span>,
}

impl LinkError {
    pub(super) fn new(message: impl Into<Cow<'static, str>>, span: Span) -> Self {
        Self { message: message.into(), span: Some(span) }
    }

    /// Angular's error for a node of another kind than `expected`.
    fn unsupported(expected: &str, span: Span) -> Self {
        Self::new(format!("Unsupported syntax, expected {expected}."), span)
    }
}

/// A value of a declaration.
#[derive(Clone, Copy)]
pub(super) struct AstValue<'a>(&'a Expression<'a>);

impl<'a> AstValue<'a> {
    pub(super) fn new(expr: &'a Expression<'a>) -> Self {
        Self(expr.without_parentheses())
    }

    /// The expression, without parentheses around it.
    pub(super) fn expression(self) -> &'a Expression<'a> {
        self.0
    }

    pub(super) fn span(self) -> Span {
        self.0.span()
    }

    /// The expression as written (`getOpaque`), to go where an expression without a comma
    /// can stand.
    pub(super) fn source(self, source: &'a str) -> Cow<'a, str> {
        let span = self.span();
        let text = &source[span.start as usize..span.end as usize];
        if matches!(self.0, Expression::SequenceExpression(_)) {
            Cow::Owned(format!("({text})"))
        } else {
            Cow::Borrowed(text)
        }
    }

    /// The name of an identifier, or the member a member expression reads.
    pub(super) fn symbol_name(self) -> Option<&'a str> {
        match self.0 {
            Expression::Identifier(ident) => Some(ident.name.as_str()),
            Expression::StaticMemberExpression(member) => Some(member.property.name.as_str()),
            _ => None,
        }
    }

    pub(super) fn is_null(self) -> bool {
        matches!(self.0, Expression::NullLiteral(_))
    }

    pub(super) fn is_array(self) -> bool {
        matches!(self.0, Expression::ArrayExpression(_))
    }

    pub(super) fn is_object(self) -> bool {
        matches!(self.0, Expression::ObjectExpression(_))
    }

    pub(super) fn is_function(self) -> bool {
        self.0.is_function()
    }

    /// The value of a string, or `None` for anything else. A lone surrogate in it is kept as
    /// described in [`crate::util::lone_surrogate`].
    pub(super) fn as_string(self) -> Option<Cow<'a, str>> {
        match self.0 {
            Expression::StringLiteral(lit) => Some(js_str_to_str(lit.value)),
            Expression::TemplateLiteral(literal) if literal.expressions.is_empty() => {
                Some(js_str_to_str(literal.quasis.first()?.value.cooked?))
            }
            _ => None,
        }
    }

    pub(super) fn string(self) -> Result<Cow<'a, str>, LinkError> {
        self.as_string().ok_or_else(|| LinkError::unsupported("a string literal", self.span()))
    }

    /// The value of a boolean: `true` / `false`, or the `!0` / `!1` that minifiers (Terser,
    /// esbuild, Rolldown) write for them in published libraries (`isMinifiedBooleanLiteral`: a
    /// prefix `!` on the number `0` or `1`). Anything else is an error, `!2` included.
    #[expect(clippy::float_cmp, reason = "Angular compares the number's value exactly")]
    pub(super) fn boolean(self) -> Result<bool, LinkError> {
        match self.0 {
            Expression::BooleanLiteral(lit) => return Ok(lit.value),
            Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::LogicalNot => {
                if let Expression::NumericLiteral(num) = unary.argument.without_parentheses()
                    && (num.value == 0.0 || num.value == 1.0)
                {
                    return Ok(num.value == 0.0);
                }
            }
            _ => {}
        }
        Err(LinkError::unsupported("a boolean literal", self.span()))
    }

    pub(super) fn object(self) -> Result<AstObject<'a>, LinkError> {
        AstObject::parse(self)
    }

    pub(super) fn array(self) -> Result<Vec<AstValue<'a>>, LinkError> {
        let Expression::ArrayExpression(array) = self.0 else {
            return Err(LinkError::unsupported("an array literal", self.span()));
        };
        array
            .elements
            .iter()
            .map(|element| match element {
                ArrayExpressionElement::Elision(_) => {
                    Err(LinkError::unsupported("element in array not to be empty", array.span))
                }
                ArrayExpressionElement::SpreadElement(spread) => Err(LinkError::unsupported(
                    "element in array not to use spread syntax",
                    spread.span,
                )),
                _ => Ok(AstValue::new(element.to_expression())),
            })
            .collect()
    }

    /// An array of strings.
    pub(super) fn strings(self) -> Result<Vec<Cow<'a, str>>, LinkError> {
        self.array()?.into_iter().map(AstValue::string).collect()
    }

    /// The value a function returns: the body of `() => expr`, or the argument of the `return`
    /// that is all of a block body.
    pub(super) fn function_return(self) -> Result<AstValue<'a>, LinkError> {
        let body = match self.0 {
            Expression::FunctionExpression(func) => func.body.as_deref(),
            Expression::ArrowFunctionExpression(arrow) => match arrow.get_expression() {
                Some(expr) => return Ok(AstValue::new(expr)),
                None => arrow.get_function_body(),
            },
            _ => None,
        };
        let Some(body) = body else {
            return Err(LinkError::unsupported("a function", self.span()));
        };
        let [Statement::ReturnStatement(statement)] = body.statements.as_slice() else {
            return Err(LinkError::unsupported(
                "a function body with a single return statement",
                body.span,
            ));
        };
        match &statement.argument {
            Some(argument) => Ok(AstValue::new(argument)),
            None => Err(LinkError::unsupported("function to return a value", statement.span)),
        }
    }

    /// The names of a function's parameters.
    pub(super) fn function_parameters(self) -> Result<Vec<&'a str>, LinkError> {
        let params = match self.0 {
            Expression::FunctionExpression(func) => &func.params,
            Expression::ArrowFunctionExpression(arrow) => &arrow.params,
            _ => return Err(LinkError::unsupported("a function", self.span())),
        };
        if let Some(rest) = &params.rest {
            return Err(LinkError::unsupported("an identifier", rest.span));
        }
        params
            .items
            .iter()
            .map(|param| match &param.pattern {
                BindingPattern::BindingIdentifier(ident) if param.initializer.is_none() => {
                    Ok(ident.name.as_str())
                }
                _ => Err(LinkError::unsupported("an identifier", param.span)),
            })
            .collect()
    }

    /// What a `forwardRef(() => X)` call returns, and true, or the value itself, and false
    /// (`extractForwardRef` in `partial_linkers/util.ts`). No other call can be a value here.
    pub(super) fn unwrap_forward_ref(self) -> Result<(AstValue<'a>, bool), LinkError> {
        let Expression::CallExpression(call) = self.0 else { return Ok((self, false)) };
        let callee = AstValue::new(&call.callee);
        // Angular's own bundles reach core through a namespace import: `i0.forwardRef(…)`
        if callee.symbol_name() != Some("forwardRef") {
            return Err(LinkError::new(
                "Unsupported expression, expected a `forwardRef()` call or a type reference",
                callee.span(),
            ));
        }
        if let Some(spread) = call.arguments.iter().find(|argument| argument.is_spread()) {
            return Err(LinkError::unsupported("argument not to use spread syntax", spread.span()));
        }
        let [argument] = call.arguments.as_slice() else {
            return Err(LinkError::new(
                "Unsupported `forwardRef(fn)` call, expected a single argument",
                call.span,
            ));
        };
        let function = AstValue::new(argument.to_expression());
        if !function.is_function() {
            return Err(LinkError::new(
                "Unsupported `forwardRef(fn)` call, expected its argument to be a function",
                function.span(),
            ));
        }
        Ok((function.function_return()?, true))
    }
}

/// An object literal of a declaration, or the declaration itself.
#[derive(Clone, Copy)]
pub(super) struct AstObject<'a>(&'a ObjectExpression<'a>);

impl<'a> AstObject<'a> {
    pub(super) fn parse(value: AstValue<'a>) -> Result<Self, LinkError> {
        let Expression::ObjectExpression(object) = value.0 else {
            return Err(LinkError::unsupported("an object literal", value.span()));
        };
        for property in &object.properties {
            let ObjectPropertyKind::ObjectProperty(property) = property else {
                return Err(LinkError::unsupported("a property assignment", property.span()));
            };
            if !matches!(
                property.key,
                PropertyKey::StaticIdentifier(_)
                    | PropertyKey::Identifier(_)
                    | PropertyKey::StaticStringLiteral(_)
                    | PropertyKey::StringLiteral(_)
                    | PropertyKey::StaticNumericLiteral(_)
                    | PropertyKey::NumericLiteral(_)
            ) {
                return Err(LinkError::unsupported("a property name", property.key.span()));
            }
        }
        Ok(Self(object))
    }

    /// The keys and values as written.
    fn properties(self) -> impl DoubleEndedIterator<Item = (Cow<'a, str>, AstValue<'a>)> {
        self.0.properties.iter().filter_map(|property| {
            let ObjectPropertyKind::ObjectProperty(property) = property else { return None };
            Some((property_name(&property.key)?, AstValue::new(&property.value)))
        })
    }

    /// The value of a property, if it's there. The last one counts.
    pub(super) fn get(self, name: &str) -> Option<AstValue<'a>> {
        self.properties().rev().find_map(|(key, value)| (key == name).then_some(value))
    }

    /// The value of a property that must be there.
    pub(super) fn value(self, name: &str) -> Result<AstValue<'a>, LinkError> {
        self.get(name).ok_or_else(|| {
            LinkError::new(format!("Expected property '{name}' to be present."), self.0.span)
        })
    }

    /// The value of a string property, if it's there.
    pub(super) fn string(self, name: &str) -> Result<Option<Cow<'a, str>>, LinkError> {
        self.get(name).map(AstValue::string).transpose()
    }

    /// The value of a boolean property, if it's there.
    pub(super) fn boolean(self, name: &str) -> Result<Option<bool>, LinkError> {
        self.get(name).map(AstValue::boolean).transpose()
    }

    /// The value of an object property, if it's there.
    pub(super) fn object(self, name: &str) -> Result<Option<AstObject<'a>>, LinkError> {
        self.get(name).map(AstValue::object).transpose()
    }

    /// The elements of an array property; none if it isn't there.
    pub(super) fn array(self, name: &str) -> Result<Vec<AstValue<'a>>, LinkError> {
        self.get(name).map_or_else(|| Ok(Vec::new()), AstValue::array)
    }

    /// The strings of an array property; none if it isn't there.
    pub(super) fn strings(self, name: &str) -> Result<Vec<Cow<'a, str>>, LinkError> {
        self.get(name).map_or_else(|| Ok(Vec::new()), AstValue::strings)
    }

    /// The source of a property's value (see [`AstValue::source`]), if it's there.
    pub(super) fn source(self, name: &str, source: &'a str) -> Option<Cow<'a, str>> {
        self.get(name).map(|value| value.source(source))
    }

    /// The entries as a JavaScript `Map` has them (`toMap`): a key written twice keeps its first
    /// place and its last value.
    pub(super) fn entries(self) -> Vec<(Cow<'a, str>, AstValue<'a>)> {
        let mut entries: Vec<(Cow<'a, str>, AstValue<'a>)> =
            Vec::with_capacity(self.0.properties.len());
        for (key, value) in self.properties() {
            match entries.iter_mut().find(|(known, _)| *known == key) {
                Some(entry) => entry.1 = value,
                None => entries.push((key, value)),
            }
        }
        entries
    }

    /// The entries as a JavaScript object has them (`toLiteral`, which assigns them into `{}`):
    /// see [`into_object_order`].
    pub(super) fn literal_entries(self) -> Vec<(Cow<'a, str>, AstValue<'a>)> {
        let mut entries = self.entries();
        entries.retain(|(key, _)| key != "__proto__");
        into_object_order(&mut entries);
        entries
    }
}

/// Orders entries as the properties of a JavaScript object: array indices come first, in numeric
/// order.
pub(super) fn into_object_order<'a, T>(entries: &mut [(Cow<'a, str>, T)]) {
    let index = |key: &str| {
        let canonical =
            key == "0" || (!key.starts_with('0') && key.bytes().all(|b| b.is_ascii_digit()));
        if canonical { key.parse::<u32>().ok().filter(|n| *n != u32::MAX) } else { None }
    };
    if entries.iter().any(|(key, _)| index(key).is_some()) {
        entries.sort_by_key(|(key, _)| index(key).map_or((1, 0), |n| (0, n)));
    }
}

/// The name of a property, as [`AstObject::parse`] accepts it. Babel's host doesn't tell a
/// computed `[name]` from `name`.
fn property_name<'a>(key: &PropertyKey<'a>) -> Option<Cow<'a, str>> {
    Some(match key {
        PropertyKey::StaticIdentifier(ident) => Cow::Borrowed(ident.name.as_str()),
        PropertyKey::Identifier(ident) => Cow::Borrowed(ident.name.as_str()),
        PropertyKey::StaticStringLiteral(lit) | PropertyKey::StringLiteral(lit) => {
            js_str_to_str(lit.value)
        }
        PropertyKey::StaticNumericLiteral(_) | PropertyKey::NumericLiteral(_) => {
            key.static_name()?.into_cow_str()?
        }
        _ => return None,
    })
}
