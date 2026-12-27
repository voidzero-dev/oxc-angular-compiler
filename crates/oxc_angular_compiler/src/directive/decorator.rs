//! Angular `@Directive` decorator parser.
//!
//! This module provides utilities for finding and extracting metadata from
//! `@Directive({...})` decorators on TypeScript class declarations.

use oxc_allocator::{Allocator, Box, Vec};
use oxc_ast::ast::{
    Argument, ArrayExpressionElement, BindingPattern, CallExpression, ChainElement, Class,
    ClassElement, Declaration, Decorator, Expression, MemberExpression, MethodDefinition,
    MethodDefinitionKind, ObjectExpression, ObjectProperty, ObjectPropertyKind, Program,
    PropertyKey, Statement, TSLiteral, TSType, TemplateLiteral, VariableDeclarationKind,
};
use oxc_diagnostics::{LabeledSpan, OxcDiagnostic, Severity};
use oxc_span::{GetSpan, Span};
use oxc_str::Ident;
use rustc_hash::FxHashMap as HashMap;

use super::dts_type::skip_trivia;
use super::evaluator::{
    Evaluator, FileScope, NamedBy, Prop, RefKind, Unread, Value, evaluate_boolean, transform_error,
};
use super::metadata::{
    ControlCreate, NameInFile, R3DirectiveMetadata, R3DirectiveMetadataBuilder,
    R3HostDirectiveMetadata, R3HostMetadata, R3InputMetadata, assign_all,
};
use super::property_decorators::{try_unwrap_forward_ref, unwrap_expression};
use crate::ast::expression::AngularExpression;
use crate::component::AngularVersion;
use crate::diagnostics::{ErrorCode, FatalError, PARSER_ERROR, ng_error, with_parser_position};
use crate::factory::extract_constructor_deps;
use crate::ng_module::module_with_providers::evaluated;
use crate::output::ast::{ExternalExpr, ExternalReference, OutputAstBuilder, OutputExpression};
use crate::output::oxc_converter::{convert_oxc_expression, make_raw_source};
use crate::output::source_map::host_bindings_span;
use crate::parser::TemplateSyntax;
use crate::parser::expression::{BindingParser, SimpleExpressionChecker, is_keyword};
use crate::pipeline::selector::CssSelector;
use crate::r3::CORE;
use crate::util::LineIndex;
use crate::util::chars::js_trim;
use crate::util::legacy_animation::{
    legacy_animation_event_errors, split_legacy_animation_event_name,
};
use crate::util::lone_surrogate::has_lone_surrogate;

/// Find the @Directive decorator in a list of decorators. With the file's
/// `consts`, only Angular's (imported from `@angular/core`, see
/// [`super::find_angular_class_decorator`]); without them (the public
/// [`find_directive_decorator_span`]), any named `Directive`.
pub(crate) fn find_directive_decorator<'a>(
    decorators: &'a [Decorator<'a>],
    consts: Option<&StringConsts<'_>>,
) -> Option<&'a Decorator<'a>> {
    if let Some(consts) = consts {
        return super::find_angular_class_decorator(decorators, "Directive", consts);
    }
    decorators.iter().find(|d| match &d.expression {
        Expression::CallExpression(call) => is_directive_call(&call.callee),
        Expression::Identifier(id) => id.name == "Directive",
        _ => false,
    })
}

/// Find the span of the @Directive decorator on a class.
///
/// Returns the span of the decorator, which can be used to remove the decorator
/// from the source code during compilation.
///
/// This is necessary because Angular's JIT runtime will process any remaining
/// decorators and create conflicting property definitions (like `ɵfac` getters)
/// that interfere with the AOT-compiled assignments.
///
/// Without the file's imports, this matches any decorator named `Directive`;
/// the compiler only takes one imported from `@angular/core`.
pub fn find_directive_decorator_span(class: &Class<'_>) -> Option<Span> {
    find_directive_decorator(&class.decorators, None).map(|d| d.span)
}

/// Check if a callee expression is a call to 'Directive'.
fn is_directive_call(callee: &Expression<'_>) -> bool {
    match callee {
        Expression::Identifier(id) => id.name == "Directive",
        // Handle namespaced imports like ng.Directive or core.Directive
        Expression::StaticMemberExpression(member) => {
            matches!(&member.property.name.as_str(), &"Directive")
        }
        _ => false,
    }
}

/// Extract directive metadata from a class with decorators.
///
/// Searches for a `@Directive({...})` decorator and parses its properties.
/// Returns `None` if no `@Directive` decorator is found.
///
/// The `implicit_standalone` parameter determines the default value for `standalone`
/// when not explicitly set in the decorator. This should be:
/// - `true` for Angular v19+
/// - `false` for Angular v18 and earlier
/// - `true` when the Angular version is unknown (assume latest)
///
/// # Example
///
/// ```typescript
/// @Directive({
///   selector: '[appHighlight]',
///   standalone: true,
///   host: {
///     '[class.active]': 'isActive'
///   }
/// })
/// export class HighlightDirective {}
/// ```
pub fn extract_directive_metadata<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    implicit_standalone: bool,
    source_text: Option<&'a str>,
    consts: &StringConsts<'a>,
) -> Option<R3DirectiveMetadata<'a>> {
    // Get the class name
    let class_id = class.id.as_ref()?;
    let class_name: Ident<'a> = class_id.name.clone().into();

    // Find Angular's @Directive decorator
    let directive_decorator = find_directive_decorator(&class.decorators, Some(consts))?;

    // Create builder with defaults
    let mut builder = R3DirectiveMetadataBuilder::new(allocator)
        .name(class_name.clone())
        .r#type(OutputAstBuilder::variable(allocator, class_name))
        .type_span(host_bindings_span(class_id.span))
        .is_standalone(implicit_standalone);

    // The config object - may be absent for `@Directive()` and `@Directive`
    let config_obj = class_decorator_config(directive_decorator);

    // Track host metadata from the decorator
    let mut host_from_decorator: Option<R3HostMetadata<'a>> = None;
    let io = config_obj.map(|obj| parse_decorator_io(allocator, obj, class, source_text, consts));

    // Parse each property in the config object (if present)
    if let Some(config_obj) = config_obj {
        for (name, prop) in config_options(config_obj) {
            match name {
                "selector" => {
                    if let Some(selector) = evaluate_string_value(allocator, &prop.value, consts) {
                        builder = builder.selector(selector);
                    }
                }
                "standalone" => {
                    if let Ok(value) = evaluate_boolean(&prop.value, consts) {
                        builder = builder.is_standalone(value);
                    }
                }
                "signals" => {
                    if let Ok(value) = evaluate_boolean(&prop.value, consts) {
                        builder = builder.is_signal(value);
                    }
                }
                "exportAs" => {
                    if let Some(export_as) = evaluate_string_value(allocator, &prop.value, consts) {
                        // `foo, bar`; an empty part is a name too.
                        for part in export_as.as_str().split(',') {
                            builder = builder
                                .add_export_as(Ident::from(allocator.alloc_str(js_trim(part))));
                        }
                    }
                }
                "providers" => {
                    if let Some(providers) =
                        convert_oxc_expression(allocator, &prop.value, source_text)
                    {
                        builder = builder.providers(providers);
                    }
                }
                "host" => {
                    host_from_decorator =
                        extract_host_metadata(allocator, &prop.value, source_text, consts);
                }
                "hostDirectives" => {
                    for entry in evaluate_host_directives(allocator, &prop.value, consts) {
                        // The transform replaces the module, or the import that
                        // is read, by its own namespace alias.
                        let class = match (entry.module, entry.namespace) {
                            (Some(module), _) => OutputExpression::External(Box::new_in(
                                ExternalExpr {
                                    value: ExternalReference {
                                        module_name: Some(module),
                                        name: Some(entry.name),
                                    },
                                    source_span: None,
                                },
                                &allocator,
                            )),
                            (None, Some(namespace)) => OutputAstBuilder::export_read(
                                allocator,
                                OutputAstBuilder::variable(allocator, namespace),
                                entry.name,
                            ),
                            (None, None) => OutputAstBuilder::variable(allocator, entry.name),
                        };
                        let directive = entry.members.iter().fold(class, |object, member| {
                            OutputAstBuilder::export_read(allocator, object, *member)
                        });
                        builder = builder.add_host_directive(R3HostDirectiveMetadata {
                            directive,
                            name_in_file: entry.name_in_file,
                            is_forward_reference: entry.is_forward_reference,
                            has_mapping_keys: entry.has_mapping_keys(),
                            inputs: entry.inputs.unwrap_or_else(|| Vec::new_in(&allocator)),
                            outputs: entry.outputs.unwrap_or_else(|| Vec::new_in(&allocator)),
                        });
                    }
                }
                _ => {
                    // Unknown property - ignore
                }
            }
        }
    }

    // Extract @Input/@Output/@HostBinding/@HostListener from class members.
    // The members merge into the `host:` bindings (ngtsc's
    // `extractHostBindings`), so those go in first.
    if let Some(decorator_host) = host_from_decorator {
        builder = builder.host(decorator_host);
    }
    builder = builder.extract_from_class_in(allocator, class, source_text, Some(consts));

    // Detect if ngOnChanges lifecycle hook is implemented
    // Similar to Angular's: const usesOnChanges = members.some(member => ...)
    // See: packages/compiler-cli/src/ngtsc/annotations/directive/src/shared.ts:315-319
    builder = builder
        .uses_on_changes(reflected_method(class, "ngOnChanges").is_some())
        .control_create(extract_control_create(class));

    // Detect if the directive extends another class
    // Similar to Angular's: const usesInheritance = reflector.hasBaseClass(clazz);
    // See: packages/compiler-cli/src/ngtsc/annotations/directive/src/shared.ts:393
    let has_superclass = class.heritage.is_some();
    builder = builder.uses_inheritance(has_superclass);

    // Extract constructor dependencies for factory generation
    // This enables proper DI for directive constructors
    // See: packages/compiler-cli/src/ngtsc/annotations/common/src/di.ts
    let constructor_deps = extract_constructor_deps(allocator, class, source_text, Some(consts));
    if let Some(deps) = constructor_deps {
        builder = builder.deps(deps);
    }

    let mut metadata = builder.build()?;

    // `queries:` from the decorator come after the member queries, as in ngtsc.
    if let Some(config) = config_obj {
        let queries = super::parse_decorator_queries(
            allocator,
            config,
            class,
            source_text,
            consts,
            "Directive",
        );
        metadata.view_queries.extend(queries.view);
        metadata.queries.extend(queries.content);
    }

    if let Some(io) = io {
        let fields = std::mem::replace(&mut metadata.inputs, Vec::new_in(&allocator));
        metadata.inputs = merge_by_class_property(io.inputs, fields, |i| i.class_property_name);
        let fields = std::mem::replace(&mut metadata.outputs, Vec::new_in(&allocator));
        metadata.outputs = merge_by_class_property(io.outputs, fields, |o| o.0);
    }

    Some(metadata)
}

/// The first method `name() {}` ngtsc's reflection lists for `class`: not a
/// static one, an accessor or one with a computed key (`['ngOnChanges']() {}`).
pub fn reflected_method<'c, 'a>(
    class: &'c Class<'a>,
    name: &str,
) -> Option<&'c MethodDefinition<'a>> {
    class.body.body.iter().find_map(|element| match element {
        ClassElement::MethodDefinition(method)
            if !method.r#static
                && method.kind == MethodDefinitionKind::Method
                && !method.key.is_computed()
                && method.key.static_name().is_some_and(|key| key == name) =>
        {
            Some(&**method)
        }
        _ => None,
    })
}

/// ngtsc's `extractControlDirectiveDefinition`: a class with a `ɵngControlCreate`
/// method is a control directive, which may name a pass-through input in the
/// type of the first parameter (`host: ControlDirectiveHost<'formField'>`).
pub fn extract_control_create<'a>(class: &Class<'a>) -> Option<ControlCreate<'a>> {
    let method = reflected_method(class, "ɵngControlCreate")?;
    let pass_through_input = || {
        let param = method.value.params.items.first()?;
        let TSType::TSTypeReference(ty) = &param.type_annotation.as_ref()?.type_annotation else {
            return None;
        };
        match ty.type_arguments.as_ref()?.params.as_slice() {
            [TSType::TSLiteralType(literal)] => match &literal.literal {
                TSLiteral::StringLiteral(name) => name.value.as_str().map(Ident::from),
                _ => None,
            },
            _ => None,
        }
    };
    Some(ControlCreate { pass_through_input: pass_through_input() })
}

/// File-scope map of `const NAME = "value"` declarations.
///
/// Used to resolve identifier references inside decorator metadata — primarily
/// `host: { [ATTR_NAME]: '' }` or `host: { type: VALUE }` patterns — to match
/// the official Angular compiler's compile-time constant folding.
///
/// Only literal string values (string literals and single-quasi template literals)
/// are folded; computed initializers and cross-file imports are out of scope.
/// It also carries the file's top-level declarations, for evaluating
/// `inputs:`, `outputs:` and `queries:` the way ngtsc's partial evaluator does.
#[derive(Default)]
pub struct StringConsts<'a> {
    strings: std::rc::Rc<HashMap<&'a str, Ident<'a>>>,
    program: Option<&'a Program<'a>>,
    /// The file's path, for the messages of the expression parser.
    path: &'a str,
    /// The lines of the file, for the messages of the expression parser.
    lines: std::rc::Rc<std::cell::OnceCell<LineIndex<'a>>>,
    /// Built on first use: most files have no decorator metadata to evaluate.
    scope: std::cell::OnceCell<FileScope<'a>>,
    /// The file's type and value declarations, built on first use and shared
    /// by every class of the file (see [`Self::local_decls`]).
    file_decls:
        std::rc::Rc<std::cell::OnceCell<std::rc::Rc<crate::class_metadata::LocalDecls<'a>>>>,
    /// The same for nested classes, with what is declared around them.
    local_decls: std::cell::OnceCell<crate::class_metadata::LocalDecls<'a>>,
    /// Reads the value an imported binding has in its exporting file, like
    /// ngtsc's program-wide checker (`None`: imports stay opaque references).
    /// `Rc`-shared so it can borrow the analyzer that produced it.
    #[cfg(feature = "cross_file_elision")]
    resolver: Option<std::rc::Rc<dyn super::evaluator::ImportValueResolver + 'a>>,
    /// The constructor parameter types, as written (`k.KeyCodes` is
    /// `["k", "KeyCodes"]`), whose import the cross-file analysis followed
    /// to a `const enum` (see [`Self::is_imported_const_enum`]).
    imported_const_enums: std::rc::Rc<rustc_hash::FxHashSet<std::vec::Vec<Ident<'a>>>>,
    /// The constructor parameter types, as written, whose import the
    /// cross-file analysis followed to an interface or type alias (see
    /// [`Self::is_imported_no_value`]).
    imported_no_values: std::rc::Rc<rustc_hash::FxHashSet<std::vec::Vec<Ident<'a>>>>,
    /// The constructor parameter types, as written, that are written through
    /// the file's own import (see [`Self::reuses_import`]).
    reused_imports: std::rc::Rc<rustc_hash::FxHashSet<std::vec::Vec<Ident<'a>>>>,
    /// The names of [`Self::reused_imports`] that mean something else in a
    /// class, by the class's start.
    hidden_imports: std::rc::Rc<rustc_hash::FxHashSet<(u32, Ident<'a>)>>,
    /// Whether the project's lib gives the global `Iterator` a value (see
    /// [`Self::iterator_has_value`]).
    iterator_has_value: bool,
    /// Whether the project's lib was read (see
    /// [`Self::iterator_value_known`]).
    iterator_value_known: bool,
    /// The Angular version compiled for (`None`: the latest).
    pub(crate) angular_version: Option<AngularVersion>,
    /// Whether the `.d.ts` of the classes is written, not only their JavaScript.
    writes_dts: bool,
    /// Whether it is ngtsc's local compilation mode (see [`Self::is_local`]).
    is_local: bool,
    /// `host:` expressions already run through [`parse_host_metadata`],
    /// keyed by the expression's address and the decorator's name: the
    /// diagnostic pass (`decorator_io_errors`) and the metadata extraction
    /// both evaluate it, and evaluation is deterministic.
    host_values: std::cell::RefCell<
        HashMap<(usize, String), Result<std::vec::Vec<(Ident<'a>, HostValue<'a>)>, FatalError>>,
    >,
    /// The classes of the file whose decorators have an error (see
    /// [`FailedClasses`]).
    failed_classes: std::rc::Rc<FailedClasses>,
    /// See [`Self::take_circular`].
    circular: std::rc::Rc<std::cell::RefCell<std::vec::Vec<Span>>>,
    /// See [`Self::is_left_out`].
    left_out: std::rc::Rc<std::cell::RefCell<std::vec::Vec<Span>>>,
    /// See [`Self::take_unread`].
    unread: std::rc::Rc<std::cell::RefCell<std::vec::Vec<FatalError>>>,
}

/// The classes of a file whose decorators ngtsc can't analyze, by their spans.
/// It has no metadata for them, and what uses one sees a class without that
/// decorator.
#[derive(Debug, Default)]
pub(crate) struct FailedClasses {
    /// Those whose `@Component`, `@Directive`, `@Pipe` or `@NgModule` failed.
    pub primary: rustc_hash::FxHashSet<Span>,
    /// Those whose `@Injectable` failed, which has a handler of its own.
    pub injectable: rustc_hash::FxHashSet<Span>,
}

impl FailedClasses {
    pub fn is_empty(&self) -> bool {
        self.primary.is_empty() && self.injectable.is_empty()
    }
}

impl<'a> StringConsts<'a> {
    /// The folded string value of a same-file `const`.
    pub fn get(&self, name: &str) -> Option<&Ident<'a>> {
        self.strings.get(name)
    }

    /// The string `name` stands for where the class these consts are for is
    /// declared: the value of a variable around it, or of the file's `const`.
    fn string_of(&self, allocator: &'a Allocator, name: &'a str) -> Option<Ident<'a>> {
        if let Some(scope) = self.scope.get() {
            if scope.is_home_variable(name) {
                return match Evaluator::new(self).evaluate_name(name) {
                    Value::String(value) => Some(Ident::from(allocator.alloc_str(&value))),
                    _ => None,
                };
            }
            if scope.hidden().contains(name) {
                return None;
            }
        }
        self.get(name).copied()
    }

    /// The import value resolver attached to these consts, if any.
    #[cfg(feature = "cross_file_elision")]
    pub(crate) fn resolver(&self) -> Option<&(dyn super::evaluator::ImportValueResolver + 'a)> {
        self.resolver.as_deref()
    }

    /// Whether the values of other files are read.
    pub(crate) fn reads_imports(&self) -> bool {
        #[cfg(feature = "cross_file_elision")]
        return self.resolver.as_deref().is_some_and(|resolver| resolver.is_final());
        #[cfg(not(feature = "cross_file_elision"))]
        false
    }

    /// Whether the classes are checked for the index of a project, and not compiled (see
    /// [`ImportValueResolver::checks_only`](super::evaluator::ImportValueResolver::checks_only)).
    pub(crate) fn checks_only(&self) -> bool {
        #[cfg(feature = "cross_file_elision")]
        return self.resolver.as_deref().is_some_and(|resolver| resolver.checks_only());
        #[cfg(not(feature = "cross_file_elision"))]
        false
    }

    /// Whether the index of a project has read the other files. What has no value then has none for
    /// ngtsc either.
    pub(crate) fn knows_all(&self) -> bool {
        self.checks_only() && self.reads_imports()
    }

    /// Attach an import value resolver (see [`Self::resolver`]).
    #[cfg(feature = "cross_file_elision")]
    pub(crate) fn with_resolver(
        mut self,
        resolver: std::rc::Rc<dyn super::evaluator::ImportValueResolver + 'a>,
    ) -> Self {
        self.resolver = Some(resolver);
        self
    }

    /// `program`'s declarations without its folded strings: enough to tell
    /// where a name is imported from (see
    /// [`super::angular_param_decorator`]).
    pub(crate) fn declarations_of(program: &'a Program<'a>) -> Self {
        Self {
            strings: std::rc::Rc::default(),
            program: Some(program),
            path: "",
            lines: std::rc::Rc::default(),
            scope: std::cell::OnceCell::new(),
            file_decls: std::rc::Rc::default(),
            local_decls: std::cell::OnceCell::new(),
            #[cfg(feature = "cross_file_elision")]
            resolver: None,
            imported_const_enums: std::rc::Rc::default(),
            imported_no_values: std::rc::Rc::default(),
            reused_imports: std::rc::Rc::default(),
            hidden_imports: std::rc::Rc::default(),
            iterator_has_value: false,
            iterator_value_known: false,
            angular_version: None,
            writes_dts: true,
            is_local: false,
            host_values: std::cell::RefCell::new(HashMap::default()),
            failed_classes: std::rc::Rc::default(),
            circular: std::rc::Rc::default(),
            left_out: std::rc::Rc::default(),
            unread: std::rc::Rc::default(),
        }
    }

    /// Where the expressions of the file are that were evaluated and whose value needs itself (see
    /// [`Evaluator::is_circular`]).
    pub(crate) fn take_circular(&self) -> std::vec::Vec<Span> {
        self.circular.take()
    }

    #[cold]
    pub(super) fn found_circular(&self, span: Span) {
        let mut circular = self.circular.borrow_mut();
        if !circular.contains(&span) {
            circular.push(span);
        }
    }

    /// Whether `value` is what a `.json` file has (`import data from './data.json'`, or `data.x`
    /// with `import * as data`). ngtsc evaluates none of it, and has no string, boolean or array
    /// for what a project declares such files to be.
    pub(super) fn is_json(&self, value: &Value<'_>) -> bool {
        let Value::Reference { kind: RefKind::Import { local, namespace, .. }, .. } = value else {
            return false;
        };
        self.reads_imports()
            && local.or(*namespace).and_then(|name| self.scope().import(name)).is_some_and(
                |import| {
                    import.module.ends_with(".json")
                        && import.imported.is_none_or(|name| name == "default")
                },
            )
    }

    /// Whether a class is compiled without any value (see [`Self::is_left_out`]).
    #[cfg(feature = "cross_file_elision")]
    pub(crate) fn has_left_out(&self) -> bool {
        !self.left_out.borrow().is_empty()
    }

    /// Whether the value at `span`, one that has it or one in it isn't known here: the class is
    /// compiled as if that was not there, with a warning (see [`value_error`]).
    pub(crate) fn is_left_out(&self, span: Span) -> bool {
        self.left_out
            .borrow()
            .iter()
            .any(|value| value.contains_inclusive(span) || span.contains_inclusive(*value))
    }

    /// Makes the errors at a value that isn't known (see [`Self::is_left_out`]), or in it, a
    /// warning: ngtsc has a value.
    pub(crate) fn soften_left_out_errors(&self, diagnostics: &mut [OxcDiagnostic]) {
        let left_out = self.left_out.borrow();
        if left_out.is_empty() {
            return;
        }
        for error in diagnostics.iter_mut().filter(|error| error.severity == Severity::Error) {
            let place = error.labels.first().map(LabeledSpan::span);
            if place.is_some_and(|place| left_out.iter().any(|v| v.contains_inclusive(place)))
                && !error.code.number.as_deref().is_some_and(is_about_known_values)
            {
                soften_error(error);
            }
        }
    }

    #[cold]
    fn leave_out(&self, span: Span) {
        let mut left_out = self.left_out.borrow_mut();
        if !left_out.contains(&span) {
            left_out.push(span);
        }
    }

    /// The warnings about the fields that the classes are compiled without, because their values
    /// aren't known here (see [`value_error`]).
    pub(crate) fn take_unread(&self) -> std::vec::Vec<FatalError> {
        self.unread.take()
    }

    /// These consts for the classes whose names resolve from `scope`, which is
    /// in functions, blocks or namespaces of the file.
    pub(crate) fn nested(&self, scope: FileScope<'a>) -> Self {
        Self {
            strings: std::rc::Rc::clone(&self.strings),
            program: self.program,
            path: self.path,
            lines: std::rc::Rc::clone(&self.lines),
            scope: scope.into(),
            file_decls: std::rc::Rc::clone(&self.file_decls),
            local_decls: std::cell::OnceCell::new(),
            #[cfg(feature = "cross_file_elision")]
            resolver: self.resolver.clone(),
            imported_const_enums: std::rc::Rc::clone(&self.imported_const_enums),
            imported_no_values: std::rc::Rc::clone(&self.imported_no_values),
            reused_imports: std::rc::Rc::clone(&self.reused_imports),
            hidden_imports: std::rc::Rc::clone(&self.hidden_imports),
            iterator_has_value: self.iterator_has_value,
            iterator_value_known: self.iterator_value_known,
            angular_version: self.angular_version,
            writes_dts: self.writes_dts,
            is_local: self.is_local,
            host_values: std::cell::RefCell::default(),
            failed_classes: std::rc::Rc::clone(&self.failed_classes),
            circular: std::rc::Rc::clone(&self.circular),
            left_out: std::rc::Rc::clone(&self.left_out),
            unread: std::rc::Rc::clone(&self.unread),
        }
    }

    fn lines(&self) -> &LineIndex<'a> {
        let source = || self.program.map_or("", |program| program.source_text);
        self.lines.get_or_init(|| LineIndex::of_file(source()))
    }

    /// The file's top-level declarations, for the partial evaluator.
    pub(crate) fn scope(&self) -> &FileScope<'a> {
        self.scope.get_or_init(|| self.program.map(FileScope::collect).unwrap_or_default())
    }

    /// The interfaces, type aliases and values the file declares, to tell a
    /// type-only name from a value (`None` without the program).
    pub(crate) fn local_decls(&self) -> Option<&crate::class_metadata::LocalDecls<'a>> {
        let program = self.program?;
        let file = self.file_decls.get_or_init(|| {
            std::rc::Rc::new(crate::class_metadata::LocalDecls::collect(&program.body))
        });
        Some(match self.scope.get().filter(|scope| scope.is_nested()) {
            Some(scope) => {
                self.local_decls.get_or_init(|| scope.home_decls(std::rc::Rc::clone(file)))
            }
            None => file,
        })
    }

    /// Record the imported `const enum` types (see
    /// [`Self::is_imported_const_enum`]).
    #[cfg(feature = "cross_file_elision")]
    pub(crate) fn with_imported_const_enums(
        mut self,
        paths: rustc_hash::FxHashSet<std::vec::Vec<Ident<'a>>>,
    ) -> Self {
        self.imported_const_enums = paths.into();
        self
    }

    /// Record the classes whose decorators have an error.
    pub(crate) fn with_failed_classes(mut self, classes: std::rc::Rc<FailedClasses>) -> Self {
        self.failed_classes = classes;
        self
    }

    pub(crate) fn failed_classes(&self) -> &FailedClasses {
        &self.failed_classes
    }

    /// Whether the type name `path`, which starts at an import, ends at a
    /// `const enum` in the file the import reads (only with
    /// `resolve_imported_values`).
    pub(crate) fn is_imported_const_enum(&self, path: &[Ident<'_>]) -> bool {
        contains_path(&self.imported_const_enums, path)
    }

    /// Record the imported types with no value (see
    /// [`Self::is_imported_no_value`]).
    #[cfg(feature = "cross_file_elision")]
    pub(crate) fn with_imported_no_values(
        mut self,
        paths: rustc_hash::FxHashSet<std::vec::Vec<Ident<'a>>>,
    ) -> Self {
        self.imported_no_values = paths.into();
        self
    }

    /// Whether the type name `path`, which starts at an import, ends at an
    /// interface or type alias in the file the
    /// import reads, with no value merged in (only with
    /// `resolve_imported_values`). ngtsc's `typeToValue` gives
    /// `noValueDeclaration` for it.
    pub(crate) fn is_imported_no_value(&self, path: &[Ident<'_>]) -> bool {
        contains_path(&self.imported_no_values, path)
    }

    /// Record the imported types written through the file's own import, but
    /// for the `hidden` names of a class (by its start; see
    /// [`Self::reuses_import`]).
    #[cfg(feature = "cross_file_elision")]
    pub(crate) fn with_reused_imports(
        mut self,
        paths: rustc_hash::FxHashSet<std::vec::Vec<Ident<'a>>>,
        hidden: rustc_hash::FxHashSet<(u32, Ident<'a>)>,
    ) -> Self {
        self.reused_imports = paths.into();
        self.hidden_imports = hidden.into();
        self
    }

    /// Whether the type `path` of a parameter of `class`'s constructor, which
    /// starts at an import, is written as in the file (`Svc`, `ns.Svc`), as
    /// ngtsc's `reusableImport` is. Only when the cross-file analysis found
    /// the value the import names: importing a type by its name doesn't link.
    pub(crate) fn reuses_import(&self, path: &[Ident<'a>], class: &Class<'_>) -> bool {
        contains_path(&self.reused_imports, path)
            && !self.hidden_imports.contains(&(class.span.start, path[0]))
    }

    /// The imports the types of [`Self::reuses_import`] start at.
    #[cfg(feature = "cross_file_elision")]
    pub(crate) fn reused_import_names(&self) -> impl Iterator<Item = Ident<'a>> + '_ {
        self.reused_imports.iter().filter_map(|path| path.first().copied())
    }

    /// Whether the type `path` (`["ns", .., "Name"]`) of a parameter of `class`'s constructor
    /// names an interface, a type alias or a `const enum`, so that it has no value to inject
    /// (`noValueDeclaration` in ngtsc's `typeToValue`). An `imported` one is known only when
    /// the cross-file analysis followed the import.
    pub(crate) fn type_names_no_value(
        &self,
        path: &[Ident<'_>],
        class: &Class<'_>,
        imported: bool,
    ) -> bool {
        if imported {
            self.is_imported_const_enum(path) || self.is_imported_no_value(path)
        } else {
            self.local_decls().is_some_and(|decls| {
                decls.is_type_only_token(path, class) || decls.is_const_enum(path)
            })
        }
    }

    /// Record whether the project's lib gives `Iterator` a value (see
    /// [`Self::iterator_has_value`]) and whether that was read.
    #[cfg(feature = "cross_file_elision")]
    pub(crate) fn with_iterator_value(
        mut self,
        value: crate::component::tsconfig_lib::IteratorValue,
    ) -> Self {
        self.iterator_has_value = value.has_value;
        self.iterator_value_known = value.known;
        self
    }

    /// Set the Angular version to evaluate for.
    pub(crate) fn with_angular_version(mut self, version: Option<AngularVersion>) -> Self {
        self.angular_version = version;
        self
    }

    /// Set whether the `.d.ts` of the classes is written too.
    pub(crate) fn with_dts(mut self, writes_dts: bool) -> Self {
        self.writes_dts = writes_dts;
        self
    }

    /// Set whether it is ngtsc's local compilation mode.
    pub(crate) fn with_local_compilation(mut self, is_local: bool) -> Self {
        self.is_local = is_local;
        self
    }

    /// Whether it is ngtsc's local compilation mode, in which nobody looks at `schemas`, at the
    /// members of enums or at the function of a `transform`.
    pub(crate) fn is_local(&self) -> bool {
        self.is_local
    }

    /// Set the path of the file.
    pub(crate) fn with_path(mut self, path: &'a str) -> Self {
        self.path = path;
        self
    }

    /// The Angular version to evaluate for, `None` for the newest one.
    pub(crate) fn angular_version(&self) -> Option<AngularVersion> {
        self.angular_version
    }

    /// See [`AngularVersion::names_namespace_members`].
    pub(crate) fn names_namespace_members(&self) -> bool {
        self.angular_version.is_none_or(|v| v.names_namespace_members())
    }

    /// See [`AngularVersion::numbers_enum_members`].
    pub(crate) fn numbers_enum_members(&self) -> bool {
        self.angular_version.is_none_or(|v| v.numbers_enum_members())
    }

    /// See [`AngularVersion::reads_qualified_type_queries`].
    pub(crate) fn reads_qualified_type_queries(&self) -> bool {
        self.angular_version.is_none_or(|v| v.reads_qualified_type_queries())
    }

    /// See [`AngularVersion::reads_type_references`].
    pub(crate) fn reads_type_references(&self) -> bool {
        self.angular_version.is_none_or(|v| v.reads_type_references())
    }

    /// See [`AngularVersion::reads_intersection_types`].
    pub(crate) fn reads_intersection_types(&self) -> bool {
        self.angular_version.is_none_or(|v| v.reads_intersection_types())
    }

    /// Whether the global `Iterator` has a value, as under the `es2025` and
    /// `esnext` libs: read from `tsconfig_path` when given, `false` (the
    /// Angular CLI's ES2022 lib) otherwise.
    pub(crate) fn iterator_has_value(&self) -> bool {
        self.iterator_has_value
    }

    /// Whether [`Self::iterator_has_value`] comes from the project's tsconfig
    /// rather than a guess. A diagnostic must not rest on the guess: under
    /// the `esnext` lib `Iterator` is a value.
    pub(crate) fn iterator_value_known(&self) -> bool {
        self.iterator_value_known
    }

    /// The program these consts were collected from, when available.
    pub(crate) fn program(&self) -> Option<&'a Program<'a>> {
        self.program
    }
}

/// Whether `paths` holds `path` (the sets are small, and `path` may borrow
/// from a shorter-lived AST).
fn contains_path(
    paths: &rustc_hash::FxHashSet<std::vec::Vec<Ident<'_>>>,
    path: &[Ident<'_>],
) -> bool {
    !paths.is_empty()
        && paths.iter().any(|candidate| {
            candidate.len() == path.len()
                && candidate.iter().zip(path).all(|(a, b)| a.as_str() == b.as_str())
        })
}

/// Walk the top-level statements of a program and collect string-valued `const`
/// declarations.
///
/// Matches both bare `const X = '...'` and `export const X = '...'`. Reassignment
/// kinds (`let`/`var`) are skipped — only `const` is safe to fold.
///
/// Resolution is iterative so that chained consts like
/// `const A = 'a'; const B = `${A}-b`;` fold to their final string values,
/// matching the official Angular compiler's partial evaluator.
pub fn collect_string_consts<'a>(
    allocator: &'a Allocator,
    program: &'a Program<'a>,
) -> StringConsts<'a> {
    // Collect every top-level `const` binding's name + initializer up front so
    // we can iterate to a fixed point. Each pending entry is dropped from the
    // worklist as soon as its initializer folds successfully.
    let mut pending: std::vec::Vec<(&'a str, &'a Expression<'a>)> = std::vec::Vec::new();
    for stmt in &program.body {
        let decl = match stmt {
            Statement::VariableDeclaration(d) => d.as_ref(),
            Statement::ExportDeclaration(e) => match &e.declaration {
                Declaration::VariableDeclaration(d) => d.as_ref(),
                _ => continue,
            },
            _ => continue,
        };
        if !matches!(decl.kind, VariableDeclarationKind::Const) {
            continue;
        }
        for vd in &decl.declarations {
            let BindingPattern::BindingIdentifier(id) = &vd.id else {
                continue;
            };
            let Some(init) = &vd.init else { continue };
            pending.push((id.name.as_str(), init));
        }
    }

    let mut map = StringConsts {
        strings: std::rc::Rc::default(),
        program: Some(program),
        path: "",
        lines: std::rc::Rc::default(),
        scope: std::cell::OnceCell::new(),
        file_decls: std::rc::Rc::default(),
        local_decls: std::cell::OnceCell::new(),
        #[cfg(feature = "cross_file_elision")]
        resolver: None,
        imported_const_enums: std::rc::Rc::default(),
        imported_no_values: std::rc::Rc::default(),
        reused_imports: std::rc::Rc::default(),
        hidden_imports: std::rc::Rc::default(),
        iterator_has_value: false,
        iterator_value_known: false,
        angular_version: None,
        writes_dts: true,
        is_local: false,
        host_values: std::cell::RefCell::new(HashMap::default()),
        failed_classes: std::rc::Rc::default(),
        circular: std::rc::Rc::default(),
        left_out: std::rc::Rc::default(),
        unread: std::rc::Rc::default(),
    };
    loop {
        let before = map.strings.len();
        pending.retain(|(name, init)| {
            if map.strings.contains_key(name) {
                return false;
            }
            if let Some(value) = extract_string_value(allocator, init, &map) {
                std::rc::Rc::make_mut(&mut map.strings).insert(name, value);
                false
            } else {
                true
            }
        });
        if map.strings.len() == before {
            break;
        }
    }
    map
}

/// Extract a literal string value (`'foo'` or `` `foo` ``) from an expression.
/// Returns `None` for anything that isn't a plain string at compile time.
fn literal_string_from_expression<'a>(expr: &Expression<'a>) -> Option<Ident<'a>> {
    match expr {
        Expression::StringLiteral(lit) => lit.value.as_str().map(Ident::from),
        Expression::TemplateLiteral(tpl) if tpl.expressions.is_empty() => {
            tpl.quasis.first().and_then(|q| q.value.cooked?.as_str()).map(Ident::from)
        }
        _ => None,
    }
}

/// Fold a template literal whose `${...}` interpolations reference known
/// string consts. Returns `None` if any interpolation can't be statically
/// resolved to a string — matching Angular's all-or-nothing partial evaluator
/// for static metadata fields.
pub(crate) fn resolve_template_literal<'a>(
    allocator: &'a Allocator,
    tpl: &TemplateLiteral<'a>,
    consts: &StringConsts<'a>,
) -> Option<Ident<'a>> {
    if tpl.expressions.is_empty() {
        return tpl.quasis.first().and_then(|q| q.value.cooked?.as_str()).map(Ident::from);
    }
    let mut buf = String::new();
    // A TemplateLiteral has `quasis.len() == expressions.len() + 1`: the
    // interleaving is quasi[0], expr[0], quasi[1], expr[1], …, quasi[n].
    for (i, quasi) in tpl.quasis.iter().enumerate() {
        let cooked = quasi.value.cooked?.as_str()?;
        buf.push_str(cooked);
        if let Some(expr) = tpl.expressions.get(i) {
            let resolved = extract_string_value(allocator, expr, consts)?;
            buf.push_str(resolved.as_str());
        }
    }
    Some(Ident::from(allocator.alloc_str(&buf)))
}

/// Extract a string value from an expression.
///
/// Resolves same-file `const` identifier references in value position
/// (`host: { type: FOO }`) and folds `${...}` interpolations inside template
/// literals against the same const map so the emitted metadata matches the
/// official Angular compiler's partial evaluator.
pub(crate) fn extract_string_value<'a>(
    allocator: &'a Allocator,
    expr: &Expression<'a>,
    consts: &StringConsts<'a>,
) -> Option<Ident<'a>> {
    match expr {
        Expression::Identifier(id) => consts.string_of(allocator, id.name.as_str()),
        Expression::TemplateLiteral(tpl) => resolve_template_literal(allocator, tpl, consts),
        _ => literal_string_from_expression(expr),
    }
}

/// A string-valued resource field (`template`, `templateUrl`, a `styleUrl`),
/// read the way ngtsc does: `evaluator.evaluate(expr)` must give a string.
///
/// The forms [`extract_string_value`] folds come first and give the same
/// result as before. Anything else goes through the partial evaluator, which
/// reads what ngtsc reads: `'a' + B`, a namespace member, and — when the
/// consts carry an import value resolver (`resolve_imported_values`) — a
/// `const` imported from another file. A value that is not a string, or
/// holds a lone surrogate (which no file name or template text needs), stays
/// unresolved.
pub fn evaluate_string_value<'a>(
    allocator: &'a Allocator,
    expr: &'a Expression<'a>,
    consts: &StringConsts<'a>,
) -> Option<Ident<'a>> {
    extract_string_value(allocator, expr, consts).or_else(|| {
        match Evaluator::new(consts).evaluate(expr) {
            Value::String(value) => string_ident(allocator, &value),
            _ => None,
        }
    })
}

/// `styleUrls` (or a `styleUrl`), read like ngtsc's
/// `extractStyleUrlsFromExpression`: an array literal is read entry by entry,
/// with each spread (`...SHARED_URLS`) read the same way; any other
/// expression is evaluated whole and may give one string or an array of them.
///
/// An entry that is not a string is skipped; it's an error that
/// `component_errors` reports.
pub fn evaluate_style_urls<'a>(
    allocator: &'a Allocator,
    expr: &'a Expression<'a>,
    consts: &StringConsts<'a>,
    urls: &mut Vec<'a, Ident<'a>>,
) {
    if let Expression::ArrayExpression(array) = expr {
        for element in &array.elements {
            if let ArrayExpressionElement::SpreadElement(spread) = element {
                evaluate_style_urls(allocator, &spread.argument, consts, urls);
            } else if let Some(element) = element.as_expression()
                && let Some(url) = evaluate_string_value(allocator, element, consts)
            {
                urls.push(url);
            }
        }
        return;
    }
    if let Some(url) = extract_string_value(allocator, expr, consts) {
        urls.push(url);
        return;
    }
    match Evaluator::new(consts).evaluate(expr) {
        Value::String(value) => urls.extend(string_ident(allocator, &value)),
        Value::Array(entries) => {
            for entry in entries {
                if let Value::String(value) = entry {
                    urls.extend(string_ident(allocator, &value));
                }
            }
        }
        _ => {}
    }
}

/// An evaluated string as an arena [`Ident`], or `None` when it holds a lone
/// surrogate (see [`evaluate_string_value`]).
fn string_ident<'a>(allocator: &'a Allocator, value: &str) -> Option<Ident<'a>> {
    (!has_lone_surrogate(value)).then(|| Ident::from(allocator.alloc_str(value)))
}

/// `inputs:` / `outputs:` declared in a `@Directive` / `@Component` metadata object.
pub(crate) struct DecoratorIo<'a> {
    pub inputs: Vec<'a, R3InputMetadata<'a>>,
    /// (class property name, binding property name)
    pub outputs: Vec<'a, (Ident<'a>, Ident<'a>)>,
    /// The first error ngtsc reports for `inputs:`, then for `outputs:`, and
    /// the node it reports it on (the `inputs:` / `outputs:` value).
    pub input_error: Option<FatalError>,
    pub output_error: Option<FatalError>,
}

/// The options of a decorator metadata object, with the property of each. Like
/// ngtsc's `reflectObjectLiteral`, computed keys (`[K]: ...`, `['x']: ...`),
/// methods, accessors and spreads name none, and of two properties with one
/// name the last one counts.
pub fn config_options<'a>(
    config: &'a ObjectExpression<'a>,
) -> impl Iterator<Item = (&'a str, &'a ObjectProperty<'a>)> {
    config.properties.iter().enumerate().filter_map(|(index, prop)| {
        let (name, prop) = config_option(prop)?;
        let is_last = !config.properties[index + 1..]
            .iter()
            .any(|later| config_option(later).is_some_and(|(later, _)| later == name));
        is_last.then_some((name, prop))
    })
}

fn config_option<'a>(
    prop: &'a ObjectPropertyKind<'a>,
) -> Option<(&'a str, &'a ObjectProperty<'a>)> {
    let ObjectPropertyKind::ObjectProperty(prop) = prop else { return None };
    let name = match &prop.key {
        PropertyKey::StaticIdentifier(id) => id.name.as_str(),
        // One with a lone surrogate (`'\uD800'`) names no option.
        PropertyKey::StaticStringLiteral(lit) => lit.value.as_str()?,
        _ => return None,
    };
    Some((name, prop))
}

/// The value of the option `name` in a decorator metadata object (see
/// [`config_options`]).
pub fn config_property<'a>(
    config: &'a ObjectExpression<'a>,
    name: &str,
) -> Option<&'a Expression<'a>> {
    let mut options = config.properties.iter().rev().filter_map(config_option);
    options.find(|(key, _)| *key == name).map(|(_, prop)| &prop.value)
}

/// Makes `error`, about a value that isn't known, a warning.
pub(crate) fn soften_error(error: &mut OxcDiagnostic) {
    error.severity = Severity::Warning;
    error.help.get_or_insert_with(|| "It depends on a value that isn't known here.".into());
}

/// Whether the errors with `code` are only for what is known: those of [`value_error`], and of the
/// classes that `imports`, `hostDirectives` (NG2010 to NG2019) and the lists of an NgModule (NG6001
/// to NG6009) name.
fn is_about_known_values(code: &str) -> bool {
    [
        ErrorCode::ValueHasWrongType,
        ErrorCode::ComponentUnknownDeferredImport,
        ErrorCode::DeferredDependencyImportedEagerly,
    ]
    .iter()
    .any(|known| known.as_str() == code)
        || code.starts_with("NG201")
        || code.starts_with("NG600")
}

/// ngtsc's error at `span` for a `value` of the wrong type (see
/// [`Value::wrong_type_error`]). When this file and what is read of others
/// don't tell the value, ngtsc may have a right one: `subject` is compiled as
/// if it was not there then, with a warning.
pub fn value_error(
    subject: &str,
    message: impl FnOnce() -> String,
    value: &Value<'_>,
    span: Span,
    consts: &StringConsts<'_>,
) -> Option<FatalError> {
    if consts.is_json(value) {
        return Some(Value::Dynamic.wrong_type_error(&message(), span, consts.scope()));
    }
    if !value.is_known() && !consts.knows_all() {
        return unread_error(subject, value, span, consts);
    }
    Some(value.wrong_type_error(&message(), span, consts.scope()))
}

/// [`value_error`] for what names the inputs, outputs, host bindings, queries
/// and styles of the class, which need the values of the modules they are
/// imported from: without a resolver that is an error (see
/// [`unread_binding_error`]).
pub fn binding_error(
    subject: &str,
    message: impl FnOnce() -> String,
    value: &Value<'_>,
    span: Span,
    consts: &StringConsts<'_>,
) -> Option<FatalError> {
    if value.is_unread() && !consts.is_json(value) && !consts.knows_all() {
        return unread_binding_error(subject, value, span, consts);
    }
    value_error(subject, message, value, span, consts)
}

/// Why oxc can't compile `subject`, which depends on `value`: another module
/// has it, and no other file is read. With a resolver, or for a value that is
/// unknown for another reason, it is a warning.
fn unread_binding_error(
    subject: &str,
    value: &Value<'_>,
    span: Span,
    consts: &StringConsts<'_>,
) -> Option<FatalError> {
    // Once the index has the other files, ngtsc does without the value too.
    if consts.knows_all() {
        return None;
    }
    if value.is_import() && !consts.reads_imports() {
        return Some(FatalError::without_code(unread_message(subject, value, consts), span));
    }
    unread_error(subject, value, span, consts)
}

/// Adds a warning that `subject`, which depends on `value`, is left out. For the index it is an
/// error: that waits for the other files.
fn unread_error(
    subject: &str,
    value: &Value<'_>,
    span: Span,
    consts: &StringConsts<'_>,
) -> Option<FatalError> {
    if consts.checks_only() {
        return Some(FatalError::without_code(unread_message(subject, value, consts), span));
    }
    warn_unread(subject, value, span, consts);
    None
}

/// Adds a warning that `subject`, which depends on `value`, is left out. Without its template, a
/// component has nothing to compile.
#[cold]
fn warn_unread(subject: &str, value: &Value<'_>, span: Span, consts: &StringConsts<'_>) {
    let help = if matches!(subject, "@Component.template" | "@Component.templateUrl") {
        "The class is not compiled."
    } else {
        "The class is compiled as if it was not there."
    };
    let warning = FatalError::without_code(unread_message(subject, value, consts), span)
        .with_help(help.to_string());
    consts.leave_out(span);
    let mut unread = consts.unread.borrow_mut();
    if !unread.contains(&warning) {
        unread.push(warning);
    }
}

/// Why `value`, which `subject` depends on, isn't known.
fn unread_message(subject: &str, value: &Value<'_>, consts: &StringConsts<'_>) -> String {
    let (name, cause) = match value {
        Value::Reference { name, kind: RefKind::Unknown { cause, .. } } => (name.as_str(), *cause),
        Value::Reference { name, kind: RefKind::Import { .. } } => (name.as_str(), Unread::Import),
        Value::Module { local, .. } => (*local, Unread::Import),
        Value::Reference { name, .. } => (name.as_str(), Unread::Global),
        _ => ("", Unread::Global),
    };
    match cause {
        Unread::Import if consts.reads_imports() => format!(
            "{subject} depends on '{name}', whose value could not be read from the module it is \
             imported from."
        ),
        Unread::Function => format!(
            "{subject} depends on '{name}', which has a function expression that OXC can't copy \
             from the module it is imported from."
        ),
        Unread::Import => format!(
            "{subject} depends on '{name}', which is imported from another module. OXC reads the \
             values of other files only with `resolveImportedValues`."
        ),
        Unread::Global | Unread::GlobalMember if name.is_empty() => {
            format!("{subject} depends on a name that is declared outside of the file.")
        }
        Unread::Global | Unread::GlobalMember => {
            format!("{subject} depends on '{name}', which is declared outside of the file.")
        }
        Unread::Limit => format!("{subject} has a value that OXC can't evaluate."),
    }
}

/// [`binding_error`] for `value` in `@Directive.{field}`.
fn io_error(
    field: &str,
    message: impl FnOnce() -> String,
    value: &Value<'_>,
    span: Span,
    consts: &StringConsts<'_>,
) -> Option<FatalError> {
    binding_error(&format!("@Directive.{field}"), message, value, span, consts)
}

/// oxc's error for a transform written inside a function that the metadata
/// calls, using that function's parameters (`transform: (v) => v + name`), so
/// it would mean something else, or nothing, where the metadata is compiled.
/// ngtsc copies it there anyway.
///
/// The same for a transform written in a namespace that uses the namespace's
/// declarations (`transform: fn`, with `fn` declared in the namespace), for
/// which ngtsc emits the bare names.
///
/// `subject` is where the transform is declared: `@Directive.inputs` or `@Input`.
fn scoped_transform_error(
    subject: &str,
    input: &str,
    expr: &Expression<'_>,
    consts: &StringConsts<'_>,
) -> String {
    match consts.scope().namespace_used_by(expr) {
        Some(namespace) => format!(
            "{subject}: the transform of \"{input}\" uses a declaration of namespace \
             {namespace}, which isn't in scope outside it. OXC can't emit it there."
        ),
        None => format!(
            "{subject}: the transform of \"{input}\" uses a parameter of the function \
             it's written in. OXC can't emit it outside that function."
        ),
    }
}

/// Whether a transform is computed from an import (`!FLAG`, `make()`,
/// `FLAG && fn`, `Helpers.fn`) that no resolver found, or from another value
/// that isn't known: ngtsc evaluates it, oxc can't (see
/// [`unread_binding_error`]). An imported function named directly
/// (`transform: fn`) needs no evaluating: it's assumed to be a function.
fn is_unread_transform(transform: &Prop<'_>, consts: &StringConsts<'_>) -> bool {
    // The index waits for the other files with a member of a namespace too.
    let is_waiting = || {
        let import = &transform.value;
        consts.checks_only()
            && !consts.reads_imports()
            && matches!(
                import,
                Value::Reference { kind: RefKind::Import { local: None, target: None, .. }, .. }
            )
    };
    transform.value.is_computed_unread() || is_waiting()
}

/// The error when [`transform_expression`] has no expression to emit for a
/// `transform` of `subject` that ngtsc takes. It uses the parameters of the
/// function it's written in (see [`scoped_transform_error`]), or a function of
/// another file has returned it, and nothing in this one says how to write it.
fn unwritable_transform_error<'a>(
    subject: &str,
    input: &str,
    transform: &Prop<'a>,
    span: Span,
    consts: &StringConsts<'a>,
) -> Option<FatalError> {
    // The index has nothing to write.
    if consts.checks_only()
        || transform.origin.is_some()
        || reference_identity(transform, consts).is_some()
        || namespace_member(&transform.value).is_some()
        || transform.value.is_computed_unread()
    {
        return None;
    }
    let Some(written) = transform.expr else {
        return unread_binding_error(subject, &Value::beyond_limits(), span, consts);
    };
    let message = scoped_transform_error(subject, input, written, consts);
    Some(FatalError::without_code(message, span))
}

/// `ns` and `x` for a reference to `ns.x`, with `import * as ns`.
fn namespace_member<'v, 'a>(value: &'v Value<'a>) -> Option<(&'a str, &'v str)> {
    match value {
        Value::Reference {
            name,
            kind: RefKind::Import { namespace_member: true, namespace: Some(namespace), .. },
        } => Some((*namespace, name)),
        _ => None,
    }
}

/// The identifier ngtsc emits for a transform that resolves to a reference
/// (the reference's identity in this file, `getIdentityIn`), see
/// [`transform_expression`]: a same-file function's name, or the name an
/// imported function or a global (including one declared outside the file,
/// like `atob`) was first reached by, through any variables
/// (`booleanAttribute` for `const t = booleanAttribute` and `transform: t`).
fn reference_identity<'p, 'a>(
    transform: &'p Prop<'a>,
    consts: &StringConsts<'a>,
) -> Option<&'p str> {
    match &transform.value {
        Value::Reference { name, kind: RefKind::Function(function, _) }
            if consts.scope().is_named_function(name, function) =>
        {
            Some(name)
        }
        #[cfg(feature = "cross_file_elision")]
        Value::Reference {
            kind: RefKind::Import { namespace_member: false, local: None, target, .. },
            ..
        } => super::evaluator::name_in_file(target.as_ref()?, consts),
        Value::Reference {
            kind: RefKind::Import { namespace_member: false, local, .. }, ..
        } => *local,
        Value::Reference { name, kind: RefKind::Global | RefKind::Ambient } => Some(name),
        _ => None,
    }
}

/// Parse `inputs:` / `outputs:` from a decorator metadata object.
///
/// Reference: `parseInputsArray` / `parseOutputsArray` in
/// packages/compiler-cli/src/ngtsc/annotations/directive/src/shared.ts
pub(crate) fn parse_decorator_io<'a>(
    allocator: &'a Allocator,
    config: &'a ObjectExpression<'a>,
    class: &'a Class<'a>,
    source_text: Option<&'a str>,
    consts: &StringConsts<'a>,
) -> DecoratorIo<'a> {
    let evaluator = Evaluator::new(consts);
    let alloc = |s: &str| Ident::from(allocator.alloc_str(s));
    let mut io = DecoratorIo {
        inputs: Vec::new_in(&allocator),
        outputs: Vec::new_in(&allocator),
        input_error: None,
        output_error: None,
    };

    if let Some(expr) = config_property(config, "inputs") {
        let span = expr.span();
        match evaluator.evaluate(expr) {
            Value::Array(items) => {
                for (i, item) in items.iter().enumerate() {
                    let error = match item {
                        Value::String(s) => {
                            let (class_name, binding_name) = parse_mapping_string(s);
                            io.inputs.push(R3InputMetadata {
                                binding_property_name: alloc(binding_name),
                                ..R3InputMetadata::simple(alloc(class_name))
                            });
                            None
                        }
                        Value::Object(_) => parse_input_object(
                            allocator,
                            &mut io,
                            item,
                            i,
                            class,
                            span,
                            source_text,
                            consts,
                        ),
                        other => io_error(
                            "inputs",
                            || {
                                "@Directive.inputs array can only contain strings or object literals"
                                    .into()
                            },
                            other,
                            span,
                            consts,
                        )
                        .map(|error| {
                            error.traced_part(other, expr, &[&i.to_string()], &evaluator)
                        }),
                    };
                    io.input_error = io.input_error.take().or(error);
                }
                io.inputs = assigned_to_object(allocator, io.inputs, |i| i.class_property_name);
            }
            other => {
                io.input_error = io_error(
                    "inputs",
                    || "Failed to resolve @Directive.inputs to an array".into(),
                    &other,
                    span,
                    consts,
                )
                .map(|error| error.traced(&other, expr, &evaluator));
            }
        }
    }

    if let Some(expr) = config_property(config, "outputs") {
        let span = expr.span();
        match evaluator.evaluate(expr) {
            Value::Array(items) => {
                for (i, item) in items.iter().enumerate() {
                    match item {
                        Value::String(s) => {
                            let (class_name, binding_name) = parse_mapping_string(s);
                            io.outputs.push((alloc(class_name), alloc(binding_name)));
                        }
                        other => {
                            io.output_error = io.output_error.take().or_else(|| {
                                let message = || {
                                    format!("Failed to resolve outputs at position {i} to a string")
                                };
                                let error = io_error("outputs", message, other, span, consts)?;
                                Some(error.traced_part(other, expr, &[&i.to_string()], &evaluator))
                            });
                        }
                    }
                }
                io.outputs = assigned_to_object(allocator, io.outputs, |o| o.0);
            }
            other => {
                io.output_error = io_error(
                    "outputs",
                    || "Failed to resolve @Directive.outputs to a string array".into(),
                    &other,
                    span,
                    consts,
                )
                .map(|error| error.traced(&other, expr, &evaluator));
            }
        }
    }
    io
}

/// `'field'` or `'field: binding'` -> (class property name, binding property name).
/// Like ngtsc's `value.split(':', 2)`, anything after a second colon is ignored.
fn parse_mapping_string(value: &str) -> (&str, &str) {
    let mut parts = value.split(':').map(str::trim);
    let field = parts.next().unwrap_or_default();
    (field, parts.next().unwrap_or(field))
}

/// `{ name, alias?, required?, transform? }` at `position` in the `inputs:`
/// array, whose value is at `span`. Returns ngtsc's error, if any, and the
/// node it reports it on.
#[expect(clippy::too_many_arguments)]
fn parse_input_object<'a>(
    allocator: &'a Allocator,
    io: &mut DecoratorIo<'a>,
    item: &Value<'a>,
    position: usize,
    class: &'a Class<'a>,
    span: Span,
    source_text: Option<&'a str>,
    consts: &StringConsts<'a>,
) -> Option<FatalError> {
    let prop = item.prop("name");
    let name = match prop.map(|p| &p.value) {
        Some(Value::String(name)) => name.as_str(),
        other => {
            let message = || {
                format!(
                    "Value at position {position} of @Directive.inputs array must have a \"name\" property"
                )
            };
            let value = other.unwrap_or(&Value::Undefined);
            let error = io_error("inputs", message, value, span, consts)?;
            return Some(match prop.and_then(|prop| prop.expr) {
                _ if consts.checks_only() => {
                    error.about(span, &[&position.to_string(), "name"], false)
                }
                Some(expr) => error.traced(value, expr, &Evaluator::new(consts)),
                None => error,
            });
        }
    };
    // An alias or `required` flag that could not be read.
    for value in unread_options(item) {
        let error = unread_binding_error("@Directive.inputs", value, span, consts);
        if error.is_some() {
            return error;
        }
    }
    let alias = item.prop("alias").and_then(|p| p.value.as_str()).unwrap_or(name);
    let required = matches!(item.prop("required").map(|p| &p.value), Some(Value::Bool(true)));
    let (transform_function, error) = match item.prop("transform") {
        Some(transform) => {
            let expr = transform_expression(allocator, transform, source_text, consts);
            let error = if is_unread_transform(transform, consts) {
                unread_binding_error("@Directive.inputs", &transform.value, span, consts)
            } else {
                transform_error(transform, Some(position), name, class, consts, span)
            };
            let error = error.or_else(|| {
                unwritable_transform_error("@Directive.inputs", name, transform, span, consts)
            });
            (expr, error)
        }
        None => (None, None),
    };
    io.inputs.push(R3InputMetadata {
        class_property_name: Ident::from(allocator.alloc_str(name)),
        binding_property_name: Ident::from(allocator.alloc_str(alias)),
        required,
        is_signal: false,
        transform_function,
    });
    error
}

/// The alias and the `required` flag in the `options` of an input that aren't known.
fn unread_options<'v, 'a>(options: &'v Value<'a>) -> impl Iterator<Item = &'v Value<'a>> {
    ["alias", "required"]
        .into_iter()
        .filter_map(|key| options.prop(key).map(|prop| &prop.value))
        .filter(|value| value.is_unread() || value.is_ambient())
}

/// The expression ngtsc emits for a transform: a function written in place, or
/// the identifier of the declaration it resolved to (`T.f` where
/// `const T = { f }` becomes `f`), or the name an imported function or a
/// global was first reached by (`booleanAttribute` for
/// `const transform = booleanAttribute` and `{ transform }`), see
/// [`reference_identity`]. For a static method that identifier isn't in
/// scope, so the written expression is kept there, as it can be written where
/// the metadata is compiled (see [`Prop::origin`]): `None` when it can't. The
/// same for a member of an `import * as ns`, which can always be written. One that isn't known here
/// is left out (see [`is_unread_transform`]).
pub(crate) fn transform_expression<'a>(
    allocator: &'a Allocator,
    transform: &Prop<'a>,
    source_text: Option<&'a str>,
    consts: &StringConsts<'a>,
) -> Option<OutputExpression<'a>> {
    match reference_identity(transform, consts) {
        _ if is_unread_transform(transform, consts) => None,
        Some(name) => {
            Some(OutputAstBuilder::variable(allocator, Ident::from(allocator.alloc_str(name))))
        }
        None => match (transform.origin, namespace_member(&transform.value)) {
            (Some(origin), _) => convert_oxc_expression(allocator, origin, source_text),
            (None, Some((namespace, name))) => {
                let namespace = OutputAstBuilder::variable(allocator, Ident::from(namespace));
                let name = Ident::from(allocator.alloc_str(name));
                Some(OutputAstBuilder::export_read(allocator, namespace, name))
            }
            (None, None) => None,
        },
    }
}

/// The inputs (class property name, public name, whether it's required) and
/// outputs (class property name, public name) that `class`, a directive or
/// component, declares itself. `None` when one of its lists can't be read.
pub type DeclaredBindings<'a> =
    (std::vec::Vec<(Ident<'a>, Ident<'a>, bool)>, std::vec::Vec<(Ident<'a>, Ident<'a>)>);

pub fn declared_bindings<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    source_text: &'a str,
    consts: &StringConsts<'a>,
) -> Option<DeclaredBindings<'a>> {
    let (config, _) = angular_decorator_config(class, consts)?;
    let name: Ident<'a> = class.id.as_ref()?.name;
    let fields = R3DirectiveMetadataBuilder::new(allocator)
        .name(name)
        .r#type(OutputAstBuilder::variable(allocator, name))
        .extract_from_class_in(allocator, class, Some(source_text), Some(consts))
        .build()?;
    let (mut inputs, mut outputs) = (fields.inputs, fields.outputs);
    if let Some(config) = config {
        let io = parse_decorator_io(allocator, config, class, Some(source_text), consts);
        if io.input_error.is_some() || io.output_error.is_some() {
            return None;
        }
        inputs = merge_by_class_property(io.inputs, inputs, |i| i.class_property_name);
        outputs = merge_by_class_property(io.outputs, outputs, |o| o.0);
    }
    let evaluator = Evaluator::new(consts);
    let mut fields = ["inputs", "outputs"].iter().filter_map(|name| config_property(config?, name));
    let is_unread = fields.any(|expr| has_unread_binding(&evaluator.evaluate(expr)))
        || class.body.body.iter().any(|element| {
            let decorators = match element {
                ClassElement::PropertyDefinition(member) => &member.decorators,
                ClassElement::AccessorProperty(member) => &member.decorators,
                ClassElement::MethodDefinition(member) => &member.decorators,
                _ => return false,
            };
            ["Input", "Output"].iter().any(|name| {
                super::property_decorators::member_decorator(decorators, name, consts)
                    .and_then(super::property_decorators::decorator_argument)
                    .is_some_and(|options| has_unread_binding(&evaluator.evaluate(options)))
            })
        });
    if is_unread {
        return None;
    }
    let inputs = inputs
        .iter()
        .map(|input| (input.class_property_name, input.binding_property_name, input.required));
    Some((inputs.collect(), outputs.into_iter().collect()))
}

/// The inputs and outputs that a directive or component declares itself. What
/// cannot be read is left out: see [`decorator_io_errors`].
#[cfg(feature = "cross_file_elision")]
pub fn class_bindings<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    config: Option<&'a ObjectExpression<'a>>,
    source_text: &'a str,
    consts: &StringConsts<'a>,
) -> (Vec<'a, R3InputMetadata<'a>>, Vec<'a, (Ident<'a>, Ident<'a>)>) {
    let source_text = Some(source_text);
    let inputs = super::extract_input_metadata_in(allocator, class, source_text, Some(consts));
    let outputs = super::extract_output_metadata_in(allocator, class, Some(consts));
    let (from_inputs, from_outputs) = match config {
        Some(config) => {
            let io = parse_decorator_io(allocator, config, class, source_text, consts);
            (io.inputs, io.outputs)
        }
        None => (Vec::new_in(&allocator), Vec::new_in(&allocator)),
    };
    (
        merge_by_class_property(from_inputs, inputs, |input| input.class_property_name),
        merge_by_class_property(from_outputs, outputs, |output| output.0),
    )
}

/// Whether it isn't known here which inputs or outputs `value` lists, or how one is called: of the
/// field `inputs` or `outputs`, or of `@Input` or `@Output`.
fn has_unread_binding(value: &Value<'_>) -> bool {
    match value {
        Value::Array(entries) => entries.iter().any(has_unread_binding),
        Value::Object(_) => ["name", "alias", "required"]
            .iter()
            .any(|key| value.prop(key).is_some_and(|prop| !prop.value.is_known())),
        value => !value.is_known(),
    }
}

/// ngtsc's `{...fromMeta, ...fromFields}` keyed by class property name: a member
/// declaration replaces the metadata entry in place, new members are appended.
/// The result is ordered like the keys of a JavaScript object: integer-like
/// keys first, in ascending order.
pub fn merge_by_class_property<'a, T>(
    mut from_meta: Vec<'a, T>,
    from_fields: impl IntoIterator<Item = T>,
    key: impl Fn(&T) -> Ident<'a>,
) -> Vec<'a, T> {
    assign_all(&mut from_meta, from_fields, &key);
    // A stable sort: the other keys keep their insertion order.
    from_meta.sort_by_key(|item| array_index(key(item).as_str()).unwrap_or(u32::MAX));
    from_meta
}

/// The array index a JavaScript object key stands for (`"0"`, `"42"`, but not
/// `"01"` or `"4294967295"`), which orders it before all other keys.
fn array_index(key: &str) -> Option<u32> {
    let index: u32 = key.parse().ok()?;
    (index != u32::MAX && index.to_string() == key).then_some(index)
}

/// The entries of an `inputs:` or `outputs:` array as ngtsc assigns them to a
/// plain object by class property name: a repeated key keeps its first position
/// and takes the later value, and `__proto__` sets the prototype instead, so
/// that entry is dropped.
fn assigned_to_object<'a, T>(
    allocator: &'a Allocator,
    entries: Vec<'a, T>,
    key: impl Fn(&T) -> Ident<'a>,
) -> Vec<'a, T> {
    let mut object = Vec::new_in(&allocator);
    let entries = entries.into_iter().filter(|entry| key(entry) != "__proto__");
    assign_all(&mut object, entries, &key);
    object
}

/// Angular's `@Component` / `@Directive` decorator on `class` (imported from
/// `@angular/core`, in the file `consts` was collected from), its metadata
/// object (if any) and its name. `@Pipe` is excluded: upstream's
/// `PipeDecoratorHandler` never runs `extractDirectiveMetadata`, so io and
/// query checks don't apply to pipes.
pub(crate) fn angular_decorator_config<'a>(
    class: &'a Class<'a>,
    consts: &StringConsts<'_>,
) -> Option<(Option<&'a ObjectExpression<'a>>, &'static str)> {
    let (decorator, name) = crate::component::find_component_decorator(&class.decorators, consts)
        .map(|d| (d, "Component"))
        .or_else(|| {
            find_directive_decorator(&class.decorators, Some(consts)).map(|d| (d, "Directive"))
        })?;
    Some((class_decorator_config(decorator), name))
}

/// The first error ngtsc raises for the inputs, outputs, queries, selector and
/// host of a `@Component` / `@Directive` on `class`, in the order it checks them
/// (`extractDirectiveMetadata`): `inputs:`, `@Input` members, `outputs:`,
/// output members, query members (`@ViewChild`, ...), then `queries:`, then
/// `selector`, then `host:`. ngtsc stops at the first one.
///
/// Each error points where ngtsc's does: the `inputs:` / `outputs:` value, the
/// member, or the part of a query at fault. `source_text` is the file's, as
/// when the class is compiled, so both read the same queries.
pub fn decorator_io_errors<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    source_text: Option<&'a str>,
    consts: &StringConsts<'a>,
    angular_version: Option<AngularVersion>,
) -> std::vec::Vec<OxcDiagnostic> {
    use super::property_decorators::{
        IO_ACCESS, decorator_argument, initializer_api_access_error, literal_alias_error,
        member_access_level, member_name,
    };

    let Some((config, decorator_name)) = angular_decorator_config(class, consts) else {
        return std::vec::Vec::new();
    };
    let io = config.map(|config| parse_decorator_io(allocator, config, class, source_text, consts));
    let (meta_inputs, meta_outputs): (std::vec::Vec<&str>, std::vec::Vec<&str>) = match &io {
        Some(io) => (
            io.inputs.iter().map(|i| i.class_property_name.as_str()).collect(),
            io.outputs.iter().map(|o| o.0.as_str()).collect(),
        ),
        None => Default::default(),
    };
    let evaluator = Evaluator::new(consts);

    let class_name = class.id.as_ref().map_or(String::new(), |id| id.name.to_string());
    let rejects_duplicate_bindings = angular_version.is_none_or(|v| v.rejects_duplicate_bindings());
    // `parseInputFields`' `bindings` map: binding property name to the first
    // member bound to it (its name and node), for DUPLICATE_BINDING_NAME.
    let mut input_bindings = HashMap::<String, (String, Span)>::default();
    let input_members = || {
        class.body.body.iter().find_map(|element| {
            let (key, decorators, value, is_static, accessibility, readonly) = match element {
                ClassElement::PropertyDefinition(p) => (
                    &p.key,
                    &p.decorators,
                    p.value.as_ref(),
                    p.r#static,
                    p.accessibility,
                    p.readonly,
                ),
                ClassElement::AccessorProperty(p) => {
                    (&p.key, &p.decorators, p.value.as_ref(), p.r#static, p.accessibility, false)
                }
                ClassElement::MethodDefinition(m) => {
                    (&m.key, &m.decorators, None, m.r#static, m.accessibility, false)
                }
                _ => return None,
            };
            // A member `reflectClassMember` can't name (`['k']`, `0:`) never
            // reaches `tryParseInputFieldMapping`.
            let member_name = member_name(element)?;
            // ngtsc parses the signal mappings inside `tryParseInputFieldMapping`
            // — input first, then model — before the `@Input` collision and the
            // decorator itself, so their own errors (member visibility, then
            // the options literal) come first.
            let signal_input =
                value.and_then(|value| initializer_api_call(value, Some(consts), &[INPUT_API]));
            let mut signal_alias = None;
            if let Some((api, is_required, call)) = signal_input {
                let level = member_access_level(key, accessibility, readonly);
                if let Some(error) = initializer_api_access_error(api, level, IO_ACCESS, call) {
                    return Some(error);
                }
                match literal_alias_error(allocator, call, usize::from(!is_required)) {
                    Ok(alias) => signal_alias = alias,
                    Err(error) => return Some(error),
                }
            }
            let model_input =
                value.and_then(|value| initializer_api_call(value, Some(consts), &[MODEL_API]));
            let mut model_alias = None;
            if let Some((api, is_required, call)) = model_input {
                let level = member_access_level(key, accessibility, readonly);
                if let Some(error) = initializer_api_access_error(api, level, IO_ACCESS, call) {
                    return Some(error);
                }
                match literal_alias_error(allocator, call, usize::from(!is_required)) {
                    Ok(alias) => model_alias = alias,
                    Err(error) => return Some(error),
                }
            }
            // `@Input(...)`, as ngtsc's `tryParseInputFieldMapping` reads it.
            let decorator =
                super::property_decorators::member_decorator(decorators, "Input", consts);
            // ngtsc rejects `@Input` on a signal input or model before reading
            // the decorator.
            if let (Some(decorator), Some(_)) = (decorator, value) {
                let message = if signal_input.is_some() {
                    Some("Using @Input with a signal input is not allowed.")
                } else if model_input.is_some() {
                    Some("Using @Input with a model input is not allowed.")
                } else {
                    None
                };
                if let Some(message) = message {
                    return Some(FatalError::new(
                        ErrorCode::InitializerApiWithDisallowedDecorator,
                        message,
                        decorator.span,
                    ));
                }
            }
            let error = decorator
                .and_then(|d| input_decorator_error(d, &member_name, class, consts, &evaluator));
            if let Some(error) = error {
                return Some(error);
            }
            // With the member's mapping parsed, `parseInputFields` rejects a
            // second member bound to the same name — before its static check.
            let binding_name = if !rejects_duplicate_bindings {
                None
            } else if let Some(decorator) = decorator {
                let options = decorator_argument(decorator).map(|arg| evaluator.evaluate(arg));
                Some(match &options {
                    Some(Value::String(alias)) => alias.clone(),
                    Some(options) => options
                        .prop("alias")
                        .and_then(|prop| prop.value.as_str())
                        .map_or_else(|| member_name.clone(), str::to_string),
                    None => member_name.clone(),
                })
            } else if signal_input.is_some() {
                Some(signal_alias.map_or_else(|| member_name.clone(), |a| a.to_string()))
            } else if model_input.is_some() {
                Some(model_alias.map_or_else(|| member_name.clone(), |a| a.to_string()))
            } else {
                None
            };
            if let Some(binding_name) = binding_name {
                if let Some((first_name, first_span)) = input_bindings.get(&binding_name)
                    && ![element.span(), *first_span]
                        .into_iter()
                        .any(|span| consts.is_left_out(span))
                {
                    let message = format!(
                        "Input '{binding_name}' is bound to both '{first_name}' and \
                         '{member_name}'."
                    );
                    return Some(duplicate_binding(message, element.span(), *first_span));
                }
                input_bindings.insert(binding_name, (member_name.clone(), element.span()));
            }
            // ngtsc's `parseInputFields` rejects an input on a static member
            // once the mapping parsed (INCORRECTLY_DECLARED_ON_STATIC_MEMBER):
            // an `@Input` decorator or an `input()`/`model()` initializer.
            if is_static {
                let mapped = decorator.is_some() || signal_input.is_some() || model_input.is_some();
                if mapped {
                    let message = format!(
                        "Input \"{member_name}\" is incorrectly declared as static member of \
                         \"{class_name}\"."
                    );
                    return Some(FatalError::new(
                        ErrorCode::IncorrectlyDeclaredOnStaticMember,
                        message,
                        element.span(),
                    ));
                }
            }
            // A signal input only collides with a metadata entry of the same name.
            if !meta_inputs.contains(&member_name.as_str()) {
                return None;
            }
            (signal_input.is_some() || model_input.is_some()).then(|| {
                let message = format!(
                    "Input \"{member_name}\" is also declared as non-signal in @{decorator_name}."
                );
                FatalError::new(
                    ErrorCode::InitializerApiDecoratorMetadataCollision,
                    message,
                    element.span(),
                )
            })
        })
    };
    // `parseOutputFields`' `bindings` map, like `input_bindings` above.
    let mut output_bindings = HashMap::<String, (String, Span)>::default();
    let output_members = || {
        class.body.body.iter().find_map(|element| {
            // `@Output(...)`, as ngtsc's `tryParseDecoratorOutput` reads it; it
            // accepts any member kind, so a decorated (static) method counts.
            let (key, decorators, value, is_static, accessibility, readonly) = match element {
                ClassElement::PropertyDefinition(p) => (
                    &p.key,
                    &p.decorators,
                    p.value.as_ref(),
                    p.r#static,
                    p.accessibility,
                    p.readonly,
                ),
                ClassElement::AccessorProperty(p) => (
                    &p.key,
                    &p.decorators,
                    p.value.as_ref(),
                    p.r#static,
                    p.accessibility,
                    false,
                ),
                ClassElement::MethodDefinition(m) => {
                    (&m.key, &m.decorators, None, m.r#static, m.accessibility, false)
                }
                _ => return None,
            };
            // A member `reflectClassMember` can't name (`['k']`, `0:`) never
            // reaches `parseOutputFields`.
            let member_name = member_name(element)?;
            let decorator = super::property_decorators::member_decorator(
                decorators, "Output", consts,
            );
            if let Some(error) = decorator.and_then(|d| output_decorator_error(d, consts, &evaluator)) {
                return Some(error);
            }
            // `tryParseInitializerBasedOutput`: `output.required()` is rejected
            // first, then the member's visibility, then its options. Members
            // without an initializer (incl. every method) fall through.
            let signal_output = value.and_then(|value| {
                initializer_api_call(value, Some(consts), &[OUTPUT_API, OUTPUT_FROM_OBSERVABLE_API])
            });
            let mut output_alias = None;
            if let Some((api, is_required, call)) = signal_output {
                if is_required {
                    return Some(FatalError::new(
                        ErrorCode::InitializerApiNoRequiredFunction,
                        "Output does not support \".required()\".",
                        call.span,
                    ));
                }
                let level = member_access_level(key, accessibility, readonly);
                if let Some(error) = initializer_api_access_error(api, level, IO_ACCESS, call) {
                    return Some(error);
                }
                let options_index = usize::from(api == OUTPUT_FROM_OBSERVABLE_API);
                match literal_alias_error(allocator, call, options_index) {
                    Ok(alias) => output_alias = alias,
                    Err(error) => return Some(error),
                }
            }
            // `parseOutputFields` parses a model here too; the input pass
            // reports its errors first, so these are unreachable, mirrored
            // anyway.
            let model_mapping = value.and_then(|value| {
                initializer_api_call(value, Some(consts), &[MODEL_API])
            });
            let mut model_alias = None;
            if let Some((api, is_required, call)) = model_mapping {
                let level = member_access_level(key, accessibility, readonly);
                if let Some(error) = initializer_api_access_error(api, level, IO_ACCESS, call) {
                    return Some(error);
                }
                match literal_alias_error(allocator, call, usize::from(!is_required)) {
                    Ok(alias) => model_alias = alias,
                    Err(error) => return Some(error),
                }
            }
            // Then `@Output` on an `output()` or a model, like ngtsc's
            // `parseOutputFields`.
            if let (Some(decorator), Some(_)) = (decorator, value) {
                let message = if signal_output.is_some() {
                    Some("Using \"@Output\" with \"output()\" is not allowed.")
                } else if model_mapping.is_some() {
                    Some("Using @Output with a model input is not allowed.")
                } else {
                    None
                };
                if let Some(message) = message {
                    return Some(FatalError::new(
                        ErrorCode::InitializerApiWithDisallowedDecorator,
                        message,
                        decorator.span,
                    ));
                }
            }
            // ngtsc's `parseOutputFields` rejects an output on a static member
            // (INCORRECTLY_DECLARED_ON_STATIC_MEMBER): an `@Output` decorator
            // or an `output()`/`outputFromObservable()`/`model()` initializer,
            // on the decorator or the call — before the binding check.
            if is_static {
                let node = decorator.map(|d| d.span).or_else(|| {
                    signal_output.map(|(_, _, call)| call.span)
                }).or_else(|| {
                    model_mapping.map(|(_, _, call)| call.span)
                });
                if let Some(span) = node {
                    return Some(FatalError::new(
                        ErrorCode::IncorrectlyDeclaredOnStaticMember,
                        "Output is incorrectly declared on a static class member.",
                        span,
                    ));
                }
            }
            // Then a second member bound to the same name
            // (DUPLICATE_BINDING_NAME), before the metadata collision check.
            let binding_name = if !rejects_duplicate_bindings {
                None
            } else if let Some(decorator) = decorator {
                let alias = decorator_argument(decorator)
                    .and_then(|arg| match evaluator.evaluate(arg) {
                        Value::String(alias) => Some(alias),
                        _ => None,
                    });
                Some(alias.unwrap_or_else(|| member_name.clone()))
            } else if signal_output.is_some() {
                Some(output_alias.map_or_else(|| member_name.clone(), |a| a.to_string()))
            } else if model_mapping.is_some() {
                let binding = model_alias.map_or_else(|| member_name.clone(), |a| a.to_string());
                Some(format!("{binding}Change"))
            } else {
                None
            };
            if let Some(binding_name) = binding_name {
                if let Some((first_name, first_span)) = output_bindings.get(&binding_name)
                    && ![element.span(), *first_span].into_iter().any(|span| consts.is_left_out(span))
                {
                    let message = format!(
                        "Output '{binding_name}' is bound to both '{first_name}' and \
                         '{member_name}'."
                    );
                    return Some(duplicate_binding(message, element.span(), *first_span));
                }
                output_bindings.insert(binding_name, (member_name.clone(), element.span()));
            }
            // `outputsFromMeta.hasOwnProperty(member.name)`: any member kind
            // whose initializer is an output collides with `outputs:` naming
            // it (`#x` members carry the '#' in their name).
            if !meta_outputs.contains(&member_name.as_str()) {
                return None;
            }
            let is_output = signal_output.is_some() || model_mapping.is_some();
            is_output.then(|| {
                let message = format!(
                    "Output \"{member_name}\" is unexpectedly declared in @{decorator_name} as well."
                );
                FatalError::new(
                    ErrorCode::InitializerApiDecoratorMetadataCollision,
                    message,
                    element.span(),
                )
            })
        })
    };
    let member_queries =
        || super::property_decorators::member_query_error(allocator, class, source_text, consts);
    // With the source text, like the compiled queries: a predicate is emitted
    // as written, which some expressions (functions) need it for.
    let queries = || {
        let config = config?;
        let queries = super::parse_decorator_queries(
            allocator,
            config,
            class,
            source_text,
            consts,
            decorator_name,
        );
        queries.error
    };
    let selector =
        || directive_selector_error(config, decorator_name, &class_name, &evaluator, consts);
    // `extractHostBindings` runs right after the selector check.
    let host = || host_metadata_error(allocator, config, decorator_name, consts, angular_version);
    let host_members =
        || super::property_decorators::host_member_error(allocator, class, consts, angular_version);
    let export_as = || {
        let expr = config_property(config?, "exportAs")?;
        let value = match evaluator.evaluate(expr) {
            Value::String(name) if !has_lone_surrogate(&name) => return None,
            Value::String(_) => Value::beyond_limits(),
            value => value,
        };
        let subject = format!("@{decorator_name}.exportAs");
        let message = || "exportAs must be a string".to_string();
        let error = value_error(&subject, message, &value, expr.span(), consts)?;
        Some(error.traced(&value, expr, &evaluator))
    };

    io.as_ref()
        .and_then(|io| io.input_error.clone())
        .or_else(input_members)
        .or_else(|| io.as_ref().and_then(|io| io.output_error.clone()))
        .or_else(output_members)
        .or_else(member_queries)
        .or_else(queries)
        .or_else(selector)
        .or_else(host)
        .or_else(host_members)
        .or_else(export_as)
        .map(OxcDiagnostic::from)
        .into_iter()
        .collect()
}

/// DUPLICATE_BINDING_NAME for the member at `span`, whose binding the member at
/// `first` has too.
fn duplicate_binding(message: String, span: Span, first: Span) -> FatalError {
    FatalError::new(ErrorCode::DuplicateBindingName, message, span)
        .with_related([(first, "The first binding is declared here.".to_string())])
}

/// The error Angular's `CssSelector.parse` throws for the `selector` of a
/// `@Component` / `@Directive`: a list or a `:not()` in a `:not()`, or an
/// unescaped `$`. ngtsc doesn't catch it, so the build fails with no position
/// and no code; here it is at the `selector` value.
pub fn selector_syntax_error<'a>(
    class: &'a Class<'a>,
    consts: &StringConsts<'a>,
) -> Option<OxcDiagnostic> {
    let (config, _) = angular_decorator_config(class, consts)?;
    let expr = config_property(config?, "selector")?;
    let selector = Evaluator::new(consts).evaluate(expr);
    let error = CssSelector::syntax_error(selector.as_str()?)?;
    Some(OxcDiagnostic::error(error).with_label(expr.span()))
}

/// ngtsc's `selector` check at the end of `extractDirectiveMetadata`, which
/// both `@Component` and `@Directive` run: a `selector` property that isn't
/// a string (`createValueHasWrongTypeError`). An empty one errors only on a
/// directive (DIRECTIVE_MISSING_SELECTOR) — a component's `defaultSelector`
/// (its element name) fills in instead.
fn directive_selector_error<'a>(
    config: Option<&'a ObjectExpression<'a>>,
    decorator_name: &str,
    class_name: &str,
    evaluator: &Evaluator<'_, 'a>,
    consts: &StringConsts<'a>,
) -> Option<FatalError> {
    let expr = config.and_then(|config| config_property(config, "selector"))?;
    let resolved = evaluator.evaluate(expr);
    // oxc's selector parser can't read a lone surrogate (`'[a\uD800]'`), so
    // such a selector stays an unreadable value rather than matching nothing.
    let readable = match &resolved {
        Value::String(selector) if !has_lone_surrogate(selector) => Some(selector),
        _ => None,
    };
    let Some(selector) = readable else {
        let unreadable = Value::beyond_limits();
        let value = if matches!(resolved, Value::String(_)) { &unreadable } else { &resolved };
        let subject = format!("@{decorator_name}.selector");
        let message = || "selector must be a string".to_string();
        let error = value_error(&subject, message, value, expr.span(), consts)?;
        return Some(error.traced(&resolved, expr, evaluator));
    };
    if selector.is_empty() && decorator_name == "Directive" {
        return Some(FatalError::new(
            ErrorCode::DirectiveMissingSelector,
            format!("Directive {class_name} has no selector, please add it!"),
            expr.span(),
        ));
    }
    None
}

/// The error for a `standalone` or `signals` flag that isn't a boolean, which
/// ngtsc reads at the end of `extractDirectiveMetadata`, after the constructor.
pub fn directive_flag_error<'a>(
    class: &'a Class<'a>,
    consts: &StringConsts<'a>,
    angular_version: Option<AngularVersion>,
) -> Option<OxcDiagnostic> {
    let (config, decorator_name) = angular_decorator_config(class, consts)?;
    let config = config?;
    // Versions that don't read `signals` don't check it either.
    let signals = angular_version.is_some_and(|v| v.reads_signals_flag()).then_some("signals");
    std::iter::once("standalone").chain(signals).find_map(|name| {
        let expr = config_property(config, name)?;
        let value = evaluate_boolean(expr, consts).err()?;
        let subject = format!("@{decorator_name}.{name}");
        let message = || format!("{name} flag must be a boolean");
        let error = value_error(&subject, message, &value, expr.span(), consts)?;
        Some(error.traced(&value, expr, &Evaluator::new(consts)).into())
    })
}

/// The `styles` error a `@Component` reports, evaluated lazily like the other
/// decorator checks.
///
/// Kept out of [`decorator_io_errors`] on purpose: ngtsc reads `styles` in the
/// component handler, after `extractDirectiveMetadata` has already thrown for
/// the io, query, selector and constructor-parameter checks, so this error
/// must only surface when those pass.
pub fn styles_error<'a>(class: &'a Class<'a>, consts: &StringConsts<'a>) -> Option<OxcDiagnostic> {
    let (config, decorator_name) = angular_decorator_config(class, consts)?;
    let expr = config
        .filter(|_| decorator_name == "Component")
        .and_then(|config| config_property(config, "styles"))?;
    evaluate_styles(expr, consts).err().map(OxcDiagnostic::from)
}

/// ngtsc's `parseDirectiveStyles`: the `styles` of a `@Component`, evaluated
/// statically. A string is one style, and every entry of an array must be a
/// string (`isStringArrayOrDie`). Anything else is ngtsc's error for it, or it
/// isn't known (see [`binding_error`]).
pub(crate) fn evaluate_styles<'a>(
    expr: &'a Expression<'a>,
    consts: &StringConsts<'a>,
) -> Result<std::vec::Vec<String>, FatalError> {
    const SUBJECT: &str = "@Component.styles";
    let evaluator = Evaluator::new(consts);
    match evaluator.evaluate(expr) {
        Value::String(style) => Ok(vec![style]),
        Value::Array(entries) => entries
            .into_iter()
            .enumerate()
            .filter_map(|(position, entry)| match entry {
                Value::String(style) => Some(Ok(style)),
                entry => binding_error(
                    SUBJECT,
                    || format!("Failed to resolve styles at position {position} to a string"),
                    &entry,
                    expr.span(),
                    consts,
                )
                .map(|error| {
                    Err(error.traced_part(&entry, expr, &[&position.to_string()], &evaluator))
                }),
            })
            .collect(),
        value => binding_error(
            SUBJECT,
            || format!("Failed to resolve {SUBJECT} to a string or an array of strings"),
            &value,
            expr.span(),
            consts,
        )
        .map_or_else(
            || Ok(std::vec::Vec::new()),
            |error| Err(error.traced(&value, expr, &evaluator)),
        ),
    }
}

/// The name upstream sees for a `@angular/core` decorator (`dec.import?.name
/// ?? dec.name`): the imported name for an aliased import (`@Inj(...)` for
/// `import { Inject as Inj }` is `Inject`), the member name for a namespace
/// import (`@core.Inject()`), the local name otherwise.
fn angular_decorator_name<'a>(decorator: &'a Decorator<'a>, consts: &StringConsts<'a>) -> &'a str {
    let callee = match &decorator.expression {
        Expression::CallExpression(call) => &call.callee,
        expr => expr,
    };
    match callee {
        Expression::Identifier(id) => consts
            .scope()
            .import(&id.name)
            .and_then(|import| import.imported)
            // A default import has no imported name upstream
            // (`getExportedName` falls back to the local identifier).
            .filter(|name| *name != "default")
            .unwrap_or(id.name.as_str()),
        Expression::StaticMemberExpression(m) => m.property.name.as_str(),
        _ => "",
    }
}

/// The first error ngtsc's `getConstructorDependencies` (`di.ts`) raises for a
/// class's constructor parameters: `@Inject()` / `@Attribute()` with anything
/// but one argument (`DECORATOR_ARITY_WRONG`), or another `@angular/core`
/// decorator on a parameter (`Unexpected decorator X on parameter.`).
///
/// Runs for every class a DI handler compiles — `@Component`, `@Directive`,
/// `@Pipe`, `@NgModule` and `@Injectable` all call it — after the io/query
/// checks, which is where it sits inside `extractDirectiveMetadata`.
/// `getConstructorDependencies` only sees the constructor's parameters, so
/// decorators on other parameters are not checked.
pub fn param_decorator_errors<'a>(
    class: &'a Class<'a>,
    consts: &StringConsts<'a>,
) -> std::vec::Vec<OxcDiagnostic> {
    // Not a class any DI handler compiles: per-class analysis never looks
    // at its parameters. (Upstream's `InjectableClassRegistry` can still
    // reach undecorated provider/base classes through `getConstructorDependencies`;
    // oxc has no equivalent registry checks.)
    if !class.decorators.iter().any(|d| super::angular_class_decorator(d, consts).is_some()) {
        return std::vec::Vec::new();
    }

    crate::util::find_constructor(class)
        .into_iter()
        .flat_map(|ctor| crate::util::ctor_params(&ctor.value.params))
        .flat_map(|param| param.decorators.iter())
        .filter(|d| super::is_angular_core_decorator(d, Some(consts)))
        .find_map(|decorator| {
            let args: Option<&oxc_allocator::Vec<'_, Argument<'_>>> = match &decorator.expression {
                Expression::CallExpression(call) => Some(&call.arguments),
                _ => None,
            };
            let error = match angular_decorator_name(decorator, consts) {
                name @ ("Inject" | "Attribute") => args.is_none_or(|a| a.len() != 1).then(|| {
                    ng_error(
                        ErrorCode::DecoratorArityWrong,
                        format!("Unexpected number of arguments to @{name}()."),
                    )
                }),
                "Optional" | "Self" | "SkipSelf" | "Host" => None,
                name => Some(ng_error(
                    ErrorCode::DecoratorUnexpected,
                    format!("Unexpected decorator {name} on parameter."),
                )),
            };
            error.map(|error| error.with_label(decorator.span))
        })
        .into_iter()
        .collect()
}

/// ngtsc's NG2003 (`createUnsuitableInjectionTokenError` in `di.ts`): the
/// first constructor parameter with no DI token, for a class whose deps
/// must be valid. That is a `@Component`, a `@Directive` with a `selector`,
/// a `@Pipe` or an `@NgModule`. A directive without a selector keeps
/// `ɵɵinvalidFactory()`. An `@Injectable` is checked by
/// [`injectable_param_token_error`], under `strictInjectionParameters` only.
///
/// A parameter has a token when it has `@Inject(x)` or `@Attribute(x)`, or
/// when its type has a value (`typeToValue`). Only what this file shows is
/// checked: an import is assumed to have a value unless it is type-only.
/// Run it only when [`param_decorator_errors`] found nothing: ngtsc throws
/// those while it reads the parameters, before this check.
pub fn param_token_error<'a>(
    class: &'a Class<'a>,
    import_map: &crate::component::ImportMap<'a>,
    consts: &StringConsts<'a>,
) -> Option<OxcDiagnostic> {
    if !requires_valid_ctor_deps(class, consts) {
        return None;
    }
    first_missing_token(class, import_map, consts, None)
}

/// What the `strictInjectionParameters` checks read from the whole file: its
/// scoping, to resolve a name where it is written, and its class
/// declarations, top-level and nested.
#[derive(Clone, Copy)]
pub struct StrictScope<'s, 'a> {
    /// The scoping of the program the classes belong to.
    pub scoping: &'s oxc_semantic::Scoping,
    /// Every class declaration of the file ([`crate::util::declared_classes`]).
    pub classes: &'s [&'a Class<'a>],
    /// The body scopes of the namespaces declared in more than one block
    /// ([`merged_namespace_scopes`]).
    pub merged_namespaces: &'s rustc_hash::FxHashSet<oxc_syntax::scope::ScopeId>,
}

impl StrictScope<'_, '_> {
    /// Whether `class` is inside a namespace declared in more than one block.
    /// TypeScript merges the blocks: a name one block exports is in scope in
    /// the others (after `namespace NS { export class Partial {} }`,
    /// `Partial` in a second `namespace NS {}` is that class). oxc's scoping
    /// binds each block on its own, so no name read there can be resolved
    /// with confidence.
    fn in_merged_namespace(&self, class: &Class<'_>) -> bool {
        !self.merged_namespaces.is_empty()
            && class.scope_id.get().is_some_and(|scope| {
                self.scoping.scope_ancestors(scope).any(|s| self.merged_namespaces.contains(&s))
            })
    }
}

/// The body scopes of the namespaces of `program` whose name another
/// namespace declaration in the same scope also declares (`namespace NS {}`
/// twice, or `namespace NS.A {}` and `namespace NS {}`).
pub(crate) fn merged_namespace_scopes(
    program: &Program<'_>,
    scoping: &oxc_semantic::Scoping,
) -> rustc_hash::FxHashSet<oxc_syntax::scope::ScopeId> {
    use oxc_ast_visit::Visit;
    use oxc_syntax::scope::ScopeId;
    struct Collect<'s, 'a> {
        scoping: &'s oxc_semantic::Scoping,
        /// `(declaring scope, name)` -> the body scopes.
        found: rustc_hash::FxHashMap<(Option<ScopeId>, &'a str), std::vec::Vec<ScopeId>>,
    }
    impl<'a> Visit<'a> for Collect<'_, 'a> {
        fn visit_ts_namespace_declaration(
            &mut self,
            it: &oxc_ast::ast::TSNamespaceDeclaration<'a>,
        ) {
            if let Some(body) = it.scope_id.get() {
                let parent = self.scoping.scope_parent_id(body);
                self.found.entry((parent, it.id.name.as_str())).or_default().push(body);
            }
            oxc_ast_visit::walk::walk_ts_namespace_declaration(self, it);
        }
    }
    let mut collect = Collect { scoping, found: rustc_hash::FxHashMap::default() };
    collect.visit_program(program);
    collect.found.into_values().filter(|bodies| bodies.len() > 1).flatten().collect()
}

/// NG2003 from ngtsc's `InjectableDecoratorHandler` with
/// `strictInjectionParameters` (`extractInjectableCtorDeps` in
/// `injectable.ts`): it checks a concrete class's constructor for
/// `@Injectable()`, and for `@Injectable({...})` unless the object has a
/// `useValue`, `useExisting`, `useClass` or `useFactory` key. This is on top
/// of [`param_token_error`]: a pipe or component that is also an
/// `@Injectable()` gets the error twice, as in ngtsc. Same logic in
/// @angular/compiler-cli 17.0.0, 19.2.0 and 22.3.0.
///
/// Run it only when [`param_decorator_errors`] found nothing, but whatever
/// the other decorators' errors: each handler checks on its own.
///
/// A global with no runtime value (`Partial`, `Intl.DateTimeFormatOptions`,
/// see `component::lib_type_names`) has no token either, when nothing where
/// the type is written binds its name as a type (`scope`).
pub fn injectable_param_token_error<'a>(
    class: &'a Class<'a>,
    import_map: &crate::component::ImportMap<'a>,
    consts: &StringConsts<'a>,
    scope: StrictScope<'_, 'a>,
) -> Option<OxcDiagnostic> {
    if class.r#abstract {
        return None;
    }
    let decorator = super::find_angular_class_decorator(&class.decorators, "Injectable", consts)?;
    if injectable_requires_valid_ctor(decorator) != Some(true) {
        return None;
    }
    first_missing_token(class, import_map, consts, Some(scope))
}

/// How ngtsc's `@Injectable` handler reads the decorator: `None` when it
/// rejects it before reading the constructor, else whether the metadata
/// needs a valid constructor (`requiresValidCtor`: no `useValue`,
/// `useExisting`, `useClass` or `useFactory` key).
pub fn injectable_requires_valid_ctor(decorator: &Decorator<'_>) -> Option<bool> {
    // `@Injectable` without a call is its own error.
    let Expression::CallExpression(call) = &decorator.expression else { return None };
    match call.arguments.as_slice() {
        [] => Some(true),
        // Anything but an object literal (even in parentheses) is NG1001,
        // thrown before the constructor is read.
        [Argument::ObjectExpression(config)] => Some(!config.properties.iter().any(|prop| {
            // Like `reflectObjectLiteral`: plain, quoted and shorthand
            // properties only; not methods, accessors, computed keys or spreads.
            let ObjectPropertyKind::ObjectProperty(prop) = prop else { return false };
            ["useValue", "useExisting", "useClass", "useFactory"]
                .iter()
                .any(|name| prop.key.is_specific_literal_name(name))
        })),
        _ => None,
    }
}

/// The errors of ngtsc's `checkInheritanceOfInjectable`
/// (annotations/common/src/diagnostics.ts) for a class with no constructor of
/// its own, whose base has one with parameters:
///
/// - NG2006 when the base has no Angular decorator, so no `ɵfac` to call.
/// - NG2016 when the base is decorated and a parameter has no DI token. That's
///   for a concrete class under `strictInjectionParameters` only (`strict`).
///
/// ngtsc checks a `@Component` or `@Directive` (not `jit: true`), then an
/// `@Injectable` whose metadata needs a valid constructor; not a `@Pipe` or
/// `@NgModule`. A class with both a component and an injectable decorator gets
/// both errors. `injectable_only` checks the `@Injectable` alone (a class oxc
/// keeps as is, or one whose component or directive metadata has an error).
/// Same logic in @angular/compiler-cli 19.2.15, 20.3.15, 21.2.27 and 22.3.0.
///
/// Each handler reads only the first decorator of its kind, as ngtsc's
/// `findAngularDecorator` does.
///
/// `inherited` finds the constructor (see [`inherited_ctor`]): it only runs for
/// a class these checks are about.
pub fn inherited_ctor_errors<'a>(
    class: &'a Class<'a>,
    consts: &StringConsts<'a>,
    strict: bool,
    injectable_only: bool,
    inherited: impl FnOnce() -> Option<InheritedCtor>,
) -> std::vec::Vec<OxcDiagnostic> {
    let mut errors = std::vec::Vec::new();
    let Some(id) = class.id.as_ref() else { return errors };
    if class.heritage.is_none() || crate::util::find_constructor(class).is_some() {
        return errors;
    }
    let mut kinds = std::vec::Vec::new();
    if !injectable_only {
        for (name, kind) in [("Component", "component"), ("Directive", "directive")] {
            let Some(decorator) =
                super::find_angular_class_decorator(&class.decorators, name, consts)
            else {
                continue;
            };
            // A `jit` key skips the analysis, and a bad argument fails it:
            // nothing is resolved either way.
            let Ok(config) = decorator_args(decorator) else { continue };
            if config.is_some_and(|config| config_property(config, "jit").is_some()) {
                continue;
            }
            kinds.push(kind);
        }
    }
    if super::find_angular_class_decorator(&class.decorators, "Injectable", consts)
        .is_some_and(|d| injectable_requires_valid_ctor(d) == Some(true))
    {
        kinds.push("injectable");
    }
    if kinds.is_empty() {
        return errors;
    }
    let Some(ctor) = inherited() else { return errors };
    if ctor.kind == CtorKind::Circular {
        errors.push(ctor.circular_error(id.span));
        return errors;
    }
    let (name, base_name) = (id.name.as_str(), &ctor.class_name);
    for kind in kinds {
        let (code, message) = match ctor.kind {
            CtorKind::Undecorated => (
                ErrorCode::DirectiveInheritsUndecoratedCtor,
                format!(
                    "The {kind} {name} inherits its constructor from {base_name}, but the latter \
                     does not have an Angular decorator of its own. Dependency injection will not \
                     be able to resolve the parameters of {base_name}'s constructor. Either add a \
                     @{} decorator to {base_name}, or add an explicit constructor to {name}.",
                    if kind == "injectable" { "Injectable" } else { "Directive" }
                ),
            ),
            CtorKind::Invalid if strict && !class.r#abstract => (
                ErrorCode::InjectableInheritsInvalidConstructor,
                format!(
                    "The {kind} {name} inherits its constructor from {base_name}, but the latter \
                     has a constructor parameter that is not compatible with dependency injection. \
                     Either add an explicit constructor to {name} or change {base_name}'s \
                     constructor to use parameters that are valid for DI."
                ),
            ),
            _ => break,
        };
        errors.push(ng_error(code, message).with_label(id.span));
    }
    errors
}

/// How many `extends` clauses the walk of [`inherited_ctor`] reads, across all files: a
/// bound for `class A extends B {} class B extends A {}`.
const MAX_BASE_STEPS: u32 = 64;

/// A base class that an `extends` clause reads from another module, for the
/// walk of [`inherited_ctor`] to go on in the file that declares it.
#[derive(Debug, Clone)]
#[cfg_attr(not(feature = "cross_file_elision"), expect(dead_code))]
pub struct ImportedBase {
    /// The module specifier, as the file with the `extends` clause writes it.
    pub module: std::string::String,
    /// The export of the module (`"default"` for a default import), then
    /// the members read off it: `["Base"]` for `import {Base}` and for
    /// `ns.Base` of `import * as ns`, `["nsx", "Base"]` for `nsx.Base` of
    /// `import {nsx}` (an `export * as nsx`).
    pub path: std::vec::Vec<std::string::String>,
    /// The `extends` clauses the walk may still read (see [`MAX_BASE_STEPS`]).
    pub steps_left: u32,
}

/// The constructor a class inherits.
#[derive(Debug, Clone)]
pub struct InheritedCtor {
    /// The class that declares it.
    pub class_name: std::string::String,
    pub kind: CtorKind,
}

impl InheritedCtor {
    /// TypeScript's TS2506 for the bases of the class at `span`, which lead back to
    /// [`Self::class_name`]: ngtsc follows them forever.
    #[cold]
    pub fn circular_error(&self, span: Span) -> OxcDiagnostic {
        OxcDiagnostic::error(format!(
            "'{}' is referenced directly or indirectly in its own base expression.",
            self.class_name
        ))
        .with_label(span)
    }
}

/// What ngtsc's checks need of an inherited constructor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CtorKind {
    /// It has no parameters.
    Empty,
    /// It has parameters, and the class has no Angular decorator.
    Undecorated,
    /// It has parameters, and the class has an Angular decorator.
    Decorated,
    /// Like `Decorated`, and a parameter has no DI token: ngtsc's
    /// `InjectableClassRegistry` holds the class with `ctorDeps: 'invalid'`.
    Invalid,
    /// There is none: the class extends itself, directly or through others.
    Circular,
}

/// The file the walk of [`inherited_ctor`] is in.
#[derive(Clone, Copy)]
pub struct CtorScope<'s, 'a> {
    pub consts: &'s StringConsts<'a>,
    /// To resolve names where they are written, and to tell
    /// [`CtorKind::Invalid`]: only the classes and `const`s at the top level of
    /// the file are followed without it.
    pub full: Option<(&'s crate::component::ImportMap<'a>, StrictScope<'s, 'a>)>,
}

/// The first constructor above `class`, of the class its `extends` clause names
/// or that one's bases (ngtsc's `findInheritedCtor`): only called for a class
/// without one. A base imported from another module is handed to `imported`.
pub fn inherited_ctor<'a>(
    class: &'a Class<'a>,
    scope: CtorScope<'_, 'a>,
    imported: &dyn Fn(ImportedBase) -> Option<InheritedCtor>,
) -> Option<InheritedCtor> {
    first_ctor(class, scope, imported, MAX_BASE_STEPS)
}

/// The first constructor from `start` up its bases: `start` itself counts, for
/// the walk that goes on at an imported base in the base's file. At most
/// `steps` `extends` clauses are read.
pub fn first_ctor<'a>(
    start: &'a Class<'a>,
    scope: CtorScope<'_, 'a>,
    imported: &dyn Fn(ImportedBase) -> Option<InheritedCtor>,
    steps: u32,
) -> Option<InheritedCtor> {
    let consts = scope.consts;
    let evaluator = Evaluator::new(consts);
    // In a declaration file, no constructor has a body.
    let is_declaration_file =
        consts.program().is_some_and(|program| program.source_type.is_typescript_definition());
    let find_ctor = |class: &'a Class<'a>| {
        if is_declaration_file {
            class.body.body.iter().find_map(|element| match element {
                ClassElement::MethodDefinition(method) if method.kind.is_constructor() => {
                    Some(&**method)
                }
                _ => None,
            })
        } else {
            crate::util::find_constructor(class)
        }
    };
    let mut current = start;
    let mut steps_left = steps;
    let ctor = loop {
        if let Some(ctor) = find_ctor(current) {
            break ctor;
        }
        let base = |class| base_class(class, &evaluator, consts, scope.full.map(|(_, s)| s));
        let Some(steps) = steps_left.checked_sub(1) else {
            return circular_base(current, &base);
        };
        steps_left = steps;
        // `readBaseClass`: anything but a class stops the walk.
        match base(current)? {
            BaseClass::Local(base) => current = base,
            BaseClass::Imported { module, path } => {
                return imported(ImportedBase { module, path, steps_left });
            }
        }
    };
    let params = &ctor.value.params;
    let kind = if params.items.is_empty() && params.rest.is_none() {
        CtorKind::Empty
    } else if !registers_injectable(current, consts) {
        CtorKind::Undecorated
    } else if let Some((import_map, scope)) = scope.full
        && has_invalid_ctor(current, import_map, consts, scope)
    {
        CtorKind::Invalid
    } else {
        CtorKind::Decorated
    };
    Some(InheritedCtor { class_name: current.id.as_ref()?.name.to_string(), kind })
}

/// The class that the bases of `start` in its file lead to twice.
#[cold]
fn circular_base<'a>(
    start: &'a Class<'a>,
    base: &dyn Fn(&'a Class<'a>) -> Option<BaseClass<'a>>,
) -> Option<InheritedCtor> {
    let mut seen = rustc_hash::FxHashSet::default();
    let mut current = start;
    while seen.insert(std::ptr::from_ref(current)) {
        let Some(BaseClass::Local(base)) = base(current) else { return None };
        current = base;
    }
    let class_name = current.id.as_ref()?.name.to_string();
    Some(InheritedCtor { class_name, kind: CtorKind::Circular })
}

/// Whether ngtsc has the constructor of `class` in its
/// `InjectableClassRegistry`: a class with an Angular decorator, except
/// `@Service` and one that `jit: true` keeps from being analyzed, or a class
/// with a static `ɵprov` or `ɵfac`. A decorator with an error registers nothing
/// (see [`FailedClasses`], which has none of another file: there, only an
/// error of its arguments counts).
pub fn registers_injectable<'a>(class: &'a Class<'a>, consts: &StringConsts<'a>) -> bool {
    use crate::component::{has_wrong_arguments, primary_decorator};
    let failed = consts.failed_classes();
    let is_registered = |decorator: &'a Decorator<'a>| {
        let name = super::angular_class_decorator(decorator, consts);
        if name.is_some_and(|name| has_wrong_arguments(name, decorator)) {
            return false;
        }
        match name {
            Some("Component" | "Directive" | "NgModule") => {
                !failed.primary.contains(&class.span)
                    && class_decorator_config(decorator)
                        .is_none_or(|config| config_property(config, "jit").is_none())
            }
            Some("Pipe") => !failed.primary.contains(&class.span),
            Some("Injectable") => !failed.injectable.contains(&class.span),
            name => name.is_some(),
        }
    };
    class.decorators.iter().any(is_registered) && primary_decorator(class, consts).is_ok()
        || has_injectable_fields(class)
}

/// ngtsc's `hasInjectableFields`.
fn has_injectable_fields(class: &Class<'_>) -> bool {
    class.body.body.iter().any(|element| {
        element.r#static()
            && element.static_name().is_some_and(|name| name == "ɵprov" || name == "ɵfac")
    })
}

/// What an `extends` clause names (see [`base_class`]).
enum BaseClass<'a> {
    /// A class declared in this file.
    Local(&'a Class<'a>),
    /// A binding imported from another module (see [`ImportedBase`]).
    Imported { module: std::string::String, path: std::vec::Vec<std::string::String> },
}

/// The class declaration of this file that the `extends` clause of `class`
/// names, with names resolved where they are written, or the import it
/// reads. A name bound in a function, block or namespace counts when it is
/// a class declared there; any other such binding (a parameter, a local
/// `const`) is not followed. Otherwise the clause only reads top-level or
/// global names, and the evaluator resolves it (a top-level class, a
/// top-level `const` alias, an import or a member of a namespace import).
/// Nothing is followed from a namespace declared in more than one block
/// (see [`StrictScope::in_merged_namespace`]).
fn base_class<'a>(
    class: &'a Class<'a>,
    evaluator: &Evaluator<'_, 'a>,
    consts: &StringConsts<'a>,
    scope: Option<StrictScope<'_, 'a>>,
) -> Option<BaseClass<'a>> {
    use oxc_ast_visit::Visit;
    struct NestedRead<'s> {
        scoping: &'s oxc_semantic::Scoping,
        found: bool,
    }
    impl<'a> Visit<'a> for NestedRead<'_> {
        fn visit_identifier_reference(&mut self, it: &oxc_ast::ast::IdentifierReference<'a>) {
            let scoping = self.scoping;
            let symbol = it.reference_id.get().and_then(|id| scoping.get_reference(id).symbol_id());
            if symbol
                .is_some_and(|symbol| scoping.symbol_scope_id(symbol) != scoping.root_scope_id())
            {
                self.found = true;
            }
        }
    }

    let expr = &class.heritage.as_ref()?.expression;
    let of_value = || base_of_value(evaluator.evaluate(expr), BaseRef::Expr(expr), consts.scope());
    let Some(scope) = scope else { return of_value() };
    if scope.in_merged_namespace(class) {
        return None;
    }
    let scoping = scope.scoping;
    if let Expression::Identifier(id) = expr.without_parentheses()
        && let Some(symbol) =
            id.reference_id.get().and_then(|id| scoping.get_reference(id).symbol_id())
        && scoping.symbol_scope_id(symbol) != scoping.root_scope_id()
    {
        return scope
            .classes
            .iter()
            .copied()
            .find(|class| class.id.as_ref().and_then(|id| id.symbol_id.get()) == Some(symbol))
            .map(BaseClass::Local);
    }
    let mut reads = NestedRead { scoping, found: false };
    reads.visit_expression(expr);
    if reads.found {
        return None;
    }
    of_value()
}

/// A base class reference as written: the expression of an `extends`
/// clause, or a top-level variable of the file.
#[derive(Clone, Copy)]
enum BaseRef<'a> {
    Expr(&'a Expression<'a>),
    #[cfg(feature = "cross_file_elision")]
    Name(&'a str),
}

/// What a base class reference evaluates to (see [`base_class`]): a class of
/// this file, or an import. `written` is the reference evaluated, read for
/// a member of an import.
fn base_of_value<'a>(
    value: Value<'a>,
    written: BaseRef<'a>,
    file: &FileScope<'a>,
) -> Option<BaseClass<'a>> {
    match value {
        Value::Reference { kind: RefKind::Class(base), .. } => Some(BaseClass::Local(base)),
        // `Base` of `import {Base}` (or `import Base`), also through a
        // `const` alias.
        Value::Reference {
            kind: RefKind::Import { local: Some(local), namespace: None, .. },
            ..
        } => {
            let import = file.import(local)?;
            Some(BaseClass::Imported {
                module: import.module.to_string(),
                path: vec![import.imported?.to_string()],
            })
        }
        // `ns.Base` of `import * as ns`.
        Value::Reference {
            name,
            kind: RefKind::Import { local: None, namespace: Some(namespace), .. },
        } => Some(BaseClass::Imported {
            module: file.import(namespace)?.module.to_string(),
            path: vec![name],
        }),
        // A member read off an import (`nsx.Base` of `import {nsx}`,
        // `m.nsx.Base` of `import * as m`), also through `const` aliases.
        value if value.is_import() => imported_member_path(written, file),
        _ => None,
    }
}

/// [`first_ctor`] for the class the top-level variable `name` of the file is an
/// alias of: a class of the file (`const Alias = Base`) or an import. Reading
/// the alias takes a step. The walk goes on here in the file that exports an
/// imported base under such a name.
#[cfg(feature = "cross_file_elision")]
pub fn first_ctor_of_alias<'a>(
    name: &'a str,
    scope: CtorScope<'_, 'a>,
    imported: &dyn Fn(ImportedBase) -> Option<InheritedCtor>,
    steps: u32,
) -> Option<InheritedCtor> {
    let steps_left = steps.checked_sub(1)?;
    let consts = scope.consts;
    match base_of_value(
        Evaluator::new(consts).evaluate_name(name),
        BaseRef::Name(name),
        consts.scope(),
    )? {
        BaseClass::Local(class) => first_ctor(class, scope, imported, steps_left),
        BaseClass::Imported { module, path } => imported(ImportedBase { module, path, steps_left }),
    }
}

/// The import and member path of `written`, a chain of static member reads
/// (`a.b.c`) off a top-level import binding `a`: for `import {a}` (or a
/// default import), the export then the members; for `import * as a`, the
/// members. A top-level variable on the way stands for its initializer, as
/// the evaluator reads it: `const A = nsx.Base` then `A`, `const N = nsx`
/// then `N.Base`.
fn imported_member_path<'a>(written: BaseRef<'a>, file: &FileScope<'a>) -> Option<BaseClass<'a>> {
    let mut members = std::vec::Vec::new();
    let mut current = match written {
        BaseRef::Expr(expr) => expr,
        #[cfg(feature = "cross_file_elision")]
        BaseRef::Name(name) => file.initializer(name)?,
    };
    // A bound for `const A = B.x, B = A.y`.
    for _ in 0..MAX_BASE_STEPS {
        match current.without_parentheses() {
            Expression::StaticMemberExpression(member) if !member.optional => {
                members.push(member.property.name.to_string());
                current = &member.object;
            }
            Expression::Identifier(id) => match file.import(&id.name) {
                Some(import) => {
                    members.extend(import.imported.map(str::to_string));
                    if members.is_empty() {
                        return None;
                    }
                    members.reverse();
                    return Some(BaseClass::Imported {
                        module: import.module.to_string(),
                        path: members,
                    });
                }
                None => current = file.initializer(&id.name)?,
            },
            _ => return None,
        }
    }
    None
}

/// Whether ngtsc has `class` as an injectable whose constructor cannot be
/// injected: `injectableMeta.ctorDeps` is `'invalid'`.
pub fn has_invalid_ctor<'a>(
    class: &'a Class<'a>,
    import_map: &crate::component::ImportMap<'a>,
    consts: &StringConsts<'a>,
    scope: StrictScope<'_, 'a>,
) -> bool {
    registers_invalid_ctor(class, consts)
        // Parameter decorator errors fail the class's analysis.
        && param_decorator_errors(class, consts).is_empty()
        && first_missing_token(class, import_map, consts, Some(scope)).is_some()
}

/// Whether ngtsc registers `class`, whose constructor has a parameter with
/// no DI token, as an injectable with `ctorDeps: 'invalid'` (with
/// `strictInjectionParameters` on). A handler that validates the deps (a
/// `@Component`, `@Pipe`, `@NgModule`, `@Directive` with a selector, or a
/// concrete `@Injectable` that needs a valid constructor) fails and does
/// not register it; `jit: true` registers nothing. Otherwise a selectorless
/// `@Directive` or another `@Injectable` registers it, and
/// `getInjectableMeta` also takes a class with a static `ɵprov` or `ɵfac`.
///
/// Each handler reads only the first decorator of its kind.
fn registers_invalid_ctor<'a>(class: &'a Class<'a>, consts: &StringConsts<'a>) -> bool {
    let first = |name| super::find_angular_class_decorator(&class.decorators, name, consts);
    let lenient_injectable = first("Injectable").is_some_and(|decorator| {
        injectable_requires_valid_ctor(decorator)
            .is_some_and(|requires| class.r#abstract || !requires)
    });
    let lenient_directive = first("Directive").is_some_and(|decorator| {
        decorator_args(decorator).is_ok_and(|config| {
            config.is_none_or(|config| {
                config_property(config, "selector").is_none()
                    && config_property(config, "jit").is_none()
            })
        })
    });
    lenient_injectable || lenient_directive || has_injectable_fields(class)
}

/// A class decorator's argument, as `@Directive`, `@Component`, `@Pipe` and
/// `@NgModule` read it (ngtsc's `unwrapExpression`): `Ok(None)` for no
/// argument, `Ok(Some(config))` for an object literal (in `(...)` or `as`
/// too), `Err(())` for anything else or no call.
pub fn decorator_args<'a>(
    decorator: &'a Decorator<'a>,
) -> Result<Option<&'a ObjectExpression<'a>>, ()> {
    let Expression::CallExpression(call) = &decorator.expression else { return Err(()) };
    if call.arguments.is_empty() {
        return Ok(None);
    }
    class_decorator_config(decorator).map(Some).ok_or(())
}

/// The object literal a class decorator is called with, as ngtsc's handlers of
/// `@Component`, `@Directive`, `@Pipe` and `@NgModule` read it: in parentheses
/// or an `as` cast too (`unwrapExpression`).
pub fn class_decorator_config<'a>(
    decorator: &'a Decorator<'a>,
) -> Option<&'a ObjectExpression<'a>> {
    let Expression::CallExpression(call) = &decorator.expression else { return None };
    match unwrap_expression(call.arguments.first()?.as_expression()?) {
        Expression::ObjectExpression(config) => Some(config),
        _ => None,
    }
}

/// NG2003 for the first constructor parameter of `class` with no DI token.
/// With the file's scoping (`scope`), names are resolved where they are
/// written and a global with no runtime value counts too (see
/// [`missing_token`]).
fn first_missing_token<'a>(
    class: &'a Class<'a>,
    import_map: &crate::component::ImportMap<'a>,
    consts: &StringConsts<'a>,
    scope: Option<StrictScope<'_, 'a>>,
) -> Option<OxcDiagnostic> {
    // ngtsc does not compile a class without a name.
    let class_name = class.id.as_ref()?.name;
    let ctor = crate::util::find_constructor(class)?;
    crate::util::ctor_params(&ctor.value.params).enumerate().find_map(|(index, param)| {
        let (help, hints) = missing_token(class, param, import_map, consts, scope)?;
        let (name, name_span) = match param.pattern {
            BindingPattern::BindingIdentifier(id) => (id.name.to_string(), id.span),
            pattern => (index.to_string(), pattern.span()),
        };
        let diagnostic = ng_error(
            ErrorCode::ParamMissingToken,
            format!("No suitable injection token for parameter '{name}' of class '{class_name}'."),
        )
        .with_help(help)
        .with_label(name_span);
        Some(
            hints
                .into_iter()
                .fold(diagnostic, |d, (span, message)| d.and_label(span.label(message))),
        )
    })
}

/// Whether ngtsc validates `class`'s constructor deps (see
/// [`param_token_error`]). It only reads the first decorator of a kind.
fn requires_valid_ctor_deps<'a>(class: &'a Class<'a>, consts: &StringConsts<'a>) -> bool {
    let first = class.decorators.iter().find_map(|decorator| {
        let kind = super::angular_class_decorator(decorator, consts)?;
        matches!(kind, "Component" | "Directive" | "Pipe" | "NgModule").then_some((kind, decorator))
    });
    first.is_some_and(|(kind, decorator)| {
        // Like ngtsc's `unwrapExpression`: strip `(...)` and `as` only.
        let mut config = match &decorator.expression {
            Expression::CallExpression(call) => {
                call.arguments.first().and_then(Argument::as_expression)
            }
            _ => None,
        };
        while let Some(arg) = config {
            config = match arg {
                Expression::ParenthesizedExpression(e) => Some(&e.expression),
                Expression::TSAsExpression(e) => Some(&e.expression),
                _ => break,
            };
        }
        let config = match config {
            Some(Expression::ObjectExpression(config)) => Some(config.as_ref()),
            _ => None,
        };
        // A `jit` key forces JIT for a component, directive or NgModule, so
        // ngtsc never reads its deps. A pipe has no `jit` option.
        if kind != "Pipe" && config.is_some_and(|c| config_property(c, "jit").is_some()) {
            return false;
        }
        match kind {
            // `extractDirectiveMetadata` validates when `selector` is set. An
            // empty or non-string one is its own error first.
            "Directive" => config.is_some_and(|c| config_property(c, "selector").is_some()),
            _ => true,
        }
    })
}

/// Why `param` has no DI token, as ngtsc's chain message and its hints (the
/// type node, then the declaration or import), or `None` when it has one.
///
/// With the file's scoping (`scope`), the type's name is resolved where it
/// is written. A name bound in a function, block or namespace, or read in a
/// namespace declared in more than one block, is taken as a token: the
/// file's top-level declarations and imports do not tell what it is. A type
/// naming a global with no runtime value (`Partial<T>`,
/// `Intl.DateTimeFormatOptions`) has none, when nothing where it is written
/// binds the name as a type. ngtsc also points at the lib declaration, which
/// is not in this file. Without it (the own constructor of a component,
/// directive with a selector, pipe or NgModule, checked whatever the
/// options) such a type is taken as a token and names are read at the top
/// level.
fn missing_token<'a>(
    class: &Class<'a>,
    param: crate::util::CtorParam<'_, 'a>,
    import_map: &crate::component::ImportMap<'a>,
    consts: &StringConsts<'a>,
    scope: Option<StrictScope<'_, 'a>>,
) -> Option<(&'static str, std::vec::Vec<(Span, &'static str)>)> {
    const INJECT: &str = "Consider using the @Inject decorator to specify an injection token.";
    const UNSUPPORTED: &str = "This type is not supported as injection token.";
    const NO_VALUE: &str =
        "This type does not have a value, so it cannot be used as injection token.";
    const DECLARED: &str = "The type is declared here.";

    // `@Inject(x)` / `@Attribute(x)`: any argument is the token.
    if param.decorators.iter().any(|d| {
        matches!(super::angular_param_decorator(d, Some(consts)), Some("Inject" | "Attribute"))
    }) {
        return None;
    }
    let Some(annotation) = param.type_annotation else {
        return Some((
            "Consider adding a type to the parameter or use the @Inject decorator to specify an injection token.",
            vec![],
        ));
    };
    // `getConstructorParameters` narrows `T | null` to `T` (only a bare
    // `null`, not `(null)`), and `typeToValue` reads a type reference only,
    // not one in parentheses.
    let mut ty = &annotation.type_annotation;
    if let TSType::TSUnionType(union) = ty {
        let mut rest = union.types.iter().filter(|t| !matches!(t, TSType::TSNullKeyword(_)));
        if let (Some(only), None) = (rest.next(), rest.next()) {
            ty = only;
        }
    }
    let TSType::TSTypeReference(reference) = ty else {
        return Some((INJECT, vec![(ty.span(), UNSUPPORTED)]));
    };
    let path = crate::class_metadata::entity_path(&reference.type_name)?;
    let root = path.first()?;
    // `decl` is where the type is declared, when it is in this file.
    let no_value = |decl: Option<Span>| {
        let mut hints = vec![(ty.span(), NO_VALUE)];
        hints.extend(decl.map(|span| (span, DECLARED)));
        Some((INJECT, hints))
    };
    if path.len() == 1
        && let Some(param) = class
            .type_parameters
            .as_ref()
            .and_then(|tp| tp.params.iter().find(|p| p.name.name.as_str() == root.as_str()))
    {
        return no_value(Some(param.span));
    }
    if let Some(scope) = scope
        && (scope.in_merged_namespace(class)
            || (!consts.scope().is_nested()
                && crate::component::type_name_binds_nested(&reference.type_name, scope.scoping)))
    {
        return None;
    }
    if let Some(import) = import_map.get(root) {
        // The declaration is in the other file. `typeToValue` checks for a
        // value declaration before the import clause, so an `import type` of
        // an interface, type alias or `const enum` has no value either.
        if consts.is_imported_const_enum(&path) || consts.is_imported_no_value(&path) {
            return no_value(None);
        }
        if import.is_type_only {
            let mut hints = vec![(
                ty.span(),
                "This type is imported using a type-only import, which prevents it from being usable as an injection token.",
            )];
            hints.extend(
                consts
                    .program()
                    .and_then(|program| type_only_import_span(program, root.as_str()))
                    .map(|span| (span, "The type-only import occurs here.")),
            );
            return Some((
                "Consider changing the type-only import to a regular import, or use the @Inject decorator to specify an injection token.",
                hints,
            ));
        }
        // A type with the name of a namespace import is what the module has
        // as `export =`, of which the import has no name.
        if path.len() == 1 && consts.scope().import(root).is_some_and(|i| i.imported.is_none()) {
            let mut hints = vec![(
                ty.span(),
                "This type corresponds with a namespace, which cannot be used as injection token.",
            )];
            hints.extend(
                consts
                    .program()
                    .and_then(|program| import_clause_span(program, root.as_str()))
                    .map(|span| (span, "The namespace import occurs here.")),
            );
            return Some((INJECT, hints));
        }
        return None;
    }
    let decls = consts.local_decls()?;
    if decls.is_type_only_token(&path, class) || decls.is_const_enum(&path) {
        no_value(consts.scope().home_type(root).filter(|_| path.len() == 1).or_else(|| {
            consts.program().and_then(|program| first_declaration(&program.body, &path))
        }))
    } else if scope.is_some_and(|scope| {
        crate::component::names_lib_type_token(&reference.type_name, &path, consts, scope.scoping)
    }) {
        no_value(None)
    } else {
        None
    }
}

/// The import clause (`Def, * as ns`) that binds `local`.
fn import_clause_span(program: &Program<'_>, local: &str) -> Option<Span> {
    program.body.iter().find_map(|stmt| {
        let Statement::ImportDeclaration(import) = stmt else { return None };
        let specifiers = import.specifiers.as_ref()?;
        let last = specifiers.iter().find(|spec| spec.local().name == local)?;
        Some(Span::new(specifiers.first()?.span().start, last.span().end))
    })
}

/// The node ngtsc's "The type-only import occurs here." points at for the
/// import of `local`: the specifier of `import {type X}`, or the import
/// clause (`type {X}`, `type X`, `type * as X`) of `import type`.
fn type_only_import_span(program: &Program<'_>, local: &str) -> Option<Span> {
    use oxc_ast::ast::ImportDeclarationSpecifier as Spec;
    program.body.iter().find_map(|stmt| {
        let Statement::ImportDeclaration(import) = stmt else { return None };
        let spec = import.specifiers.as_ref()?.iter().find(|spec| spec.local().name == local)?;
        if let Spec::ImportSpecifier(spec) = spec
            && spec.import_kind.is_type()
        {
            return Some(spec.span);
        }
        if !import.import_kind.is_type() {
            return None;
        }
        // The clause runs from `type` to the last binding, or to the brace after it.
        let text = program.source_text;
        let start = skip_trivia(text, import.span.start as usize + "import".len());
        let last = import.specifiers.as_ref()?.last()?;
        let mut end = last.span().end as usize;
        if matches!(last, Spec::ImportSpecifier(_)) {
            end = skip_trivia(text, end);
            if text[end..].starts_with(',') {
                end = skip_trivia(text, end + 1);
            }
            end += "}".len();
        }
        Some(Span::new(start as u32, end as u32))
    })
}

/// The first declaration of the type `path` (`["NS", "I"]`) in `stmts`, as
/// the TypeScript symbol's `declarations[0]`: an interface, type alias, enum
/// or namespace, with its `export` / `declare` modifiers.
fn first_declaration(stmts: &[Statement<'_>], path: &[Ident<'_>]) -> Option<Span> {
    use oxc_ast::ast::ExportDefaultDeclarationKind;
    let (name, rest) = path.split_first()?;
    let name = name.as_str();
    stmts.iter().find_map(|stmt| {
        let (decl, span) = match stmt {
            Statement::ExportDeclaration(export) => (&export.declaration, export.span),
            Statement::ExportDefaultDeclaration(export) => {
                return match &export.declaration {
                    ExportDefaultDeclarationKind::TSInterfaceDeclaration(iface)
                        if rest.is_empty() && iface.id.name == name =>
                    {
                        Some(export.span)
                    }
                    _ => None,
                };
            }
            stmt => (stmt.as_declaration()?, stmt.span()),
        };
        match decl {
            Declaration::TSInterfaceDeclaration(d) if d.id.name == name => {
                rest.is_empty().then_some(span)
            }
            Declaration::TSTypeAliasDeclaration(d) if d.id.name == name => {
                rest.is_empty().then_some(span)
            }
            Declaration::TSEnumDeclaration(d) if d.id.name == name => {
                rest.is_empty().then_some(span)
            }
            Declaration::TSNamespaceDeclaration(d) if d.id.name == name => {
                if rest.is_empty() {
                    Some(span)
                } else {
                    namespace_declaration(&d.body, rest)
                }
            }
            _ => None,
        }
    })
}

/// The first declaration of a type among the statements of a file, with the names of the namespaces
/// that it is in before its own: ngtsc's "The type is declared here." for a type of another file.
pub fn type_declaration(statements: &[Statement<'_>], path: &[&str]) -> Option<Span> {
    let path: std::vec::Vec<Ident<'_>> = path.iter().map(|name| Ident::from(*name)).collect();
    first_declaration(statements, &path)
}

/// [`first_declaration`] inside a namespace body.
fn namespace_declaration(
    body: &oxc_ast::ast::TSNamespaceDeclarationBody<'_>,
    path: &[Ident<'_>],
) -> Option<Span> {
    use oxc_ast::ast::TSNamespaceDeclarationBody as Body;
    match body {
        Body::TSModuleBlock(block) => first_declaration(&block.body, path),
        // `namespace A.B {}`: `B` is the only name declared in `A`.
        Body::TSNamespaceDeclaration(inner) => {
            let (name, rest) = path.split_first()?;
            if inner.id.name != name.as_str() {
                None
            } else if rest.is_empty() {
                Some(inner.span)
            } else {
                namespace_declaration(&inner.body, rest)
            }
        }
    }
}

/// ngtsc's error for the `@Input(...)` decorator of the member `name`
/// (`tryParseInputFieldMapping`): more than one argument, an argument that
/// isn't `null`, a string or an object, or a `transform` it can't use. Options
/// from another module are reported as such (see [`value_error`]).
fn input_decorator_error<'a>(
    decorator: &'a Decorator<'a>,
    name: &str,
    class: &'a Class<'a>,
    consts: &StringConsts<'a>,
    evaluator: &Evaluator<'_, 'a>,
) -> Option<FatalError> {
    // ngtsc names it as it's written: `@In` for `import { Input as In }`.
    let subject = format!("@{}", super::property_decorators::decorator_written_name(decorator));
    if let Some(error) = decorator_arity_error(decorator, &subject) {
        return Some(error);
    }
    // ngtsc evaluates `decorator.args[0]` as an expression; a `...args`
    // spread isn't analyzable, so it hits the wrong-type error.
    if has_spread_argument(decorator) {
        return Some(Value::Dynamic.wrong_type_error(
            &format!("{subject} decorator argument must resolve to a string or an object literal"),
            decorator.span,
            consts.scope(),
        ));
    }
    let written = super::property_decorators::decorator_argument(decorator)?;
    let span = written.span();
    let options = evaluator.evaluate(written);
    // Options (or an alias or `required` flag) that could not be read.
    let unread = std::iter::once(&options).filter(|options| options.is_unread());
    for value in unread.chain(unread_options(&options)) {
        let error = unread_binding_error(&subject, value, span, consts);
        if error.is_some() {
            return error;
        }
    }
    if options.is_unread() {
        return None;
    }
    if !matches!(options, Value::Null | Value::String(_) | Value::Object(_)) {
        let message = || {
            format!("{subject} decorator argument must resolve to a string or an object literal")
        };
        let error = binding_error(&subject, message, &options, decorator.span, consts)?;
        return Some(error.traced(&options, written, evaluator));
    }
    let transform = options.prop("transform")?;
    let error = if is_unread_transform(transform, consts) {
        unread_binding_error(&subject, &transform.value, span, consts)
    } else {
        transform_error(transform, None, name, class, consts, span)
    };
    error.or_else(|| unwritable_transform_error("@Input", name, transform, span, consts))
}

/// Whether a `@X(...)` decorator call's first argument is a spread — the one
/// `Argument` kind that isn't an `Expression`.
fn has_spread_argument(decorator: &Decorator<'_>) -> bool {
    let Expression::CallExpression(call) = &decorator.expression else {
        return false;
    };
    call.arguments.first().is_some_and(|arg| arg.as_expression().is_none())
}

/// ngtsc's error for a member decorator called with more than one argument,
/// named `subject` (`@Input`, or `@In` for `import { Input as In }`).
fn decorator_arity_error(decorator: &Decorator<'_>, subject: &str) -> Option<FatalError> {
    let Expression::CallExpression(call) = &decorator.expression else { return None };
    let count = call.arguments.len();
    (count > 1).then(|| {
        let message = format!("{subject} can have at most one argument, got {count} argument(s)");
        FatalError::new(ErrorCode::DecoratorArityWrong, message, decorator.span)
    })
}

/// ngtsc's error for an `@Output(...)` decorator (`tryParseDecoratorOutput`):
/// more than one argument, or an argument that isn't a string. An argument
/// from another module is reported as such (see [`value_error`]).
fn output_decorator_error<'a>(
    decorator: &'a Decorator<'a>,
    consts: &StringConsts<'a>,
    evaluator: &Evaluator<'_, 'a>,
) -> Option<FatalError> {
    const MESSAGE: &str = "@Output decorator argument must resolve to a string";
    // ngtsc names it `@Output` whatever it's imported as.
    if let Some(error) = decorator_arity_error(decorator, "@Output") {
        return Some(error);
    }
    // Like the `@Input` decorator: a `...args` spread is not analyzable.
    if has_spread_argument(decorator) {
        return Some(Value::Dynamic.wrong_type_error(MESSAGE, decorator.span, consts.scope()));
    }
    let argument = super::property_decorators::decorator_argument(decorator)?;
    match evaluator.evaluate(argument) {
        Value::String(_) => None,
        value if value.is_unread() => {
            unread_binding_error("@Output", &value, argument.span(), consts)
        }
        value => {
            let message = || MESSAGE.to_string();
            let error = binding_error("@Output", message, &value, decorator.span, consts)?;
            Some(error.traced(&value, argument, evaluator))
        }
    }
}

/// An initializer API: its function name and the module exporting it.
pub(crate) type InitializerApi = (&'static str, &'static str);
pub(crate) const INPUT_API: InitializerApi = ("input", CORE);
pub(crate) const MODEL_API: InitializerApi = ("model", CORE);
pub(crate) const OUTPUT_API: InitializerApi = ("output", CORE);
pub(crate) const OUTPUT_FROM_OBSERVABLE_API: InitializerApi =
    ("outputFromObservable", "@angular/core/rxjs-interop");

/// Angular's signal query functions (ngtsc's `QUERY_INITIALIZER_FNS`).
pub(crate) const QUERY_APIS: [InitializerApi; 4] = [
    ("viewChild", CORE),
    ("viewChildren", CORE),
    ("contentChild", CORE),
    ("contentChildren", CORE),
];

/// Whether `value` calls one of `apis` (see [`initializer_api_call`]).
pub(crate) fn is_initializer_api_call(
    value: &Expression<'_>,
    consts: &StringConsts<'_>,
    apis: &[InitializerApi],
) -> bool {
    initializer_api_call(value, Some(consts), apis).is_some()
}

/// The call to one of `apis` that `value` is, looking through `as` and
/// parentheses: the API, whether it's the `.required` form, and the call, which
/// may be an optional one (`input?.(1)`).
/// See [`initializer_api`] for the callees that count.
pub(crate) fn initializer_api_call<'b, 'a>(
    value: &'b Expression<'a>,
    consts: Option<&StringConsts<'_>>,
    apis: &[InitializerApi],
) -> Option<(InitializerApi, bool, &'b CallExpression<'a>)> {
    let version = consts.and_then(StringConsts::angular_version);
    let call = match super::unwrap_initializer_api_expr(value, version) {
        Expression::CallExpression(call) => call,
        Expression::ChainExpression(chain) => match &chain.expression {
            ChainElement::CallExpression(call) => call,
            _ => return None,
        },
        _ => return None,
    };
    let (api, required) = initializer_api(&call.callee, consts, apis)?;
    Some((api, required, call))
}

/// Which of `apis` `callee` is, and whether it's its `.required` form, as
/// ngtsc's `tryParseInitializerApi` recognises them: `f` or `f.required` with
/// `f` imported by name from the API's module (under any alias), or `ns.f` or
/// `ns.f.required` with `ns` a namespace import of it. A function only named
/// like an API (a local one, one from another module, or an undeclared one)
/// isn't one.
///
/// Without the file's imports (`consts` is `None`, for the public extraction
/// functions that aren't given them), `f` and `ns.f` are matched by name.
pub(crate) fn initializer_api(
    callee: &Expression<'_>,
    consts: Option<&StringConsts<'_>>,
    apis: &[InitializerApi],
) -> Option<(InitializerApi, bool)> {
    let scope = consts.map(StringConsts::scope);
    // `f`, imported by name.
    let named = |f: &Expression<'_>| {
        let Expression::Identifier(id) = f else { return None };
        let Some(scope) = scope else {
            return apis.iter().copied().find(|&(name, _)| id.name == name);
        };
        let import = scope.import(&id.name)?;
        apis.iter()
            .copied()
            .find(|&(name, module)| import.imported == Some(name) && import.module == module)
    };
    // `ns.f`, through a namespace import.
    let namespaced = |f: &Expression<'_>| {
        let Expression::StaticMemberExpression(member) = f else { return None };
        let Expression::Identifier(ns) = &member.object else { return None };
        let function = member.property.name.as_str();
        let Some(scope) = scope else {
            return apis.iter().copied().find(|&(name, _)| function == name);
        };
        let import = scope.import(&ns.name).filter(|import| import.imported.is_none())?;
        apis.iter().copied().find(|&(name, module)| function == name && import.module == module)
    };
    if let Some(api) = named(callee).or_else(|| namespaced(callee)) {
        return Some((api, false));
    }
    let Expression::StaticMemberExpression(required) = callee else { return None };
    if required.property.name != "required" {
        return None;
    }
    named(&required.object).or_else(|| namespaced(&required.object)).map(|api| (api, true))
}

/// What a `host` key binds, as Angular's `parseHostBindings` classifies it.
pub(crate) enum HostKey {
    /// `[property]`, `[class.x]`, `[style.x]`, `[attr.x]`
    Property,
    /// `(event)`
    Listener,
    /// `class`
    Class,
    /// `style`
    Style,
    /// Any other key: a static attribute.
    Attribute,
}

impl HostKey {
    /// The kind of `key`, and the part of it that binds.
    ///
    /// Before [`AngularVersion::reports_empty_host_binding_names`], Angular matched
    /// `/^(?:\[([^\]]+)\])|(?:\(([^\)]+)\))$/`: brackets need a name between them, a text after
    /// `[name]` and before `(name)` is ignored, and `[]`, `()` and `((a))` are attributes.
    pub(crate) fn of(key: &str, angular_version: Option<AngularVersion>) -> (Self, &str) {
        if angular_version.is_none_or(|v| v.reports_empty_host_binding_names()) {
            if key.starts_with('[') && key.ends_with(']') {
                return (Self::Property, key);
            } else if key.starts_with('(') && key.ends_with(')') {
                return (Self::Listener, key);
            }
        } else if key.starts_with('[')
            && let Some(end) = key.find(']').filter(|end| *end > 1)
        {
            return (Self::Property, &key[..=end]);
        } else if let Some(inner) = key.strip_suffix(')') {
            let start = inner.rfind(')').map_or(0, |end| end + 1);
            if let Some(open) = inner[start..].find('(').map(|open| start + open)
                && open + 1 < inner.len()
            {
                return (Self::Listener, &key[open..]);
            }
        }
        let kind = match key {
            "class" => Self::Class,
            "style" => Self::Style,
            _ => Self::Attribute,
        };
        (kind, key)
    }
}

/// A `host` metadata value: the string it evaluates to, or, for a plain
/// attribute whose value ngtsc can't evaluate (its `DynamicValue`), the
/// expression ngtsc emits in its place (`WrappedNodeExpr`), as it can be
/// written where the metadata is compiled.
#[derive(Debug, Clone, Copy)]
pub(crate) enum HostValue<'a> {
    String(Ident<'a>),
    Expression(&'a Expression<'a>),
}

impl<'a> HostValue<'a> {
    /// The attribute value in `hostAttrs`: a string literal or the expression.
    pub(crate) fn to_output(
        self,
        allocator: &'a Allocator,
        source_text: Option<&'a str>,
    ) -> Option<OutputExpression<'a>> {
        match self {
            Self::String(value) => Some(OutputAstBuilder::string(allocator, value)),
            Self::Expression(expr) => convert_oxc_expression(allocator, expr, source_text)
                .or_else(|| make_raw_source(allocator, source_text, expr.span())),
        }
    }
}

/// The entries of the `host` metadata `expr` evaluates to, in order, or the error
/// ngtsc's `parseHostBindings` reports for it (on `expr`). The checks of
/// `verifyHostBindings` are left to [`host_binding_errors`].
///
/// Like ngtsc, the expression is evaluated statically rather than read as a literal, so
/// a spread (`{ ...SHARED, role: 'x' }`) or a constant (`host: HOST`) gives the same
/// entries as writing them out. As in a `Map`, an entry that repeats a key replaces its
/// value and keeps the first one's position.
///
/// `decorator_name` is `Component` or `Directive`.
///
/// Ported from ngtsc's `evaluateHostExpressionBindings`
/// (packages/compiler-cli/src/ngtsc/annotations/directive/src/shared.ts).
pub(crate) fn evaluate_host_metadata<'a>(
    allocator: &'a Allocator,
    expr: &'a Expression<'a>,
    decorator_name: &str,
    consts: &StringConsts<'a>,
) -> Result<std::vec::Vec<(Ident<'a>, HostValue<'a>)>, FatalError> {
    // This runs twice per decorated class — the diagnostic checks it and the
    // metadata extraction reads the entries — so each `host:` expression is
    // evaluated once and the result shared (`StringConsts::host_values`).
    let key = (expr as *const Expression<'a> as usize, decorator_name.to_string());
    if let Some(cached) = consts.host_values.borrow().get(&key) {
        return cached.clone();
    }
    let result = evaluate_host_metadata_uncached(allocator, expr, decorator_name, consts);
    consts.host_values.borrow_mut().insert(key, result.clone());
    result
}

fn evaluate_host_metadata_uncached<'a>(
    allocator: &'a Allocator,
    expr: &'a Expression<'a>,
    decorator_name: &str,
    consts: &StringConsts<'a>,
) -> Result<std::vec::Vec<(Ident<'a>, HostValue<'a>)>, FatalError> {
    let subject = format!("@{decorator_name}.host");
    let evaluator = Evaluator::new(consts);
    let host = evaluator.evaluate(expr);
    let Value::Object(props) = &host else {
        return binding_error(
            &subject,
            || "Decorator host metadata must be an object".to_string(),
            &host,
            expr.span(),
            consts,
        )
        .map_or_else(
            || Ok(std::vec::Vec::new()),
            |error| Err(error.traced(&host, expr, &evaluator)),
        );
    };

    let alloc = |s: &str| Ident::from(allocator.alloc_str(s));
    let mut entries = std::vec::Vec::<(Ident<'a>, HostValue<'a>)>::with_capacity(props.len());
    // ngtsc reports unparseable values while building the host map, binding
    // kinds in `parseHostBindings` afterwards, and `verifyHostBindings` last:
    // the first error of an earlier step wins over every later one.
    let mut parse_error = None;
    // The value a key ends up with is its last one.
    let mut last_props: HashMap<&str, &Prop<'a>> =
        props.iter().map(|prop| (prop.key.as_str(), prop)).collect();
    for prop in props {
        // `hostMetaMap.forEach` assigns to `hostMetadata['__proto__']`, which
        // sets the object's prototype instead of adding a key, so the entry
        // never reaches `parseHostBindings` (as in `assigned_to_object`).
        if prop.key == "__proto__" {
            continue;
        }
        // A key is where it was first written.
        let Some(last) = last_props.remove(prop.key.as_str()) else { continue };
        let value = match &last.value {
            Value::Enum { value, .. } => value,
            value => value,
        };
        // A plain attribute's value that isn't known (`foo.bar()`) is emitted like
        // ngtsc's `DynamicValue`. An import named itself (`SHARED`, `ns.SHARED`)
        // may be a `Reference` ngtsc rejects ("found unparseable value"), and is
        // reported as imported below when other files are not read. The index
        // waits for them with any other too.
        let is_unread = value.is_unread() || value.is_ambient();
        let is_waiting = is_unread && consts.checks_only();
        let is_named_import = value.is_unread()
            && !consts.reads_imports()
            && last.origin.is_some_and(|origin| consts.scope().names_import(origin));
        let dynamic = value.is_dynamic() && !is_waiting
            || matches!(value, Value::Function(_) | Value::ForeignFunction(_));
        match value {
            Value::String(s) => entries.push((alloc(&prop.key), HostValue::String(alloc(s)))),
            // A plain attribute's dynamic value is emitted as it is written
            // (`hostAttrs: ["role", make()]`).
            _ if (dynamic || is_unread && !is_named_import && !is_waiting)
                && matches!(
                    HostKey::of(&prop.key, consts.angular_version).0,
                    HostKey::Attribute
                )
                && let Some(origin) = last.origin =>
            {
                entries.push((alloc(&prop.key), HostValue::Expression(origin)));
            }
            // The index has nothing to emit, and nothing to check in an attribute.
            _ if dynamic
                && consts.checks_only()
                && matches!(
                    HostKey::of(&prop.key, consts.angular_version).0,
                    HostKey::Attribute
                ) => {}
            // `parseHostBindings` rejects a dynamic value for everything but a
            // plain attribute, on the host expression.
            _ if dynamic && !is_unread => {
                if parse_error.is_none() {
                    let error = |message: &str| {
                        FatalError::new(ErrorCode::HostBindingParseError, message, expr.span())
                    };
                    parse_error = Some(match HostKey::of(&prop.key, consts.angular_version).0 {
                        HostKey::Property => error("Property binding must be string"),
                        HostKey::Listener => error("Event binding must be string"),
                        HostKey::Class => error("Class binding must be string"),
                        HostKey::Style => error("Style binding must be string"),
                        // No expression to emit: it uses the parameters of
                        // a function the metadata calls, or is written in
                        // another file.
                        HostKey::Attribute => FatalError::without_code(
                            format!(
                                "Decorator host metadata must be a string -> string object, but \
                                 the value of '{}' could not be determined statically, and OXC \
                                 can't emit the expression it is written as where the metadata is \
                                 compiled.",
                                prop.key
                            ),
                            expr.span(),
                        ),
                    });
                }
            }
            _ => {
                let error = binding_error(
                    &subject,
                    || {
                        "Decorator host metadata must be a string -> string object, but found \
                         unparseable value"
                            .to_string()
                    },
                    value,
                    expr.span(),
                    consts,
                );
                if let Some(error) = error {
                    // Of a member of an enum it is about the value that this has.
                    return Err(match &last.value {
                        Value::Enum { .. } => error,
                        value => error.traced_part(value, expr, &[&prop.key], &evaluator),
                    });
                }
            }
        }
    }
    if let Some(error) = parse_error {
        return Err(error);
    }
    Ok(entries)
}

/// The errors ngtsc's `verifyHostBindings` reports for the parsed `host`
/// `entries`.
fn host_binding_errors<'a>(
    allocator: &'a Allocator,
    entries: &[(Ident<'a>, HostValue<'a>)],
    angular_version: Option<AngularVersion>,
) -> std::vec::Vec<String> {
    let entries = entries.iter().filter_map(|(key, value)| match value {
        HostValue::String(value) => Some((key.as_str(), value.as_str())),
        // Only a plain attribute has an expression value.
        HostValue::Expression(_) => None,
    });
    host_errors(allocator, entries, angular_version)
}

/// [`host_binding_errors`] for the `host:`-style `entries`: a key (`(click)`,
/// `[prop]`, `attr`) and its expression. Also used by the linker for a partial
/// declaration's host.
///
/// Not every version has a binding for a `[]` / `()` key (see [`HostKey::of`])
/// and reads namespaced names (see
/// [`AngularVersion::verifies_namespaced_host_bindings`]).
pub fn host_errors<'k, 'a: 'k>(
    allocator: &'a Allocator,
    entries: impl Iterator<Item = (&'k str, &'k str)> + Clone,
    angular_version: Option<AngularVersion>,
) -> std::vec::Vec<String> {
    let syntax = TemplateSyntax::of(angular_version);
    // `verifyHostBindings` (compiler.ts) collects every error, in this order,
    // and ngtsc joins their messages with "\n" into one NG5001:
    // 1. `createDirectiveHostEventAsts`, for each listener in key order: `()` has
    //    no event name; a legacy animation event (`(@fade)`) has no trigger name,
    //    no phase or a phase other than `start` / `done`.
    // 2. `createBoundHostProperties`, for each property in key order: `[]` has no
    //    property name; `[@]` / `[animate-]` has no animation trigger name.
    // 3. `validateNoEventBindings`: binding a host property or attribute to an
    //    event (`[onclick]`, `[attr.onload]`) is disallowed, in the versions that
    //    check it in a template too.
    // Steps 1 and 2 also parse the binding's expression ([`host_expression_errors`]).
    // Only the name inside the brackets is checked, so `[ ]` and `( )` are not
    // errors.
    let mut errors: std::vec::Vec<String> = std::vec::Vec::new();
    let entries = entries.map(|(key, expression)| {
        let (kind, key) = HostKey::of(key, angular_version);
        (kind, key, expression)
    });
    for (kind, key, expression) in entries.clone() {
        if !matches!(kind, HostKey::Listener) {
            continue;
        }
        let name = &key[1..key.len() - 1];
        if name.is_empty() {
            errors.push("Event name is missing in binding".to_string());
        }
        errors.extend(host_expression_errors(
            allocator,
            expression,
            HostExpression::Action,
            syntax,
        ));
        if let Some(anim_name) = name.strip_prefix('@') {
            // The `@` is checked before a `window:` / `document:` target is
            // split off, so `(window:@fade)` is a regular event.
            let (trigger, phase) = split_legacy_animation_event_name(anim_name);
            errors.extend(legacy_animation_event_errors(trigger, phase.as_deref()));
        }
    }
    let properties = entries.filter(|(kind, ..)| matches!(kind, HostKey::Property));
    let properties = properties.map(|(_, key, expression)| (&key[1..key.len() - 1], expression));
    for (prop, expression) in properties.clone() {
        errors.extend(host_property_name_error(prop));
        // `_parseLegacyAnimation` reads an empty expression as `undefined`, and
        // allows a pipe.
        let is_animation = prop.starts_with('@') || prop.starts_with("animate-");
        let kind = if is_animation { HostExpression::Animation } else { HostExpression::Property };
        errors.extend(host_expression_errors(allocator, expression, kind, syntax));
    }
    if angular_version.is_none_or(|v| v.rejects_template_event_attribute_bindings()) {
        errors.extend(
            properties.filter_map(|(prop, _)| host_property_event_error(prop, angular_version)),
        );
    }
    errors
}

/// How Angular's `BindingParser` parses the expression of a `host` binding.
#[derive(Clone, Copy, PartialEq, Eq)]
enum HostExpression {
    /// A listener's, by `_parseAction`.
    Action,
    /// A property's, by `parseSimpleBinding`, which rejects a pipe.
    Property,
    /// A legacy animation property's (`[@fade]`), by `parseBinding`.
    Animation,
}

/// Starts the error for a pipe in the expression of a `host` property.
const FORBIDDEN_IN_HOST_BINDINGS: &str = "Host binding expression cannot contain ";

/// The errors Angular's `BindingParser` has for the expression of a `host`
/// binding, without the ` in file@line:column` at the end (see [`with_parser_position`]).
fn host_expression_errors(
    allocator: &Allocator,
    expression: &str,
    kind: HostExpression,
    syntax: TemplateSyntax,
) -> std::vec::Vec<String> {
    if is_member_or_call(expression) {
        return std::vec::Vec::new();
    }
    let parser = BindingParser::with_syntax(allocator, syntax);
    let expression = allocator.alloc_str(expression);
    let span = Span::empty(0);
    let result = match kind {
        HostExpression::Action => parser.parse_event(expression, span),
        HostExpression::Property | HostExpression::Animation => {
            parser.parse_binding(expression, span)
        }
    };
    let mut errors: std::vec::Vec<String> =
        result.errors.into_iter().map(|error| error.msg).collect();
    match kind {
        HostExpression::Action if matches!(result.ast, AngularExpression::Empty(_)) => {
            errors.push("Empty expressions are not allowed".to_string());
        }
        HostExpression::Property => {
            let forbidden = SimpleExpressionChecker::check(&result.ast);
            if !forbidden.is_empty() {
                errors.push(format!(
                    "{PARSER_ERROR}{FORBIDDEN_IN_HOST_BINDINGS}{}[{expression}]",
                    forbidden.join(" ")
                ));
            }
        }
        _ => {}
    }
    errors
}

/// Whether `expression` is only a name that starts with `_`, `$` or a letter
/// and is no keyword in any version, or a call of one with no argument or
/// `$event`: most `host` expressions, which need no parse to be known as valid.
fn is_member_or_call(expression: &str) -> bool {
    let name = expression
        .strip_suffix("()")
        .or_else(|| expression.strip_suffix("($event)"))
        .unwrap_or(expression);
    let mut bytes = name.bytes();
    bytes.next().is_some_and(|b| b.is_ascii_alphabetic() || matches!(b, b'_' | b'$'))
        && bytes.all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$'))
        && !is_keyword(name, TemplateSyntax::LATEST)
}

/// `parsePropertyBinding`'s error for a host property name (`prop` in `[prop]`):
/// `[]` has no name; a legacy animation property (`[@]`, `[animate-]`) has no
/// trigger name.
fn host_property_name_error(prop: &str) -> Option<String> {
    if prop.is_empty() {
        Some("Property name is missing in binding".to_string())
    } else if prop == "@" || prop == "animate-" {
        Some("Animation trigger is missing".to_string())
    } else {
        None
    }
}

/// `validateNoEventBindings`' error for a host property name (`prop` in
/// `[prop]`): binding a host property or attribute to an event (`[onclick]`,
/// `[attr.onload]`) is disallowed.
///
/// From 22.3.0-rc.0, `class.` / `style.` names are skipped (and `class!` / `style!`
/// ones, before 22.3.2), a name that starts with a colon (`[attr.:foo]`, `[:foo]`)
/// is an error, and the local name after the last `:` is tested
/// (`[attr.xlink:onclick]`).
fn host_property_event_error(
    prop: &str,
    angular_version: Option<AngularVersion>,
) -> Option<String> {
    let namespaced = angular_version.is_none_or(|v| v.verifies_namespaced_host_bindings());
    if namespaced && (prop.starts_with("class.") || prop.starts_with("style.")) {
        return None;
    }
    if namespaced
        && (prop.starts_with("class!") || prop.starts_with("style!"))
        && angular_version.is_some_and(|v| v.reads_bang_host_bindings())
    {
        return None;
    }
    let is_attr = prop.starts_with("attr.");
    let bound = if is_attr { &prop[5..] } else { prop };
    let error_type = if is_attr { "attribute" } else { "property" };
    if namespaced && bound.starts_with(':') {
        let title = if is_attr { "Attribute" } else { "Property" };
        return Some(format!(
            "Invalid {error_type} name '{bound}'. {title} names cannot start with a colon."
        ));
    }
    let local =
        if namespaced { bound.rsplit_once(':').map_or(bound, |(_, local)| local) } else { bound };
    if !local.as_bytes().get(..2).is_some_and(|start| start.eq_ignore_ascii_case(b"on")) {
        return None;
    }
    let mut msg = format!(
        "Binding to event {error_type} '{bound}' is disallowed for security reasons, \
         please use ({})=...",
        &local[2..]
    );
    if !is_attr {
        msg.push_str(&format!(
            "\nIf '{prop}' is a directive input, make sure the directive is imported \
             by the current module."
        ));
    }
    Some(msg)
}

/// The error ngtsc reports for a `@HostBinding` whose host property name is
/// `prop` (its argument, or the member name): from 22.3.0-rc.0 it runs
/// `verifyHostBindings` for each one, with `prop` as its only property.
pub(crate) fn host_binding_decorator_error(
    prop: &str,
    angular_version: Option<AngularVersion>,
) -> Option<String> {
    let errors: std::vec::Vec<String> = host_property_name_error(prop)
        .into_iter()
        .chain(host_property_event_error(prop, angular_version))
        .collect();
    (!errors.is_empty()).then(|| errors.join("\n"))
}

/// The error ngtsc reports for the `host` of a `@Component` / `@Directive` whose
/// metadata is `config`, and the node it reports it on (the `host` value).
fn host_metadata_error<'a>(
    allocator: &'a Allocator,
    config: Option<&'a ObjectExpression<'a>>,
    decorator_name: &str,
    consts: &StringConsts<'a>,
    angular_version: Option<AngularVersion>,
) -> Option<FatalError> {
    let expr = config_property(config?, "host")?;
    let entries = match evaluate_host_metadata(allocator, expr, decorator_name, consts) {
        Ok(entries) => entries,
        Err(error) => return Some(error),
    };
    let errors = host_binding_errors(allocator, &entries, angular_version);
    let first = errors.first()?;
    let is_at_string = angular_version.is_none_or(|v| v.reports_host_errors_at_strings());
    let span = if is_at_string { host_error_span(first, expr) } else { expr.span() };
    // The parser is told that the text is at the start of the `host` value.
    let (line, column) = consts.lines().line_and_column(expr.span().start);
    let misplaces_position = angular_version.is_some_and(|v| v.misplaces_host_binding_positions());
    let errors = errors.iter().map(|error| {
        let forbidden = error.strip_prefix(PARSER_ERROR).filter(|_| misplaces_position);
        match forbidden.and_then(|it| it.strip_prefix(FORBIDDEN_IN_HOST_BINDINGS)?.split_once('['))
        {
            Some((kinds, expression)) => format!(
                "{PARSER_ERROR}{FORBIDDEN_IN_HOST_BINDINGS}{kinds} {}@{line}:{column} \
                 [{expression} in undefined",
                consts.path
            ),
            None => with_parser_position(error, consts.path, line, column),
        }
    });
    let errors: std::vec::Vec<String> = errors.collect();
    Some(FatalError::new(ErrorCode::HostBindingParseError, errors.join("\n"), span))
}

/// Where ngtsc reports the errors of the `host` value `host`, the first of
/// which is `error` (`getHostBindingErrorNode`): the string in the object
/// literal whose text `error` quotes, or `host`.
fn host_error_span(error: &str, host: &Expression<'_>) -> Span {
    let Expression::ObjectExpression(object) = host else { return host.span() };
    let quoted = object.properties.iter().find_map(|property| {
        let ObjectPropertyKind::ObjectProperty(property) = property else { return None };
        let text = match &property.value {
            Expression::StringLiteral(string) => string.value.as_str()?,
            Expression::TemplateLiteral(template) => {
                template.single_quasi().and_then(oxc_str::JSStr::as_str)?
            }
            _ => return None,
        };
        error.contains(&format!("[{text}]")).then(|| property.value.span())
    });
    quoted.unwrap_or_else(|| host.span())
}

/// Extract host metadata from a host expression.
///
/// Reference: packages/compiler/src/render3/view/compiler.ts:560-604
fn extract_host_metadata<'a>(
    allocator: &'a Allocator,
    expr: &'a Expression<'a>,
    source_text: Option<&'a str>,
    consts: &StringConsts<'a>,
) -> Option<R3HostMetadata<'a>> {
    // An unusable host is reported by `decorator_io_errors`.
    let entries = evaluate_host_metadata(allocator, expr, "Directive", consts).ok()?;

    let mut host = R3HostMetadata::new(allocator);
    for (key, value) in entries {
        let (kind, key) = HostKey::of(key.as_str(), consts.angular_version);
        let key = Ident::from(key);
        if matches!(kind, HostKey::Attribute) {
            host.attributes.push((key, value.to_output(allocator, source_text)?));
            continue;
        }
        // Only a plain attribute has an expression value.
        let HostValue::String(value) = value else { continue };
        match kind {
            HostKey::Property => host.properties.push((key, value)),
            HostKey::Listener => host.listeners.push((key, value)),
            HostKey::Class => host.class_attr = Some(value),
            HostKey::Style => host.style_attr = Some(value),
            HostKey::Attribute => {}
        }
    }
    Some(host)
}

/// One `hostDirectives` entry, as ngtsc's `extractHostDirectives` reads it.
pub struct HostDirectiveEntry<'a> {
    /// The name the directive class is referenced by in this file: its own
    /// name, or the local name of its import. For `ns.X` read off
    /// `import * as ns`, the export name `X`.
    pub name: Ident<'a>,
    /// The module that exports `name`, when the class was found in the file
    /// that declares it: `name` is then its export name, not a name of this
    /// file.
    pub module: Option<Ident<'a>>,
    /// For `ns.X`, the local name `ns` of the `import * as ns`.
    pub namespace: Option<Ident<'a>>,
    /// The members read off `name`, for a class that has no name of its own
    /// here: `["X"]` for `obj.X` with an imported `obj`.
    pub members: std::vec::Vec<Ident<'a>>,
    /// What this file refers to an imported class by, which the compiled
    /// output of 22.3.2 and later uses. `None` before.
    pub name_in_file: Option<NameInFile<'a>>,
    /// Written as `forwardRef(() => X)` (ngtsc's synthetic reference).
    pub is_forward_reference: bool,
    /// The `inputs` mappings as (publicName, internalName) pairs, or `None`
    /// when the entry has no `inputs` array.
    pub inputs: Option<Vec<'a, (Ident<'a>, Ident<'a>)>>,
    /// The `outputs` mappings, like `inputs`.
    pub outputs: Option<Vec<'a, (Ident<'a>, Ident<'a>)>>,
    /// Whether some of the mappings aren't known here.
    pub(crate) has_unread_mappings: bool,
    /// The class's declaration, if it's known.
    pub(crate) declaration: Option<HostDirectiveDeclaration<'a>>,
    /// The value that the entry has for the class.
    pub(crate) class: Value<'a>,
    /// The expression in the `hostDirectives` that gives the class, if one does.
    pub(crate) written: Option<&'a Expression<'a>>,
    /// Which entry of the `hostDirectives` it is.
    pub(crate) index: usize,
}

/// Where a host directive is declared.
pub enum HostDirectiveDeclaration<'a> {
    Local(&'a Class<'a>),
    /// In another file.
    #[cfg(feature = "cross_file_elision")]
    Imported(std::sync::Arc<super::evaluator::ForeignRef>),
}

impl HostDirectiveEntry<'_> {
    /// Whether `inputs` or `outputs` was written as an array, even an empty one.
    pub fn has_mapping_keys(&self) -> bool {
        self.inputs.is_some() || self.outputs.is_some()
    }
}

/// Reads a `hostDirectives` array the way ngtsc's `extractHostDirectives`
/// does: through the partial evaluator, so a constant, a spread, a constant
/// `directive` or mapping array all work, and with its forward-ref resolver,
/// so `forwardRef(() => X)` (`@angular/core`'s) resolves to `X`. Empty when
/// the array has an error (see [`host_directives_error`]).
pub fn evaluate_host_directives<'a>(
    allocator: &'a Allocator,
    expr: &'a Expression<'a>,
    consts: &StringConsts<'a>,
) -> std::vec::Vec<HostDirectiveEntry<'a>> {
    read_host_directives(allocator, expr, "Directive", consts).unwrap_or_default()
}

/// The error for the `hostDirectives` of a class: a value that isn't an array,
/// an entry that isn't a reference to a class, or a mapping that isn't a string,
/// or a class that the output can't import.
pub fn host_directives_error<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    consts: &StringConsts<'a>,
) -> Option<OxcDiagnostic> {
    let (config, decorator_name) = angular_decorator_config(class, consts)?;
    let expr = config_property(config?, "hostDirectives")?;
    match read_host_directives(allocator, expr, decorator_name, consts) {
        Ok(entries) => {
            entries.iter().find_map(|entry| unimportable_host_directive(entry, expr, consts))
        }
        Err(error) => Some(error.into()),
    }
}

/// NG3004 for the class of `entry`.
#[cfg(feature = "cross_file_elision")]
fn unimportable_host_directive(
    entry: &HostDirectiveEntry<'_>,
    expr: &Expression<'_>,
    consts: &StringConsts<'_>,
) -> Option<OxcDiagnostic> {
    let Some(HostDirectiveDeclaration::Imported(target)) = &entry.declaration else { return None };
    let span = entry.written.map_or_else(|| expr.span(), GetSpan::span);
    import_failure(target, span, consts).map(Into::into)
}

#[cfg(not(feature = "cross_file_elision"))]
fn unimportable_host_directive(
    _: &HostDirectiveEntry<'_>,
    _: &Expression<'_>,
    _: &StringConsts<'_>,
) -> Option<OxcDiagnostic> {
    None
}

/// NG3004 for the class `target` when the output can't import it. ngtsc has it
/// at the class, in its file.
#[cfg(feature = "cross_file_elision")]
fn import_failure(
    target: &super::evaluator::ForeignRef,
    span: Span,
    consts: &StringConsts<'_>,
) -> Option<FatalError> {
    let (class, reason) = consts.resolver()?.import_failure(target)?;
    Some(FatalError::import_failure("class", &class, &reason, span))
}

fn read_host_directives<'a>(
    allocator: &'a Allocator,
    expr: &'a Expression<'a>,
    decorator_name: &str,
    consts: &StringConsts<'a>,
) -> Result<std::vec::Vec<HostDirectiveEntry<'a>>, FatalError> {
    let evaluator = Evaluator::with_forward_refs(consts);
    let error = |message: &str, value: &Value<'a>, path: &[&str]| {
        let subject = format!("@{decorator_name}.hostDirectives");
        value_error(&subject, || message.to_string(), value, expr.span(), consts)
            .map(|error| error.traced_part(value, expr, path, &evaluator))
    };
    let array = |expr| match evaluator.evaluate(expr) {
        Value::Array(values) => Ok(values.into_iter().map(|value| (value, None)).collect()),
        value => Err(value),
    };

    // Each element's value, with the expression it was written as when that's
    // in the array literal.
    let mut elements: std::vec::Vec<(Value<'a>, Option<&'a Expression<'a>>)> = std::vec::Vec::new();
    match evaluated(expr) {
        Expression::ArrayExpression(literal) => {
            for element in &literal.elements {
                match element {
                    ArrayExpressionElement::SpreadElement(spread) => {
                        match array(&spread.argument) {
                            Ok(values) => elements.extend::<std::vec::Vec<_>>(values),
                            Err(value) => {
                                elements
                                    .push((value.unread_spread().unwrap_or(Value::Dynamic), None));
                            }
                        }
                    }
                    ArrayExpressionElement::Elision(_) => elements.push((Value::Undefined, None)),
                    element => {
                        let element = element.to_expression();
                        elements.push((evaluator.evaluate(element), Some(element)));
                    }
                }
            }
        }
        _ => match array(expr) {
            Ok(values) => elements = values,
            Err(value) => {
                return error("hostDirectives must be an array", &value, &[])
                    .map_or_else(|| Ok(std::vec::Vec::new()), Err);
            }
        },
    }

    let list = expr.span();
    elements
        .into_iter()
        .enumerate()
        .map(|(index, (value, written))| -> Result<Option<HostDirectiveEntry<'a>>, FatalError> {
            let (reference, written) = match &value {
                Value::Object(_) => value
                    .prop("directive")
                    .map_or((&Value::Undefined, None), |prop| (&prop.value, prop.expr)),
                value => (value, written),
            };
            let (class, is_forward_reference) = match reference {
                Value::Forward(class) => (&**class, true),
                class => (class, false),
            };
            let entry = Some(class)
                .filter(|class| !class.is_nameless_import())
                .and_then(|class| host_directive_class(allocator, class, written, consts));
            let Some(mut entry) = entry else {
                // A class in a list of a package that doesn't export the class.
                #[cfg(feature = "cross_file_elision")]
                if let Value::Reference {
                    kind: RefKind::Import { target: Some(target), .. }, ..
                } = class
                    && let span = written.map_or_else(|| expr.span(), GetSpan::span)
                    && let Some(error) = import_failure(target, span, consts)
                {
                    return Err(error);
                }
                let message = if matches!(class, Value::Reference { .. }) {
                    "Host directive reference must be a class"
                } else {
                    "Host directive must be a reference"
                };
                let index = index.to_string();
                let error = match &value {
                    Value::Object(_) => error(message, class, &[&index, "directive"]),
                    _ => error(message, class, &[&index]),
                };
                return error.map_or(Ok(None), Err);
            };
            let mappings = |key: &str| {
                // As in ngtsc, a value that isn't an array names no mappings.
                let Some(prop) = value.prop(key) else { return Ok(None) };
                let subject = format!(
                    "@Directive.hostDirectives.{}.{}",
                    entry.name,
                    key.trim_end_matches('s')
                );
                let Value::Array(values) = &prop.value else {
                    if prop.value.is_unread() || prop.value.is_ambient() {
                        warn_unread(&subject, &prop.value, expr.span(), consts);
                    }
                    return Ok(None);
                };
                for (at, value) in values.iter().enumerate() {
                    if value.as_str().is_some() {
                        continue;
                    }
                    let message =
                        || format!("Failed to resolve {subject} at position {at} to a string");
                    let error = value_error(&subject, message, value, expr.span(), consts);
                    if let Some(error) = error {
                        return Err(error.traced_part(
                            value,
                            expr,
                            &[&index.to_string(), key, &at.to_string()],
                            &evaluator,
                        ));
                    }
                }
                Ok(Some(host_directive_mappings(allocator, values)))
            };
            let (inputs, outputs) = (mappings("inputs")?, mappings("outputs")?);
            entry.has_unread_mappings = ["inputs", "outputs"]
                .iter()
                .any(|key| value.prop(key).is_some_and(|prop| prop.value.unread_part().is_some()));
            entry.is_forward_reference = is_forward_reference;
            entry.inputs = inputs;
            entry.outputs = outputs;
            entry.declaration = match class {
                Value::Reference { kind: RefKind::Class(class), .. } => {
                    Some(HostDirectiveDeclaration::Local(class))
                }
                #[cfg(feature = "cross_file_elision")]
                Value::Reference { kind: RefKind::Import { target, .. }, .. } => {
                    target.clone().map(HostDirectiveDeclaration::Imported)
                }
                _ => None,
            };
            entry.class = class.clone();
            entry.written = written.filter(|written| list.contains_inclusive(written.span()));
            entry.index = index;
            Ok(Some(entry))
        })
        .filter_map(Result::transpose)
        .collect()
}

/// How this file names the class `value`, `written` as an expression in the
/// metadata: like ngtsc's `toR3Reference`, by its own name, or by its export
/// from the module it's imported from. `None` when it's no class.
fn host_directive_class<'a>(
    allocator: &'a Allocator,
    value: &Value<'a>,
    written: Option<&'a Expression<'a>>,
    consts: &StringConsts<'a>,
) -> Option<HostDirectiveEntry<'a>> {
    let alloc = |s: &str| Ident::from(allocator.alloc_str(s));
    let mut entry = HostDirectiveEntry {
        name: Ident::from(""),
        module: None,
        namespace: None,
        members: std::vec::Vec::new(),
        name_in_file: None,
        is_forward_reference: false,
        inputs: None,
        outputs: None,
        has_unread_mappings: false,
        declaration: None,
        class: Value::Dynamic,
        written: None,
        index: 0,
    };
    let Value::Reference { name, kind } = value else { return None };
    match kind {
        RefKind::Class(_) | RefKind::Ambient => entry.name = alloc(name),
        RefKind::Import { local, namespace, named, target, .. } => {
            if consts.names_namespace_members() {
                let variable = || named.variable(consts.program()?.source_text);
                entry.name_in_file = match (local.or_else(variable), named, namespace) {
                    (Some(name), ..) => Some(NameInFile { namespace: None, name: alloc(name) }),
                    (None, NamedBy::Member, Some(namespace)) => {
                        Some(NameInFile { namespace: Some(alloc(namespace)), name: alloc(name) })
                    }
                    _ => None,
                };
                // The name of its export is for the `.d.ts`.
                if entry.name_in_file.is_some() && !consts.writes_dts {
                    entry.name = alloc(name);
                    return Some(entry);
                }
            }
            #[cfg(feature = "cross_file_elision")]
            if let Some(resolver) = consts.resolver()
                && let Some(program) = consts.program()
                && let Some(found) = target
                    .as_ref()
                    .and_then(|target| resolver.imported_name(target, program.source_text))
            {
                match found {
                    crate::component::ImportedName::Local(name) => entry.name = alloc(&name),
                    crate::component::ImportedName::Module { specifier, name } => {
                        entry.name = alloc(&name);
                        entry.module = Some(alloc(&specifier));
                    }
                }
                return Some(entry);
            }
            let _ = target;
            if let Some(local) = local {
                entry.name = alloc(local);
            } else if let Some(namespace) = namespace {
                entry.name = alloc(name);
                entry.namespace = Some(alloc(namespace));
            } else {
                return None;
            }
        }
        // A member of something imported. As ngtsc's local compilation does,
        // trust that it's a class and refer to it as it's written.
        RefKind::Unknown { .. } => {
            let written = written?;
            let written = try_unwrap_forward_ref(written, Some(consts)).unwrap_or(written);
            let (root, mut members) = member_path(written, false)?;
            let import = consts.scope().import(root)?;
            if import.imported.is_some() {
                entry.name = alloc(root);
            } else {
                entry.name = alloc(members.remove(0));
                entry.namespace = Some(alloc(root));
            }
            entry.members = members.into_iter().map(alloc).collect();
        }
        _ => return None,
    }
    Some(entry)
}

/// `a` and `["b", "c"]` for `a.b['c']`, with `optional` also for `a?.b['c']`; `None` for any other
/// expression, and for `a` alone.
pub(crate) fn member_path<'a>(
    expr: &Expression<'a>,
    optional: bool,
) -> Option<(&'a str, std::vec::Vec<&'a str>)> {
    let mut members = std::vec::Vec::new();
    let mut expr = expr.get_inner_expression();
    loop {
        let member = match expr {
            Expression::Identifier(id) if !members.is_empty() => {
                members.reverse();
                return Some((id.name.as_str(), members));
            }
            Expression::ChainExpression(chain) if optional => match &chain.expression {
                ChainElement::TSNonNullExpression(inner) => {
                    expr = inner.expression.get_inner_expression();
                    continue;
                }
                element => element.as_member_expression()?,
            },
            expr => expr.as_member_expression()?,
        };
        if member.optional() && !optional {
            return None;
        }
        members.push(match member {
            MemberExpression::StaticMemberExpression(member) => member.property.name.as_str(),
            MemberExpression::ComputedMemberExpression(member) => {
                match member.expression.get_inner_expression() {
                    Expression::StringLiteral(name) => name.value.as_str()?,
                    _ => return None,
                }
            }
            MemberExpression::PrivateFieldExpression(_) => return None,
        });
        expr = member.object().get_inner_expression();
    }
}

/// A host directive `inputs` / `outputs` array as (publicName, internalName)
/// pairs, like ngtsc's `parseMappingStringArray`: `'field'` or
/// `'field: alias'` (only the first two `:`-separated parts count), collected
/// into an object keyed by the field, so a field mapped twice keeps its first
/// position and its last alias, and array-index fields come first.
fn host_directive_mappings<'a>(
    allocator: &'a Allocator,
    mappings: &[Value<'a>],
) -> Vec<'a, (Ident<'a>, Ident<'a>)> {
    let alloc = |s: &str| Ident::from(allocator.alloc_str(s));
    // (internalName, publicName) while collecting, keyed like the object.
    let mut by_field: Vec<'a, (Ident<'a>, Ident<'a>)> = Vec::new_in(&allocator);
    for mapping in mappings.iter().filter_map(Value::as_str) {
        let mut parts = mapping.split(':').map(str::trim);
        let field = parts.next().unwrap_or_default();
        let alias = parts.next().unwrap_or(field);
        match by_field.iter_mut().find(|(f, _)| f.as_str() == field) {
            Some(entry) => entry.1 = alloc(alias),
            None => by_field.push((alloc(field), alloc(alias))),
        }
    }
    super::metadata::sort_like_object_keys(&mut by_field, |key| key);
    Vec::from_iter_in(by_field.into_iter().map(|(field, alias)| (alias, field)), &allocator)
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxc_allocator::Allocator;
    use oxc_ast::ast::{Declaration, ExportDefaultDeclarationKind, Statement};
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    /// Helper function to parse TypeScript code and find the directive decorator span
    /// from the first class found.
    fn find_span_in_code(code: &str) -> Option<Span> {
        let allocator = Allocator::default();
        let source_type = SourceType::tsx();
        let parser_ret = Parser::new(&allocator, code, source_type).parse();

        for stmt in &parser_ret.program.body {
            let class = match stmt {
                Statement::ClassDeclaration(class) => Some(class.as_ref()),
                Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                    ExportDefaultDeclarationKind::ClassDeclaration(class) => Some(class.as_ref()),
                    _ => None,
                },
                Statement::ExportDeclaration(export) => match &export.declaration {
                    Declaration::ClassDeclaration(class) => Some(class.as_ref()),
                    _ => None,
                },
                _ => None,
            };

            if let Some(class) = class {
                return find_directive_decorator_span(class);
            }
        }

        None
    }

    #[test]
    fn test_find_directive_decorator_span() {
        let code = r#"
            @Directive({ selector: '[myDir]' })
            class MyDirective {}
        "#;
        let span = find_span_in_code(code);
        assert!(span.is_some());
    }

    #[test]
    fn test_find_directive_decorator_span_exported() {
        let code = r#"
            @Directive({ selector: '[myDir]' })
            export class MyDirective {}
        "#;
        let span = find_span_in_code(code);
        assert!(span.is_some());
    }

    #[test]
    fn test_find_directive_decorator_span_namespaced() {
        let code = r#"
            @ng.Directive({ selector: '[myDir]' })
            class MyDirective {}
        "#;
        let span = find_span_in_code(code);
        assert!(span.is_some());
    }

    #[test]
    fn test_no_directive_decorator_returns_none() {
        let code = r#"
            class PlainClass {}
        "#;
        let span = find_span_in_code(code);
        assert!(span.is_none());
    }

    #[test]
    fn test_component_decorator_returns_none() {
        // @Component should NOT be found by find_directive_decorator_span
        let code = r#"
            @Component({ selector: 'app-test', template: '' })
            class MyComponent {}
        "#;
        let span = find_span_in_code(code);
        assert!(span.is_none());
    }

    #[test]
    fn test_directive_without_call_still_matches() {
        // @Directive without () is technically invalid Angular, but we still
        // match it for defensive decorator removal (matches component behavior)
        let code = r#"
            @Directive
            class MyDirective {}
        "#;
        let span = find_span_in_code(code);
        // This matches the component decorator behavior for consistency
        assert!(span.is_some());
    }

    // =========================================================================
    // extract_directive_metadata tests
    // =========================================================================

    /// Helper function to parse TypeScript code and extract directive metadata
    /// from the first @Directive decorated class found.
    fn with_extracted_metadata<F>(code: &str, implicit_standalone: bool, callback: F)
    where
        F: FnOnce(Option<&R3DirectiveMetadata<'_>>),
    {
        let allocator = Allocator::default();
        let source_type = SourceType::tsx();
        let parser_ret = Parser::new(&allocator, code, source_type).parse();
        let consts = collect_string_consts(&allocator, &parser_ret.program);

        let mut found_metadata = None;
        for stmt in &parser_ret.program.body {
            let class = match stmt {
                Statement::ClassDeclaration(class) => Some(class.as_ref()),
                Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                    ExportDefaultDeclarationKind::ClassDeclaration(class) => Some(class.as_ref()),
                    _ => None,
                },
                Statement::ExportDeclaration(export) => match &export.declaration {
                    Declaration::ClassDeclaration(class) => Some(class.as_ref()),
                    _ => None,
                },
                _ => None,
            };

            if let Some(class) = class {
                if let Some(metadata) = extract_directive_metadata(
                    &allocator,
                    class,
                    implicit_standalone,
                    Some(code),
                    &consts,
                ) {
                    found_metadata = Some(metadata);
                    break;
                }
            }
        }

        callback(found_metadata.as_ref());
    }

    /// Shorthand for tests that expect metadata to be found with implicit_standalone=true.
    fn assert_directive_metadata<F>(code: &str, callback: F)
    where
        F: FnOnce(&R3DirectiveMetadata<'_>),
    {
        with_extracted_metadata(code, true, |meta| {
            let meta = meta.expect("Expected to find @Directive metadata");
            callback(meta);
        });
    }

    /// Shorthand for tests that expect no metadata to be found.
    fn assert_no_directive_metadata(code: &str) {
        with_extracted_metadata(code, true, |meta| {
            assert!(meta.is_none(), "Expected no @Directive metadata to be found");
        });
    }

    #[test]
    fn test_extract_directive_selector() {
        let code = r#"
            import {Directive} from '@angular/core';
            @Directive({ selector: '[appHighlight]' })
            class HighlightDirective {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(meta.selector.as_ref().unwrap().as_str(), "[appHighlight]");
            assert_eq!(meta.name.as_str(), "HighlightDirective");
        });
    }

    #[test]
    fn test_extract_directive_standalone_true() {
        let code = r#"
            import {Directive} from '@angular/core';
            @Directive({
                selector: '[appTest]',
                standalone: true
            })
            class TestDirective {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert!(meta.is_standalone);
        });
    }

    #[test]
    fn test_extract_directive_standalone_false() {
        let code = r#"
            import {Directive} from '@angular/core';
            @Directive({
                selector: '[appTest]',
                standalone: false
            })
            class TestDirective {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert!(!meta.is_standalone);
        });
    }

    #[test]
    fn test_extract_directive_standalone_defaults_to_implicit() {
        let code = r#"
            import {Directive} from '@angular/core';
            @Directive({ selector: '[appTest]' })
            class TestDirective {}
        "#;
        // Test with implicit_standalone=true
        with_extracted_metadata(code, true, |meta| {
            assert!(meta.unwrap().is_standalone);
        });
        // Test with implicit_standalone=false
        with_extracted_metadata(code, false, |meta| {
            assert!(!meta.unwrap().is_standalone);
        });
    }

    #[test]
    fn test_extract_directive_export_as() {
        let code = r#"
            import {Directive} from '@angular/core';
            @Directive({
                selector: '[appTest]',
                exportAs: 'testDir'
            })
            class TestDirective {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(meta.export_as.len(), 1);
            assert_eq!(meta.export_as[0].as_str(), "testDir");
        });
    }

    #[test]
    fn test_extract_directive_export_as_multiple() {
        let code = r#"
            import {Directive} from '@angular/core';
            @Directive({
                selector: '[appTest]',
                exportAs: 'foo, bar, baz'
            })
            class TestDirective {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(meta.export_as.len(), 3);
            assert_eq!(meta.export_as[0].as_str(), "foo");
            assert_eq!(meta.export_as[1].as_str(), "bar");
            assert_eq!(meta.export_as[2].as_str(), "baz");
        });
    }

    #[test]
    fn test_extract_directive_host_property_bindings() {
        let code = r#"
            import {Directive} from '@angular/core';
            @Directive({
                selector: '[appTest]',
                host: {
                    '[class.active]': 'isActive',
                    '[attr.aria-label]': 'label'
                }
            })
            class TestDirective {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(meta.host.properties.len(), 2);
        });
    }

    #[test]
    fn test_extract_directive_host_listeners() {
        let code = r#"
            import {Directive} from '@angular/core';
            @Directive({
                selector: '[appTest]',
                host: {
                    '(click)': 'onClick()',
                    '(mouseenter)': 'onMouseEnter($event)'
                }
            })
            class TestDirective {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(meta.host.listeners.len(), 2);
        });
    }

    #[test]
    fn test_extract_directive_host_static_attributes() {
        let code = r#"
            import {Directive} from '@angular/core';
            @Directive({
                selector: '[appTest]',
                host: {
                    'role': 'button',
                    'tabindex': '0'
                }
            })
            class TestDirective {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(meta.host.attributes.len(), 2);
        });
    }

    // Identifier resolution in host: { } — match the official Angular compiler,
    // which folds same-file `const` references at compile time and emits hostAttrs.

    #[test]
    fn test_extract_directive_host_computed_key_identifier() {
        let code = r#"
            import {Directive} from '@angular/core';
            const ATTR = 'data-foo';
            @Directive({ selector: '[d]', host: { [ATTR]: '' } })
            class D {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(meta.host.attributes.len(), 1);
            assert_eq!(meta.host.attributes[0].0.as_str(), "data-foo");
        });
    }

    #[test]
    fn test_extract_directive_host_value_identifier() {
        let code = r#"
            import {Directive} from '@angular/core';
            const VAL = 'submit';
            @Directive({ selector: '[d]', host: { type: VAL } })
            class D {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(meta.host.attributes.len(), 1);
            assert_eq!(meta.host.attributes[0].0.as_str(), "type");
        });
    }

    #[test]
    fn test_extract_directive_host_template_literal_const() {
        let code = r#"
            import {Directive} from '@angular/core';
            const ATTR = `data-foo`;
            @Directive({ selector: '[d]', host: { [ATTR]: '' } })
            class D {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(meta.host.attributes.len(), 1);
            assert_eq!(meta.host.attributes[0].0.as_str(), "data-foo");
        });
    }

    #[test]
    fn test_extract_directive_host_unknown_identifier_dropped() {
        // Unresolved identifier (no matching const) is still dropped — current behavior.
        let code = r#"
            import {Directive} from '@angular/core';
            @Directive({ selector: '[d]', host: { [UNKNOWN]: '' } })
            class D {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(meta.host.attributes.len(), 0);
        });
    }

    #[test]
    fn test_extract_directive_host_exported_const_identifier() {
        // `export const` (not just `const`) in the same file must also be resolved.
        let code = r#"
            import {Directive} from '@angular/core';
            export const MARKER_ATTR = 'data-marker';
            @Directive({
                selector: '[marker]',
                host: { [MARKER_ATTR]: '' }
            })
            class MarkerDirective {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(meta.host.attributes.len(), 1);
            assert_eq!(meta.host.attributes[0].0.as_str(), "data-marker");
        });
    }

    #[test]
    fn test_extract_directive_host_class_attr() {
        let code = r#"
            import {Directive} from '@angular/core';
            @Directive({
                selector: '[appTest]',
                host: {
                    'class': 'highlight-directive'
                }
            })
            class TestDirective {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(meta.host.class_attr.as_ref().unwrap().as_str(), "highlight-directive");
        });
    }

    #[test]
    fn test_extract_directive_host_style_attr() {
        let code = r#"
            import {Directive} from '@angular/core';
            @Directive({
                selector: '[appTest]',
                host: {
                    'style': 'background-color: yellow;'
                }
            })
            class TestDirective {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(
                meta.host.style_attr.as_ref().unwrap().as_str(),
                "background-color: yellow;"
            );
        });
    }

    #[test]
    fn test_extract_directive_host_directives_simple() {
        let code = r#"
            import {Directive} from '@angular/core';
            @Directive({
                selector: '[appTest]',
                hostDirectives: [TooltipDirective]
            })
            class TestDirective {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(meta.host_directives.len(), 1);
            assert!(!meta.host_directives[0].is_forward_reference);
        });
    }

    #[test]
    fn test_extract_directive_host_directives_with_mappings() {
        let code = r#"
            import {Directive} from '@angular/core';
            @Directive({
                selector: '[appTest]',
                hostDirectives: [
                    {
                        directive: ColorDirective,
                        inputs: ['color: bgColor'],
                        outputs: ['colorChange']
                    }
                ]
            })
            class TestDirective {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(meta.host_directives.len(), 1);
            assert_eq!(meta.host_directives[0].inputs.len(), 1);
            assert_eq!(meta.host_directives[0].outputs.len(), 1);
            // Check input mapping: "color: bgColor" -> (public="bgColor", internal="color")
            assert_eq!(meta.host_directives[0].inputs[0].0.as_str(), "bgColor");
            assert_eq!(meta.host_directives[0].inputs[0].1.as_str(), "color");
        });
    }

    #[test]
    fn test_extract_directive_host_directives_forward_ref() {
        let code = r#"
            import {Directive, forwardRef} from '@angular/core';
            @Directive({
                selector: '[appTest]',
                hostDirectives: [forwardRef(() => MyDirective)]
            })
            class TestDirective {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(meta.host_directives.len(), 1);
            assert!(meta.host_directives[0].is_forward_reference);
        });
    }

    #[test]
    fn test_extract_directive_with_inputs_from_class() {
        let code = r#"
            import {Directive, Input, Output, HostBinding, HostListener} from '@angular/core';
            @Directive({ selector: '[appTest]' })
            class TestDirective {
                @Input() name: string;
                @Input('aliasedValue') value: number;
            }
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(meta.inputs.len(), 2);
            assert_eq!(meta.inputs[0].class_property_name.as_str(), "name");
            assert_eq!(meta.inputs[0].binding_property_name.as_str(), "name");
            assert_eq!(meta.inputs[1].class_property_name.as_str(), "value");
            assert_eq!(meta.inputs[1].binding_property_name.as_str(), "aliasedValue");
        });
    }

    #[test]
    fn test_extract_directive_with_outputs_from_class() {
        let code = r#"
            import {Directive, Input, Output, HostBinding, HostListener} from '@angular/core';
            @Directive({ selector: '[appTest]' })
            class TestDirective {
                @Output() clicked = new EventEmitter<void>();
                @Output('valueChanged') onChange = new EventEmitter<string>();
            }
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(meta.outputs.len(), 2);
            assert_eq!(meta.outputs[0].0.as_str(), "clicked");
            assert_eq!(meta.outputs[0].1.as_str(), "clicked");
            assert_eq!(meta.outputs[1].0.as_str(), "onChange");
            assert_eq!(meta.outputs[1].1.as_str(), "valueChanged");
        });
    }

    #[test]
    fn test_extract_directive_with_host_binding_decorator() {
        let code = r#"
            import {Directive, Input, Output, HostBinding, HostListener} from '@angular/core';
            @Directive({ selector: '[appTest]' })
            class TestDirective {
                @HostBinding('class.active') isActive = false;
            }
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(meta.host.properties.len(), 1);
            assert_eq!(meta.host.properties[0].0.as_str(), "[class.active]");
            assert_eq!(meta.host.properties[0].1.as_str(), "this.isActive");
        });
    }

    #[test]
    fn test_extract_directive_with_host_listener_decorator() {
        let code = r#"
            import {Directive, Input, Output, HostBinding, HostListener} from '@angular/core';
            @Directive({ selector: '[appTest]' })
            class TestDirective {
                @HostListener('click') onClick() {}
            }
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(meta.host.listeners.len(), 1);
            assert_eq!(meta.host.listeners[0].0.as_str(), "(click)");
            assert_eq!(meta.host.listeners[0].1.as_str(), "onClick()");
        });
    }

    #[test]
    fn test_extract_directive_merges_host_from_decorator_and_class() {
        let code = r#"
            import {Directive, Input, Output, HostBinding, HostListener} from '@angular/core';
            @Directive({
                selector: '[appTest]',
                host: {
                    '[class.highlighted]': 'isHighlighted',
                    '(focus)': 'onFocus()'
                }
            })
            class TestDirective {
                @HostBinding('class.active') isActive = false;
                @HostListener('click') onClick() {}
            }
        "#;
        assert_directive_metadata(code, |meta| {
            // Should have 2 properties: from decorator and from @HostBinding
            assert_eq!(meta.host.properties.len(), 2);
            // Should have 2 listeners: from decorator and from @HostListener
            assert_eq!(meta.host.listeners.len(), 2);
            // `host:` entries come first, like ngtsc's `extractHostBindings`.
            assert_eq!(meta.host.properties[0].0.as_str(), "[class.highlighted]");
            assert_eq!(meta.host.listeners[0].0.as_str(), "(focus)");
        });
    }

    #[test]
    fn test_member_host_bindings_replace_host_entries_in_place() {
        // ngtsc assigns members into the `host:` objects: a member replaces the
        // entry with the same key where it was, so each key is bound once.
        let code = r#"
            import {Directive, HostBinding, HostListener} from '@angular/core';
            @Directive({
                selector: '[appTest]',
                host: {
                    '[title]': 'hostTitle',
                    '[id]': 'hostId',
                    '(click)': 'fromHost()',
                    '(focus)': 'onFocus()'
                }
            })
            class TestDirective {
                @HostBinding('tabIndex') tabIndex = 0;
                @HostBinding('title') memberTitle = '';
                @HostListener('click', ['$event']) fromMember(e) {}
                @HostListener('click') later() {}
            }
        "#;
        assert_directive_metadata(code, |meta| {
            let props: std::vec::Vec<_> =
                meta.host.properties.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            assert_eq!(
                props,
                [
                    ("[title]", "this.memberTitle"),
                    ("[id]", "hostId"),
                    ("[tabIndex]", "this.tabIndex")
                ]
            );
            let listeners: std::vec::Vec<_> =
                meta.host.listeners.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect();
            assert_eq!(listeners, [("(click)", "later()"), ("(focus)", "onFocus()")]);
        });
    }

    #[test]
    fn test_host_integer_keys_come_first() {
        // Like any JS object key, an array-index key comes first, ascending.
        let code = r#"
            import {Directive} from '@angular/core';
            @Directive({
                selector: '[appTest]',
                host: { z: 'a', '10': 'b', '2': 'c', '02': 'd', '[title]': 't', '[3]': 'x' }
            })
            class TestDirective {}
        "#;
        assert_directive_metadata(code, |meta| {
            let attrs: std::vec::Vec<_> =
                meta.host.attributes.iter().map(|(k, _)| k.as_str()).collect();
            assert_eq!(attrs, ["2", "10", "z", "02"]);
            let props: std::vec::Vec<_> =
                meta.host.properties.iter().map(|(k, _)| k.as_str()).collect();
            assert_eq!(props, ["[3]", "[title]"]);
        });
    }

    #[test]
    fn test_host_directives_through_evaluator() {
        let code = r#"
            import {Directive, forwardRef} from '@angular/core';
            import {Imported as Local} from './imported';
            class A {}
            class B {}
            const SHARED = [A];
            const INPUTS = ['value: alias', 'other'];
            const ALIAS = B;
            @Directive({
                selector: '[appTest]',
                hostDirectives: [
                    ...SHARED,
                    { directive: ALIAS, inputs: INPUTS },
                    { directive: A },
                    { directive: A, outputs: [] },
                    Local,
                    forwardRef(() => Later),
                ]
            })
            class TestDirective {}
            @Directive({ selector: '[later]' }) class Later {}
        "#;
        assert_directive_metadata(code, |meta| {
            let names: std::vec::Vec<_> = meta
                .host_directives
                .iter()
                .map(|hd| match &hd.directive {
                    OutputExpression::ReadVar(var) => var.name.as_str(),
                    _ => panic!("expected a variable"),
                })
                .collect();
            assert_eq!(names, ["A", "B", "A", "A", "Local", "Later"]);
            let mapping_keys: std::vec::Vec<_> =
                meta.host_directives.iter().map(|hd| hd.has_mapping_keys).collect();
            assert_eq!(mapping_keys, [false, true, false, true, false, false]);
            let forward: std::vec::Vec<_> =
                meta.host_directives.iter().map(|hd| hd.is_forward_reference).collect();
            assert_eq!(forward, [false, false, false, false, false, true]);
            let inputs: std::vec::Vec<_> = meta.host_directives[1]
                .inputs
                .iter()
                .map(|(public, internal)| (public.as_str(), internal.as_str()))
                .collect();
            assert_eq!(inputs, [("alias", "value"), ("other", "other")]);
        });
    }

    #[test]
    fn test_host_directive_mappings_like_parse_mapping_string_array() {
        // Keyed by the field: a field mapped twice keeps its first position and
        // its last alias. Only the first two `:`-separated parts count.
        let code = r#"
            import {Directive} from '@angular/core';
            class Base {}
            @Directive({
                selector: '[appTest]',
                hostDirectives: [{ directive: Base, inputs: ['a: x', 'b', 'a: y', 'c: d: e'] }]
            })
            class TestDirective {}
        "#;
        assert_directive_metadata(code, |meta| {
            let inputs: std::vec::Vec<_> = meta.host_directives[0]
                .inputs
                .iter()
                .map(|(public, internal)| (public.as_str(), internal.as_str()))
                .collect();
            assert_eq!(inputs, [("y", "a"), ("b", "b"), ("d", "c")]);
        });
    }

    #[test]
    fn test_forward_ref_not_from_core_is_not_unwrapped() {
        // ngtsc only unwraps `@angular/core`'s forwardRef.
        let code = r#"
            import {Directive} from '@angular/core';
            import {forwardRef} from './my-forward-ref';
            @Directive({
                selector: '[appTest]',
                hostDirectives: [forwardRef(() => Later)]
            })
            class TestDirective {}
            @Directive({ selector: '[later]' }) class Later {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert!(meta.host_directives.is_empty());
        });
    }

    #[test]
    fn test_extract_directive_plain_class_returns_none() {
        let code = r#"
            class PlainClass {}
        "#;
        assert_no_directive_metadata(code);
    }

    #[test]
    fn test_extract_directive_component_decorator_does_not_match() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({ selector: 'app-test', template: '' })
            class TestComponent {}
        "#;
        assert_no_directive_metadata(code);
    }

    #[test]
    fn test_directive_without_call_returns_none() {
        // @Directive without () returns None for metadata extraction
        // (this is technically invalid Angular, but we handle it gracefully)
        let code = r#"
            @Directive
            class MyDirective {}
        "#;
        assert_no_directive_metadata(code);
    }

    #[test]
    fn test_empty_directive_decorator() {
        // @Directive({}) - explicit empty config object
        let code = r#"
            import {Directive} from '@angular/core';
            @Directive({})
            class TestDirective {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert!(meta.selector.is_none());
            assert_eq!(meta.name.as_str(), "TestDirective");
        });
    }

    #[test]
    fn test_directive_with_empty_parens() {
        // @Directive() - no config argument at all
        // This is common for abstract base directive classes
        let code = r#"
            import {Directive} from '@angular/core';
            @Directive()
            class TestDirective {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert!(meta.selector.is_none());
            assert_eq!(meta.name.as_str(), "TestDirective");
        });
    }

    #[test]
    fn test_exported_directive() {
        let code = r#"
            import {Directive} from '@angular/core';
            @Directive({ selector: '[appTest]' })
            export class TestDirective {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(meta.selector.as_ref().unwrap().as_str(), "[appTest]");
        });
    }

    #[test]
    fn test_export_default_directive() {
        let code = r#"
            import {Directive} from '@angular/core';
            @Directive({ selector: '[appTest]' })
            export default class TestDirective {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(meta.selector.as_ref().unwrap().as_str(), "[appTest]");
        });
    }

    #[test]
    fn test_namespaced_directive_decorator() {
        let code = r#"
            import * as ng from '@angular/core';
            @ng.Directive({ selector: '[appTest]' })
            class TestDirective {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(meta.selector.as_ref().unwrap().as_str(), "[appTest]");
        });
    }

    #[test]
    fn test_full_directive_decorator() {
        let code = r#"
            import {Directive, Input, Output, HostBinding, HostListener} from '@angular/core';
            @Directive({
                selector: '[appComplete]',
                standalone: true,
                exportAs: 'complete',
                host: {
                    'class': 'complete-directive',
                    '[class.active]': 'isActive',
                    '(click)': 'onClick()'
                },
                hostDirectives: [TooltipDirective]
            })
            class CompleteDirective {
                @Input() inputValue: string;
                @Output() outputEvent = new EventEmitter<string>();
                @HostBinding('attr.role') role = 'button';
                @HostListener('mouseenter') onMouseEnter() {}
            }
        "#;
        assert_directive_metadata(code, |meta| {
            assert_eq!(meta.selector.as_ref().unwrap().as_str(), "[appComplete]");
            assert!(meta.is_standalone);
            assert_eq!(meta.export_as.len(), 1);
            assert_eq!(meta.export_as[0].as_str(), "complete");
            assert_eq!(meta.host.class_attr.as_ref().unwrap().as_str(), "complete-directive");
            // 2 from decorator + 1 from @HostBinding
            assert_eq!(meta.host.properties.len(), 2);
            // 1 from decorator + 1 from @HostListener
            assert_eq!(meta.host.listeners.len(), 2);
            assert_eq!(meta.host_directives.len(), 1);
            assert_eq!(meta.inputs.len(), 1);
            assert_eq!(meta.outputs.len(), 1);
        });
    }

    #[test]
    fn test_directive_without_inheritance() {
        // A directive that does NOT extend any base class
        // should have uses_inheritance = false
        let code = r#"
            import {Directive} from '@angular/core';
            @Directive({ selector: '[appTest]' })
            class TestDirective {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert!(!meta.uses_inheritance, "Should not have inheritance");
        });
    }

    #[test]
    fn test_directive_with_inheritance() {
        // A directive that extends a base class
        // should have uses_inheritance = true
        let code = r#"
            import {Directive} from '@angular/core';
            @Directive({ selector: '[appChild]' })
            class ChildDirective extends BaseDirective {}
        "#;
        assert_directive_metadata(code, |meta| {
            assert!(meta.uses_inheritance, "Should have inheritance");
        });
    }

    #[test]
    fn test_directive_optional_with_nullable_type() {
        // Regression test for issue #285:
        // `@Optional() svc: MyService | null` must resolve the token to `MyService`.
        let code = r#"
            import {Directive, Optional} from '@angular/core';
            @Directive({ selector: '[myDir]' })
            class MyDirective {
                constructor(@Optional() private svc: MyService | null) {}
            }
        "#;
        assert_directive_metadata(code, |meta| {
            let deps = meta.deps.as_ref().expect("Directive should have deps");
            assert_eq!(deps.len(), 1);
            let dep = &deps[0];
            assert!(dep.optional, "Should have optional flag");
            let token = dep.token.as_ref().expect("token should resolve to MyService");
            if let crate::output::ast::OutputExpression::ReadVar(var) = token {
                assert_eq!(var.name.as_str(), "MyService");
            } else {
                panic!("expected ReadVar token, got {:?}", token);
            }
        });
    }

    #[test]
    fn test_extract_param_token_returns_read_var_not_read_prop() {
        // Regression test for bug where extract_param_token() returned
        // ReadProp(i0.TypeName) with hardcoded i0, instead of a bare
        // ReadVar(TypeName). The ReadProp prevented resolve_factory_dep_namespaces()
        // from processing the tokens (it only handles ReadVar tokens), causing
        // all directive constructor deps to be assigned the wrong namespace.
        //
        // The fix: Changed extract_param_token to return ReadVar(TypeName)
        // matching the pattern used by injectable, pipe, and ng_module extractors.
        let code = r#"
            import {Directive} from '@angular/core';
            @Directive({ selector: '[myDir]' })
            class MyDirective {
                constructor(private store: Store, private svc: SomeService) {}
            }
        "#;
        assert_directive_metadata(code, |meta| {
            // Should have 2 constructor deps
            let deps = meta.deps.as_ref().expect("Directive should have deps");
            assert_eq!(deps.len(), 2, "Should have 2 constructor deps");

            // Each dep token should be a ReadVar (bare identifier), NOT a ReadProp
            // ReadVar tokens can be resolved by resolve_factory_dep_namespaces()
            // to the correct namespace prefix (e.g., i1.Store instead of i0.Store)
            for (i, dep) in deps.iter().enumerate() {
                let token = dep.token.as_ref().unwrap_or_else(|| {
                    panic!("Dep {} should have a token", i);
                });
                assert!(
                    matches!(token, crate::output::ast::OutputExpression::ReadVar(_)),
                    "Dep {} token should be ReadVar (bare identifier), but got ReadProp or other. \
                     This means resolve_factory_dep_namespaces() cannot process it.",
                    i
                );
            }

            // Verify the specific token names
            if let crate::output::ast::OutputExpression::ReadVar(var) =
                deps[0].token.as_ref().unwrap()
            {
                assert_eq!(var.name.as_str(), "Store", "First dep should be Store");
            }
            if let crate::output::ast::OutputExpression::ReadVar(var) =
                deps[1].token.as_ref().unwrap()
            {
                assert_eq!(var.name.as_str(), "SomeService", "Second dep should be SomeService");
            }
        });
    }
}
