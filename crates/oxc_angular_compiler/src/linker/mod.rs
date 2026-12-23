//! Angular Partial Declaration Linker.
//!
//! Processes pre-compiled Angular library code from node_modules that contains
//! partial compilation declarations (`ɵɵngDeclare*`). These declarations need
//! to be "linked" (converted to full `ɵɵdefine*` calls) at build time.
//!
//! Without this linker, Angular falls back to JIT compilation which requires
//! `@angular/compiler` at runtime.
//!
//! ## Supported Declarations
//!
//! | Partial Declaration | Linked Output |
//! |--------------------|-|
//! | `ɵɵngDeclareFactory` | Factory function |
//! | `ɵɵngDeclareInjectable` | `ɵɵdefineInjectable(...)` |
//! | `ɵɵngDeclareService` | `ɵɵdefineService(...)` |
//! | `ɵɵngDeclareInjector` | `ɵɵdefineInjector(...)` |
//! | `ɵɵngDeclareNgModule` | `ɵɵdefineNgModule(...)` |
//! | `ɵɵngDeclarePipe` | `ɵɵdefinePipe(...)` |
//! | `ɵɵngDeclareDirective` | `ɵɵdefineDirective(...)` |
//! | `ɵɵngDeclareComponent` | `ɵɵdefineComponent(...)` |
//! | `ɵɵngDeclareClassMetadata` | `ɵɵsetClassMetadata(...)` |
//!
//! ## Usage
//!
//! ```ignore
//! use oxc_allocator::Allocator;
//! use oxc_angular_compiler::linker::link;
//!
//! let allocator = Allocator::default();
//! let code = "static ɵfac = i0.ɵɵngDeclareFactory({...});";
//! let result = link(&allocator, code, "common.mjs");
//! println!("{}", result.code);
//! ```

use std::borrow::Cow;

use oxc_allocator::Allocator;
use oxc_ast::ast::{
    Argument, ArrayExpressionElement, BindingPattern, CallExpression, Decorator,
    ExportDefaultDeclaration, Expression, ExpressionStatement, Function, IdentifierReference,
    MethodDefinition, ObjectExpression, ObjectMethodProperty, ObjectPropertyKind, Program,
    PropertyKey, Statement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_diagnostics::OxcDiagnostic;
use oxc_parser::Parser;
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::{GetSpan, SourceType, Span};
use oxc_syntax::operator::UnaryOperator;
use oxc_syntax::reference::ReferenceId;
use oxc_syntax::scope::{ScopeFlags, ScopeId};
use rustc_hash::FxHashMap;

use crate::AngularVersion;
use crate::directive::split_query_predicate;
use crate::optimizer::Edit;
use crate::output::ast::{
    DeclareVarStmt, LiteralArrayExpr, LiteralExpr, LiteralValue, OutputExpression, OutputStatement,
    StmtModifier,
};
use crate::output::emitter::JsEmitter;
use crate::output::emitter::escape_string_for_linker;
use crate::output::emitter::is_left_hand_side_source;
use crate::pipeline::constant_pool::{ConstantPool, SharedPool};
use crate::pipeline::emit::declare_pooled_constants_from;
use crate::pipeline::phases::parse_extracted_styles::parse_style_string;
use crate::pipeline::selector::{CssSelector, R3SelectorElement, parse_selector_to_r3_selector};
use crate::util::lone_surrogate::js_str_to_str;

/// Check if an object property key needs quoting because it contains unsafe characters.
///
/// Matches Angular's `UNSAFE_OBJECT_KEY_NAME_REGEXP = /[-.]/` from `render3/view/util.ts`.
fn needs_object_key_quoting(key: &str) -> bool {
    key.contains('.') || key.contains('-')
}

/// Quote a property key if it contains unsafe characters (dots or hyphens),
/// or isn't an identifier at all (`"some event"`).
fn quote_key(key: &str) -> String {
    if needs_object_key_quoting(key) || !oxc_syntax::identifier::is_identifier_name(key) {
        escape_string_for_linker(key)
    } else {
        key.to_string()
    }
}

/// Partial declaration function names to link.
const DECLARE_FACTORY: &str = "\u{0275}\u{0275}ngDeclareFactory";
const DECLARE_INJECTABLE: &str = "\u{0275}\u{0275}ngDeclareInjectable";
const DECLARE_SERVICE: &str = "\u{0275}\u{0275}ngDeclareService";
const DECLARE_INJECTOR: &str = "\u{0275}\u{0275}ngDeclareInjector";
const DECLARE_NG_MODULE: &str = "\u{0275}\u{0275}ngDeclareNgModule";
const DECLARE_PIPE: &str = "\u{0275}\u{0275}ngDeclarePipe";
const DECLARE_DIRECTIVE: &str = "\u{0275}\u{0275}ngDeclareDirective";
const DECLARE_COMPONENT: &str = "\u{0275}\u{0275}ngDeclareComponent";
const DECLARE_CLASS_METADATA: &str = "\u{0275}\u{0275}ngDeclareClassMetadata";
const DECLARE_CLASS_METADATA_ASYNC: &str = "\u{0275}\u{0275}ngDeclareClassMetadataAsync";

/// Result of linking an Angular package file.
#[derive(Debug, Clone, Default)]
pub struct LinkResult {
    /// The linked code.
    pub code: String,
    /// Source map (if enabled).
    pub map: Option<String>,
    /// Whether any declarations were linked.
    pub linked: bool,
    /// The errors of each directive or component whose `host` or template has errors. That
    /// declaration stays as it is; a build should fail on them, as Angular's linker throws a
    /// `FatalLinkerError`.
    pub errors: Vec<OxcDiagnostic>,
}

/// Options for linking Angular partial declarations.
#[derive(Debug, Clone, Copy, Default)]
pub struct LinkOptions {
    /// Angular version of the consuming application.
    ///
    /// Like Angular's own linker, which compiles partial templates with the
    /// application's `@angular/compiler`, this selects version-dependent emit
    /// such as the DOM security schema (`img|src` is sanitized before 22.2.2).
    /// `None` assumes the latest Angular version.
    pub angular_version: Option<AngularVersion>,

    /// Generate a source map from the linked code back to `code`.
    pub sourcemap: bool,
}

/// Link Angular partial declarations in a JavaScript file.
///
/// Scans the code for `ɵɵngDeclare*` calls and replaces them with their
/// fully compiled equivalents.
pub fn link(allocator: &Allocator, code: &str, filename: &str) -> LinkResult {
    link_with_options(allocator, code, filename, &LinkOptions::default())
}

/// Link Angular partial declarations in a JavaScript file with explicit [`LinkOptions`].
pub fn link_with_options(
    allocator: &Allocator,
    code: &str,
    filename: &str,
    options: &LinkOptions,
) -> LinkResult {
    // Quick check: if no declarations, return early. Match without the `ɵɵ` prefix because
    // minifiers may write it as `\u0275` escapes; the AST below has them decoded.
    if !code.contains("ngDeclare") {
        return LinkResult { code: code.to_string(), ..LinkResult::default() };
    }

    let source_type = SourceType::from_path(filename).unwrap_or(SourceType::mjs());
    let parser_result = Parser::new(allocator, code, source_type).parse();

    if parser_result.fatal_error || !parser_result.diagnostics.is_empty() {
        return LinkResult { code: code.to_string(), ..LinkResult::default() };
    }

    let program = parser_result.program;
    let mut edits: Vec<Edit> = Vec::new();
    let mut errors: Vec<OxcDiagnostic> = Vec::new();

    // Walk all statements looking for ɵɵngDeclare* calls
    collect_declaration_edits(
        allocator,
        &program,
        code,
        filename,
        options,
        &mut edits,
        &mut errors,
    );

    if edits.is_empty() {
        return LinkResult { code: code.to_string(), map: None, linked: false, errors };
    }

    let (linked_code, map) = if options.sourcemap {
        crate::optimizer::apply_edits_with_sourcemap(code, edits, filename)
    } else {
        (crate::optimizer::apply_edits(code, edits), None)
    };

    LinkResult { code: linked_code, map, linked: true, errors }
}

/// Find all ɵɵngDeclare* calls and generate edits.
///
/// Like Babel's linker, which visits every `CallExpression`, this visits every call wherever it sits
/// (class members, array and object literals, IIFE callees, conditions, decorators, ...).
fn collect_declaration_edits<'a>(
    allocator: &'a Allocator,
    program: &Program<'a>,
    source: &str,
    filename: &str,
    options: &LinkOptions,
    edits: &mut Vec<Edit>,
    errors: &mut Vec<OxcDiagnostic>,
) {
    let scoping = SemanticBuilder::new().build(program).semantic.into_scoping();
    let mut collector = DeclarationCollector {
        allocator,
        source,
        filename,
        options,
        edits,
        errors,
        statement_start: None,
        decorator: None,
        scoping,
        constant_scopes: FxHashMap::default(),
        method: None,
        emit_scopes: FxHashMap::default(),
    };
    collector.visit_program(program);
    // Like Angular's linker plugin when it leaves the file: each scope's
    // constants go once at its top
    for scope in collector.emit_scopes.into_values() {
        if !scope.statements_js.is_empty() {
            // After a declaration starting at the same place, so before its text
            let mut edit = Edit::insert(scope.insert_at, scope.statements_js);
            edit.priority = 1;
            collector.edits.push(edit);
        }
    }
}

/// The state of a constant pool carried from one declaration to the next, and
/// between the steps of one declaration.
#[derive(Default, Clone)]
struct LinkPool<'a> {
    /// The next `_c` constant index.
    next_index: u32,
    /// What the earlier declarations pooled and claimed.
    shared: SharedPool<'a>,
}

impl<'a> LinkPool<'a> {
    /// A pool continuing this one.
    fn open(&mut self, allocator: &'a Allocator) -> ConstantPool<'a> {
        let mut pool = ConstantPool::with_starting_index(allocator, self.next_index);
        pool.inherit_shared(std::mem::take(&mut self.shared));
        pool
    }

    /// Carries what `pool` pooled on to the next one.
    fn close(&mut self, pool: &mut ConstantPool<'a>) {
        self.next_index = pool.next_name_index();
        self.shared = pool.take_shared();
    }
}

/// The declarations whose `ngImport` is bound in one module or function scope,
/// like an `EmitScope` of Angular's `FileLinker`: they share one constant pool,
/// whose statements go once at the top of that scope.
struct EmitScope<'a> {
    /// Where the statements go (see [`DeclarationCollector::constant_scopes`]).
    insert_at: u32,
    /// The scope's pool.
    pool: LinkPool<'a>,
    /// The pooled constants and child template functions, as JS.
    statements_js: String,
}

struct DeclarationCollector<'s, 'a> {
    allocator: &'a Allocator,
    source: &'s str,
    filename: &'s str,
    options: &'s LinkOptions,
    edits: &'s mut Vec<Edit>,
    /// Errors of the declarations that do not link (see [`LinkResult::errors`])
    errors: &'s mut Vec<OxcDiagnostic>,
    /// The expression of the statement being visited, and whether a `;` may go before it: true for a statement in
    /// a statement list, false for `export default` or the bare body of `if`, a loop or a label
    statement_start: Option<(Span, bool)>,
    /// The expression of the decorator being visited
    decorator: Option<Span>,
    scoping: Scoping,
    /// The scopes that can hold shared constants, as Angular's `BabelDeclarationScope` allows them: a module, where
    /// they go before the first statement that is not an import, and a function declaration or expression (not a
    /// method or an arrow function), where they go at the start of its body
    constant_scopes: FxHashMap<ScopeId, u32>,
    /// The function of the method being visited
    method: Option<Span>,
    emit_scopes: FxHashMap<ScopeId, EmitScope<'a>>,
}

impl<'a> DeclarationCollector<'_, 'a> {
    fn visit_statement_expression(&mut self, expr: &Expression<'a>, is_statement: bool) {
        let outer = self.statement_start.replace((expr.span(), is_statement));
        self.visit_expression(expr);
        self.statement_start = outer;
    }

    /// The scope whose constant pool a declaration with `ng_import` uses, like
    /// `BabelDeclarationScope.getConstantScopeRef`: the scope binding the
    /// namespace, if it can hold constants. `None` keeps the constants local.
    fn constant_scope(&self, ng_import: &Expression<'a>) -> Option<ScopeId> {
        let mut expr = ng_import.without_parentheses();
        while let Some(member) = expr.as_member_expression() {
            expr = member.object().without_parentheses();
        }
        let Expression::Identifier(ident) = expr else { return None };
        let symbol = self.scoping.get_reference(ident.reference_id.get()?).symbol_id()?;
        let scope = self.scoping.symbol_scope_id(symbol);
        self.constant_scopes.contains_key(&scope).then_some(scope)
    }

    /// Whether a `@defer` dependency function of `meta` uses a binding of a scope
    /// inside `scope`, such as a class declared in the function that declares
    /// the component. At the top of `scope` it would throw, so unlike Angular's
    /// linker, which moves it there anyway, it stays local.
    fn defer_deps_use_inner_binding(&self, meta: &ObjectExpression<'a>, scope: ScopeId) -> bool {
        let Some(deps) = get_array_property(meta, "deferBlockDependencies") else { return false };
        let mut references = ReferenceCollector(Vec::new());
        references.visit_array_expression(deps);
        references.0.into_iter().any(|reference| {
            let Some(symbol) = self.scoping.get_reference(reference).symbol_id() else {
                return false;
            };
            let symbol_scope = self.scoping.symbol_scope_id(symbol);
            // Neither visible from the top of `scope` nor bound in the functions themselves
            !self.scoping.scope_ancestors(scope).any(|ancestor| ancestor == symbol_scope)
                && !deps.span.contains_inclusive(self.scoping.symbol_span(symbol))
        })
    }

    /// Links a declaration, with the pool of its constant scope or one of its own.
    fn link(&mut self, name: &str, call: &CallExpression<'a>) -> Option<Edit> {
        let meta = get_metadata_object(call)?;
        let ng_import = get_property_expression(meta, "ngImport").or(match &call.callee {
            Expression::StaticMemberExpression(member) => Some(&member.object),
            _ => None,
        });
        let Some(scope) = ng_import
            .and_then(|ng_import| self.constant_scope(ng_import))
            .filter(|&scope| !self.defer_deps_use_inner_binding(meta, scope))
        else {
            // Angular's `LocalEmitScope`: the constants go in an IIFE with the definition
            let mut pool = LinkPool::default();
            let (definition, statements) = link_declaration(
                name,
                call,
                self.source,
                self.filename,
                self.options,
                self.allocator,
                &mut pool,
                self.errors,
            )?;
            let replacement = if statements.is_empty() {
                definition
            } else {
                // The IIFE only declares the constants and child template functions
                // of the pure define call, so it is pure too: without the annotation
                // bundlers would keep unused classes
                format!("/*@__PURE__*/ (() => {{\n{statements}\nreturn {definition};\n}})()")
            };
            return Some(Edit::replace(call.span.start, call.span.end, replacement));
        };
        let insert_at = self.constant_scopes[&scope];
        let emit_scope = self.emit_scopes.entry(scope).or_insert_with(|| EmitScope {
            insert_at,
            pool: LinkPool::default(),
            statements_js: String::new(),
        });
        // A declaration that fails to link pools nothing
        let saved = emit_scope.pool.clone();
        let Some((definition, statements)) = link_declaration(
            name,
            call,
            self.source,
            self.filename,
            self.options,
            self.allocator,
            &mut emit_scope.pool,
            self.errors,
        ) else {
            emit_scope.pool = saved;
            return None;
        };
        emit_scope.statements_js.push_str(&statements);
        Some(Edit::replace(call.span.start, call.span.end, definition))
    }
}

/// The references to bindings in a node.
struct ReferenceCollector(Vec<ReferenceId>);

impl<'a> Visit<'a> for ReferenceCollector {
    fn visit_identifier_reference(&mut self, ident: &IdentifierReference<'a>) {
        self.0.extend(ident.reference_id.get());
    }
}

impl<'a> Visit<'a> for DeclarationCollector<'_, 'a> {
    fn visit_program(&mut self, program: &Program<'a>) {
        // Babel parses a file as a module unless told otherwise, so Angular's
        // linker shares the top level of any file
        if let Some(scope) = program.scope_id.get() {
            let first = program
                .body
                .iter()
                .position(|stmt| !matches!(stmt, Statement::ImportDeclaration(_)))
                .unwrap_or(0);
            let insert_at = program.body.get(first).map_or(program.span.end, |stmt| {
                let start = stmt.span().start;
                if first > 0 || !program.directives.is_empty() {
                    // Babel prints the comments in between after the node before
                    start
                } else {
                    // Before the leading comments, which Babel prints with the statement
                    program
                        .comments
                        .iter()
                        .filter(|comment| comment.is_leading() && comment.attached_to == start)
                        .map(|comment| comment.span.start)
                        .fold(start, u32::min)
                }
            });
            self.constant_scopes.insert(scope, insert_at);
        }
        walk::walk_program(self, program);
    }

    fn visit_method_definition(&mut self, method: &MethodDefinition<'a>) {
        let outer = self.method.replace(method.value.span);
        walk::walk_method_definition(self, method);
        self.method = outer;
    }

    fn visit_object_method_property(&mut self, prop: &ObjectMethodProperty<'a>) {
        let outer = self.method.replace(prop.value.span);
        walk::walk_object_method_property(self, prop);
        self.method = outer;
    }

    fn visit_function(&mut self, func: &Function<'a>, flags: ScopeFlags) {
        if self.method != Some(func.span)
            && let Some(body) = &func.body
            && let Some(scope) = func.scope_id.get()
        {
            // Babel prints the comments after a directive with it
            let insert_at = match (body.directives.last(), body.statements.first()) {
                (Some(_), Some(stmt)) => stmt.span().start,
                (Some(directive), None) => directive.span.end,
                (None, _) => body.span.start + 1,
            };
            self.constant_scopes.insert(scope, insert_at);
        }
        walk::walk_function(self, func, flags);
    }

    fn visit_statements(&mut self, stmts: &oxc_allocator::Vec<'a, Statement<'a>>) {
        for stmt in stmts {
            match stmt {
                Statement::ExpressionStatement(stmt) => {
                    self.visit_statement_expression(&stmt.expression, true);
                }
                _ => self.visit_statement(stmt),
            }
        }
    }

    /// Only reached outside a statement list, such as `if (c) x;`, where a `;` would become the whole body
    fn visit_expression_statement(&mut self, stmt: &ExpressionStatement<'a>) {
        self.visit_statement_expression(&stmt.expression, false);
    }

    fn visit_decorator(&mut self, decorator: &Decorator<'a>) {
        let outer = self.decorator.replace(decorator.expression.span());
        walk::walk_decorator(self, decorator);
        self.decorator = outer;
    }

    fn visit_export_default_declaration(&mut self, decl: &ExportDefaultDeclaration<'a>) {
        match decl.declaration.as_expression() {
            Some(expr) => self.visit_statement_expression(expr, false),
            None => walk::walk_export_default_declaration(self, decl),
        }
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if let Some(name) = get_declare_name(call)
            && let Some(mut edit) = self.link(name, call)
        {
            // A linked factory is a `function` expression: where it starts a longer statement, such as
            // `ɵɵngDeclareFactory(…).name;`, it would be read as a declaration, so it gets parentheses (and, in a
            // statement list, a `;` so that they do not call the line before)
            // `@function …` does not parse either
            if self.decorator.is_some_and(|expr| expr.start == call.span.start) {
                edit.replacement = format!("({})", edit.replacement);
            } else if let Some((expr, is_statement)) = self.statement_start
                && expr.start == call.span.start
                && expr != call.span
            {
                let semicolon = if is_statement { ";" } else { "" };
                edit.replacement = format!("{semicolon}({})", edit.replacement);
            }
            // The edit replaces the whole call, so a declaration nested in its arguments
            // must not get an overlapping edit of its own.
            self.edits.push(edit);
            return;
        }
        walk::walk_call_expression(self, call);
    }
}

/// Check if a call expression is a ɵɵngDeclare* call and return the declaration name.
fn get_declare_name<'a>(call: &'a CallExpression<'a>) -> Option<&'a str> {
    let name = match &call.callee {
        Expression::Identifier(ident) => ident.name.as_str(),
        Expression::StaticMemberExpression(member) => member.property.name.as_str(),
        _ => return None,
    };

    match name {
        DECLARE_FACTORY
        | DECLARE_INJECTABLE
        | DECLARE_SERVICE
        | DECLARE_INJECTOR
        | DECLARE_NG_MODULE
        | DECLARE_PIPE
        | DECLARE_DIRECTIVE
        | DECLARE_COMPONENT
        | DECLARE_CLASS_METADATA
        | DECLARE_CLASS_METADATA_ASYNC => Some(name),
        _ => None,
    }
}

/// Get the Angular import namespace (e.g., "i0") used to reference core symbols
/// in the linked output.
///
/// Prefers the declaration's own `ngImport` property, which is what the upstream
/// TS linker uses (it emits `importExpr(R3.core)`, resolved via the file's import
/// manager). This is important for bundles where a tool (e.g. esbuild's dep
/// optimizer) has rewritten the `i0.ɵɵngDeclare*(...)` member call into a bare
/// `ɵɵngDeclare*(...)` call while renaming the namespace import (e.g. to
/// `core_exports`): the callee no longer carries the namespace, but `ngImport`
/// still points at the correct alias. Falls back to the callee's object, then
/// `i0`.
fn get_ng_import_namespace<'a>(call: &'a CallExpression<'a>) -> &'a str {
    if let Some(meta) = get_metadata_object(call)
        && let Some(ns) = get_identifier_property(meta, "ngImport")
    {
        return ns;
    }

    match &call.callee {
        Expression::StaticMemberExpression(member) => {
            if let Expression::Identifier(ident) = &member.object {
                return ident.name.as_str();
            }
            crate::r3::CORE_ALIAS
        }
        _ => crate::r3::CORE_ALIAS,
    }
}

/// Read an identifier-valued property (e.g. `ngImport: i0`) from an object.
fn get_identifier_property<'a>(obj: &'a ObjectExpression<'a>, name: &str) -> Option<&'a str> {
    obj.properties.iter().find_map(|prop| match prop {
        ObjectPropertyKind::ObjectProperty(p)
            if matches!(&p.key, PropertyKey::StaticIdentifier(ident) if ident.name == name) =>
        {
            match &p.value {
                Expression::Identifier(ident) => Some(ident.name.as_str()),
                _ => None,
            }
        }
        _ => None,
    })
}

/// Get the metadata object from a ɵɵngDeclare* call's first argument.
fn get_metadata_object<'a>(call: &'a CallExpression<'a>) -> Option<&'a ObjectExpression<'a>> {
    call.arguments.first().and_then(|arg| {
        if let Argument::ObjectExpression(obj) = arg { Some(obj.as_ref()) } else { None }
    })
}

/// Extract a static string from an expression.
/// Handles both regular string literals (`"..."`) and template literals with no expressions (`` `...` ``).
fn as_static_string<'a>(expr: &'a Expression<'a>) -> Option<&'a str> {
    match expr {
        Expression::StringLiteral(lit) => lit.value.as_str(),
        Expression::TemplateLiteral(tl) if tl.expressions.is_empty() => {
            tl.quasis.first()?.value.cooked?.as_str()
        }
        _ => None,
    }
}

/// A static string (see [`as_static_string`]) as a JS string literal: its
/// value quoted and escaped, or, for a value with a lone surrogate
/// (`'\uD800'`), which has no `&str`, the literal as written.
fn static_string_literal<'a>(expr: &'a Expression<'a>, source: &str) -> Option<String> {
    if let Some(value) = as_static_string(expr) {
        return Some(escape_string_for_linker(value));
    }
    let has_lone_surrogate = match expr {
        Expression::StringLiteral(lit) => lit.value.has_lone_surrogate(),
        Expression::TemplateLiteral(tl) if tl.expressions.is_empty() => {
            tl.quasis.first().and_then(|q| q.value.cooked).is_some_and(|c| c.has_lone_surrogate())
        }
        _ => false,
    };
    has_lone_surrogate
        .then(|| source[expr.span().start as usize..expr.span().end as usize].to_string())
}

/// Extract a string property value from an object expression.
fn get_string_property<'a>(obj: &'a ObjectExpression<'a>, name: &str) -> Option<&'a str> {
    obj.properties.iter().find_map(|prop| match prop {
        ObjectPropertyKind::ObjectProperty(prop)
            if matches!(&prop.key, PropertyKey::StaticIdentifier(ident) if ident.name == name) =>
        {
            as_static_string(&prop.value)
        }
        _ => None,
    })
}

/// Extract the source text of a property value from an object expression.
fn get_property_source<'a>(
    obj: &'a ObjectExpression<'a>,
    name: &str,
    source: &'a str,
) -> Option<&'a str> {
    for prop in &obj.properties {
        if let ObjectPropertyKind::ObjectProperty(prop) = prop
            && matches!(&prop.key, PropertyKey::StaticIdentifier(ident) if ident.name == name)
        {
            let span = prop.value.span();
            return Some(&source[span.start as usize..span.end as usize]);
        }
    }
    None
}

/// Extract the Expression value of a named property from an object expression.
fn get_property_expression<'a>(
    obj: &'a ObjectExpression<'a>,
    name: &str,
) -> Option<&'a Expression<'a>> {
    for prop in &obj.properties {
        if let ObjectPropertyKind::ObjectProperty(prop) = prop
            && matches!(&prop.key, PropertyKey::StaticIdentifier(ident) if ident.name == name)
        {
            return Some(&prop.value);
        }
    }
    None
}

/// Extract the return value source from a function expression body.
///
/// Handles both `function() { return expr; }` and `() => expr` forms.
fn extract_function_return_source<'a>(expr: &Expression<'a>, source: &'a str) -> Option<&'a str> {
    let span = extract_function_return(expr)?.span();
    Some(&source[span.start as usize..span.end as usize])
}

/// The value a function expression returns: the first `return` of
/// `function() { return expr; }` or `() => { return expr; }`, or the body of
/// `() => expr`.
fn extract_function_return<'e, 'a>(expr: &'e Expression<'a>) -> Option<&'e Expression<'a>> {
    let body = match expr {
        Expression::FunctionExpression(func) => func.body.as_deref()?,
        Expression::ArrowFunctionExpression(arrow) => {
            if let Some(expr) = arrow.get_expression() {
                return Some(expr);
            }
            arrow.get_function_body()?
        }
        _ => return None,
    };
    body.statements.iter().find_map(|stmt| match stmt {
        Statement::ReturnStatement(ret) => ret.argument.as_ref(),
        _ => None,
    })
}

/// Unwrap a `forwardRef(function() { return X; })` or `forwardRef(() => X)` call expression.
///
/// Returns `(unwrapped_source, was_forward_ref)`.
/// If the expression is not a forwardRef call, returns the raw source text.
/// Aligns with Angular TS linker's `extractForwardRef()` in `util.ts`.
fn extract_forward_ref<'a>(expr: &Expression<'a>, source: &'a str) -> (&'a str, bool) {
    if let Expression::CallExpression(call) = expr {
        let is_forward_ref = match &call.callee {
            Expression::Identifier(ident) => ident.name == "forwardRef",
            // Angular's own fesm bundles reach core through a namespace import, so
            // they ship `i0.forwardRef(...)` rather than a bare call. The TS linker
            // matches on `callee.getSymbolName()`, which returns the property name
            // for a member expression, so both forms have to unwrap here too.
            Expression::StaticMemberExpression(member) => member.property.name == "forwardRef",
            _ => false,
        };
        if is_forward_ref {
            if let Some(arg) = call.arguments.first() {
                let arg_expr = match arg {
                    Argument::SpreadElement(_) => {
                        let span = expr.span();
                        return (&source[span.start as usize..span.end as usize], false);
                    }
                    _ => arg.to_expression(),
                };
                if let Some(return_source) = extract_function_return_source(arg_expr, source) {
                    return (return_source, true);
                }
            }
        }
    }
    let span = expr.span();
    (&source[span.start as usize..span.end as usize], false)
}

/// Get a property's source text, unwrapping any `forwardRef()` wrapper.
///
/// Returns `Some((source_text, was_forward_ref))` if the property exists.
fn get_property_source_unwrapping_forward_ref<'a>(
    obj: &'a ObjectExpression<'a>,
    name: &str,
    source: &'a str,
) -> Option<(&'a str, bool)> {
    let expr = get_property_expression(obj, name)?;
    Some(extract_forward_ref(expr, source))
}

/// Check if a property value is a function expression (forward declaration wrapper).
///
/// In NgModule partial declarations, forward declarations are wrapped as:
/// `declarations: function() { return [Foo, Bar]; }`
fn is_function_wrapped_property(obj: &ObjectExpression<'_>, name: &str) -> bool {
    if let Some(expr) = get_property_expression(obj, name) {
        return matches!(
            expr,
            Expression::FunctionExpression(_) | Expression::ArrowFunctionExpression(_)
        );
    }
    false
}

/// Get a property's source, unwrapping function wrappers for NgModule forward declarations.
///
/// If the property value is `function() { return [Foo]; }`, returns the source of `[Foo]`.
/// Otherwise returns the raw property source.
fn get_property_source_unwrapping_function<'a>(
    obj: &'a ObjectExpression<'a>,
    name: &str,
    source: &'a str,
) -> Option<&'a str> {
    let expr = get_property_expression(obj, name)?;
    if let Some(return_source) = extract_function_return_source(expr, source) {
        Some(return_source)
    } else {
        let span = expr.span();
        Some(&source[span.start as usize..span.end as usize])
    }
}

/// Check if a property exists in an object expression.
fn has_property(obj: &ObjectExpression<'_>, name: &str) -> bool {
    obj.properties.iter().any(|prop| {
        matches!(prop,
            ObjectPropertyKind::ObjectProperty(p)
            if matches!(&p.key, PropertyKey::StaticIdentifier(ident) if ident.name == name)
        )
    })
}

/// Check if a property exists and its value is `null`.
fn is_property_null(obj: &ObjectExpression<'_>, name: &str) -> bool {
    obj.properties.iter().any(|prop| {
        matches!(prop,
            ObjectPropertyKind::ObjectProperty(p)
            if matches!(&p.key, PropertyKey::StaticIdentifier(ident) if ident.name == name)
                && matches!(&p.value, Expression::NullLiteral(_))
        )
    })
}

/// Check if a property exists and its value is `false` (or a minified `!1`,
/// see [`as_boolean_literal`]).
fn is_property_false(obj: &ObjectExpression<'_>, name: &str) -> bool {
    obj.properties.iter().any(|prop| {
        matches!(prop,
            ObjectPropertyKind::ObjectProperty(p)
            if matches!(&p.key, PropertyKey::StaticIdentifier(ident) if ident.name == name)
                && as_boolean_literal(&p.value) == Some(false)
        )
    })
}

/// Check if a property exists and its value is a specific static string
/// (string literal or template literal with no substitutions).
fn is_property_string(obj: &ObjectExpression<'_>, name: &str, value: &str) -> bool {
    obj.properties.iter().any(|prop| {
        let ObjectPropertyKind::ObjectProperty(p) = prop else { return false };
        matches!(&p.key, PropertyKey::StaticIdentifier(ident) if ident.name == name)
            && as_static_string(&p.value) == Some(value)
    })
}

/// Extract an object expression property value from an object expression.
fn get_object_property<'a>(
    obj: &'a ObjectExpression<'a>,
    name: &str,
) -> Option<&'a ObjectExpression<'a>> {
    for prop in &obj.properties {
        if let ObjectPropertyKind::ObjectProperty(prop) = prop
            && matches!(&prop.key, PropertyKey::StaticIdentifier(ident) if ident.name == name)
            && let Expression::ObjectExpression(inner) = &prop.value
        {
            return Some(inner.as_ref());
        }
    }
    None
}

/// The value of a boolean literal, read like Angular's linker
/// (`parseBooleanLiteral` in `@angular/compiler-cli/linker/babel`): `true` /
/// `false`, or the `!0` / `!1` that minifiers (Terser, esbuild, Rolldown) write
/// for them in published libraries (`isMinifiedBooleanLiteral`: a prefix `!` on
/// the number `0` or `1`). Parentheses are not part of the value (Babel's AST
/// has none). `None` for anything else, `!2` included.
#[expect(clippy::float_cmp, reason = "Angular compares the number's value exactly")]
fn as_boolean_literal(expr: &Expression<'_>) -> Option<bool> {
    match expr.without_parentheses() {
        Expression::BooleanLiteral(lit) => Some(lit.value),
        Expression::UnaryExpression(unary) if unary.operator == UnaryOperator::LogicalNot => {
            match unary.argument.without_parentheses() {
                Expression::NumericLiteral(num) if num.value == 0.0 || num.value == 1.0 => {
                    Some(num.value == 0.0)
                }
                _ => None,
            }
        }
        _ => None,
    }
}

/// Extract boolean property value (see [`as_boolean_literal`]).
fn get_bool_property(obj: &ObjectExpression<'_>, name: &str) -> Option<bool> {
    for prop in &obj.properties {
        if let ObjectPropertyKind::ObjectProperty(prop) = prop
            && matches!(&prop.key, PropertyKey::StaticIdentifier(ident) if ident.name == name)
            && let Some(value) = as_boolean_literal(&prop.value)
        {
            return Some(value);
        }
    }
    None
}

/// Determine the default value for `standalone` based on the declaration's `version` field.
/// Angular v19+ defaults to `true`; earlier versions default to `false`.
/// The special placeholder version `"0.0.0-PLACEHOLDER"` (used in dev builds) defaults to `true`.
fn get_default_standalone_value(meta: &ObjectExpression<'_>) -> bool {
    if let Some(version_str) = get_string_property(meta, "version") {
        if version_str == "0.0.0-PLACEHOLDER" {
            return true;
        }
        if let Ok(version) = semver::Version::parse(version_str) {
            return version.major >= 19;
        }
    }
    true // If we can't determine the version, default to true (latest behavior)
}

/// Whether the declaration's `version` implies OnPush is the default change
/// detection strategy. Angular v22 made OnPush the default; anything compiled
/// against an earlier version meant `Eager`. The placeholder version used by dev
/// builds tracks the newest behaviour.
///
/// Mirrors `hasOnPushByDefault` in the TS linker's `partial_component_linker_1.ts`.
fn has_on_push_by_default(meta: &ObjectExpression<'_>) -> bool {
    if let Some(version_str) = get_string_property(meta, "version") {
        if version_str == "0.0.0-PLACEHOLDER" {
            return true;
        }
        if let Ok(version) = semver::Version::parse(version_str) {
            return version.major >= 22;
        }
    }
    true // If we can't determine the version, default to true (latest behavior)
}

/// Whether a component's or directive's template and host bindings link `?.`
/// the legacy way (`a == null ? null : a.b`, giving `null`) rather than
/// natively (giving `undefined`), like `legacyOptionalChaining` in Angular's
/// linker: for a declaration before v22, and always with a linker before
/// v22.0.0-next.10, which has no such option. The placeholder version used by
/// dev builds tracks the newest behaviour.
fn uses_legacy_optional_chaining(
    meta: &ObjectExpression<'_>,
    angular_version: Option<AngularVersion>,
) -> bool {
    if angular_version.is_some_and(|version| !version.links_native_optional_chaining()) {
        return true;
    }
    // `version` or `"version"`, read like npm's `semver`: trimmed, with an
    // optional leading `v`.
    let version = meta.properties.iter().find_map(|prop| match prop {
        ObjectPropertyKind::ObjectProperty(prop)
            if prop.key.static_name().is_some_and(|name| name == "version") =>
        {
            as_static_string(&prop.value)
        }
        _ => None,
    });
    version
        .map(str::trim)
        .filter(|version| *version != "0.0.0-PLACEHOLDER")
        .and_then(|version| {
            semver::Version::parse(version.strip_prefix('v').unwrap_or(version)).ok()
        })
        .is_some_and(|version| version.major < 22)
}

/// Extract the `deps` array from a factory metadata object and generate inject calls.
///
/// The `target` parameter determines the inject function and flags:
/// - Directive/Component/Pipe → `ɵɵdirectiveInject` (Pipe also adds ForPipe flag = 16)
/// - Injectable/NgModule → `ɵɵinject`
fn extract_deps_source(obj: &ObjectExpression<'_>, source: &str, ns: &str, target: &str) -> String {
    // Determine inject function based on target
    let inject_fn = match target {
        "Directive" | "Pipe" => format!("{ns}.\u{0275}\u{0275}directiveInject"),
        _ => format!("{ns}.\u{0275}\u{0275}inject"),
    };
    let is_pipe = target == "Pipe";

    for prop in &obj.properties {
        if let ObjectPropertyKind::ObjectProperty(prop) = prop
            && matches!(&prop.key, PropertyKey::StaticIdentifier(ident) if ident.name == "deps")
            && let Expression::ArrayExpression(arr) = &prop.value
        {
            if arr.elements.is_empty() {
                return String::new();
            }
            // Generate inject calls for each dependency
            let deps: Vec<String> = arr
                .elements
                .iter()
                .enumerate()
                .filter_map(|(index, el)| {
                    use oxc_ast::ast::ArrayExpressionElement;
                    let expr = match el {
                        ArrayExpressionElement::SpreadElement(_) => return None,
                        _ => el.to_expression(),
                    };
                    let span = expr.span();
                    let dep_source = &source[span.start as usize..span.end as usize];

                    // Check if it's an object with token/attribute/flags
                    if let Expression::ObjectExpression(dep_obj) = expr {
                        let token = get_property_source(dep_obj.as_ref(), "token", source);
                        let optional = get_bool_property(dep_obj.as_ref(), "optional");
                        let self_flag = get_bool_property(dep_obj.as_ref(), "self");
                        let skip_self = get_bool_property(dep_obj.as_ref(), "skipSelf");
                        let host = get_bool_property(dep_obj.as_ref(), "host");
                        let is_attribute =
                            get_bool_property(dep_obj.as_ref(), "attribute") == Some(true);

                        // @Attribute() injection: use token as the attribute name
                        if is_attribute {
                            if let Some(token) = token {
                                return Some(format!(
                                    "{ns}.\u{0275}\u{0275}injectAttribute({token})"
                                ));
                            }
                        }

                        if let Some(token) = token {
                            // token: null → unresolvable dependency
                            if is_property_null(dep_obj.as_ref(), "token") {
                                return Some(format!(
                                    "{ns}.\u{0275}\u{0275}invalidFactoryDep({index})"
                                ));
                            }

                            // Build inject flags
                            let mut flags = 0u32;
                            if optional == Some(true) {
                                flags |= 8; // InjectFlags.Optional
                            }
                            if self_flag == Some(true) {
                                flags |= 2; // InjectFlags.Self
                            }
                            if skip_self == Some(true) {
                                flags |= 4; // InjectFlags.SkipSelf
                            }
                            if host == Some(true) {
                                flags |= 1; // InjectFlags.Host
                            }
                            if is_pipe {
                                flags |= 16; // InjectFlags.ForPipe
                            }
                            if flags != 0 {
                                return Some(format!("{inject_fn}({token}, {flags})"));
                            }
                            return Some(format!("{inject_fn}({token})"));
                        }
                        if is_pipe {
                            Some(format!("{inject_fn}({dep_source}, 16)"))
                        } else {
                            Some(format!("{inject_fn}({dep_source})"))
                        }
                    } else if is_pipe {
                        Some(format!("{inject_fn}({dep_source}, 16)"))
                    } else {
                        Some(format!("{inject_fn}({dep_source})"))
                    }
                })
                .collect();
            return deps.join(", ");
        }
    }
    String::new()
}

/// Parse a CSS selector string into Angular's internal selector array format.
///
/// Angular represents selectors as nested arrays:
/// - `"app-root"` → `[["app-root"]]`
/// - `"[ngClass]"` → `[["", "ngClass", ""]]`
/// - `"[attr=value]"` → `[["", "attr", "value"]]`
/// - `"div[ngClass]"` → `[["div", "ngClass", ""]]`
/// - `"[a],[b]"` → `[["", "a", ""], ["", "b", ""]]`
/// - `".cls"` → `[["", 8, "cls"]]`
/// - `"ng-scrollbar:not([externalViewport])"` → `[["ng-scrollbar", 3, "externalViewport", ""]]`
fn parse_selector(selector: &str) -> String {
    let r3_selectors = parse_selector_to_r3_selector(selector);
    let selector_strs: Vec<String> = r3_selectors
        .iter()
        .map(|elements| {
            let parts: Vec<String> = elements
                .iter()
                .map(|el| match el {
                    R3SelectorElement::String(s) => escape_string_for_linker(s),
                    R3SelectorElement::Flag(f) => f.to_string(),
                })
                .collect();
            format!("[{}]", parts.join(", "))
        })
        .collect();
    format!("[{}]", selector_strs.join(", "))
}

/// Build the `hostAttrs` flat array from the partial declaration's `host` object.
///
/// The `host` object in partial declarations has sub-properties:
/// - `attributes`: `{ "role": "tree", "tabindex": "-1" }` → `["role", "tree", "tabindex", "-1"]`
/// - `classAttribute`: `"cdk-tree"` → `[1, "cdk-tree"]` (1 = AttributeMarker.Classes)
/// - `styleAttribute`: `"display: block"` → `[2, "display", "block"]` (2 = AttributeMarker.Styles)
///
/// Properties and listeners go into `hostBindings`, not `hostAttrs`, and so do
/// `animate.*` attributes (see [`host_animation_attribute`]).
fn build_host_attrs(
    host_obj: &ObjectExpression<'_>,
    source: &str,
    angular_version: Option<AngularVersion>,
) -> String {
    let mut attrs: Vec<String> = Vec::new();

    // Static attributes: { "role": "tree", "tabindex": "-1" }
    if let Some(attr_obj) = get_object_property(host_obj, "attributes") {
        for prop in &attr_obj.properties {
            if let ObjectPropertyKind::ObjectProperty(p) = prop {
                if host_animation_attribute(p, angular_version).is_some() {
                    continue;
                }
                let key = match &p.key {
                    // Angular's linker reads the map with `AstObject.toLiteral`
                    // (linker/src/ast/ast_value.ts), which assigns into a plain
                    // `{}`: a `__proto__` key is lost there.
                    PropertyKey::StaticIdentifier(ident) if ident.name == "__proto__" => continue,
                    PropertyKey::StaticStringLiteral(s) | PropertyKey::StringLiteral(s)
                        if s.value.as_str() == Some("__proto__") =>
                    {
                        continue;
                    }
                    PropertyKey::StaticIdentifier(ident) => escape_string_for_linker(&ident.name),
                    // A lone surrogate (`'\uD800'`) has no `&str`: keep the key
                    // as written.
                    PropertyKey::StaticStringLiteral(s) | PropertyKey::StringLiteral(s) => {
                        match s.value.as_str() {
                            Some(key) => escape_string_for_linker(key),
                            None => source[s.span.start as usize..s.span.end as usize].to_string(),
                        }
                    }
                    _ => continue,
                };
                // Static strings (including template literals a bundler may have
                // emitted) are emitted cooked and quoted like Angular's output.
                // Angular's linker copies the value node as is (`getOpaque()`),
                // so a value with text outside ASCII keeps its source text.
                let value = as_static_string(&p.value).filter(|s| s.is_ascii()).map_or_else(
                    || {
                        let span = p.value.span();
                        source[span.start as usize..span.end as usize].to_string()
                    },
                    escape_string_for_linker,
                );
                attrs.push(key);
                attrs.push(value);
            }
        }
    }

    // Class attribute: "cdk-tree" → [1, "cdk-tree"]
    // AttributeMarker.Classes = 1
    if let Some(class_attr) = get_string_property(host_obj, "classAttribute") {
        // Split classes and add each separately
        attrs.push("1".to_string()); // AttributeMarker.Classes
        for class in class_attr.split_whitespace() {
            attrs.push(escape_string_for_linker(class));
        }
    }

    // Style attribute: "display: block" → [2, "display", "block"]
    // AttributeMarker.Styles = 2
    if let Some(style_attr) = get_string_property(host_obj, "styleAttribute") {
        attrs.push("2".to_string()); // AttributeMarker.Styles
        // Parse like the template pipeline's `parse_extracted_styles` phase, which
        // skips `;` and `:` inside quotes and parentheses (`url('a;b')`).
        for (prop, val) in parse_style_string(style_attr) {
            attrs.push(escape_string_for_linker(&prop));
            attrs.push(escape_string_for_linker(&val));
        }
    }

    attrs.join(", ")
}

/// Get the factory target from metadata.
fn get_factory_target(obj: &ObjectExpression<'_>, source: &str) -> &'static str {
    if let Some(target_src) = get_property_source(obj, "target", source) {
        if target_src.contains("Pipe") {
            return "Pipe";
        }
        if target_src.contains("Directive") || target_src.contains("Component") {
            return "Directive";
        }
        if target_src.contains("NgModule") {
            return "NgModule";
        }
    }
    "Injectable"
}

/// Link a single ɵɵngDeclare* call, generating the definition and the
/// statements its constants and child template functions need, with `pool`.
/// What keeps it from linking and should fail the build goes to `errors`.
#[expect(clippy::too_many_arguments)]
fn link_declaration<'a>(
    name: &str,
    call: &CallExpression<'_>,
    source: &str,
    filename: &str,
    options: &LinkOptions,
    allocator: &'a Allocator,
    pool: &mut LinkPool<'a>,
    errors: &mut Vec<OxcDiagnostic>,
) -> Option<(String, String)> {
    let meta = get_metadata_object(call)?;
    let ns = get_ng_import_namespace(call);
    let type_name = get_property_source(meta, "type", source)?;

    let replacement = match name {
        DECLARE_FACTORY => link_factory(meta, source, ns, type_name),
        DECLARE_INJECTABLE => link_injectable(meta, source, ns, type_name),
        DECLARE_SERVICE => link_service(meta, source, ns, type_name),
        DECLARE_INJECTOR => link_injector(meta, source, ns, type_name),
        DECLARE_NG_MODULE => link_ng_module(meta, source, ns, type_name),
        DECLARE_PIPE => link_pipe(meta, source, ns, type_name),
        DECLARE_CLASS_METADATA => link_class_metadata(meta, source, ns, type_name),
        DECLARE_CLASS_METADATA_ASYNC => link_class_metadata_async(meta, source, ns, type_name),
        DECLARE_DIRECTIVE => {
            if let Some(error) = host_errors(meta, source, filename, options) {
                errors.push(error);
                return None;
            }
            return link_directive(
                meta, source, filename, ns, type_name, options, allocator, pool, errors,
            );
        }
        DECLARE_COMPONENT => {
            if let Some(error) = host_errors(meta, source, filename, options) {
                errors.push(error);
                return None;
            }
            return link_component(
                meta, source, filename, ns, type_name, options, allocator, pool, errors,
            );
        }
        _ => return None,
    };

    Some((replacement?, String::new()))
}

/// Link ɵɵngDeclareFactory → factory function.
fn link_factory(
    meta: &ObjectExpression<'_>,
    source: &str,
    ns: &str,
    type_name: &str,
) -> Option<String> {
    let target = get_factory_target(meta, source);

    // Check if deps are specified and not null.
    // `deps: null` means "inherit from parent" → use ɵɵgetInheritedFactory
    // `deps: 'invalid'` means unresolvable params → use ɵɵinvalidFactory
    // `deps: [...]` means explicit dependencies → generate inject calls
    let has_deps = has_property(meta, "deps")
        && !is_property_null(meta, "deps")
        && !is_property_string(meta, "deps", "invalid");
    let is_invalid_deps = is_property_string(meta, "deps", "invalid");

    if is_invalid_deps {
        return Some(format!(
            "function {type_name}_Factory(__ngFactoryType__) {{\n\
            {ns}.\u{0275}\u{0275}invalidFactory();\n\
            }}"
        ));
    } else if has_deps {
        let deps = extract_deps_source(meta, source, ns, target);
        Some(format!(
            "function {type_name}_Factory(__ngFactoryType__) {{\n\
            return new (__ngFactoryType__ || {type_name})({deps});\n\
            }}"
        ))
    } else {
        // Inherited factory (no constructor) - use getInheritedFactory
        Some(format!(
            "/*@__PURE__*/ (() => {{\n\
            let \u{0275}{type_name}_BaseFactory;\n\
            return function {type_name}_Factory(__ngFactoryType__) {{\n\
              return (\u{0275}{type_name}_BaseFactory || (\u{0275}{type_name}_BaseFactory = {ns}.\u{0275}\u{0275}getInheritedFactory({type_name})))(__ngFactoryType__ || {type_name});\n\
            }};\n\
            }})()"
        ))
    }
}

/// Parenthesize source that will be the object of a property access, as TS's
/// `parenthesizeLeftSideOfAccess` does when Angular's linker builds
/// `useClass.ɵfac`. Without it, `flag ? A : B` would read `B.ɵfac` alone and
/// `Maybe?.cls` would pull `.ɵfac` into its optional chain.
fn parenthesize_left_side_of_access(source: &str) -> Cow<'_, str> {
    let allocator = Allocator::default();
    let is_optional_chain = Parser::new(&allocator, source, SourceType::mjs())
        .parse_expression()
        .is_ok_and(|expr| matches!(expr, Expression::ChainExpression(_)));
    if is_optional_chain || !is_left_hand_side_source(source) {
        Cow::Owned(format!("({source})"))
    } else {
        Cow::Borrowed(source)
    }
}

/// Generate the conditional factory pattern used by Angular for injectable linking.
/// `ctor_type` is used in the if-branch: `new (ctor_type)()`.
/// `non_ctor_expr` is used in the else-branch.
fn format_conditional_factory(type_name: &str, ctor_type: &str, non_ctor_expr: &str) -> String {
    format!(
        "function {type_name}_Factory(__ngFactoryType__) {{ let __ngConditionalFactory__ = null; if (__ngFactoryType__) {{ __ngConditionalFactory__ = new ({ctor_type})(); }} else {{ __ngConditionalFactory__ = {non_ctor_expr}; }} return __ngConditionalFactory__; }}"
    )
}

/// Link ɵɵngDeclareInjectable → ɵɵdefineInjectable.
///
/// For `useClass` and `useFactory` with deps, we generate a wrapper factory that calls
/// `ɵɵinject()` inside the factory body (deferred), not in a `deps` array (eager).
/// Eager inject calls would fail with NG0203 during static class initialization.
///
/// Aligns with TS linker's `PartialInjectableLinkerVersion1`: unwraps `forwardRef()` on
/// `providedIn`, `useClass`, `useExisting`, and `useValue` (but NOT `useFactory`).
fn link_injectable(
    meta: &ObjectExpression<'_>,
    source: &str,
    ns: &str,
    type_name: &str,
) -> Option<String> {
    // Unwrap forwardRef on providedIn (TS linker: extractForwardRef(metaObj.getValue('providedIn')))
    let provided_in = get_property_source_unwrapping_forward_ref(meta, "providedIn", source);
    // Angular omits providedIn when null; only include when explicitly set to a non-null value
    let provided_in_suffix = match provided_in {
        Some(("null", _)) | None => String::new(),
        Some((val, _)) => format!(", providedIn: {val}"),
    };

    // Check for useClass, useFactory, useExisting, useValue
    // Unwrap forwardRef on useClass (TS linker: extractForwardRef(metaObj.getValue('useClass')))
    if let Some((use_class, _)) =
        get_property_source_unwrapping_forward_ref(meta, "useClass", source)
    {
        if has_property(meta, "deps") {
            // Case 5: useClass with deps — delegated conditional factory
            let deps = extract_deps_source(meta, source, ns, "Injectable");
            let non_ctor_expr = format!("new ({use_class})({deps})");
            let factory =
                format_conditional_factory(type_name, "__ngFactoryType__", &non_ctor_expr);
            return Some(format!(
                "/*@__PURE__*/ {ns}.\u{0275}\u{0275}defineInjectable({{ token: {type_name}, factory: {factory}{provided_in_suffix} }})"
            ));
        }
        // useClass without deps: delegate to useClass's own factory
        if use_class != type_name {
            // Case 7: useClass !== type without deps
            let use_class = parenthesize_left_side_of_access(use_class);
            return Some(format!(
                "/*@__PURE__*/ {ns}.\u{0275}\u{0275}defineInjectable({{ token: {type_name}, factory: function {type_name}_Factory(__ngFactoryType__) {{ return {use_class}.\u{0275}fac(__ngFactoryType__); }}{provided_in_suffix} }})"
            ));
        }
        // Case 6: useClass === type without deps — simple factory with __ngFactoryType__ fallback
        return Some(format!(
            "/*@__PURE__*/ {ns}.\u{0275}\u{0275}defineInjectable({{ token: {type_name}, factory: function {type_name}_Factory(__ngFactoryType__) {{ return new (__ngFactoryType__ || {type_name})(); }}{provided_in_suffix} }})"
        ));
    }

    // useFactory: NOT unwrapped (TS linker: metaObj.getOpaque('useFactory'))
    if let Some(use_factory) = get_property_source(meta, "useFactory", source) {
        if has_property(meta, "deps") {
            // Case 4: useFactory with deps — delegated conditional factory
            let deps = extract_deps_source(meta, source, ns, "Injectable");
            let non_ctor_expr = format!("({use_factory})({deps})");
            let factory =
                format_conditional_factory(type_name, "__ngFactoryType__", &non_ctor_expr);
            return Some(format!(
                "/*@__PURE__*/ {ns}.\u{0275}\u{0275}defineInjectable({{ token: {type_name}, factory: {factory}{provided_in_suffix} }})"
            ));
        }
        // Case 3: useFactory without deps — wrap in arrow function
        return Some(format!(
            "/*@__PURE__*/ {ns}.\u{0275}\u{0275}defineInjectable({{ token: {type_name}, factory: () => ({use_factory})(){provided_in_suffix} }})"
        ));
    }

    // Unwrap forwardRef on useExisting (TS linker: extractForwardRef(metaObj.getValue('useExisting')))
    if let Some((use_existing, _)) =
        get_property_source_unwrapping_forward_ref(meta, "useExisting", source)
    {
        // Case 2: useExisting — expression conditional factory
        let non_ctor_expr = format!("{ns}.\u{0275}\u{0275}inject({use_existing})");
        let ctor_type = format!("__ngFactoryType__ || {type_name}");
        let factory = format_conditional_factory(type_name, &ctor_type, &non_ctor_expr);
        return Some(format!(
            "/*@__PURE__*/ {ns}.\u{0275}\u{0275}defineInjectable({{ token: {type_name}, factory: {factory}{provided_in_suffix} }})"
        ));
    }

    // Unwrap forwardRef on useValue (TS linker: extractForwardRef(metaObj.getValue('useValue')))
    if let Some((use_value, _)) =
        get_property_source_unwrapping_forward_ref(meta, "useValue", source)
    {
        // Case 1: useValue — expression conditional factory
        let ctor_type = format!("__ngFactoryType__ || {type_name}");
        let factory = format_conditional_factory(type_name, &ctor_type, use_value);
        return Some(format!(
            "/*@__PURE__*/ {ns}.\u{0275}\u{0275}defineInjectable({{ token: {type_name}, factory: {factory}{provided_in_suffix} }})"
        ));
    }

    // Default: use the class factory
    Some(format!(
        "/*@__PURE__*/ {ns}.\u{0275}\u{0275}defineInjectable({{ token: {type_name}, factory: {type_name}.\u{0275}fac{provided_in_suffix} }})"
    ))
}

/// Link ɵɵngDeclareService → ɵɵdefineService.
///
/// `@Service` (Angular v22+) ships partial `ɵɵngDeclareService` declarations in
/// precompiled libraries (e.g. `@angular/common`'s `NgLocalization`). Mirrors the
/// TS linker's `PartialServiceLinkerVersion1` + `compileService`:
///
/// - No `factory` field → delegate to the class factory: `{Type}.ɵfac`.
/// - `factory` field → wrap in an arrow that calls it: `() => (factory)()`.
/// - `autoProvided: false` is the only `autoProvided` value ever emitted (the
///   partial compiler omits it otherwise).
fn link_service(
    meta: &ObjectExpression<'_>,
    source: &str,
    ns: &str,
    type_name: &str,
) -> Option<String> {
    let factory = match get_property_source(meta, "factory", source) {
        // `factory: () => (userFactory)()` — wrap the supplied factory.
        Some(user_factory) => format!("() => ({user_factory})()"),
        // No factory supplied — delegate to the class's own ɵfac.
        None => format!("{type_name}.\u{0275}fac"),
    };

    // Only `autoProvided: false` is ever present in the declaration.
    let auto_provided_suffix =
        if is_property_false(meta, "autoProvided") { ", autoProvided: false" } else { "" };

    Some(format!(
        "/*@__PURE__*/ {ns}.\u{0275}\u{0275}defineService({{ token: {type_name}, factory: {factory}{auto_provided_suffix} }})"
    ))
}

/// Link ɵɵngDeclareInjector → ɵɵdefineInjector.
fn link_injector(
    meta: &ObjectExpression<'_>,
    source: &str,
    ns: &str,
    _type_name: &str,
) -> Option<String> {
    let mut parts = vec![];

    if let Some(providers) = get_property_source(meta, "providers", source) {
        parts.push(format!("providers: {providers}"));
    }
    if let Some(imports) = get_property_source(meta, "imports", source) {
        parts.push(format!("imports: {imports}"));
    }

    Some(format!("/*@__PURE__*/ {ns}.\u{0275}\u{0275}defineInjector({{ {} }})", parts.join(", ")))
}

/// Link ɵɵngDeclareNgModule → ɵɵdefineNgModule.
///
/// Aligns with Angular TS linker's `PartialNgModuleLinkerVersion1` and `compileNgModule`.
/// The OXC linker always emits inline scope (equivalent to `selectorScopeMode: Inline`)
/// since it operates on FESM bundles without full AOT scope resolution context.
///
/// declarations, imports and exports are always `() => [...]`. bootstrap is too when any
/// of the four is wrapped in a function (forward declaration), matching the TS
/// compiler's `containsForwardDecls` behavior.
fn link_ng_module(
    meta: &ObjectExpression<'_>,
    source: &str,
    ns: &str,
    type_name: &str,
) -> Option<String> {
    let mut parts = vec![format!("type: {type_name}")];

    // Check if any array property uses a function wrapper (forward declaration).
    // Per TS linker: if ANY uses forward declarations, ALL arrays must be wrapped.
    let contains_forward_decls = is_function_wrapped_property(meta, "bootstrap")
        || is_function_wrapped_property(meta, "declarations")
        || is_function_wrapped_property(meta, "imports")
        || is_function_wrapped_property(meta, "exports");

    // The list `name` is, unwrapping a function. A function returning it,
    // `() => [...]`, as Angular writes forward declarations, when `lazy`.
    let list = |name: &str, lazy: bool| {
        let expr = get_property_expression(meta, name)?;
        let list = extract_function_return(expr).unwrap_or(expr);
        let span = list.span();
        let list_source = &source[span.start as usize..span.end as usize];
        Some(match list {
            _ if !lazy => list_source.to_string(),
            // Not a block, nor the arrow's last argument.
            Expression::ObjectExpression(_) | Expression::SequenceExpression(_) => {
                format!("() => ({list_source})")
            }
            _ => format!("() => {list_source}"),
        })
    };

    // Bootstrap is always emitted inline (not affected by selectorScopeMode).
    if let Some(bootstrap) = list("bootstrap", contains_forward_decls) {
        parts.push(format!("bootstrap: {bootstrap}"));
    }

    // declarations, imports, and exports must be included so Angular's runtime DepsTracker
    // can resolve which pipes/directives an NgModule provides to standalone components.
    // Without these, getNgModuleDef(type).exports is empty → NG0302/NG0303 errors.
    // Angular's linker (without JIT) leaves them out, as ngtsc lists what a component
    // uses itself. They are read lazily: in an import cycle with a file that declares
    // one of the classes, this file can run before that class exists.
    for field in ["declarations", "imports", "exports"] {
        if let Some(list) = list(field, true) {
            parts.push(format!("{field}: {list}"));
        }
    }
    if let Some(schemas) = get_property_source(meta, "schemas", source) {
        parts.push(format!("schemas: {schemas}"));
    }
    let id_source = get_property_source(meta, "id", source);
    if let Some(id) = id_source {
        parts.push(format!("id: {id}"));
    }

    let define_call =
        format!("/*@__PURE__*/ {ns}.\u{0275}\u{0275}defineNgModule({{ {} }})", parts.join(", "));
    if let Some(id) = id_source {
        Some(format!(
            "(() => {{ {ns}.\u{0275}\u{0275}registerNgModuleType({type_name}, {id}); return {define_call}; }})()"
        ))
    } else {
        Some(define_call)
    }
}

/// Link ɵɵngDeclarePipe → ɵɵdefinePipe.
fn link_pipe(
    meta: &ObjectExpression<'_>,
    source: &str,
    ns: &str,
    type_name: &str,
) -> Option<String> {
    let pipe_name = escape_string_for_linker(get_string_property(meta, "name")?);
    // Angular emits `pure` as a new literal (`o.literal(meta.pure)`), so a
    // minified `!1` comes out as `false`. A value that isn't a boolean is
    // copied as written.
    let pure = get_bool_property(meta, "pure")
        .map(|pure| if pure { "true" } else { "false" })
        .or_else(|| get_property_source(meta, "pure", source))
        .unwrap_or("true");
    let standalone = get_bool_property(meta, "isStandalone")
        .unwrap_or_else(|| get_default_standalone_value(meta));

    let standalone_part =
        if standalone { String::new() } else { ", standalone: false".to_string() };

    Some(format!(
        "/*@__PURE__*/ {ns}.\u{0275}\u{0275}definePipe({{ name: {pipe_name}, type: {type_name}, pure: {pure}{standalone_part} }})"
    ))
}

/// Link ɵɵngDeclareClassMetadata → ɵɵsetClassMetadata.
fn link_class_metadata(
    meta: &ObjectExpression<'_>,
    source: &str,
    ns: &str,
    type_name: &str,
) -> Option<String> {
    let decorators = get_property_source(meta, "decorators", source).unwrap_or("[]");
    let ctor_params = get_property_source(meta, "ctorParameters", source);
    let prop_decorators = get_property_source(meta, "propDecorators", source);

    let ctor_str = ctor_params.unwrap_or("null");
    let prop_str = prop_decorators.unwrap_or("null");

    Some(format!(
        "(() => {{ (typeof ngDevMode === \"undefined\" || ngDevMode) && {ns}.\u{0275}setClassMetadata({type_name}, {decorators}, {ctor_str}, {prop_str}); }})()"
    ))
}

/// Link ɵɵngDeclareClassMetadataAsync → ɵɵsetClassMetadataAsync.
fn link_class_metadata_async(
    meta: &ObjectExpression<'_>,
    source: &str,
    ns: &str,
    type_name: &str,
) -> Option<String> {
    let resolver_fn = get_property_source(meta, "resolveDeferredDeps", source)?;

    // Extract the resolveMetadata arrow function to get:
    // 1. Parameter names for the inner callback
    // 2. The inner object expression containing decorators/ctorParameters/propDecorators
    let resolve_metadata_arrow =
        get_property_expression(meta, "resolveMetadata").and_then(|expr| match expr {
            Expression::ArrowFunctionExpression(arrow) => Some(arrow.as_ref()),
            _ => None,
        });

    // Extract parameter names from the arrow function
    let param_names: Vec<&str> = resolve_metadata_arrow
        .map(|arrow| {
            arrow
                .params
                .items
                .iter()
                .filter_map(|param| match &param.pattern {
                    BindingPattern::BindingIdentifier(ident) => Some(ident.name.as_str()),
                    _ => None,
                })
                .collect()
        })
        .unwrap_or_default();

    // Extract the inner object expression from the arrow body.
    // The arrow has an expression body: (params) => ({...})
    // The expression may be wrapped in a ParenthesizedExpression.
    let inner_obj: Option<&ObjectExpression<'_>> = resolve_metadata_arrow.and_then(|arrow| {
        let mut expr = arrow.get_expression()?;
        // Unwrap parenthesized expression if present: ({...})
        while let Expression::ParenthesizedExpression(paren) = expr {
            expr = &paren.expression;
        }
        if let Expression::ObjectExpression(obj) = expr {
            return Some(obj.as_ref());
        }
        None
    });

    // Read decorators/ctorParameters/propDecorators from the inner object if available,
    // otherwise fall back to top-level (for backwards compatibility)
    let source_obj = inner_obj.unwrap_or(meta);
    let decorators = get_property_source(source_obj, "decorators", source).unwrap_or("[]");
    let ctor_params = get_property_source(source_obj, "ctorParameters", source);
    let prop_decorators = get_property_source(source_obj, "propDecorators", source);

    let ctor_str = ctor_params.unwrap_or("null");
    let prop_str = prop_decorators.unwrap_or("null");

    let params_str = param_names.join(", ");

    Some(format!(
        "(() => {{ (typeof ngDevMode === \"undefined\" || ngDevMode) && {ns}.\u{0275}setClassMetadataAsync({type_name}, {resolver_fn}, ({params_str}) => {{ {ns}.\u{0275}setClassMetadata({type_name}, {decorators}, {ctor_str}, {prop_str}); }}); }})()"
    ))
}

/// Convert inputs from declaration format to definition format.
///
/// Declaration format (`ɵɵngDeclareDirective`):
///   - `propertyName: "publicName"` (simple)
///   - `propertyName: ["publicName", "classPropertyName"]` (aliased)
///   - `propertyName: ["publicName", "classPropertyName", transformFn]` (aliased with transform)
///   - `propertyName: { classPropertyName: "...", publicName: "...", isRequired: bool,
///      isSignal: bool, transformFunction: expr }` (Angular 16+ object format)
///
/// Definition format (`ɵɵdefineDirective`):
///   - `propertyName: "publicName"` (simple, same as declaration)
///   - `propertyName: [InputFlags, "publicName", "declaredName", transform?]` (array format)
///
/// InputFlags: None=0, SignalBased=1, HasDecoratorInputTransform=2
fn convert_inputs_to_definition_format(inputs_obj: &ObjectExpression<'_>, source: &str) -> String {
    let mut entries: Vec<String> = Vec::new();

    for prop in &inputs_obj.properties {
        let ObjectPropertyKind::ObjectProperty(p) = prop else { continue };

        // The key for the output object, and the key as a string literal (the
        // public and declared name when the object form leaves them out).
        let (quoted_key, key_literal) = match &p.key {
            PropertyKey::StaticIdentifier(ident) => {
                (quote_key(&ident.name), escape_string_for_linker(&ident.name))
            }
            PropertyKey::StaticStringLiteral(s) | PropertyKey::StringLiteral(s) => {
                match s.value.as_str() {
                    Some(key) => (quote_key(key), escape_string_for_linker(key)),
                    // A lone surrogate (`'\uD800'`) has no `&str`: use the key as written.
                    None => {
                        let key = source[s.span.start as usize..s.span.end as usize].to_string();
                        (key.clone(), key)
                    }
                }
            }
            _ => {
                // Fallback: use source text
                let span = p.span();
                entries.push(source[span.start as usize..span.end as usize].to_string());
                continue;
            }
        };

        // Simple string: propertyName: "publicName" → keep as is. The value may
        // arrive as a template literal when a bundler rewrote the string.
        if let Some(public_name) = static_string_literal(&p.value, source) {
            entries.push(format!("{quoted_key}: {public_name}"));
            continue;
        }

        match &p.value {
            // Array: check if it's declaration format [publicName, classPropertyName]
            // and convert to definition format [InputFlags, publicName, classPropertyName]
            Expression::ArrayExpression(arr) => {
                let val = &source[p.value.span().start as usize..p.value.span().end as usize];
                let first_is_string = arr
                    .elements
                    .first()
                    .and_then(ArrayExpressionElement::as_expression)
                    .and_then(|first| static_string_literal(first, source))
                    .is_some();

                if !first_is_string {
                    // Already in definition format or unknown, keep as is.
                    entries.push(format!("{quoted_key}: {val}"));
                    continue;
                }

                let arr_source = &source[arr.span.start as usize + 1..arr.span.end as usize - 1];
                // The names as new literals, like the Angular linker reads them
                // (`getString()`), so an escape comes out as raw text; the
                // transform function stays as written.
                let names = || -> Option<String> {
                    let mut parts = Vec::with_capacity(arr.elements.len());
                    for (i, element) in arr.elements.iter().enumerate() {
                        let element = element.as_expression()?;
                        parts.push(if i < 2 {
                            static_string_literal(element, source)?
                        } else {
                            let span = element.span();
                            source[span.start as usize..span.end as usize].to_string()
                        });
                    }
                    Some(parts.join(", "))
                };
                match arr.elements.len() {
                    // Declaration format: ["publicName", "classPropertyName"]
                    // Convert to: [0, "publicName", "classPropertyName"]
                    2 => entries.push(format!(
                        "{quoted_key}: [0, {}]",
                        names().as_deref().unwrap_or(arr_source)
                    )),
                    // Since Angular 16.1, support multi-directive inputs, so we need to convert to the definition format.
                    // Declaration format: ["publicName", "classPropertyName", transformFn]
                    // Convert to: [2, "publicName", "classPropertyName", transformFn]
                    3 => entries.push(format!(
                        "{quoted_key}: [2, {}]",
                        names().as_deref().unwrap_or(arr_source)
                    )),
                    // 4+ elements likely already in definition format, keep as is.
                    _ => entries.push(format!("{quoted_key}: {val}")),
                }
            }
            // Object: Angular 16+ format with classPropertyName, publicName, isRequired, etc.
            Expression::ObjectExpression(obj) => {
                // `get_string_property`, as a string literal.
                let name_literal = |name: &str| {
                    obj.properties.iter().find_map(|prop| match prop {
                        ObjectPropertyKind::ObjectProperty(prop)
                            if matches!(&prop.key, PropertyKey::StaticIdentifier(ident) if ident.name == name) =>
                        {
                            static_string_literal(&prop.value, source)
                        }
                        _ => None,
                    })
                };
                let public_name = name_literal("publicName").unwrap_or_else(|| key_literal.clone());
                let declared_name =
                    name_literal("classPropertyName").unwrap_or_else(|| key_literal.clone());
                let is_signal = get_bool_property(obj, "isSignal").unwrap_or(false);
                let is_required = get_bool_property(obj, "isRequired").unwrap_or(false);
                // Angular emits `transformFunction: null` for signal inputs without
                // transforms. Filter out "null" to avoid setting HasDecoratorInputTransform.
                let transform =
                    get_property_source(obj, "transformFunction", source).filter(|v| *v != "null");

                let mut flags = 0u32;
                if is_signal {
                    flags |= 1; // InputFlags.SignalBased
                }
                if transform.is_some() {
                    flags |= 2; // InputFlags.HasDecoratorInputTransform
                }
                // isRequired is expressed via InputFlags.SignalBased for signal inputs
                // and is checked separately for non-signal inputs
                let _ = is_required;

                if flags == 0 && transform.is_none() && public_name == declared_name {
                    // Simple case: no flags, no transform, names match
                    entries.push(format!("{quoted_key}: {public_name}"));
                } else if let Some(transform_fn) = transform {
                    entries.push(format!(
                        "{quoted_key}: [{flags}, {public_name}, {declared_name}, {transform_fn}]"
                    ));
                } else {
                    entries
                        .push(format!("{quoted_key}: [{flags}, {public_name}, {declared_name}]"));
                }
            }
            // Unknown format, keep as is
            _ => {
                let val = &source[p.value.span().start as usize..p.value.span().end as usize];
                entries.push(format!("{quoted_key}: {val}"));
            }
        }
    }

    format!("{{ {} }}", entries.join(", "))
}

/// A directive's `outputs` for the definition. The Angular linker reads each
/// public name as a string (`toLiteral(value => value.getString())`) and
/// prints it as a new literal, so an escape in the declaration (`"öut"`)
/// comes out as raw text (`"öut"`). An entry that isn't a key with a static
/// string keeps the whole object as written.
fn link_outputs(meta: &ObjectExpression<'_>, source: &str) -> Option<String> {
    let as_written = get_property_source(meta, "outputs", source)?;
    let Some(outputs) = get_object_property(meta, "outputs") else {
        return Some(as_written.to_string());
    };
    if outputs.properties.is_empty() {
        return Some(as_written.to_string());
    }
    let mut entries = Vec::with_capacity(outputs.properties.len());
    for prop in &outputs.properties {
        let ObjectPropertyKind::ObjectProperty(p) = prop else {
            return Some(as_written.to_string());
        };
        let key = match &p.key {
            PropertyKey::StaticIdentifier(ident) => quote_key(&ident.name),
            PropertyKey::StaticStringLiteral(s) | PropertyKey::StringLiteral(s) => {
                match s.value.as_str() {
                    Some(key) => quote_key(key),
                    None => return Some(as_written.to_string()),
                }
            }
            _ => return Some(as_written.to_string()),
        };
        let Some(value) = static_string_literal(&p.value, source) else {
            return Some(as_written.to_string());
        };
        entries.push(format!("{key}: {value}"));
    }
    Some(format!("{{ {} }}", entries.join(", ")))
}

/// A directive's `exportAs` for the definition: each name read as a string and
/// printed as a new literal, as the Angular linker does
/// (`getArray('exportAs').map(entry => entry.getString())`).
fn link_export_as(meta: &ObjectExpression<'_>, source: &str) -> Option<String> {
    let as_written = get_property_source(meta, "exportAs", source)?;
    let Some(names) = get_array_property(meta, "exportAs") else {
        return Some(as_written.to_string());
    };
    let names: Option<Vec<String>> = names
        .elements
        .iter()
        .map(|element| static_string_literal(element.as_expression()?, source))
        .collect();
    Some(names.map_or_else(|| as_written.to_string(), |names| format!("[{}]", names.join(", "))))
}

/// Link ɵɵngDeclareDirective → ɵɵdefineDirective.
#[expect(clippy::too_many_arguments)]
fn link_directive<'a>(
    meta: &ObjectExpression<'_>,
    source: &str,
    filename: &str,
    ns: &str,
    type_name: &str,
    options: &LinkOptions,
    allocator: &'a Allocator,
    pool: &mut LinkPool<'a>,
    errors: &mut Vec<OxcDiagnostic>,
) -> Option<(String, String)> {
    let mut parts = vec![format!("type: {type_name}")];

    if let Some(selector) = get_string_property(meta, "selector") {
        parts.push(format!("selectors: {}", parse_selector(selector)));
    }

    // Content queries, then view queries — pooled before the host bindings
    let LinkedQueries { content_queries, view_query, mut declarations_js } =
        link_queries(allocator, pool, meta, source, ns, type_name, options.angular_version);
    if let Some(cq_fn) = content_queries {
        parts.push(format!("contentQueries: {cq_fn}"));
    }
    if let Some(vq_fn) = view_query {
        parts.push(format!("viewQuery: {vq_fn}"));
    }

    if let Some(inputs_obj) = get_object_property(meta, "inputs") {
        let converted = convert_inputs_to_definition_format(inputs_obj, source);
        parts.push(format!("inputs: {converted}"));
    }
    if let Some(outputs) = link_outputs(meta, source) {
        parts.push(format!("outputs: {outputs}"));
    }
    if let Some(export_as) = link_export_as(meta, source) {
        parts.push(format!("exportAs: {export_as}"));
    }
    let standalone = get_bool_property(meta, "isStandalone")
        .unwrap_or_else(|| get_default_standalone_value(meta));
    if !standalone {
        parts.push("standalone: false".to_string());
    }

    if get_bool_property(meta, "isSignal") == Some(true) {
        parts.push("signals: true".to_string());
    }

    if let Some(features) = build_features(meta, source, ns, options.angular_version, false) {
        parts.push(format!("features: {features}"));
    }

    // Host bindings (hostAttrs, hostVars, hostBindings)
    if let Some(host_obj) = get_object_property(meta, "host") {
        // Static attributes → hostAttrs
        let host_attrs = build_host_attrs(host_obj, source, options.angular_version);
        if !host_attrs.is_empty() {
            parts.push(format!("hostAttrs: [{host_attrs}]"));
        }

        // Dynamic bindings → hostVars + hostBindings function
        let host_input = extract_host_metadata_input(host_obj, options.angular_version);
        let selector = get_string_property(meta, "selector");
        if let Some(host_output) = crate::component::compile_host_bindings_for_linker(
            allocator,
            &host_input,
            type_name,
            selector,
            pool.next_index,
            &mut pool.shared,
            ns,
            options.angular_version,
            uses_legacy_optional_chaining(meta, options.angular_version),
        ) {
            if !host_output.errors.is_empty() {
                errors.push(host_pipeline_error(&host_output.errors, meta, source, filename));
                return None;
            }
            pool.next_index = host_output.next_pool_index;
            if host_output.host_vars > 0 {
                parts.push(format!("hostVars: {}", host_output.host_vars));
            }
            parts.push(format!("hostBindings: {}", host_output.fn_js));
            declarations_js.push_str(&host_output.declarations_js);
        }
    }

    let define_call =
        format!("/*@__PURE__*/ {ns}.\u{0275}\u{0275}defineDirective({{ {} }})", parts.join(", "));
    Some((define_call, declarations_js))
}

/// Extract an array expression property value from an object expression.
fn get_array_property<'a>(
    obj: &'a ObjectExpression<'a>,
    name: &str,
) -> Option<&'a oxc_ast::ast::ArrayExpression<'a>> {
    for prop in &obj.properties {
        if let ObjectPropertyKind::ObjectProperty(prop) = prop
            && matches!(&prop.key, PropertyKey::StaticIdentifier(ident) if ident.name == name)
            && let Expression::ArrayExpression(arr) = &prop.value
        {
            return Some(arr.as_ref());
        }
    }
    None
}

/// Extract dependency type references from the `dependencies` array in component metadata.
///
/// In partial declarations, dependencies look like:
/// ```javascript
/// dependencies: [{ kind: "directive", type: RouterOutlet, selector: "...", ... }]
/// ```
/// Extract host properties and listeners from the `host` metadata object into a
/// `HostMetadataInput` for compilation through the full Angular expression parser.
///
/// The partial declaration format stores host bindings as:
/// ```javascript
/// host: {
///   properties: { "id": "this.dirId", "attr.aria-disabled": "disabled" },
///   listeners: { "click": "onClick($event)" }
/// }
/// ```
///
/// The keys are the bare names ngtsc's `parseHostBindings` stores, without the
/// `[…]` / `(…)` of the `host:` key. `HostMetadataInput` takes `host:` keys, and
/// the host binding compiler strips one pair of brackets from them, so each key
/// is wrapped back: a name that itself starts and ends with brackets
/// (`"[y]"` from `'[[y]]'`) then keeps them, as with Angular's linker.
///
/// The values are Angular template expression strings that must be compiled through
/// the Angular expression parser (not simple string interpolation).
fn extract_host_metadata_input(
    host_obj: &ObjectExpression<'_>,
    angular_version: Option<AngularVersion>,
) -> crate::component::HostMetadataInput {
    let mut input = crate::component::HostMetadataInput::default();

    if let Some(properties) = get_object_property(host_obj, "properties") {
        for prop in &properties.properties {
            let ObjectPropertyKind::ObjectProperty(p) = prop else { continue };
            let key = match &p.key {
                PropertyKey::StaticIdentifier(ident) => ident.name.to_string(),
                PropertyKey::StaticStringLiteral(s) | PropertyKey::StringLiteral(s) => {
                    match s.value.as_str() {
                        Some(key) => key.to_string(),
                        None => continue,
                    }
                }
                _ => continue,
            };
            // Lost in Angular's linker, as in `build_host_attrs`.
            if key == "__proto__" {
                continue;
            }
            let Some(value) = as_static_string(&p.value) else { continue };
            input.properties.push((format!("[{key}]"), value.to_string()));
        }
    }

    // The other static attributes go into `hostAttrs` (`build_host_attrs`).
    if let Some(attributes) = get_object_property(host_obj, "attributes") {
        for prop in &attributes.properties {
            let ObjectPropertyKind::ObjectProperty(p) = prop else { continue };
            if let Some((key, value)) = host_animation_attribute(p, angular_version) {
                input.attributes.push((key.to_string(), value.to_string()));
            }
        }
    }

    if let Some(listeners) = get_object_property(host_obj, "listeners") {
        for prop in &listeners.properties {
            let ObjectPropertyKind::ObjectProperty(p) = prop else { continue };
            let key = match &p.key {
                PropertyKey::StaticIdentifier(ident) => ident.name.to_string(),
                PropertyKey::StaticStringLiteral(s) | PropertyKey::StringLiteral(s) => {
                    match s.value.as_str() {
                        Some(key) => key.to_string(),
                        None => continue,
                    }
                }
                _ => continue,
            };
            if key == "__proto__" {
                continue;
            }
            let Some(value) = as_static_string(&p.value) else { continue };
            input.listeners.push((format!("({key})"), value.to_string()));
        }
    }

    input
}

/// The name and value of a static `animate.*` host attribute. Angular's linker
/// ingests it with the other host attributes (`ingestHostAttribute`), and
/// binding specialization makes it `ɵɵanimateEnter` / `ɵɵanimateLeave("value")`
/// rather than a `hostAttrs` entry. Before v20.2 it stays in `hostAttrs`.
fn host_animation_attribute<'a>(
    prop: &'a oxc_ast::ast::ObjectProperty<'a>,
    angular_version: Option<AngularVersion>,
) -> Option<(&'a str, &'a str)> {
    if angular_version.is_some_and(|v| !v.supports_animate_instructions()) {
        return None;
    }
    let key = match &prop.key {
        PropertyKey::StaticIdentifier(ident) => ident.name.as_str(),
        PropertyKey::StaticStringLiteral(s) | PropertyKey::StringLiteral(s) => s.value.as_str()?,
        _ => return None,
    };
    if !key.starts_with("animate.") {
        return None;
    }
    Some((key, as_static_string(&prop.value)?))
}

/// Build a query function (contentQueries or viewQuery) from query metadata.
///
/// Content query metadata format:
/// ```javascript
/// { propertyName: "items", first: true, predicate: SomeType, descendants: true }
/// ```
///
/// View query metadata format:
/// ```javascript
/// { propertyName: "child", first: true, predicate: SomeType, static: true }
/// ```
fn build_queries(
    queries: &oxc_ast::ast::ArrayExpression<'_>,
    source: &str,
    ns: &str,
    type_name: &str,
    is_content_query: bool,
    pool: &mut ConstantPool<'_>,
    angular_version: Option<AngularVersion>,
) -> Option<String> {
    if queries.elements.is_empty() {
        return None;
    }

    let mut create_stmts: Vec<String> = Vec::new();
    let mut update_stmts: Vec<String> = Vec::new();
    let mut t_declared = false;
    // Like `create_view_queries_function`, consecutive creation calls of the
    // same instruction are chained (`ɵɵviewQuery(a, 5)(b, 5)`) on runtimes
    // whose query instructions return themselves. `Some(is_signal)` while the
    // last statement can take another call.
    let chain_emit = angular_version.is_none_or(|v| v.supports_chained_queries());
    let mut chain_is_signal: Option<bool> = None;
    // Consecutive signal queries advance once, by their count, as with
    // Angular's `collapseAdvanceStatements`
    let mut advances = 0u32;
    let flush_advances =
        |update_stmts: &mut Vec<String>, advances: &mut u32| match std::mem::take(advances) {
            0 => {}
            1 => update_stmts.push(format!("{ns}.\u{0275}\u{0275}queryAdvance()")),
            count => update_stmts.push(format!("{ns}.\u{0275}\u{0275}queryAdvance({count})")),
        };

    for el in &queries.elements {
        let expr = match el {
            ArrayExpressionElement::SpreadElement(_) => continue,
            _ => el.to_expression(),
        };
        let Expression::ObjectExpression(query_obj) = expr else { continue };

        let prop_name =
            get_string_property(query_obj.as_ref(), "propertyName").unwrap_or("unknown");
        let first = get_bool_property(query_obj.as_ref(), "first").unwrap_or(false);
        let is_static = get_bool_property(query_obj.as_ref(), "static").unwrap_or(false);
        let descendants = get_bool_property(query_obj.as_ref(), "descendants").unwrap_or(false);
        let is_signal = get_bool_property(query_obj.as_ref(), "isSignal").unwrap_or(false);
        let read = get_property_source(query_obj.as_ref(), "read", source);

        // Build predicate — can be a type reference or string array.
        // For type references, unwrap forwardRef() (TS linker: extractForwardRef(predicateExpr)).
        let predicate = if let Some(expr) = get_property_expression(query_obj.as_ref(), "predicate")
        {
            if let Expression::ArrayExpression(selectors) = expr {
                // String array predicate — split into its refs and pooled as a
                // constant (Angular's `getConstLiteral(..., true)`), or passed
                // through as-is
                query_selectors(selectors).map_or_else(
                    || source[expr.span().start as usize..expr.span().end as usize].to_string(),
                    |selectors| {
                        JsEmitter::for_linker()
                            .emit_expression(&pool_string_array(pool, &selectors))
                    },
                )
            } else {
                // Type reference — unwrap forwardRef if present
                let (src, _) = extract_forward_ref(expr, source);
                src.to_string()
            }
        } else {
            "null".to_string()
        };

        // Calculate flags: DESCENDANTS=1, IS_STATIC=2, EMIT_DISTINCT_CHANGES_ONLY=4
        // View queries always have descendants=true; content queries read it from metadata.
        // emitDistinctChangesOnly: read from metadata (default true), aligned with TS linker.
        let emit_distinct =
            get_bool_property(query_obj.as_ref(), "emitDistinctChangesOnly").unwrap_or(true);
        let has_descendants = if is_content_query { descendants } else { true };
        let mut flags = 0u32;
        if has_descendants {
            flags |= 1; // DESCENDANTS
        }
        if is_static {
            flags |= 2; // IS_STATIC
        }
        if emit_distinct {
            flags |= 4; // EMIT_DISTINCT_CHANGES_ONLY
        }

        // Create block — signal queries use different instructions with ctx.propertyName
        let (instruction, mut args) = match (is_content_query, is_signal) {
            (true, true) => {
                ("contentQuerySignal", format!("dirIndex, ctx.{prop_name}, {predicate}, {flags}"))
            }
            (true, false) => ("contentQuery", format!("dirIndex, {predicate}, {flags}")),
            (false, true) => ("viewQuerySignal", format!("ctx.{prop_name}, {predicate}, {flags}")),
            (false, false) => ("viewQuery", format!("{predicate}, {flags}")),
        };
        if let Some(read_expr) = read {
            args = format!("{args}, {read_expr}");
        }
        match create_stmts.last_mut() {
            Some(chain) if chain_is_signal == Some(is_signal) => {
                chain.push('(');
                chain.push_str(&args);
                chain.push(')');
            }
            _ => create_stmts.push(format!("{ns}.\u{0275}\u{0275}{instruction}({args})")),
        }
        chain_is_signal = chain_emit.then_some(is_signal);

        // Update block — signal queries just advance; regular queries refresh+assign
        if is_signal {
            advances += 1;
        } else {
            flush_advances(&mut update_stmts, &mut advances);
            let t_var = if t_declared {
                ""
            } else {
                t_declared = true;
                "let _t;\n"
            };
            let access = if first { ".first" } else { "" };
            update_stmts.push(format!(
                "{t_var}{ns}.\u{0275}\u{0275}queryRefresh(_t = {ns}.\u{0275}\u{0275}loadQuery()) && (ctx.{prop_name} = _t{access})"
            ));
        }
    }

    flush_advances(&mut update_stmts, &mut advances);

    let create_block = create_stmts.join(";\n");
    let update_block = update_stmts.join(";\n");

    if is_content_query {
        Some(format!(
            "function {type_name}_ContentQueries(rf, ctx, dirIndex) {{\nif (rf & 1) {{\n{create_block};\n}}\nif (rf & 2) {{\n{update_block};\n}}\n}}"
        ))
    } else {
        Some(format!(
            "function {type_name}_Query(rf, ctx) {{\nif (rf & 1) {{\n{create_block};\n}}\nif (rf & 2) {{\n{update_block};\n}}\n}}"
        ))
    }
}

/// The refs of a string array query predicate, or `None` if an entry is not a
/// static string.
///
/// Each entry may hold comma-separated refs (`"a, b"`), split and trimmed with
/// the empty parts kept (`"x, "` gives `x` and an empty ref), as Angular's
/// `getQueryPredicate` does (see [`split_query_predicate`]). An entry with a
/// lone surrogate (`"\uD800"`) is kept as described in
/// [`crate::util::lone_surrogate`], so that it is pooled like any other.
fn query_selectors<'a>(
    selectors: &'a oxc_ast::ast::ArrayExpression<'a>,
) -> Option<Vec<Cow<'a, str>>> {
    let mut refs = Vec::new();
    for el in &selectors.elements {
        let selector = match el.as_expression()? {
            Expression::StringLiteral(lit) => lit.value,
            Expression::TemplateLiteral(tl) if tl.expressions.is_empty() => {
                tl.quasis.first()?.value.cooked?
            }
            _ => return None,
        };
        match js_str_to_str(selector) {
            Cow::Borrowed(selector) => {
                refs.extend(split_query_predicate(selector).map(Cow::Borrowed));
            }
            Cow::Owned(selector) => refs.extend(
                split_query_predicate(&selector).map(|selector| Cow::Owned(selector.to_string())),
            ),
        }
    }
    Some(refs)
}

/// Pool an array of strings as one constant, as Angular's `getQueryPredicate`
/// (for the refs of a string query predicate) and v21's
/// `compileComponentFromMetadata` (for `attrs`) do with
/// `getConstLiteral(..., true)`.
fn pool_string_array<'a>(
    pool: &mut ConstantPool<'a>,
    values: &[impl AsRef<str>],
) -> OutputExpression<'a> {
    use oxc_allocator::FromIn;
    use oxc_str::Ident;

    let allocator = pool.allocator();
    let mut entries = oxc_allocator::Vec::with_capacity_in(values.len(), &allocator);
    for value in values {
        entries.push(OutputExpression::Literal(oxc_allocator::Box::new_in(
            LiteralExpr {
                value: LiteralValue::String(Ident::from_in(value.as_ref(), allocator)),
                source_span: None,
            },
            &allocator,
        )));
    }
    let predicate = OutputExpression::LiteralArray(oxc_allocator::Box::new_in(
        LiteralArrayExpr { entries, source_span: None },
        &allocator,
    ));
    pool.get_const_literal(predicate, true)
}

/// The `contentQueries` and `viewQuery` functions of a directive or component.
struct LinkedQueries {
    /// The `contentQueries` function as JS, if any.
    content_queries: Option<String>,
    /// The `viewQuery` function as JS, if any.
    view_query: Option<String>,
    /// The pooled predicates' declarations as JS.
    declarations_js: String,
}

/// Build the query functions of a declaration, pooling their string
/// predicates first: Angular's `baseDirectiveFields` compiles content queries,
/// then view queries, before the host bindings, all with one pool.
fn link_queries<'a>(
    allocator: &'a Allocator,
    link_pool: &mut LinkPool<'a>,
    meta: &ObjectExpression<'_>,
    source: &str,
    ns: &str,
    type_name: &str,
    angular_version: Option<AngularVersion>,
) -> LinkedQueries {
    let mut pool = link_pool.open(allocator);
    let content_queries = get_array_property(meta, "queries").and_then(|queries| {
        build_queries(queries, source, ns, type_name, true, &mut pool, angular_version)
    });
    let view_query = get_array_property(meta, "viewQueries").and_then(|queries| {
        build_queries(queries, source, ns, type_name, false, &mut pool, angular_version)
    });

    let declarations_js = declare_pooled_constants_js(&mut pool, ns);
    link_pool.close(&mut pool);
    LinkedQueries { content_queries, view_query, declarations_js }
}

/// The declarations of the constants in `pool` as JS.
fn declare_pooled_constants_js(pool: &mut ConstantPool<'_>, ns: &str) -> String {
    let emitter = JsEmitter::with_core_namespace(ns);
    let mut declarations_js = String::new();
    for decl in &declare_pooled_constants_from(pool, 0) {
        declarations_js.push_str(&emitter.emit_statement(decl));
        declarations_js.push('\n');
    }
    declarations_js
}

/// Build the features array from component metadata.
///
/// Examines boolean flags and providers to build the features array:
/// - `providers: [...]` → `ns.ɵɵProvidersFeature([...])`
/// - `hostDirectives: [...]` → `ns.ɵɵHostDirectivesFeature([...])`
/// - `usesInheritance: true` → `ns.ɵɵInheritDefinitionFeature`
/// - `usesOnChanges: true` → `ns.ɵɵNgOnChangesFeature`
/// - `controlCreate: { passThroughInput }` → `ns.ɵɵControlFeature(passThroughInput)`
/// Order is important: ProvidersFeature → HostDirectivesFeature → InheritDefinitionFeature → NgOnChangesFeature → ControlFeature
/// (see packages/compiler/src/render3/view/compiler.ts:119-161)
fn build_features(
    meta: &ObjectExpression<'_>,
    source: &str,
    ns: &str,
    angular_version: Option<AngularVersion>,
    template_animations_feature: bool,
) -> Option<String> {
    let mut features: Vec<String> = Vec::new();

    // 1. ProvidersFeature — must come before InheritDefinitionFeature
    let providers = get_property_source(meta, "providers", source);
    let view_providers = get_property_source(meta, "viewProviders", source);
    match (providers, view_providers) {
        (Some(p), Some(vp)) => {
            features.push(format!("{ns}.\u{0275}\u{0275}ProvidersFeature({p}, {vp})"));
        }
        (Some(p), None) => {
            features.push(format!("{ns}.\u{0275}\u{0275}ProvidersFeature({p})"));
        }
        (None, Some(vp)) => {
            features.push(format!("{ns}.\u{0275}\u{0275}ProvidersFeature([], {vp})"));
        }
        (None, None) => {}
    }

    // 2. HostDirectivesFeature — must come before InheritDefinitionFeature
    if let Some(host_directives) = get_property_expression(meta, "hostDirectives")
        .and_then(|expr| host_directives_feature_arg(expr, source))
    {
        features.push(format!("{ns}.\u{0275}\u{0275}HostDirectivesFeature({host_directives})"));
    }

    // 3. InheritDefinitionFeature
    if get_bool_property(meta, "usesInheritance") == Some(true) {
        features.push(format!("{ns}.\u{0275}\u{0275}InheritDefinitionFeature"));
    }

    // 4. NgOnChangesFeature
    if get_bool_property(meta, "usesOnChanges") == Some(true) {
        features.push(format!("{ns}.\u{0275}\u{0275}NgOnChangesFeature"));
    }

    // 5. ControlFeature — for signal form directives declaring controlCreate
    //    `controlCreate: { passThroughInput: "formField" | null }`
    //    emits `ɵɵControlFeature("formField")` or `ɵɵControlFeature(null)`
    if let Some(control_create) = get_object_property(meta, "controlCreate") {
        let pass_through = match get_string_property(control_create, "passThroughInput") {
            Some(s) => escape_string_for_linker(s),
            None => "null".to_string(),
        };
        features.push(format!("{ns}.\u{0275}\u{0275}ControlFeature({pass_through})"));
    }

    // 6. AnimationsFeature — v20.2.0 to v20.3.0, for a host `animate.leave`
    //    or one in a component's template (`template_animations_feature`)
    if angular_version.is_some_and(|v| v.needs_animations_feature())
        && (template_animations_feature
            || get_object_property(meta, "host").is_some_and(has_animate_leave_host))
    {
        features.push(format!("{ns}.\u{0275}\u{0275}AnimationsFeature()"));
    }

    if features.is_empty() { None } else { Some(format!("[{}]", features.join(", "))) }
}

/// The `ɵɵHostDirectivesFeature` argument for a partial `hostDirectives`
/// array, rebuilt like Angular's linker (`toHostDirectivesMetadata` then
/// `createHostDirectivesFeatureArg`): `{ directive: forwardRef(() => X) }`
/// becomes `X`, an entry with no mapping is the bare directive, and any
/// forward reference wraps the list in `function () { return [...]; }` so
/// it's read after the classes are defined. `None` for an empty array, which
/// gets no feature (`meta.hostDirectives?.length`). A shape this can't read
/// is copied as written.
fn host_directives_feature_arg(expr: &Expression<'_>, source: &str) -> Option<String> {
    let as_written = || {
        let span = expr.span();
        Some(source[span.start as usize..span.end as usize].to_string())
    };
    let Expression::ArrayExpression(array) = expr else { return as_written() };
    if array.elements.is_empty() {
        return None;
    }
    let mut entries = Vec::with_capacity(array.elements.len());
    let mut has_forward_ref = false;
    for element in &array.elements {
        let Some(Expression::ObjectExpression(object)) = element.as_expression() else {
            return as_written();
        };
        let Some(directive) = host_directive_entry_property(object, "directive") else {
            return as_written();
        };
        let (directive, is_forward_ref) = extract_forward_ref(directive, source);
        has_forward_ref |= is_forward_ref;
        let mut mappings = Vec::new();
        for key in ["inputs", "outputs"] {
            let Some(value) = host_directive_entry_property(object, key) else { continue };
            let Some(mapping) = host_directive_binding_mapping(value) else {
                return as_written();
            };
            if !mapping.is_empty() {
                let pairs: Vec<String> = mapping
                    .iter()
                    .flat_map(|(field, alias)| {
                        [escape_string_for_linker(field), escape_string_for_linker(alias)]
                    })
                    .collect();
                mappings.push(format!("{key}: [{}]", pairs.join(", ")));
            }
        }
        if mappings.is_empty() {
            entries.push(directive.to_string());
        } else {
            entries.push(format!("{{ directive: {directive}, {} }}", mappings.join(", ")));
        }
    }
    let list = format!("[{}]", entries.join(", "));
    Some(if has_forward_ref { format!("function () {{ return {list}; }}") } else { list })
}

/// A property of a partial host directive entry, read like Angular's linker
/// reads an object literal: the key may be a name or a quoted string, and when
/// a key is written twice the last one wins.
fn host_directive_entry_property<'a>(
    object: &'a ObjectExpression<'a>,
    name: &str,
) -> Option<&'a Expression<'a>> {
    object.properties.iter().rev().find_map(|prop| match prop {
        ObjectPropertyKind::ObjectProperty(prop) => {
            let key = match &prop.key {
                PropertyKey::StaticIdentifier(ident) => ident.name.as_str(),
                PropertyKey::StaticStringLiteral(s) | PropertyKey::StringLiteral(s) => {
                    s.value.as_str()?
                }
                _ => return None,
            };
            (key == name).then_some(&prop.value)
        }
        ObjectPropertyKind::MethodProperty(_) | ObjectPropertyKind::SpreadProperty(_) => None,
    })
}

/// A partial host directive `inputs` / `outputs` array read like Angular's
/// `getHostDirectiveBindingMapping`: pairs collected into an object, so a
/// trailing odd element is dropped, a field listed twice keeps its first
/// place and its last alias, and array-index fields come first. `None` when
/// it isn't an array of strings.
fn host_directive_binding_mapping<'a>(expr: &'a Expression<'a>) -> Option<Vec<(&'a str, &'a str)>> {
    let Expression::ArrayExpression(array) = expr else { return None };
    let mut mapping: Vec<(&str, &str)> = Vec::new();
    for pair in array.elements.chunks_exact(2) {
        let field = as_static_string(pair[0].as_expression()?)?;
        let alias = as_static_string(pair[1].as_expression()?)?;
        match mapping.iter_mut().find(|(f, _)| *f == field) {
            Some(entry) => entry.1 = alias,
            None => mapping.push((field, alias)),
        }
    }
    // Array-index keys come first, in numeric order, as in a JS object.
    let index = |key: &str| {
        let canonical =
            key == "0" || (!key.starts_with('0') && key.bytes().all(|b| b.is_ascii_digit()));
        if canonical { key.parse::<u32>().ok().filter(|n| *n != u32::MAX) } else { None }
    };
    mapping.sort_by_key(|(field, _)| index(field).map_or((1, 0), |n| (0, n)));
    Some(mapping)
}

/// Whether the partial `host: { attributes, properties, listeners }` has an
/// `animate.leave` key, as ngtsc's `hasAnimationHostBinding` checks.
fn has_animate_leave_host(host: &ObjectExpression<'_>) -> bool {
    let keys = |name: &str| -> std::vec::Vec<&str> {
        get_object_property(host, name)
            .map(|obj| {
                obj.properties
                    .iter()
                    .filter_map(|prop| match prop {
                        ObjectPropertyKind::ObjectProperty(p) => match &p.key {
                            PropertyKey::StaticIdentifier(ident) => Some(ident.name.as_str()),
                            PropertyKey::StaticStringLiteral(s) | PropertyKey::StringLiteral(s) => {
                                s.value.as_str()
                            }
                            _ => None,
                        },
                        ObjectPropertyKind::MethodProperty(_)
                        | ObjectPropertyKind::SpreadProperty(_) => None,
                    })
                    .collect()
            })
            .unwrap_or_default()
    };
    crate::directive::has_animate_leave_host_binding(
        keys("attributes"),
        keys("properties"),
        keys("listeners"),
    )
}

/// Whether a component is not standalone or has a directive, component or NgModule
/// dependency, as Angular's linker sets `hasDirectiveDependencies` (before the `@defer`
/// blocks' dependencies, which [`crate::component::compile_template_for_linker`] adds).
fn has_directive_dependencies(meta: &ObjectExpression<'_>) -> bool {
    let standalone = get_bool_property(meta, "isStandalone")
        .unwrap_or_else(|| get_default_standalone_value(meta));
    !standalone
        || get_array_property(meta, "dependencies").is_some_and(|deps| {
            deps.elements.iter().any(|dep| match dep.as_expression() {
                Some(Expression::ObjectExpression(dep)) => matches!(
                    get_string_property(dep, "kind"),
                    Some("directive" | "component" | "ngmodule")
                ),
                _ => false,
            })
        })
}

/// The error for a partial directive or component whose `host` has errors, like
/// the `FatalLinkerError` Angular's `toR3DirectiveMeta` throws from 22.3.0-rc.0
/// (see [`AngularVersion::links_with_host_binding_checks`]; before, the linker
/// ignores these errors): the errors of `verifyHostBindings`, joined with "\n",
/// at the `host` object. The declaration stays as it is. Only the binding names
/// are checked, as for `host:` metadata (`host_binding_errors`); the expressions
/// are not parsed for errors.
///
/// The listeners include the `@HostListener` names, which ngtsc merges into the
/// partial `host.listeners` without checking them, so `@HostListener('@fade')`
/// compiles with ngtsc but fails to link.
///
/// What Angular throws when it emits the host bindings, such as for a listener on an unknown
/// global target, is reported by [`host_pipeline_error`].
fn host_errors(
    meta: &ObjectExpression<'_>,
    source: &str,
    filename: &str,
    options: &LinkOptions,
) -> Option<OxcDiagnostic> {
    if !options.angular_version.is_none_or(|v| v.links_with_host_binding_checks()) {
        return None;
    }
    let host_obj = get_object_property(meta, "host")?;
    let input = extract_host_metadata_input(host_obj, None);
    let keys = input.listeners.iter().chain(&input.properties).map(|(key, _)| key.as_str());
    // `parseEvent` / `parsePropertyBinding` report a missing name in every version;
    // only ngtsc's `parseHostBindings` once kept `()` / `[]` as attributes. The
    // linker check and the namespaced event check both start in 22.3.0-rc.0.
    let message = crate::directive::host_key_errors(keys, true, true)?;
    let span = get_property_expression(meta, "host").map(GetSpan::span);
    Some(located_error(message, span, source, filename))
}

/// The error for a partial directive or component whose host bindings the pipeline cannot
/// compile, at the `host` object. Angular's linker rethrows it as a `FatalLinkerError`.
fn host_pipeline_error(
    diagnostics: &[OxcDiagnostic],
    meta: &ObjectExpression<'_>,
    source: &str,
    filename: &str,
) -> OxcDiagnostic {
    let messages: Vec<&str> = diagnostics.iter().map(|error| &*error.message).collect();
    let span = get_property_expression(meta, "host").map(GetSpan::span);
    located_error(messages.join("\n"), span, source, filename)
}

/// An error with the label `span` and its `file:line:column` as help.
fn located_error(
    message: String,
    span: Option<Span>,
    source: &str,
    filename: &str,
) -> OxcDiagnostic {
    let error = OxcDiagnostic::error(message);
    let Some(span) = span else { return error };
    let (line, column) = crate::util::file_line_and_column(source, span.start);
    error.with_label(span).with_help(format!("{filename}:{line}:{column}"))
}

/// The error for a partial component whose template has errors, like the `FatalLinkerError`
/// Angular's `PartialComponentLinkerVersion1` throws: "Errors found in the template:" and each
/// error, at the `template` string.
fn template_errors(
    diagnostics: &[OxcDiagnostic],
    template: Option<Span>,
    source: &str,
    filename: &str,
) -> OxcDiagnostic {
    let mut message = String::from("Errors found in the template:");
    for diagnostic in diagnostics {
        message.push('\n');
        message.push_str(&diagnostic.message);
        if let Some(help) = &diagnostic.help {
            message.push_str(" (");
            message.push_str(help);
            message.push(')');
        }
    }
    located_error(message, template, source, filename)
}

/// Link ɵɵngDeclareComponent → ɵɵdefineComponent.
///
/// A component extends a directive with template compilation and additional
/// component-specific metadata (styles, encapsulation, change detection, etc.).
///
/// The replacement is wrapped in an IIFE to scope the template function declarations:
/// ```javascript
/// (() => {
///   function Child_Template(rf, ctx) { ... }
///   function Component_Template(rf, ctx) { ... }
///   return i0.ɵɵdefineComponent({ ... template: Component_Template, ... });
/// })()
/// ```
#[expect(clippy::too_many_arguments)]
fn link_component<'a>(
    meta: &ObjectExpression<'_>,
    source: &str,
    filename: &str,
    ns: &str,
    type_name: &str,
    options: &LinkOptions,
    allocator: &'a Allocator,
    pool: &mut LinkPool<'a>,
    errors: &mut Vec<OxcDiagnostic>,
) -> Option<(String, String)> {
    // Extract template string - required for component linking
    let template = get_string_property(meta, "template")?;
    let preserve_whitespaces = get_bool_property(meta, "preserveWhitespaces").unwrap_or(false);

    // Compile the template using the full template compilation pipeline.
    let template_ref: &str = allocator.alloc_str(template);

    // `deferBlockDependencies: [() => [import("./a").then(m => m.A)], null]`,
    // one entry per `@defer` block, emitted as written. Parentheses are not part
    // of an entry (Babel's AST has none), so `(null)` is null too.
    let defer_block_deps: Vec<Option<&str>> = get_array_property(meta, "deferBlockDependencies")
        .map(|deps| {
            deps.elements
                .iter()
                .map(|el| match el.as_expression().map(Expression::without_parentheses) {
                    Some(Expression::NullLiteral(_)) | None => None,
                    Some(expr) => {
                        let span = expr.span();
                        Some(&source[span.start as usize..span.end as usize])
                    }
                })
                .collect()
        })
        .unwrap_or_default();

    // Angular's `compileComponentFromMetadata` compiles the queries and the
    // host bindings (in `baseDirectiveFields`) before the template, with one
    // pool: the query predicates come first, then the host bindings'
    // constants, and the template reuses equal ones.
    let LinkedQueries { content_queries, view_query, declarations_js: query_declarations_js } =
        link_queries(allocator, pool, meta, source, ns, type_name, options.angular_version);
    let legacy_optional_chaining = uses_legacy_optional_chaining(meta, options.angular_version);
    let host_obj = get_object_property(meta, "host");
    let host_output = host_obj.and_then(|host_obj| {
        // Extract host properties and listeners as HostMetadataInput and compile
        // through the full Angular expression parser for correct output.
        crate::component::compile_host_bindings_for_linker(
            allocator,
            &extract_host_metadata_input(host_obj, options.angular_version),
            type_name,
            get_string_property(meta, "selector"),
            pool.next_index,
            &mut pool.shared,
            ns,
            options.angular_version,
            legacy_optional_chaining,
        )
    });
    if let Some(host_output) = &host_output {
        if !host_output.errors.is_empty() {
            errors.push(host_pipeline_error(&host_output.errors, meta, source, filename));
            return None;
        }
        pool.next_index = host_output.next_pool_index;
    }

    // Pool the `attrs` const when the first selector has attributes, after the
    // host bindings and before the template. Only Angular before
    // v22.0.0-next.4 adds it, in `compileComponentFromMetadata` after
    // `baseDirectiveFields`.
    let mut attrs_pool = pool.open(allocator);
    let attrs = get_string_property(meta, "selector")
        .filter(|_| options.angular_version.is_some_and(|v| v.emits_selector_attrs()))
        .and_then(|selector| CssSelector::parse(selector).into_iter().next())
        .map(|first_selector| first_selector.get_attrs())
        .filter(|attrs| !attrs.is_empty())
        .map(|attrs| {
            let attrs: Vec<&str> = attrs.iter().map(String::as_str).collect();
            JsEmitter::for_linker().emit_expression(&pool_string_array(&mut attrs_pool, &attrs))
        });
    let attrs_declarations_js = declare_pooled_constants_js(&mut attrs_pool, ns);
    pool.close(&mut attrs_pool);

    let template_output = crate::component::compile_template_for_linker(
        allocator,
        template_ref,
        type_name,
        filename,
        preserve_whitespaces,
        ns,
        options.angular_version,
        &defer_block_deps,
        has_directive_dependencies(meta),
        legacy_optional_chaining,
        pool.next_index,
        &mut pool.shared,
    );
    let template_output = match template_output {
        Ok(output) => output,
        Err(diagnostics) => {
            let template = get_property_expression(meta, "template").map(GetSpan::span);
            errors.push(template_errors(&diagnostics, template, source, filename));
            return None;
        }
    };
    pool.next_index = template_output.next_pool_index;

    // Build the defineComponent properties
    let mut parts: Vec<String> = Vec::new();
    let mut host_binding_declarations_js = String::new();

    // 1. type
    parts.push(format!("type: {type_name}"));

    // 2. selectors
    if let Some(selector) = get_string_property(meta, "selector") {
        parts.push(format!("selectors: {}", parse_selector(selector)));
    }

    // 3. contentQueries
    if let Some(cq_fn) = content_queries {
        parts.push(format!("contentQueries: {cq_fn}"));
    }

    // 4. viewQuery
    if let Some(vq_fn) = view_query {
        parts.push(format!("viewQuery: {vq_fn}"));
    }

    // 5-7. Host bindings (hostAttrs, hostVars, hostBindings)
    if let Some(host_obj) = host_obj {
        // Static attributes → hostAttrs
        let host_attrs = build_host_attrs(host_obj, source, options.angular_version);
        if !host_attrs.is_empty() {
            parts.push(format!("hostAttrs: [{host_attrs}]"));
        }

        // Dynamic bindings → hostVars + hostBindings function (compiled above)
        if let Some(host_output) = host_output {
            if host_output.host_vars > 0 {
                parts.push(format!("hostVars: {}", host_output.host_vars));
            }
            parts.push(format!("hostBindings: {}", host_output.fn_js));
            if !host_output.declarations_js.is_empty() {
                host_binding_declarations_js = host_output.declarations_js;
            }
        }
    }

    // 8. inputs
    if let Some(inputs_obj) = get_object_property(meta, "inputs") {
        let converted = convert_inputs_to_definition_format(inputs_obj, source);
        parts.push(format!("inputs: {converted}"));
    }

    // 9. outputs
    if let Some(outputs) = link_outputs(meta, source) {
        parts.push(format!("outputs: {outputs}"));
    }

    // 10. exportAs
    if let Some(export_as) = link_export_as(meta, source) {
        parts.push(format!("exportAs: {export_as}"));
    }

    // 11. standalone
    let standalone = get_bool_property(meta, "isStandalone")
        .unwrap_or_else(|| get_default_standalone_value(meta));
    if !standalone {
        parts.push("standalone: false".to_string());
    }

    // 11b. signals
    if get_bool_property(meta, "isSignal") == Some(true) {
        parts.push("signals: true".to_string());
    }

    // 12. features
    if let Some(features) = build_features(
        meta,
        source,
        ns,
        options.angular_version,
        template_output.animations_feature,
    ) {
        parts.push(format!("features: {features}"));
    }

    // 12b. attrs (pooled above, before Angular v22)
    if let Some(attrs) = attrs {
        parts.push(format!("attrs: {attrs}"));
    }

    // 13. ngContentSelectors (from template compilation)
    if let Some(ref ng_content_selectors) = template_output.ng_content_selectors_js {
        parts.push(format!("ngContentSelectors: {ng_content_selectors}"));
    }

    // 14. decls (from template compilation)
    parts.push(format!("decls: {}", template_output.decls));

    // 15. vars (from template compilation)
    parts.push(format!("vars: {}", template_output.vars));

    // 16. consts (from template compilation)
    if let Some(ref consts) = template_output.consts_js {
        parts.push(format!("consts: {consts}"));
    }

    // 17. template
    parts.push(format!("template: {}", template_output.template_fn_js));

    // 18. dependencies — support both new-style (v14+) and old-style (v12-v13) fields
    // Aligns with TS linker's `extractDeclarationTypeExpr` which calls `extractForwardRef`
    // on each dependency type. If any uses `forwardRef`, the entire array is wrapped in
    // `() => [...]` (DeclarationListEmitMode.Closure).
    {
        let capacity = get_array_property(meta, "dependencies").map_or(0, |a| a.elements.len())
            + get_array_property(meta, "directives").map_or(0, |a| a.elements.len())
            + get_array_property(meta, "components").map_or(0, |a| a.elements.len())
            + get_object_property(meta, "pipes").map_or(0, |o| o.properties.len());
        let mut dep_types: Vec<String> = Vec::with_capacity(capacity);
        let mut has_forward_ref = false;

        // Helper: extract type source from a dependency object, unwrapping forwardRef
        let mut extract_dep_type = |obj: &ObjectExpression<'_>| -> Option<String> {
            if let Some(type_expr) = get_property_expression(obj, "type") {
                let (type_src, is_fwd) = extract_forward_ref(type_expr, source);
                if is_fwd {
                    has_forward_ref = true;
                }
                Some(type_src.to_string())
            } else {
                None
            }
        };

        // New style: unified `dependencies` array (v14+)
        if let Some(deps_arr) = get_array_property(meta, "dependencies") {
            for el in &deps_arr.elements {
                let expr = match el {
                    ArrayExpressionElement::SpreadElement(_) => continue,
                    _ => el.to_expression(),
                };
                if let Expression::ObjectExpression(obj) = expr {
                    if let Some(type_src) = extract_dep_type(obj.as_ref()) {
                        dep_types.push(type_src);
                    }
                }
            }
        }

        // Old style: separate `directives` array (v12-v13)
        if let Some(dirs_arr) = get_array_property(meta, "directives") {
            for el in &dirs_arr.elements {
                let expr = match el {
                    ArrayExpressionElement::SpreadElement(_) => continue,
                    _ => el.to_expression(),
                };
                if let Expression::ObjectExpression(obj) = expr {
                    if let Some(type_src) = extract_dep_type(obj.as_ref()) {
                        dep_types.push(type_src);
                    }
                }
            }
        }

        // Old style: separate `components` array (v12-v13)
        if let Some(comps_arr) = get_array_property(meta, "components") {
            for el in &comps_arr.elements {
                let expr = match el {
                    ArrayExpressionElement::SpreadElement(_) => continue,
                    _ => el.to_expression(),
                };
                if let Expression::ObjectExpression(obj) = expr {
                    if let Some(type_src) = extract_dep_type(obj.as_ref()) {
                        dep_types.push(type_src);
                    }
                }
            }
        }

        // Old style: `pipes` object { pipeName: PipeType, ... } (v12-v13)
        if let Some(pipes_obj) = get_object_property(meta, "pipes") {
            for prop in &pipes_obj.properties {
                if let ObjectPropertyKind::ObjectProperty(p) = prop {
                    let type_expr = &p.value;
                    let (type_src, is_fwd) = extract_forward_ref(type_expr, source);
                    if is_fwd {
                        has_forward_ref = true;
                    }
                    dep_types.push(type_src.to_string());
                }
            }
        }

        if !dep_types.is_empty() {
            let deps_array = format!("[{}]", dep_types.join(", "));
            if has_forward_ref {
                // DeclarationListEmitMode.Closure: wrap in arrow function
                parts.push(format!("dependencies: () => {deps_array}"));
            } else {
                parts.push(format!("dependencies: {deps_array}"));
            }
        }
    }

    // 19-20. styles + encapsulation (interdependent)
    // Determine encapsulation mode: Emulated is the default
    let is_emulated = match get_property_source(meta, "encapsulation", source) {
        Some(encap) if encap.contains("None") => false,
        Some(encap) if encap.contains("ShadowDom") => false,
        _ => true, // Emulated is the default
    };
    let is_shadow_dom = matches!(
        get_property_source(meta, "encapsulation", source),
        Some(encap) if encap.contains("ShadowDom")
    );

    // Process styles: apply CSS scoping for Emulated encapsulation
    let mut has_styles = false;
    let mut styles_declarations_js = String::new();
    if let Some(styles_arr) = get_array_property(meta, "styles") {
        // A long style is shared once the scope uses it twice (Angular's
        // `constantPool.getConstLiteral(literal(style))`, after the template)
        let mut styles_pool = pool.open(allocator);
        let emitter = JsEmitter::with_core_namespace(ns);
        let mut scoped_styles: Vec<OutputExpression<'a>> = Vec::new();
        for el in &styles_arr.elements {
            // `as_expression` returns None for spreads and elisions (e.g. `[, "a"]`),
            // where `to_expression` would panic.
            let Some(expr) = el.as_expression() else { continue };
            let Some(style) = as_static_string(expr) else { continue };
            // Angular's `compileComponentFromMetadata` namespaces CSS variables
            // before scoping, in every encapsulation mode.
            let style = crate::styles::namespace_css_variables(style, options.angular_version);
            let style = if is_emulated {
                Cow::Owned(crate::styles::shim_css_text_for_version(
                    &style,
                    "_ngcontent-%COMP%",
                    "_nghost-%COMP%",
                    options.angular_version,
                ))
            } else {
                style
            };
            if style.trim().is_empty() {
                continue;
            }
            let pooled_before = styles_pool.len();
            scoped_styles.push(styles_pool.get_const_literal(
                OutputExpression::Literal(oxc_allocator::Box::new_in(
                    LiteralExpr {
                        value: LiteralValue::String(oxc_allocator::FromIn::from_in(
                            style.as_ref(),
                            allocator,
                        )),
                        source_span: None,
                    },
                    &allocator,
                )),
                false,
            ));
            // Declared in the order they are pooled. A style an earlier
            // declaration used inline keeps it there: Angular's linker has
            // emitted that declaration already.
            for decl in &declare_pooled_constants_from(&mut styles_pool, pooled_before) {
                styles_declarations_js.push_str(&emitter.emit_statement(decl));
                styles_declarations_js.push('\n');
            }
            for fixup in styles_pool.take_inherited_fixups() {
                styles_declarations_js.push_str(&emitter.emit_statement(
                    &OutputStatement::DeclareVar(oxc_allocator::Box::new_in(
                        DeclareVarStmt {
                            name: fixup.name,
                            value: Some(fixup.value),
                            modifiers: StmtModifier::FINAL,
                            leading_comment: None,
                            source_span: None,
                        },
                        &allocator,
                    )),
                ));
                styles_declarations_js.push('\n');
            }
        }
        // A style used twice here was inline on its first use; point that use
        // at the constant too, like Angular's `FixupExpression` does.
        for entry in &mut scoped_styles {
            if let Some(shared) = styles_pool.shared_literal(entry) {
                *entry = shared;
            }
        }
        pool.close(&mut styles_pool);
        if !scoped_styles.is_empty() {
            has_styles = true;
            let scoped_styles: Vec<String> =
                scoped_styles.iter().map(|style| emitter.emit_expression(style)).collect();
            parts.push(format!("styles: [{}]", scoped_styles.join(", ")));
        }
    }

    // Encapsulation: downgrade Emulated → None when no styles
    // (per Angular compiler.ts: "If there is no style, don't generate css selectors on elements")
    if is_shadow_dom {
        parts.push("encapsulation: 3".to_string());
    } else if !is_emulated {
        // Explicitly set to None
        parts.push("encapsulation: 2".to_string());
    } else if !has_styles {
        // Emulated with no styles → downgrade to None
        parts.push("encapsulation: 2".to_string());
    }
    // else: Emulated with styles is the default (0), no need to emit

    // 21. data (animations)
    if let Some(animations) = get_property_source(meta, "animations", source) {
        parts.push(format!("data: {{ animation: {animations} }}"));
    }

    // 22. changeDetection — resolve the enum member to its numeric value.
    // Angular v22: OnPush = 0, Eager = 1 (Default is a deprecated alias for
    // Eager). The runtime computes `onPush = changeDetection !== Eager`.
    //
    // A linker before v22 (when the app's version is known) defaults to
    // `Default` and leaves that out, like its compiler, which only writes a
    // strategy other than `Default` (`compileComponentFromMetadata`). So there
    // only an explicit OnPush gives a field.
    let pre_v22_linker =
        options.angular_version.is_some_and(|v| !v.change_detection_default_is_on_push());
    if let Some(cd) = get_property_source(meta, "changeDetection", source) {
        if cd.contains("Eager") || cd.contains("Default") {
            if !pre_v22_linker {
                parts.push("changeDetection: 1".to_string());
            }
        } else if cd.contains("OnPush") {
            // Emitted explicitly rather than left to the runtime default. The TS
            // compiler omits OnPush here, but it ships with the runtime it targets;
            // this linker may not know the consumer's version
            // (`LinkOptions.angular_version` is optional) and supports back to v19.
            // Pre-v22 runtimes compute `onPush = changeDetection === OnPush`,
            // so an absent field reads as Default there and the component would
            // silently lose OnPush. `0` is correct on both.
            parts.push("changeDetection: 0".to_string());
        }
    } else if !pre_v22_linker && !has_on_push_by_default(meta) {
        // Omitted. Which strategy that meant depends on the version the library
        // was compiled against, and the runtime reads an absent field as OnPush,
        // so a pre-v22 declaration has to say Eager out loud. Without this a
        // component silently switches from Eager to OnPush and stops re-rendering
        // on anything that is not a signal or input change.
        parts.push("changeDetection: 1".to_string());
    }

    let define_component =
        format!("/*@__PURE__*/ {ns}.\u{0275}\u{0275}defineComponent({{ {} }})", parts.join(", "));

    // The query, host binding, attrs, template and style declarations, in the
    // order they were pooled
    let mut declarations = query_declarations_js;
    declarations.push_str(&host_binding_declarations_js);
    declarations.push_str(&attrs_declarations_js);
    declarations.push_str(&template_output.declarations_js);
    if !declarations.is_empty() && !declarations.ends_with('\n') {
        declarations.push('\n');
    }
    declarations.push_str(&styles_declarations_js);
    Some((define_component, declarations))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_link_factory_with_deps() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {
}
MyService.ɵfac = i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, deps: [], target: i0.ɵɵFactoryTarget.Injectable });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(result.code.contains("MyService_Factory"));
        assert!(!result.code.contains("ɵɵngDeclareFactory"));
    }

    #[test]
    fn test_link_factory_inherited() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {
}
MyService.ɵfac = i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, target: i0.ɵɵFactoryTarget.Injectable });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(result.code.contains("getInheritedFactory"));
        assert!(!result.code.contains("ɵɵngDeclareFactory"));
    }

    #[test]
    fn test_link_factory_deps_null_uses_inherited_factory() {
        // When deps: null, the class inherits its constructor dependencies from a parent.
        // The linker must generate a factory using ɵɵgetInheritedFactory instead of
        // a simple `new Class()` with no arguments.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class ChildDirective {
}
ChildDirective.ɵfac = i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: ChildDirective, deps: null, target: i0.ɵɵFactoryTarget.Directive });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should have linked the declaration");
        assert!(
            result.code.contains("getInheritedFactory"),
            "deps: null should generate getInheritedFactory, got: {}",
            result.code
        );
        assert!(
            result.code.contains("ChildDirective_BaseFactory"),
            "Should have memoized base factory variable, got: {}",
            result.code
        );
        assert!(
            !result.code.contains("new (__ngFactoryType__ || ChildDirective)()"),
            "Should NOT generate a no-args constructor call, got: {}",
            result.code
        );
        assert!(!result.code.contains("ɵɵngDeclareFactory"));
    }

    #[test]
    fn test_link_factory_deps_invalid_uses_invalid_factory() {
        // When deps: 'invalid', parameters couldn't be resolved.
        // The linker must generate ɵɵinvalidFactory() call.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class BrokenService {
}
BrokenService.ɵfac = i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: BrokenService, deps: 'invalid', target: i0.ɵɵFactoryTarget.Injectable });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should have linked the declaration");
        assert!(
            result.code.contains("invalidFactory"),
            "deps: 'invalid' should generate invalidFactory, got: {}",
            result.code
        );
        assert!(!result.code.contains("ɵɵngDeclareFactory"));
    }

    #[test]
    fn test_link_factory_pipe_deps_has_for_pipe_flag() {
        // Pipe deps must include the ForPipe flag (16) in ɵɵdirectiveInject calls.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyPipe {
}
MyPipe.ɵfac = i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyPipe, deps: [{ token: i0.ChangeDetectorRef }], target: i0.ɵɵFactoryTarget.Pipe });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("directiveInject(i0.ChangeDetectorRef, 16)"),
            "Pipe deps should have ForPipe flag (16), got: {}",
            result.code
        );
        assert!(!result.code.contains("ɵɵngDeclareFactory"));
    }

    #[test]
    fn test_link_factory_pipe_deps_optional_has_for_pipe_flag() {
        // Pipe optional deps should have Optional|ForPipe = 8|16 = 24.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyPipe {
}
MyPipe.ɵfac = i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyPipe, deps: [{ token: i0.ChangeDetectorRef, optional: true }], target: i0.ɵɵFactoryTarget.Pipe });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("directiveInject(i0.ChangeDetectorRef, 24)"),
            "Pipe optional deps should have flags 24 (Optional|ForPipe), got: {}",
            result.code
        );
    }

    #[test]
    fn test_link_factory_pipe_plain_dep_has_for_pipe_flag() {
        // Pipe with a plain identifier dep (not an object with token) should still get ForPipe flag 16.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyPipe {
}
MyPipe.ɵfac = i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyPipe, deps: [SomeService], target: i0.ɵɵFactoryTarget.Pipe });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("directiveInject(SomeService, 16)"),
            "Pipe plain deps should have ForPipe flag (16), got: {}",
            result.code
        );
    }

    #[test]
    fn test_link_factory_pipe_object_dep_without_token_has_for_pipe_flag() {
        // Pipe with an object dep that has no explicit token property should still get ForPipe flag 16.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyPipe {
}
MyPipe.ɵfac = i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyPipe, deps: [{ optional: true }], target: i0.ɵɵFactoryTarget.Pipe });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("directiveInject({ optional: true }, 16)"),
            "Pipe object dep without token should have ForPipe flag (16), got: {}",
            result.code
        );
    }

    #[test]
    fn test_link_factory_attribute_dep() {
        // When attribute: true, should use token as arg to ɵɵinjectAttribute.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyDirective {
}
MyDirective.ɵfac = i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyDirective, deps: [{ token: 'type', attribute: true }], target: i0.ɵɵFactoryTarget.Directive });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("injectAttribute('type')"),
            "attribute: true should use token as arg to injectAttribute, got: {}",
            result.code
        );
        // Should NOT contain injectAttribute(true)
        assert!(
            !result.code.contains("injectAttribute(true)"),
            "Should NOT use the boolean 'true' as the attribute arg, got: {}",
            result.code
        );
    }

    #[test]
    fn test_link_factory_token_null_dep() {
        // When token is null in a dep, should generate ɵɵinvalidFactoryDep(index).
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {
}
MyService.ɵfac = i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, deps: [{ token: i0.Renderer2 }, { token: null }], target: i0.ɵɵFactoryTarget.Injectable });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("invalidFactoryDep(1)"),
            "token: null should generate invalidFactoryDep with correct index, got: {}",
            result.code
        );
    }

    #[test]
    fn test_link_injectable_use_class_different_type_no_deps() {
        // When useClass differs from type and no deps, should delegate to useClass.ɵfac.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {
}
MyService.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, useClass: OtherService, providedIn: 'root' });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("OtherService.\u{0275}fac"),
            "useClass != type without deps should delegate to useClass.ɵfac, got: {}",
            result.code
        );
    }

    #[test]
    fn test_link_injectable_use_class_parenthesized_before_fac() {
        // Angular's linker builds `useClass.ɵfac` as an AST, so a conditional or an
        // optional chain gets wrapped: `(flag ? A : B).ɵfac(...)`. Pasting the source
        // as text would read `B.ɵfac` alone, or extend the chain `Maybe?.cls.ɵfac`.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class S1 {}
S1.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "22.2.2", ngImport: i0, type: S1, providedIn: 'root', useClass: Maybe?.cls });
class S2 {}
S2.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "22.2.2", ngImport: i0, type: S2, providedIn: 'root', useClass: i0.forwardRef(() => flag ? A : B) });
class S3 {}
S3.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "22.2.2", ngImport: i0, type: S3, providedIn: 'root', useClass: Ns.Other });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("return (Maybe?.cls).\u{0275}fac(__ngFactoryType__);"),
            "optional chain should be parenthesized, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("return (flag ? A : B).\u{0275}fac(__ngFactoryType__);"),
            "conditional should be parenthesized, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("return Ns.Other.\u{0275}fac(__ngFactoryType__);"),
            "plain member access should stay bare, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_injectable_provided_in_null_omitted() {
        // When providedIn is absent, it should be omitted from output (not "providedIn: null").
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {
}
MyService.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            !result.code.contains("providedIn"),
            "When providedIn is absent, it should be omitted entirely, got: {}",
            result.code
        );
    }

    #[test]
    fn test_link_injectable() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {
}
MyService.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, providedIn: 'root' });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(result.code.contains("defineInjectable"));
        assert!(result.code.contains("providedIn: 'root'"));
        assert!(!result.code.contains("ɵɵngDeclareInjectable"));
    }

    #[test]
    fn test_link_service_delegates_to_fac() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {
}
MyService.ɵprov = i0.ɵɵngDeclareService({ minVersion: "22.0.0", version: "22.0.0", ngImport: i0, type: MyService });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result
                .code
                .contains("i0.ɵɵdefineService({ token: MyService, factory: MyService.ɵfac })")
        );
        assert!(!result.code.contains("ɵɵngDeclareService"));
    }

    #[test]
    fn test_link_service_custom_factory_and_auto_provided() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class NgLocalization {
}
NgLocalization.ɵprov = i0.ɵɵngDeclareService({ minVersion: "22.0.0", version: "22.0.0", ngImport: i0, type: NgLocalization, autoProvided: false, factory: () => new NgLocaleLocalization(inject(LOCALE_ID)) });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        // Custom factory is wrapped in an arrow that invokes it.
        assert!(
            result
                .code
                .contains("factory: () => (() => new NgLocaleLocalization(inject(LOCALE_ID)))()")
        );
        // autoProvided: false is preserved.
        assert!(result.code.contains("autoProvided: false"));
        assert!(!result.code.contains("ɵɵngDeclareService"));
    }

    #[test]
    fn test_link_class_metadata() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
i0.ɵɵngDeclareClassMetadata({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, decorators: [{ type: Injectable, args: [{ providedIn: 'root' }] }] });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(result.code.contains("setClassMetadata"));
        assert!(!result.code.contains("ɵɵngDeclareClassMetadata"));
    }

    #[test]
    fn test_link_class_metadata_async_params_and_inner_source() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
i0.ɵɵngDeclareClassMetadataAsync({ minVersion: "18.0.0", version: "0.0.0-PLACEHOLDER", ngImport: i0, type: MyApp, resolveDeferredDeps: () => [import("./lazy").then(m => m.LazyDep), import("./other").then(m => m.OtherDep)], resolveMetadata: (LazyDep, OtherDep) => ({ decorators: [{ type: Component, args: [{ template: 'hello', imports: [LazyDep, OtherDep] }] }], ctorParameters: null, propDecorators: null }) });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "should be linked");
        // Should contain the async setter
        assert!(
            result.code.contains("\u{0275}setClassMetadataAsync"),
            "should contain setClassMetadataAsync, got: {}",
            result.code
        );
        // The inner callback should have parameter names from resolveMetadata
        assert!(
            result.code.contains("(LazyDep, OtherDep) => {"),
            "inner callback should have parameter names, got: {}",
            result.code
        );
        // The decorators should come from the inner resolveMetadata return value
        assert!(
            result.code.contains("imports: [LazyDep, OtherDep]"),
            "decorators should come from resolveMetadata body, got: {}",
            result.code
        );
        // Should not contain the declare call anymore
        assert!(
            !result.code.contains("ɵɵngDeclareClassMetadataAsync"),
            "should not contain declare call, got: {}",
            result.code
        );
    }

    #[test]
    fn test_parse_selector_tag() {
        assert_eq!(parse_selector("app-root"), r#"[["app-root"]]"#);
    }

    #[test]
    fn test_parse_selector_attribute() {
        assert_eq!(parse_selector("[ngClass]"), r#"[["", "ngClass", ""]]"#);
    }

    #[test]
    fn test_parse_selector_tag_with_attribute() {
        assert_eq!(parse_selector("div[ngClass]"), r#"[["div", "ngClass", ""]]"#);
    }

    #[test]
    fn test_parse_selector_attribute_with_value() {
        assert_eq!(parse_selector("[attr=value]"), r#"[["", "attr", "value"]]"#);
    }

    #[test]
    fn test_parse_selector_class() {
        // Classes use SelectorFlags.CLASS (8) instead of "class" string
        assert_eq!(parse_selector(".my-class"), r#"[["", 8, "my-class"]]"#);
    }

    #[test]
    fn test_parse_selector_multiple() {
        assert_eq!(parse_selector("[a],[b]"), r#"[["", "a", ""], ["", "b", ""]]"#);
    }

    #[test]
    fn test_parse_selector_not_attribute() {
        // :not() with attribute - SelectorFlags.NOT | SelectorFlags.ATTRIBUTE = 3
        assert_eq!(
            parse_selector("ng-scrollbar:not([externalViewport])"),
            r#"[["ng-scrollbar", 3, "externalViewport", ""]]"#
        );
    }

    #[test]
    fn test_parse_selector_not_attribute_with_value() {
        assert_eq!(
            parse_selector("input:not([type=checkbox])"),
            r#"[["input", 3, "type", "checkbox"]]"#
        );
    }

    #[test]
    fn test_parse_selector_multiple_not() {
        // Multiple :not() clauses
        assert_eq!(
            parse_selector("[ngModel]:not([formControlName]):not([formControl])"),
            r#"[["", "ngModel", "", 3, "formControlName", "", 3, "formControl", ""]]"#
        );
    }

    #[test]
    fn test_parse_selector_not_element() {
        // :not() with element - SelectorFlags.NOT | SelectorFlags.ELEMENT = 5
        assert_eq!(parse_selector(":not(span)"), r#"[["", 5, "span"]]"#);
    }

    #[test]
    fn test_parse_selector_not_class() {
        // :not() with class - SelectorFlags.NOT | SelectorFlags.CLASS = 9
        assert_eq!(parse_selector(":not(.hidden)"), r#"[["", 9, "hidden"]]"#);
    }

    #[test]
    fn test_parse_selector_complex_not() {
        // Complex: element + class + attribute + multiple :not()
        assert_eq!(
            parse_selector("div.foo[some-directive]:not([title]):not(.baz)"),
            r#"[["div", "some-directive", "", 8, "foo", 3, "title", "", 9, "baz"]]"#
        );
    }

    #[test]
    fn test_parse_selector_element_with_class_and_attribute() {
        // Class should come after attributes with CLASS flag
        assert_eq!(parse_selector("div.active[role]"), r#"[["div", "role", "", 8, "active"]]"#);
    }

    #[test]
    fn test_parse_selector_not_only() {
        // Only :not() selectors - element becomes "*" but emitted as ""
        assert_eq!(parse_selector(":not(.hidden)"), r#"[["", 9, "hidden"]]"#);
    }

    #[test]
    fn test_parse_selector_comma_with_not() {
        // Comma-separated selectors with :not()
        assert_eq!(
            parse_selector("form:not([ngNoForm]):not([formGroup]),ng-form,[ngForm]"),
            r#"[["form", 3, "ngNoForm", "", 3, "formGroup", ""], ["ng-form"], ["", "ngForm", ""]]"#
        );
    }

    #[test]
    fn test_no_declarations() {
        let allocator = Allocator::default();
        let code = "console.log('hello');";
        let result = link(&allocator, code, "test.mjs");
        assert!(!result.linked);
        assert_eq!(result.code, code);
    }

    #[test]
    fn test_link_directive_with_aliased_inputs() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class RxFor {
}
RxFor.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "16.2.10", ngImport: i0, type: RxFor, isStandalone: true, selector: "[rxFor][rxForOf]", inputs: { rxForOf: "rxForOf", renderParent: ["rxForParent", "renderParent"], trackBy: ["rxForTrackBy", "trackBy"] } });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(result.code.contains("defineDirective"));
        assert!(!result.code.contains("ɵɵngDeclareDirective"));
        // Simple inputs should stay as string: rxForOf: "rxForOf"
        assert!(result.code.contains(r#"rxForOf: "rxForOf""#));
        // Aliased inputs must be converted with InputFlags prepended:
        // ["rxForTrackBy", "trackBy"] → [0, "rxForTrackBy", "trackBy"]
        assert!(
            result.code.contains(r#"trackBy: [0, "rxForTrackBy", "trackBy"]"#),
            "Expected trackBy to have InputFlags prepended. Got: {}",
            result.code
        );
        assert!(
            result.code.contains(r#"renderParent: [0, "rxForParent", "renderParent"]"#),
            "Expected renderParent to have InputFlags prepended. Got: {}",
            result.code
        );
    }

    #[test]
    fn test_link_directive_input_array_with_transform() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyDirective {
}
MyDirective.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "16.1.0", version: "20.0.0", ngImport: i0, type: MyDirective, selector: "[myDir]", inputs: { push: ["cdkConnectedOverlayPush", "push", i0.booleanAttribute] } });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result
                .code
                .contains(r#"push: [2, "cdkConnectedOverlayPush", "push", i0.booleanAttribute]"#),
            "Expected transform input array to be converted with InputFlags.HasDecoratorInputTransform. Got: {}",
            result.code
        );
    }

    #[test]
    fn test_link_component_basic() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComponent {
}
MyComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyComponent, selector: "my-comp", template: "<div>Hello</div>" });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Component should be linked");
        assert!(
            result.code.contains("defineComponent"),
            "Should contain defineComponent, got:\n{}",
            result.code
        );
        assert!(
            !result.code.contains("\u{0275}\u{0275}ngDeclareComponent"),
            "Should not contain ngDeclareComponent, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("MyComponent_Template"),
            "Should contain compiled template function, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("selectors: [[\"my-comp\"]]"),
            "Should contain parsed selectors, got:\n{}",
            result.code
        );
    }

    /// Minifiers rename the `@angular/core` namespace import, so generated code must use
    /// the file's namespace rather than `i0`.
    #[test]
    fn test_link_component_uses_minified_namespace() {
        let allocator = Allocator::default();
        let code = r#"
import * as e from "@angular/core";
class C {
}
class D {
}
D.ɵdir = e.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "20.0.0", ngImport: e, type: D, selector: "[d]", host: { properties: { "class.on": "on" } } });
C.ɵcmp = e.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "20.0.0", ngImport: e, type: C, selector: "c", host: { properties: { "class.on": "on" }, listeners: { "click": "go()" } }, template: "<div (click)=\"go()\" [title]=\"t\">{{ a | uppercase }} {{ [a, b] }}</div>@if (a) {<span i18n>Hi {{ a }}</span>} @defer {<b></b>}" });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Component should be linked");
        assert!(result.code.contains("e.\u{0275}\u{0275}domElementStart"), "got:\n{}", result.code);
        assert!(!result.code.contains("i0"), "Should not reference i0, got:\n{}", result.code);
    }

    #[test]
    fn test_link_component_with_factory() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComponent {
}
MyComponent.ɵfac = i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyComponent, deps: [], target: i0.ɵɵFactoryTarget.Component });
MyComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyComponent, selector: "my-comp", template: "<div>Hello</div>" });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(result.code.contains("MyComponent_Factory"));
        assert!(!result.code.contains("\u{0275}\u{0275}ngDeclareFactory"));
        assert!(result.code.contains("defineComponent"));
        assert!(!result.code.contains("\u{0275}\u{0275}ngDeclareComponent"));
    }

    #[test]
    fn test_link_component_with_dependencies() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
import * as i1 from "@angular/router";
class EmptyOutletComponent {
}
EmptyOutletComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: EmptyOutletComponent, selector: "ng-component", template: "<router-outlet/>", isStandalone: true, dependencies: [{ kind: "directive", type: i1.RouterOutlet, selector: "router-outlet" }] });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should be linked");
        assert!(
            result.code.contains("defineComponent"),
            "Should contain defineComponent, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("dependencies: [i1.RouterOutlet]"),
            "Should extract dependency types, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_component_with_features() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComponent {
}
MyComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyComponent, selector: "my-comp", template: "<div></div>", usesInheritance: true, providers: [SomeService] });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("InheritDefinitionFeature"),
            "Should have InheritDefinitionFeature, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("ProvidersFeature"),
            "Should have ProvidersFeature, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_component_with_ng_content() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class CdkStep {
}
CdkStep.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: CdkStep, selector: "cdk-step", template: "<ng-template><ng-content></ng-content></ng-template>", isStandalone: true });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("defineComponent"),
            "Should contain defineComponent, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("ngContentSelectors"),
            "Should contain ngContentSelectors for ng-content, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_component_with_encapsulation() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComponent {
}
MyComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyComponent, selector: "my-comp", template: "<div></div>", encapsulation: i0.ViewEncapsulation.None });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("encapsulation: 2"),
            "ViewEncapsulation.None should be 2, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_component_with_change_detection() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComponent {
}
MyComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyComponent, selector: "my-comp", template: "<div></div>", changeDetection: i0.ChangeDetectionStrategy.OnPush });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        // Emitted explicitly, even though the TS compiler omits OnPush. That
        // compiler ships with the runtime it targets; this linker may not know
        // the consumer's version (`LinkOptions.angular_version` is optional) and
        // supports back to v19, where the runtime computes
        // `onPush = changeDetection === OnPush` and so reads an absent field as
        // Default. Omitting it would silently drop OnPush there.
        assert!(
            result.code.contains("changeDetection: 0"),
            "ChangeDetectionStrategy.OnPush should be 0, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_component_with_eager_change_detection() {
        // Angular v22's `Eager` strategy must resolve to the numeric `1` so the
        // runtime computes `onPush = (1 !== Eager) = false`.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComponent {
}
MyComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "22.0.0", ngImport: i0, type: MyComponent, selector: "my-comp", template: "<div></div>", changeDetection: i0.ChangeDetectionStrategy.Eager });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("changeDetection: 1"),
            "ChangeDetectionStrategy.Eager should resolve to 1, got:\n{}",
            result.code
        );
    }

    // When a declaration omits `changeDetection`, the strategy it meant depends on
    // the Angular version it was compiled with: v22 made OnPush the default, so
    // anything older meant Eager. The TS linker resolves that with
    // `hasOnPushByDefault = major >= 22 || version === PLACEHOLDER_VERSION`
    // (partial_component_linker_1.ts). The runtime derives
    // `onPush = changeDetection !== Eager`, so an omitted field reads as OnPush —
    // which means a pre-v22 declaration has to emit `changeDetection: 1`
    // explicitly, or the component silently switches strategy.

    #[test]
    fn test_link_component_pre_v22_without_change_detection_is_eager() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComponent {
}
MyComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "21.2.14", ngImport: i0, type: MyComponent, selector: "my-comp", template: "<div></div>" });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("changeDetection: 1"),
            "A pre-v22 declaration without changeDetection means Eager, so it must be emitted explicitly, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_component_v22_without_change_detection_stays_on_push() {
        // v22+ made OnPush the default, and the runtime already infers OnPush from
        // an absent field, so nothing should be emitted.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComponent {
}
MyComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "22.0.7", ngImport: i0, type: MyComponent, selector: "my-comp", template: "<div></div>" });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            !result.code.contains("changeDetection"),
            "v22+ defaults to OnPush, which the runtime infers from an absent field, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_component_placeholder_version_without_change_detection_stays_on_push() {
        // `0.0.0-PLACEHOLDER` is what Angular's own dev builds ship; the TS linker
        // treats it as the newest behaviour.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComponent {
}
MyComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "0.0.0-PLACEHOLDER", ngImport: i0, type: MyComponent, selector: "my-comp", template: "<div></div>" });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            !result.code.contains("changeDetection"),
            "The placeholder version tracks the newest behaviour (OnPush), got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_component_with_host_attrs() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComponent {
}
MyComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyComponent, selector: "my-comp", template: "<div></div>", host: { attributes: { "role": "tree" }, classAttribute: "cdk-tree" } });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("hostAttrs:"),
            "Should contain hostAttrs, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("\"role\""),
            "Should contain role attribute, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_component_with_host_bindings() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComponent {
}
MyComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyComponent, selector: "my-comp", template: "<div></div>", host: { properties: { "id": "this.dirId", "attr.aria-disabled": "disabled" }, listeners: { "click": "onClick($event)" } } });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        // Should have hostVars for the 2 property bindings
        assert!(
            result.code.contains("hostVars:"),
            "Should contain hostVars, got:\n{}",
            result.code
        );
        // Should have hostBindings function
        assert!(
            result.code.contains("hostBindings:"),
            "Should contain hostBindings, got:\n{}",
            result.code
        );
        // The host binding function should properly compile expressions, not raw strings with quotes
        assert!(
            !result.code.contains(r#"ctx."this.dirId""#),
            "Should NOT contain invalid ctx.\"this.dirId\" expression, got:\n{}",
            result.code
        );
        // Should have proper context property access
        assert!(
            result.code.contains("ctx.dirId"),
            "Should contain properly compiled ctx.dirId, got:\n{}",
            result.code
        );
        // Listener should be properly compiled (not raw string with quotes)
        assert!(
            !result.code.contains(r#"ctx."onClick($event)""#),
            "Should NOT contain invalid listener expression, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_features_order_providers_before_inherit() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComp {
}
MyComp.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyComp, selector: "my-comp", providers: [SomeProvider], usesInheritance: true, usesOnChanges: true, template: "<div></div>" });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        let code = &result.code;
        // Canonical order: ProvidersFeature → InheritDefinitionFeature → NgOnChangesFeature
        let providers_pos = code.find("ProvidersFeature").expect("should have ProvidersFeature");
        let inherit_pos =
            code.find("InheritDefinitionFeature").expect("should have InheritDefinitionFeature");
        let on_changes_pos =
            code.find("NgOnChangesFeature").expect("should have NgOnChangesFeature");
        assert!(
            providers_pos < inherit_pos,
            "ProvidersFeature must come before InheritDefinitionFeature"
        );
        assert!(
            inherit_pos < on_changes_pos,
            "InheritDefinitionFeature must come before NgOnChangesFeature"
        );
    }

    #[test]
    fn test_signal_input_null_transform_no_flag() {
        let allocator = Allocator::default();
        // Angular emits `transformFunction: null` for signal inputs without transforms.
        // This must NOT set the HasDecoratorInputTransform flag (2).
        let code = r#"
import * as i0 from "@angular/core";
class MyComp {
}
MyComp.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "17.0.0", version: "20.0.0", ngImport: i0, type: MyComp, selector: "my-comp", inputs: { name: { classPropertyName: "name", publicName: "name", isSignal: true, isRequired: true, transformFunction: null } }, template: "<div></div>" });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        // Signal input flag = 1, NOT 3 (1 | 2). Must not include HasDecoratorInputTransform.
        assert!(
            result.code.contains(r#"name: [1, "name", "name"]"#),
            "Signal input with null transform should have flags=1 (SignalBased only), got:\n{}",
            result.code
        );
        assert!(!result.code.contains("null]"), "Should not include null transform in output");
    }

    #[test]
    fn test_link_component_with_template_literal() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComponent {
}
MyComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "21.0.6", ngImport: i0, type: MyComponent, selector: "my-comp", template: `<div>Hello</div>`, isInline: true });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Component with template literal should be linked");
        assert!(
            result.code.contains("defineComponent"),
            "Should contain defineComponent, got:\n{}",
            result.code
        );
        assert!(
            !result.code.contains("\u{0275}\u{0275}ngDeclareComponent"),
            "Should not contain ngDeclareComponent, got:\n{}",
            result.code
        );
    }

    /// Regression test for https://github.com/voidzero-dev/oxc-angular-compiler/issues/59
    /// When a component has both <ng-content> (which pools a `_c0` constant for selectors)
    /// and a host style binding (which pools a `_c0` constant for the style factory),
    /// the linker must use unique names (`_c0`, `_c1`) instead of duplicating `_c0`.
    #[test]
    fn test_link_component_ng_content_with_host_style_no_duplicate_constants() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from '@angular/core';
import { ChangeDetectionStrategy, Component } from '@angular/core';

class MyCheckbox {
  static ɵfac = i0.ɵɵngDeclareFactory({
    minVersion: "12.0.0", version: "19.2.8", ngImport: i0,
    type: MyCheckbox, deps: [], target: i0.ɵɵFactoryTarget.Component
  });
  static ɵcmp = i0.ɵɵngDeclareComponent({
    minVersion: "14.0.0", version: "19.2.8", ngImport: i0,
    type: MyCheckbox, isStandalone: true, selector: "my-checkbox",
    host: {
      properties: { "style": "{display: \"contents\"}" }
    },
    template: `<button><ng-content /></button>`,
    isInline: true,
    changeDetection: i0.ChangeDetectionStrategy.OnPush
  });
}

export { MyCheckbox };
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Component should be linked");
        assert!(
            result.code.contains("defineComponent"),
            "Should contain defineComponent, got:\n{}",
            result.code
        );
        // Must not have duplicate _c0 declarations
        let c0_count = result.code.matches("const _c0").count();
        assert!(
            c0_count <= 1,
            "Should not have duplicate 'const _c0' declarations (found {c0_count}), got:\n{}",
            result.code
        );
        // Should have both ngContentSelectors and hostBindings
        assert!(
            result.code.contains("ngContentSelectors"),
            "Should contain ngContentSelectors, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("hostBindings"),
            "Should contain hostBindings, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_component_with_template_literal_static_field() {
        let allocator = Allocator::default();
        // This matches Angular 21's actual output format for @angular/router's ɵEmptyOutletComponent
        let code = r#"
import * as i0 from "@angular/core";
class EmptyOutletComponent {
  static ɵfac = i0.ɵɵngDeclareFactory({
    minVersion: "12.0.0",
    version: "21.0.6",
    ngImport: i0,
    type: EmptyOutletComponent,
    deps: [],
    target: i0.ɵɵFactoryTarget.Component
  });
  static ɵcmp = i0.ɵɵngDeclareComponent({
    minVersion: "14.0.0",
    version: "21.0.6",
    type: EmptyOutletComponent,
    isStandalone: true,
    selector: "ng-component",
    exportAs: ["emptyRouterOutlet"],
    ngImport: i0,
    template: `<router-outlet />`,
    isInline: true,
    dependencies: [{
      kind: "directive",
      type: RouterOutlet,
      selector: "router-outlet",
      inputs: ["name", "routerOutletData"],
      outputs: ["activate", "deactivate", "attach", "detach"],
      exportAs: ["outlet"]
    }]
  });
}
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Component with template literal in static field should be linked");
        assert!(
            result.code.contains("defineComponent"),
            "Should contain defineComponent, got:\n{}",
            result.code
        );
        assert!(
            !result.code.contains("\u{0275}\u{0275}ngDeclareComponent"),
            "Should not contain ngDeclareComponent, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("dependencies: [RouterOutlet]"),
            "Should extract dependency types, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_directive_with_providers() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class BrnTooltipTrigger {
}
BrnTooltipTrigger.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: BrnTooltipTrigger, selector: "[brnTooltipTrigger]", isStandalone: true, providers: [BRN_TOOLTIP_SCROLL_STRATEGY_FACTORY_PROVIDER] });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("ProvidersFeature"),
            "Should have ProvidersFeature for directive providers, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("BRN_TOOLTIP_SCROLL_STRATEGY_FACTORY_PROVIDER"),
            "Should preserve provider reference, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_directive_with_uses_inheritance() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyDirective {
}
MyDirective.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyDirective, selector: "[myDir]", isStandalone: true, usesInheritance: true });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("InheritDefinitionFeature"),
            "Should have InheritDefinitionFeature, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_directive_with_uses_on_changes() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyDirective {
}
MyDirective.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyDirective, selector: "[myDir]", isStandalone: true, usesOnChanges: true });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("NgOnChangesFeature"),
            "Should have NgOnChangesFeature, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_directive_with_all_features() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyDirective {
}
MyDirective.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyDirective, selector: "[myDir]", isStandalone: true, providers: [SomeService], usesInheritance: true, usesOnChanges: true });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("ProvidersFeature"),
            "Should have ProvidersFeature, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("InheritDefinitionFeature"),
            "Should have InheritDefinitionFeature, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("NgOnChangesFeature"),
            "Should have NgOnChangesFeature, got:\n{}",
            result.code
        );
    }

    /// Issue #71: hostDirectives must be converted to ɵɵHostDirectivesFeature in features array
    /// instead of being emitted as a direct property.
    #[test]
    fn test_link_directive_with_host_directives() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class BrnContextMenuTrigger {
}
BrnContextMenuTrigger.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: BrnContextMenuTrigger, selector: "[brnCtxMenuTriggerFor]", isStandalone: true, hostDirectives: [{ directive: CdkContextMenuTrigger }] });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        // Must have HostDirectivesFeature in the features array
        assert!(
            result.code.contains("HostDirectivesFeature"),
            "Should have HostDirectivesFeature in features array, got:\n{}",
            result.code
        );
        // Must NOT have hostDirectives as a direct property
        assert!(
            !result.code.contains("hostDirectives:"),
            "Should NOT have hostDirectives as a direct property, got:\n{}",
            result.code
        );
    }

    /// Issue #71: hostDirectives with input/output mappings on a directive
    #[test]
    fn test_link_directive_with_host_directives_mappings() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class UnityTooltipTrigger {
}
UnityTooltipTrigger.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: UnityTooltipTrigger, selector: "[uTooltip]", isStandalone: true, hostDirectives: [{ directive: BrnTooltipTrigger, inputs: ["brnTooltipTrigger", "uTooltip"], outputs: ["onHide", "tooltipHidden"] }] });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("HostDirectivesFeature"),
            "Should have HostDirectivesFeature, got:\n{}",
            result.code
        );
        assert!(
            !result.code.contains("hostDirectives:"),
            "Should NOT have hostDirectives as a direct property, got:\n{}",
            result.code
        );
    }

    /// Issue #71: hostDirectives on a component must go to HostDirectivesFeature
    #[test]
    fn test_link_component_with_host_directives() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class BrnMenu {
}
BrnMenu.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: BrnMenu, selector: "[brnMenu]", isStandalone: true, hostDirectives: [{ directive: CdkMenu }], template: "<ng-content></ng-content>" });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("HostDirectivesFeature"),
            "Should have HostDirectivesFeature in features array, got:\n{}",
            result.code
        );
        assert!(
            !result.code.contains("hostDirectives:"),
            "Should NOT have hostDirectives as a direct property, got:\n{}",
            result.code
        );
    }

    /// Issue #70: Directive with contentQueries (queries) should produce contentQueries function
    #[test]
    fn test_link_directive_with_content_queries() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyDirective {
}
MyDirective.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyDirective, selector: "[myDir]", isStandalone: true, queries: [{ propertyName: "items", predicate: SomeComponent, descendants: true }] });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("contentQueries:"),
            "Should have contentQueries for directive with queries, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("contentQuery"),
            "Should call ɵɵcontentQuery, got:\n{}",
            result.code
        );
    }

    /// Issue #70: Directive with viewQueries should produce viewQuery function
    #[test]
    fn test_link_directive_with_view_queries() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyDirective {
}
MyDirective.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyDirective, selector: "[myDir]", isStandalone: true, viewQueries: [{ propertyName: "myRef", predicate: ["myRef"], first: true }] });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("viewQuery:"),
            "Should have viewQuery for directive with viewQueries, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("\u{0275}\u{0275}viewQuery"),
            "Should call ɵɵviewQuery, got:\n{}",
            result.code
        );
    }

    /// Issue #70: Directive with both queries and viewQueries
    #[test]
    fn test_link_directive_with_both_queries() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyDirective {
}
MyDirective.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyDirective, selector: "[myDir]", isStandalone: true, queries: [{ propertyName: "items", predicate: SomeComponent, descendants: true }], viewQueries: [{ propertyName: "myRef", predicate: ["myRef"], first: true }] });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("contentQueries:"),
            "Should have contentQueries, got:\n{}",
            result.code
        );
        assert!(result.code.contains("viewQuery:"), "Should have viewQuery, got:\n{}", result.code);
    }

    /// Issue #72: Directive host bindings (properties + listeners) must produce hostVars + hostBindings
    /// Same as components, directives like RouterLink need host bindings compiled.
    #[test]
    fn test_link_directive_with_host_bindings() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class RouterLink {
}
RouterLink.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: RouterLink, selector: "a[routerLink],area[routerLink]", isStandalone: true, inputs: { routerLink: "routerLink", target: "target" }, host: { properties: { "attr.target": "this.target", "attr.href": "this.href" }, listeners: { "click": "onClick($event)" } } });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        // Should have hostVars for the 2 property bindings
        assert!(
            result.code.contains("hostVars:"),
            "Should contain hostVars for directive host property bindings, got:\n{}",
            result.code
        );
        // Should have hostBindings function
        assert!(
            result.code.contains("hostBindings:"),
            "Should contain hostBindings function for directive, got:\n{}",
            result.code
        );
        // Should have proper context property access
        assert!(
            result.code.contains("ctx.target"),
            "Should contain properly compiled ctx.target, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("ctx.href"),
            "Should contain properly compiled ctx.href, got:\n{}",
            result.code
        );
    }

    /// Issue #72: Directive with host listeners should compile event handlers
    #[test]
    fn test_link_directive_with_host_listeners() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyDirective {
}
MyDirective.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyDirective, selector: "[myDir]", isStandalone: true, host: { listeners: { "click": "handleClick($event)" } } });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("hostBindings:"),
            "Should contain hostBindings for directive listener, got:\n{}",
            result.code
        );
    }

    /// Issue #72: Directive with only host attributes (no properties/listeners) should still work
    #[test]
    fn test_link_directive_with_host_attrs_only() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyDirective {
}
MyDirective.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyDirective, selector: "[myDir]", isStandalone: true, host: { attributes: { "role": "button" } } });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("hostAttrs:"),
            "Should contain hostAttrs for directive, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("\"role\""),
            "Should contain role attribute, got:\n{}",
            result.code
        );
    }

    /// Issue #72: Signal-based directive should emit signals: true
    #[test]
    fn test_link_directive_with_signals() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyDirective {
}
MyDirective.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "17.0.0", version: "20.0.0", ngImport: i0, type: MyDirective, selector: "[myDir]", isStandalone: true, isSignal: true, inputs: { value: { classPropertyName: "value", publicName: "value", isSignal: true, isRequired: true, transformFunction: null } } });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("signals: true"),
            "Signal directive should have signals: true, got:\n{}",
            result.code
        );
    }

    /// Issue #72: Signal-based component should emit signals: true
    #[test]
    fn test_link_component_with_signals() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComponent {
}
MyComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "17.0.0", version: "20.0.0", ngImport: i0, type: MyComponent, selector: "my-comp", isStandalone: true, isSignal: true, inputs: { value: { classPropertyName: "value", publicName: "value", isSignal: true, isRequired: true, transformFunction: null } }, template: "<div></div>" });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("signals: true"),
            "Signal component should have signals: true, got:\n{}",
            result.code
        );
    }

    /// Non-signal directive should NOT emit signals: true
    #[test]
    fn test_link_directive_without_signals() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyDirective {
}
MyDirective.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyDirective, selector: "[myDir]", isStandalone: true });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            !result.code.contains("signals:"),
            "Non-signal directive should not have signals property, got:\n{}",
            result.code
        );
    }

    /// Issue #71: Feature ordering — HostDirectivesFeature must come after ProvidersFeature
    /// and before InheritDefinitionFeature
    #[test]
    fn test_features_order_with_host_directives() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComp {
}
MyComp.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyComp, selector: "my-comp", providers: [SomeProvider], hostDirectives: [{ directive: SomeDirective }], usesInheritance: true, usesOnChanges: true, template: "<div></div>" });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        let code = &result.code;
        let providers_pos = code.find("ProvidersFeature").expect("should have ProvidersFeature");
        let host_dir_pos =
            code.find("HostDirectivesFeature").expect("should have HostDirectivesFeature");
        let inherit_pos =
            code.find("InheritDefinitionFeature").expect("should have InheritDefinitionFeature");
        let on_changes_pos =
            code.find("NgOnChangesFeature").expect("should have NgOnChangesFeature");
        assert!(
            providers_pos < host_dir_pos,
            "ProvidersFeature must come before HostDirectivesFeature"
        );
        assert!(
            host_dir_pos < inherit_pos,
            "HostDirectivesFeature must come before InheritDefinitionFeature"
        );
        assert!(
            inherit_pos < on_changes_pos,
            "InheritDefinitionFeature must come before NgOnChangesFeature"
        );
    }

    // === Issue #87: Version-aware standalone defaulting ===

    #[test]
    fn test_link_component_v12_defaults_standalone_false() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComponent {}
MyComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "12.0.0", version: "12.0.5", ngImport: i0, type: MyComponent, selector: "my-comp", template: "<div>Hello</div>" });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("standalone: false"),
            "v12 component without isStandalone should default to false, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_component_v18_defaults_standalone_false() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComponent {}
MyComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "18.2.0", ngImport: i0, type: MyComponent, selector: "my-comp", template: "<div>Hello</div>" });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("standalone: false"),
            "v18 component without isStandalone should default to false, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_component_v19_defaults_standalone_true() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComponent {}
MyComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "19.0.0", ngImport: i0, type: MyComponent, selector: "my-comp", template: "<div>Hello</div>" });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            !result.code.contains("standalone"),
            "v19 component without isStandalone should omit standalone (true is default), got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_component_v20_defaults_standalone_true() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComponent {}
MyComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyComponent, selector: "my-comp", template: "<div>Hello</div>" });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            !result.code.contains("standalone"),
            "v20 component without isStandalone should omit standalone (true is default), got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_component_placeholder_defaults_standalone_true() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComponent {}
MyComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "0.0.0-PLACEHOLDER", ngImport: i0, type: MyComponent, selector: "my-comp", template: "<div>Hello</div>" });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            !result.code.contains("standalone"),
            "0.0.0-PLACEHOLDER component without isStandalone should omit standalone (true is default), got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_component_explicit_standalone_overrides_version() {
        let allocator = Allocator::default();
        // v12 but explicitly standalone: true
        let code = r#"
import * as i0 from "@angular/core";
class MyComponent {}
MyComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "12.0.0", version: "12.0.5", ngImport: i0, type: MyComponent, selector: "my-comp", isStandalone: true, template: "<div>Hello</div>" });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            !result.code.contains("standalone"),
            "Explicit isStandalone: true should omit standalone (true is default), got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_directive_v12_defaults_standalone_false() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class NgIf {}
NgIf.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "12.0.0", version: "12.0.5", ngImport: i0, type: NgIf, selector: "[ngIf]" });
"#;
        let result = link(&allocator, code, "common.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("standalone: false"),
            "v12 directive without isStandalone should default to false, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_directive_v19_defaults_standalone_true() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyDir {}
MyDir.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "19.0.0", ngImport: i0, type: MyDir, selector: "[myDir]" });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            !result.code.contains("standalone"),
            "v19 directive without isStandalone should omit standalone (true is default), got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_pipe_v12_defaults_standalone_false() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class AsyncPipe {}
AsyncPipe.ɵpipe = i0.ɵɵngDeclarePipe({ minVersion: "12.0.0", version: "12.0.5", ngImport: i0, type: AsyncPipe, name: "async" });
"#;
        let result = link(&allocator, code, "common.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("standalone: false"),
            "v12 pipe without isStandalone should default to false, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_pipe_v19_defaults_standalone_true() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class AsyncPipe {}
AsyncPipe.ɵpipe = i0.ɵɵngDeclarePipe({ minVersion: "14.0.0", version: "19.0.0", ngImport: i0, type: AsyncPipe, name: "async" });
"#;
        let result = link(&allocator, code, "common.mjs");
        assert!(result.linked);
        assert!(
            !result.code.contains("standalone"),
            "v19 pipe without isStandalone should omit standalone (true is default), got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_component_v19_prerelease_defaults_standalone_true() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComponent {}
MyComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "19.0.0-rc.1", ngImport: i0, type: MyComponent, selector: "my-comp", template: "<div>Hello</div>" });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            !result.code.contains("standalone"),
            "v19.0.0-rc.1 component without isStandalone should omit standalone (true is default), got:\n{}",
            result.code
        );
    }

    // === standalone: true should be omitted (true is runtime default) ===

    #[test]
    fn test_link_pipe_standalone_true_omitted() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class AsyncPipe {}
AsyncPipe.ɵpipe = i0.ɵɵngDeclarePipe({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: AsyncPipe, name: "async" });
"#;
        let result = link(&allocator, code, "common.mjs");
        assert!(result.linked);
        assert!(
            !result.code.contains("standalone"),
            "v20 pipe defaulting to standalone true should NOT emit standalone at all, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_directive_standalone_true_omitted() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyDir {}
MyDir.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyDir, selector: "[myDir]" });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            !result.code.contains("standalone"),
            "v20 directive defaulting to standalone true should NOT emit standalone at all, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_pipe_standalone_false_emitted() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class AsyncPipe {}
AsyncPipe.ɵpipe = i0.ɵɵngDeclarePipe({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: AsyncPipe, isStandalone: false, name: "async" });
"#;
        let result = link(&allocator, code, "common.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("standalone: false"),
            "Pipe with explicit isStandalone: false should emit standalone: false, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_injector_no_type_property() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class AppModule {}
AppModule.ɵinj = i0.ɵɵngDeclareInjector({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: AppModule, providers: [SomeService], imports: [CommonModule] });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            !result.code.contains("type:"),
            "defineInjector output should NOT contain type property, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("providers:"),
            "defineInjector output should contain providers, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("imports:"),
            "defineInjector output should contain imports, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_ng_module_includes_declarations_imports_exports() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyModule {
}
MyModule.ɵmod = i0.ɵɵngDeclareNgModule({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyModule, declarations: [FooComponent], imports: [CommonModule], exports: [FooComponent] });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should have linked the declaration");
        assert!(
            result.code.contains("defineNgModule"),
            "Should contain defineNgModule, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("type: MyModule"),
            "Should contain type, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("declarations: () => [FooComponent]"),
            "Should contain declarations for runtime scope resolution, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("imports: () => [CommonModule]"),
            "Should contain imports, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("exports: () => [FooComponent]"),
            "Should contain exports for standalone component pipe/directive scope, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_ng_module_translate_module_regression() {
        // Regression test for issue #94: NG0302 TranslatePipe not found.
        // The linker must include declarations and exports so that standalone components
        // importing TranslateModule can resolve the 'translate' pipe at runtime.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class TranslatePipe {}
TranslatePipe.ɵpipe = i0.ɵɵngDeclarePipe({ minVersion: "14.0.0", version: "16.0.0", ngImport: i0, type: TranslatePipe, name: "translate", pure: false });
class TranslateDirective {}
TranslateDirective.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "16.0.0", type: TranslateDirective, selector: "[translate],[ngx-translate]", ngImport: i0 });
class TranslateModule {}
TranslateModule.ɵmod = i0.ɵɵngDeclareNgModule({ minVersion: "14.0.0", version: "16.0.0", ngImport: i0, type: TranslateModule, declarations: [TranslatePipe, TranslateDirective], exports: [TranslatePipe, TranslateDirective] });
"#;
        let result = link(&allocator, code, "ngx-translate-core.mjs");
        assert!(result.linked, "Should have linked the declarations");
        assert!(
            result.code.contains("declarations: () => [TranslatePipe, TranslateDirective]"),
            "ɵɵdefineNgModule must include declarations, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("exports: () => [TranslatePipe, TranslateDirective]"),
            "ɵɵdefineNgModule must include exports so standalone components can resolve TranslatePipe, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_ng_module_includes_bootstrap() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class AppModule {
}
AppModule.ɵmod = i0.ɵɵngDeclareNgModule({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: AppModule, bootstrap: [AppComponent], declarations: [AppComponent] });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should have linked the declaration");
        // Read when the module bootstraps, as Angular's linker writes it.
        assert!(
            result.code.contains("bootstrap: [AppComponent], declarations: () => [AppComponent]"),
            "Should contain bootstrap, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_ng_module_includes_id() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyModule {
}
MyModule.ɵmod = i0.ɵɵngDeclareNgModule({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyModule, id: 'my-mod' });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should have linked the declaration");
        assert!(
            result.code.contains("id:"),
            "Should contain id when present, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("'my-mod'"),
            "Should contain the id value, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("registerNgModuleType(MyModule, 'my-mod')"),
            "Should call registerNgModuleType with type and id, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("(() => {") && result.code.contains("})()"),
            "Should be wrapped in an IIFE when id is present, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_ng_module_no_iife_without_id() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class AppModule {
}
AppModule.ɵmod = i0.ɵɵngDeclareNgModule({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: AppModule });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should have linked the declaration");
        assert!(
            !result.code.contains("registerNgModuleType"),
            "Should NOT call registerNgModuleType without id, got:\n{}",
            result.code
        );
        assert!(
            !result.code.contains("(() =>"),
            "Should NOT be wrapped in an IIFE without id, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_injectable_use_value_conditional_factory() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {
}
MyService.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, useValue: 'hello', providedIn: 'root' });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("__ngFactoryType__"),
            "useValue should use conditional factory with __ngFactoryType__, got: {}",
            result.code
        );
        assert!(
            result.code.contains("__ngConditionalFactory__"),
            "useValue should use __ngConditionalFactory__, got: {}",
            result.code
        );
        assert!(
            result.code.contains("__ngFactoryType__ || MyService"),
            "useValue expression case should use __ngFactoryType__ || TypeName, got: {}",
            result.code
        );
        assert!(
            result.code.contains("'hello'"),
            "useValue should contain the value in else branch, got: {}",
            result.code
        );
    }

    #[test]
    fn test_link_injectable_use_existing_conditional_factory() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {
}
MyService.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, useExisting: OtherToken, providedIn: 'root' });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("__ngFactoryType__"),
            "useExisting should use conditional factory with __ngFactoryType__, got: {}",
            result.code
        );
        assert!(
            result.code.contains("__ngConditionalFactory__"),
            "useExisting should use __ngConditionalFactory__, got: {}",
            result.code
        );
        assert!(
            result.code.contains("__ngFactoryType__ || MyService"),
            "useExisting expression case should use __ngFactoryType__ || TypeName, got: {}",
            result.code
        );
        assert!(
            result.code.contains("\u{0275}\u{0275}inject(OtherToken)"),
            "useExisting should contain inject call in else branch, got: {}",
            result.code
        );
    }

    #[test]
    fn test_link_injectable_use_factory_no_deps_wrapped() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {
}
MyService.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, useFactory: myFactory, providedIn: 'root' });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("() => (myFactory)()"),
            "useFactory without deps should be wrapped in arrow function with protective parens, got: {}",
            result.code
        );
    }

    #[test]
    fn test_link_injectable_use_factory_with_deps_conditional() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {
}
MyService.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, useFactory: myFactory, deps: [{ token: i0.Injector }], providedIn: 'root' });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("__ngFactoryType__"),
            "useFactory with deps should use conditional factory with __ngFactoryType__, got: {}",
            result.code
        );
        assert!(
            result.code.contains("__ngConditionalFactory__"),
            "useFactory with deps should use __ngConditionalFactory__, got: {}",
            result.code
        );
        // Delegated mode: just __ngFactoryType__, NOT __ngFactoryType__ || TypeName
        assert!(
            result.code.contains("new (__ngFactoryType__)()"),
            "useFactory with deps (delegated) should use new (__ngFactoryType__)(), got: {}",
            result.code
        );
        assert!(
            !result.code.contains("__ngFactoryType__ || MyService"),
            "useFactory with deps (delegated) should NOT use || TypeName fallback, got: {}",
            result.code
        );
    }

    #[test]
    fn test_link_injectable_use_class_with_deps_conditional() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {
}
MyService.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, useClass: OtherClass, deps: [{ token: i0.Injector }], providedIn: 'root' });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("__ngFactoryType__"),
            "useClass with deps should use conditional factory with __ngFactoryType__, got: {}",
            result.code
        );
        assert!(
            result.code.contains("__ngConditionalFactory__"),
            "useClass with deps should use __ngConditionalFactory__, got: {}",
            result.code
        );
        // Delegated mode: just __ngFactoryType__, NOT __ngFactoryType__ || TypeName
        assert!(
            result.code.contains("new (__ngFactoryType__)()"),
            "useClass with deps (delegated) should use new (__ngFactoryType__)(), got: {}",
            result.code
        );
        assert!(
            result.code.contains("new (OtherClass)"),
            "useClass with deps else branch should use new (OtherClass)(deps), got: {}",
            result.code
        );
    }

    #[test]
    fn test_link_injectable_use_class_same_type_no_deps_ngfactory_type() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {
}
MyService.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, useClass: MyService, providedIn: 'root' });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("__ngFactoryType__"),
            "useClass===type without deps should have __ngFactoryType__ param, got: {}",
            result.code
        );
        assert!(
            result.code.contains("__ngFactoryType__ || MyService"),
            "useClass===type without deps should use __ngFactoryType__ || TypeName, got: {}",
            result.code
        );
    }

    /// Issue #88: Old-style `directives` field (v12-v13) should be extracted into `dependencies`
    #[test]
    fn test_link_component_v12_with_old_style_directives() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
import * as i1 from "@angular/common";
class OverlayPanel {
}
OverlayPanel.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "12.0.0", version: "12.0.5", ngImport: i0, type: OverlayPanel, selector: "p-overlayPanel", template: "<div *ngIf=\"render\">Hello</div>", directives: [{ type: i1.NgIf, selector: "[ngIf]", inputs: ["ngIf", "ngIfThen", "ngIfElse"] }, { type: i1.NgClass, selector: "[ngClass]", inputs: ["class", "ngClass"] }] });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should be linked");
        assert!(
            result.code.contains("dependencies: [i1.NgIf, i1.NgClass]"),
            "Should extract directive types into dependencies array, got:\n{}",
            result.code
        );
    }

    /// Issue #88: Old-style `components` field (v12-v13) should be extracted into `dependencies`
    #[test]
    fn test_link_component_v12_with_old_style_components() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
import * as i1 from "./child";
class ParentComponent {
}
ParentComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "12.0.0", version: "12.0.5", ngImport: i0, type: ParentComponent, selector: "app-parent", template: "<my-child></my-child>", components: [{ type: i1.ChildComponent, selector: "my-child" }] });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should be linked");
        assert!(
            result.code.contains("dependencies: [i1.ChildComponent]"),
            "Should extract component types into dependencies array, got:\n{}",
            result.code
        );
    }

    /// Issue #88: Old-style `pipes` object (v12-v13) should be extracted into `dependencies`
    #[test]
    fn test_link_component_v12_with_old_style_pipes() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
import * as i1 from "@angular/common";
class MyComponent {
}
MyComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "12.0.0", version: "12.0.5", ngImport: i0, type: MyComponent, selector: "my-comp", template: "<div>{{ value | async }}</div>", pipes: { async: i1.AsyncPipe } });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should be linked");
        assert!(
            result.code.contains("dependencies: [i1.AsyncPipe]"),
            "Should extract pipe types into dependencies array, got:\n{}",
            result.code
        );
    }

    /// Issue #88: Mixed old-style fields — directives + components + pipes combined
    #[test]
    fn test_link_component_v12_with_mixed_old_style_deps() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
import * as i1 from "@angular/common";
import * as i2 from "./child";
class MyComponent {
}
MyComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "12.0.0", version: "12.0.5", ngImport: i0, type: MyComponent, selector: "my-comp", template: "<div *ngIf=\"x\"><my-child></my-child>{{ val | async }}</div>", directives: [{ type: i1.NgIf, selector: "[ngIf]" }], components: [{ type: i2.ChildComponent, selector: "my-child" }], pipes: { async: i1.AsyncPipe } });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should be linked");
        assert!(
            result.code.contains("dependencies: [i1.NgIf, i2.ChildComponent, i1.AsyncPipe]"),
            "Should extract all dependency types into dependencies array, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_ng_module_lazy_list_keeps_its_value() {
        // A sequence or an object literal returned is the arrow's value, not its last
        // argument or its block.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class M {}
M.ɵmod = i0.ɵɵngDeclareNgModule({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: M, declarations: function() { return foo(), [A]; }, imports: () => { return {a: A}; }, exports: SHARED });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.code.contains("declarations: () => (foo(), [A])"), "{}", result.code);
        assert!(result.code.contains("imports: () => ({a: A})"), "{}", result.code);
        assert!(result.code.contains("exports: () => SHARED"), "{}", result.code);
    }

    #[test]
    fn test_link_ng_module_forward_declarations() {
        // When any of bootstrap/declarations/imports/exports is function-wrapped,
        // ALL arrays should be wrapped in `() => ...`, bootstrap included.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyModule {}
MyModule.ɵmod = i0.ɵɵngDeclareNgModule({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyModule, bootstrap: [AppComponent], declarations: function() { return [FooComponent]; }, imports: [CommonModule], exports: [FooComponent] });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should have linked the declaration");
        // declarations was function-wrapped, so ALL arrays should be wrapped
        assert!(
            result.code.contains("declarations: () => [FooComponent]"),
            "declarations should be wrapped, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("imports: () => [CommonModule]"),
            "imports should also be wrapped when containsForwardDecls, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("exports: () => [FooComponent]"),
            "exports should also be wrapped when containsForwardDecls, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("bootstrap: () => [AppComponent]"),
            "bootstrap should also be wrapped when containsForwardDecls, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_injectable_forward_ref_use_class() {
        // forwardRef in useClass should be unwrapped
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {}
MyService.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, useClass: forwardRef(function() { return OtherService; }) });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should have linked");
        // forwardRef should be unwrapped — useClass should reference OtherService directly
        assert!(
            result.code.contains("OtherService"),
            "Should contain unwrapped OtherService, got:\n{}",
            result.code
        );
        assert!(
            !result.code.contains("forwardRef"),
            "Should NOT contain forwardRef wrapper, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_injectable_forward_ref_provided_in() {
        // forwardRef in providedIn should be unwrapped
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {}
MyService.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, providedIn: forwardRef(function() { return SomeModule; }) });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should have linked");
        assert!(
            result.code.contains("providedIn: SomeModule"),
            "providedIn should have forwardRef unwrapped, got:\n{}",
            result.code
        );
    }

    // Angular's own fesm bundles reference core through the `i0` namespace import,
    // so every forwardRef they ship is `i0.forwardRef(...)` rather than a bare
    // `forwardRef(...)`. The TS linker matches on `callee.getSymbolName()`, which
    // returns the property name for a member expression, so both forms unwrap.

    #[test]
    fn test_link_injectable_namespaced_forward_ref_use_class() {
        // Mirrors `@angular/forms/signals`' InputValidityMonitor, whose root provider
        // is declared as `useClass: i0.forwardRef(() => AnimationInputValidityMonitor)`.
        // Leaving the wrapper in place emits `forwardRef(() => X).ɵfac(...)`, and
        // `forwardRef` returns the arrow function it was handed — so `.ɵfac` is
        // undefined and the provider throws the first time it is instantiated.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class InputValidityMonitor {}
InputValidityMonitor.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: InputValidityMonitor, providedIn: 'root', useClass: i0.forwardRef(() => AnimationInputValidityMonitor) });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should have linked");
        assert!(
            result.code.contains("AnimationInputValidityMonitor.ɵfac(__ngFactoryType__)"),
            "Should delegate to the unwrapped class's factory, got:\n{}",
            result.code
        );
        assert!(
            !result.code.contains("forwardRef"),
            "Should NOT contain forwardRef wrapper, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_injectable_namespaced_forward_ref_provided_in() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {}
MyService.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, providedIn: i0.forwardRef(() => SomeModule) });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should have linked");
        assert!(
            result.code.contains("providedIn: SomeModule"),
            "providedIn should have forwardRef unwrapped, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_injectable_namespaced_forward_ref_use_existing() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {}
MyService.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, useExisting: i0.forwardRef(() => OtherService) });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should have linked");
        assert!(
            result.code.contains("ɵɵinject(OtherService)"),
            "useExisting should have forwardRef unwrapped, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_injectable_namespaced_forward_ref_use_value() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {}
MyService.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, useValue: i0.forwardRef(() => DEFAULT_CONFIG) });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should have linked");
        assert!(
            result.code.contains("DEFAULT_CONFIG"),
            "useValue should have forwardRef unwrapped, got:\n{}",
            result.code
        );
        assert!(
            !result.code.contains("forwardRef"),
            "Should NOT contain forwardRef wrapper, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_injectable_namespaced_forward_ref_use_class_with_deps() {
        // `useClass` + `deps` takes the delegated-conditional-factory path, which
        // instantiates via `new (useClass)(...)` rather than delegating to `ɵfac`.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {}
MyService.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, useClass: i0.forwardRef(() => OtherService), deps: [{ token: Dep1 }] });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should have linked");
        assert!(
            result.code.contains("new (OtherService)"),
            "useClass-with-deps should instantiate the unwrapped class, got:\n{}",
            result.code
        );
        assert!(
            !result.code.contains("forwardRef"),
            "Should NOT contain forwardRef wrapper, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_query_predicate_namespaced_forward_ref() {
        // TS linker: `predicate = extractForwardRef(predicateExpr)` in
        // partial_directive_linker_1.ts, so query predicates unwrap too.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComp {}
MyComp.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyComp, selector: "my-comp", template: "<div></div>", isStandalone: true, viewQueries: [{ propertyName: "child", first: true, predicate: i0.forwardRef(() => ChildDir), descendants: true }] });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should have linked");
        assert!(
            !result.code.contains("forwardRef"),
            "Query predicate should have forwardRef unwrapped, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("ChildDir"),
            "Query predicate should reference the unwrapped type, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_component_old_style_pipes_namespaced_forward_ref() {
        // v12–v13 partial declarations use a `pipes` object rather than the
        // unified `dependencies` array — a separate extract_forward_ref call site.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComp {}
MyComp.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "12.0.0", version: "12.0.0", ngImport: i0, type: MyComp, selector: "my-comp", template: "<div></div>", pipes: { "myPipe": i0.forwardRef(() => MyPipe) } });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should have linked");
        assert!(
            !result.code.contains("forwardRef"),
            "Old-style pipes should have forwardRef unwrapped, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("dependencies: () => [MyPipe]"),
            "forwardRef in pipes should force closure emit mode, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_injectable_use_factory_forward_ref_is_not_unwrapped() {
        // Guard: the TS linker reads `useFactory` with `getOpaque()`, deliberately
        // NOT `extractForwardRef` — a factory is already lazy, so unwrapping it
        // would change evaluation order. Keep the wrapper.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {}
MyService.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, useFactory: i0.forwardRef(() => makeService) });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should have linked");
        assert!(
            result.code.contains("forwardRef"),
            "useFactory must keep its forwardRef wrapper, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_injectable_non_forward_ref_member_call_is_untouched() {
        // Guard against over-matching: only a callee *named* `forwardRef` unwraps.
        // Any other member call is passed through verbatim.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {}
MyService.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, useValue: config.getDefault(() => Fallback) });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should have linked");
        assert!(
            result.code.contains("config.getDefault(() => Fallback)"),
            "Non-forwardRef call should pass through verbatim, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_component_dependency_namespaced_forward_ref() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComp {}
MyComp.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyComp, selector: "my-comp", template: "<div></div>", isStandalone: true, dependencies: [{ kind: "directive", type: i0.forwardRef(() => FooDir), selector: "foo" }] });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should have linked");
        assert!(
            !result.code.contains("forwardRef"),
            "Should NOT contain forwardRef, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("dependencies: () => [FooDir]"),
            "Should wrap deps in closure when forwardRef detected, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_component_dependency_forward_ref() {
        // forwardRef in dependency type should be unwrapped, and deps wrapped in closure
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComp {}
MyComp.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyComp, selector: "my-comp", template: "<div></div>", isStandalone: true, dependencies: [{ kind: "directive", type: forwardRef(function() { return FooDir; }), selector: "foo" }, { kind: "directive", type: BarDir, selector: "bar" }] });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should have linked");
        // forwardRef should be unwrapped
        assert!(
            !result.code.contains("forwardRef"),
            "Should NOT contain forwardRef, got:\n{}",
            result.code
        );
        // When any dep uses forwardRef, entire array should use closure emit mode
        assert!(
            result.code.contains("dependencies: () => [FooDir, BarDir]"),
            "Should wrap deps in closure when forwardRef detected, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_query_emit_distinct_changes_only() {
        // emitDistinctChangesOnly should be read from metadata (default: true)
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyDir {}
MyDir.ɵdir = i0.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "20.0.0", ngImport: i0, type: MyDir, selector: "[myDir]", queries: [{ propertyName: "items", predicate: FooComponent, first: false, descendants: true, emitDistinctChangesOnly: false }] });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should have linked");
        // emitDistinctChangesOnly=false means flags should NOT have bit 4 set
        // DESCENDANTS=1 is set, so flags should be 1
        assert!(
            result.code.contains("contentQuery(dirIndex, FooComponent, 1)"),
            "Flags should be 1 (DESCENDANTS only, no EMIT_DISTINCT_CHANGES_ONLY), got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_unicode_escaped_identifiers() {
        // esbuild's default `--charset=ascii` writes `ɵ` in identifiers as `\u0275`.
        let utf8 = r#"
import * as e from "@angular/core";
class Hi { static ɵfac = e.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "21.0.0", ngImport: e, type: Hi, deps: [], target: e.ɵɵFactoryTarget.Directive }); static ɵdir = e.ɵɵngDeclareDirective({ minVersion: "14.0.0", version: "21.0.0", type: Hi, isStandalone: true, selector: "[libHi]", inputs: { on: "on" }, host: { properties: { "class.on": "on" } }, ngImport: e }); }
e.ɵɵngDeclareClassMetadata({ minVersion: "12.0.0", version: "21.0.0", ngImport: e, type: Hi, decorators: [{ type: Directive, args: [{ selector: "[libHi]" }] }] });
class Greet { static ɵcmp = e.ɵɵngDeclareComponent({ minVersion: "17.0.0", version: "21.0.0", type: Greet, isStandalone: true, selector: "lib-greet", ngImport: e, template: '<p [title]="name">Hello {{ name }}</p>' }); }
"#;
        let escaped = utf8.replace('\u{0275}', "\\u0275");
        let allocator = Allocator::default();
        let expected = link(&allocator, utf8, "test.mjs");
        let result = link(&allocator, &escaped, "test.mjs");
        assert!(expected.linked);
        assert!(result.linked, "Escaped input should be linked, got:\n{}", result.code);
        assert_eq!(result.code.replace("\\u0275", "\u{0275}"), expected.code);
    }
}
