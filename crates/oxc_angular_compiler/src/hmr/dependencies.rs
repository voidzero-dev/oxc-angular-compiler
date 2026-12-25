//! HMR dependency tracking.
//!
//! This module tracks dependencies for components to determine what
//! needs to be reloaded when files change.
//!
//! Ported from Angular's `packages/compiler/src/render3/r3_hmr_compiler.ts`
//! and `packages/compiler-cli/src/ngtsc/hmr/src/extract_dependencies.ts`.

use std::collections::HashSet;

use oxc_allocator::{Allocator, FromIn};
use oxc_ast::ast::{
    Declaration, ExportDefaultDeclarationKind, IdentifierReference, ImportDeclarationSpecifier,
    Program, Statement,
};
use oxc_ast_visit::Visit;
use oxc_parser::Parser;
use oxc_span::SourceType;
use oxc_str::Ident;
use rustc_hash::FxHashSet;

use super::form::HmrForm;
use crate::output::ast::{
    OutputExpression, RawSourceExpr, ReadVarExpr, RecursiveOutputAstVisitor, WrappedNodeExpr,
};

// ============================================================================
// HMR Namespace Dependency
// ============================================================================

/// HMR dependency on a namespace import.
///
/// When the compiler generates new imports, they get produced as namespace imports
/// (e.g. `import * as i0 from '@angular/core'`). These namespaces have to be captured
/// and passed along to the update callback.
///
/// See: `packages/compiler/src/render3/r3_hmr_compiler.ts:40-49`
#[derive(Debug, Clone)]
pub struct HmrNamespaceDependency<'a> {
    /// Module name of the import (e.g., `@angular/core`).
    pub module_name: Ident<'a>,

    /// Name under which to refer to the namespace inside HMR-related code.
    /// Must be a valid JS identifier (e.g., `i0`).
    pub assigned_name: Ident<'a>,
}

impl<'a> HmrNamespaceDependency<'a> {
    /// Create a new namespace dependency.
    pub fn new(module_name: Ident<'a>, assigned_name: Ident<'a>) -> Self {
        Self { module_name, assigned_name }
    }
}

// ============================================================================
// HMR Local Dependency
// ============================================================================

/// Local dependency for HMR update functions.
///
/// HMR update functions cannot contain imports so any locals the generated code
/// depends on (e.g. references to imports within the same file or imported symbols)
/// have to be passed in as function parameters.
///
/// See: `packages/compiler/src/render3/r3_hmr_compiler.ts:31-36`
#[derive(Debug)]
pub struct HmrLocalDependency<'a> {
    /// Name of the local symbol.
    pub name: Ident<'a>,

    /// Runtime representation of the local (the expression to pass as argument).
    pub runtime_representation: OutputExpression<'a>,
}

impl<'a> HmrLocalDependency<'a> {
    /// Create a new local dependency.
    pub fn new(name: Ident<'a>, runtime_representation: OutputExpression<'a>) -> Self {
        Self { name, runtime_representation }
    }
}

// ============================================================================
// HMR Metadata
// ============================================================================

/// Metadata necessary to compile HMR-related code.
///
/// See: `packages/compiler/src/render3/r3_hmr_compiler.ts:14-37`
#[derive(Debug)]
pub struct HmrMetadata<'a> {
    /// Component class for which HMR is being enabled.
    pub component_type: OutputExpression<'a>,

    /// Name of the component class.
    pub class_name: Ident<'a>,

    /// File path of the component class.
    pub file_path: Ident<'a>,

    /// Namespace dependencies (e.g., `import * as i0 from '@angular/core'`).
    ///
    /// When the compiler generates new imports, they get produced as namespace imports.
    /// These namespaces have to be captured and passed along to the update callback.
    pub namespace_dependencies: Vec<HmrNamespaceDependency<'a>>,

    /// Local dependencies that need to be passed to the update function.
    ///
    /// HMR update functions cannot contain imports so any locals the generated code
    /// depends on have to be passed in as function parameters.
    pub local_dependencies: Vec<HmrLocalDependency<'a>>,

    /// The form of the code, by default the latest.
    pub form: HmrForm,
}

impl<'a> HmrMetadata<'a> {
    /// Create new HMR metadata.
    pub fn new(
        component_type: OutputExpression<'a>,
        class_name: Ident<'a>,
        file_path: Ident<'a>,
    ) -> Self {
        Self {
            component_type,
            class_name,
            file_path,
            namespace_dependencies: Vec::new(),
            local_dependencies: Vec::new(),
            form: HmrForm::default(),
        }
    }

    /// Add a namespace dependency.
    pub fn add_namespace_dependency(&mut self, module_name: Ident<'a>, assigned_name: Ident<'a>) {
        self.namespace_dependencies.push(HmrNamespaceDependency::new(module_name, assigned_name));
    }

    /// Add a local dependency.
    pub fn add_local_dependency(
        &mut self,
        name: Ident<'a>,
        runtime_representation: OutputExpression<'a>,
    ) {
        self.local_dependencies.push(HmrLocalDependency::new(name, runtime_representation));
    }
}

// ============================================================================
// Reads of the generated code
// ============================================================================

/// The file-level names the code of a component reads, in the order ngtsc visits them.
///
/// The update function of a component runs outside its file, so the HMR initializer passes it the
/// modules and the file's own names it reads. Both sides find them on their own, the initializer in
/// the compile of the file and the update function in a later one of an edited template, so the
/// lists must not depend on the template.
///
/// Ported from ngtsc's `extractHmrDependenciesFromOutput` and `PotentialTopLevelReadsVisitor`.
pub struct HmrReads<'a> {
    allocator: &'a Allocator,
    names: Vec<Ident<'a>>,
    seen: FxHashSet<&'a str>,
}

/// What an update function is passed (see [`HmrReads::dependencies`]).
#[derive(Debug, Default)]
pub struct HmrFunctionParameters<'a> {
    /// The modules, by the name the code reads each through.
    pub namespaces: Vec<HmrNamespaceDependency<'a>>,

    /// The names declared at the top level of the file.
    pub locals: Vec<Ident<'a>>,
}

impl<'a> HmrReads<'a> {
    /// No reads yet.
    pub fn new(allocator: &'a Allocator) -> Self {
        Self { allocator, names: Vec::new(), seen: FxHashSet::default() }
    }

    /// Adds the reads of the definition of a component, a `ɵɵdefineComponent({...})` call. Those
    /// of its template are left out: it names nothing of the file.
    pub fn add_definition(&mut self, definition: &OutputExpression<'a>) {
        let OutputExpression::InvokeFunction(call) = definition else {
            return self.visit_expression(definition);
        };
        self.visit_expression(&call.fn_expr);
        for arg in &call.args {
            let OutputExpression::LiteralMap(fields) = arg else {
                self.visit_expression(arg);
                continue;
            };
            for field in &fields.entries {
                if field.key.as_str() != "template" {
                    self.visit_expression(&field.value);
                }
            }
        }
    }

    /// Adds a read of `name`.
    pub fn add(&mut self, name: Ident<'a>) {
        if self.seen.insert(name.as_str()) {
            self.names.push(name);
        }
    }

    /// Adds the reads of JavaScript printed from the source of the file.
    fn add_source(&mut self, source: &str) {
        let allocator = Allocator::default();
        // Text that does not parse is not code of its own; ngtsc has nodes only.
        let Ok(expression) = Parser::new(&allocator, source, SourceType::mjs()).parse_expression()
        else {
            return;
        };
        IdentifierReads(self).visit_expression(&expression);
    }

    /// The modules and top-level names among the reads, without the class itself, which every
    /// update function is passed. `module_of` gives the module that generated code reads through
    /// a name.
    pub fn dependencies(
        &self,
        class_name: &str,
        module_of: impl Fn(&str) -> Option<Ident<'a>>,
        top_level_names: &FxHashSet<&str>,
    ) -> HmrFunctionParameters<'a> {
        let mut parameters = HmrFunctionParameters::default();
        for &name in &self.names {
            if let Some(module) = module_of(name.as_str()) {
                parameters.namespaces.push(HmrNamespaceDependency::new(module, name));
            } else if name != class_name && top_level_names.contains(name.as_str()) {
                parameters.locals.push(name);
            }
        }
        parameters
    }
}

impl<'a> RecursiveOutputAstVisitor<'a> for HmrReads<'a> {
    fn visit_read_var(&mut self, expr: &ReadVarExpr<'a>) {
        self.add(expr.name);
    }

    fn visit_wrapped_node(&mut self, expr: &WrappedNodeExpr<'a>) {
        self.add_source(expr.node_id.as_str());
    }

    fn visit_raw_source(&mut self, expr: &RawSourceExpr<'a>) {
        self.add_source(expr.source.as_str());
    }
}

/// Adds the identifiers an expression reads.
struct IdentifierReads<'r, 'a>(&'r mut HmrReads<'a>);

impl<'s> Visit<'s> for IdentifierReads<'_, '_> {
    fn visit_identifier_reference(&mut self, it: &IdentifierReference<'s>) {
        let name = it.name.as_str();
        if !self.0.seen.contains(name) {
            self.0.add(Ident::from_in(name, self.0.allocator));
        }
    }
}

/// The names a file declares at its top level and has at runtime: what an update function can be
/// passed.
///
/// ngtsc's `getTopLevelDeclarationNames`, with the names of `namespace`s and
/// `import x = ...` added, which it forgets.
pub fn top_level_names<'p>(program: &'p Program<'_>) -> FxHashSet<&'p str> {
    let mut names = FxHashSet::default();
    for statement in &program.body {
        match statement {
            Statement::ImportDeclaration(import) if import.import_kind.is_value() => {
                for specifier in import.specifiers.iter().flatten() {
                    if !matches!(
                        specifier,
                        ImportDeclarationSpecifier::ImportSpecifier(specifier)
                            if specifier.import_kind.is_type()
                    ) {
                        names.insert(specifier.local().name.as_str());
                    }
                }
            }
            Statement::ExportDefaultDeclaration(export) => {
                let id = match &export.declaration {
                    ExportDefaultDeclarationKind::ClassDeclaration(class) => class.id.as_ref(),
                    ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                        function.id.as_ref()
                    }
                    _ => None,
                };
                names.extend(id.map(|id| id.name.as_str()));
            }
            Statement::ExportDeclaration(export) => {
                add_declared_names(&export.declaration, &mut names);
            }
            statement => {
                if let Some(declaration) = statement.as_declaration() {
                    add_declared_names(declaration, &mut names);
                }
            }
        }
    }
    names
}

fn add_declared_names<'p>(declaration: &'p Declaration<'_>, names: &mut FxHashSet<&'p str>) {
    match declaration {
        Declaration::VariableDeclaration(variables) => {
            for variable in &variables.declarations {
                names.extend(
                    variable.id.get_binding_identifiers().iter().map(|id| id.name.as_str()),
                );
            }
        }
        // Neither has a value.
        Declaration::TSInterfaceDeclaration(_) | Declaration::TSTypeAliasDeclaration(_) => {}
        declaration => names.extend(declaration.id().map(|id| id.name.as_str())),
    }
}

// ============================================================================
// Legacy HMR Dependencies (for file-level tracking)
// ============================================================================

/// Dependencies tracked for HMR.
#[derive(Debug, Default)]
pub struct HmrDependencies {
    /// Template URLs that this component depends on.
    pub template_urls: HashSet<String>,

    /// Style URLs that this component depends on.
    pub style_urls: HashSet<String>,

    /// Other files this component depends on (e.g., imported modules).
    pub other_files: HashSet<String>,

    /// Local symbols referenced in the template.
    pub local_symbols: HashSet<String>,

    /// External namespace imports (e.g., `* as core from '@angular/core'`).
    pub namespace_imports: HashSet<String>,
}

impl HmrDependencies {
    /// Create new empty dependencies.
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a template URL dependency.
    pub fn add_template_url(&mut self, url: String) {
        self.template_urls.insert(url);
    }

    /// Add a style URL dependency.
    pub fn add_style_url(&mut self, url: String) {
        self.style_urls.insert(url);
    }

    /// Add a file dependency.
    pub fn add_file(&mut self, path: String) {
        self.other_files.insert(path);
    }

    /// Add a local symbol dependency.
    pub fn add_local_symbol(&mut self, symbol: String) {
        self.local_symbols.insert(symbol);
    }

    /// Add a namespace import dependency.
    pub fn add_namespace_import(&mut self, namespace: String) {
        self.namespace_imports.insert(namespace);
    }

    /// Get all file dependencies.
    pub fn all_files(&self) -> impl Iterator<Item = &String> {
        self.template_urls.iter().chain(self.style_urls.iter()).chain(self.other_files.iter())
    }

    /// Check if this component has any external dependencies.
    pub fn has_external_dependencies(&self) -> bool {
        !self.template_urls.is_empty() || !self.style_urls.is_empty()
    }
}

/// Extract HMR dependencies from component metadata.
///
/// This function analyzes a component's metadata to determine what
/// files and symbols it depends on for HMR.
///
/// # Arguments
///
/// * `template_url` - Optional template URL
/// * `style_urls` - Optional style URLs
/// * `file_path` - Path to the component file
///
/// # Returns
///
/// HMR dependencies for the component.
pub fn extract_hmr_dependencies(
    template_url: Option<&str>,
    style_urls: Option<&[String]>,
    file_path: &str,
) -> HmrDependencies {
    let mut deps = HmrDependencies::new();

    // Add template URL if present
    if let Some(url) = template_url {
        let resolved = resolve_relative_url(url, file_path);
        deps.add_template_url(resolved);
    }

    // Add style URLs if present
    if let Some(urls) = style_urls {
        for url in urls {
            let resolved = resolve_relative_url(url, file_path);
            deps.add_style_url(resolved);
        }
    }

    deps
}

/// Resolve a relative URL to an absolute path.
fn resolve_relative_url(url: &str, base_path: &str) -> String {
    if url.starts_with('/') || url.starts_with("http://") || url.starts_with("https://") {
        return url.to_string();
    }

    // Get the directory of the base path
    let base_dir = if let Some(pos) = base_path.rfind('/') { &base_path[..pos] } else { "." };

    // Simple resolution - a real implementation would handle ./ and ../
    if url.starts_with("./") {
        format!("{}/{}", base_dir, &url[2..])
    } else if url.starts_with("../") {
        // Go up one directory
        let parent = if let Some(pos) = base_dir.rfind('/') { &base_dir[..pos] } else { "." };
        format!("{}/{}", parent, &url[3..])
    } else {
        format!("{}/{}", base_dir, url)
    }
}

#[cfg(test)]
mod tests {
    use oxc_allocator::Box;

    use super::*;

    #[test]
    fn test_resolve_relative_url() {
        assert_eq!(
            resolve_relative_url("./app.component.html", "src/app/app.component.ts"),
            "src/app/app.component.html"
        );

        assert_eq!(
            resolve_relative_url("../shared/styles.css", "src/app/app.component.ts"),
            "src/shared/styles.css"
        );

        assert_eq!(
            resolve_relative_url("/absolute/path.html", "src/app/app.component.ts"),
            "/absolute/path.html"
        );
    }

    #[test]
    fn test_extract_dependencies() {
        let deps = extract_hmr_dependencies(
            Some("./app.component.html"),
            Some(&["./app.component.css".to_string()]),
            "src/app/app.component.ts",
        );

        assert!(deps.template_urls.contains("src/app/app.component.html"));
        assert!(deps.style_urls.contains("src/app/app.component.css"));
    }

    fn read_var<'a>(allocator: &'a Allocator, name: &'a str) -> OutputExpression<'a> {
        OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from(name), source_span: None },
            &allocator,
        ))
    }

    fn source<'a>(allocator: &'a Allocator, text: &'a str) -> OutputExpression<'a> {
        let source = Ident::from(text);
        OutputExpression::RawSource(Box::new_in(
            RawSourceExpr { source, is_copy: false, source_span: None },
            &allocator,
        ))
    }

    #[test]
    fn dependencies_are_top_level_names_in_the_order_of_the_reads() {
        let allocator = Allocator::default();
        let mut reads = HmrReads::new(&allocator);
        reads.visit_expression(&read_var(&allocator, "i1"));
        reads.visit_expression(&read_var(&allocator, "Service"));
        reads.visit_expression(&source(
            &allocator,
            "{ Shorthand, key: (arg) => arg ? new Cls(helper).prop : [`${text}`, Service], App }",
        ));
        reads.visit_expression(&read_var(&allocator, "i0"));

        let parsed = Parser::new(
            &allocator,
            "import Service, { type T, orig as helper } from 'a'; import type { arg } from 'b';
             import * as text from 'c'; class App {} export enum Cls {} const { a: [Shorthand] } = x;
             interface key {}",
            SourceType::ts(),
        )
        .parse();
        assert!(parsed.diagnostics.is_empty());
        let names = top_level_names(&parsed.program);
        let modules = |name: &str| match name {
            "i0" => Some(Ident::from("@angular/core")),
            "i1" => Some(Ident::from("other")),
            _ => None,
        };
        let parameters = reads.dependencies("App", modules, &names);
        let namespaces: Vec<_> = parameters
            .namespaces
            .iter()
            .map(|n| (n.module_name.as_str(), n.assigned_name.as_str()))
            .collect();
        assert_eq!(namespaces, [("other", "i1"), ("@angular/core", "i0")]);
        assert_eq!(parameters.locals, ["Service", "Shorthand", "Cls", "helper", "text"]);
    }
}
