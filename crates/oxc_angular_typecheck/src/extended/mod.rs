//! The extended diagnostics: checks of a template beyond its types.
//!
//! Ports `ngtsc/typecheck/extended/{index,src/extended_template_checker}.ts`. A check is one that a
//! tsconfig can configure by its name, under `extendedDiagnostics`.

mod api;
mod checks;

pub use api::CheckedTemplate;
pub(crate) use api::{TemplateContext, is_update_operation};

use oxc_angular_binder::changes::{Change, Changes};

use crate::config::NgCompilerOptions;
use crate::diagnostic::Category;
use crate::errors::{code, doc_page_base_url, extended_error_details_page_base_url};
use crate::probe::Candidate;
use api::{TemplateVisitor, VisitedNode};
use checks::unused_let_declaration::Analysis;

/// A check of the extended diagnostics.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Check {
    InvalidBananaInBox,
    NullishCoalescingNotNullable,
    NumericCssPropertyRequiresUnit,
    OptionalChainNotNullable,
    MissingControlFlowDirective,
    TextAttributeNotBinding,
    MissingNgForOfLet,
    MissingStructuralDirective,
    SuffixNotSupported,
    InterpolatedSignalNotInvoked,
    UninvokedFunctionInEventBinding,
    UnusedLetDeclaration,
    SkipHydrationNotStatic,
    UnparenthesizedNullishCoalescing,
    UninvokedTrackFunction,
    UninvokedFunctionInTextInterpolation,
    DeferTriggerMisconfiguration,
}

/// The checks with their names and codes, in the order in which they report
/// (`ALL_DIAGNOSTIC_FACTORIES`).
const ALL_CHECKS: [(Check, &str, u32); 17] = [
    (Check::InvalidBananaInBox, "invalidBananaInBox", code::INVALID_BANANA_IN_BOX),
    (
        Check::NullishCoalescingNotNullable,
        "nullishCoalescingNotNullable",
        code::NULLISH_COALESCING_NOT_NULLABLE,
    ),
    (
        Check::NumericCssPropertyRequiresUnit,
        "numericCssPropertyRequiresUnit",
        code::NUMERIC_CSS_PROPERTY_REQUIRES_UNIT,
    ),
    (
        Check::OptionalChainNotNullable,
        "optionalChainNotNullable",
        code::OPTIONAL_CHAIN_NOT_NULLABLE,
    ),
    (
        Check::MissingControlFlowDirective,
        "missingControlFlowDirective",
        code::MISSING_CONTROL_FLOW_DIRECTIVE,
    ),
    (Check::TextAttributeNotBinding, "textAttributeNotBinding", code::TEXT_ATTRIBUTE_NOT_BINDING),
    (Check::MissingNgForOfLet, "missingNgForOfLet", code::MISSING_NGFOROF_LET),
    (
        Check::MissingStructuralDirective,
        "missingStructuralDirective",
        code::MISSING_STRUCTURAL_DIRECTIVE,
    ),
    (Check::SuffixNotSupported, "suffixNotSupported", code::SUFFIX_NOT_SUPPORTED),
    (
        Check::InterpolatedSignalNotInvoked,
        "interpolatedSignalNotInvoked",
        code::INTERPOLATED_SIGNAL_NOT_INVOKED,
    ),
    (
        Check::UninvokedFunctionInEventBinding,
        "uninvokedFunctionInEventBinding",
        code::UNINVOKED_FUNCTION_IN_EVENT_BINDING,
    ),
    (Check::UnusedLetDeclaration, "unusedLetDeclaration", code::UNUSED_LET_DECLARATION),
    (Check::SkipHydrationNotStatic, "skipHydrationNotStatic", code::SKIP_HYDRATION_NOT_STATIC),
    (
        Check::UnparenthesizedNullishCoalescing,
        "unparenthesizedNullishCoalescing",
        code::UNPARENTHESIZED_NULLISH_COALESCING,
    ),
    (Check::UninvokedTrackFunction, "uninvokedTrackFunction", code::UNINVOKED_TRACK_FUNCTION),
    (
        Check::UninvokedFunctionInTextInterpolation,
        "uninvokedFunctionInTextInterpolation",
        code::UNINVOKED_FUNCTION_IN_TEXT_INTERPOLATION,
    ),
    (
        Check::DeferTriggerMisconfiguration,
        "deferTriggerMisconfiguration",
        code::DEFER_TRIGGER_MISCONFIGURATION,
    ),
];

/// The names of the checks, in the order in which ngtsc lists them
/// (`SUPPORTED_DIAGNOSTIC_NAMES`).
pub fn supported_diagnostic_names(changes: Changes) -> impl Iterator<Item = &'static str> {
    // Checks that are not of a template alone, but have a name too.
    let others = ["controlFlowPreventingContentProjection", "unusedStandaloneImports"];
    let checks = ALL_CHECKS.iter().filter(move |(check, ..)| check.is_in(changes));
    // `DEPRECATED_DIAGNOSTICS`: no errors yet, but no checks either.
    let deprecated = [
        "uninvokedTrackFunction",
        "nullishCoalescingNotNullable",
        "optionalChainNotNullable",
        "uninvokedFunctionInTextInterpolation",
    ];
    let has_deprecated = changes.has(Change::RemovesTemplateChecks);
    let deprecated = deprecated.into_iter().filter(move |_| has_deprecated);
    others.into_iter().chain(checks.map(|&(_, name, _)| name)).chain(deprecated)
}

impl Check {
    /// Whether a version has the check.
    fn is_in(self, changes: Changes) -> bool {
        let is_removed = changes.has(Change::RemovesTemplateChecks);
        match self {
            Self::InvalidBananaInBox
            | Self::MissingControlFlowDirective
            | Self::TextAttributeNotBinding
            | Self::MissingNgForOfLet
            | Self::SuffixNotSupported
            | Self::InterpolatedSignalNotInvoked
            | Self::UninvokedFunctionInEventBinding
            | Self::UnusedLetDeclaration => true,
            Self::NullishCoalescingNotNullable | Self::OptionalChainNotNullable => !is_removed,
            Self::UninvokedTrackFunction => {
                !is_removed && changes.has(Change::UninvokedTrackFunction)
            }
            Self::UninvokedFunctionInTextInterpolation => {
                !is_removed && changes.has(Change::UninvokedFunctionInTextInterpolation)
            }
            Self::NumericCssPropertyRequiresUnit => {
                changes.has(Change::NumericCssPropertyRequiresUnit)
            }
            Self::MissingStructuralDirective => changes.has(Change::MissingStructuralDirective),
            Self::SkipHydrationNotStatic => changes.has(Change::SkipHydrationNotStatic),
            Self::UnparenthesizedNullishCoalescing => {
                changes.has(Change::UnparenthesizedNullishCoalescing)
            }
            Self::DeferTriggerMisconfiguration => changes.has(Change::DeferTriggerMisconfiguration),
        }
    }
}

/// `ExtendedTemplateCheckerImpl`.
#[derive(Clone, Debug)]
pub struct ExtendedTemplateChecker {
    template_checks: Vec<(Check, u32, Category)>,
    no_unchecked_indexed_access: bool,
    changes: Changes,
    /// `DOC_PAGE_BASE_URL`
    doc_page_base_url: &'static str,
    /// `EXTENDED_ERROR_DETAILS_PAGE_BASE_URL`
    error_details_page_base_url: String,
}

/// The options of TypeScript that checks depend on.
#[derive(Clone, Copy, Debug, Default)]
pub struct TypeScriptOptions {
    /// `strictNullChecks`, which `strict` turns on.
    pub strict_null_checks: bool,
    /// `noUncheckedIndexedAccess`.
    pub no_unchecked_indexed_access: bool,
}

impl From<&tsrs_core::CompilerOptions> for TypeScriptOptions {
    fn from(options: &tsrs_core::CompilerOptions) -> Self {
        // As upstream reads them: `strict` is off by default there, also with TypeScript 6.
        let strict_null_checks = if options.strict_null_checks.is_unknown() {
            options.strict.is_true()
        } else {
            options.strict_null_checks.is_true()
        };
        Self {
            strict_null_checks,
            no_unchecked_indexed_access: options.no_unchecked_indexed_access.is_true(),
        }
    }
}

impl ExtendedTemplateChecker {
    /// The checks that the options turn on.
    pub fn new(angular: &NgCompilerOptions, typescript: TypeScriptOptions) -> Self {
        Self::with_checks(angular, typescript, |_| true)
    }

    /// Those of the checks that the options turn on whose name `filter` accepts.
    pub fn with_checks(
        angular: &NgCompilerOptions,
        typescript: TypeScriptOptions,
        filter: impl Fn(&str) -> bool,
    ) -> Self {
        let changes = angular.changes;
        let checks = ALL_CHECKS.iter();
        let checks = checks.filter(|(check, name, _)| check.is_in(changes) && filter(name));
        let template_checks = checks.filter_map(|&(check, name, code)| {
            // Read the diagnostic category from compiler options.
            let category = match angular.extended_diagnostic_category(name) {
                Some("suppress") => return None,
                Some("error") => Category::Error,
                _ => Category::Warning,
            };
            // Require `strictNullChecks` to be enabled.
            let needs_strict_null_checks = matches!(
                check,
                Check::NullishCoalescingNotNullable | Check::OptionalChainNotNullable
            );
            (typescript.strict_null_checks || !needs_strict_null_checks)
                .then_some((check, code, category))
        });
        Self {
            template_checks: template_checks.collect(),
            no_unchecked_indexed_access: typescript.no_unchecked_indexed_access,
            changes,
            doc_page_base_url: doc_page_base_url(angular.changes),
            error_details_page_base_url: extended_error_details_page_base_url(angular.version),
        }
    }

    /// What the version of Angular does like the newest one.
    pub fn changes(&self) -> Changes {
        self.changes
    }

    /// `getDiagnosticsForComponent`: what the checks find in a template, some of it if the type
    /// checker agrees.
    pub fn get_diagnostics_for_component(
        &self,
        template: &CheckedTemplate<'_, '_>,
    ) -> Vec<Candidate> {
        // Upstream walks the template once for each check. This walks once, and sorts what it
        // finds by check.
        let mut found: Vec<Vec<Candidate>> =
            self.template_checks.iter().map(|_| Vec::new()).collect();
        let mut unused_lets = Analysis::default();
        let visit = |node, is_in_structural_directive| {
            self.visit_node(
                template,
                node,
                is_in_structural_directive,
                &mut found,
                &mut unused_lets,
            );
        };
        TemplateVisitor { visit, changes: template.changes, is_in_structural_directive: false }
            .visit_all(template.nodes);
        if let Some(index) = self
            .template_checks
            .iter()
            .position(|&(check, ..)| check == Check::UnusedLetDeclaration)
        {
            unused_lets.finish(&mut self.context(template, index, &mut found));
        }
        found.into_iter().flatten().collect()
    }

    fn context<'c, 't, 'a>(
        &'c self,
        template: &'c CheckedTemplate<'t, 'a>,
        index: usize,
        found: &'c mut [Vec<Candidate>],
    ) -> TemplateContext<'c, 't, 'a> {
        let (_, code, category) = self.template_checks[index];
        TemplateContext {
            template,
            code,
            category,
            found: &mut found[index],
            changes: self.changes,
            doc_page_base_url: self.doc_page_base_url,
            error_details_page_base_url: &self.error_details_page_base_url,
        }
    }

    fn visit_node<'t, 'a>(
        &self,
        template: &CheckedTemplate<'t, 'a>,
        node: VisitedNode<'t, 'a>,
        is_in_structural_directive: bool,
        found: &mut [Vec<Candidate>],
        unused_lets: &mut Analysis<'t, 'a>,
    ) {
        for (index, (check, ..)) in self.template_checks.iter().enumerate() {
            let ctx = &mut self.context(template, index, found);
            // `canVisitStructuralAttributes`
            if is_in_structural_directive
                && matches!(
                    check,
                    Check::NullishCoalescingNotNullable | Check::OptionalChainNotNullable
                )
                && !self.changes.has(Change::ChecksInStructuralAttributes)
            {
                continue;
            }
            match check {
                Check::InvalidBananaInBox => {
                    checks::invalid_banana_in_box::visit_node(ctx, node);
                }
                Check::NullishCoalescingNotNullable => {
                    checks::nullish_coalescing_not_nullable::visit_node(
                        ctx,
                        node,
                        self.no_unchecked_indexed_access,
                    );
                }
                Check::NumericCssPropertyRequiresUnit => {
                    checks::numeric_css_property_requires_unit::visit_node(ctx, node);
                }
                Check::OptionalChainNotNullable => {
                    checks::optional_chain_not_nullable::visit_node(
                        ctx,
                        node,
                        self.no_unchecked_indexed_access,
                    );
                }
                Check::MissingControlFlowDirective => {
                    checks::missing_control_flow_directive::visit_node(ctx, node);
                }
                Check::TextAttributeNotBinding => {
                    checks::text_attribute_not_binding::visit_node(ctx, node);
                }
                Check::MissingNgForOfLet => checks::missing_ngforof_let::visit_node(ctx, node),
                Check::MissingStructuralDirective => {
                    checks::missing_structural_directive::visit_node(ctx, node);
                }
                Check::SuffixNotSupported => {
                    checks::suffix_not_supported::visit_node(ctx, node);
                }
                Check::InterpolatedSignalNotInvoked => {
                    checks::interpolated_signal_not_invoked::visit_node(ctx, node);
                }
                Check::UninvokedFunctionInEventBinding => {
                    checks::uninvoked_function_in_event_binding::visit_node(ctx, node);
                }
                Check::UnusedLetDeclaration => unused_lets.visit_node(ctx, node),
                Check::SkipHydrationNotStatic => {
                    checks::skip_hydration_not_static::visit_node(ctx, node);
                }
                Check::UnparenthesizedNullishCoalescing => {
                    checks::unparenthesized_nullish_coalescing::visit_node(ctx, node);
                }
                Check::UninvokedTrackFunction => {
                    checks::uninvoked_track_function::visit_node(ctx, node);
                }
                Check::UninvokedFunctionInTextInterpolation => {
                    checks::uninvoked_function_in_text_interpolation::visit_node(ctx, node);
                }
                Check::DeferTriggerMisconfiguration => {
                    checks::defer_trigger_misconfiguration::visit_node(ctx, node);
                }
            }
        }
    }
}
