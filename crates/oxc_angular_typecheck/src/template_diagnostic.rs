//! Ported from `ngtsc/typecheck/diagnostics/src/diagnostic.ts`, and `getTemplateDiagnostics` of
//! `ngtsc/typecheck/src/context.ts`.

use std::sync::Arc;

use oxc_angular_binder::changes::Change;
use oxc_angular_binder::offsets::SourceRange;

use crate::check_file::{
    CheckFile, CheckedClass, ClassesById, FindingPlace, RelatedMessage, TemplateFinding,
    TemplateMapping,
};
use crate::diagnostic::{
    Category, Diagnostic, Location, MessageChain, RelatedInformation, Source, ng_error_code,
};
use crate::errors::code;
use crate::source_text::SourceText;

/// `makeTemplateDiagnostic`: a diagnostic for a span within a template.
///
/// `source` is the file with the component, and `mapping` says where the template is. `deprecated`
/// is the related information of a diagnostic that reports a deprecated name.
#[expect(clippy::too_many_arguments, reason = "upstream's parameters")]
pub fn make_template_diagnostic(
    source: &Arc<SourceText>,
    class: &CheckedClass,
    mapping: &TemplateMapping,
    span: SourceRange,
    category: Category,
    code: i32,
    message: MessageChain,
    related: &[RelatedMessage],
    deprecated: Vec<RelatedInformation>,
) -> Diagnostic {
    let (template, node) = match mapping {
        // For direct mappings, the error is shown inline as ngtsc was able to pinpoint a string
        // constant within the `@Component` decorator for the template. This allows us to map the
        // error directly into the bytes of the source file.
        TemplateMapping::Direct => (source, None),
        // For indirect mappings (template was declared inline, but ngtsc couldn't map it directly
        // to a string constant in the decorator), the component's file name is given with a suffix
        // indicating it's not the TS file being displayed, but a template.
        // For external templates, the HTML filename is used.
        TemplateMapping::Indirect(template) | TemplateMapping::External(template) => {
            (&template.text, Some((template.node, template.changes)))
        }
    };

    let related = related.iter().map(|related| RelatedInformation {
        category: Category::Message,
        code: 0,
        location: Some(Location::new(
            related.file.as_ref().unwrap_or(template),
            related.span.start,
            related.span.end,
        )),
        message: related.text.as_str().into(),
    });
    let mut related: Vec<RelatedInformation> = related.chain(deprecated).collect();

    if let Some((node, changes)) = node {
        let kind = match category {
            _ if !changes.has(Change::CategoriesOfExternalTemplates) => "Error",
            Category::Warning => "Warning",
            Category::Suggestion => "Suggestion",
            Category::Message => "Message",
            Category::Error => "Error",
        };
        // Show a secondary message indicating the component whose template contains the error.
        related.push(RelatedInformation {
            category: Category::Message,
            code: 0,
            location: Some(Location::new(source, node.start, node.end)),
            message: format!("{kind} occurs in the template of component {}.", class.name).into(),
        });
    }

    Diagnostic {
        code,
        category,
        location: Some(Location::new(template, span.start, span.end)),
        message,
        related,
        source: Source::Ngtsc,
        type_check_id: Some(class.id.clone()),
    }
}

/// The diagnostic of a [`TemplateFinding`] in a file. `None` if the file does not have the class.
///
/// An unknown pipe in the host bindings of a class without a template cannot be reported upstream,
/// which looks for the template. This reports it in the source.
pub(crate) fn finding_diagnostic(
    file: &CheckFile,
    classes: &ClassesById<'_>,
    finding: &TemplateFinding,
) -> Option<Diagnostic> {
    let code = ng_error_code(finding.code);
    let message = finding.message.as_str();
    let class = match finding.place {
        FindingPlace::Class => {
            // `makeDiagnostic`
            let SourceRange { start, end } = finding.span;
            return Some(Diagnostic {
                location: Some(Location::new(&file.source, start, end)),
                ..Diagnostic::global(code, finding.category, message)
            });
        }
        FindingPlace::Template | FindingPlace::HostBindings => classes.get(&finding.id)?,
    };
    let mapping = match (&class.template, finding.place) {
        (Some(template), FindingPlace::Template) => template,
        _ => &TemplateMapping::Direct,
    };
    Some(make_template_diagnostic(
        &file.source,
        class,
        mapping,
        finding.span,
        finding.category,
        code,
        message.into(),
        &finding.related,
        Vec::new(),
    ))
}

/// `getTemplateDiagnostics`: the errors of the template's parser.
pub fn get_template_diagnostics(
    file: &CheckFile,
    class: &CheckedClass,
) -> impl Iterator<Item = Diagnostic> {
    class.template.iter().flat_map(move |mapping| {
        class.parse_errors.iter().map(move |error| {
            let mut span = error.span;
            if span.start == span.end {
                // Template errors can contain zero-length spans, if the error occurs at a single
                // point. However, TypeScript does not handle displaying a zero-length diagnostic
                // very well, so increase the ending offset by 1 for such errors, to ensure the
                // position is shown in the diagnostic.
                span.end += 1;
            }
            make_template_diagnostic(
                &file.source,
                class,
                mapping,
                span,
                Category::Error,
                ng_error_code(code::TEMPLATE_PARSE_ERROR),
                error.message.as_str().into(),
                &[],
                Vec::new(),
            )
        })
    })
}
