//! What the compiler knows of a decorated class from its file, for a crate that keeps an index of a
//! project's classes and does not compile them.
//!
//! [`FileReader`] reads the fields of a class and checks it, in the order of ngtsc's handlers. What
//! the fields that list classes name (`imports`, `declarations`, ...) is left to the index, which
//! knows the other files.

use std::cell::{Cell, OnceCell};
use std::rc::Rc;

use oxc_allocator::Allocator;
use oxc_ast::ast::{Class, Decorator, ObjectExpression, Program, StringLiteral, TSType};
use oxc_diagnostics::{LabeledSpan, OxcDiagnostic, Severity};
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::{GetSpan, Span};
use oxc_syntax::operator::{BinaryOperator, UnaryOperator};
use oxc_syntax::scope::ScopeId;
use oxc_syntax::symbol::SymbolId;
use rustc_hash::FxHashSet;

use super::decorator::component_errors;
use super::decorator_errors::{
    directive_argument_error, find_service_decorator, injectable_argument_error, ng_module_config,
    ng_module_field_errors, pipe_error, primary_decorator, service_argument_error,
    service_collision_error, strict_standalone_error, undecorated_class_error,
};
pub use super::deferred_symbols::KEPT_DEFERRED_IMPORT;
use super::deferred_symbols::{DeferredSymbols, OtherNames};
use super::{AngularVersion, ImportInfo, ImportMap, build_import_map};
use crate::class_metadata::entity_path;
use crate::diagnostics::Subject;
use crate::directive::{
    Budget, FileScope, ImportValueResolver, StrictScope, StringConsts, Value,
    angular_decorator_config, binary_operation, class_bindings, class_decorator_config,
    collect_string_consts, config_property, decorator_io_errors, directive_flag_error,
    es_global_function_param, extract_content_queries_in, find_angular_class_decorator,
    has_invalid_ctor, host_directives_error, injectable_param_token_error,
    injectable_requires_valid_ctor, is_es_global, merged_namespace_scopes, param_decorator_errors,
    param_token_error, parse_decorator_queries, primitive_to_string, selector_syntax_error,
    unary_operation,
};
use crate::util::{ctor_params, declared_classes, find_constructor};

pub use crate::directive::{
    DeclarationKind as ForeignKind, ForeignRef, StaticValue, TransformFunction, core_enum_member,
    type_declaration,
};

/// Gives the values that other files export. A module is named by the specifier that the file has.
pub trait OtherFiles {
    /// The value of an export of a module. `None` if it is not known.
    fn export(&self, module: &str, name: &str) -> Option<StaticValue>;

    /// What an import of a module binds by a name. The same, but that `default` can be all of the
    /// module.
    fn import(&self, module: &str, name: &str) -> Option<StaticValue>;

    /// The file itself, as [`ForeignRef::file`] names it.
    fn own_file(&self) -> &str;

    /// Whether a module is there and has no export with a name.
    fn lacks(&self, module: &str, name: &str) -> bool;

    /// A module, by the specifier that the file has: a reference without a path.
    fn module(&self, module: &str) -> Option<ForeignRef>;

    /// All exports of such a module, each with its value unless that is dynamic.
    fn exports(&self, module: &ForeignRef) -> Option<Vec<(String, Option<StaticValue>)>>;

    /// What `import * as namespace` is, if that is not the object of the exports of a module.
    fn namespace(&self, module: &str) -> Option<StaticValue>;

    /// What `ns.A.B` is in `import name = ns.A.B`, for an import `ns` of the file or a name that it
    /// does not have.
    fn entity(&self, name: &str, path: &[&str]) -> Option<StaticValue>;

    /// What a name is that the file neither declares nor imports.
    fn global(&self, name: &str) -> Option<StaticValue>;

    /// A static member of a class, or an export of a file.
    fn member(&self, target: &ForeignRef, name: &str) -> Option<StaticValue>;

    /// What a function returns for arguments. `None` if it is no function.
    fn call(&self, function: &ForeignRef, arguments: &[StaticValue]) -> Option<StaticValue>;

    /// What a reference is to. `None` if that is not there.
    fn kind(&self, target: &ForeignRef) -> Option<ForeignKind>;

    /// What a reference is to the `transform` of an input.
    fn transform(&self, target: &ForeignRef) -> TransformFunction;

    /// Whether what the file imports by a name is a namespace or has one. TypeScript also takes an
    /// import for one that leads nowhere.
    fn is_namespace(&self, name: &str) -> bool;

    /// Whether a name in the file's `declare module` for `module` is that of a declaration that the
    /// module exports, with a value or, for `for_namespace`, with a namespace.
    fn is_exported(&self, module: &str, name: &str, for_namespace: bool) -> bool;
}

/// Asks [`OtherFiles`], and remembers if something is not known.
struct Resolver<'f> {
    files: Option<Rc<dyn OtherFiles + 'f>>,
    has_unknown: Rc<Cell<bool>>,
}

impl Resolver<'_> {
    fn ask<T>(&self, value: impl FnOnce(&dyn OtherFiles) -> Option<T>) -> Option<T> {
        let value = self.files.as_deref().and_then(value);
        if value.is_none() {
            self.has_unknown.set(true);
        }
        value
    }
}

impl ImportValueResolver for Resolver<'_> {
    /// The index asks again once it knows the other files, and decides what is an error then.
    fn is_final(&self) -> bool {
        self.files.is_some()
    }

    fn checks_only(&self) -> bool {
        true
    }

    fn own_file(&self) -> Option<String> {
        self.files.as_deref().map(|files| files.own_file().to_string())
    }

    fn transform_function(&self, target: &ForeignRef) -> Option<TransformFunction> {
        self.files.as_deref().map(|files| files.transform(target))
    }

    fn resolve(&self, module: &str, name: &str) -> Option<StaticValue> {
        self.ask(|files| files.export(module, name))
    }

    fn resolve_import(&self, module: &str, name: &str) -> Option<StaticValue> {
        self.ask(|files| files.import(module, name))
    }

    fn lacks(&self, module: &str, name: &str) -> bool {
        self.files.as_deref().is_some_and(|files| files.lacks(module, name))
    }

    fn assigned(&self, module: &str) -> Option<StaticValue> {
        let Some(files) = self.files.as_deref() else {
            self.has_unknown.set(true);
            return None;
        };
        files.namespace(module)
    }

    /// Any but those that are something else (see [`Self::assigned`]).
    fn is_module(&self, _: &str) -> bool {
        self.files.is_some()
    }

    fn entity(&self, name: &str, path: &[&str]) -> Option<StaticValue> {
        self.ask(|files| files.entity(name, path))
    }

    fn global(&self, name: &str) -> Option<StaticValue> {
        self.ask(|files| files.global(name))
    }

    fn member(&self, target: &ForeignRef, key: &str) -> Option<StaticValue> {
        self.ask(|files| files.member(target, key))
    }

    fn call(
        &self,
        target: &ForeignRef,
        arguments: &[StaticValue],
        _: &Budget,
    ) -> Option<StaticValue> {
        self.ask(|files| files.call(target, arguments))
    }

    fn declaration_kind(&self, target: &ForeignRef) -> Option<ForeignKind> {
        self.files.as_deref()?.kind(target)
    }

    fn module(&self, module: &str) -> Option<ForeignRef> {
        self.ask(|files| files.module(module))
    }

    fn exports(&self, module: &ForeignRef) -> Option<Vec<(String, Option<StaticValue>)>> {
        self.ask(|files| files.exports(module))
    }
}

impl OtherNames for Resolver<'_> {
    fn is_namespace(&self, name: &str) -> bool {
        self.ask(|files| Some(files.is_namespace(name))).unwrap_or(false)
    }

    fn is_exported(&self, module: &str, name: &str, for_namespace: bool) -> bool {
        self.ask(|files| Some(files.is_exported(module, name, for_namespace))).unwrap_or(false)
    }
}

/// The options that decide which errors there are.
#[derive(Debug, Clone, Copy, Default)]
pub struct ReaderOptions {
    /// The version of `@angular/core`; `None` for the newest.
    pub angular_version: Option<AngularVersion>,
    /// `strictInjectionParameters`
    pub strict_injection_parameters: bool,
    /// `strictStandalone`
    pub strict_standalone: bool,
    /// `compilationMode: 'experimental-local'`
    pub is_local: bool,
}

/// An error in a class.
#[derive(Debug, Clone)]
pub struct ClassError {
    /// The code as `ErrorCode` has it, such as 1010. `None` for one that ngtsc has no code for.
    pub code: Option<u32>,
    /// Whether it is only a warning.
    pub is_warning: bool,
    /// The node.
    pub span: Span,
    /// The message. Those of a chain are on lines of their own.
    pub message: String,
    /// Other nodes that explain it. Why a value is dynamic is not among them: that can take other
    /// files, and is for the one who has them.
    pub related: Vec<(Span, String)>,
    /// The value that it is about, if it is about one.
    pub value: Option<WrongValue>,
}

/// The value that an error is about. What it is and why, and sometimes where, can take other files.
#[derive(Debug, Clone)]
pub struct WrongValue {
    /// The expression that has it.
    pub expression: Span,
    /// The indices and keys that lead to it in the value of the expression.
    pub path: Vec<String>,
    /// Whether the error is where the value comes from, and not at its own node.
    pub is_at_value: bool,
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
    /// Whether ngtsc throws an error in what only a component has. That takes the metadata away,
    /// but the errors in what other files say of its `hostDirectives` and of the parameters of its
    /// constructor come first.
    pub stops_at_component: bool,
    /// Whether ngtsc does not check the template, because of one of the errors.
    pub is_poisoned: bool,
    /// Whether it depends on a value of another file that is not known.
    pub is_pending: bool,
    /// The decorator that makes the class what it is: `Component`, `Directive`, `Pipe` or
    /// `NgModule`, and where it is. None with a `jit`. Without metadata there is an error then, or
    /// the class is pending.
    pub decorator: Option<(&'static str, Span)>,
    /// The fields of a directive or component with metadata.
    pub fields: DirectiveFields,
    /// The errors of `@Service` and `@Injectable`. Each has a handler of its own, which reads the
    /// class whatever its other decorator says.
    pub shared_errors: Vec<ClassError>,
    /// Whether it is a `@Service` whose constructor ngtsc looks at next.
    pub is_service: bool,
    /// Whether ngtsc registers it for its `@Injectable`, and then whether this needs a constructor
    /// that can be injected (`requiresValidCtor`).
    pub injectable: Option<bool>,
    /// Whether its constructor has a parameter without a token, if ngtsc has the class as an
    /// injectable. Only with `strictInjectionParameters`.
    pub has_invalid_constructor: bool,
    /// The declarations that import what the `deferredImports` of a standalone component name, if
    /// the file needs them for something else too: one for each name in the field
    /// (`getNonRemovableDeferredImports`).
    pub kept_deferred_imports: Vec<KeptImport>,
    /// An expression that needs its own value, as in `selector: S` with `const S = S + 'x'`. ngtsc
    /// overflows its stack there: it has neither metadata nor another error.
    pub circular: Option<Span>,
}

/// A declaration that imports what `deferredImports` names, and more.
#[derive(Debug, Clone)]
pub struct KeptImport {
    /// The declaration.
    pub import: Span,
    /// The names in the `imports` of earlier components of the file that are all that needs it
    /// otherwise: it can go if the templates of these components need none of the classes outside
    /// of their `@defer` blocks, but each in one. Empty if there is more.
    pub entries: Vec<Span>,
}

/// The code of a parameter of a constructor without a token.
const PARAM_MISSING_TOKEN: u32 = 2003;

impl ClassAnalysis {
    /// Adds an error. One without a code can stand for a value of another file, and before any
    /// other there can be one that such a value decides. If that value needs itself, there is no
    /// other error.
    fn add(&mut self, error: &OxcDiagnostic, has_unknown: bool) {
        let error = ClassError::new(error);
        self.is_pending |= has_unknown;
        if error.code.is_some() || !has_unknown {
            self.errors.push(error);
        }
    }
}

impl ClassError {
    fn new(error: &OxcDiagnostic) -> Self {
        let code = error.code.number.as_deref().and_then(|code| code.strip_prefix("NG"));
        let code = code.and_then(|code| code.parse().ok());
        let labels = error.labels.iter().map(|label| {
            let start = label.offset();
            let text = label.label().unwrap_or_default().to_owned();
            (Span::new(start, start + label.len()), text)
        });
        let mut labels = labels.collect::<Vec<_>>();
        let value = labels.last().and_then(|(expression, label)| {
            let Subject { path, is_at_value } = Subject::from_label(label)?;
            Some(WrongValue { expression: *expression, path, is_at_value })
        });
        if value.is_some() {
            labels.pop();
        }
        let mut labels = labels.into_iter();
        let (span, _) = labels.next().unwrap_or_default();
        let mut message = chained(&error.message);
        // The chain of an error in a constructor is written as help.
        if code == Some(PARAM_MISSING_TOKEN)
            && let Some(help) = &error.help
        {
            message = format!("{message}\n  {help}");
        }
        let is_warning = error.severity != Severity::Error;
        let is_dynamic = error.message.ends_with(DYNAMIC);
        let related = if is_dynamic { Vec::new() } else { labels.collect() };
        Self { code, is_warning, span, message, related, value }
    }
}

/// Ends the message about a value that is dynamic.
const DYNAMIC: &str = " Value could not be determined statically.";

/// A message with its chain on lines of their own, as TypeScript prints one. The compiler has what
/// the wrong value is in the same line.
fn chained(message: &str) -> String {
    const PRIVATE_MEMBER: &str = "\nUpdate the class field to be either: ";
    let wrong = message.rfind(" Value is of type '");
    let wrong = wrong.or_else(|| message.rfind(" Value is a reference to "));
    let is_end = message.ends_with("'.") || message.ends_with(" to an anonymous declaration.");
    let wrong = wrong.filter(|_| is_end);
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
    options: ReaderOptions,
    consts: StringConsts<'a>,
    import_map: OnceCell<ImportMap<'a>>,
    names: OnceCell<FileNames<'a>>,
    deferred_symbols: OnceCell<Vec<SymbolId>>,
    has_unknown: Rc<Cell<bool>>,
    resolver: Rc<Resolver<'a>>,
}

/// The names of a whole file, which few files need.
struct FileNames<'a> {
    scoping: Scoping,
    classes: Vec<&'a Class<'a>>,
    merged_namespaces: FxHashSet<ScopeId>,
}

impl<'a> FileReader<'a> {
    /// A reader of the classes of `program`, parsed from `source`.
    pub fn new(
        allocator: &'a Allocator,
        program: &'a Program<'a>,
        source: &'a str,
        options: ReaderOptions,
        files: Option<Rc<dyn OtherFiles + 'a>>,
    ) -> Self {
        let has_unknown = Rc::new(Cell::new(false));
        let resolver = Rc::new(Resolver { files, has_unknown: Rc::clone(&has_unknown) });
        let consts = collect_string_consts(allocator, program)
            .with_angular_version(options.angular_version)
            .with_local_compilation(options.is_local)
            .with_resolver(Rc::clone(&resolver) as _);
        Self {
            allocator,
            program,
            source,
            options,
            consts,
            import_map: OnceCell::new(),
            names: OnceCell::new(),
            deferred_symbols: OnceCell::new(),
            has_unknown,
            resolver,
        }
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
        options: ReaderOptions,
        files: Option<Rc<dyn OtherFiles + 'a>>,
        classes: &[&'a Class<'a>],
    ) -> Vec<ClassAnalysis> {
        let scoping = SemanticBuilder::new().build(program).semantic.into_scoping();
        let scopes = classes.iter().map(|class| {
            let scope = class.scope_id.get().and_then(|scope| scoping.scope_parent_id(scope));
            (class.span, scope.unwrap_or_else(|| scoping.root_scope_id()))
        });
        let scopes = FileScope::nested(program, &scopes.collect::<Vec<_>>(), &scoping);
        let reader = FileReader::new(allocator, program, source, options, files);
        let classes = classes.iter().zip(scopes);
        classes
            .map(|(class, scope)| reader.analyze_in(class, &reader.consts.nested(scope)))
            .collect()
    }

    fn analyze_in(&self, class: &'a Class<'a>, consts: &StringConsts<'a>) -> ClassAnalysis {
        consts.take_circular();
        let mut analysis = self.analyze_decorators(class, consts);
        analysis.has_invalid_constructor = self.checks_injection(class, consts)
            && has_invalid_ctor(class, self.import_map(), consts, self.scope());
        analysis.circular = consts.take_circular().first().copied();
        analysis
    }

    fn analyze_decorators(&self, class: &'a Class<'a>, consts: &StringConsts<'a>) -> ClassAnalysis {
        self.has_unknown.set(false);
        let mut analysis = ClassAnalysis::default();
        if let Some(error) = undecorated_class_error(class, consts) {
            analysis.add(&error, false);
            return analysis;
        }
        match primary_decorator(class, consts) {
            Ok(Some((name, decorator))) => {
                analysis = self.analyze_primary(class, name, decorator, consts);
            }
            Ok(None) => {}
            Err(error) => {
                analysis.add(&error, false);
                return analysis;
            }
        }
        if !class.decorators.is_empty() {
            self.analyze_shared(class, consts, &mut analysis);
        }
        analysis
    }

    /// What the handlers of `@Service` and `@Injectable` find.
    fn analyze_shared(
        &self,
        class: &'a Class<'a>,
        consts: &StringConsts<'a>,
        analysis: &mut ClassAnalysis,
    ) {
        let version = self.options.angular_version;
        if version.is_none_or(|version| version.supports_service_decorator())
            && let Some(decorator) = find_service_decorator(class, consts)
        {
            let error = service_argument_error(decorator).map(OxcDiagnostic::from);
            analysis.is_service = error.is_none();
            let error = error.or_else(|| service_collision_error(class, consts));
            analysis.shared_errors.extend(error.as_ref().map(ClassError::new));
        }
        let decorator = find_angular_class_decorator(&class.decorators, "Injectable", consts);
        if let Some(decorator) = decorator {
            let error = injectable_argument_error(decorator).map(OxcDiagnostic::from);
            let error = error
                .or_else(|| param_decorator_errors(class, consts).into_iter().next())
                .or_else(|| {
                    if !self.checks_injection(class, consts) {
                        return None;
                    }
                    let imports = self.import_map();
                    injectable_param_token_error(class, imports, consts, self.scope())
                });
            match error {
                Some(error) => analysis.shared_errors.push(ClassError::new(&error)),
                None => analysis.injectable = injectable_requires_valid_ctor(decorator),
            }
        }
    }

    /// Whether `strictInjectionParameters` has something to check in a class. The names of a file
    /// are only needed for that, and most constructors have parameters with an imported type.
    fn checks_injection(&self, class: &'a Class<'a>, consts: &StringConsts<'a>) -> bool {
        if !self.options.strict_injection_parameters {
            return false;
        }
        let Some(constructor) = find_constructor(class) else { return false };
        let is_nested = consts.scope().is_nested();
        ctor_params(&constructor.value.params).any(|parameter| {
            let Some(annotation) = parameter.type_annotation else { return true };
            let TSType::TSTypeReference(reference) = &annotation.type_annotation else {
                return true;
            };
            let Some(path) = entity_path(&reference.type_name) else { return true };
            let import = path.first().and_then(|name| self.import_map().get(name));
            let has_value = |import: &ImportInfo<'_>| {
                !import.is_type_only && (import.is_named_import || path.len() > 1)
            };
            is_nested || !import.is_some_and(has_value)
        })
    }

    fn import_map(&self) -> &ImportMap<'a> {
        self.import_map.get_or_init(|| build_import_map(self.allocator, &self.program.body, None))
    }

    /// The names of the file.
    fn scope(&self) -> StrictScope<'_, 'a> {
        let names = self.names.get_or_init(|| {
            let scoping = SemanticBuilder::new().build(self.program).semantic.into_scoping();
            let classes = declared_classes(self.program).into_iter().map(|site| site.class);
            FileNames {
                classes: classes.collect(),
                merged_namespaces: merged_namespace_scopes(self.program, &scoping),
                scoping,
            }
        });
        StrictScope {
            scoping: &names.scoping,
            classes: &names.classes,
            merged_namespaces: &names.merged_namespaces,
        }
    }

    /// What the handler of `@Component`, `@Directive`, `@Pipe` or `@NgModule` finds.
    fn analyze_primary(
        &self,
        class: &'a Class<'a>,
        name: &'static str,
        decorator: &'a Decorator<'a>,
        consts: &StringConsts<'a>,
    ) -> ClassAnalysis {
        let mut analysis = ClassAnalysis::default();
        let config = class_decorator_config(decorator);
        if name != "Pipe" && config.is_some_and(|config| config_property(config, "jit").is_some()) {
            return analysis;
        }
        analysis.decorator = Some((name, decorator.span));
        let mut module_errors = Vec::new();
        let fatal = match name {
            "Component" | "Directive" => directive_argument_error(decorator),
            "Pipe" => pipe_error(decorator, consts),
            // The index checks the lists of an NgModule.
            _ => match ng_module_config(decorator) {
                Ok(None) => None,
                Ok(Some(config)) => match ng_module_field_errors(config, consts) {
                    Ok(errors) => {
                        module_errors = errors;
                        None
                    }
                    Err(error) => {
                        // It looks at the lists first, and those of other files can be wrong.
                        analysis.has_metadata = true;
                        Some(error)
                    }
                },
                Err(error) => Some(error),
            },
        };
        if let Some(error) = fatal {
            analysis.add(&error.into(), self.has_unknown.get());
            return analysis;
        }
        let error = self.directive_errors(class, consts);
        if let Some(error) = error {
            let is_listed = is_in(config, "hostDirectives", &error);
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
        if self.options.strict_standalone
            && let Some(error) = strict_standalone_error(name, decorator, consts)
        {
            analysis.add(&error, false);
            // The error was fatal at first.
            if self.options.angular_version.is_some_and(|it| !it.keeps_strict_standalone_metadata())
            {
                analysis.has_metadata = false;
                return analysis;
            }
        }
        if name == "Pipe" {
            return analysis;
        }
        analysis.fields = self.directive_fields(class, config, consts);
        if name == "Component" {
            self.has_unknown.set(false);
            analysis.kept_deferred_imports = self.kept_deferred_imports(class, config, consts);
            analysis.is_pending |= self.has_unknown.replace(false);
            let found = component_errors(class, consts, self.options.angular_version);
            analysis.stops_at_component = found.is_fatal;
            let errors = found.errors.iter().filter(|error| error.severity == Severity::Error);
            for error in errors {
                let before = analysis.errors.len();
                analysis.add(error, self.has_unknown.get());
                // The selector of a shadow DOM component poisons nothing.
                analysis.is_poisoned |= found.stops && analysis.errors.len() > before;
            }
        }
        analysis
    }

    /// The declarations that import what the `deferredImports` of a component name, but that code
    /// outside of such a field needs too.
    fn kept_deferred_imports(
        &self,
        class: &'a Class<'a>,
        config: Option<&'a ObjectExpression<'a>>,
        consts: &StringConsts<'a>,
    ) -> Vec<KeptImport> {
        // Few files need their symbols.
        if config.and_then(|config| config_property(config, "deferredImports")).is_none() {
            return Vec::new();
        }
        let version = self.options.angular_version;
        // The names in question are imported: what is around another class only decides whether it
        // is standalone.
        let consts_of = |of: &Class<'a>| if of.span == class.span { consts } else { &self.consts };
        let symbols = DeferredSymbols {
            program: self.program,
            scoping: self.scope().scoping,
            consts_of: &consts_of,
            version,
            implicit_standalone: version.is_none_or(|it| it.supports_implicit_standalone()),
            others: &*self.resolver,
        };
        let classes = || declared_classes(self.program).into_iter().map(|site| site.class);
        let all = std::iter::once_with(classes).flatten();
        let kept = symbols.kept_imports(class, all, &self.deferred_symbols).into_iter();
        kept.map(|import| {
            // Components are resolved in the order in which they are in the file.
            let entries = import.uses.iter().flatten().map(|used| {
                let earlier = classes().filter(|it| it.span.start < class.span.start);
                let entries = earlier.flat_map(|class| symbols.entries_of(class, used.symbol));
                let entries: Vec<_> = entries.map(|name| name.span).collect();
                (entries.len() == used.count).then_some(entries)
            });
            let entries: Option<Vec<_>> = entries.collect();
            KeptImport { import: import.span, entries: entries.unwrap_or_default().concat() }
        })
        .collect()
    }

    /// The first error in what a directive and a component have (`extractDirectiveMetadata`).
    fn directive_errors(
        &self,
        class: &'a Class<'a>,
        consts: &StringConsts<'a>,
    ) -> Option<OxcDiagnostic> {
        let version = self.options.angular_version;
        decorator_io_errors(self.allocator, class, Some(self.source), consts, version)
            .into_iter()
            .chain(param_decorator_errors(class, consts))
            .next()
            .or_else(|| param_token_error(class, self.import_map(), consts))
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

/// Whether an error is in a field of a decorator.
fn is_in(config: Option<&ObjectExpression<'_>>, field: &str, error: &OxcDiagnostic) -> bool {
    let Some(at) = error.labels.first().map(LabeledSpan::offset) else { return false };
    let value = config.and_then(|config| config_property(config, field));
    value.is_some_and(|value| (value.span().start..value.span().end).contains(&at))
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

/// Whether a library of TypeScript declares a value of this name for every target.
pub fn is_library_global(name: &str) -> bool {
    is_es_global(name)
}

/// A string literal as TypeScript prints one that it made.
pub fn string_literal(literal: &StringLiteral<'_>) -> String {
    crate::directive::quote_string_literal(literal)
}

/// Where the next token starts, behind the whitespace and the comments from `position` on.
pub fn skip_trivia(source: &str, position: usize) -> usize {
    crate::directive::skip_trivia(source, position)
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
        let reader = FileReader::new(&allocator, program, source, ReaderOptions::default(), None);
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
