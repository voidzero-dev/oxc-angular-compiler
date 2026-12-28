//! Directive compilation implementation.
//!
//! Ported from Angular's `render3/view/compiler.ts`.
//!
//! Generates directive definitions like:
//! ```javascript
//! ɵdir = ɵɵdefineDirective({
//!   type: MyDirective,
//!   selectors: [['', 'myDir', '']],
//!   inputs: { prop: 'prop' },
//!   outputs: { click: 'click' },
//!   hostBindings: function(rf, ctx) { ... },
//!   features: [ɵɵNgOnChangesFeature]
//! })
//! ```

use oxc_allocator::{Allocator, Box, Vec};
use oxc_diagnostics::OxcDiagnostic;
use oxc_span::Span;
use oxc_str::Ident;

use super::metadata::{
    R3DirectiveMetadata, R3HostDirectiveMetadata, R3HostMetadata, R3InputMetadata,
};
use crate::ast::expression::{BindingType, ParsedEventType};
use crate::ast::r3::{R3BoundAttribute, R3BoundEvent, SecurityContext};
use crate::output::ast::{
    DeclareVarStmt, FunctionExpr, InvokeFunctionExpr, LiteralArrayExpr, LiteralExpr,
    LiteralMapEntry, LiteralMapExpr, LiteralValue, OutputExpression, OutputStatement, ReadPropExpr,
    ReadVarExpr, StmtModifier,
};
use crate::parser::TemplateSyntax;
use crate::parser::expression::BindingParser;
use crate::pipeline::constant_pool::{ConstantPool, SharedPool};
use crate::pipeline::emit::{
    HostBindingCompilationResult, compile_host_bindings, emit_pooled_constant_value,
};
use crate::pipeline::ingest::{HostAttributes, HostBindingInput, ingest_host_binding_with_version};
use crate::pipeline::selector::{
    parse_selector_to_r3_selector as parse_css_to_r3, r3_selector_to_output_expr,
};
use crate::r3::Identifiers;
use crate::util::chars::js_trim;
use crate::util::legacy_animation::split_legacy_animation_event_name;

/// Result of compiling a directive.
#[derive(Debug)]
pub struct DirectiveCompileResult<'a> {
    /// The compiled expression: `ɵɵdefineDirective({...})`
    pub expression: OutputExpression<'a>,

    /// Additional statements (usually empty).
    pub statements: Vec<'a, OutputStatement<'a>>,

    /// The next available pool index after compilation.
    /// Used to track constant pool usage across multiple directives in the same file.
    pub next_pool_index: u32,

    /// What Angular throws while it compiles the host bindings.
    pub errors: std::vec::Vec<OxcDiagnostic>,
}

/// Compiles a directive from its metadata.
///
/// This is the main entry point for directive compilation.
///
/// The `pool_starting_index` parameter is used to ensure constant names don't conflict
/// when compiling multiple directives in the same file. Each directive continues from
/// where the previous directive's pool left off.
pub fn compile_directive<'a>(
    allocator: &'a Allocator,
    core_namespace: &'a str,
    metadata: &R3DirectiveMetadata<'a>,
    pool_starting_index: u32,
    angular_version: Option<crate::AngularVersion>,
) -> DirectiveCompileResult<'a> {
    compile_directive_from_metadata(
        allocator,
        core_namespace,
        metadata,
        pool_starting_index,
        &mut SharedPool::default(),
        angular_version,
        None,
    )
}

/// Internal implementation of directive compilation.
///
/// `shared_pool` holds what the earlier classes of the file pooled. The directive's query
/// predicates reuse those literals and add to them, as ngtsc has one pool per file.
/// `legacy_optional_chaining` is ngtsc's option of that name, for the host bindings.
pub fn compile_directive_from_metadata<'a>(
    allocator: &'a Allocator,
    core_namespace: &'a str,
    metadata: &R3DirectiveMetadata<'a>,
    pool_starting_index: u32,
    shared_pool: &mut SharedPool<'a>,
    angular_version: Option<crate::AngularVersion>,
    legacy_optional_chaining: Option<bool>,
) -> DirectiveCompileResult<'a> {
    // Build the base directive fields, passing pool_starting_index for host bindings
    let (definition_map, next_pool_index, host_declarations, errors) = build_base_directive_fields(
        allocator,
        core_namespace,
        metadata,
        pool_starting_index,
        shared_pool,
        angular_version,
        legacy_optional_chaining,
    );

    // Add features
    let mut definition_map = definition_map;
    add_features(allocator, core_namespace, metadata, &mut definition_map, angular_version);

    // Create the expression: ɵɵdefineDirective(definitionMap)
    let expression = create_define_directive_call(allocator, core_namespace, definition_map);

    // Convert host binding declarations to statements
    let mut statements = Vec::new_in(&allocator);
    for decl in host_declarations {
        statements.push(decl);
    }

    DirectiveCompileResult { expression, statements, next_pool_index, errors }
}

/// Builds the base directive definition map.
///
/// Corresponds to `baseDirectiveFields()` in Angular's compiler.
///
/// Returns a tuple of (entries, next_pool_index, host_declarations, errors) where next_pool_index
/// is the next available constant pool index after host binding compilation, host_declarations
/// contains any pooled constants (pure functions) from host binding compilation, and errors are
/// what Angular throws in it.
fn build_base_directive_fields<'a>(
    allocator: &'a Allocator,
    core_namespace: &'a str,
    metadata: &R3DirectiveMetadata<'a>,
    pool_starting_index: u32,
    shared_pool: &mut SharedPool<'a>,
    angular_version: Option<crate::AngularVersion>,
    legacy_optional_chaining: Option<bool>,
) -> (
    Vec<'a, LiteralMapEntry<'a>>,
    u32,
    oxc_allocator::Vec<'a, OutputStatement<'a>>,
    std::vec::Vec<OxcDiagnostic>,
) {
    let mut entries = Vec::new_in(&allocator);
    let mut host_declarations = oxc_allocator::Vec::new_in(&allocator);
    let mut errors = std::vec::Vec::new();

    // type: MyDirective
    entries.push(LiteralMapEntry::new(
        Ident::from("type"),
        metadata.r#type.clone_in(allocator),
        false,
    ));

    // selectors: [['', 'myDir', '']]
    if let Some(selector) = &metadata.selector {
        if let Some(selectors_expr) = parse_selector_to_r3_selector(allocator, selector) {
            entries.push(LiteralMapEntry::new(Ident::from("selectors"), selectors_expr, false));
        }
    }

    // Query predicates go to the constant pool, content queries first, like
    // `baseDirectiveFields` in Angular's `render3/view/compiler.ts`.
    let mut query_pool = ConstantPool::with_starting_index(allocator, pool_starting_index);
    query_pool.inherit_shared(std::mem::take(shared_pool));

    // contentQueries: (rf, ctx, dirIndex) => { ... }
    if !metadata.queries.is_empty() {
        let content_queries_fn = super::query::create_content_queries_function(
            &allocator,
            core_namespace,
            &metadata.queries,
            Some(metadata.name.as_str()),
            Some(&mut query_pool),
            angular_version,
        );
        entries.push(LiteralMapEntry::new(
            Ident::from("contentQueries"),
            content_queries_fn,
            false,
        ));
    }

    // viewQuery: (rf, ctx) => { ... }
    if !metadata.view_queries.is_empty() {
        let view_queries_fn = super::query::create_view_queries_function(
            &allocator,
            core_namespace,
            &metadata.view_queries,
            Some(metadata.name.as_str()),
            Some(&mut query_pool),
            angular_version,
        );
        entries.push(LiteralMapEntry::new(Ident::from("viewQuery"), view_queries_fn, false));
    }

    // Emit the pooled predicates before the host binding constants, which continue
    // from the query pool's next index so `_cN` names don't clash.
    let mut next_pool_index = query_pool.next_name_index();
    *shared_pool = query_pool.take_shared();
    for constant in query_pool.constants_mut() {
        let value = emit_pooled_constant_value(allocator, &mut constant.kind);
        host_declarations.push(OutputStatement::DeclareVar(Box::new_in(
            DeclareVarStmt {
                name: constant.name,
                value: Some(value),
                modifiers: StmtModifier::FINAL,
                leading_comment: None,
                source_span: None,
            },
            &allocator,
        )));
    }

    // hostBindings: (rf, ctx) => { ... }
    // Uses the IR pipeline for proper host binding compilation
    // Per Angular's compiler.ts lines 525-532, createHostBindingsFunction sets:
    // - hostAttrs: static host attributes (only Attribute, ClassName, StyleProperty)
    // - hostVars: number of host variables (only if > 0)
    // - hostBindings: the host binding function
    if metadata.host.has_bindings() {
        if let Some((result, new_pool_index)) = compile_directive_host_bindings(
            allocator,
            core_namespace,
            metadata,
            next_pool_index,
            shared_pool,
            angular_version,
            legacy_optional_chaining,
        ) {
            next_pool_index = new_pool_index;
            errors = result.errors;

            // hostAttrs: [...] - static host attributes
            // Note: Property/TwoWayProperty bindings are excluded from hostAttrs
            // as they are dynamic bindings handled by hostBindings function
            if let Some(host_attrs) = result.host_attrs {
                entries.push(LiteralMapEntry::new(Ident::from("hostAttrs"), host_attrs, false));
            }

            // hostVars: number - only if > 0
            if let Some(host_vars) = result.host_vars {
                entries.push(LiteralMapEntry::new(
                    Ident::from("hostVars"),
                    OutputExpression::Literal(Box::new_in(
                        LiteralExpr {
                            value: LiteralValue::Number(host_vars as f64),
                            source_span: None,
                        },
                        &allocator,
                    )),
                    false,
                ));
            }

            // hostBindings: function(rf, ctx) { ... }
            if let Some(host_fn) = result.host_binding_fn {
                entries.push(LiteralMapEntry::new(
                    Ident::from("hostBindings"),
                    OutputExpression::Function(Box::new_in(host_fn, &allocator)),
                    false,
                ));
            }

            // Collect host binding pool declarations (pure functions, etc.)
            host_declarations.extend(result.declarations);
        }
    }

    // inputs: { prop: 'prop', aliased: ['publicName', 'privateField'] }
    if !metadata.inputs.is_empty() {
        if let Some(inputs_expr) = create_inputs_literal(allocator, &metadata.inputs) {
            entries.push(LiteralMapEntry::new(Ident::from("inputs"), inputs_expr, false));
        }
    }

    // outputs: { click: 'click' }
    if !metadata.outputs.is_empty() {
        if let Some(outputs_expr) = create_outputs_literal(allocator, &metadata.outputs) {
            entries.push(LiteralMapEntry::new(Ident::from("outputs"), outputs_expr, false));
        }
    }

    // exportAs: ['myDir']
    if !metadata.export_as.is_empty() {
        let mut export_items = Vec::new_in(&allocator);
        for name in &metadata.export_as {
            export_items.push(OutputExpression::Literal(Box::new_in(
                LiteralExpr { value: LiteralValue::String(name.clone()), source_span: None },
                &allocator,
            )));
        }
        entries.push(LiteralMapEntry::new(
            Ident::from("exportAs"),
            OutputExpression::LiteralArray(Box::new_in(
                LiteralArrayExpr { entries: export_items, source_span: None },
                &allocator,
            )),
            false,
        ));
    }

    // standalone: only if it isn't the runtime's default (true from v19, false before)
    if metadata.is_standalone != angular_version.is_none_or(|v| v.supports_implicit_standalone()) {
        entries.push(LiteralMapEntry::new(
            Ident::from("standalone"),
            OutputExpression::Literal(Box::new_in(
                LiteralExpr {
                    value: LiteralValue::Boolean(metadata.is_standalone),
                    source_span: None,
                },
                &allocator,
            )),
            false,
        ));
    }

    // signals: true (only if signal-based)
    if metadata.is_signal {
        entries.push(LiteralMapEntry::new(
            Ident::from("signals"),
            OutputExpression::Literal(Box::new_in(
                LiteralExpr { value: LiteralValue::Boolean(true), source_span: None },
                &allocator,
            )),
            false,
        ));
    }

    (entries, next_pool_index, host_declarations, errors)
}

/// Adds features to the definition map.
///
/// Corresponds to `addFeatures()` in Angular's compiler.
fn add_features<'a>(
    allocator: &'a Allocator,
    core_namespace: &'a str,
    metadata: &R3DirectiveMetadata<'a>,
    definition_map: &mut Vec<'a, LiteralMapEntry<'a>>,
    angular_version: Option<crate::AngularVersion>,
) {
    let mut features = Vec::new_in(&allocator);

    // ProvidersFeature
    if let Some(providers) = &metadata.providers {
        let mut args = Vec::new_in(&allocator);
        args.push(providers.clone_in(allocator));
        features.push(create_feature_call(
            allocator,
            core_namespace,
            Identifiers::PROVIDERS_FEATURE,
            args,
        ));
    }

    // InputTransformsFeature (before v19.1.7)
    if angular_version.is_some_and(|v| v.needs_input_transforms_feature())
        && metadata.inputs.iter().any(|input| input.transform_function.is_some())
    {
        features.push(create_feature_ref(
            allocator,
            core_namespace,
            Identifiers::INPUT_TRANSFORMS_FEATURE,
        ));
    }

    // HostDirectivesFeature (before InheritDefinitionFeature)
    if !metadata.host_directives.is_empty() {
        let host_directives_arg =
            create_host_directives_feature_arg(allocator, &metadata.host_directives);
        let mut args = Vec::new_in(&allocator);
        args.push(host_directives_arg);
        features.push(create_feature_call(
            allocator,
            core_namespace,
            Identifiers::HOST_DIRECTIVES_FEATURE,
            args,
        ));
    }

    // InheritDefinitionFeature
    if metadata.uses_inheritance {
        features.push(create_feature_ref(
            allocator,
            core_namespace,
            Identifiers::INHERIT_DEFINITION_FEATURE,
        ));
    }

    // NgOnChangesFeature
    if metadata.uses_on_changes {
        features.push(create_feature_ref(
            allocator,
            core_namespace,
            Identifiers::NG_ON_CHANGES_FEATURE,
        ));
    }

    // ControlFeature
    if let Some(control_create) = &metadata.control_create {
        let mut args = Vec::new_in(&allocator);
        args.push(control_create.pass_through_literal(allocator));
        features.push(create_feature_call(
            allocator,
            core_namespace,
            Identifiers::CONTROL_FEATURE,
            args,
        ));
    }

    // AnimationsFeature (v20.2.0 to v20.3.0, for a host `animate.leave`)
    let host = &metadata.host;
    if angular_version.is_some_and(|v| v.needs_animations_feature())
        && super::has_animate_leave_host_binding(
            host.attributes.iter().map(|(key, _)| key.as_str()),
            host.properties.iter().map(|(key, _)| key.as_str()),
            host.listeners.iter().map(|(key, _)| key.as_str()),
        )
    {
        features.push(create_feature_call(
            allocator,
            core_namespace,
            Identifiers::ANIMATIONS_FEATURE,
            Vec::new_in(&allocator),
        ));
    }

    if !features.is_empty() {
        definition_map.push(LiteralMapEntry::new(
            Ident::from("features"),
            OutputExpression::LiteralArray(Box::new_in(
                LiteralArrayExpr { entries: features, source_span: None },
                &allocator,
            )),
            false,
        ));
    }
}

/// Creates the `ɵɵdefineDirective({...})` call expression.
fn create_define_directive_call<'a>(
    allocator: &'a Allocator,
    core_namespace: &'a str,
    definition_map: Vec<'a, LiteralMapEntry<'a>>,
) -> OutputExpression<'a> {
    // Create ns.ɵɵdefineDirective
    let define_directive_fn = OutputExpression::ReadProp(Box::new_in(
        ReadPropExpr {
            receiver: Box::new_in(
                OutputExpression::ReadVar(Box::new_in(
                    ReadVarExpr { name: Ident::from(core_namespace), source_span: None },
                    &allocator,
                )),
                &allocator,
            ),
            name: Ident::from(Identifiers::DEFINE_DIRECTIVE),
            optional: false,
            source_span: None,
        },
        &allocator,
    ));

    // Create the literal map expression
    let map_expr = OutputExpression::LiteralMap(Box::new_in(
        LiteralMapExpr { entries: definition_map, source_span: None },
        &allocator,
    ));

    // Create the function call
    let mut args = Vec::new_in(&allocator);
    args.push(map_expr);

    OutputExpression::InvokeFunction(Box::new_in(
        InvokeFunctionExpr {
            fn_expr: Box::new_in(define_directive_fn, &allocator),
            args,
            pure: true,
            optional: false,
            source_span: None,
        },
        &allocator,
    ))
}

/// Parses a CSS selector string to R3 selector format.
///
/// Uses the full CSS selector parser to correctly handle compound selectors like:
/// - `ng-template[body]` -> `[["ng-template", "body", ""]]`
/// - `span[bitBadge]` -> `[["span", "bitBadge", ""]]`
/// - `[myDir]` -> `[["", "myDir", ""]]`
/// - `.my-class` -> `[["", 8, "my-class"]]` (8 = CLASS flag)
/// - `button[type="submit"]` -> `[["button", "type", "submit"]]`
///
/// Ported from Angular's `parseSelectorToR3Selector` in `core.ts`.
fn parse_selector_to_r3_selector<'a>(
    allocator: &'a Allocator,
    selector: &Ident<'a>,
) -> Option<OutputExpression<'a>> {
    let selector_str = selector.as_str();
    if selector_str.is_empty() {
        return None;
    }

    // Use the proper CSS selector parser from pipeline/selector.rs
    let r3_selectors = parse_css_to_r3(selector_str);

    if r3_selectors.is_empty() {
        return None;
    }

    // Convert each R3 selector to an output expression array
    let mut outer_array = Vec::new_in(&allocator);

    for r3_selector in &r3_selectors {
        let inner_entries = r3_selector_to_output_expr(allocator, r3_selector);
        outer_array.push(OutputExpression::LiteralArray(Box::new_in(
            LiteralArrayExpr { entries: inner_entries, source_span: None },
            &allocator,
        )));
    }

    Some(OutputExpression::LiteralArray(Box::new_in(
        LiteralArrayExpr { entries: outer_array, source_span: None },
        &allocator,
    )))
}

/// Input flags for directive inputs.
///
/// Corresponds to Angular's `InputFlags` enum in `core.ts`.
#[derive(Debug, Clone, Copy)]
#[repr(u8)]
pub enum InputFlags {
    None = 0,
    SignalBased = 1,                // 1 << 0
    HasDecoratorInputTransform = 2, // 1 << 1
}

/// Check if an object property key needs quoting because it contains unsafe characters.
///
/// Matches Angular's `UNSAFE_OBJECT_KEY_NAME_REGEXP = /[-.]/` from `render3/view/util.ts`.
fn needs_object_key_quoting(key: &str) -> bool {
    key.contains('.') || key.contains('-')
}

/// Creates the inputs literal map.
///
/// Ported from Angular's `conditionallyCreateDirectiveBindingLiteral` in `render3/view/util.ts`.
///
/// Generates optimized data structures to minimize memory or file size:
/// - Simple case: `{ prop: "prop" }` when class property equals binding property, no transform, and not signal
/// - Complex case: `{ prop: [flags, "publicName", "declaredName"?, transformFunction?] }`
///
/// The format for complex inputs is:
/// - Signal inputs: `[1, "publicName"]` or `[1, "publicName", "declaredName"]` (flags = 1)
/// - Decorator inputs with transform: `[2, "publicName", "declaredName", transformFn]` (flags = 2)
/// - Decorator inputs with alias only: `[0, "publicName", "declaredName"]` (flags = 0)
pub fn create_inputs_literal<'a>(
    allocator: &'a Allocator,
    inputs: &[R3InputMetadata<'a>],
) -> Option<OutputExpression<'a>> {
    if inputs.is_empty() {
        return None;
    }

    let mut entries = Vec::new_in(&allocator);

    for input in inputs {
        let public_name = &input.binding_property_name;
        let declared_name = &input.class_property_name;
        let different_declaring_name = public_name != declared_name;
        let has_decorator_input_transform = input.transform_function.is_some();

        // Build up input flags
        let mut flags: u8 = InputFlags::None as u8;
        if input.is_signal {
            flags |= InputFlags::SignalBased as u8;
        }
        if has_decorator_input_transform {
            flags |= InputFlags::HasDecoratorInputTransform as u8;
        }

        // Determine if we need the complex array format
        // We need array format if:
        // - Different declaring name (alias)
        // - Has transform function
        // - Has any flags (signal or transform)
        let needs_array = different_declaring_name || has_decorator_input_transform || flags != 0;

        let value = if needs_array {
            // Complex case: create array [flags, publicName, declaredName?, transformFunction?]
            let mut arr_entries: Vec<'a, OutputExpression<'a>> = Vec::new_in(&allocator);

            // First element: flags
            arr_entries.push(OutputExpression::Literal(Box::new_in(
                LiteralExpr { value: LiteralValue::Number(f64::from(flags)), source_span: None },
                &allocator,
            )));

            // Second element: publicName (binding property name)
            arr_entries.push(OutputExpression::Literal(Box::new_in(
                LiteralExpr { value: LiteralValue::String(public_name.clone()), source_span: None },
                &allocator,
            )));

            // Third element: declaredName (class property name) - only if different or has transform
            if different_declaring_name || has_decorator_input_transform {
                arr_entries.push(OutputExpression::Literal(Box::new_in(
                    LiteralExpr {
                        value: LiteralValue::String(declared_name.clone()),
                        source_span: None,
                    },
                    &allocator,
                )));

                // Fourth element: transformFunction (only if present)
                if let Some(transform) = &input.transform_function {
                    arr_entries.push(transform.clone_in(allocator));
                }
            }

            OutputExpression::LiteralArray(Box::new_in(
                LiteralArrayExpr { entries: arr_entries, source_span: None },
                &allocator,
            ))
        } else {
            // Simple case: just the property name as a string
            OutputExpression::Literal(Box::new_in(
                LiteralExpr { value: LiteralValue::String(public_name.clone()), source_span: None },
                &allocator,
            ))
        };

        let quoted = needs_object_key_quoting(declared_name);
        entries.push(LiteralMapEntry::new(declared_name.clone(), value, quoted));
    }

    Some(OutputExpression::LiteralMap(Box::new_in(
        LiteralMapExpr { entries, source_span: None },
        &allocator,
    )))
}

/// Creates the outputs literal map.
pub fn create_outputs_literal<'a>(
    allocator: &'a Allocator,
    outputs: &[(Ident<'a>, Ident<'a>)],
) -> Option<OutputExpression<'a>> {
    if outputs.is_empty() {
        return None;
    }

    let mut entries = Vec::new_in(&allocator);

    for (class_name, binding_name) in outputs {
        let quoted = needs_object_key_quoting(class_name);
        entries.push(LiteralMapEntry::new(
            class_name.clone(),
            OutputExpression::Literal(Box::new_in(
                LiteralExpr {
                    value: LiteralValue::String(binding_name.clone()),
                    source_span: None,
                },
                &allocator,
            )),
            quoted,
        ));
    }

    Some(OutputExpression::LiteralMap(Box::new_in(
        LiteralMapExpr { entries, source_span: None },
        &allocator,
    )))
}

/// Compiles host bindings for a directive.
///
/// Ported from Angular's `createHostBindingsFunction` in `compiler.ts`.
/// Uses the IR pipeline for proper host binding compilation.
///
/// The `pool_starting_index` parameter is used to ensure constant names don't conflict
/// when compiling multiple directives in the same file. Each directive continues from
/// where the previous directive's pool left off, and `shared_pool` carries what the
/// earlier classes of the file pooled, to reuse.
///
/// Returns a tuple of (result, next_pool_index) where next_pool_index is the
/// next available constant pool index after host binding compilation.
fn compile_directive_host_bindings<'a>(
    allocator: &'a Allocator,
    core_namespace: &'a str,
    metadata: &R3DirectiveMetadata<'a>,
    pool_starting_index: u32,
    shared_pool: &mut SharedPool<'a>,
    angular_version: Option<crate::AngularVersion>,
    legacy_optional_chaining: Option<bool>,
) -> Option<(HostBindingCompilationResult<'a>, u32)> {
    let host = &metadata.host;

    // Check if there are any host bindings at all
    if !host.has_bindings() {
        return None;
    }

    // Get directive name and selector
    let directive_name = metadata.name.clone();
    let directive_selector = metadata.selector.clone().unwrap_or_else(|| Ident::from(""));

    // Convert R3HostMetadata to HostBindingInput
    let input = convert_r3_host_metadata_to_input(
        allocator,
        host,
        directive_name,
        directive_selector,
        metadata.type_span,
        TemplateSyntax::of(angular_version),
    );

    // Ingest and compile the host bindings using the IR pipeline
    // Use the provided pool_starting_index to continue from where previous compilations left off
    let mut job = ingest_host_binding_with_version(
        allocator,
        input,
        pool_starting_index,
        angular_version,
        legacy_optional_chaining,
    );
    job.core_namespace = Ident::from(core_namespace);
    job.pool.inherit_shared(std::mem::take(shared_pool));
    let result = compile_host_bindings(&mut job);
    *shared_pool = job.pool.take_shared();

    // Get the next pool index after host binding compilation
    let next_pool_index = job.pool.next_name_index();

    Some((result, next_pool_index))
}

/// Convert R3HostMetadata to HostBindingInput.
///
/// R3HostMetadata has:
/// - `attributes`: Vec<(Ident, OutputExpression)> - already compiled expressions
/// - `properties`: Vec<(Ident, Ident)> - unparsed property binding strings
/// - `listeners`: Vec<(Ident, Ident)> - unparsed event handler strings
///
/// This function parses the property and listener strings and passes through
/// the already-compiled attribute expressions.
///
/// The bindings are at `type_span`, where the directive has its name, as in Angular's
/// `createHostBindingsFunction`.
fn convert_r3_host_metadata_to_input<'a>(
    allocator: &'a Allocator,
    host: &R3HostMetadata<'a>,
    directive_name: Ident<'a>,
    directive_selector: Ident<'a>,
    type_span: Span,
    syntax: TemplateSyntax,
) -> HostBindingInput<'a> {
    use oxc_allocator::FromIn;

    let binding_parser = BindingParser::with_syntax(allocator, syntax);

    // Convert property bindings: "[class.active]" -> R3BoundAttribute
    let mut properties: Vec<'a, R3BoundAttribute<'a>> = Vec::new_in(&allocator);

    for (key, value) in host.properties.iter() {
        // Strip the brackets from the key: "[prop]" -> "prop"
        let key_str = key.as_str();
        let prop_name = if key_str.starts_with('[') && key_str.ends_with(']') {
            &key_str[1..key_str.len() - 1]
        } else {
            key_str
        };

        // Determine binding type based on property name prefix
        let (binding_type, final_name, unit) = parse_host_property_name(prop_name);

        // Parse the value expression
        let value_str = allocator.alloc_str(host_property_expression(binding_type, value.as_str()));
        let parse_result = binding_parser.parse_binding(value_str, type_span);

        properties.push(R3BoundAttribute {
            name: Ident::from_in(final_name, &allocator),
            binding_type,
            security_context: SecurityContext::None,
            value: parse_result.ast,
            unit: unit.map(|u| Ident::from_in(u, &allocator)),
            source_span: type_span,
            key_span: type_span,
            value_span: Some(type_span),
            i18n: None,
        });
    }

    // Convert event listeners: "(click)" -> R3BoundEvent
    let mut events: Vec<'a, R3BoundEvent<'a>> = Vec::new_in(&allocator);

    for (key, value) in host.listeners.iter() {
        // Strip the parentheses from the key: "(click)" -> "click"
        let key_str = key.as_str();
        let event_name = if key_str.starts_with('(') && key_str.ends_with(')') {
            &key_str[1..key_str.len() - 1]
        } else {
            key_str
        };

        let (effective_name, event_type, phase, target) = classify_host_event(event_name);

        // Parse the handler expression
        let value_str = allocator.alloc_str(value.as_str());
        let parse_result = binding_parser.parse_event(value_str, type_span);

        events.push(R3BoundEvent {
            name: Ident::from_in(effective_name, &allocator),
            event_type,
            handler: parse_result.ast,
            target: target.map(|t| Ident::from_in(t, &allocator)),
            phase: phase.map(|p| Ident::from_in(p.as_str(), &allocator)),
            source_span: type_span,
            handler_span: type_span,
            key_span: type_span,
        });
    }

    // Copy attributes directly - they are already OutputExpressions, in the
    // order `merge_host_bindings` put them in.
    let mut attributes = HostAttributes::default();

    for (key, value) in host.attributes.iter() {
        // Use clone_in to deep clone the OutputExpression with the allocator
        attributes.insert(key.clone(), value.clone_in(allocator));
    }

    // Like `createHostBindingsFunction`, a non-empty static style, then class,
    // goes after the other attributes (an empty one is dropped).
    let special = [("style", &host.style_attr), ("class", &host.class_attr)];
    for (name, value) in special {
        if let Some(value) = value.as_ref().filter(|v| !v.is_empty()) {
            let expr = OutputExpression::Literal(Box::new_in(
                LiteralExpr { value: LiteralValue::String(*value), source_span: None },
                &allocator,
            ));
            attributes.insert(Ident::from(name), expr);
        }
    }

    HostBindingInput {
        component_name: directive_name,
        component_selector: directive_selector,
        properties,
        attributes,
        events,
    }
}

/// Parse a host property name to determine binding type and extract the final name.
///
/// Shared by the directive, component and linker host paths.
///
/// Examples:
/// - "@fade" -> (BindingType::LegacyAnimation, "fade", None)
/// - "animate-fade" -> (BindingType::LegacyAnimation, "fade", None)
/// - "animate.enter" -> (BindingType::Animation, "animate.enter", None)
/// - "class.active" -> (BindingType::Property, "class.active", None)
/// - "style.width.px" -> (BindingType::Property, "style.width.px", None)
/// - "attr.role" -> (BindingType::Attribute, "role", None)
/// - "disabled" -> (BindingType::Property, "disabled", None)
///
/// The `animate-` / `@` and `animate.` checks follow `parsePropertyBinding` in
/// Angular's `template_parser/binding_parser.ts`: the legacy animation prefix is
/// stripped (reify adds `@` back), and `animate.` keeps the full name.
///
/// `style.` and `class.` names stay whole property bindings: as in Angular,
/// the `parseHostStyleProperties` phase splits them, which differs from a
/// template (it strips `!important` and takes the unit after the last `.`).
pub(crate) fn parse_host_property_name(name: &str) -> (BindingType, &str, Option<&str>) {
    if let Some(rest) = name.strip_prefix("animate-").or_else(|| name.strip_prefix('@')) {
        (BindingType::LegacyAnimation, rest, None)
    } else if name.starts_with("animate.") {
        (BindingType::Animation, name, None)
    } else if let Some(rest) = name.strip_prefix("attr.") {
        (BindingType::Attribute, rest, None)
    } else {
        (BindingType::Property, name, None)
    }
}

/// The expression of a host property: like `_parseLegacyAnimation`, `undefined` for a legacy
/// animation without a value.
pub fn host_property_expression(binding_type: BindingType, value: &str) -> &str {
    if value.is_empty() && binding_type == BindingType::LegacyAnimation {
        "undefined"
    } else {
        value
    }
}

/// A host listener name (without its parentheses) split as Angular's `parseEvent`
/// does: the event name, its type, the legacy animation phase and the target.
///
/// The `@` is checked first, on the whole name, so `@fade.done` is a legacy
/// animation event (split by [`split_legacy_animation_event_name`]) and
/// `window:@fade` is a regular event named `@fade` on `window`. The `animate.`
/// check of `_parseRegularEvent` also runs before the target is split off.
///
/// - `@fade.DONE`   -> (`fade`, `LegacyAnimation`, `Some("done")`, `None`)
/// - `@fade`        -> (`fade`, `LegacyAnimation`, `None`, `None`)
/// - `window:@fade` -> (`@fade`, `Regular`, `None`, `Some("window")`)
/// - `click`        -> (`click`, `Regular`, `None`, `None`)
///
/// A missing or invalid phase in `host: {...}` is reported by
/// `host_binding_errors` (`directive/decorator.rs`). `@HostListener` names are
/// not checked, as in ngtsc, so they still reach this with any phase.
///
/// Reference: binding_parser.ts (`parseEvent`, `_parseRegularEvent`)
pub(crate) fn classify_host_event(
    event_name: &str,
) -> (&str, ParsedEventType, Option<String>, Option<&str>) {
    if let Some(anim_name) = event_name.strip_prefix('@') {
        let (trigger, phase) = split_legacy_animation_event_name(anim_name);
        return (trigger, ParsedEventType::LegacyAnimation, phase, None);
    }
    let event_type = if event_name.starts_with("animate.") {
        ParsedEventType::Animation
    } else {
        ParsedEventType::Regular
    };
    let (name, target) = parse_event_target(event_name);
    (name, event_type, None, target)
}

/// The event name and the target of an event binding's name: `window:resize` is `resize` on
/// `window`. Any text before a `:` is a target, as in Angular's `parseEventListenerName`.
pub fn parse_event_target(event_name: &str) -> (&str, Option<&str>) {
    match event_name.split_once(':') {
        Some((target, name)) => (js_trim(name), Some(js_trim(target))),
        None => (event_name, None),
    }
}

/// Creates a feature call expression: ns.FeatureName(args)
fn create_feature_call<'a>(
    allocator: &'a Allocator,
    core_namespace: &'a str,
    feature_name: &'static str,
    args: Vec<'a, OutputExpression<'a>>,
) -> OutputExpression<'a> {
    let feature_ref = OutputExpression::ReadProp(Box::new_in(
        ReadPropExpr {
            receiver: Box::new_in(
                OutputExpression::ReadVar(Box::new_in(
                    ReadVarExpr { name: Ident::from(core_namespace), source_span: None },
                    &allocator,
                )),
                &allocator,
            ),
            name: Ident::from(feature_name),
            optional: false,
            source_span: None,
        },
        &allocator,
    ));

    OutputExpression::InvokeFunction(Box::new_in(
        InvokeFunctionExpr {
            fn_expr: Box::new_in(feature_ref, &allocator),
            args,
            pure: false,
            optional: false,
            source_span: None,
        },
        &allocator,
    ))
}

/// Creates a feature reference expression: ns.FeatureName
fn create_feature_ref<'a>(
    allocator: &'a Allocator,
    core_namespace: &'a str,
    feature_name: &'static str,
) -> OutputExpression<'a> {
    OutputExpression::ReadProp(Box::new_in(
        ReadPropExpr {
            receiver: Box::new_in(
                OutputExpression::ReadVar(Box::new_in(
                    ReadVarExpr { name: Ident::from(core_namespace), source_span: None },
                    &allocator,
                )),
                &allocator,
            ),
            name: Ident::from(feature_name),
            optional: false,
            source_span: None,
        },
        &allocator,
    ))
}

/// Creates the `ɵɵHostDirectivesFeature` argument.
///
/// Shared between the directive and component compilers, mirroring Angular's
/// `createHostDirectivesFeatureArg` in `view/compiler.ts`:
/// - an entry without `inputs` and `outputs` is the bare directive;
///   otherwise it's `{ directive, inputs?, outputs? }`, with an empty mapping
///   left out;
/// - when any entry is a forward reference, the whole array is wrapped in
///   `function () { return [...]; }`.
pub fn create_host_directives_feature_arg<'a>(
    allocator: &'a Allocator,
    host_directives: &[R3HostDirectiveMetadata<'a>],
) -> OutputExpression<'a> {
    let mut items = Vec::with_capacity_in(host_directives.len(), &allocator);
    let mut has_forward_ref = false;

    for hd in host_directives {
        let directive = hd.directive.clone_in(allocator);
        // Non-empty mappings were written too, whatever built the metadata.
        if hd.has_mapping_keys || !hd.inputs.is_empty() || !hd.outputs.is_empty() {
            let mut entries = Vec::new_in(&allocator);
            entries.push(LiteralMapEntry::new(Ident::from("directive"), directive, false));
            if !hd.inputs.is_empty() {
                let inputs_array = create_host_directive_mappings_array(allocator, &hd.inputs);
                entries.push(LiteralMapEntry::new(Ident::from("inputs"), inputs_array, false));
            }
            if !hd.outputs.is_empty() {
                let outputs_array = create_host_directive_mappings_array(allocator, &hd.outputs);
                entries.push(LiteralMapEntry::new(Ident::from("outputs"), outputs_array, false));
            }
            items.push(OutputExpression::LiteralMap(Box::new_in(
                LiteralMapExpr { entries, source_span: None },
                &allocator,
            )));
        } else {
            items.push(directive);
        }
        has_forward_ref |= hd.is_forward_reference;
    }

    let array = OutputExpression::LiteralArray(Box::new_in(
        LiteralArrayExpr { entries: items, source_span: None },
        &allocator,
    ));
    if !has_forward_ref {
        return array;
    }
    let mut statements = Vec::with_capacity_in(1, &allocator);
    statements.push(OutputStatement::Return(Box::new_in(
        crate::output::ast::ReturnStatement { value: array, source_span: None },
        &allocator,
    )));
    OutputExpression::Function(Box::new_in(
        FunctionExpr { name: None, params: Vec::new_in(&allocator), statements, source_span: None },
        &allocator,
    ))
}

/// Creates a host directive mappings array.
///
/// Format: `['internalName', 'publicName', 'internalName2', 'publicName2']`
///
/// Mirrors Angular's `createHostDirectivesMappingArray` in `view/compiler.ts`.
/// The partial declarations write the same array.
pub(crate) fn create_host_directive_mappings_array<'a>(
    allocator: &'a Allocator,
    mappings: &[(Ident<'a>, Ident<'a>)],
) -> OutputExpression<'a> {
    let mut entries = Vec::with_capacity_in(mappings.len() * 2, &allocator);

    for (public_name, internal_name) in mappings {
        entries.push(OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::String(internal_name.clone()), source_span: None },
            &allocator,
        )));
        entries.push(OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::String(public_name.clone()), source_span: None },
            &allocator,
        )));
    }

    OutputExpression::LiteralArray(Box::new_in(
        LiteralArrayExpr { entries, source_span: None },
        &allocator,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::directive::metadata::R3HostMetadata;
    use crate::output::emitter::JsEmitter;

    #[test]
    fn test_compile_simple_directive() {
        let allocator = Allocator::default();
        let type_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("MyDirective"), source_span: None },
            &&allocator,
        ));

        let metadata = R3DirectiveMetadata {
            name: Ident::from("MyDirective"),
            r#type: type_expr,
            type_span: oxc_span::Span::empty(0),
            type_argument_count: 0,
            deps: None,
            selector: Some(Ident::from("[myDir]")),
            queries: Vec::new_in(&&allocator),
            view_queries: Vec::new_in(&&allocator),
            host: R3HostMetadata::new(&allocator),
            uses_on_changes: false,
            control_create: None,
            inputs: Vec::new_in(&&allocator),
            outputs: Vec::new_in(&&allocator),
            uses_inheritance: false,
            export_as: Vec::new_in(&&allocator),
            providers: None,
            is_standalone: true,
            is_signal: false,
            host_directives: Vec::new_in(&&allocator),
        };

        let result = compile_directive(&allocator, "i0", &metadata, 0, None);

        let emitter = JsEmitter::new();
        let output = emitter.emit_expression(&result.expression);

        assert!(output.contains("defineDirective"));
        assert!(output.contains("MyDirective"));
        assert!(output.contains("selectors"));
    }

    #[test]
    fn test_compile_directive_with_inputs_outputs() {
        let allocator = Allocator::default();
        let type_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("TestDirective"), source_span: None },
            &&allocator,
        ));

        let mut inputs = Vec::new_in(&&allocator);
        inputs.push(R3InputMetadata::simple(Ident::from("myInput")));

        let mut outputs = Vec::new_in(&&allocator);
        outputs.push((Ident::from("myOutput"), Ident::from("myOutput")));

        let metadata = R3DirectiveMetadata {
            name: Ident::from("TestDirective"),
            r#type: type_expr,
            type_span: oxc_span::Span::empty(0),
            type_argument_count: 0,
            deps: None,
            selector: Some(Ident::from("[test]")),
            queries: Vec::new_in(&&allocator),
            view_queries: Vec::new_in(&&allocator),
            host: R3HostMetadata::new(&allocator),
            uses_on_changes: false,
            control_create: None,
            inputs,
            outputs,
            uses_inheritance: false,
            export_as: Vec::new_in(&&allocator),
            providers: None,
            is_standalone: true,
            is_signal: false,
            host_directives: Vec::new_in(&&allocator),
        };

        let result = compile_directive(&allocator, "i0", &metadata, 0, None);
        let emitter = JsEmitter::new();
        let output = emitter.emit_expression(&result.expression);

        assert!(output.contains("inputs"));
        assert!(output.contains("myInput"));
        assert!(output.contains("outputs"));
        assert!(output.contains("myOutput"));
    }

    #[test]
    fn test_inputs_simple_format() {
        // Test: Simple input (same name, no transform) -> just string
        let allocator = Allocator::default();
        let mut inputs = Vec::new_in(&&allocator);
        inputs.push(R3InputMetadata::simple(Ident::from("value")));

        let result = create_inputs_literal(&allocator, &inputs);
        let emitter = JsEmitter::new();
        let output = result.map(|e| emitter.emit_expression(&e)).unwrap_or_default();

        // Expected: {value:"value"} - simple string format
        assert!(output.contains(r#"value:"value""#), "Simple input should be string: {}", output);
        // Should NOT contain array brackets for simple case
        assert!(!output.contains("["), "Simple input should not be array: {}", output);
    }

    #[test]
    fn test_inputs_aliased_format() {
        // Test: Aliased input (different publicName vs declaredName) -> array format with flags
        let allocator = Allocator::default();
        let mut inputs = Vec::new_in(&&allocator);
        inputs.push(R3InputMetadata {
            class_property_name: Ident::from("count"),
            binding_property_name: Ident::from("itemCount"),
            required: false,
            is_signal: false,
            transform_function: None,
        });

        let result = create_inputs_literal(&allocator, &inputs);
        let emitter = JsEmitter::new();
        let output = result.map(|e| emitter.emit_expression(&e)).unwrap_or_default();

        // Expected: {count:[0,"itemCount","count"]} - array format with flags=0
        // Key format: [flags, publicName, declaredName]
        assert!(
            output.contains(r#"count:[0,"itemCount","count"]"#),
            "Aliased input should be array [flags, publicName, declaredName]: {}",
            output
        );
    }

    #[test]
    fn test_inputs_with_transform_format() {
        // Test: Input with transform function -> array format with transform and flags=2
        let allocator = Allocator::default();
        let mut inputs = Vec::new_in(&&allocator);
        let transform_fn = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("booleanAttribute"), source_span: None },
            &&allocator,
        ));
        inputs.push(R3InputMetadata {
            class_property_name: Ident::from("disabled"),
            binding_property_name: Ident::from("disabled"),
            required: false,
            is_signal: false,
            transform_function: Some(transform_fn),
        });

        let result = create_inputs_literal(&allocator, &inputs);
        let emitter = JsEmitter::new();
        let output = result.map(|e| emitter.emit_expression(&e)).unwrap_or_default();

        // Expected: {disabled:[2,"disabled","disabled",booleanAttribute]} - array with flags=2 (transform)
        assert!(
            output.contains(r#"disabled:[2,"disabled","disabled",booleanAttribute]"#),
            "Input with transform should be array [flags, publicName, declaredName, transform]: {}",
            output
        );
    }

    #[test]
    fn test_inputs_signal_format() {
        // Test: Signal input -> array format with flags=1
        let allocator = Allocator::default();
        let mut inputs = Vec::new_in(&&allocator);
        inputs.push(R3InputMetadata {
            class_property_name: Ident::from("border"),
            binding_property_name: Ident::from("border"),
            required: false,
            is_signal: true,
            transform_function: None,
        });

        let result = create_inputs_literal(&allocator, &inputs);
        let emitter = JsEmitter::new();
        let output = result.map(|e| emitter.emit_expression(&e)).unwrap_or_default();

        // Expected: {border:[1,"border"]} - array format with flags=1 (signal)
        // For signal inputs with same name, we only need [flags, publicName]
        assert!(
            output.contains(r#"border:[1,"border"]"#),
            "Signal input should be array [flags, publicName]: {}",
            output
        );
        // Should NOT have declared name when same as public name and no transform
        assert!(
            !output.contains(r#"border:[1,"border","border""#),
            "Signal input with same name should not duplicate name: {}",
            output
        );
    }

    #[test]
    fn test_inputs_signal_with_alias_format() {
        // Test: Signal input with alias -> array format with flags=1 and both names
        let allocator = Allocator::default();
        let mut inputs = Vec::new_in(&&allocator);
        inputs.push(R3InputMetadata {
            class_property_name: Ident::from("borderWidth"),
            binding_property_name: Ident::from("border"),
            required: false,
            is_signal: true,
            transform_function: None,
        });

        let result = create_inputs_literal(&allocator, &inputs);
        let emitter = JsEmitter::new();
        let output = result.map(|e| emitter.emit_expression(&e)).unwrap_or_default();

        // Expected: {borderWidth:[1,"border","borderWidth"]} - array with flags=1 and both names
        assert!(
            output.contains(r#"borderWidth:[1,"border","borderWidth"]"#),
            "Signal input with alias should be array [flags, publicName, declaredName]: {}",
            output
        );
    }

    #[test]
    fn test_inputs_signal_with_transform_format() {
        // Test: Signal input with transform -> array format with flags=3 (signal + transform)
        // Note: In practice, signal inputs don't use decorator transforms, but this tests the flag logic
        let allocator = Allocator::default();
        let mut inputs = Vec::new_in(&&allocator);
        let transform_fn = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("toNumber"), source_span: None },
            &&allocator,
        ));
        inputs.push(R3InputMetadata {
            class_property_name: Ident::from("count"),
            binding_property_name: Ident::from("count"),
            required: false,
            is_signal: true,
            transform_function: Some(transform_fn),
        });

        let result = create_inputs_literal(&allocator, &inputs);
        let emitter = JsEmitter::new();
        let output = result.map(|e| emitter.emit_expression(&e)).unwrap_or_default();

        // Expected: {count:[3,"count","count",toNumber]} - array with flags=3 (signal + transform)
        assert!(
            output.contains(r#"count:[3,"count","count",toNumber]"#),
            "Signal input with transform should have flags=3: {}",
            output
        );
    }

    #[test]
    fn test_inputs_mixed_types() {
        // Test: Mix of simple, signal, and transform inputs
        let allocator = Allocator::default();
        let mut inputs = Vec::new_in(&&allocator);

        // Simple input (flags = 0, uses string format)
        inputs.push(R3InputMetadata::simple(Ident::from("simple")));

        // Signal input (flags = 1)
        inputs.push(R3InputMetadata {
            class_property_name: Ident::from("signalInput"),
            binding_property_name: Ident::from("signalInput"),
            required: false,
            is_signal: true,
            transform_function: None,
        });

        // Transform input (flags = 2)
        let transform_fn = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("booleanAttribute"), source_span: None },
            &&allocator,
        ));
        inputs.push(R3InputMetadata {
            class_property_name: Ident::from("boolInput"),
            binding_property_name: Ident::from("boolInput"),
            required: false,
            is_signal: false,
            transform_function: Some(transform_fn),
        });

        let result = create_inputs_literal(&allocator, &inputs);
        let emitter = JsEmitter::new();
        let output = result.map(|e| emitter.emit_expression(&e)).unwrap_or_default();

        // Simple input: just string
        assert!(output.contains(r#"simple:"simple""#), "Simple input should be string: {}", output);

        // Signal input: [1, "signalInput"]
        assert!(
            output.contains(r#"signalInput:[1,"signalInput"]"#),
            "Signal input should have flags=1: {}",
            output
        );

        // Transform input: [2, "boolInput", "boolInput", booleanAttribute]
        // Note: The emitter may add newlines in the output for multi-line arrays,
        // so we check for key parts
        assert!(
            output.contains(r#"boolInput:[2,"boolInput","boolInput","#)
                && output.contains("booleanAttribute]"),
            "Transform input should have flags=2: {}",
            output
        );
    }

    #[test]
    fn test_compile_directive_with_features() {
        let allocator = Allocator::default();
        let type_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("FeatureDirective"), source_span: None },
            &&allocator,
        ));

        let metadata = R3DirectiveMetadata {
            name: Ident::from("FeatureDirective"),
            r#type: type_expr,
            type_span: oxc_span::Span::empty(0),
            type_argument_count: 0,
            deps: None,
            selector: Some(Ident::from("[feature]")),
            queries: Vec::new_in(&&allocator),
            view_queries: Vec::new_in(&&allocator),
            host: R3HostMetadata::new(&allocator),
            uses_on_changes: true,
            control_create: None,
            inputs: Vec::new_in(&&allocator),
            outputs: Vec::new_in(&&allocator),
            uses_inheritance: true,
            export_as: Vec::new_in(&&allocator),
            providers: None,
            is_standalone: false,
            is_signal: false,
            host_directives: Vec::new_in(&&allocator),
        };

        let result = compile_directive(&allocator, "i0", &metadata, 0, None);
        let emitter = JsEmitter::new();
        let output = emitter.emit_expression(&result.expression);

        assert!(output.contains("features"));
        assert!(output.contains("InheritDefinitionFeature"));
        assert!(output.contains("NgOnChangesFeature"));
        assert!(output.contains("standalone"));
    }

    #[test]
    fn test_compile_directive_with_export_as() {
        let allocator = Allocator::default();
        let type_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("ExportDirective"), source_span: None },
            &&allocator,
        ));

        let mut export_as = Vec::new_in(&&allocator);
        export_as.push(Ident::from("myExport"));
        export_as.push(Ident::from("otherExport"));

        let metadata = R3DirectiveMetadata {
            name: Ident::from("ExportDirective"),
            r#type: type_expr,
            type_span: oxc_span::Span::empty(0),
            type_argument_count: 0,
            deps: None,
            selector: Some(Ident::from("[export]")),
            queries: Vec::new_in(&&allocator),
            view_queries: Vec::new_in(&&allocator),
            host: R3HostMetadata::new(&allocator),
            uses_on_changes: false,
            control_create: None,
            inputs: Vec::new_in(&&allocator),
            outputs: Vec::new_in(&&allocator),
            uses_inheritance: false,
            export_as,
            providers: None,
            is_standalone: true,
            is_signal: false,
            host_directives: Vec::new_in(&&allocator),
        };

        let result = compile_directive(&allocator, "i0", &metadata, 0, None);
        let emitter = JsEmitter::new();
        let output = emitter.emit_expression(&result.expression);

        assert!(output.contains("exportAs"));
        assert!(output.contains("myExport"));
        assert!(output.contains("otherExport"));
    }

    #[test]
    fn test_compile_directive_with_compound_selector() {
        // Test that compound selectors like "ng-template[body]" are correctly parsed
        // into separate array elements: ["ng-template", "body", ""]
        // This was a bug where the selector was being kept as a single string ["ng-template[body]"]
        let allocator = Allocator::default();
        let type_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("BodyTemplateDirective"), source_span: None },
            &&allocator,
        ));

        let metadata = R3DirectiveMetadata {
            name: Ident::from("BodyTemplateDirective"),
            r#type: type_expr,
            type_span: oxc_span::Span::empty(0),
            type_argument_count: 0,
            deps: None,
            selector: Some(Ident::from("ng-template[body]")),
            queries: Vec::new_in(&&allocator),
            view_queries: Vec::new_in(&&allocator),
            host: R3HostMetadata::new(&allocator),
            uses_on_changes: false,
            control_create: None,
            inputs: Vec::new_in(&&allocator),
            outputs: Vec::new_in(&&allocator),
            uses_inheritance: false,
            export_as: Vec::new_in(&&allocator),
            providers: None,
            is_standalone: true,
            is_signal: false,
            host_directives: Vec::new_in(&&allocator),
        };

        let result = compile_directive(&allocator, "i0", &metadata, 0, None);
        let emitter = JsEmitter::new();
        let output = emitter.emit_expression(&result.expression);

        // Expected: selectors:[[["ng-template","body","",],],]
        // The selector should be parsed into separate array elements, not kept as a single string
        // Note: The emitter may insert newlines, so we check for individual elements
        assert!(
            output.contains(r#""ng-template""#),
            "Expected ng-template element in selector. Got:\n{}",
            output
        );
        assert!(
            output.contains(r#""body""#),
            "Expected body attribute in selector. Got:\n{}",
            output
        );
        // Should NOT contain the selector as a single concatenated string
        assert!(
            !output.contains(r#""ng-template[body]""#),
            "Selector should not be a single concatenated string. Got:\n{}",
            output
        );
    }

    #[test]
    fn test_compile_directive_with_element_and_class_selector() {
        // Test: button.primary should become ["button", 8, "primary"]
        // (8 = CLASS flag)
        let allocator = Allocator::default();
        let type_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("PrimaryButtonDirective"), source_span: None },
            &&allocator,
        ));

        let metadata = R3DirectiveMetadata {
            name: Ident::from("PrimaryButtonDirective"),
            r#type: type_expr,
            type_span: oxc_span::Span::empty(0),
            type_argument_count: 0,
            deps: None,
            selector: Some(Ident::from("button.primary")),
            queries: Vec::new_in(&&allocator),
            view_queries: Vec::new_in(&&allocator),
            host: R3HostMetadata::new(&allocator),
            uses_on_changes: false,
            control_create: None,
            inputs: Vec::new_in(&&allocator),
            outputs: Vec::new_in(&&allocator),
            uses_inheritance: false,
            export_as: Vec::new_in(&&allocator),
            providers: None,
            is_standalone: true,
            is_signal: false,
            host_directives: Vec::new_in(&&allocator),
        };

        let result = compile_directive(&allocator, "i0", &metadata, 0, None);
        let emitter = JsEmitter::new();
        let output = emitter.emit_expression(&result.expression);

        // Expected: selectors:[[["button",8,"primary",],],]
        // 8 is the CLASS flag
        // Note: The emitter may insert newlines, so we normalize output by removing whitespace
        let normalized = output.replace([' ', '\n', '\t'], "");
        assert!(
            normalized.contains(r#""button",8,"primary""#),
            "Expected selector with CLASS flag (8). Got:\n{}",
            output
        );
    }

    #[test]
    fn test_host_directives_input_output_mappings_use_flat_array() {
        // Issue #67: hostDirectives input/output mappings must be flat arrays
        // ["publicName", "internalName"], NOT objects {publicName: "internalName"}
        let allocator = Allocator::default();
        let type_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("TooltipTrigger"), source_span: None },
            &&allocator,
        ));

        let directive_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("BrnTooltipTrigger"), source_span: None },
            &&allocator,
        ));

        let mut host_directive_inputs = Vec::new_in(&&allocator);
        host_directive_inputs.push((Ident::from("uTooltip"), Ident::from("brnTooltipTrigger")));

        let mut host_directives = Vec::new_in(&&allocator);
        host_directives.push(R3HostDirectiveMetadata {
            directive: directive_expr,
            name_in_file: None,
            is_forward_reference: false,
            has_mapping_keys: true,
            inputs: host_directive_inputs,
            outputs: Vec::new_in(&&allocator),
        });

        let metadata = R3DirectiveMetadata {
            name: Ident::from("TooltipTrigger"),
            r#type: type_expr,
            type_span: oxc_span::Span::empty(0),
            type_argument_count: 0,
            deps: None,
            selector: Some(Ident::from("[uTooltip]")),
            queries: Vec::new_in(&&allocator),
            view_queries: Vec::new_in(&&allocator),
            host: R3HostMetadata::new(&allocator),
            uses_on_changes: false,
            control_create: None,
            inputs: Vec::new_in(&&allocator),
            outputs: Vec::new_in(&&allocator),
            uses_inheritance: false,
            export_as: Vec::new_in(&&allocator),
            providers: None,
            is_standalone: true,
            is_signal: false,
            host_directives,
        };

        let result = compile_directive(&allocator, "i0", &metadata, 0, None);
        let emitter = JsEmitter::new();
        let output = emitter.emit_expression(&result.expression);
        let normalized = output.replace([' ', '\n', '\t'], "");

        // Must contain flat array format: inputs:["brnTooltipTrigger","uTooltip"]
        // (internalName first, then publicName — matching Angular's createHostDirectivesMappingArray)
        assert!(
            normalized.contains(r#"inputs:["brnTooltipTrigger","uTooltip"]"#),
            "Host directive inputs should be flat array [\"internalName\",\"publicName\"]. Got:\n{}",
            output
        );
        // Must NOT contain object format: inputs:{uTooltip:"brnTooltipTrigger"}
        assert!(
            !normalized.contains(r#"inputs:{uTooltip:"brnTooltipTrigger"}"#),
            "Host directive inputs should NOT be object format. Got:\n{}",
            output
        );
    }

    #[test]
    fn test_host_directives_output_mappings_use_flat_array() {
        // Issue #67: output mappings must also be flat arrays
        let allocator = Allocator::default();
        let type_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("MyDirective"), source_span: None },
            &&allocator,
        ));

        let directive_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("ClickTracker"), source_span: None },
            &&allocator,
        ));

        let mut host_directive_outputs = Vec::new_in(&&allocator);
        host_directive_outputs.push((Ident::from("clicked"), Ident::from("trackClick")));

        let mut host_directives = Vec::new_in(&&allocator);
        host_directives.push(R3HostDirectiveMetadata {
            directive: directive_expr,
            name_in_file: None,
            is_forward_reference: false,
            has_mapping_keys: true,
            inputs: Vec::new_in(&&allocator),
            outputs: host_directive_outputs,
        });

        let metadata = R3DirectiveMetadata {
            name: Ident::from("MyDirective"),
            r#type: type_expr,
            type_span: oxc_span::Span::empty(0),
            type_argument_count: 0,
            deps: None,
            selector: Some(Ident::from("[myDir]")),
            queries: Vec::new_in(&&allocator),
            view_queries: Vec::new_in(&&allocator),
            host: R3HostMetadata::new(&allocator),
            uses_on_changes: false,
            control_create: None,
            inputs: Vec::new_in(&&allocator),
            outputs: Vec::new_in(&&allocator),
            uses_inheritance: false,
            export_as: Vec::new_in(&&allocator),
            providers: None,
            is_standalone: true,
            is_signal: false,
            host_directives,
        };

        let result = compile_directive(&allocator, "i0", &metadata, 0, None);
        let emitter = JsEmitter::new();
        let output = emitter.emit_expression(&result.expression);
        let normalized = output.replace([' ', '\n', '\t'], "");

        // Must contain flat array format: outputs:["trackClick","clicked"]
        // (internalName first, then publicName — matching Angular's createHostDirectivesMappingArray)
        assert!(
            normalized.contains(r#"outputs:["trackClick","clicked"]"#),
            "Host directive outputs should be flat array [\"internalName\",\"publicName\"]. Got:\n{}",
            output
        );
    }

    #[test]
    fn test_create_inputs_literal_quotes_dotted_key() {
        let allocator = Allocator::default();
        let inputs = vec![R3InputMetadata {
            class_property_name: Ident::from("fxFlexAlign.xs"),
            binding_property_name: Ident::from("fxFlexAlign.xs"),
            required: false,
            is_signal: false,
            transform_function: None,
        }];
        let expr = create_inputs_literal(&allocator, &inputs).unwrap();
        let emitter = JsEmitter::new();
        let output = emitter.emit_expression(&expr);
        assert!(
            output.contains(r#""fxFlexAlign.xs""#),
            "Dotted key should be quoted. Got:\n{output}"
        );
    }

    #[test]
    fn test_create_inputs_literal_quotes_hyphenated_key() {
        let allocator = Allocator::default();
        let inputs = vec![R3InputMetadata {
            class_property_name: Ident::from("fxFlexAlign.lt-sm"),
            binding_property_name: Ident::from("fxFlexAlign.lt-sm"),
            required: false,
            is_signal: false,
            transform_function: None,
        }];
        let expr = create_inputs_literal(&allocator, &inputs).unwrap();
        let emitter = JsEmitter::new();
        let output = emitter.emit_expression(&expr);
        assert!(
            output.contains(r#""fxFlexAlign.lt-sm""#),
            "Hyphenated key should be quoted. Got:\n{output}"
        );
    }

    #[test]
    fn test_create_inputs_literal_no_quotes_for_simple_identifier() {
        let allocator = Allocator::default();
        let inputs = vec![R3InputMetadata {
            class_property_name: Ident::from("fxFlexAlign"),
            binding_property_name: Ident::from("fxFlexAlign"),
            required: false,
            is_signal: false,
            transform_function: None,
        }];
        let expr = create_inputs_literal(&allocator, &inputs).unwrap();
        let emitter = JsEmitter::new();
        let output = emitter.emit_expression(&expr);
        // Key should be bare (unquoted), followed by colon
        assert!(
            output.contains("fxFlexAlign:"),
            "Simple identifier key should be bare. Got:\n{output}"
        );
        // Key should NOT be quoted — check that no quoted form appears before the colon
        assert!(
            !output.contains(r#""fxFlexAlign":"#),
            "Simple identifier key should not be quoted. Got:\n{output}"
        );
    }

    #[test]
    fn test_create_outputs_literal_quotes_dotted_key() {
        let allocator = Allocator::default();
        let outputs = vec![(Ident::from("activate.xs"), Ident::from("activateXs"))];
        let expr = create_outputs_literal(&allocator, &outputs).unwrap();
        let emitter = JsEmitter::new();
        let output = emitter.emit_expression(&expr);
        assert!(
            output.contains(r#""activate.xs""#),
            "Dotted output key should be quoted. Got:\n{output}"
        );
    }

    #[test]
    fn test_create_outputs_literal_no_quotes_for_simple_identifier() {
        let allocator = Allocator::default();
        let outputs = vec![(Ident::from("activate"), Ident::from("activate"))];
        let expr = create_outputs_literal(&allocator, &outputs).unwrap();
        let emitter = JsEmitter::new();
        let output = emitter.emit_expression(&expr);
        assert!(
            output.contains("activate:"),
            "Simple identifier output key should be bare. Got:\n{output}"
        );
        assert!(
            !output.contains(r#""activate":"#),
            "Simple identifier output key should not be quoted. Got:\n{output}"
        );
    }
}
