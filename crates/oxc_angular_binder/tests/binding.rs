//! Checks the answers of the binder.

use oxc_allocator::{Allocator, Vec as ArenaVec};
use oxc_angular_compiler::ast::r3::R3HostElement;
use oxc_span::Span;
use oxc_str::Ident;

use crate::GOLDEN;
use crate::support::compare::Comparison;
use crate::support::describe;
use crate::support::golden::{BindingCase, Directive, Host};

/// The host element without its bindings, which the binder does not look at.
fn host_element<'a>(host: &Host, allocator: &'a Allocator) -> R3HostElement<'a> {
    let names = host.tag_names.iter().map(|name| Ident::from(allocator.alloc_str(name)));
    R3HostElement {
        tag_names: ArenaVec::from_iter_in(names, &allocator),
        bindings: ArenaVec::new_in(&allocator),
        listeners: ArenaVec::new_in(&allocator),
        source_span: Span::new(host.name_span.0, host.name_span.1),
    }
}

fn bind(case: &BindingCase, table: &[Directive], allocator: &Allocator) -> String {
    let host = case.target.host.as_ref().map(|host| host_element(host, allocator));
    case.target.with_bound(table, host.as_ref(), allocator, |bound, offsets| {
        let nodes = bound.target.template.unwrap_or_default();
        let (_, expressions) = describe::tree(nodes, None, offsets);
        let name = |id| describe::directive_name(bound, id);
        describe::bound_target(bound, &expressions, offsets, &name).join("\n")
    })
}

#[test]
#[ignore = "R3TargetBinder is not ported yet"]
fn answers_like_upstream() {
    let mut comparison = Comparison::default();
    let mut allocator = Allocator::default();
    for (file, golden) in GOLDEN.iter() {
        for case in &golden.cases {
            allocator.reset();
            comparison.case(file, &case.name, &case.expect.join("\n"), || {
                bind(case, &golden.directives, &allocator)
            });
        }
    }
    comparison.finish("bound targets");
}
