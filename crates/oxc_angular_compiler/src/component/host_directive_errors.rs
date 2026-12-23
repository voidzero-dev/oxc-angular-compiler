//! The errors of ngtsc's `validateHostDirectives`: a class in `hostDirectives`
//! that can't be a host directive, and the inputs and outputs an entry names.
//!
//! Only a directive of the file itself is checked, and what depends on a base
//! class of another file is not reported.

use oxc_allocator::Allocator;
use oxc_ast::ast::{Class, Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_span::GetSpan;
use oxc_str::Ident;

use super::class_errors::{LocalKind, local_kind, reference_origin};
use crate::diagnostics::{ErrorCode, ng_error};
use crate::directive::{
    Evaluator, RefKind, StringConsts, Value, declared_bindings, evaluate_host_directives,
};

/// An input or output of a directive.
struct Binding<'a> {
    class_property_name: Ident<'a>,
    public_name: Ident<'a>,
    is_required: bool,
}

/// The inputs and outputs of a directive, with those it inherits
/// (`flattenInheritedDirectiveMetadata`).
#[derive(Default)]
struct Bindings<'a> {
    inputs: std::vec::Vec<Binding<'a>>,
    outputs: std::vec::Vec<Binding<'a>>,
    /// Whether it may inherit more, from a class this file doesn't show.
    is_open: bool,
}

/// What the checks read the file with.
#[derive(Clone, Copy)]
pub(super) struct FileInfo<'c, 'a> {
    pub(super) allocator: &'a Allocator,
    pub(super) source: &'a str,
    pub(super) consts: &'c StringConsts<'a>,
    pub(super) implicit_standalone: bool,
}

impl<'a> FileInfo<'_, 'a> {
    fn bindings(&self, class: &'a Class<'a>, depth: u32) -> Bindings<'a> {
        let mut bindings = Bindings::default();
        if let Some(heritage) = &class.heritage {
            // A bound for `class A extends B {} class B extends A {}`.
            let base = Evaluator::this_file(self.consts).evaluate(&heritage.expression);
            match base {
                Value::Reference { kind: RefKind::Class(base), .. } if depth < 64 => {
                    match local_kind(base, self.consts, self.implicit_standalone) {
                        Some(LocalKind::Declarable { kind: "component" | "directive", .. }) => {
                            bindings = self.bindings(base, depth + 1);
                        }
                        Some(_) => {}
                        None => bindings.is_open = true,
                    }
                }
                _ => bindings.is_open = true,
            }
        }
        let own = declared_bindings(self.allocator, class, self.source, self.consts);
        let Some((inputs, outputs)) = own else {
            bindings.is_open = true;
            return bindings;
        };
        for (class_property_name, public_name, is_required) in inputs {
            let input = Binding { class_property_name, public_name, is_required };
            Binding::merge(&mut bindings.inputs, input);
        }
        for (class_property_name, public_name) in outputs {
            let output = Binding { class_property_name, public_name, is_required: false };
            Binding::merge(&mut bindings.outputs, output);
        }
        bindings
    }
}

impl<'a> Binding<'a> {
    /// `ClassPropertyMapping.merge`: keyed by class property.
    fn merge(list: &mut std::vec::Vec<Self>, binding: Self) {
        let name = binding.class_property_name;
        match list.iter_mut().find(|other| other.class_property_name == name) {
            Some(other) => *other = binding,
            None => list.push(binding),
        }
    }
}

/// The errors of the `hostDirectives` array `expr`.
pub(super) fn host_directive_errors<'a>(
    expr: &'a Expression<'a>,
    file: FileInfo<'_, 'a>,
) -> std::vec::Vec<OxcDiagnostic> {
    let mut errors = std::vec::Vec::new();
    for entry in evaluate_host_directives(file.allocator, expr, file.consts) {
        let Some((class, written)) = entry.local else { continue };
        let Some(id) = &class.id else { continue };
        let name = id.name;
        let origin = written.and_then(|written| reference_origin(written, file.consts));
        let origin = origin.unwrap_or_else(|| expr.span());
        let mut report = |code, message: String| {
            errors.push(ng_error(code, message).with_label(origin));
        };
        let (kind, standalone) = match local_kind(class, file.consts, file.implicit_standalone) {
            Some(LocalKind::Declarable {
                kind: kind @ ("component" | "directive"),
                standalone,
            }) => (kind, standalone),
            Some(_) => {
                report(
                    ErrorCode::HostDirectiveInvalid,
                    format!("{name} must be a standalone directive to be used as a host directive"),
                );
                continue;
            }
            None => continue,
        };
        if !standalone {
            report(
                ErrorCode::HostDirectiveNotStandalone,
                format!("Host directive {name} must be standalone"),
            );
        }
        if kind == "component" {
            report(
                ErrorCode::HostDirectiveComponent,
                format!("Host directive {name} cannot be a component"),
            );
        }
        let bindings = file.bindings(class, 0);
        for (kind, existing, mappings) in [
            ("input", &bindings.inputs, &entry.inputs),
            ("output", &bindings.outputs, &entry.outputs),
        ] {
            let mut exposed = std::vec::Vec::new();
            for (remapped, public_name) in mappings.iter().flatten() {
                let mut found =
                    existing.iter().filter(|b| b.public_name == *public_name).peekable();
                if found.peek().is_none() && !bindings.is_open {
                    report(
                        ErrorCode::HostDirectiveUndefinedBinding,
                        format!(
                            "Directive {name} does not have an {kind} with a public name of \
                             {public_name}."
                        ),
                    );
                }
                exposed.extend(found.map(|binding| binding.class_property_name));
                let conflicts = existing
                    .iter()
                    .filter(|b| b.public_name == *remapped && b.public_name != *public_name);
                for _ in conflicts {
                    report(
                        ErrorCode::HostDirectiveConflictingAlias,
                        format!(
                            "Cannot alias {kind} {public_name} of host directive {name} to \
                             {remapped}, because it already has a different {kind} with the same \
                             public name."
                        ),
                    );
                }
            }
            let missing: std::vec::Vec<_> = existing
                .iter()
                .filter(|b| b.is_required && !exposed.contains(&b.class_property_name))
                .map(|b| format!("'{}'", b.public_name))
                .collect();
            if !missing.is_empty() && !bindings.is_open {
                report(
                    ErrorCode::HostDirectiveMissingRequiredBinding,
                    format!(
                        "Required {kind}{} {} from host directive {name} must be exposed.",
                        if missing.len() == 1 { "" } else { "s" },
                        missing.join(", ")
                    ),
                );
            }
        }
    }
    errors
}
