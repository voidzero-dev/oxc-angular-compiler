//! The dependencies of a class's constructor, for its factory.
//!
//! Ported from: `packages/compiler-cli/src/ngtsc/annotations/common/src/di.ts`

use oxc_allocator::{Allocator, Vec};
use oxc_ast::ast::{Argument, Class, Decorator, Expression};
use oxc_str::Ident;

use super::metadata::R3DependencyMetadata;
use crate::directive::StringConsts;
use crate::output::ast::{LiteralExpr, LiteralValue, OutputExpression, ReadVarExpr};
use crate::output::oxc_converter::convert_oxc_expression;

/// What Angular's decorators on a constructor parameter say about its
/// dependency, like the loop over `param.decorators` in ngtsc's
/// `getConstructorDependencies`.
#[derive(Default)]
pub(crate) struct ParamDecorators<'c, 'a> {
    /// The argument of the last `@Inject(token)` or `@Attribute(name)`: the
    /// token, as written.
    pub token: Option<&'c Expression<'a>>,
    /// The argument of the last `@Attribute(name)`. The dependency is an
    /// attribute whatever its token is.
    pub attribute: Option<&'c Expression<'a>>,
    /// `@Optional()`
    pub optional: bool,
    /// `@Self()`
    pub self_: bool,
    /// `@SkipSelf()`
    pub skip_self: bool,
    /// `@Host()`
    pub host: bool,
}

impl<'c, 'a> ParamDecorators<'c, 'a> {
    /// With the file's `consts`, only Angular's decorators count, imported
    /// from `@angular/core` (see [`crate::directive::angular_param_decorator`]).
    pub fn read(decorators: &'c [Decorator<'a>], consts: Option<&StringConsts<'_>>) -> Self {
        let mut read = Self::default();
        for decorator in decorators {
            let argument = || match &decorator.expression {
                Expression::CallExpression(call) => {
                    call.arguments.first().and_then(Argument::as_expression)
                }
                _ => None,
            };
            match crate::directive::angular_param_decorator(decorator, consts) {
                Some("Inject") => read.token = argument().or(read.token),
                Some("Attribute") => {
                    read.token = argument().or(read.token);
                    read.attribute = argument().or(read.attribute);
                }
                Some("Optional") => read.optional = true,
                Some("Self") => read.self_ = true,
                Some("SkipSelf") => read.skip_self = true,
                Some("Host") => read.host = true,
                _ => {}
            }
        }
        read
    }

    /// The attribute's name when `@Attribute` gets it as a string literal or a
    /// template with no substitutions (`isStringLiteralLike`).
    pub fn attribute_name(&self) -> Option<Ident<'a>> {
        match self.attribute? {
            Expression::StringLiteral(name) => name.value.as_str().map(Ident::from),
            Expression::TemplateLiteral(name) if name.expressions.is_empty() => {
                name.quasis.first()?.value.cooked?.as_str().map(Ident::from)
            }
            _ => None,
        }
    }
}

/// The type of an `@Attribute` name in the `.d.ts`: the literal `name`, or
/// `unknown` for one that is not a string literal.
pub(crate) fn attribute_name_type<'a>(
    allocator: &'a Allocator,
    name: Option<Ident<'a>>,
) -> OutputExpression<'a> {
    match name {
        Some(name) => OutputExpression::Literal(oxc_allocator::Box::new_in(
            LiteralExpr { value: LiteralValue::String(name), source_span: None },
            &allocator,
        )),
        None => OutputExpression::ReadVar(oxc_allocator::Box::new_in(
            ReadVarExpr { name: Ident::from("unknown"), source_span: None },
            &allocator,
        )),
    }
}

/// The dependencies of `class`'s constructor, one per parameter:
///
/// - `Some(deps)` for a class with a constructor
/// - `Some([])` for a class with neither a constructor nor a superclass
/// - `None` for a class with a superclass only, which inherits its factory
///
/// The token is the argument of `@Inject(token)` or `@Attribute(name)` as
/// written, else the parameter's type. A parameter with neither has none.
pub(crate) fn extract_constructor_deps<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    source_text: Option<&'a str>,
    consts: Option<&StringConsts<'_>>,
) -> Option<Vec<'a, R3DependencyMetadata<'a>>> {
    let Some(constructor) = crate::util::find_constructor(class) else {
        return if class.heritage.is_some() { None } else { Some(Vec::new_in(&allocator)) };
    };
    let params = crate::util::ctor_params(&constructor.value.params).map(|param| {
        let decorators = ParamDecorators::read(param.decorators, consts);
        let token = match decorators.token {
            Some(token) => convert_oxc_expression(allocator, token, source_text),
            None => param
                .type_annotation
                .and_then(|ty| crate::class_metadata::param_type_reference(&ty.type_annotation))
                .and_then(|ty| {
                    crate::util::type_name_to_value_expr(allocator, &ty.type_name, source_text)
                }),
        };
        R3DependencyMetadata {
            token,
            attribute_name_type: decorators
                .attribute
                .map(|_| attribute_name_type(allocator, decorators.attribute_name())),
            host: decorators.host,
            optional: decorators.optional,
            self_: decorators.self_,
            skip_self: decorators.skip_self,
            type_only_invalid: false,
        }
    });
    Some(Vec::from_iter_in(params, &allocator))
}
