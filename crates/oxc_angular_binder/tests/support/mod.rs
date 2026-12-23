//! What the golden-file tests of `oxc_angular_binder` and `oxc_angular_tcb` share: the reader of
//! the files, the text forms of `tools/oracle/describe.cjs`, and the comparison.
//!
//! The files come from Angular's own compiler; see `crates/oxc_angular_tcb/tools/oracle/main.cjs`.

pub mod compare;
pub mod describe;
pub mod golden;
