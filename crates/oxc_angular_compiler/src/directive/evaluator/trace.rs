//! Why ngtsc can't tell a value: the related information of its error about a
//! dynamic one, as `traceDynamicValue` in
//! `packages/compiler-cli/src/ngtsc/partial_evaluator/src/diagnostics.ts` gives it.
//!
//! ngtsc keeps the reason in the value. [`Evaluator`] doesn't, as only an error
//! needs it: this reads the expression a second time, along what makes its
//! value dynamic, the way `StaticInterpreter` visits it. Where that leads out
//! of what this file shows, there is no trace.

use std::ops::Deref;
use std::rc::Rc;

use oxc_ast::ast::{
    Argument, ArrayExpression, ArrayExpressionElement, BindingPattern, CallExpression,
    ChainElement, ClassElement, Expression, Function, ObjectExpression, ObjectPropertyKind,
    Statement, VariableDeclaration,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{BinaryOperator, LogicalOperator, UnaryOperator};

use super::{
    Builtin, Evaluator, Frame, Key, NamespaceBlock, PathKey, RefKind, Value, Variable, returned,
    value_node_span,
};
use crate::diagnostics::FatalError;
use crate::ng_module::module_with_providers::{OutsideCall, evaluated, has_module_type};

const NOT_EVALUATED: &str = "Unable to evaluate this expression statically.";
const EXTERNAL_TAIL: &str = "cannot be determined statically, as it is an external declaration.";

/// Where an expression is read.
struct Place<'a> {
    frame: Frame<'a>,
    /// In the body of a called function: the call, the function and where the
    /// call is.
    call: Option<(&'a CallExpression<'a>, &'a Function<'a>, Rc<Place<'a>>)>,
}

/// An expression written in an array or object, or behind a name.
struct Part<'a> {
    expr: &'a Expression<'a>,
    place: Rc<Place<'a>>,
    /// It is spread there: the `...expr`.
    spread: Option<Span>,
}

/// Why a value is dynamic.
#[derive(Default)]
struct Why {
    /// What ngtsc says about the innermost expression, its `DynamicValue`.
    reasons: std::vec::Vec<(Span, String)>,
    /// The expressions around that one that are dynamic for it (ngtsc's
    /// `DynamicInput`), the innermost first.
    around: std::vec::Vec<Span>,
}

impl Why {
    fn new(span: Span, reason: &str) -> Self {
        Self { reasons: vec![(span, reason.into())], around: std::vec::Vec::new() }
    }

    fn external(span: Span, name: &str) -> Self {
        Self::new(span, &format!("A value for '{name}' {EXTERNAL_TAIL}"))
    }

    fn unsupported(span: Span) -> Self {
        Self::new(span, "This syntax is not supported.")
    }

    fn invalid(span: Span) -> Self {
        Self::new(span, "Unable to evaluate an invalid expression.")
    }

    fn unknown(span: Span) -> Self {
        Self::new(span, "Unable to evaluate statically.")
    }

    fn no_string(span: Span) -> Self {
        Self::new(span, "A string value could not be determined statically.")
    }

    fn within(mut self, span: Span) -> Self {
        self.around.push(span);
        self
    }
}

impl FatalError {
    /// This error of `value`, which `expr` has, with why ngtsc can't tell it.
    pub(crate) fn traced<'a>(
        self,
        value: &Value<'a>,
        expr: &'a Expression<'a>,
        evaluator: &Evaluator<'_, 'a>,
    ) -> Self {
        self.traced_part(value, expr, &[], evaluator)
    }

    /// The same for a `value` in that of `expr`: at the index or key `path[0]`,
    /// at `path[1]` of what is there, and so on.
    #[cold]
    pub(crate) fn traced_part<'a>(
        self,
        value: &Value<'a>,
        expr: &'a Expression<'a>,
        path: &[&str],
        evaluator: &Evaluator<'_, 'a>,
    ) -> Self {
        if evaluator.consts.checks_only() {
            return self.about(expr.span(), path, false);
        }
        if !is_dynamic(value) {
            return self;
        }
        let trace = Tracer { evaluator, modules: false }.trace(expr, path, self.span);
        self.with_related(trace)
    }
}

const COMPLEX_FUNCTION: &str = "Unable to evaluate function call of complex function. A function \
                                must have exactly one return statement.";

/// Whether `value` is one of ngtsc's `DynamicValue`s for certain.
fn is_dynamic(value: &Value<'_>) -> bool {
    matches!(
        value,
        Value::Dynamic | Value::Function(_) | Value::ForeignFunction(_) | Value::Forward(_)
    )
}

/// Reading it again takes one more evaluation at each step.
const DEPTH: u16 = 32;

/// ngtsc's `traceDynamicValue`, for the values `evaluator` gives.
pub(crate) struct Tracer<'e, 's, 'a> {
    pub evaluator: &'e Evaluator<'s, 'a>,
    /// Whether ngtsc takes a call to give a `ModuleWithProviders` when the type
    /// of the function says so, which is no dynamic value.
    pub modules: bool,
}

impl<'s, 'a> Deref for Tracer<'_, 's, 'a> {
    type Target = Evaluator<'s, 'a>;

    fn deref(&self) -> &Self::Target {
        self.evaluator
    }
}

impl<'a> Tracer<'_, '_, 'a> {
    /// Why what is at `path` in `expr` (see [`FatalError::traced_part`]) has a
    /// dynamic value, for an error at `at`.
    #[cold]
    pub(crate) fn trace(
        &self,
        expr: &'a Expression<'a>,
        path: &[&str],
        at: Span,
    ) -> std::vec::Vec<(Span, String)> {
        self.why_at(expr, path).map_or_else(std::vec::Vec::new, |why| self.lines(why, at))
    }

    /// Whether what is at `path` in `expr`, which has a dynamic value here, has
    /// one whatever the other files are.
    #[cold]
    pub(crate) fn is_certain(&self, expr: &'a Expression<'a>, path: &[&str]) -> bool {
        self.why_at(expr, path).is_some_and(|why| !why.reasons.is_empty())
    }

    fn why_at(&self, expr: &'a Expression<'a>, path: &[&str]) -> Option<Why> {
        let place = Rc::new(Place { frame: self.home(), call: None });
        let mut part = Part { expr, place, spread: None };
        for key in path {
            part = self.part(part.expr, key, &part.place, 0)?;
        }
        self.why_part(&part, 0)
    }

    /// One line for each statement the trace is in, for the innermost
    /// expression there, and the reason last.
    fn lines(&self, why: Why, at: Span) -> std::vec::Vec<(Span, String)> {
        let mut statement = None;
        let mut lines = std::vec::Vec::new();
        for span in why.around {
            // The error itself is there.
            if span == at {
                continue;
            }
            let own = Some(self.statement_of(span));
            if own != statement {
                statement = own;
                lines.push((span, NOT_EVALUATED.to_string()));
            }
        }
        lines.reverse();
        lines.extend(why.reasons);
        lines
    }

    /// ngtsc's `getContainerNode`, by where it starts.
    fn statement_of(&self, span: Span) -> Option<u32> {
        let mut container = Container { span, start: None };
        container.visit_program(self.consts.program()?);
        container.start
    }

    /// Why `expr` is dynamic, `None` if this file doesn't tell.
    fn why(&self, expr: &'a Expression<'a>, place: &Rc<Place<'a>>, depth: u16) -> Option<Why> {
        if depth > DEPTH {
            return None;
        }
        let depth = depth + 1;
        let span = expr.span();
        let within = |expr| Some(self.why(expr, place, depth)?.within(span));
        match expr {
            Expression::NullLiteral(_)
            | Expression::BooleanLiteral(_)
            | Expression::NumericLiteral(_)
            | Expression::StringLiteral(_)
            | Expression::ArrayExpression(_)
            | Expression::PrivateFieldExpression(_)
            | Expression::ImportExpression(_) => None,
            Expression::ParenthesizedExpression(e) => within(&e.expression),
            Expression::TSAsExpression(e) => within(&e.expression),
            Expression::TSNonNullExpression(e) => within(&e.expression),
            Expression::Identifier(id) => self.why_name(id.name.as_str(), span, place, depth),
            Expression::StaticMemberExpression(m) => {
                self.why_member(&m.object, m.property.name.as_str(), span, place, depth)
            }
            Expression::ComputedMemberExpression(m) => {
                self.why_index(&m.object, &m.expression, span, place, depth)
            }
            Expression::ChainExpression(chain) => match &chain.expression {
                ChainElement::CallExpression(call) => self.why_call(call, place, depth),
                ChainElement::TSNonNullExpression(e) => within(&e.expression),
                ChainElement::StaticMemberExpression(m) => {
                    self.why_member(&m.object, m.property.name.as_str(), span, place, depth)
                }
                ChainElement::ComputedMemberExpression(m) => {
                    self.why_index(&m.object, &m.expression, span, place, depth)
                }
                ChainElement::PrivateFieldExpression(_) => None,
            },
            Expression::CallExpression(call) => self.why_call(call, place, depth),
            Expression::ConditionalExpression(c) => match self.eval(&c.test, 0, &place.frame) {
                test if is_dynamic(&test) => within(&c.test),
                test if test.is_unread_import() => None,
                test if test.truthy() => within(&c.consequent),
                _ => within(&c.alternate),
            },
            Expression::UnaryExpression(u)
                if matches!(
                    u.operator,
                    UnaryOperator::UnaryNegation
                        | UnaryOperator::UnaryPlus
                        | UnaryOperator::LogicalNot
                        | UnaryOperator::BitwiseNot
                ) =>
            {
                within(&u.argument)
            }
            Expression::BinaryExpression(b)
                if !matches!(b.operator, BinaryOperator::In | BinaryOperator::Instanceof) =>
            {
                let why = [&b.left, &b.right]
                    .into_iter()
                    .find_map(|e| self.why_no_literal(e, place, depth, Why::invalid));
                Some(why??.within(span))
            }
            Expression::LogicalExpression(l) if l.operator != LogicalOperator::Coalesce => {
                let is_dynamic = |e| is_dynamic(&self.eval(e, 0, &place.frame));
                within([&l.left, &l.right].into_iter().find(|e| is_dynamic(e))?)
            }
            Expression::TemplateLiteral(template) => {
                let why = template
                    .expressions
                    .iter()
                    .find_map(|e| self.why_no_literal(e, place, depth, Why::no_string));
                Some(why??.within(span))
            }
            Expression::ObjectExpression(object) => self.why_object(object, place, depth),
            _ => Some(Why::unsupported(span)),
        }
    }

    /// Why the operand `expr` isn't a primitive value, which `other` says when
    /// ngtsc knows the value; that is `None` when this file doesn't tell.
    /// `None` when it is a primitive one.
    fn why_no_literal(
        &self,
        expr: &'a Expression<'a>,
        place: &Rc<Place<'a>>,
        depth: u16,
        other: fn(Span) -> Why,
    ) -> Option<Option<Why>> {
        match self.eval(expr, 0, &place.frame) {
            value if is_dynamic(&value) => Some(self.why(expr, place, depth)),
            Value::Null
            | Value::Undefined
            | Value::Bool(_)
            | Value::Number(_)
            | Value::String(_) => None,
            Value::Enum { value, .. } if !is_dynamic(&value) => None,
            Value::Enum { .. } => Some(None),
            value if value.is_unread_import() || value.is_dynamic() => Some(None),
            _ => Some(Some(other(expr.span()))),
        }
    }

    fn why_part(&self, part: &Part<'a>, depth: u16) -> Option<Why> {
        let Part { expr, place, spread } = part;
        let Some(spread) = *spread else { return self.why(expr, place, depth) };
        match self.eval(expr, 0, &place.frame) {
            value if is_dynamic(&value) || value.is_unread_import() => {
                match self.outside_module(expr) {
                    Some(_) => Some(Why::invalid(spread)),
                    None => Some(self.why(expr, place, depth)?.within(spread)),
                }
            }
            value if value.is_dynamic() => None,
            _ => Some(Why::invalid(spread)),
        }
    }

    /// Whether `expr` calls a function of another file for a `ModuleWithProviders`, and whether
    /// ngtsc has only the type of that.
    fn outside_module(&self, expr: &'a Expression<'a>) -> Option<bool> {
        let Expression::CallExpression(call) = evaluated(expr) else { return None };
        match OutsideCall::read(call, self.modules, self.consts)? {
            OutsideCall::Module { is_typed } => Some(is_typed),
            _ => None,
        }
    }

    fn why_object(
        &self,
        object: &'a ObjectExpression<'a>,
        place: &Rc<Place<'a>>,
        depth: u16,
    ) -> Option<Why> {
        for property in &object.properties {
            match property {
                ObjectPropertyKind::MethodProperty(_) => return Some(Why::unknown(object.span)),
                ObjectPropertyKind::ObjectProperty(p) => {
                    let is_computed = p.key.is_computed();
                    match self.property_key(&p.key, is_computed, 0, &place.frame) {
                        Ok(_) => continue,
                        Err(value) if value.is_unread_import() => return None,
                        Err(_) => {}
                    }
                    let source = self.consts.program()?.source_text;
                    let end = p.key.span().end;
                    let end = end + source.get(end as usize..)?.find(']')? as u32 + 1;
                    let key = Span::new(p.span.start, end);
                    return Some(Why::no_string(key).within(object.span));
                }
                ObjectPropertyKind::SpreadProperty(spread) => {
                    match self.eval(&spread.argument, 0, &place.frame) {
                        Value::Object(_) => {}
                        value if is_dynamic(&value) => {
                            let why = self.why(&spread.argument, place, depth)?;
                            return Some(why.within(object.span));
                        }
                        value if value.is_unread_import() || value.is_dynamic() => return None,
                        value if value.is_foreign_module() => return None,
                        Value::Module { .. } => return None,
                        _ => return Some(Why::invalid(spread.span).within(object.span)),
                    }
                }
            }
        }
        None
    }

    fn why_name(
        &self,
        name: &'a str,
        span: Span,
        place: &Rc<Place<'a>>,
        depth: u16,
    ) -> Option<Why> {
        if let Some(mut blocks) = self.valueless_namespace(name, &place.frame) {
            // Next to types only, TypeScript has no value for the name.
            let has_alias = blocks.any(|block| !block.scope.aliases.is_empty());
            return (!has_alias).then(|| Why::new(span, "Unknown reference."));
        }
        let scope = self.consts.scope();
        let block = place.frame.block.and_then(|from| scope.declaring_block(from, name));
        if !place.frame.bindings.contains_key(name)
            && let Some(reference) = scope.declarations(block).aliases.get(name)
            && scope.is_circular_alias(block, reference)
        {
            return Some(Why::new(span, "Unknown reference."));
        }
        Some(self.why_part(&self.behind(name, place, depth)?, depth)?.within(span))
    }

    /// What `name` stands for: the initializer of a variable, or the argument of a call.
    fn behind(&self, name: &'a str, place: &Rc<Place<'a>>, depth: u16) -> Option<Part<'a>> {
        if depth > DEPTH {
            return None;
        }
        if place.frame.bindings.contains_key(name) {
            let (call, function, caller) = place.call.as_ref()?;
            let index = function.params.items.iter().position(|param| {
                matches!(&param.pattern, BindingPattern::BindingIdentifier(id) if id.name == name)
            })? + usize::from(function.this_param.is_some());
            let args = call.arguments.get(..=index)?;
            if args.iter().any(Argument::is_spread) {
                return None;
            }
            let expr = args[index].as_expression()?;
            return Some(Part { expr, place: Rc::clone(caller), spread: None });
        }
        let scope = self.consts.scope();
        let block = place.frame.block.and_then(|from| scope.declaring_block(from, name));
        let Variable::Init(init, path) = scope.declarations(block).variables.get(name)? else {
            return None;
        };
        let place = Rc::new(Place { frame: Frame::at(block), call: None });
        let mut part = Part { expr: init, place, spread: None };
        for key in path {
            let index;
            let key = match key {
                PathKey::Index(at) => {
                    index = at.to_string();
                    &index
                }
                PathKey::Key(key) => *key,
                PathKey::Unknown => return None,
            };
            part = self.part(part.expr, key, &part.place, depth)?;
        }
        Some(part)
    }

    fn why_index(
        &self,
        object: &'a Expression<'a>,
        key: &'a Expression<'a>,
        span: Span,
        place: &Rc<Place<'a>>,
        depth: u16,
    ) -> Option<Why> {
        if is_dynamic(&self.eval(object, 0, &place.frame)) {
            return Some(self.why(object, place, depth)?.within(span));
        }
        match self.eval(key, 0, &place.frame) {
            Value::String(key) => self.why_member(object, &key, span, place, depth),
            Value::Number(index) => {
                if index.fract() != 0.0
                    && let Value::Array(_) = self.eval(object, 0, &place.frame)
                {
                    return Some(Why::invalid(span));
                }
                let key = super::format_number_like_js(index);
                self.why_member(object, &key, span, place, depth)
            }
            value if is_dynamic(&value) => Some(self.why(key, place, depth)?.within(span)),
            value if value.is_unread_import() || value.is_dynamic() => None,
            _ => Some(Why::invalid(span)),
        }
    }

    /// ngtsc's `accessHelper`, of `object.key` at `span`.
    fn why_member(
        &self,
        object: &'a Expression<'a>,
        key: &str,
        span: Span,
        place: &Rc<Place<'a>>,
        depth: u16,
    ) -> Option<Why> {
        let value = self.eval(object, 0, &place.frame);
        match &value {
            // ngtsc reads no member of a namespace.
            value if is_dynamic(value) && self.has_only_aliases(object, &place.frame) => {
                Some(Why::unknown(span))
            }
            value if is_dynamic(value) => Some(self.why(object, place, depth)?.within(span)),
            // The name is of TypeScript's library, or of nothing: only what the
            // library declares has a place there.
            Value::Reference { kind: RefKind::Global | RefKind::Ambient, .. } => {
                Some(Why::default().within(span))
            }
            Value::Reference { kind: RefKind::Import { .. }, .. } => {
                match self.outside_module(object) {
                    Some(true) => {
                        Some(Why::new(span, "Unable to evaluate this expression further."))
                    }
                    _ => Some(self.why(object, place, depth)?.within(span)),
                }
            }
            Value::Module { .. } => None,
            Value::Array(items)
                if !matches!(
                    self.member(Value::Array(items.clone()), Key::Str(key), 0),
                    Value::Dynamic
                ) || key.bytes().any(|b| !b.is_ascii_digit()) =>
            {
                Some(Why::invalid(span))
            }
            Value::Array(_)
            | Value::Object(_)
            | Value::Reference { kind: RefKind::Class(_), .. } => {
                let part = self.part(object, key, place, depth)?;
                Some(self.why_part(&part, depth)?.within(span))
            }
            Value::Reference { name, kind: RefKind::Function(..) | RefKind::Other } => {
                // Of what ngtsc's `isDeclaration` takes, unlike a method.
                let scope = self.consts.scope();
                let declared = value_node_span(&value, span, scope);
                let is_method = matches!(&value, Value::Reference { kind: RefKind::Function(f, _), .. }
                    if !scope.scope_of(*f).is_top_level_function(name, f));
                Some(if is_method {
                    Why::unknown(span)
                } else {
                    Why::external(declared, name).within(span)
                })
            }
            _ => Some(Why::unknown(span)),
        }
    }

    /// Whether `expr` names a namespace of this file that declares import-equals aliases, but no
    /// value.
    fn has_only_aliases(&self, expr: &Expression<'a>, frame: &Frame<'a>) -> bool {
        let Expression::Identifier(id) = evaluated(expr) else { return false };
        self.valueless_namespace(&id.name, frame)
            .is_some_and(|mut blocks| blocks.any(|block| !block.scope.aliases.is_empty()))
    }

    /// The blocks of the namespace `name` of this file when it declares no value.
    fn valueless_namespace(
        &self,
        name: &str,
        frame: &Frame<'a>,
    ) -> Option<impl Iterator<Item = &NamespaceBlock<'a>>> {
        let scope = self.consts.scope();
        let is_declared = frame.bindings.contains_key(name)
            || frame.block.is_some_and(|from| scope.declaring_block(from, name).is_some());
        let id = scope
            .namespace_ids
            .get(name)
            .filter(|id| !is_declared && !scope.instantiated.contains(id))?;
        Some(scope.blocks.iter().filter(move |block| block.namespace == *id))
    }

    /// The member `key` of `object`, as written where this file declares it.
    fn part(
        &self,
        object: &'a Expression<'a>,
        key: &str,
        place: &Rc<Place<'a>>,
        depth: u16,
    ) -> Option<Part<'a>> {
        if let Value::Reference { kind: RefKind::Class(class), .. } =
            self.eval(object, 0, &place.frame)
        {
            let block = self.consts.scope().block_of(class);
            let expr = class.body.body.iter().find_map(|element| match element {
                ClassElement::PropertyDefinition(p)
                    if p.r#static && p.key.static_name().is_some_and(|name| name == key) =>
                {
                    p.value.as_ref()
                }
                _ => None,
            })?;
            let place = Rc::new(Place { frame: Frame::at(block), call: None });
            return Some(Part { expr, place, spread: None });
        }
        let (literal, place) = self.literal(object, place, depth)?;
        match literal {
            Expression::ArrayExpression(array) => {
                self.element(array, key.parse().ok()?, &place, depth)
            }
            Expression::ObjectExpression(object) => {
                for property in object.properties.iter().rev() {
                    // A later spread can have it too.
                    let ObjectPropertyKind::ObjectProperty(p) = property else { return None };
                    let name =
                        self.property_key(&p.key, p.key.is_computed(), 0, &place.frame).ok()?;
                    if name != key {
                        continue;
                    }
                    // ngtsc reads the declaration a shorthand names.
                    return match &p.value {
                        Expression::Identifier(id) if p.shorthand => {
                            self.behind(id.name.as_str(), &place, depth + 1)
                        }
                        expr => Some(Part { expr, place, spread: None }),
                    };
                }
                None
            }
            _ => None,
        }
    }

    /// What gives the element `index` of the value of `array`.
    fn element(
        &self,
        array: &'a ArrayExpression<'a>,
        index: usize,
        place: &Rc<Place<'a>>,
        depth: u16,
    ) -> Option<Part<'a>> {
        if depth > DEPTH {
            return None;
        }
        let mut index = index;
        for element in &array.elements {
            let count = match element {
                ArrayExpressionElement::SpreadElement(spread) => {
                    let expr = &spread.argument;
                    match self.eval(expr, 0, &place.frame) {
                        Value::Array(items) if index < items.len() => {
                            let (literal, place) = self.literal(expr, place, depth)?;
                            let Expression::ArrayExpression(array) = literal else { return None };
                            return self.element(array, index, &place, depth + 1);
                        }
                        Value::Array(items) => items.len(),
                        _ if index == 0 => {
                            let (place, spread) = (Rc::clone(place), Some(spread.span));
                            return Some(Part { expr, place, spread });
                        }
                        _ => 1,
                    }
                }
                element if index == 0 => {
                    let expr = element.as_expression()?;
                    return Some(Part { expr, place: Rc::clone(place), spread: None });
                }
                _ => 1,
            };
            index -= count;
        }
        None
    }

    /// The array or object literal `expr` stands for.
    fn literal(
        &self,
        expr: &'a Expression<'a>,
        place: &Rc<Place<'a>>,
        depth: u16,
    ) -> Option<(&'a Expression<'a>, Rc<Place<'a>>)> {
        if depth > DEPTH {
            return None;
        }
        let depth = depth + 1;
        match expr {
            Expression::ArrayExpression(_) | Expression::ObjectExpression(_) => {
                Some((expr, Rc::clone(place)))
            }
            Expression::ParenthesizedExpression(e) => self.literal(&e.expression, place, depth),
            Expression::TSAsExpression(e) => self.literal(&e.expression, place, depth),
            Expression::TSNonNullExpression(e) => self.literal(&e.expression, place, depth),
            Expression::Identifier(id) => {
                self.literal_of(&self.behind(id.name.as_str(), place, depth)?, depth)
            }
            Expression::StaticMemberExpression(m) => self
                .literal_of(&self.part(&m.object, m.property.name.as_str(), place, depth)?, depth),
            Expression::ComputedMemberExpression(m) => {
                let key = match self.eval(&m.expression, 0, &place.frame) {
                    Value::String(key) => key,
                    Value::Number(index) => super::format_number_like_js(index),
                    _ => return None,
                };
                self.literal_of(&self.part(&m.object, &key, place, depth)?, depth)
            }
            _ => None,
        }
    }

    fn literal_of(
        &self,
        part: &Part<'a>,
        depth: u16,
    ) -> Option<(&'a Expression<'a>, Rc<Place<'a>>)> {
        if part.spread.is_some() { None } else { self.literal(part.expr, &part.place, depth) }
    }

    /// ngtsc's `visitCallExpression`.
    fn why_call(
        &self,
        call: &'a CallExpression<'a>,
        place: &Rc<Place<'a>>,
        depth: u16,
    ) -> Option<Why> {
        let span = call.span;
        if self.forward_refs
            && let Some(inner) =
                crate::directive::property_decorators::forward_ref_target(call, self.consts)
        {
            return Some(self.why(inner, place, depth)?.within(span));
        }
        let callee = self.eval(&call.callee, 0, &place.frame);
        let at = call.callee.span();
        let scope = self.consts.scope();
        let why = match &callee {
            value if is_dynamic(value) => self.why(&call.callee, place, depth)?,
            Value::Builtin(Builtin::ArrayConcat(_)) | Value::Module { .. } => return None,
            Value::Builtin(_) => return Some(Why::unknown(span)),
            // A name of TypeScript's library, or of nothing.
            Value::Reference { kind: RefKind::Global | RefKind::Ambient, .. } => Why::default(),
            Value::Reference { kind: RefKind::Import { .. }, .. } => {
                match OutsideCall::read(call, self.modules, self.consts)? {
                    OutsideCall::External { .. } if !self.forward_refs => {
                        return Some(Why::unknown(span));
                    }
                    OutsideCall::External { name } => Why::external(at, &name),
                    OutsideCall::Complex => return Some(Why::new(span, COMPLEX_FUNCTION)),
                    _ => return None,
                }
            }
            // ngtsc reads the type when it has no value of the body.
            Value::Reference { name, kind: RefKind::Function(function, _) }
                if self.modules
                    && has_module_type(scope.first_declaration(name, function), self.consts) =>
            {
                return None;
            }
            Value::Reference { name, kind: RefKind::Function(function, overloads) } => {
                let has_body = scope.first_declaration(name, function).body.is_some();
                match returned(function, *overloads) {
                    _ if !has_body && self.forward_refs => Why::external(at, name),
                    _ if !has_body => return Some(Why::unknown(span)),
                    // With a resolver for functions of other files, ngtsc asks it about any
                    // function, and has no value of the body left then.
                    Some(Some(result)) if !self.forward_refs => {
                        let args = self.arguments(call, 0, &place.frame);
                        let frame = self.bound(function, &args, &[], &[], 0);
                        let call = Some((call, *function, Rc::clone(place)));
                        self.why(result, &Rc::new(Place { frame, call }), depth)?
                    }
                    _ => {
                        let declared = value_node_span(&callee, at, scope);
                        let mut why = Why::new(span, COMPLEX_FUNCTION);
                        why.reasons.push((declared, "Function is declared here.".into()));
                        return Some(why);
                    }
                }
            }
            _ => Why::invalid(at),
        };
        Some(why.within(span))
    }
}

/// Finds the innermost of the nodes ngtsc has one line for that contains `span`.
struct Container {
    span: Span,
    start: Option<u32>,
}

impl<'a> Visit<'a> for Container {
    fn visit_statement(&mut self, statement: &Statement<'a>) {
        let span = statement.span();
        if !span.contains_inclusive(self.span) {
            return;
        }
        if matches!(
            statement,
            Statement::ExpressionStatement(_)
                | Statement::ReturnStatement(_)
                | Statement::IfStatement(_)
                | Statement::SwitchStatement(_)
                | Statement::DoWhileStatement(_)
                | Statement::WhileStatement(_)
                | Statement::ForStatement(_)
                | Statement::ForInStatement(_)
                | Statement::ForOfStatement(_)
                | Statement::ThrowStatement(_)
        ) {
            self.start = Some(span.start);
        }
        walk::walk_statement(self, statement);
    }

    fn visit_variable_declaration(&mut self, declaration: &VariableDeclaration<'a>) {
        if declaration.span.contains_inclusive(self.span) {
            self.start = Some(declaration.span.start);
            walk::walk_variable_declaration(self, declaration);
        }
    }
}
