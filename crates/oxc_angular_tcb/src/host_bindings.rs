//! Ported from `@angular/compiler`, `src/typecheck/host_bindings.ts`.
//!
//! The spans are bytes of the class's file, like those of its AST, and so are the spans of the
//! nodes made from them: `TcbTypeCheckBlockMetadata::host_offsets` maps them.

use oxc_allocator::{Allocator, Box, Vec as ArenaVec};
use oxc_angular_binder::changes::{Change, Changes};
use oxc_angular_binder::offsets::NO_OFFSET;
use oxc_angular_compiler::ast::expression::{
    AbsoluteSourceSpan, BindingType, Call, ImplicitReceiver, KeyedRead, LiteralPrimitive,
    LiteralValue, ParseSpan, ParsedEventType, PropertyRead, TemplateLiteral, ThisReceiver,
};
use oxc_angular_compiler::ast::r3::{
    R3BoundAttribute, R3BoundEvent, R3HostElement, SecurityContext,
};
use oxc_angular_compiler::parser::expression::{BindingParser, SimpleExpressionChecker};
use oxc_angular_compiler::pipeline::selector::CssSelector;
use oxc_angular_compiler::{AngularExpression, is_js_whitespace};
use oxc_span::Span;
use oxc_str::Ident;

/// Comment attached to an AST node that serves as a guard to distinguish nodes
/// used for type checking host bindings from ones used for templates.
pub const HOST_BINDING_GUARD_COMMENT_TEXT: &str = "hostBindingsBlockGuard";

/// Represents information extracted from the source AST.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum SourceNode<'t> {
    /// A string or an identifier.
    Static(StaticSourceNode<'t>),
    /// Anything else (`unspecified`).
    Unspecified {
        /// Location information about the node.
        source_span: Span,
    },
}

impl<'t> SourceNode<'t> {
    /// The node if it is a string.
    fn as_string(&self) -> Option<&StaticSourceNode<'t>> {
        match self {
            Self::Static(node) if node.kind == StaticSourceKind::String => Some(node),
            Self::Static(_) | Self::Unspecified { .. } => None,
        }
    }

    /// Location information about the node.
    pub fn source_span(&self) -> Span {
        match self {
            Self::Static(node) => node.source_span,
            Self::Unspecified { source_span } => *source_span,
        }
    }
}

/// The kind of a [`StaticSourceNode`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum StaticSourceKind {
    /// A string literal.
    String,
    /// An identifier.
    Identifier,
}

/// A `SourceNode` which represents a static expression.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct StaticSourceNode<'t> {
    /// What it is.
    pub kind: StaticSourceKind,
    /// Raw source code of the node (e.g. strings include the quotes).
    pub source: &'t str,
    /// Actual text of the node (e.g. value inside the quotes in strings).
    pub text: &'t str,
    /// Location information about the node.
    pub source_span: Span,
}

/// A single binding inside the `host` object of a directive.
#[derive(Clone, Debug)]
pub struct HostObjectLiteralBinding<'t> {
    /// Node representing the key of the binding.
    pub key: SourceNode<'t>,
    /// Node representing the value of the binding.
    pub value: SourceNode<'t>,
    /// Location information about the entire binding.
    pub source_span: Span,
}

/// A single binding declared by a `@HostListener` decorator on a class member.
#[derive(Clone, Debug)]
pub struct HostListenerDecorator<'t> {
    /// Node declaring the name of the event (e.g. first argument of `@HostListener`).
    pub event_name: Option<SourceNode<'t>>,
    /// Node representing the name of the member that was decorated.
    pub member_name: StaticSourceNode<'t>,
    /// Location information about the member that the decorator is set on.
    pub member_span: Span,
    /// Arguments passed to the event.
    pub arguments: Vec<SourceNode<'t>>,
    /// Location information about the decorator.
    pub decorator_span: Span,
}

/// A single binding declared by the `@HostBinding` decorator on a class member.
#[derive(Clone, Debug)]
pub struct HostBindingDecorator<'t> {
    /// Node representing the name of the member that was decorated.
    pub member_name: StaticSourceNode<'t>,
    /// Location information about the member that the decorator is set on.
    pub member_span: Span,
    /// Arguments passed into the decorator.
    pub arguments: Vec<SourceNode<'t>>,
    /// Location information about the decorator.
    pub decorator_span: Span,
}

/// The kind of a class that has host bindings.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HostClassKind {
    /// `@Component`.
    Component,
    /// `@Directive`.
    Directive,
}

/// Creates an AST node that represents the host element of a directive.
/// Can return `None` if there are no valid bindings to be checked.
///
/// `name_span` is the span of the class name, which becomes the span of the node.
pub fn create_host_element<'a>(
    allocator: &'a Allocator,
    kind: HostClassKind,
    selector: Option<&str>,
    name_span: Span,
    host_object_literal_bindings: &[HostObjectLiteralBinding<'_>],
    host_binding_decorators: &[HostBindingDecorator<'_>],
    host_listener_decorators: &[HostListenerDecorator<'_>],
    changes: Changes,
) -> Option<R3HostElement<'a>> {
    let nodes = NodeBuilder { allocator, changes };
    let mut bindings = ArenaVec::new_in(&allocator);
    let mut listeners = ArenaVec::new_in(&allocator);

    for binding in host_object_literal_bindings {
        nodes.create_node_from_host_literal_property(binding, &mut bindings, &mut listeners);
    }
    for decorator in host_binding_decorators {
        bindings.extend(nodes.create_node_from_binding_decorator(decorator));
    }
    for decorator in host_listener_decorators {
        listeners.extend(nodes.create_node_from_listener_decorator(decorator));
    }

    // The element will be a no-op if there are no bindings.
    if bindings.is_empty() && listeners.is_empty() {
        return None;
    }

    let mut tag_names = ArenaVec::new_in(&allocator);
    for part in selector.map(CssSelector::parse).unwrap_or_default() {
        tag_names.extend(part.element.map(|element| nodes.ident(&element)));
    }
    // If none of the selectors have a tag name, fall back to `ng-component`/`ng-directive`.
    // This is how the runtime handles components without tag names as well.
    if tag_names.is_empty() {
        tag_names.push(Ident::from(match kind {
            HostClassKind::Component => "ng-component",
            HostClassKind::Directive => "ng-directive",
        }));
    }
    Some(R3HostElement { tag_names, bindings, listeners, source_span: name_span })
}

/// Creates the nodes of the bindings.
struct NodeBuilder<'a> {
    allocator: &'a Allocator,
    changes: Changes,
}

/// The span of the nodes that are not made by the parser: it isn't used for type checking, and
/// constructing it accurately would take some effort.
const DUMMY_SPAN: ParseSpan = ParseSpan { start: NO_OFFSET, end: NO_OFFSET };

impl<'a> NodeBuilder<'a> {
    fn ident(&self, text: &str) -> Ident<'a> {
        Ident::from(self.allocator.alloc_str(text))
    }

    /// The parser for the text of a string. An offset in the text is one from the start of the
    /// string in the source as well, although that has escape sequences.
    fn parser(&self, node: &StaticSourceNode<'_>) -> BindingParser<'a> {
        let parser = BindingParser::new(self.allocator);
        if node.text.is_ascii() || !node.source.contains('\\') {
            return parser;
        }
        let source = node.source.get(1..).unwrap_or_default();
        parser.with_template_at(self.allocator.alloc_str(source), node.source_span.start)
    }

    /// If possible, creates and tracks the relevant AST node for a binding declared through a
    /// property on the `host` literal.
    ///
    /// Bindings with parse errors are ignored. They are reported when the class is compiled.
    fn create_node_from_host_literal_property(
        &self,
        binding: &HostObjectLiteralBinding<'_>,
        bindings: &mut ArenaVec<'a, R3BoundAttribute<'a>>,
        listeners: &mut ArenaVec<'a, R3BoundEvent<'a>>,
    ) {
        let (Some(key), Some(value)) = (binding.key.as_string(), binding.value.as_string()) else {
            return;
        };

        if let Some(name) = key.text.strip_prefix('[').and_then(|text| text.strip_suffix(']')) {
            let (name, binding_type) = infer_bound_attribute(name, self.changes);
            let text = self.allocator.alloc_str(value.text);
            let mut result = self.parser(value).parse_binding(text, value.source_span);
            if !result.errors.is_empty() || !SimpleExpressionChecker::check(&result.ast).is_empty()
            {
                return;
            }
            fixup_spans(&mut result.ast, value, self.changes);
            bindings.push(R3BoundAttribute {
                name: self.ident(name),
                binding_type,
                security_context: SecurityContext::None,
                value: result.ast,
                unit: None,
                source_span: binding.source_span,
                key_span: key.source_span,
                value_span: Some(value.source_span),
                i18n: None,
            });
        } else if let Some(name) =
            key.text.strip_prefix('(').and_then(|text| text.strip_suffix(')'))
        {
            let text = self.allocator.alloc_str(value.text);
            let mut result = self.parser(value).parse_event(text, value.source_span);
            // `BindingParser.parseEvent` reports an empty handler, and replaces it by a node that
            // has no errors.
            if matches!(result.ast, AngularExpression::Empty(_)) {
                result.errors.clear();
                result.ast = self.error_literal(value);
            }
            if !result.errors.is_empty() {
                return;
            }
            fixup_spans(&mut result.ast, value, self.changes);

            let mut key_span = key.source_span;
            let (event_type, (event_name, target_or_phase)) =
                if let Some(name) = name.strip_prefix('@') {
                    key_span.start += 1;
                    (ParsedEventType::LegacyAnimation, parse_legacy_animation_event_name(name))
                } else if name.starts_with(ANIMATION_PREFIX)
                    && self.changes.has(Change::AnimationsInHostBindings)
                {
                    (ParsedEventType::Animation, parse_event_listener_name(name))
                } else {
                    (ParsedEventType::Regular, parse_event_listener_name(name))
                };
            let of_type = |ty| target_or_phase.as_deref().filter(|_| event_type == ty);
            listeners.push(R3BoundEvent {
                name: self.ident(event_name),
                event_type,
                handler: result.ast,
                target: of_type(ParsedEventType::Regular).map(|target| self.ident(target)),
                phase: of_type(ParsedEventType::LegacyAnimation).map(|phase| self.ident(phase)),
                source_span: binding.source_span,
                handler_span: value.source_span,
                key_span,
            });
        }
    }

    /// `Parser.wrapLiteralPrimitive('ERROR', ...)`.
    fn error_literal(&self, node: &StaticSourceNode<'_>) -> AngularExpression<'a> {
        // It is as long as its text, which can be longer than the string and its quote.
        let mut units = 5;
        let mut end = 0;
        for c in node.source.chars().skip(1) {
            if units < c.len_utf16() {
                break;
            }
            units -= c.len_utf16();
            end += c.len_utf8();
        }
        let span = ParseSpan::new(0, offset(end + units));
        let source_span = span.to_absolute(node.source_span.start);
        let value = LiteralValue::String(Ident::from("ERROR"));
        AngularExpression::LiteralPrimitive(Box::new_in(
            LiteralPrimitive { span, source_span, value },
            &self.allocator,
        ))
    }

    /// If possible, creates a bound attribute node from a `HostBinding` decorator.
    fn create_node_from_binding_decorator(
        &self,
        decorator: &HostBindingDecorator<'_>,
    ) -> Option<R3BoundAttribute<'a>> {
        // The first parameter is optional. If omitted, the name of the class member is used as the
        // property.
        let name_node = match decorator.arguments.first() {
            None => decorator.member_name,
            Some(argument) => *argument.as_string()?,
        };
        let (name, binding_type) = infer_bound_attribute(name_node.text, self.changes);
        let is_at_name = self.changes.has(Change::NamesOfHostBindingDecorators);
        let read_name = if is_at_name { name_node } else { decorator.member_name };
        Some(R3BoundAttribute {
            name: self.ident(name),
            binding_type,
            security_context: SecurityContext::None,
            value: self.member_read(
                &decorator.member_name,
                decorator.member_span,
                read_name.source_span,
            ),
            unit: None,
            source_span: decorator.decorator_span,
            key_span: name_node.source_span,
            value_span: Some(decorator.decorator_span),
            i18n: None,
        })
    }

    /// The read of the decorated member, with the span of a name.
    ///
    /// Upstream can't synthesize a fake expression and pass it through the binding parser, because
    /// it constructs all the spans based on the source code origin and they aren't easily mappable
    /// back to the source. E.g. `@HostBinding('foo') id = '123'` in source code would look
    /// something like `[foo]="this.id"` in the AST. So the expressions are constructed by hand.
    fn member_read(
        &self,
        member_name: &StaticSourceNode<'_>,
        member_span: Span,
        name_span: Span,
    ) -> AngularExpression<'a> {
        let name = self.ident(member_name.text);
        let source_span = absolute(name_span);
        let receiver = AngularExpression::ThisReceiver(Box::new_in(
            ThisReceiver {
                span: DUMMY_SPAN,
                source_span: AbsoluteSourceSpan::new(member_span.start, member_span.start),
            },
            &self.allocator,
        ));
        match member_name.kind {
            StaticSourceKind::String => {
                let key = self.literal(LiteralValue::String(name), source_span);
                AngularExpression::KeyedRead(Box::new_in(
                    KeyedRead { span: DUMMY_SPAN, source_span, receiver, key },
                    &self.allocator,
                ))
            }
            StaticSourceKind::Identifier => self.property_read(receiver, name, source_span),
        }
    }

    fn literal(
        &self,
        value: LiteralValue<'a>,
        source_span: AbsoluteSourceSpan,
    ) -> AngularExpression<'a> {
        AngularExpression::LiteralPrimitive(Box::new_in(
            LiteralPrimitive { span: DUMMY_SPAN, source_span, value },
            &self.allocator,
        ))
    }

    fn property_read(
        &self,
        receiver: AngularExpression<'a>,
        name: Ident<'a>,
        source_span: AbsoluteSourceSpan,
    ) -> AngularExpression<'a> {
        AngularExpression::PropertyRead(Box::new_in(
            PropertyRead { span: DUMMY_SPAN, source_span, name_span: source_span, receiver, name },
            &self.allocator,
        ))
    }

    /// If possible, creates a bound event node from a `HostListener` decorator.
    fn create_node_from_listener_decorator(
        &self,
        decorator: &HostListenerDecorator<'_>,
    ) -> Option<R3BoundEvent<'a>> {
        let event_name = decorator.event_name.as_ref()?.as_string()?;
        let name_span = decorator.member_name.source_span;
        let receiver = self.member_read(&decorator.member_name, decorator.member_span, name_span);
        let args = decorator.arguments.iter().map(|argument| self.listener_argument(argument));
        let handler = AngularExpression::Call(Box::new_in(
            Call {
                span: DUMMY_SPAN,
                source_span: absolute(name_span),
                receiver,
                args: ArenaVec::from_iter_in(args, &self.allocator),
                argument_span: AbsoluteSourceSpan::new(NO_OFFSET, NO_OFFSET),
            },
            &self.allocator,
        ));

        let (event_type, name, target, phase) = if event_name.text.starts_with('@') {
            let (name, phase) = parse_legacy_animation_event_name(event_name.text);
            (ParsedEventType::LegacyAnimation, name, None, phase)
        } else {
            let (name, target) = parse_event_listener_name(event_name.text);
            let event_type = if name.starts_with(ANIMATION_PREFIX)
                && self.changes.has(Change::AnimationsOfHostListeners)
            {
                ParsedEventType::Animation
            } else {
                ParsedEventType::Regular
            };
            (event_type, name, target, None)
        };
        Some(R3BoundEvent {
            name: self.ident(name),
            event_type,
            handler,
            target: target.map(|target| self.ident(&target)),
            phase: phase.map(|phase| self.ident(&phase)),
            source_span: decorator.decorator_span,
            handler_span: decorator.decorator_span,
            key_span: event_name.source_span,
        })
    }

    /// If the parameter is a static string, parse it using the binding parser since it can be any
    /// expression, otherwise treat it as `any` so the rest of the parameters can be checked.
    fn listener_argument(&self, argument: &SourceNode<'_>) -> AngularExpression<'a> {
        if let Some(string) = argument.as_string() {
            let text = self.allocator.alloc_str(string.text);
            let mut ast = self.parser(string).parse_binding(text, string.source_span).ast;
            fixup_spans(&mut ast, string, self.changes);
            return ast;
        }
        // Represents `$any(0)`. It is constructed by hand in order to set the right spans.
        let source_span = absolute(argument.source_span());
        let receiver = AngularExpression::ImplicitReceiver(Box::new_in(
            ImplicitReceiver { span: DUMMY_SPAN, source_span },
            &self.allocator,
        ));
        let zero = self.literal(LiteralValue::Number(0.0), source_span);
        AngularExpression::Call(Box::new_in(
            Call {
                span: DUMMY_SPAN,
                source_span,
                receiver: self.property_read(receiver, Ident::from("$any"), source_span),
                args: ArenaVec::from_iter_in([zero], &self.allocator),
                argument_span: source_span,
            },
            &self.allocator,
        ))
    }
}

fn absolute(span: Span) -> AbsoluteSourceSpan {
    AbsoluteSourceSpan::new(span.start, span.end)
}

/// `BindingParser.parseEventListenerName`: the name of the event and its target.
fn parse_event_listener_name(name: &str) -> (&str, Option<String>) {
    match name.split_once(':') {
        Some((target, name)) => (js_trim(name), Some(js_trim(target).to_string())),
        None => (name, None),
    }
}

/// `BindingParser.parseLegacyAnimationEventName`: the name of the event and its phase.
fn parse_legacy_animation_event_name(name: &str) -> (&str, Option<String>) {
    match name.split_once('.') {
        Some((name, phase)) => (js_trim(name), Some(js_trim(phase).to_lowercase())),
        None => (name, None),
    }
}

/// The start of the names of animation bindings.
const ANIMATION_PREFIX: &str = "animate.";

/// Infers the attribute name and binding type of a bound attribute based on its raw name.
fn infer_bound_attribute(name: &str, changes: Changes) -> (&str, BindingType) {
    if let Some(name) = name.strip_prefix("attr.") {
        (name, BindingType::Attribute)
    } else if let Some(name) = name.strip_prefix("class.") {
        (name, BindingType::Class)
    } else if let Some(name) = name.strip_prefix("style.") {
        (name, BindingType::Style)
    } else if name.starts_with(ANIMATION_PREFIX) && changes.has(Change::AnimationsInHostBindings) {
        (name, BindingType::Animation)
    } else if let Some(name) = name.strip_prefix('@') {
        (name, BindingType::LegacyAnimation)
    } else {
        (name, BindingType::Property)
    }
}

/// JavaScript's `String.prototype.trim`.
fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_whitespace)
}

/// Adjusts the spans of a parsed AST so that they're appropriate for a host bindings context.
///
/// When parsing the initializer as a property/event binding, its text is used, which excludes
/// escape characters. That is generally what we want, because preserving them would result in a
/// parser error, however it has the downside that the spans of the expressions following the
/// escaped characters are no longer accurate relative to the source code. In such cases the spans
/// of all nodes following the escaped string are overridden to point to the entire initializer
/// string so that diagnostics don't have mangled spans.
///
/// The expression itself keeps its span: upstream visits the `ASTWithSource` around it, and that
/// hands the expression to a method for its kind and not to the one that replaces spans.
fn fixup_spans(ast: &mut AngularExpression<'_>, node: &StaticSourceNode<'_>, changes: Changes) {
    let Some(escape_index) = node.source.get(1..).and_then(|source| source.find('\\')) else {
        return;
    };
    let Span { start, end, .. } = node.source_span;
    let has_quotes = !changes.has(Change::EscapesInHostBindings);
    let span = if has_quotes { Span::new(start - 1, end + 1) } else { node.source_span };
    let replacer = SpanReplacer {
        after_index: offset(escape_index + 1),
        span: ParseSpan::new(0, span.end - span.start),
        source_span: absolute(span),
    };
    replacer.visit_children(ast);
}

fn offset(index: usize) -> u32 {
    u32::try_from(index).unwrap_or(u32::MAX)
}

/// Visitor that replaces the spans of all nodes with new ones, if they're defined after a specific
/// index (`ReplaceSpanVisitor`).
struct SpanReplacer {
    after_index: u32,
    span: ParseSpan,
    source_span: AbsoluteSourceSpan,
}

impl SpanReplacer {
    /// Replaces the spans of a node if it is after the index.
    fn replace(&self, span: &mut ParseSpan, source_span: &mut AbsoluteSourceSpan) -> bool {
        let is_after = span.start >= self.after_index || span.end >= self.after_index;
        if is_after {
            *span = self.span;
            *source_span = self.source_span;
        }
        is_after
    }

    fn visit(&self, ast: &mut AngularExpression<'_>) {
        // `$field` is the span that upstream replaces too, for an `ASTWithName` and for calls.
        macro_rules! replace {
            ($($kind:ident $(($field:ident))?,)*) => {
                match ast {
                    $(AngularExpression::$kind(ast) => {
                        let ast = &mut **ast;
                        // Only nodes after the index need to be adjusted, but all nodes should
                        // be visited.
                        if self.replace(&mut ast.span, &mut ast.source_span) {
                            $(ast.$field = self.source_span;)?
                        }
                    })*
                }
            };
        }
        replace! {
            Empty,
            ImplicitReceiver,
            ThisReceiver,
            Chain,
            Conditional,
            PropertyRead(name_span),
            SafePropertyRead(name_span),
            KeyedRead,
            SafeKeyedRead,
            BindingPipe(name_span),
            LiteralPrimitive,
            LiteralArray,
            LiteralMap,
            Interpolation,
            Binary,
            Unary,
            PrefixNot,
            TypeofExpression,
            VoidExpression,
            NonNullAssert,
            Call(argument_span),
            SafeCall(argument_span),
            TaggedTemplateLiteral,
            TemplateLiteral,
            ParenthesizedExpression,
            RegularExpressionLiteral,
            SpreadElement,
            ArrowFunction,
        }
        self.visit_children(ast);
    }

    fn visit_all(&self, asts: &mut [AngularExpression<'_>]) {
        for ast in asts {
            self.visit(ast);
        }
    }

    fn visit_template_literal(&self, ast: &mut TemplateLiteral<'_>) {
        for element in &mut ast.elements {
            self.replace(&mut element.span, &mut element.source_span);
        }
        self.visit_all(&mut ast.expressions);
    }

    fn visit_children(&self, ast: &mut AngularExpression<'_>) {
        match ast {
            AngularExpression::Empty(_)
            | AngularExpression::ImplicitReceiver(_)
            | AngularExpression::ThisReceiver(_)
            | AngularExpression::LiteralPrimitive(_)
            | AngularExpression::RegularExpressionLiteral(_) => {}
            AngularExpression::Chain(ast) => self.visit_all(&mut ast.expressions),
            AngularExpression::Conditional(ast) => {
                self.visit(&mut ast.condition);
                self.visit(&mut ast.true_exp);
                self.visit(&mut ast.false_exp);
            }
            AngularExpression::PropertyRead(ast) => self.visit(&mut ast.receiver),
            AngularExpression::SafePropertyRead(ast) => self.visit(&mut ast.receiver),
            AngularExpression::KeyedRead(ast) => {
                self.visit(&mut ast.receiver);
                self.visit(&mut ast.key);
            }
            AngularExpression::SafeKeyedRead(ast) => {
                self.visit(&mut ast.receiver);
                self.visit(&mut ast.key);
            }
            AngularExpression::BindingPipe(ast) => {
                self.visit(&mut ast.exp);
                self.visit_all(&mut ast.args);
            }
            AngularExpression::LiteralArray(ast) => self.visit_all(&mut ast.expressions),
            AngularExpression::LiteralMap(ast) => self.visit_all(&mut ast.values),
            AngularExpression::Interpolation(ast) => self.visit_all(&mut ast.expressions),
            AngularExpression::Binary(ast) => {
                self.visit(&mut ast.left);
                self.visit(&mut ast.right);
            }
            AngularExpression::Unary(ast) => self.visit(&mut ast.expr),
            AngularExpression::PrefixNot(ast) => self.visit(&mut ast.expression),
            AngularExpression::TypeofExpression(ast) => self.visit(&mut ast.expression),
            AngularExpression::VoidExpression(ast) => self.visit(&mut ast.expression),
            AngularExpression::NonNullAssert(ast) => self.visit(&mut ast.expression),
            AngularExpression::Call(ast) => {
                self.visit(&mut ast.receiver);
                self.visit_all(&mut ast.args);
            }
            AngularExpression::SafeCall(ast) => {
                self.visit(&mut ast.receiver);
                self.visit_all(&mut ast.args);
            }
            AngularExpression::TaggedTemplateLiteral(ast) => {
                self.visit(&mut ast.tag);
                let template = &mut ast.template;
                self.replace(&mut template.span, &mut template.source_span);
                self.visit_template_literal(template);
            }
            AngularExpression::TemplateLiteral(ast) => self.visit_template_literal(ast),
            AngularExpression::ParenthesizedExpression(ast) => self.visit(&mut ast.expression),
            AngularExpression::SpreadElement(ast) => self.visit(&mut ast.expression),
            AngularExpression::ArrowFunction(ast) => self.visit(&mut ast.body),
        }
    }
}

/// Creates the condition around the block of a host element, by which the type checker's queries
/// tell it from the block of a template.
pub fn create_host_bindings_block_guard() -> String {
    format!("(true /*{HOST_BINDING_GUARD_COMMENT_TEXT}*/)")
}
