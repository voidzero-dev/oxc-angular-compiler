//! The functions of other files that transform the inputs of a class.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`, `src/ngtsc/annotations/directive/src/shared.ts`
//! (`parseDecoratorInputTransformFunction`) and `annotations/common/src/input_transforms.ts`
//! (`assertEmittableInputType`).

use oxc_angular_compiler::component::metadata_reader::TransformFunction as Verdict;

use super::complete::symbol_of;
use super::explain::{Explained, Target, place_in_parameter, place_of_type};
use crate::diagnostics::{Diagnostic, RelatedInformation};
use crate::evaluator::{DeclarationReference, Evaluator, Resolved};
use crate::ids::FileId;
use crate::project::{Project, Symbol, SymbolKind};
use crate::record::{
    DeclarationKind, DirectiveRecord, InputTransform, Local, Place, Referenced, Root, SymbolRef,
    TransformFunction, TransformParameter, TypeText, Value,
};
use crate::reference::Owner;

/// A code of upstream's `ErrorCode`.
pub const IMPORT_GENERATION_FAILURE: u32 = 3004;

/// What a function of a file is to the inputs of another file.
pub(super) fn transform_function(
    project: &Project,
    file: FileId,
    function_file: FileId,
    parameter: &TransformParameter,
) -> Verdict {
    match parameter {
        TransformParameter::None => Verdict::Valid,
        TransformParameter::Typed(ty) => match hidden_name(project, file, function_file, ty) {
            Some((name, _)) => Verdict::UnexportedType(name.to_owned()),
            None => Verdict::Valid,
        },
        TransformParameter::Untyped => Verdict::UntypedParameter,
        TransformParameter::Rest => Verdict::SpreadParameter,
        TransformParameter::Generic => Verdict::Generic,
        TransformParameter::Overloaded => Verdict::Overloaded,
    }
}

/// Whether a function of another file that an input of the class names is no `transform` for it.
pub(super) fn has_wrong_transform(
    project: &Project,
    file: FileId,
    directive: &DirectiveRecord,
) -> bool {
    directive.members.inputs.iter().any(|input| {
        let Some(InputTransform::Function(transform)) = input.transform.as_deref() else {
            return false;
        };
        let Some(found) = function_of(project, file, transform) else { return true };
        let Some(function) = found.function else { return true };
        let is_named = found.file == file || found.named_in.contains(&file);
        let verdict = transform_function(project, file, found.file, &function.transform);
        !is_named || verdict != Verdict::Valid
    })
}

fn function_of<'p>(
    project: &'p Project,
    file: FileId,
    transform: &TransformFunction,
) -> Option<Box<DeclarationReference<'p>>> {
    let reference = Value::Reference(Box::new(Referenced {
        symbol: transform.symbol.clone(),
        place: transform.place,
        named_by: transform.named_by.clone(),
        is_forward: false,
    }));
    match Evaluator::strict(project).evaluate(file, &reference, Owner::None) {
        Resolved::Declaration(found) => Some(found),
        _ => None,
    }
}

/// The functions that transform the inputs of a class, if [`Project::resolve`] does not lead to
/// one of them: a constant or static method of another file, or a member of an object there. There
/// is one for each input with a transform, `None` for one that needs no other symbol.
pub(super) fn transform_functions(
    project: &Project,
    file: FileId,
    directive: &DirectiveRecord,
) -> Vec<Option<SymbolRef>> {
    let inputs = directive.members.inputs.iter();
    let transforms = inputs.filter_map(|input| input.transform.as_deref());
    let functions = transforms.map(|transform| {
        let InputTransform::Function(function) = transform else { return None };
        if matches!(function.symbol.root, Root::Foreign(_)) {
            return None;
        }
        let known = project.resolve(file, &function.symbol);
        if let Some(SymbolKind::Declaration(declaration)) = known.map(|symbol| symbol.kind)
            && matches!(declaration.kind, DeclarationKind::Function(_))
        {
            return None;
        }
        let found = function_of(project, file, function).filter(|it| it.function.is_some())?;
        Some(symbol_of(project, file, &found))
    });
    let functions = functions.collect::<Vec<_>>();
    if functions.iter().all(Option::is_none) { Vec::new() } else { functions }
}

/// The first type that a function takes and only its own file has, with its name there.
fn hidden_name<'p>(
    project: &'p Project,
    file: FileId,
    function_file: FileId,
    ty: &'p TypeText,
) -> Option<(&'p str, Symbol<'p>)> {
    ty.names().find_map(|(name, symbol)| {
        // Upstream looks at no `ns.X`.
        if !symbol.path.is_empty() || matches!(symbol.root, Root::TypeParameter(_)) {
            return None;
        }
        let hidden = project.resolve(function_file, symbol)?;
        let declared = declared_name(project, &hidden)?;
        let is_exported = || {
            let exports = project.exports(hidden.file);
            // What a `declare module` exports is no export of the file.
            !project.is_block(hidden.file) && exports.name_of(hidden.file, declared).is_some()
        };
        let is_hidden =
            project.text_file(hidden.file) != file && hidden.owner == Owner::None && !is_exported();
        is_hidden.then_some((name, hidden))
    })
}

fn declared_name<'p>(project: &'p Project, symbol: &Symbol<'p>) -> Option<&'p str> {
    match symbol.kind {
        SymbolKind::Class(class) => Some(project.incomplete_class(class).name.as_str()),
        SymbolKind::Declaration(declaration) => Some(declaration.name.as_str()),
        _ => None,
    }
}

/// The error if a function takes a type which only that file has (`assertEmittableInputType`).
pub fn hidden_type(project: &Project, file: FileId, function: &Explained) -> Option<Diagnostic> {
    let Explained::Reference(reference) = function else { return None };
    let Target::Function(function_file, _, function) = &reference.target else { return None };
    let function_file = *function_file;
    let SymbolKind::Declaration(declaration) = project.declared(function_file, function)? else {
        return None;
    };
    let DeclarationKind::Function(record) = &declaration.kind else { return None };
    let TransformParameter::Typed(ty) = &record.transform else { return None };
    let (name, hidden) = hidden_name(project, file, function_file, ty)?;
    let declared = declared_name(project, &hidden)?;
    let place = match hidden.kind {
        SymbolKind::Class(class) => Local(project.incomplete_class(class).place.0.class),
        _ => place_of_type(project, hidden.file, declared)?,
    };
    let Local(range): Place = place_in_parameter(project, function_file, function, name)?;
    let message = format!(
        "Unable to import type {declared}.\n  The symbol is not exported from {}.",
        project.path(hidden.file)
    );
    let declared = RelatedInformation {
        file: project.text_file(hidden.file),
        range: place.0,
        message: "The type is declared here.".to_owned(),
    };
    Some(Diagnostic {
        code: IMPORT_GENERATION_FAILURE,
        is_warning: false,
        file: reference.node.file,
        range,
        message,
        related: vec![declared],
    })
}
