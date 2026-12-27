//! Directive compilation module.
//!
//! This module provides compilation support for Angular `@Directive` decorators,
//! ported from Angular's `render3/view/compiler.ts`.
//!
//! Directives share base functionality with components but don't have templates.
//! They can have:
//! - Selector matching
//! - Host bindings (properties, events, attributes)
//! - Inputs and outputs
//! - Content and view queries
//! - Providers
//! - Lifecycle hooks

pub(crate) mod compiler;
mod decorator;
mod definition;
mod dts_type;
mod enclosing;
mod evaluator;
mod metadata;
mod property_decorators;
mod query;

pub use compiler::{
    DirectiveCompileResult, compile_directive, compile_directive_from_metadata,
    create_inputs_literal, create_outputs_literal,
};
pub(crate) use compiler::{
    create_host_directive_mappings_array, create_host_directives_feature_arg, parse_event_target,
    parse_host_property_name,
};
pub(crate) use decorator::FailedClasses;
pub(crate) use decorator::find_directive_decorator;
pub(crate) use decorator::host_errors;
pub(crate) use decorator::{
    CtorKind, CtorScope, ImportedBase, InheritedCtor, inherited_ctor, inherited_ctor_errors,
    registers_injectable,
};
pub(crate) use decorator::{
    HostDirectiveDeclaration, declared_bindings, evaluate_host_directives, host_directives_error,
    soften_error,
};
pub(crate) use decorator::{
    HostKey, HostValue, angular_decorator_config, decorator_args, directive_flag_error,
    evaluate_host_metadata, evaluate_string_value, evaluate_style_urls, evaluate_styles,
    selector_syntax_error, styles_error,
};
pub(crate) use decorator::{
    INPUT_API, InitializerApi, MODEL_API, OUTPUT_API, OUTPUT_FROM_OBSERVABLE_API, QUERY_APIS,
    initializer_api, initializer_api_call,
};
pub use decorator::{
    StrictScope, StringConsts, collect_string_consts, decorator_io_errors,
    extract_directive_metadata, find_directive_decorator_span, injectable_param_token_error,
    param_decorator_errors, param_token_error, type_declaration,
};
#[cfg(feature = "cross_file_elision")]
pub(crate) use decorator::{
    class_bindings, first_ctor, first_ctor_of_alias, has_invalid_ctor,
    injectable_requires_valid_ctor,
};
pub(crate) use decorator::{
    class_decorator_config, config_options, config_property, extract_control_create, member_path,
    merge_by_class_property, merged_namespace_scopes, parse_decorator_io, reflected_method,
    value_error,
};
pub use definition::{DirectiveDefinitions, generate_directive_definitions};
pub(crate) use dts_type::{
    quote as ts_string_literal, quote_literal as quote_string_literal, skip_trivia,
};
#[cfg(not(feature = "cross_file_elision"))]
pub(crate) use evaluator::ForeignRef;
pub(crate) use evaluator::run_time;
#[cfg(feature = "cross_file_elision")]
pub(crate) use evaluator::{
    AliasTarget, Budget, ImportValueResolver, MAX_DEPTH, binary as binary_operation,
    es_global_function_param, imported_transform_type, is_es_global,
    to_js_string as primitive_to_string, unary as unary_operation,
};
#[cfg(feature = "cross_file_elision")]
pub use evaluator::{
    DeclarationKind, ForeignRef, StaticValue, TransformFunction, core_enum_member,
};
pub(crate) use evaluator::{
    Evaluator, FileScope, ListedOrigins, Prop, RefKind, Tracer, Value, evaluate_boolean,
    evaluate_core_enum, input_transform_types, value_node_span,
};
pub use metadata::{
    ControlCreate, NameInFile, QueryPredicate, R3DirectiveMetadata, R3DirectiveMetadataBuilder,
    R3HostDirectiveMetadata, R3HostMetadata, R3InputMetadata, R3QueryMetadata,
};
pub(crate) use metadata::{
    MemberHostBindings, has_animate_leave_host_binding, merge_host_bindings, strip_host_key,
    template_uses_animate_leave, template_uses_animations,
};
#[cfg(feature = "cross_file_elision")]
pub(crate) use property_decorators::{CLASS_DECORATORS, extract_content_queries_in};
pub(crate) use property_decorators::{
    IO_ACCESS, QUERY_ACCESS, initializer_api_access_error, literal_alias, member_access_level,
    member_name, signal_query_call_error,
};
pub(crate) use property_decorators::{
    angular_class_decorator, angular_core_decorator, angular_core_identifier,
    angular_member_decorator, angular_param_decorator, decorator_written_name, forward_ref_target,
    is_angular_core_decorator, parse_decorator_queries, try_parse_signal_input,
    try_parse_signal_model, try_parse_signal_output, try_unwrap_forward_ref, unwrap_expression,
    unwrap_initializer_api_expr,
};
pub use property_decorators::{
    extract_class_queries, extract_content_queries, extract_host_bindings, extract_host_listeners,
    extract_input_metadata, extract_input_metadata_in, extract_output_metadata,
    extract_output_metadata_in, extract_view_queries, find_angular_class_decorator,
};
pub(crate) use query::split_query_predicate;
pub use query::{create_content_queries_function, create_view_queries_function};
