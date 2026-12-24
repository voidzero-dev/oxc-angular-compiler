//! From a position in type-check code to the span of the template that it is about.
//!
//! Ports the reading half of `ngtsc/typecheck/src/comments.ts`, and of
//! `ngtsc/typecheck/src/tcb_util.ts` what maps positions. Type-check code carries the span of an
//! expression in a trailing `/*start,end*/` comment, and the id of its class in the comment in
//! front of the `_tcbN` function.
//!
//! The nodes and positions here are those of tsrs, in bytes; the numbers in the comments are
//! positions in the template's file, in UTF-16 units.

use oxc_angular_binder::offsets::SourceRange;
use tsrs_ast::{Kind, Node, SourceFile, is_function_declaration, is_if_statement};
use tsrs_core::P;
use tsrs_scanner::{get_leading_comment_ranges, get_trailing_comment_ranges};

/// `IGNORE_FOR_DIAGNOSTICS_MARKER`.
const IGNORE_FOR_DIAGNOSTICS_MARKER: &str = "D:ignore";
/// `HOST_BINDING_GUARD_COMMENT_TEXT` (`compiler/src/typecheck/host_bindings.ts`).
const HOST_BINDING_GUARD_COMMENT_TEXT: &str = "hostBindingsBlockGuard";

fn comment_text(text: &'static str, start: u32, end: u32) -> &'static str {
    // An unterminated comment, as `ngtypecheck.ts` files never have, is at least `/*`.
    let start = start as usize + 2;
    text.get(start..(end as usize).saturating_sub(2).max(start)).unwrap_or_default()
}

/// The texts of the `/*…*/` comments that trail `node`.
pub fn trailing_comments(node: P<Node>, file: P<SourceFile>) -> impl Iterator<Item = &'static str> {
    let text = file.text();
    node.end()
        .source_offset()
        .into_iter()
        .flat_map(|end| get_trailing_comment_ranges(text, end))
        .filter(|comment| comment.kind == Kind::MultiLineCommentTrivia)
        .map(|comment| comment_text(text, comment.pos(), comment.end()))
}

/// Matches a comment with `/^(\d+),(\d+)$/`.
pub fn parse_span_comment(comment: &str) -> Option<SourceRange> {
    let (start, end) = comment.split_once(',')?;
    let number = |text: &str| {
        text.bytes().all(|byte| byte.is_ascii_digit()).then(|| text.parse().ok()).flatten()
    };
    Some(SourceRange { start: number(start)?, end: number(end)? })
}

/// `readSpanComment`: the span that the comments behind a node say.
pub fn read_span_comment(node: P<Node>, file: P<SourceFile>) -> Option<SourceRange> {
    trailing_comments(node, file).find_map(parse_span_comment)
}

/// `hasIgnoreForDiagnosticsMarker`.
pub fn has_ignore_for_diagnostics_marker(node: P<Node>, file: P<SourceFile>) -> bool {
    trailing_comments(node, file).any(|comment| comment == IGNORE_FOR_DIAGNOSTICS_MARKER)
}

/// `SourceLocation`: a span of the template, or of the host bindings, of a class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct SourceLocation {
    /// The id of the class's block, such as `tcb1`.
    pub id: &'static str,
    /// The span.
    pub span: SourceRange,
    /// Whether it is in the host bindings.
    pub in_host_bindings: bool,
}

/// `getTypeCheckId`: the id of the block that a node is in.
pub fn get_type_check_id(
    mut node: P<Node>,
    file: P<SourceFile>,
    is_diagnostic_request: bool,
) -> Option<&'static str> {
    // Walk up to the function declaration of the TCB, the file information is attached there.
    while !is_function_declaration(node) {
        if is_diagnostic_request && has_ignore_for_diagnostics_marker(node, file) {
            // There's an ignore marker on this node, so the diagnostic should not be reported.
            return None;
        }
        // Bail once we have reached the root.
        node = node.parent()?;
    }

    let text = file.text();
    get_leading_comment_ranges(text, node.pos().source_offset()?)
        .find(|comment| comment.kind == Kind::MultiLineCommentTrivia)
        .map(|comment| comment_text(text, comment.pos(), comment.end()))
        .filter(|id| !id.is_empty())
}

/// `isHostBindingsBlockGuard`: `if (true /*hostBindingsBlockGuard*/)`.
fn is_host_bindings_block_guard(node: P<Node>, file: P<SourceFile>) -> bool {
    is_if_statement(node)
        && node
            .expression()
            .filter(|condition| condition.kind() == Kind::ParenthesizedExpression)
            .and_then(|condition| condition.expression())
            .filter(|keyword| keyword.kind() == Kind::TrueKeyword)
            .is_some_and(|keyword| {
                trailing_comments(keyword, file)
                    .any(|comment| comment == HOST_BINDING_GUARD_COMMENT_TEXT)
            })
}

/// `isInHostBindingTcb`.
fn is_in_host_binding_tcb(node: P<Node>, file: P<SourceFile>) -> bool {
    std::iter::successors(Some(node), |node| node.parent())
        .take_while(|&node| !is_function_declaration(node))
        .any(|node| is_host_bindings_block_guard(node, file))
}

/// `getSourceMapping` with `findSourceLocation`: what a position (in bytes) in type-check code is
/// about.
pub fn get_source_location(
    file: P<SourceFile>,
    position: u32,
    is_diagnostics_request: bool,
) -> Option<SourceLocation> {
    let token = tsrs_astnav::get_token_at_position(file, position);

    // Search for comments until the TCB's function declaration is encountered.
    for node in std::iter::successors(Some(token), |node| node.parent())
        .take_while(|&node| !is_function_declaration(node))
    {
        if is_diagnostics_request && has_ignore_for_diagnostics_marker(node, file) {
            // There's an ignore marker on this node, so the diagnostic should not be reported.
            return None;
        }
        if let Some(span) = read_span_comment(node, file) {
            // Once the positional information has been extracted, search further up the TCB to
            // extract the unique id that is attached with the TCB's function declaration.
            let id = get_type_check_id(node, file, is_diagnostics_request)?;
            let in_host_bindings = is_in_host_binding_tcb(token, file);
            return Some(SourceLocation { id, span, in_host_bindings });
        }
    }
    None
}

#[cfg(test)]
mod tests {
    use super::{SourceRange, parse_span_comment};

    #[test]
    fn reads_spans() {
        assert_eq!(parse_span_comment("4,10"), Some(SourceRange { start: 4, end: 10 }));
        for comment in
            ["", ",", "4", "4,", ",4", "4,10,", " 4,10", "-4,10", "T:DIR", "4,99999999999"]
        {
            assert_eq!(parse_span_comment(comment), None, "{comment}");
        }
    }
}
