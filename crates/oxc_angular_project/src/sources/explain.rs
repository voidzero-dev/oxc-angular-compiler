//! Why an expression has not the value that a decorator needs.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`, `src/ngtsc/partial_evaluator/src/interpreter.ts`,
//! `dynamic.ts`, `diagnostics.ts` and `builtin.ts`, `annotations/common/src/diagnostics.ts`
//! (`createValueHasWrongTypeError`) and the resolvers of `forwardRef` and `ModuleWithProviders`.
//!
//! The records say that an expression cannot be evaluated, but not why: that takes the nodes on the
//! way, in all files that it leads through, and only an error needs them. So the expression is
//! evaluated again for one, and here as upstream does it: through the files, with a value that
//! knows where it comes from. This is slow and rare. The values of a project without errors come
//! from [`values`](super::values).

use std::cell::{Cell, RefCell};
use std::rc::Rc;

use oxc_angular_binder::offsets::SourceRange;
use oxc_angular_compiler::AngularVersion;
use oxc_angular_compiler::component::metadata_reader::{
    Primitive, evaluate_binary, number_to_string, type_declaration,
};
use oxc_angular_compiler::parser::MAX_CALL_STACK_ERROR;
use oxc_ast::AstKind;
use oxc_ast::ast::{
    Argument, ArrayExpressionElement, BindingPattern, CallExpression, ChainElement, Class,
    Expression, Function, LogicalOperator, ObjectPropertyKind, PropertyKey, Statement,
    TSImportEqualsDeclaration, TSLiteral, TSSignature, TSType, TSTypeName, TSTypeOperatorOperator,
    TSTypeQueryExprName, TemplateLiteral, UnaryExpression, VariableDeclarator,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::{GetSpan, Span};
use oxc_str::JSStr;
use rustc_hash::FxHashMap;

use super::again::in_file;
use super::declarations::assigned_exports;
use super::host_bindings::computed_name;
use super::names::{
    AliasTarget, Bound, CORE, ElementKey, Meaning, Names, ScopeId, StaticNode, add_names,
    entity_name, hole, is_type_parameter, path_to_binding, static_members, unknown_qualifier,
};
use super::values::{
    MAX_DEPTH, MAX_DEPTH_OF_CALLS, enum_member_name, expand_forward_ref, returned,
};
use crate::diagnostics::{Diagnostic, RelatedInformation, UNKNOWN_ERROR_CODE};
use crate::ids::{ClassId, FileId};
use crate::operators::{self, Evaluated, Operand, Outcome};
use crate::project::{Found, Project, Symbol, SymbolKind};
use crate::record::{
    Declaration, DeclarationKind, Local, Name, Place, Root, StaticMember, SymbolRef,
};
use crate::reference::Owner;

/// How many expressions are looked at.
const MAX_STEPS: u32 = 1 << 16;

pub(super) const VALUE_HAS_WRONG_TYPE: u32 = 1010;
const MODULE_WITH_PROVIDERS_MISSING_GENERIC: u32 = 6005;

/// A node of a file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Node {
    /// The file.
    pub file: FileId,
    /// Its place there.
    pub range: SourceRange,
}

impl Node {
    /// Whether the node is this one or a part of it.
    pub fn contains(self, other: Self) -> bool {
        self.file == other.file
            && other.range.start >= self.range.start
            && other.range.end <= self.range.end
    }
}

/// The functions that are known without their body (`ForeignFunctionResolver`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Resolver {
    /// None.
    None,
    /// `forwardRef`.
    ForwardRef,
    /// `forwardRef`, and what has the type `ModuleWithProviders<T>`.
    ModuleWithProviders,
}

/// A value with where it comes from (`ResolvedValue`).
#[derive(Clone, Debug)]
pub enum Explained {
    /// `null`
    Null,
    /// `undefined`
    Undefined,
    /// A boolean.
    Boolean(bool),
    /// A number.
    Number(f64),
    /// A string.
    String(String),
    /// An array.
    Array(Vec<Self>),
    /// An object, or an enum.
    Object(Vec<(String, Self)>),
    /// The exports of a file (`ResolvedModule`), and the module by which it is known.
    Module(FileId, Option<String>),
    /// A member of an enum.
    EnumMember {
        /// The enum.
        of: String,
        /// The name in the enum.
        name: String,
        /// Where the name is.
        place: Node,
        /// Its value.
        value: Box<Self>,
    },
    /// A declaration.
    Reference(Reference),
    /// What a foreign function of the type `ModuleWithProviders<T>` returns, with the call.
    ModuleWithProviders(Box<Self>, Node),
    /// `array.slice`, `array.concat` or `string.concat` (`KnownFn`).
    Method(Box<Self>, &'static str),
    /// Something that cannot be evaluated (`DynamicValue`).
    Dynamic(Rc<Dynamic>),
}

/// A declaration that an expression leads to.
#[derive(Clone, Debug)]
pub struct Reference {
    /// Its name (`debugName`).
    pub name: Option<String>,
    /// The declaration.
    pub node: Node,
    /// Its name, or the declaration if it has none.
    pub identifier: Node,
    /// What it is, as far as something can be read from it.
    pub target: Target,
    /// The identifiers that lead to it, from the last to the first.
    pub named_by: Vec<Node>,
    /// The module that has it (`bestGuessOwningModule`).
    owner: Option<String>,
}

/// What a [`Reference`] leads to.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Target {
    /// A class with a name.
    Class(ClassId),
    /// A function in a scope of a file or of a block in one.
    Function(FileId, ScopeId, String),
    /// A static method.
    Method(ClassId, String),
    /// Another variable or type.
    Other,
    /// What upstream takes for no declaration: a namespace, a parameter, or a static property
    /// without a value.
    Node,
}

/// `DynamicValue`
#[derive(Debug)]
pub struct Dynamic {
    /// The expression.
    pub node: Node,
    /// The statement or pattern that has it (`getContainerNode`).
    container: SourceRange,
    reason: Reason,
}

/// `DynamicValueReason`
#[derive(Debug)]
enum Reason {
    Input(Rc<Dynamic>),
    String,
    External(Option<String>),
    Unsupported,
    UnknownIdentifier,
    Invalid,
    /// A function with more than a `return`, and where it is.
    ComplexFunction(Node),
    Type,
    /// It is made with a `ModuleWithProviders`.
    Synthetic,
    Unknown,
}

/// The literals in an expression, as far as errors are reported at their parts.
#[derive(Clone, Debug)]
pub struct Shape {
    /// The expression.
    pub node: Node,
    /// The elements, if it is an array literal.
    pub elements: Option<Vec<Self>>,
}

/// An expression that was evaluated.
pub struct Explanation {
    /// Where it is, with its elements.
    pub shape: Shape,
    /// Its value, or the error that upstream throws while it looks for it.
    pub value: Result<Explained, Diagnostic>,
}

/// Evaluates the expression of a class that is at a place. `None` if there is none, because the
/// file has changed.
pub fn explain(
    project: &Project,
    class: ClassId,
    place: Place,
    resolver: Resolver,
) -> Option<Explanation> {
    Explainer::new(project, resolver).in_file(class.file, |frame| {
        let node = frame.names.classes.get(class.index as usize)?;
        let mut finder = Finder { frame, place: place.0, scope: node.scope, found: None };
        finder.visit_class(node.class);
        finder.found
    })?
}

/// Where the type of the first parameter of a function of a file names a type.
pub fn place_in_parameter(
    project: &Project,
    file: FileId,
    function: &str,
    name: &str,
) -> Option<Place> {
    Explainer::new(project, Resolver::None).in_file(file, |frame| {
        let Meaning::Bound(_, Bound::Function { first, .. }) =
            frame.names.value(ScopeId::FILE, function)
        else {
            return None;
        };
        let mut finder = TypeFinder { name, found: None };
        finder.visit_ts_type_annotation(first.params.items.first()?.type_annotation.as_ref()?);
        Some(frame.names.file.place(finder.found?))
    })?
}

/// Where a file declares a type.
pub fn place_of_type(project: &Project, file: FileId, name: &str) -> Option<Place> {
    Explainer::new(project, Resolver::None).in_file(file, |frame| {
        let declaration = type_declaration(frame.names.body, &[name])?;
        Some(frame.names.file.place(declaration))
    })?
}

/// Finds the first reference to a type by its name.
struct TypeFinder<'n> {
    name: &'n str,
    found: Option<Span>,
}

impl<'a> Visit<'a> for TypeFinder<'_> {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        if self.found.is_none()
            && let AstKind::TSTypeReference(reference) = kind
            && let TSTypeName::IdentifierReference(id) = &reference.type_name
            && id.name == self.name
        {
            self.found = Some(reference.span);
        }
    }
}

/// Finds an expression by its place.
struct Finder<'e, 'p, 'f, 'a> {
    frame: &'e Frame<'e, 'p, 'f, 'a>,
    place: SourceRange,
    scope: ScopeId,
    found: Option<Explanation>,
}

impl<'a> Visit<'a> for Finder<'_, '_, '_, 'a> {
    fn visit_expression(&mut self, expression: &Expression<'a>) {
        if self.found.is_some() {
            return;
        }
        let range = self.frame.names.file.range(expression.span());
        if range == self.place {
            let context = Context { scope: self.scope, parameters: None, owner: None };
            let value = self.frame.visit(expression, &context);
            let error = self.frame.explainer.error.borrow_mut().take();
            let value = match error {
                // Where it is noticed says nothing.
                Some(error) if error.code == UNKNOWN_ERROR_CODE => {
                    Err(self.frame.node(expression.span()).error(error.code, error.message))
                }
                Some(error) => Err(error),
                None => Ok(value),
            };
            self.found = Some(Explanation { shape: self.frame.shape(expression), value });
        } else if range.start <= self.place.start && range.end >= self.place.end {
            walk::walk_expression(self, expression);
        }
    }
}

/// Finds the statement or pattern around a node (`getContainerNode`).
struct ContainerFinder {
    node: Span,
    container: Option<Span>,
}

impl<'a> Visit<'a> for ContainerFinder {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        let is_container = matches!(
            kind,
            AstKind::ExpressionStatement(_)
                | AstKind::VariableDeclaration(_)
                | AstKind::ReturnStatement(_)
                | AstKind::IfStatement(_)
                | AstKind::SwitchStatement(_)
                | AstKind::DoWhileStatement(_)
                | AstKind::WhileStatement(_)
                | AstKind::ForStatement(_)
                | AstKind::ForInStatement(_)
                | AstKind::ForOfStatement(_)
                | AstKind::ThrowStatement(_)
                | AstKind::ObjectPattern(_)
                | AstKind::ArrayPattern(_)
        );
        // Those further in come later.
        if is_container && kind.span().contains_inclusive(self.node) {
            self.container = Some(kind.span());
        }
    }
}

/// Goes through the files for one expression.
struct Explainer<'p> {
    project: &'p Project,
    resolver: Resolver,
    /// The error that upstream throws.
    error: RefCell<Option<Diagnostic>>,
    /// The variables that are being evaluated.
    path: RefCell<Vec<Node>>,
    steps: Cell<u32>,
    /// How deep expressions are followed through constants, functions and files, and how deep they
    /// can be.
    depth: Cell<u32>,
    max_depth: Cell<u32>,
    /// How many functions, static members and enums are being evaluated, each in the one before.
    entered: Cell<u32>,
}

impl<'p> Explainer<'p> {
    fn new(project: &'p Project, resolver: Resolver) -> Self {
        Self {
            project,
            resolver,
            error: RefCell::default(),
            path: RefCell::default(),
            steps: Cell::new(0),
            depth: Cell::new(0),
            max_depth: Cell::new(MAX_DEPTH),
            entered: Cell::new(0),
        }
    }

    /// Evaluates something that is written elsewhere. If it needs itself, only the depth tells.
    fn enter<T>(&self, evaluate: impl FnOnce() -> T) -> T {
        let entered = self.entered.get();
        if entered == 0 {
            self.max_depth.set(self.depth.get() + MAX_DEPTH_OF_CALLS);
        }
        self.entered.set(entered + 1);
        let value = evaluate();
        self.entered.set(entered);
        if entered == 0 {
            self.max_depth.set(MAX_DEPTH);
        }
        value
    }

    fn is_too_deep(&self) -> bool {
        self.depth.get() > self.max_depth.get()
    }

    fn in_file<T>(
        &self,
        file: FileId,
        evaluate: impl for<'e, 'f, 'a> FnOnce(&Frame<'e, 'p, 'f, 'a>) -> T,
    ) -> Option<T> {
        let text_file = self.project.text_file(file);
        in_file(self.project, file, |names| {
            evaluate(&Frame { explainer: self, file, text_file, names })
        })
    }
}

/// Where an expression is evaluated.
#[derive(Clone)]
struct Context<'c> {
    scope: ScopeId,
    /// The parameters of the function that is being called.
    parameters: Option<&'c FxHashMap<String, Explained>>,
    /// The module by which the file is known (`absoluteModuleName`).
    owner: Option<&'c str>,
}

/// Evaluates the expressions of one file, or of a `declare module` or `declare global` in it.
struct Frame<'e, 'p, 'f, 'a> {
    explainer: &'e Explainer<'p>,
    file: FileId,
    /// The file itself, which has the nodes.
    text_file: FileId,
    names: &'e Names<'f, 'a>,
}

impl Frame<'_, '_, '_, '_> {
    fn node(&self, span: Span) -> Node {
        Node { file: self.text_file, range: self.names.file.range(span) }
    }

    fn shape(&self, expression: &Expression<'_>) -> Shape {
        let elements = match expression {
            Expression::ArrayExpression(array) => {
                let elements = array.elements.iter().map(|element| match element.as_expression() {
                    Some(element) => self.shape(element),
                    None => Shape { node: self.node(element.span()), elements: None },
                });
                Some(elements.collect())
            }
            _ => None,
        };
        Shape { node: self.node(expression.span()), elements }
    }

    fn dynamic(&self, span: Span, reason: Reason) -> Explained {
        let mut finder = ContainerFinder { node: span, container: None };
        if matches!(reason, Reason::Input(_)) {
            // Its decorators can be before the `export` where a statement starts.
            let statements = &self.names.file.program.body;
            let at = statements.partition_point(|statement| statement.span().end < span.end);
            if let Some(statement) = statements.get(at) {
                finder.visit_statement(statement);
            }
        }
        let container = finder.container.unwrap_or(self.names.file.program.span);
        let container = self.names.file.range(container);
        Explained::Dynamic(Rc::new(Dynamic { node: self.node(span), container, reason }))
    }

    fn unknown(&self, span: Span) -> Explained {
        self.dynamic(span, Reason::Unknown)
    }

    /// The value of what needs itself. Upstream overflows its stack there, and says nothing else.
    #[cold]
    fn never_ends(&self, span: Span) -> Explained {
        self.explainer.steps.set(MAX_STEPS + 1);
        let error = self.node(span).error(UNKNOWN_ERROR_CODE, MAX_CALL_STACK_ERROR.to_owned());
        *self.explainer.error.borrow_mut() = Some(error);
        self.unknown(span)
    }

    /// `visitExpression`
    fn visit(&self, expression: &Expression<'_>, context: &Context<'_>) -> Explained {
        let span = expression.span();
        let value = self.deeper(span, || self.visit_expression(expression, context));
        self.input(span, value)
    }

    fn deeper(&self, span: Span, evaluate: impl FnOnce() -> Explained) -> Explained {
        let Explainer { steps, depth, entered, .. } = self.explainer;
        let is_too_deep = self.explainer.is_too_deep();
        if is_too_deep && entered.get() > 1 {
            return self.never_ends(span);
        }
        if steps.get() > MAX_STEPS || is_too_deep {
            return self.unknown(span);
        }
        steps.set(steps.get() + 1);
        depth.set(depth.get() + 1);
        let value = evaluate();
        depth.set(depth.get() - 1);
        value
    }

    /// `DynamicValue.fromDynamicInput`, unless the value is of the node itself.
    fn input(&self, span: Span, value: Explained) -> Explained {
        match value {
            Explained::Dynamic(value) if value.node != self.node(span) => {
                self.dynamic(span, Reason::Input(value))
            }
            value => value,
        }
    }

    fn visit_expression(&self, expression: &Expression<'_>, context: &Context<'_>) -> Explained {
        let span = expression.span();
        match expression {
            Expression::BooleanLiteral(literal) => Explained::Boolean(literal.value),
            Expression::NullLiteral(_) => Explained::Null,
            Expression::StringLiteral(literal) => {
                let text = literal.value.as_str();
                text.map_or_else(|| self.unknown(span), |text| Explained::String(text.to_owned()))
            }
            Expression::NumericLiteral(literal) => Explained::Number(literal.value),
            Expression::TemplateLiteral(template) => self.template(span, template, context),
            Expression::ObjectExpression(object) => {
                let mut entries = Vec::new();
                for property in &object.properties {
                    if let Err(value) = self.add_property(&mut entries, property, span, context) {
                        return *value;
                    }
                }
                Explained::Object(entries)
            }
            Expression::ArrayExpression(array) => {
                let mut values = Vec::with_capacity(array.elements.len());
                for (index, element) in array.elements.iter().enumerate() {
                    match element {
                        ArrayExpressionElement::SpreadElement(spread) => {
                            let value = self.visit(&spread.argument, context);
                            values.extend(self.spread(spread.span, value));
                        }
                        element => values.push(match element.as_expression() {
                            Some(element) => self.visit(element, context),
                            None => {
                                let place = hole(self.names.file.text, array, index);
                                self.dynamic(place, Reason::Unsupported)
                            }
                        }),
                    }
                }
                Explained::Array(values)
            }
            Expression::Identifier(id) => self.identifier(&id.name, id.span, context),
            Expression::StaticMemberExpression(member) => {
                let object = self.visit(&member.object, context);
                self.access(span, object, member.property.name.as_str())
            }
            Expression::ComputedMemberExpression(member) => {
                let object = self.visit(&member.object, context);
                self.element(span, object, &member.expression, context)
            }
            Expression::CallExpression(call) => self.call(call, context),
            Expression::ChainExpression(chain) => match &chain.expression {
                ChainElement::CallExpression(call) => self.call(call, context),
                ChainElement::TSNonNullExpression(inner) => self.visit(&inner.expression, context),
                ChainElement::StaticMemberExpression(member) => {
                    let object = self.visit(&member.object, context);
                    self.access(span, object, member.property.name.as_str())
                }
                ChainElement::ComputedMemberExpression(member) => {
                    let object = self.visit(&member.object, context);
                    self.element(span, object, &member.expression, context)
                }
                ChainElement::PrivateFieldExpression(_) => self.dynamic(span, Reason::Unsupported),
            },
            Expression::ConditionalExpression(conditional) => {
                let condition = self.visit(&conditional.test, context);
                match operators::truth(&condition) {
                    Outcome::Known(true) => self.visit(&conditional.consequent, context),
                    Outcome::Known(false) => self.visit(&conditional.alternate, context),
                    _ => self.input(span, condition),
                }
            }
            Expression::UnaryExpression(unary) => self.unary(span, unary, context),
            Expression::BinaryExpression(binary) => {
                if !operators::has_binary(binary.operator) {
                    return self.dynamic(span, Reason::Unsupported);
                }
                // The left operand can be a sum of thousands of others.
                let mut operations = vec![binary];
                let mut first = &binary.left;
                while let Expression::BinaryExpression(binary) = first
                    && operators::has_binary(binary.operator)
                {
                    operations.push(binary);
                    first = &binary.left;
                }
                let mut left = self.visit(first, context);
                for operation in operations.into_iter().rev() {
                    let span = operation.span;
                    let operand = |value, operand: &Expression<'_>| {
                        literal(value, || self.dynamic(operand.span(), Reason::Invalid))
                    };
                    let right = self.visit(&operation.right, context);
                    left = match (operand(left, &operation.left), operand(right, &operation.right))
                    {
                        (Err(value), _) | (_, Err(value)) => self.input(span, *value),
                        (Ok(left), Ok(right)) => evaluate_binary(operation.operator, &left, &right)
                            .map_or_else(
                                || self.dynamic(span, Reason::Unsupported),
                                from_primitive,
                            ),
                    };
                }
                left
            }
            Expression::LogicalExpression(logical) => {
                if logical.operator == LogicalOperator::Coalesce {
                    return self.dynamic(span, Reason::Unsupported);
                }
                let left = self.visit(&logical.left, context);
                let right = self.visit(&logical.right, context);
                let is_and = logical.operator == LogicalOperator::And;
                match operators::takes_right(is_and, &left, &right) {
                    Outcome::Known(true) => right,
                    Outcome::Known(false) => left,
                    _ if matches!(left, Explained::Dynamic(_)) => self.input(span, left),
                    _ => self.input(span, right),
                }
            }
            Expression::ParenthesizedExpression(inner) => self.visit(&inner.expression, context),
            Expression::TSAsExpression(inner) => self.visit(&inner.expression, context),
            Expression::TSNonNullExpression(inner) => self.visit(&inner.expression, context),
            _ => self.dynamic(span, Reason::Unsupported),
        }
    }

    /// `visitSpreadElement`
    fn spread(&self, span: Span, value: Explained) -> Vec<Explained> {
        match value {
            Explained::Array(values) => values,
            value @ Explained::Dynamic(_) => vec![self.input(span, value)],
            _ => vec![self.dynamic(span, Reason::Invalid)],
        }
    }

    /// Adds a property of an object literal at `object`. The error is the value of the object then.
    fn add_property(
        &self,
        entries: &mut Vec<(String, Explained)>,
        property: &ObjectPropertyKind<'_>,
        object: Span,
        context: &Context<'_>,
    ) -> Result<(), Box<Explained>> {
        let (name, value) = match property {
            ObjectPropertyKind::ObjectProperty(property) => {
                let Some(name) = self.key(&property.key, context) else {
                    let text = self.names.file.text;
                    let range = computed_name(text, property.span, &property.key);
                    let name = self.dynamic(range.unwrap_or(property.key.span()), Reason::String);
                    return Err(Box::new(self.input(object, name)));
                };
                let value = match &property.value {
                    Expression::Identifier(id) if property.shorthand => {
                        self.shorthand(&id.name, property.span, context)
                    }
                    value => self.visit(value, context),
                };
                (name, value)
            }
            ObjectPropertyKind::SpreadProperty(spread) => {
                return match self.visit(&spread.argument, context) {
                    Explained::Object(more) => {
                        for (name, value) in more {
                            set(entries, name, value);
                        }
                        Ok(())
                    }
                    Explained::Module(file, owner) => {
                        let project = self.explainer.project;
                        for name in project.exports(file).ordered_names() {
                            let value = self.export(file, name, owner.as_deref());
                            set(entries, name.to_string(), value);
                        }
                        Ok(())
                    }
                    value @ Explained::Dynamic(_) => Err(Box::new(self.input(object, value))),
                    _ => {
                        let value = self.dynamic(spread.span, Reason::Invalid);
                        Err(Box::new(self.input(object, value)))
                    }
                };
            }
            ObjectPropertyKind::MethodProperty(_) => return Err(Box::new(self.unknown(object))),
        };
        set(entries, name, value);
        Ok(())
    }

    /// `visitTemplateExpression`
    fn template(
        &self,
        span: Span,
        template: &TemplateLiteral<'_>,
        context: &Context<'_>,
    ) -> Explained {
        let mut text = String::new();
        for (index, quasi) in template.quasis.iter().enumerate() {
            let Some(cooked) = quasi.value.cooked.and_then(JSStr::as_str) else {
                return self.unknown(span);
            };
            text.push_str(cooked);
            let Some(expression) = template.expressions.get(index) else { continue };
            let value = self.visit(expression, context);
            match literal(value, || self.dynamic(expression.span(), Reason::String)) {
                Ok(value) => text.push_str(&value.to_js_string()),
                Err(value) => return self.input(span, *value),
            }
        }
        Explained::String(text)
    }

    /// `visitPrefixUnaryExpression`
    fn unary(&self, span: Span, unary: &UnaryExpression<'_>, context: &Context<'_>) -> Explained {
        if !operators::has_unary(unary.operator) {
            return self.dynamic(span, Reason::Unsupported);
        }
        let value = self.visit(&unary.argument, context);
        match operators::unary(unary.operator, &value) {
            Outcome::Known(value) => from_primitive(value),
            _ => self.input(span, value),
        }
    }

    /// `stringNameFromPropertyName`
    fn key(&self, key: &PropertyKey<'_>, context: &Context<'_>) -> Option<String> {
        match key {
            PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
            PropertyKey::StaticStringLiteral(literal) => literal.value.as_str().map(str::to_owned),
            PropertyKey::StaticNumericLiteral(literal) => Some(number_to_string(literal.value)),
            key => match self.visit(key.as_expression()?, context) {
                Explained::String(name) => Some(name),
                _ => None,
            },
        }
    }

    /// `{ name }`. TypeScript finds no value for an import here.
    fn shorthand(&self, name: &str, span: Span, context: &Context<'_>) -> Explained {
        if let Some(value) = context.parameters.and_then(|parameters| parameters.get(name)) {
            return value.clone();
        }
        match self.names.value(context.scope, name) {
            Meaning::Bound(scope, bound) => {
                self.bound(name, bound, span, &Context { scope, ..context.clone() })
            }
            Meaning::Unknown if name != "undefined" => match self.declared(name, span, context) {
                Explained::Dynamic(_) => self.unknown(span),
                value => value,
            },
            _ => self.unknown(span),
        }
    }

    /// `visitIdentifier`
    fn identifier(&self, name: &str, span: Span, context: &Context<'_>) -> Explained {
        let mut value = match context.parameters.and_then(|parameters| parameters.get(name)) {
            Some(value) => value.clone(),
            None => self.declared(name, span, context),
        };
        if let Explained::Reference(reference) = &mut value {
            reference.named_by.push(self.node(span));
        }
        self.input(span, value)
    }

    /// The declaration that an identifier leads to (`getDeclarationOfIdentifier`,
    /// `visitDeclaration`).
    fn declared(&self, name: &str, span: Span, context: &Context<'_>) -> Explained {
        match self.names.value(context.scope, name) {
            Meaning::Bound(scope, bound) => {
                self.bound(name, bound, span, &Context { scope, ..context.clone() })
            }
            Meaning::Import(import) => {
                let value = self.imported(&SymbolRef::new(Root::Import(import)), context);
                value.unwrap_or_else(|| self.dynamic(span, Reason::UnknownIdentifier))
            }
            Meaning::Parameter => {
                with_target(self.reference(name, span, span, context), Target::Node)
            }
            Meaning::Unknown if name == "undefined" => Explained::Undefined,
            Meaning::Unknown => {
                let project = self.explainer.project;
                let nowhere = || self.dynamic(span, Reason::UnknownIdentifier);
                match project.ambient(self.file, name, &mut |_| {}) {
                    Found::Symbol(symbol) => {
                        return self.symbol(symbol, context.owner).unwrap_or_else(nowhere);
                    }
                    Found::Nowhere => return nowhere(),
                    Found::Library | Found::Unknown => {}
                }
                self.global(name).unwrap_or_else(nowhere)
            }
        }
    }

    /// Something that a library of TypeScript declares.
    fn global(&self, name: &str) -> Option<Explained> {
        let project = self.explainer.project;
        let global = project.host().global(name)?;
        let file = project.file(&global.path);
        Some(Explained::Reference(Reference {
            name: Some(name.to_owned()),
            node: Node { file, range: global.declaration },
            identifier: Node { file, range: global.name },
            target: if global.is_namespace { Target::Node } else { Target::Other },
            named_by: Vec::new(),
            owner: None,
        }))
    }

    /// A declaration of this file without a value.
    fn reference(
        &self,
        name: &str,
        node: Span,
        identifier: Span,
        context: &Context<'_>,
    ) -> Explained {
        Explained::Reference(Reference {
            name: Some(name.to_owned()),
            node: self.node(node),
            identifier: self.node(identifier),
            target: Target::Other,
            named_by: Vec::new(),
            owner: context.owner.map(str::to_owned),
        })
    }

    /// What `import A = B.C` names. `None` if there is no such thing.
    fn alias(
        &self,
        import: &TSImportEqualsDeclaration<'_>,
        span: Span,
        context: &Context<'_>,
    ) -> Option<Explained> {
        if self.explainer.is_too_deep() {
            return None;
        }
        let depth = &self.explainer.depth;
        depth.set(depth.get() + 1);
        let target = self.names.alias(import, context.scope);
        let value = target.and_then(|target| self.alias_target(target, span, context));
        depth.set(depth.get() - 1);
        value
    }

    fn alias_target(
        &self,
        target: AliasTarget<'_>,
        span: Span,
        context: &Context<'_>,
    ) -> Option<Explained> {
        match target {
            AliasTarget::Name(scope, name) => {
                self.known(name, span, &Context { scope, ..context.clone() })
            }
            AliasTarget::Symbol(symbol) => {
                self.imported(&SymbolRef::new(Root::Alias(Box::new(symbol))), context)
            }
        }
    }

    /// Like [`Self::declared`], but `None` if the name leads nowhere: then the identifier that is
    /// evaluated has no declaration, whatever it names.
    fn known(&self, name: &str, span: Span, context: &Context<'_>) -> Option<Explained> {
        let value = self.declared(name, span, context);
        let leads_nowhere = matches!(&value, Explained::Dynamic(value)
            if matches!(value.reason, Reason::UnknownIdentifier) && value.node == self.node(span));
        (!leads_nowhere).then_some(value)
    }

    /// What an import leads to. `None` if there is no such thing.
    fn imported(&self, symbol: &SymbolRef, context: &Context<'_>) -> Option<Explained> {
        let project = self.explainer.project;
        let (found, []) = project.resolve_with(self.file, symbol, &mut |_| {})? else {
            return None;
        };
        let owner = match found.owner {
            Owner::Module { specifier, .. } => Some(specifier),
            _ => context.owner,
        };
        match found.kind {
            SymbolKind::Module => self.symbol(project.whole(found.file, found.owner)?, owner),
            _ => self.symbol(found, owner),
        }
    }

    /// The value of a declaration of another file (`visitDeclaration`).
    fn symbol(&self, symbol: Symbol<'_>, owner: Option<&str>) -> Option<Explained> {
        let file = symbol.file;
        match symbol.kind {
            SymbolKind::Module => {
                let project = self.explainer.project;
                if project.is_block(file) {
                    let declaration =
                        |frame: &Frame<'_, '_, '_, '_>| Some(frame.node(frame.names.block?));
                    let node = self.explainer.in_file(file, declaration)??;
                    return Some(Explained::Reference(Reference {
                        name: None,
                        node,
                        identifier: node,
                        target: Target::Node,
                        named_by: Vec::new(),
                        owner: owner.map(str::to_owned),
                    }));
                }
                let json = project.record(file).and_then(|record| record.json);
                Some(match json {
                    Some(Local(range)) => {
                        let node = Node { file, range };
                        let dynamic = Dynamic { node, container: range, reason: Reason::Unknown };
                        Explained::Dynamic(Rc::new(dynamic))
                    }
                    None => Explained::Module(file, owner.map(str::to_owned)),
                })
            }
            SymbolKind::Class(class) => Some(self.class(class, owner)),
            SymbolKind::Declaration(declaration) => self.declaration(file, declaration, owner),
            SymbolKind::Global(name) => self.global(name),
            SymbolKind::Member(..) => None,
        }
    }

    /// Something that a file declares at its top level.
    fn declaration(
        &self,
        file: FileId,
        declaration: &Declaration,
        owner: Option<&str>,
    ) -> Option<Explained> {
        if let DeclarationKind::Property(Local(range)) = declaration.kind {
            let node = Node { file: self.explainer.project.text_file(file), range };
            // In a JSON file the name is a string.
            let is_json = self.explainer.project.record(file).is_some_and(|it| it.json.is_some());
            return Some(Explained::Reference(Reference {
                name: (!is_json).then(|| declaration.name.to_string()),
                node,
                identifier: node,
                target: Target::Node,
                named_by: Vec::new(),
                owner: owner.map(str::to_owned),
            }));
        }
        self.explainer.in_file(file, |frame| frame.top_level(declaration, owner))?
    }

    /// What `export default object.name` names (`getTargetOfAliasLikeExpression`). `None` if there
    /// is no such thing.
    fn exported_entity(
        &self,
        object: &Expression<'_>,
        name: &str,
        context: &Context<'_>,
    ) -> Option<Explained> {
        let project = self.explainer.project;
        match self.names.entity(object, name) {
            Some(AliasTarget::Name(scope, name)) => {
                let span = object.span();
                return self.known(name, span, &Context { scope, ..context.clone() });
            }
            Some(AliasTarget::Symbol(symbol)) => {
                let found = project.aliased(self.file, &symbol, &mut |_| {});
                match found.map(|found| (found, found.kind)) {
                    Some((_, SymbolKind::Member(class, StaticMember::Method(_)))) => {
                        return Some(self.static_member(class, name, context.owner));
                    }
                    Some((_, SymbolKind::Member(..))) => {}
                    Some((found, _)) => return self.symbol(found, context.owner),
                    None => {}
                }
            }
            None => {}
        }
        if let Explained::Reference(Reference { target: Target::Class(class), owner, .. }) =
            self.visit(object, context)
            && let Explained::Reference(member) = self.static_member(class, name, owner.as_deref())
            && matches!(member.target, Target::Method(..))
        {
            return Some(Explained::Reference(member));
        }
        let (node, identifier) = self.property(object, &[name], context.scope)?;
        Some(Explained::Reference(Reference {
            name: Some(name.to_owned()),
            node,
            identifier,
            target: Target::Node,
            named_by: Vec::new(),
            owner: context.owner.map(str::to_owned),
        }))
    }

    /// Where the property of an expression is declared that a path leads to, and its name there.
    fn property(
        &self,
        object: &Expression<'_>,
        path: &[&str],
        scope: ScopeId,
    ) -> Option<(Node, Node)> {
        let (name, rest) = path.split_first()?;
        match object {
            Expression::Identifier(id) => self.property_of(&id.name, path, scope),
            Expression::StaticMemberExpression(member) => {
                let path = [&[member.property.name.as_str()], path].concat();
                self.property(&member.object, &path, scope)
            }
            Expression::ParenthesizedExpression(inner) => {
                self.property(&inner.expression, path, scope)
            }
            Expression::TSAsExpression(inner) => self.property(&inner.expression, path, scope),
            Expression::TSSatisfiesExpression(inner) => {
                self.property(&inner.expression, path, scope)
            }
            Expression::ObjectExpression(object) => {
                let mut properties =
                    object.properties.iter().filter_map(|property| match property {
                        ObjectPropertyKind::ObjectProperty(property) => Some(property),
                        _ => None,
                    });
                let property = properties
                    .rfind(|it| it.key.static_name().is_some_and(|known| known == *name))?;
                if rest.is_empty() {
                    return Some((self.node(property.span), self.node(property.key.span())));
                }
                self.property(&property.value, rest, scope)
            }
            _ => None,
        }
    }

    /// The same for what a name of the file is.
    fn property_of(&self, object: &str, path: &[&str], scope: ScopeId) -> Option<(Node, Node)> {
        let (name, rest) = path.split_first()?;
        if self.explainer.is_too_deep() {
            return None;
        }
        let depth = &self.explainer.depth;
        depth.set(depth.get() + 1);
        let found = match self.names.value(scope, object) {
            Meaning::Bound(scope, Bound::Variable { declarator, .. }) => {
                declarator.init.as_ref().and_then(|value| self.property(value, path, scope))
            }
            Meaning::Bound(scope, Bound::Expression(value)) => self.property(value, path, scope),
            Meaning::Bound(scope, Bound::UnnamedClass(class)) => {
                self.property_of_class(class, path, scope)
            }
            Meaning::Bound(_, Bound::Class(index)) => {
                let node = self.names.classes.get(index as usize);
                node.and_then(|node| self.property_of_class(node.class, path, node.scope))
            }
            Meaning::Bound(_, Bound::Enum(declaration)) => {
                let mut members = declaration.body.members.iter();
                let member = members.find(|member| enum_member_name(&member.id) == Some(*name));
                member.map(|member| (self.node(member.span), self.node(member.id.span())))
            }
            Meaning::Bound(scope, Bound::Namespace(_)) => {
                let blocks = self.names.namespace_blocks(scope, object);
                let found = self.names.member_of_namespace(name, &blocks);
                found.and_then(|(scope, name)| self.property_of(name, rest, scope))
            }
            Meaning::Bound(scope, Bound::Alias(import)) => match self.names.alias(import, scope) {
                Some(AliasTarget::Name(scope, name)) => self.property_of(name, path, scope),
                Some(AliasTarget::Symbol(SymbolRef { root, path: names })) => {
                    let names = names.iter().map(Name::as_str);
                    let path = names.chain(path.iter().copied()).collect::<Vec<_>>();
                    self.property_of_symbol(&root, &path)
                }
                None => None,
            },
            Meaning::Import(import) => self.property_of_symbol(&Root::Import(import), path),
            Meaning::Unknown => self.property_of_symbol(&unknown_qualifier(object), path),
            _ => None,
        };
        depth.set(depth.get() - 1);
        found
    }

    fn property_of_class(
        &self,
        class: &Class<'_>,
        path: &[&str],
        scope: ScopeId,
    ) -> Option<(Node, Node)> {
        let (name, rest) = path.split_first()?;
        let mut elements = class.body.body.iter().filter(|it| it.r#static());
        let element = elements.find(|element| {
            let key = element.property_key().and_then(PropertyKey::static_name);
            key.is_some_and(|key| key == *name)
        })?;
        if rest.is_empty() {
            let key = element.property_key()?;
            return Some((self.node(element.span()), self.node(key.span())));
        }
        match static_members(class).into_iter().find(|(known, _)| known == name)? {
            (_, StaticNode::Value(value)) => self.property(value, rest, scope),
            _ => None,
        }
    }

    /// The same for a name that another file decides.
    fn property_of_symbol(&self, root: &Root, path: &[&str]) -> Option<(Node, Node)> {
        let project = self.explainer.project;
        // What is in a namespace is also only found by the name of that.
        for (index, _) in path.iter().enumerate() {
            let (modules, rest) = path.split_at(index);
            let modules = modules.iter().map(|&name| Name::from(name)).collect();
            let symbol = SymbolRef { root: root.clone(), path: modules };
            let (found, _) = project.resolve_with(self.file, &symbol, &mut |_| {})?;
            return match found.kind {
                SymbolKind::Module => continue,
                SymbolKind::Declaration(Declaration { name, .. }) => {
                    let find = |frame: &Frame<'_, '_, '_, '_>| {
                        frame.property_of(name, rest, ScopeId::FILE)
                    };
                    self.explainer.in_file(found.file, find)?
                }
                SymbolKind::Class(ClassId { file, index }) => {
                    let find = |frame: &Frame<'_, '_, '_, '_>| {
                        let node = frame.names.classes.get(index as usize)?;
                        frame.property_of_class(node.class, rest, node.scope)
                    };
                    self.explainer.in_file(file, find)?
                }
                SymbolKind::Member(..) | SymbolKind::Global(_) => None,
            };
        }
        None
    }

    fn class(&self, class: ClassId, owner: Option<&str>) -> Explained {
        let record = self.explainer.project.incomplete_class(class);
        let file = self.explainer.project.text_file(class.file);
        Explained::Reference(Reference {
            name: Some(record.name.to_string()),
            node: Node { file, range: record.place.0.class },
            identifier: Node { file, range: record.place.0.name },
            target: Target::Class(class),
            named_by: Vec::new(),
            owner: owner.map(str::to_owned),
        })
    }

    /// Something that the file declares at its top level, for another file.
    fn top_level(&self, declaration: &Declaration, owner: Option<&str>) -> Option<Explained> {
        let Declaration { name, kind } = declaration;
        let program = self.names.file.program;
        let context = Context { scope: ScopeId::FILE, parameters: None, owner };
        let declarations = &self.explainer.project.record(self.file)?.declarations;
        let path = path_to(declarations, declaration).unwrap_or_else(|| vec![name]);
        if path.len() > 1 {
            // A namespace that is merged with a class.
            let path = path.iter().map(|name| name.trim_end_matches('.')).collect::<Vec<_>>();
            let (scope, name) = self.names.member(&path)?;
            return self.known(name, program.span, &Context { scope, ..context });
        }
        let name = name.as_str();
        Some(match self.names.value(ScopeId::FILE, name) {
            Meaning::Bound(_, Bound::Expression(expression))
                if let Some((object, name)) = entity_name(expression) =>
            {
                return self.exported_entity(object, name, &context);
            }
            Meaning::Bound(scope, Bound::Alias(import)) => {
                return self.alias(import, program.span, &Context { scope, ..context });
            }
            Meaning::Bound(scope, bound)
                if !matches!(kind, DeclarationKind::Type)
                    || matches!(bound, Bound::UnnamedClass(_)) =>
            {
                self.bound(name, bound, program.span, &Context { scope, ..context })
            }
            _ if name == "export="
                && let Some(assignment) = program.body.iter().find_map(assigned_exports) =>
            {
                let node = self.node(assignment.span);
                Explained::Reference(Reference {
                    name: None,
                    node,
                    identifier: node,
                    target: Target::Node,
                    named_by: Vec::new(),
                    owner: owner.map(str::to_owned),
                })
            }
            _ => {
                let span = type_declaration(self.names.body, &[name]).unwrap_or(program.span);
                self.reference(name, span, span, &context)
            }
        })
    }

    /// The value of a declaration in the scope of the context. `span` is what leads to it.
    fn bound(&self, name: &str, bound: Bound<'_>, span: Span, context: &Context<'_>) -> Explained {
        match bound {
            Bound::Variable { declarator, is_declared } => {
                self.variable(name, declarator, is_declared, context)
            }
            Bound::Class(index) => self.class(ClassId { file: self.file, index }, context.owner),
            Bound::Enum(declaration) => {
                let of = declaration.id.name.as_str();
                let members = &declaration.body.members;
                // In a member the name of another one is a reference to its declaration.
                let parameters = members.iter().filter_map(|member| {
                    let name = enum_member_name(&member.id)?;
                    let value = self.dynamic(member.span, Reason::Unknown);
                    Some((name.to_owned(), value))
                });
                let parameters = parameters.collect::<FxHashMap<_, _>>();
                let context = &Context { parameters: Some(&parameters), ..context.clone() };
                let mut entries = Vec::new();
                for (index, member) in members.iter().enumerate() {
                    let Some(name) = enum_member_name(&member.id) else { continue };
                    #[expect(clippy::cast_precision_loss, reason = "no enum has that many members")]
                    let value = match &member.initializer {
                        Some(value) => self.explainer.enter(|| self.visit(value, context)),
                        None if self.is_since(AngularVersion::numbers_enum_members) => {
                            Explained::Number(index as f64)
                        }
                        None => Explained::Undefined,
                    };
                    let member = Explained::EnumMember {
                        of: of.to_owned(),
                        name: name.to_owned(),
                        place: self.node(member.id.span()),
                        value: Box::new(value),
                    };
                    set(&mut entries, name.to_owned(), member);
                }
                Explained::Object(entries)
            }
            Bound::Function { first, .. } => {
                let node = self.statement(context.scope, first.span);
                let identifier = first.id.as_ref().map_or(node, |id| id.span);
                let value = self.reference(name, node, identifier, context);
                let value =
                    with_target(value, Target::Function(self.file, context.scope, name.to_owned()));
                if first.id.is_some() { value } else { unnamed(value) }
            }
            Bound::Namespace(declaration) => {
                let node = self.statement(context.scope, declaration.span);
                let value = self.reference(name, node, declaration.id.span, context);
                with_target(value, Target::Node)
            }
            Bound::Alias(import) => self
                .alias(import, span, context)
                .unwrap_or_else(|| self.dynamic(span, Reason::UnknownIdentifier)),
            Bound::Expression(expression) => self.visit(expression, context),
            Bound::UnnamedClass(class) => {
                let node = self.statement(context.scope, class.span);
                let decorator = class.decorators.first().map_or(node, |decorator| decorator.span);
                let node = Span::new(node.start.min(decorator.start), node.end);
                unnamed(self.reference(name, node, node, context))
            }
        }
    }

    /// A declaration with the `export` before it.
    fn statement(&self, scope: ScopeId, declaration: Span) -> Span {
        let statements = self.names.statements(scope);
        let statement = statements.iter().find(|statement| {
            let is_export = matches!(
                statement,
                Statement::ExportDeclaration(_) | Statement::ExportDefaultDeclaration(_)
            );
            is_export && statement.span().contains_inclusive(declaration)
        });
        statement.map_or(declaration, GetSpan::span)
    }

    /// `visitVariableDeclaration`, `visitBindingElement`
    fn variable(
        &self,
        name: &str,
        declarator: &VariableDeclarator<'_>,
        is_declared: bool,
        context: &Context<'_>,
    ) -> Explained {
        let node = self.node(declarator.span);
        let path = &self.explainer.path;
        if path.borrow().contains(&node) {
            return self.never_ends(declarator.span);
        }
        path.borrow_mut().push(node);
        let context = &Context { parameters: None, ..context.clone() };
        let value = match (&declarator.id, &declarator.init) {
            (BindingPattern::BindingIdentifier(_), Some(value)) => self.visit(value, context),
            (BindingPattern::BindingIdentifier(id), None) if is_declared => {
                let ty = declarator.type_annotation.as_ref().map(|ty| &ty.type_annotation);
                let value = ty.map(|ty| self.deeper(ty.span(), || self.visit_type(ty, context)));
                match value {
                    None | Some(Explained::Dynamic(_)) => {
                        self.reference(name, declarator.span, id.span, context)
                    }
                    Some(value) => value,
                }
            }
            (BindingPattern::BindingIdentifier(_), None) => Explained::Undefined,
            (pattern, Some(value)) => {
                let value = self.visit(value, context);
                self.destructured(pattern, name, value)
            }
            (pattern, None) => self.unbound(pattern, name),
        };
        path.borrow_mut().pop();
        value
    }

    /// The part of a value that a pattern binds to a name.
    fn destructured(
        &self,
        pattern: &BindingPattern<'_>,
        name: &str,
        mut value: Explained,
    ) -> Explained {
        for element in path_to_binding(pattern, name) {
            value = match element.key {
                Some(ElementKey::Name(key)) => self.access(element.span, value, key),
                Some(ElementKey::Index(index)) => self.at(element.span, value, index),
                None => self.unknown(element.span),
            };
            // Unlike elsewhere, it is not the element that has no value then.
            if matches!(value, Explained::Dynamic(_)) {
                break;
            }
        }
        value
    }

    /// `accessHelper` with a name
    fn access(&self, span: Span, object: Explained, name: &str) -> Explained {
        #[expect(clippy::cast_precision_loss, reason = "no array is that long")]
        match object {
            Explained::Object(entries) => {
                let entry = entries.into_iter().find(|(known, _)| known == name);
                entry.map_or(Explained::Undefined, |(_, value)| value)
            }
            Explained::Module(file, owner) => self.export(file, name, owner.as_deref()),
            Explained::Array(values) => match name {
                "length" => Explained::Number(values.len() as f64),
                "slice" => Explained::Method(Box::new(Explained::Array(values)), "slice"),
                "concat" => Explained::Method(Box::new(Explained::Array(values)), "concat"),
                _ => self.dynamic(span, Reason::Invalid),
            },
            Explained::String(text) if name == "concat" => {
                Explained::Method(Box::new(Explained::String(text)), "concat")
            }
            Explained::Reference(reference) => match reference.target {
                Target::Class(class) => self.static_member(class, name, reference.owner.as_deref()),
                Target::Function(..) | Target::Other => {
                    let external = Dynamic {
                        node: reference.node,
                        container: reference.node.range,
                        reason: Reason::External(reference.name),
                    };
                    self.input(span, Explained::Dynamic(Rc::new(external)))
                }
                Target::Method(..) | Target::Node => self.unknown(span),
            },
            value @ Explained::Dynamic(_) => self.input(span, value),
            Explained::ModuleWithProviders(..) => self.dynamic(span, Reason::Synthetic),
            _ => self.unknown(span),
        }
    }

    /// `ResolvedModule.getExport`
    fn export(&self, file: FileId, name: &str, owner: Option<&str>) -> Explained {
        let project = self.explainer.project;
        let value = project.export(file, name).and_then(|found| self.symbol(found, owner));
        value.unwrap_or(Explained::Undefined)
    }

    /// A static member of a class.
    fn static_member(&self, class: ClassId, name: &str, owner: Option<&str>) -> Explained {
        let member = self.explainer.in_file(class.file, |frame| {
            let node = frame.names.classes.get(class.index as usize)?;
            let members = static_members(node.class);
            let (_, member) = members.into_iter().find(|(known, _)| *known == name)?;
            let context = Context { scope: node.scope, parameters: None, owner };
            if let StaticNode::Value(value) = member {
                return Some(self.explainer.enter(|| frame.visit(value, &context)));
            }
            let element = node.class.body.body.iter().find(|element| {
                let key = element.property_key();
                element.r#static()
                    && key.and_then(PropertyKey::static_name).is_some_and(|key| key == name)
            })?;
            let identifier = element.property_key().map_or(element.span(), GetSpan::span);
            let value = frame.reference(name, element.span(), identifier, &context);
            let target = match member {
                StaticNode::Method(..) => Target::Method(class, name.to_owned()),
                _ => Target::Node,
            };
            Some(with_target(value, target))
        });
        member.flatten().unwrap_or(Explained::Undefined)
    }

    /// `visitElementAccessExpression`
    fn element(
        &self,
        span: Span,
        object: Explained,
        key: &Expression<'_>,
        context: &Context<'_>,
    ) -> Explained {
        if matches!(object, Explained::Dynamic(_)) {
            return self.input(span, object);
        }
        #[expect(
            clippy::cast_possible_truncation,
            clippy::cast_sign_loss,
            reason = "it is a small integer"
        )]
        match self.visit(key, context) {
            Explained::String(name) => self.access(span, object, &name),
            Explained::Number(index) => match object {
                Explained::Array(_) if index.fract() != 0.0 => self.dynamic(span, Reason::Invalid),
                Explained::Array(_) if !(0.0..1e9).contains(&index) => Explained::Undefined,
                Explained::Array(_) => self.at(span, object, index as usize),
                object => self.access(span, object, &number_to_string(index)),
            },
            value @ Explained::Dynamic(_) => self.input(span, value),
            _ => self.dynamic(span, Reason::Invalid),
        }
    }

    /// `accessHelper` with a number
    fn at(&self, span: Span, object: Explained, index: usize) -> Explained {
        match object {
            Explained::Array(values) => {
                values.into_iter().nth(index).unwrap_or(Explained::Undefined)
            }
            object => self.access(span, object, &index.to_string()),
        }
    }

    /// `visitCallExpression`
    fn call(&self, call: &CallExpression<'_>, context: &Context<'_>) -> Explained {
        let callee = call.callee.span();
        let function = match self.visit(&call.callee, context) {
            value @ Explained::Dynamic(_) => return self.input(call.span, value),
            Explained::Method(object, method) => {
                return self.known_function(call, *object, method, context);
            }
            Explained::Reference(function) => function,
            _ => return self.dynamic(callee, Reason::Invalid),
        };
        let has_function = |file: FileId, scope: ScopeId, name: &str| {
            let evaluate = |frame: &Frame<'_, '_, '_, '_>| match frame.names.value(scope, name) {
                Meaning::Bound(scope, Bound::Function { first, .. }) => {
                    Some(self.called(call, &function, frame, first, scope, context))
                }
                _ => None,
            };
            if file == self.file {
                evaluate(self)
            } else {
                self.explainer.in_file(file, evaluate)?
            }
        };
        let value = match &function.target {
            Target::Function(file, scope, name) => has_function(*file, *scope, name),
            Target::Method(class, name) => {
                let evaluate = |frame: &Frame<'_, '_, '_, '_>| {
                    let node = frame.names.classes.get(class.index as usize)?;
                    let members = static_members(node.class);
                    members.into_iter().find_map(|(known, member)| match member {
                        StaticNode::Method(method, _) if known == name => {
                            Some(self.called(call, &function, frame, method, node.scope, context))
                        }
                        _ => None,
                    })
                };
                if class.file == self.file {
                    evaluate(self)
                } else {
                    self.explainer.in_file(class.file, evaluate).flatten()
                }
            }
            Target::Class(_) | Target::Other | Target::Node => None,
        };
        value.unwrap_or_else(|| self.dynamic(callee, Reason::Invalid))
    }

    /// What a function returns that is declared in the file of `frame`.
    fn called(
        &self,
        call: &CallExpression<'_>,
        reference: &Reference,
        frame: &Frame<'_, '_, '_, '_>,
        function: &Function<'_>,
        scope: ScopeId,
        context: &Context<'_>,
    ) -> Explained {
        let resolver = self.explainer.resolver;
        let resolve = |unresolvable: Explained| {
            let owner = reference.owner.as_deref();
            let owner =
                if function.body.is_none() { owner.or(context.owner) } else { context.owner };
            let foreign = Context { scope, parameters: None, owner };
            if resolver == Resolver::ModuleWithProviders
                && let Some(ng_module) = frame.module_with_providers(reference, function, &foreign)
            {
                return Explained::ModuleWithProviders(Box::new(ng_module), self.node(call.span));
            }
            let is_forward_ref = reference.owner.as_deref() == Some(CORE)
                && reference.name.as_deref() == Some("forwardRef");
            let expanded = match call.arguments.as_slice() {
                [argument] if is_forward_ref => argument.as_expression(),
                _ => None,
            };
            let expanded = expanded.and_then(expand_forward_ref);
            expanded.map_or(unresolvable, |expression| self.visit(expression, context))
        };
        let body = function.body.as_deref();
        if body.is_none() {
            if resolver == Resolver::None {
                return self.unknown(call.span);
            }
            let external = Reason::External(reference.name.clone());
            let external = self.dynamic(call.callee.span(), external);
            return resolve(self.input(call.span, external));
        }
        let complex = || self.dynamic(call.span, Reason::ComplexFunction(reference.node));
        let value = match body.and_then(returned) {
            None => complex(),
            Some(returned) => {
                let parameters = self.parameters(call, frame, function, scope, context);
                let context =
                    Context { scope, parameters: Some(&parameters), owner: context.owner };
                let argument = returned.argument.as_ref();
                argument.map_or(Explained::Undefined, |value| {
                    self.explainer.enter(|| frame.visit(value, &context))
                })
            }
        };
        match value {
            Explained::Dynamic(_) if resolver != Resolver::None => resolve(complex()),
            value => value,
        }
    }

    /// The parameters of a function in the file of `frame` with the arguments of a call.
    fn parameters(
        &self,
        call: &CallExpression<'_>,
        frame: &Frame<'_, '_, '_, '_>,
        function: &Function<'_>,
        scope: ScopeId,
        context: &Context<'_>,
    ) -> FxHashMap<String, Explained> {
        // TypeScript has `this` as the first parameter, and upstream gives it an argument.
        let first = usize::from(function.this_param.is_some());
        let mut arguments = self.arguments(call, context);
        arguments.drain(..first.min(arguments.len()));
        let mut parameters = FxHashMap::default();
        for (index, parameter) in function.params.items.iter().enumerate() {
            let value = match (arguments.get(index), &parameter.initializer) {
                (None | Some(Explained::Undefined), Some(default)) => {
                    let context =
                        Context { scope, parameters: Some(&parameters), owner: context.owner };
                    frame.visit(default, &context)
                }
                (value, _) => value.cloned().unwrap_or(Explained::Undefined),
            };
            match &parameter.pattern {
                BindingPattern::BindingIdentifier(id) => {
                    parameters.insert(id.name.to_string(), value);
                }
                pattern => frame.add_unbound(pattern, &mut parameters),
            }
        }
        match function.params.rest.as_ref().map(|rest| &rest.rest.argument) {
            Some(BindingPattern::BindingIdentifier(id)) => {
                let start = function.params.items.len().min(arguments.len());
                let rest = Explained::Array(arguments[start..].to_vec());
                parameters.insert(id.name.to_string(), rest);
            }
            Some(pattern) => frame.add_unbound(pattern, &mut parameters),
            None => {}
        }
        parameters
    }

    /// Upstream knows none of the names in the pattern of a parameter.
    fn add_unbound(
        &self,
        pattern: &BindingPattern<'_>,
        parameters: &mut FxHashMap<String, Explained>,
    ) {
        add_names(pattern, &mut |name| {
            parameters.insert(name.to_owned(), self.unbound(pattern, name));
        });
    }

    /// A name in a pattern that has no value.
    fn unbound(&self, pattern: &BindingPattern<'_>, name: &str) -> Explained {
        let element = path_to_binding(pattern, name).pop();
        self.unknown(element.map_or(pattern.span(), |element| element.span))
    }

    /// `evaluateFunctionArguments`
    fn arguments(&self, call: &CallExpression<'_>, context: &Context<'_>) -> Vec<Explained> {
        let mut values = Vec::with_capacity(call.arguments.len());
        for argument in &call.arguments {
            match argument {
                Argument::SpreadElement(spread) => {
                    let value = self.visit(&spread.argument, context);
                    values.extend(self.spread(spread.span, value));
                }
                argument => {
                    let argument = argument.as_expression();
                    values.extend(argument.map(|argument| self.visit(argument, context)));
                }
            }
        }
        values
    }

    /// `KnownFn.evaluate`
    fn known_function(
        &self,
        call: &CallExpression<'_>,
        object: Explained,
        method: &str,
        context: &Context<'_>,
    ) -> Explained {
        let arguments = self.arguments(call, context);
        match object {
            Explained::Array(values) if method == "slice" => {
                if arguments.is_empty() {
                    Explained::Array(values)
                } else {
                    self.unknown(call.span)
                }
            }
            Explained::Array(mut values) => {
                for argument in arguments {
                    match argument {
                        Explained::Array(more) => values.extend(more),
                        argument => values.push(self.input(call.span, argument)),
                    }
                }
                Explained::Array(values)
            }
            Explained::String(mut text) => {
                for argument in arguments {
                    match literal(argument, || Explained::Undefined) {
                        Ok(argument) => text.push_str(&argument.to_js_string()),
                        Err(_) => return self.unknown(call.span),
                    }
                }
                Explained::String(text)
            }
            _ => self.unknown(call.span),
        }
    }

    /// The NgModule of a function of the file with the type `ModuleWithProviders<T>`
    /// (`createModuleWithProvidersResolver`).
    fn module_with_providers(
        &self,
        reference: &Reference,
        function: &Function<'_>,
        context: &Context<'_>,
    ) -> Option<Explained> {
        let ty = &function.return_type.as_ref()?.type_annotation;
        let named = |name: &TSTypeName<'_>| {
            if is_type_parameter(function, name) { None } else { self.entity(name, context) }
        };
        let ng_module = match ty {
            TSType::TSTypeReference(typed) => {
                let name = &typed.type_name;
                if !self.names.is_core_type(context.scope, name, "ModuleWithProviders") {
                    return None;
                }
                let arguments = typed.type_arguments.as_ref().map(|arguments| &arguments.params);
                let Some([ng_module]) = arguments.map(|arguments| arguments.as_slice()) else {
                    self.throw_missing_generic(reference, ty);
                    return None;
                };
                let TSType::TSTypeReference(ng_module) = ng_module else { return None };
                named(&ng_module.type_name)?
            }
            TSType::TSIntersectionType(intersection) => {
                let literals = intersection.types.iter().filter_map(|ty| match ty {
                    TSType::TSTypeLiteral(literal) => Some(&literal.members),
                    _ => None,
                });
                literals.flatten().find_map(|member| {
                    let TSSignature::TSPropertySignature(property) = member else { return None };
                    let PropertyKey::StaticIdentifier(name) = &property.key else { return None };
                    if name.name != "ngModule" {
                        return None;
                    }
                    match &property.type_annotation.as_ref()?.type_annotation {
                        TSType::TSTypeQuery(query) => {
                            self.entity(query.expr_name.as_ts_type_name()?, context)
                        }
                        TSType::TSTypeReference(reference) => named(&reference.type_name),
                        _ => None,
                    }
                })?
            }
            _ => return None,
        };
        let is_class =
            matches!(&ng_module, Explained::Reference(Reference { target: Target::Class(_), .. }));
        is_class.then_some(ng_module)
    }

    fn throw_missing_generic(&self, reference: &Reference, ty: &TSType<'_>) {
        let class = match &reference.target {
            Target::Method(class, _) => Some(&self.explainer.project.incomplete_class(*class).name),
            _ => None,
        };
        let class = class.map(|class| format!("{class}.")).unwrap_or_default();
        let name = reference.name.as_deref().unwrap_or("anonymous");
        let message = format!(
            "{class}{name} returns a ModuleWithProviders type without a generic type argument. \
             Please add a generic type argument to the ModuleWithProviders type. If this \
             occurrence is in library code you don't control, please contact the library authors."
        );
        let node = self.node(ty.span());
        self.explainer
            .error
            .borrow_mut()
            .get_or_insert_with(|| node.error(MODULE_WITH_PROVIDERS_MISSING_GENERIC, message));
    }

    /// The value of a name in a type (`entityNameToValue`).
    fn entity(&self, name: &TSTypeName<'_>, context: &Context<'_>) -> Option<Explained> {
        match name {
            TSTypeName::IdentifierReference(id) => {
                Some(self.identifier(&id.name, id.span, context))
            }
            TSTypeName::QualifiedName(entity) => {
                let target = self.names.qualified(entity, context.scope);
                let value =
                    target.and_then(|target| self.alias_target(target, entity.span, context));
                if value.is_some() {
                    return value;
                }
                let object = self.entity(&entity.left, context)?;
                Some(self.access(entity.span, object, entity.right.name.as_str()))
            }
            TSTypeName::ThisExpression(_) => None,
        }
    }

    fn is_since(&self, change: fn(&AngularVersion) -> bool) -> bool {
        let version = self.explainer.project.options().angular_version;
        version.is_none_or(|version| change(&version))
    }

    /// `visitType`, as far as it is of any use for an error.
    fn visit_type(&self, ty: &TSType<'_>, context: &Context<'_>) -> Explained {
        let dynamic = || self.dynamic(ty.span(), Reason::Type);
        let reads_intersections = || self.is_since(AngularVersion::reads_intersection_types);
        match ty {
            TSType::TSNullKeyword(_) => Explained::Null,
            TSType::TSLiteralType(literal) => match &literal.literal {
                TSLiteral::BooleanLiteral(literal) => Explained::Boolean(literal.value),
                TSLiteral::NumericLiteral(literal) => Explained::Number(literal.value),
                TSLiteral::StringLiteral(literal) => match literal.value.as_str() {
                    Some(text) => Explained::String(text.to_owned()),
                    None => dynamic(),
                },
                TSLiteral::UnaryExpression(unary) => self.unary(ty.span(), unary, context),
                TSLiteral::TemplateLiteral(template) => self.template(ty.span(), template, context),
                TSLiteral::BigIntLiteral(_) => dynamic(),
            },
            TSType::TSTupleType(tuple) => {
                let elements = tuple.element_types.iter().map(|element| {
                    let ty = element.as_ts_type();
                    ty.map_or_else(dynamic, |ty| self.visit_type(ty, context))
                });
                Explained::Array(elements.collect())
            }
            TSType::TSNamedTupleMember(member) => {
                let ty = member.element_type.as_ts_type();
                ty.map_or_else(dynamic, |ty| self.visit_type(ty, context))
            }
            TSType::TSTypeOperatorType(operator)
                if operator.operator == TSTypeOperatorOperator::Readonly =>
            {
                self.visit_type(&operator.type_annotation, context)
            }
            TSType::TSParenthesizedType(inner) if reads_intersections() => {
                self.visit_type(&inner.type_annotation, context)
            }
            TSType::TSIntersectionType(intersection) if reads_intersections() => {
                let values = intersection.types.iter().map(|ty| self.visit_type(ty, context));
                let mut values = values.filter(|value| !matches!(value, Explained::Dynamic(_)));
                values.next().unwrap_or_else(dynamic)
            }
            TSType::TSTypeQuery(query)
                if matches!(&query.expr_name, TSTypeQueryExprName::QualifiedName(_))
                    && !self.is_since(AngularVersion::reads_qualified_type_queries) =>
            {
                self.unknown(ty.span())
            }
            TSType::TSTypeQuery(query) => {
                let name = query.expr_name.as_ts_type_name();
                match name.and_then(|name| self.entity(name, context)) {
                    // It is the declaration of the member, which has no value.
                    Some(Explained::EnumMember { name, place, .. }) => {
                        Explained::Reference(Reference {
                            name: Some(name),
                            node: place,
                            identifier: place,
                            target: Target::Node,
                            named_by: Vec::new(),
                            owner: None,
                        })
                    }
                    value => value.unwrap_or_else(dynamic),
                }
            }
            TSType::TSTypeReference(reference)
                if self.is_since(AngularVersion::reads_type_references) =>
            {
                match self.entity(&reference.type_name, context) {
                    Some(Explained::Reference(class))
                        if matches!(class.target, Target::Class(_)) =>
                    {
                        Explained::Reference(class)
                    }
                    _ => dynamic(),
                }
            }
            _ => dynamic(),
        }
    }
}

impl Explained {
    /// `describeResolvedType`. Of the values in it `depth` levels are described.
    fn describe(&self, depth: u32) -> String {
        match self {
            Self::Null => "null".to_owned(),
            Self::Undefined => "undefined".to_owned(),
            Self::Boolean(_) => "boolean".to_owned(),
            Self::Number(_) => "number".to_owned(),
            Self::String(_) => "string".to_owned(),
            Self::Array(_) if depth == 0 => "Array".to_owned(),
            Self::Array(values) => {
                let values = values.iter().map(|value| value.describe(depth - 1));
                format!("[{}]", values.collect::<Vec<_>>().join(", "))
            }
            Self::Object(_) if depth == 0 => "object".to_owned(),
            Self::Object(entries) if entries.is_empty() => "{}".to_owned(),
            Self::Object(entries) => {
                let entries = entries.iter().map(|(name, value)| {
                    let is_plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
                    let value = value.describe(depth - 1);
                    if !name.is_empty() && name.chars().all(is_plain) {
                        format!("{name}: {value}")
                    } else {
                        format!("'{}': {value}", name.replace('\'', "\\'"))
                    }
                });
                format!("{{ {} }}", entries.collect::<Vec<_>>().join("; "))
            }
            Self::Module(..) => "(module)".to_owned(),
            Self::EnumMember { of, .. } => of.clone(),
            Self::Reference(reference) => {
                reference.name.clone().unwrap_or_else(|| "(anonymous)".to_owned())
            }
            Self::ModuleWithProviders(..) => "unknown".to_owned(),
            Self::Method(..) => "Function".to_owned(),
            Self::Dynamic(_) => "(not statically analyzable)".to_owned(),
        }
    }

    /// `createValueHasWrongTypeError`: the error at a node that this is not what it has to be.
    pub fn wrong_type(&self, node: Node, message: &str) -> Diagnostic {
        let mut related = Vec::new();
        let reason = match self {
            Self::Dynamic(value) => {
                related = value.trace(node);
                "Value could not be determined statically.".to_owned()
            }
            Self::Reference(reference) => {
                related.push(reference.identifier.related("Reference is declared here."));
                let name = reference.name.as_ref();
                let name = name
                    .map_or_else(|| "an anonymous declaration".to_owned(), |it| format!("'{it}'"));
                format!("Value is a reference to {name}.")
            }
            value => format!("Value is of type '{}'.", value.describe(1)),
        };
        let message = format!("{message}\n  {reason}");
        Diagnostic { related, ..node.error(VALUE_HAS_WRONG_TYPE, message) }
    }
}

impl Reference {
    /// Where to report something about it in an expression (`getOriginForDiagnostics`).
    pub fn origin(&self, expression: Node) -> Node {
        let mut named_by = self.named_by.iter();
        named_by.find(|node| expression.contains(**node)).copied().unwrap_or(expression)
    }
}

impl Dynamic {
    /// Why it cannot be evaluated, for an error at a node (`traceDynamicValue`).
    pub fn trace(&self, node: Node) -> Vec<RelatedInformation> {
        let mut path = Vec::new();
        let mut value = self;
        while let Reason::Input(input) = &value.reason {
            path.push(value);
            value = input;
        }
        let mut trace = value.explain();
        // Of each container only the innermost expression is worth a mention.
        let mut container = None;
        for value in path.into_iter().rev() {
            let around = (value.node.file, value.container);
            if value.node != node && container != Some(around) {
                container = Some(around);
                let message = "Unable to evaluate this expression statically.";
                trace.insert(0, value.node.related(message));
            }
        }
        trace
    }

    fn explain(&self) -> Vec<RelatedInformation> {
        let message = match &self.reason {
            Reason::Input(_) => return Vec::new(),
            Reason::String => "A string value could not be determined statically.",
            Reason::External(name) => {
                let name = name.as_ref();
                let name = name
                    .map_or_else(|| "an anonymous declaration".to_owned(), |it| format!("'{it}'"));
                let message = format!(
                    "A value for {name} cannot be determined statically, as it is an external \
                     declaration."
                );
                return vec![self.node.related(&message)];
            }
            Reason::ComplexFunction(function) => {
                let message = "Unable to evaluate function call of complex function. A function \
                    must have exactly one return statement.";
                let declared = function.related("Function is declared here.");
                return vec![self.node.related(message), declared];
            }
            Reason::Unsupported => "This syntax is not supported.",
            Reason::UnknownIdentifier => "Unknown reference.",
            Reason::Invalid => "Unable to evaluate an invalid expression.",
            Reason::Type => "Dynamic type.",
            Reason::Synthetic => "Unable to evaluate this expression further.",
            Reason::Unknown => "Unable to evaluate statically.",
        };
        vec![self.node.related(message)]
    }
}

impl Node {
    fn related(self, message: &str) -> RelatedInformation {
        RelatedInformation { file: self.file, range: self.range, message: message.to_owned() }
    }

    pub fn error(self, code: u32, message: String) -> Diagnostic {
        Diagnostic {
            code,
            is_warning: false,
            file: self.file,
            range: self.range,
            message,
            related: Vec::new(),
        }
    }
}

/// The names of the namespaces that a declaration is in, and its own.
fn path_to<'r>(declarations: &'r [Declaration], searched: &Declaration) -> Option<Vec<&'r str>> {
    declarations.iter().find_map(|declaration| {
        let name = declaration.name.as_str();
        if std::ptr::eq(declaration, searched) {
            return Some(vec![name]);
        }
        let DeclarationKind::Namespace(members) = &declaration.kind else { return None };
        let mut path = path_to(members, searched)?;
        path.insert(0, name);
        Some(path)
    })
}

/// Sets an entry of a `Map`.
fn set(entries: &mut Vec<(String, Explained)>, name: String, value: Explained) {
    match entries.iter_mut().find(|(known, _)| *known == name) {
        Some((_, known)) => *known = value,
        None => entries.push((name, value)),
    }
}

fn unnamed(value: Explained) -> Explained {
    match value {
        Explained::Reference(reference) => {
            Explained::Reference(Reference { name: None, ..reference })
        }
        value => value,
    }
}

fn with_target(value: Explained, target: Target) -> Explained {
    match value {
        Explained::Reference(reference) => Explained::Reference(Reference { target, ..reference }),
        value => value,
    }
}

impl Evaluated for Explained {
    fn operand(&self) -> Operand<'_, Self> {
        match self {
            Self::Null => Operand::Null,
            Self::Undefined => Operand::Undefined,
            Self::Boolean(value) => Operand::Boolean(*value),
            Self::Number(value) => Operand::Number(*value),
            Self::String(value) => Operand::String(value),
            Self::Array(values) => Operand::List(values),
            Self::EnumMember { value, .. } => Operand::EnumMember(value),
            Self::Object(_)
            | Self::Module(..)
            | Self::Method(..)
            | Self::Reference(_)
            | Self::ModuleWithProviders(..) => Operand::Object,
            Self::Dynamic(_) => Operand::Dynamic,
        }
    }
}

/// The value of an operand (`literal`). One that is no primitive is what `reject` gives.
fn literal(
    value: Explained,
    reject: impl FnOnce() -> Explained,
) -> Result<Primitive, Box<Explained>> {
    match (operators::literal(&value), value) {
        (Outcome::Known(literal), _) => Ok(literal),
        (_, value @ Explained::Dynamic(_)) => Err(Box::new(value)),
        (_, Explained::EnumMember { value, .. }) if matches!(*value, Explained::Dynamic(_)) => {
            Err(value)
        }
        _ => Err(Box::new(reject())),
    }
}

fn from_primitive(value: Primitive) -> Explained {
    match value {
        Primitive::Null => Explained::Null,
        Primitive::Undefined => Explained::Undefined,
        Primitive::Bool(value) => Explained::Boolean(value),
        Primitive::Number(value) => Explained::Number(value),
        Primitive::String(value) => Explained::String(value),
    }
}
