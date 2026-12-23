//! Type extraction helpers shared between DI token resolution and class metadata.

use oxc_allocator::{Allocator, Box};
use oxc_ast::ast::TSTypeName;
use oxc_str::Ident;

use crate::output::ast::{OutputExpression, ReadPropExpr, ReadVarExpr};
use crate::output::source_map::file_span;

/// The value a DI token's type name refers to, as written: `Foo` → `Foo`,
/// `ns.one.One` → `ns.one.One`. `this` has no value: `None`.
///
/// Mirrors `entityNameToValue` in
/// `packages/compiler-cli/src/ngtsc/reflection/src/type_to_value.ts`.
pub fn type_name_to_value_expr<'a>(
    allocator: &'a Allocator,
    name: &TSTypeName<'a>,
) -> Option<OutputExpression<'a>> {
    match name {
        TSTypeName::IdentifierReference(id) => Some(OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: id.name, source_span: Some(file_span(id.span)) },
            &allocator,
        ))),
        TSTypeName::QualifiedName(qualified) => {
            let receiver = type_name_to_value_expr(allocator, &qualified.left)?;
            Some(OutputExpression::ReadProp(Box::new_in(
                ReadPropExpr {
                    receiver: Box::new_in(receiver, &allocator),
                    name: qualified.right.name,
                    optional: false,
                    source_span: Some(file_span(qualified.span)),
                },
                &allocator,
            )))
        }
        TSTypeName::ThisExpression(_) => None,
    }
}

/// Fold `members` onto `base` as property reads: `base.a.b`.
pub fn read_member_path<'a>(
    allocator: &'a Allocator,
    base: OutputExpression<'a>,
    members: &[Ident<'a>],
) -> OutputExpression<'a> {
    members.iter().fold(base, |receiver, name| {
        OutputExpression::ReadProp(Box::new_in(
            ReadPropExpr {
                receiver: Box::new_in(receiver, &allocator),
                name: *name,
                optional: false,
                source_span: None,
            },
            &allocator,
        ))
    })
}
