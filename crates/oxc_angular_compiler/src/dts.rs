//! Angular `.d.ts` type declaration generation.
//!
//! This module generates the static type declarations that should be added
//! to `.d.ts` files for Angular library builds. These declarations enable
//! Angular's template type-checking system to work with pre-compiled libraries.
//!
//! The generated declarations reference `@angular/core` through
//! `core_namespace` — `i0` uniquified (`i0_1`, `i0_2`, …) against every
//! identifier in the ORIGINAL `.ts` file. That mirrors upstream's
//! `IvyDeclarationDtsTransform`, whose `ImportManager`
//! (`presetImportManagerForceNamespaceImports`) dedupes against the
//! original `SourceFile.identifiers` and never reuses an existing
//! namespace import — so the alias always matches the JS emit's.
//! Consumers must ensure their `.d.ts` files include a matching
//! `import * as <ns> from "@angular/core";`.
//!
//! Reference: Angular's `IvyDeclarationDtsTransform` in
//! `packages/compiler-cli/src/ngtsc/transform/src/declaration.ts`

use std::collections::HashMap;

use crate::component::{
    AngularVersion, ComponentMetadata, HostDirectiveMetadata, R3DependencyMetadata,
};
use crate::directive::{R3DirectiveMetadata, R3InputMetadata, ts_string_literal};
use crate::injectable::InjectableMetadata;
use crate::ng_module::NgModuleMetadata;
use crate::pipe::PipeMetadata;
use crate::service::ServiceMetadata;
use crate::util::lone_surrogate::{Piece, has_lone_surrogate, pieces};
use indexmap::IndexMap;
use oxc_str::Ident;

/// A `.d.ts` type declaration for an Angular class.
///
/// Contains the class name and the static member declarations
/// that should be injected into the corresponding `.d.ts` class.
#[derive(Debug, Clone, Default)]
pub struct DtsDeclaration {
    /// The name of the class; dotted (`NS.App`) for a `namespace` member.
    pub class_name: String,
    /// The static member declarations to add to the class body in `.d.ts`.
    /// This is a newline-separated string of `static` property declarations.
    ///
    /// Example:
    /// ```text
    /// static ɵfac: i0.ɵɵFactoryDeclaration<MyComponent, never>;
    /// static ɵcmp: i0.ɵɵComponentDeclaration<MyComponent, "app-my", never, {}, {}, never, never, true, never>;
    /// ```
    pub members: String,
    /// Module specifier for every namespace alias the members reference
    /// (alias → specifier: `i0` → `"@angular/core"` for `i0.ɵɵCmp` and
    /// `i0.Signal`, `i1` → `"./dep"` for `typeof i1.SomeDirective` in
    /// host directives and NgModule lists). The `.d.ts` numbers its own
    /// aliases, apart from the JS. Consumers must emit
    /// `import * as <alias> from "<specifier>"` for each — or rewrite the
    /// heads to their own canonical aliases — matching what upstream's
    /// `IvyDeclarationDtsTransform` `ImportManager` produces.
    /// Populated by the transform, which knows each alias's module;
    /// empty when the members reference no namespace at all.
    pub namespace_imports: IndexMap<String, String>,
}

/// The type argument of the `ɵɵInjectableDeclaration` that types `ɵprov`
/// (compiler's `createInjectableType`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProvType {
    /// `any`, from v22.2.0-next.6 on.
    Any,
    /// The class, with `any` for each of its type parameters.
    Class,
}

impl ProvType {
    /// What `version` writes; an unknown one is taken for the latest.
    pub fn of(version: Option<AngularVersion>) -> Self {
        if version.is_none_or(|v| v.types_injectables_as_any()) { Self::Any } else { Self::Class }
    }

    /// The declaration of `ɵprov` for a class with the type `class_type`.
    fn declaration(self, core_namespace: &str, class_type: &str) -> String {
        let argument = match self {
            Self::Any => "any",
            Self::Class => class_type,
        };
        format!("static ɵprov: {core_namespace}.ɵɵInjectableDeclaration<{argument}>;")
    }
}

// =============================================================================
// Component Declarations
// =============================================================================

/// Generate `.d.ts` declarations for a `@Component` class.
///
/// Produces:
/// - `static ɵfac: {core_namespace}.ɵɵFactoryDeclaration<T, CtorDeps>;`
/// - `static ɵcmp: {core_namespace}.ɵɵComponentDeclaration<T, Selector, ExportAs, InputMap, OutputMap, QueryFields, NgContentSelectors, IsStandalone, HostDirectives, IsSignal>;`
pub fn generate_component_dts(
    core_namespace: &str,
    metadata: &ComponentMetadata,
    type_argument_count: u32,
    content_query_names: &[String],
    prov_type: Option<ProvType>,
    ng_content_selectors: &[String],
    accept_types: &HashMap<String, String>,
    host_directive_types: &[String],
) -> DtsDeclaration {
    let class_name = metadata.class_name.as_str();
    let type_with_params = type_with_parameters(class_name, type_argument_count);

    // ɵfac declaration
    let ctor_deps_type = generate_ctor_deps_type_from_component_deps(
        metadata.constructor_deps.as_ref().map(|v| v.as_slice() as &[R3DependencyMetadata]),
    );
    let fac = format!(
        "static ɵfac: {core_namespace}.ɵɵFactoryDeclaration<{type_with_params}, {ctor_deps_type}>;"
    );

    // ɵcmp declaration
    let selector = match &metadata.selector {
        Some(s) => {
            // Remove newlines from selector (matching Angular TS behavior)
            let cleaned = s.as_str().replace('\n', "");
            format!("\"{}\"", escape_dts_string(&cleaned))
        }
        None => "\"ng-component\"".to_string(),
    };

    let export_as = if metadata.export_as.is_empty() {
        "never".to_string()
    } else {
        format!(
            "[{}]",
            metadata
                .export_as
                .iter()
                .map(|e| format!("\"{}\"", escape_dts_string(e.as_str())))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };

    let input_map = generate_input_map_type(&metadata.inputs);
    let output_map = generate_output_map_type(&metadata.outputs);

    let query_fields = if content_query_names.is_empty() {
        "never".to_string()
    } else {
        format!(
            "[{}]",
            content_query_names
                .iter()
                .map(|name| format!("\"{}\"", escape_dts_string(name)))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };

    // NgContentSelectors: format as tuple type from template ng-content selectors
    let ng_content_selectors = if ng_content_selectors.is_empty() {
        "never".to_string()
    } else {
        format!(
            "[{}]",
            ng_content_selectors
                .iter()
                .map(|s| format!("\"{}\"", escape_dts_string(s)))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };

    let is_standalone = if metadata.standalone { "true" } else { "false" };

    let host_directives = if metadata.host_directives.is_empty() {
        "never".to_string()
    } else {
        generate_host_directives_type_from_component(
            &metadata.host_directives,
            host_directive_types,
        )
    };

    let mut type_params = vec![
        type_with_params.clone(),
        selector,
        export_as,
        input_map,
        output_map,
        query_fields,
        ng_content_selectors,
        is_standalone.to_string(),
        host_directives,
    ];

    if metadata.is_signal {
        type_params.push("true".to_string());
    }

    let cmp = format!(
        "static ɵcmp: {core_namespace}.ɵɵComponentDeclaration<{}>;",
        type_params.join(", ")
    );

    let mut members = format!("{fac}\n{cmp}");

    // Add ɵprov if @Injectable is also present
    if let Some(prov_type) = prov_type {
        members.push('\n');
        members.push_str(&prov_type.declaration(core_namespace, &type_with_params));
    }

    // Add ngAcceptInputType_* fields for non-signal inputs with transform functions
    generate_input_transform_fields(&metadata.inputs, accept_types, &mut members);

    DtsDeclaration {
        class_name: class_name.to_string(),
        members,
        namespace_imports: IndexMap::new(),
    }
}

// =============================================================================
// Directive Declarations
// =============================================================================

/// Generate `.d.ts` declarations for a `@Directive` class.
///
/// Produces:
/// - `static ɵfac: {core_namespace}.ɵɵFactoryDeclaration<T, CtorDeps>;`
/// - `static ɵdir: {core_namespace}.ɵɵDirectiveDeclaration<T, Selector, ExportAs, InputMap, OutputMap, QueryFields, never, IsStandalone, HostDirectives, IsSignal>;`
pub fn generate_directive_dts(
    core_namespace: &str,
    metadata: &R3DirectiveMetadata,
    prov_type: Option<ProvType>,
    accept_types: &HashMap<String, String>,
    host_directive_types: &[String],
) -> DtsDeclaration {
    let class_name = metadata.name.as_str();
    let type_with_params = type_with_parameters(class_name, metadata.type_argument_count);

    // ɵfac declaration
    let ctor_deps_type =
        generate_ctor_deps_type_from_factory_deps(metadata.deps.as_ref().map(|v| v.as_slice()));
    let fac = format!(
        "static ɵfac: {core_namespace}.ɵɵFactoryDeclaration<{type_with_params}, {ctor_deps_type}>;"
    );

    // ɵdir declaration
    let selector = match &metadata.selector {
        Some(s) => {
            let cleaned = s.as_str().replace('\n', "");
            format!("\"{}\"", escape_dts_string(&cleaned))
        }
        None => "never".to_string(),
    };

    let export_as = if metadata.export_as.is_empty() {
        "never".to_string()
    } else {
        format!(
            "[{}]",
            metadata
                .export_as
                .iter()
                .map(|e| format!("\"{}\"", escape_dts_string(e.as_str())))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };

    let input_map = generate_input_map_type(&metadata.inputs);
    let output_map = generate_output_map_type(&metadata.outputs);

    let query_fields = if metadata.queries.is_empty() {
        "never".to_string()
    } else {
        format!(
            "[{}]",
            metadata
                .queries
                .iter()
                .map(|q| format!("\"{}\"", escape_dts_string(q.property_name.as_str())))
                .collect::<Vec<_>>()
                .join(", ")
        )
    };

    // NgContentSelectors is always `never` for directives
    let ng_content_selectors = "never";

    let is_standalone = if metadata.is_standalone { "true" } else { "false" };

    let host_directives = if metadata.host_directives.is_empty() {
        "never".to_string()
    } else {
        generate_host_directives_type_from_directive(
            &metadata.host_directives,
            host_directive_types,
        )
    };

    let mut type_params = vec![
        type_with_params.clone(),
        selector,
        export_as,
        input_map,
        output_map,
        query_fields,
        ng_content_selectors.to_string(),
        is_standalone.to_string(),
        host_directives,
    ];

    if metadata.is_signal {
        type_params.push("true".to_string());
    }

    let dir = format!(
        "static ɵdir: {core_namespace}.ɵɵDirectiveDeclaration<{}>;",
        type_params.join(", ")
    );

    let mut members = format!("{fac}\n{dir}");

    if let Some(prov_type) = prov_type {
        members.push('\n');
        members.push_str(&prov_type.declaration(core_namespace, &type_with_params));
    }

    // Add ngAcceptInputType_* fields for non-signal inputs with transform functions
    generate_input_transform_fields(&metadata.inputs, accept_types, &mut members);

    DtsDeclaration {
        class_name: class_name.to_string(),
        members,
        namespace_imports: IndexMap::new(),
    }
}

// =============================================================================
// Pipe Declarations
// =============================================================================

/// Generate `.d.ts` declarations for a `@Pipe` class.
///
/// Produces:
/// - `static ɵfac: {core_namespace}.ɵɵFactoryDeclaration<T, CtorDeps>;`
/// - `static ɵpipe: {core_namespace}.ɵɵPipeDeclaration<T, Name, IsStandalone>;`
pub fn generate_pipe_dts(
    core_namespace: &str,
    metadata: &PipeMetadata,
    type_argument_count: u32,
    prov_type: Option<ProvType>,
) -> DtsDeclaration {
    let class_name = metadata.class_name.as_str();
    let type_with_params = type_with_parameters(class_name, type_argument_count);

    // ɵfac declaration
    let ctor_deps_type =
        generate_ctor_deps_type_from_factory_deps(metadata.deps.as_ref().map(|v| v.as_slice()));
    let fac = format!(
        "static ɵfac: {core_namespace}.ɵɵFactoryDeclaration<{type_with_params}, {ctor_deps_type}>;"
    );

    // ɵpipe declaration
    let pipe_name = match &metadata.pipe_name {
        Some(name) => format!("\"{}\"", escape_dts_string(name.as_str())),
        None => "null".to_string(),
    };

    let is_standalone = if metadata.standalone { "true" } else { "false" };

    let pipe = format!(
        "static ɵpipe: {core_namespace}.ɵɵPipeDeclaration<{type_with_params}, {pipe_name}, {is_standalone}>;"
    );

    let mut members = format!("{fac}\n{pipe}");

    if let Some(prov_type) = prov_type {
        members.push('\n');
        members.push_str(&prov_type.declaration(core_namespace, &type_with_params));
    }

    DtsDeclaration {
        class_name: class_name.to_string(),
        members,
        namespace_imports: IndexMap::new(),
    }
}

// =============================================================================
// NgModule Declarations
// =============================================================================

/// Generate `.d.ts` declarations for a `@NgModule` class.
///
/// Produces:
/// - `static ɵfac: {core_namespace}.ɵɵFactoryDeclaration<T, CtorDeps>;`
/// - `static ɵmod: {core_namespace}.ɵɵNgModuleDeclaration<T, Declarations, Imports, Exports>;`
/// - `static ɵinj: {core_namespace}.ɵɵInjectorDeclaration<T>;`
///
/// `lists` holds the type reference of each class in `declarations`,
/// `imports` and `exports` (`Local`, `i1.Dep`).
///
/// `T` has the type arguments of a generic class (`Local<any>`), as in the
/// other declarations. ngtsc writes the bare name for an NgModule
/// (`typeArgumentCount: 0`), which doesn't type-check (TS2314).
pub fn generate_ng_module_dts(
    core_namespace: &str,
    metadata: &NgModuleMetadata,
    type_argument_count: u32,
    prov_type: Option<ProvType>,
    lists: [&[String]; 3],
) -> DtsDeclaration {
    let class_name = metadata.class_name.as_str();
    let type_with_params = type_with_parameters(class_name, type_argument_count);

    // ɵfac declaration
    let ctor_deps_type =
        generate_ctor_deps_type_from_factory_deps(metadata.deps.as_ref().map(|v| v.as_slice()));
    let fac = format!(
        "static ɵfac: {core_namespace}.ɵɵFactoryDeclaration<{type_with_params}, {ctor_deps_type}>;"
    );

    // ɵmod declaration: `typeof` of each class, like `tupleTypeOf` in
    // compiler/src/render3/r3_module_compiler.ts.
    let [declarations_type, imports_type, exports_type] = lists.map(tuple_type_of);

    let mod_decl = format!(
        "static ɵmod: {core_namespace}.ɵɵNgModuleDeclaration<{type_with_params}, {declarations_type}, {imports_type}, {exports_type}>;"
    );

    // ɵinj declaration
    let inj = format!("static ɵinj: {core_namespace}.ɵɵInjectorDeclaration<{type_with_params}>;");

    let mut members = format!("{fac}\n{mod_decl}\n{inj}");

    if let Some(prov_type) = prov_type {
        members.push('\n');
        members.push_str(&prov_type.declaration(core_namespace, &type_with_params));
    }

    DtsDeclaration {
        class_name: class_name.to_string(),
        members,
        namespace_imports: IndexMap::new(),
    }
}

// =============================================================================
// Injectable Declarations
// =============================================================================

/// Generate `.d.ts` declarations for a standalone `@Injectable` class.
///
/// Produces:
/// - `static ɵfac: {core_namespace}.ɵɵFactoryDeclaration<T, CtorDeps>;`
/// - `static ɵprov: {core_namespace}.ɵɵInjectableDeclaration<any>;` (see [`ProvType`])
pub fn generate_injectable_dts(
    core_namespace: &str,
    metadata: &InjectableMetadata,
    type_argument_count: u32,
    prov_type: ProvType,
) -> DtsDeclaration {
    let class_name = metadata.class_name.as_str();
    let type_with_params = type_with_parameters(class_name, type_argument_count);

    // ɵfac declaration
    let ctor_deps_type =
        generate_ctor_deps_type_from_factory_deps(metadata.deps.as_ref().map(|v| v.as_slice()));
    let fac = format!(
        "static ɵfac: {core_namespace}.ɵɵFactoryDeclaration<{type_with_params}, {ctor_deps_type}>;"
    );

    // ɵprov declaration
    let prov = prov_type.declaration(core_namespace, &type_with_params);

    let members = format!("{fac}\n{prov}");

    DtsDeclaration {
        class_name: class_name.to_string(),
        members,
        namespace_imports: IndexMap::new(),
    }
}

// =============================================================================
// Service Declarations (Angular v22+ `@Service`)
// =============================================================================

/// Generate `.d.ts` declarations for a `@Service`-decorated class.
///
/// The shape is identical to `@Injectable` (the `.d.ts` type is reused for
/// downstream consumers — see upstream `service_compiler.ts:55` which calls
/// `createInjectableType`). The ctor deps tuple is always `never` because
/// `@Service` ɵfac is generated with empty deps.
pub fn generate_service_dts(
    core_namespace: &str,
    metadata: &ServiceMetadata,
    type_argument_count: u32,
    prov_type: ProvType,
) -> DtsDeclaration {
    let class_name = metadata.class_name.as_str();
    let type_with_params = type_with_parameters(class_name, type_argument_count);

    let fac =
        format!("static ɵfac: {core_namespace}.ɵɵFactoryDeclaration<{type_with_params}, never>;");
    let prov = prov_type.declaration(core_namespace, &type_with_params);

    let members = format!("{fac}\n{prov}");

    DtsDeclaration {
        class_name: class_name.to_string(),
        members,
        namespace_imports: IndexMap::new(),
    }
}

// =============================================================================
// Helper Functions
// =============================================================================

/// `[typeof A, typeof i1.B]` for type references, `never` when empty.
fn tuple_type_of(refs: &[String]) -> String {
    if refs.is_empty() {
        return "never".to_string();
    }
    let types: Vec<String> = refs.iter().map(|r| format!("typeof {r}")).collect();
    format!("[{}]", types.join(", "))
}

/// Generate the type parameter `T` with any generic params filled as `any`.
///
/// For `class Foo<A, B>`, produces `Foo<any, any>`.
/// For `class Foo`, produces `Foo`.
fn type_with_parameters(class_name: &str, count: u32) -> String {
    if count == 0 {
        class_name.to_string()
    } else {
        let params: Vec<&str> = (0..count).map(|_| "any").collect();
        format!("{}<{}>", class_name, params.join(", "))
    }
}

/// Shared helper: given an iterator of per-dependency info tuples, produce the
/// constructor deps type string (`never` or a tuple type like
/// `[null, { attribute: "title"; optional: true; }, null]`).
///
/// Each tuple element is `(attribute_entry, optional, host, self_, skip_self)`.
/// `attribute_entry` is the pre-formatted `attribute: …` string fragment when
/// the dependency has an attribute flag (e.g. `attribute: "title"` or
/// `attribute: string`), or `None` otherwise.
fn generate_ctor_deps_type(
    deps: impl Iterator<Item = (Option<String>, bool, bool, bool, bool)>,
) -> String {
    let dep_types: Vec<Option<String>> = deps
        .map(|(attribute_entry, optional, host, self_, skip_self)| {
            let mut entries: Vec<String> = Vec::new();
            if let Some(attr) = attribute_entry {
                entries.push(attr);
            }
            if optional {
                entries.push("optional: true".to_string());
            }
            if host {
                entries.push("host: true".to_string());
            }
            if self_ {
                entries.push("self: true".to_string());
            }
            if skip_self {
                entries.push("skipSelf: true".to_string());
            }
            if entries.is_empty() { None } else { Some(format!("{{ {}; }}", entries.join("; "))) }
        })
        .collect();

    let has_types = dep_types.iter().any(|t| t.is_some());
    if !has_types {
        "never".to_string()
    } else {
        let entries: Vec<String> =
            dep_types.into_iter().map(|t| t.unwrap_or_else(|| "null".to_string())).collect();
        format!("[{}]", entries.join(", "))
    }
}

/// Generate the constructor deps type parameter for `ɵɵFactoryDeclaration`.
///
/// Returns `never` if no dependency has any special flags (attribute, optional, host, self, skipSelf).
/// Otherwise returns a tuple type like `[null, { attribute: "title"; optional: true; }, null]`.
fn generate_ctor_deps_type_from_component_deps(deps: Option<&[R3DependencyMetadata]>) -> String {
    match deps {
        None => "never".to_string(),
        Some(deps) => generate_ctor_deps_type(deps.iter().map(|d| {
            // As ngtsc's `createCtorDepType`: the attribute name's literal type.
            let attribute_entry = d.is_attribute.then(|| match &d.attribute_name {
                Some(name) => format!("attribute: \"{}\"", escape_dts_string(name.as_str())),
                None => "attribute: unknown".to_string(),
            });
            (attribute_entry, d.optional, d.host, d.self_, d.skip_self)
        })),
    }
}

/// Generate the constructor deps type from directive/pipe/ngmodule/injectable deps.
///
/// Uses the factory module's `R3DependencyMetadata` which is used by directives,
/// pipes, NgModules, and injectables.
///
/// Returns `never` if no dependency has any special flags (attribute, optional, host, self, skipSelf),
/// or one has no usable token.
/// Otherwise returns a tuple type like `[null, { attribute: "title"; optional: true; }, null]`.
fn generate_ctor_deps_type_from_factory_deps(
    deps: Option<&[crate::factory::R3DependencyMetadata]>,
) -> String {
    use crate::output::ast::{LiteralValue, OutputExpression};
    match deps {
        None => "never".to_string(),
        // The `'invalid'` deps of ngtsc, whose factory is `ɵɵinvalidFactory()`.
        Some(deps) if deps.iter().any(crate::factory::R3DependencyMetadata::is_invalid) => {
            "never".to_string()
        }
        Some(deps) => generate_ctor_deps_type(deps.iter().map(|d| {
            // As ngtsc's `createCtorDepType`: the attribute name's literal type.
            let attribute_entry = d.attribute_name_type.as_ref().map(|name| match name {
                OutputExpression::Literal(lit) => match &lit.value {
                    LiteralValue::String(name) => {
                        format!("attribute: \"{}\"", escape_dts_string(name.as_str()))
                    }
                    _ => "attribute: unknown".to_string(),
                },
                _ => "attribute: unknown".to_string(),
            });
            (attribute_entry, d.optional, d.host, d.self_, d.skip_self)
        })),
    }
}

/// Generate `ngAcceptInputType_*` static fields for non-signal inputs with transform functions.
///
/// When an input has a `transform` function (e.g., `@Input({transform: booleanAttribute})`),
/// Angular generates a static field typed with the transform's first parameter:
/// ```text
/// static ngAcceptInputType_disabled: boolean | string;
/// ```
/// This enables template type-checking to know that transformed inputs accept wider types.
///
/// Signal inputs do NOT generate these fields (they capture WriteT within the InputSignal type).
///
/// `accept_types` maps input names to that type (see
/// `directive::input_transform_types`). A transform whose signature isn't known
/// takes `unknown`.
fn generate_input_transform_fields(
    inputs: &[R3InputMetadata],
    accept_types: &HashMap<String, String>,
    members: &mut String,
) {
    for input in inputs {
        if !input.is_signal && input.transform_function.is_some() {
            let name = input.class_property_name.as_str();
            let field = format!("ngAcceptInputType_{name}");
            // ngtsc quotes the name only when Angular's `isUnsafeObjectKey`
            // (`/[-.]/`) matches; any other name is printed as written. A lone
            // surrogate is quoted too: ngtsc writes it raw, as U+FFFD, which
            // is not valid TypeScript.
            let field = if field.contains(['-', '.']) || has_lone_surrogate(&field) {
                ts_string_literal(&field)
            } else {
                field
            };
            let ty = accept_types.get(name).map_or("unknown", String::as_str);
            members.push_str(&format!("\nstatic {field}: {ty};"));
        }
    }
}

/// Generate the input map type for `ɵɵComponentDeclaration` / `ɵɵDirectiveDeclaration`.
///
/// Produces a TypeScript object literal type like:
/// ```text
/// { "name": { "alias": "name"; "required": false; }; "value": { "alias": "aliasedValue"; "required": true; "isSignal": true; }; }
/// ```
fn generate_input_map_type(inputs: &[R3InputMetadata]) -> String {
    if inputs.is_empty() {
        return "{}".to_string();
    }

    let entries: Vec<String> = inputs
        .iter()
        .map(|input| {
            let key = escape_dts_string(input.class_property_name.as_str());
            let alias = escape_dts_string(input.binding_property_name.as_str());
            let required = if input.required { "true" } else { "false" };

            let mut props = format!("\"alias\": \"{alias}\"; \"required\": {required};");
            if input.is_signal {
                props.push_str(" \"isSignal\": true;");
            }

            format!("\"{key}\": {{ {props} }};")
        })
        .collect();

    format!("{{ {} }}", entries.join(" "))
}

/// Generate the output map type.
///
/// Produces: `{ "clicked": "clicked"; "valueChanged": "onChange"; }`
fn generate_output_map_type(outputs: &[(Ident, Ident)]) -> String {
    if outputs.is_empty() {
        return "{}".to_string();
    }

    let entries: Vec<String> = outputs
        .iter()
        .map(|(class_name, binding_name)| {
            format!(
                "\"{}\": \"{}\";",
                escape_dts_string(class_name.as_str()),
                escape_dts_string(binding_name.as_str())
            )
        })
        .collect();

    format!("{{ {} }}", entries.join(" "))
}

/// Generate the host directives type from component host directives.
/// `types` holds the type reference of each directive; the local name is
/// used for a missing one.
fn generate_host_directives_type_from_component(
    host_directives: &[HostDirectiveMetadata],
    types: &[String],
) -> String {
    let entries: Vec<String> = host_directives
        .iter()
        .enumerate()
        .map(|(i, hd)| {
            let directive = types.get(i).map_or(hd.directive.as_str(), String::as_str);
            host_directive_type(directive, &hd.inputs, &hd.outputs)
        })
        .collect();
    format!("[{}]", entries.join(", "))
}

/// Generate the host directives type from directive host directives.
/// `types` holds the type reference of each directive; a missing one is
/// read from its expression.
fn generate_host_directives_type_from_directive(
    host_directives: &[crate::directive::R3HostDirectiveMetadata],
    types: &[String],
) -> String {
    let entries: Vec<String> = host_directives
        .iter()
        .enumerate()
        .map(|(i, hd)| {
            let directive = types
                .get(i)
                .cloned()
                .unwrap_or_else(|| extract_directive_name_from_expr(&hd.directive));
            host_directive_type(&directive, &hd.inputs, &hd.outputs)
        })
        .collect();
    format!("[{}]", entries.join(", "))
}

/// One host directive's type, like ngtsc's `createHostDirectivesType`:
/// `{ directive: typeof X; inputs: { "field": "alias"; }; outputs: {}; }`.
/// The mappings are stored as (publicName, internalName) pairs and written
/// keyed by the host directive's own field, as ngtsc's
/// `stringMapAsLiteralExpression` writes its `{ field: alias }` map.
fn host_directive_type(
    directive: &str,
    inputs: &[(Ident<'_>, Ident<'_>)],
    outputs: &[(Ident<'_>, Ident<'_>)],
) -> String {
    let map = |pairs: &[(Ident<'_>, Ident<'_>)]| {
        if pairs.is_empty() {
            return "{}".to_string();
        }
        let entries: String = pairs
            .iter()
            .map(|(public, internal)| {
                format!(
                    " \"{}\": \"{}\";",
                    escape_dts_string(internal.as_str()),
                    escape_dts_string(public.as_str())
                )
            })
            .collect();
        format!("{{{entries} }}")
    };
    format!(
        "{{ directive: typeof {directive}; inputs: {}; outputs: {}; }}",
        map(inputs),
        map(outputs)
    )
}

/// Extract a directive name from an `OutputExpression`.
///
/// Handles:
/// - `ReadVar`: simple variable name (e.g. `SomeDirective`)
/// - `ReadProp`: namespace-qualified reference (e.g. `i1.SomeDirective`)
/// - `External`: external module reference, using the export name
pub(crate) fn extract_directive_name_from_expr(
    expr: &crate::output::ast::OutputExpression,
) -> String {
    match expr {
        crate::output::ast::OutputExpression::ReadVar(read_var) => {
            read_var.name.as_str().to_string()
        }
        crate::output::ast::OutputExpression::ReadProp(read_prop) => {
            let receiver = extract_directive_name_from_expr(&read_prop.receiver);
            format!("{}.{}", receiver, read_prop.name.as_str())
        }
        crate::output::ast::OutputExpression::ReadKey(read_key) => {
            let receiver = extract_directive_name_from_expr(&read_key.receiver);
            match &*read_key.index {
                crate::output::ast::OutputExpression::Literal(lit) => match &lit.value {
                    crate::output::ast::LiteralValue::String(name) => {
                        export_member(&receiver, name)
                    }
                    _ => panic!("Unexpected key in host directive type"),
                },
                _ => panic!("Unexpected key in host directive type"),
            }
        }
        crate::output::ast::OutputExpression::External(external) => match &external.value.name {
            Some(name) => name.as_str().to_string(),
            None => panic!("ExternalExpr in host directive has no export name"),
        },
        other => {
            panic!(
                "Unexpected OutputExpression variant in host directive type: {:?}",
                std::mem::discriminant(other)
            )
        }
    }
}

/// The type of the export `export` of the namespace `base`: `i1.Dep`, or
/// `i1["s-dir"]` for an export name that isn't an identifier name (TS reads
/// `typeof i1["s-dir"]` as `(typeof i1)["s-dir"]`; ngtsc writes
/// `typeof i1.s-dir`, which does not parse).
pub(crate) fn export_member(base: &str, export: &str) -> String {
    if oxc_syntax::identifier::is_identifier_name(export) {
        format!("{base}.{export}")
    } else {
        format!("{base}[{}]", crate::directive::ts_string_literal(export))
    }
}

/// Escape a string for use in a TypeScript `.d.ts` string literal type.
fn escape_dts_string(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for piece in pieces(s) {
        match piece {
            Piece::Char('\\') => out.push_str("\\\\"),
            Piece::Char('"') => out.push_str("\\\""),
            Piece::Char('\n') => out.push_str("\\n"),
            Piece::Char('\r') => out.push_str("\\r"),
            Piece::Char('\t') => out.push_str("\\t"),
            // Text outside ASCII is escaped per UTF-16 code unit, as the
            // TypeScript printer escapes the literal types ngtsc creates.
            Piece::Char(c) if !c.is_ascii() => {
                for unit in c.encode_utf16(&mut [0u16; 2]) {
                    let _ = std::fmt::Write::write_fmt(&mut out, format_args!("\\u{unit:04X}"));
                }
            }
            Piece::Char(c) => out.push(c),
            // A stored lone surrogate is printed as its `\uXXXX` escape.
            Piece::Lone(unit) => {
                let _ = std::fmt::Write::write_fmt(&mut out, format_args!("\\u{unit:04X}"));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_type_with_parameters_no_params() {
        assert_eq!(type_with_parameters("MyComponent", 0), "MyComponent");
    }

    #[test]
    fn test_type_with_parameters_with_params() {
        assert_eq!(type_with_parameters("MyComponent", 2), "MyComponent<any, any>");
    }

    #[test]
    fn test_escape_dts_string() {
        assert_eq!(escape_dts_string("hello"), "hello");
        assert_eq!(escape_dts_string(r#"he"llo"#), r#"he\"llo"#);
        assert_eq!(escape_dts_string(r"he\llo"), r"he\\llo");
        assert_eq!(escape_dts_string("line1\nline2"), "line1\\nline2");
        assert_eq!(escape_dts_string("col1\tcol2"), "col1\\tcol2");
        assert_eq!(escape_dts_string("a\r\nb"), "a\\r\\nb");
        // Text outside ASCII as ngtsc's declaration printer writes it.
        assert_eq!(escape_dts_string("[x=\u{00E9}]"), "[x=\\u00E9]");
        assert_eq!(escape_dts_string("\u{1F600}"), "\\uD83D\\uDE00");
    }

    #[test]
    fn test_generate_input_map_type_empty() {
        let inputs: Vec<R3InputMetadata> = vec![];
        assert_eq!(generate_input_map_type(&inputs), "{}");
    }

    #[test]
    fn test_generate_output_map_type_empty() {
        let outputs: Vec<(Ident, Ident)> = vec![];
        assert_eq!(generate_output_map_type(&outputs), "{}");
    }
}
