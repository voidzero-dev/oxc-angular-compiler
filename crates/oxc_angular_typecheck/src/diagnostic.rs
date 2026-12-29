//! A diagnostic that has no ties to the program it came from.
//!
//! The counterpart of `ts.Diagnostic`, with the additions of ngtsc's `TemplateDiagnostic`
//! (`ngtsc/typecheck/api/api.ts`), and what `ngtsc/diagnostics/src/{error,util}.ts` does with them.

use std::cmp::Ordering;
use std::sync::Arc;

use tsrs_core::P;

use crate::library::TypeScriptVersion;
use crate::older_messages::use_message_of;
use crate::source_text::SourceText;

/// `ts.DiagnosticCategory`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum Category {
    /// A warning.
    Warning = 0,
    /// An error.
    Error = 1,
    /// A suggestion.
    Suggestion = 2,
    /// Neither: ngc does not print these.
    Message = 3,
}

impl Category {
    /// `ts.diagnosticCategoryName`, as it is printed.
    pub fn name(self) -> &'static str {
        match self {
            Self::Warning => "warning",
            Self::Error => "error",
            Self::Suggestion => "suggestion",
            Self::Message => "message",
        }
    }
}

impl From<tsrs_diagnostics::Category> for Category {
    fn from(category: tsrs_diagnostics::Category) -> Self {
        match category {
            tsrs_diagnostics::Category::Warning => Self::Warning,
            tsrs_diagnostics::Category::Error => Self::Error,
            tsrs_diagnostics::Category::Suggestion => Self::Suggestion,
            tsrs_diagnostics::Category::Message => Self::Message,
        }
    }
}

/// `ts.DiagnosticMessageChain`: a message, and the messages that explain it.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub struct MessageChain {
    /// The message.
    pub text: String,
    /// What explains it, printed one level further in.
    pub next: Vec<MessageChain>,
}

impl MessageChain {
    /// `ts.flattenDiagnosticMessageText`.
    pub fn flatten(&self, new_line: &str) -> String {
        fn append(out: &mut String, message: &MessageChain, new_line: &str, depth: usize) {
            if depth > 0 {
                out.push_str(new_line);
                out.extend(std::iter::repeat_n("  ", depth));
            }
            out.push_str(&message.text);
            for next in &message.next {
                append(out, next, new_line, depth + 1);
            }
        }
        let mut out = String::new();
        append(&mut out, self, new_line, 0);
        out
    }

    /// The message whose [`flatten`](Self::flatten) with `\n` is `text`: each line that is further in
    /// explains the one before it.
    pub fn from_flattened(text: &str) -> Self {
        fn append(message: &mut MessageChain, line: &str) {
            match (line.strip_prefix("  "), message.next.last_mut()) {
                (Some(line), Some(last)) if line.starts_with("  ") => append(last, line),
                (Some(line), _) => message.next.push(line.into()),
                (None, Some(last)) => append(last, line),
                (None, None) => {
                    message.text.push('\n');
                    message.text.push_str(line);
                }
            }
        }
        let mut lines = text.split('\n');
        let mut message = Self::from(lines.next().unwrap_or_default());
        for line in lines {
            append(&mut message, line);
        }
        message
    }
}

impl From<String> for MessageChain {
    fn from(text: String) -> Self {
        Self { text, next: Vec::new() }
    }
}

impl From<&str> for MessageChain {
    fn from(text: &str) -> Self {
        text.to_string().into()
    }
}

/// A place in a file. Positions are UTF-16 units.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Location {
    /// The file or template.
    pub file: Arc<SourceText>,
    /// Where it starts.
    pub start: u32,
    /// How long it is.
    pub length: u32,
}

impl Location {
    /// The place between two positions.
    pub fn new(file: &Arc<SourceText>, start: u32, end: u32) -> Self {
        Self { file: Arc::clone(file), start, length: end.saturating_sub(start) }
    }
}

/// `ts.DiagnosticRelatedInformation`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelatedInformation {
    /// The code; ngtsc uses 0.
    pub code: i32,
    /// The category.
    pub category: Category,
    /// Where it points, if anywhere.
    pub location: Option<Location>,
    /// The message.
    pub message: MessageChain,
}

/// The program that a diagnostic comes from (`ts.Diagnostic.source`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Source {
    /// TypeScript, which leaves it out.
    TypeScript,
    /// ngtsc.
    Ngtsc,
    /// The driver, for errors that end the compilation (`angular`).
    Angular,
}

/// `ts.Diagnostic`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// The code of TypeScript, or [`ng_error_code`] of the code of ngtsc.
    pub code: i32,
    /// The category.
    pub category: Category,
    /// Where it points; an error of the configuration points nowhere.
    pub location: Option<Location>,
    /// The message.
    pub message: MessageChain,
    /// Other places that explain it.
    pub related: Vec<RelatedInformation>,
    /// Who reports it.
    pub source: Source,
    /// The id of the block that it comes from, such as `tcb1` (`TemplateDiagnostic.typeCheckId`).
    pub type_check_id: Option<String>,
}

/// What [`ng_error_code`] makes `-99` of, which is no code of ngtsc.
pub const NO_CODE: u32 = 0;

/// `ngErrorCode`: `8001` becomes `-998001`, so that no code of TypeScript is the same.
pub const fn ng_error_code(code: u32) -> i32 {
    if code == NO_CODE {
        return -99;
    }
    let mut shift = 10;
    while shift <= code {
        shift *= 10;
    }
    -((99 * shift + code).cast_signed())
}

/// `absoluteErrorCodeFromDiagnosticCode`: the code of ngtsc, unless the code is TypeScript's.
pub fn ng_code(code: i32) -> Option<u32> {
    if code >= 0 {
        return None;
    }
    code.unsigned_abs().to_string().strip_prefix("99")?.parse().ok()
}

/// `replaceTsWithNgInErrors` for one code: how a code is printed.
pub fn code_text(code: i32) -> String {
    match ng_code(code) {
        Some(code) => format!("NG{code}"),
        None => format!("TS{code}"),
    }
}

impl Diagnostic {
    /// A diagnostic without a place.
    pub fn global(code: i32, category: Category, message: impl Into<MessageChain>) -> Self {
        Self {
            code,
            category,
            location: None,
            message: message.into(),
            related: Vec::new(),
            source: if code < 0 { Source::Ngtsc } else { Source::TypeScript },
            type_check_id: None,
        }
    }

    /// Whether it is an error.
    pub fn is_error(&self) -> bool {
        self.category == Category::Error
    }
}

/// Finds the [`SourceText`] of a file of the program.
pub trait SourceTexts {
    /// The text of `file`. It has to be the same one each time.
    fn source_text(&self, file: P<tsrs_ast::SourceFile>) -> Arc<SourceText>;

    /// The version of TypeScript whose messages the errors have.
    fn typescript_version(&self) -> TypeScriptVersion;
}

fn location_of(
    diagnostic: &tsrs_ast::Diagnostic,
    texts: &(impl SourceTexts + ?Sized),
) -> Option<Location> {
    let file = texts.source_text(diagnostic.file()?);
    let start = file.utf16_of_checked(diagnostic.pos()?);
    let end = file.utf16_of_checked(diagnostic.end()?);
    Some(Location::new(&file, start, end))
}

/// The message of a diagnostic of tsrs with its chain.
pub fn message_of(diagnostic: &tsrs_ast::Diagnostic) -> MessageChain {
    MessageChain {
        text: diagnostic.localize(),
        next: diagnostic.message_chain().iter().map(|next| message_of(next)).collect(),
    }
}

/// The related information of a diagnostic of tsrs.
pub fn related_of(
    diagnostic: &tsrs_ast::Diagnostic,
    texts: &(impl SourceTexts + ?Sized),
) -> Vec<RelatedInformation> {
    diagnostic
        .related_information()
        .iter()
        .map(|related| {
            let mut location = location_of(related, texts);
            // "The parser expected to find a '}' to match the '{' token here." In TypeScript 6 it is
            // at the token, in 7 it is in front of it.
            if let (1007, Some(location)) = (related.code(), &mut location) {
                location.length = 1;
            }
            RelatedInformation {
                code: related.code(),
                category: related.category().into(),
                location,
                message: message_of(related),
            }
        })
        .collect()
}

/// Copies a diagnostic of tsrs out of its program.
pub fn from_tsrs(
    diagnostic: &tsrs_ast::Diagnostic,
    texts: &(impl SourceTexts + ?Sized),
) -> Diagnostic {
    let mut result = Diagnostic {
        code: diagnostic.code(),
        category: diagnostic.category().into(),
        location: location_of(diagnostic, texts),
        message: message_of(diagnostic),
        related: related_of(diagnostic, texts),
        source: Source::TypeScript,
        type_check_id: None,
    };
    use_message_of(texts.typescript_version(), &mut result);
    result
}

/// `compareMessageText` and `compareMessageChain`: of two messages with the same text, the one
/// with more explanations comes first.
fn compare_messages(a: &MessageChain, b: &MessageChain) -> Ordering {
    a.text.cmp(&b.text).then_with(|| b.next.len().cmp(&a.next.len())).then_with(|| {
        a.next
            .iter()
            .zip(&b.next)
            .map(|(a, b)| compare_messages(a, b))
            .find(|order| order.is_ne())
            .unwrap_or(Ordering::Equal)
    })
}

/// `compareDiagnosticsSkipRelatedInformation`: diagnostics without a file first, then by file
/// name, place, code and text.
pub fn compare(a: &Diagnostic, b: &Diagnostic) -> Ordering {
    fn place(diagnostic: &Diagnostic) -> Option<(&str, u32, u32)> {
        let location = diagnostic.location.as_ref()?;
        Some((&location.file.name, location.start, location.length))
    }
    place(a)
        .cmp(&place(b))
        .then_with(|| a.code.cmp(&b.code))
        .then_with(|| compare_messages(&a.message, &b.message))
}

/// `ts.sortAndDeduplicateDiagnostics`. Of two diagnostics that only differ in their related
/// information, the one with more of it is kept.
pub fn sort_and_deduplicate(diagnostics: &mut Vec<Diagnostic>) {
    diagnostics.sort_by(|a, b| compare(a, b).then_with(|| b.related.len().cmp(&a.related.len())));
    diagnostics.dedup_by(|b, a| compare(a, b) == Ordering::Equal);
}

#[cfg(test)]
mod tests {
    use super::{MessageChain, NO_CODE, code_text, ng_error_code};

    #[test]
    fn finds_the_parts_of_a_flattened_message() {
        let text = "one\ntwo\n  a\n    b\n    c\n  d\ne";
        let message = MessageChain::from_flattened(text);
        assert_eq!(message.text, "one\ntwo");
        assert_eq!(message.next.iter().map(|it| it.next.len()).collect::<Vec<_>>(), [2, 0]);
        assert_eq!(message.flatten("\n"), text);
    }

    #[test]
    fn numbers_the_codes_of_ngtsc() {
        assert_eq!(ng_error_code(8001), -998_001);
        assert_eq!(ng_error_code(1), -991);
        assert_eq!(ng_error_code(11001), -9_911_001);
        assert_eq!(ng_error_code(998_001), -99_998_001);
        assert_eq!(code_text(-998_001), "NG8001");
        assert_eq!(code_text(ng_error_code(NO_CODE)), "TS-99");
        assert_eq!(code_text(-9_911_001), "NG11001");
        assert_eq!(code_text(2322), "TS2322");
    }
}
