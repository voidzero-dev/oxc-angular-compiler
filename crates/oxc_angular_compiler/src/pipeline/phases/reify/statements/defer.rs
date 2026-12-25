//! @defer block statement generation.

use oxc_allocator::{Box, Vec as OxcVec};
use oxc_str::Ident;

use crate::ir::enums::{DeferOpModifierKind, DeferTriggerKind};
use crate::output::ast::{
    LiteralExpr, LiteralValue, OutputExpression, OutputStatement, ReadPropExpr, ReadVarExpr,
};
use crate::r3::Identifiers;

use super::super::utils::create_instruction_call_stmt;

/// Creates an ɵɵdefer() call statement.
///
/// The ɵɵdefer instruction takes:
/// - slot: The slot index for the defer block
/// - mainSlot: The slot for the main template
/// - resolverFn: Dependency resolver function expression (optional)
/// - loadingSlot: Loading template slot (optional)
/// - placeholderSlot: Placeholder template slot (optional)
/// - errorSlot: Error template slot (optional)
/// - loadingConfig: Loading timing config const index (optional)
/// - placeholderConfig: Placeholder timing config const index (optional)
/// - timerScheduling: Reference to ɵɵdeferEnableTimerScheduling when needed
/// - flags: Defer block flags (e.g., HasHydrateTriggers = 1)
pub fn create_defer_stmt<'a>(
    allocator: &'a oxc_allocator::Allocator,
    core_namespace: &'a str,
    slot: u32,
    main_slot: Option<u32>,
    resolver_fn: Option<OutputExpression<'a>>,
    loading_slot: Option<u32>,
    placeholder_slot: Option<u32>,
    error_slot: Option<u32>,
    loading_config: Option<u32>,
    placeholder_config: Option<u32>,
    flags: Option<u32>,
) -> OutputStatement<'a> {
    let mut args = OxcVec::new_in(&allocator);

    // Slot index
    args.push(OutputExpression::Literal(Box::new_in(
        LiteralExpr { value: LiteralValue::Number(slot as f64), source_span: None },
        &allocator,
    )));

    // Main slot
    if let Some(ms) = main_slot {
        args.push(OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Number(ms as f64), source_span: None },
            &allocator,
        )));
    } else {
        args.push(OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Number((slot + 1) as f64), source_span: None },
            &allocator,
        )));
    }

    // Resolver function expression (already a ReadVar or other expression)
    if let Some(resolver) = resolver_fn {
        args.push(resolver);
    } else {
        args.push(OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Null, source_span: None },
            &allocator,
        )));
    }

    // Loading slot
    if let Some(ls) = loading_slot {
        args.push(OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Number(ls as f64), source_span: None },
            &allocator,
        )));
    } else {
        args.push(OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Null, source_span: None },
            &allocator,
        )));
    }

    // Placeholder slot
    if let Some(ps) = placeholder_slot {
        args.push(OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Number(ps as f64), source_span: None },
            &allocator,
        )));
    } else {
        args.push(OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Null, source_span: None },
            &allocator,
        )));
    }

    // Error slot
    if let Some(es) = error_slot {
        args.push(OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Number(es as f64), source_span: None },
            &allocator,
        )));
    } else {
        args.push(OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Null, source_span: None },
            &allocator,
        )));
    }

    // Loading config - const pool index (points to [minimumTime, afterTime] in consts array)
    if let Some(config_idx) = loading_config {
        args.push(OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Number(config_idx as f64), source_span: None },
            &allocator,
        )));
    } else {
        args.push(OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Null, source_span: None },
            &allocator,
        )));
    }

    // Placeholder config - const pool index (points to [minimumTime] in consts array)
    if let Some(config_idx) = placeholder_config {
        args.push(OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Number(config_idx as f64), source_span: None },
            &allocator,
        )));
    } else {
        args.push(OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Null, source_span: None },
            &allocator,
        )));
    }

    // Timer scheduling - emit i0.ɵɵdeferEnableTimerScheduling when needed,
    // otherwise emit null. Angular trims trailing null arguments.
    let timer_scheduling = loading_config.is_some() || placeholder_config.is_some();
    if timer_scheduling {
        // Create: i0.ɵɵdeferEnableTimerScheduling (a property access, not a call)
        args.push(OutputExpression::ReadProp(Box::new_in(
            ReadPropExpr {
                receiver: Box::new_in(
                    OutputExpression::ReadVar(Box::new_in(
                        ReadVarExpr { name: Ident::from(core_namespace), source_span: None },
                        &allocator,
                    )),
                    &allocator,
                ),
                name: Ident::from(Identifiers::DEFER_ENABLE_TIMER_SCHEDULING),
                optional: false,
                source_span: None,
            },
            &allocator,
        )));
    } else {
        args.push(OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Null, source_span: None },
            &allocator,
        )));
    }

    // Flags argument (10th argument)
    if let Some(f) = flags {
        args.push(OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Number(f as f64), source_span: None },
            &allocator,
        )));
    } else {
        args.push(OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Null, source_span: None },
            &allocator,
        )));
    }

    // Trim trailing null arguments, matching Angular's behavior in instruction.ts
    while let Some(last) = args.last() {
        if matches!(last, OutputExpression::Literal(lit) if matches!(lit.value, LiteralValue::Null))
        {
            args.pop();
        } else {
            break;
        }
    }

    create_instruction_call_stmt(allocator, core_namespace, Identifiers::DEFER, args)
}

/// The number of views between a trigger and its target, or `null` if there is no target.
fn create_view_steps_literal(
    allocator: &oxc_allocator::Allocator,
    view_steps: Option<i32>,
) -> OutputExpression<'_> {
    let value =
        view_steps.map_or(LiteralValue::Null, |steps| LiteralValue::Number(f64::from(steps)));
    OutputExpression::Literal(Box::new_in(LiteralExpr { value, source_span: None }, &allocator))
}

/// Creates an ɵɵdeferOn*() call statement based on trigger kind.
///
/// Arguments vary by trigger kind:
/// - Idle, Immediate, Never: no arguments
/// - Timer: delay (in milliseconds)
/// - Viewport: target_slot, target_slot_view_steps (optional), options (optional)
/// - Interaction, Hover: target_slot, target_slot_view_steps (optional)
///
/// For hydrate modifier, Viewport/Interaction/Hover triggers don't support targets.
pub fn create_defer_on_stmt<'a>(
    allocator: &'a oxc_allocator::Allocator,
    core_namespace: &'a str,
    trigger: DeferTriggerKind,
    target_slot: Option<u32>,
    target_slot_view_steps: Option<i32>,
    modifier: DeferOpModifierKind,
    delay: Option<f64>,
    options: Option<OutputExpression<'a>>,
) -> OutputStatement<'a> {
    let mut args = OxcVec::new_in(&allocator);

    // Build arguments based on trigger kind, matching Angular's reify.ts behavior
    match trigger {
        DeferTriggerKind::Never | DeferTriggerKind::Immediate => {
            // No arguments for these triggers
        }
        DeferTriggerKind::Timer | DeferTriggerKind::Idle => {
            // Timer takes its delay as first argument; idle takes its optional
            // timeout (`idle(100ms)`) when one was given.
            if let Some(d) = delay {
                args.push(OutputExpression::Literal(Box::new_in(
                    LiteralExpr { value: LiteralValue::Number(d), source_span: None },
                    &allocator,
                )));
            }
        }
        DeferTriggerKind::Viewport => {
            // Hydrate triggers don't support targets
            if modifier == DeferOpModifierKind::Hydrate {
                if let Some(opts) = options {
                    args.push(opts);
                }
            } else {
                // Always emit the first arg: slot number or null if unresolved.
                // Angular: o.literal(op.trigger.targetSlot?.slot ?? null)
                args.push(match target_slot {
                    Some(slot) => OutputExpression::Literal(Box::new_in(
                        LiteralExpr { value: LiteralValue::Number(slot as f64), source_span: None },
                        &allocator,
                    )),
                    None => OutputExpression::Literal(Box::new_in(
                        LiteralExpr { value: LiteralValue::Null, source_span: None },
                        &allocator,
                    )),
                });

                // The steps are `null` too if the target was not found
                // (`targetSlotViewSteps !== 0` in Angular's reify.ts).
                if target_slot_view_steps != Some(0) {
                    args.push(create_view_steps_literal(allocator, target_slot_view_steps));
                } else if options.is_some() {
                    // Need to push null placeholder if options follow
                    args.push(OutputExpression::Literal(Box::new_in(
                        LiteralExpr { value: LiteralValue::Null, source_span: None },
                        &allocator,
                    )));
                }

                if let Some(opts) = options {
                    args.push(opts);
                }
            }
        }
        DeferTriggerKind::Interaction | DeferTriggerKind::Hover => {
            // Hydrate triggers don't support targets
            if modifier != DeferOpModifierKind::Hydrate {
                // Always emit the first arg: slot number or null if unresolved.
                // Angular: o.literal(op.trigger.targetSlot?.slot ?? null)
                args.push(match target_slot {
                    Some(slot) => OutputExpression::Literal(Box::new_in(
                        LiteralExpr { value: LiteralValue::Number(slot as f64), source_span: None },
                        &allocator,
                    )),
                    None => OutputExpression::Literal(Box::new_in(
                        LiteralExpr { value: LiteralValue::Null, source_span: None },
                        &allocator,
                    )),
                });

                if target_slot_view_steps != Some(0) {
                    args.push(create_view_steps_literal(allocator, target_slot_view_steps));
                }
            }
        }
    }

    // Select instruction based on trigger kind and modifier
    let instruction = match (trigger, modifier) {
        // None modifier (regular defer)
        (DeferTriggerKind::Idle, DeferOpModifierKind::None) => Identifiers::DEFER_ON_IDLE,
        (DeferTriggerKind::Immediate, DeferOpModifierKind::None) => Identifiers::DEFER_ON_IMMEDIATE,
        (DeferTriggerKind::Timer, DeferOpModifierKind::None) => Identifiers::DEFER_ON_TIMER,
        (DeferTriggerKind::Viewport, DeferOpModifierKind::None) => Identifiers::DEFER_ON_VIEWPORT,
        (DeferTriggerKind::Interaction, DeferOpModifierKind::None) => {
            Identifiers::DEFER_ON_INTERACTION
        }
        (DeferTriggerKind::Hover, DeferOpModifierKind::None) => Identifiers::DEFER_ON_HOVER,
        (DeferTriggerKind::Never, DeferOpModifierKind::None) => Identifiers::DEFER_HYDRATE_NEVER,
        // Prefetch modifier
        (DeferTriggerKind::Idle, DeferOpModifierKind::Prefetch) => {
            Identifiers::DEFER_PREFETCH_ON_IDLE
        }
        (DeferTriggerKind::Immediate, DeferOpModifierKind::Prefetch) => {
            Identifiers::DEFER_PREFETCH_ON_IMMEDIATE
        }
        (DeferTriggerKind::Timer, DeferOpModifierKind::Prefetch) => {
            Identifiers::DEFER_PREFETCH_ON_TIMER
        }
        (DeferTriggerKind::Viewport, DeferOpModifierKind::Prefetch) => {
            Identifiers::DEFER_PREFETCH_ON_VIEWPORT
        }
        (DeferTriggerKind::Interaction, DeferOpModifierKind::Prefetch) => {
            Identifiers::DEFER_PREFETCH_ON_INTERACTION
        }
        (DeferTriggerKind::Hover, DeferOpModifierKind::Prefetch) => {
            Identifiers::DEFER_PREFETCH_ON_HOVER
        }
        (DeferTriggerKind::Never, DeferOpModifierKind::Prefetch) => {
            Identifiers::DEFER_HYDRATE_NEVER
        }
        // Hydrate modifier
        (DeferTriggerKind::Idle, DeferOpModifierKind::Hydrate) => {
            Identifiers::DEFER_HYDRATE_ON_IDLE
        }
        (DeferTriggerKind::Immediate, DeferOpModifierKind::Hydrate) => {
            Identifiers::DEFER_HYDRATE_ON_IMMEDIATE
        }
        (DeferTriggerKind::Timer, DeferOpModifierKind::Hydrate) => {
            Identifiers::DEFER_HYDRATE_ON_TIMER
        }
        (DeferTriggerKind::Viewport, DeferOpModifierKind::Hydrate) => {
            Identifiers::DEFER_HYDRATE_ON_VIEWPORT
        }
        (DeferTriggerKind::Interaction, DeferOpModifierKind::Hydrate) => {
            Identifiers::DEFER_HYDRATE_ON_INTERACTION
        }
        (DeferTriggerKind::Hover, DeferOpModifierKind::Hydrate) => {
            Identifiers::DEFER_HYDRATE_ON_HOVER
        }
        (DeferTriggerKind::Never, DeferOpModifierKind::Hydrate) => Identifiers::DEFER_HYDRATE_NEVER,
    };

    create_instruction_call_stmt(allocator, core_namespace, instruction, args)
}

/// Creates an ɵɵdeferWhen() call statement.
///
/// The ɵɵdeferWhen instruction takes a condition expression that determines
/// when the deferred content should be loaded. For prefetch and hydrate modifiers,
/// it uses ɵɵdeferPrefetchWhen and ɵɵdeferHydrateWhen respectively.
pub fn create_defer_when_stmt<'a>(
    allocator: &'a oxc_allocator::Allocator,
    core_namespace: &'a str,
    modifier: DeferOpModifierKind,
    condition: OutputExpression<'a>,
) -> OutputStatement<'a> {
    let mut args = OxcVec::new_in(&allocator);
    args.push(condition);

    let instruction = match modifier {
        DeferOpModifierKind::Prefetch => Identifiers::DEFER_PREFETCH_WHEN,
        DeferOpModifierKind::Hydrate => Identifiers::DEFER_HYDRATE_WHEN,
        DeferOpModifierKind::None => Identifiers::DEFER_WHEN,
    };

    create_instruction_call_stmt(allocator, core_namespace, instruction, args)
}
