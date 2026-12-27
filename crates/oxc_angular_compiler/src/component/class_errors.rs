//! The errors of ngtsc's component handler that need more than the value of one
//! field: `imports`, `deferredImports` and `schemas`
//! (`validateAndFlattenComponentImports` and `extractSchemas`), and the classes
//! `imports` names (`validateStandaloneImports`).
//!
//! ngtsc reads these through the whole program. Here only what this file
//! declares is checked: a class or value of another file is taken to be right.

use std::rc::Rc;

use oxc_ast::ast::{
    Argument, ArrayExpression, ArrayExpressionElement, CallExpression, Class, ClassElement,
    Decorator, Expression, IdentifierReference, MemberExpression, ObjectExpression, ObjectProperty,
    ObjectPropertyKind, Program, TSType,
};
use oxc_ast_visit::{Visit, walk};
use oxc_diagnostics::{OxcDiagnostic, Severity};
use oxc_span::{GetSpan, Span};

use super::metadata::AngularVersion;
use crate::diagnostics::{ErrorCode, FatalError, ng_error};
use crate::directive::run_time::{Circle, Circles};
use crate::directive::{
    Evaluator, Prop, RefKind, StringConsts, Tracer, Value, angular_class_decorator,
    class_decorator_config, config_property, evaluate_boolean, find_angular_class_decorator,
    forward_ref_target, value_error,
};
use crate::ng_module::module_with_providers::OutsideCall;
use crate::parser::MAX_CALL_STACK_ERROR;
use crate::util::{DeclaredClass, declared_classes};

/// A class of this file that `imports` or another list names, and where.
#[derive(Clone, Copy)]
pub struct LocalImport<'a> {
    pub(super) class: &'a Class<'a>,
    pub(super) origin: Span,
}

/// What an entry of `imports` or `deferredImports` names: a class of this file,
/// or a class or list of another one.
pub(super) struct NamedImport<'a> {
    pub value: Value<'a>,
    /// The identifier in the decorator that names it, if one does.
    pub origin: Option<Span>,
    /// The `@defer` block it is for, when `deferredImports` maps blocks.
    pub block: Option<String>,
}

/// The entries of the `imports` and `deferredImports` of a component with both,
/// or with `deferredImports` only.
#[derive(Default)]
pub(super) struct NamedImports<'a> {
    pub imports: std::vec::Vec<NamedImport<'a>>,
    pub deferred: std::vec::Vec<NamedImport<'a>>,
}

/// The node an error about a value points at: an expression, or `...x`.
#[derive(Clone, Copy)]
struct Node<'a> {
    span: Span,
    expr: Option<&'a Expression<'a>>,
}

impl<'a> From<&'a Expression<'a>> for Node<'a> {
    fn from(expr: &'a Expression<'a>) -> Self {
        Self { span: expr.span(), expr: Some(expr) }
    }
}

impl<'a> Node<'a> {
    fn of_element(element: &'a ArrayExpressionElement<'a>) -> Self {
        Self { span: element.span(), expr: element.as_expression() }
    }
}

/// An array that is checked, up to its value at `next`.
struct List<'v, 'a> {
    values: &'v [Value<'a>],
    next: usize,
    container: Node<'a>,
    names_entries: bool,
    is_flat: bool,
    elements: Option<&'a oxc_allocator::Vec<'a, ArrayExpressionElement<'a>>>,
    written: Option<std::vec::Vec<Option<&'a Expression<'a>>>>,
    sources: Option<std::vec::Vec<Option<Node<'a>>>>,
}

impl<'a> List<'_, 'a> {
    fn element(&self, index: usize) -> Option<Node<'a>> {
        self.elements.map(|elements| Node::of_element(&elements[index]))
    }

    fn written(&self, index: usize) -> Option<&'a Expression<'a>> {
        self.written.as_ref()?[index]
    }

    fn source(&self, index: usize) -> Option<Node<'a>> {
        self.sources.as_ref()?[index]
    }
}

const IMPORTS_MESSAGE: &str =
    "'imports' must be an array of components, directives, pipes, or NgModules.";

/// ngtsc's `validateAndFlattenComponentImports`.
struct ImportsCheck<'c, 'a> {
    evaluator: Evaluator<'c, 'a>,
    consts: &'c StringConsts<'a>,
    message: &'static str,
    errors: std::vec::Vec<OxcDiagnostic>,
    classes: std::vec::Vec<LocalImport<'a>>,
    /// Every entry, for a component with `deferredImports`.
    named: Option<std::vec::Vec<NamedImport<'a>>>,
    /// The field that is read, where ngtsc's `validateStandaloneImports` reports a class the
    /// field does not write.
    field: Option<&'a Expression<'a>>,
    /// Whether that is `deferredImports`.
    is_deferred: bool,
    /// Where the value that is read is in what the field has.
    trail: Trail,
}

impl<'a> ImportsCheck<'_, 'a> {
    fn wrong_type(&mut self, value: &Value<'a>, span: Span) {
        let error = value.wrong_type_error(self.message, span, self.consts.scope());
        self.fail(if value.is_dynamic() { self.traced(error) } else { error });
    }

    fn fail(&mut self, error: FatalError) {
        self.errors.push(error.into());
    }

    /// `error` with why ngtsc can't tell the value that is read.
    #[cold]
    fn traced(&self, error: FatalError) -> FatalError {
        match self.field {
            Some(field) => self.trail.traced(error, field, &self.evaluator),
            None => error,
        }
    }

    fn check(&mut self, expr: &'a Expression<'a>) {
        self.field = Some(expr);
        // Most components write an array, for which no other file is read. With `deferredImports`,
        // which few have, the classes are compared.
        if self.named.is_some() {
            self.evaluator = with_other_files(self.consts, true);
        }
        let mut value = self.evaluator.evaluate(expr);
        let class = if let Value::Forward(class) = &value { class } else { &value };
        if class.is_unread() || depends_on_imports(&value, expr, &self.evaluator, self.consts) {
            self.evaluator = with_other_files(self.consts, true);
            value = self.evaluator.evaluate(expr);
        }
        match value {
            Value::Array(values) => self.check_array(&values, expr.into(), Some(expr), Some(expr)),
            value => self.check_no_array(&value, expr),
        }
    }

    /// Reports the `value` of `expr`, where ngtsc wants another.
    fn check_no_array(&mut self, value: &Value<'a>, expr: &'a Expression<'a>) {
        let value = if let Value::Forward(class) = value { class } else { value };
        if let Some((call, result)) = outside_call(value, expr, true, self.consts) {
            if let Some(error) = result.not_an_array(call, self.message, expr.span()) {
                self.fail(if result.is_dynamic() { self.traced(error) } else { error });
            }
        } else if value.is_known() {
            self.wrong_type(value, expr.span());
        } else {
            self.leave_out(value);
        }
    }

    /// Warns that `value`, in `deferredImports`, isn't known here. What is in `imports` is a
    /// dependency of the template in the way it is written.
    fn leave_out(&self, value: &Value<'a>) {
        if self.is_deferred
            && let Some(field) = self.field
        {
            let subject = "@Component.deferredImports";
            value_error(subject, String::new, value, field.span(), self.consts);
        }
    }

    /// `deferredImports`. From v22.2 it maps the names of `@defer` blocks to
    /// arrays; before, it's an array.
    fn check_deferred(&mut self, expr: &'a Expression<'a>, version: Option<AngularVersion>) {
        const ARRAY: &str =
            "'deferredImports' must be an array of components, directives, or pipes.";
        const OBJECT: &str =
            "'deferredImports' must be an object mapping block names to dependency arrays.";
        let needs_blocks = version.is_none_or(|v| v.requires_named_deferred_imports());
        self.message = if needs_blocks { OBJECT } else { ARRAY };
        self.field = Some(expr);
        self.is_deferred = true;
        // Few components have the field, and its classes can't be told without their files.
        self.evaluator = with_other_files(self.consts, true);
        match self.evaluator.evaluate(expr) {
            Value::Object(blocks)
                if version.is_none_or(|v| v.supports_named_deferred_imports()) =>
            {
                self.message = IMPORTS_MESSAGE;
                for (index, block) in blocks.iter().enumerate() {
                    // A repeated name has its last value.
                    if blocks[index + 1..].iter().any(|other| other.key == block.key) {
                        continue;
                    }
                    let written = written_block(expr, &block.key);
                    self.trail.block = Some(block.key.clone());
                    match &block.value {
                        Value::Array(values) => {
                            let first = self.named.as_ref().map_or(0, std::vec::Vec::len);
                            self.check_array(values, written.into(), Some(written), Some(written));
                            for named in self.named.iter_mut().flat_map(|named| &mut named[first..])
                            {
                                named.block = Some(block.key.clone());
                            }
                        }
                        value => {
                            self.check_no_array(value, written);
                        }
                    }
                }
                self.trail.block = None;
            }
            Value::Array(values) if !needs_blocks => {
                self.check_array(&values, expr.into(), Some(expr), Some(expr));
            }
            value => {
                self.check_no_array(&value, expr);
            }
        }
    }

    /// The `values` of the array at `container`, which is `written` there. It
    /// may name a constant: `source` is what has the values.
    fn check_array(
        &mut self,
        values: &[Value<'a>],
        container: Node<'a>,
        written: Option<&'a Expression<'a>>,
        source: Option<&'a Expression<'a>>,
    ) {
        // Without recursion: constants can nest arrays deeper than any stack.
        let mut list = self.list(values, container, written, source);
        let mut around = std::vec::Vec::new();
        loop {
            let index = list.next;
            let Some(value) = list.values.get(index) else {
                let Some(outer) = around.pop() else { return };
                list = outer;
                self.trail.indices.pop();
                continue;
            };
            list.next += 1;
            let value = match value {
                Value::Forward(class) => class,
                value => value,
            };
            let source = list.source(index).and_then(|node| node.expr);
            let call = source.and_then(|source| outside_call(value, source, true, self.consts));
            let is_dynamic = call.as_ref().is_some_and(|(_, result)| result.is_dynamic());
            self.trail.indices.push(index);
            match value {
                Value::Array(values) if !is_dynamic => {
                    let element = list.element(index).filter(|_| !list.is_flat);
                    let container = element.unwrap_or(list.container);
                    let inner = self.list(values, container, list.written(index), source);
                    around.push(std::mem::replace(&mut list, inner));
                    continue;
                }
                _ if is_dynamic => self.check_entry(&list, index, &Value::Dynamic, None),
                value => self.check_entry(&list, index, value, call.as_ref()),
            }
            self.trail.indices.pop();
        }
    }

    /// The array with the `values`; see [`Self::check_array`].
    fn list<'v>(
        &self,
        values: &'v [Value<'a>],
        container: Node<'a>,
        written: Option<&'a Expression<'a>>,
        source: Option<&'a Expression<'a>>,
    ) -> List<'v, 'a> {
        let version = self.consts.angular_version();
        // ngtsc reported all but calls at the outermost list until v19.2.3, and what is in a list
        // of it as in it until v21.0.7.
        let names_entries = version.is_none_or(|v| v.is_at_least(19, 2, 3));
        let is_flat = version.is_some_and(|v| !v.is_at_least(21, 0, 7));
        // The elements as written, when there's one for each value.
        let elements = match container.expr {
            Some(Expression::ArrayExpression(array))
                if array.elements.len() == values.len()
                    && names_entries
                    && !(is_flat && values.iter().any(Value::is_array)) =>
            {
                Some(&array.elements)
            }
            _ => None,
        };
        let written = written
            .map(|written| written_elements(written, &self.evaluator))
            .filter(|written| written.len() == values.len());
        let sources = source
            .filter(|_| values.iter().any(|value| value.is_array() || is_no_reference(value)))
            .map(|source| source_nodes(source, &self.evaluator, self.consts))
            .filter(|sources| sources.len() == values.len());
        List { values, next: 0, container, names_entries, is_flat, elements, written, sources }
    }

    /// The `value` at `index` of `list`, or the result of the `call` that it's from.
    fn check_entry(
        &mut self,
        list: &List<'_, 'a>,
        index: usize,
        value: &Value<'a>,
        call: Option<&(&'a CallExpression<'a>, OutsideCall)>,
    ) {
        let List { values, container, names_entries, is_flat, .. } = *list;
        let (element, written) = (list.element(index), list.written(index));
        match value {
            _ if let Some((call, result)) = call => {
                let span = element.map_or(container.span, |element| element.span);
                if let Some(error) = result.error(call, self.message, span) {
                    self.fail(error);
                } else {
                    // ngtsc knows the call when the type of the function tells.
                    let is_known = matches!(result, OutsideCall::Module { is_typed: true });
                    let is_here = container.span.contains_inclusive(call.span);
                    let span = if is_known && is_here { call.span } else { container.span };
                    self.errors.push(module_with_providers_error(span));
                }
            }
            Value::Reference { kind: RefKind::TypedModule(_), .. } => {
                self.errors.push(module_with_providers_error(container.span));
            }
            value if value.is_computed_unread() || value.is_ambient() => self.leave_out(value),
            Value::Reference { kind, .. } => {
                let origin = self.field.and_then(|field| {
                    // The trail starts in the block of `deferredImports`.
                    let list = self.trail.block.as_deref();
                    let list = list.map_or(field, |block| written_block(field, block));
                    let indices = self.trail.indices.iter().copied();
                    listed_origin(value, written, list, indices, &self.evaluator)
                });
                if let Some(named) = &mut self.named
                    && matches!(kind, RefKind::Class(_) | RefKind::Import { .. })
                {
                    named.push(NamedImport { value: value.clone(), origin, block: None });
                }
                match kind {
                    RefKind::Import { .. } => {
                        if let Some(value) = self.nameless_import(value, written) {
                            self.wrong_type(&value, origin.unwrap_or(container.span));
                        }
                    }
                    RefKind::Class(class) => {
                        let field = self.field.map_or(container.span, GetSpan::span);
                        let origin = origin.unwrap_or(field);
                        self.classes.push(LocalImport { class, origin });
                    }
                    _ => self.wrong_type(value, origin.unwrap_or(container.span)),
                }
            }
            value if value.prop("ngModule").is_some() => {
                self.errors.push(module_with_providers_error(container.span));
            }
            value => {
                // ngtsc knows where a dynamic value is written, and took any place until v21.0.7.
                let place = list.source(index).map(|node| node.span).filter(|place| {
                    value.is_dynamic()
                        && names_entries
                        && (is_flat || container.span.contains_inclusive(*place))
                });
                match place.or(element.map(|element| element.span)) {
                    Some(place) => self.wrong_type(value, place),
                    None => self.wrong_type(&Value::Array(values.to_vec()), container.span),
                }
            }
        }
    }
}

impl<'a> ImportsCheck<'_, 'a> {
    /// The class or function without a name that the import `value`, `written` in the list, is in
    /// its file. Only a default export is one, so that no file is read for any other import.
    fn nameless_import(
        &self,
        value: &Value<'a>,
        written: Option<&'a Expression<'a>>,
    ) -> Option<Value<'a>> {
        let Value::Reference { name, kind: RefKind::Import { local, .. } } = value else {
            return None;
        };
        let is_default = match local {
            Some(local) => self.consts.scope().import(local)?.imported == Some("default"),
            None => name == "default",
        };
        if !is_default || !self.consts.reads_imports() {
            return None;
        }
        let evaluator = Evaluator::with_forward_refs(self.consts);
        let value = match local {
            Some(local) => evaluator.evaluate_name(local),
            None => evaluator.evaluate(written?),
        };
        value.is_nameless_import().then_some(value)
    }
}

fn module_with_providers_error(span: Span) -> OxcDiagnostic {
    ng_error(
        ErrorCode::ComponentUnknownImport,
        "Component imports contains a ModuleWithProviders value, likely the result of a \
         'Module.forRoot()'-style call. These calls are not used to configure components and are \
         not valid in standalone component imports - consider importing them in the application \
         bootstrap instead.",
    )
    .with_label(span)
}

/// The evaluator of what a list of classes has, when that depends on the other files. `modules`:
/// where a `ModuleWithProviders` can be.
pub(super) fn with_other_files<'s, 'a>(
    consts: &'s StringConsts<'a>,
    modules: bool,
) -> Evaluator<'s, 'a> {
    let evaluator = Evaluator::with_forward_refs(consts);
    if modules { evaluator.reads_modules() } else { evaluator }
}

/// The same for what this file alone tells of the list: most lists name their classes, and other
/// lists, and call functions like `RouterModule.forRoot()`, for which it doesn't need more (see
/// [`depends_on_imports`]).
pub(super) fn with_this_file<'s, 'a>(
    consts: &'s StringConsts<'a>,
    modules: bool,
) -> Evaluator<'s, 'a> {
    let evaluator = Evaluator::this_file(consts);
    if modules { evaluator.reads_modules() } else { evaluator }
}

/// Whether `value`, which `list` has for an `evaluator` that reads no other file, needs their
/// values: something is computed from an import, like `f()`, `X.y` or `[...f()]`. The classes of
/// `X` and `...X` are found by the name.
pub(super) fn depends_on_imports<'a>(
    value: &Value<'a>,
    list: &'a Expression<'a>,
    evaluator: &Evaluator<'_, 'a>,
    consts: &StringConsts<'a>,
) -> bool {
    let is_computed = |value: &Value<'a>| value.is_computed_unread() && value.is_import();
    if !consts.reads_imports() {
        return false;
    }
    let Value::Array(values) = value else {
        return is_computed(value) && outside_call(value, list, true, consts).is_none();
    };
    fn has_part<'a>(value: &Value<'a>, is_computed: &dyn Fn(&Value<'a>) -> bool) -> bool {
        value.listed().any(|value| match value {
            Value::Object(_) => {
                value.prop("ngModule").is_some_and(|module| has_part(&module.value, is_computed))
            }
            value => is_computed(value),
        })
    }
    if !has_part(value, &is_computed) {
        return false;
    }
    let spreads = spread_sources(list, evaluator, consts);
    let sources = source_elements(list, evaluator, consts);
    if spreads.len() != values.len() || sources.len() != values.len() {
        return true;
    }
    values.iter().enumerate().any(|(index, value)| {
        let is_found = is_computed(value)
            && (spreads[index].is_some_and(|spread| consts.scope().names_import(spread))
                || sources[index]
                    .is_some_and(|source| outside_call(value, source, true, consts).is_some()));
        !is_found && has_part(value, &is_computed)
    })
}

/// Whether `value` names no declaration: what isn't known, a call, or a dynamic value.
pub(super) fn is_no_reference(value: &Value<'_>) -> bool {
    value.is_dynamic()
        || value.is_computed_unread()
        || matches!(value, Value::Reference { kind: RefKind::TypedModule(_), .. })
}

/// The call `source` of a function whose `value` this file doesn't show, and
/// what ngtsc takes it to give. `modules`: where a `ModuleWithProviders` can be.
pub(super) fn outside_call<'a>(
    value: &Value<'a>,
    source: &'a Expression<'a>,
    modules: bool,
    consts: &StringConsts<'a>,
) -> Option<(&'a CallExpression<'a>, OutsideCall)> {
    if !is_no_reference(value) {
        return None;
    }
    let Expression::CallExpression(call) = self::source(source, consts) else { return None };
    // `forwardRef(() => f())`
    if let Some(target) = forward_ref_target(call, consts) {
        return outside_call(value, target, modules, consts);
    }
    Some((call, OutsideCall::read(call, modules, consts)?))
}

/// Adds an error for each class that has a value that needs itself, as in `const A = [...A]`, in a
/// decorator, and none yet. ngtsc ends with this error there, before it can look at what it reads.
pub(super) fn report_circular(
    diagnostics: &mut std::vec::Vec<OxcDiagnostic>,
    program: &Program<'_>,
    consts: &StringConsts<'_>,
) {
    let found = consts.take_circular();
    if !found.is_empty() {
        add_circular_errors(&found, diagnostics, &declared_classes(program));
    }
}

#[cold]
fn add_circular_errors(
    found: &[Span],
    diagnostics: &mut std::vec::Vec<OxcDiagnostic>,
    classes: &[DeclaredClass<'_, '_>],
) {
    let is_error_in = |diagnostic: &OxcDiagnostic, around: Span| {
        let mut spans = diagnostic.labels.iter().map(oxc_diagnostics::LabeledSpan::span);
        diagnostic.severity == Severity::Error && spans.any(|span| around.contains_inclusive(span))
    };
    // A part of a value that the file declares elsewhere is of a decorator that needs the value,
    // for which it is found too.
    let mut circles = std::vec::Vec::new();
    for span in found {
        let around = classes
            .iter()
            .map(|declared| {
                let first = declared.class.decorators.first();
                let start = first.map_or(declared.class.span.start, |first| first.span.start);
                Span::new(start.min(declared.class.span.start), declared.class.span.end)
            })
            .filter(|class| class.contains_inclusive(*span))
            .min_by_key(|class| class.size());
        if let Some(around) = around {
            circles.push((around, *span));
            let code = Some(ErrorCode::ValueHasWrongType.as_str());
            diagnostics
                .retain(|error| error.code.number.as_deref() != code || !is_error_in(error, *span));
        }
    }
    for (around, span) in circles {
        if !diagnostics.iter().any(|diagnostic| is_error_in(diagnostic, around)) {
            diagnostics.push(
                OxcDiagnostic::error(MAX_CALL_STACK_ERROR)
                    .with_help(
                        "The value of this expression can't be told: a constant, function or class \
                         that it names needs its own value.",
                    )
                    .with_label(span),
            );
        }
    }
}

/// A warning for JIT output, which has the decorators of `class` and its members as they are
/// written, when a value that they name needs itself: the module fails when it runs, or Angular
/// does when it reads the parameters of the constructor. Whether ngtsc can evaluate the value
/// doesn't matter there.
pub(super) fn run_time_error<'a>(
    class: &'a Class<'a>,
    program: &Program<'a>,
    consts: &StringConsts<'a>,
) -> Option<OxcDiagnostic> {
    let mut arguments = DecoratorArguments { consts, program, circles: None, found: None };
    arguments.read(&class.decorators);
    for element in &class.body.body {
        match element {
            ClassElement::MethodDefinition(method) => {
                arguments.read(&method.decorators);
                if method.kind.is_constructor() {
                    let params = method.value.params.items.iter();
                    params.for_each(|param| arguments.read(&param.decorators));
                }
            }
            ClassElement::PropertyDefinition(property) => arguments.read(&property.decorators),
            ClassElement::AccessorProperty(property) => arguments.read(&property.decorators),
            ClassElement::StaticBlock(_) | ClassElement::TSIndexSignature(_) => {}
        }
    }
    let (circle, span) = arguments.found?;
    let (first, others) = circle.names.split_first()?;
    let needs = if let [_] = others {
        "itself".to_string()
    } else {
        let others = others.iter().map(|name| format!("'{name}'"));
        others.collect::<std::vec::Vec<_>>().join(", which needs ")
    };
    Some(
        OxcDiagnostic::warn(circle.error.clone())
            .with_help(format!("This is thrown when the value is read: '{first}' needs {needs}."))
            .with_label(span),
    )
}

struct DecoratorArguments<'s, 'a> {
    consts: &'s StringConsts<'a>,
    program: &'s Program<'a>,
    circles: Option<Circles<'s, 'a>>,
    /// The first circle, and the argument that needs it.
    found: Option<(Rc<Circle>, Span)>,
}

impl<'a> DecoratorArguments<'_, 'a> {
    fn read(&mut self, decorators: &'a [Decorator<'a>]) {
        for decorator in decorators {
            let Expression::CallExpression(call) = &decorator.expression else { continue };
            for argument in call.arguments.iter().filter_map(Argument::as_expression) {
                let scope = self.consts.scope();
                if self.found.is_none() && scope.names_value(argument) {
                    let program = self.program;
                    let circles = self.circles.get_or_insert_with(|| Circles::new(scope, program));
                    self.found = circles.of(argument).map(|circle| (circle, argument.span()));
                }
            }
        }
    }
}

/// How each value of the array `expr` is written in it: `None` for one that
/// comes from elsewhere (`...LIST`).
pub(super) fn written_elements<'a>(
    expr: &'a Expression<'a>,
    evaluator: &Evaluator<'_, 'a>,
) -> std::vec::Vec<Option<&'a Expression<'a>>> {
    expressions(
        ElementReader {
            evaluator,
            read: &unwrapped,
            take: &|element| Some(Node::of_element(element)),
        }
        .elements(expr, None),
    )
}

/// How each value of the array `expr` is written, there or in the constants of
/// this file it names (see [`source`]).
pub(super) fn source_elements<'a>(
    expr: &'a Expression<'a>,
    evaluator: &Evaluator<'_, 'a>,
    consts: &StringConsts<'a>,
) -> std::vec::Vec<Option<&'a Expression<'a>>> {
    expressions(source_nodes(expr, evaluator, consts))
}

/// [`source_elements`], with the spreads whose value isn't an array.
fn source_nodes<'a>(
    expr: &'a Expression<'a>,
    evaluator: &Evaluator<'_, 'a>,
    consts: &StringConsts<'a>,
) -> std::vec::Vec<Option<Node<'a>>> {
    ElementReader {
        evaluator,
        read: &|expr| source(expr, consts),
        take: &|element| Some(Node::of_element(element)),
    }
    .elements(expr, None)
}

fn expressions<'a>(
    nodes: std::vec::Vec<Option<Node<'a>>>,
) -> std::vec::Vec<Option<&'a Expression<'a>>> {
    nodes.into_iter().map(|node| node.and_then(|node| node.expr)).collect()
}

/// The expression that adds each value of the array `expr`, for a spread whose
/// own value isn't an array: `LIST` for `...LIST` from another file.
pub(super) fn spread_sources<'a>(
    expr: &'a Expression<'a>,
    evaluator: &Evaluator<'_, 'a>,
    consts: &StringConsts<'a>,
) -> std::vec::Vec<Option<&'a Expression<'a>>> {
    let take = |element: &'a ArrayExpressionElement<'a>| match element {
        ArrayExpressionElement::SpreadElement(spread) => Some(&spread.argument),
        _ => None,
    };
    ElementReader { evaluator, read: &|expr| source(expr, consts), take: &take }
        .elements(expr, None)
}

/// Finds the element of an array literal that gives each value of an array.
struct ElementReader<'r, 's, 'a, T> {
    evaluator: &'r Evaluator<'s, 'a>,
    /// Where the value of an expression is written.
    read: &'r dyn Fn(&'a Expression<'a>) -> &'a Expression<'a>,
    /// What is told of an element.
    take: &'r dyn Fn(&'a ArrayExpressionElement<'a>) -> Option<T>,
}

/// An array that is being read, and the one that spreads it.
#[derive(Clone, Copy)]
struct Reading<'r, 'a> {
    array: &'a ArrayExpression<'a>,
    around: Option<&'r Self>,
    depth: u32,
}

/// How many arrays that spread each other are read: each takes a part of the stack.
const SPREAD_LIMIT: u32 = 200;

impl<'a, T: Copy> ElementReader<'_, '_, 'a, T> {
    /// What [`Self::take`] gives for each value of `expr`: nothing when no array is written there.
    fn elements(
        &self,
        expr: &'a Expression<'a>,
        around: Option<&Reading<'_, 'a>>,
    ) -> std::vec::Vec<Option<T>> {
        let depth = around.map_or(0, |around| around.depth + 1);
        let Expression::ArrayExpression(array) = (self.read)(expr) else {
            return std::vec::Vec::new();
        };
        if depth > SPREAD_LIMIT {
            return std::vec::Vec::new();
        }
        let reading = Reading { array, around, depth };
        // The evaluator has one dynamic value for an array in itself (`const A = [...A]`).
        let is_open = |spread: &'a Expression<'a>| {
            let Expression::ArrayExpression(inner) = (self.read)(spread) else { return false };
            std::iter::successors(Some(&reading), |reading| reading.around)
                .any(|reading| std::ptr::eq(reading.array, &raw const **inner))
        };
        let mut elements = std::vec::Vec::with_capacity(array.elements.len());
        for element in &array.elements {
            if let ArrayExpressionElement::SpreadElement(spread) = element
                && let Value::Array(values) = self.evaluator.evaluate(&spread.argument)
                && !is_open(&spread.argument)
            {
                if !values.is_empty() {
                    let mut inner = self.elements(&spread.argument, Some(&reading));
                    inner.resize(values.len(), None);
                    elements.extend(inner);
                }
            } else {
                elements.push((self.take)(element));
            }
        }
        elements
    }
}

/// `expr` without what ngtsc evaluates as the expression inside it.
fn unwrapped<'a>(expr: &'a Expression<'a>) -> &'a Expression<'a> {
    match expr {
        Expression::ParenthesizedExpression(e) => unwrapped(&e.expression),
        Expression::TSAsExpression(e) => unwrapped(&e.expression),
        Expression::TSNonNullExpression(e) => unwrapped(&e.expression),
        _ => expr,
    }
}

/// How often [`source`] follows a name: names can lead to each other in a circle.
const SOURCE_LIMIT: u32 = 16;

/// Where the value of `expr` comes from: the initializer of the variable,
/// static field, property or array element of this file that it names, or
/// `expr` itself.
fn source<'a>(expr: &'a Expression<'a>, consts: &StringConsts<'a>) -> &'a Expression<'a> {
    source_within(expr, consts, &mut { SOURCE_LIMIT })
}

fn source_within<'a>(
    expr: &'a Expression<'a>,
    consts: &StringConsts<'a>,
    limit: &mut u32,
) -> &'a Expression<'a> {
    let mut expr = unwrapped(expr);
    while let Some(left) = limit.checked_sub(1) {
        *limit = left;
        let init = match expr {
            Expression::Identifier(id) => consts.scope().initializer(&id.name),
            Expression::StaticMemberExpression(member) => {
                member_source(&member.object, &member.property.name, consts, limit)
            }
            Expression::ComputedMemberExpression(member) => match &member.expression {
                Expression::StringLiteral(key) => key
                    .value
                    .as_str()
                    .and_then(|key| member_source(&member.object, key, consts, limit)),
                Expression::NumericLiteral(index) => {
                    match source_within(&member.object, consts, limit) {
                        Expression::ArrayExpression(array) => array
                            .elements
                            .iter()
                            .take_while(|e| !matches!(e, ArrayExpressionElement::SpreadElement(_)))
                            .enumerate()
                            .find_map(|(i, e)| (i as f64 == index.value).then_some(e))
                            .and_then(ArrayExpressionElement::as_expression),
                        _ => None,
                    }
                }
                _ => None,
            },
            _ => None,
        };
        let Some(init) = init else { break };
        expr = unwrapped(init);
    }
    expr
}

/// What the property `key` of the object literal, or the static field `key` of
/// the class of this file, that `object` names is initialized with.
fn member_source<'a>(
    object: &'a Expression<'a>,
    key: &str,
    consts: &StringConsts<'a>,
    limit: &mut u32,
) -> Option<&'a Expression<'a>> {
    match source_within(object, consts, limit) {
        Expression::ObjectExpression(object) => {
            object.properties.iter().rev().find_map(|property| match property {
                ObjectPropertyKind::ObjectProperty(property) => {
                    property.key.is_specific_static_name(key).then_some(Some(&property.value))
                }
                // It may have the property too.
                _ => Some(None),
            })?
        }
        object @ Expression::Identifier(_) => {
            let Value::Reference { kind: RefKind::Class(class), .. } =
                Evaluator::this_file(consts).evaluate(object)
            else {
                return None;
            };
            class.body.body.iter().find_map(|element| match element {
                ClassElement::PropertyDefinition(field)
                    if field.r#static && field.key.is_specific_static_name(key) =>
                {
                    field.value.as_ref()
                }
                _ => None,
            })
        }
        _ => None,
    }
}

/// The value `deferredImports` is written with for the block `name`, or else the whole `expr`.
fn written_block<'a>(expr: &'a Expression<'a>, name: &str) -> &'a Expression<'a> {
    let Expression::ObjectExpression(blocks) = expr else { return expr };
    let mut properties = blocks.properties.iter();
    let written = properties.find_map(|property| match property {
        ObjectPropertyKind::ObjectProperty(property) if !property.shorthand => {
            property.key.is_specific_literal_name(name).then_some(&property.value)
        }
        _ => None,
    });
    written.unwrap_or(expr)
}

/// Where a value is in a list of classes: in the block `block` of
/// `deferredImports`, and at the first index in the array, at the second one in
/// the array there, and so on.
#[derive(Default)]
pub(super) struct Trail {
    pub block: Option<String>,
    pub indices: std::vec::Vec<usize>,
}

impl Trail {
    /// `error` with why ngtsc can't tell the value here in `list`.
    #[cold]
    pub fn traced<'a>(
        &self,
        error: FatalError,
        list: &'a Expression<'a>,
        evaluator: &Evaluator<'_, 'a>,
    ) -> FatalError {
        let indices: std::vec::Vec<_> = self.indices.iter().map(ToString::to_string).collect();
        let keys: std::vec::Vec<_> =
            self.block.iter().chain(&indices).map(String::as_str).collect();
        let trace = Tracer { evaluator }.trace(list, &keys, error.span);
        error.with_related(trace)
    }
}

/// ngtsc's `Reference.getOriginForDiagnostics`: the identifier in the array `list` that names
/// `class`, its value at `indices` (see [`Trail`]) or the property of that that has the class.
/// `written` is what gives the class alone, if `list` has it. `None` when no identifier names it, as
/// in `[ns.X]` and `[...LIST]`.
pub(super) fn listed_origin<'a>(
    class: &Value<'a>,
    written: Option<&'a Expression<'a>>,
    list: &'a Expression<'a>,
    indices: impl IntoIterator<Item = usize>,
    evaluator: &Evaluator<'_, 'a>,
) -> Option<Span> {
    match written {
        Some(written) if is_shorthand(written, list) => None,
        Some(written) => reference_origin(class, written, evaluator),
        None => origin_within(class, place_of(list, indices, evaluator), evaluator),
    }
}

/// [`listed_origin`] of the `class` that `expr` gives.
pub(super) fn reference_origin<'a>(
    class: &Value<'a>,
    expr: &'a Expression<'a>,
    evaluator: &Evaluator<'_, 'a>,
) -> Option<Span> {
    match unwrapped(expr) {
        Expression::Identifier(id) => Some(id.span),
        expr => origin_within(class, expr, evaluator),
    }
}

/// How the value of `property`, of an object in the array `list`, is written there: also as an
/// argument of the function that makes the object.
pub(super) fn written_property<'a>(
    property: &Prop<'a>,
    list: &'a Expression<'a>,
) -> Option<&'a Expression<'a>> {
    let written = [property.expr, property.origin];
    written.into_iter().flatten().find(|expr| list.span().contains_inclusive(expr.span()))
}

/// Whether `expr` is the `useClass` of `{ provide: X, useClass }`, or another class property like
/// it, in `list`. ngtsc looks it up by its declaration, so that it names nothing there.
fn is_shorthand<'a>(expr: &'a Expression<'a>, list: &'a Expression<'a>) -> bool {
    struct Shorthand {
        span: Span,
        is_found: bool,
    }
    impl<'a> Visit<'a> for Shorthand {
        fn visit_object_property(&mut self, property: &ObjectProperty<'a>) {
            self.is_found |= property.shorthand && property.span == self.span;
            walk::walk_object_property(self, property);
        }
    }
    let Expression::Identifier(id) = expr else { return false };
    if !matches!(id.name.as_str(), "useClass" | "ngModule" | "directive") {
        return false;
    }
    let mut shorthand = Shorthand { span: id.span, is_found: false };
    shorthand.visit_expression(list);
    shorthand.is_found
}

/// The expression in the array `list` that has the value at `indices`: one of its elements, or what
/// computes a list with the value, as `LIST` in `[...LIST]` and `f(A)` in `[f(A)]`.
fn place_of<'a>(
    list: &'a Expression<'a>,
    indices: impl IntoIterator<Item = usize>,
    evaluator: &Evaluator<'_, 'a>,
) -> &'a Expression<'a> {
    let mut place = list;
    for mut index in indices {
        // An element that is spread has some of the values.
        let mut is_spread = true;
        while is_spread {
            let Expression::ArrayExpression(array) = unwrapped(place) else { return place };
            let mut rest = array.elements.iter();
            place = loop {
                let (expr, count) = match rest.next() {
                    Some(ArrayExpressionElement::SpreadElement(spread)) => {
                        match evaluator.evaluate(&spread.argument) {
                            Value::Array(values) => (&spread.argument, Some(values.len())),
                            _ => (&spread.argument, None),
                        }
                    }
                    Some(element) if let Some(expr) = element.as_expression() => (expr, None),
                    Some(_) if index > 0 => {
                        index -= 1;
                        continue;
                    }
                    _ => return place,
                };
                match index.checked_sub(count.unwrap_or(1)) {
                    Some(left) => index = left,
                    None => {
                        is_spread = count.is_some();
                        break expr;
                    }
                }
            };
        }
    }
    place
}

/// The first identifier in `expr` that names `class`, which is a part of its value: `A` in
/// `on ? [A, B] : []` and `f(A)`.
#[inline(never)]
fn origin_within<'a>(
    class: &Value<'a>,
    expr: &'a Expression<'a>,
    evaluator: &Evaluator<'_, 'a>,
) -> Option<Span> {
    struct Origin<'c, 'a> {
        class: &'c Value<'a>,
        evaluator: &'c Evaluator<'c, 'a>,
        found: Option<Span>,
    }
    impl<'a> Visit<'a> for Origin<'_, 'a> {
        fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
            if self.found.is_none()
                && self.evaluator.evaluate_name(id.name.as_str()).is_same_reference(self.class)
            {
                self.found = Some(id.span);
            }
        }

        // What `X` has in `X.y` and `X.of()` isn't `X`.
        fn visit_member_expression(&mut self, member: &MemberExpression<'a>) {
            if !matches!(member.object(), Expression::Identifier(_)) {
                walk::walk_member_expression(self, member);
            }
        }

        // ngtsc looks `{ X }` up by its declaration.
        fn visit_object_property(&mut self, property: &ObjectProperty<'a>) {
            if !property.shorthand {
                self.visit_expression(&property.value);
            }
        }

        fn visit_class(&mut self, _: &Class<'a>) {}

        fn visit_ts_type(&mut self, _: &TSType<'a>) {}
    }
    if matches!(expr, Expression::Identifier(_)) {
        return None;
    }
    let mut origin = Origin { class, evaluator, found: None };
    origin.visit_expression(expr);
    origin.found
}

/// The errors of a standalone component's `imports` and `deferredImports`, and
/// the classes of this file they name.
pub fn component_import_errors<'a>(
    config: &'a ObjectExpression<'a>,
    consts: &StringConsts<'a>,
    angular_version: Option<AngularVersion>,
) -> (std::vec::Vec<OxcDiagnostic>, LocalImports<'a>) {
    let deferred = config_property(config, "deferredImports");
    let mut check = ImportsCheck {
        evaluator: with_this_file(consts, true),
        consts,
        message: IMPORTS_MESSAGE,
        errors: std::vec::Vec::new(),
        classes: std::vec::Vec::new(),
        named: deferred.map(|_| std::vec::Vec::new()),
        field: None,
        is_deferred: false,
        trail: Trail::default(),
    };
    if let Some(imports) = config_property(config, "imports") {
        check.check(imports);
    }
    let imports = std::mem::take(&mut check.classes);
    let mut named = None;
    if let Some(deferred) = deferred {
        let imports = check.named.replace(std::vec::Vec::new()).unwrap_or_default();
        check.check_deferred(deferred, angular_version);
        named = check.named.take().map(|deferred| Box::new(NamedImports { imports, deferred }));
        // A class in the lists of several blocks counts once.
        let mut seen = std::vec::Vec::new();
        check.classes.retain(|import| {
            let is_new = !seen.contains(&import.class.span);
            seen.push(import.class.span);
            is_new
        });
    }
    (check.errors, LocalImports { imports, deferred: check.classes, named })
}

/// The classes of this file that a component's `imports` and `deferredImports`
/// name.
#[derive(Default)]
pub struct LocalImports<'a> {
    imports: std::vec::Vec<LocalImport<'a>>,
    deferred: std::vec::Vec<LocalImport<'a>>,
    /// Everything they name, for a component with `deferredImports`.
    pub(super) named: Option<Box<NamedImports<'a>>>,
}

/// The error of `schemas` (ngtsc's `extractSchemas`). `context` is `Component`
/// or `NgModule`.
pub fn schemas_error<'a>(
    expr: &'a Expression<'a>,
    context: &str,
    consts: &StringConsts<'a>,
) -> Option<FatalError> {
    let evaluator = Evaluator::this_file(consts).without_forward_refs();
    let value = evaluator.evaluate(expr);
    let whole = &value;
    let error = |message: &str, value: &Value<'a>| {
        let error = value.wrong_type_error(message, expr.span(), consts.scope());
        Some(if std::ptr::eq(value, whole) { error.traced(value, expr, &evaluator) } else { error })
    };
    let is_angular = |local: Option<&str>| {
        local
            .and_then(|name| consts.scope().import(name))
            .is_some_and(|import| import.module == crate::r3::CORE)
    };
    let Value::Array(schemas) = &value else {
        let is_known = match &value {
            Value::Reference { kind: RefKind::Import { local, namespace, .. }, .. } => {
                is_angular(local.or(*namespace))
            }
            value => value.is_known(),
        };
        return is_known
            .then(|| error(&format!("{context}.schemas must be an array"), &value))
            .flatten();
    };
    for schema in schemas {
        match schema {
            Value::Reference { name, kind: RefKind::Import { local, namespace, .. } } => {
                // Another file may export one of Angular's.
                if !is_angular(local.or(*namespace)) {
                    return None;
                }
                if !matches!(name.as_str(), "CUSTOM_ELEMENTS_SCHEMA" | "NO_ERRORS_SCHEMA") {
                    let message = format!("'{name}' is not a valid {context} schema");
                    return error(&message, schema);
                }
            }
            schema if !schema.is_known() => return None,
            _ => return error(&format!("{context}.schemas must be an array of schemas"), &value),
        }
    }
    None
}

/// What ngtsc's metadata registry has for a class of this file.
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum LocalKind {
    /// A component or directive, by its name in messages, or a pipe.
    Declarable {
        kind: &'static str,
        /// `None` when that isn't known.
        standalone: Option<bool>,
    },
    NgModule,
    /// A class without any of those decorators.
    None,
}

/// How ngtsc registers `class`: one whose decorator has an error like a class
/// without it. `None` for a class that ngtsc doesn't analyze.
pub(super) fn local_kind<'a>(
    class: &'a Class<'a>,
    consts: &StringConsts<'a>,
    implicit_standalone: bool,
) -> Option<LocalKind> {
    let mut found = LocalKind::None;
    if consts.failed_classes().primary.contains(&class.span) {
        return Some(found);
    }
    for decorator in &class.decorators {
        let kind = match angular_class_decorator(decorator, consts) {
            Some("Component") => "component",
            Some("Directive") => "directive",
            Some("Pipe") => "pipe",
            Some("NgModule") => "",
            _ => continue,
        };
        if found != LocalKind::None {
            return None;
        }
        found = if kind.is_empty() {
            LocalKind::NgModule
        } else {
            let config = class_decorator_config(decorator);
            if config.is_some_and(|config| config_property(config, "jit").is_some()) {
                return None;
            }
            let standalone = config.and_then(|config| config_property(config, "standalone"));
            let standalone = match standalone {
                Some(expr) => match evaluate_boolean(expr, consts) {
                    Ok(standalone) => Some(standalone),
                    Err(value) if value.is_known() => return None,
                    Err(_) => None,
                },
                None => Some(implicit_standalone),
            };
            LocalKind::Declarable { kind, standalone }
        };
    }
    Some(found)
}

/// Whether `class` is a standalone component, directive or pipe, or can be one: another script may
/// decide it.
pub(super) fn is_standalone_declarable<'a>(
    class: &'a Class<'a>,
    consts: &StringConsts<'a>,
    implicit_standalone: bool,
) -> bool {
    matches!(
        local_kind(class, consts, implicit_standalone),
        Some(LocalKind::Declarable { standalone: Some(true) | None, .. })
    )
}

/// Whether `class` is a standalone component, as far as this file shows.
pub(super) fn is_standalone_component<'a>(
    class: &'a Class<'a>,
    consts: &StringConsts<'a>,
    implicit_standalone: bool,
) -> bool {
    matches!(
        local_kind(class, consts, implicit_standalone),
        Some(LocalKind::Declarable { kind: "component", standalone: Some(true) })
    )
}

/// Gives what the names in the metadata of a class of the file resolve to: for
/// a class nested in a function, from where it is.
pub type ConstsOf<'s, 'a> = &'s dyn Fn(&Class<'a>) -> &'s StringConsts<'a>;

/// The one NgModule of this file that declares `class`, and whether it exports
/// it.
fn declaring_module<'a>(
    class: &'a Class<'a>,
    classes: &[DeclaredClass<'a, 'a>],
    consts_of: ConstsOf<'_, 'a>,
) -> Option<(&'a Class<'a>, bool)> {
    let names = |value: &Value<'a>, class: &'a Class<'a>| {
        value.listed().any(|value| {
            matches!(
                value,
                Value::Reference { kind: RefKind::Class(named), .. } if named.span == class.span
            )
        })
    };
    let mut modules = classes.iter().filter_map(|site| {
        let consts = consts_of(site.class);
        let module = find_angular_class_decorator(&site.class.decorators, "NgModule", consts)?;
        let config = class_decorator_config(module)?;
        let has_class = |field| {
            config_property(config, field)
                .is_some_and(|expr| names(&Evaluator::this_file(consts).evaluate(expr), class))
        };
        has_class("declarations").then(|| (site.class, has_class("exports")))
    });
    modules.next().filter(|_| modules.next().is_none())
}

/// NG2011 (`makeNotStandaloneDiagnostic`) for the non-standalone class `import`
/// of this file, a `kind` in messages, in an `imports` list.
pub(super) fn not_standalone_error<'a>(
    import: &LocalImport<'a>,
    kind: &str,
    classes: &[DeclaredClass<'a, 'a>],
    consts_of: ConstsOf<'_, 'a>,
) -> Option<OxcDiagnostic> {
    let name = import.class.id.as_ref()?.name;
    let mut message = not_standalone_message(kind, &name);
    let module = declaring_module(import.class, classes, consts_of);
    let hint = module.and_then(|(module, is_exported)| {
        let module = module.id.as_ref()?;
        let name = module.name;
        Some(module.span.label(if is_exported {
            format!("It can be imported using its '{name}' NgModule instead.")
        } else {
            format!(
                "It's declared in the '{name}' NgModule, but is not exported. Consider exporting \
                 it and importing the NgModule instead."
            )
        }))
    });
    if hint.is_none() {
        message.push_str(" It must be imported via an NgModule.");
    }
    let error = ng_error(ErrorCode::ComponentImportNotStandalone, message);
    Some(error.with_label(import.origin).and_labels(hint))
}

pub(super) fn not_standalone_message(kind: &str, name: &str) -> String {
    format!(
        "The {kind} '{name}' appears in 'imports', but is not standalone and cannot be imported \
         directly."
    )
}

/// ngtsc's `validateStandaloneImports`: the errors for the classes of this
/// file in `imports` and `deferredImports` that a component can't import.
pub fn standalone_import_errors<'a>(
    imports: &LocalImports<'a>,
    classes: &[DeclaredClass<'a, 'a>],
    consts_of: ConstsOf<'_, 'a>,
    implicit_standalone: bool,
) -> std::vec::Vec<OxcDiagnostic> {
    let imported = imports.imports.iter().map(|import| (import, false));
    imported
        .chain(imports.deferred.iter().map(|import| (import, true)))
        .filter_map(|(import, is_deferred)| {
            let class = import.class;
            let kind = match local_kind(class, consts_of(class), implicit_standalone)? {
                LocalKind::Declarable { kind, standalone: Some(false) } => kind,
                LocalKind::Declarable { .. } => return None,
                LocalKind::NgModule if !is_deferred => return None,
                _ => {
                    let (code, message) = if is_deferred {
                        (
                            ErrorCode::ComponentUnknownDeferredImport,
                            "Component deferred imports must be standalone components, directives \
                             or pipes.",
                        )
                    } else {
                        (
                            ErrorCode::ComponentUnknownImport,
                            "Component imports must be standalone components, directives, pipes, \
                             or must be NgModules.",
                        )
                    };
                    return Some(ng_error(code, message).with_label(import.origin));
                }
            };
            not_standalone_error(import, kind, classes, consts_of)
        })
        .collect()
}
