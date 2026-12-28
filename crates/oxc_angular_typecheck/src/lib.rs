//! Type checking of Angular templates with TypeScript 7.
//!
//! ngtsc type checks a template by generating a type-check block for its component, adding it to
//! the `ts.Program` as a `foo.ngtypecheck.ts` file, asking TypeScript for the diagnostics and
//! mapping them back through the `/*start,end*/` comments in the block. This crate is the
//! TypeScript half of that, in process and in Rust, on top of tsrs: [`config`] reads the tsconfig,
//! [`Session`] is the program, [`checker`] maps the diagnostics back, [`extended`],
//! [`template_semantics`] and [`validation`] are ngtsc's own checks, and [`compile`] puts it all
//! together as ngc does. The blocks come from `oxc_angular_tcb` as [`CheckFile`]s, which [`project`]
//! makes from the files of the program. [`driver`] goes the whole way, from the path of a tsconfig to
//! all diagnostics.
//!
//! Nothing of tsrs runs before the first [`config::Config`] is read: no thread is started and no
//! memory is reserved.

mod additions;
pub mod check_file;
pub mod checker;
pub mod command_line;
pub mod compile;
pub mod config;
mod config_files;
pub mod diagnostic;
pub mod driver;
pub mod entry_point;
pub mod errors;
mod expose_symbol;
pub mod extended;
pub mod foreign_component;
pub mod format;
pub mod host;
mod inclusion;
mod kept;
mod library;
pub mod limits;
mod links;
mod missing_heads;
mod namespace_imports;
mod older_messages;
pub mod overlay;
mod own_errors;
mod own_parsing;
pub mod probe;
pub mod project;
mod resolver;
mod seen;
pub mod session;
mod shape;
pub mod source_text;
pub mod tcb_util;
pub mod template_diagnostic;
pub mod template_semantics;
mod used_files;
pub mod validation;

pub use check_file::CheckFile;
pub use config::Config;
pub use diagnostic::Diagnostic;
pub use driver::{Changes, NgProgram};
pub use overlay::Overlay;
pub use session::{ProgramChanges, Session, Settings, UpdateStats, configure, on_workers};
