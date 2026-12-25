//! The messages that TypeScript 7 leaves out.
//!
//! If something has not all properties of what is expected, the error says which ones are missing, and
//! up to TypeScript 6 that explains another message, such as "Argument of type 'Event' is not
//! assignable to parameter of type 'MouseEvent'." with the code 2345. TypeScript 7 only has the
//! explanation, with its own code, 2739 to 2741, unless the types in the two are not the same. The
//! same is so for what is read-only. This adds the first message again.

use tsrs_ast::{Diagnostic, Kind, Node, SourceFile, new_diagnostic_chain};
use tsrs_astnav::get_token_at_position;
use tsrs_core::{P, TextRange};
use tsrs_diagnostics::{
    ARGUMENT_OF_TYPE_0_IS_NOT_ASSIGNABLE_TO_PARAMETER_OF_TYPE_1, Message,
    THE_THIS_CONTEXT_OF_TYPE_0_IS_NOT_ASSIGNABLE_TO_METHOD_S_THIS_OF_TYPE_1,
    TYPE_0_DOES_NOT_SATISFY_THE_CONSTRAINT_1, TYPE_0_DOES_NOT_SATISFY_THE_EXPECTED_TYPE_1,
};
use tsrs_scanner::get_error_range_for_node;

/// "Type 'A' is missing the following properties from type 'B': a, b"
const MISSING_PROPERTIES: i32 = 2739;
/// "Type 'A' is missing the following properties from type 'B': a, b, c, d, and 2 more."
const MANY_MISSING_PROPERTIES: i32 = 2740;
/// "Property 'a' is missing in type 'A' but required in type 'B'."
const MISSING_PROPERTY: i32 = 2741;
/// "The type 'A' is 'readonly' and cannot be assigned to the mutable type 'B'."
const READONLY: i32 = 4104;

/// Gives a diagnostic of a file the message that it has with TypeScript 6.
pub fn with_head(file: P<SourceFile>, diagnostic: P<Diagnostic>) -> P<Diagnostic> {
    let args = diagnostic.message_args();
    let (source, target) = match (diagnostic.code(), args) {
        (MISSING_PROPERTIES | MANY_MISSING_PROPERTIES | READONLY, [source, target, ..])
        | (MISSING_PROPERTY, [_, source, target, ..]) => (source, target),
        _ => return diagnostic,
    };
    let Some(range) = diagnostic.loc().filter(|_| diagnostic.file() == Some(file)) else {
        return diagnostic;
    };
    match head_at(file, range) {
        Some(message) => new_diagnostic_chain(diagnostic, message, &[source, target]),
        None => diagnostic,
    }
}

/// The message for a node that does not fit where it is, if it is not simply that a type is not
/// assignable to another one.
fn head_at(file: P<SourceFile>, range: TextRange) -> Option<&'static Message> {
    let is_reported = |node: P<Node>| {
        let own = get_error_range_for_node(file, node);
        (own.pos(), own.end()) == (range.pos(), range.end())
    };
    let start = range.pos().source_offset()?;
    let mut node = get_token_at_position(file, start);
    if node.kind() == Kind::SatisfiesKeyword {
        node = node.parent()?;
    } else if let Some(parent) = node.parent()
        && parent.kind() == Kind::SatisfiesExpression
        && is_reported(parent)
    {
        node = parent;
    }
    if node.kind() == Kind::SatisfiesExpression && is_reported(node) {
        return Some(&TYPE_0_DOES_NOT_SATISFY_THE_EXPECTED_TYPE_1);
    }
    while let Some(parent) = node.parent() {
        if is_reported(node)
            && let Some(message) = head_in(parent, node)
        {
            return Some(message);
        }
        if get_error_range_for_node(file, parent).pos().source_offset()? < start {
            break;
        }
        node = parent;
    }
    None
}

/// The message for a node in its parent.
fn head_in(parent: P<Node>, node: P<Node>) -> Option<&'static Message> {
    if parent.kind() == Kind::ParenthesizedExpression {
        // An argument is reported without its parentheses.
        return head_in(parent.parent()?, parent).filter(|&message| {
            std::ptr::eq(
                message,
                &raw const ARGUMENT_OF_TYPE_0_IS_NOT_ASSIGNABLE_TO_PARAMETER_OF_TYPE_1,
            )
        });
    }
    let is_call = |node: P<Node>| {
        // The options of `import()` are not checked like those of a function.
        node.kind() == Kind::CallExpression
            && node.expression().is_some_and(|callee| callee.kind() != Kind::ImportKeyword)
    };
    let kind = parent.kind();
    let is_argument = (is_call(parent) || kind == Kind::NewExpression)
        && parent.arguments().contains(&node)
        || kind == Kind::TemplateSpan
            && parent.parent()?.parent()?.kind() == Kind::TaggedTemplateExpression;
    if is_argument {
        return Some(&ARGUMENT_OF_TYPE_0_IS_NOT_ASSIGNABLE_TO_PARAMETER_OF_TYPE_1);
    }
    let is_type_argument = match kind {
        Kind::TypeParameter => parent.as_type_parameter_declaration().default_type() == Some(node),
        Kind::CallExpression
        | Kind::NewExpression
        | Kind::TaggedTemplateExpression
        | Kind::TypeReference
        | Kind::ExpressionWithTypeArguments
        | Kind::TypeQuery
        | Kind::ImportType => parent.type_arguments().contains(&node),
        _ => false,
    };
    if is_type_argument {
        return Some(&TYPE_0_DOES_NOT_SATISFY_THE_CONSTRAINT_1);
    }
    let is_object = matches!(kind, Kind::PropertyAccessExpression | Kind::ElementAccessExpression)
        && parent.expression() == Some(node)
        && parent.parent().is_some_and(|call| is_call(call) && call.expression() == Some(parent));
    is_object.then_some(&THE_THIS_CONTEXT_OF_TYPE_0_IS_NOT_ASSIGNABLE_TO_METHOD_S_THIS_OF_TYPE_1)
}
