//! Partial-declaration emit for `ɵɵngDeclareComponent`.
//!
//! Ported from upstream
//! `packages/compiler/src/render3/partial/component.ts:66`
//! (`compileDeclareComponentFromMetadata`).
//!
//! The component partial extends the directive partial with these
//! component-specific fields (upstream component.ts:82-156, applied AFTER
//! the directive map is built):
//!
//! ```text
//! i0.ɵɵngDeclareComponent({
//!   ...all directive fields,
//!   template: "<verbatim html>",
//!   isInline?: true,
//!   styles?: ["..."],
//!   dependencies?: [{ kind, type, selector?, name? }],
//!   viewProviders?: <expr>,
//!   animations?: <expr>,
//!   changeDetection?: i0.ChangeDetectionStrategy.OnPush,
//!   encapsulation?: i0.ViewEncapsulation.None | ShadowDom | ExperimentalIsolatedShadowDom,
//!   preserveWhitespaces?: true
//! })
//! ```
//!
//! `minVersion` is bumped to `17.0.0` when the template contains any
//! block syntax (`@if`/`@for`/`@switch`/`@defer`) per upstream
//! `component.ts:98-102`.
//!
//! Partial mode keeps the template as a **verbatim string** — no
//! instruction emission. The linker re-parses on the consumer side.

use oxc_allocator::{Allocator, Box, Vec};
use oxc_span::Span;
use oxc_str::Ident;

use super::factory::compile_declare_factory_function;
use super::wrap_forward_ref;
use crate::ast::r3::{
    R3DeferredBlock, R3ForLoopBlock, R3IfBlock, R3Node, R3SwitchBlock, R3Visitor, visit_all,
};
use crate::component::R3DependencyMetadata as ComponentDep;
use crate::component::{
    ChangeDetectionStrategy, ComponentMetadata, DeclarationListEmitMode, HostDirectiveMetadata,
    HostMetadata, ImportRef, NamespaceRegistry, TemplateDependency, TemplateDependencyKind,
    ViewEncapsulation,
};
use crate::directive::{R3InputMetadata, R3QueryMetadata, create_host_directive_mappings_array};
use crate::factory::{
    FactoryTarget, R3ConstructorFactoryMetadata, R3DependencyMetadata, R3FactoryDeps,
    R3FactoryMetadata,
};
use crate::output::ast::{
    InvokeFunctionExpr, LiteralArrayExpr, LiteralExpr, LiteralMapEntry, LiteralMapExpr,
    LiteralValue, OutputExpression, ReadPropExpr, ReadVarExpr,
};
use crate::parser::InterpolationMarkers;
use crate::r3::Identifiers;

/// Inputs the partial Component emitter needs that aren't carried on the
/// `ComponentMetadata` struct directly. Mirrors what the full-mode
/// pipeline computes separately and threads in.
pub struct PartialComponentInputs<'a, 'm> {
    /// The verbatim template source (inline literal or external file
    /// content). Partial mode emits this as a string literal — the linker
    /// re-parses it.
    pub template: &'a str,
    /// The inline template literal as written in the source (quotes or
    /// backticks included), when it holds text outside ASCII. ngtsc emits an
    /// inline string or template literal as the source node, so its text is
    /// kept, not escaped.
    pub template_source: Option<&'a str>,
    /// Where the template is, for the source map: its literal, or all of the file of a
    /// `templateUrl`. `None` for any other expression.
    pub template_span: Option<Span>,
    /// Whether the template has a block ([`template_has_blocks`]).
    pub template_has_blocks: bool,
    /// Whether the compiler has `ChangeDetectionStrategy.Eager`
    /// ([`crate::component::AngularVersion::has_eager_change_detection`]).
    pub has_eager_change_detection: bool,
    /// Whether the template came from an inline `template: '...'` literal
    /// (`true`) versus an external `templateUrl` (`false`).
    pub is_inline: bool,
    /// Content queries (`@ContentChild*` / `contentChild*` signal queries /
    /// `queries:` content entries), emitted as `queries`.
    pub content_queries: &'m [R3QueryMetadata<'a>],
    /// View queries (`@ViewChild*` / `viewChild*` signal queries /
    /// `queries:` view entries), emitted as `viewQueries`.
    pub view_queries: &'m [R3QueryMetadata<'a>],
    /// Each `@defer` block's dependency function, `None` for a block with no
    /// dependencies, in the order Angular's binder lists the blocks. Empty
    /// when the blocks weren't resolved.
    pub defer_block_dependencies: &'m [Option<OutputExpression<'a>>],
    /// For an `imports` entry (by [`ImportRef::key`]) that is an NgModule,
    /// the directives and pipes it exports, when cross-file analysis read
    /// them (#655).
    pub import_scopes: &'m [(Ident<'a>, Vec<'a, TemplateDependency<'a>>)],
    /// The classes of this file that the component's `imports` give it.
    pub local_imports: &'m [LocalImport<'a>],
    /// Each host directive's reference (`i1.H`, by the module's export
    /// name), in `meta.host_directives` order. A host directive without
    /// one is written by its name in this file.
    pub host_directive_refs: &'m [OutputExpression<'a>],
}

/// A class of this file in the scope of a component, by its own name or
/// through an NgModule.
pub struct LocalImport<'a> {
    /// The name `imports` or the NgModule knows it by.
    pub name: Ident<'a>,
    /// Its kind, and what matches it in a template.
    pub dependency: TemplateDependency<'a>,
    /// Whether the declaration lists it: the template uses it, and no `@defer`
    /// block loads it.
    pub is_used: bool,
}

/// Emits the `ɵɵngDeclareComponent` call for a component's `ɵcmp` static.
pub fn compile_declare_component_from_metadata<'a>(
    allocator: &'a Allocator,
    core_namespace: &'a str,
    version: &'a str,
    meta: &ComponentMetadata<'a>,
    inputs: &PartialComponentInputs<'a, '_>,
) -> OutputExpression<'a> {
    let mut entries: Vec<'a, LiteralMapEntry<'a>> = Vec::new_in(&allocator);

    let min_version = compute_min_version(meta, inputs);
    entries.push(string_entry(allocator, "minVersion", min_version));
    entries.push(string_entry(allocator, "version", version));

    let type_expr = OutputExpression::ReadVar(Box::new_in(
        ReadVarExpr { name: meta.class_name.clone(), source_span: None },
        &allocator,
    ));
    entries.push(LiteralMapEntry::new(Ident::from("type"), type_expr, false));

    // Upstream leaves out only an undefined `isStandalone`; ngtsc always sets it.
    entries.push(LiteralMapEntry::new(
        Ident::from("isStandalone"),
        bool_lit(allocator, meta.standalone),
        false,
    ));

    if meta.is_signal {
        entries.push(LiteralMapEntry::new(
            Ident::from("isSignal"),
            bool_lit(allocator, true),
            false,
        ));
    }

    // ngtsc's handler gives a component without a selector this one, so the
    // declaration always has it: `ɵɵdefineComponent` needs `selectors`.
    entries.push(LiteralMapEntry::new(
        Ident::from("selector"),
        string_literal_owned(allocator, meta.selector.unwrap_or(Ident::from("ng-component"))),
        false,
    ));

    if !meta.inputs.is_empty() {
        let inputs_expr = if needs_new_input_partial_output(&meta.inputs) {
            create_inputs_partial_metadata(allocator, &meta.inputs)
        } else {
            legacy_inputs_partial_metadata(allocator, &meta.inputs)
        };
        entries.push(LiteralMapEntry::new(Ident::from("inputs"), inputs_expr, false));
    }
    if !meta.outputs.is_empty() {
        entries.push(LiteralMapEntry::new(
            Ident::from("outputs"),
            create_outputs_map(allocator, &meta.outputs),
            false,
        ));
    }

    // Host — Component carries Option<HostMetadata>. Upstream emits when
    // any host sub-field is populated; same here.
    if let Some(host) = &meta.host
        && let Some(host_expr) = compile_host_metadata(allocator, host)
    {
        entries.push(LiteralMapEntry::new(Ident::from("host"), host_expr, false));
    }

    if let Some(providers) = &meta.providers {
        entries.push(LiteralMapEntry::new(
            Ident::from("providers"),
            providers.clone_in(allocator),
            false,
        ));
    }

    // queries/viewQueries sit between providers and exportAs — where the
    // upstream directive map (which createComponentDefinitionMap builds on)
    // puts them (directive.ts:74-80).
    if !inputs.content_queries.is_empty() {
        entries.push(LiteralMapEntry::new(
            Ident::from("queries"),
            super::directive::compile_queries_array(
                allocator,
                core_namespace,
                inputs.content_queries,
            ),
            false,
        ));
    }
    if !inputs.view_queries.is_empty() {
        entries.push(LiteralMapEntry::new(
            Ident::from("viewQueries"),
            super::directive::compile_queries_array(allocator, core_namespace, inputs.view_queries),
            false,
        ));
    }

    if !meta.export_as.is_empty() {
        let mut elements: Vec<'a, OutputExpression<'a>> =
            Vec::with_capacity_in(meta.export_as.len(), &allocator);
        for name in &meta.export_as {
            elements.push(string_literal_owned(allocator, name.clone()));
        }
        entries.push(LiteralMapEntry::new(
            Ident::from("exportAs"),
            OutputExpression::LiteralArray(Box::new_in(
                LiteralArrayExpr { entries: elements, source_span: None },
                &allocator,
            )),
            false,
        ));
    }

    if meta.uses_inheritance {
        entries.push(LiteralMapEntry::new(
            Ident::from("usesInheritance"),
            bool_lit(allocator, true),
            false,
        ));
    }
    if meta.lifecycle.uses_on_changes {
        entries.push(LiteralMapEntry::new(
            Ident::from("usesOnChanges"),
            bool_lit(allocator, true),
            false,
        ));
    }
    if let Some(control_create) = &meta.control_create {
        entries.push(control_create.partial_entry(allocator));
    }
    if !meta.host_directives.is_empty() {
        entries.push(LiteralMapEntry::new(
            Ident::from("hostDirectives"),
            create_host_directives_array(
                allocator,
                core_namespace,
                &meta.host_directives,
                inputs.host_directive_refs,
            ),
            false,
        ));
    }

    // ngImport closes the directive map (component.ts:114). Component-
    // specific fields come AFTER ngImport — that's how upstream emits
    // them (createComponentDefinitionMap calls createDirectiveDefinitionMap
    // first, then appends).
    entries.push(LiteralMapEntry::new(
        Ident::from("ngImport"),
        read_var(allocator, core_namespace),
        false,
    ));

    // ---- Component-specific fields ----

    let mut template = match inputs.template_source {
        Some(source) => crate::output::oxc_converter::raw_source(allocator, source.into()),
        None => string_literal_str(allocator, inputs.template),
    };
    if let Some(span) = inputs.template_span {
        template.set_missing_source_span(span);
    }
    entries.push(LiteralMapEntry::new(Ident::from("template"), template, false));

    if inputs.is_inline {
        entries.push(LiteralMapEntry::new(
            Ident::from("isInline"),
            bool_lit(allocator, true),
            false,
        ));
    }

    if !meta.styles.is_empty() {
        let mut elements: Vec<'a, OutputExpression<'a>> =
            Vec::with_capacity_in(meta.styles.len(), &allocator);
        for s in &meta.styles {
            elements.push(string_literal_owned(allocator, s.clone()));
        }
        entries.push(LiteralMapEntry::new(
            Ident::from("styles"),
            OutputExpression::LiteralArray(Box::new_in(
                LiteralArrayExpr { entries: elements, source_span: None },
                &allocator,
            )),
            false,
        ));
    }

    // Standalone components with imports: OXC's analyzer sets
    // `declaration_list_emit_mode = RuntimeResolved` when
    // `metadata.raw_imports.is_some()` (decorator.rs:281) and does NOT
    // populate `meta.declarations` — full mode emits
    // `ɵɵgetComponentDepsFactory(MyComponent, [imports])` at runtime
    // instead. Partial mode can't do that (the linker re-emits a static
    // `dependencies: [...]` array), so we lower each import to a synthetic
    // directive-shape dependency on the fly. Mirrors the lowering at
    // `decorator.rs::populate_declarations_from_imports` that only runs
    // in Direct mode. The linker reads only the `type` expression from
    // each entry (see `linker/mod.rs:1844`), so the placeholder kind/
    // selector is harmless — the emitted full ɵcmp ends up with
    // `dependencies: [Import1, Import2, …]` regardless. An NgModule whose
    // exports were read is an `ngmodule` entry followed by those, like
    // ngtsc's: the runtime can't read them from the module, which the
    // Angular CLI's linker emits without its scope.
    // `meta.declarations` holds at most the component itself then, the first
    // entry of its scope.
    let mut imported = lower_imports_to_declarations(
        allocator,
        &meta.import_refs,
        inputs.import_scopes,
        inputs.local_imports,
    );
    imported.retain(|import| {
        import.type_namespace.is_some()
            || !meta.declarations.iter().any(|itself| itself.type_name == import.type_name)
    });
    if !meta.declarations.is_empty() || !imported.is_empty() {
        entries.push(LiteralMapEntry::new(
            Ident::from("dependencies"),
            create_dependencies_array(
                &allocator,
                core_namespace,
                meta.declarations.iter().chain(&imported),
                meta.declaration_list_emit_mode,
            ),
            false,
        ));
    }

    if let Some(view_providers) = &meta.view_providers {
        entries.push(LiteralMapEntry::new(
            Ident::from("viewProviders"),
            view_providers.clone_in(allocator),
            false,
        ));
    }
    if let Some(animations) = &meta.animations {
        entries.push(LiteralMapEntry::new(
            Ident::from("animations"),
            animations.clone_in(allocator),
            false,
        ));
    }

    // changeDetection: emit the symbolic enum member whenever the decorator
    // specifies one (matching Angular's partial compiler, which emits it when
    // `changeDetection !== null`). The version-dependent "omit the default" rule
    // is applied later, when the linker fully compiles the declaration against
    // the consuming app's Angular version.
    if let Some(strategy) = meta.change_detection {
        // The name is `ChangeDetectionStrategy[value]`: `Eager` and `Default`
        // share a value, whose name is `Eager` where that exists.
        let variant = match strategy {
            ChangeDetectionStrategy::OnPush => "OnPush",
            ChangeDetectionStrategy::Default if !inputs.has_eager_change_detection => "Default",
            ChangeDetectionStrategy::Eager | ChangeDetectionStrategy::Default => "Eager",
        };
        entries.push(LiteralMapEntry::new(
            Ident::from("changeDetection"),
            namespaced_enum_member(allocator, core_namespace, "ChangeDetectionStrategy", variant),
            false,
        ));
    }

    // encapsulation: emit only when != Emulated (the default).
    if meta.encapsulation != ViewEncapsulation::default() {
        let variant = match meta.encapsulation {
            ViewEncapsulation::Emulated => "Emulated",
            ViewEncapsulation::None => "None",
            ViewEncapsulation::ShadowDom => "ShadowDom",
            ViewEncapsulation::ExperimentalIsolatedShadowDom => "ExperimentalIsolatedShadowDom",
        };
        entries.push(LiteralMapEntry::new(
            Ident::from("encapsulation"),
            namespaced_enum_member(allocator, core_namespace, "ViewEncapsulation", variant),
            false,
        ));
    }

    // Any `interpolation` the component has, `{{` and `}}` too.
    if let Some(InterpolationMarkers { start, end }) = meta.interpolation {
        let markers =
            [start, end].map(|marker| string_literal_owned(allocator, Ident::from(marker)));
        entries.push(LiteralMapEntry::new(
            Ident::from("interpolation"),
            OutputExpression::LiteralArray(Box::new_in(
                LiteralArrayExpr {
                    entries: Vec::from_iter_in(markers, &allocator),
                    source_span: None,
                },
                &allocator,
            )),
            false,
        ));
    }

    if meta.preserve_whitespaces == Some(true) {
        entries.push(LiteralMapEntry::new(
            Ident::from("preserveWhitespaces"),
            bool_lit(allocator, true),
            false,
        ));
    }

    // One entry per `@defer` block, `null` for a block with no dependencies,
    // and none at all when no block has any (upstream component.ts:132-153).
    if inputs.defer_block_dependencies.iter().any(Option::is_some) {
        let mut resolvers = Vec::new_in(&allocator);
        for resolver in inputs.defer_block_dependencies {
            resolvers.push(match resolver {
                Some(resolver) => resolver.clone_in(allocator),
                None => OutputExpression::Literal(Box::new_in(
                    LiteralExpr { value: LiteralValue::Null, source_span: None },
                    &allocator,
                )),
            });
        }
        entries.push(LiteralMapEntry::new(
            Ident::from("deferBlockDependencies"),
            OutputExpression::LiteralArray(Box::new_in(
                LiteralArrayExpr { entries: resolvers, source_span: None },
                &allocator,
            )),
            false,
        ));
    }

    invoke_declare(allocator, core_namespace, Identifiers::DECLARE_COMPONENT, entries)
}

/// Builds the partial ɵfac factory paired with a Component.
///
/// Tokens are built as in full mode (`i1.Zero`, `i1.one.One`): import elision drops
/// an import used only as a constructor parameter type.
pub fn compile_declare_factory_for_component<'a>(
    allocator: &'a Allocator,
    core_namespace: &'a str,
    version: &'a str,
    meta: &ComponentMetadata<'a>,
    namespace_registry: &mut NamespaceRegistry<'a>,
) -> OutputExpression<'a> {
    let type_expr = OutputExpression::ReadVar(Box::new_in(
        ReadVarExpr { name: meta.class_name.clone(), source_span: None },
        &allocator,
    ));

    let factory_meta = R3FactoryMetadata::Constructor(R3ConstructorFactoryMetadata {
        name: meta.class_name.clone(),
        type_expr: type_expr.clone_in(allocator),
        type_decl: type_expr,
        type_argument_count: 0,
        deps: clone_factory_deps(
            allocator,
            &meta.constructor_deps,
            meta.uses_inheritance,
            namespace_registry,
        ),
        target: FactoryTarget::Component,
    });
    compile_declare_factory_function(allocator, core_namespace, version, &factory_meta)
}

// ---- min version ---------------------------------------------------------

fn compute_min_version<'a>(
    meta: &ComponentMetadata<'a>,
    inputs: &PartialComponentInputs<'a, '_>,
) -> &'static str {
    // `createComponentDefinitionMap` sets this over what
    // `createDirectiveDefinitionMap` found, also when that is newer.
    if inputs.template_has_blocks {
        return "17.0.0";
    }
    // Signal-based queries emit `isSignal: true` in the query map, which
    // linkers below 17.2.0 don't know (directive.ts:146-149).
    if inputs.content_queries.iter().chain(inputs.view_queries.iter()).any(|q| q.is_signal) {
        "17.2.0"
    } else if needs_new_input_partial_output(&meta.inputs) {
        "17.1.0"
    } else if meta.inputs.iter().any(|i| i.transform_function.is_some()) {
        "16.1.0"
    } else {
        "14.0.0"
    }
}

/// Whether the template has a control flow or `@defer` block, as upstream's
/// `BlockPresenceVisitor` finds it. `@let` is no block.
pub(crate) fn template_has_blocks(template: &str, nodes: &[R3Node<'_>]) -> bool {
    struct BlockPresenceVisitor {
        has_blocks: bool,
    }
    impl<'a> R3Visitor<'a> for BlockPresenceVisitor {
        fn visit_deferred_block(&mut self, _: &R3DeferredBlock<'a>) {
            self.has_blocks = true;
        }
        fn visit_if_block(&mut self, _: &R3IfBlock<'a>) {
            self.has_blocks = true;
        }
        fn visit_for_loop_block(&mut self, _: &R3ForLoopBlock<'a>) {
            self.has_blocks = true;
        }
        fn visit_switch_block(&mut self, _: &R3SwitchBlock<'a>) {
            self.has_blocks = true;
        }
    }
    // Most templates of a library have no `@` at all.
    if !template.contains('@') {
        return false;
    }
    let mut visitor = BlockPresenceVisitor { has_blocks: false };
    visit_all(&mut visitor, nodes);
    visitor.has_blocks
}

// ---- inputs / outputs (duplicated from partial::directive — they take
//      slightly different metadata sources) ---------------------------------

fn needs_new_input_partial_output<'a>(inputs: &Vec<'a, R3InputMetadata<'a>>) -> bool {
    inputs.iter().any(|i| i.is_signal)
}

fn create_inputs_partial_metadata<'a>(
    allocator: &'a Allocator,
    inputs: &Vec<'a, R3InputMetadata<'a>>,
) -> OutputExpression<'a> {
    let mut entries: Vec<'a, LiteralMapEntry<'a>> = Vec::with_capacity_in(inputs.len(), &allocator);
    for input in inputs {
        let mut input_map: Vec<'a, LiteralMapEntry<'a>> = Vec::new_in(&allocator);
        input_map.push(LiteralMapEntry::new(
            Ident::from("classPropertyName"),
            string_literal_owned(allocator, input.class_property_name.clone()),
            false,
        ));
        input_map.push(LiteralMapEntry::new(
            Ident::from("publicName"),
            string_literal_owned(allocator, input.binding_property_name.clone()),
            false,
        ));
        input_map.push(LiteralMapEntry::new(
            Ident::from("isSignal"),
            bool_lit(allocator, input.is_signal),
            false,
        ));
        input_map.push(LiteralMapEntry::new(
            Ident::from("isRequired"),
            bool_lit(allocator, input.required),
            false,
        ));
        let transform = match &input.transform_function {
            Some(expr) => expr.clone_in(allocator),
            None => null_lit(allocator),
        };
        input_map.push(LiteralMapEntry::new(Ident::from("transformFunction"), transform, false));

        let key = input.class_property_name.clone();
        let quoted = is_unsafe_object_key(key.as_str());
        entries.push(LiteralMapEntry::new(
            key,
            OutputExpression::LiteralMap(Box::new_in(
                LiteralMapExpr { entries: input_map, source_span: None },
                &allocator,
            )),
            quoted,
        ));
    }
    OutputExpression::LiteralMap(Box::new_in(
        LiteralMapExpr { entries, source_span: None },
        &allocator,
    ))
}

fn legacy_inputs_partial_metadata<'a>(
    allocator: &'a Allocator,
    inputs: &Vec<'a, R3InputMetadata<'a>>,
) -> OutputExpression<'a> {
    let mut entries: Vec<'a, LiteralMapEntry<'a>> = Vec::with_capacity_in(inputs.len(), &allocator);
    for input in inputs {
        let declared = &input.class_property_name;
        let public = &input.binding_property_name;
        let value = if declared.as_str() != public.as_str() || input.transform_function.is_some() {
            let mut tuple: Vec<'a, OutputExpression<'a>> = Vec::new_in(&allocator);
            tuple.push(string_literal_owned(allocator, public.clone()));
            tuple.push(string_literal_owned(allocator, declared.clone()));
            if let Some(transform) = &input.transform_function {
                tuple.push(transform.clone_in(allocator));
            }
            OutputExpression::LiteralArray(Box::new_in(
                LiteralArrayExpr { entries: tuple, source_span: None },
                &allocator,
            ))
        } else {
            string_literal_owned(allocator, public.clone())
        };
        let quoted = is_unsafe_object_key(declared.as_str());
        entries.push(LiteralMapEntry::new(declared.clone(), value, quoted));
    }
    OutputExpression::LiteralMap(Box::new_in(
        LiteralMapExpr { entries, source_span: None },
        &allocator,
    ))
}

fn create_outputs_map<'a>(
    allocator: &'a Allocator,
    outputs: &Vec<'a, (Ident<'a>, Ident<'a>)>,
) -> OutputExpression<'a> {
    let mut entries: Vec<'a, LiteralMapEntry<'a>> =
        Vec::with_capacity_in(outputs.len(), &allocator);
    for (class_name, binding_name) in outputs {
        let quoted = is_unsafe_object_key(class_name.as_str());
        entries.push(LiteralMapEntry::new(
            class_name.clone(),
            string_literal_owned(allocator, binding_name.clone()),
            quoted,
        ));
    }
    OutputExpression::LiteralMap(Box::new_in(
        LiteralMapExpr { entries, source_span: None },
        &allocator,
    ))
}

// ---- host ----------------------------------------------------------------

/// Component carries host bindings as raw `(key, value)` string pairs
/// where the key still includes any binding syntax (`[class.x]`,
/// `(click)`, …). The declaration keys `listeners` / `properties` by the
/// bare name (see `super::directive::host_binding_map`), which the linker
/// parses into Ivy host instructions.
fn compile_host_metadata<'a>(
    allocator: &'a Allocator,
    host: &HostMetadata<'a>,
) -> Option<OutputExpression<'a>> {
    if host.properties.is_empty()
        && host.attributes.is_empty()
        && host.listeners.is_empty()
        && host.class_attr.is_none()
        && host.style_attr.is_none()
    {
        return None;
    }

    let mut entries: Vec<'a, LiteralMapEntry<'a>> = Vec::new_in(&allocator);

    if !host.attributes.is_empty() {
        let mut attr_entries: Vec<'a, LiteralMapEntry<'a>> = Vec::new_in(&allocator);
        for (key, value) in &host.attributes {
            // Every key is quoted, like ngtsc's `toOptionalLiteralMap` (partial/util.ts).
            attr_entries.push(LiteralMapEntry::new(key.clone(), value.clone_in(allocator), true));
        }
        entries.push(LiteralMapEntry::new(
            Ident::from("attributes"),
            OutputExpression::LiteralMap(Box::new_in(
                LiteralMapExpr { entries: attr_entries, source_span: None },
                &allocator,
            )),
            false,
        ));
    }
    if !host.listeners.is_empty() {
        entries.push(LiteralMapEntry::new(
            Ident::from("listeners"),
            super::directive::host_binding_map(allocator, &host.listeners, '(', ')'),
            false,
        ));
    }
    if !host.properties.is_empty() {
        entries.push(LiteralMapEntry::new(
            Ident::from("properties"),
            super::directive::host_binding_map(allocator, &host.properties, '[', ']'),
            false,
        ));
    }
    if let Some(style_attr) = &host.style_attr {
        entries.push(LiteralMapEntry::new(
            Ident::from("styleAttribute"),
            string_literal_owned(allocator, style_attr.clone()),
            false,
        ));
    }
    if let Some(class_attr) = &host.class_attr {
        entries.push(LiteralMapEntry::new(
            Ident::from("classAttribute"),
            string_literal_owned(allocator, class_attr.clone()),
            false,
        ));
    }

    Some(OutputExpression::LiteralMap(Box::new_in(
        LiteralMapExpr { entries, source_span: None },
        &allocator,
    )))
}

// ---- host directives ------------------------------------------------------

fn create_host_directives_array<'a>(
    allocator: &'a Allocator,
    core_namespace: &'a str,
    host_directives: &Vec<'a, HostDirectiveMetadata<'a>>,
    refs: &[OutputExpression<'a>],
) -> OutputExpression<'a> {
    let mut entries: Vec<'a, OutputExpression<'a>> =
        Vec::with_capacity_in(host_directives.len(), &allocator);
    for (i, hd) in host_directives.iter().enumerate() {
        let mut hd_entries: Vec<'a, LiteralMapEntry<'a>> = Vec::new_in(&allocator);
        let directive_expr = match refs.get(i) {
            Some(reference) => reference.clone_in(allocator),
            None => OutputExpression::ReadVar(Box::new_in(
                ReadVarExpr { name: hd.directive.clone(), source_span: None },
                &allocator,
            )),
        };
        let directive_expr = if hd.is_forward_reference {
            wrap_forward_ref(allocator, core_namespace, directive_expr)
        } else {
            directive_expr
        };
        hd_entries.push(LiteralMapEntry::new(Ident::from("directive"), directive_expr, false));

        if !hd.inputs.is_empty() {
            hd_entries.push(LiteralMapEntry::new(
                Ident::from("inputs"),
                create_host_directive_mappings_array(allocator, &hd.inputs),
                false,
            ));
        }
        if !hd.outputs.is_empty() {
            hd_entries.push(LiteralMapEntry::new(
                Ident::from("outputs"),
                create_host_directive_mappings_array(allocator, &hd.outputs),
                false,
            ));
        }
        entries.push(OutputExpression::LiteralMap(Box::new_in(
            LiteralMapExpr { entries: hd_entries, source_span: None },
            &allocator,
        )));
    }
    OutputExpression::LiteralArray(Box::new_in(
        LiteralArrayExpr { entries, source_span: None },
        &allocator,
    ))
}

// ---- dependencies --------------------------------------------------------

/// Constructs a synthetic `TemplateDependency` per class `imports` names
/// (see `ComponentMetadata::import_refs`) for partial-mode lowering when the
/// analyzer left `metadata.declarations` empty (`RuntimeResolved` mode —
/// see callsite for the why). ngtsc flattens and resolves `imports` the
/// same way, with the type information to also leave out what the template
/// doesn't use; a reference listed twice is listed once. That's known of the
/// classes of this file (`local_imports`). Each other entry gets
/// `kind: directive` + placeholder `selector: "*"` matching what
/// `component/decorator.rs::populate_declarations_from_imports` produces
/// for Direct mode. The linker reads only the `type` from each entry, so
/// the placeholder fields are harmless and the linked output is
/// `dependencies: [Import1, Import2, …]`.
fn lower_imports_to_declarations<'a>(
    allocator: &'a Allocator,
    imports: &[ImportRef<'a>],
    import_scopes: &[(Ident<'a>, Vec<'a, TemplateDependency<'a>>)],
    local_imports: &[LocalImport<'a>],
) -> Vec<'a, TemplateDependency<'a>> {
    let mut out: Vec<'a, TemplateDependency<'a>> = Vec::with_capacity_in(imports.len(), &allocator);
    let mut list = |dependency: &TemplateDependency<'a>, is_forward_reference: bool| {
        let is_listed = out.iter().any(|listed| {
            listed.type_namespace == dependency.type_namespace
                && listed.type_name == dependency.type_name
        });
        if !is_listed {
            let copy =
                |names: &Vec<'a, Ident<'a>>| Vec::from_iter_in(names.iter().copied(), &allocator);
            out.push(TemplateDependency {
                inputs: copy(&dependency.inputs),
                outputs: copy(&dependency.outputs),
                export_as: copy(&dependency.export_as),
                is_forward_reference,
                ..*dependency
            });
        }
    };
    let local = |name: Ident<'a>| local_imports.iter().find(|local| local.name == name);
    // Whether the list has the kind of every class.
    let mut is_known = true;
    for (index, import) in imports.iter().enumerate() {
        if imports[..index].iter().any(|seen| seen.key == import.key) {
            continue;
        }
        let scope = import_scopes.iter().find(|(key, _)| *key == import.key);
        if let Some(local) = local(import.name).filter(|_| import.namespace.is_none()) {
            is_known &=
                local.dependency.kind != TemplateDependencyKind::NgModule || scope.is_some();
            if local.is_used {
                list(&local.dependency, import.is_forward_reference);
            }
        } else {
            is_known &= scope.is_some();
            let mut dependency =
                TemplateDependency::directive(allocator, import.name, Ident::from("*"), false);
            if scope.is_some() {
                dependency.kind = TemplateDependencyKind::NgModule;
                dependency.selector = None;
            }
            dependency.type_namespace = import.namespace;
            list(&dependency, import.is_forward_reference);
        }
        for exported in scope.iter().flat_map(|(_, exported)| exported) {
            match local(exported.type_name).filter(|_| exported.type_namespace.is_none()) {
                Some(local) if local.is_used => {
                    list(&local.dependency, exported.is_forward_reference);
                }
                Some(_) => {}
                None => list(exported, exported.is_forward_reference),
            }
        }
    }
    // ngtsc lists the pipes after the rest, by name: the last one of a name is
    // the one a template gets. The runtime takes the last one too, so an entry
    // that may be a pipe keeps its place.
    if is_known {
        let is_pipe = |dependency: &TemplateDependency<'a>| {
            matches!(dependency.kind, TemplateDependencyKind::Pipe)
        };
        let mut pipes: Vec<'a, TemplateDependency<'a>> = Vec::new_in(&allocator);
        let mut others = Vec::with_capacity_in(out.len(), &allocator);
        for dependency in out {
            if !is_pipe(&dependency) {
                others.push(dependency);
            } else if let Some(replaced) =
                pipes.iter_mut().find(|pipe| pipe.pipe_name == dependency.pipe_name)
            {
                *replaced = dependency;
            } else {
                pipes.push(dependency);
            }
        }
        others.extend(pipes);
        return others;
    }
    out
}

fn create_dependencies_array<'a: 'd, 'd>(
    allocator: &'a Allocator,
    core_namespace: &'a str,
    deps: impl Iterator<Item = &'d TemplateDependency<'a>>,
    emit_mode: DeclarationListEmitMode,
) -> OutputExpression<'a> {
    let wrap_in_forward_ref = matches!(
        emit_mode,
        DeclarationListEmitMode::Closure | DeclarationListEmitMode::ClosureResolved
    );

    let mut entries: Vec<'a, OutputExpression<'a>> = Vec::new_in(&allocator);
    for dep in deps {
        let mut dep_map: Vec<'a, LiteralMapEntry<'a>> = Vec::new_in(&allocator);
        let kind = match dep.kind {
            TemplateDependencyKind::Directive => {
                if dep.is_component {
                    "component"
                } else {
                    "directive"
                }
            }
            TemplateDependencyKind::Pipe => "pipe",
            TemplateDependencyKind::NgModule => "ngmodule",
        };
        dep_map.push(LiteralMapEntry::new(
            Ident::from("kind"),
            string_literal_static(allocator, kind),
            false,
        ));

        let read_var = |name: &Ident<'a>| {
            OutputExpression::ReadVar(Box::new_in(
                ReadVarExpr { name: *name, source_span: None },
                &allocator,
            ))
        };
        let mut type_expr = match &dep.type_namespace {
            Some(namespace) => OutputExpression::ReadProp(Box::new_in(
                ReadPropExpr {
                    receiver: Box::new_in(read_var(namespace), &allocator),
                    name: dep.type_name,
                    optional: false,
                    source_span: None,
                },
                &allocator,
            )),
            None => read_var(&dep.type_name),
        };
        if wrap_in_forward_ref || dep.is_forward_reference {
            type_expr = wrap_forward_ref(allocator, core_namespace, type_expr);
        }
        dep_map.push(LiteralMapEntry::new(Ident::from("type"), type_expr, false));

        match dep.kind {
            TemplateDependencyKind::Directive => {
                if let Some(selector) = &dep.selector {
                    dep_map.push(LiteralMapEntry::new(
                        Ident::from("selector"),
                        string_literal_owned(allocator, selector.clone()),
                        false,
                    ));
                }
                if !dep.inputs.is_empty() {
                    dep_map.push(LiteralMapEntry::new(
                        Ident::from("inputs"),
                        ident_array_string_literals(allocator, &dep.inputs),
                        false,
                    ));
                }
                if !dep.outputs.is_empty() {
                    dep_map.push(LiteralMapEntry::new(
                        Ident::from("outputs"),
                        ident_array_string_literals(allocator, &dep.outputs),
                        false,
                    ));
                }
                if !dep.export_as.is_empty() {
                    dep_map.push(LiteralMapEntry::new(
                        Ident::from("exportAs"),
                        ident_array_string_literals(allocator, &dep.export_as),
                        false,
                    ));
                }
            }
            TemplateDependencyKind::Pipe => {
                let pipe_name = dep.pipe_name.as_ref().unwrap_or(&dep.type_name);
                dep_map.push(LiteralMapEntry::new(
                    Ident::from("name"),
                    string_literal_owned(allocator, pipe_name.clone()),
                    false,
                ));
            }
            TemplateDependencyKind::NgModule => {}
        }

        entries.push(OutputExpression::LiteralMap(Box::new_in(
            LiteralMapExpr { entries: dep_map, source_span: None },
            &allocator,
        )));
    }

    OutputExpression::LiteralArray(Box::new_in(
        LiteralArrayExpr { entries, source_span: None },
        &allocator,
    ))
}

fn ident_array_string_literals<'a>(
    allocator: &'a Allocator,
    names: &Vec<'a, Ident<'a>>,
) -> OutputExpression<'a> {
    let mut elements: Vec<'a, OutputExpression<'a>> =
        Vec::with_capacity_in(names.len(), &allocator);
    for name in names {
        elements.push(string_literal_owned(allocator, name.clone()));
    }
    OutputExpression::LiteralArray(Box::new_in(
        LiteralArrayExpr { entries: elements, source_span: None },
        &allocator,
    ))
}

// ---- factory --------------------------------------------------------------

/// Converts `component::dependency::R3DependencyMetadata` (which stores
/// tokens as bare `Ident`s) into the `factory::R3DependencyMetadata` shape
/// (which stores tokens as `OutputExpression`s) by wrapping each token in
/// a `ReadVar`, or a string literal for a string `@Inject` token.
fn clone_factory_deps<'a>(
    allocator: &'a Allocator,
    deps: &Option<Vec<'a, ComponentDep<'a>>>,
    uses_inheritance: bool,
    namespace_registry: &mut NamespaceRegistry<'a>,
) -> R3FactoryDeps<'a> {
    match deps {
        Some(deps) => {
            let mut out = Vec::with_capacity_in(deps.len(), &allocator);
            for dep in deps {
                out.push(R3DependencyMetadata {
                    token: dep.token_expression(allocator, namespace_registry),
                    attribute_name_type: dep.is_attribute.then(|| {
                        crate::factory::attribute_name_type(allocator, dep.attribute_name)
                    }),
                    host: dep.host,
                    optional: dep.optional,
                    self_: dep.self_,
                    skip_self: dep.skip_self,
                    type_only_invalid: dep.type_only_invalid,
                });
            }
            R3FactoryDeps::Valid(out)
        }
        None => {
            if uses_inheritance {
                R3FactoryDeps::None
            } else {
                R3FactoryDeps::Valid(Vec::new_in(&allocator))
            }
        }
    }
}

// ---- low-level helpers ----------------------------------------------------

fn is_unsafe_object_key(key: &str) -> bool {
    key.contains('.') || key.contains('-')
}

fn invoke_declare<'a>(
    allocator: &'a Allocator,
    core_namespace: &'a str,
    name: &'static str,
    entries: Vec<'a, LiteralMapEntry<'a>>,
) -> OutputExpression<'a> {
    let map_expr = OutputExpression::LiteralMap(Box::new_in(
        LiteralMapExpr { entries, source_span: None },
        &allocator,
    ));
    let mut args = Vec::new_in(&allocator);
    args.push(map_expr);
    OutputExpression::InvokeFunction(Box::new_in(
        InvokeFunctionExpr {
            fn_expr: Box::new_in(namespaced_prop(allocator, core_namespace, name), &allocator),
            args,
            pure: false,
            optional: false,
            source_span: None,
        },
        &allocator,
    ))
}

fn read_var<'a>(allocator: &'a Allocator, name: &'a str) -> OutputExpression<'a> {
    OutputExpression::ReadVar(Box::new_in(
        ReadVarExpr { name: Ident::from(name), source_span: None },
        &allocator,
    ))
}

fn namespaced_prop<'a>(
    allocator: &'a Allocator,
    receiver: &'a str,
    prop: &'static str,
) -> OutputExpression<'a> {
    OutputExpression::ReadProp(Box::new_in(
        ReadPropExpr {
            receiver: Box::new_in(read_var(allocator, receiver), &allocator),
            name: Ident::from(prop),
            optional: false,
            source_span: None,
        },
        &allocator,
    ))
}

/// Builds `i0.<enum_name>.<variant>`, e.g.
/// `i0.ChangeDetectionStrategy.OnPush`.
fn namespaced_enum_member<'a>(
    allocator: &'a Allocator,
    core_namespace: &'a str,
    enum_name: &'static str,
    variant: &'static str,
) -> OutputExpression<'a> {
    let enum_ref = namespaced_prop(allocator, core_namespace, enum_name);
    OutputExpression::ReadProp(Box::new_in(
        ReadPropExpr {
            receiver: Box::new_in(enum_ref, &allocator),
            name: Ident::from(variant),
            optional: false,
            source_span: None,
        },
        &allocator,
    ))
}

fn string_literal_static<'a>(
    allocator: &'a Allocator,
    value: &'static str,
) -> OutputExpression<'a> {
    OutputExpression::Literal(Box::new_in(
        LiteralExpr { value: LiteralValue::String(Ident::from(value)), source_span: None },
        &allocator,
    ))
}

fn string_literal_owned<'a>(allocator: &'a Allocator, value: Ident<'a>) -> OutputExpression<'a> {
    OutputExpression::Literal(Box::new_in(
        LiteralExpr { value: LiteralValue::String(value), source_span: None },
        &allocator,
    ))
}

fn string_literal_str<'a>(allocator: &'a Allocator, value: &str) -> OutputExpression<'a> {
    let owned = allocator.alloc_str(value);
    OutputExpression::Literal(Box::new_in(
        LiteralExpr { value: LiteralValue::String(Ident::from(owned)), source_span: None },
        &allocator,
    ))
}

fn string_entry<'a>(
    allocator: &'a Allocator,
    key: &'static str,
    value: &'a str,
) -> LiteralMapEntry<'a> {
    LiteralMapEntry::new(Ident::from(key), string_literal_str(allocator, value), false)
}

fn bool_lit<'a>(allocator: &'a Allocator, value: bool) -> OutputExpression<'a> {
    OutputExpression::Literal(Box::new_in(
        LiteralExpr { value: LiteralValue::Boolean(value), source_span: None },
        &allocator,
    ))
}

fn null_lit<'a>(allocator: &'a Allocator) -> OutputExpression<'a> {
    OutputExpression::Literal(Box::new_in(
        LiteralExpr { value: LiteralValue::Null, source_span: None },
        &allocator,
    ))
}
