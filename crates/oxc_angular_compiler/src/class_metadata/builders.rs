//! Builder functions for class metadata expressions.
//!
//! These functions build the decorator, constructor parameter, and property
//! decorator metadata arrays needed for `setClassMetadata()` calls.

use oxc_allocator::{Allocator, Box, Vec as AllocVec};
use oxc_ast::ast::{
    BindingPattern, ChainElement, Class, ClassElement, Declaration, Decorator, Expression,
    ForStatementInit, ForStatementLeft, ObjectExpression, ObjectPropertyKind, Program, PropertyKey,
    Statement, TSNamespaceDeclarationBody, TSType, TSTypeName, VariableDeclaration,
};
use oxc_diagnostics::OxcDiagnostic;
use oxc_span::GetSpan;
use oxc_str::Ident;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::component::{ImportMap, NamespaceRegistry, R3DependencyMetadata};
use crate::diagnostics::{ErrorCode, ng_error};
use crate::directive::{
    QUERY_APIS, R3InputMetadata, StringConsts, evaluate_string_value, initializer_api_call,
    try_parse_signal_input, try_parse_signal_model, try_parse_signal_output,
};
use crate::output::ast::{
    ArrowFunctionBody, ArrowFunctionExpr, InvokeFunctionExpr, LiteralArrayExpr, LiteralExpr,
    LiteralMapEntry, LiteralMapExpr, LiteralValue, OutputExpression, ReadPropExpr, ReadVarExpr,
};
use crate::output::oxc_converter::{
    convert_oxc_expression, convert_plain_properties, is_plain_property, make_raw_source,
};
use crate::output::source_map::file_span;
use crate::util::lone_surrogate::js_str_to_ident;

/// Build the decorators metadata array expression.
///
/// Creates: `[{ type: Component, args: [{ selector: '...', ... }] }]`
///
/// When `inlined_template` and/or `inlined_styles` are provided (typically for
/// `@Component` decorators with `templateUrl`/`styleUrls`/`styleUrl` resolved
/// via `ResolvedResources`), the component config object literal is rewritten
/// so that `templateUrl` becomes `template` (with content inlined) and
/// `styleUrls`/`styleUrl` are folded into the `styles` array. This matches
/// Angular's `transformDecoratorResources` (see `inline_component_resources`
/// below for the source-cited semantics) and is required for TestBed JIT
/// recompilation, since Angular's `componentNeedsResolution(metadata)` check
/// throws when `templateUrl` is set without a sibling `template` field, or
/// when `styleUrls?.length > 0`, even though the AOT-compiled `ɵcmp` already
/// has the template baked in.
///
/// `component_decorator` is the `@Component` decorator that was compiled (the
/// first one on the class, as `find_component_decorator` resolves it). It is
/// the decorator whose evaluated metadata map `transformDecoratorResources`
/// reads (`component/src/handler.ts` passes the compiled `component` map), so
/// it decides whether resource inlining applies. When its config object
/// references external resources, upstream rewrites the `args` of EVERY
/// `@Component` of the class to that same transformed map — including a second
/// one the compiler did not take (issue #521). An alias (`@Cmp`) counts for a
/// version that goes by the import (see
/// [`AngularVersion::inlines_resources_of_an_aliased_component`](crate::AngularVersion::inlines_resources_of_an_aliased_component)),
/// and stays verbatim before.
pub fn build_decorator_metadata_array<'a>(
    allocator: &'a Allocator,
    decorators: &[&'a Decorator<'a>],
    source_text: Option<&'a str>,
    inlined_template: Option<&'a str>,
    inlined_styles: Option<&[Ident<'a>]>,
    component_decorator: Option<&'a Decorator<'a>>,
    consts: Option<&StringConsts<'a>>,
) -> OutputExpression<'a> {
    // Whether `transformDecoratorResources` rewrites the `args` of decorators
    // named `Component`: the compiled decorator's config object references
    // external resources (component/src/resources.ts checks the evaluated
    // `component` map for `templateUrl`/`styleUrls`/`styleUrl`/`styles`).
    let component_source_obj = component_decorator
        .and_then(crate::directive::class_decorator_config)
        .filter(|obj| has_resource_property(obj));
    // The decorators named `Component` by their import, for a version that goes
    // by it.
    let imported_component = consts.filter(|consts| {
        consts.angular_version().is_none_or(|v| v.inlines_resources_of_an_aliased_component())
    });

    let mut decorator_entries = AllocVec::new_in(&allocator);

    for decorator in decorators.iter() {
        let mut map_entries = AllocVec::new_in(&allocator);

        // Get decorator type name
        let type_expr = match &decorator.expression {
            Expression::CallExpression(call) => match &call.callee {
                Expression::Identifier(id) => Some(OutputExpression::ReadVar(Box::new_in(
                    ReadVarExpr { name: id.name.into(), source_span: Some(file_span(id.span)) },
                    &allocator,
                ))),
                Expression::StaticMemberExpression(member) => {
                    // Handle namespaced decorators like ng.Component
                    convert_oxc_expression(allocator, &member.object, source_text).map(|receiver| {
                        OutputExpression::ReadProp(Box::new_in(
                            ReadPropExpr {
                                receiver: Box::new_in(receiver, &allocator),
                                name: member.property.name.into(),
                                optional: false,
                                source_span: Some(file_span(member.span)),
                            },
                            &allocator,
                        ))
                    })
                }
                _ => None,
            },
            Expression::Identifier(id) => Some(OutputExpression::ReadVar(Box::new_in(
                ReadVarExpr { name: id.name.into(), source_span: Some(file_span(id.span)) },
                &allocator,
            ))),
            _ => None,
        };

        let Some(type_expr) = type_expr else {
            continue;
        };

        // Add "type" entry
        map_entries.push(LiteralMapEntry::new(Ident::from("type"), type_expr, false));

        // Only a `@Component` gets the inlined resources, as the first check of
        // Angular's `transformDecoratorResources` says. Without this, other
        // decorators that happen to use resource-shaped keys (e.g.
        // `@Inject({ templateUrl: … })`, legal TS even if nonsensical) would
        // get their literals stripped.
        let is_component_decorator = match imported_component {
            Some(consts) => {
                crate::directive::angular_class_decorator(decorator, consts) == Some("Component")
            }
            None => get_decorator_name(decorator).is_some_and(|n| n == "Component"),
        };

        let mut args = AllocVec::new_in(&allocator);
        let mut args_emitted = false;

        // When the compiled decorator's config references external resources,
        // upstream replaces `args` of every `Component`-named decorator with a
        // single object literal rebuilt from the COMPILED decorator's metadata
        // map (`{...dec, args: [createObjectLiteralExpression(newMetadataFields)]}`)
        // — a duplicate `@Component` gets the same transformed args, not its own.
        if is_component_decorator && let Some(obj) = component_source_obj {
            // ngtsc rebuilds the metadata from its plain properties when it
            // inlines resources, so methods, accessors and spreads are dropped.
            let mut converted = convert_plain_properties(allocator, obj, source_text);
            if let Some(converted) = &mut converted {
                // They are new properties there: written out, without the comments of the source, and
                // with keys that come from nowhere.
                if let OutputExpression::LiteralMap(map) = converted {
                    map.entries.retain(|entry| !entry.is_spread);
                    for entry in &mut map.entries {
                        entry.shorthand = false;
                        entry.comments = None;
                        entry.key_span = None;
                    }
                }
                inline_component_resources(&allocator, converted, inlined_template, inlined_styles);
                // Drop config fields whose value is a template literal with an
                // unresolvable `${…}` interpolation, matching the AOT `ɵcmp` path
                // (which drops e.g. an unresolved `selector`). Otherwise the raw
                // template literal would leak verbatim into `setClassMetadata`.
                if let Some(consts) = consts {
                    drop_unresolvable_template_literal_fields(&allocator, converted, obj, consts);
                }
            }
            if let Some(converted) = converted {
                args.push(converted);
                args_emitted = true;
            }
        }

        if !args_emitted && let Expression::CallExpression(call) = &decorator.expression {
            for (arg_idx, arg) in call.arguments.iter().enumerate() {
                // A `...args` spread isn't an `Expression`; its raw source
                // (`...X`) emits the same spread upstream copies verbatim.
                let Some(expr) = arg.as_expression() else {
                    if let Some(raw) = make_raw_source(allocator, source_text, arg.span()) {
                        args.push(raw);
                    }
                    continue;
                };
                let converted = convert_oxc_expression(allocator, expr, source_text);
                if let Some(mut converted) = converted {
                    // Same template-literal drop as the transformed path, applied
                    // to the config object of each `Component`-named decorator
                    // left verbatim (issue #521: a second `@Component` too).
                    if is_component_decorator
                        && arg_idx == 0
                        && let Some(consts) = consts
                        && let Expression::ObjectExpression(obj) = expr
                    {
                        drop_unresolvable_template_literal_fields(
                            &allocator,
                            &mut converted,
                            obj,
                            consts,
                        );
                    }
                    args.push(converted);
                }
            }
        }

        if !args.is_empty() {
            map_entries.push(LiteralMapEntry::new(
                Ident::from("args"),
                OutputExpression::LiteralArray(Box::new_in(
                    LiteralArrayExpr { entries: args, source_span: None },
                    &allocator,
                )),
                false,
            ));
        }

        // Create the decorator object: { type: ..., args: [...] }
        decorator_entries.push(OutputExpression::LiteralMap(Box::new_in(
            LiteralMapExpr { entries: map_entries, source_span: None },
            &allocator,
        )));
    }

    OutputExpression::LiteralArray(Box::new_in(
        LiteralArrayExpr { entries: decorator_entries, source_span: None },
        &allocator,
    ))
}

/// Whether a `@Component` metadata object has a resource field that ngtsc
/// inlines: `templateUrl`, `styleUrl`, `styleUrls` or `styles`.
fn has_resource_property(obj: &ObjectExpression<'_>) -> bool {
    obj.properties.iter().any(|prop| {
        let ObjectPropertyKind::ObjectProperty(prop) = prop else { return false };
        is_plain_property(prop)
            && get_property_key_name(&prop.key).is_some_and(|name| {
                matches!(name.as_str(), "templateUrl" | "styleUrl" | "styleUrls" | "styles")
            })
    })
}

/// Rewrite the `@Component` config map so external resource references are
/// inlined into the `setClassMetadata` args.
///
/// Mirrors Angular's `transformDecoratorResources` (in
/// `compiler-cli/src/ngtsc/annotations/component/src/resources.ts`), which
/// operates on a `Map<string, ts.Expression>` and uses `Map.delete` /
/// `Map.set` semantics:
///
/// - **Fast path**: bail out unchanged when the source has none of `templateUrl`,
///   `styleUrls`, `styleUrl`, or `styles` — preserves the original AST for
///   best source-map fidelity.
/// - **`templateUrl` → `template`**: when present, `templateUrl` is deleted and
///   `template` is set to the inlined content. If the source already had a
///   `template` key (illegal but possible), the existing entry is overwritten
///   *in place* with the inlined value (matches `Map.set` on an existing key).
///   Otherwise the new `template` is appended at the end (matches `Map.set` on
///   a fresh key).
/// - **`styleUrls` / `styleUrl` / existing `styles`**: all deleted; the
///   consolidated `styles` array (whitespace-only entries filtered) is appended
///   at the end. `inlined_styles` is the FINAL canonical list — the caller is
///   responsible for merging inline + resolved content (which `resolve_styles`
///   already does into `ComponentMetadata::styles`).
fn inline_component_resources<'a>(
    allocator: &'a Allocator,
    expr: &mut OutputExpression<'a>,
    inlined_template: Option<&'a str>,
    inlined_styles: Option<&[Ident<'a>]>,
) {
    let OutputExpression::LiteralMap(map_box) = expr else {
        return;
    };

    // Fast-path: no resource fields → preserve original AST.
    let has_template_url = map_box.entries.iter().any(|e| e.key.as_str() == "templateUrl");
    let has_style_field = map_box
        .entries
        .iter()
        .any(|e| matches!(e.key.as_str(), "styleUrls" | "styleUrl" | "styles"));
    if !has_template_url && !has_style_field {
        return;
    }

    let original_entries = std::mem::replace(&mut map_box.entries, AllocVec::new_in(&allocator));

    // First pass: drop the deleted keys; if both `templateUrl` and `template`
    // existed in source, overwrite the existing `template` in place (Map.set
    // semantics).
    let mut template_emitted = false;
    for entry in original_entries {
        match entry.key.as_str() {
            "templateUrl" | "styleUrls" | "styleUrl" | "styles" => {
                // Dropped — replacements (if any) are emitted below.
            }
            "template" if has_template_url && inlined_template.is_some() => {
                // Overwrite-in-place: emit the inlined value at the source
                // `template` key's original position.
                map_box.entries.push(build_template_entry(allocator, inlined_template.unwrap()));
                template_emitted = true;
            }
            _ => map_box.entries.push(entry),
        }
    }

    // If `templateUrl` was in source but no source `template` slot received
    // the in-place overwrite, append the resolved template at the end —
    // matching `Map.set('template', …)` on a key that didn't previously exist.
    if has_template_url
        && !template_emitted
        && let Some(tpl) = inlined_template
    {
        map_box.entries.push(build_template_entry(allocator, tpl));
    }

    // For a component with `styles` or `styleUrl(s)` (a template's `<style>`
    // alone sets none), `styles` is appended at the end: Angular deletes all
    // three keys before `metadata.set('styles', …)`.
    if let Some(styles) = inlined_styles.filter(|_| has_style_field) {
        let mut style_entries = AllocVec::new_in(&allocator);
        for style in styles {
            // Match Angular's `style.trim().length > 0` filter.
            if style.as_str().trim().is_empty() {
                continue;
            }
            style_entries.push(OutputExpression::Literal(Box::new_in(
                LiteralExpr { value: LiteralValue::String(*style), source_span: None },
                &allocator,
            )));
        }
        if !style_entries.is_empty() {
            map_box.entries.push(LiteralMapEntry::new(
                Ident::from("styles"),
                OutputExpression::LiteralArray(Box::new_in(
                    LiteralArrayExpr { entries: style_entries, source_span: None },
                    &allocator,
                )),
                false,
            ));
        }
    }
}

/// Remove config fields from a converted `@Component` args map when the source
/// value is a template literal whose `${…}` interpolation can't be statically
/// resolved against `consts` (e.g. `selector: \`${UNRESOLVED}-tag\``).
///
/// Angular's partial evaluator (and OXC's AOT `ɵcmp` extraction) drops such
/// fields rather than emitting a half-evaluated literal. Resolvable template
/// literals are left untouched (converted as-is); only the unresolvable ones are
/// dropped, so the raw `${…}` text never leaks into `setClassMetadata`.
fn drop_unresolvable_template_literal_fields<'a>(
    allocator: &'a Allocator,
    converted: &mut OutputExpression<'a>,
    obj: &'a ObjectExpression<'a>,
    consts: &StringConsts<'a>,
) {
    let OutputExpression::LiteralMap(map) = converted else {
        return;
    };

    for property in &obj.properties {
        let ObjectPropertyKind::ObjectProperty(prop) = property else {
            continue;
        };
        let Expression::TemplateLiteral(tpl) = &prop.value else {
            continue;
        };
        // An empty-interpolation template literal is a plain string — keep it.
        if tpl.expressions.is_empty() {
            continue;
        }
        // Read the value the way the compile path reads `template`: the
        // const folder first, then the partial evaluator (`${WIDTH}px` with
        // `const WIDTH = 150`, `${A + B}`, an imported const, ...).
        if evaluate_string_value(allocator, &prop.value, consts).is_some() {
            continue; // Resolvable — leave the converted value as-is.
        }
        if let Some(key) = get_property_key_name(&prop.key) {
            map.entries.retain(|entry| entry.is_spread || entry.key != key);
        }
    }
}

/// Build a `template: "…"` map entry from the inlined content.
fn build_template_entry<'a>(allocator: &'a Allocator, content: &'a str) -> LiteralMapEntry<'a> {
    LiteralMapEntry::new(
        Ident::from("template"),
        OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::String(Ident::from(content)), source_span: None },
            &allocator,
        )),
        false,
    )
}

/// Build constructor parameters metadata.
///
/// Creates: `() => [{ type: SomeService, decorators: [...] }, ...]`
/// Returns `None` if the class has no constructor implementation; an explicit
/// constructor without parameters gives `() => []`, like ngtsc.
///
/// For imported types, generates namespace-prefixed references (e.g., `i1.SomeService`)
/// using the constructor dependency metadata and namespace registry. This matches
/// Angular's behavior where type-only imports need namespace imports because
/// TypeScript types are erased at runtime.
///
/// Without the file's imports, a parameter decorator is Angular's by its name;
/// [`build_ctor_params_metadata_in`] recognises only Angular's, like ngtsc.
pub fn build_ctor_params_metadata<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    constructor_deps: Option<&[R3DependencyMetadata<'a>]>,
    namespace_registry: &mut NamespaceRegistry<'a>,
    import_map: &ImportMap<'a>,
    source_text: Option<&'a str>,
) -> Option<OutputExpression<'a>> {
    build_ctor_params_metadata_in(
        allocator,
        class,
        constructor_deps,
        namespace_registry,
        import_map,
        source_text,
        None,
    )
}

/// [`build_ctor_params_metadata`] for a class in the file `consts` was
/// collected from.
///
/// A parameter decorator is listed only when it's Angular's, imported from
/// `@angular/core` — by name, under any alias, or through a namespace import —
/// whatever its name (`isAngularDecorator`, see
/// [`crate::directive::is_angular_core_decorator`]): `@Component()` on a
/// parameter counts too. Without the file's imports (`consts` is `None`), the
/// known-name list ([`crate::directive::angular_param_decorator`]) is used:
/// provenance can't be proven, so no `@Component()` on a parameter is listed.
/// Like ngtsc, a parameter that has decorators, none of them Angular's, gets
/// `decorators: []`.
pub fn build_ctor_params_metadata_in<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    constructor_deps: Option<&[R3DependencyMetadata<'a>]>,
    namespace_registry: &mut NamespaceRegistry<'a>,
    import_map: &ImportMap<'a>,
    source_text: Option<&'a str>,
    consts: Option<&StringConsts<'a>>,
) -> Option<OutputExpression<'a>> {
    // The DI dependencies are intentionally unused: upstream `type:` derives
    // purely from the type annotation (`typeToValue`), never the DI token.
    let _ = constructor_deps;
    // Find constructor
    let params = &crate::util::find_constructor(class)?.value.params;

    // Names the type annotation may resolve to locally but not in value space:
    // interfaces, type aliases, `const enum`s, and the class's type parameters —
    // the `UNAVAILABLE` cases of ngtsc's `typeToValue` that file scope can prove
    // (issue #563). `consts` carries the program for every in-file call site;
    // without it these checks are skipped.
    let class_type_params = type_param_names_of(class);
    let local_decls = consts.and_then(StringConsts::local_decls);
    // A `const enum` is read by its name only for a class declared at the
    // file top level: a class nested in a function or block may see another
    // declaration of that name, which one file's top-level scan can't rule
    // out, so it keeps today's output.
    let const_enums_visible = consts
        .and_then(StringConsts::program)
        .is_some_and(|program| is_top_level_class(program, class));

    let mut param_entries = AllocVec::new_in(&allocator);

    // The rest parameter is listed too, like ngtsc (`{ type: undefined }` for
    // `...args: T[]`).
    for param in crate::util::ctor_params(params) {
        let mut map_entries = AllocVec::new_in(&allocator);

        // Extract type from TypeScript type annotation, using namespace-prefixed
        // references for imported types when constructor dependency info is available.
        let type_expr = build_param_type_expression(
            &allocator,
            class,
            param,
            namespace_registry,
            import_map,
            &class_type_params,
            local_decls,
            consts,
            const_enums_visible,
        )
        .unwrap_or_else(|| {
            OutputExpression::Literal(Box::new_in(
                LiteralExpr { value: LiteralValue::Undefined, source_span: None },
                &allocator,
            ))
        });

        map_entries.push(LiteralMapEntry::new(Ident::from("type"), type_expr, false));

        // Extract decorators from the parameter. ngtsc lists the Angular ones
        // whenever the parameter has decorators at all (`decorators: []` when
        // none of them is Angular's).
        let param_decorators = extract_angular_decorators_from_param(param, consts);
        if !param.decorators.is_empty() {
            let decorators_array = build_decorator_metadata_array(
                &allocator,
                &param_decorators,
                source_text,
                None,
                None,
                None,
                None,
            );
            map_entries.push(LiteralMapEntry::new(
                Ident::from("decorators"),
                decorators_array,
                false,
            ));
        }

        param_entries.push(OutputExpression::LiteralMap(Box::new_in(
            LiteralMapExpr { entries: map_entries, source_span: None },
            &allocator,
        )));
    }

    // Wrap in arrow function: () => [...], even when empty: ngtsc's
    // `getConstructorParameters` gives `[]` for a constructor without params.
    let array_expr = OutputExpression::LiteralArray(Box::new_in(
        LiteralArrayExpr { entries: param_entries, source_span: None },
        &allocator,
    ));

    Some(OutputExpression::ArrowFunction(Box::new_in(
        ArrowFunctionExpr {
            params: AllocVec::new_in(&allocator),
            body: ArrowFunctionBody::Expression(Box::new_in(array_expr, &allocator)),
            source_span: None,
        },
        &allocator,
    )))
}

/// Build property decorators metadata.
///
/// Creates: `{ propName: [{ type: Input, args: [...] }], ... }`
/// Returns `None` if no properties have Angular decorators.
///
/// Without the file's imports, a signal member is recognised by the name of
/// the function it calls; [`build_prop_decorators_metadata_in`] recognises
/// only Angular's, like ngtsc.
pub fn build_prop_decorators_metadata<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    source_text: Option<&'a str>,
    namespace_registry: &mut NamespaceRegistry<'a>,
) -> Option<OutputExpression<'a>> {
    build_prop_decorators_metadata_in(allocator, class, source_text, namespace_registry, None)
}

/// [`build_prop_decorators_metadata`] for a class in the file `consts` was
/// collected from.
///
/// A member decorator (`@Input()`, ...) is listed only when it's Angular's,
/// imported from `@angular/core` by name, under any alias, or through a
/// namespace import. A signal member (`input()`, `viewChild()`, ...) gets a
/// synthetic decorator only when it calls Angular's function, imported the
/// same way (`outputFromObservable` from `@angular/core/rxjs-interop`), and
/// only for a version that lists such members (see
/// [`AngularVersion::lists_signal_members_in_class_metadata`](crate::AngularVersion::lists_signal_members_in_class_metadata)),
/// in a `@Component` or `@Directive`.
pub fn build_prop_decorators_metadata_in<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    source_text: Option<&'a str>,
    namespace_registry: &mut NamespaceRegistry<'a>,
    consts: Option<&StringConsts<'a>>,
) -> Option<OutputExpression<'a>> {
    const ANGULAR_PROP_DECORATORS: &[&str] = &[
        "Input",
        "Output",
        "HostBinding",
        "HostListener",
        "ViewChild",
        "ViewChildren",
        "ContentChild",
        "ContentChildren",
    ];

    // Only the handlers of those two pass an `UndecoratedMetadataExtractor`.
    let lists_signal_members = consts.is_none_or(|consts| {
        consts
            .angular_version()
            .is_none_or(|version| version.lists_signal_members_in_class_metadata())
            && class.decorators.iter().any(|decorator| {
                matches!(
                    crate::directive::angular_class_decorator(decorator, consts),
                    Some("Component" | "Directive")
                )
            })
    });
    let mut prop_entries = AllocVec::new_in(&allocator);

    for element in &class.body.body {
        let (decorators, key, is_static, value) = match element {
            ClassElement::PropertyDefinition(prop) => {
                (&prop.decorators, &prop.key, prop.r#static, prop.value.as_ref())
            }
            ClassElement::MethodDefinition(method) => {
                (&method.decorators, &method.key, method.r#static, None)
            }
            ClassElement::AccessorProperty(prop) => {
                (&prop.decorators, &prop.key, prop.r#static, prop.value.as_ref())
            }
            _ => continue,
        };

        // ngtsc excludes static and ECMAScript-private members from
        // `propDecorators` (`!member.isStatic && accessLevel !==
        // EcmaScriptPrivate`); a private name yields `None` from
        // `member_key_name` either way.
        if is_static {
            continue;
        }

        let Some((prop_name, quoted)) = member_key_name(allocator, key) else {
            continue;
        };

        // Filter to Angular property decorators: with the file's imports, any
        // `@angular/core` decorator counts (`isAngularDecorator`, see
        // [`crate::directive::is_angular_core_decorator`]) — `@Inject()` or
        // `@Component()` on a member too, not only the known member decorator
        // names. Without them (`None`), the known-name list stays: the import
        // can't be checked, so accepting every named decorator would mislist
        // foreign ones.
        let angular_decorators: std::vec::Vec<_> = decorators
            .iter()
            .filter(|d| match consts {
                Some(_) => crate::directive::is_angular_core_decorator(d, consts),
                None => get_decorator_name(d).is_some_and(|n| ANGULAR_PROP_DECORATORS.contains(&n)),
            })
            .collect();

        // ngtsc lists any member that carries decorators — even when none
        // of them are Angular's — as `prop: []` (`decoratedClassMemberTo-
        // Metadata` filters to Angular decorators, but the member entry is
        // unconditional on `member.decorators.length > 0`, metadata.ts:107).
        // `member.decorators` is already filtered by the reflection host:
        // `_reflectDecorator` drops a decorator whose callee isn't an
        // identifier or `ns.Name` access (`isDecoratorIdentifier`), so an
        // `@a.b.Foo()` or `@(a.Foo)()` member counts as undecorated and
        // reaches the initializer-API synthesis below.
        if decorators.iter().any(is_reflectable_decorator) {
            // Build decorators array from the real decorators present in source.
            let decorators_array = build_decorator_metadata_array(
                &allocator,
                &angular_decorators,
                source_text,
                None,
                None,
                None,
                None,
            );
            prop_entries.push(LiteralMapEntry::new(prop_name, decorators_array, quoted));
            continue;
        }

        // No real Angular prop decorator. Synthesize one for initializer-API members
        // (`input()`/`output()`/`model()`/`viewChild()`/…) so JIT recompilation
        // (`TestBed.overrideComponent`) can reflect them — signal members live only in
        // the AOT `ɵcmp`, which the JIT recompile discards. Mirrors Angular's
        // compiler-cli `initializer_api_transforms` (applied by the Angular CLI in test
        // builds); without it, `setInput`/router-binding fail with NG0315/NG0303/NG0950.
        if lists_signal_members
            && let Some(value) = value
            && let Some(decorators_array) = build_initializer_api_prop_decorators(
                &allocator,
                value,
                &prop_name,
                source_text,
                namespace_registry,
                consts,
            )
        {
            prop_entries.push(LiteralMapEntry::new(prop_name, decorators_array, quoted));
        }
    }

    if prop_entries.is_empty() {
        return None;
    }

    Some(OutputExpression::LiteralMap(Box::new_in(
        LiteralMapExpr { entries: prop_entries, source_span: None },
        &allocator,
    )))
}

/// Build the synthetic prop-decorator array for a field initialized with an
/// Angular initializer API (`input()`, `output()`, `model()`, or a signal query).
/// Returns `None` when the initializer is not a recognized initializer API.
fn build_initializer_api_prop_decorators<'a>(
    allocator: &'a Allocator,
    value: &Expression<'a>,
    property_name: &Ident<'a>,
    source_text: Option<&'a str>,
    namespace_registry: &mut NamespaceRegistry<'a>,
    consts: Option<&StringConsts<'a>>,
) -> Option<OutputExpression<'a>> {
    let mut decorators = AllocVec::new_in(&allocator);

    if let Some(input) = try_parse_signal_input(allocator, value, property_name.clone(), consts) {
        // input() / input.required() → `Input({ isSignal, alias, required })`
        decorators.push(build_signal_input_decorator(allocator, namespace_registry, &input));
    } else if let Some(model) =
        try_parse_signal_model(allocator, value, property_name.clone(), consts)
    {
        // model() → `Input({ isSignal, alias, required })` + `Output("<name>Change")`
        decorators.push(build_signal_input_decorator(allocator, namespace_registry, &model.input));
        decorators.push(build_core_decorator_with_string_arg(
            &allocator,
            namespace_registry,
            "Output",
            model.output.1.clone(),
        ));
    } else if let Some((_, binding)) =
        try_parse_signal_output(allocator, value, property_name.clone(), consts)
    {
        // output() / outputFromObservable() → `Output("<binding>")`
        decorators.push(build_core_decorator_with_string_arg(
            &allocator,
            namespace_registry,
            "Output",
            binding,
        ));
    } else if let Some(query) =
        build_signal_query_decorator(allocator, value, source_text, namespace_registry, consts)
    {
        decorators.push(query);
    }

    if decorators.is_empty() {
        return None;
    }

    Some(OutputExpression::LiteralArray(Box::new_in(
        LiteralArrayExpr { entries: decorators, source_span: None },
        &allocator,
    )))
}

/// Build `{ type: i0.Input, args: [{ isSignal: true, alias, required }] }`.
///
/// Matches the `setClassMetadata` shape emitted by `@angular/compiler-cli` (verified against
/// ngc's output) for both `input()`/`input.required()` and `model()`'s input: a three-field
/// config with no `transform` key (signal inputs handle transforms via the input signal at
/// runtime, so the decorator carries no transform).
fn build_signal_input_decorator<'a>(
    allocator: &'a Allocator,
    namespace_registry: &mut NamespaceRegistry<'a>,
    input: &R3InputMetadata<'a>,
) -> OutputExpression<'a> {
    let mut config = AllocVec::new_in(&allocator);
    config.push(LiteralMapEntry::new(
        Ident::from("isSignal"),
        bool_literal(allocator, true),
        false,
    ));
    config.push(LiteralMapEntry::new(
        Ident::from("alias"),
        string_literal(allocator, input.binding_property_name.clone()),
        false,
    ));
    config.push(LiteralMapEntry::new(
        Ident::from("required"),
        bool_literal(allocator, input.required),
        false,
    ));

    let mut args = AllocVec::new_in(&allocator);
    args.push(OutputExpression::LiteralMap(Box::new_in(
        LiteralMapExpr { entries: config, source_span: None },
        &allocator,
    )));
    build_core_decorator(allocator, namespace_registry, "Input", args)
}

/// Build a query decorator from a signal-query initializer
/// (`viewChild`/`viewChildren`/`contentChild`/`contentChildren`), reusing the source
/// positional arguments: `Decorator(<predicate>, { ...<sourceOptions>, isSignal: true })`.
/// Mirrors Angular's `queryFunctionsTransforms`.
fn build_signal_query_decorator<'a>(
    allocator: &'a Allocator,
    value: &Expression<'a>,
    source_text: Option<&'a str>,
    namespace_registry: &mut NamespaceRegistry<'a>,
    consts: Option<&StringConsts<'a>>,
) -> Option<OutputExpression<'a>> {
    let ((function, _), _, call) = initializer_api_call(value, consts, &QUERY_APIS)?;
    let decorator_name = match function {
        "viewChild" => "ViewChild",
        "viewChildren" => "ViewChildren",
        "contentChild" => "ContentChild",
        _ => "ContentChildren",
    };

    // Predicate: the first positional argument (required), reused as-is. A query with
    // no locator is invalid (ngc errors); skip synthesis rather than emit a malformed
    // decorator. A `...args` spread isn't an `Expression`; like the compiled
    // query's `WrappedNodeExpr` fallback, only the raw source can stand in.
    let first = call.arguments.first()?;
    let predicate = match first.as_expression() {
        // Like ngtsc's `memberMetadataFromSignalQuery`, a predicate other than a string or a
        // call (a class) is wrapped in `forwardRef(() => <predicate>)`: `setClassMetadata` runs
        // as soon as the class is defined, unlike the query initializer, so a class declared
        // later in the file would be read before it is initialized.
        Some(expr) => {
            let predicate = convert_oxc_expression(allocator, expr, source_text)?;
            let string_or_call = match expr {
                Expression::StringLiteral(_) | Expression::CallExpression(_) => true,
                Expression::TemplateLiteral(template) => template.expressions.is_empty(),
                // `a?.b()` is a call too, as `ts.isCallExpression` sees it
                Expression::ChainExpression(chain) => {
                    matches!(chain.expression, ChainElement::CallExpression(_))
                }
                _ => false,
            };
            if string_or_call {
                predicate
            } else {
                forward_ref(allocator, namespace_registry, predicate)
            }
        }
        None => make_raw_source(allocator, source_text, first.span())?,
    };
    let mut args = AllocVec::new_in(&allocator);
    args.push(predicate);

    // Options: `{ ...<sourceOptions>, isSignal: true }`. Spread the second positional
    // argument verbatim (matching Angular's `factory.createSpreadAssignment(callArgs[1])`),
    // which preserves any options expression, object literal or not.
    let mut options = AllocVec::new_in(&allocator);
    if let Some(second) = call.arguments.get(1)
        && let Some(expr) = second.as_expression()
        && let Some(source_options) = convert_oxc_expression(allocator, expr, source_text)
    {
        options.push(LiteralMapEntry::spread(source_options));
    }
    options.push(LiteralMapEntry::new(
        Ident::from("isSignal"),
        bool_literal(allocator, true),
        false,
    ));
    args.push(OutputExpression::LiteralMap(Box::new_in(
        LiteralMapExpr { entries: options, source_span: None },
        &allocator,
    )));

    Some(build_core_decorator(allocator, namespace_registry, decorator_name, args))
}

/// `i0.forwardRef(() => <expression>)`.
fn forward_ref<'a>(
    allocator: &'a Allocator,
    namespace_registry: &mut NamespaceRegistry<'a>,
    expression: OutputExpression<'a>,
) -> OutputExpression<'a> {
    let arrow = OutputExpression::ArrowFunction(Box::new_in(
        ArrowFunctionExpr {
            params: AllocVec::new_in(&allocator),
            body: ArrowFunctionBody::Expression(Box::new_in(expression, &allocator)),
            source_span: None,
        },
        &allocator,
    ));
    let mut args = AllocVec::new_in(&allocator);
    args.push(arrow);
    OutputExpression::InvokeFunction(Box::new_in(
        InvokeFunctionExpr {
            fn_expr: Box::new_in(
                core_member(allocator, namespace_registry, "forwardRef"),
                &allocator,
            ),
            args,
            pure: false,
            optional: false,
            source_span: None,
        },
        &allocator,
    ))
}

/// `i0.<name>`: a member of the `@angular/core` namespace import.
fn core_member<'a>(
    allocator: &'a Allocator,
    namespace_registry: &mut NamespaceRegistry<'a>,
    name: &'static str,
) -> OutputExpression<'a> {
    let core_namespace = namespace_registry.get_or_assign(&Ident::from(crate::r3::CORE));
    OutputExpression::ReadProp(Box::new_in(
        ReadPropExpr {
            receiver: Box::new_in(
                OutputExpression::ReadVar(Box::new_in(
                    ReadVarExpr { name: core_namespace, source_span: None },
                    &allocator,
                )),
                &allocator,
            ),
            name: Ident::from(name),
            optional: false,
            source_span: None,
        },
        &allocator,
    ))
}

/// Build `{ type: i0.<name>, args: ["<arg>"] }` for a decorator taking a single string.
fn build_core_decorator_with_string_arg<'a>(
    allocator: &'a Allocator,
    namespace_registry: &mut NamespaceRegistry<'a>,
    decorator_name: &'static str,
    arg: Ident<'a>,
) -> OutputExpression<'a> {
    let mut args = AllocVec::new_in(&allocator);
    args.push(string_literal(allocator, arg));
    build_core_decorator(allocator, namespace_registry, decorator_name, args)
}

/// Build a synthetic Angular core decorator metadata object: `{ type: i0.<name>, args: [...] }`.
/// The decorator type is referenced through the `@angular/core` namespace import (`i0`), since a
/// component using signal APIs imports `input`/`output`/… rather than the `Input`/`Output`/query
/// decorators themselves.
fn build_core_decorator<'a>(
    allocator: &'a Allocator,
    namespace_registry: &mut NamespaceRegistry<'a>,
    decorator_name: &'static str,
    args: AllocVec<'a, OutputExpression<'a>>,
) -> OutputExpression<'a> {
    let type_expr = core_member(allocator, namespace_registry, decorator_name);

    let mut entries = AllocVec::new_in(&allocator);
    entries.push(LiteralMapEntry::new(Ident::from("type"), type_expr, false));
    if !args.is_empty() {
        entries.push(LiteralMapEntry::new(
            Ident::from("args"),
            OutputExpression::LiteralArray(Box::new_in(
                LiteralArrayExpr { entries: args, source_span: None },
                &allocator,
            )),
            false,
        ));
    }

    OutputExpression::LiteralMap(Box::new_in(
        LiteralMapExpr { entries, source_span: None },
        &allocator,
    ))
}

/// Build a boolean literal output expression.
fn bool_literal<'a>(allocator: &'a Allocator, value: bool) -> OutputExpression<'a> {
    OutputExpression::Literal(Box::new_in(
        LiteralExpr { value: LiteralValue::Boolean(value), source_span: None },
        &allocator,
    ))
}

/// Build a string literal output expression.
fn string_literal<'a>(allocator: &'a Allocator, value: Ident<'a>) -> OutputExpression<'a> {
    OutputExpression::Literal(Box::new_in(
        LiteralExpr { value: LiteralValue::String(value), source_span: None },
        &allocator,
    ))
}

// ============================================================================
// Internal helper functions
// ============================================================================

/// Build the `type:` expression for one constructor parameter, mirroring
/// ngtsc's `typeToValue` (`type_to_value.ts`) in local-compilation mode — the
/// mode single-file OXC compilation corresponds to (the e2e oracle runs
/// `experimental-local`). `None` — emitted as `undefined` — when the
/// reference is `UNAVAILABLE` upstream: the annotation isn't a bare
/// `TSTypeReference` after `T | null` narrowing (parens, other unions,
/// `typeof`, primitives, `this`), it's a bare class type parameter, a
/// type-only or bare namespace import, or it ends at an interface or type
/// alias declared in the file. In local mode other value-less names (vars,
/// bare namespaces, missing members, undeclared names) emit as written —
/// upstream wraps them in `/* @ts-ignore */` rather than emitting
/// `undefined`. The DI dependency is not consulted: upstream derives `type:`
/// purely from the type annotation.
///
/// `const enum`s follow full and partial compilation instead, the modes the
/// Angular CLI and ng-packagr run: there `typeToValue` gives
/// `noValueDeclaration` for a `ConstEnum` symbol, so `type:` is `undefined`.
/// That holds for one declared in the file and for an import the cross-file
/// analysis followed to one ([`crate::ImportInfo::is_const_enum`],
/// [`StringConsts::is_imported_const_enum`]). `const_enums_visible` is whether
/// the class sees the file-scope names (not one nested in a function or
/// block).
fn build_param_type_expression<'a>(
    allocator: &'a Allocator,
    class: &Class<'_>,
    param: crate::util::CtorParam<'_, 'a>,
    namespace_registry: &mut NamespaceRegistry<'a>,
    import_map: &ImportMap<'a>,
    type_params: &FxHashSet<Ident<'a>>,
    local_decls: Option<&LocalDecls<'a>>,
    consts: Option<&StringConsts<'a>>,
    const_enums_visible: bool,
) -> Option<OutputExpression<'a>> {
    let const_enum_scope = consts.filter(|_| const_enums_visible);
    // Upstream's getConstructorParameters first narrows `T | null` to `T`
    // (typescript.ts); `typeToValue` then requires a bare `TypeReferenceNode`
    // — `(X)`, `X | undefined`, `X | Y`, `typeof`, `this`, primitives are
    // `unsupportedType` → `undefined`.
    let type_annotation = param.type_annotation?;
    let type_ref = param_type_reference(&type_annotation.type_annotation)?;

    // The entity path: `Foo` → ["Foo"], `ns.Foo` → ["ns", "Foo"]. `this` is
    // not expressible in metadata — `undefined`.
    let path = entity_path(&type_ref.type_name)?;
    let leftmost = *path.first().unwrap();

    // A class type parameter is type-only (`TypeParameter`) — `undefined`.
    // Only for a bare reference: `T.Inner` resolves to a member symbol with no
    // type-only declaration and emits `T.Inner` in local compilation.
    if path.len() == 1 && type_params.contains(&leftmost) {
        return None;
    }

    // The leftmost name imported: `import type`/`import { type X }` cannot be
    // referenced (`undefined`); a namespace import as the whole reference
    // (`x: ns`) likewise; anything else emits `i{reg}.<path>` — including a
    // namespace import's members (`x: ns.Foo` → `i1.Foo`) and named-import
    // member paths (`x: mod.Foo` → `i1.mod.Foo`), mirroring `typeToValue`'s
    // ImportedTypeValueReference nestedPath handling.
    if let Some(import_info) = import_map.get(&leftmost) {
        if import_info.is_type_only || path.len() == 1 && !import_info.is_named_import {
            return None;
        }
        // An imported `const enum` (`import { KeyCodes }`, `k.KeyCodes`,
        // `NS.Inner`): no value in full or partial `typeToValue`, so no `i1`
        // import either. An enum member (`k.KeyCodes.A`) keeps its reference.
        // An import that ends at an interface or type alias has no value
        // either (`noValueDeclaration`).
        if let Some(consts) = const_enum_scope
            && (path.len() == 1 && import_info.is_const_enum
                || consts.is_imported_const_enum(&path)
                || consts.is_imported_no_value(&path))
        {
            return None;
        }
        // `import Foo from 'm'`: upstream emits the local name itself (LOCAL
        // with a `defaultImportStatement`), never `i1.default`. The specifier
        // kind matters — `import { default as Foo }` is IMPORTED and emits
        // `i1.default`, which the named-import path below produces. A reused
        // import is written as in the file too.
        if import_info.is_default_import
            || consts.is_some_and(|consts| consts.reuses_import(&path, class))
        {
            return Some(read_prop_path(
                allocator,
                OutputExpression::ReadVar(Box::new_in(
                    ReadVarExpr { name: leftmost, source_span: None },
                    &allocator,
                )),
                &path[1..],
            ));
        }
        let namespace = namespace_registry.get_or_assign(&import_info.source_module);
        let mut segments: std::vec::Vec<Ident<'a>> = std::vec::Vec::with_capacity(path.len());
        if import_info.is_named_import {
            // Prefer the export name over the local alias (`Foo as Bar` → `i1.Foo`).
            segments.push(import_info.imported_name.unwrap_or(leftmost));
        }
        // The leftmost name is consumed by the import in both cases: a named
        // import resolves to the export name just pushed, and for a namespace
        // import the emitted `i{reg}` IS the namespace.
        segments.extend_from_slice(&path[1..]);
        return Some(read_prop_path(
            allocator,
            OutputExpression::ReadVar(Box::new_in(
                ReadVarExpr { name: namespace, source_span: None },
                &allocator,
            )),
            &segments,
        ));
    }

    // A local reference: `undefined` when the path ends at an interface or
    // type alias — the type-only declarations local `typeToValue` still
    // rejects (`isLocalCompilation` keeps only those three SyntaxKinds
    // unavailable) — or at a `const enum`, which full and partial
    // `typeToValue` reject too. Everything else — vars, functions, bare
    // namespace names, missing members, undeclared or global names — emits
    // as written, matching the upstream `/* @ts-ignore */ type: X` fallback.
    if let Some(decls) = local_decls
        && (decls.is_type_only(&path) || const_enums_visible && decls.is_const_enum(&path))
    {
        return None;
    }
    // A global with no runtime value (`Partial`, `NodeJS.Timeout`): ngtsc's
    // `typeToValue` finds an interface or type alias, or nothing, so it's
    // `undefined` in every mode. Only for a top-level class, which sees just
    // the file-scope names.
    if let Some(consts) = const_enum_scope
        && let (Some(program), Some(decls)) = (consts.program(), local_decls)
        && crate::component::lib_type_names::names_top_level_lib_type(
            program,
            decls,
            &path.iter().map(Ident::as_str).collect::<std::vec::Vec<_>>(),
            consts.iterator_has_value(),
        )
    {
        return None;
    }
    let source_text = consts.and_then(StringConsts::program).map(|program| program.source_text);
    crate::util::type_name_to_value_expr(allocator, &type_ref.type_name, source_text)
}

/// Whether `class` is declared in `program`'s body, not in a function, block
/// or namespace.
fn is_top_level_class(program: &Program<'_>, class: &Class<'_>) -> bool {
    // The statement around the class, if any
    let body = class.body.span.start;
    let index = program.body.partition_point(|stmt| stmt.span().end <= body);
    let top = match program.body.get(index) {
        Some(Statement::ClassDeclaration(top)) => top,
        Some(Statement::ExportDeclaration(export)) => match &export.declaration {
            Declaration::ClassDeclaration(top) => top,
            _ => return false,
        },
        Some(Statement::ExportDefaultDeclaration(export)) => match &export.declaration {
            oxc_ast::ast::ExportDefaultDeclarationKind::ClassDeclaration(top) => top,
            _ => return false,
        },
        _ => return false,
    };
    std::ptr::eq(top.as_ref(), class)
}

/// The `TSTypeReference` a ctor-param annotation narrows to, mirroring
/// `getConstructorParameters` (`typescript.ts`): `T | null` unions keep the
/// single non-`null` member. It does NOT unwrap `TSParenthesizedType` —
/// `typeToValue` sees the parenthesized node and rejects it, so `(X | null)`
/// and `(X) | null` are `UNAVAILABLE`. The DI token of the parameter is read
/// from it too, and import elision needs the same narrowing to keep default
/// imports that metadata `type:` emits by local name.
pub fn param_type_reference<'t, 'a>(
    ts_type: &'t TSType<'a>,
) -> Option<&'t oxc_ast::ast::TSTypeReference<'a>> {
    let narrowed = match ts_type {
        TSType::TSUnionType(union) => {
            // Filter only `null` literal members (upstream checks
            // `LiteralTypeNode` with a `NullKeyword` literal — oxc's
            // `TSNullKeyword`); `undefined` members are not filtered.
            let mut non_null =
                union.types.iter().filter(|t| !matches!(t, TSType::TSNullKeyword(_)));
            let first = non_null.next()?;
            if non_null.next().is_some() {
                // `T | undefined`, `A | B`, etc. stay unions → UNAVAILABLE.
                return None;
            }
            first
        }
        other => other,
    };
    match narrowed {
        TSType::TSTypeReference(type_ref) => Some(type_ref),
        _ => None,
    }
}

/// The dotted path of a `TSTypeName`: `Foo` → `["Foo"]`, `ns.X.Y` → `["ns","X","Y"]`.
/// `this` (and anything else) yields `None` — it cannot be a value reference.
pub fn entity_path<'a>(name: &TSTypeName<'a>) -> Option<std::vec::Vec<Ident<'a>>> {
    let mut path = std::vec::Vec::new();
    let mut current = name;
    loop {
        match current {
            TSTypeName::IdentifierReference(id) => {
                path.push(id.name);
                break;
            }
            TSTypeName::QualifiedName(qualified) => {
                path.push(qualified.right.name);
                current = &qualified.left;
            }
            TSTypeName::ThisExpression(_) => return None,
        }
    }
    path.reverse();
    Some(path)
}

/// Fold a base expression and property names into `base.a.b.c`.
fn read_prop_path<'a>(
    allocator: &'a Allocator,
    base: OutputExpression<'a>,
    props: &[Ident<'a>],
) -> OutputExpression<'a> {
    props.iter().copied().fold(base, |receiver, name| {
        OutputExpression::ReadProp(Box::new_in(
            ReadPropExpr {
                receiver: Box::new_in(receiver, &allocator),
                name,
                optional: false,
                source_span: None,
            },
            &allocator,
        ))
    })
}

/// The class's type parameter names — type-only bindings upstream
/// (`TypeParameter`) even though they resolve inside the class.
pub fn type_param_names_of<'a>(class: &Class<'a>) -> FxHashSet<Ident<'a>> {
    class
        .type_parameters
        .as_ref()
        .map(|tp| tp.params.iter().map(|param| Ident::from(param.name.name.as_str())).collect())
        .unwrap_or_default()
}

/// Whether a namespace body holds only types: interfaces, type aliases,
/// local `import X = A.B` aliases and namespaces like it (TypeScript's
/// `NonInstantiated` module state). Anything else counts as instantiated,
/// a nested `const enum` and an empty statement too.
pub(crate) fn declares_only_types(body: &TSNamespaceDeclarationBody<'_>) -> bool {
    match body {
        TSNamespaceDeclarationBody::TSModuleBlock(block) => {
            block.body.iter().all(|stmt| match stmt {
                Statement::TSInterfaceDeclaration(_)
                | Statement::TSTypeAliasDeclaration(_)
                | Statement::TSImportEqualsDeclaration(_) => true,
                Statement::TSNamespaceDeclaration(ns) => declares_only_types(&ns.body),
                Statement::ExportDeclaration(export) => match &export.declaration {
                    Declaration::TSInterfaceDeclaration(_)
                    | Declaration::TSTypeAliasDeclaration(_) => true,
                    Declaration::TSNamespaceDeclaration(ns) => declares_only_types(&ns.body),
                    _ => false,
                },
                _ => false,
            })
        }
        TSNamespaceDeclarationBody::TSNamespaceDeclaration(ns) => declares_only_types(&ns.body),
    }
}

/// Names declared in the file, nested under their namespaces.
///
/// This models the local-compilation `typeToValue` (the mode the e2e
/// comparison and single-file transform target — `experimental-local`, which
/// matches what OXC can know from one file): only `TypeParameter`,
/// `TypeAliasDeclaration`, and `InterfaceDeclaration` are `UNAVAILABLE`;
/// everything else — vars, functions, bare namespace names, missing
/// members, undeclared names — is emitted as written with an upstream
/// `/* @ts-ignore */` (comparisons ignore the comment, and `Ident` output
/// can't carry one anyway). `const_enums` follows full and partial
/// compilation instead (see [`Self::is_const_enum`]). `type_decls` holds interfaces and type
/// aliases; `namespaces` records namespace bodies recursively, needed for
/// `ns.Interface` lookups and for the merged `interface I` + `namespace I`
/// case — the merged symbol's valueDeclaration is the namespace, so it emits.
#[derive(Clone, Default)]
pub(crate) struct LocalDecls<'a> {
    type_decls: FxHashSet<&'a str>,
    /// Names with a runtime declaration — classes, enums, functions, vars,
    /// `import X =` aliases. An interface or alias merged with one of these
    /// resolves to a symbol whose valueDeclaration is the value declaration,
    /// so `type:` emits it (ngtsc: `class Foo` + `interface Foo` → `Foo`).
    value_decls: FxHashSet<&'a str>,
    namespaces: FxHashMap<&'a str, LocalDecls<'a>>,
    /// Names a `declare global` block declares (root only). See
    /// [`Self::is_type_only_token`].
    global_names: FxHashSet<&'a str>,
    /// The members of the file's `declare global` blocks, merged (root
    /// only). See [`Self::declares_global_value`].
    global_decls: Option<std::boxed::Box<LocalDecls<'a>>>,
    /// Names declared by a `const enum` (also in `value_decls`). See
    /// [`Self::is_const_enum`].
    const_enums: FxHashSet<&'a str>,
    /// Names of namespaces that hold more than types (see
    /// [`declares_only_types`]). A `const enum` merged with one of them is a
    /// TypeScript error, so [`Self::is_const_enum`] keeps today's output.
    instantiated_namespaces: FxHashSet<&'a str>,
    /// For the declarations around a nested class, the file's: they count for
    /// the names that nothing in between declares (see [`Self::declaring`]).
    file: Option<std::rc::Rc<LocalDecls<'a>>>,
}

impl<'a> LocalDecls<'a> {
    /// Collect declarations from a statement list, unwrapping `export` and
    /// hoisting `declare global` bodies to file scope like ngtsc's program
    /// scope — wherever the `declare global` block is nested.
    pub(crate) fn collect(stmts: &'a [Statement<'a>]) -> Self {
        let mut decls = LocalDecls::default();
        // `declare global` inners bind at file scope, so they are queued and
        // inserted into the root `decls` rather than whichever namespace-level
        // LocalDecls discovered them.
        let mut globals: std::vec::Vec<&'a Statement<'a>> = std::vec::Vec::new();
        decls.insert_all(stmts, &mut globals);
        let mut global_decls = LocalDecls::default();
        let mut i = 0;
        while i < globals.len() {
            let stmt = globals[i];
            i += 1;
            decls.insert_statement(stmt, &mut globals);
            let mut global = LocalDecls::default();
            global.insert_statement(stmt, &mut std::vec::Vec::new());
            decls.global_names.extend(&global.type_decls);
            decls.global_names.extend(&global.value_decls);
            decls.global_names.extend(global.namespaces.keys());
            global_decls.merge(global);
        }
        if !globals.is_empty() {
            decls.global_decls = Some(std::boxed::Box::new(global_decls));
        }
        decls
    }

    /// The declarations of a function or block: interfaces, type aliases and
    /// type parameters in `types` (classes and enums may be there too), and
    /// `values`, `const_enums` among them.
    pub(crate) fn of_names(
        types: impl Iterator<Item = &'a str>,
        values: impl Iterator<Item = &'a str>,
        const_enums: impl Iterator<Item = &'a str>,
    ) -> Self {
        let value_decls: FxHashSet<_> = values.collect();
        LocalDecls {
            type_decls: types.filter(|name| !value_decls.contains(name)).collect(),
            value_decls,
            const_enums: const_enums.collect(),
            ..LocalDecls::default()
        }
    }

    /// The declarations of the `file`, to [`Self::shadow`] with those around a
    /// class.
    pub(crate) fn inside(file: std::rc::Rc<LocalDecls<'a>>) -> Self {
        LocalDecls { file: Some(file), ..LocalDecls::default() }
    }

    /// The declarations that say what `name` is: these, or the file's.
    fn declaring(&self, name: &str) -> &Self {
        match &self.file {
            Some(file)
                if !self.type_decls.contains(name)
                    && !self.value_decls.contains(name)
                    && !self.namespaces.contains_key(name) =>
            {
                file
            }
            _ => self,
        }
    }

    /// Adds the declarations of a scope inside this one, whose names hide
    /// this one's.
    pub(crate) fn shadow(&mut self, inner: LocalDecls<'a>) {
        let names =
            inner.type_decls.iter().chain(&inner.value_decls).chain(inner.namespaces.keys());
        for name in names {
            self.type_decls.remove(name);
            self.value_decls.remove(name);
            self.namespaces.remove(name);
            self.global_names.remove(name);
            self.const_enums.remove(name);
            self.instantiated_namespaces.remove(name);
        }
        self.type_decls.extend(inner.type_decls);
        self.value_decls.extend(inner.value_decls);
        self.namespaces.extend(inner.namespaces);
        self.const_enums.extend(inner.const_enums);
        self.instantiated_namespaces.extend(inner.instantiated_namespaces);
    }

    /// [`Self::shadow`] with the declarations of the namespace `name`.
    pub(crate) fn enter_namespace(&mut self, name: &str) {
        if let Some(namespace) = self.declaring(name).namespaces.get(name).cloned() {
            self.shadow(namespace);
        }
    }

    fn insert_all(
        &mut self,
        stmts: &'a [Statement<'a>],
        globals: &mut std::vec::Vec<&'a Statement<'a>>,
    ) {
        for stmt in stmts {
            self.insert_statement(stmt, globals);
        }
    }

    fn insert_statement(
        &mut self,
        stmt: &'a Statement<'a>,
        globals: &mut std::vec::Vec<&'a Statement<'a>>,
    ) {
        match stmt {
            Statement::TSInterfaceDeclaration(decl) => {
                self.type_decls.insert(decl.id.name.as_str());
            }
            Statement::TSTypeAliasDeclaration(decl) => {
                self.type_decls.insert(decl.id.name.as_str());
            }
            Statement::TSNamespaceDeclaration(decl) => self.insert_namespace(decl, globals),
            Statement::ExportDeclaration(export) => {
                self.insert_declaration(&export.declaration, globals);
            }
            Statement::ExportDefaultDeclaration(export) => {
                match &export.declaration {
                    oxc_ast::ast::ExportDefaultDeclarationKind::TSInterfaceDeclaration(iface) => {
                        self.type_decls.insert(iface.id.name.as_str());
                    }
                    // `export default class Foo {}` / `function Foo` bind `Foo`
                    // as a value.
                    oxc_ast::ast::ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                        if let Some(id) = &class.id {
                            self.value_decls.insert(id.name.as_str());
                        }
                    }
                    oxc_ast::ast::ExportDefaultDeclarationKind::FunctionDeclaration(func) => {
                        if let Some(id) = &func.id {
                            self.value_decls.insert(id.name.as_str());
                        }
                    }
                    _ => {}
                }
            }
            Statement::VariableDeclaration(decl) => self.insert_var_names(decl),
            Statement::FunctionDeclaration(func) => {
                if let Some(id) = &func.id {
                    self.value_decls.insert(id.name.as_str());
                }
            }
            Statement::ClassDeclaration(class) => {
                if let Some(id) = &class.id {
                    self.value_decls.insert(id.name.as_str());
                }
            }
            Statement::TSEnumDeclaration(decl) => {
                self.value_decls.insert(decl.id.name.as_str());
                if decl.r#const {
                    self.const_enums.insert(decl.id.name.as_str());
                }
            }
            Statement::TSImportEqualsDeclaration(decl) => {
                if decl.import_kind.is_type() {
                    self.type_decls.insert(decl.id.name.as_str());
                } else {
                    self.value_decls.insert(decl.id.name.as_str());
                }
            }
            // `declare global { ... }` binds at file scope: queue its members
            // for the root `LocalDecls` (`collect` drains `globals`).
            Statement::TSGlobalDeclaration(global) => {
                globals.extend(global.body.body.iter());
            }
            _ => self.insert_hoisted_vars(stmt),
        }
    }

    /// The `var`s of a block or loop: they bind in the enclosing scope, so
    /// `{ var Foo = class {} }` merges with `interface Foo` (a value). Function
    /// and class bodies have their own scope.
    fn insert_hoisted_vars(&mut self, stmt: &'a Statement<'a>) {
        match stmt {
            Statement::VariableDeclaration(decl) if decl.kind.is_var() => {
                self.insert_var_names(decl);
            }
            Statement::BlockStatement(block) => {
                block.body.iter().for_each(|stmt| self.insert_hoisted_vars(stmt));
            }
            Statement::IfStatement(stmt) => {
                self.insert_hoisted_vars(&stmt.consequent);
                if let Some(alternate) = &stmt.alternate {
                    self.insert_hoisted_vars(alternate);
                }
            }
            Statement::ForStatement(stmt) => {
                if let Some(ForStatementInit::VariableDeclaration(decl)) = &stmt.init
                    && decl.kind.is_var()
                {
                    self.insert_var_names(decl);
                }
                self.insert_hoisted_vars(&stmt.body);
            }
            Statement::ForInStatement(stmt) => {
                self.insert_loop_left(&stmt.left);
                self.insert_hoisted_vars(&stmt.body);
            }
            Statement::ForOfStatement(stmt) => {
                self.insert_loop_left(&stmt.left);
                self.insert_hoisted_vars(&stmt.body);
            }
            Statement::WhileStatement(stmt) => self.insert_hoisted_vars(&stmt.body),
            Statement::DoWhileStatement(stmt) => self.insert_hoisted_vars(&stmt.body),
            Statement::LabeledStatement(stmt) => self.insert_hoisted_vars(&stmt.body),
            Statement::TryStatement(stmt) => {
                stmt.block.body.iter().for_each(|stmt| self.insert_hoisted_vars(stmt));
                if let Some(handler) = &stmt.handler {
                    handler.body.body.iter().for_each(|stmt| self.insert_hoisted_vars(stmt));
                }
                if let Some(finalizer) = &stmt.finalizer {
                    finalizer.body.iter().for_each(|stmt| self.insert_hoisted_vars(stmt));
                }
            }
            Statement::SwitchStatement(stmt) => {
                for case in &stmt.cases {
                    case.consequent.iter().for_each(|stmt| self.insert_hoisted_vars(stmt));
                }
            }
            _ => {}
        }
    }

    fn insert_loop_left(&mut self, left: &'a ForStatementLeft<'a>) {
        if let ForStatementLeft::VariableDeclaration(decl) = left
            && decl.kind.is_var()
        {
            self.insert_var_names(decl);
        }
    }

    fn insert_declaration(
        &mut self,
        decl: &'a Declaration<'a>,
        globals: &mut std::vec::Vec<&'a Statement<'a>>,
    ) {
        match decl {
            Declaration::TSInterfaceDeclaration(d) => {
                self.type_decls.insert(d.id.name.as_str());
            }
            Declaration::TSTypeAliasDeclaration(d) => {
                self.type_decls.insert(d.id.name.as_str());
            }
            Declaration::TSNamespaceDeclaration(d) => self.insert_namespace(d, globals),
            Declaration::TSGlobalDeclaration(d) => {
                globals.extend(d.body.body.iter());
            }
            Declaration::VariableDeclaration(d) => self.insert_var_names(d),
            Declaration::FunctionDeclaration(func) => {
                if let Some(id) = &func.id {
                    self.value_decls.insert(id.name.as_str());
                }
            }
            Declaration::ClassDeclaration(class) => {
                if let Some(id) = &class.id {
                    self.value_decls.insert(id.name.as_str());
                }
            }
            Declaration::TSEnumDeclaration(d) => {
                self.value_decls.insert(d.id.name.as_str());
                if d.r#const {
                    self.const_enums.insert(d.id.name.as_str());
                }
            }
            Declaration::TSImportEqualsDeclaration(d) => {
                if d.import_kind.is_type() {
                    self.type_decls.insert(d.id.name.as_str());
                } else {
                    self.value_decls.insert(d.id.name.as_str());
                }
            }
            // `declare module "x" {}` — ambient module, not a value.
            Declaration::TSExternalModuleDeclaration(_) => {}
        }
    }

    /// Every bound name of a `var`/`let`/`const` declaration is a value —
    /// including destructured bindings (`const { X } = …`).
    fn insert_var_names(&mut self, decl: &'a VariableDeclaration<'a>) {
        for declarator in &decl.declarations {
            Self::collect_binding_names(&declarator.id, &mut self.value_decls);
        }
    }

    fn collect_binding_names(pattern: &'a BindingPattern<'a>, out: &mut FxHashSet<&'a str>) {
        match pattern {
            BindingPattern::BindingIdentifier(id) => {
                out.insert(id.name.as_str());
            }
            BindingPattern::ObjectPattern(obj) => {
                for prop in &obj.properties {
                    Self::collect_binding_names(&prop.value, out);
                }
                if let Some(rest) = &obj.rest {
                    Self::collect_binding_names(&rest.argument, out);
                }
            }
            BindingPattern::ArrayPattern(arr) => {
                for elem in arr
                    .elements
                    .iter()
                    .filter_map(oxc_ast::ast::ArrayPatternElement::as_binding_pattern)
                {
                    Self::collect_binding_names(elem, out);
                }
                if let Some(rest) = &arr.rest {
                    Self::collect_binding_names(&rest.argument, out);
                }
            }
            BindingPattern::AssignmentPattern(assign) => {
                Self::collect_binding_names(&assign.left, out);
            }
        }
    }

    fn insert_namespace(
        &mut self,
        decl: &'a oxc_ast::ast::TSNamespaceDeclaration<'a>,
        globals: &mut std::vec::Vec<&'a Statement<'a>>,
    ) {
        if !declares_only_types(&decl.body) {
            self.instantiated_namespaces.insert(decl.id.name.as_str());
        }
        self.namespaces.entry(decl.id.name.as_str()).or_default().merge(Self::from_namespace_body(
            &decl.body,
            decl.declare,
            globals,
        ));
    }

    /// `ambient` is whether the namespace is `declare`d, where every member
    /// is visible from outside it.
    fn from_namespace_body(
        body: &'a TSNamespaceDeclarationBody<'a>,
        ambient: bool,
        globals: &mut std::vec::Vec<&'a Statement<'a>>,
    ) -> Self {
        match body {
            TSNamespaceDeclarationBody::TSModuleBlock(block) => {
                let mut decls = LocalDecls::default();
                decls.insert_all(&block.body, globals);
                // `NS.E` reads an exported member only: a const enum the block
                // keeps to itself must not hide an exported `E` that another
                // `namespace NS` block declares.
                // The same goes for a namespace the block keeps to itself: it
                // doesn't merge with an exported `const enum` of another block.
                if !ambient {
                    decls.const_enums.retain(|name| {
                        block.body.iter().any(|stmt| {
                            matches!(stmt, Statement::ExportDeclaration(export)
                                if matches!(&export.declaration,
                                    Declaration::TSEnumDeclaration(e) if e.id.name == *name))
                        })
                    });
                    decls.instantiated_namespaces.retain(|name| {
                        block.body.iter().any(|stmt| {
                            matches!(stmt, Statement::ExportDeclaration(export)
                                if matches!(&export.declaration,
                                    Declaration::TSNamespaceDeclaration(ns) if ns.id.name == *name))
                        })
                    });
                }
                decls
            }
            // `namespace Outer.Inner { ... }` nests by qualified name.
            TSNamespaceDeclarationBody::TSNamespaceDeclaration(nested) => {
                let mut decls = LocalDecls::default();
                if !declares_only_types(&nested.body) {
                    decls.instantiated_namespaces.insert(nested.id.name.as_str());
                }
                decls.namespaces.insert(
                    nested.id.name.as_str(),
                    Self::from_namespace_body(&nested.body, ambient || nested.declare, globals),
                );
                decls
            }
        }
    }

    fn merge(&mut self, other: LocalDecls<'a>) {
        self.type_decls.extend(other.type_decls);
        self.value_decls.extend(other.value_decls);
        self.const_enums.extend(other.const_enums);
        self.instantiated_namespaces.extend(other.instantiated_namespaces);
        for (name, nested) in other.namespaces {
            self.namespaces.entry(name).or_default().merge(nested);
        }
    }

    /// Whether `path` — `["ns", ..., "Name"]` — ends at a type-only
    /// declaration (interface or type alias) that no same-named namespace
    /// or value declaration merges with. Only that case is `UNAVAILABLE` in
    /// local compilation; everything else emits as written.
    pub(crate) fn is_type_only(&self, path: &[Ident<'_>]) -> bool {
        match path.split_first() {
            None => false,
            // A merged `interface I` + `namespace I` or `interface I` +
            // `class I` resolves to a symbol whose valueDeclaration is the
            // namespace or class → a value upstream.
            Some((name, [])) => {
                let decls = self.declaring(name);
                decls.type_decls.contains(name.as_str())
                    && !decls.namespaces.contains_key(name.as_str())
                    && !decls.value_decls.contains(name.as_str())
            }
            Some((name, rest)) => self
                .declaring(name)
                .namespaces
                .get(name.as_str())
                .is_some_and(|nested| nested.is_type_only(rest)),
        }
    }

    /// Whether `path` — `["ns", ..., "Name"]` — ends at a `const enum`
    /// (`declare const enum` too). ngtsc's `typeToValue` has no value for
    /// it outside local compilation (`decl.flags & ts.SymbolFlags.ConstEnum`
    /// gives `noValueDeclaration`), so full and partial metadata write
    /// `type: undefined`. That holds when it merges with namespaces that
    /// only hold types too. A name an instantiated namespace, interface,
    /// type alias or `declare global` block also declares is left out: that
    /// is a TypeScript error, or one file can't be sure what it merges with,
    /// so it keeps today's output.
    pub(crate) fn is_const_enum(&self, path: &[Ident<'_>]) -> bool {
        match path.split_first() {
            None => false,
            Some((name, [])) => {
                let name = name.as_str();
                let decls = self.declaring(name);
                decls.const_enums.contains(name)
                    && !decls.instantiated_namespaces.contains(name)
                    && !decls.type_decls.contains(name)
                    && !decls.global_names.contains(name)
            }
            Some((name, rest)) => {
                let decls = self.declaring(name);
                !decls.global_names.contains(name.as_str())
                    && decls
                        .namespaces
                        .get(name.as_str())
                        .is_some_and(|nested| nested.is_const_enum(rest))
            }
        }
    }

    /// [`Self::is_type_only`] for a DI token of `class`'s constructor, leaving
    /// out names one file can't prove have no value:
    /// - the class's own name: a class nested in a block or function, named
    ///   like a top-level interface, is what its parameter types read;
    /// - a name a `declare global` block declares: it merges with values other
    ///   files declare (lib.dom's `declare var Window`);
    /// - a member of a namespace merged with a value: a class's statics can
    ///   hold it (`class NS { static Foo = .. }` + `namespace NS { interface Foo }`).
    pub(crate) fn is_type_only_token(&self, path: &[Ident<'_>], class: &Class<'_>) -> bool {
        let Some(root) = path.first() else { return false };
        class.id.as_ref().is_none_or(|id| id.name.as_str() != root.as_str())
            && !self.declaring(root).global_names.contains(root.as_str())
            && !self.merges_a_value(path)
            && self.is_type_only(path)
    }

    /// Whether a `declare global` block of the file declares the global at
    /// `path` as a value (a `var`, `function`, `class`, `enum` or
    /// instantiated namespace). An interface there only merges with the lib
    /// type. For `NS.Name` only the member counts: a value in `namespace NS`
    /// leaves `NS.Timeout` a lib interface.
    pub(crate) fn declares_global_value(&self, path: &[&str]) -> bool {
        let file = self.file.as_deref().unwrap_or(self);
        let (Some((name, namespaces)), Some(mut decls)) =
            (path.split_last(), file.global_decls.as_deref())
        else {
            return false;
        };
        for namespace in namespaces {
            match decls.namespaces.get(namespace) {
                Some(nested) => decls = nested,
                None => return false,
            }
        }
        decls.value_decls.contains(name) || decls.instantiated_namespaces.contains(name)
    }

    /// Whether a namespace on `path` (all names but the last) is also a value.
    fn merges_a_value(&self, path: &[Ident<'_>]) -> bool {
        match path {
            [name, rest @ ..] if !rest.is_empty() => {
                let decls = self.declaring(name);
                decls.value_decls.contains(name.as_str())
                    || decls.namespaces.get(name.as_str()).is_some_and(|ns| ns.merges_a_value(rest))
            }
            _ => false,
        }
    }
}

/// Extract Angular's decorators from a constructor parameter. With the file
/// (`Some(consts)`), any decorator imported from `@angular/core` is Angular's,
/// whatever its name — ngtsc's `isAngularDecorator` (`metadata.ts`), see
/// [`crate::directive::is_angular_core_decorator`]. Without it, only the known
/// parameter decorator names ([`crate::directive::angular_param_decorator`]):
/// provenance can't be proven, so a bare name-match is all that's safe.
fn extract_angular_decorators_from_param<'a, 'b>(
    param: crate::util::CtorParam<'b, 'a>,
    consts: Option<&StringConsts<'a>>,
) -> std::vec::Vec<&'b Decorator<'a>> {
    param
        .decorators
        .iter()
        .filter(|d| match consts {
            Some(consts) => crate::directive::is_angular_core_decorator(d, Some(consts)),
            None => crate::directive::angular_param_decorator(d, consts).is_some(),
        })
        .collect()
}

/// Whether ngtsc's reflection host keeps `decorator` in `member.decorators`:
/// `_reflectDecorator` returns `null` unless the (possibly called) decorator
/// expression is an identifier or `ns.Name` property access
/// (`isDecoratorIdentifier`). `@decs['Foo']()` or `@a.b.Foo()` don't reflect.
pub(crate) fn is_reflectable_decorator(decorator: &Decorator<'_>) -> bool {
    let expr = match &decorator.expression {
        Expression::CallExpression(call) => &call.callee,
        expr => expr,
    };
    match expr {
        Expression::Identifier(_) => true,
        Expression::StaticMemberExpression(m) => {
            matches!(&m.object, Expression::Identifier(_))
        }
        _ => false,
    }
}

/// Get the name of a decorator.
fn get_decorator_name<'a>(decorator: &Decorator<'a>) -> Option<&'a str> {
    match &decorator.expression {
        Expression::CallExpression(call) => match &call.callee {
            Expression::Identifier(id) => Some(id.name.as_str()),
            Expression::StaticMemberExpression(member) => Some(member.property.name.as_str()),
            _ => None,
        },
        Expression::Identifier(id) => Some(id.name.as_str()),
        _ => None,
    }
}

/// Get property key name as an Atom.
///
/// A string key holding a lone surrogate has no `&str` form, so it returns
/// `None` (and [`convert_plain_properties`] skips such entries too).
fn get_property_key_name<'a>(key: &PropertyKey<'a>) -> Option<Ident<'a>> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.into()),
        PropertyKey::StaticStringLiteral(lit) | PropertyKey::StringLiteral(lit) => {
            lit.value.as_str().map(Ident::from)
        }
        _ => None,
    }
}

/// The error ngtsc's `extractClassMetadata` has for a class with two decorated
/// members of one name, such as a getter and its setter: `propDecorators` can
/// only list one.
pub fn duplicate_decorated_members_error<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
) -> Option<OxcDiagnostic> {
    let class_name = class.id.as_ref()?.name;
    let mut seen = FxHashSet::default();
    let mut duplicates = class
        .body
        .body
        .iter()
        .filter_map(|element| {
            let (decorators, key, is_static) = match element {
                ClassElement::PropertyDefinition(p) => (&p.decorators, &p.key, p.r#static),
                ClassElement::MethodDefinition(m) => (&m.decorators, &m.key, m.r#static),
                ClassElement::AccessorProperty(p) => (&p.decorators, &p.key, p.r#static),
                _ => return None,
            };
            if is_static || !decorators.iter().any(is_reflectable_decorator) {
                return None;
            }
            let name = member_key_name(allocator, key)?.0;
            (!seen.insert(name)).then(|| (name, key.span()))
        })
        .peekable();
    let (_, span) = *duplicates.peek()?;
    let names: std::vec::Vec<_> = duplicates.map(|(name, _)| name.to_string()).collect();
    let message = format!(
        "Duplicate decorated properties found on class '{class_name}': {}",
        names.join(", ")
    );
    Some(ng_error(ErrorCode::DuplicateDecoratedProperties, message).with_label(span))
}

/// A class member's `propDecorators` key and whether it's quoted.
///
/// Like ngtsc's `shouldQuoteName` (`ts.isStringLiteralLike(nameNode)`), a
/// string-literal key (`'x-y'`, `'x'`) is always quoted in the emitted object
/// literal; a bare identifier is not. Private (`#x`), numeric and computed
/// (`['x']`) keys return `None`: ngtsc's `reflectClassMember` names no member
/// for the last two. A lone surrogate (`'\uD800'`) is stored as
/// [`crate::util::lone_surrogate`] describes.
fn member_key_name<'a>(
    allocator: &'a Allocator,
    key: &PropertyKey<'a>,
) -> Option<(Ident<'a>, bool)> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some((id.name.into(), false)),
        PropertyKey::StaticStringLiteral(lit) => {
            Some((js_str_to_ident(lit.value, allocator), true))
        }
        _ => None,
    }
}
