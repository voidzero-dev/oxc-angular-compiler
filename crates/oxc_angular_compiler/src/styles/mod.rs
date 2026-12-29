//! CSS style processing for Angular components.
//!
//! This module provides functionality for:
//! - Style encapsulation (emulating Shadow DOM scoping)
//! - CSS transformation for component-scoped styles

mod encapsulation;
mod minify;
mod namespace;
mod replace;

pub use encapsulation::{
    MAX_NESTED_RULE_DEPTH, encapsulate_style, encapsulate_style_for_version, shim_css_text,
    shim_css_text_for_version,
};
pub use minify::{
    StyleBrowsers, StyleFeatures, StyleTargets, finalize_component_style, minify_component_style,
};
pub use namespace::{
    CSS_VAR_NAMESPACE_PLACEHOLDER, namespace_css_variables, namespace_style_binding_name,
};
