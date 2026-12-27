//! Component metadata extraction and transformation.
//!
//! This module provides functionality to:
//! - Extract `@Component` decorator metadata from TypeScript classes
//! - Generate ɵcmp/ɵfac component definitions
//! - Transform Angular component files for build tool integration
//! - Support HMR (Hot Module Replacement) workflows

mod ambient_enum_reads;
mod class_errors;
#[cfg(feature = "cross_file_elision")]
mod cross_file_elision;
mod decorator;
mod decorator_errors;
#[cfg(feature = "cross_file_elision")]
mod decorator_metadata;
mod defer_resolver;
mod deferred_imports;
mod deferred_symbols;
mod definition;
mod dependency;
mod dropped_decorators;
mod forwarded_lists;
mod hmr_fingerprint;
mod hoist;
mod host_directive_errors;
mod import_elision;
mod inherited_constructor;
pub(crate) mod lib_type_names;
mod merged_namespaces;
mod metadata;
#[cfg(feature = "cross_file_elision")]
pub mod metadata_reader;
mod namespace_registry;
mod partial_scope;
mod scope_errors;
pub(crate) mod signal_debug_name;
mod source_locations;
pub use source_locations::cook_literal;
mod transform;
#[cfg(feature = "cross_file_elision")]
pub(crate) mod tsconfig_lib;
mod type_keys;
#[cfg(feature = "cross_file_elision")]
mod value_types;

#[cfg(feature = "cross_file_elision")]
pub(crate) use cross_file_elision::is_declaration_file;
#[cfg(feature = "cross_file_elision")]
pub use cross_file_elision::{CrossFileAnalyzer, ModuleCache, TypesResolver};
pub use decorator::extract_component_metadata;
pub(crate) use decorator::find_component_decorator;
pub(crate) use decorator_errors::{has_wrong_arguments, primary_decorator};
pub(crate) use definition::create_directive_reference;
pub use definition::{
    ComponentDefinitions, const_value_to_expression, generate_component_definitions,
};
pub use dependency::{
    FactoryTarget, InjectFlags, R3DependencyMetadata, compile_inject_dependencies,
    generate_factory_di_args, get_inject_fn_name,
};
pub use hmr_fingerprint::{ComponentHmrFingerprint, component_hmr_fingerprint};
#[cfg(feature = "cross_file_elision")]
pub(crate) use host_directive_errors::{
    FileInfo, HostDirective, HostDirectiveWalk, host_directive,
};
pub use import_elision::ImportElisionAnalyzer;
pub(crate) use metadata::ImportedName;
pub use metadata::{
    AngularVersion, ChangeDetectionStrategy, ComponentMetadata, DeclarationListEmitMode,
    HostDirectiveMetadata, HostMetadata, ImportRef, LegacyControls, LifecycleMetadata, Prerelease,
    TemplateDependency, TemplateDependencyKind, ViewEncapsulation,
};
pub use namespace_registry::{FileNames, NamespaceRegistry};
pub use transform::{
    CompiledComponent, ComponentHmrUpdate, ComponentHmrUpdateInput, ComponentResourceUrls,
    HmrComponent, HmrTemplateCompileOutput, HostMetadataInput, ImportInfo, ImportMap, InlineStyle,
    LinkerHostBindingOutput, LinkerTemplateOutput, LinkerTemplateSyntax, ProcessedStyle,
    ResolvedResources, TemplateCompileOutput, TransformOptions, TransformResult, build_import_map,
    compile_component_hmr_update, compile_component_template, compile_for_hmr,
    compile_host_bindings_for_linker, compile_template_for_hmr, compile_template_for_linker,
    compile_template_to_js, compile_template_to_js_with_options, extract_component_resource_urls,
    extract_component_resources, transform_angular_file,
};
pub(crate) use transform::{names_lib_type_token, type_name_binds_nested};
