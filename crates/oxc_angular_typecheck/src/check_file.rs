//! The type-check code of a source file, and what is needed to map its diagnostics back.
//!
//! The data of `FileTypeCheckingData` and `ShimTypeCheckingData` (`ngtsc/typecheck/src/checker.ts`)
//! and of `DirectiveSourceManager` (`ngtsc/typecheck/src/source.ts`), as far as diagnostics need
//! it.

use std::sync::Arc;

use oxc_angular_binder::changes::Changes;
use oxc_angular_binder::offsets::SourceRange;

use crate::diagnostic::Category;
use crate::probe::Candidate;
use crate::source_text::SourceText;

/// The type-check code of a source file.
///
/// ngtsc has two ways to check a class that no other file can name (`InliningMode`). It either
/// writes the block into the source file (`InlineOps`), or it copies the whole source into the
/// type-check file (`CopySourceToTcb`). Both work here: the first with [`inline_source`], the
/// second with [`copied_source`].
///
/// [`inline_source`]: CheckFile::inline_source
/// [`copied_source`]: CheckFile::copied_source
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckFile {
    /// The source file, with its text as it is in the project. Its name is the path of the file.
    pub source: Arc<SourceText>,
    /// The path of the type-check file (`foo.ngtypecheck.ts`).
    pub path: String,
    /// The text of the type-check file.
    pub text: String,
    /// The text of the source file with the blocks and type constructors that ngtsc writes into
    /// it.
    pub inline_source: Option<String>,
    /// Whether the type-check file starts with a copy of the source. Only what is reported in
    /// a block counts then: the rest would be reported twice.
    pub copied_source: bool,
    /// The classes with blocks, in the order in which their data was added.
    pub classes: Vec<CheckedClass>,
    /// What the generation of the blocks found (`genesisDiagnostics`).
    pub genesis: Vec<TemplateFinding>,
    /// What [`crate::template_semantics`] found, class by class.
    pub semantics: Vec<Candidate>,
    /// What the checks of [`crate::extended`] found, class by class.
    pub extended: Vec<Candidate>,
}

/// A class with a type-check block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct CheckedClass {
    /// The id of the block, such as `tcb1`.
    pub id: String,
    /// The name of the class.
    pub name: String,
    /// Where the template is; `None` if only the host bindings are checked.
    pub template: Option<TemplateMapping>,
    /// Whether the host bindings are checked. They are always in the source file.
    pub has_host_bindings: bool,
    /// Whether nothing is reported about the types in the block. See
    /// [`Block::is_silent`](oxc_angular_tcb::ngtsc::check_file::Block::is_silent).
    pub is_silent: bool,
    /// The errors of the template's parser.
    pub parse_errors: Vec<ParseError>,
}

/// `SourceMapping`: where a template is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TemplateMapping {
    /// In a string of the source file, position by position.
    Direct,
    /// In the source file, but its positions do not match, as with an escape sequence or
    /// a constant.
    Indirect(TemplateText),
    /// In a file of its own.
    External(TemplateText),
}

/// A template that has a text of its own.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateText {
    /// The text, with the name that diagnostics show.
    pub text: Arc<SourceText>,
    /// The expression of `template` or `templateUrl` in the source file.
    pub node: SourceRange,
    /// What the version of Angular changed.
    pub changes: Changes,
}

impl TemplateMapping {
    /// The template of `class` in an expression of `source` (`IndirectSourceMapping`).
    pub fn indirect(
        source: &SourceText,
        class: &str,
        template: Arc<str>,
        node: SourceRange,
        changes: Changes,
    ) -> Self {
        let name = format!("{} ({class} template)", source.name);
        let text = Arc::new(SourceText::new(name, template));
        Self::Indirect(TemplateText { text, node, changes })
    }

    /// A template in the file at `url` (`ExternalTemplateSourceMapping`).
    pub fn external(
        url: impl Into<String>,
        template: Arc<str>,
        node: SourceRange,
        changes: Changes,
    ) -> Self {
        let text = Arc::new(SourceText::new(url, template));
        Self::External(TemplateText { text, node, changes })
    }
}

/// An error of the template's parser.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParseError {
    /// Where it is in the template's text, or in the source file for a direct mapping.
    pub span: SourceRange,
    /// The message.
    pub message: String,
}

/// Something wrong in a template that the type checker does not have to be asked for.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateFinding {
    /// The id of the class's block.
    pub id: String,
    /// What `span` is in.
    pub place: FindingPlace,
    /// Where it is in the text of the template, or in the source file.
    pub span: SourceRange,
    /// The category.
    pub category: Category,
    /// The code as `ErrorCode` has it, such as 8004.
    pub code: u32,
    /// The message.
    pub message: String,
    /// Other places that explain it.
    pub related: Vec<RelatedMessage>,
}

/// What the span of a [`TemplateFinding`] is in.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum FindingPlace {
    /// The template, wherever that is.
    Template,
    /// The host bindings, which are always in the source file.
    HostBindings,
    /// The source file, for an error of the class itself.
    Class,
}

/// A place that explains a [`TemplateFinding`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelatedMessage {
    /// The message.
    pub text: String,
    /// The place.
    pub span: SourceRange,
    /// The file, if it is not the one with the template.
    pub file: Option<Arc<SourceText>>,
}

/// Classes by the id of their block.
pub(crate) struct ClassesById<'c>(rustc_hash::FxHashMap<&'c str, &'c CheckedClass>);

impl<'c> ClassesById<'c> {
    pub(crate) fn new(classes: &'c [CheckedClass]) -> Self {
        Self(classes.iter().map(|class| (class.id.as_str(), class)).collect())
    }

    pub(crate) fn get(&self, id: &str) -> Option<&'c CheckedClass> {
        self.0.get(id).copied()
    }
}
