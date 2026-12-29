//! The metadata of directives, components, pipes and NgModules.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`, `src/ngtsc/annotations/component/src/handler.ts`,
//! `directive/src/{handler,shared}.ts`, `src/pipe.ts` and `ng_module/src/handler.ts`: what they
//! register, not what they compile.
//!
//! What the inputs, outputs and queries of a class are, and whether something in it is an error, is
//! decided by the readers of `oxc_angular_compiler` ([`FileReader`]). The fields that it does not
//! return are evaluated here.

use std::cell::OnceCell;
use std::rc::Rc;

use oxc_allocator::Allocator;
use oxc_angular_binder::changes::Change;
use oxc_angular_binder::dom_element_schema::SchemaMetadata;
use oxc_angular_compiler::component::metadata_reader::{
    ClassAnalysis, ClassError as ReaderError, FileReader, OtherFiles, ReaderOptions,
    library_function_parameter,
};
use oxc_ast::ast::{
    Argument, ArrayExpressionElement, Class, ClassElement, Decorator, Expression, ObjectExpression,
    ObjectPropertyKind, PropertyKey,
};
use oxc_span::{GetSpan, Span};
use oxc_str::JSStr;
use rustc_hash::FxHashMap;

use super::declarations::transform_parameter;
use super::host_bindings::read_host_bindings;
use super::injection::injected_types;
use super::members::{Member, MemberKind, add_members, core_decorator, is_structural, unique};
use super::names::{CORE, ClassNode, Meaning, Names, ScopeId, static_key};
use super::template;
use super::values::{
    Interpreter, expand_forward_ref, has_open, is_open, is_pending, unwrap_expression,
};
use crate::diagnostics::UNKNOWN_ERROR_CODE;
use crate::options::Options;
use crate::record::{
    AnimationTriggerNames, ClassError, ClassRecord, ComponentRecord, DeferredImports,
    DirectiveRecord, Expression as Evaluated, Foreign, InjectableRecord, InputRecord,
    InputTransform, Interpolation, KeptImport, Local, Name, NgContentSelectors, NgModuleRecord,
    OutputRecord, OwningModule, PipeRecord, Place, Referenced, RelatedError, Root, StyleSource,
    SymbolRef, TemplateRecord, TemplateSource, TransformFunction, TransformParameter, TypeText,
    Value, WrongValue,
};

/// The `transform` of the inputs by name, each with its position in the list.
type Transforms = FxHashMap<Name, (u32, Value)>;

/// What other files know, if they were read already.
pub struct Others<'a> {
    /// Evaluates what a value of the file leaves to the other files. Nothing in it is open then.
    pub close: &'a dyn Fn(&Evaluated) -> Value,
    /// The specifier of a module that another file has.
    pub specifier: &'a dyn Fn(OwningModule) -> Option<Name>,
    /// The same for the readers of the compiler.
    pub files: Rc<dyn OtherFiles + 'a>,
    /// Reads the file of a `templateUrl`.
    pub template: &'a dyn Fn(&str) -> Option<TemplateRecord>,
}

/// Reads the metadata of the classes of a file.
pub struct MetadataReader<'r, 'n, 'f, 'a> {
    names: &'n Names<'f, 'a>,
    values: &'n Interpreter<'n, 'f, 'a>,
    options: &'n Options,
    allocator: &'r Allocator,
    others: Option<Others<'r>>,
    /// The reader of the classes at the top level, once one is needed.
    top: OnceCell<FileReader<'r>>,
    /// What the compiler says of the other classes, by their place in the file.
    nested: OnceCell<FxHashMap<u32, ClassAnalysis>>,
}

impl<'r, 'n, 'f, 'a> MetadataReader<'r, 'n, 'f, 'a>
where
    'a: 'n + 'r,
{
    /// A reader of the classes of a file.
    pub fn new(
        values: &'n Interpreter<'n, 'f, 'a>,
        options: &'n Options,
        allocator: &'r Allocator,
        others: Option<Others<'r>>,
    ) -> Self {
        let (top, nested) = (OnceCell::new(), OnceCell::new());
        Self { names: values.names(), values, options, allocator, others, top, nested }
    }

    /// Reads the metadata of a class from its decorators and members.
    pub fn read(&self, index: u32, record: &mut ClassRecord) {
        let node = &self.names.classes[index as usize];
        if !may_have_metadata(node.class) {
            return;
        }
        self.values.take_circular();
        let analysis = self.analyze(index);
        let mut in_template = Vec::new();
        record.is_undecorated =
            analysis.errors.iter().any(|error| error.code == Some(UNDECORATED_CLASS));
        record.is_pending |= analysis.is_pending;
        let decorators = &node.class.decorators;
        self.read_injectable(node, &analysis, record);
        if analysis.has_metadata
            && let Some((name, span)) = analysis.decorator
            && let Some(decorator) = decorators.iter().find(|decorator| decorator.span == span)
        {
            let mut class = DecoratedClass {
                reader: self,
                class: node.class,
                scope: node.scope,
                fields: fields(decorator),
                decorator: self.names.file.place(span),
                is_pending: false,
                errors: Vec::new(),
            };
            match name {
                "Pipe" => record.pipe = Some(Box::new(class.pipe())),
                "NgModule" => record.ng_module = Some(Box::new(class.ng_module())),
                name => {
                    let directive = class.directive(&analysis, name == "Component");
                    let component = directive.component.as_ref();
                    let is_function = |input: &InputRecord| {
                        matches!(input.transform.as_deref(), Some(InputTransform::Function(..)))
                    };
                    record.needs_others = component.is_some_and(|it| it.core_enum.0.is_some())
                        || directive.members.inputs.iter().any(is_function)
                        || !directive.open_predicates.0.is_empty();
                    record.directive = Some(Box::new(directive));
                }
            }
            record.is_injectable = true;
            if record.stops_at_missing_token() && record.injected.is_empty() {
                record.injected = injected_types(self.names, node);
            }
            record.is_pending |= class.is_pending;
            if !analysis.stops_at_component {
                in_template = class.errors;
            }
        }
        // Once the other files are read, there is nothing left to wait for.
        record.is_pending &= self.others.is_none();
        self.read_errors(analysis, in_template, record);
        if record.is_pending {
            self.name_functions(node);
        }
    }

    /// The errors of a class, or the expression that needs itself.
    fn read_errors(
        &self,
        analysis: ClassAnalysis,
        mut in_template: Vec<ClassError>,
        record: &mut ClassRecord,
    ) {
        let circular = analysis.circular.map(|span| self.names.file.place(span));
        let circular = circular.or_else(|| self.values.take_circular());
        if let Some(place) = circular {
            record.set_circular(place);
            return;
        }
        let mut errors = self.errors(analysis.errors);
        errors.append(&mut in_template);
        debug_assert!(
            analysis.decorator.is_none()
                || analysis.has_metadata
                || record.is_pending
                || !errors.is_empty(),
            "nothing says why {} in {} has no metadata",
            record.name,
            self.names.file.path,
        );
        record.errors = Local(errors.into_boxed_slice());
    }

    /// Evaluates what the decorators have. Another file can call a function of this one that they
    /// give it, and the record only has those that a value names.
    fn name_functions(&self, node: &ClassNode<'a>) {
        let of_members = node.class.body.body.iter().flat_map(decorators_of);
        for decorator in node.class.decorators.iter().chain(of_members) {
            if let Expression::CallExpression(call) = &decorator.expression {
                for argument in call.arguments.iter().filter_map(Argument::as_expression) {
                    self.values.evaluate(argument, node.scope);
                }
            }
        }
    }

    /// What the handlers of `@Service` and `@Injectable` have, and what the classes that extend one
    /// need to know of its constructor.
    fn read_injectable(
        &self,
        node: &ClassNode<'a>,
        analysis: &ClassAnalysis,
        record: &mut ClassRecord,
    ) {
        let is_registered = analysis.injectable.is_some() || analysis.has_metadata;
        record.is_injectable = is_registered;
        record.is_compiled = has_injectable_fields(node.class);
        let can_be_injected = is_registered || record.is_compiled;
        record.has_invalid_constructor = can_be_injected && analysis.has_invalid_constructor;
        if analysis.is_service
            || analysis.injectable.is_some()
            || !analysis.shared_errors.is_empty()
        {
            record.injectable = Some(Box::new(InjectableRecord {
                is_service: analysis.is_service,
                is_registered: analysis.injectable.is_some(),
                needs_constructor: analysis.injectable == Some(true),
                errors: Local(self.errors(analysis.shared_errors.clone()).into_boxed_slice()),
            }));
        }
        if can_be_injected && self.options.strict_injection_parameters {
            record.injected = injected_types(self.names, node);
        }
    }

    fn analyze(&self, index: u32) -> ClassAnalysis {
        let node = &self.names.classes[index as usize];
        let file = self.names.file;
        let options = ReaderOptions {
            angular_version: self.options.angular_version,
            strict_injection_parameters: self.options.strict_injection_parameters,
            strict_standalone: self.options.strict_standalone,
            is_local: self.options.is_local,
        };
        let files = || self.others.as_ref().map(|others| Rc::clone(&others.files));
        if node.scope == ScopeId::FILE {
            let reader = self.top.get_or_init(|| {
                FileReader::new(self.allocator, file.program, file.text, options, files())
            });
            return reader.analyze(node.class);
        }
        let nested = self.nested.get_or_init(|| {
            let nodes = (0..).zip(&self.names.classes);
            let nodes = nodes
                .filter(|(_, node)| node.scope != ScopeId::FILE && may_have_metadata(node.class));
            let (places, classes): (Vec<_>, Vec<_>) =
                nodes.map(|(index, node): (u32, _)| (index, node.class)).unzip();
            let analyses = FileReader::analyze_nested(
                self.allocator,
                file.program,
                file.text,
                options,
                files(),
                &classes,
            );
            places.into_iter().zip(analyses).collect()
        });
        nested.get(&index).cloned().unwrap_or_default()
    }

    fn errors(&self, errors: Vec<ReaderError>) -> Vec<ClassError> {
        let place = |span| self.names.file.place(span);
        let errors = errors.into_iter().map(|error| {
            let related = error.related.into_iter();
            let related_error = |place, message: String| RelatedError {
                file: None,
                place,
                message: message.into(),
            };
            // Without a code it is one that ngtsc throws.
            let code = error.code.unwrap_or(UNKNOWN_ERROR_CODE);
            let message = if error.code.is_none() {
                format!("Error: {}", error.message)
            } else if code == HOST_BINDING_PARSE_ERROR {
                // The reader does not know the file: `Parser Error: ... in [a b] in @3:4`, or
                // `... cannot contain pipes @3:4 [a | b] in undefined` before 20.1.
                let places = ["] in @", "contain pipes @", "contain chained expressions @"];
                places.iter().fold(error.message, |message, place| {
                    let known = format!("{}{}@", place.trim_end_matches('@'), self.names.file.path);
                    message.replace(place, &known)
                })
            } else {
                error.message
            };
            ClassError {
                code,
                is_warning: error.is_warning,
                file: None,
                place: place(error.span),
                message: message.into(),
                related: related
                    .map(|(span, message)| related_error(place(span), message))
                    .collect(),
                value: error.value.map(|value| {
                    let path = value.path.iter().map(|key| Name::from(key.as_str()));
                    Box::new(WrongValue {
                        expression: place(value.expression),
                        path: path.collect(),
                        is_at_value: value.is_at_value,
                    })
                }),
            }
        });
        errors.collect()
    }
}

// The codes of upstream's `ErrorCode`.
const UNDECORATED_CLASS: u32 = 2007;
const COMPONENT_NOT_STANDALONE: u32 = 2010;
const UNSUPPORTED_SELECTORLESS_COMPONENT_FIELD: u32 = 2026;
const COMPONENT_ANIMATIONS_CONFLICT: u32 = 2027;
const HOST_BINDING_PARSE_ERROR: u32 = 5001;

/// Whether a class has what the compiler gives to one that can be injected
/// (`hasInjectableFields`).
fn has_injectable_fields(class: &Class<'_>) -> bool {
    class.body.body.iter().any(|element| {
        element.r#static()
            && element
                .property_key()
                .and_then(static_key)
                .is_some_and(|name| matches!(name, "ɵprov" | "ɵfac"))
    })
}

/// Whether a class can have metadata or an error: it, or a member, has a decorator, or it has
/// something with the name of a lifecycle hook or of a compiled class.
fn may_have_metadata(class: &Class<'_>) -> bool {
    if !class.decorators.is_empty() || has_injectable_fields(class) {
        return true;
    }
    class.body.body.iter().any(|element| {
        !decorators_of(element).is_empty()
            || Member::of(element).is_some_and(|member| {
                member.kind == MemberKind::Method && member.name.starts_with("ng")
            })
    })
}

/// The decorators of a member.
fn decorators_of<'m, 'a>(member: &'m ClassElement<'a>) -> &'m [Decorator<'a>] {
    match member {
        ClassElement::PropertyDefinition(member) => &member.decorators,
        ClassElement::AccessorProperty(member) => &member.decorators,
        ClassElement::MethodDefinition(member) => &member.decorators,
        _ => &[],
    }
}

/// The properties of the object that a decorator has (`reflectObjectLiteral`).
fn fields<'a>(decorator: &'a Decorator<'a>) -> Vec<(&'a str, &'a Expression<'a>)> {
    let Expression::CallExpression(call) = &decorator.expression else { return Vec::new() };
    let config = call.arguments.first().and_then(Argument::as_expression).map(unwrap_expression);
    match config {
        Some(Expression::ObjectExpression(object)) => properties(object).collect(),
        _ => Vec::new(),
    }
}

fn key_name<'a>(key: &'a PropertyKey<'a>) -> Option<&'a str> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
        PropertyKey::StaticStringLiteral(literal) => literal.value.as_str(),
        _ => None,
    }
}

fn properties<'a>(
    object: &'a ObjectExpression<'a>,
) -> impl Iterator<Item = (&'a str, &'a Expression<'a>)> {
    object.properties.iter().filter_map(|property| {
        let ObjectPropertyKind::ObjectProperty(property) = property else { return None };
        Some((key_name(&property.key)?, &property.value))
    })
}

/// Whether an expression is a member of an enum that is imported from `@angular/core`.
fn is_core_enum(names: &Names<'_, '_>, scope: ScopeId, expression: &Expression<'_>) -> bool {
    let mut expression = unwrap_expression(expression);
    while let Expression::StaticMemberExpression(member) = expression {
        expression = unwrap_expression(&member.object);
    }
    let Expression::Identifier(id) = expression else { return false };
    matches!(names.value(scope, &id.name), Meaning::Import(import) if names.imported(import).0 == CORE)
}

/// A class while its metadata is read.
struct DecoratedClass<'c, 'r, 'n, 'f, 'a> {
    reader: &'c MetadataReader<'r, 'n, 'f, 'a>,
    class: &'a Class<'a>,
    scope: ScopeId,
    /// The properties of the object of the decorator.
    fields: Vec<(&'a str, &'a Expression<'a>)>,
    decorator: Place,
    /// Whether a value of another file was needed, and is not there.
    is_pending: bool,
    /// The errors that a template decides together with the decorator.
    errors: Vec<ClassError>,
}

impl<'a> DecoratedClass<'_, '_, '_, '_, 'a> {
    /// A property of the decorator. Of two with a name it is the last.
    fn field(&self, name: &str) -> Option<&'a Expression<'a>> {
        self.fields.iter().rev().find(|(known, _)| *known == name).map(|(_, value)| *value)
    }

    fn place(&self, span: Span) -> Place {
        self.reader.names.file.place(span)
    }

    /// The value of an expression that has to be known now.
    fn value(&mut self, expression: &'a Expression<'a>) -> Value {
        let evaluated = self.reader.values.evaluate_strictly(expression, self.scope);
        let value = match &self.reader.others {
            Some(others) => (others.close)(&evaluated),
            None => evaluated.value,
        };
        if value == Value::Circular {
            self.reader.values.found_circular();
        }
        self.is_pending |= is_open(&value) || is_pending(&value);
        value
    }

    fn string(&mut self, field: &str) -> Option<Name> {
        match self.value(self.field(field)?) {
            Value::String(text) => Some(text.to_name()),
            value => self.wrong(&value),
        }
    }

    fn flag(&mut self, field: &str) -> Option<bool> {
        match self.value(self.field(field)?) {
            Value::Boolean(value) => Some(value),
            value => self.wrong(&value),
        }
    }

    /// A value of a wrong type is an error, but a part of it that another file has can need itself.
    fn wrong<T>(&mut self, value: &Value) -> Option<T> {
        self.is_pending |= has_open(value);
        None
    }

    /// The value of a property that lists classes. The registry looks into other files.
    fn list(&self, field: &str) -> Option<Evaluated> {
        let expression = self.field(field)?;
        Some(self.evaluate(expression))
    }

    /// The value of an expression that the registry closes. No class waits for it.
    fn evaluate(&self, expression: &'a Expression<'a>) -> Evaluated {
        self.reader.values.evaluate(expression, self.scope)
    }

    fn implicit_standalone(&self) -> bool {
        let version = self.reader.options.angular_version;
        version.is_none_or(|version| version.supports_implicit_standalone())
    }

    fn pipe(&mut self) -> PipeRecord {
        PipeRecord {
            name: self.string("name"),
            name_place: self.field("name").map(|name| self.place(name.span())),
            is_standalone: self.flag("standalone").unwrap_or_else(|| self.implicit_standalone()),
            is_pure: Some(self.flag("pure").unwrap_or(true)),
            decorator: Some(self.decorator),
        }
    }

    fn ng_module(&mut self) -> NgModuleRecord {
        NgModuleRecord {
            declarations: self.list("declarations"),
            imports: self.list("imports"),
            exports: self.list("exports"),
            bootstrap: self.list("bootstrap"),
            providers: self.providers("providers"),
            schemas: self.schemas().unwrap_or_default(),
            is_poisoned: false,
            decorator: Some(self.decorator),
        }
    }

    /// Providers. A `forwardRef` in them is a call of a function like any other.
    fn providers(&self, field: &str) -> Option<Evaluated> {
        let providers = self.field(field)?;
        Some(self.reader.values.evaluate_strictly(providers, self.scope))
    }

    /// `extractSchemas`. `None` if there are none, or one is no schema. The compiler only knows what
    /// is wrong then if it knows the other files.
    fn schemas(&mut self) -> Option<Box<[SchemaMetadata]>> {
        let schemas = self.field("schemas").filter(|_| !self.reader.options.is_local)?;
        let Value::Array(values) = self.value(schemas) else {
            self.is_pending = true;
            return None;
        };
        let mut schemas = Vec::with_capacity(values.len());
        for value in values {
            let schema = match &value {
                Value::Reference(schema) => match &schema.symbol.root {
                    Root::Foreign(schema) => {
                        let others = self.reader.others.as_ref();
                        let owner = schema.origin.owner;
                        let owner = others.zip(owner).and_then(|(it, owner)| (it.specifier)(owner));
                        let is_core = owner.is_some_and(|specifier| specifier == CORE);
                        is_core.then_some(schema.declaration.name.as_str())
                    }
                    _ => ["CUSTOM_ELEMENTS_SCHEMA", "NO_ERRORS_SCHEMA"]
                        .into_iter()
                        .find(|name| self.reader.values.is_core(&schema.symbol, name)),
                },
                _ => None,
            };
            // Upstream looks at the name of the declaration, not at that of the export.
            let schema = match schema {
                Some("CUSTOM_ELEMENTS_SCHEMA") => Some(SchemaMetadata::CustomElements),
                Some("NO_ERRORS_SCHEMA") => Some(SchemaMetadata::NoErrors),
                _ => None,
            };
            if schema.is_none() {
                self.is_pending = true;
            }
            schemas.push(schema?);
        }
        Some(schemas.into_boxed_slice())
    }

    /// `extractDirectiveMetadata`, and the `register` of both handlers.
    fn directive(&mut self, analysis: &ClassAnalysis, is_component: bool) -> DirectiveRecord {
        let names = self.reader.names;
        let default_selector = is_component.then(|| Name::from("ng-component"));
        let selector = self.string("selector").filter(|selector| !selector.is_empty());
        let export_as = self.string("exportAs");
        let is_standalone = self.flag("standalone").unwrap_or_else(|| self.implicit_standalone());
        let version = self.reader.options.angular_version;
        let reads_signals = version.is_some_and(|version| version.reads_signals_flag());
        let (listed, transforms) = self.listed_inputs();
        let outputs = analysis.fields.outputs.iter().map(|(field, name)| OutputRecord {
            class_property_name: Name::from(field.as_str()),
            binding_property_name: Name::from(name.as_str()),
        });
        let queries = analysis.fields.content_queries.iter();
        let mut directive = DirectiveRecord {
            selector: selector.or(default_selector),
            export_as: export_as
                .map(|names| names.split(',').map(|name| Name::from(js_trim(name))).collect()),
            is_standalone,
            is_signal: reads_signals && self.flag("signals").unwrap_or(false),
            is_poisoned: analysis.is_poisoned,
            stops_at_component: analysis.stops_at_component,
            input_fields_from_metadata_array: listed,
            queries: queries.map(|query| Name::from(query.as_str())).collect(),
            open_predicates: Local(self.open_predicates()),
            host_directives: self.list("hostDirectives"),
            providers: self.providers("providers"),
            host: Local(read_host_bindings(names, self.scope, self.class, self.field("host"))),
            decorator: Some(self.decorator),
            ..DirectiveRecord::default()
        };
        directive.members.inputs = self.inputs(analysis, &transforms);
        directive.members.outputs = outputs.collect();
        add_members(self.class, &mut directive);
        if is_component {
            self.component(&mut directive, analysis);
        } else {
            directive.members.is_structural = is_structural(names, self.scope, self.class);
        }
        directive
    }

    /// The properties that `inputs` of the decorator lists, and the transforms of them
    /// (`parseInputsArray`).
    fn listed_inputs(&mut self) -> (Box<[Name]>, Transforms) {
        let mut names = Vec::new();
        let mut transforms = Transforms::default();
        let Some(inputs) = self.field("inputs") else { return (Box::default(), transforms) };
        let Value::Array(inputs) = self.value(inputs) else {
            return (Box::default(), transforms);
        };
        for (position, input) in (0..).zip(inputs) {
            match input {
                Value::String(mapping) => {
                    let field = mapping.split(':').next().unwrap_or_default();
                    let field = Name::from(js_trim(field));
                    transforms.remove(&field);
                    names.push(field);
                }
                Value::Object(entries) => {
                    let mut name = None;
                    let mut transform = None;
                    for (key, value) in entries {
                        if key == "transform" {
                            transform = Some(value);
                            continue;
                        }
                        self.is_pending |= is_open(&value);
                        if let ("name", Value::String(value)) = (key.as_str(), value) {
                            name = Some(value.to_name());
                        }
                    }
                    let Some(name) = name else { continue };
                    match transform {
                        Some(transform) => transforms.insert(name.clone(), (position, transform)),
                        None => transforms.remove(&name),
                    };
                    names.push(name);
                }
                input => self.is_pending |= is_open(&input),
            }
        }
        (unique(names), transforms)
    }

    /// The inputs with their transforms.
    fn inputs(&mut self, analysis: &ClassAnalysis, listed: &Transforms) -> Box<[InputRecord]> {
        let members = self.input_options();
        let mut inputs = Vec::with_capacity(analysis.fields.inputs.len());
        for input in &analysis.fields.inputs {
            let name = input.class_property_name.as_str();
            let transform = if input.is_signal {
                None
            } else if let Some(options) = members.get(name) {
                options.and_then(|options| {
                    let value = self.transform_option(options)?;
                    self.transform(&value, (options, None))
                })
            } else {
                listed.get(name).and_then(|(position, value)| {
                    self.transform(value, (self.field("inputs")?, Some(*position)))
                })
            };
            inputs.push(InputRecord {
                class_property_name: Name::from(name),
                binding_property_name: Name::from(input.binding_property_name.as_str()),
                required: input.required,
                is_signal: input.is_signal,
                transform: transform.map(Box::new),
            });
        }
        inputs.into_boxed_slice()
    }

    /// The predicates of the queries that need other files (`extractDecoratorQueryMetadata`).
    fn open_predicates(&self) -> Box<[Value]> {
        if self.reader.others.is_some() {
            return Box::default();
        }
        let names = self.reader.names;
        let is_query = |callee: &Expression<'_>| {
            let name = core_decorator(names, self.scope, callee);
            matches!(name, Some("ViewChild" | "ViewChildren" | "ContentChild" | "ContentChildren"))
        };
        let of_members = self.class.body.body.iter().flat_map(decorators_of);
        let of_members = of_members.filter_map(|decorator| match &decorator.expression {
            Expression::CallExpression(call) => Some((&call.callee, &call.arguments)),
            _ => None,
        });
        let listed = match self.field("queries").map(unwrap_expression) {
            Some(Expression::ObjectExpression(queries)) => &queries.properties[..],
            _ => &[],
        };
        let listed = listed.iter().filter_map(|query| match query {
            ObjectPropertyKind::ObjectProperty(query) => match unwrap_expression(&query.value) {
                Expression::NewExpression(new) => Some((&new.callee, &new.arguments)),
                _ => None,
            },
            _ => None,
        });
        let queries = of_members.chain(listed).filter(|(callee, _)| is_query(callee));
        let predicates = queries.filter_map(|(_, arguments)| arguments.first()?.as_expression());
        let values = predicates.map(|predicate| {
            let predicate = self.unwrap_forward_ref(predicate);
            self.reader.values.evaluate_strictly(predicate, self.scope).value
        });
        values.filter(is_open).collect()
    }

    /// `X` if the expression is `forwardRef(() => X)` (`tryUnwrapForwardRef`).
    fn unwrap_forward_ref(&self, expression: &'a Expression<'a>) -> &'a Expression<'a> {
        let Expression::CallExpression(call) = unwrap_expression(expression) else {
            return expression;
        };
        let [argument] = call.arguments.as_slice() else { return expression };
        if core_decorator(self.reader.names, self.scope, &call.callee) != Some("forwardRef") {
            return expression;
        }
        argument.as_expression().and_then(expand_forward_ref).unwrap_or(expression)
    }

    /// The members with an `@Input`, and its argument.
    fn input_options(&self) -> FxHashMap<&'a str, Option<&'a Expression<'a>>> {
        let mut members = FxHashMap::default();
        for element in &self.class.body.body {
            let decorators = decorators_of(element);
            if decorators.is_empty() {
                continue;
            }
            let Some(member) = Member::of(element) else { continue };
            let input = decorators.iter().find(|decorator| {
                let name = core_decorator(self.reader.names, self.scope, &decorator.expression);
                name == Some("Input")
            });
            if let Some(input) = input {
                let options = match &input.expression {
                    Expression::CallExpression(call) => {
                        call.arguments.first().and_then(Argument::as_expression)
                    }
                    _ => None,
                };
                members.insert(member.name, options);
            }
        }
        members
    }

    /// The `transform` in the argument of an `@Input`.
    fn transform_option(&mut self, options: &'a Expression<'a>) -> Option<Value> {
        // Most have an alias, or are only required.
        if matches!(options, Expression::StringLiteral(_)) {
            return None;
        }
        let Value::Object(entries) = self.value(options) else { return None };
        let mut transform = None;
        for (name, value) in entries {
            if name == "transform" {
                transform = Some(value);
            } else {
                self.is_pending |= is_open(&value);
            }
        }
        transform
    }

    /// The type that a transform takes (`parseDecoratorInputTransformFunction`). It is in an
    /// expression, perhaps in one of the elements of that.
    fn transform(
        &self,
        value: &Value,
        (container, position): (&Expression<'_>, Option<u32>),
    ) -> Option<InputTransform> {
        let names = self.reader.names;
        let foreign = |symbol: &SymbolRef, named_by: &Option<Name>, place| {
            Some(InputTransform::Function(TransformFunction {
                symbol: symbol.clone(),
                named_by: named_by.clone(),
                place,
                container: self.place(container.span()),
                position,
            }))
        };
        let parameter = match value {
            Value::Function(function) => match function.origin {
                Some(origin) => {
                    let transform = function.transform.clone();
                    let function = Foreign::function(origin, Name::new_const(""), transform, true);
                    let symbol = SymbolRef::new(Root::Foreign(Box::new(function)));
                    return foreign(&symbol, &None, self.place(container.span()));
                }
                None => function.transform.clone(),
            },
            Value::Reference(function) => match &function.symbol.root {
                Root::Import(_) | Root::Alias(_) | Root::Ambient(_) | Root::Foreign(_) => {
                    let Referenced { symbol, named_by, place, .. } = &**function;
                    return foreign(symbol, named_by, *place);
                }
                _ => match self.reader.values.function(&function.symbol, self.scope) {
                    // That there are more signatures is an error, which the compiler has found.
                    Some((function, scope)) => transform_parameter(names, function, 1, scope),
                    None => library_parameter(&function.symbol.root)?,
                },
            },
            _ => return None,
        };
        match parameter {
            TransformParameter::None => Some(InputTransform::Unknown),
            TransformParameter::Typed(ty) => Some(InputTransform::Type(ty)),
            _ => None,
        }
    }

    /// What only a component has (`ComponentDecoratorHandler.analyze`).
    fn component(&mut self, directive: &mut DirectiveRecord, analysis: &ClassAnalysis) {
        let is_standalone = directive.is_standalone;
        let preserve_whitespaces =
            self.flag("preserveWhitespaces").unwrap_or(self.reader.options.preserve_whitespaces);
        let imports = self.list("imports");
        let deferred_imports = self.deferred_imports().filter(|_| is_standalone);
        let kept_deferred_imports = analysis.kept_deferred_imports.iter();
        let kept_deferred_imports = kept_deferred_imports.map(|kept| KeptImport {
            place: self.place(kept.import),
            entries: kept.entries.iter().map(|entry| self.place(*entry)).collect(),
        });
        let kept_deferred_imports = Local(kept_deferred_imports.collect());
        let core_enum = ["encapsulation", "changeDetection"].into_iter().find_map(|name| {
            let field = self.field(name)?;
            let place = self.place(field.span());
            is_core_enum(self.reader.names, self.scope, field).then_some((name, place))
        });
        let foreign_imports = self.foreign_imports().filter(|_| {
            is_standalone && self.reader.options.changes.has(Change::ForeignComponents)
        });
        let schemas = if !is_standalone {
            None
        } else if self.field("schemas").is_some() {
            // An error in them is fatal: there is no component then.
            Some(self.schemas().unwrap_or_default())
        } else {
            Some(Box::default())
        };
        let animations = self.field("animations").map(|animations| {
            let value = self.value(animations);
            let mut names = Vec::new();
            let includes_dynamic_animations = !self.triggers(value, &mut names);
            let static_trigger_names = names.into_boxed_slice();
            AnimationTriggerNames { includes_dynamic_animations, static_trigger_names }
        });
        let template = self.template();
        let interpolation = self.interpolation();
        // Else nothing of a file is part of the metadata.
        let needs_file = self.reader.options.enable_selectorless || animations.is_some();
        self.is_pending |= needs_file
            && self.reader.others.is_none()
            && matches!(template, Some(TemplateSource::External { .. }));
        let content = match &template {
            None => Some(TemplateRecord::default()),
            Some(TemplateSource::External { url, .. }) => match &self.reader.others {
                Some(others) => (others.template)(url),
                None => None,
            },
            Some(TemplateSource::Inline { .. }) => {
                // The literal without its escapes.
                let text = self.field("template").and_then(literal).unwrap_or_default();
                Some(self.read_template(text, preserve_whitespaces, interpolation.as_deref()))
            }
            Some(TemplateSource::Indirect { text, .. }) => {
                Some(self.read_template(text, preserve_whitespaces, interpolation.as_deref()))
            }
        };
        let mut styles = self.styles();
        if let (Some(template), Some(content)) = (self.field("template"), &content) {
            let place = self.place(template.span());
            let urls = content.style_urls.iter().cloned();
            styles.extend(urls.map(|url| StyleSource::Linked { url, place }));
        }
        directive.styles = Local(styles.into_boxed_slice());
        let symbols = content.as_ref().and_then(|c| c.local_referenced_symbols.clone());
        let has_animations = content.as_ref().is_some_and(|content| content.has_animations);
        let has_conflict = self.reader.options.changes.has(Change::RejectsMixedAnimations);
        directive.is_poisoned |= self.template_conflicts(
            is_standalone,
            has_conflict && has_animations && animations.is_some(),
            symbols.is_some(),
        );
        directive.ng_content_selectors = Some(match (&template, content) {
            (Some(TemplateSource::External { .. }), _) | (_, None) => {
                NgContentSelectors::InTemplateFile
            }
            (_, Some(content)) => NgContentSelectors::Known(content.ng_content_selectors),
        });
        directive.component = Some(Box::new(ComponentRecord {
            template: Local(template),
            imports,
            deferred_imports,
            kept_deferred_imports,
            core_enum: Local(core_enum),
            foreign_imports,
            view_providers: self.providers("viewProviders"),
            schemas,
            animation_trigger_names: animations,
            preserve_whitespaces,
            interpolation: Local(interpolation),
            is_selectorless: symbols.is_some(),
            local_referenced_symbols: symbols,
        }));
    }

    /// Finds what the decorator has and its template does not allow. Returns whether there is such.
    fn template_conflicts(
        &mut self,
        is_standalone: bool,
        has_animations: bool,
        is_selectorless: bool,
    ) -> bool {
        let count = self.errors.len();
        let error = |code, place, message: String| ClassError {
            code,
            is_warning: false,
            file: None,
            place,
            message: message.into(),
            related: Box::default(),
            value: None,
        };
        if has_animations && let Some(animations) = self.field("animations") {
            self.errors.push(error(
                COMPONENT_ANIMATIONS_CONFLICT,
                self.place(animations.span()),
                "A component cannot have both the '@Component.animations' property (legacy \
                 animations) and use 'animate.enter' or 'animate.leave' in the template."
                    .to_owned(),
            ));
        }
        if is_selectorless && !is_standalone {
            let name = self.class.id.as_ref().map_or(self.class.span, |id| id.span);
            let at = self.field("standalone").map_or(name, GetSpan::span);
            self.errors.push(error(
                COMPONENT_NOT_STANDALONE,
                self.place(at),
                "Cannot use selectorless with a component that is not standalone".to_owned(),
            ));
        } else if is_selectorless {
            let mut lists = ["imports", "deferredImports"].into_iter();
            if let Some((name, list)) = lists.find_map(|name| Some((name, self.field(name)?))) {
                self.errors.push(error(
                    UNSUPPORTED_SELECTORLESS_COMPONENT_FIELD,
                    self.place(list.span()),
                    format!("Cannot use the \"{name}\" field in a selectorless component"),
                ));
            }
        }
        self.errors.len() > count
    }

    fn read_template(
        &self,
        text: &str,
        preserves_whitespaces: bool,
        interpolation: Option<&Interpolation>,
    ) -> TemplateRecord {
        let MetadataReader { options, allocator, .. } = *self.reader;
        let markers = interpolation.map(|it| it.markers(allocator));
        template::read(text, preserves_whitespaces, markers, options, allocator)
    }

    /// `interpolation`, for a version that has it. That it is wrong is an error, which the compiler
    /// has found.
    fn interpolation(&mut self) -> Option<Box<Interpolation>> {
        let version = self.reader.options.angular_version?;
        let markers = self.field("interpolation")?;
        if !version.reads_interpolation_markers() {
            return None;
        }
        let Value::Array(markers) = self.value(markers) else { return None };
        match &*markers {
            [Value::String(start), Value::String(end)] => {
                Some(Box::new(Interpolation { start: start.to_name(), end: end.to_name() }))
            }
            _ => None,
        }
    }

    /// `validateAndFlattenComponentImports`, as far as it finds the expression of each block.
    fn deferred_imports(&self) -> Option<DeferredImports> {
        let expression = self.field("deferredImports")?;
        let evaluated = self.evaluate(expression);
        let properties = match expression {
            Expression::ObjectExpression(object) => &object.properties[..],
            _ => &[],
        };
        // Upstream looks for an assignment, which `{ block }` is not.
        let places = properties.iter().filter_map(|property| match property {
            ObjectPropertyKind::ObjectProperty(block) if !block.shorthand => {
                Some((Name::from(key_name(&block.key)?), self.place(block.value.span())))
            }
            _ => None,
        });
        let places = places.collect::<Vec<_>>();
        let Value::Object(blocks) = evaluated.value else {
            let blocks = Local(places.into_boxed_slice());
            return Some(DeferredImports::List { list: evaluated, blocks });
        };
        let blocks = blocks.into_iter().map(|(name, value)| {
            let place = places.iter().find(|(block, _)| *block == name).map(|(_, place)| *place);
            let place = place.unwrap_or(evaluated.place);
            (name, Evaluated { value, place })
        });
        Some(DeferredImports::ByBlock { blocks: blocks.collect(), place: evaluated.place })
    }

    /// `extractForeignImportsFromAst`: `foreignImports: [reactImport(Component)]`.
    fn foreign_imports(&self) -> Option<Box<[Name]>> {
        let Expression::ArrayExpression(imports) = unwrap_expression(self.field("foreignImports")?)
        else {
            return Some(Box::default());
        };
        let names = imports.elements.iter().filter_map(|import| {
            let Expression::CallExpression(call) = unwrap_expression(import.as_expression()?)
            else {
                return None;
            };
            let Expression::Identifier(_) = unwrap_expression(&call.callee) else { return None };
            let [argument] = call.arguments.as_slice() else { return None };
            match unwrap_expression(argument.as_expression()?) {
                Expression::Identifier(id) => Some(Name::from(id.name.as_str())),
                _ => None,
            }
        });
        Some(names.collect())
    }

    /// `collectLegacyAnimationNames`. Returns whether all names are known.
    fn triggers(&mut self, value: Value, names: &mut Vec<Name>) -> bool {
        match value {
            Value::Object(entries) => {
                match entries.into_iter().find(|(key, _)| key == "name").map(|(_, name)| name) {
                    Some(Value::String(name)) => {
                        names.push(name.to_name());
                        true
                    }
                    Some(name) => {
                        self.is_pending |= is_open(&name);
                        false
                    }
                    None => false,
                }
            }
            Value::Array(values) => {
                let mut is_complete = true;
                for value in values {
                    is_complete &= self.triggers(value, names);
                }
                is_complete
            }
            value => {
                self.is_pending |= is_open(&value);
                false
            }
        }
    }

    /// `parseTemplateDeclaration`. `None` if there is no template, or none that is a string.
    fn template(&mut self) -> Option<TemplateSource> {
        if let Some(url) = self.field("templateUrl") {
            let place = self.place(url.span());
            return Some(TemplateSource::External { url: self.string("templateUrl")?, place });
        }
        let template = self.field("template")?;
        if literal(template).is_some() {
            let (text, start) = self.content(template.span());
            return Some(TemplateSource::Inline { text, start });
        }
        let place = self.place(template.span());
        let text = self.string("template")?;
        Some(TemplateSource::Indirect { text: text.as_str().into(), place })
    }

    /// Where the content of a literal is.
    fn content(&self, literal: Span) -> (Span, u32) {
        let text = literal.shrink(1);
        (text, self.reader.names.file.units.at(text.start))
    }

    /// The styles of a component: `styles`, `styleUrl` and `styleUrls`.
    fn styles(&mut self) -> Vec<StyleSource> {
        let mut styles = Vec::new();
        match self.field("styles") {
            Some(Expression::ArrayExpression(array)) => {
                for element in &array.elements {
                    match element {
                        ArrayExpressionElement::SpreadElement(spread) => {
                            self.style_texts(&spread.argument, &mut styles);
                        }
                        element => {
                            if let Some(element) = element.as_expression() {
                                self.style_texts(element, &mut styles);
                            }
                        }
                    }
                }
            }
            Some(expression) => self.style_texts(expression, &mut styles),
            None => {}
        }
        for field in ["styleUrls", "styleUrl"] {
            if let Some(expression) = self.field(field) {
                self.style_urls(expression, &mut styles);
            }
        }
        styles
    }

    fn style_texts(&mut self, expression: &'a Expression<'a>, styles: &mut Vec<StyleSource>) {
        if literal(expression).is_some() {
            let (text, start) = self.content(expression.span());
            styles.push(StyleSource::Inline { text, start });
            return;
        }
        let place = self.place(expression.span());
        for text in self.strings(expression) {
            styles.push(StyleSource::Indirect { text: text.as_str().into(), place });
        }
    }

    /// `extractStyleUrlsFromExpression`
    fn style_urls(&mut self, expression: &'a Expression<'a>, styles: &mut Vec<StyleSource>) {
        if let Expression::ArrayExpression(array) = expression {
            for element in &array.elements {
                match element {
                    ArrayExpressionElement::SpreadElement(spread) => {
                        self.style_urls(&spread.argument, styles);
                    }
                    element => {
                        if let Some(element) = element.as_expression() {
                            self.style_urls(element, styles);
                        }
                    }
                }
            }
            return;
        }
        let place = self.place(expression.span());
        for url in self.strings(expression) {
            styles.push(StyleSource::External { url, place });
        }
    }

    /// The string, or the strings in the array, that an expression is.
    fn strings(&mut self, expression: &'a Expression<'a>) -> Vec<Name> {
        // The styles of a class do not make it wait for another file either.
        let is_pending = self.is_pending;
        let value = self.value(expression);
        self.is_pending = is_pending;
        let values = match value {
            Value::Array(values) => values,
            value => Box::from([value]),
        };
        let strings = values.into_iter().filter_map(|value| match value {
            Value::String(text) => Some(text.to_name()),
            _ => None,
        });
        strings.collect()
    }
}

/// The parameter of a function of TypeScript's library, such as `Number`.
fn library_parameter(function: &Root) -> Option<TransformParameter> {
    let Root::Global(name) = function else { return None };
    let text = library_function_parameter(name)?;
    Some(TransformParameter::Typed(TypeText { text: text.into(), ..TypeText::default() }))
}

/// The value of a string literal, or of a template literal without expressions.
fn literal<'a>(expression: &'a Expression<'a>) -> Option<&'a str> {
    match expression {
        Expression::StringLiteral(literal) => literal.value.as_str(),
        Expression::TemplateLiteral(template) => match template.quasis.as_slice() {
            [quasi] => quasi.value.cooked.and_then(JSStr::as_str),
            _ => None,
        },
        _ => None,
    }
}

/// `text.trim()`
fn js_trim(text: &str) -> &str {
    text.trim_matches(oxc_angular_compiler::is_js_whitespace)
}
