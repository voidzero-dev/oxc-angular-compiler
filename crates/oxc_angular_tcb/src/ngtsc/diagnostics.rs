//! The errors that a check file has before TypeScript sees it.
//!
//! Stands for `makeTemplateDiagnostic` of `@angular/compiler-cli`,
//! `src/ngtsc/typecheck/diagnostics/src/diagnostic.ts`. Here a diagnostic says what upstream's
//! function gets; who reports it finds the file with the [`Block`](super::check_file::Block).

use oxc_angular_binder::offsets::SourceRange;
use oxc_angular_project::ids::FileId;

/// `ErrorCode`, as far as the type checker has errors of its own. ngtsc reports a code as `-99`
/// followed by its digits.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[expect(missing_docs, reason = "the names of upstream")]
pub enum ErrorCode {
    /// An error whose code was lost: ngtsc reports it as `-99`.
    None = 0,
    MissingNamedTemplateDependency = 2024,
    IncorrectNamedTemplateDependencyType = 2025,
    ImportGenerationFailure = 3004,
    TemplateParseError = 5002,
    SchemaInvalidElement = 8001,
    SchemaInvalidAttribute = 8002,
    MissingReferenceTarget = 8003,
    MissingPipe = 8004,
    DuplicateVariableDeclaration = 8006,
    SplitTwoWayBinding = 8007,
    MissingRequiredInputs = 8008,
    IllegalForLoopTrackAccess = 8009,
    InaccessibleDeferredTriggerElement = 8010,
    ControlFlowPreventingContentProjection = 8011,
    DeferredPipeUsedEagerly = 8012,
    DeferredDirectiveUsedEagerly = 8013,
    IllegalLetWrite = 8015,
    LetUsedBeforeDefinition = 8016,
    ConflictingLetDeclaration = 8017,
    UnclaimedDirectiveBinding = 8018,
    DeferImplicitTriggerMissingPlaceholder = 8019,
    DeferImplicitTriggerInvalidPlaceholder = 8020,
    FormFieldUnsupportedBinding = 8022,
    MultipleMatchingComponents = 8023,
    ConflictingHostDirectiveBinding = 8024,
    UnclaimedEventBinding = 8030,
    InlineTcbRequired = 8900,
    SuggestSuboptimalTypeInference = 10002,
}

/// `ts.DiagnosticCategory`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Category {
    /// A warning.
    Warning,
    /// An error.
    Error,
    /// A suggestion. ngtsc shows it like a warning.
    Suggestion,
}

/// What the positions of a [`Diagnostic`] are positions in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Source {
    /// The template: the source file, the text of the template, or its file (`SourceMapping`).
    Template,
    /// The source file, for host bindings.
    HostBindings,
    /// The source file, for an error of the class itself.
    Class,
}

/// An error in a template or in host bindings (`TemplateDiagnostic`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Diagnostic {
    /// The place of the class in [`CheckFile::blocks`](super::check_file::CheckFile::blocks).
    pub block: u32,
    /// The code.
    pub code: ErrorCode,
    /// The category.
    pub category: Category,
    /// The message. The messages of a chain are on lines of their own, each two spaces further in.
    pub message: String,
    /// What `span` is in.
    pub source: Source,
    /// The place, in UTF-16 units.
    pub span: SourceRange,
    /// Other places that explain it.
    pub related: Vec<RelatedMessage>,
}

/// A place that explains a [`Diagnostic`].
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RelatedMessage {
    /// The message.
    pub text: String,
    /// The place, in UTF-16 units.
    pub span: SourceRange,
    /// The file. `None` is that of the diagnostic.
    ///
    /// For a second declaration of a variable, upstream says the source file, even if the template
    /// has a file of its own and the place is in that. It is [`RelatedFile::Source`] then.
    pub file: Option<RelatedFile>,
}

/// The file of a [`RelatedMessage`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RelatedFile {
    /// The file of the class that the block is for.
    Source,
    /// The file of a directive.
    File(FileId),
}
