//! Values that need themselves when a module runs. JIT output has the decorators as they are
//! written, so what they name is evaluated by the JavaScript engine and not by ngtsc: a
//! `forwardRef(() => X)`, a branch that isn't taken, a member of an enum that names the enum and a
//! function that calls itself until a condition is met have a value there.

use std::rc::Rc;

use oxc_ast::ast::{
    Argument, ArrowFunctionExpression, BindingPattern, CallExpression, ChainElement,
    ChainExpression, Class, ClassElement, ComputedMemberExpression, ConditionalExpression,
    Expression, Function, IdentifierReference, LogicalExpression, Program, Statement,
    StaticMemberExpression, TSType, VariableDeclaration, VariableDeclarationKind,
};
use oxc_ast_visit::{Visit, walk};
use oxc_span::GetSpan;
use oxc_syntax::scope::ScopeFlags;
use rustc_hash::FxHashMap as HashMap;

use super::{FileScope, Variable, returned};

/// Something that the evaluation of an expression needs.
#[derive(Clone, Copy, PartialEq, Eq, Hash)]
enum Need<'a> {
    /// The variable of the block (`None`: the top level).
    Variable(Option<usize>, &'a str),
    /// The value that a static property of the class of the block starts with.
    Static(Option<usize>, &'a str, &'a str),
    /// What the function of the block returns for as many arguments.
    Call(Option<usize>, &'a str, usize),
}

/// Values and functions that need each other, from one of them to itself, so that a module that
/// needs one fails when it runs.
pub(crate) struct Circle {
    /// The error of the JavaScript engine.
    pub error: String,
    /// The names, in the order in which each needs the next one.
    pub names: std::vec::Vec<String>,
}

/// How far the search is with a [`Need`].
enum Found {
    /// It is looked at.
    Open,
    /// It is known what it leads to.
    Done(Option<Rc<Circle>>),
}

struct Step<'a> {
    need: Need<'a>,
    next: std::vec::IntoIter<Need<'a>>,
    circle: Option<Rc<Circle>>,
}

/// Looks for the [`Circle`]s that decorators of a file lead to.
pub(crate) struct Circles<'s, 'a> {
    scope: &'s FileScope<'a>,
    program: &'s Program<'a>,
    found: HashMap<Need<'a>, Found>,
}

impl<'s, 'a> Circles<'s, 'a> {
    pub(crate) fn new(scope: &'s FileScope<'a>, program: &'s Program<'a>) -> Self {
        Self { scope, program, found: HashMap::default() }
    }

    /// A circle that the value of `expr`, written in a decorator, leads to.
    pub(crate) fn of(&mut self, expr: &'a Expression<'a>) -> Option<Rc<Circle>> {
        let mut needs = Needs::new(self.scope, None);
        needs.is_metadata = true;
        needs.visit_expression(expr);
        needs.found.into_iter().find_map(|need| self.follow(need))
    }

    fn follow(&mut self, first: Need<'a>) -> Option<Rc<Circle>> {
        if let Some(Found::Done(circle)) = self.found.get(&first) {
            return circle.clone();
        }
        let mut steps = vec![self.open(first)];
        loop {
            let last = steps.last_mut()?;
            let Some(need) = last.next.next() else {
                let done = steps.pop()?;
                self.found.insert(done.need, Found::Done(done.circle.clone()));
                match steps.last_mut() {
                    Some(before) => before.circle = before.circle.take().or(done.circle),
                    None => return done.circle,
                }
                continue;
            };
            match self.found.get(&need) {
                Some(Found::Done(circle)) => {
                    last.circle = last.circle.take().or_else(|| circle.clone());
                }
                Some(Found::Open) => {
                    let start = steps.iter().position(|step| step.need == need)?;
                    let needs: std::vec::Vec<_> =
                        steps[start..].iter().map(|step| step.need).collect();
                    let circle = self.circle(&needs).map(Rc::new);
                    let last = steps.last_mut()?;
                    last.circle = last.circle.take().or(circle);
                }
                None => {
                    let step = self.open(need);
                    steps.push(step);
                }
            }
        }
    }

    fn open(&mut self, need: Need<'a>) -> Step<'a> {
        self.found.insert(need, Found::Open);
        Step { need, next: self.needs_of(need).into_iter(), circle: None }
    }

    /// What is evaluated whenever `need` is.
    fn needs_of(&self, need: Need<'a>) -> std::vec::Vec<Need<'a>> {
        let mut needs = match need {
            Need::Variable(block, _) | Need::Static(block, ..) | Need::Call(block, ..) => {
                Needs::new(self.scope, block)
            }
        };
        match need {
            Need::Variable(block, name) => {
                if let Some(Variable::Init(init, _)) =
                    self.scope.declarations(block).variables.get(name)
                {
                    needs.visit_expression(init);
                }
            }
            Need::Static(block, class, name) => {
                if let Some(value) = self.static_value(block, class, name) {
                    needs.visit_expression(value);
                }
            }
            Need::Call(block, name, arguments) => {
                let function = self.scope.declarations(block).functions.get(name);
                if let Some((function, overloads)) = function
                    && let Some(Some(result)) = returned(function, *overloads)
                {
                    needs.function = Some(function);
                    for param in function.params.items.iter().skip(arguments) {
                        if let Some(default) = &param.initializer {
                            needs.visit_expression(default);
                        }
                    }
                    needs.visit_expression(result);
                }
            }
        }
        needs.found
    }

    fn static_value(
        &self,
        block: Option<usize>,
        class: &str,
        name: &str,
    ) -> Option<&'a Expression<'a>> {
        let class: &'a Class<'a> = self.scope.declarations(block).classes.get(class)?;
        class.body.body.iter().find_map(|element| match element {
            ClassElement::PropertyDefinition(property)
                if property.r#static
                    && property.key.static_name().is_some_and(|key| key == name) =>
            {
                property.value.as_ref()
            }
            _ => None,
        })
    }

    /// The circle of `needs`, each of which leads to the next, unless a value can be read before it
    /// is there: a `var`, what a namespace exports, or a static property of the only class.
    fn circle(&self, needs: &[Need<'a>]) -> Option<Circle> {
        // What the module has to declare, with the place.
        let mut declared = std::vec::Vec::new();
        for (index, need) in needs.iter().enumerate() {
            let (block, name) = match *need {
                Need::Call(..) => continue,
                Need::Variable(block, name) => (block, name),
                Need::Static(block, class, _) => (block, class),
            };
            let scope = self.scope.declarations(block);
            let start = scope.declaration_spans.get(name).map_or(0, |span| span.start);
            if let Need::Variable(..) = need {
                let Some(Variable::Init(init, _)) = scope.variables.get(name) else { return None };
                if !is_lexical(self.program, init) {
                    return None;
                }
            }
            declared.push((start, index, name));
        }
        let error = if declared.is_empty() {
            crate::parser::MAX_CALL_STACK_ERROR.to_string()
        } else {
            let first = (0..declared.len()).min_by_key(|&at| declared[at].0)?;
            let next = declared[(first + 1) % declared.len()];
            let is_static = |need: &Need<'_>| matches!(need, Need::Static(..));
            let one_class = declared
                .iter()
                .all(|(_, index, name)| is_static(&needs[*index]) && *name == declared[0].2);
            if one_class {
                return None;
            }
            format!("ReferenceError: Cannot access '{}' before initialization", next.2)
        };
        let names = needs.iter().chain(needs.first()).map(|need| match need {
            Need::Variable(_, name) => (*name).to_string(),
            Need::Static(_, class, name) => format!("{class}.{name}"),
            Need::Call(_, name, _) => format!("{name}()"),
        });
        Some(Circle { error, names: names.collect() })
    }
}

/// Whether the variable that starts as `init` can't be read before its declaration has run: a
/// `const` or `let`, unless a namespace exports it as its property.
fn is_lexical(program: &Program<'_>, init: &Expression<'_>) -> bool {
    struct Declaration<'e, 'a>(&'e Expression<'a>, bool, bool);
    impl<'a> Visit<'a> for Declaration<'_, 'a> {
        fn visit_program(&mut self, program: &Program<'a>) {
            for statement in &program.body {
                if statement.span().contains_inclusive(self.0.span()) {
                    self.visit_statement(statement);
                }
            }
        }

        fn visit_ts_module_block(&mut self, block: &oxc_ast::ast::TSModuleBlock<'a>) {
            for statement in &block.body {
                if statement.span().contains_inclusive(self.0.span()) {
                    self.2 = matches!(statement, Statement::ExportDeclaration(_));
                    self.visit_statement(statement);
                }
            }
        }

        fn visit_variable_declaration(&mut self, declaration: &VariableDeclaration<'a>) {
            if declaration.declarations.iter().any(|variable| {
                variable.init.as_ref().is_some_and(|init| init.span() == self.0.span())
            }) {
                self.1 = declaration.kind != VariableDeclarationKind::Var && !self.2;
            } else {
                walk::walk_variable_declaration(self, declaration);
            }
        }
    }
    let mut declaration = Declaration(init, false, false);
    declaration.visit_program(program);
    declaration.1
}

/// What an expression needs as soon as it is evaluated, whatever values it names.
struct Needs<'s, 'a> {
    scope: &'s FileScope<'a>,
    /// Where the expression is written.
    block: Option<usize>,
    /// Whether it is written where the metadata is.
    is_metadata: bool,
    /// The function it is written in.
    function: Option<&'a Function<'a>>,
    found: std::vec::Vec<Need<'a>>,
}

impl<'s, 'a> Needs<'s, 'a> {
    fn new(scope: &'s FileScope<'a>, block: Option<usize>) -> Self {
        Self { scope, block, is_metadata: false, function: None, found: std::vec::Vec::new() }
    }

    /// The block that declares `name`, and `name` as it is written there. `None` for a parameter,
    /// an import and a global.
    fn declaring(&self, name: &str) -> Option<Option<usize>> {
        let is_parameter = self.function.is_some_and(|function| {
            let mut params = function.params.items.iter().map(|param| &param.pattern);
            let rest = function.params.rest.as_ref().map(|rest| &rest.rest.argument);
            params.any(|pattern| binds(pattern, name))
                || rest.is_some_and(|pattern| binds(pattern, name))
        });
        if is_parameter {
            return None;
        }
        Some(if self.is_metadata {
            self.scope.home_block(name)
        } else {
            self.block.and_then(|from| self.scope.declaring_block(from, name))
        })
    }

    /// `object.key`, when `object` is a class of the file.
    fn member(&mut self, object: &Expression<'a>, key: &'a str) -> bool {
        let Expression::Identifier(id) = object.get_inner_expression() else { return false };
        let Some(block) = self.declaring(&id.name) else { return false };
        let class = self.scope.declarations(block).classes.get_key_value(id.name.as_str());
        if let Some((class, _)) = class {
            self.found.push(Need::Static(block, class, key));
        }
        class.is_some()
    }
}

fn binds(pattern: &BindingPattern<'_>, name: &str) -> bool {
    pattern.get_binding_identifiers().iter().any(|id| id.name == name)
}

impl<'a> Visit<'a> for Needs<'_, 'a> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if let Some(block) = self.declaring(&id.name)
            && let Some((name, _)) =
                self.scope.declarations(block).variables.get_key_value(id.name.as_str())
        {
            self.found.push(Need::Variable(block, name));
        }
    }

    fn visit_static_member_expression(&mut self, member: &StaticMemberExpression<'a>) {
        if !self.member(&member.object, member.property.name.as_str()) {
            self.visit_expression(&member.object);
        }
    }

    fn visit_computed_member_expression(&mut self, member: &ComputedMemberExpression<'a>) {
        if let Expression::StringLiteral(key) = &member.expression
            && let Some(key) = key.value.as_str()
            && self.member(&member.object, key)
        {
            return;
        }
        walk::walk_computed_member_expression(self, member);
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Expression::Identifier(id) = call.callee.get_inner_expression()
            && let Some(block) = self.declaring(&id.name)
            && let Some((name, _)) =
                self.scope.declarations(block).functions.get_key_value(id.name.as_str())
        {
            // A spread can give any number.
            let is_spread =
                |argument: &Argument<'_>| matches!(argument, Argument::SpreadElement(_));
            let arguments = call.arguments.iter().position(is_spread);
            let arguments = arguments.map_or(call.arguments.len(), |_| usize::MAX);
            self.found.push(Need::Call(block, name, arguments));
        } else {
            self.visit_expression(&call.callee);
        }
        self.visit_arguments(&call.arguments);
    }

    /// Only what comes before the first `?.`, or a part of it, is always evaluated.
    fn visit_chain_expression(&mut self, chain: &ChainExpression<'a>) {
        let mut object = match &chain.expression {
            ChainElement::CallExpression(call) => &call.callee,
            ChainElement::TSNonNullExpression(e) => &e.expression,
            ChainElement::StaticMemberExpression(e) => &e.object,
            ChainElement::ComputedMemberExpression(e) => &e.object,
            ChainElement::PrivateFieldExpression(e) => &e.object,
        };
        loop {
            object = match object.get_inner_expression() {
                Expression::CallExpression(call) => &call.callee,
                Expression::StaticMemberExpression(e) => &e.object,
                Expression::ComputedMemberExpression(e) => &e.object,
                Expression::PrivateFieldExpression(e) => &e.object,
                base => return self.visit_expression(base),
            };
        }
    }

    fn visit_conditional_expression(&mut self, conditional: &ConditionalExpression<'a>) {
        self.visit_expression(&conditional.test);
    }

    fn visit_logical_expression(&mut self, logical: &LogicalExpression<'a>) {
        self.visit_expression(&logical.left);
    }

    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}

    fn visit_class(&mut self, _: &Class<'a>) {}

    fn visit_ts_type(&mut self, _: &TSType<'a>) {}
}
