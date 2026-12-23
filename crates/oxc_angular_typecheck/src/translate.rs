//! From a diagnostic in type-check code to the template position it is about.
//!
//! Ports `ngtsc/typecheck/src/{comments,diagnostics,tcb_util}.ts`: type-check code carries the template span of an
//! expression in a trailing `/*start,end*/` comment, and the id of its component in the comment in front of the
//! `_tcbN` function.

use tsrs_ast::{Diagnostic, Kind, Node, SourceFile, is_function_declaration, is_if_statement};
use tsrs_core::P;
use tsrs_scanner::{get_leading_comment_ranges, get_trailing_comment_ranges};

const IGNORE_MARKER: &str = "D:ignore";
/// Kept in sync with `HOST_BINDING_GUARD_COMMENT_TEXT` (compiler/src/typecheck/host_bindings.ts).
const HOST_BINDING_GUARD: &str = "hostBindingsBlockGuard";

/// Where in which component's template (or host bindings) a type-check position comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TemplateLocation {
    /// `tcb1`, `tcb2`, ...
    pub id: &'static str,
    pub start: u32,
    pub end: u32,
    pub in_host_binding: bool,
}

fn end_of(node: P<Node>) -> Option<u32> {
    node.end().source_offset()
}

fn block_comments_after(file: P<SourceFile>, position: u32) -> impl Iterator<Item = &'static str> {
    let text = file.text();
    get_trailing_comment_ranges(text, position)
        .filter(|comment| comment.kind == Kind::MultiLineCommentTrivia)
        .map(move |comment| &text[comment.pos() as usize + 2..comment.end() as usize - 2])
}

/// `readSpanComment`.
pub fn read_span_comment(node: P<Node>, file: P<SourceFile>) -> Option<(u32, u32)> {
    block_comments_after(file, end_of(node)?).find_map(|comment| {
        let (start, end) = comment.split_once(',')?;
        let digits = |text: &str| !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit());
        if !digits(start) || !digits(end) {
            return None;
        }
        Some((start.parse().ok()?, end.parse().ok()?))
    })
}

/// `hasIgnoreForDiagnosticsMarker`.
fn has_ignore_marker(node: P<Node>, file: P<SourceFile>) -> bool {
    end_of(node)
        .is_some_and(|end| block_comments_after(file, end).any(|comment| comment == IGNORE_MARKER))
}

/// `getTypeCheckId`.
fn type_check_id(node: P<Node>, file: P<SourceFile>, diagnostics: bool) -> Option<&'static str> {
    let mut node = node;
    while !is_function_declaration(node) {
        if diagnostics && has_ignore_marker(node, file) {
            return None;
        }
        node = node.parent()?;
    }
    let text = file.text();
    get_leading_comment_ranges(text, node.pos().source_offset()?)
        .find(|comment| comment.kind == Kind::MultiLineCommentTrivia)
        .map(|comment| &text[comment.pos() as usize + 2..comment.end() as usize - 2])
}

/// `isInHostBindingTcb`.
fn is_in_host_binding_tcb(node: P<Node>, file: P<SourceFile>) -> bool {
    let mut current = Some(node);
    while let Some(node) = current
        && !is_function_declaration(node)
    {
        if is_if_statement(node)
            && let Some(condition) = node.expression()
            && condition.kind() == Kind::ParenthesizedExpression
            && let Some(keyword) = condition.expression()
            && keyword.kind() == Kind::TrueKeyword
            && end_of(keyword).is_some_and(|end| {
                block_comments_after(file, end).any(|comment| comment == HOST_BINDING_GUARD)
            })
        {
            return true;
        }
        current = node.parent();
    }
    false
}

/// `getSourceMapping` + `findSourceLocation`.
pub fn template_location(
    file: P<SourceFile>,
    position: u32,
    diagnostics: bool,
) -> Option<TemplateLocation> {
    let token = tsrs_astnav::get_token_at_position(file, position);
    let mut current = Some(token);
    while let Some(node) = current
        && !is_function_declaration(node)
    {
        if diagnostics && has_ignore_marker(node, file) {
            return None;
        }
        if let Some((start, end)) = read_span_comment(node, file) {
            let id = type_check_id(node, file, diagnostics)?;
            return Some(TemplateLocation {
                id,
                start,
                end,
                in_host_binding: is_in_host_binding_tcb(token, file),
            });
        }
        current = node.parent();
    }
    None
}

/// `shouldReportDiagnostic`: errors that come from how type-check code is written, not from the template.
pub fn should_report(diagnostic: &Diagnostic) -> bool {
    match diagnostic.code() {
        // Unused variables and expressions, and the untyped `$event` parameter.
        6133 | 6199 | 2695 | 7006 => false,
        // Templates may read private members of their own component.
        2341 => !diagnostic.file().zip(diagnostic.pos()).is_some_and(|(file, pos)| {
            let before = &file.text()[..pos as usize];
            before.ends_with("this.") || before.ends_with("(this).")
        }),
        _ => true,
    }
}

/// `translateDiagnostic`: `None` when the diagnostic must not be reported.
pub fn translate(diagnostic: &Diagnostic) -> Option<TemplateLocation> {
    if !should_report(diagnostic) {
        return None;
    }
    template_location(diagnostic.file()?, diagnostic.pos()?, true)
}

/// `flattenDiagnosticMessageText`: the message and its chain, indented by depth.
pub fn message_text(diagnostic: &Diagnostic) -> String {
    fn append(out: &mut String, diagnostic: &Diagnostic, depth: usize) {
        if depth > 0 {
            out.push('\n');
            out.extend(std::iter::repeat_n("  ", depth));
        }
        out.push_str(&diagnostic.localize());
        for &next in diagnostic.message_chain() {
            append(out, &next, depth + 1);
        }
    }
    let mut out = String::new();
    append(&mut out, diagnostic, 0);
    out
}
