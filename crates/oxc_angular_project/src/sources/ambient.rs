//! The `declare module 'name'` and `declare global` blocks of a file.
//!
//! Owner: sources. Ported from TypeScript's binder (`bindModuleDeclaration`,
//! `setExportContextFlag`): such a block has exports like a file, and what is in the file around it is
//! outside of it. So it gets a record of its own, see [`Project::block`].
//!
//! [`Project::block`]: crate::project::Project::block

use oxc_ast::ast::{Program, Statement, TSModuleBlock};
use oxc_span::Span;

/// A block, or a `declare module 'name';` without one.
pub struct AmbientBlock<'a> {
    /// The declaration.
    pub span: Span,
    /// What is in it.
    pub body: Option<&'a TSModuleBlock<'a>>,
    /// The statements around it, from the inside to those of the file.
    pub around: Vec<&'a [Statement<'a>]>,
}

/// A block of a file by its place among them, in the order of the text. A `global` can be in a
/// `declare module`, and comes after that.
pub fn ambient_block<'a>(program: &'a Program<'a>, place: u32) -> Option<AmbientBlock<'a>> {
    let mut left = place;
    find(&program.body, &mut Vec::new(), &mut left)
}

fn find<'a>(
    statements: &'a [Statement<'a>],
    around: &mut Vec<&'a [Statement<'a>]>,
    left: &mut u32,
) -> Option<AmbientBlock<'a>> {
    around.push(statements);
    for statement in statements {
        let (span, body) = match statement {
            Statement::TSExternalModuleDeclaration(module) => (module.span, module.body.as_deref()),
            Statement::TSGlobalDeclaration(global) => (global.span, Some(&global.body)),
            _ => continue,
        };
        if *left == 0 {
            let around = around.iter().rev().copied().collect();
            return Some(AmbientBlock { span, body, around });
        }
        *left -= 1;
        if let Some(body) = body
            && let Some(found) = find(&body.body, around, left)
        {
            return Some(found);
        }
    }
    around.pop();
    None
}

#[cfg(test)]
mod tests {
    use oxc_allocator::Allocator;

    use super::ambient_block;
    use crate::parsed::ParsedFile;

    #[test]
    fn counts_the_blocks_of_a_file() {
        let text = "
            declare module 'a' { global { const A: 1; } const B: 1; }
            namespace N { }
            declare module 'b';
            declare global { }";
        let allocator = Allocator::default();
        let file = ParsedFile::parse("/a.d.ts", text, &allocator).unwrap();
        let found = (0..).map_while(|place| ambient_block(file.program, place));
        let found = found.map(|block| {
            let start = &text[block.span.start as usize..];
            (start.split(' ').next().unwrap(), block.body.is_some(), block.around.len())
        });
        let found: Vec<_> = found.collect();
        assert_eq!(
            found,
            [
                ("declare", true, 1),
                ("global", true, 2),
                ("declare", false, 1),
                ("declare", true, 1)
            ]
        );
    }
}
