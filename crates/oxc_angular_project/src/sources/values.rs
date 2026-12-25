//! The values of a file, with what other files decide left open.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`, `src/ngtsc/partial_evaluator/src/interpreter.ts`
//! and `annotations/ng_module/src/module_with_providers.ts`.
//!
//! Upstream evaluates through the whole program. Here an import stays a reference, and what is
//! computed with one is an [`Open`] operation on it: the [evaluator](crate::evaluator) of the project
//! goes on from there. Names of the file are not left: their values are put in their place, and the
//! functions of the file are applied. So a record only changes if the values in it do.

use std::cell::{Cell, RefCell};

use oxc_angular_binder::offsets::SourceRange;
use oxc_angular_compiler::component::AngularVersion;
use oxc_angular_compiler::component::metadata_reader::{Primitive, number_to_string};
use oxc_ast::ast::{
    Argument, ArrayExpression, ArrayExpressionElement, BindingPattern, CallExpression,
    ChainElement, Expression, Function, FunctionBody, LogicalOperator, ObjectExpression,
    ObjectPropertyKind, PropertyKey, ReturnStatement, Statement, TSEnumDeclaration,
    TSEnumMemberName, TSImportType, TSImportTypeQualifier, TSLiteral, TSModuleReference,
    TSSignature, TSTupleElement, TSType, TSTypeName, TSTypeOperatorOperator, TSTypeQueryExprName,
    TemplateLiteral, VariableDeclarator,
};
use oxc_span::{GetSpan, Span};
use oxc_str::JSStr;
use rustc_hash::{FxHashMap, FxHashSet};

use super::declarations::parameter_type;
use super::names::{
    Bound, CORE, ElementKey, Meaning, Names, ScopeId, StaticNode, add_names, path_to_binding,
    static_members,
};
use crate::operators::{self, Entries, Evaluated as _, Operand, Outcome};
use crate::record::{
    Expression as Evaluated, FunctionExpression, Local, Name, Open, Parameter, Place, Property,
    Referenced, Returned, Root, SymbolRef, Value,
};

/// How deep expressions, and the constants that they name, are followed.
const MAX_DEPTH: u32 = 200;

/// How many expressions one evaluation looks at. `const B = [...A, ...A]` can grow exponentially.
const MAX_STEPS: u32 = 1 << 18;

/// Evaluates expressions of a file (`StaticInterpreter`).
pub struct Interpreter<'n, 'f, 'a> {
    names: &'n Names<'f, 'a>,
    angular_version: Option<AngularVersion>,
    steps: Cell<u32>,
    /// Where the variables start that are being evaluated.
    path: RefCell<Vec<u32>>,
    /// Where the functions start that are being applied.
    calls: RefCell<Vec<u32>>,
    /// The functions of the file that values name, see [`Self::functions`].
    functions: RefCell<FxHashSet<&'a str>>,
}

/// Where an expression is evaluated (`Context`).
#[derive(Clone, Copy)]
struct Context<'c, 'a> {
    scope: ScopeId,
    /// The parameters of the function that is being called.
    parameters: Option<&'c FxHashMap<&'a str, Value>>,
    /// The expression that is evaluated for the metadata. Errors are reported in it.
    container: SourceRange,
    /// Whether another file decides if the expression is evaluated at all.
    is_undecided: bool,
    /// Whether a type is an element of a list in a declaration file, and not that of a variable.
    is_in_list: bool,
    depth: u32,
}

impl Context<'_, '_> {
    fn new(scope: ScopeId, container: SourceRange) -> Self {
        Self {
            scope,
            parameters: None,
            container,
            is_undecided: false,
            is_in_list: false,
            depth: 0,
        }
    }
}

impl<'n, 'f, 'a> Interpreter<'n, 'f, 'a> {
    /// Evaluates the expressions of a file as a version of Angular does; `None` for the newest.
    pub fn new(names: &'n Names<'f, 'a>, angular_version: Option<AngularVersion>) -> Self {
        Self {
            names,
            angular_version,
            steps: Cell::new(0),
            path: RefCell::default(),
            calls: RefCell::default(),
            functions: RefCell::default(),
        }
    }

    /// The names of the file.
    pub fn names(&self) -> &'n Names<'f, 'a> {
        self.names
    }

    /// The functions at the top level that were named since the last time. A value can have the name
    /// of one: for a function that calls itself as often as another file says, or one in an object
    /// that another file has. So the record needs them, exported or not.
    pub fn functions(&self) -> FxHashSet<&'a str> {
        self.functions.take()
    }

    fn is_since(&self, change: impl Fn(&AngularVersion) -> bool) -> bool {
        self.angular_version.as_ref().is_none_or(change)
    }

    /// Evaluates an expression that is written in a scope.
    pub fn evaluate(&self, expression: &'a Expression<'a>, scope: ScopeId) -> Evaluated {
        self.steps.set(0);
        let container = self.names.file.range(expression.span());
        let value = self.visit(expression, Context::new(scope, container));
        Evaluated { value, place: Local(container) }
    }

    /// The value of an element of a list in a declaration file.
    pub fn evaluate_type(&self, ty: &'a TSType<'a>, scope: ScopeId) -> Evaluated {
        self.steps.set(0);
        let container = self.names.file.range(ty.span());
        let context = Context { is_in_list: true, ..Context::new(scope, container) };
        Evaluated { value: self.visit_type(ty, context), place: Local(container) }
    }

    /// The value of a variable, by its declaration.
    pub fn evaluate_variable(
        &self,
        name: &'a str,
        declarator: &'a VariableDeclarator<'a>,
        is_declared: bool,
        scope: ScopeId,
    ) -> Value {
        self.steps.set(0);
        let context = Context::new(scope, self.names.file.range(declarator.span));
        self.variable(name, declarator, is_declared, context)
    }

    /// The value of an expression that is a declaration by itself, such as a default export.
    pub fn evaluate_constant(&self, expression: &'a Expression<'a>, scope: ScopeId) -> Value {
        self.steps.set(0);
        let container = self.names.file.range(expression.span());
        self.visit_direct(expression, Context::new(scope, container))
    }

    /// The value of a name in a scope.
    pub fn evaluate_name(&self, name: &'a str, scope: ScopeId) -> Value {
        self.steps.set(0);
        self.declared(name, Context::new(scope, SourceRange { start: 0, end: 0 }))
    }

    /// The members of an enum.
    pub fn evaluate_enum(
        &self,
        declaration: &'a TSEnumDeclaration<'a>,
        scope: ScopeId,
    ) -> Box<[(Name, Value)]> {
        self.steps.set(0);
        let container = self.names.file.range(declaration.span);
        self.enumeration(declaration, Context::new(scope, container))
    }

    /// What a function returns.
    pub fn returns(&self, function: &'a Function<'a>, scope: ScopeId) -> Returned {
        self.steps.set(0);
        let container = self.names.file.range(function.span);
        let context = Context::new(scope, container);
        let ng_module = self.module_with_providers(function, scope, container).map(Box::new);
        let Some(expression) = function.body.as_deref().and_then(returned) else {
            return Returned { ng_module, ..Returned::unknown() };
        };
        let Some(expression) = &expression.argument else {
            return Returned { value: Value::Undefined, ..Returned::unknown() };
        };
        let mut names = FxHashMap::default();
        let mut parameters = Vec::new();
        for node in parameters_of(function) {
            let index = length(&parameters);
            let default = node.default.map(|default| {
                self.visit(default, Context { parameters: Some(&names), ..context })
            });
            parameters.push(Parameter { default, is_rest: node.is_rest });
            let value = |name: &str| open(Open::Parameter { index, name: Some(name.into()) });
            node.bind(value, &mut names);
        }
        self.calls.borrow_mut().push(function.span.start);
        let value = self.visit(expression, Context { parameters: Some(&names), ..context });
        self.calls.borrow_mut().pop();
        if !has_parameter(&value) {
            parameters.clear();
        }
        let ng_module = ng_module.filter(|_| value.is_dynamic() || is_open(&value));
        Returned { value, parameters: parameters.into_boxed_slice(), ng_module }
    }

    fn place(&self, span: Span) -> Place {
        self.names.file.place(span)
    }

    fn visit(&self, expression: &'a Expression<'a>, context: Context<'_, 'a>) -> Value {
        let steps = self.steps.get() + 1;
        self.steps.set(steps);
        let dynamic = Value::Dynamic(self.place(expression.span()));
        if steps > MAX_STEPS || context.depth > MAX_DEPTH {
            return dynamic;
        }
        let context = Context { depth: context.depth + 1, ..context };
        match self.visit_expression(expression, context) {
            // An expression with something dynamic in it is dynamic itself (`fromDynamicInput`).
            Value::Dynamic(_) | Value::Function(_) => dynamic,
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
                let test = self.visit(&conditional.test, context);
                match operators::truth(&test) {
                    Outcome::Known(true) => self.visit(&conditional.consequent, context),
                    Outcome::Known(false) => self.visit(&conditional.alternate, context),
                    Outcome::Dynamic => UNKNOWN,
                    Outcome::Open => {
                        let context = Context { is_undecided: true, ..context };
                        let yes = self.visit(&conditional.consequent, context);
                        let no = self.visit(&conditional.alternate, context);
                        open(Open::Conditional { test, yes, no })
                    }
                }
            }
            Expression::UnaryExpression(unary) => {
                let value = self.visit(&unary.argument, context);
                let operator = unary.operator;
                or_open(operators::unary(operator, &value), || Open::Unary { operator, value })
            }
            Expression::BinaryExpression(binary) => {
                let left = self.visit(&binary.left, context);
                let right = self.visit(&binary.right, context);
                let operator = binary.operator;
                or_open(operators::binary(operator, &left, &right), || Open::Binary {
                    operator,
                    left,
                    right,
                })
            }
            Expression::LogicalExpression(logical) => {
                let left = self.visit(&logical.left, context);
                let right = self.visit(&logical.right, context);
                let is_and = logical.operator == LogicalOperator::And;
                if logical.operator == LogicalOperator::Coalesce {
                    return UNKNOWN;
                }
                match operators::takes_right(is_and, &left, &right) {
                    Outcome::Known(true) => right,
                    Outcome::Known(false) => left,
                    Outcome::Dynamic => UNKNOWN,
                    Outcome::Open => open(Open::Logical { is_and, left, right }),
                }
            }
            Expression::ParenthesizedExpression(inner) => self.visit(&inner.expression, context),
            Expression::TSAsExpression(inner) => self.visit(&inner.expression, context),
            Expression::TSNonNullExpression(inner) => self.visit(&inner.expression, context),
            _ => UNKNOWN,
        }
    }

    /// The value of a property, an argument or a constant. A function there keeps what a
    /// `transform` needs, which `{ ...ns }` also gets from the constants of a module.
    fn visit_direct(&self, expression: &'a Expression<'a>, context: Context<'_, 'a>) -> Value {
        let (type_parameters, parameters) = match expression {
            Expression::ArrowFunctionExpression(function) => {
                (&function.type_parameters, &function.params)
            }
            Expression::FunctionExpression(function) => {
                (&function.type_parameters, &function.params)
            }
            _ => return self.visit(expression, context),
        };
        let transform = parameter_type(self.names, type_parameters, parameters, context.scope);
        let place = self.place(expression.span());
        Value::Function(Box::new(FunctionExpression { place, transform, origin: None }))
    }

    fn template(&self, template: &'a TemplateLiteral<'a>, context: Context<'_, 'a>) -> Value {
        let mut parts = Vec::new();
        let mut text = String::new();
        for (index, quasi) in template.quasis.iter().enumerate() {
            let Some(cooked) = quasi.value.cooked.and_then(JSStr::as_str) else {
                return UNKNOWN;
            };
            text.push_str(cooked);
            if let Some(expression) = template.expressions.get(index) {
                let value = self.visit(expression, context);
                match operators::text(&value) {
                    Outcome::Known(value) => text.push_str(&value),
                    Outcome::Open => parts.push((Name::from(std::mem::take(&mut text)), value)),
                    Outcome::Dynamic => return UNKNOWN,
                }
            }
        }
        let end = Name::from(text);
        if parts.is_empty() {
            return Value::String(end);
        }
        open(Open::Template { parts: parts.into_boxed_slice(), end })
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
                    let value = self.visit(&spread.argument, context);
                    self.add_spread(value, spread.span, &mut values);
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

    /// Adds the elements of `...value`.
    fn add_spread(&self, value: Value, span: Span, values: &mut Vec<Value>) {
        match value {
            Value::Array(spread) => {
                self.steps.set(self.steps.get().saturating_add(length(&spread)));
                values.extend(spread);
            }
            value if is_open(&value) => values.push(self.spread(value, span)),
            _ => values.push(Value::Dynamic(self.place(span))),
        }
    }

    fn object(&self, object: &'a ObjectExpression<'a>, context: Context<'_, 'a>) -> Value {
        let mut entries = Entries::default();
        // The same in the order of the source, once a key is not known.
        let mut all: Option<Vec<Property>> = None;
        for property in &object.properties {
            match property {
                ObjectPropertyKind::ObjectProperty(property) => {
                    let key = self.key(&property.key, context);
                    if key.is_dynamic() {
                        return UNKNOWN;
                    }
                    let value = match &property.value {
                        Expression::Identifier(id) if property.shorthand => {
                            self.shorthand(id.name.as_str(), property.span, context)
                        }
                        // Nobody asks for the parameters of another function.
                        value if matches!(&key, Value::String(name) if name == "transform") => {
                            self.visit_direct(value, context)
                        }
                        value => self.visit(value, context),
                    };
                    match (&mut all, key) {
                        (Some(all), key) => all.push(Property::Entry { key, value }),
                        (None, Value::String(name)) => entries.set(name, value),
                        (None, key) => {
                            let known = properties(std::mem::take(&mut entries));
                            let known = known.chain([Property::Entry { key, value }]);
                            all = Some(known.collect());
                        }
                    }
                }
                ObjectPropertyKind::SpreadProperty(spread) => {
                    match (self.visit(&spread.argument, context), &mut all) {
                        (Value::Object(spread), None) => {
                            self.steps.set(self.steps.get().saturating_add(length(&spread)));
                            for (name, value) in spread {
                                entries.set(name, value);
                            }
                        }
                        (value @ Value::Object(_), Some(all)) => all.push(Property::Spread(value)),
                        (value, all) if is_open(&value) => {
                            let known = properties(std::mem::take(&mut entries));
                            let all = all.get_or_insert_with(|| known.collect());
                            all.push(Property::Spread(value));
                        }
                        _ => return UNKNOWN,
                    }
                }
                ObjectPropertyKind::MethodProperty(_) => return UNKNOWN,
            }
        }
        all.map_or_else(
            || Value::Object(entries.finish().into_boxed_slice()),
            |all| open(Open::Object(all.into_boxed_slice())),
        )
    }

    /// The name of a property (`stringNameFromPropertyName`): a string, something open or dynamic.
    fn key(&self, key: &'a PropertyKey<'a>, context: Context<'_, 'a>) -> Value {
        match key {
            PropertyKey::StaticIdentifier(id) => Value::String(Name::from(id.name.as_str())),
            PropertyKey::StaticStringLiteral(literal) => string(literal.value.as_str()),
            PropertyKey::StaticNumericLiteral(literal) => {
                Value::String(Name::from(number_to_string(literal.value)))
            }
            key => {
                let Some(expression) = key.as_expression() else { return UNKNOWN };
                match self.visit(expression, context) {
                    value if matches!(value, Value::String(_)) || is_open(&value) => value,
                    _ => UNKNOWN,
                }
            }
        }
    }

    /// `{ name }`. TypeScript finds no value for an import here.
    fn shorthand(&self, name: &'a str, span: Span, context: Context<'_, 'a>) -> Value {
        if let Some(value) = context.parameters.and_then(|parameters| parameters.get(name)) {
            return match value {
                Value::Open(value) => match **value {
                    Open::Parameter { index, .. } => open(Open::Parameter { index, name: None }),
                    _ => Value::Open(value.clone()),
                },
                value => value.clone(),
            };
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
        // (`getOriginForDiagnostics`), and what the file can use (`getIdentityIn`).
        let container = context.container;
        let place = || {
            let range = self.names.file.range(span);
            let is_in_container = range.start >= container.start && range.end <= container.end;
            Local(if is_in_container { range } else { container })
        };
        match &mut value {
            Value::Reference(referenced) if !referenced.is_forward => {
                if referenced.place.0 == container {
                    referenced.place = place();
                }
                if referenced.named_by.is_none() && !referenced.symbol.path.is_empty() {
                    referenced.named_by = Some(Name::from(name));
                }
                value
            }
            Value::Open(operation) => {
                if let Open::Named { place: named_at, .. } = &mut **operation {
                    if named_at.0 == container {
                        *named_at = place();
                    }
                    return value;
                }
                if !is_reference_possible(operation) {
                    return value;
                }
                open(Open::Named { value, name: Name::from(name), place: place() })
            }
            _ => value,
        }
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
            Bound::Enum(declaration) => Value::Object(self.enumeration(declaration, context)),
            Bound::Function { .. } | Bound::Namespace(_) => {
                if context.scope == ScopeId::FILE {
                    self.functions.borrow_mut().insert(name);
                }
                Self::reference_to(name, context)
            }
            Bound::Alias(import) => {
                let TSModuleReference::QualifiedName(entity) = &import.module_reference else {
                    return UNKNOWN;
                };
                let block = self.namespace(&entity.left, context.scope, 0);
                let member = entity.right.name.as_str();
                block.map_or(UNKNOWN, |scopes| self.declared_in(member, &scopes, context))
            }
            // The file has no name for them.
            Bound::Expression(_) | Bound::UnnamedClass(_) => UNKNOWN,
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
            // Upstream does not end.
            return UNKNOWN;
        }
        let context = Context { parameters: None, is_in_list: false, ..context };
        self.path.borrow_mut().push(start);
        let value = match (&declarator.id, &declarator.init) {
            (BindingPattern::BindingIdentifier(_), Some(value)) => {
                self.visit_direct(value, context)
            }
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
                self.destructured(pattern, name, value, context)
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
    ) -> Value {
        path_to_binding(pattern, name).into_iter().fold(value, |value, element| match element.key {
            Some(ElementKey::Name(key)) => self.member(value, key, context),
            #[expect(clippy::cast_precision_loss, reason = "no pattern is that long")]
            Some(ElementKey::Index(index)) => self.indexed(value, index as f64, context),
            None => UNKNOWN,
        })
    }

    /// `visitEnumDeclaration`
    fn enumeration(
        &self,
        declaration: &'a TSEnumDeclaration<'a>,
        context: Context<'_, 'a>,
    ) -> Box<[(Name, Value)]> {
        let members = &declaration.body.members;
        // In a member the name of another one is a reference to its declaration, which is no value.
        let parameters =
            members.iter().filter_map(|member| Some((enum_member_name(&member.id)?, UNKNOWN)));
        let parameters = parameters.collect::<FxHashMap<_, _>>();
        let context = Context { parameters: Some(&parameters), ..context };
        let mut entries = Entries::default();
        for (index, member) in members.iter().enumerate() {
            let Some(name) = enum_member_name(&member.id).map(Name::from) else { continue };
            #[expect(clippy::cast_precision_loss, reason = "no enum has that many members")]
            let value = match &member.initializer {
                Some(value) => self.visit(value, context),
                None if self.is_since(AngularVersion::numbers_enum_members) => {
                    Value::Number(index as f64)
                }
                None => Value::Undefined,
            };
            let value = Value::EnumMember {
                of: Name::from(declaration.id.name.as_str()),
                name: name.clone(),
                value: Box::new(value),
            };
            entries.set(name, value);
        }
        entries.finish().into_boxed_slice()
    }

    /// `object.name` (`accessHelper`)
    fn member(&self, object: Value, name: &str, context: Context<'_, 'a>) -> Value {
        match object {
            Value::Object(entries) => {
                let entry = entries.into_iter().find(|(known, _)| known == name);
                entry.map_or(Value::Undefined, |(_, value)| value)
            }
            #[expect(clippy::cast_precision_loss, reason = "no array is that long")]
            Value::Array(values) if name == "length" && !values.iter().any(is_spread) => {
                Value::Number(values.len() as f64)
            }
            Value::Reference(referenced) => self.member_of(*referenced, name, context),
            object
                if is_open(&object)
                    || matches!(
                        (&object, name),
                        (Value::Array(_), "length" | "slice" | "concat")
                    )
                    || matches!((&object, name), (Value::String(_), "concat")) =>
            {
                open(Open::Member { object, name: Name::from(name) })
            }
            _ => UNKNOWN,
        }
    }

    fn member_of(&self, object: Referenced, name: &str, context: Context<'_, 'a>) -> Value {
        let symbol = object.symbol;
        let member = |root, path| {
            let place = Local(context.container);
            let symbol = SymbolRef { root, path };
            let (named_by, is_forward) = (None, false);
            Value::Reference(Box::new(Referenced { symbol, place, named_by, is_forward }))
        };
        match symbol.root {
            Root::Class(class) if symbol.path.is_empty() => {
                let node = &self.names.classes[class as usize];
                let members = static_members(node.class);
                match members.into_iter().find(|(known, _)| *known == name) {
                    Some((_, StaticNode::Value(value))) => {
                        self.visit(value, Context { scope: node.scope, ..context })
                    }
                    Some(_) => member(symbol.root, [Name::from(name)].into()),
                    None => Value::Undefined,
                }
            }
            Root::Import(_) => {
                member(symbol.root, symbol.path.iter().cloned().chain([Name::from(name)]).collect())
            }
            _ => UNKNOWN,
        }
    }

    /// `object[key]`
    fn element(&self, object: Value, key: &'a Expression<'a>, context: Context<'_, 'a>) -> Value {
        let key = self.visit(key, context);
        if object.is_dynamic() {
            return UNKNOWN;
        }
        match key {
            Value::String(name) => self.member(object, name.as_str(), context),
            Value::Number(index) => self.indexed(object, index, context),
            key if is_open(&key) => open(Open::Element { object, key }),
            _ => UNKNOWN,
        }
    }

    fn indexed(&self, object: Value, index: f64, context: Context<'_, 'a>) -> Value {
        match object {
            Value::Array(values) => {
                let Some(place) = array_index(index) else {
                    return if index.fract() == 0.0 { Value::Undefined } else { UNKNOWN };
                };
                if values.iter().take(place.saturating_add(1)).any(is_spread) {
                    let object = Value::Array(values);
                    return open(Open::Element { object, key: Value::Number(index) });
                }
                values.into_iter().nth(place).unwrap_or(Value::Undefined)
            }
            object if is_open(&object) => open(Open::Element { object, key: Value::Number(index) }),
            object => self.member(object, &number_to_string(index), context),
        }
    }

    /// `visitCallExpression`
    fn call(&self, call: &'a CallExpression<'a>, context: Context<'_, 'a>) -> Value {
        let callee = match self.visit(&call.callee, context) {
            Value::Reference(callee) => callee,
            Value::Open(function) => {
                let arguments = self.arguments(call, context);
                if let Open::Member { object, name } = &*function
                    && is_known_function(&function)
                    && !(name == "slice" && arguments.iter().any(is_spread))
                {
                    let known = call_of_known_function(object, name, &arguments);
                    if let Some(value) = known {
                        if let Value::Array(values) = &value {
                            self.steps.set(self.steps.get().saturating_add(length(values)));
                        }
                        return value;
                    }
                }
                return self.open_call(Value::Open(function), arguments, call.span);
            }
            _ => return UNKNOWN,
        };
        if self.is_core(&callee.symbol, "forwardRef") {
            return self.forward_ref(call, context);
        }
        if self.is_export(&callee.symbol, "@angular/animations", "trigger") {
            // `legacyAnimationTriggerResolver`. Upstream only has it for `animations`; a trigger has
            // no meaning anywhere else.
            let name = call.arguments.first().and_then(Argument::as_expression);
            let name = name.map(|name| (Name::from("name"), self.visit(name, context)));
            return name.map_or(UNKNOWN, |name| Value::Object([name].into()));
        }
        let arguments = self.arguments(call, context);
        if matches!(callee.symbol.root, Root::Import(_)) {
            return self.open_call(Value::Reference(callee), arguments, call.span);
        }
        let Some((function, scope)) = self.function(&callee.symbol, context.scope) else {
            return UNKNOWN;
        };
        let is_open_ended = || {
            let known = arguments.iter().take_while(|value| !is_spread(value)).count();
            known < arguments.len()
                && known < parameters_of(function).filter(|it| !it.is_rest).count()
        };
        let calls_itself =
            context.is_undecided && self.calls.borrow().contains(&function.span.start);
        if calls_itself || is_open_ended() {
            return match &callee.symbol.root {
                Root::Global(_) => UNKNOWN,
                _ => self.open_call(Value::Reference(callee), arguments, call.span),
            };
        }
        self.apply(function, &arguments, self.names.file.range(call.span), scope, context)
    }

    fn open_call(&self, function: Value, arguments: Vec<Value>, span: Span) -> Value {
        let arguments = arguments.into_boxed_slice();
        open(Open::Call { function, arguments, place: self.place(span) })
    }

    fn arguments(&self, call: &'a CallExpression<'a>, context: Context<'_, 'a>) -> Vec<Value> {
        let mut values = Vec::with_capacity(call.arguments.len());
        for argument in &call.arguments {
            match argument {
                Argument::SpreadElement(spread) => {
                    let value = self.visit(&spread.argument, context);
                    self.add_spread(value, spread.span, &mut values);
                }
                argument => {
                    if let Some(argument) = argument.as_expression() {
                        values.push(self.visit_direct(argument, context));
                    }
                }
            }
        }
        values
    }

    /// `forwardRef(() => X)` (`createForwardRefResolver`)
    fn forward_ref(&self, call: &'a CallExpression<'a>, context: Context<'_, 'a>) -> Value {
        let [argument] = call.arguments.as_slice() else { return UNKNOWN };
        let Some(body) = argument.as_expression().and_then(expand_forward_ref) else {
            return UNKNOWN;
        };
        match self.visit(body, context) {
            Value::Reference(mut referenced) => {
                referenced.is_forward = true;
                Value::Reference(referenced)
            }
            value if is_open(&value) => open(Open::ForwardRef(value)),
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
            _ => false,
        }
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

    /// What a function returns (`visitFunctionBody`).
    fn apply(
        &self,
        function: &'a Function<'a>,
        arguments: &[Value],
        place: SourceRange,
        scope: ScopeId,
        context: Context<'_, 'a>,
    ) -> Value {
        let ng_module = || self.module_with_providers(function, scope, place);
        let expression = match function.body.as_deref().and_then(returned) {
            Some(ReturnStatement { argument: Some(expression), .. }) => expression,
            Some(_) => return Value::Undefined,
            None => {
                return ng_module().map_or(UNKNOWN, |it| Value::ModuleWithProviders(Box::new(it)));
            }
        };
        let depth = context.depth + 1;
        let mut names = FxHashMap::default();
        for (index, node) in parameters_of(function).enumerate() {
            let value = if node.is_rest {
                Value::Array(arguments.get(index..).unwrap_or_default().into())
            } else {
                let argument = arguments.get(index).cloned().unwrap_or(Value::Undefined);
                match node.default {
                    Some(default) if argument == Value::Undefined || is_open(&argument) => {
                        let context = Context { scope, parameters: Some(&names), depth, ..context };
                        let default = self.visit(default, context);
                        if argument == Value::Undefined {
                            default
                        } else {
                            open(Open::Argument { value: argument, default })
                        }
                    }
                    _ => argument,
                }
            };
            node.bind(|_| value, &mut names);
        }
        self.calls.borrow_mut().push(function.span.start);
        let context = Context { scope, parameters: Some(&names), depth, ..context };
        let value = self.visit(expression, context);
        self.calls.borrow_mut().pop();
        if value.is_dynamic() {
            return ng_module().map_or(value, |it| Value::ModuleWithProviders(Box::new(it)));
        }
        if is_open(&value)
            && let Some(ng_module) = ng_module()
        {
            return open(Open::Returned { value, ng_module });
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
    ) -> Option<Referenced> {
        let returned = &function.return_type.as_ref()?.type_annotation;
        let context = Context::new(scope, place);
        let value = match self.module_type(returned, scope)? {
            ModuleType::Type(ty) => match ty {
                TSType::TSTypeReference(reference) => self.entity(&reference.type_name, context),
                TSType::TSImportType(import) => self.import_type(import, context),
                _ => None,
            },
            ModuleType::Query(name) => self.entity(name, context),
        };
        match value? {
            Value::Reference(ng_module) => Some(Referenced { place: Local(place), ..*ng_module }),
            _ => None,
        }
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
        let steps = self.steps.get() + 1;
        self.steps.set(steps);
        let dynamic = Value::Dynamic(self.place(ty.span()));
        if steps > MAX_STEPS || context.depth > MAX_DEPTH {
            return dynamic;
        }
        let context = Context { depth: context.depth + 1, ..context };
        let is_since =
            |change: fn(&AngularVersion) -> bool| context.is_in_list || self.is_since(change);
        let reads_intersections = || is_since(AngularVersion::reads_intersection_types);
        let reads_references = || is_since(AngularVersion::reads_type_references);
        match ty {
            TSType::TSNullKeyword(_) => Value::Null,
            TSType::TSLiteralType(literal) => match &literal.literal {
                TSLiteral::BooleanLiteral(literal) => Value::Boolean(literal.value),
                TSLiteral::NumericLiteral(literal) => Value::Number(literal.value),
                TSLiteral::StringLiteral(literal) => string(literal.value.as_str()),
                TSLiteral::UnaryExpression(unary) => {
                    let value = self.visit(&unary.argument, context);
                    match operators::unary(unary.operator, &value) {
                        Outcome::Known(value) => from_primitive(value),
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
            TSType::TSParenthesizedType(inner) if reads_intersections() => {
                self.visit_type(&inner.type_annotation, context)
            }
            TSType::TSIntersectionType(intersection) if reads_intersections() => {
                let values = intersection.types.iter().map(|ty| self.visit_type(ty, context));
                let mut values = values.filter(|value| match value {
                    Value::Dynamic(_) => false,
                    Value::Reference(referenced) => !self.is_variable(&referenced.symbol),
                    _ => true,
                });
                match values.next() {
                    None => dynamic,
                    Some(first) => {
                        let is_open = |value: &Value| is_open(value) || is_imported(value);
                        if !is_open(&first) {
                            return first;
                        }
                        let first = std::iter::once(first);
                        open(Open::Intersection(first.chain(values).collect()))
                    }
                }
            }
            TSType::TSTypeQuery(query) => match &query.expr_name {
                TSTypeQueryExprName::TSImportType(_) if !reads_references() => dynamic,
                TSTypeQueryExprName::TSImportType(import) => {
                    self.import_type(import, context).unwrap_or(dynamic)
                }
                TSTypeQueryExprName::QualifiedName(_)
                    if !is_since(AngularVersion::reads_qualified_type_queries) =>
                {
                    dynamic
                }
                name => {
                    let name = name.as_ts_type_name();
                    name.and_then(|name| self.entity(name, context)).unwrap_or(dynamic)
                }
            },
            TSType::TSTypeReference(reference) if reads_references() => {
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
            TSType::TSImportType(import) if reads_references() => {
                self.import_type(import, context).unwrap_or(dynamic)
            }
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
        let (named_by, is_forward) = (None, false);
        Some(Value::Reference(Box::new(Referenced { symbol, place, named_by, is_forward })))
    }

    /// `ReturnType<typeof function>` of a function with the type `ModuleWithProviders<T>`: `T`.
    fn return_type(&self, function: Referenced, context: Context<'_, 'a>) -> Option<Value> {
        if matches!(function.symbol.root, Root::Import(_)) {
            return Some(open(Open::ReturnType(function)));
        }
        let (function, scope) = self.function(&function.symbol, context.scope)?;
        let ng_module = self.module_with_providers(function, scope, context.container)?;
        Some(Value::ModuleWithProviders(Box::new(ng_module)))
    }

    /// The class that a type names. What an imported name is only another file says.
    fn class_type(&self, name: &'a TSTypeName<'a>, context: Context<'_, 'a>) -> Option<Value> {
        let value = match name {
            TSTypeName::IdentifierReference(id) => {
                let root = self.names.type_root(context.scope, id.name.as_str());
                Value::reference(root, context.container)
            }
            name => self.entity(name, context)?,
        };
        let Value::Reference(class) = value else { return None };
        match &class.symbol.root {
            Root::Class(_) if class.symbol.path.is_empty() => Some(Value::Reference(class)),
            Root::Import(_) => Some(open(Open::ClassType(*class))),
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
}

/// The type of the NgModule of a `ModuleWithProviders`.
enum ModuleType<'a> {
    Type(&'a TSType<'a>),
    /// `typeof X`
    Query(&'a TSTypeName<'a>),
}

/// A dynamic value inside of an expression. The expression around it gives it a place.
const UNKNOWN: Value = Value::UNKNOWN;

fn string(text: Option<&str>) -> Value {
    text.map_or(UNKNOWN, |text| Value::String(Name::from(text)))
}

/// A primitive value.
pub fn from_primitive(value: Primitive) -> Value {
    match value {
        Primitive::Null => Value::Null,
        Primitive::Undefined => Value::Undefined,
        Primitive::Bool(value) => Value::Boolean(value),
        Primitive::Number(value) => Value::Number(value),
        Primitive::String(value) => Value::String(Name::from(value)),
    }
}

fn properties(entries: Entries<Value>) -> impl Iterator<Item = Property> {
    let entries = entries.finish().into_iter();
    entries.map(|(name, value)| Property::Entry { key: Value::String(name), value })
}

fn length<T>(values: &[T]) -> u32 {
    u32::try_from(values.len()).unwrap_or(u32::MAX)
}

fn open(operation: Open) -> Value {
    Value::Open(Box::new(operation))
}

fn or_open(outcome: Outcome<Primitive>, operation: impl FnOnce() -> Open) -> Value {
    match outcome {
        Outcome::Known(value) => from_primitive(value),
        Outcome::Open => open(operation()),
        Outcome::Dynamic => UNKNOWN,
    }
}

/// The place in an array, unless the number is none.
pub fn array_index(index: f64) -> Option<usize> {
    #[expect(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "it is a small integer"
    )]
    (index.fract() == 0.0 && (0.0..1e9).contains(&index)).then_some(index as usize)
}

/// `array.slice()`, `array.concat(...)` and `string.concat(...)` (`KnownFn`). `None` if an argument
/// is open.
fn call_of_known_function(object: &Value, name: &str, arguments: &[Value]) -> Option<Value> {
    Some(match (object, name) {
        (Value::Array(values), "slice") if arguments.is_empty() => Value::Array(values.clone()),
        (Value::Array(values), "concat") => {
            let mut values = values.to_vec();
            for argument in arguments {
                match argument {
                    Value::Array(more) => values.extend_from_slice(more),
                    // Only an array is spread, and nobody knows yet whether it is one.
                    argument if is_open(argument) => return None,
                    Value::Function(function) => values.push(Value::Dynamic(function.place)),
                    argument => values.push(argument.clone()),
                }
            }
            Value::Array(values.into_boxed_slice())
        }
        (Value::String(text), _) => {
            let mut text = text.to_string();
            let mut has_open = false;
            for argument in arguments {
                match operators::text(argument) {
                    Outcome::Known(argument) => text.push_str(&argument),
                    Outcome::Open => has_open = true,
                    Outcome::Dynamic => return Some(UNKNOWN),
                }
            }
            if has_open {
                return None;
            }
            Value::String(Name::from(text))
        }
        _ => UNKNOWN,
    })
}

/// Whether a member is one of the functions that upstream has itself.
fn is_known_function(member: &Open) -> bool {
    match member {
        Open::Member { object: Value::Array(_), name } => name == "slice" || name == "concat",
        Open::Member { object: Value::String(_), name } => name == "concat",
        _ => false,
    }
}

/// Whether an operation can have a class or a function as its value, other than a parameter: that
/// has its name already.
fn is_reference_possible(operation: &Open) -> bool {
    match operation {
        Open::Member { .. } => !is_known_function(operation),
        Open::Element { .. }
        | Open::Call { .. }
        | Open::Conditional { .. }
        | Open::Logical { .. }
        | Open::Argument { .. }
        | Open::Intersection(_)
        | Open::Returned { .. }
        | Open::ReturnType(_)
        | Open::ClassType(_) => true,
        // The reference of a `forwardRef` is synthetic.
        Open::Parameter { .. }
        | Open::Named { .. }
        | Open::Unary { .. }
        | Open::Binary { .. }
        | Open::Template { .. }
        | Open::Object(_)
        | Open::ForwardRef(_) => false,
    }
}

impl operators::Evaluated for Value {
    fn operand(&self) -> Operand<'_, Self> {
        match self {
            Self::Null => Operand::Null,
            Self::Undefined => Operand::Undefined,
            Self::Boolean(value) => Operand::Boolean(*value),
            Self::Number(value) => Operand::Number(*value),
            Self::String(value) => Operand::String(value),
            Self::Array(values) => Operand::List(values),
            Self::EnumMember { value, .. } => Operand::EnumMember(value),
            Self::Object(_) => Operand::Object,
            Self::Reference(referenced) if matches!(referenced.symbol.root, Root::Import(_)) => {
                Operand::Open
            }
            Self::Reference(_) => Operand::Object,
            Self::Open(operation) if is_known_function(operation) => Operand::Object,
            // Who asks decides whether it is dynamic.
            Self::ModuleWithProviders(_) | Self::Open(_) | Self::Spread(_) => Operand::Open,
            Self::Function(_) | Self::Dynamic(_) => Operand::Dynamic,
        }
    }
}

/// Whether another file decides what a value is.
pub fn is_open(value: &Value) -> bool {
    matches!(value.operand(), Operand::Open)
}

fn is_spread(value: &Value) -> bool {
    matches!(value, Value::Spread(_))
}

/// Whether a value has something in it that is computed with a value of another file. A name alone
/// is not.
pub fn is_pending(value: &Value) -> bool {
    match value {
        Value::Open(_) | Value::Spread(_) => is_open(value),
        Value::Array(values) => values.iter().any(is_pending),
        Value::Object(entries) => entries.iter().any(|(_, value)| is_pending(value)),
        Value::EnumMember { value, .. } => is_pending(value),
        _ => false,
    }
}

/// Whether a value has a parameter of the function in it whose body it is.
fn has_parameter(value: &Value) -> bool {
    match value {
        Value::Array(values) => values.iter().any(has_parameter),
        Value::Spread(spread) => has_parameter(&spread.value),
        Value::Object(entries) => entries.iter().any(|(_, value)| has_parameter(value)),
        Value::EnumMember { value, .. } => has_parameter(value),
        Value::Open(operation) => match &**operation {
            Open::Parameter { .. } => true,
            Open::Member { object: value, .. }
            | Open::Named { value, .. }
            | Open::Unary { value, .. }
            | Open::ForwardRef(value)
            | Open::Returned { value, .. } => has_parameter(value),
            Open::Element { object: left, key: right }
            | Open::Binary { left, right, .. }
            | Open::Logical { left, right, .. }
            | Open::Argument { value: left, default: right } => {
                has_parameter(left) || has_parameter(right)
            }
            Open::Call { function, arguments, .. } => {
                has_parameter(function) || arguments.iter().any(has_parameter)
            }
            Open::Conditional { test, yes, no } => {
                has_parameter(test) || has_parameter(yes) || has_parameter(no)
            }
            Open::Template { parts, .. } => parts.iter().any(|(_, value)| has_parameter(value)),
            Open::Object(properties) => properties.iter().any(|property| match property {
                Property::Entry { key, value } => has_parameter(key) || has_parameter(value),
                Property::Spread(value) => has_parameter(value),
            }),
            Open::Intersection(values) => values.iter().any(has_parameter),
            Open::ReturnType(_) | Open::ClassType(_) => false,
        },
        _ => false,
    }
}

/// A parameter of a function.
struct ParameterNode<'a> {
    /// The pattern. `None` for a `this`, which is a parameter for TypeScript.
    pattern: Option<&'a BindingPattern<'a>>,
    default: Option<&'a Expression<'a>>,
    is_rest: bool,
}

impl<'a> ParameterNode<'a> {
    /// Gives the name of the parameter its value. Upstream knows none of those in a pattern.
    fn bind(&self, value: impl FnOnce(&'a str) -> Value, names: &mut FxHashMap<&'a str, Value>) {
        match self.pattern {
            Some(BindingPattern::BindingIdentifier(id)) => {
                names.insert(id.name.as_str(), value(id.name.as_str()));
            }
            Some(pattern) => add_names(pattern, &mut |name| {
                names.insert(name, UNKNOWN);
            }),
            None => {}
        }
    }
}

fn parameters_of<'a>(function: &'a Function<'a>) -> impl Iterator<Item = ParameterNode<'a>> {
    let this = function.this_param.as_ref();
    let this = this.map(|_| ParameterNode { pattern: None, default: None, is_rest: false });
    let rest = function.params.rest.as_ref().map(|rest| ParameterNode {
        pattern: Some(&rest.rest.argument),
        default: None,
        is_rest: true,
    });
    let items = function.params.items.iter().map(|parameter| ParameterNode {
        pattern: Some(&parameter.pattern),
        default: parameter.initializer.as_deref(),
        is_rest: false,
    });
    this.into_iter().chain(items).chain(rest)
}

/// The name of a member of an enum.
pub fn enum_member_name<'a>(name: &TSEnumMemberName<'a>) -> Option<&'a str> {
    match name {
        TSEnumMemberName::Identifier(id) => Some(id.name.as_str()),
        TSEnumMemberName::String(name) | TSEnumMemberName::ComputedString(name) => {
            name.value.as_str()
        }
        TSEnumMemberName::ComputedTemplateString(template) => {
            template.quasis.first().and_then(|quasi| quasi.value.cooked?.as_str())
        }
    }
}

fn is_imported(value: &Value) -> bool {
    matches!(value, Value::Reference(referenced) if matches!(referenced.symbol.root, Root::Import(_)))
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
