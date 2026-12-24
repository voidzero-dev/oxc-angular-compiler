//! Ensures that all `@let` declarations in a template are used.

use oxc_angular_binder::nodes::NodeKey;
use oxc_angular_binder::t2_api::TemplateEntity;
use oxc_angular_compiler::ast::r3::R3LetDeclaration;
use rustc_hash::FxHashSet;

use crate::extended::api::{TemplateContext, VisitedNode};

/// `ClassAnalysis`.
#[derive(Default)]
pub struct Analysis<'t, 'a> {
    all_let_declarations: Vec<&'t R3LetDeclaration<'a>>,
    used_let_declarations: FxHashSet<NodeKey>,
}

impl<'t, 'a> Analysis<'t, 'a> {
    pub fn visit_node(&mut self, ctx: &TemplateContext<'_, 't, 'a>, node: VisitedNode<'t, 'a>) {
        match node {
            VisitedNode::LetDeclaration(node) => self.all_let_declarations.push(node),
            VisitedNode::Expression(node) => {
                if let Some(TemplateEntity::LetDeclaration(target)) =
                    ctx.template.bound.get_expression_target(node)
                {
                    self.used_let_declarations.insert(NodeKey::of(target));
                }
            }
            _ => {}
        }
    }

    /// Reports what is not used, after all nodes were visited.
    pub fn finish(self, ctx: &mut TemplateContext<'_, 't, 'a>) {
        for declaration in self.all_let_declarations {
            if !self.used_let_declarations.contains(&NodeKey::of(declaration)) {
                let name = declaration.name.as_str();
                ctx.report(
                    ctx.template.offsets.span(ctx.changes.let_declaration_span(declaration)),
                    &format!("@let {name} is declared but its value is never read."),
                );
            }
        }
    }
}
