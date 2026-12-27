//! The imports that the decorators dropped in JIT mode use.
//!
//! ngtsc's transform drops a decorator that it can't read (`@(Inject(T)) a`).
//! TypeScript has checked the file by then, so what the decorator names has a
//! use as a value, and its import stays.
//!
//! See: `transformConstructor` and `transformClassElement` in ngtsc's
//! `transformers/downlevel_decorators_transform/downlevel_decorators_transform.ts`

use oxc_ast::ast::{Decorator, IdentifierReference, Program};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Scoping;
use oxc_span::Span;
use oxc_str::Ident;
use rustc_hash::FxHashSet;

/// The imports, by their local names, that the decorators of `program` at the
/// places `dropped` use as values. Few files have such a decorator.
pub(super) fn imports_in<'a, 's>(
    dropped: impl Iterator<Item = &'s Span>,
    program: &Program<'a>,
    scoping: impl FnOnce() -> &'s Scoping,
) -> FxHashSet<Ident<'a>> {
    let dropped: FxHashSet<Span> = dropped.copied().collect();
    if dropped.is_empty() {
        return FxHashSet::default();
    }
    let mut uses =
        Uses { dropped, scoping: scoping(), in_dropped: false, imports: FxHashSet::default() };
    uses.visit_program(program);
    uses.imports
}

struct Uses<'s, 'a> {
    dropped: FxHashSet<Span>,
    scoping: &'s Scoping,
    in_dropped: bool,
    imports: FxHashSet<Ident<'a>>,
}

impl<'a> Visit<'a> for Uses<'_, 'a> {
    fn visit_decorator(&mut self, decorator: &Decorator<'a>) {
        let outer = self.in_dropped;
        self.in_dropped |= self.dropped.contains(&decorator.span);
        walk::walk_decorator(self, decorator);
        self.in_dropped = outer;
    }

    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if self.in_dropped
            && let Some(reference) = id.reference_id.get()
            && let reference = self.scoping.get_reference(reference)
            && !reference.is_type()
            && let Some(symbol) = reference.symbol_id()
            && self.scoping.symbol_flags(symbol).is_import()
        {
            self.imports.insert(id.name);
        }
    }
}
