//! Compares what the port returns with the golden files.

use std::cell::Cell;
use std::fmt::Write;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::sync::Once;

use similar::TextDiff;

/// How many differences are printed; `ORACLE_DIFFS` is another number.
const DIFFS: usize = 3;
/// How many lines of a difference are printed.
const LINES: usize = 40;

/// Specs whose templates `oxc_angular_compiler` does not parse as upstream does, by the end of their
/// names. Their cases are expected to differ.
const KNOWN_GAPS: [&str; 3] = [
    // `@content` is only for foreign components, which Angular has no public API for.
    "should allow @content block when used as a direct child of a foreign component",
    "should allow @content (children, let ...) with parameters",
    "should allow the same @content block name under different foreign components",
];

thread_local! {
    static IS_QUIET: Cell<bool> = const { Cell::new(false) };
}

/// Runs `f` and returns the message of its panic, without the default message.
fn catch<T>(f: impl FnOnce() -> T) -> Result<T, String> {
    static HOOK: Once = Once::new();
    HOOK.call_once(|| {
        let hook = std::panic::take_hook();
        std::panic::set_hook(Box::new(move |info| {
            if !IS_QUIET.get() {
                hook(info);
            }
        }));
    });
    IS_QUIET.set(true);
    let result = catch_unwind(AssertUnwindSafe(f));
    IS_QUIET.set(false);
    result.map_err(|payload| {
        let message = payload.downcast_ref::<String>().map(String::as_str);
        message.or(payload.downcast_ref::<&str>().copied()).unwrap_or("panicked").to_string()
    })
}

/// Counts the cases that are identical, over any number of files.
#[derive(Default)]
pub struct Comparison {
    identical: usize,
    total: usize,
    report: String,
    /// The number of cases by the panic they ended with.
    panics: Vec<(String, usize)>,
    diffs: usize,
    /// The differences of `KNOWN_GAPS`.
    known: usize,
}

impl Comparison {
    /// Compares one case. `actual` may panic, which is a difference.
    pub fn case(
        &mut self,
        file: &str,
        name: &str,
        expected: &str,
        actual: impl FnOnce() -> String,
    ) {
        self.total += 1;
        let actual = catch(actual);
        if KNOWN_GAPS.iter().any(|spec| name.ends_with(spec)) && actual.as_deref() != Ok(expected) {
            self.known += 1;
            return;
        }
        let actual = match actual {
            Ok(actual) if actual == expected => {
                self.identical += 1;
                return;
            }
            Ok(actual) => actual,
            Err(message) => {
                match self.panics.iter_mut().find(|(known, _)| *known == message) {
                    Some((_, count)) => *count += 1,
                    None => self.panics.push((message, 1)),
                }
                return;
            }
        };
        self.diffs += 1;
        let limit = std::env::var("ORACLE_DIFFS").ok().and_then(|n| n.parse().ok());
        if self.diffs <= limit.unwrap_or(DIFFS) {
            let diff = TextDiff::from_lines(expected, &actual);
            let diff = diff.unified_diff().context_radius(1).header("ngtsc", "oxc").to_string();
            let (shown, rest) = match diff.match_indices('\n').nth(LINES) {
                Some((at, _)) => (&diff[..at], "\n..."),
                None => (diff.as_str(), ""),
            };
            writeln!(self.report, "\n{file}: {name}\n{shown}{rest}").unwrap();
        }
    }

    /// Prints the result and fails if a case differs.
    ///
    /// # Panics
    /// If a case differs that is not known to, or if none is identical. With `ORACLE_GOLDEN` there
    /// can be no case at all: a project need not have a host binding.
    #[expect(clippy::print_stdout, reason = "the result of the test")]
    pub fn finish(self, what: &str) {
        let known = match self.known {
            0 => String::new(),
            known => format!(", {known} known to differ"),
        };
        let summary = format!("{what}: {} of {} identical{known}", self.identical, self.total);
        println!("{summary}");
        let mut report = self.report;
        for (message, count) in &self.panics {
            writeln!(report, "\n{count} panicked: {message}").unwrap();
        }
        let can_be_empty = self.total == 0 && std::env::var_os("ORACLE_GOLDEN").is_some();
        let is_good =
            (self.identical > 0 || can_be_empty) && self.identical + self.known == self.total;
        assert!(is_good, "{summary}{report}");
    }
}

/// The names of the golden files. With `ORACLE_GOLDEN` these are all files in the directory;
/// otherwise they are `expected`, and no other file may be there.
///
/// # Panics
/// If the files are not the expected ones.
pub fn files(directory: &Path, expected: &[(&str, usize)]) -> Vec<(String, Option<usize>)> {
    let entries = std::fs::read_dir(directory)
        .unwrap_or_else(|error| panic!("{}: {error}", directory.display()));
    let mut names: Vec<String> = entries
        .filter_map(|entry| Some(entry.ok()?.file_name().to_str()?.strip_suffix(".json")?.into()))
        .collect();
    names.sort_unstable();
    if std::env::var_os("ORACLE_GOLDEN").is_some() {
        return names.into_iter().map(|name| (name, None)).collect();
    }
    assert!(names.iter().eq(expected.iter().map(|(name, _)| name)), "golden files: {names:?}");
    names.into_iter().zip(expected).map(|(name, &(_, count))| (name, Some(count))).collect()
}

/// Checks that a golden file has all its cases.
///
/// # Panics
/// If it has not.
pub fn check_count(name: &str, expected: Option<usize>, count: usize, cases: usize) {
    assert_eq!(cases, count, "{name} was cut short");
    assert_eq!(cases, expected.unwrap_or(count), "{name} has another number of cases");
    assert!(cases > 0, "{name} is empty");
}
