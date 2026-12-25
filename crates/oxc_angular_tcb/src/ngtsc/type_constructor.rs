//! Ported from `@angular/compiler-cli`, `src/ngtsc/typecheck/src/type_constructor.ts`.

use oxc_angular_project::ids::ClassId;
use oxc_angular_project::registry::EmitInto;

use super::reference_emit_environment::ReferenceEmitEnvironment;
use super::reference_emitter::{EmitFlags, ReferenceEmitter};
use super::type_parameter_emitter::can_emit_type_parameters;
use crate::api::{TcbTypeParameter, TypeCtorMetadata};
use crate::ops::codegen::{TcbExpr, push_quoted};
use crate::ops::inputs::is_unsafe_object_key;

/// `R3Identifiers.UnwrapDirectiveSignalInputs`
const UNWRAP_DIRECTIVE_SIGNAL_INPUTS: (&str, &str) =
    ("@angular/core", "ɵUnwrapDirectiveSignalInputs");

/// Generates the declaration of a type constructor for a check file.
pub fn generate_type_ctor_declaration_fn<'t, 'r: 't>(
    env: &mut ReferenceEmitEnvironment<'_, 't, 'r>,
    meta: &TypeCtorMetadata<'_, 't>,
    node_type_ref: &str,
    type_params: &[TcbTypeParameter<'t>],
) -> TcbExpr {
    let type_ref_with_generics = with_generic_args(node_type_ref, type_params);
    let mut source = String::from(if meta.body { "const " } else { "declare function " });
    source.push_str(meta.fn_name);
    source.push_str(if meta.body { ": " } else { "" });
    push_type_parameters_with_default_types(&mut source, type_params);
    let unwrap_ref = || unwrap_directive_signal_inputs(env);
    push_type_ctor_parameter(unwrap_ref, meta, node_type_ref, &type_ref_with_generics, &mut source);
    source.push_str(if meta.body { " => " } else { ": " });
    source.push_str(&type_ref_with_generics);
    source.push_str(if meta.body { " = null!" } else { "" });
    TcbExpr::new(source)
}

/// Generate an inline type constructor for the given class and metadata.
///
/// An inline type constructor is a specially shaped TypeScript static method, intended to be placed
/// within a directive class itself, that permits type inference of any generic type parameters of
/// the class from the types of expressions bound to inputs or outputs, and the types of elements
/// that match queries performed by the directive. It also catches any errors in the types of these
/// expressions. This method is never called at runtime, but is used in type-check blocks to
/// construct directive types.
///
/// An inline type constructor for `NgFor` looks like:
///
/// ```ts
/// static ngTypeCtor<T>(init: Pick<NgForOf<T>, 'ngForOf'|'ngForTrackBy'|'ngForTemplate'>):
///   NgForOf<T>;
/// ```
///
/// A type constructor is only generated for a directive with type parameters. Upstream writes a
/// body into a declaration file too.
pub fn generate_inline_type_ctor<'t, 'r: 't>(
    env: &mut ReferenceEmitEnvironment<'_, 't, 'r>,
    name: &str,
    meta: &TypeCtorMetadata<'_, 't>,
    type_params: &[TcbTypeParameter<'t>],
) -> String {
    let type_ref_with_generics = with_generic_args(name, type_params);
    let mut source = String::from("static ");
    source.push_str(meta.fn_name);
    push_type_parameters_with_default_types(&mut source, type_params);
    let unwrap_ref = || unwrap_directive_signal_inputs(env);
    push_type_ctor_parameter(unwrap_ref, meta, name, &type_ref_with_generics, &mut source);
    source.push_str(": ");
    source.push_str(&type_ref_with_generics);
    source.push_str(" { return null!; }");
    source
}

/// Generates the interface that the file of a directive gets for the type checker, see
/// [`AddedTypeCtor::Export`](crate::api::AddedTypeCtor::Export). `name` is that of the class.
///
/// Its signature is that of [`generate_inline_type_ctor`]. As it comes after all that is in the file
/// and needs no import, everything there stays where it is. As it is a type, it is in no type that the
/// file has as a module, such as that of `import * as file`.
pub fn generate_added_type_ctor<'t>(
    name: &str,
    meta: &TypeCtorMetadata<'_, 't>,
    type_params: &[TcbTypeParameter<'t>],
) -> String {
    let type_ref_with_generics = with_generic_args(name, type_params);
    let mut source = String::from("export interface ");
    source.push_str(meta.fn_name);
    source.push_str(" { ");
    push_type_parameters_with_default_types(&mut source, type_params);
    let (module, symbol) = UNWRAP_DIRECTIVE_SIGNAL_INPUTS;
    let unwrap_ref = || format!("import(\"{module}\").{symbol}");
    push_type_ctor_parameter(unwrap_ref, meta, name, &type_ref_with_generics, &mut source);
    source.push_str(": ");
    source.push_str(&type_ref_with_generics);
    source.push_str("; }");
    source
}

fn unwrap_directive_signal_inputs(env: &mut ReferenceEmitEnvironment<'_, '_, '_>) -> String {
    let (module, name) = UNWRAP_DIRECTIVE_SIGNAL_INPUTS;
    env.reference_external_symbol(module, name).into_string()
}

/// Appends the parameter list: `(init: …)`. `unwrap_ref` refers to `ɵUnwrapDirectiveSignalInputs`.
fn push_type_ctor_parameter<'t>(
    unwrap_ref: impl FnOnce() -> String,
    meta: &TypeCtorMetadata<'_, 't>,
    type_ref: &str,
    type_ref_with_generics: &str,
    out: &mut String,
) {
    // The type of 'init', the single argument to the type constructor method.
    // If the Directive has any inputs, it will be:
    //
    // Pick<rawType, 'inputA'|'inputB'>
    //
    // Pick here is used to select only those fields from which the generic type parameters of the
    // directive will be inferred.
    //
    // In the special case there are no inputs, it is {}.
    out.push_str("(init: ");
    let start = out.len();
    let is_coerced = |name: &str| meta.coerced_input_fields.contains(&name);
    let mut separator = "";

    let mut plain_keys = meta
        .inputs
        .iter()
        .map(|input| input.binding)
        .filter(|input| !input.is_signal && !is_coerced(input.class_property_name));
    if let Some(first) = plain_keys.next() {
        // Construct a union of all the field names.
        let keys = std::iter::once(first).chain(plain_keys);
        push_keys(out, "Pick", type_ref_with_generics, keys.map(|key| key.class_property_name));
        separator = " & ";
    }

    let mut coerced = meta
        .inputs
        .iter()
        .filter(|input| !input.binding.is_signal && is_coerced(input.binding.class_property_name));
    if let Some(first) = coerced.next() {
        out.push_str(separator);
        out.push_str("{\n");
        for input in std::iter::once(first).chain(coerced) {
            let name = input.binding.class_property_name;
            let is_unsafe = is_unsafe_object_key(name);
            if is_unsafe {
                push_quoted(out, name);
            } else {
                out.push_str(name);
            }
            out.push_str(": ");
            if let Some(ty) = input.transform_type {
                out.push_str(ty);
            } else {
                out.push_str("typeof ");
                out.push_str(type_ref);
                if is_unsafe {
                    out.push('[');
                    push_quoted(out, &format!("ngAcceptInputType_{name}"));
                    out.push(']');
                } else {
                    out.push_str(".ngAcceptInputType_");
                    out.push_str(name);
                }
            }
            out.push_str(";\n");
        }
        out.push('}');
        separator = " & ";
    }

    let mut signal_input_keys = meta.inputs.iter().filter(|input| input.binding.is_signal);
    if let Some(first) = signal_input_keys.next() {
        out.push_str(separator);
        // Construct the UnwrapDirectiveSignalInputs<rawType, keyTypeUnion>.
        let keys = std::iter::once(first).chain(signal_input_keys);
        let keys = keys.map(|input| input.binding.class_property_name);
        push_keys(out, &unwrap_ref(), type_ref_with_generics, keys);
    }

    if out.len() == start {
        // Special case - no inputs, outputs, or other fields which could influence the result type.
        out.push_str("{}");
    }
    out.push(')');
}

/// Appends `wrapper<type, "a" | "b">`.
fn push_keys<'k>(out: &mut String, wrapper: &str, ty: &str, keys: impl Iterator<Item = &'k str>) {
    out.push_str(wrapper);
    out.push('<');
    out.push_str(ty);
    let mut separator = ", ";
    for key in keys {
        out.push_str(separator);
        push_quoted(out, key);
        separator = " | ";
    }
    out.push('>');
}

fn with_generic_args(type_ref: &str, type_params: &[TcbTypeParameter<'_>]) -> String {
    let mut text = type_ref.to_string();
    push_list(&mut text, type_params.iter().map(|param| param.name));
    text
}

fn push_type_parameters_with_default_types(out: &mut String, type_params: &[TcbTypeParameter<'_>]) {
    push_list(out, type_params.iter().map(|param| param.representation_with_default));
}

/// Appends a list in angle brackets, or nothing if it is empty.
fn push_list<'i>(out: &mut String, items: impl Iterator<Item = &'i str>) {
    let mut separator = "<";
    for item in items {
        out.push_str(separator);
        out.push_str(item);
        separator = ", ";
    }
    if separator != "<" {
        out.push('>');
    }
}

/// The class requires an inline type constructor if it has generic type bounds that can not be
/// emitted into the provided type-check environment.
pub fn requires_inline_type_ctor(
    emitter: &dyn ReferenceEmitter<'_>,
    class: ClassId,
    into: EmitInto,
    flags: EmitFlags,
) -> bool {
    !can_emit_type_parameters(emitter, class, into, flags)
}
