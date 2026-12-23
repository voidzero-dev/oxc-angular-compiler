//! Angular property decorator parsing.
//!
//! This module extracts metadata from property-level Angular decorators:
//! - `@Input()` - for input property bindings
//! - `@Output()` - for output event bindings
//! - `@ViewChild()` / `@ViewChildren()` - for view queries
//! - `@ContentChild()` / `@ContentChildren()` - for content queries
//! - `@HostBinding()` - for host property bindings
//! - `@HostListener()` - for host event listeners
//!
//! These decorators are found on class properties and methods, and define
//! how the directive/component interacts with its parent context.

use oxc_allocator::{Allocator, Vec};
use oxc_ast::ast::{
    Argument, ArrayExpressionElement, CallExpression, Class, ClassElement, Decorator, Expression,
    MethodDefinitionKind, ObjectPropertyKind, PropertyKey, TSAccessibility,
};
use oxc_span::{GetSpan, Span};
use oxc_str::Ident;

use super::evaluator::{Evaluator, Value};
use super::metadata::{QueryPredicate, R3InputMetadata, R3QueryMetadata};
use crate::output::ast::OutputExpression;
use crate::output::oxc_converter::{convert_oxc_expression, make_raw_source};
use crate::r3::CORE;
use crate::util::lone_surrogate::{js_str_to_ident, js_str_to_str};

// ============================================================================
// Helper Functions
// ============================================================================

/// Whether `name` is a namespace import of `@angular/core`
/// (`import * as core from '@angular/core'`) in the file `consts` was collected
/// from. Without the file (`None`), no name is.
///
/// ngtsc only reads a namespaced member decorator (`@core.Input()`) or
/// `core.forwardRef(...)` through such an import (`getImportOfIdentifier`).
fn is_core_namespace(consts: Option<&super::StringConsts<'_>>, name: &str) -> bool {
    consts
        .and_then(|consts| consts.scope().import(name))
        .is_some_and(|import| import.module == CORE && import.imported.is_none())
}

/// Angular's member decorators, which are compiled into the definition.
const MEMBER_DECORATORS: &[&str] = &[
    "Input",
    "Output",
    "HostBinding",
    "HostListener",
    "ViewChild",
    "ViewChildren",
    "ContentChild",
    "ContentChildren",
];

/// Angular's class decorators, which make a class compiled. (`@Service` is
/// matched on its own, see `find_angular_service_decorator`.)
const CLASS_DECORATORS: &[&str] = &["Component", "Directive", "Pipe", "Injectable", "NgModule"];

/// Which of Angular's decorators `names` `decorator` is: `@X`, `@X()`, ...
/// With the file `consts` was collected from, only one imported from
/// `@angular/core`, like ngtsc's `isAngularDecorator`: by name under any alias
/// (`@In()` for `import { Input as In }`) or through a namespace import
/// (`@core.Input()`, see [`is_core_namespace`]); another module's (even one
/// re-exporting Angular's), a local or an undeclared `X` isn't Angular's.
/// Without the file, any decorator with that name.
pub(crate) fn angular_core_decorator(
    decorator: &Decorator<'_>,
    consts: Option<&super::StringConsts<'_>>,
    names: &[&'static str],
) -> Option<&'static str> {
    let callee = match &decorator.expression {
        Expression::CallExpression(call) => &call.callee,
        expr => expr,
    };
    let name = match callee {
        Expression::Identifier(id) => return angular_core_identifier(&id.name, consts, names),
        Expression::StaticMemberExpression(m) => match &m.object {
            Expression::Identifier(ns) if is_core_namespace(consts, &ns.name) => {
                m.property.name.as_str()
            }
            _ => return None,
        },
        _ => return None,
    };
    names.iter().copied().find(|n| *n == name)
}

/// Which of Angular's `names` the identifier `name` is: with the file `consts`
/// was collected from, only one imported from `@angular/core` (under any
/// alias), like ngtsc's `reflector.getImportOfIdentifier`; without it, by name.
pub(crate) fn angular_core_identifier(
    name: &str,
    consts: Option<&super::StringConsts<'_>>,
    names: &[&'static str],
) -> Option<&'static str> {
    let name = match consts {
        Some(consts) => {
            let import = consts.scope().import(name)?;
            if import.module != CORE {
                return None;
            }
            import.imported?
        }
        None => name,
    };
    names.iter().copied().find(|n| *n == name)
}

/// Whether `decorator` comes from `@angular/core`: `@X`/`@X()` with `X`
/// imported from it (by any alias or default), or `@ns.Y()` with
/// `import * as ns from '@angular/core'` (see [`is_core_namespace`]).
///
/// This is ngtsc's `isAngularDecorator`
/// (`decorator.import.from === '@angular/core'`), the gate for the JIT
/// `propDecorators`/`ctorParameters` lowering and `setClassMetadata`'s
/// decorator lists: the import decides, not the name, so even `@Component` on
/// a member or constructor parameter is listed. Without the file (`None`),
/// any named decorator counts (same fallback as
/// [`angular_core_decorator`]'s name match); callers that can't prove
/// provenance keep the known-name lists instead.
pub(crate) fn is_angular_core_decorator(
    decorator: &Decorator<'_>,
    consts: Option<&super::StringConsts<'_>>,
) -> bool {
    let callee = match &decorator.expression {
        Expression::CallExpression(call) => &call.callee,
        expr => expr,
    };
    match callee {
        Expression::Identifier(id) => match consts {
            Some(consts) => {
                consts.scope().import(&id.name).is_some_and(|import| import.module == CORE)
            }
            None => true,
        },
        Expression::StaticMemberExpression(m) => match &m.object {
            Expression::Identifier(ns) => is_core_namespace(consts, &ns.name),
            _ => false,
        },
        _ => false,
    }
}

/// Which of Angular's member decorators ([`MEMBER_DECORATORS`]) `decorator`
/// is (see [`angular_core_decorator`]). Without the file (the public
/// `extract_*` functions), any decorator with that name.
pub(crate) fn angular_member_decorator(
    decorator: &Decorator<'_>,
    consts: Option<&super::StringConsts<'_>>,
) -> Option<&'static str> {
    angular_core_decorator(decorator, consts, MEMBER_DECORATORS)
}

/// Angular's constructor parameter decorators, which are compiled into the
/// factory (`ɵfac`), `ctorParameters` and `setClassMetadata`.
const PARAM_DECORATORS: &[&str] = &["Inject", "Optional", "Self", "SkipSelf", "Host", "Attribute"];

/// Which of Angular's constructor parameter decorators ([`PARAM_DECORATORS`])
/// `decorator` is (see [`angular_core_decorator`]), like ngtsc's
/// `isAngularCore` in `getConstructorDependencies` and the JIT
/// `ctorParameters` transform: `@Inj(TOKEN)` for `import { Inject as Inj }`
/// and `@core.Optional()` count, another module's or a local `@Inject` doesn't.
/// Without the file (the public `extract_*` functions), any decorator with
/// that name.
pub(crate) fn angular_param_decorator(
    decorator: &Decorator<'_>,
    consts: Option<&super::StringConsts<'_>>,
) -> Option<&'static str> {
    angular_core_decorator(decorator, consts, PARAM_DECORATORS)
}

/// Which of Angular's class decorators ([`CLASS_DECORATORS`]) `decorator` is,
/// in the file `consts` was collected from: one imported from `@angular/core`
/// (see [`angular_core_decorator`]), like ngtsc's `findAngularDecorator`.
pub(crate) fn angular_class_decorator(
    decorator: &Decorator<'_>,
    consts: &super::StringConsts<'_>,
) -> Option<&'static str> {
    angular_core_decorator(decorator, Some(consts), CLASS_DECORATORS)
}

/// Angular's class decorator `name` (`Component`, `Directive`, `Pipe`,
/// `Injectable` or `NgModule`) among `decorators`, in the file `consts` was
/// collected from. Like ngtsc's `findAngularDecorator`, only one imported from
/// `@angular/core` counts: by name under any alias (`@Cmp()` for
/// `import { Component as Cmp }`) or through a namespace import
/// (`@ng.Component()`). Returns the first match.
pub fn find_angular_class_decorator<'a>(
    decorators: &'a [Decorator<'a>],
    name: &str,
    consts: &super::StringConsts<'_>,
) -> Option<&'a Decorator<'a>> {
    decorators.iter().find(|d| angular_class_decorator(d, consts) == Some(name))
}

/// Find one of Angular's member decorators (`name`) in a list of decorators
/// (see [`angular_member_decorator`]). Returns the first match.
fn find_decorator_by_name<'a>(
    decorators: &'a oxc_allocator::Vec<'a, Decorator<'a>>,
    name: &str,
    consts: Option<&super::StringConsts<'_>>,
) -> Option<&'a Decorator<'a>> {
    decorators.iter().find(|d| angular_member_decorator(d, consts) == Some(name))
}

/// The options argument of an `@Input(...)` decorator, if any.
pub(crate) fn input_decorator_options<'a>(
    decorators: &'a oxc_allocator::Vec<'a, Decorator<'a>>,
    consts: &super::StringConsts<'_>,
) -> Option<&'a Expression<'a>> {
    decorator_argument(find_decorator_by_name(decorators, "Input", Some(consts))?)
}

/// The first argument of a decorator call (`NAME` in `@Input(NAME)`), if any.
pub(crate) fn decorator_argument<'a>(decorator: &'a Decorator<'a>) -> Option<&'a Expression<'a>> {
    match &decorator.expression {
        Expression::CallExpression(call) => call.arguments.first()?.as_expression(),
        _ => None,
    }
}

/// One of Angular's member decorators (`name`: `Input`, `Output`, ...) in
/// `decorators`, as the file `consts` was collected from imports it (see
/// [`angular_member_decorator`]).
pub(crate) fn member_decorator<'a>(
    decorators: &'a oxc_allocator::Vec<'a, Decorator<'a>>,
    name: &str,
    consts: &super::StringConsts<'_>,
) -> Option<&'a Decorator<'a>> {
    find_decorator_by_name(decorators, name, Some(consts))
}

/// The name ngtsc gives a decorator in its messages (`Decorator.name`): the
/// identifier it's called by, so `In` for `@In()` with
/// `import { Input as In }`, and `Input` for `@core.Input()`.
pub(crate) fn decorator_written_name<'a>(decorator: &'a Decorator<'a>) -> &'a str {
    let callee = match &decorator.expression {
        Expression::CallExpression(call) => &call.callee,
        expr => expr,
    };
    match callee {
        Expression::Identifier(id) => id.name.as_str(),
        Expression::StaticMemberExpression(m) => m.property.name.as_str(),
        _ => "",
    }
}

/// ngtsc's `ClassMemberAccessLevel`: how visible a member is to code outside
/// the class, which the initializer APIs restrict their use to.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AccessLevel {
    PublicWritable,
    PublicReadonly,
    Protected,
    Private,
    EsPrivate,
}

impl AccessLevel {
    /// ngtsc's `classMemberAccessLevelToString`.
    fn name(self) -> &'static str {
        match self {
            Self::PublicWritable => "public",
            Self::PublicReadonly => "public readonly",
            Self::Protected => "protected",
            Self::Private => "private",
            Self::EsPrivate => "ES private",
        }
    }
}

/// ngtsc's `ClassMemberAccessLevel` for a class member: an ES private name
/// (`#x`) is private whatever its modifiers; a modifier wins over `readonly`
/// (`private readonly` is `private`); everything else is public.
pub(crate) fn member_access_level(
    key: &PropertyKey<'_>,
    accessibility: Option<TSAccessibility>,
    readonly: bool,
) -> AccessLevel {
    if key.is_private_identifier() {
        AccessLevel::EsPrivate
    } else {
        match accessibility {
            Some(TSAccessibility::Private) => AccessLevel::Private,
            Some(TSAccessibility::Protected) => AccessLevel::Protected,
            _ if readonly => AccessLevel::PublicReadonly,
            _ => AccessLevel::PublicWritable,
        }
    }
}

/// ngtsc's `ClassMember.name`: the member name `reflectClassMember` reports —
/// an identifier or string literal, and a `#x` private name *including* the
/// '#'. `None` when the member has no reflectable name (a computed `['k']`,
/// a numeric `0:` key, ...), which drops it from `getMembersOfClass`
/// entirely: it can raise none of the member diagnostics.
pub(crate) fn member_name(element: &ClassElement<'_>) -> Option<String> {
    let (key, computed) = match element {
        ClassElement::PropertyDefinition(p) => (&p.key, p.key.is_computed()),
        ClassElement::AccessorProperty(p) => (&p.key, p.key.is_computed()),
        ClassElement::MethodDefinition(m) => (&m.key, m.key.is_computed()),
        _ => return None,
    };
    if computed {
        return None;
    }
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
        // A lone surrogate (`'\uD800'`) is stored as
        // [`crate::util::lone_surrogate`] describes.
        PropertyKey::StaticStringLiteral(lit) | PropertyKey::StringLiteral(lit) => {
            Some(js_str_to_str(lit.value).into_owned())
        }
        PropertyKey::PrivateIdentifier(id) => Some(format!("#{}", id.name)),
        _ => None,
    }
}

/// [`member_name`] as an `Ident`, for the extraction passes that emit the
/// name: a member it can't name — a computed `['k']`, a numeric `0:` — isn't
/// a member upstream, so no input/output/query is extracted from it.
fn member_name_ident<'a>(
    allocator: &'a Allocator,
    element: &ClassElement<'a>,
) -> Option<Ident<'a>> {
    member_name(element).map(|name| Ident::from(allocator.alloc_str(&name)))
}

/// The `allowedAccessLevels` of ngtsc's `input` / `model` / `output` /
/// `outputFromObservable` initializer functions.
pub const IO_ACCESS: &[AccessLevel] =
    &[AccessLevel::PublicWritable, AccessLevel::PublicReadonly, AccessLevel::Protected];

/// The `allowedAccessLevels` of ngtsc's signal query initializer functions,
/// which also allow a TS `private` member (unlike an ES private `#x`).
pub const QUERY_ACCESS: &[AccessLevel] = &[
    AccessLevel::PublicWritable,
    AccessLevel::PublicReadonly,
    AccessLevel::Protected,
    AccessLevel::Private,
];

/// ngtsc's `validateAccessOfInitializerApiMember`
/// (INITIALIZER_API_DISALLOWED_MEMBER_VISIBILITY): the diagnostic it throws
/// when `api`'s call can't sit on a member of `level`, on the call.
pub(crate) fn initializer_api_access_error(
    api: super::decorator::InitializerApi,
    level: AccessLevel,
    allowed: &[AccessLevel],
    call: &CallExpression<'_>,
) -> Option<(String, Span)> {
    if allowed.contains(&level) {
        return None;
    }
    let allowed_names = allowed.iter().map(|l| l.name()).collect::<std::vec::Vec<_>>().join(", ");
    Some((
        format!(
            "Cannot use \"{}\" on a class member that is declared as {}.\n\
             Update the class field to be either: {allowed_names}",
            api.0,
            level.name(),
        ),
        call.span,
    ))
}

/// The `alias` of an initializer API's options argument, read like ngtsc's
/// `parseAndValidateInputAndOutputOptions`: the argument at `options_index`
/// must be an object literal (an identifier doesn't count, however
/// analyzable), and its `alias`, if given, must be a string or
/// no-substitution template literal — a resolved `const` doesn't count.
/// `Ok(None)` when there is no such argument or no `alias`.
pub(crate) fn literal_alias_error<'a>(
    allocator: &'a Allocator,
    call: &'a CallExpression<'a>,
    options_index: usize,
) -> Result<Option<Ident<'a>>, (String, Span)> {
    let Some(argument) = call.arguments.get(options_index) else {
        return Ok(None);
    };
    let Argument::ObjectExpression(options) = argument else {
        return Err((
            "Argument needs to be an object literal that is statically analyzable.".to_string(),
            argument.span(),
        ));
    };
    // `reflectObjectLiteral`: a repeated key's last property wins.
    for prop in options.properties.iter().rev() {
        let ObjectPropertyKind::ObjectProperty(prop) = prop else { continue };
        // `propertyNameToString` skips a computed key, so `['alias']` is not
        // an `alias` upstream.
        if prop.key.is_computed()
            || !get_property_key_name(&prop.key).is_some_and(|key| key == "alias")
        {
            continue;
        }
        return match extract_name_value(allocator, &prop.value) {
            Some(alias) => Ok(Some(alias)),
            None => Err((
                "Alias needs to be a string that is statically analyzable.".to_string(),
                prop.value.span(),
            )),
        };
    }
    Ok(None)
}

/// [`literal_alias_error`] with the alias as an owned string.
pub(crate) fn literal_alias(
    call: &CallExpression<'_>,
    options_index: usize,
) -> Result<Option<String>, (String, Span)> {
    let allocator = Allocator::default();
    let alias = literal_alias_error(&allocator, call, options_index)?;
    Ok(alias.map(|alias| alias.to_string()))
}

/// The errors of ngtsc's `tryParseSignalQueryFromInitializer` for the arguments
/// of a signal query `call`, in its order.
pub(crate) fn signal_query_call_error(
    call: &CallExpression<'_>,
) -> Option<(crate::diagnostics::ErrorCode, String, Span)> {
    use crate::diagnostics::ErrorCode;
    // `predicateNode === undefined`: only a call with NO first argument errors;
    // a `...args` locator parses like any other.
    if call.arguments.is_empty() {
        return Some((
            ErrorCode::ValueHasWrongType,
            "No locator specified.".to_string(),
            call.span,
        ));
    }
    let options = match call.arguments.get(1)? {
        Argument::ObjectExpression(options) => options,
        options => {
            return Some((
                ErrorCode::ValueHasWrongType,
                "Argument needs to be an object literal.".to_string(),
                options.span(),
            ));
        }
    };
    // `reflectObjectLiteral`: a repeated key's last property wins, and a
    // computed one is skipped.
    let option = |name: &str| {
        options.properties.iter().rev().find_map(|prop| match prop {
            ObjectPropertyKind::ObjectProperty(prop)
                if !prop.key.is_computed()
                    && get_property_key_name(&prop.key).is_some_and(|key| key == name) =>
            {
                Some(&prop.value)
            }
            _ => None,
        })
    };
    if let Some(read) = option("read") {
        // `parseReadOption`: `BLA` or `someImport.BLA`.
        let mut value = read;
        loop {
            value = match value {
                Expression::ParenthesizedExpression(e) => &e.expression,
                Expression::TSAsExpression(e) => &e.expression,
                Expression::TSInstantiationExpression(e) => &e.expression,
                _ => break,
            };
        }
        let is_reference = match value {
            Expression::Identifier(_) => true,
            Expression::StaticMemberExpression(member) => {
                matches!(member.object, Expression::Identifier(_))
            }
            _ => false,
        };
        if !is_reference {
            return Some((
                ErrorCode::ValueNotLiteral,
                "Query \"read\" option expected a literal class reference.".to_string(),
                value.span(),
            ));
        }
    }
    if let Some(descendants) = option("descendants")
        && !matches!(descendants, Expression::BooleanLiteral(_))
    {
        return Some((
            ErrorCode::ValueHasWrongType,
            "Expected \"descendants\" option to be a boolean literal.".to_string(),
            descendants.span(),
        ));
    }
    None
}

/// Get the property key name as an Atom.
///
/// Handles both identifier keys and string literal keys.
fn get_property_key_name<'a>(key: &PropertyKey<'a>) -> Option<Ident<'a>> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.clone().into()),
        PropertyKey::StaticStringLiteral(lit) | PropertyKey::StringLiteral(lit) => {
            lit.value.as_str().map(Ident::from)
        }
        _ => None,
    }
}

/// Extract a string value from an expression.
///
/// Handles string literals and simple template literals (no expressions).
fn extract_string_value<'a>(expr: &Expression<'a>) -> Option<Ident<'a>> {
    match expr {
        Expression::StringLiteral(lit) => lit.value.as_str().map(Ident::from),
        Expression::TemplateLiteral(tpl) if tpl.expressions.is_empty() => {
            tpl.quasis.first().and_then(|q| q.value.cooked?.as_str()).map(Ident::from)
        }
        _ => None,
    }
}

/// [`extract_string_value`] for a name ngtsc reads like any string: a lone
/// surrogate (`'\uD800'`) is stored as [`crate::util::lone_surrogate`]
/// describes.
fn extract_name_value<'a>(allocator: &'a Allocator, expr: &Expression<'a>) -> Option<Ident<'a>> {
    match expr {
        Expression::StringLiteral(lit) => Some(js_str_to_ident(lit.value, allocator)),
        Expression::TemplateLiteral(tpl) if tpl.expressions.is_empty() => {
            tpl.quasis.first().and_then(|q| q.value.cooked).map(|c| js_str_to_ident(c, allocator))
        }
        _ => None,
    }
}

/// Extract a boolean value from an expression.
fn extract_boolean_value(expr: &Expression<'_>) -> Option<bool> {
    match expr {
        Expression::BooleanLiteral(lit) => Some(lit.value.into()),
        _ => None,
    }
}

/// Try to unwrap a forwardRef call and extract the inner expression.
///
/// Mirrors ngtsc's `tryUnwrapForwardRef`: `forwardRef(() => X)`,
/// `forwardRef(function () { return X; })`, looking through parentheses and
/// `as` casts. Returns `None` for anything else.
///
/// Like ngtsc, it's only unwrapped when it's `@angular/core`'s `forwardRef`:
/// imported by name (under any alias), or `ns.forwardRef(...)` with `ns` a
/// namespace import of `@angular/core` (see [`is_core_namespace`]). Any other
/// `forwardRef` (a local function, one from another module, `util.forwardRef`)
/// is kept as written. Without the file's imports (`consts` is `None`), a bare
/// `forwardRef` is matched by name.
pub fn try_unwrap_forward_ref<'a>(
    expr: &'a Expression<'a>,
    consts: Option<&super::StringConsts<'_>>,
) -> Option<&'a Expression<'a>> {
    let Expression::CallExpression(call) = unwrap_expression(expr) else { return None };
    let is_forward_ref = match &call.callee {
        Expression::Identifier(id) => match consts {
            Some(consts) => consts.scope().import(&id.name).is_some_and(|import| {
                import.module == CORE && import.imported == Some("forwardRef")
            }),
            None => id.name == "forwardRef",
        },
        Expression::StaticMemberExpression(m) => {
            m.property.name == "forwardRef"
                && matches!(&m.object, Expression::Identifier(ns) if is_core_namespace(consts, &ns.name))
        }
        _ => false,
    };
    if !is_forward_ref || call.arguments.len() != 1 {
        return None;
    }
    let body = match unwrap_expression(call.arguments[0].as_expression()?) {
        Expression::ArrowFunctionExpression(arrow) => {
            if let Some(expr) = arrow.get_expression() {
                return Some(expr);
            }
            arrow.get_function_body()?
        }
        Expression::FunctionExpression(f) => &**f.body.as_ref()?,
        _ => return None,
    };
    match body.statements.as_slice() {
        [oxc_ast::ast::Statement::ReturnStatement(ret)] => ret.argument.as_ref(),
        _ => None,
    }
}

// ============================================================================
// @Input Decorator Parsing
// ============================================================================

/// Parsed @Input decorator configuration.
struct InputConfig<'a> {
    /// Alias name for the input binding (different from property name).
    alias: Option<Ident<'a>>,
    /// Whether this input is required.
    required: bool,
    /// Transform function for the input value.
    transform: Option<OutputExpression<'a>>,
}

impl<'a> Default for InputConfig<'a> {
    fn default() -> Self {
        Self { alias: None, required: false, transform: None }
    }
}

/// Parse the configuration from an @Input decorator.
///
/// Handles these variants:
/// - `@Input()` - no configuration
/// - `@Input('alias')` - string alias
/// - `@Input({ alias: 'name', required: true, transform: fn })` - full config
///
/// With the file (`file`), the argument is read through the evaluator, like
/// ngtsc's `tryParseInputFieldMapping`: a string (`NAME`, `` `y` ``,
/// `'a' + 'b'`) is the alias, and an object (`OPTS`, `{...OPTS, required: true}`)
/// gives `alias` (when it's a string), `required` (when it's `true`) and
/// `transform` (the expression ngtsc emits for it, see
/// [`super::decorator::transform_expression`]). Anything else is `null` or an
/// error [`super::decorator_io_errors`] reports, and gives no options. Without
/// the file (the public `extract_*` functions), only literals are read.
fn parse_input_config<'a>(
    allocator: &'a Allocator,
    decorator: &'a Decorator<'a>,
    source_text: Option<&'a str>,
    file: Option<(&Evaluator<'_, 'a>, &super::StringConsts<'a>)>,
) -> InputConfig<'a> {
    let literal = parse_literal_input_config(allocator, decorator, source_text);
    let (Some((evaluator, consts)), Some(argument)) = (file, decorator_argument(decorator)) else {
        return literal;
    };
    let alloc = |s: &str| Ident::from(allocator.alloc_str(s));
    let options = evaluator.evaluate(argument);
    match &options {
        Value::String(alias) => InputConfig { alias: Some(alloc(alias)), ..Default::default() },
        Value::Object(_) => InputConfig {
            alias: options.prop("alias").and_then(|p| p.value.as_str()).map(alloc),
            required: matches!(options.prop("required").map(|p| &p.value), Some(Value::Bool(true))),
            transform: options
                .prop("transform")
                .and_then(|transform| {
                    super::decorator::transform_expression(
                        allocator,
                        transform,
                        source_text,
                        consts,
                    )
                })
                .or(literal.transform),
        },
        _ => InputConfig::default(),
    }
}

/// [`parse_input_config`] for the literals written in the decorator.
fn parse_literal_input_config<'a>(
    allocator: &'a Allocator,
    decorator: &'a Decorator<'a>,
    source_text: Option<&'a str>,
) -> InputConfig<'a> {
    let Expression::CallExpression(call) = &decorator.expression else {
        return InputConfig::default();
    };

    let Some(first_arg) = call.arguments.first() else {
        return InputConfig::default();
    };

    match first_arg {
        // @Input('alias')
        Argument::StringLiteral(lit) => {
            InputConfig { alias: lit.value.as_str().map(Ident::from), ..Default::default() }
        }

        // @Input({ alias: 'name', required: true, transform: fn })
        Argument::ObjectExpression(obj) => {
            let mut config = InputConfig::default();

            for prop in &obj.properties {
                if let ObjectPropertyKind::ObjectProperty(prop) = prop {
                    let Some(key_name) = get_property_key_name(&prop.key) else {
                        continue;
                    };

                    match key_name.as_str() {
                        "alias" => {
                            config.alias = extract_name_value(allocator, &prop.value);
                        }
                        "required" => {
                            config.required = extract_boolean_value(&prop.value).unwrap_or(false);
                        }
                        "transform" => {
                            config.transform =
                                convert_oxc_expression(allocator, &prop.value, source_text);
                        }
                        _ => {}
                    }
                }
            }

            config
        }

        _ => InputConfig::default(),
    }
}

/// Metadata for a model() signal, which creates both an input and an output.
///
/// Based on Angular's `ModelMapping` in `model_function.ts`.
pub(crate) struct ModelMapping<'a> {
    /// The input metadata (signal-based).
    pub(crate) input: R3InputMetadata<'a>,
    /// The output metadata (class property name, binding property name).
    /// Output binding name is always `inputName + "Change"`.
    pub(crate) output: (Ident<'a>, Ident<'a>),
}

/// Try to detect and parse a signal-based model from a property initializer.
///
/// Signal-based models are created by calling `model()` or `model.required()`
/// from `@angular/core`. They create both an input AND an output.
///
/// # Examples
/// ```typescript
/// readonly open = model(false);           // creates input 'open' and output 'openChange'
/// readonly count = model.required<number>(); // creates required input 'count' and output 'countChange'
/// readonly aliased = model<string>(undefined, { alias: 'myAlias' }); // input alias 'myAlias', output 'myAliasChange'
/// ```
///
/// Like ngtsc, only Angular's `model` counts, when `consts` holds the file's
/// imports (see [`super::decorator::initializer_api`]).
///
/// Based on Angular's `model_function.ts` in the compiler-cli.
pub(crate) fn try_parse_signal_model<'a>(
    allocator: &'a Allocator,
    value: &Expression<'a>,
    property_name: Ident<'a>,
    consts: Option<&super::StringConsts<'_>>,
) -> Option<ModelMapping<'a>> {
    let (_, is_required, call_expr) =
        super::decorator::initializer_api_call(value, consts, &[super::decorator::MODEL_API])?;

    // model(initialValue, options?) / model.required(options?)
    let options_arg_index = if is_required { 0 } else { 1 };
    let alias = options_alias(allocator, call_expr.arguments.get(options_arg_index));

    let binding_property_name = alias.unwrap_or_else(|| property_name.clone());
    // Output binding name is always `bindingPropertyName + "Change"`
    let output_binding_name =
        Ident::from(allocator.alloc_str(&format!("{}Change", binding_property_name.as_str())));

    Some(ModelMapping {
        input: R3InputMetadata {
            class_property_name: property_name.clone(),
            binding_property_name,
            required: is_required,
            is_signal: true,
            transform_function: None,
        },
        output: (property_name, output_binding_name),
    })
}

/// The string `alias` of an initializer API's options object literal.
fn options_alias<'a>(
    allocator: &'a Allocator,
    options: Option<&Argument<'a>>,
) -> Option<Ident<'a>> {
    let Some(Argument::ObjectExpression(obj)) = options else { return None };
    let mut alias = None;
    for prop in &obj.properties {
        // `propertyNameToString` skips a computed key, so `['alias']` is not
        // an `alias` upstream.
        if let ObjectPropertyKind::ObjectProperty(prop) = prop
            && !prop.key.is_computed()
            && get_property_key_name(&prop.key).is_some_and(|key| key == "alias")
        {
            alias = extract_name_value(allocator, &prop.value);
        }
    }
    alias
}

/// Try to detect and parse a signal-based output from a property initializer.
///
/// Signal-based outputs are created by calling `output()` or `output<T>()` from
/// `@angular/core`, or `outputFromObservable()` from `@angular/core/rxjs-interop`.
/// Unlike `model()`, they only create an output (no input).
///
/// For `output()` the options object is the first argument.
/// For `outputFromObservable(observable, options?)` the options are the second argument;
/// the observable expression is irrelevant for metadata extraction.
///
/// Like ngtsc, only Angular's functions count, when `consts` holds the file's
/// imports (see [`super::decorator::initializer_api`]).
///
/// Based on Angular's `output_function.ts` in the compiler-cli.
pub(crate) fn try_parse_signal_output<'a>(
    allocator: &'a Allocator,
    value: &Expression<'a>,
    property_name: Ident<'a>,
    consts: Option<&super::StringConsts<'_>>,
) -> Option<(Ident<'a>, Ident<'a>)> {
    use super::decorator::{OUTPUT_API, OUTPUT_FROM_OBSERVABLE_API};
    let (api, is_required, call_expr) = super::decorator::initializer_api_call(
        value,
        consts,
        &[OUTPUT_API, OUTPUT_FROM_OBSERVABLE_API],
    )?;
    // ngtsc rejects `output.required()`; it isn't an output.
    if is_required {
        return None;
    }

    // output() → options at index 0; outputFromObservable(obs, options?) → options at index 1
    let options_idx = if api == OUTPUT_FROM_OBSERVABLE_API { 1 } else { 0 };
    let alias = options_alias(allocator, call_expr.arguments.get(options_idx));

    let binding_property_name = alias.unwrap_or_else(|| property_name.clone());
    Some((property_name, binding_property_name))
}

/// Unwrap `as`/`satisfies`/parenthesized wrappers around an initializer-API call
/// expression, matching ngc's `tryParseInitializerApi` which recurses through
/// `isAsExpression` and `isParenthesizedExpression` (e.g. `x = input(0) as any`,
/// `x = (input(0))`).
pub(crate) fn unwrap_initializer_api_expr<'a, 'b>(expr: &'b Expression<'a>) -> &'b Expression<'a> {
    match expr {
        Expression::TSAsExpression(e) => unwrap_initializer_api_expr(&e.expression),
        Expression::ParenthesizedExpression(e) => unwrap_initializer_api_expr(&e.expression),
        _ => expr,
    }
}

/// Try to detect and parse a signal-based input from a property initializer.
///
/// Signal-based inputs are created by calling functions like `input()` or `input.required()`
/// from `@angular/core`.
///
/// # Examples
/// ```typescript
/// readonly formGroup = input<FormGroup>();
/// readonly count = input.required<number>();
/// readonly name = input('default');
/// readonly aliasedInput = input<string>({ alias: 'myAlias' });
/// ```
///
/// Like ngtsc, only Angular's `input` counts, when `consts` holds the file's
/// imports (see [`super::decorator::initializer_api`]).
///
/// Based on Angular's `input_function.ts` in the compiler-cli.
pub(crate) fn try_parse_signal_input<'a>(
    allocator: &'a Allocator,
    value: &Expression<'a>,
    property_name: Ident<'a>,
    consts: Option<&super::StringConsts<'_>>,
) -> Option<R3InputMetadata<'a>> {
    let (_, is_required, call_expr) =
        super::decorator::initializer_api_call(value, consts, &[super::decorator::INPUT_API])?;

    // input(initialValue, options?) / input.required(options?)
    let options_arg_index = if is_required { 0 } else { 1 };
    let alias = options_alias(allocator, call_expr.arguments.get(options_arg_index));
    let binding_property_name = alias.unwrap_or_else(|| property_name.clone());

    Some(R3InputMetadata {
        class_property_name: property_name,
        binding_property_name,
        required: is_required,
        is_signal: true,
        // Signal inputs capture their transform in the signal initializer itself.
        transform_function: None,
    })
}

/// Extract @Input metadata from all properties in a class.
///
/// This function handles both:
/// - Decorator-based inputs: `@Input()`, `@Input('alias')`, `@Input({ required: true })`
/// - Signal-based inputs: `input()`, `input.required()`, `input({ alias: 'myAlias' })`
/// - Model signals: `model()`, `model.required()` (which also create outputs)
///
/// # Arguments
/// * `allocator` - The allocator for creating new nodes
/// * `class` - The class AST node to extract inputs from
///
/// # Returns
/// A vector of `R3InputMetadata` for each input found.
pub fn extract_input_metadata<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    source_text: Option<&'a str>,
) -> Vec<'a, R3InputMetadata<'a>> {
    extract_input_metadata_in(allocator, class, source_text, None)
}

/// [`extract_input_metadata`] for a class in the file `consts` was collected
/// from, which also recognises `@core.Input()` through a namespace import of
/// `@angular/core` (see [`is_core_namespace`]). With `consts`, a signal member
/// counts only when it calls Angular's `input()` / `model()`, as ngtsc's
/// `tryParseInitializerApi` sees it (see [`super::decorator::initializer_api`]);
/// without, any function with that name does. With `consts`, an `@Input(...)`
/// argument is also evaluated like ngtsc does (`@Input(NAME)`, `@Input(OPTS)`,
/// see [`parse_input_config`]); without, only literals are read.
pub fn extract_input_metadata_in<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    source_text: Option<&'a str>,
    consts: Option<&super::StringConsts<'a>>,
) -> Vec<'a, R3InputMetadata<'a>> {
    let mut inputs = Vec::new_in(&allocator);
    let evaluator = consts.map(Evaluator::new);
    let file = evaluator.as_ref().zip(consts);

    for element in &class.body.body {
        match element {
            ClassElement::PropertyDefinition(prop) => {
                // First check for @Input decorator
                if let Some(decorator) = find_decorator_by_name(&prop.decorators, "Input", consts) {
                    let Some(class_property_name) = member_name_ident(allocator, element) else {
                        continue;
                    };

                    let config = parse_input_config(allocator, decorator, source_text, file);

                    let binding_property_name =
                        config.alias.unwrap_or_else(|| class_property_name.clone());

                    inputs.push(R3InputMetadata {
                        class_property_name,
                        binding_property_name,
                        required: config.required,
                        is_signal: false,
                        transform_function: config.transform,
                    });
                }
                // Then check for signal-based input (input(), input.required(), model(), model.required())
                else if let Some(value) = &prop.value {
                    if let Some(property_name) = member_name_ident(allocator, element) {
                        // Check for model() first since it also creates an input
                        if let Some(model_mapping) =
                            try_parse_signal_model(allocator, value, property_name.clone(), consts)
                        {
                            inputs.push(model_mapping.input);
                        }
                        // Then check for input()
                        else if let Some(signal_input) =
                            try_parse_signal_input(allocator, value, property_name, consts)
                        {
                            inputs.push(signal_input);
                        }
                    }
                }
            }

            ClassElement::AccessorProperty(prop) => {
                let Some(decorator) = find_decorator_by_name(&prop.decorators, "Input", consts)
                else {
                    continue;
                };

                let Some(class_property_name) = member_name_ident(allocator, element) else {
                    continue;
                };

                let config = parse_input_config(allocator, decorator, source_text, file);

                let binding_property_name =
                    config.alias.unwrap_or_else(|| class_property_name.clone());

                inputs.push(R3InputMetadata {
                    class_property_name,
                    binding_property_name,
                    required: config.required,
                    is_signal: false,
                    transform_function: config.transform,
                });
            }

            // Methods with @Input decorator (setter-based inputs)
            ClassElement::MethodDefinition(method) => {
                let Some(decorator) = find_decorator_by_name(&method.decorators, "Input", consts)
                else {
                    continue;
                };

                let Some(class_property_name) = member_name_ident(allocator, element) else {
                    continue;
                };

                let config = parse_input_config(allocator, decorator, source_text, file);

                let binding_property_name =
                    config.alias.unwrap_or_else(|| class_property_name.clone());

                inputs.push(R3InputMetadata {
                    class_property_name,
                    binding_property_name,
                    required: config.required,
                    is_signal: false,
                    transform_function: config.transform,
                });
            }

            _ => {}
        }
    }

    inputs
}

// ============================================================================
// @Output Decorator Parsing
// ============================================================================

/// Parsed @Output decorator configuration.
struct OutputConfig<'a> {
    /// Alias name for the output binding (different from property name).
    alias: Option<Ident<'a>>,
}

impl<'a> Default for OutputConfig<'a> {
    fn default() -> Self {
        Self { alias: None }
    }
}

/// Parse the configuration from an @Output decorator.
///
/// Handles these variants:
/// - `@Output()` - no configuration
/// - `@Output('alias')` - string alias
///
/// With the file's `evaluator`, the argument is read through it, like ngtsc's
/// `tryParseDecoratorOutput`: a string (`NAME`, `` `y` ``, `'a' + 'b'`) is the
/// alias; anything else is an error [`super::decorator_io_errors`] reports.
/// Without it (the public `extract_*` functions), only a string literal is read.
fn parse_output_config<'a>(
    allocator: &'a Allocator,
    decorator: &'a Decorator<'a>,
    evaluator: Option<&Evaluator<'_, 'a>>,
) -> OutputConfig<'a> {
    let Some(argument) = decorator_argument(decorator) else {
        return OutputConfig::default();
    };
    let alias = match evaluator {
        Some(evaluator) => match evaluator.evaluate(argument) {
            Value::String(alias) => Some(Ident::from(allocator.alloc_str(&alias))),
            _ => None,
        },
        None => match argument {
            Expression::StringLiteral(lit) => lit.value.as_str().map(Ident::from),
            _ => None,
        },
    };
    OutputConfig { alias }
}

/// Extract @Output metadata from all properties in a class.
///
/// This function handles:
/// - Decorator-based outputs: `@Output()`, `@Output('alias')`
/// - Signal-based outputs: `output()`, `output<T>()`, `output({ alias: 'myAlias' })`
/// - Model signals: `model()`, `model.required()` (which also create inputs)
///
/// # Arguments
/// * `allocator` - The allocator for creating new nodes
/// * `class` - The class AST node to extract outputs from
///
/// # Returns
/// A vector of tuples `(class_property_name, binding_property_name)` for each output found.
pub fn extract_output_metadata<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
) -> Vec<'a, (Ident<'a>, Ident<'a>)> {
    extract_output_metadata_in(allocator, class, None)
}

/// [`extract_output_metadata`] for a class in the file `consts` was collected
/// from, which also recognises `@core.Output()` through a namespace import of
/// `@angular/core` (see [`is_core_namespace`]). With `consts`, a signal member
/// counts only when it calls Angular's `output()` / `outputFromObservable()` /
/// `model()` (see [`super::decorator::initializer_api`]); without, any
/// function with that name does. With `consts`, an `@Output(...)` argument is
/// also evaluated like ngtsc does (`@Output(NAME)`, see
/// [`parse_output_config`]); without, only a string literal is read.
pub fn extract_output_metadata_in<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    consts: Option<&super::StringConsts<'a>>,
) -> Vec<'a, (Ident<'a>, Ident<'a>)> {
    let mut outputs = Vec::new_in(&allocator);
    let evaluator = consts.map(Evaluator::new);

    for element in &class.body.body {
        match element {
            ClassElement::PropertyDefinition(prop) => {
                // First check for @Output decorator
                if let Some(decorator) = find_decorator_by_name(&prop.decorators, "Output", consts)
                {
                    let Some(class_property_name) = member_name_ident(allocator, element) else {
                        continue;
                    };

                    let config = parse_output_config(allocator, decorator, evaluator.as_ref());

                    let binding_property_name =
                        config.alias.unwrap_or_else(|| class_property_name.clone());

                    outputs.push((class_property_name, binding_property_name));
                }
                // Then check for signal-based outputs (output(), model())
                else if let Some(value) = &prop.value {
                    if let Some(property_name) = member_name_ident(allocator, element) {
                        // Check for output() signal first
                        if let Some(output_mapping) =
                            try_parse_signal_output(allocator, value, property_name.clone(), consts)
                        {
                            outputs.push(output_mapping);
                        }
                        // Then check for model() signal which also creates an output
                        else if let Some(model_mapping) =
                            try_parse_signal_model(allocator, value, property_name, consts)
                        {
                            outputs.push(model_mapping.output);
                        }
                    }
                }
            }

            ClassElement::AccessorProperty(prop) => {
                let Some(decorator) = find_decorator_by_name(&prop.decorators, "Output", consts)
                else {
                    continue;
                };

                let Some(class_property_name) = member_name_ident(allocator, element) else {
                    continue;
                };

                let config = parse_output_config(allocator, decorator, evaluator.as_ref());

                let binding_property_name =
                    config.alias.unwrap_or_else(|| class_property_name.clone());

                outputs.push((class_property_name, binding_property_name));
            }

            // `tryParseDecoratorOutput` accepts any member kind, so a
            // decorated setter, getter or method is an output too.
            ClassElement::MethodDefinition(method) => {
                let Some(decorator) = find_decorator_by_name(&method.decorators, "Output", consts)
                else {
                    continue;
                };

                let Some(class_property_name) = member_name_ident(allocator, element) else {
                    continue;
                };

                let config = parse_output_config(allocator, decorator, evaluator.as_ref());

                let binding_property_name =
                    config.alias.unwrap_or_else(|| class_property_name.clone());

                outputs.push((class_property_name, binding_property_name));
            }

            _ => {}
        }
    }

    outputs
}

// ============================================================================
// @ViewChild/@ViewChildren/@ContentChild/@ContentChildren Decorator Parsing
// and Signal-based Query Detection (viewChild(), viewChildren(), contentChild(), contentChildren())
// ============================================================================

/// Parsed query decorator configuration.
struct QueryConfig<'a> {
    /// The query predicate (type or string selectors).
    predicate: Option<QueryPredicate<'a>>,
    /// Whether this is a static query.
    is_static: bool,
    /// Expression to read from matched elements.
    read: Option<OutputExpression<'a>>,
    /// Whether to include descendants.
    descendants: bool,
    /// Whether a `QueryList` only notifies when its contents change.
    emit_distinct_changes_only: bool,
    /// Whether the predicate was a `forwardRef(() => X)` that extraction
    /// unwrapped. Kept so the partial emitter can re-wrap it.
    is_forward_ref: bool,
}

impl<'a> Default for QueryConfig<'a> {
    fn default() -> Self {
        Self::default_for("")
    }
}

impl<'a> QueryConfig<'a> {
    /// Create a default QueryConfig with the correct `descendants` value for the given decorator.
    ///
    /// Per Angular's compiler: "The default value for descendants is true for every decorator
    /// except @ContentChildren."
    fn default_for(decorator_name: &str) -> Self {
        Self {
            predicate: None,
            is_static: false,
            read: None,
            is_forward_ref: false,
            // For @ContentChildren, default is false; for all others, default is true
            descendants: decorator_name != "ContentChildren",
            emit_distinct_changes_only: true,
        }
    }
}

/// Parse the configuration from a query decorator (@ViewChild, @ContentChild, etc.).
///
/// Handles these variants:
/// - `@ViewChild(MyComponent)` - type predicate
/// - `@ViewChild('refName')` - string selector
/// - `@ViewChild(MyComponent, { static: true, read: ElementRef })` - with options
///
/// The `decorator_name` is used to determine the default value for `descendants`:
/// - For `@ContentChildren`, the default is `false`
/// - For all other query decorators (`@ViewChild`, `@ViewChildren`, `@ContentChild`), the default is `true`
fn parse_query_config<'a>(
    allocator: &'a Allocator,
    decorator: &'a Decorator<'a>,
    decorator_name: &str,
    source_text: Option<&'a str>,
    consts: Option<&super::StringConsts<'a>>,
) -> QueryConfig<'a> {
    // With the file, read like ngtsc does (see [`member_query`]). A query it
    // rejects isn't compiled; [`member_query_error`] reports it.
    if let Some(consts) = consts {
        return match member_query(
            allocator,
            decorator,
            decorator_name,
            Span::default(),
            source_text,
            consts,
        ) {
            Ok(query) => QueryConfig {
                predicate: Some(query.predicate),
                is_static: query.is_static,
                read: query.read,
                descendants: query.descendants,
                emit_distinct_changes_only: query.emit_distinct_changes_only,
                is_forward_ref: query.is_forward_ref,
            },
            Err(_) => QueryConfig::default_for(decorator_name),
        };
    }

    let Expression::CallExpression(call) = &decorator.expression else {
        return QueryConfig::default_for(decorator_name);
    };

    let Some(first_arg) = call.arguments.first().and_then(Argument::as_expression) else {
        return QueryConfig::default_for(decorator_name);
    };

    let mut config = QueryConfig::default_for(decorator_name);

    // The predicate: a string selector or a type/token. `forwardRef` is
    // unwrapped for evaluation; `is_forward_ref` lets the partial emitter
    // re-wrap it (upstream convertFromMaybeForwardRefExpression).
    let unwrapped = try_unwrap_forward_ref(first_arg, None);
    config.is_forward_ref = unwrapped.is_some();
    let node = unwrapped.unwrap_or(first_arg);
    config.predicate = match node {
        Expression::StringLiteral(lit) => {
            let mut list = Vec::new_in(&allocator);
            list.push(js_str_to_ident(lit.value, allocator));
            Some(QueryPredicate::Selectors(list))
        }
        _ => convert_oxc_expression(allocator, node, source_text)
            .or_else(|| make_raw_source(allocator, source_text, node.span()))
            .map(QueryPredicate::Type),
    };

    // Parse options from second argument if present
    if let Some(second_arg) = call.arguments.get(1) {
        if let Argument::ObjectExpression(obj) = second_arg {
            for prop in &obj.properties {
                if let ObjectPropertyKind::ObjectProperty(prop) = prop {
                    let Some(key_name) = get_property_key_name(&prop.key) else {
                        continue;
                    };

                    match key_name.as_str() {
                        "static" => {
                            config.is_static = extract_boolean_value(&prop.value).unwrap_or(false);
                        }
                        "read" => {
                            config.read =
                                convert_oxc_expression(allocator, &prop.value, source_text);
                        }
                        "descendants" => {
                            // Use the decorator-specific default if not explicitly set
                            let default = decorator_name != "ContentChildren";
                            config.descendants =
                                extract_boolean_value(&prop.value).unwrap_or(default);
                        }
                        "emitDistinctChangesOnly" => {
                            config.emit_distinct_changes_only =
                                extract_boolean_value(&prop.value).unwrap_or(true);
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    config
}

/// Type of signal query function.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SignalQueryType {
    ViewChild,
    ViewChildren,
    ContentChild,
    ContentChildren,
}

impl SignalQueryType {
    /// Check if this is a single-result query (viewChild or contentChild).
    fn is_first(&self) -> bool {
        matches!(self, SignalQueryType::ViewChild | SignalQueryType::ContentChild)
    }

    /// Check if this is a view query (viewChild or viewChildren).
    fn is_view_query(&self) -> bool {
        matches!(self, SignalQueryType::ViewChild | SignalQueryType::ViewChildren)
    }

    /// Get the default descendants value for this query type.
    /// Following Angular's pattern: descendants is enabled by default except for contentChildren.
    fn default_descendants(&self) -> bool {
        !matches!(self, SignalQueryType::ContentChildren)
    }
}

/// Try to detect and parse a signal-based query from a property initializer.
///
/// Signal-based queries are created by calling functions like `viewChild()`, `viewChildren()`,
/// `contentChild()`, or `contentChildren()` from `@angular/core`.
///
/// Also handles the `.required()` variant for single-result queries:
/// - `viewChild.required()` - required view child query
/// - `contentChild.required()` - required content child query
///
/// # Examples
/// ```typescript
/// readonly content = viewChild(TemplateRef);
/// readonly requiredContent = viewChild.required(TemplateRef);
/// readonly items = viewChildren(ItemComponent);
/// readonly panel = contentChild('panel');
/// readonly requiredPanel = contentChild.required('panel');
/// readonly tabs = contentChildren(TabComponent, { descendants: true });
/// ```
///
/// Like ngtsc, only Angular's functions count, when `consts` holds the file's
/// imports (see [`super::decorator::initializer_api`]).
fn try_parse_signal_query<'a>(
    allocator: &'a Allocator,
    value: &'a Expression<'a>,
    property_name: Ident<'a>,
    source_text: Option<&'a str>,
    consts: Option<&super::StringConsts<'a>>,
) -> Option<(SignalQueryType, R3QueryMetadata<'a>)> {
    let ((function, _), _, call_expr) =
        super::decorator::initializer_api_call(value, consts, &super::decorator::QUERY_APIS)?;
    let query_type = match function {
        "viewChild" => SignalQueryType::ViewChild,
        "viewChildren" => SignalQueryType::ViewChildren,
        "contentChild" => SignalQueryType::ContentChild,
        _ => SignalQueryType::ContentChildren,
    };

    // Parse the predicate from the first argument
    let predicate_arg = call_expr.arguments.first()?;
    let mut is_forward_ref = false;
    let predicate = match predicate_arg {
        // String selector: viewChild('myRef')
        Argument::StringLiteral(lit) => {
            let mut selectors = oxc_allocator::Vec::new_in(&allocator);
            selectors.push(js_str_to_ident(lit.value, allocator));
            QueryPredicate::Selectors(selectors)
        }
        // Type predicate: viewChild(TemplateRef) or viewChild(forwardRef(() => MyClass))
        _ => {
            // ngtsc emits a non-string locator as written (`WrappedNodeExpr`);
            // a spread (`viewChild(...args)`) isn't an `Expression`, so only
            // the raw source can stand in for it.
            let output_expr = match predicate_arg.as_expression() {
                Some(expr) => {
                    // Unwrap forwardRef for evaluation; `is_forward_ref`
                    // records it so the partial emitter can re-wrap the
                    // predicate.
                    let unwrapped = try_unwrap_forward_ref(expr, consts);
                    is_forward_ref = unwrapped.is_some();
                    let unwrapped_expr = unwrapped.unwrap_or(expr);
                    convert_oxc_expression(allocator, unwrapped_expr, source_text).or_else(
                        || make_raw_source(allocator, source_text, unwrapped_expr.span()),
                    )?
                }
                None => make_raw_source(allocator, source_text, predicate_arg.span())?,
            };
            QueryPredicate::Type(output_expr)
        }
    };

    // Parse options from the second argument if present
    let mut read: Option<OutputExpression<'a>> = None;
    let mut descendants = query_type.default_descendants();

    if let Some(second_arg) = call_expr.arguments.get(1) {
        if let Argument::ObjectExpression(obj) = second_arg {
            for prop in &obj.properties {
                if let ObjectPropertyKind::ObjectProperty(prop) = prop {
                    let Some(key_name) = get_property_key_name(&prop.key) else {
                        continue;
                    };

                    match key_name.as_str() {
                        "read" => {
                            read = convert_oxc_expression(allocator, &prop.value, source_text);
                        }
                        "descendants" => {
                            descendants = extract_boolean_value(&prop.value).unwrap_or(descendants);
                        }
                        _ => {}
                    }
                }
            }
        }
    }

    Some((
        query_type,
        R3QueryMetadata {
            property_name,
            first: query_type.is_first(),
            predicate,
            descendants,
            emit_distinct_changes_only: true,
            read,
            is_static: false, // Signal queries are never static
            is_signal: true,
            is_forward_ref,
        },
    ))
}

/// Extract @ViewChild and @ViewChildren metadata from all properties in a class.
///
/// This function handles both:
/// - Decorator-based queries: `@ViewChild(MyComponent)` / `@ViewChildren(MyComponent)`
/// - Signal-based queries: `viewChild(MyComponent)` / `viewChildren(MyComponent)`
///
/// Query decorators can appear on:
/// - Property definitions: `@ViewChild(X) prop: X;`
/// - Setter methods: `@ViewChild(X) set prop(value: X) { ... }`
/// - Getter methods: `@ViewChild(X) get prop(): X { ... }`
///
/// # Arguments
/// * `allocator` - The allocator for creating new nodes
/// * `class` - The class AST node to extract view queries from
///
/// # Returns
/// A vector of `R3QueryMetadata` for each view query found.
pub fn extract_view_queries<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    source_text: Option<&'a str>,
) -> Vec<'a, R3QueryMetadata<'a>> {
    extract_view_queries_in(allocator, class, source_text, None)
}

/// [`extract_view_queries`], resolving predicates that reference same-file
/// consts (`@ViewChild(SELECTOR)`) the way ngtsc's partial evaluator does, and
/// recognising only Angular's `viewChild()` / `viewChildren()` (see
/// [`super::decorator::initializer_api`]); without `consts`, any function with
/// that name.
pub(crate) fn extract_view_queries_in<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    source_text: Option<&'a str>,
    consts: Option<&super::StringConsts<'a>>,
) -> Vec<'a, R3QueryMetadata<'a>> {
    // Use separate vectors to match Angular's ordering approach.
    // Angular groups queries by type, maintaining declaration order within each group:
    // 1. Signal queries first (viewChild(), viewChildren())
    // 2. @ViewChild decorator queries
    // 3. @ViewChildren decorator queries
    //
    // See: packages/compiler-cli/src/ngtsc/annotations/directive/src/shared.ts
    let mut signal_queries = Vec::new_in(&allocator);
    let mut view_child_queries = Vec::new_in(&allocator);
    let mut view_children_queries = Vec::new_in(&allocator);

    for element in &class.body.body {
        // Property-type members: fields and auto-accessors both reflect as
        // `Property` upstream (`reflectClassMember`), so an `accessor` member
        // is a query member too.
        let prop_like = match element {
            ClassElement::PropertyDefinition(prop) => {
                Some((&prop.decorators, &prop.key, prop.value.as_ref()))
            }
            ClassElement::AccessorProperty(prop) => {
                Some((&prop.decorators, &prop.key, prop.value.as_ref()))
            }
            _ => None,
        };
        if let Some((decorators, _key, value)) = prop_like {
            // Check for signal-based view queries first (viewChild(), viewChildren())
            if let Some(value) = value {
                if let Some(property_name) = member_name_ident(allocator, element) {
                    if let Some((query_type, metadata)) =
                        try_parse_signal_query(allocator, value, property_name, source_text, consts)
                    {
                        if query_type.is_view_query() {
                            signal_queries.push(metadata);
                            continue;
                        }
                    }
                }
            }

            // Check for decorator-based queries (@ViewChild, @ViewChildren)
            if let Some(decorator) = find_decorator_by_name(decorators, "ViewChild", consts) {
                if let Some(property_name) = member_name_ident(allocator, element) {
                    let config =
                        parse_query_config(allocator, decorator, "ViewChild", source_text, consts);
                    if let Some(predicate) = config.predicate {
                        view_child_queries.push(R3QueryMetadata {
                            property_name,
                            first: true,
                            predicate,
                            descendants: config.descendants,
                            emit_distinct_changes_only: config.emit_distinct_changes_only,
                            read: config.read,
                            is_static: config.is_static,
                            is_signal: false,
                            is_forward_ref: config.is_forward_ref,
                        });
                    }
                }
            } else if let Some(decorator) =
                find_decorator_by_name(decorators, "ViewChildren", consts)
            {
                if let Some(property_name) = member_name_ident(allocator, element) {
                    let config = parse_query_config(
                        allocator,
                        decorator,
                        "ViewChildren",
                        source_text,
                        consts,
                    );
                    if let Some(predicate) = config.predicate {
                        view_children_queries.push(R3QueryMetadata {
                            property_name,
                            first: false,
                            predicate,
                            descendants: config.descendants,
                            emit_distinct_changes_only: config.emit_distinct_changes_only,
                            read: config.read,
                            is_static: config.is_static,
                            is_signal: false,
                            is_forward_ref: config.is_forward_ref,
                        });
                    }
                }
            }
        }
        match element {
            ClassElement::MethodDefinition(method)
                if matches!(method.kind, MethodDefinitionKind::Set | MethodDefinitionKind::Get) =>
            {
                // Check for decorator-based queries on setters/getters
                if let Some(decorator) =
                    find_decorator_by_name(&method.decorators, "ViewChild", consts)
                {
                    if let Some(property_name) = member_name_ident(allocator, element) {
                        let config = parse_query_config(
                            allocator,
                            decorator,
                            "ViewChild",
                            source_text,
                            consts,
                        );
                        if let Some(predicate) = config.predicate {
                            view_child_queries.push(R3QueryMetadata {
                                property_name,
                                first: true,
                                predicate,
                                descendants: config.descendants,
                                emit_distinct_changes_only: config.emit_distinct_changes_only,
                                read: config.read,
                                is_static: config.is_static,
                                is_signal: false,
                                is_forward_ref: config.is_forward_ref,
                            });
                        }
                    }
                } else if let Some(decorator) =
                    find_decorator_by_name(&method.decorators, "ViewChildren", consts)
                {
                    if let Some(property_name) = member_name_ident(allocator, element) {
                        let config = parse_query_config(
                            allocator,
                            decorator,
                            "ViewChildren",
                            source_text,
                            consts,
                        );
                        if let Some(predicate) = config.predicate {
                            view_children_queries.push(R3QueryMetadata {
                                property_name,
                                first: false,
                                predicate,
                                descendants: config.descendants,
                                emit_distinct_changes_only: config.emit_distinct_changes_only,
                                read: config.read,
                                is_static: config.is_static,
                                is_signal: false,
                                is_forward_ref: config.is_forward_ref,
                            });
                        }
                    }
                }
            }
            _ => {}
        }
    }

    // Concatenate in Angular's order: signals first, then ViewChild, then ViewChildren
    let mut result = Vec::new_in(&allocator);
    result.extend(signal_queries);
    result.extend(view_child_queries);
    result.extend(view_children_queries);
    result
}

/// Extract @ContentChild and @ContentChildren metadata from all properties in a class.
///
/// This function handles both:
/// - Decorator-based queries: `@ContentChild(MyComponent)` / `@ContentChildren(MyComponent)`
/// - Signal-based queries: `contentChild(MyComponent)` / `contentChildren(MyComponent)`
///
/// Query decorators can appear on:
/// - Property definitions: `@ContentChild(X) prop: X;`
/// - Setter methods: `@ContentChildren(X) set prop(value: QueryList<X>) { ... }`
/// - Getter methods: `@ContentChild(X) get prop(): X { ... }`
///
/// # Arguments
/// * `allocator` - The allocator for creating new nodes
/// * `class` - The class AST node to extract content queries from
///
/// # Returns
/// A vector of `R3QueryMetadata` for each content query found.
pub fn extract_content_queries<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    source_text: Option<&'a str>,
) -> Vec<'a, R3QueryMetadata<'a>> {
    extract_content_queries_in(allocator, class, source_text, None)
}

/// [`extract_content_queries`], resolving predicates that reference same-file
/// consts (`@ViewChild(SELECTOR)`) the way ngtsc's partial evaluator does, and
/// recognising only Angular's `contentChild()` / `contentChildren()` (see
/// [`super::decorator::initializer_api`]); without `consts`, any function with
/// that name.
pub(crate) fn extract_content_queries_in<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    source_text: Option<&'a str>,
    consts: Option<&super::StringConsts<'a>>,
) -> Vec<'a, R3QueryMetadata<'a>> {
    // Use separate vectors to match Angular's ordering approach.
    // Angular groups queries by type, maintaining declaration order within each group:
    // 1. Signal queries first (contentChild(), contentChildren())
    // 2. @ContentChild decorator queries
    // 3. @ContentChildren decorator queries
    //
    // See: packages/compiler-cli/src/ngtsc/annotations/directive/src/shared.ts
    let mut signal_queries = Vec::new_in(&allocator);
    let mut content_child_queries = Vec::new_in(&allocator);
    let mut content_children_queries = Vec::new_in(&allocator);

    for element in &class.body.body {
        let prop_like = match element {
            ClassElement::PropertyDefinition(prop) => {
                Some((&prop.decorators, &prop.key, prop.value.as_ref()))
            }
            ClassElement::AccessorProperty(prop) => {
                Some((&prop.decorators, &prop.key, prop.value.as_ref()))
            }
            _ => None,
        };
        if let Some((decorators, _key, value)) = prop_like {
            // Check for signal-based content queries first (contentChild(), contentChildren())
            if let Some(value) = value {
                if let Some(property_name) = member_name_ident(allocator, element) {
                    if let Some((query_type, metadata)) =
                        try_parse_signal_query(allocator, value, property_name, source_text, consts)
                    {
                        if !query_type.is_view_query() {
                            signal_queries.push(metadata);
                            continue;
                        }
                    }
                }
            }

            // Check for decorator-based queries (@ContentChild, @ContentChildren)
            if let Some(decorator) = find_decorator_by_name(decorators, "ContentChild", consts) {
                if let Some(property_name) = member_name_ident(allocator, element) {
                    let config = parse_query_config(
                        allocator,
                        decorator,
                        "ContentChild",
                        source_text,
                        consts,
                    );
                    if let Some(predicate) = config.predicate {
                        content_child_queries.push(R3QueryMetadata {
                            property_name,
                            first: true,
                            predicate,
                            descendants: config.descendants,
                            emit_distinct_changes_only: config.emit_distinct_changes_only,
                            read: config.read,
                            is_static: config.is_static,
                            is_signal: false,
                            is_forward_ref: config.is_forward_ref,
                        });
                    }
                }
            } else if let Some(decorator) =
                find_decorator_by_name(decorators, "ContentChildren", consts)
            {
                if let Some(property_name) = member_name_ident(allocator, element) {
                    let config = parse_query_config(
                        &allocator,
                        decorator,
                        "ContentChildren",
                        source_text,
                        consts,
                    );
                    if let Some(predicate) = config.predicate {
                        content_children_queries.push(R3QueryMetadata {
                            property_name,
                            first: false,
                            predicate,
                            descendants: config.descendants,
                            emit_distinct_changes_only: config.emit_distinct_changes_only,
                            read: config.read,
                            is_static: config.is_static,
                            is_signal: false,
                            is_forward_ref: config.is_forward_ref,
                        });
                    }
                }
            }
        }
        match element {
            ClassElement::MethodDefinition(method)
                if matches!(method.kind, MethodDefinitionKind::Set | MethodDefinitionKind::Get) =>
            {
                // Check for decorator-based queries on setters/getters
                if let Some(decorator) =
                    find_decorator_by_name(&method.decorators, "ContentChild", consts)
                {
                    if let Some(property_name) = member_name_ident(allocator, element) {
                        let config = parse_query_config(
                            allocator,
                            decorator,
                            "ContentChild",
                            source_text,
                            consts,
                        );
                        if let Some(predicate) = config.predicate {
                            content_child_queries.push(R3QueryMetadata {
                                property_name,
                                first: true,
                                predicate,
                                descendants: config.descendants,
                                emit_distinct_changes_only: config.emit_distinct_changes_only,
                                read: config.read,
                                is_static: config.is_static,
                                is_signal: false,
                                is_forward_ref: config.is_forward_ref,
                            });
                        }
                    }
                } else if let Some(decorator) =
                    find_decorator_by_name(&method.decorators, "ContentChildren", consts)
                {
                    if let Some(property_name) = member_name_ident(allocator, element) {
                        let config = parse_query_config(
                            &allocator,
                            decorator,
                            "ContentChildren",
                            source_text,
                            consts,
                        );
                        if let Some(predicate) = config.predicate {
                            content_children_queries.push(R3QueryMetadata {
                                property_name,
                                first: false,
                                predicate,
                                descendants: config.descendants,
                                emit_distinct_changes_only: config.emit_distinct_changes_only,
                                read: config.read,
                                is_static: config.is_static,
                                is_signal: false,
                                is_forward_ref: config.is_forward_ref,
                            });
                        }
                    }
                }
            }
            _ => {}
        }
    }

    // Concatenate in Angular's order: signals first, then ContentChild, then ContentChildren
    let mut result = Vec::new_in(&allocator);
    result.extend(signal_queries);
    result.extend(content_child_queries);
    result.extend(content_children_queries);
    result
}

// ============================================================================
// @HostBinding/@HostListener Decorator Parsing
// ============================================================================

/// Extract @HostBinding metadata from all properties and methods in a class.
///
/// @HostBinding binds a class property/method to a host element property.
///
/// Handles:
/// - `@HostBinding('class.active')` - with binding name
/// - `@HostBinding()` - uses property name as binding name
///
/// # Arguments
/// * `allocator` - The allocator for creating new nodes
/// * `class` - The class AST node to extract host bindings from
///
/// # Returns
/// A vector of tuples `(hostPropertyName, classPropertyName)` for each host binding found.
pub fn extract_host_bindings<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
) -> Vec<'a, (Ident<'a>, Ident<'a>)> {
    extract_host_bindings_in(allocator, class, None)
}

/// [`extract_host_bindings`] for a class in the file `consts` was collected
/// from, which also recognises `@core.HostBinding()` (see [`is_core_namespace`]).
pub(crate) fn extract_host_bindings_in<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    consts: Option<&super::StringConsts<'a>>,
) -> Vec<'a, (Ident<'a>, Ident<'a>)> {
    let mut bindings = Vec::new_in(&allocator);

    for element in &class.body.body {
        let (decorators, property_name, is_static) = match element {
            ClassElement::PropertyDefinition(prop) => {
                (&prop.decorators, get_property_key_name(&prop.key), prop.r#static)
            }
            ClassElement::MethodDefinition(method) => {
                (&method.decorators, get_property_key_name(&method.key), method.r#static)
            }
            ClassElement::AccessorProperty(prop) => {
                (&prop.decorators, get_property_key_name(&prop.key), prop.r#static)
            }
            _ => continue,
        };

        // ngtsc's `filterToMembersWithDecorator` ignores static members: a
        // `@HostBinding()` on one is not a host binding. Private (`#x`) members
        // can't carry decorators, and `get_property_key_name` skips them anyway.
        if is_static {
            continue;
        }

        let Some(class_property_name) = property_name else {
            continue;
        };

        // Every @HostBinding of the member is a binding: ngtsc compiles
        // `@HostBinding('class.a') @HostBinding('b') get x()` to two.
        for decorator in
            decorators.iter().filter(|d| angular_member_decorator(d, consts) == Some("HostBinding"))
        {
            // Extract the host property name from the decorator argument
            let host_property_name =
                extract_host_binding_name(decorator).unwrap_or_else(|| class_property_name.clone());

            bindings.push((host_property_name, class_property_name.clone()));
        }
    }

    bindings
}

/// Extract the binding name from a @HostBinding decorator.
///
/// Returns the string argument if present, None otherwise.
fn extract_host_binding_name<'a>(decorator: &'a Decorator<'a>) -> Option<Ident<'a>> {
    let Expression::CallExpression(call) = &decorator.expression else {
        return None;
    };

    let first_arg = call.arguments.first()?;

    match first_arg {
        Argument::StringLiteral(lit) => lit.value.as_str().map(Ident::from),
        _ => {
            let expr = first_arg.to_expression();
            extract_string_value(expr)
        }
    }
}

/// Extract @HostListener metadata from all methods in a class.
///
/// @HostListener binds a method to a host element event.
///
/// Handles:
/// - `@HostListener('click')` - simple event
/// - `@HostListener('click', ['$event'])` - with arguments
/// - `@HostListener('window:resize', ['$event.target'])` - window event with arg
///
/// # Arguments
/// * `allocator` - The allocator for creating new nodes
/// * `class` - The class AST node to extract host listeners from
///
/// # Returns
/// A vector of tuples `(eventName, methodName, args)` for each host listener found.
pub fn extract_host_listeners<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
) -> Vec<'a, (Ident<'a>, Ident<'a>, Vec<'a, Ident<'a>>)> {
    extract_host_listeners_in(allocator, class, None)
}

/// [`extract_host_listeners`] for a class in the file `consts` was collected
/// from, which also recognises `@core.HostListener()` (see [`is_core_namespace`]).
pub(crate) fn extract_host_listeners_in<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    consts: Option<&super::StringConsts<'a>>,
) -> Vec<'a, (Ident<'a>, Ident<'a>, Vec<'a, Ident<'a>>)> {
    let mut listeners = Vec::new_in(&allocator);

    for element in &class.body.body {
        // Handle MethodDefinition, PropertyDefinition (for arrow function
        // handlers) and AccessorProperty: ngtsc's `reflectClassMember` reports
        // a TS `accessor` field as a PropertyDeclaration, so
        // `filterToMembersWithDecorator` sees @HostListener on one.
        let (decorators, property_name, is_static) = match element {
            ClassElement::MethodDefinition(method) => {
                (&method.decorators, get_property_key_name(&method.key), method.r#static)
            }
            ClassElement::PropertyDefinition(prop) => {
                (&prop.decorators, get_property_key_name(&prop.key), prop.r#static)
            }
            ClassElement::AccessorProperty(prop) => {
                (&prop.decorators, get_property_key_name(&prop.key), prop.r#static)
            }
            _ => continue,
        };

        // ngtsc's `filterToMembersWithDecorator` ignores static members: a
        // `@HostListener()` on one is not a host listener.
        if is_static {
            continue;
        }

        let Some(method_name) = property_name else {
            continue;
        };

        // Every @HostListener of the member is a listener: ngtsc compiles
        // `@HostListener('click') @HostListener('pointerdown') m() {}` to two.
        for decorator in decorators
            .iter()
            .filter(|d| angular_member_decorator(d, consts) == Some("HostListener"))
        {
            let (event_name, args) = parse_host_listener_config(allocator, decorator);

            let Some(event_name) = event_name else {
                continue;
            };

            listeners.push((event_name, method_name.clone(), args));
        }
    }

    listeners
}

/// ngtsc's error for the `@HostBinding` / `@HostListener` members, in
/// `extractHostBindings` order (the `@HostBinding`s first, then the
/// `@HostListener`s; the first error wins):
///
/// - an argument that is a string with a lone surrogate (`'\uD800'`). It has no
///   `&str`, so oxc can't read it; rather than fall back (to the member name, no
///   listener, no arguments) it reports what ngtsc reports for an argument it
///   can't read.
/// - from 22.3.0-rc.0, the `verifyHostBindings` errors of each `@HostBinding`'s
///   host property name, at the decorator (see
///   [`super::decorator::host_binding_decorator_error`]). The name is the
///   argument as ngtsc's evaluator reads it (`const T = 'onx'; @HostBinding(T)`),
///   or the member name when there is no argument. An argument oxc can't read
///   to a string, and a computed member key (which ngtsc's reflection drops),
///   are not checked.
///
/// Upstream's other argument checks aren't ported.
pub(crate) fn host_member_error<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    consts: &super::StringConsts<'a>,
    angular_version: Option<crate::AngularVersion>,
) -> Option<(String, Span)> {
    // The members `extract_host_bindings_in` / `extract_host_listeners_in`
    // compile, with each of their decorators, its call (if it is one), the
    // member name and whether the key is computed.
    let members = |name: &'static str| {
        class
            .body
            .body
            .iter()
            .filter_map(move |element| {
                let (decorators, key, is_static, computed) = match element {
                    ClassElement::PropertyDefinition(prop) => {
                        (&prop.decorators, &prop.key, prop.r#static, prop.key.is_computed())
                    }
                    ClassElement::MethodDefinition(method) => {
                        (&method.decorators, &method.key, method.r#static, method.key.is_computed())
                    }
                    ClassElement::AccessorProperty(prop) => {
                        (&prop.decorators, &prop.key, prop.r#static, prop.key.is_computed())
                    }
                    _ => return None,
                };
                if is_static {
                    return None;
                }
                let member_name = get_property_key_name(key)?;
                // Every stacked decorator is compiled, so every one is checked
                Some(decorators.iter().filter_map(move |decorator| {
                    if angular_member_decorator(decorator, Some(consts)) != Some(name) {
                        return None;
                    }
                    let call = match &decorator.expression {
                        Expression::CallExpression(call) => Some(&**call),
                        _ => None,
                    };
                    Some((decorator, call, member_name.clone(), computed))
                }))
            })
            .flatten()
    };
    let suffix = Value::Dynamic.wrong_type_suffix();
    let is_lone = |arg: &Argument<'_>| arg.as_expression().is_some_and(is_lone_surrogate_literal);
    let verify = angular_version.is_none_or(|v| v.verifies_namespaced_host_bindings());
    for (decorator, call, member_name, computed) in members("HostBinding") {
        if call.is_some_and(|call| call.arguments.first().is_some_and(is_lone)) {
            return Some((
                format!("@HostBinding's argument must be a string{suffix}"),
                decorator.span,
            ));
        }
        if verify && !computed {
            let prop = match call.and_then(|call| call.arguments.first()) {
                Some(arg) => arg.as_expression().and_then(|expr| {
                    super::decorator::evaluate_string_value(allocator, expr, consts)
                }),
                None => Some(member_name),
            };
            if let Some(prop) = prop
                && let Some(error) = super::decorator::host_binding_decorator_error(prop.as_str())
            {
                return Some((error, decorator.span));
            }
        }
    }
    for (_, call, _, _) in members("HostListener") {
        let Some(call) = call else { continue };
        let Some(event_name) = call.arguments.first() else { continue };
        if is_lone(event_name) {
            let message = format!("@HostListener's event name argument must be a string{suffix}");
            return Some((message, event_name.span()));
        }
        if let Some(Argument::ArrayExpression(args)) = call.arguments.get(1)
            && let Some(position) = args
                .elements
                .iter()
                .position(|elem| elem.as_expression().is_some_and(is_lone_surrogate_literal))
        {
            let message = format!(
                "Failed to resolve @HostListener.args at position {position} to a string{suffix}"
            );
            return Some((message, args.span));
        }
    }
    None
}

/// A string literal, or a template literal without substitutions, holding a
/// lone surrogate (`'\uD800'`).
fn is_lone_surrogate_literal(expr: &Expression<'_>) -> bool {
    match expr {
        Expression::StringLiteral(lit) => lit.value.has_lone_surrogate(),
        Expression::TemplateLiteral(tpl) if tpl.expressions.is_empty() => {
            tpl.quasis.first().and_then(|q| q.value.cooked).is_some_and(|c| c.has_lone_surrogate())
        }
        _ => false,
    }
}

/// Parse the configuration from a @HostListener decorator.
///
/// Returns the event name and list of argument expressions.
fn parse_host_listener_config<'a>(
    allocator: &'a Allocator,
    decorator: &'a Decorator<'a>,
) -> (Option<Ident<'a>>, Vec<'a, Ident<'a>>) {
    let mut args = Vec::new_in(&allocator);

    let Expression::CallExpression(call) = &decorator.expression else {
        return (None, args);
    };

    // First argument: event name
    let event_name = call.arguments.first().and_then(|arg| match arg {
        Argument::StringLiteral(lit) => lit.value.as_str().map(Ident::from),
        _ => {
            let expr = arg.to_expression();
            extract_string_value(expr)
        }
    });

    // Second argument: array of argument strings. One with a lone surrogate
    // (`'\uD800'`) can't be read; leaving out only that one would shift the
    // later ones, so the whole list is left out, as for a second argument
    // that isn't an array literal ([`host_member_error`] reports it).
    if let Some(second_arg) = call.arguments.get(1) {
        if let Argument::ArrayExpression(arr) = second_arg
            && !arr
                .elements
                .iter()
                .any(|elem| elem.as_expression().is_some_and(is_lone_surrogate_literal))
        {
            for elem in &arr.elements {
                match elem {
                    ArrayExpressionElement::StringLiteral(lit) => {
                        if let Some(arg) = lit.value.as_str() {
                            args.push(arg.into());
                        }
                    }
                    ArrayExpressionElement::Elision(_) => {}
                    _ => {
                        let expr = elem.to_expression();
                        if let Some(s) = extract_string_value(expr) {
                            args.push(s);
                        }
                    }
                }
            }
        }
    }

    (event_name, args)
}

// ============================================================================
// Tests
// ============================================================================

/// A class's view and content queries as they're compiled: member decorators
/// and signal queries (predicates referencing same-file consts resolved), then
/// `queries:` from its `@Component` / `@Directive` metadata, in ngtsc's order.
pub fn extract_class_queries<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    source_text: Option<&'a str>,
    consts: &super::StringConsts<'a>,
) -> (Vec<'a, R3QueryMetadata<'a>>, Vec<'a, R3QueryMetadata<'a>>) {
    let mut view = extract_view_queries_in(allocator, class, source_text, Some(consts));
    let mut content = extract_content_queries_in(allocator, class, source_text, Some(consts));
    if let Some((Some(config), name)) = super::angular_decorator_config(class, consts) {
        let queries = parse_decorator_queries(allocator, config, class, source_text, consts, name);
        view.extend(queries.view);
        content.extend(queries.content);
    }
    (view, content)
}

// ============================================================================
// `queries:` in @Directive / @Component metadata
// ============================================================================

/// Queries declared in decorator metadata, e.g.
/// `@Directive({ queries: { el: new ViewChild('el') } })`.
pub(crate) struct DecoratorQueries<'a> {
    pub view: Vec<'a, R3QueryMetadata<'a>>,
    pub content: Vec<'a, R3QueryMetadata<'a>>,
    /// The first error ngtsc reports for them, and the node it reports it on.
    pub error: Option<(String, Span)>,
}

const QUERY_TYPES: &[&str] = &["ViewChild", "ViewChildren", "ContentChild", "ContentChildren"];

/// ngtsc's `unwrapExpression`: parentheses and `as` casts.
fn unwrap_expression<'a>(mut expr: &'a Expression<'a>) -> &'a Expression<'a> {
    loop {
        expr = match expr {
            Expression::ParenthesizedExpression(e) => &e.expression,
            Expression::TSAsExpression(e) => &e.expression,
            _ => return expr,
        };
    }
}

/// ngtsc's `reflectObjectLiteral`: property assignments with a static name and
/// shorthand properties; anything else is skipped.
fn reflect_object_literal<'a>(
    obj: &'a oxc_ast::ast::ObjectExpression<'a>,
) -> std::vec::Vec<(String, &'a Expression<'a>)> {
    let mut entries: std::vec::Vec<(String, &'a Expression<'a>)> = std::vec::Vec::new();
    for prop in &obj.properties {
        let ObjectPropertyKind::ObjectProperty(prop) = prop else { continue };
        if prop.key.is_computed() {
            continue;
        }
        let name = match &prop.key {
            PropertyKey::StaticIdentifier(id) => id.name.to_string(),
            PropertyKey::StaticStringLiteral(s) | PropertyKey::StringLiteral(s) => {
                match s.value.as_str() {
                    Some(name) => name.to_string(),
                    None => continue,
                }
            }
            PropertyKey::StaticNumericLiteral(n) | PropertyKey::NumericLiteral(n) => {
                n.value.to_string()
            }
            _ => continue,
        };
        // A Map keeps the first key's position and the last value.
        match entries.iter_mut().find(|(k, _)| *k == name) {
            Some(entry) => entry.1 = &prop.value,
            None => entries.push((name, &prop.value)),
        }
    }
    entries
}

/// The value of the field `name` in a decorator metadata object, read like
/// ngtsc's `reflectObjectLiteral` (see [`reflect_object_literal`]): the last
/// `name: value` or shorthand `name`. A computed key (`['name']: value`), a
/// method and an accessor are no fields.
pub(crate) fn metadata_field<'a>(
    config: &'a oxc_ast::ast::ObjectExpression<'a>,
    name: &str,
) -> Option<&'a Expression<'a>> {
    config.properties.iter().rev().find_map(|prop| {
        let ObjectPropertyKind::ObjectProperty(prop) = prop else { return None };
        let is_named = match &prop.key {
            PropertyKey::StaticIdentifier(id) => id.name == name,
            PropertyKey::StaticStringLiteral(key) => key.value.as_str() == Some(name),
            _ => false,
        };
        is_named.then_some(&prop.value)
    })
}

/// Parse `queries:` from a decorator metadata object.
///
/// Reference: `extractQueriesFromDecorator` / `extractDecoratorQueryMetadata` in
/// packages/compiler-cli/src/ngtsc/annotations/directive/src/shared.ts
pub(crate) fn parse_decorator_queries<'a>(
    allocator: &'a Allocator,
    config: &'a oxc_ast::ast::ObjectExpression<'a>,
    class: &'a Class<'a>,
    source_text: Option<&'a str>,
    consts: &super::StringConsts<'a>,
    decorator_name: &str,
) -> DecoratorQueries<'a> {
    let mut queries = DecoratorQueries {
        view: Vec::new_in(&allocator),
        content: Vec::new_in(&allocator),
        error: None,
    };
    let Some(query_data) = super::decorator::config_property(config, "queries", consts) else {
        return queries;
    };
    let Expression::ObjectExpression(query_data) = query_data else {
        queries.error = Some((
            "Decorator queries metadata must be an object literal".into(),
            query_data.span(),
        ));
        return queries;
    };
    let evaluator = super::evaluator::Evaluator::new(consts);
    // Where each query is written, for the collision error below.
    let (mut content_exprs, mut view_exprs) = (std::vec::Vec::new(), std::vec::Vec::new());
    for (property_name, expr) in reflect_object_literal(query_data) {
        let not_a_query = || {
            Some((
                "Decorator query metadata must be an instance of a query type".into(),
                query_data.span,
            ))
        };
        let Expression::NewExpression(new_expr) = unwrap_expression(expr) else {
            queries.error = not_a_query();
            return queries;
        };
        // `new ViewChild(...)` / `new core.ViewChild(...)`, imported from @angular/core.
        let type_name = match &new_expr.callee {
            Expression::Identifier(id) => consts
                .scope()
                .import(id.name.as_str())
                .filter(|i| i.module == CORE)
                .and_then(|i| i.imported),
            Expression::StaticMemberExpression(m) => match &m.object {
                Expression::Identifier(ns) if is_core_namespace(Some(consts), &ns.name) => {
                    Some(m.property.name.as_str())
                }
                _ => None,
            },
            _ => None,
        };
        let Some(type_name) = type_name.filter(|t| QUERY_TYPES.contains(t)) else {
            queries.error = not_a_query();
            return queries;
        };
        match decorator_query(
            allocator,
            consts,
            &evaluator,
            type_name,
            &new_expr.arguments,
            new_expr.span,
            &property_name,
            source_text,
        ) {
            Ok(query) if type_name.starts_with("Content") => {
                queries.content.push(query);
                content_exprs.push(new_expr.span);
            }
            Ok(query) => {
                queries.view.push(query);
                view_exprs.push(new_expr.span);
            }
            Err(error) => {
                queries.error = Some(error);
                return queries;
            }
        }
    }

    // A signal query member for the same property is an error: one calling
    // Angular's `viewChild()`, `contentChildren()`, ... (not just any function
    // named like them). Any member kind with an initializer counts, and a
    // `#x` member's name includes the '#'.
    let signal_queries: std::vec::Vec<String> = class
        .body
        .body
        .iter()
        .filter_map(|element| {
            let value = match element {
                ClassElement::PropertyDefinition(prop) => prop.value.as_ref(),
                ClassElement::AccessorProperty(accessor) => accessor.value.as_ref(),
                _ => return None,
            };
            let name = member_name(element)?;
            super::decorator::is_initializer_api_call(value?, consts, &super::decorator::QUERY_APIS)
                .then_some(name)
        })
        .collect();
    // ngtsc checks the content queries first, and reports the `new` expression.
    let collision = queries
        .content
        .iter()
        .zip(content_exprs)
        .chain(queries.view.iter().zip(view_exprs))
        .find(|(q, _)| signal_queries.iter().any(|name| name == q.property_name.as_str()));
    if let Some((_, span)) = collision {
        queries.error = Some((
            format!(
                "Query is declared multiple times. \"@{decorator_name}\" declares a query for the same property."
            ),
            span,
        ));
    }
    queries
}

/// A query member decorator (`@ViewChild('el', {static: true})` on the
/// member at `span`), read like ngtsc's `extractDecoratorQueryMetadata` (see
/// [`decorator_query`]): the options are evaluated, so a same-file `const`
/// counts and a value of the wrong type is an error.
fn member_query<'a>(
    allocator: &'a Allocator,
    decorator: &'a Decorator<'a>,
    name: &str,
    span: Span,
    source_text: Option<&'a str>,
    consts: &super::StringConsts<'a>,
) -> Result<R3QueryMetadata<'a>, (String, Span)> {
    // `@ViewChild` without a call has no arguments.
    let args: &'a [Argument<'a>] = match &decorator.expression {
        Expression::CallExpression(call) => &call.arguments,
        _ => &[],
    };
    let evaluator = super::evaluator::Evaluator::new(consts);
    decorator_query(allocator, consts, &evaluator, name, args, span, "", source_text)
}

/// The first error ngtsc raises for a class's query members
/// (`parseQueriesOfClassFields`), in member order: the one [`member_query`]
/// reports for a decorator, the ones `tryParseSignalQueryFromInitializer`
/// reports for a signal initializer, or — once a member is a query — it being
/// on a static member (`INCORRECTLY_DECLARED_ON_STATIC_MEMBER`), each on the
/// node ngtsc points at.
pub(crate) fn member_query_error<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    source_text: Option<&'a str>,
    consts: &super::StringConsts<'a>,
) -> Option<(String, Span)> {
    class.body.body.iter().find_map(|element| {
        // Upstream's `isPropertyTypeMember`: only getters, setters and
        // properties (incl. auto-accessors) may hold a query decorator.
        let (key, decorators, value, is_static, accessibility, readonly, span, is_property_type) =
            match element {
                ClassElement::PropertyDefinition(prop) => (
                    &prop.key,
                    &prop.decorators,
                    prop.value.as_ref(),
                    prop.r#static,
                    prop.accessibility,
                    prop.readonly,
                    prop.span,
                    true,
                ),
                ClassElement::AccessorProperty(accessor) => (
                    &accessor.key,
                    &accessor.decorators,
                    accessor.value.as_ref(),
                    accessor.r#static,
                    accessor.accessibility,
                    false,
                    accessor.span,
                    true,
                ),
                ClassElement::MethodDefinition(method) => (
                    &method.key,
                    &method.decorators,
                    None,
                    method.r#static,
                    method.accessibility,
                    false,
                    method.span,
                    matches!(method.kind, MethodDefinitionKind::Get | MethodDefinitionKind::Set),
                ),
                _ => return None,
            };
        // A member `reflectClassMember` can't name (`['k']`, `0:`) is not in
        // `getMembersOfClass` upstream, so it raises no query diagnostics.
        member_name(element)?;
        // ngtsc's `getAngularDecorators` collects every query decorator, in
        // member-decorator order.
        let query_decorators: std::vec::Vec<(&Decorator<'_>, &'static str)> = decorators
            .iter()
            .filter_map(|d| {
                angular_core_decorator(d, Some(consts), QUERY_TYPES).map(|name| (d, name))
            })
            .collect();
        // `tryGetQueryFromFieldDecorator` reports these collisions first,
        // before the member-kind and query metadata checks.
        if query_decorators.len() > 1 {
            return Some(("Cannot combine multiple query decorators.".to_string(), span));
        }
        // `@Input` as written (`decorators.some(v => v.name === 'Input')`):
        // an aliased `@In` doesn't count, `@core.Input` does.
        if !query_decorators.is_empty()
            && decorators.iter().any(|d| decorator_written_name(d) == "Input")
        {
            return Some((
                "Cannot combine @Input decorators with query decorators".to_string(),
                span,
            ));
        }
        let decorator = query_decorators.first().copied();
        // Its member-kind check (DECORATOR_UNEXPECTED) runs before the
        // decorator metadata is parsed upstream (`isPropertyTypeMember`
        // precedes `extractDecoratorQueryMetadata`).
        if decorator.is_some() && !is_property_type {
            return Some(("Query decorator must go on a property-type member".to_string(), span));
        }
        // A query decorator's own errors come next (`tryGetQueryFromFieldDecorator`).
        if let Some((decorator, name)) = decorator
            && let Some(error) =
                member_query(allocator, decorator, name, span, source_text, consts).err()
        {
            return Some(error);
        }
        // Then the signal query's own errors (`tryParseSignalQueryFromInitializer`).
        let signal = value.and_then(|value| {
            super::decorator::initializer_api_call(
                value,
                Some(consts),
                &super::decorator::QUERY_APIS,
            )
        });
        if let Some((api, _, call)) = signal {
            // The member-visibility check runs before the locator/options are read.
            let level = member_access_level(key, accessibility, readonly);
            if let Some(error) = initializer_api_access_error(api, level, QUERY_ACCESS, call) {
                return Some(error);
            }
            if let Some((_, message, span)) = signal_query_call_error(call) {
                return Some((message, span));
            }
        }
        // ngtsc rejects `@ViewChild` (and friends) with a signal query initializer.
        if let (Some((decorator, name)), Some(_)) = (decorator, signal) {
            let message = format!("Using @{name} with a signal-based query is not allowed.");
            return Some((message, decorator.span));
        }
        // A query on a static member (INCORRECTLY_DECLARED_ON_STATIC_MEMBER),
        // on the decorator or the call.
        if is_static {
            let node = decorator
                .map(|(decorator, _)| decorator.span)
                .or(signal.map(|(_, _, call)| call.span));
            if let Some(span) = node {
                let message = "Query is incorrectly declared on a static class member.".to_string();
                return Some((message, span));
            }
        }
        None
    })
}

/// ngtsc's `extractDecoratorQueryMetadata`: one `@ViewChild(predicate,
/// options?)` member decorator, or `new ViewChild(...)` in `queries:`, and
/// friends. `args` are its arguments and `span` the member or the `new`
/// expression. An error comes with the node ngtsc reports it on.
#[expect(clippy::too_many_arguments)]
fn decorator_query<'a>(
    allocator: &'a Allocator,
    consts: &super::StringConsts<'a>,
    evaluator: &super::evaluator::Evaluator<'_, 'a>,
    name: &str,
    args: &'a [Argument<'a>],
    span: Span,
    property_name: &str,
    source_text: Option<&'a str>,
) -> Result<R3QueryMetadata<'a>, (String, Span)> {
    use super::evaluator::Value;
    let Some(first) = args.first().and_then(Argument::as_expression) else {
        return Err((format!("@{name} must have arguments"), span));
    };
    let unwrapped = try_unwrap_forward_ref(first, Some(consts));
    let is_forward_ref = unwrapped.is_some();
    let node = unwrapped.unwrap_or(first);
    let at_node = |message: String| (message, node.span());
    let predicate = match evaluator.evaluate(node) {
        // Like ngtsc, a reference or a value that can't be statically
        // evaluated is wrapped in a `WrappedNodeExpr` and emitted as written,
        // so the source text is the fallback for nodes the output AST can't
        // represent (`class Foo {}`, an import, ...).
        Value::Reference { .. } | Value::Dynamic | Value::Function(_) => {
            let expr = convert_oxc_expression(allocator, node, source_text)
                .or_else(|| make_raw_source(allocator, source_text, node.span()))
                .ok_or_else(|| at_node(format!("@{name} predicate cannot be interpreted")))?;
            QueryPredicate::Type(expr)
        }
        Value::String(s) => {
            let mut selectors = Vec::new_in(&allocator);
            selectors.push(Ident::from(allocator.alloc_str(&s)));
            QueryPredicate::Selectors(selectors)
        }
        Value::Array(items) => {
            let mut selectors = Vec::new_in(&allocator);
            for (i, item) in items.iter().enumerate() {
                let Value::String(s) = item else {
                    return Err(at_node(super::decorator::value_error(
                        &format!("@{name} predicate"),
                        || {
                            format!(
                                "Failed to resolve @{name} predicate at position {i} to a string"
                            )
                        },
                        item,
                    )));
                };
                selectors.push(Ident::from(allocator.alloc_str(s)));
            }
            QueryPredicate::Selectors(selectors)
        }
        other => {
            return Err(at_node(format!(
                "@{name} predicate cannot be interpreted{}",
                other.wrong_type_suffix()
            )));
        }
    };

    let mut config = QueryConfig::default_for(name);
    if args.len() == 2 {
        let options = args[1].as_expression().map(unwrap_expression);
        let Some(Expression::ObjectExpression(options)) = options else {
            let span = options.map_or(args[1].span(), GetSpan::span);
            return Err((format!("@{name} options must be an object literal"), span));
        };
        for (key, value) in reflect_object_literal(options) {
            // ngtsc reports a bad `static` on the predicate, the others on their value.
            let flag = |option: &str, span: Span| match evaluator.evaluate(value) {
                Value::Bool(b) => Ok(b),
                other => Err((
                    super::decorator::value_error(
                        &format!("@{name} options.{option}"),
                        || format!("@{name} options.{option} must be a boolean"),
                        &other,
                    ),
                    span,
                )),
            };
            match key.as_str() {
                "read" => config.read = convert_oxc_expression(allocator, value, source_text),
                "descendants" => config.descendants = flag("descendants", value.span())?,
                "emitDistinctChangesOnly" => {
                    config.emit_distinct_changes_only =
                        flag("emitDistinctChangesOnly", value.span())?;
                }
                "static" => config.is_static = flag("static", node.span())?,
                _ => {}
            }
        }
    } else if args.len() > 2 {
        return Err(at_node(format!("@{name} has too many arguments")));
    }

    Ok(R3QueryMetadata {
        property_name: Ident::from(allocator.alloc_str(property_name)),
        first: name == "ViewChild" || name == "ContentChild",
        predicate,
        descendants: config.descendants,
        emit_distinct_changes_only: config.emit_distinct_changes_only,
        read: config.read,
        is_static: config.is_static,
        is_signal: false,
        is_forward_ref,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxc_allocator::Allocator;
    use oxc_ast::ast::{Declaration, ExportDefaultDeclarationKind, Statement};
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    /// Helper function to parse code and extract the first class.
    fn parse_class<'a>(allocator: &'a Allocator, code: &'a str) -> Option<&'a Class<'a>> {
        let source_type = SourceType::tsx();
        let parser_ret = Parser::new(allocator, code, source_type).parse();
        let program = allocator.alloc(parser_ret.program);

        for stmt in &program.body {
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

            if class.is_some() {
                return class;
            }
        }

        None
    }

    // =========================================================================
    // @Input Tests
    // =========================================================================

    #[test]
    fn test_extract_simple_input() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @Input() value: string;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].class_property_name.as_str(), "value");
        assert_eq!(inputs[0].binding_property_name.as_str(), "value");
        assert!(!inputs[0].required);
        assert!(!inputs[0].is_signal);
        assert!(inputs[0].transform_function.is_none());
    }

    #[test]
    fn test_extract_input_with_alias() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @Input('inputAlias') value: string;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].class_property_name.as_str(), "value");
        assert_eq!(inputs[0].binding_property_name.as_str(), "inputAlias");
    }

    #[test]
    fn test_extract_input_with_config_object() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @Input({ alias: 'myAlias', required: true }) value: string;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].class_property_name.as_str(), "value");
        assert_eq!(inputs[0].binding_property_name.as_str(), "myAlias");
        assert!(inputs[0].required);
    }

    #[test]
    fn test_extract_input_required_only() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @Input({ required: true }) value: string;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].class_property_name.as_str(), "value");
        assert_eq!(inputs[0].binding_property_name.as_str(), "value");
        assert!(inputs[0].required);
    }

    #[test]
    fn test_extract_input_with_transform() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @Input({ transform: booleanAttribute }) disabled: boolean;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].class_property_name.as_str(), "disabled");
        assert!(inputs[0].transform_function.is_some());
    }

    #[test]
    fn test_extract_multiple_inputs() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @Input() name: string;
                @Input('ageAlias') age: number;
                @Input({ required: true }) id: string;
                normalProperty: string;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 3);

        assert_eq!(inputs[0].class_property_name.as_str(), "name");
        assert_eq!(inputs[0].binding_property_name.as_str(), "name");

        assert_eq!(inputs[1].class_property_name.as_str(), "age");
        assert_eq!(inputs[1].binding_property_name.as_str(), "ageAlias");

        assert_eq!(inputs[2].class_property_name.as_str(), "id");
        assert!(inputs[2].required);
    }

    #[test]
    fn test_extract_input_on_setter() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                private _value: string;

                @Input()
                set value(v: string) { this._value = v; }
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].class_property_name.as_str(), "value");
    }

    // =========================================================================
    // Signal Input Tests (input(), input.required())
    // =========================================================================

    #[test]
    fn test_signal_input_simple() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly formGroup = input<FormGroup>();
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].class_property_name.as_str(), "formGroup");
        assert_eq!(inputs[0].binding_property_name.as_str(), "formGroup");
        assert!(!inputs[0].required);
        assert!(inputs[0].is_signal);
        assert!(inputs[0].transform_function.is_none());
    }

    #[test]
    fn test_signal_input_required() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly count = input.required<number>();
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].class_property_name.as_str(), "count");
        assert_eq!(inputs[0].binding_property_name.as_str(), "count");
        assert!(inputs[0].required);
        assert!(inputs[0].is_signal);
    }

    #[test]
    fn test_signal_input_with_default_value() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly name = input('default');
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].class_property_name.as_str(), "name");
        assert_eq!(inputs[0].binding_property_name.as_str(), "name");
        assert!(!inputs[0].required);
        assert!(inputs[0].is_signal);
    }

    #[test]
    fn test_signal_input_with_alias() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly value = input<string>(undefined, { alias: 'myAlias' });
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].class_property_name.as_str(), "value");
        assert_eq!(inputs[0].binding_property_name.as_str(), "myAlias");
        assert!(!inputs[0].required);
        assert!(inputs[0].is_signal);
    }

    #[test]
    fn test_signal_input_required_with_alias() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly value = input.required<string>({ alias: 'requiredAlias' });
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].class_property_name.as_str(), "value");
        assert_eq!(inputs[0].binding_property_name.as_str(), "requiredAlias");
        assert!(inputs[0].required);
        assert!(inputs[0].is_signal);
    }

    #[test]
    fn test_mixed_decorator_and_signal_inputs() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @Input() decoratorInput: string;
                readonly signalInput = input<number>();
                readonly requiredSignal = input.required<boolean>();
                normalProperty: string;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 3);

        // Decorator input
        assert_eq!(inputs[0].class_property_name.as_str(), "decoratorInput");
        assert!(!inputs[0].is_signal);

        // Signal input
        assert_eq!(inputs[1].class_property_name.as_str(), "signalInput");
        assert!(inputs[1].is_signal);
        assert!(!inputs[1].required);

        // Required signal input
        assert_eq!(inputs[2].class_property_name.as_str(), "requiredSignal");
        assert!(inputs[2].is_signal);
        assert!(inputs[2].required);
    }

    #[test]
    fn test_signal_input_not_confused_with_other_functions() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly notAnInput = someOtherFunction<string>();
                readonly alsoNotInput = myInput();
                readonly realInput = input<number>();
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].class_property_name.as_str(), "realInput");
        assert!(inputs[0].is_signal);
    }

    // =========================================================================
    // Model Signal Tests (model(), model.required())
    // =========================================================================

    #[test]
    fn test_signal_model_simple() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly open = model(false);
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        // Check inputs
        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].class_property_name.as_str(), "open");
        assert_eq!(inputs[0].binding_property_name.as_str(), "open");
        assert!(!inputs[0].required);
        assert!(inputs[0].is_signal);

        // Check outputs - model creates output with "Change" suffix
        let outputs = extract_output_metadata(&allocator, class.as_ref().unwrap());
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].0.as_str(), "open"); // class property name
        assert_eq!(outputs[0].1.as_str(), "openChange"); // binding name with Change suffix
    }

    #[test]
    fn test_signal_model_required() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly count = model.required<number>();
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        // Check inputs
        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].class_property_name.as_str(), "count");
        assert_eq!(inputs[0].binding_property_name.as_str(), "count");
        assert!(inputs[0].required);
        assert!(inputs[0].is_signal);

        // Check outputs
        let outputs = extract_output_metadata(&allocator, class.as_ref().unwrap());
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].0.as_str(), "count");
        assert_eq!(outputs[0].1.as_str(), "countChange");
    }

    #[test]
    fn test_signal_model_with_alias() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly value = model<string>(undefined, { alias: 'myAlias' });
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        // Check inputs - binding name should be alias
        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].class_property_name.as_str(), "value");
        assert_eq!(inputs[0].binding_property_name.as_str(), "myAlias");
        assert!(!inputs[0].required);
        assert!(inputs[0].is_signal);

        // Check outputs - output binding should be alias + "Change"
        let outputs = extract_output_metadata(&allocator, class.as_ref().unwrap());
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].0.as_str(), "value");
        assert_eq!(outputs[0].1.as_str(), "myAliasChange");
    }

    #[test]
    fn test_signal_model_required_with_alias() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly value = model.required<string>({ alias: 'requiredAlias' });
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        // Check inputs
        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].class_property_name.as_str(), "value");
        assert_eq!(inputs[0].binding_property_name.as_str(), "requiredAlias");
        assert!(inputs[0].required);
        assert!(inputs[0].is_signal);

        // Check outputs
        let outputs = extract_output_metadata(&allocator, class.as_ref().unwrap());
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].0.as_str(), "value");
        assert_eq!(outputs[0].1.as_str(), "requiredAliasChange");
    }

    #[test]
    fn test_mixed_model_and_input_signals() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @Input() decoratorInput: string;
                readonly signalInput = input<number>();
                readonly modelSignal = model(false);
                readonly requiredModel = model.required<string>();
                normalProperty: string;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        // Check inputs - should have all 4 inputs
        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 4);

        // Decorator input
        assert_eq!(inputs[0].class_property_name.as_str(), "decoratorInput");
        assert!(!inputs[0].is_signal);

        // Signal input
        assert_eq!(inputs[1].class_property_name.as_str(), "signalInput");
        assert!(inputs[1].is_signal);
        assert!(!inputs[1].required);

        // Model signal (creates input + output)
        assert_eq!(inputs[2].class_property_name.as_str(), "modelSignal");
        assert!(inputs[2].is_signal);
        assert!(!inputs[2].required);

        // Required model signal
        assert_eq!(inputs[3].class_property_name.as_str(), "requiredModel");
        assert!(inputs[3].is_signal);
        assert!(inputs[3].required);

        // Check outputs - only model signals create outputs
        let outputs = extract_output_metadata(&allocator, class.as_ref().unwrap());
        assert_eq!(outputs.len(), 2);
        assert_eq!(outputs[0].0.as_str(), "modelSignal");
        assert_eq!(outputs[0].1.as_str(), "modelSignalChange");
        assert_eq!(outputs[1].0.as_str(), "requiredModel");
        assert_eq!(outputs[1].1.as_str(), "requiredModelChange");
    }

    #[test]
    fn test_model_not_confused_with_other_functions() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly notAModel = someOtherFunction<string>();
                readonly alsoNotModel = myModel();
                readonly realModel = model<number>();
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        // Only realModel should be detected as input
        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 1);
        assert_eq!(inputs[0].class_property_name.as_str(), "realModel");
        assert!(inputs[0].is_signal);

        // Only realModel should generate output
        let outputs = extract_output_metadata(&allocator, class.as_ref().unwrap());
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].0.as_str(), "realModel");
        assert_eq!(outputs[0].1.as_str(), "realModelChange");
    }

    // =========================================================================
    // @Output Tests
    // =========================================================================

    #[test]
    fn test_extract_simple_output() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @Output() valueChange = new EventEmitter<string>();
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let outputs = extract_output_metadata(&allocator, class.as_ref().unwrap());
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].0.as_str(), "valueChange");
        assert_eq!(outputs[0].1.as_str(), "valueChange");
    }

    #[test]
    fn test_extract_output_with_alias() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @Output('changed') valueChange = new EventEmitter<string>();
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let outputs = extract_output_metadata(&allocator, class.as_ref().unwrap());
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].0.as_str(), "valueChange");
        assert_eq!(outputs[0].1.as_str(), "changed");
    }

    #[test]
    fn test_extract_multiple_outputs() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @Output() onClick = new EventEmitter<void>();
                @Output('hover') onHover = new EventEmitter<MouseEvent>();
                normalProperty: string;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let outputs = extract_output_metadata(&allocator, class.as_ref().unwrap());
        assert_eq!(outputs.len(), 2);

        assert_eq!(outputs[0].0.as_str(), "onClick");
        assert_eq!(outputs[0].1.as_str(), "onClick");

        assert_eq!(outputs[1].0.as_str(), "onHover");
        assert_eq!(outputs[1].1.as_str(), "hover");
    }

    // =========================================================================
    // Signal-based output() Tests
    // =========================================================================

    #[test]
    fn test_extract_signal_output_simple() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly clicked = output();
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let outputs = extract_output_metadata(&allocator, class.as_ref().unwrap());
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].0.as_str(), "clicked");
        assert_eq!(outputs[0].1.as_str(), "clicked");
    }

    #[test]
    fn test_extract_signal_output_with_type() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly openChange = output<boolean>();
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let outputs = extract_output_metadata(&allocator, class.as_ref().unwrap());
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].0.as_str(), "openChange");
        assert_eq!(outputs[0].1.as_str(), "openChange");
    }

    #[test]
    fn test_extract_signal_output_with_alias() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly valueChange = output<string>({ alias: 'changed' });
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let outputs = extract_output_metadata(&allocator, class.as_ref().unwrap());
        assert_eq!(outputs.len(), 1);
        assert_eq!(outputs[0].0.as_str(), "valueChange");
        assert_eq!(outputs[0].1.as_str(), "changed");
    }

    #[test]
    fn test_extract_multiple_signal_outputs() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly clicked = output();
                readonly openChange = output<boolean>();
                readonly valueChange = output<string>({ alias: 'changed' });
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let outputs = extract_output_metadata(&allocator, class.as_ref().unwrap());
        assert_eq!(outputs.len(), 3);

        assert_eq!(outputs[0].0.as_str(), "clicked");
        assert_eq!(outputs[0].1.as_str(), "clicked");

        assert_eq!(outputs[1].0.as_str(), "openChange");
        assert_eq!(outputs[1].1.as_str(), "openChange");

        assert_eq!(outputs[2].0.as_str(), "valueChange");
        assert_eq!(outputs[2].1.as_str(), "changed");
    }

    #[test]
    fn test_mixed_decorator_and_signal_outputs() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @Output() decoratorOutput = new EventEmitter<string>();
                readonly signalOutput = output<boolean>();
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let outputs = extract_output_metadata(&allocator, class.as_ref().unwrap());
        assert_eq!(outputs.len(), 2);

        assert_eq!(outputs[0].0.as_str(), "decoratorOutput");
        assert_eq!(outputs[0].1.as_str(), "decoratorOutput");

        assert_eq!(outputs[1].0.as_str(), "signalOutput");
        assert_eq!(outputs[1].1.as_str(), "signalOutput");
    }

    // =========================================================================
    // Combined Tests
    // =========================================================================

    #[test]
    fn test_class_with_both_inputs_and_outputs() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @Input() inputValue: string;
                @Output() outputEvent = new EventEmitter<string>();
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        let outputs = extract_output_metadata(&allocator, class.as_ref().unwrap());

        assert_eq!(inputs.len(), 1);
        assert_eq!(outputs.len(), 1);
    }

    #[test]
    fn test_class_with_no_decorators() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                normalProperty: string;
                anotherProperty: number;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        let outputs = extract_output_metadata(&allocator, class.as_ref().unwrap());

        assert_eq!(inputs.len(), 0);
        assert_eq!(outputs.len(), 0);
    }

    // =========================================================================
    // @ViewChild Tests
    // =========================================================================

    #[test]
    fn test_extract_view_child_with_type() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @ViewChild(ChildComponent) child: ChildComponent;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let queries = extract_view_queries(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].property_name.as_str(), "child");
        assert!(queries[0].first);
        assert!(queries[0].descendants);
        assert!(!queries[0].is_static);
        assert!(queries[0].read.is_none());
        assert!(matches!(queries[0].predicate, QueryPredicate::Type(_)));
    }

    #[test]
    fn test_extract_view_child_with_string() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @ViewChild('myRef') child: ElementRef;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let queries = extract_view_queries(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].property_name.as_str(), "child");
        assert!(queries[0].first);
        if let QueryPredicate::Selectors(selectors) = &queries[0].predicate {
            assert_eq!(selectors.len(), 1);
            assert_eq!(selectors[0].as_str(), "myRef");
        } else {
            panic!("Expected Selectors predicate");
        }
    }

    #[test]
    fn test_extract_view_child_with_options() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @ViewChild(ChildComponent, { static: true, read: ElementRef }) child: ElementRef;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let queries = extract_view_queries(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].property_name.as_str(), "child");
        assert!(queries[0].first);
        assert!(queries[0].is_static);
        assert!(queries[0].read.is_some());
    }

    #[test]
    fn test_extract_view_children() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @ViewChildren(ItemComponent) items: QueryList<ItemComponent>;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let queries = extract_view_queries(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].property_name.as_str(), "items");
        assert!(!queries[0].first); // ViewChildren returns multiple
        assert!(matches!(queries[0].predicate, QueryPredicate::Type(_)));
    }

    // =========================================================================
    // @ContentChild Tests
    // =========================================================================

    #[test]
    fn test_extract_content_child_with_type() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @ContentChild(PanelComponent) panel: PanelComponent;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let queries = extract_content_queries(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].property_name.as_str(), "panel");
        assert!(queries[0].first);
        assert!(queries[0].descendants);
        assert!(matches!(queries[0].predicate, QueryPredicate::Type(_)));
    }

    #[test]
    fn test_extract_content_child_with_string() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @ContentChild('header') header: ElementRef;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let queries = extract_content_queries(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].property_name.as_str(), "header");
        assert!(queries[0].first);
        if let QueryPredicate::Selectors(selectors) = &queries[0].predicate {
            assert_eq!(selectors.len(), 1);
            assert_eq!(selectors[0].as_str(), "header");
        } else {
            panic!("Expected Selectors predicate");
        }
    }

    #[test]
    fn test_extract_content_child_with_descendants_false() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @ContentChild(ItemComponent, { descendants: false }) item: ItemComponent;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let queries = extract_content_queries(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].property_name.as_str(), "item");
        assert!(!queries[0].descendants);
    }

    #[test]
    fn test_extract_content_children() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @ContentChildren(TabComponent) tabs: QueryList<TabComponent>;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let queries = extract_content_queries(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].property_name.as_str(), "tabs");
        assert!(!queries[0].first); // ContentChildren returns multiple
    }

    #[test]
    fn test_extract_multiple_queries() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @ViewChild('header') header: ElementRef;
                @ViewChildren(ItemComponent) items: QueryList<ItemComponent>;
                @ContentChild(PanelComponent) panel: PanelComponent;
                @ContentChildren(TabComponent) tabs: QueryList<TabComponent>;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let view_queries = extract_view_queries(&allocator, class.as_ref().unwrap(), Some(code));
        let content_queries =
            extract_content_queries(&allocator, class.as_ref().unwrap(), Some(code));

        assert_eq!(view_queries.len(), 2);
        assert_eq!(content_queries.len(), 2);
    }

    // =========================================================================
    // @HostBinding Tests
    // =========================================================================

    #[test]
    fn test_extract_host_binding_with_name() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @HostBinding('class.active') isActive: boolean;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let bindings = extract_host_bindings(&allocator, class.as_ref().unwrap());
        assert_eq!(bindings.len(), 1);
        assert_eq!(bindings[0].0.as_str(), "class.active"); // host property
        assert_eq!(bindings[0].1.as_str(), "isActive"); // class property
    }

    #[test]
    fn test_extract_host_binding_without_name() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @HostBinding() title: string;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let bindings = extract_host_bindings(&allocator, class.as_ref().unwrap());
        assert_eq!(bindings.len(), 1);
        assert_eq!(bindings[0].0.as_str(), "title"); // Uses property name
        assert_eq!(bindings[0].1.as_str(), "title");
    }

    #[test]
    fn test_extract_host_binding_attr() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @HostBinding('attr.aria-label') ariaLabel: string;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let bindings = extract_host_bindings(&allocator, class.as_ref().unwrap());
        assert_eq!(bindings.len(), 1);
        assert_eq!(bindings[0].0.as_str(), "attr.aria-label");
        assert_eq!(bindings[0].1.as_str(), "ariaLabel");
    }

    #[test]
    fn test_extract_host_binding_style() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @HostBinding('style.width.px') width: number;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let bindings = extract_host_bindings(&allocator, class.as_ref().unwrap());
        assert_eq!(bindings.len(), 1);
        assert_eq!(bindings[0].0.as_str(), "style.width.px");
        assert_eq!(bindings[0].1.as_str(), "width");
    }

    #[test]
    fn test_extract_multiple_host_bindings() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @HostBinding('class.active') isActive: boolean;
                @HostBinding('class.disabled') isDisabled: boolean;
                @HostBinding('attr.role') role: string = 'button';
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let bindings = extract_host_bindings(&allocator, class.as_ref().unwrap());
        assert_eq!(bindings.len(), 3);
    }

    // =========================================================================
    // @HostListener Tests
    // =========================================================================

    #[test]
    fn test_extract_host_listener_simple() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @HostListener('click')
                onClick() {}
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let listeners = extract_host_listeners(&allocator, class.as_ref().unwrap());
        assert_eq!(listeners.len(), 1);
        assert_eq!(listeners[0].0.as_str(), "click"); // event name
        assert_eq!(listeners[0].1.as_str(), "onClick"); // method name
        assert_eq!(listeners[0].2.len(), 0); // no args
    }

    #[test]
    fn test_extract_host_listener_with_event_arg() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @HostListener('click', ['$event'])
                onClick(event: MouseEvent) {}
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let listeners = extract_host_listeners(&allocator, class.as_ref().unwrap());
        assert_eq!(listeners.len(), 1);
        assert_eq!(listeners[0].0.as_str(), "click");
        assert_eq!(listeners[0].1.as_str(), "onClick");
        assert_eq!(listeners[0].2.len(), 1);
        assert_eq!(listeners[0].2[0].as_str(), "$event");
    }

    #[test]
    fn test_extract_host_listener_with_multiple_args() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @HostListener('click', ['$event', '$event.target'])
                onClick(event: MouseEvent, target: Element) {}
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let listeners = extract_host_listeners(&allocator, class.as_ref().unwrap());
        assert_eq!(listeners.len(), 1);
        assert_eq!(listeners[0].2.len(), 2);
        assert_eq!(listeners[0].2[0].as_str(), "$event");
        assert_eq!(listeners[0].2[1].as_str(), "$event.target");
    }

    #[test]
    fn test_extract_host_listener_window_event() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @HostListener('window:resize', ['$event'])
                onResize(event: Event) {}
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let listeners = extract_host_listeners(&allocator, class.as_ref().unwrap());
        assert_eq!(listeners.len(), 1);
        assert_eq!(listeners[0].0.as_str(), "window:resize");
        assert_eq!(listeners[0].1.as_str(), "onResize");
    }

    #[test]
    fn test_extract_host_listener_document_event() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @HostListener('document:keydown.escape')
                onEscape() {}
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let listeners = extract_host_listeners(&allocator, class.as_ref().unwrap());
        assert_eq!(listeners.len(), 1);
        assert_eq!(listeners[0].0.as_str(), "document:keydown.escape");
        assert_eq!(listeners[0].1.as_str(), "onEscape");
    }

    #[test]
    fn test_extract_multiple_host_listeners() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @HostListener('click')
                onClick() {}

                @HostListener('mouseenter')
                onMouseEnter() {}

                @HostListener('mouseleave')
                onMouseLeave() {}
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let listeners = extract_host_listeners(&allocator, class.as_ref().unwrap());
        assert_eq!(listeners.len(), 3);
    }

    #[test]
    fn test_extract_host_listener_on_property_definition() {
        // Test @HostListener on arrow function property (not method)
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @HostListener('window:beforeunload', ['$event'])
                private handleBeforeUnload = (event: BeforeUnloadEvent) => {
                    return 'Are you sure?';
                };
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let listeners = extract_host_listeners(&allocator, class.as_ref().unwrap());
        assert_eq!(listeners.len(), 1);
        assert_eq!(listeners[0].0.as_str(), "window:beforeunload");
        assert_eq!(listeners[0].1.as_str(), "handleBeforeUnload");
        assert_eq!(listeners[0].2.len(), 1);
        assert_eq!(listeners[0].2[0].as_str(), "$event");
    }

    // =========================================================================
    // Combined Decorator Tests
    // =========================================================================

    #[test]
    fn test_class_with_all_decorator_types() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @Input() inputValue: string;
                @Output() outputEvent = new EventEmitter<string>();
                @ViewChild(ChildComponent) child: ChildComponent;
                @ContentChild('panel') panel: ElementRef;
                @HostBinding('class.active') isActive: boolean;

                @HostListener('click')
                onClick() {}
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        let outputs = extract_output_metadata(&allocator, class.as_ref().unwrap());
        let view_queries = extract_view_queries(&allocator, class.as_ref().unwrap(), Some(code));
        let content_queries =
            extract_content_queries(&allocator, class.as_ref().unwrap(), Some(code));
        let host_bindings = extract_host_bindings(&allocator, class.as_ref().unwrap());
        let host_listeners = extract_host_listeners(&allocator, class.as_ref().unwrap());

        assert_eq!(inputs.len(), 1);
        assert_eq!(outputs.len(), 1);
        assert_eq!(view_queries.len(), 1);
        assert_eq!(content_queries.len(), 1);
        assert_eq!(host_bindings.len(), 1);
        assert_eq!(host_listeners.len(), 1);
    }

    // =========================================================================
    // Signal-based Query Tests (viewChild, viewChildren, contentChild, contentChildren)
    // =========================================================================

    #[test]
    fn test_signal_view_child_with_type() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly content = viewChild(TemplateRef);
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let queries = extract_view_queries(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].property_name.as_str(), "content");
        assert!(queries[0].first); // viewChild returns single
        assert!(queries[0].is_signal); // Signal-based query
        assert!(queries[0].descendants); // Default is true for viewChild
        assert!(!queries[0].is_static); // Signal queries are never static
        assert!(matches!(queries[0].predicate, QueryPredicate::Type(_)));
    }

    #[test]
    fn test_signal_view_child_with_string() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly myRef = viewChild('myRef');
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let queries = extract_view_queries(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].property_name.as_str(), "myRef");
        assert!(queries[0].first);
        assert!(queries[0].is_signal);
        if let QueryPredicate::Selectors(selectors) = &queries[0].predicate {
            assert_eq!(selectors.len(), 1);
            assert_eq!(selectors[0].as_str(), "myRef");
        } else {
            panic!("Expected Selectors predicate");
        }
    }

    #[test]
    fn test_signal_view_child_with_options() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly child = viewChild(ChildComponent, { read: ElementRef });
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let queries = extract_view_queries(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].property_name.as_str(), "child");
        assert!(queries[0].first);
        assert!(queries[0].is_signal);
        assert!(queries[0].read.is_some()); // read option parsed
    }

    #[test]
    fn test_signal_view_children() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly items = viewChildren(ItemComponent);
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let queries = extract_view_queries(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].property_name.as_str(), "items");
        assert!(!queries[0].first); // viewChildren returns multiple
        assert!(queries[0].is_signal);
        assert!(matches!(queries[0].predicate, QueryPredicate::Type(_)));
    }

    #[test]
    fn test_signal_content_child() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly panel = contentChild(PanelComponent);
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let queries = extract_content_queries(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].property_name.as_str(), "panel");
        assert!(queries[0].first); // contentChild returns single
        assert!(queries[0].is_signal);
        assert!(queries[0].descendants); // Default is true for contentChild
    }

    #[test]
    fn test_signal_content_child_with_string() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly header = contentChild('header');
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let queries = extract_content_queries(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].property_name.as_str(), "header");
        assert!(queries[0].first);
        assert!(queries[0].is_signal);
        if let QueryPredicate::Selectors(selectors) = &queries[0].predicate {
            assert_eq!(selectors.len(), 1);
            assert_eq!(selectors[0].as_str(), "header");
        } else {
            panic!("Expected Selectors predicate");
        }
    }

    #[test]
    fn test_signal_content_children() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly tabs = contentChildren(TabComponent);
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let queries = extract_content_queries(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].property_name.as_str(), "tabs");
        assert!(!queries[0].first); // contentChildren returns multiple
        assert!(queries[0].is_signal);
        // contentChildren defaults to false for descendants
        assert!(!queries[0].descendants);
    }

    #[test]
    fn test_signal_content_children_with_descendants_option() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly tabs = contentChildren(TabComponent, { descendants: true });
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let queries = extract_content_queries(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(queries.len(), 1);
        assert!(queries[0].descendants); // Explicitly set to true
    }

    #[test]
    fn test_signal_view_child_required() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly portal = viewChild.required(CdkPortal);
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let queries = extract_view_queries(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].property_name.as_str(), "portal");
        assert!(queries[0].first); // viewChild returns single
        assert!(queries[0].is_signal);
        assert!(matches!(queries[0].predicate, QueryPredicate::Type(_)));
    }

    #[test]
    fn test_signal_view_child_required_with_string() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly myRef = viewChild.required('myRef');
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let queries = extract_view_queries(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].property_name.as_str(), "myRef");
        assert!(queries[0].first);
        assert!(queries[0].is_signal);
        if let QueryPredicate::Selectors(selectors) = &queries[0].predicate {
            assert_eq!(selectors.len(), 1);
            assert_eq!(selectors[0].as_str(), "myRef");
        } else {
            panic!("Expected Selectors predicate");
        }
    }

    #[test]
    fn test_signal_content_child_required() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly content = contentChild.required(ContentComponent);
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let queries = extract_content_queries(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(queries.len(), 1);
        assert_eq!(queries[0].property_name.as_str(), "content");
        assert!(queries[0].first); // contentChild returns single
        assert!(queries[0].is_signal);
        assert!(queries[0].descendants); // Default is true for contentChild
    }

    #[test]
    fn test_multiple_signal_view_child_required() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly portal = viewChild.required(CdkPortal);
                readonly tabItem = viewChild.required(TabListItemDirective);
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let queries = extract_view_queries(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(queries.len(), 2);
        assert_eq!(queries[0].property_name.as_str(), "portal");
        assert!(queries[0].is_signal);
        assert_eq!(queries[1].property_name.as_str(), "tabItem");
        assert!(queries[1].is_signal);
    }

    #[test]
    fn test_mixed_decorator_and_signal_queries() {
        // Angular's query ordering puts signal queries first, then decorator queries.
        // This matches the behavior in packages/compiler-cli/test/compliance/test_cases/signal_queries/GOLDEN_PARTIAL.js
        // (mixed_query_variants test case) where viewQueries = [signalViewChild, decoratorViewChild]
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @ViewChild(DecoratorComponent) decoratorChild: DecoratorComponent;
                readonly signalChild = viewChild(SignalComponent);
                @ContentChild('decoratorPanel') decoratorPanel: ElementRef;
                readonly signalPanel = contentChild('signalPanel');
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let view_queries = extract_view_queries(&allocator, class.as_ref().unwrap(), Some(code));
        let content_queries =
            extract_content_queries(&allocator, class.as_ref().unwrap(), Some(code));

        assert_eq!(view_queries.len(), 2);
        // Signal queries come first (Angular's ordering)
        assert_eq!(view_queries[0].property_name.as_str(), "signalChild");
        assert!(view_queries[0].is_signal);
        // Then decorator queries
        assert_eq!(view_queries[1].property_name.as_str(), "decoratorChild");
        assert!(!view_queries[1].is_signal);

        assert_eq!(content_queries.len(), 2);
        // Signal queries come first (Angular's ordering)
        assert_eq!(content_queries[0].property_name.as_str(), "signalPanel");
        assert!(content_queries[0].is_signal);
        // Then decorator queries
        assert_eq!(content_queries[1].property_name.as_str(), "decoratorPanel");
        assert!(!content_queries[1].is_signal);
    }

    // =========================================================================
    // Angular Compliance Test Cases - Signal Inputs
    // Ported from: angular/packages/compiler-cli/test/compliance/test_cases/signal_inputs/
    // =========================================================================

    /// Test case: input_directive_definition
    /// From: signal_inputs/GOLDEN_PARTIAL.js
    ///
    /// Verifies that signal-based inputs (input(), input.required()) are correctly detected
    /// with proper isSignal and required flags.
    #[test]
    fn test_compliance_input_directive_definition() {
        let allocator = Allocator::default();
        // Source from: signal_inputs/input_directive_definition.ts
        let code = r#"
            class TestDir {
                counter = input(0);
                name = input.required<string>();
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 2);

        // counter: input(0) - optional signal input with default value
        assert_eq!(inputs[0].class_property_name.as_str(), "counter");
        assert_eq!(inputs[0].binding_property_name.as_str(), "counter");
        assert!(inputs[0].is_signal);
        assert!(!inputs[0].required);
        assert!(inputs[0].transform_function.is_none());

        // name: input.required<string>() - required signal input
        assert_eq!(inputs[1].class_property_name.as_str(), "name");
        assert_eq!(inputs[1].binding_property_name.as_str(), "name");
        assert!(inputs[1].is_signal);
        assert!(inputs[1].required);
        assert!(inputs[1].transform_function.is_none());
    }

    /// Test case: mixed_input_types
    /// From: signal_inputs/GOLDEN_PARTIAL.js
    ///
    /// Verifies that a mix of decorator @Input and signal input() are correctly handled,
    /// including aliases and transforms.
    #[test]
    fn test_compliance_mixed_input_types() {
        let allocator = Allocator::default();
        // Source from: signal_inputs/mixed_input_types.ts
        let code = r#"
            class TestDir {
                counter = input(0);
                signalWithTransform = input(false, { transform: convertToBoolean });
                signalWithTransformAndAlias = input(false, { alias: 'publicNameSignal', transform: convertToBoolean });

                @Input() decoratorInput = true;
                @Input('publicNameDecorator') decoratorInputWithAlias = true;
                @Input({ alias: 'publicNameDecorator2', transform: convertToBoolean })
                decoratorInputWithTransformAndAlias = true;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 6);

        // Signal inputs first (in declaration order)
        // counter: input(0) - optional signal
        assert_eq!(inputs[0].class_property_name.as_str(), "counter");
        assert_eq!(inputs[0].binding_property_name.as_str(), "counter");
        assert!(inputs[0].is_signal);
        assert!(!inputs[0].required);
        assert!(inputs[0].transform_function.is_none());

        // signalWithTransform: input(false, { transform: convertToBoolean })
        assert_eq!(inputs[1].class_property_name.as_str(), "signalWithTransform");
        assert_eq!(inputs[1].binding_property_name.as_str(), "signalWithTransform");
        assert!(inputs[1].is_signal);
        assert!(!inputs[1].required);
        // Note: signal input transforms are NOT captured in compiled output (per Angular spec)
        // See: transform_not_captured test case

        // signalWithTransformAndAlias: input(false, { alias: 'publicNameSignal', ... })
        assert_eq!(inputs[2].class_property_name.as_str(), "signalWithTransformAndAlias");
        assert_eq!(inputs[2].binding_property_name.as_str(), "publicNameSignal");
        assert!(inputs[2].is_signal);
        assert!(!inputs[2].required);

        // Decorator inputs (in declaration order)
        // @Input() decoratorInput
        assert_eq!(inputs[3].class_property_name.as_str(), "decoratorInput");
        assert_eq!(inputs[3].binding_property_name.as_str(), "decoratorInput");
        assert!(!inputs[3].is_signal);
        assert!(!inputs[3].required);
        assert!(inputs[3].transform_function.is_none());

        // @Input('publicNameDecorator') decoratorInputWithAlias
        assert_eq!(inputs[4].class_property_name.as_str(), "decoratorInputWithAlias");
        assert_eq!(inputs[4].binding_property_name.as_str(), "publicNameDecorator");
        assert!(!inputs[4].is_signal);
        assert!(!inputs[4].required);

        // @Input({ alias: 'publicNameDecorator2', transform: convertToBoolean })
        assert_eq!(inputs[5].class_property_name.as_str(), "decoratorInputWithTransformAndAlias");
        assert_eq!(inputs[5].binding_property_name.as_str(), "publicNameDecorator2");
        assert!(!inputs[5].is_signal);
        // Decorator inputs DO capture transform functions
        assert!(inputs[5].transform_function.is_some());
    }

    /// Test case: transform_not_captured
    /// From: signal_inputs/GOLDEN_PARTIAL.js
    ///
    /// Verifies that signal input transform functions are NOT captured in the compiled output.
    /// This is the key difference from decorator @Input transforms.
    #[test]
    fn test_compliance_signal_input_transform_not_captured() {
        let allocator = Allocator::default();
        // Source from: signal_inputs/transform_not_captured.ts
        let code = r#"
            class TestDir {
                name = input.required({ transform: convertToBoolean });
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 1);

        // Signal input transforms are NOT captured (transformFunction: null in Angular's output)
        assert_eq!(inputs[0].class_property_name.as_str(), "name");
        assert!(inputs[0].is_signal);
        assert!(inputs[0].required);
        // Key assertion: transform is NOT captured for signal inputs
        assert!(inputs[0].transform_function.is_none());
    }

    /// Test case: complex_transform_functions
    /// From: signal_inputs/GOLDEN_PARTIAL.js
    ///
    /// Verifies that complex transform functions (arrow functions, generics) work with signal inputs.
    /// These patterns were NOT supported with @Input decorators.
    #[test]
    fn test_compliance_complex_transform_functions() {
        let allocator = Allocator::default();
        // Source from: signal_inputs/complex_transform_functions.ts
        let code = r#"
            class TestDir {
                name = input.required<boolean, string|boolean>({
                    transform: (v) => v === true || v !== '',
                });
                name2 = input.required<boolean, string|boolean>({ transform: toBoolean });

                genericTransform = input.required({ transform: complexTransform(1) });
                genericTransform2 = input.required({ transform: complexTransform(null) });
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        assert_eq!(inputs.len(), 4);

        // All should be required signal inputs with NO transform captured
        for (i, name) in
            ["name", "name2", "genericTransform", "genericTransform2"].iter().enumerate()
        {
            assert_eq!(inputs[i].class_property_name.as_str(), *name);
            assert!(inputs[i].is_signal, "Input {} should be signal", name);
            assert!(inputs[i].required, "Input {} should be required", name);
            // Transform is NOT captured for signal inputs
            assert!(
                inputs[i].transform_function.is_none(),
                "Input {} should NOT have transform captured",
                name
            );
        }
    }

    // =========================================================================
    // Angular Compliance Test Cases - Signal Queries
    // Ported from: angular/packages/compiler-cli/test/compliance/test_cases/signal_queries/
    // =========================================================================

    /// Test case: query_in_directive
    /// From: signal_queries/GOLDEN_PARTIAL.js
    ///
    /// Verifies signal-based queries (viewChild, viewChildren, contentChild, contentChildren)
    /// with various predicates (string selectors, types, forwardRef).
    #[test]
    fn test_compliance_query_in_directive() {
        let allocator = Allocator::default();
        // Source from: signal_queries/query_in_directive.ts (simplified)
        let code = r#"
            class TestDir {
                query1 = viewChild('locatorA');
                query2 = viewChildren('locatorB');
                query3 = contentChild('locatorC');
                query4 = contentChildren('locatorD');
                query5 = viewChild(SomeToken);
                query6 = viewChildren(SomeToken);
                query7 = viewChild('locatorE', { read: SomeToken });
                query8 = contentChildren('locatorF, locatorG', { descendants: true });
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let view_queries = extract_view_queries(&allocator, class.as_ref().unwrap(), Some(code));
        let content_queries =
            extract_content_queries(&allocator, class.as_ref().unwrap(), Some(code));

        // View queries: query1, query2, query5, query6, query7
        assert_eq!(view_queries.len(), 5);

        // query1: viewChild('locatorA') - single, signal, string selector
        assert_eq!(view_queries[0].property_name.as_str(), "query1");
        assert!(view_queries[0].first);
        assert!(view_queries[0].is_signal);
        assert!(view_queries[0].descendants);
        if let QueryPredicate::Selectors(selectors) = &view_queries[0].predicate {
            assert_eq!(selectors[0].as_str(), "locatorA");
        } else {
            panic!("Expected Selectors predicate for query1");
        }

        // query2: viewChildren('locatorB') - multiple, signal
        assert_eq!(view_queries[1].property_name.as_str(), "query2");
        assert!(!view_queries[1].first); // viewChildren = not first
        assert!(view_queries[1].is_signal);

        // query5: viewChild(SomeToken) - single, signal, type predicate
        assert_eq!(view_queries[2].property_name.as_str(), "query5");
        assert!(view_queries[2].first);
        assert!(view_queries[2].is_signal);
        assert!(matches!(view_queries[2].predicate, QueryPredicate::Type(_)));

        // query6: viewChildren(SomeToken) - multiple, signal, type predicate
        assert_eq!(view_queries[3].property_name.as_str(), "query6");
        assert!(!view_queries[3].first);
        assert!(view_queries[3].is_signal);

        // query7: viewChild('locatorE', { read: SomeToken }) - with read option
        assert_eq!(view_queries[4].property_name.as_str(), "query7");
        assert!(view_queries[4].first);
        assert!(view_queries[4].is_signal);
        assert!(view_queries[4].read.is_some());

        // Content queries: query3, query4, query8
        assert_eq!(content_queries.len(), 3);

        // query3: contentChild('locatorC') - single, signal
        assert_eq!(content_queries[0].property_name.as_str(), "query3");
        assert!(content_queries[0].first);
        assert!(content_queries[0].is_signal);
        assert!(content_queries[0].descendants); // contentChild defaults to true

        // query4: contentChildren('locatorD') - multiple, signal
        assert_eq!(content_queries[1].property_name.as_str(), "query4");
        assert!(!content_queries[1].first);
        assert!(content_queries[1].is_signal);
        // contentChildren defaults to descendants: false
        assert!(!content_queries[1].descendants);

        // query8: contentChildren('locatorF, locatorG', { descendants: true })
        assert_eq!(content_queries[2].property_name.as_str(), "query8");
        assert!(!content_queries[2].first);
        assert!(content_queries[2].is_signal);
        assert!(content_queries[2].descendants); // explicitly set to true
    }

    /// Test case: mixed_query_variants
    /// From: signal_queries/GOLDEN_PARTIAL.js (lines 81-103)
    ///
    /// Verifies that signal queries come FIRST, then decorator queries.
    /// This is the key ordering behavior.
    #[test]
    fn test_compliance_mixed_query_variants() {
        let allocator = Allocator::default();
        // Source from: signal_queries/mixed_query_variants.ts
        let code = r#"
            class TestDir {
                @ViewChild('locator1') decoratorViewChild;
                signalViewChild = viewChild('locator1');
                @ContentChild('locator2') decoratorContentChild;
                signalContentChild = contentChild('locator2');
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let view_queries = extract_view_queries(&allocator, class.as_ref().unwrap(), Some(code));
        let content_queries =
            extract_content_queries(&allocator, class.as_ref().unwrap(), Some(code));

        // Angular ordering: signal queries FIRST, then decorator queries
        // viewQueries: [signalViewChild, decoratorViewChild]
        assert_eq!(view_queries.len(), 2);
        assert_eq!(view_queries[0].property_name.as_str(), "signalViewChild");
        assert!(view_queries[0].is_signal);
        assert_eq!(view_queries[1].property_name.as_str(), "decoratorViewChild");
        assert!(!view_queries[1].is_signal);

        // queries (content): [signalContentChild, decoratorContentChild]
        assert_eq!(content_queries.len(), 2);
        assert_eq!(content_queries[0].property_name.as_str(), "signalContentChild");
        assert!(content_queries[0].is_signal);
        assert_eq!(content_queries[1].property_name.as_str(), "decoratorContentChild");
        assert!(!content_queries[1].is_signal);
    }

    // =========================================================================
    // Angular Compliance Test Cases - Output Function
    // Ported from: angular/packages/compiler-cli/test/compliance/test_cases/output_function/
    // =========================================================================

    /// Test case: output_in_directive
    /// From: output_function/GOLDEN_PARTIAL.js
    ///
    /// Verifies signal-based outputs with output() function and aliases.
    #[test]
    fn test_compliance_output_in_directive() {
        let allocator = Allocator::default();
        // Source from: output_function/output_in_directive.ts
        let code = r#"
            class TestDir {
                a = output();
                b = output({});
                c = output({ alias: 'cPublic' });
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let outputs = extract_output_metadata(&allocator, class.as_ref().unwrap());
        assert_eq!(outputs.len(), 3);

        // a: output() - no alias
        assert_eq!(outputs[0].0.as_str(), "a");
        assert_eq!(outputs[0].1.as_str(), "a");

        // b: output({}) - empty options
        assert_eq!(outputs[1].0.as_str(), "b");
        assert_eq!(outputs[1].1.as_str(), "b");

        // c: output({ alias: 'cPublic' }) - with alias
        assert_eq!(outputs[2].0.as_str(), "c");
        assert_eq!(outputs[2].1.as_str(), "cPublic");
    }

    /// Test case: mixed_variants
    /// From: output_function/GOLDEN_PARTIAL.js
    ///
    /// Verifies mix of signal output() and decorator @Output.
    #[test]
    fn test_compliance_mixed_output_variants() {
        let allocator = Allocator::default();
        // Source from: output_function/mixed_variants.ts
        let code = r#"
            class TestDir {
                click1 = output();
                click2 = output();
                _bla = output({ alias: 'decoratorPublicName' });

                @Output() clickDecorator1 = new EventEmitter();
                @Output() clickDecorator2 = new EventEmitter();
                @Output('decoratorPublicName') _blaDecorator = new EventEmitter();
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let outputs = extract_output_metadata(&allocator, class.as_ref().unwrap());
        assert_eq!(outputs.len(), 6);

        // Signal outputs first (in declaration order)
        assert_eq!(outputs[0].0.as_str(), "click1");
        assert_eq!(outputs[0].1.as_str(), "click1");

        assert_eq!(outputs[1].0.as_str(), "click2");
        assert_eq!(outputs[1].1.as_str(), "click2");

        // Signal output with alias
        assert_eq!(outputs[2].0.as_str(), "_bla");
        assert_eq!(outputs[2].1.as_str(), "decoratorPublicName");

        // Decorator outputs
        assert_eq!(outputs[3].0.as_str(), "clickDecorator1");
        assert_eq!(outputs[3].1.as_str(), "clickDecorator1");

        assert_eq!(outputs[4].0.as_str(), "clickDecorator2");
        assert_eq!(outputs[4].1.as_str(), "clickDecorator2");

        // Decorator output with alias
        assert_eq!(outputs[5].0.as_str(), "_blaDecorator");
        assert_eq!(outputs[5].1.as_str(), "decoratorPublicName");
    }

    // =========================================================================
    // Angular Compliance Test Cases - Model Inputs
    // Ported from: angular/packages/compiler-cli/test/compliance/test_cases/model_inputs/
    // =========================================================================

    /// Test case: model_directive_definition
    /// From: model_inputs/GOLDEN_PARTIAL.js
    ///
    /// Verifies model() creates both input AND output bindings.
    #[test]
    fn test_compliance_model_directive_definition() {
        let allocator = Allocator::default();
        // Source from: model_inputs/model_directive_definition.ts
        let code = r#"
            class TestDir {
                counter = model(0);
                name = model.required<string>();
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        let outputs = extract_output_metadata(&allocator, class.as_ref().unwrap());

        // Model creates inputs
        assert_eq!(inputs.len(), 2);

        // counter: model(0) - optional signal input
        assert_eq!(inputs[0].class_property_name.as_str(), "counter");
        assert_eq!(inputs[0].binding_property_name.as_str(), "counter");
        assert!(inputs[0].is_signal);
        assert!(!inputs[0].required);

        // name: model.required<string>() - required signal input
        assert_eq!(inputs[1].class_property_name.as_str(), "name");
        assert_eq!(inputs[1].binding_property_name.as_str(), "name");
        assert!(inputs[1].is_signal);
        assert!(inputs[1].required);

        // Model creates outputs with "Change" suffix
        assert_eq!(outputs.len(), 2);

        // counter -> counterChange
        assert_eq!(outputs[0].0.as_str(), "counter");
        assert_eq!(outputs[0].1.as_str(), "counterChange");

        // name -> nameChange
        assert_eq!(outputs[1].0.as_str(), "name");
        assert_eq!(outputs[1].1.as_str(), "nameChange");
    }

    /// Test case: mixed_model_types
    /// From: model_inputs/GOLDEN_PARTIAL.js
    ///
    /// Verifies mix of model() signals with decorator @Input/@Output.
    #[test]
    fn test_compliance_mixed_model_types() {
        let allocator = Allocator::default();
        // Source from: model_inputs/mixed_model_types.ts
        let code = r#"
            class TestDir {
                counter = model(0);
                modelWithAlias = model(false, { alias: 'alias' });

                @Input() decoratorInput = true;
                @Input('publicNameDecorator') decoratorInputWithAlias = true;
                @Output() decoratorOutput = new EventEmitter();
                @Output('aliasDecoratorOutputWithAlias') decoratorOutputWithAlias = new EventEmitter();
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let inputs = extract_input_metadata(&allocator, class.as_ref().unwrap(), Some(code));
        let outputs = extract_output_metadata(&allocator, class.as_ref().unwrap());

        // Inputs: 2 from model + 2 from @Input = 4
        assert_eq!(inputs.len(), 4);

        // Model inputs (signal-based)
        assert_eq!(inputs[0].class_property_name.as_str(), "counter");
        assert_eq!(inputs[0].binding_property_name.as_str(), "counter");
        assert!(inputs[0].is_signal);

        // Model with alias
        assert_eq!(inputs[1].class_property_name.as_str(), "modelWithAlias");
        assert_eq!(inputs[1].binding_property_name.as_str(), "alias");
        assert!(inputs[1].is_signal);

        // Decorator inputs
        assert_eq!(inputs[2].class_property_name.as_str(), "decoratorInput");
        assert_eq!(inputs[2].binding_property_name.as_str(), "decoratorInput");
        assert!(!inputs[2].is_signal);

        assert_eq!(inputs[3].class_property_name.as_str(), "decoratorInputWithAlias");
        assert_eq!(inputs[3].binding_property_name.as_str(), "publicNameDecorator");
        assert!(!inputs[3].is_signal);

        // Outputs: 2 from model + 2 from @Output = 4
        assert_eq!(outputs.len(), 4);

        // Model outputs (with Change suffix)
        assert_eq!(outputs[0].0.as_str(), "counter");
        assert_eq!(outputs[0].1.as_str(), "counterChange");

        // Model with alias -> aliasChange
        assert_eq!(outputs[1].0.as_str(), "modelWithAlias");
        assert_eq!(outputs[1].1.as_str(), "aliasChange");

        // Decorator outputs
        assert_eq!(outputs[2].0.as_str(), "decoratorOutput");
        assert_eq!(outputs[2].1.as_str(), "decoratorOutput");

        assert_eq!(outputs[3].0.as_str(), "decoratorOutputWithAlias");
        assert_eq!(outputs[3].1.as_str(), "aliasDecoratorOutputWithAlias");
    }

    /// Test: viewChild.required() - required signal query
    /// From: Angular's signal query API
    #[test]
    fn test_compliance_required_signal_query() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                readonly content = viewChild.required(TemplateRef);
                readonly header = contentChild.required('header');
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let view_queries = extract_view_queries(&allocator, class.as_ref().unwrap(), Some(code));
        let content_queries =
            extract_content_queries(&allocator, class.as_ref().unwrap(), Some(code));

        // viewChild.required() creates a required signal query
        assert_eq!(view_queries.len(), 1);
        assert_eq!(view_queries[0].property_name.as_str(), "content");
        assert!(view_queries[0].first);
        assert!(view_queries[0].is_signal);
        assert!(matches!(view_queries[0].predicate, QueryPredicate::Type(_)));

        // contentChild.required() creates a required signal content query
        assert_eq!(content_queries.len(), 1);
        assert_eq!(content_queries[0].property_name.as_str(), "header");
        assert!(content_queries[0].first);
        assert!(content_queries[0].is_signal);
    }
}
