//! Compares this crate with Angular's own compiler, on golden files that `tools/oracle/main.cjs`
//! wrote.

mod angular_cli;
mod cases;
mod compilations;
mod configs;
mod driver;
mod projects;
mod reports;
mod robustness;
mod sessions;
mod spellings;
#[expect(dead_code, reason = "the tests of `oxc_angular_binder` use the rest")]
#[path = "../../oxc_angular_binder/tests/support/mod.rs"]
mod support;
mod template_diagnostics;
mod updates;
mod used_files;
mod versions;
