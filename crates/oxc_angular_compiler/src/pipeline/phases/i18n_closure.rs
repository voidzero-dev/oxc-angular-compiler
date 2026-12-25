//! Closure Compiler i18n support.
//!
//! This module provides helpers for generating Closure Compiler compatible i18n code.
//! The Angular compiler generates dual-mode code that supports both:
//! - Closure Compiler's `goog.getMsg()` translation system
//! - The standard `$localize` API
//!
//! The generated code looks like:
//! ```js
//! var i18n_1;
//! if (typeof ngI18nClosureMode !== "undefined" && ngI18nClosureMode) {
//!     /**
//!      * @desc description
//!      * @meaning meaning
//!      */
//!     var MSG_EXTERNAL_XXX = goog.getMsg(
//!         "Some message with {$interpolation}!",
//!         { "interpolation": "\uFFFD0\uFFFD" },
//!         { original_code: { "interpolation": "{{ name }}" } }
//!     );
//!     i18n_1 = MSG_EXTERNAL_XXX;
//! } else {
//!     i18n_1 = $localize`Some message with ${'\uFFFD0\uFFFD'}!`;
//! }
//! ```
//!
//! Ported from Angular's `render3/view/i18n/get_msg_utils.ts` and
//! `template/pipeline/src/phases/i18n_const_collection.ts`.

use oxc_allocator::{Box as AllocBox, Vec as AllocVec};
use oxc_str::Ident;

use crate::i18n::serializer::format_i18n_placeholder_name;
use crate::output::ast::{
    BinaryOperator, BinaryOperatorExpr, DeclareVarStmt, ExpressionStatement, IfStmt,
    InvokeFunctionExpr, JsDocComment, LeadingComment, LiteralExpr, LiteralMapEntry, LiteralMapExpr,
    LiteralValue, OutputExpression, OutputStatement, ReadPropExpr, ReadVarExpr, StmtModifier,
    TypeofExpr,
};
use crate::pipeline::constant_pool::ConstantPool;

/// The value of an i18n message param.
///
/// Most params are string literals, but Angular passes an ICU sub-message by its variable
/// (`{ "icu": i18n_0 }`), and a placeholder shared by several sub-messages as an array of
/// their variables for `ɵɵi18nPostprocess`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum I18nParamExpr {
    /// A string literal, e.g. `"\uFFFD0\uFFFD"`.
    Literal(String),
    /// Another message, e.g. `i18n_0`.
    Message(MessageValue),
    /// An array of messages, e.g. `[i18n_0, i18n_1]`.
    Messages(Vec<MessageValue>),
}

/// What reads a message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum MessageValue {
    /// Its variable: `i18n_0`.
    Variable(String),
    /// A call of the function it was extracted to: `i18n_250()`.
    Function(String),
}

impl MessageValue {
    /// Builds the output expression for this value.
    pub fn to_expr<'a>(&self, allocator: &'a oxc_allocator::Allocator) -> OutputExpression<'a> {
        let (Self::Variable(name) | Self::Function(name)) = self;
        let read_var = OutputExpression::ReadVar(AllocBox::new_in(
            ReadVarExpr { name: Ident::from(allocator.alloc_str(name)), source_span: None },
            &allocator,
        ));
        if matches!(self, Self::Variable(_)) {
            return read_var;
        }
        OutputExpression::InvokeFunction(AllocBox::new_in(
            InvokeFunctionExpr {
                fn_expr: AllocBox::new_in(read_var, &allocator),
                args: AllocVec::new_in(&allocator),
                pure: false,
                optional: false,
                source_span: None,
            },
            &allocator,
        ))
    }
}

impl I18nParamExpr {
    /// Builds the output expression for this value.
    pub fn to_expr<'a>(&self, allocator: &'a oxc_allocator::Allocator) -> OutputExpression<'a> {
        match self {
            Self::Literal(value) => OutputExpression::Literal(AllocBox::new_in(
                LiteralExpr {
                    value: LiteralValue::String(Ident::from(allocator.alloc_str(value))),
                    source_span: None,
                },
                &allocator,
            )),
            Self::Message(message) => message.to_expr(allocator),
            Self::Messages(messages) => {
                let mut entries = AllocVec::new_in(&allocator);
                entries.extend(messages.iter().map(|message| message.to_expr(allocator)));
                OutputExpression::LiteralArray(AllocBox::new_in(
                    crate::output::ast::LiteralArrayExpr { entries, source_span: None },
                    &allocator,
                ))
            }
        }
    }
}

/// Name of the global variable that is used to determine if we use Closure translations.
const NG_I18N_CLOSURE_MODE: &str = "ngI18nClosureMode";

/// Prefix for non-`goog.getMsg` i18n-related vars.
/// Note: the prefix uses lowercase characters intentionally due to a Closure behavior that
/// considers variables like `I18N_0` as constants and throws an error when their value changes.
const TRANSLATION_VAR_PREFIX: &str = "i18n_";

/// Closure variables holding messages must be named `MSG_[A-Z0-9]+`.
const CLOSURE_TRANSLATION_VAR_PREFIX: &str = "MSG_";

/// Creates the closure mode guard expression.
///
/// Generates: `typeof ngI18nClosureMode !== "undefined" && ngI18nClosureMode`
pub fn create_closure_mode_guard<'a>(
    allocator: &'a oxc_allocator::Allocator,
) -> OutputExpression<'a> {
    // typeof ngI18nClosureMode
    let typeof_expr = OutputExpression::Typeof(AllocBox::new_in(
        TypeofExpr {
            expr: AllocBox::new_in(
                OutputExpression::ReadVar(AllocBox::new_in(
                    ReadVarExpr { name: Ident::from(NG_I18N_CLOSURE_MODE), source_span: None },
                    &allocator,
                )),
                &allocator,
            ),
            source_span: None,
        },
        &allocator,
    ));

    // "undefined"
    let undefined_literal = OutputExpression::Literal(AllocBox::new_in(
        LiteralExpr { value: LiteralValue::String(Ident::from("undefined")), source_span: None },
        &allocator,
    ));

    // typeof ngI18nClosureMode !== "undefined"
    let not_undefined = OutputExpression::BinaryOperator(AllocBox::new_in(
        BinaryOperatorExpr {
            operator: BinaryOperator::NotIdentical,
            lhs: AllocBox::new_in(typeof_expr, &allocator),
            rhs: AllocBox::new_in(undefined_literal, &allocator),
            source_span: None,
        },
        &allocator,
    ));

    // ngI18nClosureMode
    let closure_mode_var = OutputExpression::ReadVar(AllocBox::new_in(
        ReadVarExpr { name: Ident::from(NG_I18N_CLOSURE_MODE), source_span: None },
        &allocator,
    ));

    // typeof ngI18nClosureMode !== "undefined" && ngI18nClosureMode
    OutputExpression::BinaryOperator(AllocBox::new_in(
        BinaryOperatorExpr {
            operator: BinaryOperator::And,
            lhs: AllocBox::new_in(not_undefined, &allocator),
            rhs: AllocBox::new_in(closure_mode_var, &allocator),
            source_span: None,
        },
        &allocator,
    ))
}

/// I18n message metadata for JSDoc comments.
pub struct I18nMessageMeta<'a> {
    /// Message description for translators.
    pub description: Option<Ident<'a>>,
    /// Message meaning for disambiguation.
    pub meaning: Option<Ident<'a>>,
}

impl<'a> I18nMessageMeta<'a> {
    /// Creates a new I18n message metadata.
    pub fn new(description: Option<Ident<'a>>, meaning: Option<Ident<'a>>) -> Self {
        Self { description, meaning }
    }
}

/// Creates a JSDoc comment for Closure Compiler.
///
/// Generates:
/// ```js
/// /**
///  * @desc description
///  * @meaning meaning
///  */
/// ```
///
/// Without a description it has `@suppress {msgDescriptions}` instead, which hides Closure
/// Compiler's warning about the missing one.
pub fn create_i18n_jsdoc<'a>(meta: &I18nMessageMeta<'a>) -> LeadingComment<'a> {
    let text = |text: Option<Ident<'a>>| text.filter(|text| !text.is_empty());
    LeadingComment::JSDoc(JsDocComment {
        description: text(meta.description),
        meaning: text(meta.meaning),
    })
}

/// Creates the goog.getMsg() call statements for Closure mode.
///
/// Generates:
/// ```js
/// /**
///  * @desc description
///  * @meaning meaning
///  */
/// var MSG_XXX = goog.getMsg("message", { placeholders }, { original_code: { placeholders } });
/// i18n_X = MSG_XXX;
/// ```
pub fn create_goog_get_msg_statements<'a>(
    allocator: &'a oxc_allocator::Allocator,
    i18n_var_name: &Ident<'a>,
    closure_var_name: &Ident<'a>,
    message_string: &str,
    params: &[(String, I18nParamExpr)],
    placeholder_sources: &[(Ident<'a>, Ident<'a>)],
    meta: &I18nMessageMeta<'a>,
) -> AllocVec<'a, OutputStatement<'a>> {
    let mut statements = AllocVec::new_in(&allocator);

    // Build goog.getMsg arguments
    let mut goog_args = AllocVec::new_in(&allocator);

    // First arg: message string with {$placeholder} format
    let message_str = allocator.alloc_str(message_string);
    goog_args.push(OutputExpression::Literal(AllocBox::new_in(
        LiteralExpr { value: LiteralValue::String(Ident::from(message_str)), source_span: None },
        &allocator,
    )));

    // Second arg: placeholder values object (if any)
    if !params.is_empty() {
        let mut entries = AllocVec::new_in(&allocator);
        let mut sources = AllocVec::new_in(&allocator);
        for (name, value) in params {
            // Format placeholder name to camelCase for Closure
            let formatted_name = format_i18n_placeholder_name(name, true);
            let key = Ident::from(allocator.alloc_str(&formatted_name));
            entries.push(LiteralMapEntry::new(key, value.to_expr(allocator), true));
            if let Some((_, source)) =
                placeholder_sources.iter().find(|(placeholder, _)| placeholder.as_str() == name)
            {
                let source = OutputExpression::Literal(AllocBox::new_in(
                    LiteralExpr { value: LiteralValue::String(*source), source_span: None },
                    &allocator,
                ));
                sources.push(LiteralMapEntry::new(key, source, true));
            }
        }
        let map = |entries| {
            OutputExpression::LiteralMap(AllocBox::new_in(
                LiteralMapExpr { entries, source_span: None },
                &allocator,
            ))
        };
        goog_args.push(map(entries));

        // Third arg: the options, with the template source of each placeholder
        let mut options = AllocVec::new_in(&allocator);
        options.push(LiteralMapEntry::new(Ident::from("original_code"), map(sources), false));
        goog_args.push(map(options));
    }

    // goog.getMsg reference
    let goog_var = OutputExpression::ReadVar(AllocBox::new_in(
        ReadVarExpr { name: Ident::from("goog"), source_span: None },
        &allocator,
    ));
    let goog_get_msg = OutputExpression::ReadProp(AllocBox::new_in(
        ReadPropExpr {
            receiver: AllocBox::new_in(goog_var, &allocator),
            name: Ident::from("getMsg"),
            optional: false,
            source_span: None,
        },
        &allocator,
    ));

    // goog.getMsg(...)
    let goog_call = OutputExpression::InvokeFunction(AllocBox::new_in(
        InvokeFunctionExpr {
            fn_expr: AllocBox::new_in(goog_get_msg, &allocator),
            args: goog_args,
            pure: false,
            optional: false,
            source_span: None,
        },
        &allocator,
    ));

    let leading_comment = Some(create_i18n_jsdoc(meta));

    // var MSG_XXX = goog.getMsg(...)
    statements.push(OutputStatement::DeclareVar(AllocBox::new_in(
        DeclareVarStmt {
            name: closure_var_name.clone(),
            value: Some(goog_call),
            modifiers: StmtModifier::FINAL, // const
            leading_comment,
            source_span: None,
        },
        &allocator,
    )));

    // i18n_X = MSG_XXX
    let i18n_var = OutputExpression::ReadVar(AllocBox::new_in(
        ReadVarExpr { name: i18n_var_name.clone(), source_span: None },
        &allocator,
    ));
    let closure_var = OutputExpression::ReadVar(AllocBox::new_in(
        ReadVarExpr { name: closure_var_name.clone(), source_span: None },
        &allocator,
    ));
    let assignment = OutputExpression::BinaryOperator(AllocBox::new_in(
        BinaryOperatorExpr {
            operator: BinaryOperator::Assign,
            lhs: AllocBox::new_in(i18n_var, &allocator),
            rhs: AllocBox::new_in(closure_var, &allocator),
            source_span: None,
        },
        &allocator,
    ));
    statements.push(OutputStatement::Expression(AllocBox::new_in(
        ExpressionStatement { expr: assignment, source_span: None },
        &allocator,
    )));

    statements
}

/// Creates the $localize assignment statements for non-Closure mode.
///
/// Generates:
/// ```js
/// i18n_X = $localize`message`;
/// ```
pub fn create_localize_statements<'a>(
    allocator: &'a oxc_allocator::Allocator,
    i18n_var_name: &Ident<'a>,
    localized_expr: OutputExpression<'a>,
) -> AllocVec<'a, OutputStatement<'a>> {
    let mut statements = AllocVec::new_in(&allocator);

    // i18n_X = $localize`...`
    let i18n_var = OutputExpression::ReadVar(AllocBox::new_in(
        ReadVarExpr { name: i18n_var_name.clone(), source_span: None },
        &allocator,
    ));
    let assignment = OutputExpression::BinaryOperator(AllocBox::new_in(
        BinaryOperatorExpr {
            operator: BinaryOperator::Assign,
            lhs: AllocBox::new_in(i18n_var, &allocator),
            rhs: AllocBox::new_in(localized_expr, &allocator),
            source_span: None,
        },
        &allocator,
    ));
    // `$localize` may not be declared.
    statements.push(OutputStatement::TsIgnore);
    statements.push(OutputStatement::Expression(AllocBox::new_in(
        ExpressionStatement { expr: assignment, source_span: None },
        &allocator,
    )));

    statements
}

/// Creates the complete translation declaration with dual-mode support.
///
/// Generates:
/// ```js
/// var i18n_X;
/// if (typeof ngI18nClosureMode !== "undefined" && ngI18nClosureMode) {
///     /**
///      * @desc description
///      * @meaning meaning
///      */
///     var MSG_XXX = goog.getMsg("message", { placeholders });
///     i18n_X = MSG_XXX;
/// } else {
///     i18n_X = $localize`message`;
/// }
/// ```
pub fn create_translation_declaration<'a>(
    allocator: &'a oxc_allocator::Allocator,
    i18n_var_name: Ident<'a>,
    closure_var_name: Ident<'a>,
    message_for_closure: &str,
    params: &[(String, I18nParamExpr)],
    placeholder_sources: &[(Ident<'a>, Ident<'a>)],
    localized_expr: OutputExpression<'a>,
    meta: &I18nMessageMeta<'a>,
) -> AllocVec<'a, OutputStatement<'a>> {
    let mut statements = AllocVec::new_in(&allocator);

    // var i18n_X;
    statements.push(OutputStatement::DeclareVar(AllocBox::new_in(
        DeclareVarStmt {
            name: i18n_var_name.clone(),
            value: None,
            modifiers: StmtModifier::NONE, // var (not const)
            leading_comment: None,
            source_span: None,
        },
        &allocator,
    )));

    // Create the if statement
    let guard = create_closure_mode_guard(allocator);
    let true_case = create_goog_get_msg_statements(
        &allocator,
        &i18n_var_name,
        &closure_var_name,
        message_for_closure,
        params,
        placeholder_sources,
        meta,
    );
    let false_case = create_localize_statements(allocator, &i18n_var_name, localized_expr);

    statements.push(OutputStatement::If(AllocBox::new_in(
        IfStmt { condition: guard, true_case, false_case, source_span: None },
        &allocator,
    )));

    statements
}

/// Claims the next i18n variable name (`i18n_0`, `i18n_1`, ...) in `pool`.
///
/// Uses lowercase prefix to avoid Closure treating it as a constant. As in
/// Angular, the count goes through `pool.uniqueName`, so it runs across the
/// classes of a file.
pub fn generate_i18n_var_name<'a>(pool: &mut ConstantPool<'a>) -> Ident<'a> {
    pool.unique_name(TRANSLATION_VAR_PREFIX, true)
}

/// Claims a Closure-compatible variable name for goog.getMsg in `pool`.
///
/// When `use_external_ids` is true, generates: `MSG_EXTERNAL_{sanitized_id}$${suffix}{n}`,
/// counting `suffix`.
/// When `use_external_ids` is false, generates: `MSG_{suffix}{n}`, counting `MSG_{suffix}`.
///
/// Ported from Angular's `i18nGenerateClosureVar`.
pub fn generate_closure_var_name(
    pool: &mut ConstantPool<'_>,
    message_id: Option<&str>,
    file_suffix: &str,
    use_external_ids: bool,
) -> String {
    if use_external_ids {
        let unique_suffix = pool.unique_name(file_suffix, true);
        match message_id {
            Some(id) => {
                let sanitized_id = sanitize_identifier(id);
                format!("{CLOSURE_TRANSLATION_VAR_PREFIX}EXTERNAL_{sanitized_id}$${unique_suffix}")
            }
            // Angular always has an id here; the message is still counted with the others.
            None => format!("{CLOSURE_TRANSLATION_VAR_PREFIX}{unique_suffix}"),
        }
    } else {
        pool.unique_name(&format!("{CLOSURE_TRANSLATION_VAR_PREFIX}{file_suffix}"), true)
            .to_string()
    }
}

/// Sanitizes a string to be used as an identifier.
///
/// Replaces non-alphanumeric characters with underscores.
fn sanitize_identifier(s: &str) -> String {
    use crate::util::lone_surrogate::{Piece, pieces};
    // A stored lone surrogate (`util::lone_surrogate`) is one code unit.
    pieces(s)
        .map(|piece| match piece {
            Piece::Char(c) if c.is_ascii_alphanumeric() => c,
            _ => '_',
        })
        .collect()
}

/// Generates a file-based i18n suffix from a file path.
///
/// Replaces non-alphanumeric characters with underscores and converts to uppercase.
pub fn generate_file_based_i18n_suffix(file_path: &str) -> String {
    file_path
        .encode_utf16()
        .map(|unit| match u8::try_from(unit) {
            Ok(byte) if byte.is_ascii_alphanumeric() => char::from(byte.to_ascii_uppercase()),
            _ => '_',
        })
        .collect::<String>()
        + "_"
}

/// Serializes an i18n message for goog.getMsg format.
///
/// Converts placeholders to `{$placeholderName}` format (camelCase).
pub fn serialize_message_for_closure(message: &str, params: &[(String, String)]) -> String {
    let mut result = message.to_string();

    // Replace escape sequences with Closure placeholder format
    for (name, _value) in params {
        let formatted_name = format_i18n_placeholder_name(name, true);
        let placeholder = format!("{{${formatted_name}}}");
        // The escape sequence format: \uFFFD{index}\uFFFD
        // For now, we keep the original message and just format placeholders
        result = result.replace(&format!("\u{FFFD}{name}\u{FFFD}"), &placeholder);
    }

    result
}
