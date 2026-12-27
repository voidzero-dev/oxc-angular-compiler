//! What a check gets, and the walk over a template.
//!
//! Ports `ngtsc/typecheck/extended/api/{api,format-extended-error}.ts`, and
//! `CombinedRecursiveAstVisitor` (`compiler/src/combined_visitor.ts`).

use oxc_angular_binder::changes::{Change, Changes};
use oxc_angular_binder::directive_matching::is_explicit_ng_template;
use oxc_angular_binder::offsets::{OffsetMap, SourceRange};
use oxc_angular_binder::t2_api::TemplateEntity;
use oxc_angular_binder::t2_binder::R3BoundTarget;
use oxc_angular_compiler::ast::expression::{
    AbsoluteSourceSpan, AngularExpression, Binary, PropertyRead, UnaryOperator,
};
use oxc_angular_compiler::ast::r3::{
    R3BoundAttribute, R3BoundEvent, R3BoundText, R3DeferredBlock, R3DeferredBlockTriggers,
    R3Directive, R3Element, R3ForLoopBlock, R3IcuPlaceholder, R3IfBlock, R3LetDeclaration, R3Node,
    R3SwitchBlock, R3Template, R3TemplateAttr, R3TextAttribute,
};
use oxc_angular_tcb::type_check_block::DeclaredDirectives;
use oxc_span::Span;

use crate::check_file::{FindingPlace, RelatedMessage, TemplateFinding};
use crate::diagnostic::Category;
use crate::errors::append_message_text;
use crate::probe::{Candidate, ExpressionKind, Probe, Question, SymbolQuery};
use crate::source_text::SourceText;

/// The template of a component, as the binder has seen it.
#[derive(Clone, Copy)]
pub struct CheckedTemplate<'t, 'a> {
    /// The id of the component's block, such as `tcb1`.
    pub id: &'t str,
    /// Whether the component is standalone (`TypeCheckableDirectiveMeta.isStandalone`).
    pub is_standalone: bool,
    /// What the version of Angular does like the newest one.
    pub changes: Changes,
    /// The nodes.
    pub nodes: &'t [R3Node<'a>],
    /// What the names in it mean.
    pub bound: &'t R3BoundTarget<'t, 'a>,
    /// The directives that the block of the component has a variable for. Only an Angular version
    /// that asks for the directives of a symbol needs them.
    pub declared: &'t DeclaredDirectives,
    /// The text that the spans of the nodes count in.
    pub text: &'t str,
    /// Where the nodes are in `file`.
    pub offsets: &'t OffsetMap,
    /// The file that has the template: the source file, or the text of an indirect or external
    /// template.
    pub file: &'t SourceText,
}

/// An attribute, and where it is.
pub struct Attribute<'t, T> {
    pub node: &'t T,
    /// Whether it is a part of a `*directive`: those have their spans from another place.
    pub is_template_attr: bool,
}

impl<T> Clone for Attribute<'_, T> {
    fn clone(&self) -> Self {
        *self
    }
}

impl<T> Copy for Attribute<'_, T> {}

/// A node that a check looks at. What no check looks at is left out.
#[derive(Clone, Copy)]
pub enum VisitedNode<'t, 'a> {
    Element(&'t R3Element<'a>),
    Template(&'t R3Template<'a>),
    TextAttribute(Attribute<'t, R3TextAttribute<'a>>),
    BoundAttribute(Attribute<'t, R3BoundAttribute<'a>>),
    BoundEvent(&'t R3BoundEvent<'a>),
    IfBlock(&'t R3IfBlock<'a>),
    SwitchBlock(&'t R3SwitchBlock<'a>),
    ForLoopBlock(&'t R3ForLoopBlock<'a>),
    DeferredBlock(&'t R3DeferredBlock<'a>),
    LetDeclaration(&'t R3LetDeclaration<'a>),
    Expression(&'t AngularExpression<'a>),
}

/// `TemplateContext`: the template, and where the diagnostics of a check go.
pub struct TemplateContext<'c, 't, 'a> {
    pub template: &'c CheckedTemplate<'t, 'a>,
    pub code: u32,
    pub category: Category,
    pub found: &'c mut Vec<Candidate>,
    /// What the version of Angular does like the newest one.
    pub changes: Changes,
    /// `DOC_PAGE_BASE_URL`
    pub doc_page_base_url: &'c str,
    /// `EXTENDED_ERROR_DETAILS_PAGE_BASE_URL`
    pub error_details_page_base_url: &'c str,
}

impl<'t, 'a> CheckedTemplate<'t, 'a> {
    /// Where an attribute's span is.
    pub fn attribute_span<T>(&self, attribute: Attribute<'_, T>, span: Span) -> SourceRange {
        if attribute.is_template_attr {
            self.offsets.moved_span(span)
        } else {
            self.offsets.span(span)
        }
    }

    /// The text of an expression, or of a part of it.
    pub fn text_of(&self, span: AbsoluteSourceSpan) -> &'t str {
        self.text.get(span.start as usize..span.end as usize).unwrap_or_default()
    }

    /// `getSymbolOfNode(...)` if its kind is `Expression`.
    pub fn expression_symbol(&self, node: &AngularExpression<'a>) -> Option<SymbolQuery> {
        // A pipe has a symbol of its own kind.
        if matches!(node, AngularExpression::BindingPipe(_))
            || self.bound.get_expression_target(node).is_some()
        {
            return None;
        }
        // The `name` part of a property write and `ASTWithName` do not have their own
        // AST so there is no way to retrieve a `Symbol` for just the `name` via a specific node.
        let written = match node {
            AngularExpression::PropertyRead(_) => Some(node),
            AngularExpression::Binary(binary) if binary.operation.is_assignment() => {
                Some(binary.left.unwrap_write_target())
            }
            AngularExpression::Unary(unary) if is_update_operation(unary.operator) => {
                Some(unary.expr.unwrap_write_target())
            }
            _ => None,
        };
        let (span, kind) = match (written, node) {
            (Some(AngularExpression::PropertyRead(read)), _) => {
                (read.name_span, ExpressionKind::PropertyRead)
            }
            (_, AngularExpression::SafePropertyRead(read)) => {
                let name_span = self.offsets.absolute_span(read.name_span);
                let is_exact = self.changes.has(Change::SafeNavigationChains);
                let is_native = self.changes.has(Change::NativeSafeNavigation);
                let kind = ExpressionKind::SafePropertyRead { name_span, is_exact, is_native };
                (read.source_span, kind)
            }
            _ => (node.source_span(), ExpressionKind::Other),
        };
        let looks_in_casts = self.changes.has(Change::PlacesInCasts);
        Some(SymbolQuery::Expression {
            span: self.offsets.absolute_span(span),
            kind,
            looks_in_casts,
        })
    }

    /// `getSymbolOfNode(...)` if its kind is `Variable` or `LetDeclaration`.
    pub fn local_symbol(&self, target: TemplateEntity<'_, '_>) -> Option<SymbolQuery> {
        match target {
            TemplateEntity::Variable(node) => {
                Some(SymbolQuery::Variable(self.offsets.moved_span(node.source_span)))
            }
            TemplateEntity::LetDeclaration(node) => {
                Some(SymbolQuery::LetDeclaration(self.offsets.span(node.source_span)))
            }
            TemplateEntity::Reference(_) => None,
        }
    }
}

/// `Unary.isUpdateOperation`.
pub fn is_update_operation(operator: UnaryOperator) -> bool {
    matches!(operator, UnaryOperator::Increment | UnaryOperator::Decrement)
}

impl TemplateContext<'_, '_, '_> {
    fn finding(&self, span: SourceRange, message: String) -> TemplateFinding {
        TemplateFinding {
            id: self.template.id.to_string(),
            place: FindingPlace::Template,
            span,
            category: self.category,
            code: self.code,
            message,
            related: Vec::<RelatedMessage>::new(),
        }
    }

    /// An expression as the parser of the version returns it: once it left out parentheses.
    pub fn parsed<'e, 'x>(&self, mut node: &'e AngularExpression<'x>) -> &'e AngularExpression<'x> {
        if !self.changes.has(Change::ParenthesizedExpressions) {
            while let AngularExpression::ParenthesizedExpression(parenthesized) = node {
                node = &parenthesized.expression;
            }
        }
        node
    }

    /// `formatExtendedError`.
    fn format_extended_error(&self, message: &str) -> String {
        let Self { code, error_details_page_base_url: base, .. } = self;
        if !self.changes.has(Change::ExtendedDiagnosticLinks) {
            return message.to_string();
        }
        let is_without_code = self.changes.has(Change::NoCodesInMessages);
        let mut text =
            if is_without_code { message.to_string() } else { format!("NG{code}: {message}") };
        append_message_text(&mut text, &format!("Find more at {base}/NG{code}"));
        text
    }

    /// Reports `message` with a link to its page.
    pub fn report(&mut self, span: SourceRange, message: &str) {
        let message = self.format_extended_error(message);
        self.report_plain(span, message);
    }

    /// Reports `message` as it is.
    pub fn report_plain(&mut self, span: SourceRange, message: String) {
        let finding = self.finding(span, message);
        self.found.push(finding.into());
    }

    /// Reports `message` if the type checker answers `question` about `symbol` with yes: at `span`,
    /// or where `place` is.
    pub fn report_if(
        &mut self,
        (symbol, question): (SymbolQuery, Question),
        (span, place): (SourceRange, Option<SymbolQuery>),
        message: &str,
    ) {
        let candidate = self.candidate((symbol, question), (span, place), message, None);
        self.found.push(candidate);
    }

    /// A diagnostic for [`report_if`](Self::report_if), or `otherwise`.
    pub fn candidate(
        &self,
        (symbol, question): (SymbolQuery, Question),
        (span, place): (SourceRange, Option<SymbolQuery>),
        message: &str,
        otherwise: Option<Candidate>,
    ) -> Candidate {
        let finding = self.finding(span, self.format_extended_error(message));
        Candidate { finding, probe: Some(Box::new(Probe { symbol, question, place, otherwise })) }
    }
}

/// Checks if the given AST node originates from a `KeyedRead` (indexed access) by unwrapping
/// parentheses, non-null assertions, and traversing the receivers of safe navigation operations
/// (`?.` property access, `?.[]` keyed access, `?.()` calls).
pub fn is_access_from_unchecked_index(mut node: &AngularExpression<'_>) -> bool {
    loop {
        node = match node {
            AngularExpression::KeyedRead(_) => return true,
            AngularExpression::SafePropertyRead(node) => &node.receiver,
            AngularExpression::SafeKeyedRead(node) => &node.receiver,
            AngularExpression::SafeCall(node) => &node.receiver,
            AngularExpression::ParenthesizedExpression(node) => &node.expression,
            AngularExpression::NonNullAssert(node) => &node.expression,
            _ => return false,
        }
    }
}

/// The triggers of a `@defer` that are there, in the order of the source.
pub fn sorted_by_source<T>(
    triggers: impl IntoIterator<Item = T>,
    span: impl Fn(&T) -> Span,
) -> Vec<T> {
    let mut triggers: Vec<T> = triggers.into_iter().collect();
    triggers.sort_by_key(|trigger| span(trigger).start);
    triggers
}

/// `TemplateVisitor`: calls `visit` for each node of a template, before those in it.
pub struct TemplateVisitor<F> {
    pub visit: F,
    /// The changes that the version of Angular has.
    pub changes: Changes,
    /// Whether it is in the attributes of a structural directive, such as `*ngIf`.
    pub is_in_structural_directive: bool,
}

impl<'t, 'a: 't, F: FnMut(VisitedNode<'t, 'a>, bool)> TemplateVisitor<F> {
    fn found(&mut self, node: VisitedNode<'t, 'a>) {
        (self.visit)(node, self.is_in_structural_directive);
    }

    pub fn visit_all(&mut self, nodes: &'t [R3Node<'a>]) {
        for node in nodes {
            self.node(node);
        }
    }

    fn node(&mut self, node: &'t R3Node<'a>) {
        match node {
            R3Node::BoundText(node) => self.bound_text(node),
            R3Node::Element(node) => {
                self.found(VisitedNode::Element(node));
                self.attributes(&node.attributes, &node.inputs, &node.outputs);
                self.directives(&node.directives);
                self.visit_all(&node.children);
            }
            R3Node::Template(node) => self.template(node),
            R3Node::Content(node) => self.visit_all(&node.children),
            R3Node::Icu(node) => {
                for (_, text) in &node.vars {
                    self.bound_text(text);
                }
                for (_, placeholder) in &node.placeholders {
                    if let R3IcuPlaceholder::BoundText(text) = placeholder {
                        self.bound_text(text);
                    }
                }
            }
            R3Node::DeferredBlock(node) => self.deferred_block(node),
            R3Node::DeferredBlockPlaceholder(node) => self.visit_all(&node.children),
            R3Node::DeferredBlockLoading(node) => self.visit_all(&node.children),
            R3Node::DeferredBlockError(node) => self.visit_all(&node.children),
            R3Node::SwitchBlock(node) => {
                self.found(VisitedNode::SwitchBlock(node));
                self.expression(&node.expression);
                for group in &node.groups {
                    for case in &group.cases {
                        if let Some(expression) = &case.expression {
                            self.expression(expression);
                        }
                    }
                    self.visit_all(&group.children);
                }
            }
            R3Node::SwitchBlockCaseGroup(node) => self.visit_all(&node.children),
            R3Node::ForLoopBlock(node) => {
                self.found(VisitedNode::ForLoopBlock(node));
                self.expression(&node.expression.ast);
                self.visit_all(&node.children);
                if let Some(empty) = &node.empty {
                    self.visit_all(&empty.children);
                }
            }
            R3Node::ForLoopBlockEmpty(node) => self.visit_all(&node.children),
            R3Node::IfBlock(node) => {
                self.found(VisitedNode::IfBlock(node));
                for branch in &node.branches {
                    if let Some(expression) = &branch.expression {
                        self.expression(expression);
                    }
                    self.visit_all(&branch.children);
                }
            }
            R3Node::IfBlockBranch(node) => self.visit_all(&node.children),
            R3Node::BoundaryBlock(node) => {
                self.visit_all(&node.children);
                for error in &node.error_blocks {
                    if let Some(expression) = &error.expression {
                        self.expression(expression);
                    }
                    self.visit_all(&error.children);
                }
            }
            R3Node::BoundaryErrorBlock(node) => self.visit_all(&node.children),
            R3Node::ContentBlock(node) => self.visit_all(&node.children),
            R3Node::LetDeclaration(node) => {
                self.found(VisitedNode::LetDeclaration(node));
                self.expression(&node.value);
            }
            R3Node::Component(node) => {
                self.attributes(&node.attributes, &node.inputs, &node.outputs);
                self.directives(&node.directives);
                self.visit_all(&node.children);
            }
            R3Node::Directive(node) => {
                self.attributes(&node.attributes, &node.inputs, &node.outputs);
            }
            R3Node::Comment(_)
            | R3Node::Text(_)
            | R3Node::Variable(_)
            | R3Node::Reference(_)
            | R3Node::UnknownBlock(_)
            | R3Node::HostElement(_) => {}
        }
    }

    fn template(&mut self, node: &'t R3Template<'a>) {
        self.found(VisitedNode::Template(node));
        let is_explicit = is_explicit_ng_template(node.tag_name.as_deref(), self.changes);
        let (inputs, outputs) = if is_explicit {
            (&node.inputs[..], &node.outputs[..])
        } else {
            // Only visit input/outputs if this isn't an inline template node generated for a
            // structural directive (like `<div *ngIf></div>`). These nodes would be visited when
            // the underlying element of an inline template node is processed.
            (&[][..], &[][..])
        };
        self.attributes(&node.attributes, inputs, outputs);
        self.directives(&node.directives);
        // `templateAttrs` aren't transferred over to the inner element so we always have to visit
        // them.
        self.is_in_structural_directive = !is_explicit;
        for attr in &node.template_attrs {
            match attr {
                R3TemplateAttr::Text(node) => self
                    .found(VisitedNode::TextAttribute(Attribute { node, is_template_attr: true })),
                R3TemplateAttr::Bound(node) => {
                    self.bound_attribute(Attribute { node, is_template_attr: true });
                }
            }
        }
        self.is_in_structural_directive = false;
        self.visit_all(&node.children);
    }

    fn attributes(
        &mut self,
        attributes: &'t [R3TextAttribute<'a>],
        inputs: &'t [R3BoundAttribute<'a>],
        outputs: &'t [R3BoundEvent<'a>],
    ) {
        for node in attributes {
            self.found(VisitedNode::TextAttribute(Attribute { node, is_template_attr: false }));
        }
        for node in inputs {
            self.bound_attribute(Attribute { node, is_template_attr: false });
        }
        for node in outputs {
            self.found(VisitedNode::BoundEvent(node));
            self.expression(&node.handler);
        }
    }

    fn directives(&mut self, directives: &'t [R3Directive<'a>]) {
        for node in directives {
            self.attributes(&node.attributes, &node.inputs, &node.outputs);
        }
    }

    fn bound_attribute(&mut self, attribute: Attribute<'t, R3BoundAttribute<'a>>) {
        self.found(VisitedNode::BoundAttribute(attribute));
        self.expression(&attribute.node.value);
    }

    fn bound_text(&mut self, node: &'t R3BoundText<'a>) {
        self.expression(&node.value);
    }

    fn deferred_block(&mut self, node: &'t R3DeferredBlock<'a>) {
        self.found(VisitedNode::DeferredBlock(node));
        // Visit the hydrate triggers first to match their insertion order.
        for triggers in [&node.hydrate_triggers, &node.triggers, &node.prefetch_triggers] {
            let R3DeferredBlockTriggers { when, viewport, .. } = triggers;
            let when = when.as_ref().map(|when| (when.source_span, &when.value));
            let viewport = viewport
                .as_ref()
                .and_then(|viewport| Some((viewport.source_span, viewport.options.as_ref()?)));
            let expressions = when.into_iter().chain(viewport);
            for (_, expression) in sorted_by_source(expressions, |&(span, _)| span) {
                self.expression(expression);
            }
        }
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

    fn expression(&mut self, node: &'t AngularExpression<'a>) {
        self.found(VisitedNode::Expression(node));
        node.for_each_child(|child| self.expression(child));
    }
}

/// The parts of `(a.b)` and `a.b!` that a check looks through.
pub fn as_property_read<'t, 'a>(node: &'t AngularExpression<'a>) -> Option<&'t PropertyRead<'a>> {
    match node {
        AngularExpression::PropertyRead(read) => Some(read),
        _ => None,
    }
}

/// A binary expression.
pub fn as_binary<'t, 'a>(node: &'t AngularExpression<'a>) -> Option<&'t Binary<'a>> {
    match node {
        AngularExpression::Binary(binary) => Some(binary),
        _ => None,
    }
}
