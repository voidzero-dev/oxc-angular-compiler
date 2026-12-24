//! Ported from `@angular/compiler-cli`, `src/ngtsc/typecheck/src/type_parameter_emitter.ts`, and
//! `canEmitType` of `src/ngtsc/translator/src/type_emitter.ts`.

use oxc_angular_project::ids::ClassId;
use oxc_angular_project::record::{TypeHole, TypeParameter, TypeText};
use oxc_angular_project::reference::Owner;
use oxc_angular_project::registry::EmitInto;

use super::reference_emit_environment::ReferenceEmitEnvironment;
use super::reference_emitter::{EmitFlags, ReferenceEmitter};

/// The types of a type parameter, with what is before each.
pub(super) fn bounds(
    parameter: &TypeParameter,
) -> impl Iterator<Item = (&'static str, &TypeText)> + '_ {
    [(" extends ", &parameter.constraint), (" = ", &parameter.default)]
        .into_iter()
        .filter_map(|(keyword, ty)| Some((keyword, ty.as_ref()?)))
}

/// Determines whether the type parameters of a class can be emitted into a file: whether all types
/// in their bounds can be named there. Without type parameters, they can.
pub fn can_emit_type_parameters<'r>(
    emitter: &dyn ReferenceEmitter<'r>,
    class: ClassId,
    into: EmitInto,
    flags: EmitFlags,
) -> bool {
    let can_emit_type = |ty: &'r TypeText| {
        !ty.is_ineligible
            && ty.holes.iter().all(|hole| match hole {
                TypeHole::Name { symbol, .. } => {
                    emitter.emit_type(class.file, symbol, Owner::None, into, flags).is_ok()
                }
                TypeHole::Literal { .. } => true,
            })
    };
    let mut parameters = emitter.class(class).type_parameters.iter();
    parameters.all(|parameter| bounds(parameter).all(|(_, ty)| can_emit_type(ty)))
}

/// Emits a type parameter of a class into the context file. The caller has checked that
/// [it is possible](can_emit_type_parameters).
pub fn emit_type_parameter<'t, 'r: 't>(
    env: &mut ReferenceEmitEnvironment<'_, 't, 'r>,
    class: ClassId,
    parameter: &'r TypeParameter,
    flags: EmitFlags,
    out: &mut String,
) {
    out.push_str(&parameter.modifiers);
    out.push_str(&parameter.name);
    for (keyword, ty) in bounds(parameter) {
        out.push_str(keyword);
        env.emit_type(ty, class.file, Owner::None, flags, out);
    }
}
