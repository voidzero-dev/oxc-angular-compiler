//! Parsers for Angular templates and expressions.
//!
//! This module contains:
//!
//! - [`expression`]: Parser for Angular binding expressions (interpolation, property bindings, pipes)
//! - [`html`]: Parser for HTML/Angular templates (elements, blocks, control flow)
//! - [`TemplateSyntax`]: What each Angular version reads

pub mod expression;
pub mod html;
mod source_depth;
mod syntax;

pub use syntax::{InterpolationMarkers, TemplateSyntax};

use oxc_diagnostics::OxcDiagnostic;

use crate::styles::MAX_NESTED_RULE_DEPTH;

/// How deep an expression may nest.
///
/// The depth is that of its tree: `(a)` is 3 deep (the parentheses, the read of `a`,
/// and the implicit receiver `a` is read from), and a chain such as `a + b + c` is
/// as deep as its nested form `(a + b) + c`. A deeper expression is not compiled: it
/// is reported with [`MAX_CALL_STACK_ERROR`].
///
/// The compiler walks expressions recursively, so a limit keeps any input from
/// overflowing the call stack. ngc (on Node's default stack) overflows its own
/// stack on expressions about 370 to 950 deep, depending on their shape, so every
/// expression ngc compiles is below this limit.
///
/// An expression at the limit needs a large stack (see [`MAX_TEMPLATE_DEPTH`]).
pub const MAX_EXPRESSION_DEPTH: usize = 2000;

/// How deep a template may nest.
///
/// Elements, blocks, ICUs and ICU cases inside each other count, and so do the
/// branches of one `@if` / `@else if` chain and the cases of one `@switch`, which
/// compile to nested conditional expressions. A deeper template is not compiled: it
/// is reported with [`MAX_CALL_STACK_ERROR`].
///
/// ngc overflows its stack on templates about 670 to 900 deep, and on chains of a
/// few thousand `@else if` or `@case` branches.
///
/// Compiling a template or expression near these limits needs a larger stack than
/// a thread's default (2 MiB for Rust threads, 8 MiB for most main threads): up to
/// about 20 MiB in an optimized build. A Rust caller that may get such input can do
/// as the NAPI binding does: compile with lower limits ([`with_depth_limits`]), and
/// only when the input nests deeper, again on a thread with a large stack
/// ([`on_large_stack`]).
pub const MAX_TEMPLATE_DEPTH: usize = 2000;

/// How deep a TypeScript or JavaScript source may nest.
///
/// Brackets, type arguments, arrow functions and the branches of a conditional or an
/// `else if` chain count; 4 assignments of `a = b = c` or 16 operators of `a + b + c` or
/// `a.b.c` count as one level. The depth is estimated from the text, since the parser
/// already recurses. A deeper source is not compiled: it is reported with
/// [`MAX_CALL_STACK_ERROR`].
///
/// TypeScript overflows its stack on brackets about 160 to 1600 deep, depending on what
/// they are, and an optimized build needs up to about 5 KiB of stack per level.
pub const MAX_SOURCE_DEPTH: usize = 5000;

/// How many bytes of stack a value may take that leads from file to file (`export const a = b`
/// with an imported `b`, a call of an imported function, an NgModule that exports an imported
/// one). A value that takes more can't be read, as one that isn't static.
///
/// An optimized build uses about 3 KiB per file, an unoptimized one about 11 KiB, so that this
/// is enough for 10,000 files. ngc overflows its stack on constants of 1,200 to 2,000 files.
pub const MAX_VALUE_STACK: usize = if cfg!(debug_assertions) { 128 << 20 } else { 32 << 20 };

/// The error for an expression, template or source nested deeper than
/// [`MAX_EXPRESSION_DEPTH`], [`MAX_TEMPLATE_DEPTH`] or [`MAX_SOURCE_DEPTH`]: the text of
/// the error ngc reports when its stack overflows on one.
pub const MAX_CALL_STACK_ERROR: &str = "RangeError: Maximum call stack size exceeded";

/// How deep templates, expressions, CSS rules, sources and values may nest on a thread (see
/// [`with_depth_limits`]).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DepthLimits {
    /// How deep a template may nest: [`MAX_TEMPLATE_DEPTH`] or less.
    pub template: usize,
    /// How deep an expression may nest: [`MAX_EXPRESSION_DEPTH`] or less.
    pub expression: usize,
    /// How many rule bodies deep nested CSS rules are scoped:
    /// [`MAX_NESTED_RULE_DEPTH`] or less.
    pub css: usize,
    /// How deep a TypeScript or JavaScript source may nest: [`MAX_SOURCE_DEPTH`] or less.
    pub source: usize,
    /// How many bytes of stack a value may take that leads from file to file:
    /// [`MAX_VALUE_STACK`] or less.
    pub value_stack: usize,
}

impl DepthLimits {
    /// The limits outside [`with_depth_limits`].
    pub const MAX: Self = Self {
        template: MAX_TEMPLATE_DEPTH,
        expression: MAX_EXPRESSION_DEPTH,
        css: MAX_NESTED_RULE_DEPTH,
        source: MAX_SOURCE_DEPTH,
        value_stack: MAX_VALUE_STACK,
    };
}

thread_local! {
    static DEPTH_LIMITS: std::cell::Cell<DepthLimits> = const { std::cell::Cell::new(DepthLimits::MAX) };
    static DEPTH_LIMIT_REACHED: std::cell::Cell<bool> = const { std::cell::Cell::new(false) };
}

/// The depth limits in force on this thread.
pub(crate) fn depth_limits() -> DepthLimits {
    DEPTH_LIMITS.get()
}

/// Records that the input nests deeper than a limit of [`depth_limits`].
pub(crate) fn depth_limit_reached() {
    DEPTH_LIMIT_REACHED.set(true);
}

/// Whether this thread's input nests deeper than a limit of [`depth_limits`], as far as it was
/// read.
#[cfg(feature = "cross_file_elision")]
pub(crate) fn is_depth_limit_reached() -> bool {
    DEPTH_LIMIT_REACHED.get()
}

/// The stack size of [`on_large_stack`]: enough for an input nested as deep as
/// [`DepthLimits::MAX`] allows. There an optimized build uses up to about 45 MiB, an
/// unoptimized one up to about 700 MiB. Only the part of the stack used is backed by memory.
const LARGE_STACK_SIZE: usize = if cfg!(debug_assertions) { 1 << 30 } else { 64 << 20 };

/// Runs `f` on a new thread with a stack that is large enough for any input the compiler
/// accepts.
///
/// # Errors
///
/// When the thread cannot start.
pub fn on_large_stack<T: Send>(f: impl FnOnce() -> T + Send) -> std::io::Result<T> {
    std::thread::scope(|scope| {
        let thread = std::thread::Builder::new()
            .name("oxc-angular-compile".to_string())
            .stack_size(LARGE_STACK_SIZE)
            .spawn_scoped(scope, f)?;
        Ok(thread.join().unwrap_or_else(|panic| std::panic::resume_unwind(panic)))
    })
}

/// Whether `source` (TypeScript or JavaScript) nests no deeper than [`DepthLimits::source`]
/// allows, so that it can be parsed on this thread. Otherwise it is not to be parsed.
pub fn source_fits(source: &str) -> bool {
    let fits = source_depth::nests_at_most(source, depth_limits().source);
    if !fits {
        depth_limit_reached();
    }
    fits
}

/// Whether `source` can be parsed on this thread. [`read_deep_source`] is for one that can't.
#[cfg(feature = "cross_file_elision")]
pub(crate) fn source_fits_here(source: &str) -> bool {
    source_depth::nests_at_most(source, depth_limits().source)
}

/// What `read` makes of a parse of `source`, which nests deeper than the limit here, on a thread
/// with a large stack. `None` when the source cannot be parsed there either.
#[cfg(feature = "cross_file_elision")]
pub(crate) fn read_deep_source<T: Send>(
    source: &str,
    read: impl FnOnce() -> T + Send,
) -> Option<T> {
    source_depth::nests_at_most(source, MAX_SOURCE_DEPTH)
        .then(|| on_large_stack(read).ok())
        .flatten()
}

/// The error for a source that does not [fit](source_fits).
pub(crate) fn too_deep_source() -> OxcDiagnostic {
    OxcDiagnostic::error(MAX_CALL_STACK_ERROR)
}

/// Runs `f` (a compilation) with lower depth limits, so that it needs little stack.
///
/// The stack a compilation needs grows with how deep its input nests, and at
/// [`DepthLimits::MAX`] it is more than most threads have. With lower limits, a
/// compilation can run on any thread: `Ok` is its result when the input nests no
/// deeper than `limits`. `Err` is its result when the input nests deeper (it reports
/// the input as too deep): run `f` again on a thread with a large stack, without
/// these limits, for the real result.
///
/// # Errors
///
/// `Err` holds `f`'s result when the input nests deeper than `limits`.
pub fn with_depth_limits<T>(limits: DepthLimits, f: impl FnOnce() -> T) -> Result<T, T> {
    /// Puts the thread's limits back, even if `f` panics.
    struct Restore(DepthLimits, bool);
    impl Drop for Restore {
        fn drop(&mut self) {
            DEPTH_LIMITS.set(self.0);
            DEPTH_LIMIT_REACHED.set(self.1);
        }
    }
    let _restore = Restore(DEPTH_LIMITS.replace(limits), DEPTH_LIMIT_REACHED.replace(false));
    let value = f();
    if DEPTH_LIMIT_REACHED.get() { Err(value) } else { Ok(value) }
}

/// Template parsing options.
///
/// These options control how the template parser processes HTML templates.
/// They mirror Angular's `ParseTemplateOptions` interface.
#[derive(Debug, Clone, Default)]
pub struct ParseTemplateOptions {
    /// Include whitespace nodes in the parsed output.
    /// When false (default), whitespace-only text nodes are removed
    /// and consecutive whitespace is collapsed.
    pub preserve_whitespaces: bool,

    /// Preserve original line endings instead of normalizing '\r\n' to '\n'.
    pub preserve_line_endings: bool,

    /// Preserve whitespace significant to rendering.
    /// This is separate from preserve_whitespaces and affects how
    /// whitespace near inline elements is handled.
    pub preserve_significant_whitespace: bool,

    /// Whether @ block syntax is enabled (@if, @for, @switch, etc.).
    pub enable_block_syntax: bool,

    /// Whether @let syntax is enabled.
    pub enable_let_syntax: bool,

    /// Whether selectorless component syntax is enabled.
    pub enable_selectorless: bool,

    /// Whether to tokenize ICU expansion forms.
    pub tokenize_expansion_forms: bool,

    /// Whether the line endings in the switch value of an ICU are normalized: for an inline
    /// template, or with `i18nNormalizeLineEndingsInICUs`.
    pub i18n_normalize_line_endings_in_icus: bool,

    /// The syntax the target Angular version reads.
    pub syntax: TemplateSyntax,

    /// Include HTML Comment nodes in output.
    pub collect_comment_nodes: bool,

    /// Characters considered as leading trivia for source maps.
    pub leading_trivia_chars: Option<Vec<char>>,

    /// Custom interpolation delimiters.
    /// Default is ("{{", "}}").
    pub interpolation: Option<(String, String)>,
}
