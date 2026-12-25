//! Compares this crate with Angular's own block generator, on golden files that
//! `tools/oracle/main.cjs` wrote.

mod blocks;
mod codegen;
mod contexts;
mod environment;
mod golden;
mod host_elements;
mod out_of_band;
mod projects;
#[expect(dead_code, reason = "the tests of `oxc_angular_binder` use the rest")]
#[path = "../../oxc_angular_binder/tests/support/mod.rs"]
mod support;
