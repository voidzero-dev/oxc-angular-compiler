//! The error codes of ngtsc's diagnostics.
//!
//! Port of `packages/compiler-cli/src/ngtsc/diagnostics/src/{error_code,util}.ts`.
//! A diagnostic of a check that ngtsc also has is made with [`ng_error`] or
//! [`ng_warning`], so that it has the `NGxxxx` code `ngc` prints.

use std::borrow::Cow;

use oxc_diagnostics::OxcDiagnostic;
use oxc_span::Span;

use crate::component::AngularVersion;

macro_rules! error_codes {
    ($($name:ident = $code:literal, $upstream:literal;)*) => {
        /// The code of a diagnostic, as in ngtsc's `ErrorCode` enum.
        #[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
        #[repr(u16)]
        pub enum ErrorCode {
            $(#[doc = concat!("`", $upstream, "`")] $name = $code,)*
        }

        impl ErrorCode {
            /// The code as `ngc` prints it, for example `NG2003`.
            pub const fn as_str(self) -> &'static str {
                match self {
                    $(Self::$name => concat!("NG", stringify!($code)),)*
                }
            }

            /// The code that [`as_str`](Self::as_str) returns `code` for.
            fn from_str(code: &str) -> Option<Self> {
                match code {
                    $(concat!("NG", stringify!($code)) => Some(Self::$name),)*
                    _ => None,
                }
            }
        }
    };
}

error_codes! {
    DecoratorArgNotLiteral = 1001, "DECORATOR_ARG_NOT_LITERAL";
    DecoratorArityWrong = 1002, "DECORATOR_ARITY_WRONG";
    DecoratorNotCalled = 1003, "DECORATOR_NOT_CALLED";
    DecoratorUnexpected = 1005, "DECORATOR_UNEXPECTED";
    DecoratorCollision = 1006, "DECORATOR_COLLISION";
    ValueHasWrongType = 1010, "VALUE_HAS_WRONG_TYPE";
    ValueNotLiteral = 1011, "VALUE_NOT_LITERAL";
    DuplicateDecoratedProperties = 1012, "DUPLICATE_DECORATED_PROPERTIES";
    InitializerApiWithDisallowedDecorator = 1050, "INITIALIZER_API_WITH_DISALLOWED_DECORATOR";
    InitializerApiDecoratorMetadataCollision = 1051, "INITIALIZER_API_DECORATOR_METADATA_COLLISION";
    InitializerApiNoRequiredFunction = 1052, "INITIALIZER_API_NO_REQUIRED_FUNCTION";
    InitializerApiDisallowedMemberVisibility = 1053, "INITIALIZER_API_DISALLOWED_MEMBER_VISIBILITY";
    DuplicateBindingName = 1054, "DUPLICATE_BINDING_NAME";
    IncorrectlyDeclaredOnStaticMember = 1100, "INCORRECTLY_DECLARED_ON_STATIC_MEMBER";
    ComponentMissingTemplate = 2001, "COMPONENT_MISSING_TEMPLATE";
    PipeMissingName = 2002, "PIPE_MISSING_NAME";
    ParamMissingToken = 2003, "PARAM_MISSING_TOKEN";
    DirectiveMissingSelector = 2004, "DIRECTIVE_MISSING_SELECTOR";
    UndecoratedProvider = 2005, "UNDECORATED_PROVIDER";
    DirectiveInheritsUndecoratedCtor = 2006, "DIRECTIVE_INHERITS_UNDECORATED_CTOR";
    UndecoratedClassUsingAngularFeatures = 2007, "UNDECORATED_CLASS_USING_ANGULAR_FEATURES";
    ComponentResourceNotFound = 2008, "COMPONENT_RESOURCE_NOT_FOUND";
    ComponentInvalidShadowDomSelector = 2009, "COMPONENT_INVALID_SHADOW_DOM_SELECTOR";
    ComponentNotStandalone = 2010, "COMPONENT_NOT_STANDALONE";
    ComponentImportNotStandalone = 2011, "COMPONENT_IMPORT_NOT_STANDALONE";
    ComponentUnknownImport = 2012, "COMPONENT_UNKNOWN_IMPORT";
    HostDirectiveInvalid = 2013, "HOST_DIRECTIVE_INVALID";
    HostDirectiveNotStandalone = 2014, "HOST_DIRECTIVE_NOT_STANDALONE";
    HostDirectiveComponent = 2015, "HOST_DIRECTIVE_COMPONENT";
    InjectableInheritsInvalidConstructor = 2016, "INJECTABLE_INHERITS_INVALID_CONSTRUCTOR";
    HostDirectiveUndefinedBinding = 2017, "HOST_DIRECTIVE_UNDEFINED_BINDING";
    HostDirectiveConflictingAlias = 2018, "HOST_DIRECTIVE_CONFLICTING_ALIAS";
    HostDirectiveMissingRequiredBinding = 2019, "HOST_DIRECTIVE_MISSING_REQUIRED_BINDING";
    ConflictingInputTransform = 2020, "CONFLICTING_INPUT_TRANSFORM";
    ComponentInvalidStyleUrls = 2021, "COMPONENT_INVALID_STYLE_URLS";
    ComponentUnknownDeferredImport = 2022, "COMPONENT_UNKNOWN_DEFERRED_IMPORT";
    NonStandaloneNotAllowed = 2023, "NON_STANDALONE_NOT_ALLOWED";
    MissingNamedTemplateDependency = 2024, "MISSING_NAMED_TEMPLATE_DEPENDENCY";
    IncorrectNamedTemplateDependencyType = 2025, "INCORRECT_NAMED_TEMPLATE_DEPENDENCY_TYPE";
    UnsupportedSelectorlessComponentField = 2026, "UNSUPPORTED_SELECTORLESS_COMPONENT_FIELD";
    ComponentAnimationsConflict = 2027, "COMPONENT_ANIMATIONS_CONFLICT";
    ServiceConstructorDi = 2028, "SERVICE_CONSTRUCTOR_DI";
    SymbolNotExported = 3001, "SYMBOL_NOT_EXPORTED";
    ImportCycleDetected = 3003, "IMPORT_CYCLE_DETECTED";
    ImportGenerationFailure = 3004, "IMPORT_GENERATION_FAILURE";
    ConfigFlatModuleNoIndex = 4001, "CONFIG_FLAT_MODULE_NO_INDEX";
    ConfigStrictTemplatesImpliesFullTemplateTypecheck = 4002, "CONFIG_STRICT_TEMPLATES_IMPLIES_FULL_TEMPLATE_TYPECHECK";
    ConfigExtendedDiagnosticsImpliesStrictTemplates = 4003, "CONFIG_EXTENDED_DIAGNOSTICS_IMPLIES_STRICT_TEMPLATES";
    ConfigExtendedDiagnosticsUnknownCategoryLabel = 4004, "CONFIG_EXTENDED_DIAGNOSTICS_UNKNOWN_CATEGORY_LABEL";
    ConfigExtendedDiagnosticsUnknownCheck = 4005, "CONFIG_EXTENDED_DIAGNOSTICS_UNKNOWN_CHECK";
    ConfigEmitDeclarationOnlyUnsupported = 4006, "CONFIG_EMIT_DECLARATION_ONLY_UNSUPPORTED";
    HostBindingParseError = 5001, "HOST_BINDING_PARSE_ERROR";
    TemplateParseError = 5002, "TEMPLATE_PARSE_ERROR";
    NgmoduleInvalidDeclaration = 6001, "NGMODULE_INVALID_DECLARATION";
    NgmoduleInvalidImport = 6002, "NGMODULE_INVALID_IMPORT";
    NgmoduleInvalidExport = 6003, "NGMODULE_INVALID_EXPORT";
    NgmoduleInvalidReexport = 6004, "NGMODULE_INVALID_REEXPORT";
    NgmoduleModuleWithProvidersMissingGeneric = 6005, "NGMODULE_MODULE_WITH_PROVIDERS_MISSING_GENERIC";
    NgmoduleReexportNameCollision = 6006, "NGMODULE_REEXPORT_NAME_COLLISION";
    NgmoduleDeclarationNotUnique = 6007, "NGMODULE_DECLARATION_NOT_UNIQUE";
    NgmoduleDeclarationIsStandalone = 6008, "NGMODULE_DECLARATION_IS_STANDALONE";
    NgmoduleBootstrapIsStandalone = 6009, "NGMODULE_BOOTSTRAP_IS_STANDALONE";
    WarnNgmoduleIdUnnecessary = 6100, "WARN_NGMODULE_ID_UNNECESSARY";
    SchemaInvalidElement = 8001, "SCHEMA_INVALID_ELEMENT";
    SchemaInvalidAttribute = 8002, "SCHEMA_INVALID_ATTRIBUTE";
    MissingReferenceTarget = 8003, "MISSING_REFERENCE_TARGET";
    MissingPipe = 8004, "MISSING_PIPE";
    WriteToReadOnlyVariable = 8005, "WRITE_TO_READ_ONLY_VARIABLE";
    DuplicateVariableDeclaration = 8006, "DUPLICATE_VARIABLE_DECLARATION";
    SplitTwoWayBinding = 8007, "SPLIT_TWO_WAY_BINDING";
    MissingRequiredInputs = 8008, "MISSING_REQUIRED_INPUTS";
    IllegalForLoopTrackAccess = 8009, "ILLEGAL_FOR_LOOP_TRACK_ACCESS";
    InaccessibleDeferredTriggerElement = 8010, "INACCESSIBLE_DEFERRED_TRIGGER_ELEMENT";
    ControlFlowPreventingContentProjection = 8011, "CONTROL_FLOW_PREVENTING_CONTENT_PROJECTION";
    DeferredPipeUsedEagerly = 8012, "DEFERRED_PIPE_USED_EAGERLY";
    DeferredDirectiveUsedEagerly = 8013, "DEFERRED_DIRECTIVE_USED_EAGERLY";
    DeferredDependencyImportedEagerly = 8014, "DEFERRED_DEPENDENCY_IMPORTED_EAGERLY";
    IllegalLetWrite = 8015, "ILLEGAL_LET_WRITE";
    LetUsedBeforeDefinition = 8016, "LET_USED_BEFORE_DEFINITION";
    ConflictingLetDeclaration = 8017, "CONFLICTING_LET_DECLARATION";
    UnclaimedDirectiveBinding = 8018, "UNCLAIMED_DIRECTIVE_BINDING";
    DeferImplicitTriggerMissingPlaceholder = 8019, "DEFER_IMPLICIT_TRIGGER_MISSING_PLACEHOLDER";
    DeferImplicitTriggerInvalidPlaceholder = 8020, "DEFER_IMPLICIT_TRIGGER_INVALID_PLACEHOLDER";
    DeferTriggerMisconfiguration = 8021, "DEFER_TRIGGER_MISCONFIGURATION";
    FormFieldUnsupportedBinding = 8022, "FORM_FIELD_UNSUPPORTED_BINDING";
    MultipleMatchingComponents = 8023, "MULTIPLE_MATCHING_COMPONENTS";
    ConflictingHostDirectiveBinding = 8024, "CONFLICTING_HOST_DIRECTIVE_BINDING";
    ForeignComponentUnsupportedBinding = 8025, "FOREIGN_COMPONENT_UNSUPPORTED_BINDING";
    InvalidContentPlacement = 8026, "INVALID_CONTENT_PLACEMENT";
    ForeignComponentContentUnnecessaryForChildren = 8027, "FOREIGN_COMPONENT_CONTENT_UNNECESSARY_FOR_CHILDREN";
    ConflictingContentDeclaration = 8028, "CONFLICTING_CONTENT_DECLARATION";
    ConflictingContentAndProperty = 8029, "CONFLICTING_CONTENT_AND_PROPERTY";
    UnclaimedEventBinding = 8030, "UNCLAIMED_EVENT_BINDING";
    InvalidBananaInBox = 8101, "INVALID_BANANA_IN_BOX";
    NullishCoalescingNotNullable = 8102, "NULLISH_COALESCING_NOT_NULLABLE";
    MissingControlFlowDirective = 8103, "MISSING_CONTROL_FLOW_DIRECTIVE";
    TextAttributeNotBinding = 8104, "TEXT_ATTRIBUTE_NOT_BINDING";
    MissingNgforofLet = 8105, "MISSING_NGFOROF_LET";
    SuffixNotSupported = 8106, "SUFFIX_NOT_SUPPORTED";
    OptionalChainNotNullable = 8107, "OPTIONAL_CHAIN_NOT_NULLABLE";
    SkipHydrationNotStatic = 8108, "SKIP_HYDRATION_NOT_STATIC";
    InterpolatedSignalNotInvoked = 8109, "INTERPOLATED_SIGNAL_NOT_INVOKED";
    UnsupportedInitializerApiUsage = 8110, "UNSUPPORTED_INITIALIZER_API_USAGE";
    UninvokedFunctionInEventBinding = 8111, "UNINVOKED_FUNCTION_IN_EVENT_BINDING";
    UnusedLetDeclaration = 8112, "UNUSED_LET_DECLARATION";
    UnusedStandaloneImports = 8113, "UNUSED_STANDALONE_IMPORTS";
    UnparenthesizedNullishCoalescing = 8114, "UNPARENTHESIZED_NULLISH_COALESCING";
    UninvokedTrackFunction = 8115, "UNINVOKED_TRACK_FUNCTION";
    MissingStructuralDirective = 8116, "MISSING_STRUCTURAL_DIRECTIVE";
    UninvokedFunctionInTextInterpolation = 8117, "UNINVOKED_FUNCTION_IN_TEXT_INTERPOLATION";
    ForbiddenRequiredInitializerInvocation = 8118, "FORBIDDEN_REQUIRED_INITIALIZER_INVOCATION";
    NumericCssPropertyRequiresUnit = 8119, "NUMERIC_CSS_PROPERTY_REQUIRES_UNIT";
    InlineTcbRequired = 8900, "INLINE_TCB_REQUIRED";
    InlineTypeCtorRequired = 8901, "INLINE_TYPE_CTOR_REQUIRED";
    InjectableDuplicateProv = 9001, "INJECTABLE_DUPLICATE_PROV";
    SuggestStrictTemplates = 10001, "SUGGEST_STRICT_TEMPLATES";
    SuggestSuboptimalTypeInference = 10002, "SUGGEST_SUBOPTIMAL_TYPE_INFERENCE";
    LocalCompilationUnresolvedConst = 11001, "LOCAL_COMPILATION_UNRESOLVED_CONST";
    LocalCompilationUnsupportedExpression = 11003, "LOCAL_COMPILATION_UNSUPPORTED_EXPRESSION";
    DeferBlockMissingNameParameter = 11100, "DEFER_BLOCK_MISSING_NAME_PARAMETER";
    DeferBlockUnknownNameParameter = 11101, "DEFER_BLOCK_UNKNOWN_NAME_PARAMETER";
    DeferBlockInvalidNameParameter = 11102, "DEFER_BLOCK_INVALID_NAME_PARAMETER";
}

impl ErrorCode {
    /// Whether angular.dev has a page about this error. These are the codes
    /// that upstream writes as negative numbers.
    pub const fn has_guide(self) -> bool {
        matches!(
            self,
            Self::DecoratorArgNotLiteral
                | Self::ParamMissingToken
                | Self::ComponentInvalidShadowDomSelector
                | Self::ImportCycleDetected
                | Self::WarnNgmoduleIdUnnecessary
                | Self::SchemaInvalidElement
                | Self::SchemaInvalidAttribute
                | Self::MissingReferenceTarget
                | Self::ControlFlowPreventingContentProjection
                | Self::MultipleMatchingComponents
                | Self::ConflictingHostDirectiveBinding
        )
    }
}

/// An error with the code `code`.
#[cold]
pub fn ng_error(code: ErrorCode, message: impl Into<Cow<'static, str>>) -> OxcDiagnostic {
    OxcDiagnostic::error(message).with_error_code_num(code.as_str())
}

/// A warning with the code `code`.
#[cold]
pub fn ng_warning(code: ErrorCode, message: impl Into<Cow<'static, str>>) -> OxcDiagnostic {
    OxcDiagnostic::warn(message).with_error_code_num(code.as_str())
}

/// Starts the message of an error of the expression parser.
pub(crate) const PARSER_ERROR: &str = "Parser Error: ";

/// The message of an error, with the position of the expression at the end when it is one of the
/// expression parser: `Parser Error: ... in file.ts@7:17`. Port of `getParseError`, where the
/// parser adds it.
pub(crate) fn with_parser_position(
    message: &str,
    file: &str,
    line: usize,
    column: usize,
) -> String {
    if message.starts_with(PARSER_ERROR) {
        format!("{message} in {file}@{line}:{column}")
    } else {
        message.to_string()
    }
}

/// An error found while a class is read, at one node of the source. Port of
/// `FatalDiagnosticError`: the class is not read any further.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct FatalError {
    /// `None` for an error that ngtsc does not have, because it reads the whole
    /// program where oxc reads one file.
    code: Option<ErrorCode>,
    message: String,
    pub(crate) span: Span,
    /// ngtsc's `relatedInformation`: other nodes of this file that explain it.
    related: Vec<(Span, String)>,
    /// The message below `message` in ngtsc's `ts.DiagnosticMessageChain`.
    help: Option<String>,
    /// The value it is about, for the index.
    subject: Option<(Span, Subject)>,
}

/// The value that an error is about, in that of an expression.
///
/// The value can come from another file, and then so do the reasons for the error, or even its
/// place. This is for the index, which has the other files and evaluates the expression again. It
/// gets it as the last label of the diagnostic.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Subject {
    /// The indices and keys that lead to it.
    pub path: Vec<String>,
    /// Whether the error is at the node of the value (ngtsc's `value.node`).
    pub is_at_value: bool,
}

impl Subject {
    fn to_label(&self) -> String {
        let start = if self.is_at_value { "\0node" } else { "\0value" };
        self.path.iter().fold(start.to_string(), |label, key| format!("{label}\0{key}"))
    }

    /// Reads the text of a label. `None` for one that a reader of the diagnostic should see.
    #[cfg(feature = "cross_file_elision")]
    pub(crate) fn from_label(label: &str) -> Option<Self> {
        let mut parts = label.strip_prefix('\0')?.split('\0');
        let is_at_value = parts.next()? == "node";
        Some(Self { path: parts.map(str::to_string).collect(), is_at_value })
    }
}

impl FatalError {
    #[cold]
    pub(crate) fn new(code: ErrorCode, message: impl Into<String>, span: Span) -> Self {
        Self { code: Some(code), ..Self::without_code(message, span) }
    }

    /// An error that ngtsc does not have.
    #[cold]
    pub(crate) fn without_code(message: impl Into<String>, span: Span) -> Self {
        let message = message.into();
        Self { code: None, message, span, related: Vec::new(), help: None, subject: None }
    }

    pub(crate) fn with_related(
        mut self,
        related: impl IntoIterator<Item = (Span, String)>,
    ) -> Self {
        self.related.extend(related);
        self
    }

    /// The same with what it is about: the value at `path` in that of the expression at `expr`.
    pub(crate) fn about(mut self, expr: Span, path: &[&str], is_at_value: bool) -> Self {
        let path = path.iter().map(ToString::to_string).collect();
        self.subject = Some((expr, Subject { path, is_at_value }));
        self
    }

    /// NG3004 for a `class` of this `kind` that the output can't import, for `reason`
    /// (ngtsc's `assertSuccessfulReferenceEmit`).
    pub(crate) fn import_failure(kind: &str, class: &str, reason: &str, span: Span) -> Self {
        let message = format!("Unable to import {kind} {class}.\n  {reason}");
        Self::new(ErrorCode::ImportGenerationFailure, message, span)
    }

    pub(crate) fn with_help(mut self, help: String) -> Self {
        self.help = Some(help);
        self
    }
}

impl From<FatalError> for OxcDiagnostic {
    fn from(error: FatalError) -> Self {
        let diagnostic = match error.code {
            Some(code) => ng_error(code, error.message),
            None => OxcDiagnostic::error(error.message),
        };
        let diagnostic = match error.help {
            Some(help) => diagnostic.with_help(help),
            None => diagnostic,
        };
        let subject = error.subject.map(|(span, subject)| (span, subject.to_label()));
        error
            .related
            .into_iter()
            .chain(subject)
            .fold(diagnostic.with_label(error.span), |diagnostic, (span, message)| {
                diagnostic.and_label(span.label(message))
            })
    }
}

/// Ends the message of each diagnostic whose code has a guide with the link to
/// it. Port of `NgCompiler.addMessageTextDetails`. Like there, it runs once, on
/// the diagnostics that the compiler returns.
///
/// The link is to the documentation of the target version. Upstream, a release
/// from 21.0 on links to `next.angular.dev` when `@angular/compiler` and
/// `@angular/compiler-cli` have the same version: its check for a development
/// build compares the version with `0.0.0-PLACEHOLDER`, which publishing
/// replaces with the release's own version. That is not repeated here.
///
/// Neither is that ngtsc prints no link before 22.1.3 and 22.2.0-next.3: its
/// `ngErrorCode` turned the code of a diagnostic, which starts with `-99`
/// already, into -99, for which it has no guide. The guide helps there, too.
pub fn add_guide_links(diagnostics: &mut [OxcDiagnostic], version: Option<AngularVersion>) {
    for diagnostic in diagnostics {
        let Some(code) = diagnostic.code.number.as_deref().and_then(ErrorCode::from_str) else {
            continue;
        };
        if !code.has_guide() {
            continue;
        }
        let subdomain = match version {
            Some(version) if version.major >= 21 && version.prerelease.is_some() => {
                Cow::Borrowed("next.")
            }
            Some(version) if version.major >= 21 => Cow::Owned(format!("v{}.", version.major)),
            _ => Cow::Borrowed(""),
        };
        let message = &diagnostic.message;
        let separator = match message.as_bytes().last() {
            None => "",
            Some(b'.' | b',' | b';' | b'!' | b'?' | b'\n') => " ",
            Some(_) => ". ",
        };
        diagnostic.message = Cow::Owned(format!(
            "{message}{separator}Find more at https://{subdomain}angular.dev/errors/{}",
            code.as_str()
        ));
    }
}
