//! The errors in lists of classes, with why something in them is not known.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`, `src/ngtsc/annotations/component/src/util.ts`
//! (`validateAndFlattenComponentImports`), `annotations/ng_module/src/handler.ts`
//! (`resolveTypeList`) and `annotations/directive/src/shared.ts` (`extractHostDirectives`).
//!
//! [`lists`](super::lists) finds that a list has an error. Then its expression is evaluated again
//! with [`explain`], for the exact element and for the trace.

use oxc_angular_binder::changes::{Change, Changes};

use super::errors::COMPONENT_UNKNOWN_IMPORT;
use crate::diagnostics::Diagnostic;
use crate::ids::ClassId;
use crate::project::Project;
use crate::record::{ClassError, Place, WrongValue};
use crate::sources::explain::{Explained, Node, Resolver, Shape, Target, explain};
use crate::sources::transforms::{IMPORT_GENERATION_FAILURE, hidden_type};

/// The errors in the `imports` of a component, or in those of a block of its `deferredImports`.
/// None if there are none after all. `block` is given if the place is that of the whole object.
pub(super) fn component_imports(
    project: &Project,
    class: ClassId,
    place: Place,
    block: Option<&str>,
    message: &str,
) -> Vec<Diagnostic> {
    let resolver = Resolver::ModuleWithProviders;
    let Some(explanation) = explain(project, class, place, resolver) else { return Vec::new() };
    match &explanation.value {
        Err(error) => vec![error.clone()],
        Ok(value) => {
            let mut diagnostics = Vec::new();
            let changes = project.options().changes;
            let value = match (value, block) {
                (Explained::Object(blocks), Some(block)) => {
                    let value = blocks.iter().find(|(name, _)| *name == block);
                    value.map_or(&Explained::Undefined, |(_, value)| value)
                }
                (value, _) => value,
            };
            flatten(value, &explanation.shape, message, changes, &mut diagnostics);
            diagnostics
        }
    }
}

/// The error of an expression whose value has the wrong type, whatever that is.
pub(super) fn wrong_type(
    project: &Project,
    class: ClassId,
    place: Place,
    message: &str,
) -> Option<Diagnostic> {
    let explanation = explain(project, class, place, Resolver::ModuleWithProviders)?;
    let node = explanation.shape.node;
    Some(explanation.value.map_or_else(|error| error, |value| value.wrong_type(node, message)))
}

/// An error about a value of the class, with what that is in all files. `None` if the file has
/// changed since.
pub(super) fn wrong_value(
    project: &Project,
    class: ClassId,
    error: &ClassError,
    about: &WrongValue,
) -> Option<Diagnostic> {
    let value = explain(project, class, about.expression, Resolver::None)?.value.ok()?;
    let value = about.path.iter().fold(value, |value, key| {
        let member = match value {
            Explained::Array(values) => {
                key.parse().ok().and_then(|index| values.into_iter().nth(index))
            }
            Explained::Object(entries) => {
                entries.into_iter().find(|(name, _)| *name == key.as_str()).map(|(_, value)| value)
            }
            _ => None,
        };
        member.unwrap_or(Explained::Undefined)
    });
    let node = Node { file: class.file, range: error.place.0 };
    let node = match &value {
        Explained::Dynamic(value) if about.is_at_value => value.node,
        Explained::Reference(reference) if about.is_at_value => reference.node,
        _ => node,
    };
    if error.code == IMPORT_GENERATION_FAILURE {
        return hidden_type(project, class.file, &value);
    }
    let reason = error.message.rfind("\n  Value ");
    Some(match reason {
        Some(reason) => value.wrong_type(node, &error.message[..reason]),
        None => node.error(error.code, error.message.to_string()),
    })
}

/// `validateAndFlattenComponentImports`
fn flatten(
    value: &Explained,
    shape: &Shape,
    message: &str,
    changes: Changes,
    diagnostics: &mut Vec<Diagnostic>,
) {
    let Explained::Array(values) = value else {
        diagnostics.push(value.wrong_type(shape.node, message));
        return;
    };
    let is_in_nested = changes.has(Change::ElementsOfNestedImports);
    let is_flat = || !values.iter().any(|value| matches!(value, Explained::Array(_)));
    let elements = shape.elements.as_ref().filter(|elements| {
        elements.len() == values.len()
            && (is_in_nested || changes.has(Change::ElementsOfWrongImports) && is_flat())
    });
    for (index, entry) in values.iter().enumerate() {
        let element = elements.map(|elements| &elements[index]);
        match entry {
            Explained::Array(_) => {
                let element = element.unwrap_or(shape);
                flatten(entry, element, message, changes, diagnostics);
            }
            Explained::Reference(reference) => {
                if !matches!(reference.target, Target::Class(_)) {
                    diagnostics.push(entry.wrong_type(reference.origin(shape.node), message));
                }
            }
            Explained::ModuleWithProviders(_, call) => {
                let node = if shape.node.contains(*call) { *call } else { shape.node };
                diagnostics.push(module_with_providers(node));
            }
            Explained::Object(entries) if entries.iter().any(|(name, _)| name == "ngModule") => {
                diagnostics.push(module_with_providers(shape.node));
            }
            // `getDiagnosticOrigin`
            Explained::Dynamic(dynamic)
                if shape.node.contains(dynamic.node) && is_in_nested
                    || !is_in_nested && changes.has(Change::ElementsOfWrongImports) =>
            {
                diagnostics.push(entry.wrong_type(dynamic.node, message));
            }
            _ => diagnostics.push(match element {
                Some(element) => entry.wrong_type(element.node, message),
                None => value.wrong_type(shape.node, message),
            }),
        }
    }
}

fn module_with_providers(node: Node) -> Diagnostic {
    let message = "Component imports contains a ModuleWithProviders value, likely the result \
        of a 'Module.forRoot()'-style call. These calls are not used to configure components \
        and are not valid in standalone component imports - consider importing them in the \
        application bootstrap instead.";
    node.error(COMPONENT_UNKNOWN_IMPORT, message.to_owned())
}

/// The error in a list of an NgModule. `of` says which.
pub(super) fn ng_module_list(
    project: &Project,
    class: ClassId,
    place: Place,
    of: &str,
    resolver: Resolver,
) -> Option<Diagnostic> {
    let explanation = explain(project, class, place, resolver)?;
    let node = explanation.shape.node;
    match explanation.value {
        Err(error) => Some(error),
        Ok(Explained::Array(values)) => type_list(node, of, 0, &values).err().map(|error| *error),
        Ok(value) => Some(value.wrong_type(node, &format!("Expected array when reading {of}"))),
    }
}

/// `resolveTypeList`. Returns the number of classes.
fn type_list(
    node: Node,
    of: &str,
    start: usize,
    values: &[Explained],
) -> Result<usize, Box<Diagnostic>> {
    let mut count = 0;
    for value in values {
        let value = match value {
            Explained::ModuleWithProviders(ng_module, _) => ng_module,
            Explained::Object(entries) => {
                let ng_module = entries.iter().find(|(name, _)| name == "ngModule");
                ng_module.map_or(value, |(_, value)| value)
            }
            value => value,
        };
        let place = start + count;
        count += match value {
            Explained::Array(values) => type_list(node, of, place, values)?,
            Explained::Reference(reference) => {
                if !matches!(reference.target, Target::Class(_)) {
                    let message = format!("Value at position {place} in {of} is not a class");
                    return Err(Box::new(value.wrong_type(reference.node, &message)));
                }
                1
            }
            value => {
                let message = format!("Value at position {place} in {of} is not a reference");
                return Err(Box::new(value.wrong_type(node, &message)));
            }
        };
    }
    Ok(count)
}

/// The error in `hostDirectives` that something is not what it has to be.
pub(super) fn host_directives(
    project: &Project,
    class: ClassId,
    place: Place,
) -> Option<Diagnostic> {
    let explanation = explain(project, class, place, Resolver::ForwardRef)?;
    let node = explanation.shape.node;
    let value = match explanation.value {
        Ok(value) => value,
        Err(error) => return Some(error),
    };
    let Explained::Array(values) = &value else {
        return Some(value.wrong_type(node, "hostDirectives must be an array"));
    };
    values.iter().find_map(|value| {
        let entry = |field: &str| match value {
            Explained::Object(entries) => {
                entries.iter().find(|(name, _)| name == field).map(|(_, value)| value)
            }
            _ => None,
        };
        let directive = match value {
            Explained::Object(_) => entry("directive").unwrap_or(&Explained::Undefined),
            value => value,
        };
        let Explained::Reference(reference) = directive else {
            return Some(directive.wrong_type(node, "Host directive must be a reference"));
        };
        if !matches!(reference.target, Target::Class(_)) {
            let message = "Host directive reference must be a class";
            return Some(directive.wrong_type(node, message));
        }
        let name = reference.name.as_deref().unwrap_or_default();
        [("inputs", "input"), ("outputs", "output")].into_iter().find_map(|(field, kind)| {
            let Some(Explained::Array(values)) = entry(field) else { return None };
            let mut values = values.iter().enumerate();
            let (at, value) = values.find(|(_, value)| !matches!(value, Explained::String(_)))?;
            let message = format!(
                "Failed to resolve @Directive.hostDirectives.{name}.{kind} at position {at} to a \
                 string"
            );
            Some(value.wrong_type(node, &message))
        })
    })
}
