//! This check implements warnings for unreachable or redundant `@defer` triggers.
//! Emits `ErrorCode.DEFER_TRIGGER_MISCONFIGURATION` with messages matching the project
//! guidelines.

use oxc_angular_compiler::ast::expression::{AngularExpression, LiteralMapKey, LiteralValue};
use oxc_angular_compiler::ast::r3::R3DeferredBlockTriggers;
use oxc_angular_compiler::output::emitter::format_number_like_js;
use oxc_span::Span;
use rustc_hash::FxHashMap;

use crate::extended::api::{TemplateContext, VisitedNode, sorted_by_source};

/// `TmplAstDeferredTrigger`, as far as the check needs it.
#[derive(Clone, Copy)]
enum Trigger<'t, 'a> {
    Bound,
    Never,
    Idle(Option<f64>),
    Immediate,
    Hover(Option<&'t str>),
    Timer(f64),
    Interaction(Option<&'t str>),
    Viewport(Option<&'t str>, Option<&'t AngularExpression<'a>>),
}

impl Trigger<'_, '_> {
    /// The name of the class in lower case, without `DeferredTrigger`.
    fn kind_name(self) -> &'static str {
        match self {
            Self::Bound => "bound",
            Self::Never => "never",
            Self::Idle(_) => "idle",
            Self::Immediate => "immediate",
            Self::Hover(_) => "hover",
            Self::Timer(_) => "timer",
            Self::Interaction(_) => "interaction",
            Self::Viewport(..) => "viewport",
        }
    }

    /// `formatTimedTrigger`.
    fn format_timed(self) -> String {
        match self {
            Self::Timer(delay) => format!("timer({}ms)", format_number_like_js(delay)),
            Self::Idle(Some(timeout)) => format!("idle({}ms)", format_number_like_js(timeout)),
            _ => "idle".to_string(),
        }
    }
}

/// The triggers that are defined, in the order of the source.
fn triggers<'t, 'a>(triggers: &'t R3DeferredBlockTriggers<'a>) -> Vec<(Span, Trigger<'t, 'a>)> {
    let R3DeferredBlockTriggers {
        when,
        idle,
        immediate,
        hover,
        timer,
        interaction,
        viewport,
        never,
    } = triggers;
    let all = [
        when.as_ref().map(|it| (it.source_span, Trigger::Bound)),
        idle.as_ref().map(|it| (it.source_span, Trigger::Idle(it.timeout))),
        immediate.as_ref().map(|it| (it.source_span, Trigger::Immediate)),
        hover.as_ref().map(|it| (it.source_span, Trigger::Hover(it.reference.as_deref()))),
        timer.as_ref().map(|it| (it.source_span, Trigger::Timer(it.delay))),
        interaction
            .as_ref()
            .map(|it| (it.source_span, Trigger::Interaction(it.reference.as_deref()))),
        viewport.as_ref().map(|it| {
            (it.source_span, Trigger::Viewport(it.reference.as_deref(), it.options.as_ref()))
        }),
        never.as_ref().map(|it| (it.source_span, Trigger::Never)),
    ];
    sorted_by_source(all.into_iter().flatten(), |&(span, _)| span)
}

/// The value of a primitive in an object literal; anything else is `null`.
fn primitive<'t, 'a>(node: &'t AngularExpression<'a>) -> &'t LiteralValue<'a> {
    match node {
        AngularExpression::LiteralPrimitive(literal) => &literal.value,
        _ => &LiteralValue::Null,
    }
}

/// `===` of two primitives.
#[expect(clippy::float_cmp, reason = "it is `===` of JavaScript")]
fn is_same(a: &LiteralValue<'_>, b: &LiteralValue<'_>) -> bool {
    match (a, b) {
        (LiteralValue::String(a), LiteralValue::String(b)) => a == b,
        (LiteralValue::Number(a), LiteralValue::Number(b)) => a == b,
        (LiteralValue::Boolean(a), LiteralValue::Boolean(b)) => a == b,
        (LiteralValue::Null, LiteralValue::Null)
        | (LiteralValue::Undefined, LiteralValue::Undefined) => true,
        _ => false,
    }
}

/// `areLiteralMapsEqual`.
fn are_literal_maps_equal(
    a: Option<&AngularExpression<'_>>,
    b: Option<&AngularExpression<'_>>,
) -> bool {
    fn entries<'t, 'a>(
        map: Option<&'t AngularExpression<'a>>,
    ) -> (usize, Vec<(&'t str, &'t LiteralValue<'a>)>) {
        let Some(AngularExpression::LiteralMap(map)) = map else { return (0, Vec::new()) };
        let entries = map.keys.iter().zip(&map.values).filter_map(|(key, value)| match key {
            LiteralMapKey::Property(key) => Some((key.key.as_str(), primitive(value))),
            LiteralMapKey::Spread(_) => None,
        });
        (map.keys.len(), entries.collect())
    }
    // Treat null and empty LiteralMaps as equivalent.
    let ((a_len, a), (b_len, b)) = (entries(a), entries(b));
    let b: FxHashMap<&str, &LiteralValue<'_>> = b.into_iter().collect();
    a_len == b_len
        && a.into_iter().all(|(key, value)| b.get(key).is_some_and(|other| is_same(value, other)))
}

pub fn visit_node(ctx: &mut TemplateContext<'_, '_, '_>, node: VisitedNode<'_, '_>) {
    let VisitedNode::DeferredBlock(node) = node else { return };
    // Gather actual trigger objects for mains and prefetch (only defined ones).
    let mains = triggers(&node.triggers);
    let prefetches = triggers(&node.prefetch_triggers);
    let block_span = ctx.template.offsets.span(node.source_span);

    // 'on immediate' dominance
    if mains.iter().any(|(_, trigger)| matches!(trigger, Trigger::Immediate)) {
        if mains.len() > 1 {
            ctx.report(block_span, "The 'immediate' trigger makes additional triggers redundant.");
        }
        if !prefetches.is_empty() {
            ctx.report(
                block_span,
                "Prefetch triggers have no effect because 'immediate' executes earlier.",
            );
        }
    }

    // `prefetch` without an explicit main trigger defaults the main trigger to `idle`.
    if mains.is_empty() && !prefetches.is_empty() {
        ctx.report(block_span, concat!(
            "Define a main trigger when using 'prefetch' triggers. ",
            "Without an explicit main trigger, @defer defaults to 'idle' and prefetch may have ",
            "no effect."
        ));
    }

    // If there is exactly one main and at least one prefetch, compare them.
    let [(_, main)] = mains[..] else { return };
    for (span, pre) in prefetches {
        let is_useless = match (main, pre) {
            // Delay-based pairs (timer/idle): warn when prefetch fires no sooner than main.
            (Trigger::Timer(main), Trigger::Timer(pre))
            | (Trigger::Idle(Some(main)), Trigger::Idle(Some(pre))) => pre >= main,
            (Trigger::Idle(main), Trigger::Idle(pre)) => main.is_none() && pre.is_none(),
            // Reference-based triggers (hover/interaction/viewport): warn if both
            // have identical configurations - same reference (or both null) and
            // same options (for viewport triggers).
            (Trigger::Hover(main), Trigger::Hover(pre))
            | (Trigger::Interaction(main), Trigger::Interaction(pre)) => main == pre,
            (Trigger::Viewport(main, main_options), Trigger::Viewport(pre, pre_options)) => {
                main == pre && are_literal_maps_equal(main_options, pre_options)
            }
            // Syntactic identical: same class for immediate/idle/never etc. (timers handled above).
            (Trigger::Immediate, Trigger::Immediate)
            | (Trigger::Never, Trigger::Never)
            | (Trigger::Bound, Trigger::Bound) => true,
            _ => false,
        };
        if !is_useless {
            continue;
        }
        let message = if matches!(main, Trigger::Timer(_) | Trigger::Idle(_)) {
            format!(
                "The Prefetch '{}' is not scheduled before the main '{}', \
                 so it won't run prior to rendering. Lower the prefetch timing or remove it.",
                pre.format_timed(),
                main.format_timed()
            )
        } else {
            format!(
                "Prefetch '{}' matches the main trigger and provides no benefit. \
                 Remove the prefetch modifier.",
                main.kind_name()
            )
        };
        ctx.report(ctx.template.offsets.span(span), &message);
    }
}
