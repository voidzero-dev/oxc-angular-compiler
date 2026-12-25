//! Ported from `@angular/compiler-cli`, `src/ngtsc/typecheck/src/tcb_util.ts`.
//!
//! The functions that find the source of a node of a check file (`getSourceMapping`,
//! `findTypeCheckBlock` and what they use) read TypeScript's syntax tree. They are in
//! `oxc_angular_typecheck`.

use oxc_angular_project::ids::ClassId;
use oxc_angular_project::record::{ClassRecord, TypeHole};
use oxc_angular_project::reference::Reference;
use oxc_angular_project::registry::EmitInto;

use super::reference_emit_environment::{
    ContextFile, ReferenceEmitEnvironment, Services, can_reference_type,
};
use super::reference_emitter::{EmitFlags, ReferenceEmitter};
use super::type_parameter_emitter::{bounds, can_emit_type_parameters};
use crate::api::TcbTypeParameter;

/// Imports may be added for signal input checking. We wouldn't want to change the
/// import graph for incremental compilations when suddenly a signal input is used,
/// or removed (`TCB_FILE_IMPORT_GRAPH_PREPARE_IDENTIFIERS`).
const INPUT_SIGNAL_BRAND_WRITE_TYPE: (&str, &str) =
    ("@angular/core", "ɵINPUT_SIGNAL_BRAND_WRITE_TYPE");

/// The start of the names of the blocks.
pub const TCB_FUNCTION_PREFIX: &str = "_tcb";

/// Indicates whether a particular component requires an inline type check block.
///
/// This is not a boolean state as inlining might only be required to get the best possible
/// type-checking, but the component could theoretically still be checked without it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TcbInliningRequirement {
    /// There is no way to type check this component without inlining.
    MustInline,
    /// Inlining should be used due to the component's generic bounds, but a non-inlining fallback
    /// method can be used if that's not possible.
    ShouldInlineForGenericBounds,
    /// There is no requirement for this component's TCB to be inlined.
    None,
}

/// Says whether the block of a class has to be in the source file. `into` is its check file.
pub fn requires_inline_type_check_block<'r: 'd, 'd>(
    emitter: &dyn ReferenceEmitter<'r>,
    reference: &Reference<'r>,
    into: EmitInto,
    mut used_dependencies: impl Iterator<Item = &'d Reference<'r>>,
) -> TcbInliningRequirement {
    // In order to qualify for a declared TCB (not inline) two conditions must be met:
    // 1) the class must be suitable to be referenced from `env` (e.g. it must be exported)
    // 2) it must not have contextual generic type bounds
    if !can_reference_type(emitter, reference, into) {
        // Condition 1 is false, the class is not exported.
        TcbInliningRequirement::MustInline
    } else if !can_emit_type_parameters(emitter, reference.class, into, EmitFlags::Type) {
        // Condition 2 is false, the class has constrained generic types. It should be checked with
        // an inline TCB if possible, but can potentially use fallbacks to avoid inlining if not.
        TcbInliningRequirement::ShouldInlineForGenericBounds
    } else if used_dependencies.any(|used| !can_reference_type(emitter, used, into)) {
        // If one of the pipes or directives used by the component is not exported,
        // a non-inline TCB will not be able to import it, so this requires an inline TCB.
        TcbInliningRequirement::MustInline
    } else {
        TcbInliningRequirement::None
    }
}

/// Ensure imports for certain external module that should always exist are generated. These imports
/// are ensured to exist to avoid invalidation of the import graph when a check file changes.
pub fn ensure_type_check_file_preparation_imports<'t, 'r: 't>(
    env: &mut ReferenceEmitEnvironment<'_, 't, 'r>,
) {
    let (module, name) = INPUT_SIGNAL_BRAND_WRITE_TYPE;
    let _ = env.reference_external_symbol(module, name);
}

/// Writes the type parameters of a class as the class has them (`generateTcbTypeParameters`).
pub fn generate_tcb_type_parameters<'t>(
    services: &Services<'t, '_>,
    class: ClassId,
    context_file: &ContextFile<'t>,
) -> Vec<TcbTypeParameter<'t>> {
    let record = services.emitter.class(class);
    let has_literals = match context_file.into {
        EmitInto::SourceFile(_) => true,
        EmitInto::CheckFile(file) => context_file.source.is_some() && file == class.file,
    };
    let parameters = (0..record.type_parameters.len()).map(|index| {
        let mut representation = String::new();
        push_type_parameter(record, index, has_literals, &mut representation);
        finish_type_parameter(services, record, index, representation)
    });
    parameters.collect()
}

/// Appends a type parameter as the class has it.
///
/// TypeScript's printer reads the text of a literal from the file that is printed, at the place that
/// the literal has in its own. A check file has no text there. It has none with a copy of
/// another source either, or that of something else; this leaves the literal out then.
fn push_type_parameter(record: &ClassRecord, index: usize, has_literals: bool, out: &mut String) {
    let parameter = &record.type_parameters[index];
    out.push_str(&parameter.modifiers);
    out.push_str(&parameter.name);
    for (keyword, ty) in bounds(parameter) {
        out.push_str(keyword);
        let mut end = 0;
        for hole in ty.holes.iter().filter(|_| !has_literals) {
            if let TypeHole::Literal { at, .. } = hole {
                out.push_str(&ty.text[end..at.start as usize]);
                end = at.end as usize;
            }
        }
        out.push_str(&ty.text[end..]);
    }
}

/// Makes the metadata of a type parameter from its printed declaration.
pub(super) fn finish_type_parameter<'t>(
    services: &Services<'t, '_>,
    record: &ClassRecord,
    index: usize,
    mut representation: String,
) -> TcbTypeParameter<'t> {
    let parameter = &record.type_parameters[index];
    let length = representation.len();
    if parameter.default.is_none() {
        representation.push_str(" = any");
    }
    let representation_with_default = services.allocator.alloc_str(&representation);
    TcbTypeParameter {
        name: services.allocator.alloc_str(&parameter.name),
        representation: &representation_with_default[..length],
        representation_with_default,
    }
}
