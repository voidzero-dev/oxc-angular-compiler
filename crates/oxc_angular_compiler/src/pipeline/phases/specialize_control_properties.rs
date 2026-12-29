//! Specialize control properties phase.
//!
//! For each eligible control binding (`formField`, and on v22+ `formControl`,
//! `formControlName`, `ngModel`) in a view's update list, this phase:
//!   1. inserts a `ControlCreateOp` into the create list, anchored to the
//!      element/container create op that owns the binding target, and
//!   2. inserts an `UpdateOp::Control` right after the binding update op.
//!
//! Static (non-structural) `formControlName` / `ngModel` attributes are the
//! exception. Angular sees them here as `Attribute` ops, but we extract static
//! attributes during ingest, so ingest leaves an `UpdateOp::Control` at the
//! attribute's update position instead (see `static_control_op` in ingest).
//! For those ops this phase only inserts the `ControlCreateOp`, or removes the
//! `Control` op when the target has no valid anchor.
//!
//! Reification emits `ɵɵcontrolCreate()` / `ɵɵcontrol()` for these ops.
//!
//! Version differences (see `AngularVersion` predicates):
//!   - before v21.0.0-next.7: no control instructions at all.
//!   - until v21.2.0-next.1: Angular has no such phase. `specializeBindings`
//!     makes a `Control` op of the property binding, and ingest adds the
//!     `ControlCreateOp`, which `replace_control_bindings` does here.
//!   - `v21.2`–`v22.1.7`: `ɵɵcontrolCreate()` is anchored after the *last*
//!     create op for the target (`ElementEnd`/`ContainerEnd`/`Template` count),
//!     so it lands just after the element ends.
//!   - `v22.1.8+` / `v22.2+`: `ɵɵcontrolCreate()` is anchored after the *first* create op
//!     for the target (only `Element`/`ElementStart`/`Container`/`ContainerStart`
//!     count), so it lands right after the element start. `ng-template` stops
//!     being a valid anchor, which drops control instructions there entirely.
//!
//! Ported from `specializeControlProperties` in Angular's
//! `template/pipeline/src/phases/control_directives.ts`.

use std::ptr::NonNull;

use oxc_span::Span;
use oxc_str::Ident;
use rustc_hash::FxHashMap;

use crate::ast::r3::SecurityContext;
use crate::component::LegacyControls;
use crate::ir::enums::{BindingKind, OpKind};
use crate::ir::list::{CreateOpList, UpdateOpList};
use crate::ir::ops::{
    ControlArguments, ControlCreateOp, ControlOp, CreateOp, CreateOpBase, Op, UpdateOp,
    UpdateOpBase, XrefId,
};
use crate::pipeline::compilation::ComponentCompilationJob;

use super::binding_specialization::create_placeholder_expression;

/// Runs the specialize-control-properties phase for a template compilation job.
///
/// Corresponds to Angular's `specializeControlProperties` (template jobs only).
pub fn specialize_control_properties(job: &mut ComponentCompilationJob<'_>) {
    let Some(version) = job.angular_version else {
        // Unknown target: behave like the latest Angular.
        let extended = true;
        let first_anchor = true;
        run_job(job, extended, first_anchor);
        return;
    };
    if let Some(legacy) = version.legacy_control_instructions() {
        let allocator = job.allocator;
        for view in job.all_views_mut() {
            replace_control_bindings(&mut view.create, &mut view.update, allocator, legacy);
        }
    }
    if !version.supports_control_instructions() {
        return;
    }
    let extended = version.supports_extended_control_properties();
    let first_anchor = version.uses_first_control_anchor();
    run_job(job, extended, first_anchor);
}

fn run_job(job: &mut ComponentCompilationJob<'_>, extended: bool, first_anchor: bool) {
    let allocator = job.allocator;
    for view in job.all_views_mut() {
        process_view(&mut view.create, &mut view.update, allocator, extended, first_anchor);
    }
}

/// The control bindings of Angular before v21.2.0-next.2.
///
/// Only an element gets a `ɵɵcontrolCreate()`, but the binding of an `ng-template` is a `Control`
/// op too. Oxc deviation: Angular also made one of the animation `[@field]`, whose trigger it
/// then set as a property of the element; it stays an animation here.
fn replace_control_bindings<'a>(
    create: &mut CreateOpList<'a>,
    update: &mut UpdateOpList<'a>,
    allocator: &'a oxc_allocator::Allocator,
    legacy: LegacyControls,
) {
    let mut targets: Vec<(XrefId, Option<Span>)> = Vec::new();
    for op in update.iter_mut() {
        if let UpdateOp::Property(property) = op
            && legacy.names.contains(&property.name.as_str())
            && matches!(property.binding_kind, BindingKind::Property | BindingKind::Template)
        {
            if !targets.iter().any(|(target, _)| *target == property.target) {
                targets.push((property.target, property.base.source_span));
            }
            let control = ControlOp {
                base: std::mem::take(&mut property.base),
                target: property.target,
                name: property.name,
                expression: std::mem::replace(
                    &mut property.expression,
                    create_placeholder_expression(allocator),
                ),
                security_context: property.security_context,
                arguments: if legacy.passes_name {
                    ControlArguments::ValueAndName
                } else {
                    ControlArguments::Value
                },
            };
            *op = UpdateOp::Control(control);
        }
    }
    if targets.is_empty() {
        return;
    }
    // With `first_anchor`, no template is an anchor.
    let starts = control_anchors(create, true);
    let ends = legacy.create_after_end.then(|| control_anchors(create, false));
    for (target, source_span) in targets {
        let Some(start) = starts.get(&target) else { continue };
        let anchor = ends.as_ref().and_then(|ends| ends.get(&target)).unwrap_or(start);
        // SAFETY: `anchor` is a live node of `create`.
        unsafe {
            create.insert_after(
                *anchor,
                CreateOp::ControlCreate(ControlCreateOp {
                    base: CreateOpBase { source_span, ..Default::default() },
                }),
            );
        }
    }
}

/// Metadata captured from an eligible update op.
struct Eligible<'a> {
    /// Pointer to the binding update op; `Control` is inserted after it.
    update_ptr: NonNull<UpdateOp<'a>>,
    /// Binding target (element/container/template xref).
    target: XrefId,
    /// Binding name (`formField`, `formControl`, `formControlName`, `ngModel`).
    name: Ident<'a>,
    /// Source span copied to both inserted ops.
    source_span: Option<Span>,
    /// Security context copied to the `Control` op.
    security_context: SecurityContext,
    /// `true` when `update_ptr` is the `Control` op that ingest left for a
    /// static `formControlName` / `ngModel` attribute. That op already exists,
    /// so this phase only adds the `ControlCreate` op, or removes the `Control`
    /// op when the target has no anchor.
    from_static_attribute: bool,
}

fn process_view<'a>(
    create: &mut CreateOpList<'a>,
    update: &mut UpdateOpList<'a>,
    allocator: &'a oxc_allocator::Allocator,
    extended: bool,
    first_anchor: bool,
) {
    // Collect eligible update ops first so we can mutate both lists freely.
    let mut eligible: Vec<Eligible<'a>> = Vec::new();
    let mut stray: Vec<NonNull<UpdateOp<'a>>> = Vec::new();
    let mut ptr = update.head_ptr();
    while let Some(op_ptr) = ptr {
        // SAFETY: pointers come from a live op list and outlive this loop.
        let op = unsafe { op_ptr.as_ref() };
        if let UpdateOp::Control(c) = op
            && !is_control_eligible(c.name.as_str(), OpKind::Attribute, extended)
        {
            // Only `static_control_op` in ingest creates `Control` ops before
            // this phase, and only for eligible static attributes. If its gate
            // and `extended` ever disagree, drop the op rather than emit
            // instructions Angular would not.
            debug_assert!(
                false,
                "unexpected Control op before specializeControlProperties: {}",
                c.name
            );
            stray.push(op_ptr);
        } else if let Some(e) = eligible_entry(op_ptr, op, extended) {
            eligible.push(e);
        }
        ptr = op.next();
    }
    for op_ptr in stray {
        // SAFETY: `op_ptr` is a live node of `update`, collected above.
        unsafe { update.remove(op_ptr) };
    }

    if eligible.is_empty() {
        return;
    }
    let anchors = control_anchors(create, first_anchor);
    for entry in eligible {
        let Some(&anchor) = anchors.get(&entry.target) else {
            // No valid anchor drops both instructions. On v22.1.8+ that
            // covers `ng-template` targets; on v21.2 upstream throws, and we
            // skip instead.
            if entry.from_static_attribute {
                // SAFETY: `entry.update_ptr` is a live node of `update`.
                unsafe { update.remove(entry.update_ptr) };
            }
            continue;
        };
        let span = entry.source_span;
        // SAFETY: `anchor` is a live node of `create`; inserting after it keeps
        // the list well-formed.
        unsafe {
            create.insert_after(
                anchor,
                CreateOp::ControlCreate(ControlCreateOp {
                    base: CreateOpBase { source_span: span, ..Default::default() },
                }),
            );
        }
        if entry.from_static_attribute {
            continue;
        }
        // SAFETY: `entry.update_ptr` is a live node of `update`.
        unsafe {
            update.insert_after(
                entry.update_ptr,
                UpdateOp::Control(ControlOp {
                    base: UpdateOpBase { source_span: span, ..Default::default() },
                    target: entry.target,
                    name: entry.name,
                    expression: create_placeholder_expression(allocator),
                    security_context: entry.security_context,
                    arguments: ControlArguments::None,
                }),
            );
        }
    }
}

/// Whether a binding named `name` of op `kind` gets control instructions.
///
/// Mirrors Angular's `ELIGIBLE_CONTROL_PROPERTIES`:
///   - `formField`: Property
///   - `formControl`: Property (v22+)
///   - `formControlName`: Property or Attribute (v22+)
///   - `ngModel`: Attribute, Property, or TwoWayProperty (v22+)
///
/// `extended` is `supports_extended_control_properties()` (v22+). Ingest also
/// uses this with `OpKind::Attribute` for static attributes.
pub fn is_control_eligible(name: &str, kind: OpKind, extended: bool) -> bool {
    match name {
        "formField" => kind == OpKind::Property,
        "formControl" => extended && kind == OpKind::Property,
        "formControlName" => extended && matches!(kind, OpKind::Property | OpKind::Attribute),
        "ngModel" => {
            extended
                && matches!(kind, OpKind::Attribute | OpKind::Property | OpKind::TwoWayProperty)
        }
        _ => false,
    }
}

/// Returns an `Eligible` entry when `op` is a control-eligible binding.
///
/// A `Control` op here came from ingest for a static attribute (see
/// `Eligible::from_static_attribute`); ingest only adds it when eligible.
fn eligible_entry<'a>(
    update_ptr: NonNull<UpdateOp<'a>>,
    op: &UpdateOp<'a>,
    extended: bool,
) -> Option<Eligible<'a>> {
    if let UpdateOp::Control(c) = op {
        return Some(Eligible {
            update_ptr,
            target: c.target,
            name: c.name,
            source_span: c.base.source_span,
            security_context: c.security_context,
            from_static_attribute: true,
        });
    }
    let kind = op.kind();
    let (name, target, source_span, security_context) = match op {
        UpdateOp::Property(p) => (p.name, p.target, p.base.source_span, p.security_context),
        UpdateOp::Attribute(a) => (a.name, a.target, a.base.source_span, a.security_context),
        UpdateOp::TwoWayProperty(t) => (t.name, t.target, t.base.source_span, t.security_context),
        _ => return None,
    };
    is_control_eligible(name.as_str(), kind, extended).then_some(Eligible {
        update_ptr,
        target,
        name,
        source_span,
        security_context,
        from_static_attribute: false,
    })
}

/// The create-op anchor for `ɵɵcontrolCreate()` of each target.
///
/// Through v22.1.7 upstream keeps the *last* relevant create op for the target
/// (element/container ends and templates included). v22.1.8+ keeps the *first*
/// and only accepts element/container starts (or their collapsed forms).
fn control_anchors<'a>(
    create: &CreateOpList<'a>,
    first_anchor: bool,
) -> FxHashMap<XrefId, NonNull<CreateOp<'a>>> {
    let mut anchors = FxHashMap::default();
    let mut ptr = create.head_ptr();
    while let Some(op_ptr) = ptr {
        // SAFETY: pointers come from a live op list and outlive this loop.
        let op = unsafe { op_ptr.as_ref() };
        if let Some(xref) = anchor_xref(op, first_anchor) {
            if first_anchor {
                anchors.entry(xref).or_insert(op_ptr);
            } else {
                anchors.insert(xref, op_ptr);
            }
        }

        ptr = op.next();
    }
    anchors
}

/// Returns the xref of a create op that can anchor `ɵɵcontrolCreate()`,
/// restricted to the version-appropriate kind set.
fn anchor_xref(op: &CreateOp<'_>, first_anchor: bool) -> Option<XrefId> {
    match op {
        CreateOp::Element(e) => Some(e.xref),
        CreateOp::ElementStart(e) => Some(e.xref),
        CreateOp::Container(c) => Some(c.xref),
        CreateOp::ContainerStart(c) => Some(c.xref),
        CreateOp::ElementEnd(e) if !first_anchor => Some(e.xref),
        CreateOp::ContainerEnd(c) if !first_anchor => Some(c.xref),
        CreateOp::Template(t) if !first_anchor => Some(t.xref),
        _ => None,
    }
}
