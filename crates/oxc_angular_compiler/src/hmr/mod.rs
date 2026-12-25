//! Hot Module Replacement (HMR) support for Angular components.
//!
//! This module provides functionality to generate HMR code for Angular components,
//! enabling fast refresh during development.
//!
//! ## HMR Architecture
//!
//! Angular's HMR works through several stages:
//!
//! 1. **Initialization**: Each component gets a `Cmp_HmrLoad()` function call
//!    that sets up listeners for hot updates.
//!
//! 2. **Update Detection**: When a component file changes, the Vite dev server
//!    sends an `angular:component-update` event.
//!
//! 3. **Module Replacement**: The component's metadata is replaced at runtime
//!    using `ɵɵreplaceMetadata()`.
//!
//! ## Generated Code Pattern
//!
//! That of the latest version; [`HmrForm`] has the differences of the others.
//!
//! ```javascript
//! // HMR Initialization (added after component class)
//! const id = "src%2Fcmp.ts%40Cmp";
//! function Cmp_HmrLoad(t) {
//!   import(/* @vite-ignore */ i0.ɵɵgetReplaceMetadataURL(id, t, import.meta.url)).then(
//!     (m) => m.default && i0.ɵɵreplaceMetadata(Cmp, m.default, [i0], [Dep, TOKEN], import.meta, id));
//! }
//! Cmp_HmrLoad(Date.now());
//! import.meta.hot?.on("angular:component-update", (d) => d.id === id && Cmp_HmrLoad(d.timestamp));
//!
//! // HMR Update Module (served by Vite middleware)
//! export default function Cmp_UpdateMetadata(Cmp, ɵɵnamespaces, Dep, TOKEN) {
//!   const ɵhmr0 = ɵɵnamespaces[0];
//!   Cmp.ɵfac = /* the factory */;
//!   Cmp.ɵcmp = /*@__PURE__*/ ɵhmr0.ɵɵdefineComponent({ /* with the new template */ });
//! }
//! ```

mod dependencies;
mod form;
mod initializer;
mod styles;
mod update_module;

pub use dependencies::{
    HmrDependencies, HmrFunctionParameters, HmrLocalDependency, HmrMetadata,
    HmrNamespaceDependency, HmrReads, extract_hmr_dependencies, top_level_names,
};
pub use form::HmrForm;
pub use initializer::{HmrDefinition, compile_hmr_initializer, compile_hmr_update_callback};
pub use styles::generate_style_update_module;
pub use update_module::{
    HmrTemplateFields, HmrUpdateFunction, HmrUpdateModuleOptions, generate_hmr_update_module,
    generate_hmr_update_module_from_js,
};
