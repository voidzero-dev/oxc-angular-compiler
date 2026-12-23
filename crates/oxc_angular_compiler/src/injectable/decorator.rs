//! Angular `@Injectable` decorator parser.
//!
//! This module extracts metadata from `@Injectable({...})` decorators
//! on TypeScript class declarations.

use oxc_allocator::{Allocator, Box, Vec};
use oxc_ast::ast::{
    Argument, ArrayExpressionElement, Class, Decorator, Expression, ObjectExpression,
};
use oxc_span::Span;
use oxc_str::Ident;

use crate::directive::{StringConsts, metadata_field, try_unwrap_forward_ref};
use crate::factory::R3DependencyMetadata;
use crate::output::ast::{OutputExpression, ReadVarExpr, SpreadElementExpr};
use crate::output::oxc_converter::convert_oxc_expression;

/// Extracted injectable metadata from a `@Injectable` decorator.
#[derive(Debug)]
pub struct InjectableMetadata<'a> {
    /// The name of the injectable class.
    pub class_name: Ident<'a>,
    /// Span of the class declaration.
    pub class_span: Span,
    /// Where this injectable is provided.
    pub provided_in: Option<ProvidedInValue<'a>>,
    /// useClass - An alternative class to instantiate.
    pub use_class: Option<UseClassMetadata<'a>>,
    /// useFactory - A factory function to call.
    pub use_factory: Option<UseFactoryMetadata<'a>>,
    /// useValue - A literal value.
    pub use_value: Option<UseValueMetadata<'a>>,
    /// useExisting - An alias to another token.
    pub use_existing: Option<UseExistingMetadata<'a>>,
    /// Constructor dependencies for factory generation.
    /// `None` means no constructor (use inherited factory).
    /// `Some(vec)` means constructor exists with these dependencies.
    pub deps: Option<Vec<'a, R3DependencyMetadata<'a>>>,
}

/// The providedIn value for an injectable.
#[derive(Debug)]
pub enum ProvidedInValue<'a> {
    /// providedIn: 'root'
    Root,
    /// providedIn: 'platform'
    Platform,
    /// providedIn: 'any'
    Any,
    /// providedIn: null
    None,
    /// providedIn: SomeModule (module reference), or any other expression
    Module {
        /// The module expression.
        expression: OutputExpression<'a>,
        /// Whether this is wrapped in forwardRef().
        is_forward_ref: bool,
    },
}

/// Metadata for useClass provider.
#[derive(Debug)]
pub struct UseClassMetadata<'a> {
    /// The class expression.
    pub class_expr: OutputExpression<'a>,
    /// Whether this is wrapped in forwardRef().
    pub is_forward_ref: bool,
    /// Dependencies for the class constructor, `None` without a `deps` key.
    /// An empty `deps: []` still makes ngtsc build `new useClass()`.
    pub deps: Option<Vec<'a, DependencyMetadata<'a>>>,
}

/// Metadata for useFactory provider.
#[derive(Debug)]
pub struct UseFactoryMetadata<'a> {
    /// The factory function expression.
    pub factory: OutputExpression<'a>,
    /// Dependencies for the factory function, `None` without a `deps` key.
    /// An empty `deps: []` still makes ngtsc build the delegated factory.
    pub deps: Option<Vec<'a, DependencyMetadata<'a>>>,
}

/// Metadata for useValue provider.
#[derive(Debug)]
pub struct UseValueMetadata<'a> {
    /// The value expression.
    pub value: OutputExpression<'a>,
    /// Whether this is wrapped in forwardRef().
    pub is_forward_ref: bool,
}

/// Metadata for useExisting provider.
#[derive(Debug)]
pub struct UseExistingMetadata<'a> {
    /// The existing token expression.
    pub existing: OutputExpression<'a>,
    /// Whether this is wrapped in forwardRef().
    pub is_forward_ref: bool,
}

/// Dependency metadata for useClass/useFactory deps.
#[derive(Debug)]
pub struct DependencyMetadata<'a> {
    /// The dependency token.
    pub token: OutputExpression<'a>,
    /// Whether the dependency is optional (@Optional).
    pub optional: bool,
    /// Whether to inject from self (@Self).
    pub self_: bool,
    /// Whether to skip self (@SkipSelf).
    pub skip_self: bool,
    /// Whether to inject from host (@Host).
    pub host: bool,
}

impl<'a> InjectableMetadata<'a> {
    /// Convert to R3InjectableMetadata for compilation.
    pub fn to_r3_metadata(
        &self,
        allocator: &'a Allocator,
    ) -> Option<super::metadata::R3InjectableMetadata<'a>> {
        use super::metadata::R3InjectableMetadataBuilder;

        let type_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: self.class_name.clone(), source_span: None },
            &allocator,
        ));

        let mut builder =
            R3InjectableMetadataBuilder::new().name(self.class_name.clone()).r#type(type_expr);

        if let Some(provided_in) = &self.provided_in {
            builder = match provided_in {
                ProvidedInValue::Root => builder.provided_in_root(),
                ProvidedInValue::Platform => builder.provided_in_platform(),
                ProvidedInValue::Any => builder.provided_in_any(),
                // ngtsc writes the `null` it was given: only a missing `providedIn` is left out.
                ProvidedInValue::None => {
                    builder.provided_in_module(OutputExpression::Literal(Box::new_in(
                        crate::output::ast::LiteralExpr {
                            value: crate::output::ast::LiteralValue::Null,
                            source_span: None,
                        },
                        &allocator,
                    )))
                }
                ProvidedInValue::Module { expression, is_forward_ref: true } => {
                    builder.provided_in_forward_ref(expression.clone_in(allocator))
                }
                ProvidedInValue::Module { expression, is_forward_ref: false } => {
                    builder.provided_in_module(expression.clone_in(allocator))
                }
            };
        }

        if let Some(use_value) = &self.use_value {
            builder = if use_value.is_forward_ref {
                builder.use_value_forward_ref(use_value.value.clone_in(allocator))
            } else {
                builder.use_value(use_value.value.clone_in(allocator))
            };
        } else if let Some(use_existing) = &self.use_existing {
            builder = builder.use_existing(
                use_existing.existing.clone_in(allocator),
                use_existing.is_forward_ref,
            );
        } else if let Some(use_class) = &self.use_class {
            let deps = use_class.deps.as_ref().map(|deps| convert_deps_to_r3(allocator, deps));
            builder = builder.use_class(
                use_class.class_expr.clone_in(allocator),
                use_class.is_forward_ref,
                deps,
            );
        } else if let Some(use_factory) = &self.use_factory {
            let deps = use_factory.deps.as_ref().map(|deps| convert_deps_to_r3(allocator, deps));
            builder = builder.use_factory(use_factory.factory.clone_in(allocator), deps);
        }

        // Pass constructor dependencies for factory generation
        if let Some(deps) = &self.deps {
            let cloned_deps = clone_r3_deps(allocator, deps);
            builder = builder.deps(Some(cloned_deps));
        }

        builder.build()
    }
}

/// Clone R3DependencyMetadata vector
fn clone_r3_deps<'a>(
    allocator: &'a Allocator,
    deps: &[R3DependencyMetadata<'a>],
) -> Vec<'a, R3DependencyMetadata<'a>> {
    let mut result = Vec::with_capacity_in(deps.len(), &allocator);
    for dep in deps {
        result.push(R3DependencyMetadata {
            token: dep.token.as_ref().map(|t| t.clone_in(allocator)),
            attribute_name_type: dep.attribute_name_type.as_ref().map(|a| a.clone_in(allocator)),
            host: dep.host,
            optional: dep.optional,
            self_: dep.self_,
            skip_self: dep.skip_self,
            type_only_invalid: dep.type_only_invalid,
        });
    }
    result
}

fn convert_deps_to_r3<'a>(
    allocator: &'a Allocator,
    deps: &[DependencyMetadata<'a>],
) -> oxc_allocator::Vec<'a, crate::factory::R3DependencyMetadata<'a>> {
    let mut result = oxc_allocator::Vec::new_in(&allocator);
    for dep in deps {
        result.push(crate::factory::R3DependencyMetadata {
            token: Some(dep.token.clone_in(allocator)),
            attribute_name_type: None,
            host: dep.host,
            optional: dep.optional,
            self_: dep.self_,
            skip_self: dep.skip_self,
            type_only_invalid: false,
        });
    }
    result
}

/// Find the `@Injectable` decorator node on a class. With the file's
/// `consts`, only Angular's (imported from `@angular/core`, see
/// [`crate::directive::find_angular_class_decorator`]); without them, any
/// `@Injectable` identifier.
pub(crate) fn find_injectable_decorator<'a>(
    decorators: &'a [oxc_ast::ast::Decorator<'a>],
    consts: Option<&StringConsts<'_>>,
) -> Option<&'a oxc_ast::ast::Decorator<'a>> {
    if let Some(consts) = consts {
        return crate::directive::find_angular_class_decorator(decorators, "Injectable", consts);
    }
    decorators.iter().find(|d| is_injectable_decorator(d))
}

/// Find the span of the `@Injectable` decorator on a class. Without the file's
/// imports, this matches any `@Injectable` identifier; the compiler only takes
/// one imported from `@angular/core`.
pub fn find_injectable_decorator_span(class: &Class<'_>) -> Option<Span> {
    for decorator in &class.decorators {
        if is_injectable_decorator(decorator) {
            return Some(decorator.span);
        }
    }
    None
}

/// Extract injectable metadata from a class decorated with `@Injectable`.
///
/// Without the file's imports, any `@Injectable` identifier counts, and so
/// does any constructor parameter decorator named `Inject`, `Optional`, ...;
/// [`extract_injectable_metadata_in`] only counts Angular's, like the compiler.
pub fn extract_injectable_metadata<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    source_text: Option<&'a str>,
) -> Option<InjectableMetadata<'a>> {
    extract_injectable_metadata_in(allocator, class, source_text, None)
}

/// [`extract_injectable_metadata`] for a class in the file `consts` was
/// collected from: only Angular's `@Injectable` (imported from
/// `@angular/core`) counts.
pub(crate) fn extract_injectable_metadata_in<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    source_text: Option<&'a str>,
    consts: Option<&StringConsts<'_>>,
) -> Option<InjectableMetadata<'a>> {
    let class_name: Ident<'a> = class.id.as_ref()?.name.clone().into();
    let class_span = class.span;

    // Find the @Injectable decorator
    let decorator = find_injectable_decorator(&class.decorators, consts)?;

    // Get the decorator call expression
    let call_expr = match &decorator.expression {
        Expression::CallExpression(call) => call,
        _ => return None,
    };

    // If no arguments, return basic metadata with no providedIn
    if call_expr.arguments.is_empty() {
        return Some(InjectableMetadata {
            class_name,
            class_span,
            provided_in: None,
            use_class: None,
            use_factory: None,
            use_value: None,
            use_existing: None,
            deps: extract_constructor_deps(allocator, class, source_text, consts),
        });
    }

    // Get the config object from the first argument
    let config_obj = match &call_expr.arguments[0] {
        Argument::ObjectExpression(obj) => obj,
        _ => return None,
    };

    // Extract providedIn (None if not specified)
    let provided_in = metadata_field(config_obj, "providedIn")
        .and_then(|expr| parse_provided_in_value(allocator, expr, source_text, consts));

    // The `use*` provider, with the `forwardRef` unwrapped, like ngtsc's `getProviderExpression`.
    let provider = |name: &str| {
        let expr = metadata_field(config_obj, name)?;
        extract_forward_ref_or_expression(allocator, expr, source_text, consts)
    };
    let use_class = provider("useClass").map(|(class_expr, is_forward_ref)| UseClassMetadata {
        class_expr,
        is_forward_ref,
        deps: extract_deps_from_config(allocator, config_obj, source_text, consts),
    });
    let use_factory = metadata_field(config_obj, "useFactory")
        .and_then(|expr| convert_oxc_expression(allocator, expr, source_text))
        .map(|factory| UseFactoryMetadata {
            factory,
            deps: extract_deps_from_config(allocator, config_obj, source_text, consts),
        });
    let use_value = provider("useValue")
        .map(|(value, is_forward_ref)| UseValueMetadata { value, is_forward_ref });
    let use_existing = provider("useExisting")
        .map(|(existing, is_forward_ref)| UseExistingMetadata { existing, is_forward_ref });

    // Extract constructor dependencies
    let deps = extract_constructor_deps(allocator, class, source_text, consts);

    Some(InjectableMetadata {
        class_name,
        class_span,
        provided_in,
        use_class,
        use_factory,
        use_value,
        use_existing,
        deps,
    })
}

fn is_injectable_decorator(decorator: &Decorator<'_>) -> bool {
    match &decorator.expression {
        Expression::CallExpression(call) => match &call.callee {
            Expression::Identifier(id) => id.name == "Injectable",
            _ => false,
        },
        Expression::Identifier(id) => id.name == "Injectable",
        _ => false,
    }
}

/// `providedIn`, any expression ngtsc writes into `ɵprov`: the names of the
/// injectors are told apart only for the callers of the public metadata.
fn parse_provided_in_value<'a>(
    allocator: &'a Allocator,
    expr: &'a Expression<'a>,
    source_text: Option<&'a str>,
    consts: Option<&StringConsts<'_>>,
) -> Option<ProvidedInValue<'a>> {
    match expr {
        Expression::StringLiteral(s) if s.value.as_str() == Some("root") => return Some(ProvidedInValue::Root),
        Expression::StringLiteral(s) if s.value.as_str() == Some("platform") => {
            return Some(ProvidedInValue::Platform);
        }
        Expression::StringLiteral(s) if s.value.as_str() == Some("any") => return Some(ProvidedInValue::Any),
        Expression::NullLiteral(_) => return Some(ProvidedInValue::None),
        _ => {}
    }
    let (expression, is_forward_ref) =
        extract_forward_ref_or_expression(allocator, expr, source_text, consts)?;
    Some(ProvidedInValue::Module { expression, is_forward_ref })
}

/// An expression with its `forwardRef` unwrapped (see [`try_unwrap_forward_ref`]),
/// and whether it had one.
fn extract_forward_ref_or_expression<'a>(
    allocator: &'a Allocator,
    expr: &'a Expression<'a>,
    source_text: Option<&'a str>,
    consts: Option<&StringConsts<'_>>,
) -> Option<(OutputExpression<'a>, bool)> {
    let inner = try_unwrap_forward_ref(expr, consts);
    let expression = convert_oxc_expression(allocator, inner.unwrap_or(expr), source_text)?;
    Some((expression, inner.is_some()))
}

/// The `deps` array of a provider config, `None` without one.
fn extract_deps_from_config<'a>(
    allocator: &'a Allocator,
    config_obj: &'a ObjectExpression<'a>,
    source_text: Option<&'a str>,
    consts: Option<&StringConsts<'_>>,
) -> Option<Vec<'a, DependencyMetadata<'a>>> {
    let Expression::ArrayExpression(arr) = metadata_field(config_obj, "deps")? else {
        return None;
    };
    let mut deps = Vec::with_capacity_in(arr.elements.len(), &allocator);
    for element in &arr.elements {
        deps.extend(extract_dependency(allocator, element, source_text, consts));
    }
    Some(deps)
}

/// Angular's DI flags a `deps` array entry can hold, see [`extract_dependency`].
const DEP_FLAGS: &[&str] = &["Inject", "Optional", "SkipSelf", "Self"];

/// The token of a `deps` entry, as written: a spread stays `...tokens`, so that
/// `ɵɵinject(...tokens)` is emitted, and a hole is empty (`ɵɵinject()`), so that
/// the entries after it keep their position.
fn dependency_token<'a>(
    allocator: &'a Allocator,
    element: &'a ArrayExpressionElement<'a>,
    source_text: Option<&'a str>,
) -> Option<OutputExpression<'a>> {
    match element {
        ArrayExpressionElement::SpreadElement(spread) => {
            let expr = convert_oxc_expression(allocator, &spread.argument, source_text)?;
            Some(OutputExpression::SpreadElement(Box::new_in(
                SpreadElementExpr { expr: Box::new_in(expr, &allocator), source_span: None },
                &allocator,
            )))
        }
        ArrayExpressionElement::Elision(_) => {
            Some(crate::output::oxc_converter::raw_source(allocator, Ident::from("")))
        }
        _ => convert_oxc_expression(allocator, element.to_expression(), source_text),
    }
}

/// One `deps` entry, like ngtsc's `getDep`
/// (`packages/compiler-cli/src/ngtsc/annotations/src/injectable.ts`): an array
/// entry (`[new Optional(), new Self(), Dep]`) is a token plus flags, where
/// `Inject`, `Optional`, `SkipSelf` and `Self` from `@angular/core` (bare or
/// `new X()`) set the flags, `new Inject(T)` the token `T`, and any other
/// element (the last one wins) the token.
fn extract_dependency<'a>(
    allocator: &'a Allocator,
    element: &'a ArrayExpressionElement<'a>,
    source_text: Option<&'a str>,
    consts: Option<&StringConsts<'_>>,
) -> Option<DependencyMetadata<'a>> {
    let mut dep = DependencyMetadata {
        token: dependency_token(allocator, element, source_text)?,
        optional: false,
        self_: false,
        skip_self: false,
        host: false,
    };
    let ArrayExpressionElement::ArrayExpression(arr) = element else { return Some(dep) };
    for el in &arr.elements {
        let (flag, inject_token) = match el {
            ArrayExpressionElement::Identifier(id) => {
                (crate::directive::angular_core_identifier(&id.name, consts, DEP_FLAGS), None)
            }
            ArrayExpressionElement::NewExpression(new) => match &new.callee {
                Expression::Identifier(id) => (
                    crate::directive::angular_core_identifier(&id.name, consts, DEP_FLAGS),
                    new.arguments.first().and_then(Argument::as_expression),
                ),
                _ => (None, None),
            },
            _ => (None, None),
        };
        match flag {
            Some("Inject") => {
                if let Some(token) = inject_token
                    .and_then(|token| convert_oxc_expression(allocator, token, source_text))
                {
                    dep.token = token;
                }
            }
            Some("Optional") => dep.optional = true,
            Some("SkipSelf") => dep.skip_self = true,
            Some("Self") => dep.self_ = true,
            _ => {
                if let Some(token) = dependency_token(allocator, el, source_text) {
                    dep.token = token;
                }
            }
        }
    }
    Some(dep)
}

/// Extract constructor dependencies from a class.
///
/// Returns:
/// - `None` if the class has no constructor but extends another class (use
///   inherited factory pattern)
/// - `Some(empty)` if the class has neither a constructor nor a superclass
/// - `Some(vec)` with the dependencies if constructor exists
///
/// Handles parameter decorators like `@Inject()`, `@Optional()`, `@SkipSelf()`, `@Self()`, `@Host()`.
///
/// Example:
/// ```typescript
/// @Injectable()
/// class InitService {
///   constructor(
///     @Inject(WINDOW) private win: Window,
///     private sdkLoadService: SdkLoadService,
///     @Inject(DOCUMENT) private document: Document,
///   ) {}
/// }
/// ```
/// Returns: Some([
///   R3DependencyMetadata { token: WINDOW, ... },
///   R3DependencyMetadata { token: SdkLoadService, ... },
///   R3DependencyMetadata { token: DOCUMENT, ... },
/// ])
pub fn extract_constructor_deps<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    source_text: Option<&'a str>,
    consts: Option<&StringConsts<'_>>,
) -> Option<Vec<'a, R3DependencyMetadata<'a>>> {
    // Find the constructor method
    let Some(constructor) = crate::util::find_constructor(class) else {
        // No constructor: a class with a superclass inherits its factory
        // (`None`), one without gets an implicit no-arg constructor.
        // See: packages/compiler-cli/src/ngtsc/annotations/common/src/di.ts:47-52
        return if class.heritage.is_some() { None } else { Some(Vec::new_in(&allocator)) };
    };

    // Get the constructor's parameters
    let params = &constructor.value.params;
    let mut deps = Vec::with_capacity_in(params.items.len(), &allocator);

    for param in crate::util::ctor_params(params) {
        let dep = extract_param_dependency(allocator, param, source_text, consts);
        deps.push(dep);
    }

    Some(deps)
}

/// Extract dependency metadata from a single constructor parameter. With the
/// file's `consts`, only Angular's parameter decorators count, imported from
/// `@angular/core` (see [`crate::directive::angular_param_decorator`]).
fn extract_param_dependency<'a>(
    allocator: &'a Allocator,
    param: crate::util::CtorParam<'_, 'a>,
    source_text: Option<&'a str>,
    consts: Option<&StringConsts<'_>>,
) -> R3DependencyMetadata<'a> {
    // Extract flags and @Inject token from decorators
    let mut optional = false;
    let mut skip_self = false;
    let mut self_ = false;
    let mut host = false;
    let mut inject_token: Option<OutputExpression<'a>> = None;
    let mut attribute_name: Option<Ident<'a>> = None;
    // The attribute name as written, when ngtsc keeps it (see `string_literal_as_written`).
    let mut attribute_source: Option<Ident<'a>> = None;

    for decorator in param.decorators {
        if let Some(name) = crate::directive::angular_param_decorator(decorator, consts) {
            match name {
                "Inject" => {
                    // @Inject(TOKEN) - extract the token
                    if let Expression::CallExpression(call) = &decorator.expression {
                        if let Some(arg) = call.arguments.first() {
                            inject_token =
                                convert_oxc_expression(allocator, arg.to_expression(), source_text);
                        }
                    }
                }
                "Optional" => optional = true,
                "SkipSelf" => skip_self = true,
                "Self" => self_ = true,
                "Host" => host = true,
                "Attribute" => {
                    // @Attribute('attrName') - extract the attribute name
                    if let Expression::CallExpression(call) = &decorator.expression {
                        if let Some(Argument::StringLiteral(s)) = call.arguments.first()
                            && let Some(name) = s.value.as_str()
                        {
                            attribute_name = Some(name.into());
                            attribute_source =
                                crate::output::oxc_converter::string_literal_as_written(s);
                        }
                    }
                }
                _ => {}
            }
        }
    }

    // Determine the token:
    // 1. If @Inject(TOKEN) is present, use TOKEN
    // 2. Otherwise, use the type annotation
    let token = inject_token.or_else(|| extract_param_token(allocator, param));

    // Handle @Attribute decorator
    if let Some(attr_name) = attribute_name {
        let name = OutputExpression::Literal(Box::new_in(
            crate::output::ast::LiteralExpr {
                value: crate::output::ast::LiteralValue::String(attr_name),
                source_span: None,
            },
            &allocator,
        ));
        // ngtsc's `attributeNameType` is the attribute name itself (di.ts), so it is
        // set whatever the parameter's type and compiles to `ɵɵinjectAttribute`.
        return R3DependencyMetadata {
            token: Some(match attribute_source {
                Some(source) => crate::output::oxc_converter::raw_source(allocator, source),
                None => name.clone_in(allocator),
            }),
            attribute_name_type: Some(name),
            host,
            optional,
            self_,
            skip_self,
            type_only_invalid: false,
        };
    }

    R3DependencyMetadata {
        token,
        attribute_name_type: None,
        host,
        optional,
        self_,
        skip_self,
        type_only_invalid: false,
    }
}

/// Extract the injection token from a parameter's type annotation.
fn extract_param_token<'a>(
    allocator: &'a Allocator,
    param: crate::util::CtorParam<'_, 'a>,
) -> Option<OutputExpression<'a>> {
    let type_annotation = param.type_annotation?;
    // Narrow `T | null` unions to `T` to match the reference compiler.
    let ts_type = crate::util::resolve_di_token_type(&type_annotation.type_annotation)?;

    // Handle TSTypeReference: `SomeClass`, or a qualified `ns.SomeClass`.
    if let oxc_ast::ast::TSType::TSTypeReference(type_ref) = ts_type {
        return crate::util::type_name_to_value_expr(allocator, &type_ref.type_name);
    }

    // For primitive types or other patterns, return None (invalid dependency)
    None
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    fn parse_and_extract<'a>(
        allocator: &'a Allocator,
        source: &'a str,
    ) -> Option<InjectableMetadata<'a>> {
        let source_type = SourceType::tsx();
        let parser_ret = Parser::new(allocator, source, source_type).parse();
        let program = allocator.alloc(parser_ret.program);

        for stmt in &program.body {
            if let oxc_ast::ast::Statement::ClassDeclaration(class) = stmt {
                return extract_injectable_metadata(allocator, class, Some(source));
            }
        }
        None
    }

    #[test]
    fn test_extract_basic_injectable() {
        let allocator = Allocator::default();
        let source = r#"
            @Injectable()
            class MyService {}
        "#;

        let metadata = parse_and_extract(&allocator, source);
        assert!(metadata.is_some());
        let metadata = metadata.unwrap();
        assert_eq!(metadata.class_name.as_str(), "MyService");
        // No providedIn when not specified
        assert!(metadata.provided_in.is_none());
    }

    #[test]
    fn test_extract_injectable_with_root_provided_in() {
        let allocator = Allocator::default();
        let source = r#"
            @Injectable({ providedIn: 'root' })
            class MyService {}
        "#;

        let metadata = parse_and_extract(&allocator, source);
        assert!(metadata.is_some());
        let metadata = metadata.unwrap();
        assert!(matches!(metadata.provided_in, Some(ProvidedInValue::Root)));
    }

    #[test]
    fn test_extract_injectable_with_platform_provided_in() {
        let allocator = Allocator::default();
        let source = r#"
            @Injectable({ providedIn: 'platform' })
            class MyService {}
        "#;

        let metadata = parse_and_extract(&allocator, source);
        assert!(metadata.is_some());
        let metadata = metadata.unwrap();
        assert!(matches!(metadata.provided_in, Some(ProvidedInValue::Platform)));
    }

    #[test]
    fn test_extract_injectable_with_empty_object() {
        // @Injectable({}) should have no providedIn
        let allocator = Allocator::default();
        let source = r#"
            @Injectable({})
            class MyService {}
        "#;

        let metadata = parse_and_extract(&allocator, source);
        assert!(metadata.is_some());
        let metadata = metadata.unwrap();
        assert_eq!(metadata.class_name.as_str(), "MyService");
        // No providedIn when not specified in the object
        assert!(metadata.provided_in.is_none());
    }

    #[test]
    fn test_extract_injectable_with_null_provided_in() {
        // @Injectable({ providedIn: null }) should result in ProvidedInValue::None
        let allocator = Allocator::default();
        let source = r#"
            @Injectable({ providedIn: null })
            class MyService {}
        "#;

        let metadata = parse_and_extract(&allocator, source);
        assert!(metadata.is_some());
        let metadata = metadata.unwrap();
        assert_eq!(metadata.class_name.as_str(), "MyService");
        // Explicit null means no providedIn
        assert!(matches!(metadata.provided_in, Some(ProvidedInValue::None)));
    }

    #[test]
    fn test_extract_injectable_with_use_value() {
        let allocator = Allocator::default();
        let source = r#"
            @Injectable({ providedIn: 'root', useValue: 42 })
            class MyService {}
        "#;

        let metadata = parse_and_extract(&allocator, source);
        assert!(metadata.is_some());
        let metadata = metadata.unwrap();
        assert!(metadata.use_value.is_some());
    }

    #[test]
    fn test_extract_injectable_with_use_factory() {
        let allocator = Allocator::default();
        let source = r#"
            @Injectable({ providedIn: 'root', useFactory: () => new MyService() })
            class MyService {}
        "#;

        let metadata = parse_and_extract(&allocator, source);
        assert!(metadata.is_some());
        let metadata = metadata.unwrap();
        assert!(metadata.use_factory.is_some());
    }

    #[test]
    fn test_extract_injectable_with_use_class() {
        let allocator = Allocator::default();
        let source = r#"
            @Injectable({ providedIn: 'root', useClass: OtherService })
            class MyService {}
        "#;

        let metadata = parse_and_extract(&allocator, source);
        assert!(metadata.is_some());
        let metadata = metadata.unwrap();
        assert!(metadata.use_class.is_some());
        let use_class = metadata.use_class.unwrap();
        assert!(!use_class.is_forward_ref);
    }

    #[test]
    fn test_extract_injectable_with_use_existing() {
        let allocator = Allocator::default();
        let source = r#"
            @Injectable({ providedIn: 'root', useExisting: OtherService })
            class MyService {}
        "#;

        let metadata = parse_and_extract(&allocator, source);
        assert!(metadata.is_some());
        let metadata = metadata.unwrap();
        assert!(metadata.use_existing.is_some());
        let use_existing = metadata.use_existing.unwrap();
        assert!(!use_existing.is_forward_ref);
    }

    #[test]
    fn test_extract_injectable_with_forward_ref() {
        let allocator = Allocator::default();
        let source = r#"
            @Injectable({ providedIn: 'root', useClass: forwardRef(() => OtherService) })
            class MyService {}
        "#;

        let metadata = parse_and_extract(&allocator, source);
        assert!(metadata.is_some());
        let metadata = metadata.unwrap();
        assert!(metadata.use_class.is_some());
        let use_class = metadata.use_class.unwrap();
        assert!(use_class.is_forward_ref);
    }

    // =========================================================================
    // Constructor dependency extraction tests
    // =========================================================================

    #[test]
    fn test_injectable_without_constructor_or_superclass_has_empty_deps() {
        let allocator = Allocator::default();
        let source = r#"
            @Injectable()
            class MyService {}
        "#;

        let metadata = parse_and_extract(&allocator, source);
        assert!(metadata.is_some());
        let metadata = metadata.unwrap();
        // No constructor and no superclass = implicit no-arg constructor
        assert!(metadata.deps.as_ref().is_some_and(|deps| deps.is_empty()));
    }

    #[test]
    fn test_injectable_without_constructor_with_superclass_has_no_deps() {
        let allocator = Allocator::default();
        let source = r#"
            @Injectable()
            class MyService extends BaseService {}
        "#;

        let metadata = parse_and_extract(&allocator, source);
        assert!(metadata.is_some());
        let metadata = metadata.unwrap();
        // No constructor but a superclass = None deps (use inherited factory)
        assert!(metadata.deps.is_none());
    }

    #[test]
    fn test_injectable_with_simple_constructor_dep() {
        let allocator = Allocator::default();
        let source = r#"
            @Injectable()
            class MyService {
                constructor(private otherService: OtherService) {}
            }
        "#;

        let metadata = parse_and_extract(&allocator, source);
        assert!(metadata.is_some());
        let metadata = metadata.unwrap();

        // Should have deps
        let deps = metadata.deps.as_ref().expect("Should have constructor deps");
        assert_eq!(deps.len(), 1);

        // Check the dependency token is OtherService
        assert!(deps[0].token.is_some());
        assert!(!deps[0].optional);
        assert!(!deps[0].skip_self);
        assert!(!deps[0].self_);
        assert!(!deps[0].host);
    }

    #[test]
    fn test_injectable_with_inject_decorator() {
        let allocator = Allocator::default();
        let source = r#"
            @Injectable()
            class InitService {
                constructor(
                    @Inject(WINDOW) private win: Window,
                    private sdkLoadService: SdkLoadService,
                    @Inject(DOCUMENT) private document: Document,
                ) {}
            }
        "#;

        let metadata = parse_and_extract(&allocator, source);
        assert!(metadata.is_some());
        let metadata = metadata.unwrap();

        // Should have 3 deps
        let deps = metadata.deps.as_ref().expect("Should have constructor deps");
        assert_eq!(deps.len(), 3);

        // First dep: @Inject(WINDOW) - token should be WINDOW, not Window
        assert!(deps[0].token.is_some(), "First dep should have token");

        // Second dep: no @Inject - token should be SdkLoadService
        assert!(deps[1].token.is_some(), "Second dep should have token");

        // Third dep: @Inject(DOCUMENT) - token should be DOCUMENT, not Document
        assert!(deps[2].token.is_some(), "Third dep should have token");
    }

    #[test]
    fn test_injectable_optional_with_nullable_type() {
        // Regression test for issue #285:
        // `@Optional() svc: MyService | null` must resolve the token to `MyService`.
        let allocator = Allocator::default();
        let source = r#"
            @Injectable()
            class MyService {
                constructor(@Optional() private svc: OtherService | null) {}
            }
        "#;

        let metadata = parse_and_extract(&allocator, source).expect("Should have metadata");
        let deps = metadata.deps.as_ref().expect("Should have constructor deps");
        assert_eq!(deps.len(), 1);
        let dep = &deps[0];
        assert!(dep.optional, "Should have optional flag");
        let token = dep.token.as_ref().expect("token should resolve to OtherService");
        match token {
            crate::output::ast::OutputExpression::ReadVar(var) => {
                assert_eq!(var.name.as_str(), "OtherService");
            }
            other => panic!("expected ReadVar token, got {:?}", other),
        }
    }

    #[test]
    fn test_injectable_with_optional_and_skip_self() {
        let allocator = Allocator::default();
        let source = r#"
            @Injectable()
            class CoreModule {
                constructor(@Optional() @SkipSelf() parentModule?: CoreModule) {}
            }
        "#;

        let metadata = parse_and_extract(&allocator, source);
        assert!(metadata.is_some());
        let metadata = metadata.unwrap();

        // Should have deps
        let deps = metadata.deps.as_ref().expect("Should have constructor deps");
        assert_eq!(deps.len(), 1);

        // Check flags
        let dep = &deps[0];
        assert!(dep.optional, "Should be optional");
        assert!(dep.skip_self, "Should have skip_self");
        assert!(!dep.self_, "Should not have self_");
        assert!(!dep.host, "Should not have host");
        assert!(dep.token.is_some(), "Should have token");
    }

    #[test]
    fn test_injectable_with_self_and_host() {
        let allocator = Allocator::default();
        let source = r#"
            @Injectable()
            class MyService {
                constructor(
                    @Self() private selfService: SelfService,
                    @Host() private hostService: HostService
                ) {}
            }
        "#;

        let metadata = parse_and_extract(&allocator, source);
        assert!(metadata.is_some());
        let metadata = metadata.unwrap();

        let deps = metadata.deps.as_ref().expect("Should have constructor deps");
        assert_eq!(deps.len(), 2);

        // First dep: @Self()
        assert!(deps[0].self_, "First dep should have self_");
        assert!(!deps[0].host, "First dep should not have host");

        // Second dep: @Host()
        assert!(!deps[1].self_, "Second dep should not have self_");
        assert!(deps[1].host, "Second dep should have host");
    }

    #[test]
    fn test_injectable_with_combined_decorators() {
        let allocator = Allocator::default();
        let source = r#"
            @Injectable()
            class MyService {
                constructor(
                    @Optional() @Inject(TOKEN) private service: SomeService
                ) {}
            }
        "#;

        let metadata = parse_and_extract(&allocator, source);
        assert!(metadata.is_some());
        let metadata = metadata.unwrap();

        let deps = metadata.deps.as_ref().expect("Should have constructor deps");
        assert_eq!(deps.len(), 1);

        // Should have optional flag and token from @Inject
        assert!(deps[0].optional, "Should be optional");
        assert!(deps[0].token.is_some(), "Should have token from @Inject");
    }
}
