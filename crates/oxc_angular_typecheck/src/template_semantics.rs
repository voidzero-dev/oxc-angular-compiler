//! Verifies the semantics of a template: that nothing is written to its variables.
//!
//! Ports `ngtsc/typecheck/template_semantics/src/template_semantics_checker.ts`.

use std::sync::Arc;

use oxc_angular_binder::changes::{Change, Changes};
use oxc_angular_binder::t2_api::TemplateEntity;
use oxc_angular_compiler::ast::expression::{AngularExpression, ParsedEventType, PropertyRead};
use oxc_angular_compiler::ast::r3::{R3BoundEvent, R3Directive, R3Node};

use crate::check_file::{FindingPlace, RelatedMessage, TemplateFinding};
use crate::diagnostic::{Category, NO_CODE, ng_error_code};
use crate::errors::code::WRITE_TO_READ_ONLY_VARIABLE;
use crate::extended::{CheckedTemplate, is_update_operation};
use crate::probe::{Candidate, Probe, Question};
use crate::source_text::SourceText;

/// ngtsc calls `ngErrorCode` twice for this one, so it prints `NG998005`. Before it did arithmetic
/// there it parsed `-99-998005`, of which only `-99` is a number: it printed `TS-99`.
fn code_of_illegal_write(changes: Changes) -> u32 {
    if changes.has(Change::GuideLinks) {
        ng_error_code(WRITE_TO_READ_ONLY_VARIABLE).unsigned_abs()
    } else {
        NO_CODE
    }
}

/// `TemplateSemanticsChecker.getDiagnosticsForComponent`: what is wrong with a template, some of it
/// if the type checker agrees. `source` is the file of the component.
pub fn get_diagnostics_for_component(
    template: &CheckedTemplate<'_, '_>,
    source: &Arc<SourceText>,
) -> Vec<Candidate> {
    let changes = template.changes;
    let mut visitor =
        TemplateSemanticsVisitor { template, source, changes, diagnostics: Vec::new() };
    visitor.visit_all(template.nodes);
    visitor.diagnostics
}

/// Visitor that verifies the semantics of a template, and of the expressions in it.
struct TemplateSemanticsVisitor<'c, 't, 'a> {
    template: &'c CheckedTemplate<'t, 'a>,
    source: &'c Arc<SourceText>,
    changes: Changes,
    diagnostics: Vec<Candidate>,
}

impl<'a> TemplateSemanticsVisitor<'_, '_, 'a> {
    /// `TmplAstRecursiveVisitor`, as far as there are events in it.
    fn visit_all(&mut self, nodes: &[R3Node<'a>]) {
        for node in nodes {
            match node {
                R3Node::Element(node) => {
                    self.events(&node.outputs);
                    self.directives(&node.directives);
                    self.visit_all(&node.children);
                }
                R3Node::Template(node) => {
                    self.events(&node.outputs);
                    self.directives(&node.directives);
                    self.visit_all(&node.children);
                }
                R3Node::Component(node) => {
                    self.events(&node.outputs);
                    self.directives(&node.directives);
                    self.visit_all(&node.children);
                }
                R3Node::Directive(node) => self.events(&node.outputs),
                R3Node::Content(node) => self.visit_all(&node.children),
                R3Node::DeferredBlock(node) => {
                    self.visit_all(&node.children);
                    if let Some(block) = &node.placeholder {
                        self.visit_all(&block.children);
                    }
                    if let Some(block) = &node.loading {
                        self.visit_all(&block.children);
                    }
                    if let Some(block) = &node.error {
                        self.visit_all(&block.children);
                    }
                }
                R3Node::DeferredBlockPlaceholder(node) => self.visit_all(&node.children),
                R3Node::DeferredBlockLoading(node) => self.visit_all(&node.children),
                R3Node::DeferredBlockError(node) => self.visit_all(&node.children),
                R3Node::SwitchBlock(node) => {
                    for group in &node.groups {
                        self.visit_all(&group.children);
                    }
                }
                R3Node::SwitchBlockCaseGroup(node) => self.visit_all(&node.children),
                R3Node::ForLoopBlock(node) => {
                    self.visit_all(&node.children);
                    if let Some(empty) = &node.empty {
                        self.visit_all(&empty.children);
                    }
                }
                R3Node::ForLoopBlockEmpty(node) => self.visit_all(&node.children),
                R3Node::IfBlock(node) => {
                    for branch in &node.branches {
                        self.visit_all(&branch.children);
                    }
                }
                R3Node::IfBlockBranch(node) => self.visit_all(&node.children),
                R3Node::BoundaryBlock(node) => {
                    self.visit_all(&node.children);
                    for block in &node.error_blocks {
                        self.visit_all(&block.children);
                    }
                }
                R3Node::BoundaryErrorBlock(node) => self.visit_all(&node.children),
                R3Node::ContentBlock(node) => self.visit_all(&node.children),
                R3Node::Comment(_)
                | R3Node::Text(_)
                | R3Node::BoundText(_)
                | R3Node::Icu(_)
                | R3Node::Variable(_)
                | R3Node::Reference(_)
                | R3Node::UnknownBlock(_)
                | R3Node::LetDeclaration(_)
                | R3Node::HostElement(_) => {}
            }
        }
    }

    fn directives(&mut self, directives: &[R3Directive<'a>]) {
        for directive in directives {
            self.events(&directive.outputs);
        }
    }

    fn events(&mut self, events: &[R3BoundEvent<'a>]) {
        for event in events {
            self.expression(&event.handler, event);
        }
    }

    /// `ExpressionsSemanticsVisitor`.
    fn expression(&mut self, ast: &AngularExpression<'a>, context: &R3BoundEvent<'a>) {
        // The target of an update operator can be wrapped in parentheses or a non-null assertion
        // (e.g. `(value)++` or `value!++`), neither of which affect what is being written to.
        let written = match ast {
            AngularExpression::Binary(binary) if binary.operation.is_assignment() => {
                Some(&binary.left)
            }
            AngularExpression::Unary(unary) if is_update_operation(unary.operator) => {
                Some(unary.expr.unwrap_write_target())
            }
            _ => None,
        };
        if let Some(written) = written {
            self.check_for_illegal_write_in_event_binding(written, context);
        }
        // Always recurse since the right-hand side may contain other writes (e.g. `prop = y++`).
        // Between the time when writes had a class of their own and the one with update operators
        // nobody thought of that.
        if matches!(written, Some(AngularExpression::PropertyRead(_)))
            && self.changes.has(Change::AssignmentsAsBinary)
            && !self.changes.has(Change::WritesInWrittenValues)
        {
            return;
        }
        ast.for_each_child(|child| self.expression(child, context));
        // Only check top-level property reads inside two-way bindings for illegal assignments.
        if context.event_type == ParsedEventType::TwoWay
            && std::ptr::eq(ast, &raw const context.handler)
        {
            self.check_for_illegal_write_in_two_way_binding(ast, context);
        }
    }

    fn check_for_illegal_write_in_event_binding(
        &mut self,
        ast: &AngularExpression<'a>,
        context: &R3BoundEvent<'a>,
    ) {
        if !should_check_for_illegal_writes(ast) {
            return;
        }
        if let Some(target @ TemplateEntity::Variable(variable)) =
            self.template.bound.get_expression_target(ast)
        {
            let name = variable.name.as_str();
            let finding = self.make_illegal_template_var_diagnostic(target, context, format!(
                "Cannot use variable '{name}' as the left-hand side of an assignment expression. Template variables are read-only."
            ));
            self.diagnostics.push(finding.into());
        }
    }

    fn check_for_illegal_write_in_two_way_binding(
        &mut self,
        ast: &AngularExpression<'a>,
        context: &R3BoundEvent<'a>,
    ) {
        if !should_check_for_illegal_writes(ast) {
            return;
        }
        let Some(target) = self.template.bound.get_expression_target(ast) else { return };
        let name = target.name();
        let message = match target {
            TemplateEntity::Variable(_) => format!(
                "Cannot use a non-signal variable '{name}' in a two-way binding expression. Template variables are read-only."
            ),
            TemplateEntity::LetDeclaration(_) => format!(
                "Cannot use non-signal @let declaration '{name}' in a two-way binding expression. @let declarations are read-only."
            ),
            TemplateEntity::Reference(_) => return,
        };
        // Two-way bindings to template variables are only allowed if the variables are signals.
        let Some(symbol) = self.template.local_symbol(target) else { return };
        let finding = self.make_illegal_template_var_diagnostic(target, context, message);
        let probe = Probe { symbol, question: Question::IsNotSignal, place: None, otherwise: None };
        self.diagnostics.push(Candidate { finding, probe: Some(Box::new(probe)) });
    }

    fn make_illegal_template_var_diagnostic(
        &self,
        target: TemplateEntity<'_, '_>,
        expression_node: &R3BoundEvent<'a>,
        message: String,
    ) -> TemplateFinding {
        let offsets = self.template.offsets;
        let span = match target {
            TemplateEntity::Variable(variable) => {
                offsets.moved_span(variable.value_span.unwrap_or(variable.source_span))
            }
            TemplateEntity::LetDeclaration(declaration) => {
                offsets.span(self.changes.let_declaration_span(declaration))
            }
            TemplateEntity::Reference(_) => offsets.span(target.source_span()),
        };
        TemplateFinding {
            id: self.template.id.to_string(),
            place: FindingPlace::Template,
            span: offsets.span(expression_node.handler_span),
            category: Category::Error,
            code: code_of_illegal_write(self.changes),
            message,
            related: vec![RelatedMessage {
                text: format!("'{}' is declared here.", target.name()),
                span,
                // Upstream says the source file, also if the template is in another.
                file: Some(Arc::clone(self.source)),
            }],
        }
    }
}

/// `shouldCheckForIllegalWrites`: whether `ast` is a name without a receiver.
fn should_check_for_illegal_writes(ast: &AngularExpression<'_>) -> bool {
    let AngularExpression::PropertyRead(read) = ast else { return false };
    let PropertyRead { receiver, .. } = &**read;
    matches!(receiver, AngularExpression::ImplicitReceiver(_) | AngularExpression::ThisReceiver(_))
}
