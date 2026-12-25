//! The check file of a source file, as the type checker gets it.
//!
//! The data of `ShimTypeCheckingData` and `FileTypeCheckingData` of `@angular/compiler-cli`,
//! `src/ngtsc/typecheck/src/checker.ts`.

use std::sync::Arc;

use oxc_angular_binder::offsets::SourceRange;
use oxc_angular_project::ids::{ClassId, FileId};

use super::diagnostics::Diagnostic;
use super::reference_emit_environment::FatalError;

/// The check file of a source file.
#[derive(Clone, Debug)]
pub struct CheckFile {
    /// The source file.
    pub source: FileId,
    /// The path: [`shim_for`](super::shim::shim_for) that of the source.
    pub path: String,
    /// The text.
    pub text: String,
    /// Whether the text starts with a copy of the source.
    pub has_copied_source: bool,
    /// Whether code was written into a source file for it (`hasInlines`).
    pub has_inlines: bool,
    /// The directives that need a type constructor at the end of their file
    /// ([`added_type_ctors`](super::project::added_type_ctors)).
    pub added_type_ctors: Vec<ClassId>,
    /// The classes, in the order in which they were added.
    pub blocks: Vec<Block>,
    /// What the generation of the blocks found (`genesisDiagnostics`).
    pub genesis: Vec<Diagnostic>,
    /// The first thing that ngtsc would have stopped for. Without the block that it was in, the
    /// text is still valid.
    pub error: Option<(ClassId, FatalError)>,
}

/// A class of a check file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Block {
    /// The class.
    pub class: ClassId,
    /// The unique identifier of the class in its file: `tcb1`. It is in a comment before the block.
    pub id: String,
    /// Whether the check file or the source file has a block for it. If not,
    /// [`CheckFile::genesis`] or [`CheckFile::error`] says why.
    pub is_checked: bool,
    /// Whether ngtsc writes the block into a source with `@ts-nocheck`. TypeScript reports nothing
    /// about the types in such a file, but this block is in the check file, which it does check.
    pub is_silent: bool,
}

/// Where the template and the host bindings of a [`Block`] are, for who reports diagnostics
/// (`DirectiveSourceManager` of `source.ts`).
#[derive(Clone, Debug)]
pub struct BlockSource {
    /// The template. `None` if only the host bindings are checked.
    pub template: Option<TemplateMapping>,
    /// Whether the host bindings are checked. They are always in the source file.
    pub has_host_bindings: bool,
    /// The errors of the template's parser (`templateParsingDiagnostics`).
    pub parse_errors: Vec<TemplateParseError>,
}

/// Where a template is (`TemplateSourceMapping`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TemplateMapping {
    /// In a string of the source file, position by position.
    Direct,
    /// It is the value of an expression in the source file, and has positions of its own.
    Indirect {
        /// The template.
        text: Arc<str>,
        /// The expression of `template`.
        node: SourceRange,
    },
    /// In a file of its own.
    External {
        /// The file.
        file: FileId,
        /// The template.
        text: Arc<str>,
        /// The expression of `templateUrl`.
        node: SourceRange,
    },
}

/// An error of a template's parser. Upstream reports it with the code 5002, and one without a length
/// as one of length 1.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateParseError {
    /// The place in the text that the mapping of the template says.
    pub span: SourceRange,
    /// The message.
    pub message: String,
}
