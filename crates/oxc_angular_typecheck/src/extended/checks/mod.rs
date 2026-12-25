//! The checks. Ports `ngtsc/typecheck/extended/checks/*/index.ts`, a file each.

pub mod defer_trigger_misconfiguration;
pub mod interpolated_signal_not_invoked;
pub mod invalid_banana_in_box;
pub mod missing_control_flow_directive;
pub mod missing_ngforof_let;
pub mod missing_structural_directive;
pub mod nullish_coalescing_not_nullable;
pub mod numeric_css_property_requires_unit;
pub mod optional_chain_not_nullable;
pub mod skip_hydration_not_static;
pub mod suffix_not_supported;
pub mod text_attribute_not_binding;
pub mod uninvoked_function_in_event_binding;
pub mod uninvoked_function_in_text_interpolation;
pub mod uninvoked_track_function;
pub mod unparenthesized_nullish_coalescing;
pub mod unused_let_declaration;
