//! The errors ngtsc's decorator handlers raise for the arguments of
//! `@Component`, `@Directive`, `@Pipe`, `@NgModule`, `@Injectable` and
//! `@Service`: a decorator that isn't called, or called with the wrong number
//! of arguments or something other than an object literal, and the fields of
//! `@Pipe`, `@NgModule`, `@Injectable` and `@Service`. The fields of
//! `@Component` and `@Directive` have their own checks.

use oxc_ast::ast::{
    Argument, CallExpression, Class, ClassElement, Decorator, Expression, MethodDefinitionKind,
    ObjectExpression,
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_span::{GetSpan, Span};

use super::class_errors::{
    LocalImport, Trail, depends_on_imports, is_no_reference, listed_origin, outside_call,
    schemas_error, source_elements, spread_sources, with_other_files, with_this_file,
    written_elements, written_property,
};
use crate::diagnostics::{ErrorCode, FatalError, ng_error, ng_warning};
use crate::directive::{
    CtorKind, Evaluator, InheritedCtor, ListedOrigins, RefKind, StringConsts, Value,
    angular_class_decorator, angular_core_decorator, angular_member_decorator,
    class_decorator_config, config_property, decorator_written_name, evaluate_boolean, member_name,
    unwrap_expression, value_error, value_node_span,
};
use crate::ng_module::module_with_providers::OutsideCall;
use crate::pipe::pipe_has_no_metadata;

/// The decorator that decides what ngtsc compiles `class` to, with its name:
/// `@Component`, `@Directive`, `@Pipe` or `@NgModule`. `Err` when the class has
/// two of these, which ngtsc compiles to nothing.
pub(crate) fn primary_decorator<'a>(
    class: &'a Class<'a>,
    consts: &StringConsts<'a>,
) -> Result<Option<(&'static str, &'a Decorator<'a>)>, OxcDiagnostic> {
    let mut primary: Option<(&'static str, &'a Decorator<'a>)> = None;
    for decorator in &class.decorators {
        let Some(name) = angular_class_decorator(decorator, consts) else { continue };
        if name == "Injectable" {
            continue;
        }
        match primary {
            None => primary = Some((name, decorator)),
            Some((other, _)) if other == name => {}
            Some(_) => {
                let message = "Two incompatible decorators on class";
                return Err(ng_error(ErrorCode::DecoratorCollision, message)
                    .with_label(class_node_span(class, consts)));
            }
        }
    }
    Ok(primary)
}

const LIFECYCLE_HOOKS: &[&str] = &[
    "ngOnChanges",
    "ngOnInit",
    "ngOnDestroy",
    "ngDoCheck",
    "ngAfterViewInit",
    "ngAfterViewChecked",
    "ngAfterContentInit",
    "ngAfterContentChecked",
];

/// NG2007 for a class without any decorator that has a lifecycle hook or a
/// member with one of Angular's decorators
/// (`DirectiveDecoratorHandler.findClassFieldWithAngularFeatures`). A member
/// without a name for ngtsc, such as `['ngOnInit']() {}`, doesn't count.
pub(super) fn undecorated_class_error<'a>(
    class: &'a Class<'a>,
    consts: &StringConsts<'a>,
) -> Option<OxcDiagnostic> {
    let id = class.id.as_ref()?;
    if !class.decorators.is_empty() {
        return None;
    }
    let uses_angular = class.body.body.iter().any(|member| {
        let is_hook = || {
            matches!(member, ClassElement::MethodDefinition(method)
                if !method.r#static && method.kind == MethodDefinitionKind::Method)
                && member_name(member).is_some_and(|name| LIFECYCLE_HOOKS.contains(&&*name))
        };
        let decorators = match member {
            ClassElement::MethodDefinition(member) => &member.decorators,
            ClassElement::PropertyDefinition(member) => &member.decorators,
            ClassElement::AccessorProperty(member) => &member.decorators,
            _ => return false,
        };
        is_hook()
            || (decorators.iter().any(|d| angular_member_decorator(d, Some(consts)).is_some())
                && member_name(member).is_some())
    });
    uses_angular.then(|| {
        ng_error(
            ErrorCode::UndecoratedClassUsingAngularFeatures,
            "Class is using Angular features but is not decorated. Please add an explicit Angular \
             decorator.",
        )
        .with_label(id.span)
    })
}

/// The arguments of a decorator, `None` when it isn't called.
fn arguments<'a>(decorator: &'a Decorator<'a>) -> Option<&'a [Argument<'a>]> {
    match &decorator.expression {
        Expression::CallExpression(call) => Some(&call.arguments),
        _ => None,
    }
}

/// Where ngtsc reports an argument that isn't an object literal: inside the
/// parentheses and `as` casts it reads through.
fn unwrapped_span<'a>(argument: &'a Argument<'a>) -> Span {
    argument.as_expression().map_or_else(|| argument.span(), |expr| unwrap_expression(expr).span())
}

fn not_called(name: &str, decorator: &Decorator<'_>) -> FatalError {
    FatalError::new(
        ErrorCode::DecoratorNotCalled,
        format!("@{name} must be called"),
        decorator.span,
    )
}

/// NG1001 or NG1002 for a `@Component` or `@Directive`
/// (`extractDirectiveMetadata`). Without a call or an argument it has no fields.
pub(super) fn directive_argument_error<'a>(decorator: &'a Decorator<'a>) -> Option<FatalError> {
    let name = decorator_written_name(decorator);
    match arguments(decorator)? {
        [] => None,
        [argument] => class_decorator_config(decorator).is_none().then(|| {
            FatalError::new(
                ErrorCode::DecoratorArgNotLiteral,
                format!("@{name} argument must be an object literal"),
                unwrapped_span(argument),
            )
        }),
        _ => Some(FatalError::new(
            ErrorCode::DecoratorArityWrong,
            format!("Incorrect number of arguments to @{name} decorator"),
            decorator.span,
        )),
    }
}

/// NG2023 for a component, directive or pipe with `standalone: false`, which
/// `strictStandalone` forbids. It doesn't end the analysis of the class since v22.1.4
/// (`AngularVersion::keeps_strict_standalone_metadata`).
pub(super) fn strict_standalone_error<'a>(
    kind: &str,
    decorator: &'a Decorator<'a>,
    consts: &StringConsts<'a>,
) -> Option<OxcDiagnostic> {
    let allowed = match kind {
        "Component" | "Directive" => "components/directives",
        "Pipe" => "pipes",
        _ => return None,
    };
    let expr = config_property(class_decorator_config(decorator)?, "standalone")?;
    if !matches!(evaluate_boolean(expr, consts), Ok(false)) {
        return None;
    }
    let message =
        format!("Only standalone {allowed} are allowed when 'strictStandalone' is enabled.");
    Some(ng_error(ErrorCode::NonStandaloneNotAllowed, message).with_label(expr.span()))
}

/// The first error of a `@Pipe` and its fields (`PipeDecoratorHandler.analyze`).
pub(super) fn pipe_error<'a>(
    decorator: &'a Decorator<'a>,
    consts: &StringConsts<'a>,
) -> Option<FatalError> {
    let Some(arguments) = arguments(decorator) else { return Some(not_called("Pipe", decorator)) };
    if consts.angular_version().is_none_or(|v| v.supports_pipe_without_metadata()) {
        // `@Pipe()` and `@Pipe(null!)` stand for a pipe without a name.
        if pipe_has_no_metadata(decorator) {
            return None;
        }
    } else if arguments.len() != 1 {
        return Some(FatalError::new(
            ErrorCode::DecoratorArityWrong,
            "@Pipe must have exactly one argument",
            decorator.span,
        ));
    }
    let argument = arguments.first()?;
    let span = unwrapped_span(argument);
    let Some(config) = class_decorator_config(decorator) else {
        return Some(FatalError::new(
            ErrorCode::DecoratorArgNotLiteral,
            "@Pipe must have a literal argument",
            span,
        ));
    };
    let Some(name) = config_property(config, "name") else {
        return Some(FatalError::new(
            ErrorCode::PipeMissingName,
            "@Pipe decorator is missing name field",
            span,
        ));
    };
    if !matches!(name, Expression::StringLiteral(_)) {
        let value = Evaluator::new(consts).evaluate(name);
        if value.as_str().is_none() {
            let message = || "@Pipe.name must be a string".to_string();
            let error = value_error("@Pipe.name", message, &value, name.span(), consts);
            if let Some(error) = error {
                return Some(error.traced(&value, name, &Evaluator::new(consts)));
            }
        }
    }
    [("pure", "@Pipe.pure must be a boolean"), ("standalone", "standalone flag must be a boolean")]
        .into_iter()
        .find_map(|(field, message)| {
            let expr = config_property(config, field)?;
            let value = evaluate_boolean(expr, consts).err()?;
            let subject = format!("@Pipe.{field}");
            let error = value_error(&subject, || message.to_string(), &value, expr.span(), consts)?;
            Some(error.traced(&value, expr, &Evaluator::new(consts)))
        })
}

/// Whether the arguments of Angular's `decorator`, which is `name`, are an error in every version,
/// so that ngtsc has no metadata from it.
pub(crate) fn has_wrong_arguments<'a>(name: &str, decorator: &'a Decorator<'a>) -> bool {
    match name {
        "Component" | "Directive" => directive_argument_error(decorator).is_some(),
        "Injectable" => injectable_argument_error(decorator).is_some(),
        "NgModule" | "Pipe" => match arguments(decorator) {
            Some([]) => false,
            Some([_]) => {
                class_decorator_config(decorator).is_none()
                    && !(name == "Pipe" && pipe_has_no_metadata(decorator))
            }
            _ => true,
        },
        _ => false,
    }
}

/// The first error of an `@Injectable` and its fields, or else of a static
/// `ɵprov`, which ngtsc throws for when it compiles the class.
pub(super) fn injectable_error<'a>(
    class: &'a Class<'a>,
    decorator: &'a Decorator<'a>,
) -> Option<FatalError> {
    injectable_argument_error(decorator).or_else(|| duplicate_prov(class, "Injectables"))
}

/// The error of the arguments of an `@Injectable` (`extractInjectableMetadata`).
pub(super) fn injectable_argument_error<'a>(decorator: &'a Decorator<'a>) -> Option<FatalError> {
    let Some(arguments) = arguments(decorator) else {
        return Some(not_called("Injectable", decorator));
    };
    match arguments {
        [] => {}
        [Argument::ObjectExpression(config)] => {
            let has = |name| config_property(config, name).is_some();
            if (has("useClass") || has("useFactory"))
                && let Some(deps) = config_property(config, "deps")
                && !matches!(deps, Expression::ArrayExpression(_))
            {
                return Some(FatalError::new(
                    ErrorCode::ValueNotLiteral,
                    "@Injectable deps metadata must be an inline array",
                    deps.span(),
                ));
            }
        }
        [argument] => {
            return Some(FatalError::new(
                ErrorCode::DecoratorArgNotLiteral,
                "@Injectable argument must be an object literal",
                argument.span(),
            ));
        }
        _ => return Some(too_many_arguments("Injectable", arguments)),
    }
    None
}

/// The first error of a `@Service` class (`ServiceDecoratorHandler`).
/// `inherited_ctor` finds the constructor of its bases.
pub(super) fn service_error<'a>(
    class: &'a Class<'a>,
    decorator: &'a Decorator<'a>,
    consts: &StringConsts<'a>,
    inherited_ctor: impl FnOnce() -> Option<InheritedCtor>,
) -> Option<OxcDiagnostic> {
    if let Some(error) = service_argument_error(decorator) {
        return Some(error.into());
    }
    if let Some(error) = service_collision_error(class, consts) {
        return Some(error);
    }
    // The `ɵfac` of a service has no deps: a parameter would be `undefined`.
    let name = class.id.as_ref().map_or(class.span, |id| id.span);
    let has_ctor_params = match crate::util::find_constructor(class) {
        Some(ctor) => !ctor.value.params.items.is_empty() || ctor.value.params.rest.is_some(),
        None => match inherited_ctor() {
            Some(ctor) if ctor.kind == CtorKind::Circular => {
                return Some(ctor.circular_error(name));
            }
            ctor => ctor.is_some_and(|ctor| ctor.kind != CtorKind::Empty),
        },
    };
    if has_ctor_params {
        return Some(
            ng_error(
                ErrorCode::ServiceConstructorDi,
                "@Service class cannot use constructor dependency injection. Use the `inject` \
                 function instead.",
            )
            .with_label(name),
        );
    }
    duplicate_prov(class, "Services").map(OxcDiagnostic::from)
}

/// NG1006 for another decorator of Angular on a `@Service` class. ngtsc goes on
/// with the class.
pub(super) fn service_collision_error<'a>(
    class: &'a Class<'a>,
    consts: &StringConsts<'a>,
) -> Option<OxcDiagnostic> {
    let other = class.decorators.iter().find(|d| angular_class_decorator(d, consts).is_some())?;
    let message = "Cannot apply more than one Angular decorator on an @Service class.";
    Some(ng_error(ErrorCode::DecoratorCollision, message).with_label(other.span))
}

/// The first error of the argument of a `@Service` (`extractServiceMetadata`).
pub(super) fn service_argument_error<'a>(decorator: &'a Decorator<'a>) -> Option<FatalError> {
    let Some(arguments) = arguments(decorator) else {
        return Some(not_called("Service", decorator));
    };
    match arguments {
        [] => {}
        [Argument::ObjectExpression(config)] => {
            let auto_provided = config_property(config, "autoProvided");
            if auto_provided.is_some_and(|expr| !matches!(expr, Expression::BooleanLiteral(_))) {
                return Some(FatalError::new(
                    ErrorCode::ValueHasWrongType,
                    "`autoProvided` property must be a boolean literal",
                    config.span,
                ));
            }
        }
        [argument] => {
            return Some(FatalError::new(
                ErrorCode::DecoratorArgNotLiteral,
                "@Service argument must be an object literal",
                argument.span(),
            ));
        }
        _ => return Some(too_many_arguments("Service", arguments)),
    }
    None
}

/// ngtsc reports the third argument, and crashes when there are only two.
fn too_many_arguments(name: &str, arguments: &[Argument<'_>]) -> FatalError {
    FatalError::new(
        ErrorCode::DecoratorArityWrong,
        format!("Too many arguments to @{name}"),
        arguments.get(2).unwrap_or(&arguments[1]).span(),
    )
}

fn duplicate_prov(class: &Class<'_>, kind: &str) -> Option<FatalError> {
    let member = class.body.body.iter().find(|member| {
        !matches!(member, ClassElement::StaticBlock(_))
            && member.static_name().is_some_and(|name| name == "ɵprov")
    })?;
    let span = member.property_key().map_or_else(|| member.span(), GetSpan::span);
    Some(FatalError::new(
        ErrorCode::InjectableDuplicateProv,
        format!(
            "{kind} cannot contain a static ɵprov property, because the compiler is going to \
             generate one."
        ),
        span,
    ))
}

/// The `@Service` of `@angular/core` on `class`, called or not.
pub(super) fn find_service_decorator<'a>(
    class: &'a Class<'a>,
    consts: &StringConsts<'_>,
) -> Option<&'a Decorator<'a>> {
    class
        .decorators
        .iter()
        .find(|d| angular_core_decorator(d, Some(consts), &["Service"]).is_some())
}

/// The classes in a list of an NgModule.
#[derive(Default)]
pub(super) struct ModuleList<'a> {
    pub(super) entries: std::vec::Vec<ModuleEntry<'a>>,
    /// Whether the list has something this file doesn't show, except what comes
    /// from Angular's own packages.
    pub(super) has_others: bool,
    /// The error for the first class that the output can't import.
    unimportable: Option<FatalError>,
}

pub(super) enum ModuleEntry<'a> {
    /// A class of this file.
    Class(LocalImport<'a>),
    /// One of another file that ngtsc doesn't take there, and where the list names it.
    Fault(ForeignFault, Span),
}

impl<'a> ModuleList<'a> {
    /// The classes of this file.
    pub(super) fn classes(&self) -> impl Iterator<Item = &LocalImport<'a>> {
        self.entries.iter().filter_map(|entry| match entry {
            ModuleEntry::Class(class) => Some(class),
            ModuleEntry::Fault(..) => None,
        })
    }
}

/// What the cross-file analysis reads for an entry of an NgModule's list that is imported.
pub(crate) struct ForeignEntry {
    /// How many entries it stands for: those of a list that it names.
    pub(crate) count: usize,
    /// Whether it is a list, and not a class or `ModuleWithProviders`.
    pub(crate) is_list: bool,
    pub(crate) faults: std::vec::Vec<ForeignFault>,
}

/// A declaration of another file that ngtsc doesn't take in an NgModule's list.
pub(crate) struct ForeignFault {
    /// Its name there.
    pub(crate) name: String,
    pub(crate) kind: ForeignFaultKind,
    /// Whether the entry is a name of this declaration, and not a list that has it.
    pub(crate) is_named: bool,
}

#[cfg_attr(not(feature = "cross_file_elision"), expect(dead_code))]
pub(crate) enum ForeignFaultKind {
    /// It is no class.
    NoClass,
    /// It is a class of a declaration file, which no NgModule can declare.
    Compiled,
    /// It is an NgModule, in `declarations`.
    NgModule,
    /// It is a standalone component, directive or pipe, in `declarations`.
    Standalone(&'static str),
    /// It is a standalone component or directive, in `bootstrap`.
    StandaloneBootstrap,
    /// It is one of a declaration file that isn't standalone, in `imports`.
    NotStandalone(&'static str),
    /// It is an NgModule of a declaration file that exports what is no class.
    Poisoned,
    /// It is a class without an Angular decorator.
    Undecorated(ForeignFile),
    /// It is a class that the output can't import, for this reason.
    Unimportable(String),
}

/// The kind of the file of a class, as ngtsc's advice about it tells them apart. A declaration
/// file comes with the package it is imported from.
#[cfg_attr(not(feature = "cross_file_elision"), expect(dead_code))]
pub(crate) enum ForeignFile {
    Source,
    Library(Option<String>),
    Dependency(Option<String>),
}

/// An entry of an NgModule's list that another file has.
#[cfg_attr(not(feature = "cross_file_elision"), expect(dead_code))]
#[derive(Clone, Copy)]
pub(crate) enum ListEntry<'v, 'a> {
    Value(&'v Value<'a>),
    /// `X.forRoot()`.
    Call(&'a Expression<'a>),
}

/// Reads an entry of the list `name` of an NgModule that is imported. `None` when it can't.
pub(super) type ReadForeign<'s, 'a> =
    &'s dyn Fn(ListEntry<'_, 'a>, &'static str) -> Option<ForeignEntry>;

/// The lists of an `@NgModule`, for the checks of its scope.
#[derive(Default)]
pub(super) struct ModuleLists<'a> {
    pub(super) declarations: ModuleList<'a>,
    pub(super) imports: ModuleList<'a>,
    pub(super) exports: ModuleList<'a>,
    pub(super) bootstrap: ModuleList<'a>,
}

/// ngtsc's `resolveTypeList` for the field `name` of the NgModule `class_name`.
struct ReadList<'c, 'a> {
    consts: &'c StringConsts<'a>,
    evaluator: &'c Evaluator<'c, 'a>,
    expr: &'a Expression<'a>,
    name: &'static str,
    class_name: &'a str,
    /// The name of the NgModule there.
    class_span: Span,
    foreign: Option<ReadForeign<'c, 'a>>,
    /// The entries read so far.
    index: usize,
    /// Where the value that is read is in the one of `expr`.
    trail: Trail,
    origins: ListedOrigins<'a>,
    list: ModuleList<'a>,
}

/// An array that is read, up to its value at `next`.
struct Entries<'v, 'a> {
    values: &'v [Value<'a>],
    next: usize,
    written: Option<std::vec::Vec<Option<&'a Expression<'a>>>>,
    /// The expression that gives the array, and those that give its values.
    source: Option<&'a Expression<'a>>,
    sources: Option<std::vec::Vec<Option<&'a Expression<'a>>>>,
}

impl<'a> ReadList<'_, 'a> {
    fn read(&mut self, values: &[Value<'a>]) -> Result<(), FatalError> {
        // Without recursion: constants can nest arrays deeper than any stack.
        let mut entries = self.entries(values, Some(self.expr), Some(self.expr));
        let mut around = std::vec::Vec::new();
        loop {
            let index = entries.next;
            let Some(mut value) = entries.values.get(index) else {
                let Some(outer) = around.pop() else { return Ok(()) };
                entries = outer;
                self.trail.indices.pop();
                continue;
            };
            entries.next += 1;
            let mut written = entries.written.as_ref().and_then(|written| written[index]);
            // A `ModuleWithProviders` of this file.
            if let Some(module) = value.prop("ngModule") {
                value = &module.value;
                written = written_property(module, self.expr);
            }
            if let Value::Forward(class) = value {
                value = class;
            }
            self.trail.indices.push(index);
            if let Value::Array(values) = value {
                let source = entries.sources.as_ref().and_then(|sources| sources[index]);
                let inner = self.entries(values, written, source);
                around.push(std::mem::replace(&mut entries, inner));
                continue;
            }
            self.read_entry(value, written, &entries, index)?;
            self.trail.indices.pop();
        }
    }

    /// The array with the `values`, which is `written` in the list and comes from `source`.
    fn entries<'v>(
        &self,
        values: &'v [Value<'a>],
        written: Option<&'a Expression<'a>>,
        source: Option<&'a Expression<'a>>,
    ) -> Entries<'v, 'a> {
        let written = written
            .map(|written| written_elements(written, self.evaluator))
            .filter(|written| written.len() == values.len());
        let sources = source
            .filter(|_| values.iter().any(|value| value.is_array() || is_no_reference(value)))
            .map(|source| source_elements(source, self.evaluator, self.consts))
            .filter(|sources| sources.len() == values.len());
        Entries { values, next: 0, written, source, sources }
    }

    /// Reads `value`, or the module or class in it, which is the one at `index` of `entries`.
    fn read_entry(
        &mut self,
        value: &Value<'a>,
        written: Option<&'a Expression<'a>>,
        entries: &Entries<'_, 'a>,
        index: usize,
    ) -> Result<(), FatalError> {
        let source = entries.sources.as_ref().and_then(|sources| sources[index]);
        match value {
            Value::Reference { kind: RefKind::Class(class), .. } => {
                let origin = self.origin(value, written).unwrap_or_else(|| self.expr.span());
                self.list.entries.push(ModuleEntry::Class(LocalImport { class, origin }));
            }
            value
                if let Some(source) = source
                    && let Some((call, result)) = self.outside_call(value, source) =>
            {
                let message = self.message("a reference");
                if let Some(error) = result.error(call, &message, self.expr.span()) {
                    return Err(if result.is_dynamic() { self.traced(error) } else { error });
                }
                self.list.has_others = true;
                if let Some(read) = self.foreign
                    && let Some(entry) = read(ListEntry::Call(source), self.name)
                {
                    return self.read_foreign(entry, value, None);
                }
            }
            value if value.is_import() || !value.is_known() || is_typed_module(value) => {
                self.list.has_others |= !is_from_angular(value, self.consts);
                let entry =
                    self.foreign_entry(value).or_else(|| self.foreign_list(value, entries, index));
                if let Some(entry) = entry {
                    return self.read_foreign(entry, value, written);
                }
                if value.is_import()
                    && let Some(value) =
                        written.and_then(|written| self.no_reference(value, written))
                {
                    return Err(self.error(&value, "a reference", self.expr.span()));
                }
            }
            Value::Reference { .. } => {
                let node = value_node_span(value, self.expr.span(), self.consts.scope());
                return Err(self.error(value, "a class", node));
            }
            value => {
                let error = self.error(value, "a reference", self.expr.span());
                return Err(if value.is_dynamic() { self.traced(error) } else { error });
            }
        }
        self.index += 1;
        Ok(())
    }

    /// See [`outside_call`].
    fn outside_call(
        &self,
        value: &Value<'a>,
        source: &'a Expression<'a>,
    ) -> Option<(&'a CallExpression<'a>, OutsideCall)> {
        outside_call(value, source, matches!(self.name, "imports" | "exports"), self.consts)
    }

    /// The value of `written`, an import of what can't be read as a class or a list of them, when
    /// it's neither: `export {X} from './b'`, where `b.ts` has `export {X} from './a'`. Other names
    /// that a file doesn't export are left to TypeScript.
    fn no_reference(&self, value: &Value<'a>, written: &'a Expression<'a>) -> Option<Value<'a>> {
        let modules = matches!(self.name, "imports" | "exports");
        let evaluator = with_other_files(self.consts, modules);
        if !self.consts.reads_imports() || evaluator.lacks(value) {
            return None;
        }
        let value = evaluator.evaluate(written);
        let is_other = match &value {
            Value::Array(_) | Value::Reference { .. } | Value::Forward(_) => false,
            value => value.prop("ngModule").is_none(),
        };
        is_other.then_some(value)
    }

    fn foreign_entry(&self, value: &Value<'a>) -> Option<ForeignEntry> {
        if value.is_import() { self.foreign?(ListEntry::Value(value), self.name) } else { None }
    }

    /// The entries that `...LIST` adds as the `value` at `index` of `entries`.
    fn foreign_list(
        &self,
        value: &Value<'a>,
        entries: &Entries<'_, 'a>,
        index: usize,
    ) -> Option<ForeignEntry> {
        if !value.is_computed_unread() || self.foreign.is_none() {
            return None;
        }
        let sources = spread_sources(entries.source?, self.evaluator, self.consts);
        let is_known = sources.len() == entries.values.len();
        let spread = sources.get(index).filter(|_| is_known).copied().flatten()?;
        self.foreign_entry(&self.evaluator.evaluate(spread)).filter(|entry| entry.is_list)
    }

    /// See [`listed_origin`].
    fn origin(&self, class: &Value<'a>, written: Option<&'a Expression<'a>>) -> Option<Span> {
        let indices = self.trail.indices.iter().copied();
        let (origins, evaluator) = (&self.origins, self.evaluator);
        listed_origin(class, written, self.expr, indices, "ngModule", origins, evaluator)
    }

    /// Adds `entry`, the `value` that is `written` here.
    fn read_foreign(
        &mut self,
        entry: ForeignEntry,
        value: &Value<'a>,
        written: Option<&'a Expression<'a>>,
    ) -> Result<(), FatalError> {
        for fault in entry.faults {
            let named = if fault.is_named { self.origin(value, written) } else { None };
            let origin = named.unwrap_or_else(|| self.expr.span());
            match fault.kind {
                ForeignFaultKind::NoClass => {
                    return Err(self.no_class_error(&fault.name, origin));
                }
                ForeignFaultKind::Unimportable(reason) => {
                    let origin = named.unwrap_or(self.class_span);
                    self.list.unimportable.get_or_insert_with(|| {
                        FatalError::import_failure("class", &fault.name, &reason, origin)
                    });
                }
                _ => self.list.entries.push(ModuleEntry::Fault(fault, origin)),
            }
        }
        self.index += entry.count;
        Ok(())
    }

    /// `error` with why ngtsc can't tell the entry that is read.
    #[cold]
    fn traced(&self, error: FatalError) -> FatalError {
        self.trail.traced(error, self.expr, self.evaluator)
    }

    fn error(&self, value: &Value<'a>, expected: &str, span: Span) -> FatalError {
        value.wrong_type_error(&self.message(expected), span, self.consts.scope())
    }

    /// The same for `name`, which another file declares (`"default"` for a class without a name).
    /// ngtsc reports it there.
    fn no_class_error(&self, name: &str, span: Span) -> FatalError {
        let message = self.message("a class");
        let value = match name {
            "default" => "an anonymous declaration".to_string(),
            name => format!("'{name}'"),
        };
        let message = format!("{message} Value is a reference to {value}.");
        FatalError::new(ErrorCode::ValueHasWrongType, message, span)
    }

    fn message(&self, expected: &str) -> String {
        let Self { index, name, class_name, .. } = self;
        format!(
            "Value at position {index} in the NgModule.{name} of {class_name} is not {expected}"
        )
    }
}

/// Whether `value` is what a function whose type is `ModuleWithProviders` gives.
fn is_typed_module(value: &Value<'_>) -> bool {
    matches!(value, Value::Reference { kind: RefKind::TypedModule(_), .. })
}

/// Whether `value` is imported from one of Angular's own packages.
fn is_from_angular(value: &Value<'_>, consts: &StringConsts<'_>) -> bool {
    let Value::Reference { kind: RefKind::Import { local, namespace, .. }, .. } = value else {
        return false;
    };
    local
        .or(*namespace)
        .and_then(|name| consts.scope().import(name))
        .is_some_and(|import| import.module.starts_with("@angular/"))
}

/// The fields of an `@NgModule`. `None` if it has none.
pub(super) fn ng_module_config<'a>(
    decorator: &'a Decorator<'a>,
) -> Result<Option<&'a ObjectExpression<'a>>, FatalError> {
    match arguments(decorator) {
        Some([]) => Ok(None),
        Some([argument]) => class_decorator_config(decorator).map(Some).ok_or_else(|| {
            FatalError::new(
                ErrorCode::DecoratorArgNotLiteral,
                "@NgModule argument must be an object literal",
                unwrapped_span(argument),
            )
        }),
        _ => Err(FatalError::new(
            ErrorCode::DecoratorArityWrong,
            "Incorrect number of arguments to @NgModule decorator",
            decorator.span,
        )),
    }
}

/// The errors of the fields of an `@NgModule` that come after those of its lists.
pub(super) fn ng_module_field_errors<'a>(
    config: &'a ObjectExpression<'a>,
    consts: &StringConsts<'a>,
) -> Result<std::vec::Vec<OxcDiagnostic>, FatalError> {
    let mut errors = std::vec::Vec::new();
    if let Some(schemas) = config_property(config, "schemas")
        && let Some(error) = schemas_error(schemas, "NgModule", consts)
    {
        if consts.angular_version().is_some_and(|it| !it.recovers_from_schemas_errors()) {
            return Err(error);
        }
        errors.push(error.into());
    }
    if let Some(Expression::StaticMemberExpression(id)) = config_property(config, "id")
        && id.property.name == "id"
        && matches!(&id.object, Expression::Identifier(object) if object.name == "module")
    {
        errors.push(
            ng_warning(
                ErrorCode::WarnNgmoduleIdUnnecessary,
                "Using 'module.id' for NgModule.id is a common anti-pattern that is ignored by \
                 the Angular compiler.",
            )
            .with_label(id.span),
        );
    }
    Ok(errors)
}

/// The errors of an `@NgModule` and its fields
/// (`NgModuleDecoratorHandler.analyze`), up to its constructor, with the
/// classes its lists name. `foreign` reads their imported entries. The errors
/// that leave ngtsc without metadata of the NgModule are an `Err`.
pub(super) fn ng_module_errors<'a>(
    class: &'a Class<'a>,
    decorator: &'a Decorator<'a>,
    consts: &StringConsts<'a>,
    is_standalone: impl Fn(&'a Class<'a>) -> bool,
    foreign: Option<ReadForeign<'_, 'a>>,
) -> Result<(std::vec::Vec<OxcDiagnostic>, ModuleLists<'a>), std::vec::Vec<FatalError>> {
    let one = |error: FatalError| vec![error];
    let mut errors = std::vec::Vec::new();
    let mut lists = ModuleLists::default();
    let Some(config) = ng_module_config(decorator).map_err(one)? else {
        return Ok((errors, lists));
    };

    let class_name = class.id.as_ref().map_or("", |id| id.name.as_str());
    let read = |name: &'static str| -> Result<ModuleList<'a>, FatalError> {
        let list = ModuleList::default();
        let Some(expr) = config_property(config, name) else { return Ok(list) };
        let modules = matches!(name, "imports" | "exports");
        let mut evaluator = with_this_file(consts, modules);
        let mut value = evaluator.evaluate(expr);
        if depends_on_imports(&value, expr, &evaluator, consts) {
            evaluator = with_other_files(consts, modules);
            value = evaluator.evaluate(expr);
        }
        let mut read = ReadList {
            consts,
            evaluator: &evaluator,
            expr,
            name,
            class_name,
            class_span: class.id.as_ref().map_or(class.span, |id| id.span),
            foreign,
            index: 0,
            trail: Trail::default(),
            origins: ListedOrigins::default(),
            list,
        };
        let no_array =
            || format!("Expected array when reading the NgModule.{name} of {class_name}");
        let is_no_array = |value: &Value<'a>| {
            value.is_known() && !value.is_array() && !value.is_import() && !is_typed_module(value)
        };
        let is_import_no_array = |value: &Value<'a>| {
            let Value::Reference { kind: RefKind::Import { target, .. }, .. } = value else {
                return false;
            };
            target.is_some()
        };
        // A `forwardRef` around the whole list stands for its value.
        let unwrapped = |value| if let Value::Forward(value) = value { *value } else { value };
        match unwrapped(value) {
            Value::Array(values) => read.read(&values)?,
            value if is_no_array(&value) => {
                let error = value.wrong_type_error(&no_array(), expr.span(), consts.scope());
                return Err(error.traced(&value, expr, &evaluator));
            }
            value => {
                read.list.has_others = true;
                if let Some((call, result)) = read.outside_call(&value, expr)
                    && let Some(error) = result.not_an_array(call, &no_array(), expr.span())
                {
                    return Err(if result.is_dynamic() { read.traced(error) } else { error });
                }
                if let Some(entry) = read.foreign_entry(&value).filter(|entry| entry.is_list) {
                    read.read_foreign(entry, &value, None)?;
                } else if value.is_import() {
                    // The file has no list, or lists that can't be told.
                    let evaluator = with_other_files(consts, modules);
                    let value = unwrapped(evaluator.evaluate(expr));
                    if is_no_array(&value) || is_import_no_array(&value) {
                        let error =
                            value.wrong_type_error(&no_array(), expr.span(), consts.scope());
                        return Err(error.traced(&value, expr, &evaluator));
                    }
                }
            }
        }
        Ok(read.list)
    };
    lists.declarations = read("declarations").map_err(one)?;
    let compiled = lists.declarations.entries.iter().filter_map(|entry| {
        let ModuleEntry::Fault(fault, origin) = entry else { return None };
        let ForeignFaultKind::Compiled = fault.kind else { return None };
        let message = format!(
            "Cannot declare '{}' in an NgModule as it's not a part of the current compilation.",
            fault.name
        );
        Some(FatalError::new(ErrorCode::NgmoduleInvalidDeclaration, message, *origin))
    });
    let compiled: std::vec::Vec<_> = compiled.collect();
    if !compiled.is_empty() {
        return Err(compiled);
    }
    lists.imports = read("imports").map_err(one)?;
    lists.exports = read("exports").map_err(one)?;
    lists.bootstrap = read("bootstrap").map_err(one)?;
    let ModuleLists { bootstrap, declarations, imports, exports } = &mut lists;
    for list in [bootstrap, declarations, imports, exports] {
        if let Some(error) = list.unimportable.take() {
            return Err(vec![error]);
        }
    }
    for bootstrap in &lists.bootstrap.entries {
        let (name, origin) = match bootstrap {
            ModuleEntry::Class(local) => match &local.class.id {
                Some(id) if is_standalone(local.class) => (id.name.as_str(), local.origin),
                _ => continue,
            },
            ModuleEntry::Fault(fault, origin) => match fault.kind {
                ForeignFaultKind::StandaloneBootstrap => (fault.name.as_str(), *origin),
                _ => continue,
            },
        };
        let message = format!(
            "The `{name}` class is a standalone component, which can not be used in the \
             `@NgModule.bootstrap` array. Use the `bootstrapApplication` function for bootstrap \
             instead."
        );
        let hint = "The 'bootstrap' array is present on this NgModule.";
        errors.push(
            ng_error(ErrorCode::NgmoduleBootstrapIsStandalone, message)
                .with_label(origin)
                .and_label(class_node_span(class, consts).label(hint)),
        );
    }
    // An error that is fatal loses the errors before it.
    errors.extend(ng_module_field_errors(config, consts).map_err(one)?);
    Ok((errors, lists))
}

/// The span TypeScript gives a class declaration: with its decorators and
/// `export`.
pub(super) fn class_node_span(class: &Class<'_>, consts: &StringConsts<'_>) -> Span {
    let mut span = class.span;
    if let Some(decorator) = class.decorators.first() {
        span.start = span.start.min(decorator.span.start);
    }
    // A top-level `export class C {}` starts at `export`.
    let statement = consts.program().and_then(|program| {
        let at = program.body.partition_point(|statement| statement.span().end < span.end);
        program.body.get(at).map(GetSpan::span)
    });
    if let Some(statement) = statement
        && statement.end == span.end
        && statement.start <= class.span.start
    {
        span.start = span.start.min(statement.start);
    }
    span
}
