//! What the metadata of a component has from its template.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`,
//! `src/ngtsc/annotations/component/src/{resources,selectorless,animations}.ts`. A template is only
//! parsed if its text has a `<ng-content>`, a `<link>` or an animation, or a selectorless one is possible: type
//! checking parses it again.

use oxc_allocator::Allocator;
use oxc_angular_compiler::AngularExpression;
use oxc_angular_compiler::ast::expression::BindingPipeType;
use oxc_angular_compiler::ast::r3::{
    R3BoundAttribute, R3BoundEvent, R3BoundText, R3BoundaryErrorBlock, R3Component,
    R3DeferredBlock, R3DeferredBlockTriggers, R3Directive, R3Element, R3ForLoopBlock, R3Icu,
    R3IcuPlaceholder, R3IfBlockBranch, R3LetDeclaration, R3Node, R3SwitchBlock, R3Template,
    R3TemplateAttr, R3Visitor, visit_all,
};
use oxc_angular_compiler::parser::html::{HtmlParser, remove_whitespaces};
use oxc_angular_compiler::parser::{InterpolationMarkers, ParseTemplateOptions, TemplateSyntax};
use oxc_angular_compiler::transform::HtmlToR3Transform;
use oxc_angular_compiler::transform::html_to_r3::TransformOptions;
use rustc_hash::FxHashSet;

use crate::options::Options;
use crate::record::{Name, TemplateRecord};

/// Reads a template. `preserves_whitespaces` and `interpolation` are those of the component.
///
/// A template with errors that the HTML parser finds has nothing (`parseTemplate`).
pub fn read<'a>(
    text: &str,
    preserves_whitespaces: bool,
    interpolation: Option<InterpolationMarkers<'a>>,
    options: &Options,
    allocator: &'a Allocator,
) -> TemplateRecord {
    let may_have_animations = text.contains(ANIMATE);
    let has_element = has_ng_content(text) || has_link(text);
    if !options.enable_selectorless && !may_have_animations && !has_element {
        return TemplateRecord::default();
    }
    let text: &str = allocator.alloc_str(text);
    let parse_options = ParseTemplateOptions {
        preserve_whitespaces: preserves_whitespaces,
        enable_block_syntax: true,
        enable_let_syntax: true,
        enable_selectorless: options.enable_selectorless,
        tokenize_expansion_forms: true,
        syntax: TemplateSyntax::of(options.angular_version),
        interpolation: interpolation.map(InterpolationMarkers::to_owned),
        ..ParseTemplateOptions::default()
    };
    let html = HtmlParser::with_options(allocator, text, "", &parse_options).parse();
    if !html.errors.is_empty() {
        return TemplateRecord::default();
    }
    let untrimmed = &*allocator.alloc(html.nodes);
    let nodes = if preserves_whitespaces {
        untrimmed
    } else {
        &*allocator.alloc(remove_whitespaces(allocator, untrimmed, true))
    };
    let transform_options = TransformOptions {
        angular_version: options.angular_version,
        ..TransformOptions::default()
    };
    let template = HtmlToR3Transform::new(allocator, text, transform_options)
        .with_untrimmed_nodes(untrimmed)
        .with_interpolation(interpolation)
        .with_selectorless(options.enable_selectorless)
        .transform(nodes);
    let selectors = template.ng_content_selectors.iter();
    let ng_content_selectors = selectors.map(|selector| Name::from(selector.as_str())).collect();
    let mut symbols = Symbols::default();
    if options.enable_selectorless || may_have_animations {
        visit_all(&mut symbols, &template.nodes);
    }
    let Symbols { names, has_animations, .. } = symbols;
    let is_selectorless = options.enable_selectorless && !names.is_empty();
    let local_referenced_symbols = is_selectorless.then(|| names.into_boxed_slice());
    let style_urls = template.style_urls.iter().map(|url| Name::from(url.as_str())).collect();
    TemplateRecord { ng_content_selectors, local_referenced_symbols, has_animations, style_urls }
}

/// The start of `animate.enter` and `animate.leave`.
const ANIMATE: &str = "animate.";

fn is_animation(name: &str) -> bool {
    matches!(name.strip_prefix(ANIMATE), Some("enter" | "leave"))
}

/// Whether a text can have a `<ng-content>`. The name of the element may be in capitals.
fn has_ng_content(text: &str) -> bool {
    const TAG: &[u8] = b"ng-content";
    let mut windows = text.as_bytes().windows(TAG.len());
    windows.any(|window| window[2] == b'-' && window.eq_ignore_ascii_case(TAG))
}

/// Whether a text can have a `<link>`.
fn has_link(text: &str) -> bool {
    text.split('<')
        .skip(1)
        .any(|text| text.as_bytes().get(..4).is_some_and(|name| name.eq_ignore_ascii_case(b"link")))
}

/// The components, directives and pipes that a template names by their class
/// (`SelectorlessDirectivesAnalyzer`), in the order of upstream's visitor, and whether it has
/// animations (`AnimationsAnalyzer`).
#[derive(Default)]
struct Symbols {
    names: Vec<Name>,
    known: FxHashSet<Name>,
    has_animations: bool,
}

impl Symbols {
    fn track(&mut self, name: &str) {
        let name = Name::from(name);
        if self.known.insert(name.clone()) {
            self.names.push(name);
        }
    }

    fn directives(&mut self, directives: &[R3Directive<'_>]) {
        for directive in directives {
            self.track(&directive.name);
            self.bindings(&directive.inputs, &directive.outputs);
        }
    }

    fn bindings(&mut self, inputs: &[R3BoundAttribute<'_>], outputs: &[R3BoundEvent<'_>]) {
        for input in inputs {
            self.expression(&input.value);
        }
        for output in outputs {
            self.expression(&output.handler);
        }
    }

    fn triggers(&mut self, triggers: &R3DeferredBlockTriggers<'_>) {
        if let Some(when) = &triggers.when {
            self.expression(&when.value);
        }
        let options = triggers.viewport.as_ref().and_then(|viewport| viewport.options.as_ref());
        if let Some(options) = options {
            self.expression(options);
        }
    }

    /// Looks for pipes in an expression: a node, and then its children from left to right.
    fn expression(&mut self, expression: &AngularExpression<'_>) {
        let mut stack = vec![expression];
        while let Some(expression) = stack.pop() {
            let end = stack.len();
            match expression {
                AngularExpression::Empty(_)
                | AngularExpression::ImplicitReceiver(_)
                | AngularExpression::ThisReceiver(_)
                | AngularExpression::LiteralPrimitive(_)
                | AngularExpression::RegularExpressionLiteral(_) => {}
                AngularExpression::BindingPipe(ast) => {
                    if ast.pipe_type == BindingPipeType::ReferencedDirectly {
                        self.track(&ast.name);
                    }
                    stack.push(&ast.exp);
                    stack.extend(&ast.args);
                }
                AngularExpression::PropertyRead(ast) => stack.push(&ast.receiver),
                AngularExpression::SafePropertyRead(ast) => stack.push(&ast.receiver),
                AngularExpression::Chain(ast) => stack.extend(&ast.expressions),
                AngularExpression::Conditional(ast) => {
                    stack.extend([&ast.condition, &ast.true_exp, &ast.false_exp]);
                }
                AngularExpression::KeyedRead(ast) => stack.extend([&ast.receiver, &ast.key]),
                AngularExpression::SafeKeyedRead(ast) => stack.extend([&ast.receiver, &ast.key]),
                AngularExpression::LiteralArray(ast) => stack.extend(&ast.expressions),
                AngularExpression::LiteralMap(ast) => stack.extend(&ast.values),
                AngularExpression::Interpolation(ast) => stack.extend(&ast.expressions),
                AngularExpression::Binary(ast) => stack.extend([&ast.left, &ast.right]),
                AngularExpression::Unary(ast) => stack.push(&ast.expr),
                AngularExpression::PrefixNot(ast) => stack.push(&ast.expression),
                AngularExpression::TypeofExpression(ast) => stack.push(&ast.expression),
                AngularExpression::VoidExpression(ast) => stack.push(&ast.expression),
                AngularExpression::NonNullAssert(ast) => stack.push(&ast.expression),
                AngularExpression::Call(ast) => {
                    stack.push(&ast.receiver);
                    stack.extend(&ast.args);
                }
                AngularExpression::SafeCall(ast) => {
                    stack.push(&ast.receiver);
                    stack.extend(&ast.args);
                }
                AngularExpression::TaggedTemplateLiteral(ast) => {
                    stack.push(&ast.tag);
                    stack.extend(&ast.template.expressions);
                }
                AngularExpression::TemplateLiteral(ast) => stack.extend(&ast.expressions),
                AngularExpression::ParenthesizedExpression(ast) => stack.push(&ast.expression),
                AngularExpression::SpreadElement(ast) => stack.push(&ast.expression),
                AngularExpression::ArrowFunction(ast) => stack.push(&ast.body),
            }
            stack[end..].reverse();
        }
    }
}

impl<'a> R3Visitor<'a> for Symbols {
    fn visit_bound_text(&mut self, text: &R3BoundText<'a>) {
        self.expression(&text.value);
    }

    fn visit_element(&mut self, element: &R3Element<'a>) {
        self.has_animations |= element.attributes.iter().any(|known| is_animation(&known.name))
            || element.inputs.iter().any(|input| is_animation(&input.name));
        self.bindings(&element.inputs, &element.outputs);
        self.directives(&element.directives);
        visit_all(self, &element.children);
    }

    fn visit_template(&mut self, template: &R3Template<'a>) {
        self.bindings(&template.inputs, &template.outputs);
        self.directives(&template.directives);
        for attribute in &template.template_attrs {
            if let R3TemplateAttr::Bound(attribute) = attribute {
                self.expression(&attribute.value);
            }
        }
        visit_all(self, &template.children);
    }

    fn visit_component(&mut self, component: &R3Component<'a>) {
        self.track(&component.component_name);
        self.bindings(&component.inputs, &component.outputs);
        self.directives(&component.directives);
        visit_all(self, &component.children);
    }

    fn visit_directive(&mut self, directive: &R3Directive<'a>) {
        self.directives(std::slice::from_ref(directive));
    }

    fn visit_icu(&mut self, icu: &R3Icu<'a>) {
        icu.vars.iter().for_each(|(_, text)| self.visit_bound_text(text));
        for (_, placeholder) in &icu.placeholders {
            if let R3IcuPlaceholder::BoundText(text) = placeholder {
                self.visit_bound_text(text);
            }
        }
    }

    fn visit_deferred_block(&mut self, block: &R3DeferredBlock<'a>) {
        self.triggers(&block.hydrate_triggers);
        self.triggers(&block.triggers);
        self.triggers(&block.prefetch_triggers);
        visit_all(self, &block.children);
        let placeholder = block.placeholder.iter().flat_map(|block| &block.children);
        let loading = block.loading.iter().flat_map(|block| &block.children);
        let error = block.error.iter().flat_map(|block| &block.children);
        placeholder.chain(loading).chain(error).for_each(|node: &R3Node<'a>| node.visit(self));
    }

    fn visit_switch_block(&mut self, block: &R3SwitchBlock<'a>) {
        self.expression(&block.expression);
        for group in &block.groups {
            let cases = group.cases.iter().filter_map(|case| case.expression.as_ref());
            cases.for_each(|expression| self.expression(expression));
            visit_all(self, &group.children);
        }
    }

    fn visit_for_loop_block(&mut self, block: &R3ForLoopBlock<'a>) {
        self.expression(&block.expression.ast);
        visit_all(self, &block.children);
        if let Some(empty) = &block.empty {
            visit_all(self, &empty.children);
        }
    }

    fn visit_if_block_branch(&mut self, branch: &R3IfBlockBranch<'a>) {
        if let Some(expression) = &branch.expression {
            self.expression(expression);
        }
        visit_all(self, &branch.children);
    }

    fn visit_boundary_error_block(&mut self, block: &R3BoundaryErrorBlock<'a>) {
        if let Some(expression) = &block.expression {
            self.expression(expression);
        }
        visit_all(self, &block.children);
    }

    fn visit_let_declaration(&mut self, declaration: &R3LetDeclaration<'a>) {
        self.expression(&declaration.value);
    }
}
