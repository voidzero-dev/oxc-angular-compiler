//! Angular `@NgModule` decorator parser.
//!
//! This module extracts metadata from `@NgModule({...})` decorators
//! on TypeScript class declarations.

use oxc_allocator::{Allocator, Box, Vec};
use oxc_ast::ast::{ArrayExpressionElement, Class, Decorator, Expression};
use oxc_span::Span;
use oxc_str::Ident;

use crate::directive::{StringConsts, config_property, try_unwrap_forward_ref};
use crate::factory::{R3DependencyMetadata, extract_constructor_deps};
use crate::output::ast::{OutputExpression, ReadVarExpr};
use crate::output::oxc_converter::convert_oxc_expression;

/// Extracted NgModule metadata from a `@NgModule` decorator.
///
/// This struct holds the raw metadata extracted from the decorator
/// for use by build tools and analysis.
#[derive(Debug)]
pub struct NgModuleMetadata<'a> {
    /// The name of the NgModule class.
    pub class_name: Ident<'a>,

    /// Span of the class declaration.
    pub class_span: Span,

    /// Declared components, directives, and pipes as class names.
    pub declarations: Vec<'a, Ident<'a>>,

    /// Imported modules as class names (for ɵmod scope resolution).
    pub imports: Vec<'a, Ident<'a>>,

    /// Raw imports array expression (for ɵinj provider resolution).
    /// This preserves call expressions like `StoreModule.forRoot(...)` and spread elements
    /// that are needed by the injector to resolve `ModuleWithProviders`.
    pub raw_imports_expr: Option<OutputExpression<'a>>,

    /// Exported declarations and modules as class names.
    pub exports: Vec<'a, Ident<'a>>,

    /// Raw exports expression. Like ngtsc's local compilation, its elements
    /// also go into the ɵinj imports, so the providers of exported NgModules
    /// are registered.
    pub raw_exports_expr: Option<OutputExpression<'a>>,

    /// The `declarations`, `imports` and `exports` expressions as written,
    /// kept only for a list that is not a plain array of class references
    /// (a const array, a spread, a `forRoot()` call...), whose names above
    /// are incomplete. `ɵɵsetNgModuleScope` emits these instead, unless the
    /// transform read every entry (it clears them then).
    pub declarations_scope_expr: Option<OutputExpression<'a>>,
    /// See [`Self::declarations_scope_expr`].
    pub imports_scope_expr: Option<OutputExpression<'a>>,
    /// See [`Self::declarations_scope_expr`].
    pub exports_scope_expr: Option<OutputExpression<'a>>,
    /// See [`Self::declarations_scope_expr`]. `ɵmod` lists its entries
    /// instead, each `forwardRef` as its target.
    pub bootstrap_scope_expr: Option<OutputExpression<'a>>,

    /// The lists read like ngtsc (flattened, each `ModuleWithProviders` as
    /// its NgModule), set by the transform (see `module_with_providers`):
    /// in partial mode when it could read an entry, in full mode when it
    /// read them all. The partial `ɵɵngDeclareNgModule` and the full-mode
    /// `ɵɵsetNgModuleScope` list them. `None` lists
    /// [`Self::declarations`].
    pub partial_declarations: Option<Vec<'a, OutputExpression<'a>>>,
    /// See [`Self::partial_declarations`]; `None` lists [`Self::imports`].
    pub partial_imports: Option<Vec<'a, OutputExpression<'a>>>,
    /// See [`Self::partial_declarations`]; `None` lists [`Self::exports`].
    pub partial_exports: Option<Vec<'a, OutputExpression<'a>>>,
    /// See [`Self::partial_declarations`]; `None` lists [`Self::bootstrap`].
    /// `ɵmod` lists it in both modes.
    pub partial_bootstrap: Option<Vec<'a, OutputExpression<'a>>>,

    /// Providers expression as OutputExpression.
    pub providers: Option<OutputExpression<'a>>,

    /// Bootstrap components as class names.
    pub bootstrap: Vec<'a, Ident<'a>>,

    /// Schema identifiers (e.g., "CUSTOM_ELEMENTS_SCHEMA").
    pub schemas: Vec<'a, Ident<'a>>,

    /// The `id` expression for registration, as written. `None` for
    /// `module.id`, which ngtsc ignores (NG6100).
    pub id: Option<OutputExpression<'a>>,

    /// Whether the lists are wrapped in `() => [...]`. The parser sets it
    /// for a `forwardRef`; the transform replaces it with ngtsc's rule (see
    /// `module_with_providers`).
    pub contains_forward_decls: bool,

    /// See [`R3NgModuleMetadata::reads_scope_later`](super::metadata::R3NgModuleMetadata::reads_scope_later).
    pub reads_scope_later: bool,

    /// Constructor dependencies for factory generation.
    /// `None` means no constructor (use inherited factory).
    /// `Some(vec)` means constructor exists with these dependencies.
    pub deps: Option<Vec<'a, R3DependencyMetadata<'a>>>,
}

impl<'a> NgModuleMetadata<'a> {
    /// Create a new NgModuleMetadata with defaults.
    pub fn new(allocator: &'a Allocator, class_name: Ident<'a>, class_span: Span) -> Self {
        Self {
            class_name,
            class_span,
            declarations: Vec::new_in(&allocator),
            imports: Vec::new_in(&allocator),
            raw_imports_expr: None,
            exports: Vec::new_in(&allocator),
            raw_exports_expr: None,
            declarations_scope_expr: None,
            imports_scope_expr: None,
            exports_scope_expr: None,
            bootstrap_scope_expr: None,
            partial_declarations: None,
            partial_imports: None,
            partial_exports: None,
            partial_bootstrap: None,
            providers: None,
            bootstrap: Vec::new_in(&allocator),
            schemas: Vec::new_in(&allocator),
            id: None,
            contains_forward_decls: false,
            reads_scope_later: false,
            deps: None,
        }
    }

    /// Convert to R3NgModuleMetadata for compilation.
    pub fn to_r3_metadata(
        &self,
        allocator: &'a Allocator,
    ) -> Option<super::metadata::R3NgModuleMetadata<'a>> {
        use super::metadata::{R3NgModuleMetadataBuilder, R3Reference, R3SelectorScopeMode};

        let type_expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: self.class_name.clone(), source_span: None },
            &allocator,
        ));

        // Like ngtsc in full compilation, the scope is patched on with a
        // tree-shakeable `ɵɵsetNgModuleScope` call instead of being inlined.
        // See: packages/compiler-cli/src/ngtsc/annotations/ng_module/src/handler.ts
        let mut builder = R3NgModuleMetadataBuilder::new(allocator)
            .r#type(R3Reference::value_only(type_expr))
            .selector_scope_mode(R3SelectorScopeMode::SideEffect)
            .contains_forward_decls(self.contains_forward_decls)
            .reads_scope_later(self.reads_scope_later);

        if let Some(expr) = &self.declarations_scope_expr {
            builder = builder.declarations_expression(expr.clone_in(allocator));
        }
        if let Some(expr) = &self.imports_scope_expr {
            builder = builder.imports_expression(expr.clone_in(allocator));
        }
        if let Some(expr) = &self.exports_scope_expr {
            builder = builder.exports_expression(expr.clone_in(allocator));
        }

        // Add declarations
        for decl in &self.declarations {
            let decl_expr = OutputExpression::ReadVar(Box::new_in(
                ReadVarExpr { name: decl.clone(), source_span: None },
                &allocator,
            ));
            builder = builder.add_declaration(R3Reference::value_only(decl_expr));
        }

        // Add imports
        for import in &self.imports {
            let import_expr = OutputExpression::ReadVar(Box::new_in(
                ReadVarExpr { name: import.clone(), source_span: None },
                &allocator,
            ));
            builder = builder.add_import(R3Reference::value_only(import_expr));
        }

        // Add exports
        for export in &self.exports {
            let export_expr = OutputExpression::ReadVar(Box::new_in(
                ReadVarExpr { name: export.clone(), source_span: None },
                &allocator,
            ));
            builder = builder.add_export(R3Reference::value_only(export_expr));
        }

        // Add bootstrap components
        if let Some(list) = &self.partial_bootstrap {
            for component in list {
                builder =
                    builder.add_bootstrap(R3Reference::value_only(component.clone_in(allocator)));
            }
        } else if let Some(written) = &self.bootstrap_scope_expr {
            for entry in written_entries(allocator, written) {
                builder = builder.add_bootstrap(R3Reference::value_only(entry));
            }
        } else {
            for bootstrap in &self.bootstrap {
                let bootstrap_expr = OutputExpression::ReadVar(Box::new_in(
                    ReadVarExpr { name: bootstrap.clone(), source_span: None },
                    &allocator,
                ));
                builder = builder.add_bootstrap(R3Reference::value_only(bootstrap_expr));
            }
        }

        // Schemas are left out: ngtsc always passes `schemas: []` here (the
        // "TODO: to be implemented as a part of FW-1004" in the NgModule
        // handler), so `ɵmod` never lists them. They stay in the class metadata.
        // See: packages/compiler-cli/src/ngtsc/annotations/ng_module/src/handler.ts

        // Set module ID if present
        if let Some(id) = &self.id {
            builder = builder.id(id.clone_in(allocator));
        }

        builder.build()
    }
}

/// Extract NgModule metadata from a class with decorators.
///
/// Searches for a `@NgModule({...})` decorator and parses its properties.
/// Returns `None` if no `@NgModule` decorator is found.
///
/// # Example
///
/// ```typescript
/// @NgModule({
///   declarations: [AppComponent, MyDirective],
///   imports: [CommonModule, RouterModule],
///   exports: [AppComponent],
///   providers: [MyService],
///   bootstrap: [AppComponent],
///   schemas: [CUSTOM_ELEMENTS_SCHEMA],
///   id: 'my-module-id',
/// })
/// export class AppModule {}
/// ```
///
/// Without the file's imports, any decorator named `NgModule` counts, and so
/// does any constructor parameter decorator named `Optional`, `Self`, ...;
/// [`extract_ng_module_metadata_in`] only counts Angular's, like the compiler.
pub fn extract_ng_module_metadata<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    source_text: Option<&'a str>,
) -> Option<NgModuleMetadata<'a>> {
    extract_ng_module_metadata_in(allocator, class, source_text, None)
}

/// [`extract_ng_module_metadata`] for a class in the file `consts` was
/// collected from: only Angular's `@NgModule` (imported from `@angular/core`,
/// see [`crate::directive::find_angular_class_decorator`]) counts.
pub(crate) fn extract_ng_module_metadata_in<'a>(
    allocator: &'a Allocator,
    class: &'a Class<'a>,
    source_text: Option<&'a str>,
    consts: Option<&StringConsts<'_>>,
) -> Option<NgModuleMetadata<'a>> {
    // Get the class name
    let class_name: Ident<'a> = class.id.as_ref()?.name.clone().into();
    let class_span = class.span;

    // Find the @NgModule decorator
    let ng_module_decorator = find_ng_module_decorator(&class.decorators, consts)?;

    // `@NgModule()` is `@NgModule({})`.
    let config = crate::directive::decorator_args(ng_module_decorator).ok()?;

    // Create metadata with defaults
    let mut metadata = NgModuleMetadata::new(allocator, class_name, class_span);

    let field = |name: &str| config_property(config?, name);
    // The classes a list names, and the whole of it as written when they are
    // not all of it.
    let mut list = |name: &str| {
        let value = crate::directive::unwrap_expression(field(name)?);
        let (names, has_forward_refs, is_static) =
            extract_reference_array(allocator, value, consts);
        metadata.contains_forward_decls |= has_forward_refs;
        Some((names, value, is_static))
    };
    let declarations = list("declarations");
    let imports = list("imports");
    let exports = list("exports");
    let bootstrap = list("bootstrap");

    if let Some((names, value, is_static)) = declarations {
        metadata.declarations = names;
        if !is_static {
            metadata.declarations_scope_expr =
                convert_oxc_expression(allocator, value, source_text);
        }
    }
    if let Some((names, value, is_static)) = imports {
        metadata.imports = names;
        // Also store the raw imports expression for ɵinj generation.
        // This preserves call expressions like StoreModule.forRoot(...)
        // and spread elements that are dropped by extract_reference_array.
        metadata.raw_imports_expr = convert_oxc_expression(allocator, value, source_text);
        if !is_static {
            metadata.imports_scope_expr =
                metadata.raw_imports_expr.as_ref().map(|e| e.clone_in(allocator));
        }
    }
    if let Some((names, value, is_static)) = exports {
        metadata.exports = names;
        metadata.raw_exports_expr = convert_oxc_expression(allocator, value, source_text);
        if !is_static {
            metadata.exports_scope_expr =
                metadata.raw_exports_expr.as_ref().map(|e| e.clone_in(allocator));
        }
    }
    if let Some((names, value, is_static)) = bootstrap {
        metadata.bootstrap = names;
        if !is_static {
            metadata.bootstrap_scope_expr =
                bootstrap_as_written(allocator, value, source_text, consts);
        }
    }
    // An array literal with no elements is left out. ngtsc looks at the
    // expression itself, so `([])` is kept.
    metadata.providers = field("providers")
        .filter(|value| {
            !matches!(value, Expression::ArrayExpression(array) if array.elements.is_empty())
        })
        .and_then(|value| convert_oxc_expression(allocator, value, source_text));
    if let Some(value) = field("schemas") {
        metadata.schemas = extract_identifier_array(allocator, value);
    }
    metadata.id = field("id")
        .filter(|value| !is_module_id(value))
        .and_then(|value| convert_oxc_expression(allocator, value, source_text));

    // Extract constructor dependencies
    metadata.deps = extract_constructor_deps(allocator, class, source_text, consts);

    Some(metadata)
}

/// Find the @NgModule decorator in a list of decorators. With the file's
/// `consts`, only Angular's (imported from `@angular/core`); without them, any
/// named `NgModule`.
pub(crate) fn find_ng_module_decorator<'a>(
    decorators: &'a [Decorator<'a>],
    consts: Option<&StringConsts<'_>>,
) -> Option<&'a Decorator<'a>> {
    if let Some(consts) = consts {
        return crate::directive::find_angular_class_decorator(decorators, "NgModule", consts);
    }
    decorators.iter().find(|d| match &d.expression {
        Expression::CallExpression(call) => is_ng_module_call(&call.callee),
        Expression::Identifier(id) => id.name == "NgModule",
        _ => false,
    })
}

/// Find the span of the @NgModule decorator on a class.
///
/// Returns the span including any leading whitespace/newlines that should be removed
/// along with the decorator. Without the file's imports, this matches any
/// decorator named `NgModule`; the compiler only takes one imported from
/// `@angular/core`.
pub fn find_ng_module_decorator_span(class: &Class<'_>) -> Option<Span> {
    find_ng_module_decorator(&class.decorators, None).map(|d| d.span)
}

/// Check if a callee expression is a call to 'NgModule'.
fn is_ng_module_call(callee: &Expression<'_>) -> bool {
    match callee {
        Expression::Identifier(id) => id.name == "NgModule",
        // Handle namespaced imports like ng.NgModule or core.NgModule
        Expression::StaticMemberExpression(member) => {
            matches!(&member.property.name.as_str(), &"NgModule")
        }
        _ => false,
    }
}

/// Whether `expr` is `module.id`, which ngtsc ignores as an NgModule's `id`
/// (`isModuleIdExpression`): it is not a unique id outside CommonJS.
fn is_module_id(expr: &Expression<'_>) -> bool {
    matches!(expr, Expression::StaticMemberExpression(member)
        if member.property.name == "id"
            && matches!(&member.object, Expression::Identifier(object) if object.name == "module"))
}

/// What the parser reads of a list's entry.
pub(super) struct ListEntry<'b> {
    /// The class listed for it: `X`, `forwardRef(() => X)` or `X.method()`.
    pub name: Option<&'b str>,
    /// Whether it is a `forwardRef`.
    pub is_forward_ref: bool,
    /// Whether `name` is all there is to it: the call of a method may give
    /// another module.
    pub is_class: bool,
}

/// Read an entry of a list (see [`ListEntry`]).
pub(super) fn list_entry<'b>(
    element: &'b ArrayExpressionElement<'_>,
    consts: Option<&StringConsts<'_>>,
) -> ListEntry<'b> {
    let other = ListEntry { name: None, is_forward_ref: false, is_class: false };
    if let Some(target) =
        element.as_expression().and_then(|entry| try_unwrap_forward_ref(entry, consts))
    {
        let name = match target {
            Expression::Identifier(id) => Some(id.name.as_str()),
            _ => None,
        };
        return ListEntry { name, is_forward_ref: true, is_class: name.is_some() };
    }
    match element {
        ArrayExpressionElement::Identifier(id) => {
            ListEntry { name: Some(id.name.as_str()), is_class: true, ..other }
        }
        ArrayExpressionElement::CallExpression(call) => {
            // `Module.forRoot(...)`, but not a function of a namespace.
            let Expression::StaticMemberExpression(member) = &call.callee else { return other };
            let Expression::Identifier(class) = &member.object else { return other };
            let is_namespace = consts.is_some_and(|consts| {
                consts.scope().import(&class.name).is_some_and(|import| import.imported.is_none())
            });
            ListEntry { name: (!is_namespace).then(|| class.name.as_str()), ..other }
        }
        _ => other,
    }
}

/// The classes a list names (for declarations, imports, exports, bootstrap).
///
/// Returns the names, whether any forward references were found, and whether
/// the names are the whole list: `false` when the value is not an array
/// literal, or has an element other than a class name or a
/// `forwardRef(() => Class)` (a spread, a `forRoot()` call...).
fn extract_reference_array<'a>(
    allocator: &'a Allocator,
    expr: &Expression<'a>,
    consts: Option<&StringConsts<'_>>,
) -> (Vec<'a, Ident<'a>>, bool, bool) {
    let mut result = Vec::new_in(&allocator);
    let mut has_forward_refs = false;
    let mut is_static = true;

    let Expression::ArrayExpression(arr) = expr else {
        return (result, has_forward_refs, false);
    };

    for element in &arr.elements {
        let entry = list_entry(element, consts);
        has_forward_refs |= entry.is_forward_ref;
        is_static &= entry.is_class;
        result.extend(entry.name.map(|name| Ident::from(allocator.alloc_str(name))));
    }

    (result, has_forward_refs, is_static)
}

/// The `bootstrap` list `expr` as written, with each `forwardRef` entry as
/// its target: the runtime only flattens the lists of the module's scope.
fn bootstrap_as_written<'a>(
    allocator: &'a Allocator,
    expr: &'a Expression<'a>,
    source_text: Option<&'a str>,
    consts: Option<&StringConsts<'_>>,
) -> Option<OutputExpression<'a>> {
    let mut written = convert_oxc_expression(allocator, expr, source_text)?;
    if let (OutputExpression::LiteralArray(list), Expression::ArrayExpression(array)) =
        (&mut written, expr)
    {
        for (entry, element) in list.entries.iter_mut().zip(&array.elements) {
            if let Some(target) =
                element.as_expression().and_then(|entry| try_unwrap_forward_ref(entry, consts))
                && let Some(target) = convert_oxc_expression(allocator, target, source_text)
            {
                *entry = target;
            }
        }
    }
    Some(written)
}

/// The entries of the list `written`: the elements of an array literal, or
/// `...written`.
fn written_entries<'a>(
    allocator: &'a Allocator,
    written: &OutputExpression<'a>,
) -> std::vec::Vec<OutputExpression<'a>> {
    match written {
        OutputExpression::LiteralArray(list) => {
            list.entries.iter().map(|entry| entry.clone_in(allocator)).collect()
        }
        written => vec![OutputExpression::SpreadElement(Box::new_in(
            crate::output::ast::SpreadElementExpr {
                expr: Box::new_in(written.clone_in(allocator), &allocator),
                source_span: None,
            },
            &allocator,
        ))],
    }
}

/// Extract an array of simple identifiers (for schemas).
fn extract_identifier_array<'a>(
    allocator: &'a Allocator,
    expr: &Expression<'a>,
) -> Vec<'a, Ident<'a>> {
    let mut result = Vec::new_in(&allocator);

    let Expression::ArrayExpression(arr) = expr else {
        return result;
    };

    for element in &arr.elements {
        if let ArrayExpressionElement::Identifier(id) = element {
            result.push(id.name.clone().into());
        }
    }

    result
}

#[cfg(test)]
mod tests {
    use super::*;
    use oxc_ast::ast::{Declaration, ExportDefaultDeclarationKind, Statement};
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    /// Helper function to parse TypeScript code and extract NgModule metadata
    /// from the first @NgModule decorated class found.
    fn with_extracted_metadata<F>(code: &str, callback: F)
    where
        F: FnOnce(Option<&NgModuleMetadata<'_>>),
    {
        let allocator = Allocator::default();
        let source_type = SourceType::tsx();
        let parser_ret = Parser::new(&allocator, code, source_type).parse();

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
                if let Some(metadata) = extract_ng_module_metadata(&allocator, class, Some(code)) {
                    found_metadata = Some(metadata);
                    break;
                }
            }
        }

        callback(found_metadata.as_ref());
    }

    /// Shorthand for tests that expect metadata to be found.
    fn assert_metadata<F>(code: &str, callback: F)
    where
        F: FnOnce(&NgModuleMetadata<'_>),
    {
        with_extracted_metadata(code, |meta| {
            let meta = meta.expect("Expected to find @NgModule metadata");
            callback(meta);
        });
    }

    /// Shorthand for tests that expect no metadata to be found.
    fn assert_no_metadata(code: &str) {
        with_extracted_metadata(code, |meta| {
            assert!(meta.is_none(), "Expected no @NgModule metadata to be found");
        });
    }

    /// The value of a string literal.
    fn string_value<'e>(expr: Option<&'e OutputExpression<'_>>) -> Option<&'e str> {
        match expr {
            Some(OutputExpression::Literal(literal)) => match &literal.value {
                crate::output::ast::LiteralValue::String(value) => Some(value.as_str()),
                _ => None,
            },
            _ => None,
        }
    }

    // =========================================================================
    // Basic extraction tests
    // =========================================================================

    #[test]
    fn test_extract_class_name() {
        let code = r#"
            @NgModule({})
            class AppModule {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.class_name.as_str(), "AppModule");
        });
    }

    #[test]
    fn test_extract_declarations() {
        let code = r#"
            @NgModule({
                declarations: [AppComponent, MyDirective, MyPipe]
            })
            class AppModule {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.declarations.len(), 3);
            assert_eq!(meta.declarations[0].as_str(), "AppComponent");
            assert_eq!(meta.declarations[1].as_str(), "MyDirective");
            assert_eq!(meta.declarations[2].as_str(), "MyPipe");
        });
    }

    #[test]
    fn test_extract_imports() {
        let code = r#"
            @NgModule({
                imports: [CommonModule, RouterModule, FormsModule]
            })
            class AppModule {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.imports.len(), 3);
            assert_eq!(meta.imports[0].as_str(), "CommonModule");
            assert_eq!(meta.imports[1].as_str(), "RouterModule");
            assert_eq!(meta.imports[2].as_str(), "FormsModule");
        });
    }

    #[test]
    fn test_extract_exports() {
        let code = r#"
            @NgModule({
                exports: [SharedComponent, SharedDirective]
            })
            class SharedModule {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.exports.len(), 2);
            assert_eq!(meta.exports[0].as_str(), "SharedComponent");
            assert_eq!(meta.exports[1].as_str(), "SharedDirective");
        });
    }

    #[test]
    fn test_extract_bootstrap() {
        let code = r#"
            @NgModule({
                bootstrap: [AppComponent]
            })
            class AppModule {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.bootstrap.len(), 1);
            assert_eq!(meta.bootstrap[0].as_str(), "AppComponent");
        });
    }

    #[test]
    fn test_extract_schemas() {
        let code = r#"
            @NgModule({
                schemas: [CUSTOM_ELEMENTS_SCHEMA, NO_ERRORS_SCHEMA]
            })
            class AppModule {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.schemas.len(), 2);
            assert_eq!(meta.schemas[0].as_str(), "CUSTOM_ELEMENTS_SCHEMA");
            assert_eq!(meta.schemas[1].as_str(), "NO_ERRORS_SCHEMA");
        });
    }

    #[test]
    fn test_extract_id() {
        let code = r#"
            @NgModule({
                id: 'my-unique-module-id'
            })
            class AppModule {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(string_value(meta.id.as_ref()), Some("my-unique-module-id"));
        });
    }

    #[test]
    fn test_extract_providers() {
        let code = r#"
            @NgModule({
                providers: [MyService, { provide: TOKEN, useClass: MyImpl }]
            })
            class AppModule {}
        "#;
        assert_metadata(code, |meta| {
            assert!(meta.providers.is_some());
        });
    }

    // =========================================================================
    // Forward reference tests
    // =========================================================================

    #[test]
    fn test_forward_ref_in_declarations() {
        let code = r#"
            @NgModule({
                declarations: [forwardRef(() => MyComponent)]
            })
            class AppModule {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.declarations.len(), 1);
            assert_eq!(meta.declarations[0].as_str(), "MyComponent");
            assert!(meta.contains_forward_decls);
        });
    }

    #[test]
    fn test_forward_ref_in_imports() {
        let code = r#"
            @NgModule({
                imports: [CommonModule, forwardRef(() => LazyModule)]
            })
            class AppModule {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.imports.len(), 2);
            assert_eq!(meta.imports[0].as_str(), "CommonModule");
            assert_eq!(meta.imports[1].as_str(), "LazyModule");
            assert!(meta.contains_forward_decls);
        });
    }

    #[test]
    fn test_no_forward_refs() {
        let code = r#"
            @NgModule({
                declarations: [AppComponent],
                imports: [CommonModule]
            })
            class AppModule {}
        "#;
        assert_metadata(code, |meta| {
            assert!(!meta.contains_forward_decls);
        });
    }

    // =========================================================================
    // Edge cases
    // =========================================================================

    #[test]
    fn test_no_ng_module_decorator_returns_none() {
        let code = r#"
            class PlainClass {}
        "#;
        assert_no_metadata(code);
    }

    #[test]
    fn test_ng_module_decorator_without_call_returns_none() {
        let code = r#"
            @NgModule
            class AppModule {}
        "#;
        assert_no_metadata(code);
    }

    #[test]
    fn test_empty_ng_module_decorator() {
        let code = r#"
            @NgModule({})
            class AppModule {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.class_name.as_str(), "AppModule");
            assert!(meta.declarations.is_empty());
            assert!(meta.imports.is_empty());
            assert!(meta.exports.is_empty());
            assert!(meta.bootstrap.is_empty());
            assert!(meta.schemas.is_empty());
            assert!(meta.id.is_none());
        });
    }

    #[test]
    fn test_exported_class() {
        let code = r#"
            @NgModule({ declarations: [AppComponent] })
            export class AppModule {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.declarations.len(), 1);
        });
    }

    #[test]
    fn test_namespaced_ng_module_decorator() {
        let code = r#"
            @ng.NgModule({ declarations: [AppComponent] })
            class AppModule {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.declarations.len(), 1);
        });
    }

    #[test]
    fn test_full_ng_module_decorator() {
        let code = r#"
            @NgModule({
                declarations: [AppComponent, HeaderComponent],
                imports: [BrowserModule, RouterModule],
                exports: [HeaderComponent],
                providers: [AppService],
                bootstrap: [AppComponent],
                schemas: [CUSTOM_ELEMENTS_SCHEMA],
                id: 'app-module'
            })
            class AppModule {}
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.class_name.as_str(), "AppModule");
            assert_eq!(meta.declarations.len(), 2);
            assert_eq!(meta.imports.len(), 2);
            assert_eq!(meta.exports.len(), 1);
            assert!(meta.providers.is_some());
            assert_eq!(meta.bootstrap.len(), 1);
            assert_eq!(meta.schemas.len(), 1);
            assert_eq!(string_value(meta.id.as_ref()), Some("app-module"));
        });
    }

    // =========================================================================
    // Constructor dependency tests
    // =========================================================================

    #[test]
    fn test_constructor_with_optional_typed_param() {
        let code = r#"
            @NgModule({})
            class CoreModule {
                constructor(@Optional() @SkipSelf() parentModule?: CoreModule) {}
            }
        "#;
        assert_metadata(code, |meta| {
            assert_eq!(meta.class_name.as_str(), "CoreModule");

            // Should have deps because constructor exists
            let deps = meta.deps.as_ref().expect("Should have constructor deps");
            assert_eq!(deps.len(), 1);

            // Check the dependency
            let dep = &deps[0];
            assert!(dep.optional, "Should be marked as optional");
            assert!(dep.skip_self, "Should be marked as skip_self");
            assert!(!dep.self_, "Should not be marked as self_");
            assert!(!dep.host, "Should not be marked as host");

            // Most importantly, token should be Some (the CoreModule type)
            assert!(dep.token.is_some(), "Token should be extracted from type annotation");
        });
    }

    #[test]
    fn test_constructor_with_simple_typed_param() {
        let code = r#"
            @NgModule({})
            class AppModule {
                constructor(private service: SomeService) {}
            }
        "#;
        assert_metadata(code, |meta| {
            let deps = meta.deps.as_ref().expect("Should have constructor deps");
            assert_eq!(deps.len(), 1);

            let dep = &deps[0];
            assert!(dep.token.is_some(), "Token should be extracted from type annotation");
        });
    }

    #[test]
    fn test_ng_module_optional_with_nullable_type() {
        // Regression test for issue #285:
        // `@Optional() svc: MyService | null` must resolve the token to `MyService`.
        let code = r#"
            @NgModule({})
            class AppModule {
                constructor(@Optional() private parent: AppModule | null) {}
            }
        "#;
        assert_metadata(code, |meta| {
            let deps = meta.deps.as_ref().expect("Should have constructor deps");
            assert_eq!(deps.len(), 1);
            let dep = &deps[0];
            assert!(dep.optional);
            let token = dep.token.as_ref().expect("token should resolve to AppModule");
            match token {
                crate::output::ast::OutputExpression::ReadVar(var) => {
                    assert_eq!(var.name.as_str(), "AppModule");
                }
                other => panic!("expected ReadVar token, got {:?}", other),
            }
        });
    }
}
