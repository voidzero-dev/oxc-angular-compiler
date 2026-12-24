//! Errors of the classes of a project.

use oxc_angular_binder::offsets::SourceRange;

use crate::ids::FileId;

/// An error, with the code and text of upstream's.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// The code as `ErrorCode` has it, such as 2011. ngtsc reports it as -992011.
    pub code: u32,
    /// Whether it is only a warning.
    pub is_warning: bool,
    /// The file.
    pub file: FileId,
    /// The node.
    pub range: SourceRange,
    /// The message. The messages of a chain are on lines of their own, each two spaces further in.
    pub message: String,
    /// Other nodes that explain it.
    pub related: Vec<RelatedInformation>,
}

/// A node that explains a [`Diagnostic`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelatedInformation {
    /// The file.
    pub file: FileId,
    /// The node.
    pub range: SourceRange,
    /// The message.
    pub message: String,
}
