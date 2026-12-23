//! The errors of ngtsc's `validateHostDirectives`: a class in `hostDirectives`
//! that can't be a host directive, and the inputs and outputs an entry names.
//!
//! A directive that a source file declares is checked. What depends on the
//! typings of a package, or on an unknown base class, is not reported.

use oxc_allocator::Allocator;
use oxc_ast::ast::{Class, Expression};
use oxc_diagnostics::OxcDiagnostic;
use oxc_span::GetSpan;

use super::class_errors::{LocalKind, local_kind, reference_origin};
use crate::diagnostics::{ErrorCode, ng_error};
use crate::directive::{
    Evaluator, HostDirectiveDeclaration, RefKind, StringConsts, Value, declared_bindings,
    evaluate_host_directives,
};

/// What the checks read a file with.
#[derive(Clone, Copy)]
pub(crate) struct FileInfo<'c, 'a> {
    pub(crate) allocator: &'a Allocator,
    pub(crate) source: &'a str,
    pub(crate) consts: &'c StringConsts<'a>,
    pub(crate) implicit_standalone: bool,
}

/// A class that `hostDirectives` names, as ngtsc registers it.
pub(crate) struct HostDirective {
    name: String,
    /// `None` for a class that is no directive or component.
    metadata: Option<DirectiveInfo>,
}

struct DirectiveInfo {
    is_component: bool,
    is_standalone: bool,
    bindings: Bindings,
}

/// The inputs and outputs of a directive, with those it inherits
/// (`flattenInheritedDirectiveMetadata`).
#[derive(Default)]
struct Bindings {
    inputs: std::vec::Vec<Binding>,
    outputs: std::vec::Vec<Binding>,
    /// Whether it may have more, from what the file doesn't show.
    is_open: bool,
}

/// An input or output of a directive.
struct Binding {
    class_property_name: String,
    public_name: String,
    is_required: bool,
}

/// How `hostDirectives` sees `class`, which `file` declares. `None` when that
/// depends on an error of the class itself. `depth` counts the classes that
/// inherit from it.
pub(crate) fn host_directive<'a>(
    class: &'a Class<'a>,
    file: FileInfo<'_, 'a>,
    depth: u32,
) -> Option<HostDirective> {
    let name = class.id.as_ref()?.name.to_string();
    let metadata = match local_kind(class, file.consts, file.implicit_standalone)? {
        LocalKind::Declarable { kind: kind @ ("component" | "directive"), standalone } => {
            Some(DirectiveInfo {
                is_component: kind == "component",
                is_standalone: standalone,
                bindings: Bindings::of(class, file, depth),
            })
        }
        _ => None,
    };
    Some(HostDirective { name, metadata })
}

impl Bindings {
    fn of<'a>(class: &'a Class<'a>, file: FileInfo<'_, 'a>, depth: u32) -> Self {
        let mut bindings = Self::default();
        if let Some(heritage) = &class.heritage {
            let base = Evaluator::new(file.consts).evaluate(&heritage.expression);
            let base = match base {
                // The bound is for `class A extends B {} class B extends A {}`.
                _ if depth > 64 => None,
                Value::Reference { kind: RefKind::Class(base), .. } => {
                    host_directive(base, file, depth + 1)
                }
                #[cfg(feature = "cross_file_elision")]
                Value::Reference { kind: RefKind::Import { target: Some(target), .. }, .. } => {
                    file.consts.resolver().and_then(|resolver| {
                        resolver.host_directive(&target, file.implicit_standalone, depth + 1)
                    })
                }
                _ => None,
            };
            match base {
                Some(HostDirective { metadata: Some(base), .. }) => bindings = base.bindings,
                Some(_) => {}
                None => bindings.is_open = true,
            }
        }
        match declared_bindings(file.allocator, class, file.source, file.consts) {
            Some((inputs, outputs)) => {
                for (name, public_name, is_required) in inputs {
                    Binding::merge(&mut bindings.inputs, &name, &public_name, is_required);
                }
                for (name, public_name) in outputs {
                    Binding::merge(&mut bindings.outputs, &name, &public_name, false);
                }
            }
            None => bindings.is_open = true,
        }
        bindings
    }
}

impl Binding {
    /// `ClassPropertyMapping.merge`: keyed by class property.
    fn merge(list: &mut std::vec::Vec<Self>, name: &str, public_name: &str, is_required: bool) {
        let public_name = public_name.to_string();
        match list.iter_mut().find(|other| other.class_property_name == name) {
            Some(other) => {
                other.public_name = public_name;
                other.is_required = is_required;
            }
            None => {
                let class_property_name = name.to_string();
                list.push(Self { class_property_name, public_name, is_required });
            }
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
        let found = match &entry.declaration {
            Some(HostDirectiveDeclaration::Local(class)) => host_directive(class, file, 0),
            #[cfg(feature = "cross_file_elision")]
            Some(HostDirectiveDeclaration::Imported(target)) => file
                .consts
                .resolver()
                .and_then(|resolver| resolver.host_directive(target, file.implicit_standalone, 0)),
            None => None,
        };
        let Some(HostDirective { name, metadata }) = found else { continue };
        let origin = entry.written.and_then(|written| reference_origin(written, file.consts));
        let origin = origin.unwrap_or_else(|| expr.span());
        let mut report = |code, message: String| {
            errors.push(ng_error(code, message).with_label(origin));
        };
        let Some(DirectiveInfo { is_component, is_standalone, bindings }) = metadata else {
            report(
                ErrorCode::HostDirectiveInvalid,
                format!("{name} must be a standalone directive to be used as a host directive"),
            );
            continue;
        };
        if !is_standalone {
            report(
                ErrorCode::HostDirectiveNotStandalone,
                format!("Host directive {name} must be standalone"),
            );
        }
        if is_component {
            report(
                ErrorCode::HostDirectiveComponent,
                format!("Host directive {name} cannot be a component"),
            );
        }
        for (kind, existing, mappings) in [
            ("input", &bindings.inputs, &entry.inputs),
            ("output", &bindings.outputs, &entry.outputs),
        ] {
            let mut exposed = std::vec::Vec::new();
            for (remapped, public_name) in mappings.iter().flatten() {
                let mut found =
                    existing.iter().filter(|b| b.public_name == public_name.as_str()).peekable();
                if found.peek().is_none() && !bindings.is_open {
                    report(
                        ErrorCode::HostDirectiveUndefinedBinding,
                        format!(
                            "Directive {name} does not have an {kind} with a public name of \
                             {public_name}."
                        ),
                    );
                }
                exposed.extend(found.map(|binding| binding.class_property_name.as_str()));
                let conflicts = existing.iter().filter(|b| {
                    b.public_name == remapped.as_str() && b.public_name != public_name.as_str()
                });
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
                .filter(|b| b.is_required && !exposed.contains(&b.class_property_name.as_str()))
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
