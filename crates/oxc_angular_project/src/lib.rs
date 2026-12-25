//! The classes and scopes of an Angular project, as its templates are checked against them.
//!
//! To check a template, one has to know the directives and pipes that it can use, and to write
//! the types of these into another file. This crate answers both. It reads each source file and
//! declaration file once into a record, and follows the references between the records.
//!
//! ```text
//! text -> record::FileRecord        sources, typings     one file, in parallel, kept
//!      -> project::Project          exports, updates     which file and class a name is
//!      -> registry::Registry        metadata, scopes     what classes mean to each other
//!      -> scope::TypeCheckScope     binder tables        what a template is checked in
//! ```
//!
//! The block of a template is written from this by `oxc_angular_tcb`, and TypeScript's checker is
//! in `oxc_angular_typecheck`. This crate depends on neither.
//!
//! # Owners
//!
//! The crate is written by two people. A file is changed by its owner only. The types that both use
//! change after an agreement.
//!
//! | owner   | files                                                                           |
//! | ------- | ------------------------------------------------------------------------------- |
//! | both    | [`ids`], [`options`], [`record`], [`parsed`], [`reference`], [`diagnostics`]    |
//! | sources | [`sources`], [`operators`], [`inheritance`]                                     |
//! | graph   | [`host`], [`slots`], [`typings`], [`project`], [`evaluator`], [`registry`], [`scope`] |
//!
//! [`reference`]: mod@reference
//!
//! *sources* gives *graph* the function [`sources::read_source`] and its parts for declaration
//! files, [`sources::read_template`], [`sources::complete_class`] and [`inheritance::flatten`].
//! *graph* gives *sources* [`project::Project::resolve`] and
//! [`registry::Registry::base_class`].
//!
//! What is not there yet says so with "Not ported yet" in its documentation and returns nothing, so
//! the tests fail by what they compare.
//!
//! # Upstream
//!
//! A port of parts of `@angular/compiler-cli`, `src/ngtsc/{metadata,scope,imports}` and of what
//! `annotations` and `partial_evaluator` do for them. Each file names the upstream files at its head.
//! Not part of the port: what only the compiler needs, such as remote scopes, resource loading and
//! the semantic graph, local compilation, and aliases by an `UnifiedModulesHost`.

pub mod diagnostics;
pub mod evaluator;
pub mod host;
pub mod ids;
pub mod inheritance;
pub mod operators;
pub mod options;
pub mod parsed;
pub mod project;
pub mod record;
pub mod reference;
pub mod registry;
pub mod scope;
pub mod slots;
pub mod sources;
pub mod typings;
