//! NgModule definition generation (ɵmod, ɵfac, ɵinj).
//!
//! This module generates the Angular runtime definitions that are added
//! as static properties on NgModule classes:
//!
//! - `ɵmod`: NgModule definition created by `ɵɵdefineNgModule()`
//! - `ɵfac`: Factory function for instantiation
//! - `ɵinj`: Injector definition created by `ɵɵdefineInjector()`
//!
//! ## Generated Output
//!
//! ```javascript
//! // Module definition (the scope is patched on below):
//! AppModule.ɵmod = /*@__PURE__*/ i0.ɵɵdefineNgModule({
//!   type: AppModule,
//!   bootstrap: [AppComponent]
//! });
//! (function() {
//!   i0.ɵɵsetNgModuleScope(AppModule, {
//!     declarations: [MyComponent],
//!     imports: [CommonModule],
//!     exports: [MyComponent]
//!   });
//! })();
//!
//! // Factory function:
//! AppModule.ɵfac = function AppModule_Factory(__ngFactoryType__) {
//!   return new (__ngFactoryType__ || AppModule)();
//! };
//!
//! // Injector definition:
//! AppModule.ɵinj = /*@__PURE__*/ i0.ɵɵdefineInjector({
//!   providers: [...],
//!   imports: [CommonModule]
//! });
//! ```

use oxc_allocator::{Allocator, Vec as OxcVec};

use super::compiler::{compile_ng_module, create_set_scope_side_effect};
use super::decorator::NgModuleMetadata;
use super::metadata::R3NgModuleMetadata;
use crate::CompilationMode;
use crate::factory::{
    FactoryTarget, R3ConstructorFactoryMetadata, R3DependencyMetadata, R3FactoryDeps,
    R3FactoryMetadata, compile_factory_function,
};
use crate::injector::{R3InjectorMetadataBuilder, compile_injector};
use crate::output::ast::{OutputExpression, OutputStatement, ReadVarExpr};
use crate::output::emitter::JsEmitter;
use crate::partial::injector::compile_declare_injector_from_metadata;
use crate::partial::ng_module::{
    compile_declare_factory_for_ng_module, compile_declare_ng_module_from_metadata,
};

/// Result of generating NgModule definition.
///
/// NgModules have a main definition (`ɵmod`) and potentially side-effect
/// statements for scope registration.
pub struct NgModuleDefinition<'a> {
    /// The ɵmod definition (NgModule metadata for Angular runtime).
    /// This is the result of `ɵɵdefineNgModule({...})`.
    pub mod_definition: OutputExpression<'a>,

    /// Additional side-effect statements (scope registration, module ID registration).
    /// These are IIFEs that should be executed after the module definition.
    pub statements: oxc_allocator::Vec<'a, OutputStatement<'a>>,
}

/// Full NgModule definition including ɵmod, ɵfac, and ɵinj.
pub struct FullNgModuleDefinition<'a> {
    /// The ɵmod definition (NgModule metadata for Angular runtime).
    pub mod_definition: OutputExpression<'a>,

    /// The ɵfac factory function for instantiation.
    pub fac_definition: OutputExpression<'a>,

    /// The ɵinj injector definition.
    pub inj_definition: OutputExpression<'a>,

    /// Additional side-effect statements (scope registration, module ID registration).
    pub statements: oxc_allocator::Vec<'a, OutputStatement<'a>>,

    /// The scope registration that ngtsc writes, for JIT only. It takes the place of the one in
    /// `statements` when the components list their dependencies.
    pub jit_scope: Option<OutputStatement<'a>>,
}

/// Generate ɵmod definition for an NgModule.
///
/// # Arguments
///
/// * `allocator` - Memory allocator
/// * `metadata` - NgModule R3 metadata (already converted from decorator metadata)
///
/// # Returns
///
/// The ɵmod definition and any side-effect statements.
///
/// # Example Output
///
/// ```javascript
/// // Module with inline scope:
/// AppModule.ɵmod = /*@__PURE__*/ i0.ɵɵdefineNgModule({
///   type: AppModule,
///   bootstrap: [AppComponent],
///   declarations: [MyComponent, MyDirective],
///   imports: [CommonModule],
///   exports: [MyComponent]
/// });
///
/// // Module with side-effect scope (not ngJitMode-guarded, see compiler.rs):
/// AppModule.ɵmod = /*@__PURE__*/ i0.ɵɵdefineNgModule({ type: AppModule });
/// (function() {
///   i0.ɵɵsetNgModuleScope(AppModule, { declarations: [...], imports: [...] });
/// })();
/// ```
pub fn generate_ng_module_definition<'a>(
    allocator: &'a Allocator,
    core_namespace: &'a str,
    metadata: &R3NgModuleMetadata<'a>,
) -> NgModuleDefinition<'a> {
    let result = compile_ng_module(allocator, core_namespace, metadata);
    NgModuleDefinition { mod_definition: result.expression, statements: result.statements }
}

/// Generate ɵmod definition directly from NgModule decorator metadata.
///
/// This is a convenience function that converts decorator metadata to R3 metadata
/// and generates the definition in one step.
///
/// # Arguments
///
/// * `allocator` - Memory allocator
/// * `metadata` - NgModule metadata extracted from `@NgModule` decorator
///
/// # Returns
///
/// `Some(NgModuleDefinition)` if conversion and compilation succeeded,
/// `None` if the metadata couldn't be converted to R3 format.
pub fn generate_ng_module_definition_from_decorator<'a>(
    allocator: &'a Allocator,
    core_namespace: &'a str,
    metadata: &NgModuleMetadata<'a>,
) -> Option<NgModuleDefinition<'a>> {
    let r3_metadata = metadata.to_r3_metadata(allocator)?;
    Some(generate_ng_module_definition(allocator, core_namespace, &r3_metadata))
}

/// Generate the full JavaScript output for an NgModule definition.
///
/// This function takes the NgModule definition and generates the complete
/// JavaScript code including:
/// 1. The main ɵmod definition assignment
/// 2. Any side-effect statements (scope registration)
///
/// # Arguments
///
/// * `class_name` - The name of the NgModule class
/// * `definition` - The generated NgModule definition
///
/// # Returns
///
/// A string containing the full JavaScript code for the NgModule definition.
pub fn emit_ng_module_definition(class_name: &str, definition: &NgModuleDefinition<'_>) -> String {
    let emitter = JsEmitter::new();

    // Start with the main ɵmod definition
    let mut output =
        format!("{}.ɵmod = {};", class_name, emitter.emit_expression(&definition.mod_definition));

    // Append any side-effect statements
    for stmt in &definition.statements {
        output.push('\n');
        output.push_str(&emitter.emit_statement(stmt));
    }

    output
}

/// Generate full NgModule definitions (ɵmod, ɵfac, ɵinj) from decorator metadata.
///
/// This generates all three required definitions for an NgModule:
/// - ɵmod: Module definition
/// - ɵfac: Factory function for instantiation
/// - ɵinj: Injector definition with providers and imports
///
/// # Arguments
///
/// * `allocator` - Memory allocator
/// * `metadata` - NgModule metadata extracted from `@NgModule` decorator
///
/// # Returns
///
/// `Some(FullNgModuleDefinition)` if generation succeeded,
/// `None` if the metadata couldn't be converted to R3 format.
pub fn generate_full_ng_module_definition<'a>(
    allocator: &'a Allocator,
    core_namespace: &'a str,
    metadata: &NgModuleMetadata<'a>,
    compilation_mode: CompilationMode,
    angular_version: Option<crate::AngularVersion>,
) -> Option<FullNgModuleDefinition<'a>> {
    let version = allocator.alloc_str(&crate::partial::declaration_version(angular_version));
    let mut r3_metadata = metadata.to_r3_metadata(allocator)?;
    // Like ngtsc's `resolveTypeList`, the partial declaration and the
    // full-mode scope list what the transform read: lists flattened, and
    // the NgModule of each `ModuleWithProviders`.
    {
        let resolved = |list: &OxcVec<'a, OutputExpression<'a>>| {
            OxcVec::from_iter_in(
                list.iter().map(|item| {
                    crate::ng_module::R3Reference::value_only(item.clone_in(allocator))
                }),
                &allocator,
            )
        };
        if let Some(list) = &metadata.partial_declarations {
            r3_metadata.declarations = resolved(list);
        }
        if let Some(list) = &metadata.partial_imports {
            r3_metadata.imports = resolved(list);
        }
        if let Some(list) = &metadata.partial_exports {
            r3_metadata.exports = resolved(list);
        }
    }

    // IMPORTANT: Generate ɵfac BEFORE ɵmod and ɵinj to match Angular's namespace index assignment order.
    // Angular processes results in order [fac, mod, inj, ...] during the transform phase
    // (see packages/compiler-cli/src/ngtsc/annotations/ng_module/src/handler.ts:1056-1076),
    // so factory dependencies get registered first, followed by module and injector dependencies.
    // This ensures namespace indices (i0, i1, i2, ...) are assigned in the same order.

    match compilation_mode {
        CompilationMode::Full => {
            let fac_definition = generate_ng_module_fac(allocator, core_namespace, metadata);
            let mod_result = compile_ng_module(allocator, core_namespace, &r3_metadata);
            let inj_definition = generate_ng_module_inj(allocator, core_namespace, metadata);
            Some(FullNgModuleDefinition {
                mod_definition: mod_result.expression,
                fac_definition,
                inj_definition,
                statements: mod_result.statements,
                jit_scope: create_set_scope_side_effect(
                    allocator,
                    core_namespace,
                    &r3_metadata,
                    true,
                ),
            })
        }
        CompilationMode::Partial => {
            // Partial mode banishes the `ɵɵsetNgModuleScope` side-effect
            // statement upstream-mandated; the linker re-creates remote
            // scoping at link time if needed. See
            // `compiler-cli/src/ngtsc/annotations/ng_module/src/handler.ts:971`.
            let fac_definition = compile_declare_factory_for_ng_module(
                allocator,
                core_namespace,
                version,
                &r3_metadata,
                metadata.deps.as_ref(),
            );
            let mod_definition = compile_declare_ng_module_from_metadata(
                allocator,
                core_namespace,
                version,
                &r3_metadata,
            );
            // Build the injector metadata using the same conversion the
            // full path uses (`generate_ng_module_inj`'s builder), then
            // hand it to the partial injector emitter.
            let inj_metadata = build_injector_metadata(allocator, metadata);
            let inj_definition = compile_declare_injector_from_metadata(
                allocator,
                core_namespace,
                version,
                &inj_metadata,
            );
            Some(FullNgModuleDefinition {
                mod_definition,
                fac_definition,
                inj_definition,
                statements: OxcVec::new_in(&allocator),
                jit_scope: None,
            })
        }
    }
}

/// Generate ɵfac factory function for an NgModule.
fn generate_ng_module_fac<'a>(
    allocator: &'a Allocator,
    core_namespace: &'a str,
    metadata: &NgModuleMetadata<'a>,
) -> OutputExpression<'a> {
    let factory_name = allocator.alloc_str(&format!("{}_Factory", metadata.class_name));

    let type_expr = OutputExpression::ReadVar(oxc_allocator::Box::new_in(
        ReadVarExpr { name: metadata.class_name.clone(), source_span: None },
        &allocator,
    ));

    // Convert deps to R3FactoryDeps
    let factory_deps = match &metadata.deps {
        Some(deps) => {
            let mut factory_deps: OxcVec<'a, R3DependencyMetadata<'a>> =
                OxcVec::with_capacity_in(deps.len(), &allocator);
            for dep in deps {
                factory_deps.push(R3DependencyMetadata {
                    token: dep.token.as_ref().map(|t| t.clone_in(allocator)),
                    attribute_name_type: dep
                        .attribute_name_type
                        .as_ref()
                        .map(|a| a.clone_in(allocator)),
                    host: dep.host,
                    optional: dep.optional,
                    self_: dep.self_,
                    skip_self: dep.skip_self,
                    type_only_invalid: dep.type_only_invalid,
                });
            }
            R3FactoryDeps::Valid(factory_deps)
        }
        None => R3FactoryDeps::None,
    };

    let factory_meta = R3FactoryMetadata::Constructor(R3ConstructorFactoryMetadata {
        name: metadata.class_name.clone(),
        type_expr: type_expr.clone_in(allocator),
        type_decl: type_expr,
        type_argument_count: 0,
        deps: factory_deps,
        target: FactoryTarget::NgModule,
    });

    let result = compile_factory_function(allocator, core_namespace, &factory_meta, factory_name);
    result.expression
}

/// Generate ɵinj injector definition for an NgModule (full mode).
fn generate_ng_module_inj<'a>(
    allocator: &'a Allocator,
    core_namespace: &'a str,
    metadata: &NgModuleMetadata<'a>,
) -> OutputExpression<'a> {
    let inj_metadata = build_injector_metadata(allocator, metadata);
    let result = compile_injector(allocator, core_namespace, &inj_metadata);
    result.expression
}

/// Builds the `R3InjectorMetadata` from an NgModule's decorator metadata —
/// shared by the full-mode and partial-mode emit paths.
fn build_injector_metadata<'a>(
    allocator: &'a Allocator,
    metadata: &NgModuleMetadata<'a>,
) -> crate::injector::R3InjectorMetadata<'a> {
    let type_expr = OutputExpression::ReadVar(oxc_allocator::Box::new_in(
        ReadVarExpr { name: metadata.class_name.clone(), source_span: None },
        &allocator,
    ));

    let mut builder = R3InjectorMetadataBuilder::new(allocator)
        .name(metadata.class_name.clone())
        .r#type(type_expr);

    if let Some(providers) = &metadata.providers {
        builder = builder.providers(providers.clone_in(allocator));
    }

    // Like ngtsc's local compilation (ng_module/src/handler.ts `analyze`), the
    // injector imports are the raw `imports` followed by the raw `exports`: an
    // array literal adds its elements (keeping `StoreModule.forRoot(...)` calls
    // and spreads), any other expression is added as is. A full or partial
    // ngtsc build filters both lists by what each reference resolves to; the
    // transform rewrites these expressions first the same way, where it can
    // (`injector_imports.rs`). The runtime ignores entries that are neither
    // NgModules nor standalone components.
    for (raw, names) in [
        (&metadata.raw_imports_expr, &metadata.imports),
        (&metadata.raw_exports_expr, &metadata.exports),
    ] {
        match raw {
            Some(OutputExpression::LiteralArray(array)) => {
                for entry in &array.entries {
                    builder = builder.add_import(entry.clone_in(allocator));
                }
            }
            Some(expr) => builder = builder.add_import(expr.clone_in(allocator)),
            // The expression could not be converted: fall back to the names.
            None => {
                for name in names {
                    let import_expr = OutputExpression::ReadVar(oxc_allocator::Box::new_in(
                        ReadVarExpr { name: *name, source_span: None },
                        &allocator,
                    ));
                    builder = builder.add_import(import_expr);
                }
            }
        }
    }

    builder.build().expect("Failed to build injector metadata")
}

/// Emit the full NgModule definition as JavaScript code.
///
/// Generates code like:
/// ```javascript
/// MyModule.ɵmod = i0.ɵɵdefineNgModule({...});
/// MyModule.ɵfac = function MyModule_Factory(__ngFactoryType__) {...};
/// MyModule.ɵinj = i0.ɵɵdefineInjector({...});
/// ```
pub fn emit_full_ng_module_definition(
    class_name: &str,
    definition: &FullNgModuleDefinition<'_>,
) -> String {
    let emitter = JsEmitter::new();

    let mut output = format!(
        "{}.ɵmod = {};\n{}.ɵfac = {};\n{}.ɵinj = {};",
        class_name,
        emitter.emit_expression(&definition.mod_definition),
        class_name,
        emitter.emit_expression(&definition.fac_definition),
        class_name,
        emitter.emit_expression(&definition.inj_definition)
    );

    // Append any side-effect statements
    for stmt in &definition.statements {
        output.push('\n');
        output.push_str(&emitter.emit_statement(stmt));
    }

    output
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ng_module::metadata::{R3NgModuleMetadataBuilder, R3Reference, R3SelectorScopeMode};
    use crate::output::ast::ReadVarExpr;
    use oxc_allocator::Box;
    use oxc_str::Ident;

    #[test]
    fn test_generate_simple_ng_module_definition() {
        let allocator = Allocator::default();
        let type_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("AppModule"), source_span: None },
            &&allocator,
        ));

        let metadata = R3NgModuleMetadataBuilder::new(&allocator)
            .r#type(R3Reference::value_only(type_expr))
            .build()
            .expect("Failed to build metadata");

        let definition = generate_ng_module_definition(&allocator, "i0", &metadata);

        let emitter = JsEmitter::new();
        let js = emitter.emit_expression(&definition.mod_definition);

        // Should have defineNgModule call
        assert!(js.contains("ɵɵdefineNgModule"), "Should contain ɵɵdefineNgModule");
        // Should have type
        assert!(js.contains("type"), "Should contain type property");
        assert!(js.contains("AppModule"), "Should reference AppModule type");
        // Should have no side-effect statements for basic module
        assert!(definition.statements.is_empty(), "Should have no side-effect statements");
    }

    #[test]
    fn test_generate_ng_module_with_declarations() {
        let allocator = Allocator::default();
        let type_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("MyModule"), source_span: None },
            &&allocator,
        ));
        let component_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("MyComponent"), source_span: None },
            &&allocator,
        ));

        let metadata = R3NgModuleMetadataBuilder::new(&allocator)
            .r#type(R3Reference::value_only(type_expr))
            .add_declaration(R3Reference::value_only(component_expr))
            .selector_scope_mode(R3SelectorScopeMode::Inline)
            .build()
            .expect("Failed to build metadata");

        let definition = generate_ng_module_definition(&allocator, "i0", &metadata);

        let emitter = JsEmitter::new();
        let js = emitter.emit_expression(&definition.mod_definition);

        // Should have declarations array
        assert!(js.contains("declarations"), "Should contain declarations");
        assert!(js.contains("MyComponent"), "Should reference MyComponent");
    }

    #[test]
    fn test_generate_ng_module_with_imports_exports() {
        let allocator = Allocator::default();
        let type_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("SharedModule"), source_span: None },
            &&allocator,
        ));
        let import_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("CommonModule"), source_span: None },
            &&allocator,
        ));
        let export_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("SharedComponent"), source_span: None },
            &&allocator,
        ));

        let metadata = R3NgModuleMetadataBuilder::new(&allocator)
            .r#type(R3Reference::value_only(type_expr))
            .add_import(R3Reference::value_only(import_expr))
            .add_export(R3Reference::value_only(export_expr))
            .selector_scope_mode(R3SelectorScopeMode::Inline)
            .build()
            .expect("Failed to build metadata");

        let definition = generate_ng_module_definition(&allocator, "i0", &metadata);

        let emitter = JsEmitter::new();
        let js = emitter.emit_expression(&definition.mod_definition);

        // Should have imports and exports
        assert!(js.contains("imports"), "Should contain imports");
        assert!(js.contains("CommonModule"), "Should reference CommonModule");
        assert!(js.contains("exports"), "Should contain exports");
        assert!(js.contains("SharedComponent"), "Should reference SharedComponent");
    }

    #[test]
    fn test_generate_ng_module_with_bootstrap() {
        let allocator = Allocator::default();
        let type_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("RootModule"), source_span: None },
            &&allocator,
        ));
        let bootstrap_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("AppComponent"), source_span: None },
            &&allocator,
        ));

        let metadata = R3NgModuleMetadataBuilder::new(&allocator)
            .r#type(R3Reference::value_only(type_expr))
            .add_bootstrap(R3Reference::value_only(bootstrap_expr))
            .build()
            .expect("Failed to build metadata");

        let definition = generate_ng_module_definition(&allocator, "i0", &metadata);

        let emitter = JsEmitter::new();
        let js = emitter.emit_expression(&definition.mod_definition);

        // Should have bootstrap array
        assert!(js.contains("bootstrap"), "Should contain bootstrap");
        assert!(js.contains("AppComponent"), "Should reference AppComponent");
    }

    #[test]
    fn test_generate_ng_module_with_side_effect_scope() {
        let allocator = Allocator::default();
        let type_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("JitModule"), source_span: None },
            &&allocator,
        ));
        let decl_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("JitComponent"), source_span: None },
            &&allocator,
        ));

        let metadata = R3NgModuleMetadataBuilder::new(&allocator)
            .r#type(R3Reference::value_only(type_expr))
            .add_declaration(R3Reference::value_only(decl_expr))
            .selector_scope_mode(R3SelectorScopeMode::SideEffect)
            .build()
            .expect("Failed to build metadata");

        let definition = generate_ng_module_definition(&allocator, "i0", &metadata);

        // Should have side-effect statements
        assert!(!definition.statements.is_empty(), "Should have side-effect statements");
        assert_eq!(definition.statements.len(), 1, "Should have exactly one side-effect statement");
    }

    #[test]
    fn test_emit_ng_module_definition() {
        let allocator = Allocator::default();
        let type_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("TestModule"), source_span: None },
            &&allocator,
        ));

        let metadata = R3NgModuleMetadataBuilder::new(&allocator)
            .r#type(R3Reference::value_only(type_expr))
            .build()
            .expect("Failed to build metadata");

        let definition = generate_ng_module_definition(&allocator, "i0", &metadata);
        let js = emit_ng_module_definition("TestModule", &definition);

        // Should have proper assignment format
        assert!(
            js.contains("TestModule.ɵmod ="),
            "Should have correct assignment format, got: {}",
            js
        );
        assert!(js.contains("ɵɵdefineNgModule"), "Should contain defineNgModule");
    }

    #[test]
    fn test_generate_from_decorator_metadata() {
        use crate::ng_module::decorator::extract_ng_module_metadata;
        use oxc_ast::ast::{Declaration, Statement};
        use oxc_parser::Parser;
        use oxc_span::SourceType;

        let allocator = Allocator::default();
        let code = r#"
            @NgModule({
                declarations: [AppComponent],
                imports: [CommonModule],
                bootstrap: [AppComponent]
            })
            export class AppModule {}
        "#;

        let source_type = SourceType::tsx();
        let parser_ret = Parser::new(&allocator, code, source_type).parse();

        // Find the class
        let class = parser_ret.program.body.iter().find_map(|stmt| match stmt {
            Statement::ExportDeclaration(export) => match &export.declaration {
                Declaration::ClassDeclaration(class) => Some(class.as_ref()),
                _ => None,
            },
            _ => None,
        });

        let class = class.expect("Should find class declaration");
        let metadata = extract_ng_module_metadata(&allocator, class, Some(code));
        let metadata = metadata.expect("Should extract NgModule metadata");

        let definition = generate_ng_module_definition_from_decorator(&allocator, "i0", &metadata);
        let definition = definition.expect("Should generate definition");

        let js = emit_ng_module_definition("AppModule", &definition);

        assert!(js.contains("AppModule.ɵmod"), "Should have ɵmod assignment");
        assert!(js.contains("declarations"), "Should have declarations");
        assert!(js.contains("imports"), "Should have imports");
        assert!(js.contains("bootstrap"), "Should have bootstrap");
    }

    #[test]
    fn test_ng_module_with_constructor_deps() {
        use crate::ng_module::decorator::extract_ng_module_metadata;
        use oxc_ast::ast::Statement;
        use oxc_parser::Parser;
        use oxc_span::SourceType;

        let allocator = Allocator::default();
        // Test the CoreModule pattern: optional param with @Optional @SkipSelf decorators
        let code = r#"
            @NgModule({})
            class CoreModule {
                constructor(@Optional() @SkipSelf() parentModule?: CoreModule) {}
            }
        "#;

        let source_type = SourceType::tsx();
        let parser_ret = Parser::new(&allocator, code, source_type).parse();

        // Find the class
        let class = parser_ret.program.body.iter().find_map(|stmt| match stmt {
            Statement::ClassDeclaration(class) => Some(class.as_ref()),
            _ => None,
        });

        let class = class.expect("Should find class declaration");
        let metadata = extract_ng_module_metadata(&allocator, class, Some(code));
        let metadata = metadata.expect("Should extract NgModule metadata");

        // Verify deps are extracted
        assert!(metadata.deps.is_some(), "Should have constructor deps");
        let deps = metadata.deps.as_ref().unwrap();
        assert_eq!(deps.len(), 1, "Should have 1 dependency");
        assert!(deps[0].token.is_some(), "Dependency token should be Some (not None)");
        assert!(deps[0].optional, "Should be optional");
        assert!(deps[0].skip_self, "Should have skip_self");

        // Generate the full definition and check the output
        let definition = generate_full_ng_module_definition(
            &allocator,
            "i0",
            &metadata,
            CompilationMode::Full,
            None,
        );
        let definition = definition.expect("Should generate definition");

        let js = emit_full_ng_module_definition("CoreModule", &definition);
        println!("Generated JS:\n{}", js);

        // The factory should call ɵɵinject, NOT ɵɵinvalidFactoryDep
        assert!(
            !js.contains("invalidFactoryDep"),
            "Factory should NOT contain invalidFactoryDep - token extraction failed"
        );
        assert!(
            js.contains("ɵɵinject(CoreModule") || js.contains("inject(CoreModule"),
            "Factory should contain inject call with CoreModule token"
        );
        // Check flags are correct: Optional(8) | SkipSelf(4) = 12
        assert!(
            js.split_whitespace().collect::<String>().contains(",12)"),
            "Factory should pass flags = 12 (Optional | SkipSelf)"
        );
    }

    /// Extract `NgModuleMetadata` from `code`'s single class declaration.
    fn module_metadata_from_code<'a>(
        allocator: &'a Allocator,
        code: &'a str,
    ) -> crate::ng_module::decorator::NgModuleMetadata<'a> {
        use crate::ng_module::decorator::extract_ng_module_metadata;
        use oxc_ast::ast::{Declaration, Statement};
        use oxc_parser::Parser;
        use oxc_span::SourceType;

        let parser_ret = Parser::new(allocator, code, SourceType::tsx()).parse();
        let program = allocator.alloc(parser_ret.program);
        let class = program
            .body
            .iter()
            .find_map(|stmt| match stmt {
                Statement::ClassDeclaration(class) => Some(class.as_ref()),
                Statement::ExportDeclaration(export) => match &export.declaration {
                    Declaration::ClassDeclaration(class) => Some(class.as_ref()),
                    _ => None,
                },
                _ => None,
            })
            .expect("Should find class declaration");
        extract_ng_module_metadata(allocator, class, Some(code))
            .expect("Should extract NgModule metadata")
    }

    #[test]
    fn test_ng_module_inject_decorator_token() {
        // Issue #519: @Inject(TOKEN) on an @NgModule ctor param must emit
        // ɵɵinject(TOKEN), not ɵɵinvalidFactoryDep.
        let allocator = Allocator::default();
        let code = r#"
            @NgModule({})
            class M {
                constructor(@Inject(TOKEN) x: unknown) {}
            }
        "#;

        let metadata = module_metadata_from_code(&allocator, code);
        let deps = metadata.deps.as_ref().expect("Should have constructor deps");
        assert_eq!(deps.len(), 1);
        assert!(deps[0].token.is_some(), "@Inject(TOKEN) should give the dep a token");

        let definition = generate_full_ng_module_definition(
            &allocator,
            "i0",
            &metadata,
            CompilationMode::Full,
            None,
        )
        .expect("Should generate definition");
        let js = emit_full_ng_module_definition("M", &definition);
        assert!(
            !js.contains("invalidFactoryDep"),
            "Factory should NOT contain invalidFactoryDep, got: {js}"
        );
        assert!(
            js.contains("ɵɵinject(TOKEN"),
            "Factory should inject the @Inject token (ɵɵinject for NgModule), got: {js}"
        );
        assert!(
            !js.contains("ɵɵdirectiveInject"),
            "NgModule deps use ɵɵinject, not ɵɵdirectiveInject, got: {js}"
        );
    }

    #[test]
    fn test_ng_module_inject_decorator_overrides_type() {
        // @Inject(Other) overrides the token a `Real` type annotation would give.
        let allocator = Allocator::default();
        let code = r#"
            @NgModule({})
            class M {
                constructor(@Inject(Other) x: Real) {}
            }
        "#;

        let metadata = module_metadata_from_code(&allocator, code);
        let definition = generate_full_ng_module_definition(
            &allocator,
            "i0",
            &metadata,
            CompilationMode::Full,
            None,
        )
        .expect("Should generate definition");
        let js = emit_full_ng_module_definition("M", &definition);
        assert!(js.contains("ɵɵinject(Other"), "Should inject Other, got: {js}");
        assert!(!js.contains("ɵɵinject(Real"), "Should not inject Real, got: {js}");
    }

    #[test]
    fn test_ng_module_partial_factory_carries_deps() {
        // Partial mode must carry ctor deps into the ɵɵngDeclareFactory call —
        // the linker builds the factory from them.
        let allocator = Allocator::default();
        let code = r#"
            @NgModule({})
            class M {
                constructor(@Inject(TOKEN) x: unknown) {}
            }
        "#;

        let metadata = module_metadata_from_code(&allocator, code);
        let definition = generate_full_ng_module_definition(
            &allocator,
            "i0",
            &metadata,
            CompilationMode::Partial,
            None,
        )
        .expect("Should generate definition");
        let js = emit_full_ng_module_definition("M", &definition);
        assert!(
            js.contains("token:TOKEN") || js.contains("token: TOKEN"),
            "Partial ɵfac should carry the @Inject token, got: {js}"
        );
        assert!(
            !js.contains("deps:[]") && !js.contains("deps: []"),
            "Partial ɵfac should not drop ctor deps, got: {js}"
        );
    }

    /// Compile `code`'s NgModule in full mode and emit all of its output.
    fn full_module_js(code: &str) -> String {
        let allocator = Allocator::default();
        let code = allocator.alloc_str(code);
        let metadata = module_metadata_from_code(&allocator, code);
        let class_name = metadata.class_name.to_string();
        let definition = generate_full_ng_module_definition(
            &allocator,
            "i0",
            &metadata,
            CompilationMode::Full,
            None,
        )
        .expect("Should generate definition");
        emit_full_ng_module_definition(&class_name, &definition)
    }

    #[test]
    fn test_ng_module_scope_is_a_side_effect() {
        // Like ngtsc in full compilation: ɵmod keeps only `type` and
        // `bootstrap`, the scope goes to a ɵɵsetNgModuleScope call, and a
        // class without a constructor or a superclass gets a plain factory.
        // Unlike ngtsc the call has no `ngJitMode` guard: Oxc resolves
        // component dependencies at runtime from this scope, so it must run
        // in production builds too. ɵinj lists the imports and then the
        // exports, like ngtsc's local compilation.
        let js = full_module_js(
            r"
            @NgModule({
              declarations: [A],
              imports: [CommonModule],
              exports: [A],
              bootstrap: [A],
            })
            export class M {}
        ",
        );
        assert_eq!(
            js,
            "M.ɵmod = /*@__PURE__*/ i0.ɵɵdefineNgModule({type:M,bootstrap:[A]});\n\
             M.ɵfac = function M_Factory(__ngFactoryType__) {\n  return new (__ngFactoryType__ || M)();\n};\n\
             M.ɵinj = /*@__PURE__*/ i0.ɵɵdefineInjector({imports:[CommonModule,A]});\n\
             (function() {\n  \
             i0.ɵɵsetNgModuleScope(M,{declarations:[A],imports:[CommonModule],exports:[A]});\n})();"
        );
    }

    #[test]
    fn test_ng_module_injector_imports_include_exports() {
        // ngtsc's local compilation adds the raw `imports` and `exports` to
        // ɵinj: an array literal entry by entry, any other expression as is.
        // An exported NgModule's providers are registered this way.
        let inj_line = |code: &str| {
            full_module_js(code).lines().find(|l| l.starts_with("M.ɵinj")).unwrap().to_string()
        };
        assert_eq!(
            inj_line(
                "@NgModule({ imports: [SHARED, ...MORE, R.forRoot()], exports: [SharedModule] })
                 export class M {}"
            ),
            "M.ɵinj = /*@__PURE__*/ i0.ɵɵdefineInjector({imports:[SHARED,...MORE,R.forRoot(),SharedModule]});"
        );
        assert_eq!(
            inj_line("@NgModule({ imports: SHARED, exports: EXPORTED }) export class M {}"),
            "M.ɵinj = /*@__PURE__*/ i0.ɵɵdefineInjector({imports:[SHARED,EXPORTED]});"
        );
        assert_eq!(
            inj_line("@NgModule({ exports: [SharedModule] }) export class M {}"),
            "M.ɵinj = /*@__PURE__*/ i0.ɵɵdefineInjector({imports:[SharedModule]});"
        );
        assert_eq!(
            inj_line("@NgModule({ imports: [], exports: [] }) export class M {}"),
            "M.ɵinj = /*@__PURE__*/ i0.ɵɵdefineInjector({});"
        );
    }

    /// The `ɵmod` line and the `ɵɵsetNgModuleScope` IIFE (if any) of `js`.
    fn mod_and_scope(js: &str) -> (&str, Option<&str>) {
        let mod_line = js.lines().next().unwrap_or_default();
        (mod_line, js.find("(function() {").map(|start| &js[start..]))
    }

    #[test]
    fn test_ng_module_scope_keeps_unresolved_lists_as_written() {
        // Const arrays, spreads and `forRoot()` calls cannot be resolved to
        // classes in a single file; they reach ɵɵsetNgModuleScope as written
        // (the runtime flattens them and unwraps ModuleWithProviders).
        let js = full_module_js(
            r"
            @NgModule({
              declarations: [...DECLS, P],
              imports: [SHARED, RouterModule.forChild([])],
              exports: DECLS,
            })
            export class M {}
        ",
        );
        assert_eq!(
            mod_and_scope(&js),
            (
                "M.ɵmod = /*@__PURE__*/ i0.ɵɵdefineNgModule({type:M});",
                Some(
                    "(function() {\n  i0.ɵɵsetNgModuleScope(M,{declarations:[...DECLS,P],\
                     imports:[SHARED,RouterModule.forChild([])],\n      exports:DECLS});\n})();"
                )
            )
        );
    }

    #[test]
    fn test_ng_module_scope_skips_empty_lists() {
        // ngtsc drops empty lists from the scope, and the whole call when
        // nothing is left.
        let js = full_module_js(
            r"
            @NgModule({ imports: [CommonModule], declarations: [], exports: [] })
            export class M {}
        ",
        );
        assert_eq!(
            mod_and_scope(&js).1,
            Some("(function() {\n  i0.ɵɵsetNgModuleScope(M,{imports:[CommonModule]});\n})();")
        );

        let js = full_module_js(
            r"
            @NgModule({ declarations: [] })
            export class M {}
        ",
        );
        assert_eq!(
            mod_and_scope(&js),
            ("M.ɵmod = /*@__PURE__*/ i0.ɵɵdefineNgModule({type:M});", None)
        );
    }

    #[test]
    fn test_ng_module_scope_forward_refs_use_arrow_function() {
        // ngtsc's refsToArray wraps forward-declared lists in an arrow function.
        let js = full_module_js(
            r"
            @NgModule({ declarations: [forwardRef(() => Late)] })
            export class M {}
        ",
        );
        assert_eq!(
            mod_and_scope(&js).1,
            Some("(function() {\n  i0.ɵɵsetNgModuleScope(M,{declarations:() =>[Late]});\n})();")
        );
    }

    #[test]
    fn test_ng_module_without_constructor_with_superclass_uses_inherited_factory() {
        let js = full_module_js(
            r"
            @NgModule({})
            export class M extends Base {}
        ",
        );
        assert!(js.contains("ɵɵgetInheritedFactory(M)"), "Should inherit the factory, got: {js}");
    }

    #[test]
    fn test_ng_module_definition_is_pure() {
        // Test that the generated expression has pure=true set on the function call.
        // This enables tree-shaking via the @__PURE__ annotation.
        let allocator = Allocator::default();
        let type_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("TreeShakableModule"), source_span: None },
            &&allocator,
        ));

        let metadata = R3NgModuleMetadataBuilder::new(&allocator)
            .r#type(R3Reference::value_only(type_expr))
            .build()
            .expect("Failed to build metadata");

        let definition = generate_ng_module_definition(&allocator, "i0", &metadata);

        // The mod_definition should be an InvokeFunction with pure=true
        match &definition.mod_definition {
            OutputExpression::InvokeFunction(invoke) => {
                assert!(invoke.pure, "NgModule definition should be marked as pure");
            }
            _ => panic!("Expected InvokeFunction expression"),
        }
    }
}
