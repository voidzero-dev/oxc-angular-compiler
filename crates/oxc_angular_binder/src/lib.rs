//! The target binder of Angular templates.
//!
//! It answers what a parsed template means: which directives match a node, what a `#reference`
//! or a name in an expression stands for, which directive claims a binding, and what is inside a
//! `@defer` block. The type-check blocks of `oxc_angular_tcb` are written from its answers.
//!
//! A port of these files of `@angular/compiler`, one module each:
//!
//! | module                  | upstream                                         |
//! | ----------------------- | ------------------------------------------------ |
//! | [`t2_api`]              | `render3/view/t2_api.ts`                         |
//! | [`t2_binder`]           | `render3/view/t2_binder.ts`                      |
//! | [`directive_matching`]  | `directive_matching.ts`, `render3/view/util.ts`  |
//! | [`property_mapping`]    | `property_mapping.ts`                            |
//! | [`dom_element_schema`]  | `schema/dom_element_schema_registry.ts`          |
//!
//! [`nodes`] says how a node is identified, and [`offsets`] where a node is in the file that
//! holds the template, in the units ngtsc counts in. They have no upstream file: a JavaScript
//! object is its own identity, and upstream's spans have ngtsc's offsets from the start.

pub mod changes;
pub mod directive_matching;
pub mod dom_element_schema;
pub mod nodes;
pub mod offsets;
pub mod property_mapping;
pub mod t2_api;
pub mod t2_binder;
