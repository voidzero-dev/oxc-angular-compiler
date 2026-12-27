//! Angular `@Component` decorator parser.
//!
//! This module extracts metadata from `@Component({...})` decorators
//! on TypeScript class declarations.

use oxc_allocator::{Allocator, Vec};
use oxc_ast::ast::{
    ArrayExpression, ArrayExpressionElement, Class, ClassElement, Decorator, Expression,
    IdentifierReference, MethodDefinitionKind, ObjectExpression, ObjectPropertyKind,
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_span::{GetSpan, Span};
use oxc_str::Ident;
use rustc_hash::FxHashSet;

use super::class_errors::{LocalImports, component_import_errors, schemas_error};
use super::dependency::R3DependencyMetadata;
use super::forwarded_lists::forwarded_lists;
use super::metadata::{
    AngularVersion, ChangeDetectionStrategy, ComponentMetadata, DeferredImportsForm,
    HostDirectiveMetadata, HostMetadata, ImportRef, TemplateDependency, ViewEncapsulation,
};
use super::transform::ImportMap;
use crate::diagnostics::{ErrorCode, FatalError, ng_error};
use crate::directive::{
    Evaluator, HostKey, HostValue, MemberHostBindings, RefKind, StringConsts, Value,
    config_options, config_property, evaluate_boolean, evaluate_core_enum,
    evaluate_host_directives, extract_control_create, extract_input_metadata_in,
    extract_output_metadata_in, merge_by_class_property, merge_host_bindings, parse_decorator_io,
    reflected_method, try_unwrap_forward_ref, value_error,
};
use crate::factory::ParamDecorators;
use crate::output::oxc_converter::convert_oxc_expression;
use crate::parser::InterpolationMarkers;
use crate::util::chars::js_trim;

/// Extract component metadata from a class with decorators.
///
/// Searches for a `@Component({...})` decorator and parses its properties.
/// Returns `None` if no `@Component` decorator is found.
///
/// The `implicit_standalone` parameter determines the default value for `standalone`
/// when not explicitly set in the decorator. This should be:
/// - `true` for Angular v19+
/// - `false` for Angular v18 and earlier
/// - `true` when the Angular version is unknown (assume latest)
///
/// The `import_map` parameter is used to resolve the source module for constructor
/// dependency tokens. This enables tracking where imports come from (e.g., `"@angular/core"`).
///
/// # Example
///
/// ```typescript
/// @Component({
///   selector: 'app-root',
///   template: '<h1>Hello</h1>',
///   standalone: true,
/// })
/// export class AppComponent {}
/// ```
pub fn extract_component_metadata<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    implicit_standalone: bool,
    import_map: &ImportMap<'a>,
    source_text: Option<&'a str>,
    consts: &StringConsts<'a>,
) -> Option<ComponentMetadata<'a>> {
    // Get the class name
    let class_id = class.id.as_ref()?;
    let class_name: Ident<'a> = class_id.name.clone().into();
    let class_span = class.span;

    let config_obj = component_config(class, consts)?;

    // Create metadata with defaults (standalone uses implicit_standalone when not explicitly set)
    let mut metadata =
        ComponentMetadata::new(allocator, class_name, class_span, implicit_standalone);
    metadata.class_name_span = class_id.span;
    if let Some(source) = source_text {
        metadata.class_name_pos = crate::class_debug_info::class_name_pos(source, class);
    }

    // Whether `imports` and `deferredImports` are provably empty.
    let mut imports_provably_empty = true;

    // Parse each property in the config object
    for (name, prop) in config_options(config_obj) {
        match name {
            "selector" => {
                metadata.selector =
                    crate::directive::evaluate_string_value(allocator, &prop.value, consts)
                        // ngtsc maps `selector: ''` to the default selector
                        // ('ng-component' for components), same as a missing
                        // selector. See annotations/directive/src/shared.ts
                        // (`resolved === '' ? defaultSelector : resolved`).
                        .filter(|s| !s.as_str().is_empty());
            }
            "template" => {
                // Anything but a string is an error `component_errors` reports.
                metadata.template =
                    crate::directive::evaluate_string_value(allocator, &prop.value, consts);
                // The text between the quotes or backticks.
                metadata.template_span = match &prop.value {
                    Expression::StringLiteral(lit) => Some(lit.span),
                    Expression::TemplateLiteral(lit) if lit.expressions.is_empty() => {
                        Some(lit.span)
                    }
                    _ => None,
                }
                .map(|span| Span::new(span.start + 1, span.end - 1));
                // ngtsc parses an inline literal's raw text, escapes and all,
                // with Angular's `EscapedCharacterCursor`: the text it reads
                // can differ from the literal's value (`\400`, a line
                // continuation), and a lone surrogate has no `&str` value.
                if let (Some(span), Some(source)) = (metadata.template_span, source_text)
                    && let Some(raw) = source.get(span.start as usize..span.end as usize)
                    && raw.contains('\\')
                {
                    let is_template_literal = matches!(&prop.value, Expression::TemplateLiteral(_));
                    if let Some((text, _)) =
                        super::source_locations::cook_literal(raw, 0, is_template_literal)
                        && metadata.template.as_ref().is_none_or(|value| value.as_str() != text)
                    {
                        metadata.template = Some(Ident::from(allocator.alloc_str(&text)));
                    }
                }
            }
            "templateUrl" => {
                // Evaluated like ngtsc's `parseTemplateDeclaration`, so a
                // URL imported from another file resolves when the consts
                // carry the cross-file resolver. The resource extractor
                // (`extract_component_resource_urls`) reads it the same way.
                metadata.template_url =
                    crate::directive::evaluate_string_value(allocator, &prop.value, consts);
            }
            "styles" => {
                // Anything that isn't styles is an error `styles_error` reports.
                match crate::directive::evaluate_styles(&prop.value, consts) {
                    Ok(styles) => {
                        metadata.styles = Vec::from_iter_in(
                            styles.iter().map(|style| Ident::from(allocator.alloc_str(style))),
                            &allocator,
                        );
                        // A later `styles:` overwrites an earlier failed
                        // one: `Map.set` makes the last entry the only
                        // one upstream reads.
                        metadata.styles_resolved = true;
                    }
                    Err(_) => {
                        // Failed evaluation is reported as a diagnostic;
                        // here it marks the value unknown so readers do
                        // not mistake the empty array for "no styles".
                        metadata.styles.clear();
                        metadata.styles_resolved = false;
                    }
                }
            }
            "styleUrls" | "styleUrl" => {
                crate::directive::evaluate_style_urls(
                    allocator,
                    &prop.value,
                    consts,
                    &mut metadata.style_urls,
                );
            }
            "standalone" => {
                // Anything but a boolean is an error `directive_flag_error` reports.
                if let Ok(value) = evaluate_boolean(&prop.value, consts) {
                    metadata.standalone = value;
                }
            }
            "encapsulation" => {
                metadata.encapsulation = extract_encapsulation(&prop.value, consts);
            }
            "changeDetection" => {
                metadata.change_detection = extract_change_detection(&prop.value, consts);
            }
            "host" => {
                metadata.host = extract_host_metadata(allocator, &prop.value, source_text, consts);
            }
            "imports" => {
                let is_empty = is_empty_list(&prop.value);
                imports_provably_empty &= is_empty;
                // For standalone components, we need:
                // 1. The identifier list for local analysis
                metadata.imports = extract_identifier_array(allocator, &prop.value);
                metadata.import_entry_classes =
                    extract_import_entry_classes(allocator, &prop.value, consts);
                metadata.import_refs = extract_import_refs(allocator, &prop.value, consts);
                // 2. The raw expression to pass to ɵɵgetComponentDepsFactory in RuntimeResolved mode.
                // An empty list is no `imports`: the scope holds the component itself, and
                // `dependencies` can name it.
                metadata.raw_imports = if is_empty {
                    None
                } else {
                    convert_oxc_expression(allocator, &prop.value, source_text)
                };
                metadata.forwarded_lists = forwarded_lists(&prop.value, consts);
            }
            "deferredImports" => {
                imports_provably_empty &= is_empty_list(&prop.value);
                // Symbols explicitly opted into lazy loading via `@defer`.
                // Mirrors Angular's `@Component.deferredImports` field; in
                // local compilation this is the only source of deferrable
                // dependencies (full compilation additionally derives them
                // from template usage of `imports: [...]`, which requires
                // cross-file selector info OXC doesn't have).
                read_deferred_imports(allocator, &prop.value, consts, &mut metadata);
            }
            "foreignImports" => {
                metadata.foreign_imports =
                    (!is_empty_array_literal(&prop.value)).then_some(prop.span);
            }
            "exportAs" => {
                // `foo, bar`; an empty part is a name too.
                if let Some(export_as) =
                    crate::directive::evaluate_string_value(allocator, &prop.value, consts)
                {
                    for part in export_as.as_str().split(',') {
                        metadata.export_as.push(Ident::from(allocator.alloc_str(js_trim(part))));
                    }
                }
            }
            "preserveWhitespaces" => {
                metadata.preserve_whitespaces =
                    Some(evaluate_boolean(&prop.value, consts).unwrap_or(false));
            }
            "interpolation"
                if consts.angular_version().is_some_and(|v| v.reads_interpolation_markers()) =>
            {
                metadata.interpolation = interpolation_markers(
                    &Evaluator::new(consts).evaluate(&prop.value),
                )
                .map(|markers| InterpolationMarkers {
                    start: allocator.alloc_str(markers.start),
                    end: allocator.alloc_str(markers.end),
                });
            }
            "animations" => {
                // Extract animations expression as full OutputExpression
                // Handles both identifier references and complex array expressions
                metadata.animations = convert_oxc_expression(allocator, &prop.value, source_text);
                metadata.animations_span = Some(prop.value.span());
                // For a value that needs itself: nothing else here evaluates them, but ngtsc does.
                if consts.scope().names_value(&prop.value) {
                    Evaluator::this_file(consts).without_forward_refs().evaluate(&prop.value);
                }
            }
            "schemas" => {
                // Extract schemas identifiers (e.g., [CUSTOM_ELEMENTS_SCHEMA, NO_ERRORS_SCHEMA])
                metadata.schemas = extract_identifier_array(allocator, &prop.value);
            }
            "providers" => {
                // Extract providers as full OutputExpression
                // Handles complex expressions like [{provide: TOKEN, useFactory: Factory}]
                metadata.providers = convert_oxc_expression(allocator, &prop.value, source_text);
            }
            "viewProviders" => {
                // Extract view providers as full OutputExpression
                metadata.view_providers =
                    convert_oxc_expression(allocator, &prop.value, source_text);
            }
            "hostDirectives" => {
                // Extract host directives array
                // Handles both simple identifiers and complex objects with inputs/outputs
                metadata.host_directives =
                    extract_host_directives(allocator, &prop.value, import_map, consts);
            }
            "signals" => {
                // Extract signals flag (true if component uses signal-based inputs)
                // See: packages/compiler-cli/src/ngtsc/annotations/directive/src/shared.ts:382-390
                if let Ok(value) = evaluate_boolean(&prop.value, consts) {
                    metadata.is_signal = value;
                }
            }
            _ => {
                // Unknown property - ignore
            }
        }
    }
    metadata.imports_provably_empty = imports_provably_empty;

    // Merge @HostBinding/@HostListener members into the `host:` bindings the
    // way ngtsc's `extractHostBindings` does (shared with @Directive).
    let members = MemberHostBindings::of(allocator, class, Some(consts));
    if !members.is_empty() || metadata.host.is_some() {
        let host = metadata.host.get_or_insert_with(|| HostMetadata::new(allocator));
        merge_host_bindings(
            &mut host.properties,
            &mut host.listeners,
            &mut host.attributes,
            members,
        );
    }

    // Detect if the component extends another class
    // Similar to Angular's: const usesInheritance = reflector.hasBaseClass(clazz);
    // See: packages/compiler-cli/src/ngtsc/annotations/directive/src/shared.ts:393
    // NOTE: This must be set BEFORE extract_constructor_deps because that function
    // uses this information to determine whether to use inherited factory pattern.
    let has_superclass = class.heritage.is_some();
    metadata.uses_inheritance = has_superclass;

    // Extract constructor dependencies for factory generation
    // This enables proper DI for component constructors
    metadata.constructor_deps =
        extract_constructor_deps(allocator, class, import_map, has_superclass, consts);

    // Inputs/outputs from the `inputs:`/`outputs:` metadata, overridden by
    // @Input/@Output/signal members ({...fromMeta, ...fromFields} in ngtsc).
    let io = parse_decorator_io(allocator, config_obj, class, source_text, consts);
    metadata.inputs = merge_by_class_property(
        io.inputs,
        extract_input_metadata_in(allocator, class, source_text, Some(consts)),
        |i| i.class_property_name,
    );
    metadata.outputs = merge_by_class_property(
        io.outputs,
        extract_output_metadata_in(allocator, class, Some(consts)),
        |o| o.0,
    );

    // Detect if ngOnChanges lifecycle hook is implemented
    // Similar to Angular's: const usesOnChanges = members.some(member => ...)
    // See: packages/compiler-cli/src/ngtsc/annotations/directive/src/shared.ts:315-319
    metadata.lifecycle.uses_on_changes = reflected_method(class, "ngOnChanges").is_some();
    metadata.control_create = extract_control_create(class);

    // Set declaration_list_emit_mode based on standalone flag and raw imports.
    // This matches Angular's local compilation mode logic:
    // - Non-standalone components use RuntimeResolved (dependencies resolved at runtime)
    // - Standalone components with raw imports also use RuntimeResolved
    // - Standalone components without raw imports use Direct
    // See: packages/compiler-cli/src/ngtsc/annotations/component/src/handler.ts:1249-1252
    if !metadata.standalone || metadata.raw_imports.is_some() {
        metadata.declaration_list_emit_mode =
            super::metadata::DeclarationListEmitMode::RuntimeResolved;
    }

    // Populate declarations from imports with source module information.
    // This converts the identifier names from the imports array into TemplateDependency
    // entries with their source modules resolved from the import_map.
    // This is only done for Direct mode (standalone without raw_imports) because
    // RuntimeResolved mode passes imports directly to ɵɵgetComponentDepsFactory.
    if metadata.declaration_list_emit_mode == super::metadata::DeclarationListEmitMode::Direct {
        populate_declarations_from_imports(allocator, &mut metadata, import_map);
    }

    Some(metadata)
}

/// Populate template declarations from the imports array.
///
/// For each import identifier, creates a `TemplateDependency` with the source module
/// resolved from the import_map. This enables generating namespaced references like
/// `i1.DirectiveClass` instead of bare `DirectiveClass`.
///
/// Note: This treats all imports as directive dependencies for now. In a full implementation,
/// the template compiler would distinguish between directives, components, and pipes based
/// on the actual template usage.
fn populate_declarations_from_imports<'a>(
    allocator: &'a Allocator,
    metadata: &mut ComponentMetadata<'a>,
    import_map: &ImportMap<'a>,
) {
    for import_name in &metadata.imports {
        // Create a template dependency for this import
        // We treat all imports as directive dependencies for simplicity
        // A more sophisticated implementation would analyze the template to determine
        // the actual dependency type (directive, component, pipe, or NgModule)
        let mut dep = TemplateDependency::directive(
            &allocator,
            import_name.clone(),
            // Use a placeholder selector - the actual selector isn't used for dependencies array
            Ident::from("*"),
            false, // is_component - unknown at this point
        );

        // Resolve the source module from the import map
        if let Some(import_info) = import_map.get(import_name) {
            dep = dep.with_source_module(import_info.source_module.clone());
        }

        metadata.declarations.push(dep);
    }
}

/// Find Angular's @Component decorator (imported from `@angular/core`, in the
/// file `consts` was collected from) in a list of decorators: see
/// [`crate::directive::find_angular_class_decorator`].
pub fn find_component_decorator<'a>(
    decorators: &'a [Decorator<'a>],
    consts: &StringConsts<'_>,
) -> Option<&'a Decorator<'a>> {
    crate::directive::find_angular_class_decorator(decorators, "Component", consts)
}

/// Whether `expr` is the array literal `[]`.
fn is_empty_array_literal(expr: &Expression<'_>) -> bool {
    matches!(expr, Expression::ArrayExpression(array) if array.elements.is_empty())
}

/// Whether the list of classes `expr` is written without any: `[]`, also
/// nested or spread (ngtsc flattens it), in parentheses or in a cast.
fn is_empty_list(expr: &Expression<'_>) -> bool {
    let Expression::ArrayExpression(array) = expr.get_inner_expression() else {
        return false;
    };
    array.elements.iter().all(|element| match element {
        ArrayExpressionElement::SpreadElement(spread) => is_empty_list(&spread.argument),
        ArrayExpressionElement::Elision(_) => false,
        element => element.as_expression().is_some_and(is_empty_list),
    })
}

/// The `{...}` config object of `class`'s `@Component(...)`, or `None` when
/// the class has no `@Component` call with an object literal argument.
fn component_config<'a>(
    class: &'a Class<'a>,
    consts: &StringConsts<'_>,
) -> Option<&'a ObjectExpression<'a>> {
    crate::directive::class_decorator_config(find_component_decorator(&class.decorators, consts)?)
}

/// The `templateUrl` and `styleUrl(s)` of `class`'s `@Component`, read exactly
/// as [`extract_component_metadata`] reads them, and `None` exactly when it
/// gives `None`. Only those properties are evaluated, so the import value
/// resolver in `consts` (if any) reads another file only when one of them
/// names an imported binding — never for `host`, inputs or deps, and for
/// `styles` only when `inline_styles` is there to take them.
pub fn extract_component_resource_urls_of<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    consts: &StringConsts<'a>,
    inline_styles: Option<&mut std::vec::Vec<String>>,
) -> Option<(Option<Ident<'a>>, Vec<'a, Ident<'a>>)> {
    class.id.as_ref()?;
    let config_obj = component_config(class, consts)?;
    let mut template_url = None;
    let mut style_urls = Vec::new_in(&allocator);
    let mut styles = None;
    for (name, prop) in config_options(config_obj) {
        match name {
            "styles" => styles = Some(&prop.value),
            "templateUrl" => {
                template_url =
                    crate::directive::evaluate_string_value(allocator, &prop.value, consts);
            }
            "styleUrls" | "styleUrl" => {
                crate::directive::evaluate_style_urls(
                    allocator,
                    &prop.value,
                    consts,
                    &mut style_urls,
                );
            }
            _ => {}
        }
    }
    if let (Some(inline_styles), Some(styles)) = (inline_styles, styles)
        && let Ok(styles) = crate::directive::evaluate_styles(styles, consts)
    {
        inline_styles.extend(styles.into_iter().filter(|style| !style.trim().is_empty()));
    }
    Some((template_url, style_urls))
}

/// Whether `class` is compiled without one of the `fields` of its `@Component` (see
/// [`StringConsts::is_left_out`]).
#[cfg(feature = "cross_file_elision")]
pub(super) fn leaves_out(class: &Class<'_>, fields: &[&str], consts: &StringConsts<'_>) -> bool {
    consts.has_left_out()
        && component_config(class, consts).is_some_and(|config| {
            let mut fields = fields.iter().filter_map(|name| config_property(config, name));
            fields.any(|expr| consts.is_left_out(expr.span()))
        })
}

/// A file that a component names and `ResolvedResources` doesn't have.
pub enum MissingResource<'u> {
    Template(&'u str),
    /// A `styleUrl(s)` entry.
    Stylesheet(&'u str),
    /// A stylesheet `<link>` in the template.
    LinkedStylesheet(&'u str),
}

/// ngtsc's `makeResourceNotFoundError` for each of `missing`, at the expression
/// of `class`'s `@Component` that gives its URL. Two stylesheets with the same
/// URL are the first and the second one, in the order of `missing`.
#[cold]
pub fn resource_not_found_errors<'a, 'u>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    consts: &StringConsts<'a>,
    missing: impl IntoIterator<Item = MissingResource<'u>>,
) -> std::vec::Vec<OxcDiagnostic> {
    let property = |name: &str| {
        let config = component_config(class, consts)?;
        config_property(config, name)
    };
    let mut style_urls = std::vec::Vec::new();
    if let Some(expr) = property("styleUrls").or_else(|| property("styleUrl")) {
        style_url_spans(allocator, expr, consts, &mut style_urls);
    }
    let mut style_urls = style_urls.into_iter();
    missing
        .into_iter()
        .map(|resource| {
            let (message, span) = match resource {
                MissingResource::Template(url) => (
                    format!("Could not find template file '{url}'."),
                    property("templateUrl").map(GetSpan::span),
                ),
                MissingResource::Stylesheet(url) => (
                    format!("Could not find stylesheet file '{url}'."),
                    style_urls
                        .by_ref()
                        .find(|(style_url, _)| style_url.as_str() == url)
                        .map(|(_, span)| span),
                ),
                MissingResource::LinkedStylesheet(url) => (
                    format!("Could not find stylesheet file '{url}' linked from the template."),
                    property("templateUrl").or_else(|| property("template")).map(GetSpan::span),
                ),
            };
            let error = ng_error(ErrorCode::ComponentResourceNotFound, message);
            match span {
                Some(span) => error.with_label(span),
                None => error,
            }
        })
        .collect()
}

/// Each URL that [`crate::directive::evaluate_style_urls`] reads from `expr`,
/// with the expression ngtsc reports it at: the entry of an array literal, or
/// the whole expression.
fn style_url_spans<'a>(
    allocator: &'a Allocator,
    expr: &'a Expression<'a>,
    consts: &StringConsts<'a>,
    urls: &mut std::vec::Vec<(Ident<'a>, Span)>,
) {
    let mut read = |expr: &'a Expression<'a>| {
        let mut entry = Vec::new_in(&allocator);
        crate::directive::evaluate_style_urls(allocator, expr, consts, &mut entry);
        urls.extend(entry.into_iter().map(|url| (url, expr.span())));
    };
    let Expression::ArrayExpression(array) = expr else { return read(expr) };
    for element in &array.elements {
        if let ArrayExpressionElement::SpreadElement(spread) = element {
            style_url_spans(allocator, &spread.argument, consts, urls);
        } else if let Some(element) = element.as_expression()
            && let Some(url) = crate::directive::evaluate_string_value(allocator, element, consts)
        {
            urls.push((url, element.span()));
        }
    }
}

/// Extract an array of identifiers (for imports).
fn extract_identifier_array<'a>(
    allocator: &'a Allocator,
    expr: &Expression<'a>,
) -> Vec<'a, Ident<'a>> {
    let mut result = Vec::new_in(&allocator);

    let Expression::ArrayExpression(arr) = expr else {
        return result;
    };

    for element in &arr.elements {
        match element {
            ArrayExpressionElement::Identifier(id) => {
                result.push(id.name.clone().into());
            }
            // Handle spread elements, etc. - for now just collect identifiers
            _ => {}
        }
    }

    result
}

/// Read `@Component.deferredImports`: an array of classes, or (Angular
/// v22.2+) an object mapping each block name to an array of classes.
///
/// ngtsc lazy-loads the classes that the field itself names as `X` or
/// `forwardRef(() => X)`, in the array or in the arrays of the object. One it
/// only finds by evaluating the field, such as `ns.X` or the entries of a
/// `const` list, a block reads eagerly (`() => [i1.X]`).
fn read_deferred_imports<'a>(
    allocator: &'a Allocator,
    expr: &'a Expression<'a>,
    consts: &StringConsts<'a>,
    metadata: &mut ComponentMetadata<'a>,
) {
    metadata.deferred_imports_span = Some(expr.span());
    let mut written = std::vec::Vec::new();
    let mut read_written = |list| {
        for class in extract_import_entry_classes(allocator, list, consts) {
            written.extend(class.map(|(name, _)| name));
        }
    };
    if let Expression::ObjectExpression(blocks) = expr {
        for property in &blocks.properties {
            if let ObjectPropertyKind::ObjectProperty(property) = property
                && !property.key.is_computed()
            {
                read_written(&property.value);
            }
        }
    } else {
        read_written(expr);
    }
    let mut refs = extract_import_refs(allocator, expr, consts);
    if let Expression::ObjectExpression(blocks) = expr {
        for property in &blocks.properties {
            if let ObjectPropertyKind::ObjectProperty(property) = property {
                refs.extend(extract_import_refs(allocator, &property.value, consts));
            }
        }
    }
    let mut reader =
        DeferredReader { allocator, metadata, written: &written, refs: &refs, span: expr.span() };
    match Evaluator::with_forward_refs(consts).evaluate(expr) {
        Value::Array(values) => {
            let mut classes = Vec::new_in(&allocator);
            for value in &values {
                reader.read(value, &mut classes);
            }
            metadata.deferred_imports_form = Some(DeferredImportsForm::Array);
            metadata.deferred_import_list = classes;
        }
        Value::Object(blocks) => {
            for block in blocks {
                let mut classes = Vec::new_in(&allocator);
                reader.read(&block.value, &mut classes);
                let name = Ident::from(allocator.alloc_str(&block.key));
                // The last property of a name counts.
                let by_block = &mut reader.metadata.deferred_imports_by_block;
                by_block.retain(|(other, _)| *other != name);
                by_block.push((name, classes));
            }
            metadata.deferred_imports_form = Some(DeferredImportsForm::Object);
        }
        _ => {}
    }
    let lazy = &metadata.deferred_imports;
    metadata
        .deferred_import_mentions
        .extend(written.into_iter().filter(|name| lazy.contains(name)));
}

/// Reads the classes of a `deferredImports` list.
struct DeferredReader<'r, 'a> {
    allocator: &'a Allocator,
    metadata: &'r mut ComponentMetadata<'a>,
    /// What the field names itself.
    written: &'r [Ident<'a>],
    /// The identifiers that name its classes.
    refs: &'r [ImportRef<'a>],
    /// The field.
    span: Span,
}

impl<'a> DeferredReader<'_, 'a> {
    /// Adds the classes of `value` to `classes`, each by its key.
    fn read(&mut self, value: &Value<'a>, classes: &mut Vec<'a, Ident<'a>>) {
        for value in value.listed() {
            self.add(value, classes);
        }
    }

    /// Adds the class `value` to `classes`.
    fn add(&mut self, value: &Value<'a>, classes: &mut Vec<'a, Ident<'a>>) {
        let allocator = self.allocator;
        let ident = |name: &str| Ident::from(allocator.alloc_str(name));
        let Value::Reference { name: value_name, kind } = value else { return };
        let Some(key) = deferred_key(value) else { return };
        let key = ident(&key);
        let (namespace, name) = match kind {
            RefKind::Import { namespace: Some(namespace), .. } => {
                (Some(ident(namespace)), ident(value_name))
            }
            RefKind::Import { local: None, target: Some(target), .. } => {
                // It gets its name with the import that the output needs for it.
                if !classes.contains(&key) {
                    classes.push(key);
                    self.metadata.deferred_foreign_refs.push((key, (**target).clone()));
                }
                return;
            }
            _ => (None, key),
        };
        push_unique(classes, key);
        if self.written.contains(&key) {
            push_unique(&mut self.metadata.deferred_imports, key);
        } else if !self.metadata.deferred_import_refs.iter().any(|import| import.key == key) {
            let written = self.refs.iter().find(|import| import.key == key).copied();
            self.metadata.deferred_import_refs.push(written.unwrap_or(ImportRef {
                key,
                namespace,
                name,
                span: self.span,
                is_forward_reference: false,
            }));
        }
    }
}

/// What the metadata of a component calls the class `value` of its `deferredImports`: the name the
/// file has for it, or its file and its name there.
pub(super) fn deferred_key(value: &Value<'_>) -> Option<String> {
    let Value::Reference { name, kind } = value else { return None };
    match kind {
        RefKind::Class(_) => Some(name.clone()),
        RefKind::Import { namespace: Some(namespace), .. } => Some(format!("{namespace}.{name}")),
        RefKind::Import { local: Some(local), .. } => Some((*local).to_string()),
        RefKind::Import { target: Some(target), .. } => {
            Some(format!("{}#{}", target.file, target.path.join(".")))
        }
        _ => None,
    }
}

fn push_unique<'a>(names: &mut Vec<'a, Ident<'a>>, name: Ident<'a>) {
    if !names.contains(&name) {
        names.push(name);
    }
}

/// The class each element of an array literal names, by position: `X`, or
/// `forwardRef(() => X)` with `@angular/core`'s `forwardRef`, with the span of
/// the identifier.
fn extract_import_entry_classes<'a>(
    allocator: &'a Allocator,
    expr: &'a Expression<'a>,
    consts: &StringConsts<'_>,
) -> Vec<'a, Option<(Ident<'a>, Span)>> {
    let mut result = Vec::new_in(&allocator);
    if let Expression::ArrayExpression(arr) = expr {
        for element in &arr.elements {
            let class = element.as_expression().and_then(|element| {
                match try_unwrap_forward_ref(element, Some(consts)).unwrap_or(element) {
                    Expression::Identifier(id) => Some((id.name, id.span)),
                    _ => None,
                }
            });
            result.push(class);
        }
    }
    result
}

/// The classes an `imports` value names, as ngtsc's partial evaluator
/// flattens it: the classes [`extract_import_entry_classes`] reads from an
/// array literal, through nested arrays, spreads and same-file `const` arrays
/// (`imports: IMPORTS`), and `ns.Cmp` members. The spans are those of the
/// identifiers where they are written: in a `const`'s array, every component
/// naming it shares them. Anything else is left out.
fn extract_import_refs<'a>(
    allocator: &'a Allocator,
    expr: &'a Expression<'a>,
    consts: &StringConsts<'a>,
) -> Vec<'a, ImportRef<'a>> {
    let mut refs = Vec::new_in(&allocator);
    // Another time, an array has the same classes. And `const A = [...B]; const B = [...A];` never
    // ends.
    let mut read = FxHashSet::default();
    // Without recursion: constants can nest arrays deeper than any stack.
    let mut around = std::vec::Vec::new();
    let mut expr = expr;
    loop {
        if let Some(arr) = add_import_ref(allocator, expr, consts, &mut refs)
            && read.insert(arr.span)
        {
            around.push(arr.elements.iter());
        }
        expr = loop {
            let Some(elements) = around.last_mut() else { return refs };
            match elements.next() {
                Some(ArrayExpressionElement::SpreadElement(spread)) => break &spread.argument,
                Some(element) => {
                    if let Some(element) = element.as_expression() {
                        break element;
                    }
                }
                None => {
                    around.pop();
                }
            }
        };
    }
}

/// Adds the class that `expr` names to `refs`, or has the array that it stands for.
fn add_import_ref<'a>(
    allocator: &'a Allocator,
    expr: &'a Expression<'a>,
    consts: &StringConsts<'a>,
    refs: &mut Vec<'a, ImportRef<'a>>,
) -> Option<&'a ArrayExpression<'a>> {
    let unwrapped = try_unwrap_forward_ref(expr, Some(consts));
    let is_forward_reference = unwrapped.is_some();
    // The evaluator reads through these.
    let mut expr = unwrapped.unwrap_or(expr);
    loop {
        expr = match expr {
            Expression::ParenthesizedExpression(e) => &e.expression,
            Expression::TSAsExpression(e) => &e.expression,
            Expression::TSNonNullExpression(e) => &e.expression,
            _ => break,
        };
    }
    match expr {
        Expression::ArrayExpression(arr) => return Some(arr),
        Expression::Identifier(id) => {
            if let Some(Expression::ArrayExpression(arr)) = variable_init(consts, &id.name) {
                return Some(arr);
            }
            refs.push(ImportRef {
                key: id.name,
                namespace: None,
                name: id.name,
                span: id.span,
                is_forward_reference,
            });
        }
        Expression::StaticMemberExpression(member) => {
            if let Expression::Identifier(namespace) = &member.object {
                let key = format!("{}.{}", namespace.name, member.property.name);
                refs.push(ImportRef {
                    key: Ident::from(allocator.alloc_str(&key)),
                    namespace: Some(namespace.name),
                    name: member.property.name,
                    span: member.property.span,
                    is_forward_reference,
                });
            }
        }
        _ => {}
    }
    None
}

/// The initializer of the variable (`const`, `let` or `var`, exported or not)
/// that binds `name` in the file `consts` were collected from, or the part of
/// it that `name` is destructured from. Like ngtsc's partial evaluator, it
/// reads through `as const` and through a variable that names another one
/// (`const IMPORTS = BASE`).
fn variable_init<'a>(consts: &StringConsts<'a>, name: &str) -> Option<&'a Expression<'a>> {
    let mut name = name;
    // `const A = B; const B = A;` never ends.
    for _ in 0..1_000 {
        // A variable of a function or block around the class comes first.
        match consts.scope().initializer(name)?.get_inner_expression() {
            Expression::Identifier(id) => name = id.name.as_str(),
            init => return Some(init),
        }
    }
    None
}

/// The `encapsulation` ngtsc reads (`resolveEnumValue`). For a value that isn't
/// a member of `@angular/core`'s enum, which [`component_errors`] reports, it's
/// the member it is written as, as in ngtsc's local compilation
/// (`resolveEncapsulationEnumValueLocally`).
fn extract_encapsulation<'a>(
    expr: &'a Expression<'a>,
    consts: &StringConsts<'a>,
) -> ViewEncapsulation {
    match evaluate_core_enum(expr, "ViewEncapsulation", consts)
        .unwrap_or_else(|_| written_member(expr))
    {
        "None" => ViewEncapsulation::None,
        "ShadowDom" => ViewEncapsulation::ShadowDom,
        "ExperimentalIsolatedShadowDom" => ViewEncapsulation::ExperimentalIsolatedShadowDom,
        _ => ViewEncapsulation::Emulated,
    }
}

/// The `changeDetection` ngtsc reads (`resolveEnumValue`), or the member it is
/// written as (see [`extract_encapsulation`]).
fn extract_change_detection<'a>(
    expr: &'a Expression<'a>,
    consts: &StringConsts<'a>,
) -> Option<ChangeDetectionStrategy> {
    let strategy = match evaluate_core_enum(expr, "ChangeDetectionStrategy", consts)
        .unwrap_or_else(|_| written_member(expr))
    {
        "OnPush" => ChangeDetectionStrategy::OnPush,
        "Eager" => ChangeDetectionStrategy::Eager,
        // `Default` (value 1) is the pre-v22 spelling of `Eager`. Keep it
        // distinct so partial emit can preserve the author's exact member
        // for older Angular targets that lack `Eager`.
        "Default" => ChangeDetectionStrategy::Default,
        _ => return None,
    };
    Some(strategy)
}

/// `Member` of `Enum.Member`.
fn written_member<'e>(expr: &'e Expression<'_>) -> &'e str {
    match expr {
        Expression::StaticMemberExpression(member) => member.property.name.as_str(),
        _ => "",
    }
}

/// What ngtsc's component handler finds wrong with the fields it reads after
/// `extractDirectiveMetadata`.
#[derive(Default)]
pub struct ComponentErrors<'a> {
    pub(crate) errors: std::vec::Vec<OxcDiagnostic>,
    /// Whether ngtsc has no analysis of the component, or a poisoned one: it
    /// checks nothing more about it, nor about its template.
    pub(crate) stops: bool,
    /// Whether ngtsc throws one of the errors, so it reads no more of the class.
    pub(crate) is_fatal: bool,
    /// The classes `imports` names, for the checks that come after.
    pub(crate) imports: LocalImports<'a>,
}

impl ComponentErrors<'_> {
    /// An error ngtsc throws: the ones before it are lost.
    fn fatal(error: impl Into<OxcDiagnostic>) -> Self {
        Self { errors: vec![error.into()], stops: true, is_fatal: true, ..Self::default() }
    }
}

/// The markers of an `interpolation`, an array of two strings.
fn interpolation_markers<'v>(value: &'v Value<'_>) -> Option<InterpolationMarkers<'v>> {
    let Value::Array(markers) = value else { return None };
    let [start, end] = markers.as_slice() else { return None };
    Some(InterpolationMarkers { start: start.as_str()?, end: end.as_str()? })
}

/// The errors of ngtsc's component handler for the fields it reads after
/// `extractDirectiveMetadata`, in its order: `encapsulation`,
/// `changeDetection`, `imports`, `schemas`, the template, the style URLs, the
/// selector of a shadow DOM component and `styles`.
pub fn component_errors<'a>(
    class: &'a Class<'a>,
    consts: &StringConsts<'a>,
    angular_version: Option<AngularVersion>,
) -> ComponentErrors<'a> {
    let Some(decorator) = find_component_decorator(&class.decorators, consts) else {
        return ComponentErrors::default();
    };
    let missing_template = || {
        let message = if angular_version.is_none_or(|v| v.names_template_fields()) {
            "@Component is missing a template. Add either a `template` or `templateUrl`"
        } else {
            "component is missing a template"
        };
        ng_error(ErrorCode::ComponentMissingTemplate, message).with_label(decorator.span)
    };
    let Some(config) = crate::directive::class_decorator_config(decorator) else {
        let errors = vec![missing_template()];
        return ComponentErrors { errors, stops: true, ..ComponentErrors::default() };
    };
    let property = |name: &str| config_property(config, name);
    let wrong_type = |expr: &'a Expression<'a>, name: &str, message: &str, value: &Value<'a>| {
        let subject = format!("@Component.{name}");
        value_error(&subject, || message.to_string(), value, expr.span(), consts)
            .map(|error| error.traced(value, expr, &Evaluator::new(consts)))
    };
    let mut is_shadow_dom = false;
    for (name, of) in
        [("encapsulation", "ViewEncapsulation"), ("changeDetection", "ChangeDetectionStrategy")]
    {
        let Some(expr) = property(name) else { continue };
        match evaluate_core_enum(expr, of, consts) {
            Ok(member) => {
                is_shadow_dom |= matches!(member, "ShadowDom" | "ExperimentalIsolatedShadowDom");
            }
            Err(_) if consts.is_local() => {}
            Err(value) => {
                let message = format!("{name} must be a member of {of} enum from @angular/core");
                if let Some(error) = wrong_type(expr, name, &message, &value) {
                    return ComponentErrors::fatal(error);
                }
            }
        }
    }

    let mut found = ComponentErrors::default();
    // `standalone` has been checked to be a boolean.
    let is_standalone = match property("standalone") {
        Some(expr) => evaluate_boolean(expr, consts).unwrap_or(true),
        None => angular_version.is_none_or(|v| v.supports_implicit_standalone()),
    };
    let imports = ["imports", "deferredImports"]
        .into_iter()
        .find_map(|name| property(name).map(|expr| (name, expr)));
    if let Some((name, expr)) = imports {
        if is_standalone && consts.checks_only() {
            // Who has all files reads the lists itself.
        } else if is_standalone {
            (found.errors, found.imports) =
                component_import_errors(config, consts, angular_version);
        } else {
            let mut error = not_standalone_error(name).with_label(expr.span());
            if let Some(id) = &class.id {
                let hint = "Did you forget to add 'standalone: true' to this @Component?";
                error = error.and_label(id.span.label(hint));
            }
            found.errors.push(error);
        }
        found.stops = !found.errors.is_empty();
    }
    if let Some(expr) = property("schemas") {
        if !is_standalone {
            found.errors.push(not_standalone_error("schemas").with_label(expr.span()));
        } else if let Some(error) = schemas_error(expr, "Component", consts) {
            return ComponentErrors::fatal(error);
        }
    }

    let template_error = || -> Option<OxcDiagnostic> {
        if let Some(expr) = property("preserveWhitespaces")
            && let Err(value) = evaluate_boolean(expr, consts)
            && let message = "preserveWhitespaces must be a boolean"
            && let Some(error) = wrong_type(expr, "preserveWhitespaces", message, &value)
        {
            return Some(error.into());
        }
        if let Some(expr) = property("interpolation") {
            let value = Evaluator::new(consts).evaluate(expr);
            let markers = interpolation_markers(&value);
            if markers.is_none() {
                let message = "interpolation must be an array with 2 elements of string type";
                let value = value.unread_part().unwrap_or(&value);
                if let Some(error) = wrong_type(expr, "interpolation", message, value) {
                    return Some(error.into());
                }
            }
            // ngtsc throws this instead of reporting it.
            if angular_version.is_some_and(|v| v.reads_interpolation_markers())
                && let Some(message) = markers.and_then(|markers| markers.error())
            {
                return Some(OxcDiagnostic::error(message).with_label(expr.span()));
            }
        }
        let (name, expr) = match (property("templateUrl"), property("template")) {
            (Some(expr), _) => ("templateUrl", expr),
            (None, Some(expr)) => ("template", expr),
            (None, None) => return Some(missing_template()),
        };
        // The value of a literal needs no check.
        if matches!(expr, Expression::StringLiteral(_))
            || matches!(expr, Expression::TemplateLiteral(tpl) if tpl.expressions.is_empty())
        {
            return None;
        }
        match Evaluator::new(consts).evaluate(expr) {
            Value::String(_) => None,
            value => {
                wrong_type(expr, name, &format!("{name} must be a string"), &value).map(Into::into)
            }
        }
    };
    if let Some(error) = template_error() {
        if angular_version.is_some_and(|v| !v.recovers_from_template_errors()) {
            return ComponentErrors::fatal(error);
        }
        found.errors.push(error);
        found.stops = true;
    }

    let style_urls_error = match (property("styleUrls"), property("styleUrl")) {
        (Some(_), Some(expr)) => Some(FatalError::new(
            ErrorCode::ComponentInvalidStyleUrls,
            "@Component cannot define both `styleUrl` and `styleUrls`. \
             Use `styleUrl` if the component has one stylesheet, \
             or `styleUrls` if it has multiple",
            expr.span(),
        )),
        (Some(expr), None) => style_urls_error(expr, consts),
        (None, Some(expr)) => match Evaluator::new(consts).evaluate(expr) {
            Value::String(_) => None,
            value => wrong_type(expr, "styleUrl", "styleUrl must be a string", &value),
        },
        (None, None) => None,
    };
    if let Some(error) = style_urls_error {
        return ComponentErrors::fatal(error);
    }
    if is_shadow_dom
        && let Some(expr) = property("selector")
        && let Value::String(selector) = Evaluator::new(consts).evaluate(expr)
        && let Some(message) = custom_element_selector_error(&selector)
    {
        let error = ng_error(ErrorCode::ComponentInvalidShadowDomSelector, message);
        found.errors.push(error.with_label(expr.span()));
    }
    if let Some(error) = crate::directive::styles_error(class, consts) {
        return ComponentErrors::fatal(error);
    }
    found
}

fn not_standalone_error(field: &str) -> OxcDiagnostic {
    ng_error(
        ErrorCode::ComponentNotStandalone,
        format!("'{field}' is only valid on a component that is standalone."),
    )
}

/// ngtsc's `checkCustomElementSelectorForErrors`: why the element of a shadow
/// DOM component can't be a custom element. A selector with a class or an
/// attribute isn't checked.
fn custom_element_selector_error(selector: &str) -> Option<&'static str> {
    if selector.contains('.') || (selector.contains('[') && selector.contains(']')) {
        return None;
    }
    if !selector.starts_with(|c: char| c.is_ascii_lowercase()) {
        Some("Selector of a ShadowDom-encapsulated component must start with a lower case letter.")
    } else if selector.contains(|c: char| c.is_ascii_uppercase()) {
        Some("Selector of a ShadowDom-encapsulated component must all be in lower case.")
    } else if !selector.contains('-') {
        Some("Selector of a component that uses ViewEncapsulation.ShadowDom must contain a hyphen.")
    } else {
        None
    }
}

/// The error of ngtsc's `extractStyleUrlsFromExpression` for `styleUrls`: the
/// first entry of an array literal that isn't a string, or any other value that
/// isn't an array of strings.
fn style_urls_error<'a>(expr: &'a Expression<'a>, consts: &StringConsts<'a>) -> Option<FatalError> {
    let evaluator = Evaluator::new(consts);
    let error = |expr: &'a Expression<'a>, message: &str, value: &Value<'a>| {
        value_error("@Component.styleUrls", || message.to_string(), value, expr.span(), consts)
            .map(|error| error.traced(value, expr, &evaluator))
    };
    let Expression::ArrayExpression(array) = expr else {
        let whole = evaluator.evaluate(expr);
        let mut value = &whole;
        if let Value::Array(entries) = &whole {
            let is_wrong = |entry: &Value<'a>| entry.is_known() && entry.as_str().is_none();
            // With a wrong entry, the value is wrong whatever the unread ones are.
            if !entries.iter().any(is_wrong) {
                value = entries.iter().find(|entry| !entry.is_known())?;
            }
        }
        return error(expr, "styleUrls must be an array of strings", value);
    };
    array.elements.iter().find_map(|element| {
        if let ArrayExpressionElement::SpreadElement(spread) = element {
            return style_urls_error(&spread.argument, consts);
        }
        let element = element.as_expression()?;
        match evaluator.evaluate(element) {
            Value::String(_) => None,
            value => error(element, "styleUrl must be a string", &value),
        }
    })
}

/// Extract host metadata from a host expression.
///
/// Reference: packages/compiler/src/render3/view/compiler.ts:560-604
fn extract_host_metadata<'a>(
    allocator: &'a Allocator,
    expr: &'a Expression<'a>,
    source_text: Option<&'a str>,
    consts: &StringConsts<'a>,
) -> Option<HostMetadata<'a>> {
    // An unusable host is reported by `decorator_io_errors`.
    let entries =
        crate::directive::evaluate_host_metadata(allocator, expr, "Component", consts).ok()?;

    let mut host = HostMetadata::new(allocator);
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

/// Extract host directives from a `hostDirectives` expression, read through
/// the evaluator like ngtsc's `extractHostDirectives` (see
/// [`crate::directive::evaluate_host_directives`]).
fn extract_host_directives<'a>(
    allocator: &'a Allocator,
    expr: &'a Expression<'a>,
    import_map: &ImportMap<'a>,
    consts: &StringConsts<'a>,
) -> Vec<'a, HostDirectiveMetadata<'a>> {
    let entries = evaluate_host_directives(allocator, expr, consts);
    let mut result = Vec::with_capacity_in(entries.len(), &allocator);
    for entry in entries {
        let has_mapping_keys = entry.has_mapping_keys();
        let mut meta = HostDirectiveMetadata::new(allocator, entry.name);
        meta.members.extend(entry.members);
        meta.name_in_file = entry.name_in_file;
        if let Some(module) = entry.module {
            meta.source_module = Some(module);
        } else if let Some(namespace) = entry.namespace {
            // `ns.X`: the export `X` of the namespace import's module. The
            // export name is never looked up in the import map, where it may
            // name an unrelated import.
            meta.namespace = Some(namespace);
            meta.source_module = import_map
                .get(&namespace)
                .filter(|info| !info.is_named_import)
                .map(|info| info.source_module);
        } else if let Some(import_info) = import_map.get(&entry.name) {
            // An imported class is referenced by its export name: `H` for
            // `import { H as P }`, `default` for a default import, `s-dir`
            // for `import { "s-dir" as SDir }`.
            meta.source_module = Some(import_info.source_module);
            meta.export_name = import_info.string_export_name.or(import_info.imported_name);
        }
        meta.is_forward_reference = entry.is_forward_reference;
        meta.has_mapping_keys = has_mapping_keys;
        if let Some(inputs) = entry.inputs {
            meta.inputs = inputs;
        }
        if let Some(outputs) = entry.outputs {
            meta.outputs = outputs;
        }
        result.push(meta);
    }
    result
}

/// Extract constructor dependencies from a class.
///
/// Returns:
/// - `Some(deps)`: Constructor found OR no constructor but no superclass (use simple factory)
/// - `None`: No constructor AND has superclass (use inherited factory pattern)
///
/// This distinction is important because Angular handles these cases differently:
/// - `Some([])` (empty vec) = No deps needed → Generate `new Class()`
/// - `None` = Must inherit from parent → Generate `ɵɵgetInheritedFactory` IIFE pattern
///
/// The logic matches Angular's `getConstructorDependencies` in `di.ts`:
/// ```typescript
/// if (ctorParams === null) {
///   if (reflector.hasBaseClass(clazz)) {
///     return null;  // use inherited factory
///   } else {
///     ctorParams = [];  // use simple factory
///   }
/// }
/// ```
///
/// Handles parameter decorators like `@Inject()`, `@Optional()`, `@SkipSelf()`,
/// `@Self()`, `@Host()`, and `@Attribute()`.
///
/// Example:
/// ```typescript
/// @Component({ selector: 'app-root', template: '' })
/// class AppComponent {
///   constructor(
///     private broadcasterService: BroadcasterService,
///     @Inject(WINDOW) private win: Window,
///     @Optional() private optionalService?: OptionalService,
///   ) {}
/// }
/// ```
/// Returns: `Some(Vec)` containing R3DependencyMetadata for each parameter.
fn extract_constructor_deps<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    import_map: &ImportMap<'a>,
    has_superclass: bool,
    consts: &StringConsts<'a>,
) -> Option<Vec<'a, R3DependencyMetadata<'a>>> {
    // Find the constructor method
    let constructor = crate::util::find_constructor(class);

    match constructor {
        Some(ctor) => {
            // Constructor found - extract parameters (may be empty)
            let mut deps = Vec::new_in(&allocator);
            let params = &ctor.value.params;
            for param in crate::util::ctor_params(params) {
                let dep = extract_param_dependency(allocator, class, param, import_map, consts);
                deps.push(dep);
            }

            Some(deps)
        }
        None => {
            // No constructor found
            // If class has a superclass, use inherited factory pattern (return None)
            // If class has no superclass, use simple factory with empty deps (return Some([]))
            // See: packages/compiler-cli/src/ngtsc/annotations/common/src/di.ts:47-52
            if has_superclass { None } else { Some(Vec::new_in(&allocator)) }
        }
    }
}

/// Extract dependency metadata from a single constructor parameter.
///
/// The `import_map` is used to look up the source module of the token,
/// enabling proper tracking of import origins for constructor dependencies.
/// Only Angular's parameter decorators count, imported from `@angular/core`
/// (see [`crate::directive::angular_param_decorator`]).
fn extract_param_dependency<'a>(
    allocator: &'a Allocator,
    class: &Class<'a>,
    param: crate::util::CtorParam<'a, 'a>,
    import_map: &ImportMap<'a>,
    consts: &StringConsts<'a>,
) -> R3DependencyMetadata<'a> {
    let decorators = ParamDecorators::read(param.decorators, Some(consts));
    let source_text = consts.program().map(|program| program.source_text);

    // `@Inject(token)` / `@Attribute(name)`: the token is the expression as written. A name
    // (`TOKEN`, `ns.TOKEN`) goes on below, to be looked up in the imports.
    let from_decorator = decorators.token.is_some();
    let token_name = match decorators.token {
        Some(token) => extract_token_name(allocator, token, source_text),
        None => extract_param_token(allocator, param, source_text),
    };
    let token_expr = match (&token_name, decorators.token) {
        (None, Some(token)) => convert_oxc_expression(allocator, token, source_text)
            .map(|expr| &*allocator.alloc(expr)),
        _ => None,
    };
    let (token, member_path) = token_name.map_or((None, &[][..]), |(t, m)| (Some(t), m));

    // A type names no value when it is a class type parameter (even one named like an
    // import), an interface, a type alias or a `const enum`, of this file or of one the
    // cross-file analysis followed, or a type-only import (ngtsc's `typeToValue` in
    // reflection/src/type_to_value.ts).
    let import_info = token.as_ref().and_then(|name| import_map.get(name));
    let type_path: Option<std::vec::Vec<Ident<'a>>> = token
        .filter(|_| !from_decorator)
        .map(|name| std::iter::once(name).chain(member_path.iter().copied()).collect());
    let names_no_value = type_path.as_ref().is_some_and(|path| {
        path.len() == 1 && crate::class_metadata::type_param_names_of(class).contains(&path[0])
            || consts.type_names_no_value(path, class, import_info.is_some())
    });

    // Build the dependency metadata
    let mut dep = match (&token, import_info) {
        (None, _) => R3DependencyMetadata { token_expr, ..R3DependencyMetadata::invalid() },
        // Type-only imports (`import type { X }` / `import { type X }`) are erased at
        // runtime and cannot be used as DI tokens either. The whole factory must collapse
        // to `ɵɵinvalidFactory()`. See issue #288.
        (Some(_), info) if names_no_value || info.is_some_and(|info| info.is_type_only) => {
            R3DependencyMetadata::type_only_invalid()
        }
        (Some(token_name), None) => {
            let mut d = R3DependencyMetadata::new(*token_name);
            d.token_member_path = member_path;
            d
        }
        (Some(token_name), Some(import_info)) => {
            let mut d = R3DependencyMetadata::new(*token_name);
            d.token_source_module = Some(import_info.source_module);
            d.token_member_path = member_path;
            d.token_is_namespace_import = !member_path.is_empty() && !import_info.is_named_import;
            // Carry the exported name so namespaced refs (`i1.X`) use the export
            // name, not the local alias, for aliased imports.
            d.token_imported_name = import_info.imported_name;
            // Type-annotation tokens use namespace imports (`i1.X`). Like ngtsc,
            // an `@Inject(TOKEN)` token keeps the expression as written and a
            // default import keeps its local name; import elision keeps both.
            // So does a type written through its own import.
            d.has_named_import = from_decorator
                || import_info.is_default_import
                || type_path.is_some_and(|path| consts.reuses_import(&path, class));
            d
        }
    };

    dep.is_attribute = decorators.attribute.is_some();
    dep.attribute_name = decorators.attribute_name();
    dep.optional = decorators.optional;
    dep.skip_self = decorators.skip_self;
    dep.self_ = decorators.self_;
    dep.host = decorators.host;

    dep
}

/// The name an `@Inject` or `@Attribute` argument is, and the members read off
/// it (`TOKEN.a.b` → `TOKEN`, `[a, b]`). `None` for any other expression, and
/// for a read of an ambient `const enum`, which TypeScript inlines (see
/// `ambient_enum_reads`).
fn extract_token_name<'a>(
    allocator: &'a Allocator,
    mut expr: &'a Expression<'a>,
    source_text: Option<&str>,
) -> Option<(Ident<'a>, &'a [Ident<'a>])> {
    let span = oxc_span::GetSpan::span(expr);
    if source_text.is_some_and(|source| {
        crate::component::signal_debug_name::inlined_const_enum(source, span).is_some()
    }) {
        return None;
    }
    let mut members = std::vec::Vec::new();
    while let Expression::StaticMemberExpression(member) = expr {
        members.push(member.property.name);
        expr = &member.object;
    }
    let Expression::Identifier(id) = expr else { return None };
    members.reverse();
    Some(token_path(allocator, id, &members, source_text))
}

/// `id` with the `members` read off it, as a name and members: `Svc` is
/// `(NS, [Svc])` when another body of the namespace `NS` exports it (see
/// `merged_namespaces`).
fn token_path<'a>(
    allocator: &'a Allocator,
    id: &IdentifierReference<'a>,
    members: &[Ident<'a>],
    source_text: Option<&str>,
) -> (Ident<'a>, &'a [Ident<'a>]) {
    let namespace = source_text
        .and_then(|source| crate::component::signal_debug_name::namespace_of_read(source, id.span));
    match namespace {
        Some(namespace) => (
            Ident::from(allocator.alloc_str(&namespace)),
            allocator.alloc_slice_copy(&[&[id.name], members].concat()),
        ),
        None => (id.name, allocator.alloc_slice_copy(members)),
    }
}

/// Extract the injection token from a parameter's type annotation: its
/// leftmost name and the members read off it (`ns.one.One` → `ns`, `[one, One]`).
fn extract_param_token<'a>(
    allocator: &'a Allocator,
    param: crate::util::CtorParam<'a, 'a>,
    source_text: Option<&str>,
) -> Option<(Ident<'a>, &'a [Ident<'a>])> {
    // `SomeClass`, or a qualified `ns.SomeClass`. Any other type (a primitive, `this`,
    // `(SomeClass)`) gives no token: an invalid dependency.
    let type_ref =
        crate::class_metadata::param_type_reference(&param.type_annotation?.type_annotation)?;
    let path = crate::class_metadata::entity_path(&type_ref.type_name)?;
    let root = type_ref.type_name.get_identifier_reference()?;
    Some(token_path(allocator, root, &path[1..], source_text))
}

// =============================================================================
// Decorator Span Collection for Removal
// =============================================================================

/// Collect the spans of Angular's constructor parameter decorators.
///
/// Parameter decorators like `@Optional()`, `@Inject()`, `@Host()`, `@Self()`,
/// `@SkipSelf()`, and `@Attribute()` need to be removed from the output since
/// their metadata is extracted into the factory function's inject flags.
/// Like ngtsc, all that are imported from `@angular/core` count, and only
/// those (under any alias or through a namespace import, see
/// [`crate::directive::is_angular_core_decorator`]); another module's is left
/// in place.
///
/// These spans are used by `transform.rs` to remove the decorators from the
/// source text during transformation (see [`collect_angular_decorator_spans`]).
fn collect_constructor_decorator_spans(
    class: &Class<'_>,
    consts: &StringConsts<'_>,
    spans: &mut std::vec::Vec<Span>,
) {
    for_each_constructor_param_decorator(class, |decorator| {
        if crate::directive::is_angular_core_decorator(decorator, Some(consts)) {
            spans.push(decorator.span);
        }
    });
}

/// Collect the spans of every constructor parameter decorator, Angular's or
/// not. JIT output removes them all: Angular's go into `ctorParameters`, the
/// rest into the class's `__decorate` call as `__param(...)`.
pub fn collect_all_constructor_decorator_spans(class: &Class<'_>, spans: &mut std::vec::Vec<Span>) {
    for_each_constructor_param_decorator(class, |decorator| spans.push(decorator.span));
}

/// Call `f` with each decorator on the constructor's parameters, in order.
fn for_each_constructor_param_decorator<'a>(
    class: &'a Class<'a>,
    mut f: impl FnMut(&'a Decorator<'a>),
) {
    let constructor = crate::util::find_constructor(class);
    for param in
        constructor.into_iter().flat_map(|ctor| crate::util::ctor_params(&ctor.value.params))
    {
        param.decorators.iter().for_each(&mut f);
    }
}

/// Collect the spans of the Angular decorators ngtsc removes from the members
/// and constructor parameters of every class it compiles, whatever its class
/// decorator is (`_stripAngularDecorators` in transform/src/transform.ts). A
/// decorator on another method's parameter stays.
pub fn collect_angular_decorator_spans(
    class: &Class<'_>,
    consts: &StringConsts<'_>,
    spans: &mut std::vec::Vec<Span>,
) {
    collect_constructor_decorator_spans(class, consts, spans);
    collect_member_decorator_spans(class, consts, spans);
}

/// Collect all Angular decorator spans from class members (properties, methods, accessors).
///
/// Member decorators like `@Input()`, `@Output()`, `@HostBinding()`, `@HostListener()`,
/// `@ViewChild()`, `@ViewChildren()`, `@ContentChild()`, and `@ContentChildren()` need
/// to be removed from the output since their metadata is compiled into the definition.
/// Like ngtsc, all that are imported from `@angular/core` count (under any alias or
/// through a namespace import, see [`crate::directive::is_angular_core_decorator`]),
/// `@Optional()` on a property too, which means nothing: it would be lowered to a
/// property of the prototype that the class can't write. A same-named decorator from
/// another module is left in place.
///
/// These spans are used by `transform.rs` to remove the decorators from the
/// source text during transformation (see [`collect_angular_decorator_spans`]).
fn collect_member_decorator_spans(
    class: &Class<'_>,
    consts: &StringConsts<'_>,
    spans: &mut std::vec::Vec<Span>,
) {
    for element in &class.body.body {
        let decorators = match element {
            ClassElement::PropertyDefinition(prop) => &prop.decorators,
            ClassElement::MethodDefinition(method) => {
                // Skip constructor - it's handled separately
                if method.kind == MethodDefinitionKind::Constructor {
                    continue;
                }
                &method.decorators
            }
            ClassElement::AccessorProperty(accessor) => &accessor.decorators,
            _ => continue,
        };

        for decorator in decorators {
            if crate::directive::is_angular_core_decorator(decorator, Some(consts)) {
                spans.push(decorator.span);
            }
        }
    }
}

/// Collect ALL decorator spans from class members (properties, methods, accessors),
/// regardless of whether they are Angular-specific or not.
///
/// This is used when lowering a class that has Angular decorators: since the class
/// declaration is converted to a class expression, ALL member decorators must be
/// removed (decorators are not valid on class expressions in TypeScript).
pub fn collect_all_member_decorator_spans(class: &Class<'_>, spans: &mut std::vec::Vec<Span>) {
    for element in &class.body.body {
        let decorators = match element {
            ClassElement::PropertyDefinition(prop) => &prop.decorators,
            ClassElement::MethodDefinition(method) => {
                // Skip constructor - it's handled separately
                if method.kind == MethodDefinitionKind::Constructor {
                    continue;
                }
                let params = crate::util::ctor_params(&method.value.params);
                spans.extend(params.flat_map(|param| param.decorators).map(|d| d.span));
                &method.decorators
            }
            ClassElement::AccessorProperty(accessor) => &accessor.decorators,
            _ => continue,
        };

        for decorator in decorators {
            spans.push(decorator.span);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::component::transform::build_import_map;
    use oxc_ast::ast::{Declaration, ExportDefaultDeclarationKind, Statement};
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    /// Helper function to parse TypeScript code and extract component metadata
    /// from the first @Component decorated class found.
    ///
    /// The callback receives the extracted metadata and can perform assertions.
    fn with_extracted_metadata<F>(code: &str, implicit_standalone: bool, callback: F)
    where
        F: FnOnce(Option<&ComponentMetadata<'_>>),
    {
        let allocator = Allocator::default();
        let source_type = SourceType::tsx();
        let parser_ret = Parser::new(&allocator, code, source_type).parse();

        // Build import map from the program body
        let import_map = build_import_map(&allocator, &parser_ret.program.body, None);
        let consts = crate::directive::collect_string_consts(&allocator, &parser_ret.program);

        // Find the first class declaration (handles plain, export default, and export named)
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
                if let Some(metadata) = extract_component_metadata(
                    &allocator,
                    class,
                    implicit_standalone,
                    &import_map,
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
    fn assert_metadata<F>(code: &str, callback: F)
    where
        F: FnOnce(&ComponentMetadata<'_>),
    {
        with_extracted_metadata(code, true, |meta| {
            let meta = meta.expect("Expected to find @Component metadata");
            callback(meta);
        });
    }

    /// Shorthand for tests that expect no metadata to be found.
    fn assert_no_metadata(code: &str) {
        with_extracted_metadata(code, true, |meta| {
            assert!(meta.is_none(), "Expected no @Component metadata to be found");
        });
    }

    // =========================================================================
    // Basic extraction tests
    // =========================================================================

    #[test]
    fn test_extract_selector() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({ selector: 'app-test' })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.selector.as_ref().unwrap().as_str(), "app-test");
        });
    }

    #[test]
    fn test_extract_selector_with_attribute() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({ selector: '[appDirective]' })
            class TestDirective {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.selector.as_ref().unwrap().as_str(), "[appDirective]");
        });
    }

    #[test]
    fn test_extract_empty_selector_falls_back_to_default() {
        // ngtsc maps `selector: ''` to the default selector ('ng-component'),
        // same as a missing selector. Storing None lets every emit path
        // (ɵcmp selectors, partial ɵɵngDeclareComponent, .d.ts) apply that
        // default. See https://github.com/voidzero-dev/oxc-angular-compiler/issues/514
        let code = r#"
            import {Component} from '@angular/core';
            @Component({ selector: '', template: '' })
            class EmptySelectorComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert!(meta.selector.is_none(), "Empty selector should normalize to None");
        });
    }

    #[test]
    fn test_extract_class_name() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({ selector: 'my-component' })
            class MyAwesomeComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.class_name.as_str(), "MyAwesomeComponent");
        });
    }

    // =========================================================================
    // Template extraction tests
    // =========================================================================

    #[test]
    fn test_extract_inline_template() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '<h1>Hello World</h1>'
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.template.as_ref().unwrap().as_str(), "<h1>Hello World</h1>");
            assert!(meta.template_url.is_none());
        });
    }

    #[test]
    fn test_extract_template_url() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                templateUrl: './test.component.html'
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert!(meta.template.is_none());
            assert_eq!(meta.template_url.as_ref().unwrap().as_str(), "./test.component.html");
        });
    }

    #[test]
    fn test_extract_template_with_backticks() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: `
                    <div>
                        <span>Multi-line template</span>
                    </div>
                `
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert!(meta.template.is_some());
            let template = meta.template.as_ref().unwrap();
            assert!(template.contains("Multi-line template"));
        });
    }

    // =========================================================================
    // Standalone tests
    // =========================================================================

    #[test]
    fn test_extract_standalone_true() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                standalone: true
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert!(meta.standalone);
        });
    }

    #[test]
    fn test_extract_standalone_false() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                standalone: false
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert!(!meta.standalone);
        });
    }

    #[test]
    fn test_standalone_defaults_to_implicit_value_true() {
        // When standalone is not specified, it should use the implicit value
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {}
        "#;
        // Test with implicit_standalone=true
        with_extracted_metadata(code, true, |meta| {
            let meta = meta.unwrap();
            assert!(meta.standalone);
        });
    }

    #[test]
    fn test_standalone_defaults_to_implicit_value_false() {
        // When standalone is not specified, it should use the implicit value
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {}
        "#;
        // Test with implicit_standalone=false
        with_extracted_metadata(code, false, |meta| {
            let meta = meta.unwrap();
            assert!(!meta.standalone);
        });
    }

    // =========================================================================
    // Encapsulation tests
    // =========================================================================

    #[test]
    fn test_extract_encapsulation_none() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                encapsulation: ViewEncapsulation.None
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.encapsulation, ViewEncapsulation::None);
        });
    }

    #[test]
    fn test_extract_encapsulation_shadow_dom() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                encapsulation: ViewEncapsulation.ShadowDom
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.encapsulation, ViewEncapsulation::ShadowDom);
        });
    }

    #[test]
    fn test_extract_encapsulation_emulated() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                encapsulation: ViewEncapsulation.Emulated
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.encapsulation, ViewEncapsulation::Emulated);
        });
    }

    /// ngtsc's `resolveEnumValue` takes a member of the enum only, not its value.
    #[test]
    fn test_numeric_enum_values_are_errors() {
        for (field, of) in [
            ("encapsulation: 2", "encapsulation must be a member of ViewEncapsulation"),
            ("encapsulation: 3", "encapsulation must be a member of ViewEncapsulation"),
            ("changeDetection: 1", "changeDetection must be a member of ChangeDetectionStrategy"),
        ] {
            let code = format!(
                "import {{Component}} from '@angular/core';
                 @Component({{ selector: 'app-test', template: '', {field} }})
                 class TestComponent {{}}"
            );
            let allocator = Allocator::default();
            let program = Parser::new(&allocator, &code, SourceType::ts()).parse().program;
            let consts = crate::directive::collect_string_consts(&allocator, &program);
            let class = program
                .body
                .iter()
                .find_map(|stmt| match stmt {
                    Statement::ClassDeclaration(class) => Some(class),
                    _ => None,
                })
                .unwrap();
            let errors = component_errors(class, &consts, None).errors;
            let [error] = errors.as_slice() else { panic!("{errors:?}") };
            assert_eq!(
                error.message,
                format!("{of} enum from @angular/core Value is of type 'number'.")
            );
            assert_eq!(error.code.to_string(), "NG1010");
        }
    }

    /// Before `ChangeDetectionStrategy.Eager` and `ViewEncapsulation.ExperimentalIsolatedShadowDom`
    /// they are `undefined`.
    #[test]
    fn test_enum_members_that_a_version_lacks_are_errors() {
        let code =
            "import {ChangeDetectionStrategy, Component, ViewEncapsulation} from '@angular/core';
             @Component({
                 selector: 'app-test',
                 template: '',
                 encapsulation: ViewEncapsulation.ExperimentalIsolatedShadowDom,
                 changeDetection: ChangeDetectionStrategy.Eager
             })
             class TestComponent {}";
        let allocator = Allocator::default();
        let program = Parser::new(&allocator, code, SourceType::ts()).parse().program;
        let class = program.body.iter().find_map(|stmt| match stmt {
            Statement::ClassDeclaration(class) => Some(class),
            _ => None,
        });
        let errors = |version: &str| {
            let version = AngularVersion::parse(version);
            let consts = crate::directive::collect_string_consts(&allocator, &program)
                .with_angular_version(version);
            let errors = component_errors(class.unwrap(), &consts, version).errors;
            errors.iter().map(|error| error.message.to_string()).collect::<std::vec::Vec<_>>()
        };
        let error =
            |of: &str| vec![format!("{of} enum from @angular/core Value is of type 'undefined'.")];
        let no_encapsulation = error("encapsulation must be a member of ViewEncapsulation");
        let no_strategy = error("changeDetection must be a member of ChangeDetectionStrategy");
        assert_eq!(errors("20.3.36"), no_encapsulation);
        assert_eq!(errors("21.0.0-rc.1"), no_encapsulation);
        assert_eq!(errors("21.0.0-rc.2"), no_strategy);
        assert_eq!(errors("21.2.0-next.1"), no_strategy);
        assert!(errors("21.2.0-next.2").is_empty());
    }

    #[test]
    fn test_encapsulation_defaults_to_emulated() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.encapsulation, ViewEncapsulation::Emulated);
        });
    }

    // =========================================================================
    // Change detection tests
    // =========================================================================

    #[test]
    fn test_extract_change_detection_on_push() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                changeDetection: ChangeDetectionStrategy.OnPush
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.change_detection, Some(ChangeDetectionStrategy::OnPush));
        });
    }

    #[test]
    fn test_extract_change_detection_default_is_distinct() {
        // `Default` (value 1) is the pre-v22 spelling of `Eager`. It is kept as
        // a distinct variant so partial emit can preserve the author's member.
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                changeDetection: ChangeDetectionStrategy.Default
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.change_detection, Some(ChangeDetectionStrategy::Default));
        });
    }

    #[test]
    fn test_change_detection_unspecified_is_none() {
        // When the decorator omits `changeDetection`, the metadata leaves it
        // `None` so the emitter applies the target version's default (OnPush in
        // v22+, Default/Eager before).
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.change_detection, None);
        });
    }

    // =========================================================================
    // Styles tests
    // =========================================================================

    #[test]
    fn test_extract_styles_array() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                styles: ['.host { display: block; }', ':host { color: red; }']
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.styles.len(), 2);
            assert_eq!(meta.styles[0].as_str(), ".host { display: block; }");
            assert_eq!(meta.styles[1].as_str(), ":host { color: red; }");
        });
    }

    #[test]
    fn test_extract_styles_single_string() {
        // Legacy support: styles can be a single string
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                styles: '.host { display: block; }'
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.styles.len(), 1);
            assert_eq!(meta.styles[0].as_str(), ".host { display: block; }");
        });
    }

    #[test]
    fn test_extract_style_urls() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                styleUrls: ['./test.component.css', './shared.css']
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.style_urls.len(), 2);
            assert_eq!(meta.style_urls[0].as_str(), "./test.component.css");
            assert_eq!(meta.style_urls[1].as_str(), "./shared.css");
        });
    }

    #[test]
    fn test_extract_style_url_single() {
        // styleUrl (singular) support
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                styleUrl: './test.component.css'
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.style_urls.len(), 1);
            assert_eq!(meta.style_urls[0].as_str(), "./test.component.css");
        });
    }

    // =========================================================================
    // Host metadata tests
    // =========================================================================

    #[test]
    fn test_extract_host_properties() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                host: {
                    '[class.active]': 'isActive',
                    '[attr.aria-label]': 'label'
                }
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            let host = meta.host.as_ref().unwrap();
            assert_eq!(host.properties.len(), 2);
        });
    }

    #[test]
    fn test_extract_host_listeners() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                host: {
                    '(click)': 'onClick()',
                    '(keydown.enter)': 'onEnter($event)'
                }
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            let host = meta.host.as_ref().unwrap();
            assert_eq!(host.listeners.len(), 2);
        });
    }

    #[test]
    fn test_extract_host_static_attributes() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                host: {
                    'role': 'button',
                    'tabindex': '0'
                }
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            let host = meta.host.as_ref().unwrap();
            assert_eq!(host.attributes.len(), 2);
        });
    }

    #[test]
    fn test_extract_host_class_attr() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                host: {
                    'class': 'btn btn-primary'
                }
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            let host = meta.host.as_ref().unwrap();
            assert_eq!(host.class_attr.as_ref().unwrap().as_str(), "btn btn-primary");
        });
    }

    #[test]
    fn test_extract_host_style_attr() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                host: {
                    'style': 'display: block; color: red;'
                }
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            let host = meta.host.as_ref().unwrap();
            assert_eq!(host.style_attr.as_ref().unwrap().as_str(), "display: block; color: red;");
        });
    }

    // =========================================================================
    // Imports tests
    // =========================================================================

    #[test]
    fn test_extract_imports() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                imports: [CommonModule, RouterModule, SharedModule]
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.imports.len(), 3);
            assert_eq!(meta.imports[0].as_str(), "CommonModule");
            assert_eq!(meta.imports[1].as_str(), "RouterModule");
            assert_eq!(meta.imports[2].as_str(), "SharedModule");
        });
    }

    // =========================================================================
    // Other metadata tests
    // =========================================================================

    #[test]
    fn test_extract_export_as() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                exportAs: 'myComponent'
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.export_as.len(), 1);
            assert_eq!(meta.export_as[0].as_str(), "myComponent");
        });
    }

    #[test]
    fn test_extract_export_as_multiple() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                exportAs: 'foo, bar, baz'
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.export_as.len(), 3);
            assert_eq!(meta.export_as[0].as_str(), "foo");
            assert_eq!(meta.export_as[1].as_str(), "bar");
            assert_eq!(meta.export_as[2].as_str(), "baz");
        });
    }

    #[test]
    fn test_extract_preserve_whitespaces_true() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                preserveWhitespaces: true
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.preserve_whitespaces, Some(true));
        });
    }

    #[test]
    fn test_extract_preserve_whitespaces_false() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                preserveWhitespaces: false
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.preserve_whitespaces, Some(false));
        });
    }

    #[test]
    fn test_preserve_whitespaces_unset() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.preserve_whitespaces, None);
        });
    }

    #[test]
    fn test_extract_schemas() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                schemas: [CUSTOM_ELEMENTS_SCHEMA, NO_ERRORS_SCHEMA]
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.schemas.len(), 2);
            assert_eq!(meta.schemas[0].as_str(), "CUSTOM_ELEMENTS_SCHEMA");
            assert_eq!(meta.schemas[1].as_str(), "NO_ERRORS_SCHEMA");
        });
    }

    // =========================================================================
    // Edge cases and special scenarios
    // =========================================================================

    #[test]
    fn test_no_component_decorator_returns_none() {
        let code = r#"
            class PlainClass {}
        "#;
        assert_no_metadata(code);
    }

    #[test]
    fn test_component_decorator_without_call_returns_none() {
        // @Component without () should not match
        let code = r#"
            @Component
            class TestComponent {}
        "#;
        assert_no_metadata(code);
    }

    #[test]
    fn test_empty_component_decorator() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({})
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert!(meta.selector.is_none());
            assert!(meta.template.is_none());
            assert_eq!(meta.class_name.as_str(), "TestComponent");
        });
    }

    #[test]
    fn test_exported_class() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({ selector: 'app-test', template: '' })
            export class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.selector.as_ref().unwrap().as_str(), "app-test");
        });
    }

    #[test]
    fn test_export_default_class() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({ selector: 'app-test', template: '' })
            export default class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.selector.as_ref().unwrap().as_str(), "app-test");
        });
    }

    #[test]
    fn test_namespaced_component_decorator() {
        // Handle ng.Component or core.Component
        let code = r#"
            import * as ng from '@angular/core';
            @ng.Component({ selector: 'app-test', template: '' })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.selector.as_ref().unwrap().as_str(), "app-test");
        });
    }

    #[test]
    fn test_full_component_decorator() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-complete',
                template: '<div>{{title}}</div>',
                styles: [':host { display: block; }'],
                standalone: true,
                encapsulation: ViewEncapsulation.None,
                changeDetection: ChangeDetectionStrategy.OnPush,
                host: {
                    'class': 'app-complete',
                    '[class.active]': 'isActive',
                    '(click)': 'onClick()'
                },
                imports: [CommonModule],
                exportAs: 'complete',
                preserveWhitespaces: true,
                schemas: [CUSTOM_ELEMENTS_SCHEMA]
            })
            class CompleteComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.selector.as_ref().unwrap().as_str(), "app-complete");
            assert_eq!(meta.template.as_ref().unwrap().as_str(), "<div>{{title}}</div>");
            assert_eq!(meta.styles.len(), 1);
            assert!(meta.standalone);
            assert_eq!(meta.encapsulation, ViewEncapsulation::None);
            assert_eq!(meta.change_detection, Some(ChangeDetectionStrategy::OnPush));
            assert!(meta.host.is_some());
            let host = meta.host.as_ref().unwrap();
            assert_eq!(host.class_attr.as_ref().unwrap().as_str(), "app-complete");
            assert_eq!(host.properties.len(), 1);
            assert_eq!(host.listeners.len(), 1);
            assert_eq!(meta.imports.len(), 1);
            assert_eq!(meta.export_as.len(), 1);
            assert_eq!(meta.export_as[0].as_str(), "complete");
            assert_eq!(meta.preserve_whitespaces, Some(true));
            assert_eq!(meta.schemas.len(), 1);
        });
    }

    // =========================================================================
    // Host directives tests
    // =========================================================================

    #[test]
    fn test_extract_host_directives_simple() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                hostDirectives: [TooltipDirective]
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.host_directives.len(), 1);
            assert_eq!(meta.host_directives[0].directive.as_str(), "TooltipDirective");
            assert!(!meta.host_directives[0].is_forward_reference);
            assert!(meta.host_directives[0].inputs.is_empty());
            assert!(meta.host_directives[0].outputs.is_empty());
        });
    }

    #[test]
    fn test_extract_host_directives_multiple() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                hostDirectives: [TooltipDirective, HighlightDirective, DragDropDirective]
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.host_directives.len(), 3);
            assert_eq!(meta.host_directives[0].directive.as_str(), "TooltipDirective");
            assert_eq!(meta.host_directives[1].directive.as_str(), "HighlightDirective");
            assert_eq!(meta.host_directives[2].directive.as_str(), "DragDropDirective");
        });
    }

    #[test]
    fn test_extract_host_directives_object_form() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                hostDirectives: [
                    { directive: ColorDirective }
                ]
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.host_directives.len(), 1);
            assert_eq!(meta.host_directives[0].directive.as_str(), "ColorDirective");
        });
    }

    #[test]
    fn test_extract_host_directives_with_input_mappings() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                hostDirectives: [
                    {
                        directive: ColorDirective,
                        inputs: ['color: bgColor']
                    }
                ]
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.host_directives.len(), 1);
            assert_eq!(meta.host_directives[0].directive.as_str(), "ColorDirective");
            assert_eq!(meta.host_directives[0].inputs.len(), 1);
            // ("bgColor", "color") - (public, internal)
            assert_eq!(meta.host_directives[0].inputs[0].0.as_str(), "bgColor");
            assert_eq!(meta.host_directives[0].inputs[0].1.as_str(), "color");
        });
    }

    #[test]
    fn test_extract_host_directives_with_output_mappings() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                hostDirectives: [
                    {
                        directive: ClickDirective,
                        outputs: ['clicked: trackClick']
                    }
                ]
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.host_directives.len(), 1);
            assert_eq!(meta.host_directives[0].outputs.len(), 1);
            assert_eq!(meta.host_directives[0].outputs[0].0.as_str(), "trackClick");
            assert_eq!(meta.host_directives[0].outputs[0].1.as_str(), "clicked");
        });
    }

    #[test]
    fn test_extract_host_directives_with_input_output_mappings() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                hostDirectives: [
                    {
                        directive: ResizableDirective,
                        inputs: ['minWidth: resizeMinWidth', 'maxWidth: resizeMaxWidth'],
                        outputs: ['resized: onResized']
                    }
                ]
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.host_directives.len(), 1);
            assert_eq!(meta.host_directives[0].inputs.len(), 2);
            assert_eq!(meta.host_directives[0].outputs.len(), 1);
        });
    }

    #[test]
    fn test_extract_host_directives_same_name_mapping() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                hostDirectives: [
                    {
                        directive: OpacityDirective,
                        inputs: ['opacity']
                    }
                ]
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.host_directives.len(), 1);
            assert_eq!(meta.host_directives[0].inputs.len(), 1);
            // Same name for both public and internal
            assert_eq!(meta.host_directives[0].inputs[0].0.as_str(), "opacity");
            assert_eq!(meta.host_directives[0].inputs[0].1.as_str(), "opacity");
        });
    }

    #[test]
    fn test_host_directives_tuple_mapping_is_rejected() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                hostDirectives: [
                    {
                        directive: ColorDirective,
                        inputs: [['color', 'bgColor']]
                    }
                ]
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            // ngtsc: "Failed to resolve @Directive.hostDirectives.ColorDirective.input at
            // position 0 to a string", so there is no metadata.
            assert!(meta.host_directives.is_empty());
        });
    }

    #[test]
    fn test_extract_host_directives_forward_ref() {
        let code = r#"
            import {Component, forwardRef} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                hostDirectives: [forwardRef(() => MyDirective)]
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.host_directives.len(), 1);
            assert_eq!(meta.host_directives[0].directive.as_str(), "MyDirective");
            assert!(meta.host_directives[0].is_forward_reference);
        });
    }

    #[test]
    fn test_extract_host_directives_forward_ref_in_object() {
        let code = r#"
            import {Component, forwardRef} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                hostDirectives: [
                    {
                        directive: forwardRef(() => MyDirective),
                        inputs: ['value']
                    }
                ]
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.host_directives.len(), 1);
            assert_eq!(meta.host_directives[0].directive.as_str(), "MyDirective");
            assert!(meta.host_directives[0].is_forward_reference);
            assert_eq!(meta.host_directives[0].inputs.len(), 1);
        });
    }

    #[test]
    fn test_extract_host_directives_empty() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                hostDirectives: []
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert!(meta.host_directives.is_empty());
        });
    }

    #[test]
    fn test_extract_host_directives_mixed() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                hostDirectives: [
                    AccessibilityDirective,
                    {
                        directive: AnimationDirective,
                        inputs: ['animation: animationType']
                    },
                    FocusDirective
                ]
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.host_directives.len(), 3);
            assert_eq!(meta.host_directives[0].directive.as_str(), "AccessibilityDirective");
            assert!(meta.host_directives[0].inputs.is_empty());

            assert_eq!(meta.host_directives[1].directive.as_str(), "AnimationDirective");
            assert_eq!(meta.host_directives[1].inputs.len(), 1);

            assert_eq!(meta.host_directives[2].directive.as_str(), "FocusDirective");
            assert!(meta.host_directives[2].inputs.is_empty());
        });
    }

    #[test]
    fn test_extract_host_directives_source_module_from_import() {
        // Test that host directive source_module is populated from imports
        let code = r#"
            import {Component} from '@angular/core';
            import { AriaDisableDirective } from "../a11y/aria-disable.directive";
            import { FocusDirective, HighlightDirective } from "@angular/cdk/a11y";

            @Component({
                selector: 'app-test',
                template: '',
                hostDirectives: [AriaDisableDirective, FocusDirective]
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.host_directives.len(), 2);

            // AriaDisableDirective from local path
            assert_eq!(meta.host_directives[0].directive.as_str(), "AriaDisableDirective");
            assert_eq!(
                meta.host_directives[0].source_module.as_ref().unwrap().as_str(),
                "../a11y/aria-disable.directive"
            );

            // FocusDirective from @angular/cdk/a11y
            assert_eq!(meta.host_directives[1].directive.as_str(), "FocusDirective");
            assert_eq!(
                meta.host_directives[1].source_module.as_ref().unwrap().as_str(),
                "@angular/cdk/a11y"
            );
        });
    }

    #[test]
    fn test_extract_host_directives_source_module_object_form() {
        // Test that source_module is populated in object form
        let code = r#"
            import {Component} from '@angular/core';
            import { ColorDirective } from "./directives/color";

            @Component({
                selector: 'app-test',
                template: '',
                hostDirectives: [
                    { directive: ColorDirective, inputs: ['color'] }
                ]
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.host_directives.len(), 1);
            assert_eq!(meta.host_directives[0].directive.as_str(), "ColorDirective");
            assert_eq!(
                meta.host_directives[0].source_module.as_ref().unwrap().as_str(),
                "./directives/color"
            );
        });
    }

    #[test]
    fn test_extract_host_directives_no_source_module_for_local() {
        // Test that local directives (not imported) have no source_module
        let code = r#"
            import {Component, Directive} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                hostDirectives: [LocalDirective]
            })
            class TestComponent {}

            @Directive({ selector: '[local]' })
            class LocalDirective {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.host_directives.len(), 1);
            assert_eq!(meta.host_directives[0].directive.as_str(), "LocalDirective");
            // Local directive should not have a source_module
            assert!(meta.host_directives[0].source_module.is_none());
        });
    }

    #[test]
    fn test_extract_host_directives_mixed_imported_and_local() {
        // Test mixed imported and local directives
        let code = r#"
            import {Component} from '@angular/core';
            import { ImportedDirective } from "@angular/library";

            @Component({
                selector: 'app-test',
                template: '',
                hostDirectives: [ImportedDirective, LocalDirective]
            })
            class TestComponent {}

            class LocalDirective {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.host_directives.len(), 2);

            // Imported directive should have source_module
            assert_eq!(meta.host_directives[0].directive.as_str(), "ImportedDirective");
            assert_eq!(
                meta.host_directives[0].source_module.as_ref().unwrap().as_str(),
                "@angular/library"
            );

            // Local directive should not have source_module
            assert_eq!(meta.host_directives[1].directive.as_str(), "LocalDirective");
            assert!(meta.host_directives[1].source_module.is_none());
        });
    }

    // =========================================================================
    // @HostBinding/@HostListener decorator extraction tests
    // =========================================================================

    #[test]
    fn test_extract_host_binding_decorator() {
        let code = r#"
            import {Component, HostBinding, HostListener} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                @HostBinding('class.active') isActive = false;
            }
        "#;
        assert_metadata(code, |meta| {
            let host = meta.host.as_ref().expect("Expected host metadata");
            assert_eq!(host.properties.len(), 1);
            // Keys are wrapped with brackets: "class.active" -> "[class.active]"
            assert_eq!(host.properties[0].0.as_str(), "[class.active]");
            assert_eq!(host.properties[0].1.as_str(), "this.isActive");
        });
    }

    #[test]
    fn test_extract_host_binding_without_name() {
        let code = r#"
            import {Component, HostBinding, HostListener} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                @HostBinding() title = 'Hello';
            }
        "#;
        assert_metadata(code, |meta| {
            let host = meta.host.as_ref().expect("Expected host metadata");
            assert_eq!(host.properties.len(), 1);
            // When no name is provided, uses the property name, wrapped in brackets
            assert_eq!(host.properties[0].0.as_str(), "[title]");
            assert_eq!(host.properties[0].1.as_str(), "this.title");
        });
    }

    #[test]
    fn test_extract_host_listener_decorator() {
        let code = r#"
            import {Component, HostBinding, HostListener} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                @HostListener('click') onClick() {}
            }
        "#;
        assert_metadata(code, |meta| {
            let host = meta.host.as_ref().expect("Expected host metadata");
            assert_eq!(host.listeners.len(), 1);
            // Keys are wrapped with parentheses: "click" -> "(click)"
            assert_eq!(host.listeners[0].0.as_str(), "(click)");
            // Method expression includes empty parens when no args
            assert_eq!(host.listeners[0].1.as_str(), "onClick()");
        });
    }

    #[test]
    fn test_extract_host_listener_with_args() {
        let code = r#"
            import {Component, HostBinding, HostListener} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                @HostListener('keydown', ['$event']) onKeyDown(event: KeyboardEvent) {}
            }
        "#;
        assert_metadata(code, |meta| {
            let host = meta.host.as_ref().expect("Expected host metadata");
            assert_eq!(host.listeners.len(), 1);
            // Keys are wrapped with parentheses
            assert_eq!(host.listeners[0].0.as_str(), "(keydown)");
            // Method expression includes args: "onKeyDown($event)"
            assert_eq!(host.listeners[0].1.as_str(), "onKeyDown($event)");
        });
    }

    #[test]
    fn test_extract_host_listener_with_multiple_args() {
        let code = r#"
            import {Component, HostBinding, HostListener} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                @HostListener('click', ['$event', '$event.target']) onClick(event: MouseEvent, target: Element) {}
            }
        "#;
        assert_metadata(code, |meta| {
            let host = meta.host.as_ref().expect("Expected host metadata");
            assert_eq!(host.listeners.len(), 1);
            // Keys are wrapped with parentheses
            assert_eq!(host.listeners[0].0.as_str(), "(click)");
            // Method expression includes all args (comma-separated, no spaces - matching Angular)
            assert_eq!(host.listeners[0].1.as_str(), "onClick($event,$event.target)");
        });
    }

    #[test]
    fn test_extract_multiple_host_decorators() {
        let code = r#"
            import {Component, HostBinding, HostListener} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                @HostBinding('class.active') isActive = false;
                @HostBinding('attr.aria-label') ariaLabel = 'test';
                @HostListener('click') onClick() {}
                @HostListener('mouseenter') onMouseEnter() {}
            }
        "#;
        assert_metadata(code, |meta| {
            let host = meta.host.as_ref().expect("Expected host metadata");
            assert_eq!(host.properties.len(), 2);
            assert_eq!(host.listeners.len(), 2);
        });
    }

    #[test]
    fn test_merge_host_decorators_with_host_property() {
        // Test that @HostBinding/@HostListener are merged with @Component({ host: {} })
        let code = r#"
            import {Component, HostBinding, HostListener} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                host: {
                    '[class.highlighted]': 'isHighlighted',
                    '(focus)': 'onFocus()'
                }
            })
            class TestComponent {
                @HostBinding('class.active') isActive = false;
                @HostListener('click') onClick() {}
            }
        "#;
        assert_metadata(code, |meta| {
            let host = meta.host.as_ref().expect("Expected host metadata");
            // Should have 2 properties: from host:{} and from @HostBinding
            assert_eq!(host.properties.len(), 2);
            // Should have 2 listeners: from host:{} and from @HostListener
            assert_eq!(host.listeners.len(), 2);
        });
    }

    #[test]
    fn test_host_binding_on_getter() {
        let code = r#"
            import {Component, HostBinding, HostListener} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                @HostBinding('style.color') get textColor() { return 'red'; }
            }
        "#;
        assert_metadata(code, |meta| {
            let host = meta.host.as_ref().expect("Expected host metadata");
            assert_eq!(host.properties.len(), 1);
            // Keys are wrapped with brackets
            assert_eq!(host.properties[0].0.as_str(), "[style.color]");
            assert_eq!(host.properties[0].1.as_str(), "this.textColor");
        });
    }

    #[test]
    fn test_no_host_decorators() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                normalProperty = 'value';
                normalMethod() {}
            }
        "#;
        assert_metadata(code, |meta| {
            // No host metadata should be created when there are no host bindings/listeners
            assert!(meta.host.is_none());
        });
    }

    // =========================================================================
    // Constructor dependency extraction tests
    // =========================================================================

    #[test]
    fn test_component_without_constructor_no_superclass() {
        // Component without constructor AND without superclass
        // -> should use simple factory (Some with empty deps)
        // See: packages/compiler-cli/src/ngtsc/annotations/common/src/di.ts:47-52
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            // No constructor but no superclass = simple factory with empty deps
            let deps =
                meta.constructor_deps.as_ref().expect("Should have Some([]) for simple factory");
            assert!(deps.is_empty(), "Should have empty deps vec");
            assert!(!meta.uses_inheritance, "Should not have inheritance");
        });
    }

    #[test]
    fn test_component_without_constructor_with_superclass() {
        // Component without constructor AND with superclass
        // -> should use inherited factory (None)
        // See: packages/compiler-cli/src/ngtsc/annotations/common/src/di.ts:47-52
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent extends BaseComponent {}
        "#;
        assert_metadata(code, |meta| {
            // No constructor but has superclass = inherited factory pattern
            assert!(meta.constructor_deps.is_none(), "Should be None for inherited factory");
            assert!(meta.uses_inheritance, "Should have inheritance");
        });
    }

    #[test]
    fn test_component_with_simple_constructor_deps() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-root',
                template: '<div></div>'
            })
            class AppComponent {
                constructor(
                    private broadcasterService: BroadcasterService,
                    private router: Router,
                    private ngZone: NgZone,
                ) {}
            }
        "#;
        assert_metadata(code, |meta| {
            let deps = meta.constructor_deps.as_ref().unwrap();
            assert_eq!(deps.len(), 3);

            // Check each dependency
            assert_eq!(deps[0].token.as_ref().unwrap().as_str(), "BroadcasterService");
            assert_eq!(deps[1].token.as_ref().unwrap().as_str(), "Router");
            assert_eq!(deps[2].token.as_ref().unwrap().as_str(), "NgZone");

            // All should have default flags
            for dep in deps {
                assert!(!dep.optional);
                assert!(!dep.skip_self);
                assert!(!dep.self_);
                assert!(!dep.host);
            }
        });
    }

    #[test]
    fn test_component_with_inject_decorator() {
        let code = r#"
            import {Component, Inject} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                constructor(
                    @Inject(WINDOW) private win: Window,
                    private normalService: NormalService,
                    @Inject(DOCUMENT) private document: Document,
                ) {}
            }
        "#;
        assert_metadata(code, |meta| {
            let deps = meta.constructor_deps.as_ref().unwrap();
            assert_eq!(deps.len(), 3);

            // First dep: @Inject(WINDOW) - token should be WINDOW, not Window
            assert_eq!(deps[0].token.as_ref().unwrap().as_str(), "WINDOW");

            // Second dep: no @Inject - token should be NormalService
            assert_eq!(deps[1].token.as_ref().unwrap().as_str(), "NormalService");

            // Third dep: @Inject(DOCUMENT) - token should be DOCUMENT, not Document
            assert_eq!(deps[2].token.as_ref().unwrap().as_str(), "DOCUMENT");
        });
    }

    #[test]
    fn test_component_with_optional_decorator() {
        let code = r#"
            import {Component, Optional} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                constructor(
                    @Optional() private optionalService?: OptionalService,
                ) {}
            }
        "#;
        assert_metadata(code, |meta| {
            let deps = meta.constructor_deps.as_ref().unwrap();
            assert_eq!(deps.len(), 1);
            let dep = &deps[0];
            assert!(dep.optional, "Should have optional flag");
            assert_eq!(dep.token.as_ref().unwrap().as_str(), "OptionalService");
        });
    }

    #[test]
    fn test_component_optional_with_nullable_type() {
        // Regression test for issue #285:
        // `@Optional() svc: MyService | null` is the canonical optional-DI pattern,
        // but the union with `null` previously caused token extraction to fail and
        // emit `ɵɵinvalidFactoryDep`, which throws at runtime.
        //
        // Angular's reference compiler filters out `null` literal type nodes from
        // the union; when exactly one type remains it becomes the token.
        let code = r#"
            import {Component, Optional} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                constructor(
                    @Optional() private svc: MyService | null,
                ) {}
            }
        "#;
        assert_metadata(code, |meta| {
            let deps = meta.constructor_deps.as_ref().unwrap();
            assert_eq!(deps.len(), 1);
            let dep = &deps[0];
            assert!(dep.optional, "Should have optional flag");
            assert_eq!(
                dep.token.as_ref().expect("token should resolve to MyService").as_str(),
                "MyService",
                "null should be filtered from the union, leaving MyService as the token",
            );
        });
    }

    #[test]
    fn test_component_nullable_type_without_decorator() {
        // Bare `svc: MyService | null` (no `@Optional()`) should also have its
        // token resolved to `MyService`. Token resolution is independent of
        // optionality — `@Optional()` only controls the inject flag.
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                constructor(
                    private svc: MyService | null,
                ) {}
            }
        "#;
        assert_metadata(code, |meta| {
            let deps = meta.constructor_deps.as_ref().unwrap();
            assert_eq!(deps.len(), 1);
            let dep = &deps[0];
            assert!(!dep.optional, "Should not have optional flag");
            assert_eq!(
                dep.token.as_ref().expect("token should resolve to MyService").as_str(),
                "MyService",
            );
        });
    }

    #[test]
    fn test_component_nullable_type_null_first() {
        // `null` can appear in either position of the union — both must be filtered.
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                constructor(
                    @Optional() private svc: null | MyService,
                ) {}
            }
        "#;
        assert_metadata(code, |meta| {
            let deps = meta.constructor_deps.as_ref().unwrap();
            let dep = &deps[0];
            assert_eq!(dep.token.as_ref().unwrap().as_str(), "MyService");
        });
    }

    /// `typeToValue` takes a type reference only, not one in parentheses:
    /// ngtsc reports NG2003 for both forms.
    #[test]
    fn test_component_parenthesized_type_is_no_token() {
        for written in ["(MyService | null)", "(MyService) | null"] {
            let code = format!(
                "import {{Component, Optional}} from '@angular/core';
                @Component({{ selector: 'app-test', template: '' }})
                class TestComponent {{ constructor(@Optional() private svc: {written}) {{}} }}"
            );
            assert_metadata(&code, |meta| {
                let deps = meta.constructor_deps.as_ref().unwrap();
                assert!(deps[0].token.is_none(), "{written}");
                assert!(deps[0].is_invalid(), "{written}");
            });
        }
    }

    #[test]
    fn test_component_with_skip_self_decorator() {
        let code = r#"
            import {Component, Optional, SkipSelf} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                constructor(
                    @Optional() @SkipSelf() private parentModule?: ParentModule,
                ) {}
            }
        "#;
        assert_metadata(code, |meta| {
            let deps = meta.constructor_deps.as_ref().unwrap();
            assert_eq!(deps.len(), 1);
            let dep = &deps[0];
            assert!(dep.optional, "Should have optional flag");
            assert!(dep.skip_self, "Should have skip_self flag");
            assert!(!dep.self_, "Should not have self_ flag");
            assert!(!dep.host, "Should not have host flag");
        });
    }

    #[test]
    fn test_component_with_self_and_host_decorators() {
        let code = r#"
            import {Component, Self, Host} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                constructor(
                    @Self() private selfService: SelfService,
                    @Host() private hostService: HostService,
                ) {}
            }
        "#;
        assert_metadata(code, |meta| {
            let deps = meta.constructor_deps.as_ref().unwrap();
            assert_eq!(deps.len(), 2);

            // First dep: @Self()
            assert!(deps[0].self_, "First dep should have self_ flag");
            assert!(!deps[0].host, "First dep should not have host flag");

            // Second dep: @Host()
            assert!(!deps[1].self_, "Second dep should not have self_ flag");
            assert!(deps[1].host, "Second dep should have host flag");
        });
    }

    #[test]
    fn test_component_with_combined_decorators() {
        let code = r#"
            import {Component, Optional, Inject} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                constructor(
                    @Optional() @Inject(TOKEN) private service: SomeService,
                ) {}
            }
        "#;
        assert_metadata(code, |meta| {
            let deps = meta.constructor_deps.as_ref().unwrap();
            assert_eq!(deps.len(), 1);
            let dep = &deps[0];
            assert!(dep.optional, "Should have optional flag");
            // Token should come from @Inject, not type annotation
            assert_eq!(dep.token.as_ref().unwrap().as_str(), "TOKEN");
        });
    }

    #[test]
    fn test_component_with_attribute_decorator() {
        let code = r#"
            import {Component, Attribute} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                constructor(
                    @Attribute('title') private title: string,
                ) {}
            }
        "#;
        assert_metadata(code, |meta| {
            let deps = meta.constructor_deps.as_ref().unwrap();
            assert_eq!(deps.len(), 1);
            let dep = &deps[0];
            // For @Attribute, the attribute_name should be set
            assert_eq!(dep.attribute_name.as_ref().unwrap().as_str(), "title");
        });
    }

    // =========================================================================
    // Declaration list emit mode tests
    // =========================================================================

    #[test]
    fn test_standalone_component_uses_direct_mode() {
        use super::super::metadata::DeclarationListEmitMode;

        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                standalone: true
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert!(meta.standalone);
            // Standalone components without raw imports use Direct mode
            assert_eq!(meta.declaration_list_emit_mode, DeclarationListEmitMode::Direct);
        });
    }

    #[test]
    fn test_non_standalone_component_uses_runtime_resolved_mode() {
        use super::super::metadata::DeclarationListEmitMode;

        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: '',
                standalone: false
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert!(!meta.standalone);
            // Non-standalone components use RuntimeResolved mode
            assert_eq!(meta.declaration_list_emit_mode, DeclarationListEmitMode::RuntimeResolved);
        });
    }

    #[test]
    fn test_implicit_non_standalone_uses_runtime_resolved_mode() {
        use super::super::metadata::DeclarationListEmitMode;

        // When implicit_standalone=false (Angular v18 and earlier behavior)
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {}
        "#;
        with_extracted_metadata(code, false, |meta| {
            let meta = meta.unwrap();
            assert!(!meta.standalone);
            // Implicitly non-standalone components use RuntimeResolved mode
            assert_eq!(meta.declaration_list_emit_mode, DeclarationListEmitMode::RuntimeResolved);
        });
    }

    #[test]
    fn test_implicit_standalone_uses_direct_mode() {
        use super::super::metadata::DeclarationListEmitMode;

        // When implicit_standalone=true (Angular v19+ behavior)
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {}
        "#;
        with_extracted_metadata(code, true, |meta| {
            let meta = meta.unwrap();
            assert!(meta.standalone);
            // Implicitly standalone components use Direct mode
            assert_eq!(meta.declaration_list_emit_mode, DeclarationListEmitMode::Direct);
        });
    }

    #[test]
    fn test_standalone_with_imports_uses_runtime_resolved_mode() {
        use super::super::metadata::DeclarationListEmitMode;

        let code = r#"
            import {Component} from '@angular/core';
            import { AsyncPipe, DatePipe } from '@angular/common';

            @Component({
                selector: 'app-test',
                standalone: true,
                imports: [AsyncPipe, DatePipe],
                template: ''
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert!(meta.standalone);
            // Standalone components WITH imports use RuntimeResolved mode
            assert_eq!(meta.declaration_list_emit_mode, DeclarationListEmitMode::RuntimeResolved);
            // And raw_imports should be populated with the array expression
            assert!(meta.raw_imports.is_some());
        });
    }

    #[test]
    fn test_standalone_with_variable_imports_uses_runtime_resolved_mode() {
        use super::super::metadata::DeclarationListEmitMode;

        let code = r#"
            import {Component} from '@angular/core';
            const MY_IMPORTS = [AsyncPipe, DatePipe];

            @Component({
                selector: 'app-test',
                standalone: true,
                imports: MY_IMPORTS,
                template: ''
            })
            class TestComponent {}
        "#;
        assert_metadata(code, |meta| {
            assert!(meta.standalone);
            // Standalone components with variable imports use RuntimeResolved mode
            assert_eq!(meta.declaration_list_emit_mode, DeclarationListEmitMode::RuntimeResolved);
            // raw_imports should be populated with the variable reference
            assert!(meta.raw_imports.is_some());
        });
    }

    // =========================================================================
    // Import map / token source module tests
    // =========================================================================

    #[test]
    fn test_constructor_dep_token_source_module_from_named_import() {
        // Test that token_source_module is populated from named imports
        let code = r#"
            import {Component} from '@angular/core';
            import { AuthService } from "@bitwarden/common/auth/abstractions/auth.service";

            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                constructor(private authService: AuthService) {}
            }
        "#;
        assert_metadata(code, |meta| {
            let deps = meta.constructor_deps.as_ref().unwrap();
            assert_eq!(deps.len(), 1);
            let dep = &deps[0];
            assert_eq!(dep.token.as_ref().unwrap().as_str(), "AuthService");
            assert_eq!(
                dep.token_source_module.as_ref().unwrap().as_str(),
                "@bitwarden/common/auth/abstractions/auth.service"
            );
        });
    }

    #[test]
    fn test_constructor_dep_token_source_module_multiple_imports() {
        // Test that multiple imports from the same module are tracked correctly
        let code = r#"
            import {Component} from '@angular/core';
            import { ServiceA, ServiceB } from "./services";
            import { Router } from "@angular/router";

            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                constructor(
                    private serviceA: ServiceA,
                    private serviceB: ServiceB,
                    private router: Router
                ) {}
            }
        "#;
        assert_metadata(code, |meta| {
            let deps = meta.constructor_deps.as_ref().unwrap();
            assert_eq!(deps.len(), 3);

            // ServiceA from ./services
            assert_eq!(deps[0].token.as_ref().unwrap().as_str(), "ServiceA");
            assert_eq!(deps[0].token_source_module.as_ref().unwrap().as_str(), "./services");

            // ServiceB from ./services
            assert_eq!(deps[1].token.as_ref().unwrap().as_str(), "ServiceB");
            assert_eq!(deps[1].token_source_module.as_ref().unwrap().as_str(), "./services");

            // Router from @angular/router
            assert_eq!(deps[2].token.as_ref().unwrap().as_str(), "Router");
            assert_eq!(deps[2].token_source_module.as_ref().unwrap().as_str(), "@angular/router");
        });
    }

    #[test]
    fn test_constructor_dep_token_source_module_with_inject_decorator() {
        // Test that @Inject token source module is tracked from import
        let code = r#"
            import {Component, Inject} from '@angular/core';
            import { WINDOW } from "@bitwarden/common";

            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                constructor(@Inject(WINDOW) private win: Window) {}
            }
        "#;
        assert_metadata(code, |meta| {
            let deps = meta.constructor_deps.as_ref().unwrap();
            assert_eq!(deps.len(), 1);
            let dep = &deps[0];
            // Token is WINDOW, not Window (from @Inject)
            assert_eq!(dep.token.as_ref().unwrap().as_str(), "WINDOW");
            // Source module should be from the WINDOW import
            assert_eq!(dep.token_source_module.as_ref().unwrap().as_str(), "@bitwarden/common");
        });
    }

    #[test]
    fn test_constructor_dep_no_source_module_for_local_class() {
        // Test that local classes (not imported) have no token_source_module
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                constructor(private localService: LocalService) {}
            }

            class LocalService {}
        "#;
        assert_metadata(code, |meta| {
            let deps = meta.constructor_deps.as_ref().unwrap();
            assert_eq!(deps.len(), 1);
            let dep = &deps[0];
            assert_eq!(dep.token.as_ref().unwrap().as_str(), "LocalService");
            // No source module for local classes
            assert!(dep.token_source_module.is_none());
        });
    }

    #[test]
    fn test_constructor_dep_token_source_module_with_alias() {
        // Test that aliased imports use the local name as key
        let code = r#"
            import {Component} from '@angular/core';
            import { AuthService as Auth } from "@bitwarden/common/auth";

            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                constructor(private auth: Auth) {}
            }
        "#;
        assert_metadata(code, |meta| {
            let deps = meta.constructor_deps.as_ref().unwrap();
            assert_eq!(deps.len(), 1);
            let dep = &deps[0];
            // Token is the local alias "Auth"
            assert_eq!(dep.token.as_ref().unwrap().as_str(), "Auth");
            // Source module is from the aliased import
            assert_eq!(
                dep.token_source_module.as_ref().unwrap().as_str(),
                "@bitwarden/common/auth"
            );
        });
    }

    #[test]
    fn test_constructor_dep_token_source_module_default_import() {
        // Test that default imports are tracked
        let code = r#"
            import {Component} from '@angular/core';
            import DefaultService from "@bitwarden/common/default";

            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                constructor(private service: DefaultService) {}
            }
        "#;
        assert_metadata(code, |meta| {
            let deps = meta.constructor_deps.as_ref().unwrap();
            assert_eq!(deps.len(), 1);
            let dep = &deps[0];
            assert_eq!(dep.token.as_ref().unwrap().as_str(), "DefaultService");
            assert_eq!(
                dep.token_source_module.as_ref().unwrap().as_str(),
                "@bitwarden/common/default"
            );
        });
    }

    // =========================================================================
    // Decorator Span Collection Tests
    // =========================================================================

    /// Helper to parse code and get the first class
    fn with_first_class<F>(code: &str, callback: F)
    where
        F: FnOnce(&Class<'_>),
    {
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
                callback(class);
                return;
            }
        }
        panic!("No class found in code");
    }

    /// [`collect_member_decorator_spans`] for `class`, declared in `code`.
    fn collect_member_decorators(code: &str, class: &Class<'_>, spans: &mut std::vec::Vec<Span>) {
        let allocator = Allocator::default();
        let parser_ret = Parser::new(&allocator, code, SourceType::tsx()).parse();
        let consts = crate::directive::collect_string_consts(&allocator, &parser_ret.program);
        collect_member_decorator_spans(class, &consts, spans);
    }

    /// [`collect_constructor_decorator_spans`] for `class`, declared in `code`.
    fn collect_constructor_decorators(
        code: &str,
        class: &Class<'_>,
        spans: &mut std::vec::Vec<Span>,
    ) {
        let allocator = Allocator::default();
        let parser_ret = Parser::new(&allocator, code, SourceType::tsx()).parse();
        let consts = crate::directive::collect_string_consts(&allocator, &parser_ret.program);
        collect_constructor_decorator_spans(class, &consts, spans);
    }

    #[test]
    fn test_collect_constructor_decorator_spans() {
        let code = r#"
            import { Component, Optional, Inject, Host, Self } from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                constructor(
                    private service: SomeService,
                    @Optional() private optionalService: OptionalService,
                    @Inject(TOKEN) private injected: InjectedService,
                    @Host() @Self() private hostSelf: HostSelfService
                ) {}
            }
        "#;
        with_first_class(code, |class| {
            let mut spans = std::vec::Vec::new();
            collect_constructor_decorators(code, class, &mut spans);

            // Should collect 4 decorators: @Optional, @Inject, @Host, @Self
            assert_eq!(spans.len(), 4);
        });
    }

    /// Like ngtsc, only Angular's parameter decorators are removed: aliased or
    /// namespaced ones are, another module's (even named `Inject`) and a
    /// local one aren't.
    #[test]
    fn test_collect_constructor_decorator_spans_by_import() {
        let code = r#"
            import * as ng from '@angular/core';
            import { Component, Inject as Inj } from '@angular/core';
            import { Inject, Optional } from './other';
            function Self(): ParameterDecorator { return () => {}; }
            @Component({ selector: 'app-test', template: '' })
            class TestComponent {
                constructor(
                    @Inj(TOKEN) a: A,
                    @ng.Optional() b: B,
                    @Inject(TOKEN) c: C,
                    @Optional() d: D,
                    @Self() e: E,
                ) {}
            }
        "#;
        with_first_class(code, |class| {
            let mut spans = std::vec::Vec::new();
            collect_constructor_decorators(code, class, &mut spans);
            let removed: std::vec::Vec<&str> =
                spans.iter().map(|span| &code[span.start as usize..span.end as usize]).collect();
            assert_eq!(removed, ["@Inj(TOKEN)", "@ng.Optional()"]);
        });
    }

    #[test]
    fn test_collect_constructor_decorator_spans_empty() {
        let code = r#"
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                constructor(private service: SomeService) {}
            }
        "#;
        with_first_class(code, |class| {
            let mut spans = std::vec::Vec::new();
            collect_constructor_decorators(code, class, &mut spans);

            // No parameter decorators
            assert_eq!(spans.len(), 0);
        });
    }

    #[test]
    fn test_collect_constructor_decorator_spans_no_constructor() {
        let code = r#"
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {}
        "#;
        with_first_class(code, |class| {
            let mut spans = std::vec::Vec::new();
            collect_constructor_decorators(code, class, &mut spans);

            // No constructor
            assert_eq!(spans.len(), 0);
        });
    }

    #[test]
    fn test_collect_member_decorator_spans() {
        let code = r#"
            import {Component, Input, Output, HostBinding, HostListener, ViewChild, ViewChildren, ContentChild, ContentChildren} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                @Input() name: string;
                @Input('aliased') aliasedProp: string;
                @Output() clicked = new EventEmitter();
                @HostBinding('class.active') isActive = false;
                @HostListener('click', ['$event']) onClick(event: any) {}
                @ViewChild('ref') viewRef: any;
                @ViewChildren('items') items: any;
                @ContentChild('content') content: any;
                @ContentChildren('contents') contents: any;
                // Regular property - no decorator
                private someField: string;
            }
        "#;
        with_first_class(code, |class| {
            let mut spans = std::vec::Vec::new();
            collect_member_decorators(code, class, &mut spans);

            // Should collect 9 member decorators (all @Input, @Output, @Host*, @*Child)
            assert_eq!(spans.len(), 9);
        });
    }

    #[test]
    fn test_collect_member_decorator_spans_ignores_non_angular() {
        let code = r#"
            import {Component, Input} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                @Input() name: string;
                @CustomDecorator() custom: string;
                @SomeOther() other: string;
            }
        "#;
        with_first_class(code, |class| {
            let mut spans = std::vec::Vec::new();
            collect_member_decorators(code, class, &mut spans);

            // Should only collect @Input, ignoring custom decorators
            assert_eq!(spans.len(), 1);
        });
    }

    /// Like ngtsc, only `@angular/core`'s decorators are compiled and removed:
    /// under an alias or a namespace too, but not another module's, a local
    /// or an undeclared one with the same name.
    #[test]
    fn test_collect_member_decorator_spans_by_import() {
        let code = r#"
            import {Component, Input as In, Output} from '@angular/core';
            import * as core from '@angular/core';
            import {HostBinding} from './other';
            import * as other from './other';
            function ViewChild(s: string): any { return () => {}; }
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                @In() aliased: string;
                @core.Input() namespaced: string;
                @Output() out: any;
                @HostBinding('class.a') foreign = true;
                @other.Input() foreignNamespace: string;
                @ViewChild('ref') local: any;
                @ContentChild('ref') undeclared: any;
            }
        "#;
        with_first_class(code, |class| {
            let mut spans = std::vec::Vec::new();
            collect_member_decorators(code, class, &mut spans);
            let texts: std::vec::Vec<&str> =
                spans.iter().map(|s| &code[s.start as usize..s.end as usize]).collect();
            assert_eq!(texts, ["@In()", "@core.Input()", "@Output()"]);
        });
    }

    #[test]
    fn test_collect_member_decorator_spans_empty() {
        let code = r#"
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                private name: string;
                private age: number;
            }
        "#;
        with_first_class(code, |class| {
            let mut spans = std::vec::Vec::new();
            collect_member_decorators(code, class, &mut spans);

            // No Angular member decorators
            assert_eq!(spans.len(), 0);
        });
    }

    // =========================================================================
    // Lifecycle detection tests (ngOnChanges)
    // =========================================================================

    #[test]
    fn test_lifecycle_ng_on_changes_detected() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent implements OnChanges {
                ngOnChanges(changes: SimpleChanges) {
                    console.log(changes);
                }
            }
        "#;
        assert_metadata(code, |meta| {
            assert!(
                meta.lifecycle.uses_on_changes,
                "Expected uses_on_changes to be true when ngOnChanges method exists"
            );
        });
    }

    #[test]
    fn test_lifecycle_ng_on_changes_not_detected_without_method() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                ngOnInit() {
                    console.log('init');
                }
            }
        "#;
        assert_metadata(code, |meta| {
            assert!(
                !meta.lifecycle.uses_on_changes,
                "Expected uses_on_changes to be false when ngOnChanges method is missing"
            );
        });
    }

    #[test]
    fn test_lifecycle_ng_on_changes_not_detected_for_static_method() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent {
                static ngOnChanges(changes: SimpleChanges) {
                    console.log(changes);
                }
            }
        "#;
        assert_metadata(code, |meta| {
            assert!(
                !meta.lifecycle.uses_on_changes,
                "Expected uses_on_changes to be false when ngOnChanges is static"
            );
        });
    }

    #[test]
    fn test_lifecycle_ng_on_changes_async_method() {
        let code = r#"
            import {Component} from '@angular/core';
            @Component({
                selector: 'app-test',
                template: ''
            })
            class TestComponent implements OnChanges {
                async ngOnChanges(changes: SimpleChanges) {
                    await this.processChanges(changes);
                }
            }
        "#;
        assert_metadata(code, |meta| {
            assert!(
                meta.lifecycle.uses_on_changes,
                "Expected uses_on_changes to be true for async ngOnChanges method"
            );
        });
    }
}
