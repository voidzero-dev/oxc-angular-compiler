//! Wrap ICUs phase.
//!
//! Wraps ICU expressions that do not already belong to an i18n block
//! in a new i18n block.
//!
//! Ported from Angular's `template/pipeline/src/phases/wrap_icus.ts`.

use std::ptr::NonNull;

use crate::ir::ops::{CreateOp, CreateOpBase, I18nEndOp, I18nStartOp, XrefId};
use crate::pipeline::compilation::ComponentCompilationJob;

/// Wraps standalone ICU expressions in i18n blocks.
pub fn wrap_i18n_icus(job: &mut ComponentCompilationJob<'_>) {
    // Process root view
    wrap_icus_in_view(job, job.root.xref);

    // Process all other views
    let view_xrefs: Vec<XrefId> = job.views.keys().copied().collect();
    for xref in view_xrefs {
        wrap_icus_in_view(job, xref);
    }
}

/// The start of an ICU, its message, and its end once found.
type IcuOps<'a> = (NonNull<CreateOp<'a>>, Option<u32>, Option<NonNull<CreateOp<'a>>>);

fn wrap_icus_in_view(job: &mut ComponentCompilationJob<'_>, view_xref: XrefId) {
    // First pass: collect the start, the message and the end of the ICUs that need wrapping
    let mut icus_to_wrap: Vec<IcuOps<'_>> = Vec::new();

    {
        let view = match job.view(view_xref) {
            Some(v) => v,
            None => return,
        };

        let mut current_i18n_op: Option<XrefId> = None;

        for op in view.create.iter() {
            match op {
                CreateOp::I18nStart(i18n_op) => {
                    current_i18n_op = Some(i18n_op.xref);
                }
                CreateOp::I18nEnd(_) => {
                    current_i18n_op = None;
                }
                CreateOp::IcuStart(icu_op) => {
                    if current_i18n_op.is_none() {
                        icus_to_wrap.push((NonNull::from(op), icu_op.message, None));
                    }
                }
                CreateOp::IcuEnd(_) => {
                    if let Some((_, _, end @ None)) = icus_to_wrap.last_mut() {
                        *end = Some(NonNull::from(op));
                    }
                }
                _ => {}
            }
        }
    }

    // Second pass: wrap each ICU
    for (icu_ptr, message, icu_end_ptr) in icus_to_wrap {
        let i18n_xref = job.allocate_xref_id();

        // Create i18n start op
        let i18n_start = CreateOp::I18nStart(I18nStartOp {
            base: CreateOpBase::default(),
            xref: i18n_xref,
            slot: None,
            context: None,
            message,
            i18n_placeholder: None,
            sub_template_index: None,
            root: None,
            message_index: None,
        });

        // Insert i18n start before the ICU
        if let Some(view) = job.view_mut(view_xref) {
            // SAFETY: icu_ptr is a valid pointer we obtained from iteration
            unsafe {
                view.create.insert_before(icu_ptr, i18n_start);
            }
        }

        if let Some(icu_end_ptr) = icu_end_ptr {
            let i18n_end =
                CreateOp::I18nEnd(I18nEndOp { base: CreateOpBase::default(), xref: i18n_xref });

            if let Some(view) = job.view_mut(view_xref) {
                // SAFETY: icu_end_ptr is a valid pointer we obtained from iteration
                unsafe {
                    view.create.insert_after(icu_end_ptr, i18n_end);
                }
            }
        }
    }
}
