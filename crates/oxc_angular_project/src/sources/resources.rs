//! The files that a component names and that are not there.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`,
//! `src/ngtsc/annotations/component/src/{handler,resources}.ts` (`makeResourceNotFoundError`). The
//! record of a file does not know them: they can be added without a change to it.

use crate::diagnostics::Diagnostic;
use crate::ids::ClassId;
use crate::project::Project;
use crate::record::{StyleSource, TemplateSource};

const COMPONENT_RESOURCE_NOT_FOUND: u32 = 2008;

/// Whether a component has a `templateUrl` without a file. It has an empty template then, and is
/// poisoned.
pub fn is_template_missing(project: &Project, class: ClassId) -> bool {
    let directive = project.class(class).directive.as_deref();
    let component = directive.and_then(|directive| directive.component.as_deref());
    component.is_some_and(|component| {
        matches!(component.template.0, Some(TemplateSource::External { .. }))
            && project.template_file(class).is_none_or(|file| project.template(file).is_none())
    })
}

/// The errors for the files of a component that are not there: its template, and then its styles.
/// Reads the styles.
pub fn missing_resources(project: &Project, class: ClassId) -> Vec<Diagnostic> {
    let Some(directive) = project.class(class).directive.as_deref() else { return Vec::new() };
    let Some(component) = directive.component.as_deref() else { return Vec::new() };
    let error = |kind, url: &str, range| Diagnostic {
        code: COMPONENT_RESOURCE_NOT_FOUND,
        file: class.file,
        range,
        message: format!("Could not find {kind} file '{url}'."),
        related: Vec::new(),
    };
    let mut errors = Vec::new();
    if let Some(TemplateSource::External { url, place }) = &component.template.0
        && is_template_missing(project, class)
    {
        errors.push(error("template", url, place.0));
    }
    let host = project.host();
    for style in &directive.styles.0 {
        if let StyleSource::External { url, place } = style {
            let path = host.resolve_resource(url, project.path(class.file));
            if path.is_none_or(|path| host.read(&path).is_none()) {
                errors.push(error("stylesheet", url, place.0));
            }
        }
    }
    errors
}
