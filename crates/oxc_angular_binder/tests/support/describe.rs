//! The text forms of `tools/oracle/describe.cjs`, which has their description.

use std::fmt::{Display, Write};

use oxc_angular_binder::offsets::{OffsetMap, SourceRange};
use oxc_angular_binder::t2_api::{
    BindingConsumer, BindingKind, BindingNode, DirectiveId, DirectiveMeta, DirectiveOwner,
    ElementTrigger, ReferenceTarget, ScopedNode, TemplateEntity,
};
use oxc_angular_binder::t2_binder::R3BoundTarget;
use oxc_angular_compiler::AngularExpression;
use oxc_angular_compiler::ast::expression::{
    ASTWithSource, AbsoluteSourceSpan, ArrowFunction, BindingPipe, BindingPipeType, LiteralMapKey,
    LiteralValue, PropertyRead, TemplateLiteral,
};
use oxc_angular_compiler::ast::r3::{
    R3BoundAttribute, R3BoundEvent, R3BoundText, R3DeferredBlock, R3DeferredBlockTriggers,
    R3Directive, R3HostElement, R3IcuPlaceholder, R3Node, R3Reference, R3TemplateAttr, R3Text,
    R3TextAttribute, R3Variable,
};
use oxc_angular_compiler::output::emitter::format_number_like_js;
use oxc_span::Span;
use oxc_str::Ident;

/// The JSON form of a string.
fn text(value: &str) -> String {
    serde_json::to_string(value).unwrap()
}

fn list(values: impl IntoIterator<Item = String>) -> String {
    format!("[{}]", values.into_iter().collect::<Vec<_>>().join(" "))
}

/// Upstream has the span -1 to -1 on some nodes for host bindings; `u32::MAX` stands for it.
pub fn range(range: SourceRange) -> String {
    format!("{}-{}", range.start.cast_signed(), range.end.cast_signed())
}

/// The JSON form of a number.
fn number(value: f64) -> String {
    if value.is_finite() { format_number_like_js(value) } else { "null".into() }
}

/// Prints nodes with ngtsc's offsets.
#[derive(Clone, Copy)]
pub struct Printer<'o> {
    /// The offsets of the template.
    pub offsets: &'o OffsetMap,
}

impl Printer<'_> {
    fn span(self, span: Span) -> String {
        range(self.offsets.span(span))
    }

    fn optional_span(self, span: Option<Span>) -> String {
        span.map_or_else(|| "-".to_string(), |span| self.span(span))
    }

    fn moved_span(self, span: Span) -> String {
        range(self.offsets.moved_span(span))
    }

    fn absolute_span(self, span: AbsoluteSourceSpan) -> String {
        range(self.offsets.absolute_span(span))
    }

    /// Names a template node.
    pub fn scoped_node(self, node: ScopedNode<'_, '_>) -> String {
        let name = match node {
            ScopedNode::Template(_) => "Template",
            ScopedNode::HostElement(node) => return host_element_name(node),
            ScopedNode::SwitchBlockCaseGroup(_) => "SwitchBlockCaseGroup",
            ScopedNode::IfBlockBranch(_) => "IfBlockBranch",
            ScopedNode::ForLoopBlock(_) => "ForLoopBlock",
            ScopedNode::ForLoopBlockEmpty(_) => "ForLoopBlockEmpty",
            ScopedNode::DeferredBlock(_) => "DeferredBlock",
            ScopedNode::DeferredBlockError(_) => "DeferredBlockError",
            ScopedNode::DeferredBlockLoading(_) => "DeferredBlockLoading",
            ScopedNode::DeferredBlockPlaceholder(_) => "DeferredBlockPlaceholder",
            ScopedNode::BoundaryBlock(_) => "BoundaryBlock",
            ScopedNode::BoundaryErrorBlock(_) => "BoundaryErrorBlock",
            ScopedNode::Content(_) => "Content",
            ScopedNode::ContentBlock(node) => {
                return format!("ContentBlock({})@{}", node.name, self.span(node.source_span));
            }
        };
        format!("{name}@{}", self.span(node.source_span()))
    }

    /// Names a template node.
    pub fn owner(self, node: DirectiveOwner<'_, '_>) -> String {
        let name = match node {
            DirectiveOwner::Element(node) => format!("Element({})", node.name),
            DirectiveOwner::Component(node) => format!("Component({})", node.component_name),
            DirectiveOwner::Directive(node) => format!("Directive({})", node.name),
            DirectiveOwner::Template(node) => return self.scoped_node(node.into()),
            DirectiveOwner::HostElement(node) => return host_element_name(node),
        };
        format!("{name}@{}", self.span(node.source_span()))
    }

    /// Names a template node.
    pub fn entity(self, node: TemplateEntity<'_, '_>) -> String {
        match node {
            TemplateEntity::Reference(node) => {
                format!("Reference({})@{}", node.name, self.span(node.source_span))
            }
            TemplateEntity::Variable(node) => {
                format!("Variable({})@{}", node.name, self.moved_span(node.source_span))
            }
            TemplateEntity::LetDeclaration(node) => {
                format!("LetDeclaration({})@{}", node.name, self.span(node.source_span))
            }
        }
    }

    /// Names a template node. `is_moved` tells that it belongs to a `*directive`.
    pub fn binding(self, node: BindingNode<'_, '_>, is_moved: bool) -> String {
        let (kind, name) = match node {
            BindingNode::BoundAttribute(node) => ("BoundAttribute", &node.name),
            BindingNode::BoundEvent(node) => ("BoundEvent", &node.name),
            BindingNode::TextAttribute(node) => ("TextAttribute", &node.name),
        };
        let span = node.source_span();
        let span = if is_moved { self.moved_span(span) } else { self.span(span) };
        format!("{kind}({name})@{span}")
    }

    /// Names an expression node.
    pub fn expression_name(self, ast: &AngularExpression<'_>) -> String {
        let name = match ast {
            AngularExpression::PropertyRead(ast) => return self.property_read_name(ast),
            AngularExpression::BindingPipe(ast) => return self.pipe_name(ast),
            AngularExpression::SafePropertyRead(ast) => format!("({})", ast.name),
            _ => String::new(),
        };
        format!("{}{name}@{}", kind(ast), self.absolute_span(ast.source_span()))
    }

    /// Names an expression node.
    pub fn property_read_name(self, ast: &PropertyRead<'_>) -> String {
        format!("PropertyRead({})@{}", ast.name, self.absolute_span(ast.source_span))
    }

    /// Names an expression node.
    pub fn pipe_name(self, ast: &BindingPipe<'_>) -> String {
        format!("BindingPipe({})@{}", ast.name, self.absolute_span(ast.source_span))
    }

    /// Names a trigger of a `@defer` block.
    pub fn trigger(self, node: ElementTrigger<'_, '_>) -> String {
        let name = match node {
            ElementTrigger::Hover(_) => "HoverDeferredTrigger",
            ElementTrigger::Interaction(_) => "InteractionDeferredTrigger",
            ElementTrigger::Viewport(_) => "ViewportDeferredTrigger",
        };
        format!("{name}@{}", self.span(node.source_span()))
    }
}

/// The offsets of a host element are ngtsc's already.
pub fn host_element_name(node: &R3HostElement<'_>) -> String {
    let tag_names = node.tag_names.iter().map(Ident::as_str).collect::<Vec<_>>().join(",");
    let Span { start, end, .. } = node.source_span;
    format!("HostElement({tag_names})@{}", range(SourceRange { start, end }))
}

/// The name of upstream's class.
fn kind(ast: &AngularExpression<'_>) -> &'static str {
    match ast {
        AngularExpression::Empty(_) => "EmptyExpr",
        AngularExpression::ImplicitReceiver(_) => "ImplicitReceiver",
        AngularExpression::ThisReceiver(_) => "ThisReceiver",
        AngularExpression::Chain(_) => "Chain",
        AngularExpression::Conditional(_) => "Conditional",
        AngularExpression::PropertyRead(_) => "PropertyRead",
        AngularExpression::SafePropertyRead(_) => "SafePropertyRead",
        AngularExpression::KeyedRead(_) => "KeyedRead",
        AngularExpression::SafeKeyedRead(_) => "SafeKeyedRead",
        AngularExpression::BindingPipe(_) => "BindingPipe",
        AngularExpression::LiteralPrimitive(_) => "LiteralPrimitive",
        AngularExpression::LiteralArray(_) => "LiteralArray",
        AngularExpression::LiteralMap(_) => "LiteralMap",
        AngularExpression::Interpolation(_) => "Interpolation",
        AngularExpression::Binary(_) => "Binary",
        AngularExpression::Unary(_) => "Unary",
        AngularExpression::PrefixNot(_) => "PrefixNot",
        AngularExpression::TypeofExpression(_) => "TypeofExpression",
        AngularExpression::VoidExpression(_) => "VoidExpression",
        AngularExpression::NonNullAssert(_) => "NonNullAssert",
        AngularExpression::Call(_) => "Call",
        AngularExpression::SafeCall(_) => "SafeCall",
        AngularExpression::TaggedTemplateLiteral(_) => "TaggedTemplateLiteral",
        AngularExpression::TemplateLiteral(_) => "TemplateLiteral",
        AngularExpression::ParenthesizedExpression(_) => "ParenthesizedExpression",
        AngularExpression::RegularExpressionLiteral(_) => "RegularExpressionLiteral",
        AngularExpression::SpreadElement(_) => "SpreadElement",
        AngularExpression::ArrowFunction(_) => "ArrowFunction",
    }
}

/// Prints the parts of a template's tree that the binder and the block generator read, a line per
/// node, and collects the expressions it comes across.
pub fn tree<'t, 'a>(
    nodes: &'t [R3Node<'a>],
    host: Option<&'t R3HostElement<'a>>,
    offsets: &OffsetMap,
) -> (Vec<String>, Vec<&'t AngularExpression<'a>>) {
    let mut tree =
        Tree { printer: Printer { offsets }, lines: Vec::new(), expressions: Vec::new() };
    tree.nodes(0, nodes);
    if let Some(host) = host {
        tree.host_element(host);
    }
    (tree.lines, tree.expressions)
}

struct Tree<'o, 't, 'a> {
    printer: Printer<'o>,
    lines: Vec<String>,
    expressions: Vec<&'t AngularExpression<'a>>,
}

/// The spans that all blocks have.
macro_rules! block {
    ($tree:expr, $node:expr) => {
        format!(
            "s={} b={} n={}",
            $tree.printer.span($node.source_span),
            $tree.printer.span($node.start_source_span),
            $tree.printer.span($node.name_span)
        )
    };
}

/// The lists that elements, components and templates have.
macro_rules! element_like {
    ($self:expr, $depth:expr, $kind:expr, $name:expr, $node:expr) => {{
        let node = $node;
        let printer = $self.printer;
        let mut line = format!(
            "{} {} s={} b={} e={}",
            $kind,
            $name,
            printer.span(node.source_span),
            printer.span(node.start_source_span),
            printer.optional_span(node.end_source_span),
        );
        if node.is_self_closing {
            line += " selfClosing";
        }
        $self.line($depth, line);
        $self.attributes($depth + 1, &node.attributes);
        $self.inputs($depth + 1, &node.inputs);
        $self.outputs($depth + 1, &node.outputs);
        if !node.directives.is_empty() {
            $self.line($depth + 1, "directives:");
            for directive in &node.directives {
                $self.directive($depth + 2, directive);
            }
        }
    }};
}

impl<'t, 'a> Tree<'_, 't, 'a> {
    fn line(&mut self, depth: usize, line: impl Display) {
        self.lines.push(format!("{}{line}", "  ".repeat(depth)));
    }

    fn nodes(&mut self, depth: usize, nodes: &'t [R3Node<'a>]) {
        for node in nodes {
            self.node(depth, node);
        }
    }

    fn node(&mut self, depth: usize, node: &'t R3Node<'a>) {
        let printer = self.printer;
        match node {
            R3Node::Text(node) => self.text(depth, node),
            R3Node::BoundText(node) => self.bound_text(depth, node),
            R3Node::Element(node) => {
                let name =
                    format!("{}{}", text(&node.name), if node.is_void { " void" } else { "" });
                element_like!(self, depth, "Element", name, &**node);
                self.references(depth + 1, &node.references);
                self.nodes(depth + 1, &node.children);
            }
            R3Node::Component(node) => {
                let tag = node.tag_name.as_ref().map_or("-", Ident::as_str);
                let name =
                    format!("{} tag={tag} full={}", text(&node.component_name), node.full_name);
                element_like!(self, depth, "Component", name, &**node);
                self.references(depth + 1, &node.references);
                self.nodes(depth + 1, &node.children);
            }
            R3Node::Directive(node) => self.directive(depth, node),
            R3Node::Template(node) => {
                let name = node.tag_name.as_ref().map_or_else(|| "null".into(), |name| text(name));
                let expressions = self.expressions.len();
                element_like!(self, depth, "Template", name, &**node);
                if !node.template_attrs.is_empty() {
                    // Upstream's template has the very expressions of the node with the structural
                    // directive, and not copies. That node lists them.
                    self.expressions.truncate(expressions);
                }
                if !node.template_attrs.is_empty() {
                    self.line(depth + 1, "templateAttrs:");
                    for attribute in &node.template_attrs {
                        match attribute {
                            R3TemplateAttr::Text(node) => {
                                self.text_attribute(depth + 2, node, true);
                            }
                            R3TemplateAttr::Bound(node) => {
                                self.bound_attribute(depth + 2, node, true);
                            }
                        }
                    }
                }
                self.references(depth + 1, &node.references);
                if !node.variables.is_empty() {
                    self.line(depth + 1, "variables:");
                    // Those of an `<ng-template>` are `let-` attributes.
                    let is_moved =
                        !node.tag_name.as_ref().is_some_and(|name| name.ends_with("ng-template"));
                    for variable in &node.variables {
                        self.variable(depth + 2, variable, is_moved);
                    }
                }
                self.nodes(depth + 1, &node.children);
            }
            R3Node::Content(node) => {
                let mut line = format!(
                    "Content {} s={} b={} e={}",
                    text(&node.selector),
                    printer.span(node.source_span),
                    printer.span(node.start_source_span),
                    printer.optional_span(node.end_source_span)
                );
                if node.is_self_closing {
                    line += " selfClosing";
                }
                self.line(depth, line);
                self.attributes(depth + 1, &node.attributes);
                self.nodes(depth + 1, &node.children);
            }
            R3Node::ContentBlock(node) => {
                let line = format!("ContentBlock {} {}", text(&node.name), block!(self, node));
                self.line(depth, line);
                self.variables(depth + 1, &node.variables);
                self.nodes(depth + 1, &node.children);
            }
            R3Node::Icu(node) => {
                self.line(depth, format!("Icu s={}", printer.span(node.source_span)));
                for (name, value) in &node.vars {
                    self.line(depth + 1, format!("vars: {}", text(name)));
                    self.bound_text(depth + 2, value);
                }
                for (name, value) in &node.placeholders {
                    self.line(depth + 1, format!("placeholders: {}", text(name)));
                    match value {
                        R3IcuPlaceholder::Text(value) => self.text(depth + 2, value),
                        R3IcuPlaceholder::BoundText(value) => self.bound_text(depth + 2, value),
                    }
                }
            }
            R3Node::DeferredBlock(node) => self.deferred_block(depth, node),
            R3Node::BoundaryBlock(node) => {
                self.line(depth, format!("BoundaryBlock {}", block!(self, node)));
                self.nodes(depth + 1, &node.children);
                for node in &node.error_blocks {
                    let expression = self.optional_expression(node.expression.as_ref());
                    let line = format!("BoundaryErrorBlock {} {expression}", block!(self, node));
                    self.line(depth, line);
                    self.variables(depth + 1, &node.context_variables);
                    self.nodes(depth + 1, &node.children);
                }
            }
            R3Node::SwitchBlock(node) => {
                let expression = self.expression(&node.expression);
                self.line(depth, format!("SwitchBlock {} {expression}", block!(self, node)));
                if let Some(check) = &node.exhaustive_check {
                    let expression = self.optional_expression(check.expression.as_ref());
                    let line =
                        format!("SwitchExhaustiveCheck {} {expression}", block!(self, check));
                    self.line(depth + 1, line);
                }
                for group in &node.groups {
                    self.line(depth + 1, format!("SwitchBlockCaseGroup {}", block!(self, group)));
                    for case in &group.cases {
                        let expression = self.optional_expression(case.expression.as_ref());
                        let line = format!("SwitchBlockCase {} {expression}", block!(self, case));
                        self.line(depth + 2, line);
                    }
                    self.nodes(depth + 2, &group.children);
                }
            }
            R3Node::ForLoopBlock(node) => {
                let expression = self.expression_with_source(&node.expression);
                let track_by = node.track_by.as_ref().map(|track_by| &track_by.ast);
                let track_by = self.optional_expression(track_by);
                let line = format!(
                    "ForLoopBlock {} m={} t={} {expression} {track_by}",
                    block!(self, node),
                    printer.span(node.main_block_span),
                    printer.optional_span(node.track_keyword_span)
                );
                self.line(depth, line);
                self.variable(depth + 1, &node.item, true);
                self.variables(depth + 1, &node.context_variables);
                self.nodes(depth + 1, &node.children);
                if let Some(node) = &node.empty {
                    self.line(depth, format!("ForLoopBlockEmpty {}", block!(self, node)));
                    self.nodes(depth + 1, &node.children);
                }
            }
            R3Node::IfBlock(node) => {
                self.line(depth, format!("IfBlock {}", block!(self, node)));
                for node in &node.branches {
                    let expression = self.optional_expression(node.expression.as_ref());
                    let line = format!("IfBlockBranch {} {expression}", block!(self, node));
                    self.line(depth + 1, line);
                    if let Some(alias) = &node.expression_alias {
                        self.variable(depth + 2, alias, true);
                    }
                    self.nodes(depth + 2, &node.children);
                }
            }
            R3Node::UnknownBlock(node) => {
                let line = format!(
                    "UnknownBlock {} s={}",
                    text(&node.name),
                    printer.span(node.source_span)
                );
                self.line(depth, line);
            }
            R3Node::LetDeclaration(node) => {
                let expression = self.expression(&node.value);
                let line = format!(
                    "LetDeclaration {} s={} n={} v={} {expression}",
                    text(&node.name),
                    printer.span(node.source_span),
                    printer.span(node.name_span),
                    printer.span(node.value_span)
                );
                self.line(depth, line);
            }
            // These are inside other nodes.
            R3Node::Comment(_)
            | R3Node::Variable(_)
            | R3Node::Reference(_)
            | R3Node::DeferredBlockPlaceholder(_)
            | R3Node::DeferredBlockLoading(_)
            | R3Node::DeferredBlockError(_)
            | R3Node::SwitchBlockCaseGroup(_)
            | R3Node::ForLoopBlockEmpty(_)
            | R3Node::IfBlockBranch(_)
            | R3Node::BoundaryErrorBlock(_)
            | R3Node::HostElement(_) => self.line(depth, format!("unexpected {node:?}")),
        }
    }

    fn deferred_block(&mut self, depth: usize, node: &'t R3DeferredBlock<'a>) {
        let line = format!(
            "DeferredBlock {} m={} name={}",
            block!(self, node),
            self.printer.span(node.main_block_span),
            node.defined_name.as_ref().map_or("-", Ident::as_str)
        );
        self.line(depth, line);
        self.triggers(depth + 1, "hydrate", &node.hydrate_triggers);
        self.triggers(depth + 1, "on", &node.triggers);
        self.triggers(depth + 1, "prefetch", &node.prefetch_triggers);
        self.nodes(depth + 1, &node.children);
        if let Some(node) = &node.placeholder {
            self.line(depth, format!("DeferredBlockPlaceholder {}", block!(self, node)));
            self.nodes(depth + 1, &node.children);
        }
        if let Some(node) = &node.loading {
            self.line(depth, format!("DeferredBlockLoading {}", block!(self, node)));
            self.nodes(depth + 1, &node.children);
        }
        if let Some(node) = &node.error {
            self.line(depth, format!("DeferredBlockError {}", block!(self, node)));
            self.nodes(depth + 1, &node.children);
        }
    }

    fn triggers(&mut self, depth: usize, label: &str, triggers: &'t R3DeferredBlockTriggers<'a>) {
        let R3DeferredBlockTriggers {
            when,
            idle,
            immediate,
            hover,
            timer,
            interaction,
            viewport,
            never,
        } = triggers;
        let printer = self.printer;
        let trigger =
            |tree: &mut Self, kind: &str, span: Span, name: Option<Span>, rest: String| {
                let name = printer.optional_span(name);
                let line = format!(
                    "{label}:{kind}DeferredTrigger s={} n={name}{rest}",
                    printer.span(span)
                );
                tree.line(depth, line);
            };
        let reference =
            |name: &Option<Ident<'a>>| format!(" ref={}", name.as_ref().map_or("-", Ident::as_str));
        if let Some(node) = when {
            let value = format!(" {}", self.expression(&node.value));
            trigger(self, "Bound", node.source_span, None, value);
        }
        if let Some(node) = idle {
            trigger(self, "Idle", node.source_span, node.name_span, String::new());
        }
        if let Some(node) = immediate {
            trigger(self, "Immediate", node.source_span, node.name_span, String::new());
        }
        if let Some(node) = hover {
            let rest = reference(&node.reference);
            trigger(self, "Hover", node.source_span, Some(node.name_span), rest);
        }
        if let Some(node) = timer {
            trigger(self, "Timer", node.source_span, Some(node.name_span), String::new());
        }
        if let Some(node) = interaction {
            let rest = reference(&node.reference);
            trigger(self, "Interaction", node.source_span, Some(node.name_span), rest);
        }
        if let Some(node) = viewport {
            let options = self.optional_expression(node.options.as_ref());
            let rest = format!("{} {options}", reference(&node.reference));
            trigger(self, "Viewport", node.source_span, Some(node.name_span), rest);
        }
        if let Some(node) = never {
            trigger(self, "Never", node.source_span, node.name_span, String::new());
        }
    }

    fn host_element(&mut self, node: &'t R3HostElement<'a>) {
        let tag_names = list(node.tag_names.iter().map(|name| name.as_str().to_string()));
        self.line(0, format!("HostElement {tag_names} s={}", self.printer.span(node.source_span)));
        for binding in &node.bindings {
            self.bound_attribute(1, binding, false);
        }
        for listener in &node.listeners {
            self.bound_event(1, listener);
        }
    }

    fn directive(&mut self, depth: usize, node: &'t R3Directive<'a>) {
        let line = format!(
            "Directive {} s={} b={} e={}",
            text(&node.name),
            self.printer.span(node.source_span),
            self.printer.span(node.start_source_span),
            self.printer.optional_span(node.end_source_span)
        );
        self.line(depth, line);
        self.attributes(depth + 1, &node.attributes);
        self.inputs(depth + 1, &node.inputs);
        self.outputs(depth + 1, &node.outputs);
        self.references(depth + 1, &node.references);
    }

    fn attributes(&mut self, depth: usize, nodes: &'t [R3TextAttribute<'a>]) {
        if !nodes.is_empty() {
            self.line(depth, "attributes:");
        }
        for node in nodes {
            self.text_attribute(depth + 1, node, false);
        }
    }

    fn inputs(&mut self, depth: usize, nodes: &'t [R3BoundAttribute<'a>]) {
        if !nodes.is_empty() {
            self.line(depth, "inputs:");
        }
        for node in nodes {
            self.bound_attribute(depth + 1, node, false);
        }
    }

    fn outputs(&mut self, depth: usize, nodes: &'t [R3BoundEvent<'a>]) {
        if !nodes.is_empty() {
            self.line(depth, "outputs:");
        }
        for node in nodes {
            self.bound_event(depth + 1, node);
        }
    }

    fn references(&mut self, depth: usize, nodes: &'t [R3Reference<'a>]) {
        if !nodes.is_empty() {
            self.line(depth, "references:");
        }
        for node in nodes {
            let line = format!(
                "Reference {} {} s={} k={} v={}",
                text(&node.name),
                text(&node.value),
                self.printer.span(node.source_span),
                self.printer.span(node.key_span),
                self.printer.optional_span(node.value_span)
            );
            self.line(depth + 1, line);
        }
    }

    fn variables(&mut self, depth: usize, nodes: &'t [R3Variable<'a>]) {
        for node in nodes {
            self.variable(depth, node, true);
        }
    }

    fn variable(&mut self, depth: usize, node: &'t R3Variable<'a>, is_moved: bool) {
        let printer = self.printer;
        let span = |span| if is_moved { printer.moved_span(span) } else { printer.span(span) };
        let value_span = node.value_span.map(span);
        let line = format!(
            "Variable {} {} s={} k={} v={}",
            text(&node.name),
            text(&node.value),
            span(node.source_span),
            span(node.key_span),
            value_span.as_deref().unwrap_or("-")
        );
        self.line(depth, line);
    }

    fn text(&mut self, depth: usize, node: &R3Text<'a>) {
        let blank = if node.value.trim().is_empty() { "blank" } else { "text" };
        self.line(depth, format!("Text s={} {blank}", self.printer.span(node.source_span)));
    }

    fn bound_text(&mut self, depth: usize, node: &'t R3BoundText<'a>) {
        let expression = self.expression(&node.value);
        let span = self.printer.span(node.source_span);
        self.line(depth, format!("BoundText s={span} {expression}"));
    }

    fn text_attribute(&mut self, depth: usize, node: &R3TextAttribute<'a>, is_moved: bool) {
        let printer = self.printer;
        let span = |span| if is_moved { printer.moved_span(span) } else { printer.span(span) };
        let optional = |value: Option<Span>| value.map_or_else(|| "-".to_string(), span);
        let line = format!(
            "TextAttribute {} {} s={} k={} v={}",
            text(&node.name),
            text(&node.value),
            span(node.source_span),
            optional(node.key_span),
            optional(node.value_span)
        );
        self.line(depth, line);
    }

    fn bound_attribute(&mut self, depth: usize, node: &'t R3BoundAttribute<'a>, is_moved: bool) {
        let printer = self.printer;
        let span = |span| if is_moved { printer.moved_span(span) } else { printer.span(span) };
        let optional = |value: Option<Span>| value.map_or_else(|| "-".to_string(), span);
        let expression = self.expression(&node.value);
        // The span of upstream's `ASTWithSource`; see `offsets`.
        let source = range(printer.offsets.value_text_span(node));
        // For a binding of a `*directive` that is what the node has, and upstream has the span of
        // the expression, which is another one if it has an error.
        let value_span = match node.value_span {
            Some(_) if is_moved => Some(node.value.source_span().to_span()),
            value_span => value_span,
        };
        let line = format!(
            "BoundAttribute {} type={} unit={} s={} k={} v={} <{source}>{expression}",
            text(&node.name),
            node.binding_type as u8,
            node.unit.as_ref().map_or("-", Ident::as_str),
            span(node.source_span),
            span(node.key_span),
            optional(value_span),
        );
        self.line(depth, line);
    }

    fn bound_event(&mut self, depth: usize, node: &'t R3BoundEvent<'a>) {
        let expression = self.expression(&node.handler);
        let name = |name: &Option<Ident<'a>>| name.as_ref().map_or("-", Ident::as_str).to_string();
        let line = format!(
            "BoundEvent {} type={} target={} phase={} s={} k={} h={} {expression}",
            text(&node.name),
            node.event_type as u8,
            name(&node.target),
            name(&node.phase),
            self.printer.span(node.source_span),
            self.printer.span(node.key_span),
            self.printer.span(node.handler_span),
        );
        self.line(depth, line);
    }

    fn expression_with_source(&mut self, node: &'t ASTWithSource<'a>) -> String {
        let span = self.printer.absolute_span(node.source_span);
        format!("<{span}>{}", self.expression(&node.ast))
    }

    fn optional_expression(&mut self, ast: Option<&'t AngularExpression<'a>>) -> String {
        ast.map_or_else(|| "-".to_string(), |ast| self.expression(ast))
    }

    fn all(&mut self, values: &'t [AngularExpression<'a>]) -> String {
        list(values.iter().map(|value| self.expression(value)).collect::<Vec<_>>())
    }

    /// Prints an expression with the spans the type checker reads.
    fn expression(&mut self, ast: &'t AngularExpression<'a>) -> String {
        self.expressions.push(ast);
        let printer = self.printer;
        let name = |name: &str, span| format!("{name} n={}", printer.absolute_span(span));
        let fields = match ast {
            AngularExpression::Empty(_)
            | AngularExpression::ImplicitReceiver(_)
            | AngularExpression::ThisReceiver(_) => vec![],
            AngularExpression::Chain(ast) => vec![self.all(&ast.expressions)],
            AngularExpression::Conditional(ast) => vec![
                self.expression(&ast.condition),
                self.expression(&ast.true_exp),
                self.expression(&ast.false_exp),
            ],
            AngularExpression::PropertyRead(ast) => {
                vec![name(&ast.name, ast.name_span), self.expression(&ast.receiver)]
            }
            AngularExpression::SafePropertyRead(ast) => {
                vec![name(&ast.name, ast.name_span), self.expression(&ast.receiver)]
            }
            AngularExpression::KeyedRead(ast) => {
                vec![self.expression(&ast.receiver), self.expression(&ast.key)]
            }
            AngularExpression::SafeKeyedRead(ast) => {
                vec![self.expression(&ast.receiver), self.expression(&ast.key)]
            }
            AngularExpression::BindingPipe(ast) => vec![
                name(&ast.name, ast.name_span),
                match ast.pipe_type {
                    BindingPipeType::ReferencedByName => "byName".into(),
                    BindingPipeType::ReferencedDirectly => "directly".into(),
                },
                self.expression(&ast.exp),
                self.all(&ast.args),
            ],
            AngularExpression::LiteralPrimitive(ast) => vec![match &ast.value {
                LiteralValue::String(value) => text(value),
                LiteralValue::Number(value) => number(*value),
                LiteralValue::Boolean(value) => value.to_string(),
                LiteralValue::Null => "null".into(),
                LiteralValue::Undefined => "undefined".into(),
            }],
            AngularExpression::LiteralArray(ast) => vec![self.all(&ast.expressions)],
            AngularExpression::LiteralMap(ast) => {
                let keys = ast.keys.iter().map(|key| match key {
                    LiteralMapKey::Spread(key) => {
                        format!("...@{}", printer.absolute_span(key.source_span))
                    }
                    LiteralMapKey::Property(key) => format!(
                        "{}@{}{}{}",
                        text(&key.key),
                        printer.absolute_span(key.source_span),
                        if key.quoted { " quoted" } else { "" },
                        if key.is_shorthand_initialized { " shorthand" } else { "" }
                    ),
                });
                vec![list(keys), self.all(&ast.values)]
            }
            AngularExpression::Interpolation(ast) => {
                let strings = list(ast.strings.iter().map(|string| text(string)));
                vec![strings, self.all(&ast.expressions)]
            }
            AngularExpression::Binary(ast) => vec![
                ast.operation.as_str().into(),
                self.expression(&ast.left),
                self.expression(&ast.right),
            ],
            AngularExpression::Unary(ast) => vec![
                ast.operator.as_str().into(),
                if ast.is_prefix { "prefix".into() } else { "postfix".into() },
                self.expression(&ast.expr),
            ],
            AngularExpression::PrefixNot(ast) => vec![self.expression(&ast.expression)],
            AngularExpression::TypeofExpression(ast) => vec![self.expression(&ast.expression)],
            AngularExpression::VoidExpression(ast) => vec![self.expression(&ast.expression)],
            AngularExpression::NonNullAssert(ast) => vec![self.expression(&ast.expression)],
            AngularExpression::ParenthesizedExpression(ast) => {
                vec![self.expression(&ast.expression)]
            }
            AngularExpression::SpreadElement(ast) => vec![self.expression(&ast.expression)],
            AngularExpression::Call(ast) => vec![
                format!("a={}", printer.absolute_span(ast.argument_span)),
                self.expression(&ast.receiver),
                self.all(&ast.args),
            ],
            AngularExpression::SafeCall(ast) => vec![
                format!("a={}", printer.absolute_span(ast.argument_span)),
                self.expression(&ast.receiver),
                self.all(&ast.args),
            ],
            AngularExpression::TemplateLiteral(ast) => self.template_literal(ast),
            AngularExpression::TaggedTemplateLiteral(ast) => {
                let tag = self.expression(&ast.tag);
                let span = printer.absolute_span(ast.template.source_span);
                let fields = self.template_literal(&ast.template).join(" ");
                vec![tag, format!("(TemplateLiteral@{span} {fields})")]
            }
            AngularExpression::RegularExpressionLiteral(ast) => {
                let flags = ast.flags.as_ref().map_or_else(|| "null".into(), |flags| text(flags));
                vec![text(&ast.body), flags]
            }
            AngularExpression::ArrowFunction(ast) => self.arrow_function(ast),
        };
        let span = printer.absolute_span(ast.source_span());
        let name = format!("{}@{span}", kind(ast));
        format!("({})", std::iter::once(name).chain(fields).collect::<Vec<_>>().join(" "))
    }

    fn template_literal(&mut self, ast: &'t TemplateLiteral<'a>) -> Vec<String> {
        let printer = self.printer;
        let elements = ast.elements.iter().map(|element| {
            format!("{}@{}", text(&element.text), printer.absolute_span(element.source_span))
        });
        vec![list(elements), self.all(&ast.expressions)]
    }

    fn arrow_function(&mut self, ast: &'t ArrowFunction<'a>) -> Vec<String> {
        let printer = self.printer;
        let parameters = ast.parameters.iter().map(|parameter| {
            format!("{}@{}", parameter.name, printer.absolute_span(parameter.source_span))
        });
        vec![list(parameters), self.expression(&ast.body)]
    }
}

/// Names a directive: its class and its position, or what it was merged from and its bindings.
pub fn directive_name(bound: &R3BoundTarget<'_, '_>, id: DirectiveId) -> String {
    let base = bound.base_directive(id);
    let name = format!("{}#{}", bound.directive(base).name, base.0);
    if base == id {
        return name;
    }
    let DirectiveMeta { inputs, outputs, .. } = bound.directive(id);
    let [inputs, outputs] = [inputs, outputs].map(|bindings| {
        let names = bindings.iter().map(|binding| {
            format!("{}:{}", binding.class_property_name, binding.binding_property_name)
        });
        names.collect::<Vec<_>>().join(",")
    });
    format!("{name}+{{{inputs}|{outputs}}}")
}

/// Prints what a bound target answers, a line per answer that is not the default one.
///
/// `expressions` are those of the tree, and `directive_name` names a directive.
pub fn bound_target<'t, 'a>(
    bound: &R3BoundTarget<'t, 'a>,
    expressions: &[&'t AngularExpression<'a>],
    offsets: &OffsetMap,
    directive_name: &dyn Fn(DirectiveId) -> String,
) -> Vec<String> {
    let printer = Printer { offsets };
    let mut answers = Answers { bound, printer, directive_name, lines: Vec::new() };
    let entities = answers.entities(None);
    if entities != "[]" {
        answers.lines.push(format!("root scope {entities}"));
    }
    answers.nodes(bound.target.template.unwrap_or_default());
    if let Some(host) = &bound.target.host {
        let facts = answers.owner(host.node.into()) + &answers.scoped(host.node.into());
        answers.fact(&host_element_name(host.node), &facts);
    }
    let mut lines = answers.lines;

    let mut found = Vec::new();
    for ast in expressions {
        if let AngularExpression::BindingPipe(pipe) = ast {
            let blocks = bound.get_defer_blocks_of_pipe(pipe);
            if !blocks.is_empty() {
                let blocks = list(blocks.iter().map(|&block| printer.scoped_node(block.into())));
                found.push(format!("{} deferBlocks={blocks}", printer.expression_name(ast)));
            }
        } else if let Some(target) = bound.get_expression_target(ast) {
            let target = printer.entity(target);
            found.push(format!("{} target={target}", printer.expression_name(ast)));
        }
    }
    found.sort_unstable();
    lines.append(&mut found);

    let directives = |ids: &[DirectiveId]| list(ids.iter().map(|&id| directive_name(id)));
    let pipes = |names: &[&str]| list(names.iter().map(|&name| name.to_string()));
    let blocks = bound.get_defer_blocks().iter().map(|&block| printer.scoped_node(block.into()));
    for (label, value) in [
        ("used directives", directives(bound.get_used_directives())),
        ("eagerly used directives", directives(bound.get_eagerly_used_directives())),
        ("used pipes", pipes(bound.get_used_pipes())),
        ("eagerly used pipes", pipes(bound.get_eagerly_used_pipes())),
        ("defer blocks", list(blocks)),
    ] {
        if value != "[]" {
            lines.push(format!("{label} {value}"));
        }
    }
    lines
}

struct Answers<'b, 't, 'a> {
    bound: &'b R3BoundTarget<'t, 'a>,
    printer: Printer<'b>,
    directive_name: &'b dyn Fn(DirectiveId) -> String,
    lines: Vec<String>,
}

impl<'t, 'a> Answers<'_, 't, 'a> {
    fn fact(&mut self, node: &str, facts: &str) {
        if !facts.is_empty() {
            self.lines.push(format!("{node}{facts}"));
        }
    }

    fn entities(&self, node: Option<ScopedNode<'t, 'a>>) -> String {
        let entities = self.bound.get_entities_in_scope(node);
        list(entities.iter().map(|&entity| self.printer.entity(entity)))
    }

    fn owner(&self, node: DirectiveOwner<'t, 'a>) -> String {
        let Self { bound, directive_name, .. } = self;
        let mut facts = String::new();
        if let Some(directives) = bound.get_directives_of_node(node) {
            let names = list(directives.iter().map(|&id| directive_name(id)));
            write!(facts, " directives={names}").unwrap();
        }
        if let DirectiveOwner::Element(element) = node
            && let Some(foreign) = bound.get_foreign_component(element)
        {
            write!(facts, " foreign={}", foreign.name).unwrap();
        }
        let blocks = bound.get_defer_blocks_of_node(node);
        assert_eq!(bound.is_deferred(node), !blocks.is_empty());
        if !blocks.is_empty() {
            let blocks = blocks.iter().map(|&block| self.printer.scoped_node(block.into()));
            write!(facts, " deferBlocks={}", list(blocks)).unwrap();
        }
        for conflict in bound.get_conflicting_host_directive_bindings(node) {
            write!(
                facts,
                " conflict={}:{}.{}:{}",
                match conflict.kind {
                    BindingKind::Input => "input",
                    BindingKind::Output => "output",
                },
                directive_name(conflict.directive),
                conflict.class_property_name,
                conflict.conflicting_aliases.join("/")
            )
            .unwrap();
        }
        facts
    }

    fn scoped(&self, node: ScopedNode<'t, 'a>) -> String {
        let mut facts = format!(" level={}", self.bound.get_nesting_level(node));
        let entities = self.entities(Some(node));
        if entities != "[]" {
            write!(facts, " scope={entities}").unwrap();
        }
        facts
    }

    fn scope(&mut self, node: ScopedNode<'t, 'a>) {
        let facts = self.scoped(node);
        self.fact(&self.printer.scoped_node(node), &facts);
    }

    fn binding(&mut self, node: BindingNode<'t, 'a>, is_moved: bool) {
        let Some(consumer) = self.bound.get_consumer_of_binding(node) else { return };
        let consumer = match consumer {
            BindingConsumer::Directive(id) => (self.directive_name)(id),
            BindingConsumer::Node(node) => self.printer.owner(node.into()),
        };
        self.fact(&self.printer.binding(node, is_moved), &format!(" consumer={consumer}"));
    }

    fn entity(&mut self, node: TemplateEntity<'t, 'a>) {
        let mut facts = String::new();
        if let TemplateEntity::Reference(node) = node
            && let Some(target) = self.bound.get_reference_target(node)
        {
            let target = match target {
                ReferenceTarget::Directive { directive, node } => {
                    format!("{} on {}", (self.directive_name)(directive), self.printer.owner(node))
                }
                ReferenceTarget::Node(node) => self.printer.owner(node.into()),
            };
            write!(facts, " target={target}").unwrap();
        }
        if let Some(node) = self.bound.get_definition_node_of_symbol(node) {
            write!(facts, " definedBy={}", self.printer.scoped_node(node)).unwrap();
        }
        self.fact(&self.printer.entity(node), &facts);
    }

    fn bindings(
        &mut self,
        attributes: &'t [R3TextAttribute<'a>],
        inputs: &'t [R3BoundAttribute<'a>],
        outputs: &'t [R3BoundEvent<'a>],
    ) {
        for node in attributes {
            self.binding(node.into(), false);
        }
        for node in inputs {
            self.binding(node.into(), false);
        }
        for node in outputs {
            self.binding(node.into(), false);
        }
    }

    fn directive(&mut self, node: &'t R3Directive<'a>) {
        let facts = self.owner(node.into());
        self.fact(&self.printer.owner(node.into()), &facts);
        self.bindings(&node.attributes, &node.inputs, &node.outputs);
        for reference in &node.references {
            self.entity(reference.into());
        }
    }

    fn nodes(&mut self, nodes: &'t [R3Node<'a>]) {
        for node in nodes {
            self.node(node);
        }
    }

    fn node(&mut self, node: &'t R3Node<'a>) {
        match node {
            R3Node::Element(node) => {
                let node = &**node;
                let facts = self.owner(node.into());
                self.fact(&self.printer.owner(node.into()), &facts);
                self.bindings(&node.attributes, &node.inputs, &node.outputs);
                node.directives.iter().for_each(|node| self.directive(node));
                node.references.iter().for_each(|node| self.entity(node.into()));
                self.nodes(&node.children);
            }
            R3Node::Component(node) => {
                let node = &**node;
                let facts = self.owner(node.into());
                self.fact(&self.printer.owner(node.into()), &facts);
                self.bindings(&node.attributes, &node.inputs, &node.outputs);
                node.directives.iter().for_each(|node| self.directive(node));
                node.references.iter().for_each(|node| self.entity(node.into()));
                self.nodes(&node.children);
            }
            R3Node::Directive(node) => self.directive(node),
            R3Node::Template(node) => {
                let node = &**node;
                let facts = self.owner(node.into()) + &self.scoped(node.into());
                self.fact(&self.printer.owner(node.into()), &facts);
                self.bindings(&node.attributes, &node.inputs, &node.outputs);
                node.directives.iter().for_each(|node| self.directive(node));
                for attribute in &node.template_attrs {
                    match attribute {
                        R3TemplateAttr::Bound(node) => self.binding(node.into(), true),
                        R3TemplateAttr::Text(node) => self.binding(node.into(), true),
                    }
                }
                node.references.iter().for_each(|node| self.entity(node.into()));
                node.variables.iter().for_each(|node| self.entity(node.into()));
                self.nodes(&node.children);
            }
            R3Node::Content(node) => {
                self.scope((&**node).into());
                self.bindings(&node.attributes, &[], &[]);
                self.nodes(&node.children);
            }
            R3Node::ContentBlock(node) => {
                self.scope((&**node).into());
                node.variables.iter().for_each(|node| self.entity(node.into()));
                self.nodes(&node.children);
            }
            R3Node::DeferredBlock(node) => {
                self.deferred_block(node);
                self.nodes(&node.children);
                if let Some(node) = &node.placeholder {
                    self.scope(node.into());
                    self.nodes(&node.children);
                }
                if let Some(node) = &node.loading {
                    self.scope(node.into());
                    self.nodes(&node.children);
                }
                if let Some(node) = &node.error {
                    self.scope(node.into());
                    self.nodes(&node.children);
                }
            }
            R3Node::BoundaryBlock(node) => {
                self.scope((&**node).into());
                self.nodes(&node.children);
                for node in &node.error_blocks {
                    self.scope(node.into());
                    node.context_variables.iter().for_each(|node| self.entity(node.into()));
                    self.nodes(&node.children);
                }
            }
            R3Node::SwitchBlock(node) => {
                for node in &node.groups {
                    self.scope(node.into());
                    self.nodes(&node.children);
                }
            }
            R3Node::ForLoopBlock(node) => {
                self.scope((&**node).into());
                self.entity((&node.item).into());
                node.context_variables.iter().for_each(|node| self.entity(node.into()));
                self.nodes(&node.children);
                if let Some(node) = &node.empty {
                    self.scope(node.into());
                    self.nodes(&node.children);
                }
            }
            R3Node::IfBlock(node) => {
                for node in &node.branches {
                    self.scope(node.into());
                    node.expression_alias.iter().for_each(|node| self.entity(node.into()));
                    self.nodes(&node.children);
                }
            }
            R3Node::LetDeclaration(node) => self.entity((&**node).into()),
            _ => {}
        }
    }

    fn deferred_block(&mut self, node: &'t R3DeferredBlock<'a>) {
        let mut facts = self.scoped(node.into());
        for (label, triggers) in [
            ("hydrate", &node.hydrate_triggers),
            ("on", &node.triggers),
            ("prefetch", &node.prefetch_triggers),
        ] {
            for (name, trigger) in [
                ("hover", triggers.hover.as_ref().map(ElementTrigger::from)),
                ("interaction", triggers.interaction.as_ref().map(ElementTrigger::from)),
                ("viewport", triggers.viewport.as_ref().map(ElementTrigger::from)),
            ] {
                let Some(trigger) = trigger else { continue };
                let target = self.bound.get_deferred_trigger_target(node, trigger);
                let target =
                    target.map_or_else(|| "-".into(), |node| self.printer.owner(node.into()));
                write!(facts, " {label}:{name}={target}").unwrap();
            }
        }
        self.fact(&self.printer.scoped_node(node.into()), &facts);
    }
}
