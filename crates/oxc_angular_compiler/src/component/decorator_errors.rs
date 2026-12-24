//! The errors ngtsc's decorator handlers raise for the arguments of
//! `@Component`, `@Directive`, `@Pipe`, `@NgModule`, `@Injectable` and
//! `@Service`: a decorator that isn't called, or called with the wrong number
//! of arguments or something other than an object literal, and the fields of
//! `@Pipe`, `@NgModule`, `@Injectable` and `@Service`. The fields of
//! `@Component` and `@Directive` have their own checks.

use oxc_ast::ast::{
    Argument, Class, ClassElement, Decorator, Expression, MethodDefinitionKind, ObjectExpression,
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_span::{GetSpan, Span};

use super::class_errors::{
    LocalImport, is_certain, reference_origin, schemas_error, source_elements, written_elements,
};
use crate::diagnostics::{ErrorCode, FatalError, ng_error, ng_warning};
use crate::directive::{
    CtorKind, Evaluator, InheritedCtor, RefKind, StringConsts, Value, angular_class_decorator,
    angular_core_decorator, angular_member_decorator, class_decorator_config, config_property,
    decorator_written_name, evaluate_boolean, member_name, unwrap_expression, value_error,
    value_node_span,
};
use crate::pipe::pipe_has_no_metadata;

/// The decorator that decides what ngtsc compiles `class` to, with its name:
/// `@Component`, `@Directive`, `@Pipe` or `@NgModule`. `Err` when the class has
/// two of these, which ngtsc compiles to nothing.
pub(super) fn primary_decorator<'a>(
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
            return Some(value_error("@Pipe.name", message, &value, name.span(), consts));
        }
    }
    [("pure", "@Pipe.pure must be a boolean"), ("standalone", "standalone flag must be a boolean")]
        .into_iter()
        .find_map(|(field, message)| {
            let expr = config_property(config, field)?;
            let value = evaluate_boolean(expr, consts).err()?;
            let subject = format!("@Pipe.{field}");
            Some(value_error(&subject, || message.to_string(), &value, expr.span(), consts))
        })
}

/// The first error of an `@Injectable` and its fields, or else of a static
/// `ɵprov`, which ngtsc throws for when it compiles the class.
pub(super) fn injectable_error<'a>(
    class: &'a Class<'a>,
    decorator: &'a Decorator<'a>,
) -> Option<FatalError> {
    injectable_argument_error(decorator).or_else(|| duplicate_prov(class, "Injectables"))
}

/// The first error of an `@Injectable` and its fields
/// (`extractInjectableMetadata`).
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
    let has_ctor_params = match crate::util::find_constructor(class) {
        Some(ctor) => !ctor.value.params.items.is_empty() || ctor.value.params.rest.is_some(),
        None => inherited_ctor().is_some_and(|ctor| ctor.kind != CtorKind::Empty),
    };
    if has_ctor_params {
        return Some(
            ng_error(
                ErrorCode::ServiceConstructorDi,
                "@Service class cannot use constructor dependency injection. Use the `inject` \
                 function instead.",
            )
            .with_label(class.id.as_ref().map_or(class.span, |id| id.span)),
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

/// The classes of this file in a list of an NgModule.
#[derive(Default)]
pub(super) struct ModuleList<'a> {
    pub(super) classes: std::vec::Vec<LocalImport<'a>>,
    /// Whether the list has something this file doesn't show, except what comes
    /// from Angular's own packages.
    pub(super) has_others: bool,
}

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
    /// The entries read so far.
    index: usize,
    list: ModuleList<'a>,
}

impl<'a> ReadList<'_, 'a> {
    fn read(
        &mut self,
        values: &[Value<'a>],
        written: Option<&'a Expression<'a>>,
        source: Option<&'a Expression<'a>>,
    ) -> Result<(), FatalError> {
        let written = written
            .map(|written| written_elements(written, self.evaluator))
            .filter(|written| written.len() == values.len());
        let sources = source
            .filter(|_| values.iter().any(|value| value.is_dynamic() || value.is_array()))
            .map(|source| source_elements(source, self.evaluator, self.consts))
            .filter(|sources| sources.len() == values.len());
        for (index, value) in values.iter().enumerate() {
            let mut written = written.as_ref().and_then(|written| written[index]);
            let source = sources.as_ref().and_then(|sources| sources[index]);
            let mut value = value;
            // A `ModuleWithProviders` of this file.
            if let Some(module) = value.prop("ngModule") {
                value = &module.value;
                written = written.and_then(|written| match unwrap_expression(written) {
                    Expression::ObjectExpression(_) => module.expr,
                    _ => None,
                });
            }
            if let Value::Forward(class) = value {
                value = class;
            }
            match value {
                Value::Array(values) => {
                    self.read(values, written, source)?;
                    continue;
                }
                Value::Reference { kind: RefKind::Class(class), .. } => {
                    let origin = written.and_then(|e| reference_origin(e, self.consts));
                    let origin = origin.unwrap_or_else(|| self.expr.span());
                    self.list.classes.push(LocalImport { class, origin });
                }
                value if !is_certain(value, source, self.consts) => {
                    self.list.has_others |= !is_from_angular(value, self.consts);
                }
                Value::Reference { .. } => {
                    let node = value_node_span(value, self.expr.span(), self.consts.scope());
                    return Err(self.error(value, "a class", node));
                }
                value => return Err(self.error(value, "a reference", self.expr.span())),
            }
            self.index += 1;
        }
        Ok(())
    }

    fn error(&self, value: &Value<'a>, expected: &str, span: Span) -> FatalError {
        let Self { index, name, class_name, .. } = self;
        let message = format!(
            "Value at position {index} in the NgModule.{name} of {class_name} is not {expected}"
        );
        value.wrong_type_error(&message, span, self.consts.scope())
    }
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

/// The errors of an `@NgModule` and its fields
/// (`NgModuleDecoratorHandler.analyze`), up to its constructor, with the
/// classes its lists name. An error that ngtsc throws is an `Err`.
pub(super) fn ng_module_errors<'a>(
    class: &'a Class<'a>,
    decorator: &'a Decorator<'a>,
    consts: &StringConsts<'a>,
    is_standalone: impl Fn(&'a Class<'a>) -> bool,
) -> Result<(std::vec::Vec<OxcDiagnostic>, ModuleLists<'a>), FatalError> {
    let config: Option<&'a ObjectExpression<'a>> = match arguments(decorator) {
        Some([]) => None,
        Some([argument]) => Some(class_decorator_config(decorator).ok_or_else(|| {
            FatalError::new(
                ErrorCode::DecoratorArgNotLiteral,
                "@NgModule argument must be an object literal",
                unwrapped_span(argument),
            )
        })?),
        _ => {
            return Err(FatalError::new(
                ErrorCode::DecoratorArityWrong,
                "Incorrect number of arguments to @NgModule decorator",
                decorator.span,
            ));
        }
    };
    let mut errors = std::vec::Vec::new();
    let mut lists = ModuleLists::default();
    let Some(config) = config else { return Ok((errors, lists)) };

    let evaluator = Evaluator::this_file(consts);
    let class_name = class.id.as_ref().map_or("", |id| id.name.as_str());
    let read = |name: &'static str| -> Result<ModuleList<'a>, FatalError> {
        let list = ModuleList::default();
        let Some(expr) = config_property(config, name) else { return Ok(list) };
        let mut read =
            ReadList { consts, evaluator: &evaluator, expr, name, class_name, index: 0, list };
        match evaluator.evaluate(expr) {
            Value::Array(values) => read.read(&values, Some(expr), Some(expr))?,
            value if is_certain(&value, Some(expr), consts) => {
                let message =
                    format!("Expected array when reading the NgModule.{name} of {class_name}");
                return Err(value.wrong_type_error(&message, expr.span(), consts.scope()));
            }
            _ => read.list.has_others = true,
        }
        Ok(read.list)
    };
    lists.declarations = read("declarations")?;
    lists.imports = read("imports")?;
    lists.exports = read("exports")?;
    lists.bootstrap = read("bootstrap")?;
    for bootstrap in &lists.bootstrap.classes {
        if let Some(id) = &bootstrap.class.id
            && is_standalone(bootstrap.class)
        {
            let message = format!(
                "The `{}` class is a standalone component, which can not be used in the \
                 `@NgModule.bootstrap` array. Use the `bootstrapApplication` function for \
                 bootstrap instead.",
                id.name
            );
            let hint = "The 'bootstrap' array is present on this NgModule.";
            errors.push(
                ng_error(ErrorCode::NgmoduleBootstrapIsStandalone, message)
                    .with_label(bootstrap.origin)
                    .and_label(class_node_span(class, consts).label(hint)),
            );
        }
    }
    if let Some(schemas) = config_property(config, "schemas") {
        errors.extend(schemas_error(schemas, "NgModule", consts).map(OxcDiagnostic::from));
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
