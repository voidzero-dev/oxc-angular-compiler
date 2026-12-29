//! Checks that the parser of `oxc_angular_compiler` gives the binder and the block generator what
//! upstream's gives them: the same nodes, with the same spans.

use oxc_allocator::Allocator;

use crate::GOLDEN;
use crate::support::compare::Comparison;
use crate::support::describe;

#[test]
fn has_the_nodes_and_spans_of_upstream() {
    let mut comparison = Comparison::default();
    let mut allocator = Allocator::default();
    for (file, golden) in GOLDEN.iter() {
        for case in &golden.cases {
            let (Some(template), Some(tree)) = (&case.target.template, &case.tree) else {
                continue;
            };
            allocator.reset();
            comparison.case(file, &case.name, &tree.join("\n"), || {
                let (nodes, offsets) = template.parse(&allocator);
                describe::tree(nodes, None, &offsets).0.join("\n")
            });
        }
    }
    comparison.finish("templates");
}
