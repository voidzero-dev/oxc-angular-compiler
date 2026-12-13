//! Host style property parsing phase.
//!
//! Parses host style bindings for host binding compilation. Host bindings are
//! compiled using a different parser entrypoint, so we need extra parsing for
//! host style properties.
//!
//! This phase handles:
//! - `style.propName` bindings → StyleProperty
//! - `class.className` bindings → ClassName
//! - `!important` suffix removal
//! - camelCase to kebab-case conversion for CSS properties
//! - Unit suffix parsing (e.g., `style.width.px`)
//!
//! Ported from Angular's `template/pipeline/src/phases/host_style_property_parsing.ts`.

use oxc_str::Ident;

use crate::component::AngularVersion;
use crate::ir::enums::BindingKind;
use crate::ir::ops::{BindingOp, UpdateOp};
use crate::pipeline::compilation::{ComponentCompilationJob, HostBindingCompilationJob};
use crate::styles::namespace_style_binding_name;

const STYLE_DOT: &str = "style.";
const CLASS_DOT: &str = "class.";
const STYLE_BANG: &str = "style!";
const CLASS_BANG: &str = "class!";
const BANG_IMPORTANT: &str = "!important";

/// Parses host style property bindings.
///
/// This phase transforms generic property bindings from host metadata
/// into specific style/class bindings with proper names and units.
pub fn parse_host_style_properties(job: &mut ComponentCompilationJob<'_>) {
    let allocator = job.allocator;
    let angular_version = job.angular_version;

    // Only process the root view (host bindings)
    let root_xref = job.root.xref;

    if let Some(view) = job.view_mut(root_xref) {
        for op in view.update.iter_mut() {
            if let UpdateOp::Binding(binding) = op {
                parse_host_style_binding(binding, allocator, angular_version);
            }
        }
    }
}

/// Turns one host property binding named `style.x`, `style!x`, `class.x` or
/// `class!x` into a style or class binding, as Angular's
/// `parseHostStyleProperties` does.
fn parse_host_style_binding<'a>(
    binding: &mut BindingOp<'a>,
    allocator: &'a oxc_allocator::Allocator,
    angular_version: Option<AngularVersion>,
) {
    // Only process property bindings
    if binding.kind != BindingKind::Property {
        return;
    }

    // Delete any `!important` suffixes from the binding name, whatever it binds
    // (`[style!important]` is a `[style]` binding).
    if let Some(name) = binding.name.as_str().strip_suffix(BANG_IMPORTANT) {
        binding.name = Ident::from(allocator.alloc_str(name));
    }
    let name = binding.name.as_str();

    if let Some(prop_name) = name.strip_prefix(STYLE_DOT) {
        binding.kind = BindingKind::StyleProperty;

        // Convert camelCase to kebab-case unless it's a CSS custom property,
        // which is namespaced instead
        let hyphenated = if !is_css_custom_property(prop_name) {
            hyphenate(prop_name)
        } else {
            namespace_style_binding_name(prop_name, angular_version).into_owned()
        };

        // Parse property and unit suffix
        let (property, unit) = parse_property(&hyphenated);
        binding.name = Ident::from(allocator.alloc_str(property));
        binding.unit = unit.map(|u| Ident::from(allocator.alloc_str(u)));
    } else if name.starts_with(STYLE_BANG) {
        binding.kind = BindingKind::StyleProperty;
        binding.name = Ident::from("style");
    } else if let Some(class_name) =
        name.strip_prefix(CLASS_DOT).or_else(|| name.strip_prefix(CLASS_BANG))
    {
        binding.kind = BindingKind::ClassName;
        // From v22.2.3 / v22.3.0-next.2 a class name keeps its dots
        // (`px-3.5`); before, what follows the last `.` was dropped.
        let class_name = if angular_version.is_none_or(|v| v.keeps_dotted_class_names()) {
            strip_important(class_name)
        } else {
            parse_property(class_name).0
        };
        binding.name = Ident::from(allocator.alloc_str(class_name));
    }
}

/// Checks whether property name is a custom CSS property (starts with --).
fn is_css_custom_property(name: &str) -> bool {
    name.starts_with("--")
}

/// Converts camelCase to kebab-case.
fn hyphenate(value: &str) -> String {
    let mut result = String::with_capacity(value.len() + 5);
    for (i, c) in value.chars().enumerate() {
        if c.is_ascii_uppercase() && i > 0 {
            result.push('-');
            result.push(c.to_ascii_lowercase());
        } else {
            result.push(c);
        }
    }
    result
}

/// Cuts a name at its first `!important` (`stripImportant`).
fn strip_important(name: &str) -> &str {
    name.find(BANG_IMPORTANT).map_or(name, |idx| &name[..idx])
}

/// Parses a property name, extracting any unit suffix after the last `.`.
///
/// For example: `width.px` → (`width`, Some(`px`)), `w.b.c` → (`w.b`, Some(`c`))
fn parse_property(name: &str) -> (&str, Option<&str>) {
    let name = strip_important(name);
    match name.rfind('.') {
        Some(unit_idx) if unit_idx > 0 => (&name[..unit_idx], Some(&name[unit_idx + 1..])),
        _ => (name, None),
    }
}

/// Parses host style property bindings for HostBindingCompilationJob.
///
/// This is the host binding version that works with HostBindingCompilationJob.
pub fn parse_host_style_properties_for_host(job: &mut HostBindingCompilationJob<'_>) {
    let allocator = job.allocator;
    let angular_version = job.angular_version;

    for op in job.root.update.iter_mut() {
        if let UpdateOp::Binding(binding) = op {
            parse_host_style_binding(binding, allocator, angular_version);
        }
    }
}
