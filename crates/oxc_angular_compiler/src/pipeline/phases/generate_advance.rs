//! Generate advance phase.
//!
//! Generates `ir.AdvanceOp`s in between `ir.UpdateOp`s that ensure the runtime's implicit slot
//! context will be advanced correctly.
//!
//! The Angular runtime maintains an implicit "current slot" pointer that must be at the correct
//! position before executing update operations. This phase inserts `ɵɵadvance(n)` calls to
//! move that pointer as needed.
//!
//! Ported from Angular's `template/pipeline/src/phases/generate_advance.ts`.

use std::cell::Cell;

use oxc_diagnostics::OxcDiagnostic;
use oxc_span::Span;
use rustc_hash::FxHashMap;

use crate::ir::expression::{IrExpression, VisitorContextFlag, visit_expressions_in_update_op};
use crate::ir::ops::{AdvanceOp, CreateOp, I18nSlotHandle, SlotId, UpdateOp, UpdateOpBase, XrefId};
use crate::pipeline::compilation::ComponentCompilationJob;

/// Generates advance() calls between update operations.
///
/// This phase inserts `AdvanceOp`s before update operations to ensure the runtime's
/// implicit slot context is at the correct position.
pub fn generate_advance(job: &mut ComponentCompilationJob<'_>) {
    let mut diagnostics = Vec::new();

    // Process root view
    let root_slot_map = build_slot_map(&job.root.create);
    generate_advance_in_view(&mut job.root.update, &root_slot_map, &mut diagnostics);

    // Process embedded views
    for view in job.views.values_mut() {
        let slot_map = build_slot_map(&view.create);
        generate_advance_in_view(&mut view.update, &slot_map, &mut diagnostics);
    }

    job.diagnostics.extend(diagnostics);
}

/// Builds a map from XrefId to slot number from create operations.
fn build_slot_map<'a>(create_ops: &crate::ir::list::CreateOpList<'a>) -> FxHashMap<XrefId, SlotId> {
    let mut slot_map: FxHashMap<XrefId, SlotId> = FxHashMap::default();

    for op in create_ops.iter() {
        // Check if the operation has an assigned slot
        let (xref, slot) = match op {
            CreateOp::ElementStart(elem) => (Some(elem.xref), elem.slot),
            CreateOp::Element(elem) => (Some(elem.xref), elem.slot),
            CreateOp::Template(tmpl) => (Some(tmpl.xref), tmpl.slot),
            CreateOp::ContainerStart(container) => (Some(container.xref), container.slot),
            CreateOp::Container(container) => (Some(container.xref), container.slot),
            CreateOp::Text(text) => (Some(text.xref), text.slot),
            CreateOp::Pipe(pipe) => (Some(pipe.xref), pipe.slot),
            CreateOp::Projection(proj) => (Some(proj.xref), proj.slot),
            CreateOp::Conditional(cond) => (Some(cond.xref), cond.slot),
            CreateOp::RepeaterCreate(rep) => (Some(rep.xref), rep.slot),
            CreateOp::Defer(defer) => (Some(defer.xref), defer.slot),
            CreateOp::DeclareLet(let_op) => (Some(let_op.xref), let_op.slot),
            CreateOp::I18nStart(i18n) => (Some(i18n.xref), i18n.slot),
            CreateOp::I18n(i18n) => (Some(i18n.xref), i18n.slot),
            // Angular maps every op that consumes a slot, including these.
            CreateOp::ConditionalBranch(branch) => (Some(branch.xref), branch.slot),
            CreateOp::BoundaryCreate(op) => (Some(op.xref), op.slot),
            CreateOp::BoundaryErrorCreate(op) => (Some(op.xref), op.slot),
            CreateOp::I18nAttributes(attrs) => match attrs.handle {
                I18nSlotHandle::Single(slot) => (Some(attrs.xref), Some(slot)),
                I18nSlotHandle::Range(start, _) => (Some(attrs.xref), Some(start)),
            },
            _ => (None, None),
        };

        if let (Some(xref), Some(slot)) = (xref, slot) {
            slot_map.insert(xref, slot);
        }
    }

    slot_map
}

/// Generates advance operations in a view's update list.
fn generate_advance_in_view<'a>(
    update_ops: &mut crate::ir::list::UpdateOpList<'a>,
    slot_map: &FxHashMap<XrefId, SlotId>,
    diagnostics: &mut Vec<OxcDiagnostic>,
) {
    // Track the current slot context
    let mut slot_context: u32 = 0;

    // Use cursor to iterate and insert advance operations
    let mut cursor = update_ops.cursor();

    while cursor.move_next() {
        // Get the target XrefId if this operation depends on slot context
        let target = cursor.current().and_then(get_slot_dependency);

        if let Some((target_xref, source_span)) = target {
            if let Some(&slot) = slot_map.get(&target_xref) {
                let target_slot = slot.0;

                // Check if we need to advance
                if slot_context != target_slot {
                    // The slot counter never needs to move backwards. If it does, an earlier
                    // phase left the ops in the wrong order, and Angular asserts.
                    if target_slot < slot_context {
                        diagnostics.push(OxcDiagnostic::error(
                            "AssertionError: slot counter should never need to move backwards",
                        ));
                    }

                    let delta = target_slot.saturating_sub(slot_context);
                    if delta > 0 {
                        // Insert advance operation before current operation
                        let advance_op = UpdateOp::Advance(AdvanceOp {
                            base: UpdateOpBase { source_span, ..Default::default() },
                            delta,
                            slot,
                        });
                        cursor.insert_before(advance_op);
                    }
                    slot_context = target_slot;
                }
            }
        }
    }
}

/// Gets the target XrefId if an update operation depends on slot context, and the span of what
/// depends on it.
fn get_slot_dependency(op: &UpdateOp<'_>) -> Option<(XrefId, Option<Span>)> {
    let target = match op {
        UpdateOp::Property(prop) => prop.target,
        UpdateOp::Attribute(attr) => attr.target,
        UpdateOp::StyleProp(style) => style.target,
        UpdateOp::ClassProp(class) => class.target,
        UpdateOp::StyleMap(style) => style.target,
        UpdateOp::ClassMap(class) => class.target,
        UpdateOp::DomProperty(dom) => dom.target,
        UpdateOp::InterpolateText(text) => text.target,
        UpdateOp::TwoWayProperty(prop) => prop.target,
        UpdateOp::Binding(binding) => binding.target,
        UpdateOp::I18nExpression(i18n) => i18n.target,
        UpdateOp::AnimationBinding(anim) => anim.target,
        UpdateOp::Control(ctrl) => ctrl.target,
        UpdateOp::Repeater(rep) => rep.target,
        UpdateOp::Conditional(cond) => cond.target,
        UpdateOp::Boundary(op) => op.target,
        UpdateOp::StoreLet(store_let) => store_let.target,
        // `optimizeVariables` turns a Variable op whose variable is not read into a Statement
        UpdateOp::Variable(_) | UpdateOp::Statement(_) => {
            return get_slot_dependency_in_expressions(op)
                .map(|(target, span)| (target, Some(span)));
        }
        UpdateOp::DeferWhen(defer_when) => defer_when.defer,
        // These operations don't depend on slot context
        UpdateOp::ListEnd(_) | UpdateOp::Advance(_) | UpdateOp::I18nApply(_) => return None,
    };
    Some((target, op.source_span()))
}

/// Gets the target and the span of the first expression in an op that depends on slot context.
///
/// Only `ɵɵstoreLet` does: it writes to the slot of its `@let` declaration.
pub(super) fn get_slot_dependency_in_expressions(op: &UpdateOp<'_>) -> Option<(XrefId, Span)> {
    let target = Cell::new(None);
    visit_expressions_in_update_op(
        op,
        &|expr, _flags| {
            if let IrExpression::StoreLet(store_let) = expr
                && target.get().is_none()
            {
                target.set(Some((store_let.target, store_let.source_span)));
            }
        },
        VisitorContextFlag::NONE,
    );
    target.get()
}
