//! Finds what a template asks of a component of another framework that such a component cannot do.
//!
//! Ports `ngtsc/annotations/component/src/foreign_component.ts`. ngtsc finds these while it analyzes
//! the class, which gets no type-check block then. Here the block is there, and nothing in it is
//! reported.

use oxc_angular_binder::offsets::SourceRange;
use oxc_angular_compiler::ast::expression::BindingType;
use oxc_angular_compiler::ast::r3::{R3ContentBlock, R3Element, R3Node};
use oxc_span::Span;
use rustc_hash::FxHashMap;

use crate::check_file::{FindingPlace, RelatedMessage, TemplateFinding};
use crate::diagnostic::Category;
use crate::errors::code;
use crate::extended::CheckedTemplate;

/// The property that children of a foreign component are projected into.
const CHILDREN: &str = "children";

/// `analyzeForeignComponentFeatures`. The findings have no id, as upstream.
///
/// `preserve_whitespaces` is that of the component. The nodes always have the whitespace, and
/// upstream looks at those that code is made for.
pub fn analyze_foreign_component_features(
    template: &CheckedTemplate<'_, '_>,
    preserve_whitespaces: bool,
) -> Vec<TemplateFinding> {
    let mut analyzer =
        ForeignComponentFeatureAnalyzer { template, preserve_whitespaces, diagnostics: Vec::new() };
    analyzer.visit_all(template.nodes);
    analyzer.diagnostics
}

struct ForeignComponentFeatureAnalyzer<'c, 't, 'a> {
    template: &'c CheckedTemplate<'t, 'a>,
    preserve_whitespaces: bool,
    diagnostics: Vec<TemplateFinding>,
}

impl<'a> ForeignComponentFeatureAnalyzer<'_, '_, 'a> {
    /// Visits nodes whose parent is no foreign component.
    fn visit_all(&mut self, nodes: &[R3Node<'a>]) {
        for node in nodes {
            self.visit(node);
        }
    }

    fn visit(&mut self, node: &R3Node<'a>) {
        match node {
            R3Node::Element(node) => self.visit_element(node),
            R3Node::Template(node) => self.visit_all(&node.children),
            R3Node::Component(node) => self.visit_all(&node.children),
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
            R3Node::ContentBlock(node) => {
                self.report(
                    node.source_span,
                    code::INVALID_CONTENT_PLACEMENT,
                    "@content blocks are only valid as direct children of foreign components."
                        .into(),
                    None,
                );
                self.visit_all(&node.children);
            }
            R3Node::Comment(_)
            | R3Node::Text(_)
            | R3Node::BoundText(_)
            | R3Node::Icu(_)
            | R3Node::Variable(_)
            | R3Node::Reference(_)
            | R3Node::UnknownBlock(_)
            | R3Node::LetDeclaration(_)
            | R3Node::Directive(_)
            | R3Node::HostElement(_) => {}
        }
    }

    fn visit_element(&mut self, element: &R3Element<'a>) {
        if self.template.bound.get_foreign_component(element).is_none() {
            self.visit_all(&element.children);
            return;
        }
        self.validate_foreign_component(element);
        let mut seen = FxHashMap::default();
        for child in &element.children {
            if let R3Node::ContentBlock(block) = child {
                self.validate_content_block(element, block, &mut seen);
                self.visit_all(&block.children);
            } else {
                self.visit(child);
            }
        }
    }

    fn validate_foreign_component(&mut self, element: &R3Element<'a>) {
        let is_no_property = |binding_type| binding_type != BindingType::Property;
        for (is_wrong, message) in [
            (!element.outputs.is_empty(), "Foreign components do not support event bindings."),
            (!element.references.is_empty(), "Foreign components do not support references."),
            (
                element.inputs.iter().any(|input| is_no_property(input.binding_type)),
                "Foreign components only support static attributes and property bindings.",
            ),
        ] {
            if is_wrong {
                self.report(
                    element.source_span,
                    code::FOREIGN_COMPONENT_UNSUPPORTED_BINDING,
                    message.to_string(),
                    None,
                );
            }
        }

        // A foreign component maps implicit child nodes to a 'children' property. If the user also
        // explicitly binds to '[children]' or sets a static 'children' attribute, this is a
        // conflict.
        let Some(conflicting_source) = property(element, CHILDREN) else { return };
        // Explicit `@content` blocks are mapped to properties by their name, so they do not
        // conflict with the default 'children' property. We only care about child nodes that are
        // not content blocks, as those are implicitly passed to the 'children' property.
        let is_child = |child: &&R3Node<'a>| match child {
            R3Node::ContentBlock(_) => false,
            R3Node::Text(text) => self.preserve_whitespaces || !is_blank(&text.value),
            _ => true,
        };
        let Some(child) = element.children.iter().find(is_child) else { return };
        self.report(
            conflicting_source,
            code::CONFLICTING_CONTENT_AND_PROPERTY,
            format!(
                "A foreign component cannot have both a '{CHILDREN}' property and child nodes."
            ),
            Some(("Child nodes are defined here.".to_string(), child.source_span())),
        );
    }

    /// `seen` has the blocks before this one of the same parent.
    fn validate_content_block(
        &mut self,
        parent: &R3Element<'a>,
        block: &R3ContentBlock<'a>,
        seen: &mut FxHashMap<&'a str, Span>,
    ) {
        let name = block.name.as_str();
        if let Some(&first) = seen.get(name) {
            self.report(
                block.source_span,
                code::CONFLICTING_CONTENT_DECLARATION,
                format!(
                    "A @content block with the name '{name}' has already been defined for this component."
                ),
                Some((format!("The @content block '{name}' was first defined here."), first)),
            );
        } else {
            seen.insert(name, block.source_span);
        }

        // A @content block projects content into a property of the foreign component. If the parent
        // element also binds to this property (either via a property binding or a static
        // attribute), it creates a conflict as both try to write to the same prop.
        if let Some(conflict) = property(parent, name) {
            self.report(
                block.source_span,
                code::CONFLICTING_CONTENT_AND_PROPERTY,
                format!(
                    "A @content block with the name '{name}' conflicts with a property on the parent component."
                ),
                Some((format!("The property '{name}' is defined here."), conflict)),
            );
        }

        // Explicitly defining a `@content (children)` block without parameters is unnecessary
        // because child nodes are implicitly passed to the `children` property.
        if name == CHILDREN && block.variables.is_empty() {
            self.report(
                block.source_span,
                code::FOREIGN_COMPONENT_CONTENT_UNNECESSARY_FOR_CHILDREN,
                format!(
                    "Defining a @content ({CHILDREN}) block with no parameters is unnecessary. Pass children as direct nested content of the foreign component instead."
                ),
                None,
            );
        }
    }

    fn report(&mut self, span: Span, code: u32, message: String, related: Option<(String, Span)>) {
        let range = |span| -> SourceRange { self.template.offsets.span(span) };
        let related = related
            .into_iter()
            .map(|(text, span)| RelatedMessage { text, span: range(span), file: None })
            .collect();
        self.diagnostics.push(TemplateFinding {
            id: String::new(),
            place: FindingPlace::Template,
            span: range(span),
            category: Category::Error,
            code,
            message,
            related,
        });
    }
}

/// Whether a text is not there without `preserveWhitespaces`. A `&nbsp;` is.
fn is_blank(text: &str) -> bool {
    text.chars().all(|character| character != '\u{a0}' && character.is_whitespace())
}

/// Where a property of an element is bound, or else set by an attribute.
fn property(element: &R3Element<'_>, name: &str) -> Option<Span> {
    let input = element
        .inputs
        .iter()
        .find(|input| input.binding_type == BindingType::Property && input.name == name)
        .map(|input| input.source_span);
    input.or_else(|| {
        let mut attributes = element.attributes.iter();
        attributes.find(|attribute| attribute.name == name).map(|attribute| attribute.source_span)
    })
}
