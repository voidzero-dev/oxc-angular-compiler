//! Ported from `@angular/compiler`, `src/typecheck/ops/base.ts`.

use super::boundary::TcbBoundaryOp;
use super::codegen::TcbIdentifier;
use super::completions::TcbComponentContextCompletionOp;
use super::content_projection::TcbControlFlowContentProjectionOp;
use super::context::Context;
use super::directive_constructor::{TcbDirectiveCtorCircularFallbackOp, TcbDirectiveCtorOp};
use super::directive_type::TcbDirectiveTypeOp;
use super::element::TcbElementOp;
use super::events::{TcbDirectiveOutputsOp, TcbUnclaimedOutputsOp};
use super::expression::{TcbConditionOp, TcbExpressionOp};
use super::for_block::TcbForOfOp;
use super::host::TcbHostElementOp;
use super::if_block::TcbIfBlockOp;
use super::inputs::{TcbDirectiveInputsOp, TcbUnclaimedInputsOp};
use super::intersection_observer::TcbIntersectionObserverOp;
use super::r#let::TcbLetDeclarationOp;
use super::references::{TcbInvalidReferenceOp, TcbReferenceOp};
use super::schema::TcbDomSchemaCheckerOp;
use super::scope::Scope;
use super::selectorless::TcbComponentNodeOp;
use super::signal_forms::{TcbNativeFieldOp, TcbNativeRadioButtonFieldOp};
use super::switch_block::TcbSwitchOp;
use super::template::{TcbTemplateBodyOp, TcbTemplateContextOp};
use super::variables::{TcbBlockImplicitVariableOp, TcbBlockVariableOp, TcbTemplateVariableOp};

/// A code generation operation that's involved in the construction of a Type Check Block.
///
/// The generation of a TCB is non-linear. Bindings within a template may result in the need to
/// construct certain types earlier than they otherwise would be constructed. That is, if the
/// generation of a TCB for a template is broken down into specific operations (constructing a
/// directive, extracting a variable from a let- operation, etc), then it's possible for operations
/// earlier in the sequence to depend on operations which occur later in the sequence.
///
/// `TcbOp` abstracts the different types of operations which are required to convert a template into
/// a TCB. This allows for two phases of processing for the template, where 1) a linear sequence of
/// `TcbOp`s is generated, and then 2) these operations are executed, not necessarily in linear
/// order.
///
/// Each `TcbOp` may insert statements into the body of the TCB, and also optionally return a
/// `ts.Expression` which can be used to reference the operation's result.
///
/// Upstream's operations hold the context and the scope whose queue they are in. Here they get
/// them when they are executed.
pub(crate) trait TcbOp<'t, 'a>: Sized {
    /// Set to true if this operation can be considered optional. Optional operations are only
    /// executed when depended upon by other operations, otherwise they are disregarded. This allows
    /// for less code to generate, parse and type-check, overall positively contributing to
    /// performance.
    const OPTIONAL: bool;

    fn execute(self, tcb: &mut Context<'_, 't, 'a>, scope: Scope) -> Option<TcbIdentifier>;

    /// Replacement value or operation used while this `TcbOp` is executing (i.e. to resolve
    /// circular references during its execution).
    ///
    /// This is usually a `null!` expression (which asks TS to infer an appropriate type), but
    /// another `TcbOp` can be returned in cases where additional code generation is necessary to
    /// deal with circular references.
    fn circular_fallback(&self) -> QueuedOp<'t, 'a> {
        QueuedOp::Done(Some(TcbIdentifier::CircularFallback))
    }
}

macro_rules! operations {
    ($($name:ident($op:ty),)*) => {
        /// A [`TcbOp`] of any kind.
        pub(crate) enum AnyOp<'t, 'a> {
            $($name($op),)*
        }

        impl<'t, 'a> AnyOp<'t, 'a> {
            pub(crate) fn is_optional(&self) -> bool {
                match self {
                    $(Self::$name(_) => <$op>::OPTIONAL,)*
                }
            }

            pub(crate) fn execute(
                self,
                tcb: &mut Context<'_, 't, 'a>,
                scope: Scope,
            ) -> Option<TcbIdentifier> {
                match self {
                    $(Self::$name(op) => op.execute(tcb, scope),)*
                }
            }

            pub(crate) fn circular_fallback(&self) -> QueuedOp<'t, 'a> {
                match self {
                    $(Self::$name(op) => op.circular_fallback(),)*
                }
            }
        }

        $(impl<'t, 'a> From<$op> for AnyOp<'t, 'a> {
            fn from(op: $op) -> Self {
                Self::$name(op)
            }
        })*
    };
}

operations! {
    BlockImplicitVariable(TcbBlockImplicitVariableOp<'t, 'a>),
    BlockVariable(TcbBlockVariableOp<'t, 'a>),
    Boundary(TcbBoundaryOp<'t, 'a>),
    ComponentContextCompletion(TcbComponentContextCompletionOp),
    ComponentNode(TcbComponentNodeOp<'t, 'a>),
    Condition(TcbConditionOp<'t, 'a>),
    ControlFlowContentProjection(TcbControlFlowContentProjectionOp<'t, 'a>),
    DirectiveCtor(TcbDirectiveCtorOp<'t, 'a>),
    DirectiveCtorCircularFallback(TcbDirectiveCtorCircularFallbackOp<'t>),
    DirectiveInputs(TcbDirectiveInputsOp<'t, 'a>),
    DirectiveOutputs(TcbDirectiveOutputsOp<'t, 'a>),
    DirectiveType(TcbDirectiveTypeOp<'t, 'a>),
    DomSchemaChecker(TcbDomSchemaCheckerOp<'t, 'a>),
    Element(TcbElementOp<'t, 'a>),
    Expression(TcbExpressionOp<'t, 'a>),
    ForOf(TcbForOfOp<'t, 'a>),
    HostElement(TcbHostElementOp<'t, 'a>),
    IfBlock(TcbIfBlockOp<'t, 'a>),
    IntersectionObserver(TcbIntersectionObserverOp<'t, 'a>),
    InvalidReference(TcbInvalidReferenceOp),
    LetDeclaration(TcbLetDeclarationOp<'t, 'a>),
    NativeField(TcbNativeFieldOp<'t, 'a>),
    NativeRadioButtonField(TcbNativeRadioButtonFieldOp<'t, 'a>),
    Reference(TcbReferenceOp<'t, 'a>),
    Switch(TcbSwitchOp<'t, 'a>),
    TemplateBody(TcbTemplateBodyOp<'t, 'a>),
    TemplateContext(TcbTemplateContextOp),
    TemplateVariable(TcbTemplateVariableOp<'t, 'a>),
    UnclaimedInputs(TcbUnclaimedInputsOp<'t, 'a>),
    UnclaimedOutputs(TcbUnclaimedOutputsOp<'t, 'a>),
}

/// An entry of the queue of a scope.
pub(crate) enum QueuedOp<'t, 'a> {
    /// An operation which has yet to be executed.
    Pending(AnyOp<'t, 'a>),
    /// The memoized result of executing the operation.
    Done(Option<TcbIdentifier>),
}
