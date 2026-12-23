//! Ported from `@angular/compiler`, `src/typecheck/comments.ts`.

/// Used to identify what type the comment is.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum CommentTriviaType {
    /// An instruction about diagnostics.
    Diagnostic,
    /// The identifier of an expression.
    ExpressionTypeIdentifier,
}

impl CommentTriviaType {
    /// The text in the comment.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Diagnostic => "D",
            Self::ExpressionTypeIdentifier => "T",
        }
    }
}

/// Identifies what the TCB expression is for (for example, a directive declaration).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum ExpressionIdentifier {
    /// The declaration of a directive.
    Directive,
    /// The declaration of a host directive.
    HostDirective,
    /// The place where the members of the component can be completed.
    ComponentCompletion,
    /// The `$event` parameter.
    EventParameter,
    /// The type of a variable, which stands for its expression.
    VariableAsExpression,
}

impl ExpressionIdentifier {
    /// The text in the comment.
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Directive => "DIR",
            Self::HostDirective => "HOSTDIR",
            Self::ComponentCompletion => "COMPCOMP",
            Self::EventParameter => "EP",
            Self::VariableAsExpression => "VAE",
        }
    }
}
