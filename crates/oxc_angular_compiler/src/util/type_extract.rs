//! Type extraction helpers shared between DI token resolution and class metadata.

use oxc_allocator::{Allocator, Box};
use oxc_ast::ast::{IdentifierReference, TSTypeName};
use oxc_str::Ident;

use crate::output::ast::{OutputExpression, ReadPropExpr, ReadVarExpr};

/// A read of `id`: its name, or `NS.name` when another body of the namespace
/// `NS` exports it (`component::merged_namespaces`).
pub fn identifier_value<'a>(
    allocator: &'a Allocator,
    id: &IdentifierReference<'a>,
    source_text: Option<&'a str>,
) -> OutputExpression<'a> {
    let read = |name| {
        OutputExpression::ReadVar(Box::new_in(ReadVarExpr { name, source_span: None }, &allocator))
    };
    let namespace = source_text
        .and_then(|source| crate::component::signal_debug_name::namespace_of_read(source, id.span));
    match namespace {
        Some(namespace) => read_member_path(
            allocator,
            read(Ident::from(allocator.alloc_str(&namespace))),
            &[id.name],
        ),
        None => read(id.name),
    }
}

/// The value a DI token's type name refers to, as written: `Foo` → `Foo`,
/// `ns.one.One` → `ns.one.One`. `this` has no value: `None`.
///
/// It has no source span: ngtsc clones the name, and TypeScript maps no clone.
///
/// Mirrors `entityNameToValue` in
/// `packages/compiler-cli/src/ngtsc/reflection/src/type_to_value.ts`.
pub fn type_name_to_value_expr<'a>(
    allocator: &'a Allocator,
    name: &TSTypeName<'a>,
    source_text: Option<&'a str>,
) -> Option<OutputExpression<'a>> {
    match name {
        TSTypeName::IdentifierReference(id) => Some(identifier_value(allocator, id, source_text)),
        TSTypeName::QualifiedName(qualified) => {
            let receiver = type_name_to_value_expr(allocator, &qualified.left, source_text)?;
            Some(OutputExpression::ReadProp(Box::new_in(
                ReadPropExpr {
                    receiver: Box::new_in(receiver, &allocator),
                    name: qualified.right.name,
                    optional: false,
                    source_span: None,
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
