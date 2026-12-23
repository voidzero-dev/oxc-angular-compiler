//! Spike: template type checking for the Oxc Angular compiler on top of tsrs.
//!
//! ngtsc type checks a template by generating a type-check block for its component, adding it to the `ts.Program` as a
//! `foo.ngtypecheck.ts` shim, asking TypeScript for the diagnostics and mapping them back through the
//! `/*start,end*/` comments in the block. This crate is the TypeScript half of that, in process and in Rust:
//! [`Session`] is the program, [`Overlay`] holds the shims, [`translate`] maps the diagnostics back and [`query`]
//! answers what the extended checks ask. Generating the blocks is not part of the spike.

pub mod overlay;
pub mod query;
pub mod session;
pub mod translate;

pub use overlay::Overlay;
pub use session::{Session, Settings, UpdateStats, configure};
