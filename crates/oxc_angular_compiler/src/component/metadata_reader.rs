//! What the compiler knows of a decorated class from its file, for a crate that keeps an index of a
//! project's classes and does not compile them.
//!
//! [`FileReader`] reads the fields of a class and checks it, in the order of ngtsc's handlers. What
//! the fields that list classes name (`imports`, `declarations`, ...) is left to the index, which
//! knows the other files.

use std::cell::{Cell, OnceCell};
use std::rc::Rc;

use oxc_allocator::Allocator;
use oxc_ast::ast::{Class, ObjectExpression, Program, StringLiteral};
use oxc_diagnostics::{LabeledSpan, OxcDiagnostic, Severity};
use oxc_semantic::SemanticBuilder;
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{BinaryOperator, UnaryOperator};

use super::class_errors::is_standalone_component;
use super::decorator::component_errors;
use super::decorator_errors::{
    directive_argument_error, ng_module_errors, pipe_error, primary_decorator,
    undecorated_class_error,
};
use super::{AngularVersion, ImportMap, build_import_map};
use crate::diagnostics::ErrorCode;
use crate::directive::{
    Budget, FileScope, ImportValueResolver, StringConsts, Value, angular_decorator_config,
    binary_operation, class_bindings, class_decorator_config, collect_string_consts,
    config_property, decorator_io_errors, directive_flag_error, es_global_function_param,
    extract_content_queries_in, host_directives_error, param_decorator_errors, param_token_error,
    parse_decorator_queries, primitive_to_string, selector_syntax_error, unary_operation,
};

pub use crate::directive::{ForeignRef, StaticValue, type_declaration};

/// Gives the values that other files export.
pub trait OtherFiles {
    /// The value of an export of a module, by the specifier that the file has. `None` if it is not
    /// known.
    fn export(&self, module: &str, name: &str) -> Option<StaticValue>;

    /// A static member of a class.
    fn member(&self, class: &ForeignRef, name: &str) -> Option<StaticValue>;

    /// What a function returns, unless that depends on its arguments.
    fn call(&self, function: &ForeignRef) -> Option<StaticValue>;
}

/// Asks [`OtherFiles`], and remembers if something is not known.
struct Resolver<'f> {
    files: Option<Rc<dyn OtherFiles + 'f>>,
    has_unknown: Rc<Cell<bool>>,
}

impl Resolver<'_> {
    fn ask(
        &self,
        value: impl FnOnce(&dyn OtherFiles) -> Option<StaticValue>,
    ) -> Option<StaticValue> {
        let value = self.files.as_deref().and_then(value);
        if value.is_none() {
            self.has_unknown.set(true);
        }
        value
    }
}

impl ImportValueResolver for Resolver<'_> {
    fn resolve(&self, module: &str, name: &str) -> Option<StaticValue> {
        self.ask(|files| files.export(module, name))
    }

    fn member(&self, target: &ForeignRef, key: &str) -> Option<StaticValue> {
        self.ask(|files| files.member(target, key))
    }

    fn call(&self, target: &ForeignRef, _: &[StaticValue], _: &Budget) -> Option<StaticValue> {
        self.ask(|files| files.call(target))
    }
}

/// An error in a class.
#[derive(Debug, Clone)]
pub struct ClassError {
    /// The code as `ErrorCode` has it, such as 1010. `None` for one that ngtsc has no code for.
    pub code: Option<u32>,
    /// The node.
    pub span: Span,
    /// The message. Those of a chain are on lines of their own.
    pub message: String,
    /// Other nodes that explain it.
    pub related: Vec<(Span, String)>,
}

/// An input that a class declares itself.
#[derive(Debug, Clone)]
pub struct InputField {
    /// The property of the class.
    pub class_property_name: String,
    /// The name in templates.
    pub binding_property_name: String,
    /// Whether it is required.
    pub required: bool,
    /// Whether it is a signal.
    pub is_signal: bool,
}

/// The fields of a directive or component.
#[derive(Debug, Clone, Default)]
pub struct DirectiveFields {
    /// The inputs. A property has one.
    pub inputs: Vec<InputField>,
    /// The outputs, each with the property of the class and the name in templates.
    pub outputs: Vec<(String, String)>,
    /// The properties of the content queries.
    pub content_queries: Vec<String>,
}

/// What the file of a class says about it.
#[derive(Debug, Clone, Default)]
pub struct ClassAnalysis {
    /// The errors, but for those in a list of classes.
    pub errors: Vec<ClassError>,
    /// Whether ngtsc has metadata of the class: it throws none of the errors, and no `jit` turns
    /// the class over to another compiler.
    pub has_metadata: bool,
    /// Whether ngtsc does not check the template, because of one of the errors.
    pub is_poisoned: bool,
    /// Whether it depends on a value of another file that is not known.
    pub is_pending: bool,
    /// The decorator that makes the class what it is: `Component`, `Directive`, `Pipe` or
    /// `NgModule`, and where it is.
    pub decorator: Option<(&'static str, Span)>,
    /// The fields of a directive or component with metadata.
    pub fields: DirectiveFields,
}

/// The code of a parameter of a constructor without a token.
const PARAM_MISSING_TOKEN: u32 = 2003;

impl ClassAnalysis {
    /// Adds an error. One without a code can stand for a value of another file.
    fn add(&mut self, error: &OxcDiagnostic, has_unknown: bool) {
        if error.severity != Severity::Error {
            return;
        }
        let code = error.code.number.as_deref().and_then(|code| code.strip_prefix("NG"));
        let code = code.and_then(|code| code.parse().ok());
        if code.is_none() && has_unknown {
            self.is_pending = true;
            return;
        }
        let labels = error.labels.iter().map(|label| {
            let start = label.offset();
            let text = label.label().unwrap_or_default().to_owned();
            (Span::new(start, start + label.len()), text)
        });
        let mut labels = labels.collect::<Vec<_>>().into_iter();
        let (span, _) = labels.next().unwrap_or_default();
        let mut message = chained(&error.message);
        // The chain of an error in a constructor is written as help.
        if code == Some(PARAM_MISSING_TOKEN)
            && let Some(help) = &error.help
        {
            message = format!("{message}\n  {help}");
        }
        self.errors.push(ClassError { code, span, message, related: labels.collect() });
    }
}

/// A message with its chain on lines of their own, as TypeScript prints one. The compiler has what
/// the wrong value is in the same line.
fn chained(message: &str) -> String {
    const DYNAMIC: &str = " Value could not be determined statically.";
    const PRIVATE_MEMBER: &str = "\nUpdate the class field to be either: ";
    let wrong = message.rfind(" Value is of type '").filter(|_| message.ends_with("'."));
    let dynamic = message.ends_with(DYNAMIC).then(|| message.len() - DYNAMIC.len());
    match wrong.or(dynamic).or_else(|| message.find(PRIVATE_MEMBER)) {
        Some(at) => format!("{}\n  {}", &message[..at], &message[at + 1..]),
        None => message.to_owned(),
    }
}

/// Reads the decorated classes of a file.
pub struct FileReader<'a> {
    allocator: &'a Allocator,
    program: &'a Program<'a>,
    source: &'a str,
    angular_version: Option<AngularVersion>,
    consts: StringConsts<'a>,
    import_map: OnceCell<ImportMap<'a>>,
    has_unknown: Rc<Cell<bool>>,
}

impl<'a> FileReader<'a> {
    /// A reader of the classes of `program`, parsed from `source`.
    pub fn new(
        allocator: &'a Allocator,
        program: &'a Program<'a>,
        source: &'a str,
        angular_version: Option<AngularVersion>,
        files: Option<Rc<dyn OtherFiles + 'a>>,
    ) -> Self {
        let has_unknown = Rc::new(Cell::new(false));
        let resolver = Resolver { files, has_unknown: Rc::clone(&has_unknown) };
        let consts = collect_string_consts(allocator, program)
            .with_angular_version(angular_version)
            .with_resolver(Rc::new(resolver));
        let import_map = OnceCell::new();
        Self { allocator, program, source, angular_version, consts, import_map, has_unknown }
    }

    /// Reads a class at the top level of the file.
    pub fn analyze(&self, class: &'a Class<'a>) -> ClassAnalysis {
        self.analyze_in(class, &self.consts)
    }

    /// Reads classes that are in functions, blocks or namespaces. The names in their metadata can
    /// be those of what is around them.
    pub fn analyze_nested(
        allocator: &'a Allocator,
        program: &'a Program<'a>,
        source: &'a str,
        angular_version: Option<AngularVersion>,
        files: Option<Rc<dyn OtherFiles + 'a>>,
        classes: &[&'a Class<'a>],
    ) -> Vec<ClassAnalysis> {
        let scoping = SemanticBuilder::new().build(program).semantic.into_scoping();
        let scopes = classes.iter().map(|class| {
            let scope = class.scope_id.get().and_then(|scope| scoping.scope_parent_id(scope));
            (class.span, scope.unwrap_or_else(|| scoping.root_scope_id()))
        });
        let scopes = FileScope::nested(program, &scopes.collect::<Vec<_>>(), &scoping);
        let reader = FileReader::new(allocator, program, source, angular_version, files);
        let classes = classes.iter().zip(scopes);
        classes
            .map(|(class, scope)| reader.analyze_in(class, &reader.consts.nested(scope)))
            .collect()
    }

    fn analyze_in(&self, class: &'a Class<'a>, consts: &StringConsts<'a>) -> ClassAnalysis {
        let mut analysis = ClassAnalysis::default();
        self.has_unknown.set(false);
        if let Some(error) = undecorated_class_error(class, consts) {
            analysis.add(&error, false);
            return analysis;
        }
        let (name, decorator) = match primary_decorator(class, consts) {
            Ok(Some(primary)) => primary,
            Ok(None) => return analysis,
            Err(error) => {
                analysis.add(&error, false);
                return analysis;
            }
        };
        analysis.decorator = Some((name, decorator.span));
        let config = class_decorator_config(decorator);
        if name != "Pipe" && config.is_some_and(|config| config_property(config, "jit").is_some()) {
            return analysis;
        }
        let implicit_standalone =
            self.angular_version.is_none_or(|version| version.supports_implicit_standalone());
        let mut module_errors = Vec::new();
        let fatal = match name {
            "Component" | "Directive" => directive_argument_error(decorator),
            "Pipe" => pipe_error(decorator, consts),
            _ => {
                let is_standalone =
                    |class| is_standalone_component(class, consts, implicit_standalone);
                match ng_module_errors(class, decorator, consts, is_standalone) {
                    Ok((errors, _)) => {
                        module_errors = errors;
                        None
                    }
                    Err(error) => Some(error),
                }
            }
        };
        if let Some(error) = fatal {
            let error = OxcDiagnostic::from(error);
            let lists: &[&str] = &["declarations", "imports", "exports"];
            if name == "NgModule" && is_in(config, lists, &error) {
                // The index has it. ngtsc reads no more of the class, but that takes nothing away
                // from a class that has no metadata.
                analysis.has_metadata = true;
            } else {
                analysis.add(&error, self.has_unknown.get());
            }
            return analysis;
        }
        let error = self.directive_errors(class, consts);
        if let Some(error) = error {
            let is_listed = is_in(config, &["hostDirectives"], &error);
            if !is_listed {
                analysis.add(&error, self.has_unknown.get());
                return analysis;
            }
        }
        analysis.has_metadata = true;
        if name == "NgModule" {
            for error in &module_errors {
                analysis.add(error, self.has_unknown.get());
            }
            return analysis;
        }
        if name == "Pipe" {
            return analysis;
        }
        analysis.fields = self.directive_fields(class, config, consts);
        if name == "Component" {
            self.has_unknown.set(false);
            let found = component_errors(class, consts, self.angular_version);
            analysis.has_metadata = !found.is_fatal;
            for error in &found.errors {
                let is_listed = is_in(config, &["imports", "deferredImports"], error);
                if !is_listed || error.code.number.as_deref() == Some(NOT_STANDALONE) {
                    let before = analysis.errors.len();
                    analysis.add(error, self.has_unknown.get());
                    // The selector of a shadow DOM component poisons nothing.
                    analysis.is_poisoned |= found.stops && analysis.errors.len() > before;
                }
            }
        }
        analysis
    }

    /// The first error in what a directive and a component have (`extractDirectiveMetadata`).
    fn directive_errors(
        &self,
        class: &'a Class<'a>,
        consts: &StringConsts<'a>,
    ) -> Option<OxcDiagnostic> {
        let version = self.angular_version;
        decorator_io_errors(self.allocator, class, Some(self.source), consts, version)
            .into_iter()
            .chain(param_decorator_errors(class, consts))
            .next()
            .or_else(|| {
                let import_map = self
                    .import_map
                    .get_or_init(|| build_import_map(self.allocator, &self.program.body, None));
                param_token_error(class, import_map, consts)
            })
            .or_else(|| directive_flag_error(class, consts, version))
            .or_else(|| host_directives_error(self.allocator, class, consts))
            .or_else(|| selector_syntax_error(class, consts))
    }

    fn directive_fields(
        &self,
        class: &'a Class<'a>,
        config: Option<&'a ObjectExpression<'a>>,
        consts: &StringConsts<'a>,
    ) -> DirectiveFields {
        let (allocator, source) = (self.allocator, Some(self.source));
        let mut fields = DirectiveFields::default();
        let bindings = class_bindings(allocator, class, config, self.source, consts);
        fields.inputs.extend(bindings.0.iter().map(|input| InputField {
            class_property_name: input.class_property_name.to_string(),
            binding_property_name: input.binding_property_name.to_string(),
            required: input.required,
            is_signal: input.is_signal,
        }));
        let outputs = bindings.1.iter();
        fields.outputs.extend(outputs.map(|(field, name)| (field.to_string(), name.to_string())));
        let members = extract_content_queries_in(allocator, class, source, Some(consts));
        let decorator_queries =
            angular_decorator_config(class, consts).and_then(|(config, name)| {
                Some(parse_decorator_queries(allocator, config?, class, source, consts, name))
            });
        let listed = decorator_queries.iter().flat_map(|queries| &queries.content);
        let queries = members.iter().chain(listed);
        fields.content_queries.extend(queries.map(|query| query.property_name.to_string()));
        fields
    }
}

const NOT_STANDALONE: &str = ErrorCode::ComponentNotStandalone.as_str();

/// Whether an error is in one of the fields of a decorator.
fn is_in(config: Option<&ObjectExpression<'_>>, fields: &[&str], error: &OxcDiagnostic) -> bool {
    let Some(at) = error.labels.first().map(LabeledSpan::offset) else { return false };
    config.is_some_and(|config| {
        let mut values = fields.iter().filter_map(|field| config_property(config, field));
        values.any(|value| (value.span().start..value.span().end).contains(&at))
    })
}

/// A value of a primitive type.
#[derive(Debug, Clone, PartialEq)]
pub enum Primitive {
    /// `null`
    Null,
    /// `undefined`
    Undefined,
    /// A boolean.
    Bool(bool),
    /// A number.
    Number(f64),
    /// A string.
    String(String),
}

impl Primitive {
    fn to_value<'v>(&self) -> Value<'v> {
        match self {
            Self::Null => Value::Null,
            Self::Undefined => Value::Undefined,
            Self::Bool(value) => Value::Bool(*value),
            Self::Number(value) => Value::Number(*value),
            Self::String(value) => Value::String(value.clone()),
        }
    }

    fn of(value: Value<'_>) -> Option<Self> {
        match value {
            Value::Null => Some(Self::Null),
            Value::Undefined => Some(Self::Undefined),
            Value::Bool(value) => Some(Self::Bool(value)),
            Value::Number(value) => Some(Self::Number(value)),
            Value::String(value) => Some(Self::String(value)),
            _ => None,
        }
    }

    /// `String(value)`
    pub fn to_js_string(&self) -> String {
        primitive_to_string(&self.to_value())
    }
}

/// The result of an operator, if ngtsc evaluates it.
pub fn evaluate_unary(operator: UnaryOperator, value: &Primitive) -> Option<Primitive> {
    Primitive::of(unary_operation(operator, &value.to_value()))
}

/// The result of an operator, if ngtsc evaluates it.
pub fn evaluate_binary(
    operator: BinaryOperator,
    left: &Primitive,
    right: &Primitive,
) -> Option<Primitive> {
    Primitive::of(binary_operation(operator, &left.to_value(), &right.to_value()))
}

/// The type of the first parameter of a function of TypeScript's library (`parseFloat`), which can
/// be the `transform` of an input.
pub fn library_function_parameter(name: &str) -> Option<&'static str> {
    es_global_function_param(name)
}

/// A string literal as TypeScript prints one that it made.
pub fn string_literal(literal: &StringLiteral<'_>) -> String {
    crate::directive::quote_string_literal(literal)
}

/// A number as JavaScript prints it.
pub fn number_to_string(value: f64) -> String {
    primitive_to_string(&Value::Number(value))
}

#[cfg(test)]
mod tests {
    use oxc_ast::ast::Statement;
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    use super::*;

    fn analyze(source: &str) -> Vec<ClassAnalysis> {
        let allocator = Allocator::default();
        let program = Parser::new(&allocator, source, SourceType::ts()).parse().program;
        let program = allocator.alloc(program);
        let source = allocator.alloc_str(source);
        let reader = FileReader::new(&allocator, program, source, None, None);
        let classes = program.body.iter().filter_map(|statement| match statement {
            Statement::ClassDeclaration(class) => Some(reader.analyze(class)),
            _ => None,
        });
        classes.collect()
    }

    fn codes(analysis: &ClassAnalysis) -> Vec<Option<u32>> {
        analysis.errors.iter().map(|error| error.code).collect()
    }

    /// The codes are those of the recording of ngtsc for the same classes.
    #[test]
    fn errors_have_the_number_of_their_code() {
        let found = analyze(
            "import { Component, Directive, Input } from '@angular/core';
            enum Names { A = 'a' }
            @Component({ standalone: false, imports: [], template: '' }) class Old {}
            @Directive({ exportAs: Names.A }) class EnumExport {}
            class Plain { @Input() value = 1; }",
        );
        let [old, enum_export, plain] = found.as_slice() else { panic!("{found:?}") };
        assert_eq!(codes(old), [Some(2010)]);
        assert!(old.has_metadata && old.is_poisoned);
        assert_eq!(old.errors[0].related.len(), 1);
        assert_eq!(codes(enum_export), [Some(1010)]);
        assert_eq!(
            enum_export.errors[0].message,
            "exportAs must be a string\n  Value is of type 'Names'."
        );
        assert!(!enum_export.has_metadata);
        assert_eq!(codes(plain), [Some(2007)]);
    }

    #[test]
    fn a_class_waits_for_a_value_of_another_file() {
        let found = analyze(
            "import { Component, Directive } from '@angular/core';
            import { NAME, TEMPLATE } from './names';
            @Directive({ exportAs: NAME }) class Exported {}
            @Directive({ selector: `[${NAME}]` }) class Selected {}
            @Component({ template: TEMPLATE }) class WithTemplate {}
            @Directive({ inputs: [NAME] }) class WithInputs {}",
        );
        for analysis in &found {
            assert!(analysis.is_pending, "{analysis:?}");
            assert!(analysis.errors.is_empty(), "{analysis:?}");
        }
    }
}
