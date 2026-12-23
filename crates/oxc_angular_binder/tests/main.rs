//! Compares this crate with Angular's own binder, on golden files that
//! `crates/oxc_angular_tcb/tools/oracle/main.cjs` wrote.

mod ast;
mod binding;
#[expect(dead_code, reason = "the tests of `oxc_angular_tcb` use the rest")]
mod support;

use std::path::PathBuf;
use std::sync::LazyLock;

use support::compare;
use support::golden::{self, BindingFile};

/// The golden files, with their number of cases.
const FILES: [(&str, usize); 8] = [
    ("basic", 3),
    ("binding", 72),
    ("components", 33),
    ("diagnostics", 713),
    ("gen400", 5),
    ("host_bindings", 39),
    ("signals", 108),
    ("type_check_block", 212),
];

fn directory() -> PathBuf {
    golden::directory(env!("CARGO_MANIFEST_DIR"), "binder")
}

/// All golden files.
static GOLDEN: LazyLock<Vec<(String, BindingFile)>> = LazyLock::new(|| {
    let directory = directory();
    let files = compare::files(&directory, &FILES).into_iter();
    files
        .map(|(name, count)| {
            let file: BindingFile = golden::read(&directory.join(format!("{name}.json")));
            compare::check_count(&name, count, file.count, file.cases.len());
            (name, file)
        })
        .collect()
});
