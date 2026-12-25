//! The values of decorators, with what other files decide left open.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`, `src/ngtsc/partial_evaluator/src/interpreter.ts`
//! and `annotations/ng_module/src/module_with_providers.ts`. The operators are those of
//! `oxc_angular_compiler`.
//!
//! Upstream evaluates through the whole program. Here an import stays a reference, and so does
//! what is read from it or called on it. Something computed with one is [`Value::Pending`], unless
//! [`OtherValues`] give its value.

use std::cell::{Cell, RefCell};

use oxc_angular_binder::offsets::SourceRange;
use oxc_angular_compiler::component::metadata_reader::{
    Primitive, evaluate_binary, evaluate_unary, number_to_string,
};
use oxc_ast::ast::{
    Argument, ArrayExpression, ArrayExpressionElement, BinaryExpression, BindingPattern,
    CallExpression, ChainElement, Expression, Function, FunctionBody, LogicalOperator,
    ObjectExpression, ObjectPropertyKind, PropertyKey, ReturnStatement, Statement,
    TSEnumDeclaration, TSEnumMemberName, TSImportType, TSImportTypeQualifier, TSLiteral,
    TSModuleReference, TSSignature, TSTupleElement, TSType, TSTypeName, TSTypeOperatorOperator,
    TSTypeQueryExprName, TemplateLiteral, VariableDeclarator,
};
use oxc_span::{GetSpan, Span};
use oxc_str::JSStr;
use rustc_hash::FxHashMap;

use super::names::{Bound, CORE, Meaning, Names, ScopeId, StaticNode, add_names, static_members};
use crate::record::{
    Expression as Evaluated, Local, Name, Place, Referenced, Root, SymbolRef, Value,
};

/// How deep expressions, and the constants that they name, are followed.
const MAX_DEPTH: u32 = 500;

/// How many expressions one evaluation looks at. `const B = [...A, ...A]` can grow exponentially.
const MAX_STEPS: u32 = 1 << 18;

/// The values that other files have.
pub trait OtherValues {
    /// What a name that leads to another file stands for. A class or function is a reference with
    /// [`Root::Foreign`]. `None` if it is not found.
    fn value(&self, symbol: &SymbolRef) -> Option<Value>;

    /// What a function of another file returns.
    fn call(&self, symbol: &SymbolRef, arguments: &[Value]) -> Option<Value>;
}

/// Function expressions with their scope, by their place.
type Functions<'a> = FxHashMap<(u32, u32), (&'a Expression<'a>, ScopeId)>;

/// Evaluates expressions of a file (`StaticInterpreter`).
pub struct Interpreter<'n, 'f, 'a> {
    names: &'n Names<'f, 'a>,
    others: Option<&'n dyn OtherValues>,
    steps: Cell<u32>,
    /// Where the variables start that are being evaluated.
    path: RefCell<Vec<u32>>,
    /// How many functions, static members, enums and aliases are being evaluated, each in the one
    /// before.
    entered: Cell<u32>,
    /// Whether the expression that is being evaluated needs itself, see [`Value::Circular`].
    is_circular: Cell<bool>,
    /// Whether `forwardRef(() => X)` is `X` (`forwardRefResolver`).
    has_forward_refs: Cell<bool>,
    /// The last expression that was evaluated.
    expression: Cell<Place>,
    /// See [`Self::take_circular`].
    circular: Cell<Option<Place>>,
    /// The function expressions that were evaluated, by their place. Their value is dynamic.
    functions: RefCell<Functions<'a>>,
}

/// Where an expression is evaluated (`Context`).
#[derive(Clone, Copy)]
struct Context<'c, 'a> {
    scope: ScopeId,
    /// The parameters of the function that is being called.
    parameters: Option<&'c FxHashMap<&'a str, Value>>,
    /// The expression that is evaluated for the metadata. Errors are reported in it.
    container: SourceRange,
    depth: u32,
}

/// The value of an operand.
enum Operand {
    Primitive(Primitive),
    /// It is computed with a value of another file.
    Pending,
    Dynamic,
}

impl<'n, 'f, 'a> Interpreter<'n, 'f, 'a> {
    /// Evaluates the expressions of a file.
    pub fn new(names: &'n Names<'f, 'a>, others: Option<&'n dyn OtherValues>) -> Self {
        Self {
            names,
            others,
            steps: Cell::new(0),
            path: RefCell::default(),
            entered: Cell::new(0),
            is_circular: Cell::new(false),
            has_forward_refs: Cell::new(true),
            expression: Cell::new(Place::new(0, 0)),
            circular: Cell::new(None),
            functions: RefCell::default(),
        }
    }

    /// The first expression that needs itself of those that were evaluated since the last time, see
    /// [`Value::Circular`].
    pub fn take_circular(&self) -> Option<Place> {
        self.circular.take()
    }

    /// Evaluates something from the start.
    fn from_start(&self, evaluate: impl FnOnce() -> Value) -> Value {
        self.steps.set(0);
        self.is_circular.set(false);
        let value = evaluate();
        if !self.is_circular.get() {
            return value;
        }
        let first = self.circular.get().unwrap_or_else(|| self.expression.get());
        self.circular.set(Some(first));
        Value::Circular
    }

    /// The names of the file.
    pub fn names(&self) -> &'n Names<'f, 'a> {
        self.names
    }

    /// Evaluates an expression that is written in a scope.
    pub fn evaluate(&self, expression: &'a Expression<'a>, scope: ScopeId) -> Evaluated {
        let container = self.names.file.range(expression.span());
        let context = Context { scope, parameters: None, container, depth: 0 };
        self.expression.set(Local(container));
        let value = self.from_start(|| self.visit(expression, context));
        Evaluated { value, place: Local(container) }
    }

    /// Evaluates an expression in which `forwardRef` is a function like any other. That is so in all
    /// but the lists of classes.
    pub fn evaluate_strictly(&self, expression: &'a Expression<'a>, scope: ScopeId) -> Evaluated {
        self.has_forward_refs.set(false);
        let evaluated = self.evaluate(expression, scope);
        self.has_forward_refs.set(true);
        evaluated
    }

    /// The value that a type stands for.
    pub fn evaluate_type(&self, ty: &'a TSType<'a>, scope: ScopeId) -> Evaluated {
        let container = self.names.file.range(ty.span());
        let context = Context { scope, parameters: None, container, depth: 0 };
        let value = self.from_start(|| self.visit_type(ty, context));
        Evaluated { value, place: Local(container) }
    }

    /// The value of a variable, by its declaration.
    pub fn evaluate_variable(
        &self,
        name: &'a str,
        declarator: &'a VariableDeclarator<'a>,
        is_declared: bool,
        scope: ScopeId,
    ) -> Value {
        let container = self.names.file.range(declarator.span);
        let context = Context { scope, parameters: None, container, depth: 0 };
        self.from_start(|| self.variable(name, declarator, is_declared, context))
    }

    /// The value of a name in a scope.
    pub fn evaluate_name(&self, name: &'a str, scope: ScopeId) -> Value {
        let container = SourceRange { start: 0, end: 0 };
        let context = Context { scope, parameters: None, container, depth: 0 };
        self.from_start(|| self.declared(name, context))
    }

    /// The value of a static property of a class of the file.
    pub fn static_value(&self, class: u32, name: &str) -> Option<Value> {
        let node = &self.names.classes.get(class as usize)?;
        let mut members = static_members(node.class).into_iter();
        members.find_map(|(known, member)| match member {
            StaticNode::Value(value) if known == name => {
                Some(self.evaluate(value, node.scope).value)
            }
            _ => None,
        })
    }

    /// The members of an enum. Upstream has them all or none.
    pub fn evaluate_enum(
        &self,
        declaration: &'a TSEnumDeclaration<'a>,
        scope: ScopeId,
    ) -> Box<[(Name, Value)]> {
        let container = self.names.file.range(declaration.span);
        let context = Context { scope, parameters: None, container, depth: 0 };
        let mut members = Box::default();
        let value = self.from_start(|| {
            members = self.enumeration(declaration, context);
            UNKNOWN
        });
        if value == Value::Circular {
            members.iter_mut().for_each(|(_, member)| *member = Value::Circular);
        }
        members
    }

    /// What a function returns if that does not depend on its arguments.
    pub fn returns(&self, function: &'a Function<'a>, scope: ScopeId) -> Value {
        let container = self.names.file.range(function.span);
        let context = Context { scope, parameters: None, container, depth: 0 };
        self.from_start(|| self.apply(function, None, container, scope, context))
    }

    /// What a function at the top level, or a static method of a class, returns for arguments.
    pub fn returns_for(&self, function: &SymbolRef, arguments: &[Value]) -> Option<Value> {
        let (function, scope) = self.function(function, ScopeId::FILE)?;
        let container = self.names.file.range(function.span);
        let context = Context { scope, parameters: None, container, depth: 0 };
        let apply = || self.apply(function, Some(arguments), container, scope, context);
        Some(self.from_start(apply))
    }

    fn place(&self, span: Span) -> Place {
        self.names.file.place(span)
    }

    /// The value of what needs itself. Nothing more is evaluated then: each part of it can need
    /// itself several times.
    #[cold]
    fn never_ends(&self) -> Value {
        self.is_circular.set(true);
        self.steps.set(MAX_STEPS);
        UNKNOWN
    }

    /// Whether something can be evaluated at a depth. If not, it is code that is nested too deep, or
    /// something that is evaluated in itself.
    fn can_go_on(&self, depth: u32) -> bool {
        let steps = self.steps.get().saturating_add(1);
        self.steps.set(steps);
        if depth > MAX_DEPTH && self.entered.get() > 1 {
            self.never_ends();
        }
        steps <= MAX_STEPS && depth <= MAX_DEPTH
    }

    /// Evaluates something that is written elsewhere, and has no other bound than the depth if it
    /// needs itself.
    fn enter<T>(&self, evaluate: impl FnOnce() -> T) -> T {
        self.entered.update(|entered| entered + 1);
        let value = evaluate();
        self.entered.update(|entered| entered - 1);
        value
    }

    /// A value of another file. `None` is one that is not found.
    fn foreign(&self, value: Option<Value>) -> Value {
        match value {
            Some(Value::Circular) => self.never_ends(),
            value => value.unwrap_or(UNKNOWN),
        }
    }

    fn visit(&self, expression: &'a Expression<'a>, context: Context<'_, 'a>) -> Value {
        let dynamic = Value::Dynamic(self.place(expression.span()));
        if !self.can_go_on(context.depth) {
            return dynamic;
        }
        let context = Context { depth: context.depth + 1, ..context };
        match self.visit_expression(expression, context) {
            // An expression with something dynamic in it is dynamic itself (`fromDynamicInput`).
            Value::Dynamic(_) => dynamic,
            value => value,
        }
    }

    fn visit_expression(&self, expression: &'a Expression<'a>, context: Context<'_, 'a>) -> Value {
        match expression {
            Expression::BooleanLiteral(literal) => Value::Boolean(literal.value),
            Expression::NullLiteral(_) => Value::Null,
            Expression::StringLiteral(literal) => string(literal.value.as_str()),
            Expression::NumericLiteral(literal) => Value::Number(literal.value),
            Expression::TemplateLiteral(template) => self.template(template, context),
            Expression::ObjectExpression(object) => self.object(object, context),
            Expression::ArrayExpression(array) => self.array(array, context),
            Expression::Identifier(id) => self.identifier(id.name.as_str(), id.span, context),
            Expression::StaticMemberExpression(member) => {
                let object = self.visit(&member.object, context);
                self.member(object, member.property.name.as_str(), context)
            }
            Expression::ComputedMemberExpression(member) => {
                let object = self.visit(&member.object, context);
                self.element(object, &member.expression, context)
            }
            Expression::CallExpression(call) => self.call(call, context),
            Expression::ChainExpression(chain) => match &chain.expression {
                ChainElement::CallExpression(call) => self.call(call, context),
                ChainElement::TSNonNullExpression(inner) => self.visit(&inner.expression, context),
                ChainElement::StaticMemberExpression(member) => {
                    let object = self.visit(&member.object, context);
                    self.member(object, member.property.name.as_str(), context)
                }
                ChainElement::ComputedMemberExpression(member) => {
                    let object = self.visit(&member.object, context);
                    self.element(object, &member.expression, context)
                }
                ChainElement::PrivateFieldExpression(_) => UNKNOWN,
            },
            Expression::ConditionalExpression(conditional) => {
                match self.truth(self.visit(&conditional.test, context)) {
                    Ok(true) => self.visit(&conditional.consequent, context),
                    Ok(false) => self.visit(&conditional.alternate, context),
                    Err(value) => value,
                }
            }
            Expression::UnaryExpression(unary) => {
                match self.operand(self.visit(&unary.argument, context)) {
                    Operand::Primitive(value) => {
                        evaluate_unary(unary.operator, &value).map_or(UNKNOWN, from_primitive)
                    }
                    Operand::Pending => Value::Pending,
                    Operand::Dynamic => UNKNOWN,
                }
            }
            Expression::BinaryExpression(binary) => self.binary(binary, context),
            Expression::LogicalExpression(logical) => {
                // Not one of the operators of upstream, which does not look at the operands.
                if logical.operator == LogicalOperator::Coalesce {
                    return UNKNOWN;
                }
                let left = self.visit(&logical.left, context);
                let right = self.visit(&logical.right, context);
                let is_dynamic = |value: &Value| matches!(value, Value::Dynamic(_));
                if is_dynamic(&left) || is_dynamic(&right) {
                    return UNKNOWN;
                }
                match self.truth(left.clone()) {
                    Ok(is_true) if is_true == (logical.operator == LogicalOperator::And) => right,
                    Ok(_) => left,
                    Err(value) => value,
                }
            }
            Expression::ParenthesizedExpression(inner) => self.visit(&inner.expression, context),
            Expression::TSAsExpression(inner) => self.visit(&inner.expression, context),
            Expression::TSNonNullExpression(inner) => self.visit(&inner.expression, context),
            Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_) => {
                let place = self.names.file.range(expression.span());
                let function = (expression, context.scope);
                self.functions.borrow_mut().insert((place.start, place.end), function);
                UNKNOWN
            }
            _ => UNKNOWN,
        }
    }

    /// An operation with those that are its left operand: a sum can have thousands of operands.
    fn binary(&self, binary: &'a BinaryExpression<'a>, context: Context<'_, 'a>) -> Value {
        let mut operations = vec![binary];
        let mut first = &binary.left;
        while let Expression::BinaryExpression(binary) = first {
            operations.push(binary);
            first = &binary.left;
        }
        let mut left = self.operand(self.visit(first, context));
        for operation in operations.into_iter().rev() {
            let right = self.operand(self.visit(&operation.right, context));
            left = match (left, right) {
                (Operand::Dynamic, _) | (_, Operand::Dynamic) => Operand::Dynamic,
                (Operand::Primitive(left), Operand::Primitive(right)) => {
                    let value = evaluate_binary(operation.operator, &left, &right);
                    value.map_or(Operand::Dynamic, Operand::Primitive)
                }
                _ => Operand::Pending,
            };
        }
        match left {
            Operand::Primitive(value) => from_primitive(value),
            Operand::Pending => Value::Pending,
            Operand::Dynamic => UNKNOWN,
        }
    }

    /// The function expression that a dynamic value stands for, and its scope.
    pub fn function_at(&self, place: Place) -> Option<(&'a Expression<'a>, ScopeId)> {
        self.functions.borrow().get(&(place.0.start, place.0.end)).copied()
    }

    fn template(&self, template: &'a TemplateLiteral<'a>, context: Context<'_, 'a>) -> Value {
        let mut text = String::new();
        for (index, quasi) in template.quasis.iter().enumerate() {
            let Some(cooked) = quasi.value.cooked.and_then(JSStr::as_str) else {
                return UNKNOWN;
            };
            text.push_str(cooked);
            if let Some(expression) = template.expressions.get(index) {
                match self.operand(self.visit(expression, context)) {
                    Operand::Primitive(value) => text.push_str(&value.to_js_string()),
                    Operand::Pending => return Value::Pending,
                    Operand::Dynamic => return UNKNOWN,
                }
            }
        }
        Value::String(Name::from(text))
    }

    /// The elements of an array of another file.
    fn spread(&self, value: Value, span: Span) -> Value {
        Value::Spread(Box::new(Evaluated { value, place: self.place(span) }))
    }

    fn array(&self, array: &'a ArrayExpression<'a>, context: Context<'_, 'a>) -> Value {
        let mut values = Vec::with_capacity(array.elements.len());
        for element in &array.elements {
            match element {
                ArrayExpressionElement::SpreadElement(spread) => {
                    match self.close(self.visit(&spread.argument, context)) {
                        Value::Array(spread) => {
                            self.steps.set(self.steps.get().saturating_add(length(&spread)));
                            values.extend(spread);
                        }
                        value if is_open(&value) => {
                            values.push(self.spread(value, spread.span));
                        }
                        _ => values.push(Value::Dynamic(self.place(spread.span))),
                    }
                }
                ArrayExpressionElement::Elision(elision) => {
                    values.push(Value::Dynamic(self.place(elision.span)));
                }
                element => {
                    if let Some(element) = element.as_expression() {
                        values.push(self.visit(element, context));
                    }
                }
            }
        }
        Value::Array(values.into_boxed_slice())
    }

    fn object(&self, object: &'a ObjectExpression<'a>, context: Context<'_, 'a>) -> Value {
        let mut entries = Entries::default();
        for property in &object.properties {
            match property {
                ObjectPropertyKind::ObjectProperty(property) => {
                    let name = match self.key(&property.key, context) {
                        Ok(name) => name,
                        Err(value) => return value,
                    };
                    let value = match &property.value {
                        Expression::Identifier(id) if property.shorthand => {
                            self.shorthand(id.name.as_str(), property.span, context)
                        }
                        value => self.visit(value, context),
                    };
                    entries.set(name, value);
                }
                ObjectPropertyKind::SpreadProperty(spread) => {
                    match self.close(self.visit(&spread.argument, context)) {
                        Value::Object(spread) => {
                            self.steps.set(self.steps.get().saturating_add(length(&spread)));
                            for (name, value) in spread {
                                entries.set(name, value);
                            }
                        }
                        value if is_open(&value) => return Value::Pending,
                        _ => return UNKNOWN,
                    }
                }
                ObjectPropertyKind::MethodProperty(_) => return UNKNOWN,
            }
        }
        Value::Object(entries.finish())
    }

    /// The name of a property (`stringNameFromPropertyName`).
    fn key(&self, key: &'a PropertyKey<'a>, context: Context<'_, 'a>) -> Result<Name, Value> {
        match key {
            PropertyKey::StaticIdentifier(id) => Ok(Name::from(id.name.as_str())),
            PropertyKey::StaticStringLiteral(literal) => {
                literal.value.as_str().map(Name::from).ok_or(UNKNOWN)
            }
            PropertyKey::StaticNumericLiteral(literal) => {
                Ok(Name::from(number_to_string(literal.value)))
            }
            key => {
                let Some(expression) = key.as_expression() else { return Err(UNKNOWN) };
                match self.close(self.visit(expression, context)) {
                    Value::String(name) => Ok(name),
                    value if is_open(&value) => Err(Value::Pending),
                    _ => Err(UNKNOWN),
                }
            }
        }
    }

    /// `{ name }`. TypeScript finds no value for an import here.
    fn shorthand(&self, name: &'a str, span: Span, context: Context<'_, 'a>) -> Value {
        if let Some(value) = context.parameters.and_then(|parameters| parameters.get(name)) {
            return value.clone();
        }
        match self.names.value(context.scope, name) {
            Meaning::Bound(scope, bound) => self.bound(name, bound, Context { scope, ..context }),
            _ => Value::Dynamic(self.place(span)),
        }
    }

    fn identifier(&self, name: &'a str, span: Span, context: Context<'_, 'a>) -> Value {
        let mut value = match context.parameters.and_then(|parameters| parameters.get(name)) {
            Some(value) => value.clone(),
            None => self.declared(name, context),
        };
        // The first identifier that names the class is where errors are reported
        // (`getOriginForDiagnostics`).
        if let Value::Reference(referenced) = &mut value
            && referenced.place.0 == context.container
        {
            let range = self.names.file.range(span);
            let container = context.container;
            if range.start >= container.start && range.end <= container.end {
                referenced.place = Local(range);
            }
        }
        value
    }

    /// What a name is in a scope (`visitDeclaration`).
    fn declared(&self, name: &'a str, context: Context<'_, 'a>) -> Value {
        match self.names.value(context.scope, name) {
            Meaning::Bound(scope, bound) => self.bound(name, bound, Context { scope, ..context }),
            Meaning::Import(import) => Value::reference(Root::Import(import), context.container),
            Meaning::Parameter => UNKNOWN,
            Meaning::Unknown => match name {
                "undefined" => Value::Undefined,
                "globalThis" => UNKNOWN,
                _ => Value::reference(Root::Global(Name::from(name)), context.container),
            },
        }
    }

    /// The value of a declaration in the scope of the context.
    fn bound(&self, name: &'a str, bound: Bound<'a>, context: Context<'_, 'a>) -> Value {
        match bound {
            Bound::Variable { declarator, is_declared } => {
                self.variable(name, declarator, is_declared, context)
            }
            Bound::Class(class) => Value::reference(Root::Class(class), context.container),
            Bound::Enum(declaration) => {
                Value::Object(self.enter(|| self.enumeration(declaration, context)))
            }
            Bound::Function { .. } | Bound::Namespace(_) => Self::reference_to(name, context),
            Bound::Alias(import) => {
                let TSModuleReference::QualifiedName(entity) = &import.module_reference else {
                    return UNKNOWN;
                };
                let context = Context { depth: context.depth + 1, ..context };
                if !self.can_go_on(context.depth) {
                    return UNKNOWN;
                }
                let block = self.namespace(&entity.left, context.scope, 0);
                let member = entity.right.name.as_str();
                block.map_or(UNKNOWN, |scopes| {
                    self.enter(|| self.declared_in(member, &scopes, context))
                })
            }
        }
    }

    fn reference_to(name: &str, context: Context<'_, 'a>) -> Value {
        let name = Name::from(name);
        let is_top_level = context.scope == ScopeId::FILE;
        let root = if is_top_level { Root::Declaration(name) } else { Root::Global(name) };
        Value::reference(root, context.container)
    }

    /// The scopes of a namespace of the file.
    fn namespace(&self, name: &TSTypeName<'a>, scope: ScopeId, depth: u32) -> Option<Vec<ScopeId>> {
        if depth > MAX_DEPTH {
            return None;
        }
        let named = |scope: ScopeId, name: &str| match self.names.bindings(scope).get(name)?.value {
            Some(Bound::Alias(import)) => match &import.module_reference {
                TSModuleReference::QualifiedName(entity) => {
                    let blocks = self.namespace(&entity.left, scope, depth + 1)?;
                    let name = entity.right.name.as_str();
                    let blocks = blocks.iter().flat_map(|b| self.names.namespace_blocks(*b, name));
                    Some(blocks.collect())
                }
                _ => None,
            },
            _ => Some(self.names.namespace_blocks(scope, name)),
        };
        match name {
            TSTypeName::IdentifierReference(id) => {
                let Meaning::Bound(scope, _) = self.names.value(scope, &id.name) else {
                    return None;
                };
                named(scope, id.name.as_str())
            }
            TSTypeName::QualifiedName(entity) => {
                let blocks = self.namespace(&entity.left, scope, depth + 1)?;
                blocks.iter().find_map(|block| named(*block, entity.right.name.as_str()))
            }
            TSTypeName::ThisExpression(_) => None,
        }
        .filter(|blocks| !blocks.is_empty())
    }

    /// What one of the blocks of a namespace declares or exports by a name.
    fn declared_in(&self, name: &'a str, scopes: &[ScopeId], context: Context<'_, 'a>) -> Value {
        let found = scopes.iter().find_map(|&scope| {
            let bound = self.names.bindings(scope).get(name)?.value?;
            Some(self.bound(name, bound, Context { scope, ..context }))
        });
        // The declaration files of Angular before 19.2 have `declare namespace i1 { export { A } }`
        // for the modules that they were made of.
        let exported = || {
            scopes.iter().find_map(|&scope| {
                let local = self.names.exported_from(scope, name)?;
                Some(self.declared(local, Context { scope, ..context }))
            })
        };
        found.or_else(exported).unwrap_or(UNKNOWN)
    }

    /// `visitVariableDeclaration`, `visitBindingElement`
    fn variable(
        &self,
        name: &'a str,
        declarator: &'a VariableDeclarator<'a>,
        is_declared: bool,
        context: Context<'_, 'a>,
    ) -> Value {
        let start = declarator.span.start;
        if self.path.borrow().contains(&start) {
            return self.never_ends();
        }
        let context = Context { parameters: None, ..context };
        self.path.borrow_mut().push(start);
        let value = match (&declarator.id, &declarator.init) {
            (BindingPattern::BindingIdentifier(_), Some(value)) => self.visit(value, context),
            (BindingPattern::BindingIdentifier(id), None) if is_declared => {
                let annotation = declarator.type_annotation.as_ref();
                let value = annotation.map(|ty| self.visit_type(&ty.type_annotation, context));
                match value {
                    None | Some(Value::Dynamic(_)) => Self::reference_to(id.name.as_str(), context),
                    Some(value) => value,
                }
            }
            (BindingPattern::BindingIdentifier(_), None) => Value::Undefined,
            (pattern, Some(value)) => {
                let value = self.visit(value, context);
                self.destructured(pattern, name, value, context).unwrap_or(UNKNOWN)
            }
            (_, None) => UNKNOWN,
        };
        self.path.borrow_mut().pop();
        value
    }

    /// The part of a value that a pattern binds to a name.
    fn destructured(
        &self,
        pattern: &'a BindingPattern<'a>,
        name: &str,
        value: Value,
        context: Context<'_, 'a>,
    ) -> Option<Value> {
        match pattern {
            BindingPattern::BindingIdentifier(id) => (id.name == name).then_some(value),
            // Upstream does not look at the default.
            BindingPattern::AssignmentPattern(assignment) => {
                self.destructured(&assignment.left, name, value, context)
            }
            BindingPattern::ObjectPattern(object) => {
                object.properties.iter().find_map(|property| {
                    if !binds(&property.value, name) {
                        return None;
                    }
                    let PropertyKey::StaticIdentifier(key) = &property.key else {
                        return Some(UNKNOWN);
                    };
                    let value = self.member(value.clone(), key.name.as_str(), context);
                    self.destructured(&property.value, name, value, context)
                })
            }
            BindingPattern::ArrayPattern(array) => {
                array.elements.iter().enumerate().find_map(|(index, element)| {
                    let element = element.as_binding_pattern().filter(|e| binds(e, name))?;
                    let value = self.indexed(value.clone(), index);
                    self.destructured(element, name, value, context)
                })
            }
        }
    }

    /// `visitEnumDeclaration`
    fn enumeration(
        &self,
        declaration: &'a TSEnumDeclaration<'a>,
        context: Context<'_, 'a>,
    ) -> Box<[(Name, Value)]> {
        let name_of = |name: &'a TSEnumMemberName<'a>| match name {
            TSEnumMemberName::Identifier(id) => Some(id.name.as_str()),
            TSEnumMemberName::String(name) | TSEnumMemberName::ComputedString(name) => {
                name.value.as_str()
            }
            TSEnumMemberName::ComputedTemplateString(template) => {
                template.quasis.first().and_then(|quasi| quasi.value.cooked?.as_str())
            }
        };
        let members = &declaration.body.members;
        // In a member the name of another one is a reference to its declaration, which is no value.
        let parameters = members.iter().filter_map(|member| Some((name_of(&member.id)?, UNKNOWN)));
        let parameters = parameters.collect::<FxHashMap<_, _>>();
        let context = Context { parameters: Some(&parameters), ..context };
        let mut entries = Entries::default();
        for (index, member) in members.iter().enumerate() {
            let Some(name) = name_of(&member.id).map(Name::from) else { continue };
            #[expect(clippy::cast_precision_loss, reason = "no enum has that many members")]
            let value = match &member.initializer {
                Some(value) => self.visit(value, context),
                None => Value::Number(index as f64),
            };
            let value = Value::EnumMember {
                of: Name::from(declaration.id.name.as_str()),
                name: name.clone(),
                value: Box::new(value),
            };
            entries.set(name, value);
        }
        entries.finish()
    }

    /// `object.name` (`accessHelper`)
    fn member(&self, object: Value, name: &str, context: Context<'_, 'a>) -> Value {
        match object {
            Value::Object(entries) => {
                let entry = entries.into_iter().find(|(known, _)| known == name);
                entry.map_or(Value::Undefined, |(_, value)| value)
            }
            #[expect(clippy::cast_precision_loss, reason = "no array is that long")]
            Value::Array(values) if name == "length" => {
                if values.iter().any(|value| matches!(value, Value::Spread(_))) {
                    Value::Pending
                } else {
                    Value::Number(values.len() as f64)
                }
            }
            Value::Reference(referenced) => self.member_of(*referenced, name, context),
            value if is_open(&value) => match self.close(value) {
                value if is_open(&value) => Value::Pending,
                value => self.member(value, name, context),
            },
            _ => UNKNOWN,
        }
    }

    fn member_of(&self, object: Referenced, name: &str, context: Context<'_, 'a>) -> Value {
        let Referenced { symbol, is_forward, .. } = object;
        match symbol.root {
            Root::Class(class) if symbol.path.is_empty() => {
                let node = &self.names.classes[class as usize];
                let members = static_members(node.class);
                match members.into_iter().find(|(known, _)| *known == name) {
                    Some((_, StaticNode::Value(value))) => {
                        self.enter(|| self.visit(value, Context { scope: node.scope, ..context }))
                    }
                    Some(_) => {
                        let symbol =
                            SymbolRef { root: symbol.root, path: [Name::from(name)].into() };
                        let place = Local(context.container);
                        Value::Reference(Box::new(Referenced { symbol, place, is_forward: false }))
                    }
                    None => Value::Undefined,
                }
            }
            Root::Import(_) | Root::Foreign { .. } => {
                let path = symbol.path.iter().cloned().chain([Name::from(name)]).collect();
                let symbol = SymbolRef { root: symbol.root, path };
                let place = Local(context.container);
                Value::Reference(Box::new(Referenced { symbol, place, is_forward }))
            }
            _ => UNKNOWN,
        }
    }

    /// `object[key]`
    fn element(&self, object: Value, key: &'a Expression<'a>, context: Context<'_, 'a>) -> Value {
        if matches!(object, Value::Dynamic(_)) {
            return UNKNOWN;
        }
        match self.close(self.visit(key, context)) {
            Value::String(name) => self.member(object, name.as_str(), context),
            #[expect(
                clippy::cast_possible_truncation,
                clippy::cast_sign_loss,
                reason = "it is a small integer"
            )]
            Value::Number(index) => match object {
                Value::Array(_) if index.fract() != 0.0 => UNKNOWN,
                Value::Array(_) if !(0.0..1e9).contains(&index) => Value::Undefined,
                Value::Array(_) => self.indexed(object, index as usize),
                object => self.member(object, &number_to_string(index), context),
            },
            value if is_open(&value) => Value::Pending,
            _ => UNKNOWN,
        }
    }

    fn indexed(&self, object: Value, index: usize) -> Value {
        match object {
            Value::Array(values) => {
                let is_spread = |value: &Value| matches!(value, Value::Spread(_));
                if values.iter().take(index + 1).any(is_spread) {
                    return Value::Pending;
                }
                values.into_iter().nth(index).unwrap_or(Value::Undefined)
            }
            object if is_open(&object) => match self.close(object) {
                object if is_open(&object) => Value::Pending,
                object => self.indexed(object, index),
            },
            _ => UNKNOWN,
        }
    }

    /// `visitCallExpression`
    fn call(&self, call: &'a CallExpression<'a>, context: Context<'_, 'a>) -> Value {
        if let Some(value) = self.call_of_known_function(call, context) {
            return value;
        }
        let callee = match self.visit(&call.callee, context) {
            Value::Reference(callee) => callee,
            value if has_open(&value) => return Value::Pending,
            _ => return UNKNOWN,
        };
        let place = self.names.file.range(call.span);
        match &callee.symbol.root {
            Root::Import(_) | Root::Foreign { .. } => {
                if self.is_core(&callee.symbol, "forwardRef") {
                    return self.forward_ref(call, context);
                }
                if self.is_export(&callee.symbol, "@angular/animations", "trigger") {
                    // `legacyAnimationTriggerResolver`. Upstream only has it for `animations`; a
                    // trigger has no meaning anywhere else.
                    let name = call.arguments.first().and_then(Argument::as_expression);
                    let name = name.map(|name| (Name::from("name"), self.visit(name, context)));
                    return name.map_or(UNKNOWN, |name| Value::Object([name].into()));
                }
                if let Some(others) = self.others {
                    let arguments = self.arguments(call, context);
                    if let Some(mut value) = others.call(&callee.symbol, &arguments) {
                        if value == Value::Circular {
                            return self.never_ends();
                        }
                        self.place_arguments(&mut value, &arguments);
                        return value;
                    }
                } else if !call.arguments.is_empty() && self.is_function(&callee.symbol) {
                    // Only its file tells whether the arguments matter. A static method is nearly
                    // always a `forRoot`, for which they do not.
                    return Value::Pending;
                }
                Value::Call(Box::new(Referenced { place: Local(place), ..*callee }))
            }
            _ => match self.function(&callee.symbol, context.scope) {
                Some((function, scope)) => {
                    let arguments = self.arguments(call, context);
                    self.enter(|| self.apply(function, Some(&arguments), place, scope, context))
                }
                None => UNKNOWN,
            },
        }
    }

    /// What a function of another file returns is in no place of this one, except for the classes
    /// that it was given.
    fn place_arguments(&self, value: &mut Value, arguments: &[Value]) {
        match value {
            Value::Reference(referenced) => {
                let mut given = arguments.iter().filter_map(|argument| {
                    let Value::Reference(given) = argument else { return None };
                    let known = self.close(argument.clone());
                    let is_same =
                        matches!(&known, Value::Reference(known) if known.symbol == referenced.symbol);
                    is_same.then_some(given)
                });
                if let Some(given) = given.next() {
                    referenced.clone_from(given);
                }
            }
            Value::Array(values) => {
                values.iter_mut().for_each(|value| self.place_arguments(value, arguments));
            }
            _ => {}
        }
    }

    /// `array.slice()`, `array.concat(...)` and `string.concat(...)` (`KnownFn`).
    fn call_of_known_function(
        &self,
        call: &'a CallExpression<'a>,
        context: Context<'_, 'a>,
    ) -> Option<Value> {
        let Expression::StaticMemberExpression(member) = &call.callee else { return None };
        let name = member.property.name.as_str();
        if name != "slice" && name != "concat" {
            return None;
        }
        Some(match (self.close(self.visit(&member.object, context)), name) {
            (Value::Array(values), "slice") => {
                if call.arguments.is_empty() {
                    Value::Array(values)
                } else {
                    UNKNOWN
                }
            }
            (Value::Array(values), _) => {
                let mut values = values.into_vec();
                for argument in self.arguments(call, context) {
                    match self.close(argument.clone()) {
                        Value::Reference(_) if self.others.is_some() => values.push(argument),
                        Value::Array(more) => {
                            self.steps.set(self.steps.get().saturating_add(length(&more)));
                            values.extend(more);
                        }
                        // Only an array is spread, and nobody knows yet whether it is one.
                        value if is_open(&value) => return Some(Value::Pending),
                        value => values.push(value),
                    }
                }
                Value::Array(values.into_boxed_slice())
            }
            (Value::String(text), "concat") => {
                let mut text = text.to_string();
                for argument in self.arguments(call, context) {
                    match self.operand(argument) {
                        Operand::Primitive(value) => text.push_str(&value.to_js_string()),
                        Operand::Pending => return Some(Value::Pending),
                        Operand::Dynamic => return Some(UNKNOWN),
                    }
                }
                Value::String(Name::from(text))
            }
            // An import can have a member of this name.
            (value, _) if is_open(&value) => return None,
            (Value::Object(_) | Value::Reference(_), _) => return None,
            _ => UNKNOWN,
        })
    }

    fn arguments(&self, call: &'a CallExpression<'a>, context: Context<'_, 'a>) -> Vec<Value> {
        let mut values = Vec::with_capacity(call.arguments.len());
        for argument in &call.arguments {
            match argument {
                Argument::SpreadElement(spread) => {
                    match self.close(self.visit(&spread.argument, context)) {
                        Value::Array(spread) => values.extend(spread),
                        value if is_open(&value) => values.push(Value::Pending),
                        _ => values.push(Value::Dynamic(self.place(spread.span))),
                    }
                }
                argument => {
                    if let Some(argument) = argument.as_expression() {
                        values.push(self.visit(argument, context));
                    }
                }
            }
        }
        values
    }

    /// `forwardRef(() => X)` (`createForwardRefResolver`)
    fn forward_ref(&self, call: &'a CallExpression<'a>, context: Context<'_, 'a>) -> Value {
        if !self.has_forward_refs.get() {
            return UNKNOWN;
        }
        let [argument] = call.arguments.as_slice() else { return UNKNOWN };
        let Some(body) = argument.as_expression().and_then(expand_forward_ref) else {
            return UNKNOWN;
        };
        match self.visit(body, context) {
            Value::Reference(mut referenced) => {
                referenced.is_forward = true;
                Value::Reference(referenced)
            }
            value => value,
        }
    }

    /// Whether something is an export of `@angular/core`.
    pub fn is_core(&self, symbol: &SymbolRef, export: &str) -> bool {
        self.is_export(symbol, CORE, export)
    }

    fn is_export(&self, symbol: &SymbolRef, module: &str, export: &str) -> bool {
        match (&symbol.root, &*symbol.path) {
            (Root::Import(import), []) => self.names.imported(*import) == (module, Some(export)),
            (Root::Import(import), [name]) => {
                name == export && self.names.imported(*import) == (module, None)
            }
            (Root::Foreign { name, specifier, .. }, []) => {
                name == export && specifier.as_deref() == Some(module)
            }
            _ => false,
        }
    }

    /// Whether something of another file is no member of a class, if it is a function.
    fn is_function(&self, symbol: &SymbolRef) -> bool {
        let Root::Import(import) = symbol.root else { return false };
        let is_namespace = self.names.imported(import).1.is_none();
        symbol.path.len() == usize::from(is_namespace)
    }

    /// The first declaration of a function of the file, and its scope.
    pub fn function(
        &self,
        symbol: &SymbolRef,
        scope: ScopeId,
    ) -> Option<(&'a Function<'a>, ScopeId)> {
        match (&symbol.root, &*symbol.path) {
            (Root::Class(class), [name]) => {
                let node = &self.names.classes[*class as usize];
                let mut members = static_members(node.class).into_iter();
                members.find_map(|(known, member)| match member {
                    StaticNode::Method(function, _) if known == name => {
                        Some((function, node.scope))
                    }
                    _ => None,
                })
            }
            (Root::Declaration(name) | Root::Global(name), []) => {
                let is_nested = matches!(symbol.root, Root::Global(_));
                let scope = if is_nested { scope } else { ScopeId::FILE };
                match self.names.value(scope, name) {
                    Meaning::Bound(scope, Bound::Function { first, .. }) => Some((first, scope)),
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// What a function returns (`visitFunctionBody`). Without the arguments the parameters are
    /// dynamic.
    fn apply(
        &self,
        function: &'a Function<'a>,
        arguments: Option<&[Value]>,
        place: SourceRange,
        scope: ScopeId,
        context: Context<'_, 'a>,
    ) -> Value {
        let returned = function.body.as_deref().and_then(returned);
        let value = match returned.map(|returned| returned.argument.as_ref()) {
            Some(Some(expression)) => {
                let mut parameters = FxHashMap::default();
                for (index, parameter) in function.params.items.iter().enumerate() {
                    let value = match arguments {
                        None => UNKNOWN,
                        Some(arguments) => {
                            let default = || {
                                let context = Context {
                                    scope,
                                    parameters: Some(&parameters),
                                    depth: context.depth + 1,
                                    ..context
                                };
                                let value = parameter.initializer.as_ref();
                                value.map_or(Value::Undefined, |value| self.visit(value, context))
                            };
                            match arguments.get(index) {
                                None | Some(Value::Undefined) => default(),
                                Some(value) => value.clone(),
                            }
                        }
                    };
                    if let BindingPattern::BindingIdentifier(id) = &parameter.pattern {
                        parameters.insert(id.name.as_str(), value);
                    } else {
                        add_names(&parameter.pattern, &mut |name| {
                            parameters.insert(name, UNKNOWN);
                        });
                    }
                }
                if let Some(rest) = &function.params.rest {
                    let rest_arguments = arguments.map(|arguments| {
                        let start = function.params.items.len().min(arguments.len());
                        Value::Array(arguments[start..].into())
                    });
                    let value = rest_arguments.unwrap_or(UNKNOWN);
                    if let BindingPattern::BindingIdentifier(id) = &rest.rest.argument {
                        parameters.insert(id.name.as_str(), value);
                    }
                }
                let context = Context {
                    scope,
                    parameters: Some(&parameters),
                    depth: context.depth + 1,
                    ..context
                };
                self.visit(expression, context)
            }
            Some(None) => Value::Undefined,
            None => UNKNOWN,
        };
        if matches!(value, Value::Dynamic(_)) {
            return self.module_with_providers(function, scope, place).unwrap_or(value);
        }
        value
    }

    /// The NgModule of a function that returns a `ModuleWithProviders`
    /// (`createModuleWithProvidersResolver`).
    fn module_with_providers(
        &self,
        function: &'a Function<'a>,
        scope: ScopeId,
        place: SourceRange,
    ) -> Option<Value> {
        let returned = &function.return_type.as_ref()?.type_annotation;
        let context = Context { scope, parameters: None, container: place, depth: 0 };
        match self.module_type(returned, scope)? {
            ModuleType::Type(ty) => match ty {
                TSType::TSTypeReference(reference) => self.entity(&reference.type_name, context),
                TSType::TSImportType(import) => self.import_type(import, context),
                _ => None,
            },
            ModuleType::Query(name) => self.entity(name, context),
        }
        .and_then(|value| match value {
            Value::Reference(ng_module) => {
                let ng_module = Referenced { place: Local(place), ..*ng_module };
                Some(Value::ModuleWithProviders(Box::new(ng_module)))
            }
            _ => None,
        })
    }

    /// The type of the NgModule in the type of a `ModuleWithProviders`.
    fn module_type(&self, ty: &'a TSType<'a>, scope: ScopeId) -> Option<ModuleType<'a>> {
        match ty {
            // `_reflectModuleFromTypeParam`
            TSType::TSTypeReference(reference) => {
                let name = &reference.type_name;
                if !self.names.is_core_type(scope, name, "ModuleWithProviders") {
                    return None;
                }
                let [ng_module] = reference.type_arguments.as_ref()?.params.as_slice() else {
                    return None;
                };
                Some(ModuleType::Type(ng_module))
            }
            // `_reflectModuleFromLiteralType`: `ModuleWithProviders & { ngModule: X }`
            TSType::TSIntersectionType(intersection) => {
                let literals = intersection.types.iter().filter_map(|ty| match ty {
                    TSType::TSTypeLiteral(literal) => Some(&literal.members),
                    _ => None,
                });
                literals.flatten().find_map(|member| {
                    let TSSignature::TSPropertySignature(property) = member else { return None };
                    let PropertyKey::StaticIdentifier(name) = &property.key else { return None };
                    let ty = &property.type_annotation.as_ref()?.type_annotation;
                    match ty {
                        _ if name.name != "ngModule" => None,
                        TSType::TSTypeQuery(query) => {
                            let name = query.expr_name.as_ts_type_name()?;
                            Some(ModuleType::Query(name))
                        }
                        TSType::TSTypeReference(_) => Some(ModuleType::Type(ty)),
                        _ => None,
                    }
                })
            }
            _ => None,
        }
    }

    /// `visitType`
    fn visit_type(&self, ty: &'a TSType<'a>, context: Context<'_, 'a>) -> Value {
        let dynamic = Value::Dynamic(self.place(ty.span()));
        if !self.can_go_on(context.depth) {
            return dynamic;
        }
        let context = Context { depth: context.depth + 1, ..context };
        match ty {
            TSType::TSNullKeyword(_) => Value::Null,
            TSType::TSLiteralType(literal) => match &literal.literal {
                TSLiteral::BooleanLiteral(literal) => Value::Boolean(literal.value),
                TSLiteral::NumericLiteral(literal) => Value::Number(literal.value),
                TSLiteral::StringLiteral(literal) => string(literal.value.as_str()),
                TSLiteral::UnaryExpression(unary) => {
                    match self.operand(self.visit(&unary.argument, context)) {
                        Operand::Primitive(value) => {
                            evaluate_unary(unary.operator, &value).map_or(dynamic, from_primitive)
                        }
                        _ => dynamic,
                    }
                }
                TSLiteral::TemplateLiteral(template) => self.template(template, context),
                TSLiteral::BigIntLiteral(_) => dynamic,
            },
            TSType::TSTupleType(tuple) => {
                let elements = tuple.element_types.iter();
                Value::Array(elements.map(|element| self.tuple_element(element, context)).collect())
            }
            TSType::TSNamedTupleMember(member) => self.tuple_element(&member.element_type, context),
            TSType::TSTypeOperatorType(operator)
                if operator.operator == TSTypeOperatorOperator::Readonly =>
            {
                self.visit_type(&operator.type_annotation, context)
            }
            TSType::TSParenthesizedType(inner) => self.visit_type(&inner.type_annotation, context),
            TSType::TSIntersectionType(intersection) => {
                let values = intersection.types.iter().map(|ty| self.visit_type(ty, context));
                let mut values = values.filter(|value| match value {
                    Value::Dynamic(_) => false,
                    Value::Reference(referenced) => !self.is_variable(&referenced.symbol),
                    _ => true,
                });
                values.next().unwrap_or(dynamic)
            }
            TSType::TSTypeQuery(query) => match &query.expr_name {
                TSTypeQueryExprName::TSImportType(import) => {
                    self.import_type(import, context).unwrap_or(dynamic)
                }
                name => {
                    let name = name.as_ts_type_name();
                    name.and_then(|name| self.entity(name, context)).unwrap_or(dynamic)
                }
            },
            TSType::TSTypeReference(reference) => {
                if let TSTypeName::IdentifierReference(id) = &reference.type_name
                    && id.name == "ReturnType"
                    && let Some(arguments) = &reference.type_arguments
                    && let [function] = arguments.params.as_slice()
                    && let Value::Reference(function) = self.visit_type(function, context)
                {
                    return self.return_type(*function, context).unwrap_or(dynamic);
                }
                self.class_type(&reference.type_name, context).unwrap_or(dynamic)
            }
            TSType::TSImportType(import) => self.import_type(import, context).unwrap_or(dynamic),
            _ => dynamic,
        }
    }

    fn tuple_element(&self, element: &'a TSTupleElement<'a>, context: Context<'_, 'a>) -> Value {
        element.as_ts_type().map_or_else(
            || Value::Dynamic(self.place(element.span())),
            |element| self.visit_type(element, context),
        )
    }

    /// `visitImportType`
    fn import_type(&self, import: &TSImportType<'a>, context: Context<'_, 'a>) -> Option<Value> {
        let mut path = Vec::new();
        let mut qualifier = import.qualifier.as_ref()?;
        loop {
            match qualifier {
                TSImportTypeQualifier::Identifier(id) => {
                    path.push(Name::from(id.name.as_str()));
                    break;
                }
                TSImportTypeQualifier::QualifiedName(name) => {
                    path.push(Name::from(name.right.name.as_str()));
                    qualifier = &name.left;
                }
            }
        }
        path.reverse();
        let root = Root::Import(self.names.type_import(import)?);
        let symbol = SymbolRef { root, path: path.into_boxed_slice() };
        let place = Local(context.container);
        Some(Value::Reference(Box::new(Referenced { symbol, place, is_forward: false })))
    }

    /// `ReturnType<typeof function>` of a function with the type `ModuleWithProviders<T>`: `T`.
    fn return_type(&self, function: Referenced, context: Context<'_, 'a>) -> Option<Value> {
        if matches!(function.symbol.root, Root::Import(_) | Root::Foreign { .. }) {
            return Some(Value::Call(Box::new(function)));
        }
        let (function, scope) = self.function(&function.symbol, context.scope)?;
        self.module_with_providers(function, scope, context.container)
    }

    /// The class that a type names. A name that is imported could be another type.
    fn class_type(&self, name: &'a TSTypeName<'a>, context: Context<'_, 'a>) -> Option<Value> {
        match self.entity(name, context)? {
            Value::Reference(referenced) => {
                let root = &referenced.symbol.root;
                let is_class = match root {
                    Root::Class(_) => referenced.symbol.path.is_empty(),
                    Root::Import(_) | Root::Foreign { .. } | Root::Global(_) => true,
                    Root::Declaration(_) | Root::TypeParameter(_) => false,
                };
                is_class.then_some(Value::Reference(referenced))
            }
            _ => None,
        }
    }

    /// The value of a name with its qualifiers in a type.
    fn entity(&self, name: &'a TSTypeName<'a>, context: Context<'_, 'a>) -> Option<Value> {
        match name {
            TSTypeName::IdentifierReference(id) => Some(self.declared(id.name.as_str(), context)),
            TSTypeName::QualifiedName(entity) => {
                let member = entity.right.name.as_str();
                if let Some(blocks) = self.namespace(&entity.left, context.scope, 0) {
                    return Some(self.declared_in(member, &blocks, context));
                }
                match self.entity(&entity.left, context)? {
                    Value::Reference(object) => Some(self.member_of(*object, member, context)),
                    _ => None,
                }
            }
            TSTypeName::ThisExpression(_) => None,
        }
    }

    fn is_variable(&self, symbol: &SymbolRef) -> bool {
        let Root::Declaration(name) = &symbol.root else { return false };
        let declared = self.names.bindings(ScopeId::FILE).get(name.as_str());
        matches!(declared.and_then(|declared| declared.value), Some(Bound::Variable { .. }))
    }

    /// The value of something that another file decides, if that is known.
    pub fn closed(&self, value: Value) -> Value {
        self.from_start(|| self.close(value))
    }

    fn close(&self, value: Value) -> Value {
        let Some(others) = self.others else { return value };
        let known = match &value {
            Value::Reference(referenced) if is_open(&value) => others.value(&referenced.symbol),
            Value::Call(called) => others.call(&called.symbol, &[]),
            Value::Pending => None,
            Value::Circular => Some(value),
            _ => return value,
        };
        self.foreign(known)
    }

    /// Whether a value is true in a condition.
    fn truth(&self, value: Value) -> Result<bool, Value> {
        let value = match value {
            Value::Reference(_) if self.others.is_some() => match self.close(value) {
                Value::Reference(_) => return Ok(true),
                value => value,
            },
            value => self.close(value),
        };
        match value {
            Value::Dynamic(_) => Err(UNKNOWN),
            value if is_open(&value) => Err(Value::Pending),
            Value::Null | Value::Undefined => Ok(false),
            Value::Boolean(value) => Ok(value),
            Value::Number(value) => Ok(value != 0.0 && !value.is_nan()),
            Value::String(value) => Ok(!value.is_empty()),
            _ => Ok(true),
        }
    }

    /// The primitive value of an operand (`literal`).
    fn operand(&self, value: Value) -> Operand {
        let value = match self.close(value) {
            Value::EnumMember { value, .. } => *value,
            value => value,
        };
        match value {
            Value::Null => Operand::Primitive(Primitive::Null),
            Value::Undefined => Operand::Primitive(Primitive::Undefined),
            Value::Boolean(value) => Operand::Primitive(Primitive::Bool(value)),
            Value::Number(value) => Operand::Primitive(Primitive::Number(value)),
            Value::String(value) => Operand::Primitive(Primitive::String(value.to_string())),
            value if self.others.is_none() && is_open(&value) => Operand::Pending,
            _ => Operand::Dynamic,
        }
    }
}

/// The type of the NgModule of a `ModuleWithProviders`.
enum ModuleType<'a> {
    Type(&'a TSType<'a>),
    /// `typeof X`
    Query(&'a TSTypeName<'a>),
}

/// The entries of a `Map`.
#[derive(Default)]
struct Entries {
    entries: Vec<(Name, Value)>,
    /// The places of the entries, once there are many.
    places: FxHashMap<Name, usize>,
}

impl Entries {
    fn set(&mut self, name: Name, value: Value) {
        const MANY: usize = 16;
        let count = self.entries.len();
        let known = if count < MANY {
            self.entries.iter().position(|(known, _)| *known == name)
        } else {
            if self.places.is_empty() {
                let names = self.entries.iter().map(|(name, _)| name.clone());
                self.places = names.zip(0..).collect();
            }
            self.places.get(&name).copied()
        };
        if let Some(known) = known {
            self.entries[known].1 = value;
            return;
        }
        if count >= MANY {
            self.places.insert(name.clone(), count);
        }
        self.entries.push((name, value));
    }

    fn finish(self) -> Box<[(Name, Value)]> {
        self.entries.into_boxed_slice()
    }
}

/// A dynamic value inside of an expression. The expression around it gives it a place.
const UNKNOWN: Value = Value::Dynamic(Local(SourceRange { start: 0, end: 0 }));

fn string(text: Option<&str>) -> Value {
    text.map_or(UNKNOWN, |text| Value::String(Name::from(text)))
}

fn from_primitive(value: Primitive) -> Value {
    match value {
        Primitive::Null => Value::Null,
        Primitive::Undefined => Value::Undefined,
        Primitive::Bool(value) => Value::Boolean(value),
        Primitive::Number(value) => Value::Number(value),
        Primitive::String(value) => Value::String(Name::from(value)),
    }
}

fn length<T>(values: &[T]) -> u32 {
    u32::try_from(values.len()).unwrap_or(u32::MAX)
}

/// Whether another file decides what a value is.
pub fn is_open(value: &Value) -> bool {
    match value {
        Value::Reference(referenced) => {
            matches!(referenced.symbol.root, Root::Import(_) | Root::Foreign { .. })
        }
        Value::Call(_) | Value::Spread(_) | Value::Pending => true,
        _ => false,
    }
}

/// Whether a value has something in it that another file decides.
pub fn has_open(value: &Value) -> bool {
    match value {
        Value::Array(values) => values.iter().any(has_open),
        Value::Object(entries) => entries.iter().any(|(_, value)| has_open(value)),
        Value::EnumMember { value, .. } => has_open(value),
        value => is_open(value),
    }
}

/// Whether a value has something in it that is computed with a value of another file.
pub fn is_pending(value: &Value) -> bool {
    match value {
        Value::Pending => true,
        Value::Array(values) => values.iter().any(is_pending),
        Value::Spread(spread) => is_pending(&spread.value),
        Value::Object(entries) => entries.iter().any(|(_, value)| is_pending(value)),
        Value::EnumMember { value, .. } => is_pending(value),
        _ => false,
    }
}

/// Whether a value has something in it that cannot be evaluated.
pub fn is_dynamic(value: &Value) -> bool {
    match value {
        Value::Dynamic(_) => true,
        Value::Array(values) => values.iter().any(is_dynamic),
        Value::Spread(spread) => is_dynamic(&spread.value),
        Value::Object(entries) => entries.iter().any(|(_, value)| is_dynamic(value)),
        _ => false,
    }
}

fn binds(pattern: &BindingPattern<'_>, name: &str) -> bool {
    pattern.any_binding_identifiers(&mut |id| id.name == name)
}

/// The `return` of a body, if it has nothing else.
pub fn returned<'a>(body: &'a FunctionBody<'a>) -> Option<&'a ReturnStatement<'a>> {
    match body.statements.as_slice() {
        [Statement::ReturnStatement(returned)] if body.directives.is_empty() => Some(returned),
        _ => None,
    }
}

/// `X` in `() => X` (`expandForwardRef`)
pub fn expand_forward_ref<'a>(argument: &'a Expression<'a>) -> Option<&'a Expression<'a>> {
    match unwrap_expression(argument) {
        Expression::ArrowFunctionExpression(function) => match function.get_expression() {
            Some(expression) => Some(expression),
            None => returned(function.get_function_body()?)?.argument.as_ref(),
        },
        Expression::FunctionExpression(function) => {
            returned(function.body.as_deref()?)?.argument.as_ref()
        }
        _ => None,
    }
}

/// An expression without the parentheses and `as` around it (`unwrapExpression`).
pub fn unwrap_expression<'a>(mut expression: &'a Expression<'a>) -> &'a Expression<'a> {
    loop {
        expression = match expression {
            Expression::ParenthesizedExpression(inner) => &inner.expression,
            Expression::TSAsExpression(inner) => &inner.expression,
            _ => return expression,
        };
    }
}
