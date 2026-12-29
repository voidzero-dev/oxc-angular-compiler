//! Resolve i18n expression placeholders phase.
//!
//! Resolve the i18n expression placeholders in i18n messages.
//!
//! Ported from Angular's `template/pipeline/src/phases/resolve_i18n_expression_placeholders.ts`.

use oxc_str::Ident;
use rustc_hash::FxHashMap;

use crate::ir::enums::{I18nExpressionFor, I18nParamResolutionTime, I18nParamValueFlags};
use crate::ir::i18n_params::{I18nParamValue, I18nParamValueContent};
use crate::ir::ops::{CreateOp, UpdateOp, XrefId};
use crate::pipeline::compilation::ComponentCompilationJob;

/// The value of a placeholder: its name, the value and when it is resolved.
type ContextUpdate<'a> = (Ident<'a>, I18nParamValue, I18nParamResolutionTime);

/// Resolves expression placeholders in i18n messages.
///
/// This phase assigns expression indices to i18n expression ops and updates
/// the i18n context params with the expression placeholder values.
pub fn resolve_i18n_expression_placeholders(job: &mut ComponentCompilationJob<'_>) {
    let allocator = job.allocator;

    // Record the sub-template index for each i18n op.
    let mut sub_template_indices: FxHashMap<XrefId, Option<u32>> = FxHashMap::default();
    for view in job.all_views() {
        for op in view.create.iter() {
            if let CreateOp::I18nStart(i18n_op) = op {
                sub_template_indices.insert(i18n_op.xref, i18n_op.sub_template_index);
            }
        }
    }

    // Keep track of the next available expression index for each i18n message.
    let mut expression_indices: FxHashMap<XrefId, u32> = FxHashMap::default();

    // Collect the placeholder values of each context, in order
    let mut context_updates: FxHashMap<XrefId, Vec<ContextUpdate<'_>>> = FxHashMap::default();
    // And those of each ICU placeholder
    let mut icu_updates: FxHashMap<XrefId, Vec<I18nParamValue>> = FxHashMap::default();

    for view in job.all_views() {
        for op in view.update.iter() {
            if let UpdateOp::I18nExpression(i18n_expr) = op {
                // Get the reference index - different for i18n text vs attributes
                // Child i18n blocks in templates don't get their own context, since they're rolled
                // into the translated message of the parent, but they may target a different slot.
                let reference_index = if i18n_expr.usage == I18nExpressionFor::I18nText {
                    i18n_expr.i18n_owner
                } else {
                    i18n_expr.context
                };

                let index = *expression_indices.get(&reference_index).unwrap_or(&0);
                expression_indices.insert(reference_index, index + 1);

                let sub_template_index =
                    sub_template_indices.get(&i18n_expr.i18n_owner).copied().flatten();

                let value = I18nParamValue::new(
                    I18nParamValueContent::Slot(index),
                    sub_template_index,
                    I18nParamValueFlags::EXPRESSION_INDEX,
                );

                if let Some(placeholder) = i18n_expr.i18n_placeholder {
                    context_updates.entry(i18n_expr.context).or_default().push((
                        placeholder,
                        value,
                        i18n_expr.resolution_time,
                    ));
                }
                if let Some(icu_xref) = i18n_expr.icu_placeholder {
                    icu_updates.entry(icu_xref).or_default().push(value);
                }
            }
        }
    }

    if context_updates.is_empty() && icu_updates.is_empty() {
        return;
    }

    for view in job.all_views_mut() {
        for op in view.create.iter_mut() {
            match op {
                // Update i18n context params
                CreateOp::I18nContext(ctx_op) => {
                    let updates = context_updates.remove(&ctx_op.xref).unwrap_or_default();
                    for (placeholder, value, resolution_time) in updates {
                        // Choose params or postprocessing_params based on resolution time
                        let params = if resolution_time == I18nParamResolutionTime::Creation {
                            &mut ctx_op.params
                        } else {
                            &mut ctx_op.postprocessing_params
                        };

                        // Add to params map
                        if let Some(values) = params.get_mut(&placeholder) {
                            values.push(value);
                        } else {
                            let mut values = oxc_allocator::Vec::new_in(&allocator);
                            values.push(value);
                            params.insert(placeholder, values);
                        }
                    }
                }
                // Update ICU placeholders
                CreateOp::IcuPlaceholder(icu_op) => {
                    for value in icu_updates.remove(&icu_op.xref).unwrap_or_default() {
                        icu_op.expression_placeholders.push(value);
                    }
                }
                _ => {}
            }
        }
    }
}
