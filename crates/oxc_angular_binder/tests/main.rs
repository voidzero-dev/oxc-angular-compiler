//! Compares this crate with Angular's own binder, on golden files that
//! `crates/oxc_angular_tcb/tools/oracle/main.cjs` and, for the matcher and the schema,
//! `tools/golden.cjs` wrote.

mod ast;
mod binding;
mod changes;
mod directive_matching;
mod dom_element_schema;
mod property_mapping;
#[expect(dead_code, reason = "the tests of `oxc_angular_tcb` use the rest")]
mod support;
mod t2_binder;

use std::path::{Path, PathBuf};
use std::sync::LazyLock;

use support::compare;
use support::golden::{self, BindingFile};

/// The golden files, with their number of cases.
const FILES: [(&str, usize); 11] = [
    ("basic", 3),
    ("binding", 72),
    ("cases", 23),
    ("components", 33),
    ("diagnostics", 713),
    ("gen400", 5),
    ("host_bindings", 39),
    ("recovery", 15),
    ("selectorless", 6),
    ("signals", 108),
    ("type_check_block", 212),
];

fn directory() -> PathBuf {
    golden::directory(env!("CARGO_MANIFEST_DIR"), "binder")
}

/// A golden file of `tools/golden.cjs`. `BINDER_GOLDEN` is another directory with them.
fn upstream(name: &str) -> PathBuf {
    let directory = std::env::var_os("BINDER_GOLDEN").map_or_else(
        || Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/golden/upstream"),
        PathBuf::from,
    );
    directory.join(format!("{name}.json"))
}

/// The golden files of the binder.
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
