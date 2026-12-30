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
//! In a library that is compiled in full mode, there is only the `exports` of its NgModules to
//! keep: see [`DeclarationCollector::keep_ng_module_exports`].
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
    CallExpression, Decorator, ExportDefaultDeclaration, Expression, ExpressionStatement, Function,
    IdentifierReference, LogicalExpression, MethodDefinition, ObjectMethodProperty, Program,
    Statement,
};
use oxc_ast_visit::{Visit, walk};
use oxc_diagnostics::OxcDiagnostic;
use oxc_parser::Parser;
use oxc_semantic::{Scoping, SemanticBuilder};
use oxc_span::{GetSpan, SourceType, Span};
use oxc_syntax::operator::LogicalOperator;
use oxc_syntax::reference::ReferenceId;
use oxc_syntax::scope::{ScopeFlags, ScopeId};
use rustc_hash::FxHashMap;

use crate::AngularVersion;
use crate::diagnostics::with_parser_position;
use crate::directive::split_query_predicate;
use crate::optimizer::Edit;
use crate::output::ast::{
    DeclareVarStmt, LiteralArrayExpr, LiteralExpr, LiteralValue, OutputExpression, OutputStatement,
    StmtModifier,
};
use crate::output::emitter::escape_string_for_linker;
use crate::output::emitter::is_left_hand_side_source;
use crate::output::emitter::{JsEmitter, ts_ignore_comment};
use crate::output::source_map::EmittedCode;
use crate::parser::{InterpolationMarkers, source_fits, too_deep_source};
use crate::pipeline::constant_pool::{ConstantPool, SharedPool};
use crate::pipeline::emit::declare_pooled_constants_from;
use crate::pipeline::phases::parse_extracted_styles::parse_style_string;
use crate::pipeline::selector::{CssSelector, R3SelectorElement, parse_selector_to_r3_selector};
use crate::util::LineIndex;

mod ast;

use ast::{AstObject, AstValue, LinkError, into_object_order};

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

/// What ngtsc writes for an NgModule in full mode.
const DEFINE_NG_MODULE: &str = "\u{0275}\u{0275}defineNgModule";
const SET_NG_MODULE_SCOPE: &str = "\u{0275}\u{0275}setNgModuleScope";

/// Result of linking an Angular package file.
#[derive(Debug, Clone, Default)]
pub struct LinkResult {
    /// The linked code.
    pub code: String,
    /// Source map (if enabled).
    pub map: Option<String>,
    /// Whether any declarations were linked, or the `exports` of an NgModule kept.
    pub linked: bool,
    /// The error of each declaration that can't be linked: its metadata doesn't have the
    /// expected shape, its `host` or template has errors, or it needs a newer Angular. That
    /// declaration stays as it is; a build should fail on them, as Angular's linker throws a
    /// `FatalLinkerError`.
    pub errors: Vec<OxcDiagnostic>,
    /// The declarations that need a newer Angular, with
    /// [`UnknownDeclarationVersionHandling::Warn`]. They are linked.
    pub warnings: Vec<OxcDiagnostic>,
}

/// What to do about a declaration whose `minVersion` is newer than the application's Angular,
/// like Angular's linker option of the same name.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum UnknownDeclarationVersionHandling {
    /// Link it without a word.
    Ignore,
    /// Link it with a warning.
    Warn,
    /// Report an error and leave the declaration as it is.
    #[default]
    Error,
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

    /// Write the `declarations`, `imports` and `exports` of an NgModule for JIT compilation, as
    /// Angular's linker does with this option: as arrays, unless one of them holds a forward
    /// declaration. Without it, Angular's linker leaves them out and Oxc writes functions, unless
    /// [`Self::omit_ng_module_scope`] is set.
    pub linker_jit_mode: bool,

    /// Leave out the `declarations`, `imports` and `exports` of an NgModule, as Angular's linker
    /// does without [`Self::linker_jit_mode`], and those of a library in full mode. A bundler can
    /// then drop the directives and pipes that no template uses. Only for an application whose
    /// components list the ones they use (`TransformOptions::static_dependencies`).
    pub omit_ng_module_scope: bool,

    /// What to do about a declaration that needs a newer Angular than `angular_version`.
    /// Without a version there is nothing to compare, and all are linked.
    pub unknown_declaration_version_handling: UnknownDeclarationVersionHandling,
}

/// Link Angular partial declarations in a JavaScript file.
///
/// Scans the code for `ɵɵngDeclare*` calls and replaces them with their
/// fully compiled equivalents. Keeps what the NgModules of a library in full mode export, too.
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
    if !code.contains("ngDeclare") && !code.contains("setNgModuleScope") {
        return LinkResult { code: code.to_string(), ..LinkResult::default() };
    }
    if !source_fits(code) {
        return LinkResult {
            code: code.to_string(),
            errors: vec![too_deep_source()],
            ..LinkResult::default()
        };
    }

    let source_type = SourceType::from_path(filename).unwrap_or(SourceType::mjs());
    let parser_result = Parser::new(allocator, code, source_type).parse();

    if parser_result.fatal_error || !parser_result.diagnostics.is_empty() {
        return LinkResult { code: code.to_string(), ..LinkResult::default() };
    }

    let program = parser_result.program;
    let mut edits: Vec<Edit> = Vec::new();
    let mut diagnostics = LinkDiagnostics::default();

    // Walk all statements looking for ɵɵngDeclare* calls
    collect_declaration_edits(
        allocator,
        &program,
        code,
        filename,
        options,
        &mut edits,
        &mut diagnostics,
    );
    let LinkDiagnostics { errors, warnings } = diagnostics;

    if edits.is_empty() {
        return LinkResult { code: code.to_string(), map: None, linked: false, errors, warnings };
    }

    let (linked_code, map) = if options.sourcemap {
        crate::optimizer::apply_edits_with_sourcemap(code, edits, filename)
    } else {
        (crate::optimizer::apply_edits(code, edits), None)
    };

    LinkResult { code: linked_code, map, linked: true, errors, warnings }
}

/// See [`LinkResult`].
#[derive(Default)]
struct LinkDiagnostics {
    errors: Vec<OxcDiagnostic>,
    warnings: Vec<OxcDiagnostic>,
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
    diagnostics: &mut LinkDiagnostics,
) {
    let scoping = SemanticBuilder::new().build(program).semantic.into_scoping();
    let mut collector = DeclarationCollector {
        allocator,
        source,
        lines: LineIndex::of_file(source),
        filename,
        options,
        edits,
        diagnostics,
        statement_start: None,
        decorator: None,
        scoping,
        constant_scopes: FxHashMap::default(),
        method: None,
        linked_around: None,
        emit_scopes: FxHashMap::default(),
        ng_module: None,
    };
    collector.visit_program(program);
    // Like Angular's linker plugin when it leaves the file: each scope's
    // constants go once at its top
    for scope in collector.emit_scopes.into_values() {
        if !scope.statements_js.is_empty() {
            // After a declaration starting at the same place, so before its text
            let edit = Edit::insert_code(scope.insert_at, scope.statements_js).with_priority(1);
            collector.edits.push(edit);
        }
    }
}

/// The state of a constant pool carried from one declaration to the next, and
/// between the steps of one declaration.
#[derive(Default)]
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

    /// The state to go back to if the next declaration fails to link.
    fn save(&mut self) -> Self {
        Self { next_index: self.next_index, shared: self.shared.share() }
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
    statements_js: EmittedCode,
}

struct DeclarationCollector<'s, 'a> {
    allocator: &'a Allocator,
    source: &'s str,
    /// The lines of `source`, for the errors.
    lines: LineIndex<'s>,
    filename: &'s str,
    options: &'s LinkOptions,
    edits: &'s mut Vec<Edit>,
    diagnostics: &'s mut LinkDiagnostics,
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
    /// The linked code of the declaration whose arguments are being visited (see [`Self::link_nested`])
    linked_around: Option<EmittedCode>,
    emit_scopes: FxHashMap<ScopeId, EmitScope<'a>>,
    /// The last `ɵɵdefineNgModule` call: where its first property can go, and its scope
    ng_module: Option<(u32, ScopeId)>,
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
    fn constant_scope(&self, ng_import: AstValue<'_>) -> Option<ScopeId> {
        let mut expr = ng_import.expression();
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
    fn defer_deps_use_inner_binding(&self, meta: AstObject<'_>, scope: ScopeId) -> bool {
        let Some(deps) = meta.get("deferBlockDependencies") else { return false };
        let span = deps.span();
        let mut references = ReferenceCollector(Vec::new());
        references.visit_expression(deps.expression());
        references.0.into_iter().any(|reference| {
            let Some(symbol) = self.scoping.get_reference(reference).symbol_id() else {
                return false;
            };
            let symbol_scope = self.scoping.symbol_scope_id(symbol);
            // Neither visible from the top of `scope` nor bound in the functions themselves
            !self.scoping.scope_ancestors(scope).any(|ancestor| ancestor == symbol_scope)
                && !span.contains_inclusive(self.scoping.symbol_span(symbol))
        })
    }

    /// Links a declaration, or reports why it can't be.
    fn link(&mut self, name: &str, call: &CallExpression<'a>) -> Option<EmittedCode> {
        // Angular's plugin only takes a call whose arguments are all expressions
        if call.arguments.iter().any(oxc_ast::ast::Argument::is_spread) {
            return None;
        }
        match self.link_call(name, call) {
            Ok(linked) => Some(linked),
            Err(mut error) => {
                error.span.get_or_insert(call.span);
                let error = located_error(error, &self.lines, self.filename);
                self.diagnostics.errors.push(error);
                None
            }
        }
    }

    /// Links the declarations in the arguments of `call` that `linked`, its own linked code, has
    /// copied: Angular's plugin visits the code it puts in as well.
    fn link_nested(&mut self, call: &CallExpression<'a>, linked: EmittedCode) -> EmittedCode {
        if !linked.code.contains("ngDeclare") {
            return linked;
        }
        let edits = std::mem::take(self.edits);
        let around = self.linked_around.replace(linked);
        let statement_start = self.statement_start.take();
        let decorator = self.decorator.take();
        walk::walk_arguments(self, &call.arguments);
        self.decorator = decorator;
        self.statement_start = statement_start;
        let mut linked = std::mem::replace(&mut self.linked_around, around).unwrap_or_default();
        let mut nested = std::mem::replace(self.edits, edits);
        // A longer one can have the text of a shorter one in it
        nested.sort_by_key(|edit| std::cmp::Reverse(edit.end - edit.start));
        for Edit { start, end, replacement: code, marks, .. } in nested {
            let declaration = &self.source[start as usize..end as usize];
            linked.replace_all(declaration, &EmittedCode { code, marks });
        }
        linked
    }

    /// Links a declaration, with the pool of its constant scope or one of its own.
    fn link_call(
        &mut self,
        name: &str,
        call: &CallExpression<'a>,
    ) -> Result<EmittedCode, LinkError> {
        let [argument] = call.arguments.as_slice() else {
            return Err(LinkError::new(
                format!(
                    "Invalid function call: It should have only a single object literal argument, but contained {}.",
                    call.arguments.len()
                ),
                call.span,
            ));
        };
        let meta = AstValue::new(argument.to_expression()).object()?;
        let ng_import = meta.value("ngImport")?;
        self.check_version(meta, call.span)?;

        let Some(scope) = self
            .constant_scope(ng_import)
            .filter(|&scope| !self.defer_deps_use_inner_binding(meta, scope))
        else {
            // Angular's `LocalEmitScope`: the constants go in an IIFE with the definition
            let mut pool = LinkPool::default();
            let (mut definition, statements) = link_declaration(
                name,
                meta,
                ng_import,
                &self.lines,
                self.filename,
                self.options,
                self.allocator,
                &mut pool,
            )?;
            if !statements.is_empty() {
                // The IIFE only declares the constants and child template functions
                // of the pure define call, so it is pure too: without the annotation
                // bundlers would keep unused classes
                let mut iife = EmittedCode::from("/*@__PURE__*/ (function () {\n".to_string());
                iife.push_code(&statements);
                iife.push_str("\nreturn ");
                iife.push_code(&definition);
                iife.push_str(";\n})()");
                definition = iife;
            }
            self.map_lines(&mut definition, call);
            return Ok(definition);
        };
        let insert_at = self.constant_scopes[&scope];
        let emit_scope = self.emit_scopes.entry(scope).or_insert_with(|| EmitScope {
            insert_at,
            pool: LinkPool::default(),
            statements_js: EmittedCode::default(),
        });
        let saved = emit_scope.pool.save();
        let (mut definition, mut statements) = link_declaration(
            name,
            meta,
            ng_import,
            &self.lines,
            self.filename,
            self.options,
            self.allocator,
            &mut emit_scope.pool,
        )
        .inspect_err(|_| {
            // A declaration that fails to link pools nothing
            emit_scope.pool = saved;
        })?;
        if !statements.is_empty() {
            if self.options.sourcemap {
                statements.mark_lines(call.span.start);
            }
            emit_scope.statements_js.push_code(&statements);
        }
        self.map_lines(&mut definition, call);
        Ok(definition)
    }

    /// Like in the source map of the Angular CLI, each line of the linked code maps to the
    /// declaration, up to the code that a part of the template maps to.
    fn map_lines(&self, code: &mut EmittedCode, call: &CallExpression<'_>) {
        if self.options.sourcemap {
            code.mark_lines(call.span.start);
        }
    }

    /// The place for more properties in the definition of an NgModule.
    fn ng_module_definition(&self, call: &CallExpression<'a>) -> Option<(u32, ScopeId)> {
        let definition = AstValue::new(call.arguments.first()?.as_expression()?);
        let ty = definition.object().ok()?.get("type")?;
        let Expression::Identifier(ty) = ty.expression() else { return None };
        let scope = self.scoping.get_reference(ty.reference_id.get()?).scope_id();
        Some((definition.span().start + 1, scope))
    }

    /// Keeps what an NgModule of a library in full mode exports, for `guard && call`, where `call`
    /// sets its scope.
    ///
    /// ngtsc calls `ɵɵsetNgModuleScope` only if `ngJitMode` isn't `false`, as what it compiles
    /// lists the directives and pipes that it uses itself. A component compiled by Oxc gets them at
    /// run time, from the `exports` of the modules it imports. They go into the module's
    /// definition, which bundlers drop with an unused module, unlike the call.
    fn keep_ng_module_exports(&mut self, guard: &Expression<'a>, call: &CallExpression<'a>) {
        // The call follows the class. Minifiers can give the class another name inside it.
        let definition = self.ng_module.take();
        let scope = call.arguments.get(1).and_then(|scope| scope.as_expression());
        let scope = scope.and_then(|scope| AstValue::new(scope).object().ok());
        let exports = scope.and_then(|scope| scope.get("exports"));
        if scope.is_some() && exports.is_none() {
            return;
        }
        // Any other expression can give a list or a function: esbuild's `keepNames` writes
        // `exports: __name(() => [A], "exports")`
        let exports = exports.filter(|exports| exports.is_array() || exports.is_function());
        let definition = definition.zip(exports).filter(|&((_, scope), exports)| {
            let mut references = ReferenceCollector(Vec::new());
            references.visit_expression(exports.expression());
            references.0.iter().all(|&reference| {
                let symbol = self.scoping.get_reference(reference).symbol_id();
                symbol.is_some_and(|symbol| {
                    self.scoping.find_binding(scope, self.scoping.symbol_ident(symbol))
                        == Some(symbol)
                })
            })
        });
        let edit = match definition {
            Some(((insert_at, _), exports)) => {
                // Read lazily, as in `link_ng_module`
                let arrow = if exports.is_function() { "" } else { "() => " };
                let exports = exports.source(self.source);
                Edit::insert(insert_at, format!(" exports: {arrow}{exports},"))
            }
            // The definition can't have the `exports`, or their names mean something else in it
            None => Edit::replace(guard.span().start, guard.span().end, "true".to_string()),
        };
        self.edits.push(edit);
    }

    /// Checks that the application's Angular can link the declaration, like
    /// `PartialLinkerSelector.getLinker`: a `minVersion` newer than it is reported as
    /// [`LinkOptions::unknown_declaration_version_handling`] says. Prerelease tags don't count.
    fn check_version(&mut self, meta: AstObject<'_>, call: Span) -> Result<(), LinkError> {
        let min_version_value = meta.value("minVersion")?;
        let min_version = min_version_value.string()?;
        let version = meta.value("version")?.string()?;
        if version == PLACEHOLDER_VERSION {
            return Ok(());
        }
        let Some(needed) = parse_semver(&min_version) else {
            let message = format!("Invalid Version: {min_version}");
            return Err(LinkError::new(message, min_version_value.span()));
        };
        let is_known = self.options.angular_version.is_none_or(|v| {
            let linker = (u64::from(v.major), u64::from(v.minor), u64::from(v.patch));
            // An unpublished Angular has the version 0.0.0
            linker == (0, 0, 0) || (needed.major, needed.minor, needed.patch) <= linker
        });
        let handling = self.options.unknown_declaration_version_handling;
        if is_known || handling == UnknownDeclarationVersionHandling::Ignore {
            return Ok(());
        }
        let message = format!(
            "This application depends upon a library published using Angular version {version}, \
             which requires Angular version {min_version} or newer to work correctly.\n\
             Consider upgrading your application to use a more recent version of Angular."
        );
        if handling == UnknownDeclarationVersionHandling::Error {
            return Err(LinkError::new(message, call));
        }
        let warning = LinkError::new(
            format!("{message}\nAttempting to continue using this version of Angular."),
            call,
        );
        let warning = located_error(warning, &self.lines, self.filename);
        self.diagnostics.warnings.push(warning.with_severity(oxc_diagnostics::Severity::Warning));
        Ok(())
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
        // The text of a function in a declaration is replaced with it, so no constants go there
        if self.method != Some(func.span)
            && self.linked_around.is_none()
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

    fn visit_logical_expression(&mut self, expr: &LogicalExpression<'a>) {
        if expr.operator == LogicalOperator::And
            && !self.options.linker_jit_mode
            && !self.options.omit_ng_module_scope
            && let Expression::CallExpression(call) = expr.right.without_parentheses()
            && callee_name(call) == Some(SET_NG_MODULE_SCOPE)
            && expr.left.span().source_text(self.source).contains("ngJitMode")
        {
            self.keep_ng_module_exports(&expr.left, call);
        }
        walk::walk_logical_expression(self, expr);
    }

    fn visit_call_expression(&mut self, call: &CallExpression<'a>) {
        if callee_name(call) == Some(DEFINE_NG_MODULE) {
            self.ng_module = self.ng_module_definition(call);
        }
        if let Some(name) = get_declare_name(call)
            && self.linked_around.as_ref().is_none_or(|linked| {
                linked.code.contains(&self.source[call.span.start as usize..call.span.end as usize])
            })
            && let Some(linked) = self.link(name, call)
        {
            let mut linked = self.link_nested(call, linked);
            // A linked factory is a `function` expression: where it starts a longer statement, such as
            // `ɵɵngDeclareFactory(…).name;`, it would be read as a declaration, so it gets parentheses (and, in a
            // statement list, a `;` so that they do not call the line before)
            // `@function …` does not parse either
            let opening = if self.decorator.is_some_and(|expr| expr.start == call.span.start) {
                Some("(")
            } else if let Some((expr, is_statement)) = self.statement_start
                && expr.start == call.span.start
                && expr != call.span
            {
                Some(if is_statement { ";(" } else { "(" })
            } else {
                None
            };
            if let Some(opening) = opening {
                linked = linked.between(opening, ")");
                self.map_lines(&mut linked, call);
            }
            self.edits.push(Edit::replace_with_code(call.span.start, call.span.end, linked));
            return;
        }
        walk::walk_call_expression(self, call);
    }
}

/// The name of the function that a call calls.
///
/// The callee is read like Angular's linker plugin reads it (`getCalleeName`): a name, or a
/// member read by name or by a string. An optional call or member (`i0?.ɵɵngDeclareFactory()`)
/// is another node for Babel, and stays as it is.
fn callee_name<'a>(call: &'a CallExpression<'a>) -> Option<&'a str> {
    if call.optional {
        return None;
    }
    match call.callee.without_parentheses() {
        Expression::Identifier(ident) => Some(ident.name.as_str()),
        Expression::StaticMemberExpression(member) if !member.optional => {
            Some(member.property.name.as_str())
        }
        Expression::ComputedMemberExpression(member) if !member.optional => {
            match member.expression.without_parentheses() {
                Expression::StringLiteral(name) => name.value.as_str(),
                _ => None,
            }
        }
        _ => None,
    }
}

/// Check if a call expression is a ɵɵngDeclare* call and return the declaration name.
fn get_declare_name<'a>(call: &'a CallExpression<'a>) -> Option<&'a str> {
    match callee_name(call)? {
        name @ (DECLARE_FACTORY
        | DECLARE_INJECTABLE
        | DECLARE_SERVICE
        | DECLARE_INJECTOR
        | DECLARE_NG_MODULE
        | DECLARE_PIPE
        | DECLARE_DIRECTIVE
        | DECLARE_COMPONENT
        | DECLARE_CLASS_METADATA
        | DECLARE_CLASS_METADATA_ASYNC) => Some(name),
        _ => None,
    }
}

/// The version a declaration was compiled with, from its `version`.
enum DeclarationVersion {
    /// `0.0.0-PLACEHOLDER`, of a development build: the newest behaviour.
    Placeholder,
    Release(semver::Version),
    /// Not a version. Only a directive or component fails to link with it.
    Invalid,
}

impl DeclarationVersion {
    fn parse(version: &str) -> Self {
        if version == PLACEHOLDER_VERSION {
            return Self::Placeholder;
        }
        parse_semver(version).map_or(Self::Invalid, Self::Release)
    }

    /// Whether the version is `major.minor` or newer, whatever its prerelease tag.
    fn is_since(&self, major: u64, minor: u64) -> bool {
        match self {
            Self::Placeholder => true,
            Self::Release(version) => (version.major, version.minor) >= (major, minor),
            Self::Invalid => false,
        }
    }

    /// Whether a declaration without `isStandalone` is standalone (`getDefaultStandaloneValue`):
    /// from 19.0.0, whose own prereleases come before it.
    fn is_standalone_by_default(&self) -> bool {
        match self {
            Self::Placeholder => true,
            Self::Release(version) => *version >= semver::Version::new(19, 0, 0),
            Self::Invalid => false,
        }
    }
}

/// The version of a development build of Angular.
const PLACEHOLDER_VERSION: &str = "0.0.0-PLACEHOLDER";

/// A version as npm's `semver` reads it: trimmed, with an optional leading `v`.
fn parse_semver(version: &str) -> Option<semver::Version> {
    let version = version.trim();
    semver::Version::parse(version.strip_prefix('v').unwrap_or(version)).ok()
}

/// The class a declaration is for.
#[derive(Clone, Copy)]
struct DeclaredType<'a> {
    /// The name that names what's generated: the last one of `ns.Cmp`.
    name: &'a str,
    /// The expression that reads the class.
    source: &'a str,
}

impl<'a> DeclaredType<'a> {
    fn read(meta: AstObject<'a>, source: &'a str) -> Result<Self, LinkError> {
        let value = meta.value("type")?;
        let Some(name) = value.symbol_name() else {
            return Err(LinkError::new(
                "Unsupported type, its name could not be determined",
                value.span(),
            ));
        };
        let span = value.span();
        Ok(Self { name, source: &source[span.start as usize..span.end as usize] })
    }
}

/// Whether a component's or directive's template and host bindings link `?.`
/// the legacy way (`a == null ? null : a.b`, giving `null`) rather than
/// natively (giving `undefined`), like `legacyOptionalChaining` in Angular's
/// linker: for a declaration before v22, and always with a linker before
/// v22.0.0-next.10, which has no such option.
fn uses_legacy_optional_chaining(
    version: &DeclarationVersion,
    angular_version: Option<AngularVersion>,
) -> bool {
    angular_version.is_some_and(|version| !version.links_native_optional_chaining())
        || !version.is_since(22, 0)
}

/// What a factory creates, the `target` of a declaration (`FactoryTarget`).
#[derive(Clone, Copy, PartialEq, Eq)]
enum FactoryTarget {
    /// A directive or a component.
    Directive,
    Pipe,
    /// An injectable, an NgModule or a service.
    Injectable,
}

impl FactoryTarget {
    /// The target from the member of the enum that `value` reads (`parseEnum`).
    fn read(value: AstValue<'_>) -> Result<Self, LinkError> {
        match value.symbol_name() {
            Some("Directive" | "Component") => Ok(Self::Directive),
            Some("Pipe") => Ok(Self::Pipe),
            Some("Injectable" | "NgModule" | "Service") => Ok(Self::Injectable),
            // Angular prints the enum itself
            Some(_) => {
                Err(LinkError::new("Unsupported enum value for [object Object]", value.span()))
            }
            None => Err(LinkError::new("Expected value to have a symbol name", value.span())),
        }
    }
}

/// The inject calls for the `deps` of a factory or an injectable.
///
/// The `target` parameter determines the inject function and flags:
/// - Directive/Component/Pipe → `ɵɵdirectiveInject` (Pipe also adds ForPipe flag = 16)
/// - Injectable/NgModule/Service → `ɵɵinject`
fn link_deps<'a>(
    deps: &[AstValue<'a>],
    source: &'a str,
    ns: &str,
    target: FactoryTarget,
) -> Result<String, LinkError> {
    let inject_fn = match target {
        FactoryTarget::Directive | FactoryTarget::Pipe => "\u{0275}\u{0275}directiveInject",
        FactoryTarget::Injectable => "\u{0275}\u{0275}inject",
    };
    let mut calls = Vec::with_capacity(deps.len());
    for dep in deps {
        let dep = dep.object()?;
        let is_set = |name: &str| Ok(dep.boolean(name)?.unwrap_or(false));
        let is_attribute = is_set("attribute")?;
        let token = dep.value("token")?.source(source);
        let flags = [
            ("host", 1u32),  // InjectFlags.Host
            ("optional", 8), // InjectFlags.Optional
            ("self", 2),     // InjectFlags.Self
            ("skipSelf", 4), // InjectFlags.SkipSelf
        ]
        .into_iter()
        .try_fold(0, |flags, (name, flag)| Ok(if is_set(name)? { flags | flag } else { flags }))?;
        let flags = if target == FactoryTarget::Pipe { flags | 16 } else { flags }; // ForPipe

        calls.push(if is_attribute {
            // @Attribute() injection: the token is the attribute's name
            format!("{ns}.\u{0275}\u{0275}injectAttribute({token})")
        } else if flags != 0 {
            format!("{ns}.{inject_fn}({token}, {flags})")
        } else {
            format!("{ns}.{inject_fn}({token})")
        });
    }
    Ok(calls.join(", "))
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

/// Build the `hostAttrs` flat array from a declaration's `host`:
/// - the attributes: `{ "role": "tree", "tabindex": "-1" }` → `["role", "tree", "tabindex", "-1"]`
/// - `classAttribute`: `"cdk-tree"` → `[1, "cdk-tree"]` (1 = AttributeMarker.Classes)
/// - `styleAttribute`: `"display: block"` → `[2, "display", "block"]` (2 = AttributeMarker.Styles)
///
/// Properties and listeners go into `hostBindings`, not `hostAttrs`, and so do
/// `animate.*` attributes (see [`host_animation_attribute`]).
fn build_host_attrs(
    host: &DeclaredHost<'_>,
    source: &str,
    angular_version: Option<AngularVersion>,
) -> String {
    let mut attrs: Vec<String> = Vec::new();

    // Static attributes: { "role": "tree", "tabindex": "-1" }
    for (key, value) in &host.attributes {
        if host_animation_attribute(key, *value, angular_version).is_some() {
            continue;
        }
        // Static strings (including template literals a bundler may have
        // emitted) are emitted cooked and quoted like Angular's output.
        // Angular's linker copies the value node as is (`getOpaque()`),
        // so a value with text outside ASCII keeps its source text.
        let value = value.as_string().filter(|s| s.is_ascii()).map_or_else(
            || value.source(source).into_owned(),
            |value| escape_string_for_linker(&value),
        );
        attrs.push(escape_string_for_linker(key));
        attrs.push(value);
    }

    // Class attribute: "cdk-tree" → [1, "cdk-tree"]
    // AttributeMarker.Classes = 1
    if let Some(class_attr) = &host.class_attr {
        // Split classes and add each separately
        attrs.push("1".to_string()); // AttributeMarker.Classes
        for class in class_attr.split_whitespace() {
            attrs.push(escape_string_for_linker(class));
        }
    }

    // Style attribute: "display: block" → [2, "display", "block"]
    // AttributeMarker.Styles = 2
    if let Some(style_attr) = &host.style_attr {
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

/// Link a single ɵɵngDeclare* call, generating the definition and the
/// statements its constants and child template functions need, with `pool`.
#[expect(clippy::too_many_arguments)]
fn link_declaration<'a>(
    name: &str,
    meta: AstObject<'_>,
    ng_import: AstValue<'_>,
    lines: &LineIndex<'_>,
    filename: &str,
    options: &LinkOptions,
    allocator: &'a Allocator,
    pool: &mut LinkPool<'a>,
) -> Result<(EmittedCode, EmittedCode), LinkError> {
    let source = lines.text();
    let ns = &*parenthesize_left_side_of_access(ng_import, source);
    let version = DeclarationVersion::parse(&meta.value("version")?.string()?);
    let ts_ignore = ts_ignore_comment(options.angular_version);

    let replacement = match name {
        DECLARE_FACTORY => link_factory(meta, source, ns, ts_ignore),
        DECLARE_INJECTABLE => link_injectable(meta, source, ns, ts_ignore),
        DECLARE_SERVICE => link_service(meta, source, ns),
        DECLARE_INJECTOR => link_injector(meta, source, ns),
        DECLARE_NG_MODULE => link_ng_module(meta, source, ns, options),
        DECLARE_PIPE => link_pipe(meta, source, ns, &version, options.angular_version),
        DECLARE_CLASS_METADATA => link_class_metadata(meta, source, ns),
        DECLARE_CLASS_METADATA_ASYNC => link_class_metadata_async(meta, source, ns),
        DECLARE_DIRECTIVE => {
            return link_directive(meta, lines, filename, ns, &version, options, allocator, pool)
                .map(|(definition, statements)| (definition.into(), statements.into()));
        }
        _ => {
            return link_component(meta, lines, filename, ns, &version, options, allocator, pool);
        }
    };

    Ok((replacement?.into(), EmittedCode::default()))
}

/// Link ɵɵngDeclareFactory → factory function.
fn link_factory(
    meta: AstObject<'_>,
    source: &str,
    ns: &str,
    ts_ignore: &str,
) -> Result<String, LinkError> {
    let ty = DeclaredType::read(meta, source)?;
    let DeclaredType { name, source: type_source } = ty;
    let target = FactoryTarget::read(meta.value("target")?)?;

    let deps = meta.get("deps");
    Ok(match deps {
        // `deps: [...]` means explicit dependencies → generate inject calls
        Some(deps) if deps.is_array() => {
            let deps = link_deps(&deps.array()?, source, ns, target)?;
            let ts_ignore = if deps.is_empty() { "" } else { ts_ignore };
            format!(
                "function {name}_Factory(__ngFactoryType__) {{\n\
                {ts_ignore}return new (__ngFactoryType__ || {type_source})({deps});\n\
                }}"
            )
        }
        // `deps: 'invalid'` means unresolvable params → use ɵɵinvalidFactory
        Some(deps) if deps.as_string().is_some() => format!(
            "function {name}_Factory(__ngFactoryType__) {{\n\
            {ns}.\u{0275}\u{0275}invalidFactory();\n\
            }}"
        ),
        // `deps: null`, or none at all, means "inherit from parent" → use ɵɵgetInheritedFactory
        _ => format!(
            "/*@__PURE__*/ (() => {{\n\
            let \u{0275}{name}_BaseFactory;\n\
            return function {name}_Factory(__ngFactoryType__) {{\n\
              return (\u{0275}{name}_BaseFactory || (\u{0275}{name}_BaseFactory = {ns}.\u{0275}\u{0275}getInheritedFactory({type_source})))(__ngFactoryType__ || {type_source});\n\
            }};\n\
            }})()"
        ),
    })
}

/// Parenthesize an expression that will be the object of a property access, as TS's
/// `parenthesizeLeftSideOfAccess` does when Angular's linker builds
/// `useClass.ɵfac`. Without it, `flag ? A : B` would read `B.ɵfac` alone and
/// `Maybe?.cls` would pull `.ɵfac` into its optional chain.
fn parenthesize_left_side_of_access<'a>(value: AstValue<'a>, source: &'a str) -> Cow<'a, str> {
    let text = value.source(source);
    match value.expression() {
        Expression::Identifier(_) | Expression::SequenceExpression(_) => text,
        expr if !matches!(expr, Expression::ChainExpression(_))
            && is_left_hand_side_source(&text) =>
        {
            text
        }
        _ => Cow::Owned(format!("({text})")),
    }
}

/// Generate the conditional factory pattern used by Angular for injectable linking.
/// `ctor_type` is used in the if-branch: `new (ctor_type)()`.
/// `non_ctor_expr` is used in the else-branch.
fn format_conditional_factory(
    type_name: &str,
    ctor_type: &str,
    non_ctor_expr: &str,
    ts_ignore: &str,
) -> String {
    format!(
        "function {type_name}_Factory(__ngFactoryType__) {{ let __ngConditionalFactory__ = null; if (__ngFactoryType__) {{ __ngConditionalFactory__ = new ({ctor_type})(); }} else {{ {ts_ignore}__ngConditionalFactory__ = {non_ctor_expr}; }} return __ngConditionalFactory__; }}"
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
    meta: AstObject<'_>,
    source: &str,
    ns: &str,
    ts_ignore: &str,
) -> Result<String, LinkError> {
    let DeclaredType { name, source: type_source } = DeclaredType::read(meta, source)?;
    let unwrap_forward_ref =
        |name: &str| meta.get(name).map(AstValue::unwrap_forward_ref).transpose();

    let provided_in_suffix = match unwrap_forward_ref("providedIn")? {
        None => String::new(),
        // `ɵprov` is a static field, so the module may not exist yet: the `forwardRef` stays
        // (`convertFromMaybeForwardRefExpression` in `compileInjectable`).
        Some((value, true)) => {
            format!(", providedIn: {ns}.forwardRef(() => {})", arrow_body(value, source))
        }
        Some((value, false)) => format!(", providedIn: {}", value.source(source)),
    };
    let use_class = unwrap_forward_ref("useClass")?;
    let use_factory = meta.source("useFactory", source);
    let use_existing = unwrap_forward_ref("useExisting")?;
    let use_value = unwrap_forward_ref("useValue")?;
    let deps = match meta.get("deps") {
        Some(deps) => Some(link_deps(&deps.array()?, source, ns, FactoryTarget::Injectable)?),
        None => None,
    };

    let factory = if let Some((use_class, _)) = use_class {
        if let Some(deps) = deps {
            // useClass with deps — delegated conditional factory
            let non_ctor_expr = format!("new ({})({deps})", use_class.source(source));
            format_conditional_factory(name, "__ngFactoryType__", &non_ctor_expr, ts_ignore)
        } else {
            // useClass without deps: delegate to useClass's own factory, also when that is the
            // declaration's class (Angular compares the nodes, which are never the same here)
            let use_class = parenthesize_left_side_of_access(use_class, source);
            format!("(__ngFactoryType__) => {use_class}.\u{0275}fac(__ngFactoryType__)")
        }
    } else if let Some(use_factory) = use_factory {
        if let Some(deps) = deps {
            // useFactory with deps — delegated conditional factory
            let non_ctor_expr = format!("({use_factory})({deps})");
            format_conditional_factory(name, "__ngFactoryType__", &non_ctor_expr, ts_ignore)
        } else {
            // useFactory without deps — wrap in arrow function
            format!("() => ({use_factory})()")
        }
    } else if let Some((value, _)) = use_value {
        // useValue — expression conditional factory
        let ctor_type = format!("__ngFactoryType__ || {type_source}");
        format_conditional_factory(name, &ctor_type, &value.source(source), ts_ignore)
    } else if let Some((use_existing, _)) = use_existing {
        // useExisting — expression conditional factory
        let non_ctor_expr = format!("{ns}.\u{0275}\u{0275}inject({})", use_existing.source(source));
        let ctor_type = format!("__ngFactoryType__ || {type_source}");
        format_conditional_factory(name, &ctor_type, &non_ctor_expr, ts_ignore)
    } else {
        // Default: use the class factory
        format!("{type_source}.\u{0275}fac")
    };

    Ok(format!(
        "/*@__PURE__*/ {ns}.\u{0275}\u{0275}defineInjectable({{ token: {type_source}, factory: {factory}{provided_in_suffix} }})"
    ))
}

/// An expression as the body of an arrow function: an object literal would be a block.
fn arrow_body<'a>(value: AstValue<'a>, source: &'a str) -> Cow<'a, str> {
    let text = value.source(source);
    if value.is_object() { Cow::Owned(format!("({text})")) } else { text }
}

/// Link ɵɵngDeclareService → ɵɵdefineService.
///
/// `@Service` (Angular v22+) ships partial `ɵɵngDeclareService` declarations in
/// precompiled libraries (e.g. `@angular/common`'s `NgLocalization`). Mirrors the
/// TS linker's `PartialServiceLinkerVersion1` + `compileService`:
///
/// - No `factory` field → delegate to the class factory: `{Type}.ɵfac`.
/// - `factory` field → wrap in an arrow that calls it: `() => (factory)()`.
/// - `autoProvided` is only written when it's `false`.
fn link_service(meta: AstObject<'_>, source: &str, ns: &str) -> Result<String, LinkError> {
    let DeclaredType { source: type_source, .. } = DeclaredType::read(meta, source)?;
    let auto_provided_suffix =
        if meta.boolean("autoProvided")? == Some(false) { ", autoProvided: false" } else { "" };
    let factory = match meta.source("factory", source) {
        // `factory: () => (userFactory)()` — wrap the supplied factory.
        Some(user_factory) => format!("() => ({user_factory})()"),
        // No factory supplied — delegate to the class's own ɵfac.
        None => format!("{type_source}.\u{0275}fac"),
    };

    Ok(format!(
        "/*@__PURE__*/ {ns}.\u{0275}\u{0275}defineService({{ token: {type_source}, factory: {factory}{auto_provided_suffix} }})"
    ))
}

/// Link ɵɵngDeclareInjector → ɵɵdefineInjector.
fn link_injector(meta: AstObject<'_>, source: &str, ns: &str) -> Result<String, LinkError> {
    DeclaredType::read(meta, source)?;
    let mut parts = vec![];

    if let Some(providers) = meta.source("providers", source) {
        parts.push(format!("providers: {providers}"));
    }
    if let Some(imports) = meta.get("imports")
        && !imports.array()?.is_empty()
    {
        parts.push(format!("imports: {}", imports.source(source)));
    }

    Ok(format!("/*@__PURE__*/ {ns}.\u{0275}\u{0275}defineInjector({{ {} }})", parts.join(", ")))
}

/// Link ɵɵngDeclareNgModule → ɵɵdefineNgModule.
///
/// Aligns with Angular TS linker's `PartialNgModuleLinkerVersion1` and `compileNgModule`.
///
/// declarations, imports and exports are `() => [...]`, with
/// [`LinkOptions::linker_jit_mode`] only when any of the four is wrapped in a function
/// (forward declaration), matching the TS compiler's `containsForwardDecls` behavior.
/// bootstrap is always written like that. [`LinkOptions::omit_ng_module_scope`] leaves the
/// three out (`selectorScopeMode: Omit`).
fn link_ng_module(
    meta: AstObject<'_>,
    source: &str,
    ns: &str,
    options: &LinkOptions,
) -> Result<String, LinkError> {
    let jit_mode = options.linker_jit_mode;
    let omits_scope = options.omit_ng_module_scope && !jit_mode;
    let type_source = meta.value("type")?.source(source);
    let mut parts = vec![format!("type: {type_source}")];

    // A list of classes, unwrapping the function a forward declaration has, such as
    // `declarations: function() { return [Foo, Bar]; }`. An empty one is left out.
    let mut contains_forward_decls = false;
    let mut list = |name: &str| -> Result<Option<Cow<'_, str>>, LinkError> {
        let Some(mut value) = meta.get(name) else { return Ok(None) };
        if value.is_function() {
            // If any list is a function, `bootstrap` becomes one too.
            contains_forward_decls = true;
            value = value.function_return()?;
        }
        Ok((!value.array()?.is_empty()).then(|| value.source(source)))
    };
    let bootstrap = list("bootstrap")?;
    // Angular's runtime DepsTracker reads them to resolve which pipes/directives an NgModule
    // provides to a component that doesn't list the ones it uses. Without these,
    // getNgModuleDef(type).exports is empty → NG0302/NG0303 errors. They are read lazily: in
    // an import cycle with a file that declares one of the classes, this file can run before
    // that class exists.
    let scope = [
        ("declarations", list("declarations")?),
        ("imports", list("imports")?),
        ("exports", list("exports")?),
    ];

    let arrow = |is_lazy: bool| if is_lazy { "() => " } else { "" };
    // Bootstrap is always emitted inline (not affected by selectorScopeMode).
    if let Some(bootstrap) = bootstrap {
        parts.push(format!("bootstrap: {}{bootstrap}", arrow(contains_forward_decls)));
    }
    for (field, list) in scope {
        if let Some(list) = list.filter(|_| !omits_scope) {
            parts.push(format!("{field}: {}{list}", arrow(contains_forward_decls || !jit_mode)));
        }
    }
    if let Some(schemas) = meta.get("schemas")
        && !schemas.array()?.is_empty()
    {
        parts.push(format!("schemas: {}", schemas.source(source)));
    }
    let id = meta.source("id", source);
    if let Some(id) = &id {
        parts.push(format!("id: {id}"));
    }

    let define_call =
        format!("/*@__PURE__*/ {ns}.\u{0275}\u{0275}defineNgModule({{ {} }})", parts.join(", "));
    Ok(match id {
        Some(id) => format!(
            "(function () {{ {ns}.\u{0275}\u{0275}registerNgModuleType({type_source}, {id}); return {define_call}; }})()"
        ),
        None => define_call,
    })
}

/// Link ɵɵngDeclarePipe → ɵɵdefinePipe.
fn link_pipe(
    meta: AstObject<'_>,
    source: &str,
    ns: &str,
    version: &DeclarationVersion,
    angular_version: Option<AngularVersion>,
) -> Result<String, LinkError> {
    let DeclaredType { source: type_source, .. } = DeclaredType::read(meta, source)?;
    let pure = meta.boolean("pure")?.unwrap_or(true);
    let standalone =
        meta.boolean("isStandalone")?.unwrap_or_else(|| version.is_standalone_by_default());
    let pipe_name = escape_string_for_linker(&meta.value("name")?.string()?);
    let standalone_part = standalone_flag(standalone, angular_version)
        .map_or_else(String::new, |flag| format!(", {flag}"));

    Ok(format!(
        "/*@__PURE__*/ {ns}.\u{0275}\u{0275}definePipe({{ name: {pipe_name}, type: {type_source}, pure: {pure}{standalone_part} }})"
    ))
}

/// The `standalone` of a definition, if it isn't what the application's Angular takes one without
/// it for: standalone from v19, and not before.
fn standalone_flag(is_standalone: bool, angular_version: Option<AngularVersion>) -> Option<String> {
    let default = angular_version.is_none_or(|v| v.supports_implicit_standalone());
    (is_standalone != default).then(|| format!("standalone: {is_standalone}"))
}

/// The arguments of `ɵsetClassMetadata` after the class: `decorators`, `ctorParameters` and
/// `propDecorators` of `meta`.
fn class_metadata_arguments(meta: AstObject<'_>, source: &str) -> Result<String, LinkError> {
    let decorators = meta.value("decorators")?.source(source);
    let or_null = |name: &str| meta.source(name, source).unwrap_or(Cow::Borrowed("null"));
    Ok(format!("{decorators}, {}, {}", or_null("ctorParameters"), or_null("propDecorators")))
}

/// Link ɵɵngDeclareClassMetadata → ɵɵsetClassMetadata.
fn link_class_metadata(meta: AstObject<'_>, source: &str, ns: &str) -> Result<String, LinkError> {
    let type_source = meta.value("type")?.source(source);
    let arguments = class_metadata_arguments(meta, source)?;

    Ok(format!(
        "(() => {{ (typeof ngDevMode === \"undefined\" || ngDevMode) && {ns}.\u{0275}setClassMetadata({type_source}, {arguments}); }})()"
    ))
}

/// Link ɵɵngDeclareClassMetadataAsync → ɵɵsetClassMetadataAsync.
///
/// `resolveMetadata` is a function of the deferred classes that returns the metadata
/// `ɵɵngDeclareClassMetadata` has: `A => ({ decorators: […], … })`.
fn link_class_metadata_async(
    meta: AstObject<'_>,
    source: &str,
    ns: &str,
) -> Result<String, LinkError> {
    let resolve_metadata = meta.value("resolveMetadata")?;
    if !resolve_metadata.is_function() {
        return Err(LinkError::new(
            "Unsupported `resolveMetadata` value. Expected a function.",
            resolve_metadata.span(),
        ));
    }
    let params = resolve_metadata.function_parameters()?.join(", ");
    let resolver_fn = meta.value("resolveDeferredDeps")?.source(source);
    let type_source = meta.value("type")?.source(source);
    let arguments =
        class_metadata_arguments(resolve_metadata.function_return()?.object()?, source)?;

    Ok(format!(
        "(() => {{ (typeof ngDevMode === \"undefined\" || ngDevMode) && {ns}.\u{0275}setClassMetadataAsync({type_source}, {resolver_fn}, ({params}) => {{ {ns}.\u{0275}setClassMetadata({type_source}, {arguments}); }}); }})()"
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
///   - `propertyName: "publicName"` (no flags, and the names are the same)
///   - `propertyName: [InputFlags, "publicName", "declaredName"?, transform?]` (array format)
///
/// InputFlags: None=0, SignalBased=1, HasDecoratorInputTransform=2
///
/// Also tells whether an input has a transform.
fn link_inputs(meta: AstObject<'_>, source: &str) -> Result<(Option<String>, bool), LinkError> {
    let Some(inputs) = meta.object("inputs")? else { return Ok((None, false)) };
    let mut entries: Vec<String> = Vec::new();
    let mut has_transform = false;

    for (key, value) in inputs.literal_entries() {
        let (public_name, declared_name, is_signal, transform) = if value.is_object() {
            // Object: Angular 16+ format
            let input = value.object()?;
            // Angular emits `transformFunction: null` for inputs without transforms.
            let transform = input.value("transformFunction")?;
            let declared_name = input.value("classPropertyName")?.string()?;
            let public_name = input.value("publicName")?.string()?;
            let is_signal = input.value("isSignal")?.boolean()?;
            // Not part of the definition
            input.value("isRequired")?.boolean()?;
            (public_name, declared_name, is_signal, (!transform.is_null()).then_some(transform))
        } else if let Some(public_name) = value.as_string() {
            (public_name, key.clone(), false, None)
        } else {
            match value.array()?.as_slice() {
                [public_name, declared_name] => {
                    (public_name.string()?, declared_name.string()?, false, None)
                }
                // Since Angular 16.1: the transform function of the input.
                [public_name, declared_name, transform] => {
                    (public_name.string()?, declared_name.string()?, false, Some(*transform))
                }
                _ => {
                    return Err(LinkError::new(
                        "Unsupported input, expected a string or an array containing two strings and an optional function",
                        value.span(),
                    ));
                }
            }
        };

        let flags = u32::from(is_signal) // InputFlags.SignalBased
            | if transform.is_some() { 2 } else { 0 }; // InputFlags.HasDecoratorInputTransform
        let key = quote_key(&key);
        let public = escape_string_for_linker(&public_name);
        let declared = || escape_string_for_linker(&declared_name);
        has_transform |= transform.is_some();
        entries.push(if let Some(transform) = transform {
            format!("{key}: [{flags}, {public}, {}, {}]", declared(), transform.source(source))
        } else if public_name != declared_name {
            format!("{key}: [{flags}, {public}, {}]", declared())
        } else if flags != 0 {
            format!("{key}: [{flags}, {public}]")
        } else {
            format!("{key}: {public}")
        });
    }

    Ok(((!entries.is_empty()).then(|| format!("{{ {} }}", entries.join(", "))), has_transform))
}

/// A directive's `outputs` for the definition. The Angular linker reads each
/// public name as a string (`toLiteral(value => value.getString())`) and
/// prints it as a new literal, so an escape in the declaration (`"\xF6ut"`)
/// comes out as raw text (`"öut"`).
fn link_outputs(meta: AstObject<'_>) -> Result<Option<String>, LinkError> {
    let Some(outputs) = meta.object("outputs")? else { return Ok(None) };
    let entries = outputs
        .literal_entries()
        .into_iter()
        .map(|(key, value)| {
            Ok(format!("{}: {}", quote_key(&key), escape_string_for_linker(&value.string()?)))
        })
        .collect::<Result<Vec<_>, LinkError>>()?;
    Ok((!entries.is_empty()).then(|| format!("{{ {} }}", entries.join(", "))))
}

/// A directive's `exportAs` for the definition: each name read as a string and
/// printed as a new literal, as the Angular linker does
/// (`getArray('exportAs').map(entry => entry.getString())`).
fn link_export_as(meta: AstObject<'_>) -> Result<Option<String>, LinkError> {
    let Some(names) = meta.get("exportAs") else { return Ok(None) };
    let names: Vec<String> =
        names.strings()?.iter().map(|name| escape_string_for_linker(name)).collect();
    Ok(Some(format!("[{}]", names.join(", "))))
}

/// Link ɵɵngDeclareDirective → ɵɵdefineDirective.
#[expect(clippy::too_many_arguments)]
fn link_directive<'a>(
    meta: AstObject<'_>,
    lines: &LineIndex<'_>,
    filename: &str,
    ns: &str,
    version: &DeclarationVersion,
    options: &LinkOptions,
    allocator: &'a Allocator,
    pool: &mut LinkPool<'a>,
) -> Result<(String, String), LinkError> {
    let source = lines.text();
    let fields =
        link_directive_fields(meta, lines, filename, ns, version, options, allocator, pool)?;
    let mut parts = fields.parts;
    if let Some(features) = build_features(
        meta,
        fields.host.as_ref(),
        fields.has_input_transform,
        source,
        ns,
        options.angular_version,
        false,
    )? {
        parts.push(format!("features: {features}"));
    }

    let define_call =
        format!("/*@__PURE__*/ {ns}.\u{0275}\u{0275}defineDirective({{ {} }})", parts.join(", "));
    Ok((define_call, fields.declarations_js))
}

/// What a directive's and a component's definition have in common.
struct DirectiveFields<'m> {
    ty: DeclaredType<'m>,
    selector: Option<Cow<'m, str>>,
    host: Option<DeclaredHost<'m>>,
    is_standalone: bool,
    legacy_optional_chaining: bool,
    has_input_transform: bool,
    /// The properties of the definition, in Angular's order.
    parts: Vec<String>,
    /// The declarations of the constants they use, as JS.
    declarations_js: String,
}

/// The fields a directive and a component share, up to the features, like Angular's
/// `toR3DirectiveMeta` and `baseDirectiveFields`. The queries' predicates are pooled first, then
/// the host bindings' constants.
#[expect(clippy::too_many_arguments)]
fn link_directive_fields<'a, 'm>(
    meta: AstObject<'m>,
    lines: &LineIndex<'m>,
    filename: &str,
    ns: &str,
    version: &DeclarationVersion,
    options: &LinkOptions,
    allocator: &'a Allocator,
    pool: &mut LinkPool<'a>,
) -> Result<DirectiveFields<'m>, LinkError> {
    let source = lines.text();
    if matches!(version, DeclarationVersion::Invalid) {
        let version = meta.value("version")?;
        let message = format!("Invalid Version: {}", version.string()?);
        return Err(LinkError::new(message, version.span()));
    }
    let angular_version = options.angular_version;
    let ty = DeclaredType::read(meta, source)?;
    let host = DeclaredHost::read(meta)?;
    if let Some(host) = &host {
        check_host(host, lines, filename, options)?;
    }
    let selector = meta.string("selector")?;
    let legacy_optional_chaining = uses_legacy_optional_chaining(version, angular_version);

    let mut parts = vec![format!("type: {}", ty.source)];
    if let Some(selector) = selector.as_deref().filter(|selector| !selector.is_empty()) {
        parts.push(format!("selectors: {}", parse_selector(selector)));
    }

    // Content queries, then view queries
    let LinkedQueries { content_queries, view_query, mut declarations_js } =
        link_queries(allocator, pool, meta, source, ns, ty.name, angular_version)?;
    if let Some(content_queries) = content_queries {
        parts.push(format!("contentQueries: {content_queries}"));
    }
    if let Some(view_query) = view_query {
        parts.push(format!("viewQuery: {view_query}"));
    }

    // Host bindings (hostAttrs, hostVars, hostBindings)
    if let Some(host) = &host {
        // Static attributes → hostAttrs
        let host_attrs = build_host_attrs(host, source, angular_version);
        if !host_attrs.is_empty() {
            parts.push(format!("hostAttrs: [{host_attrs}]"));
        }

        // Dynamic bindings → hostVars + hostBindings function, compiled through the
        // full Angular expression parser
        if let Some(host_output) = crate::component::compile_host_bindings_for_linker(
            allocator,
            &host_metadata_input(host, angular_version),
            ty.name,
            selector.as_deref(),
            pool.next_index,
            &mut pool.shared,
            ns,
            angular_version,
            legacy_optional_chaining,
        ) {
            if !host_output.errors.is_empty() {
                return Err(host_pipeline_error(&host_output.errors, host));
            }
            pool.next_index = host_output.next_pool_index;
            if host_output.host_vars > 0 {
                parts.push(format!("hostVars: {}", host_output.host_vars));
            }
            parts.push(format!("hostBindings: {}", host_output.fn_js));
            declarations_js.push_str(&host_output.declarations_js);
        }
    }

    let (inputs, has_input_transform) = link_inputs(meta, source)?;
    if let Some(inputs) = inputs {
        parts.push(format!("inputs: {inputs}"));
    }
    if let Some(outputs) = link_outputs(meta)? {
        parts.push(format!("outputs: {outputs}"));
    }
    if let Some(export_as) = link_export_as(meta)? {
        parts.push(format!("exportAs: {export_as}"));
    }
    let is_standalone =
        meta.boolean("isStandalone")?.unwrap_or_else(|| version.is_standalone_by_default());
    parts.extend(standalone_flag(is_standalone, angular_version));
    if angular_version.is_some_and(|v| v.reads_signals_flag())
        && meta.boolean("isSignal")? == Some(true)
    {
        parts.push("signals: true".to_string());
    }

    Ok(DirectiveFields {
        ty,
        selector,
        host,
        is_standalone,
        legacy_optional_chaining,
        has_input_transform,
        parts,
        declarations_js,
    })
}

/// The `host` of a directive or component, as Angular's linker reads it (`toHostMetadata`):
/// ```javascript
/// host: {
///   attributes: { "role": "tree" },
///   properties: { "id": "this.dirId", "attr.aria-disabled": "disabled" },
///   listeners: { "click": "onClick($event)" },
///   classAttribute: "cdk-tree",
///   styleAttribute: "display: block"
/// }
/// ```
///
/// The keys are the bare names ngtsc's `parseHostBindings` stores, without the
/// `[…]` / `(…)` of the `host:` key, and the values of properties and listeners Angular
/// template expressions.
struct DeclaredHost<'m> {
    span: Span,
    /// The static attributes but the `class` and `style` that `class_attr` and `style_attr` set.
    attributes: Vec<(Cow<'m, str>, AstValue<'m>)>,
    properties: Vec<(Cow<'m, str>, Cow<'m, str>)>,
    listeners: Vec<(Cow<'m, str>, Cow<'m, str>)>,
    class_attr: Option<Cow<'m, str>>,
    style_attr: Option<Cow<'m, str>>,
}

impl<'m> DeclaredHost<'m> {
    fn read(meta: AstObject<'m>) -> Result<Option<Self>, LinkError> {
        let Some(value) = meta.get("host") else { return Ok(None) };
        let host = value.object()?;
        let special = |name: &str| Ok(host.string(name)?.filter(|value| !value.is_empty()));
        let style_attr = special("styleAttribute")?;
        let class_attr = special("classAttribute")?;
        let mut attributes =
            host.object("attributes")?.map(AstObject::literal_entries).unwrap_or_default();
        attributes.retain(|(key, _)| match &**key {
            "class" => class_attr.is_none(),
            "style" => style_attr.is_none(),
            _ => true,
        });
        let expressions = |name: &str| -> Result<Vec<_>, LinkError> {
            let entries = host.object(name)?.map(AstObject::literal_entries).unwrap_or_default();
            entries.into_iter().map(|(key, value)| Ok((key, value.string()?))).collect()
        };
        Ok(Some(Self {
            span: value.span(),
            attributes,
            listeners: expressions("listeners")?,
            properties: expressions("properties")?,
            class_attr,
            style_attr,
        }))
    }
}

/// The host bindings as input for the compiler of `host:` metadata.
///
/// `HostMetadataInput` takes `host:` keys, and the host binding compiler strips one pair of
/// brackets from them, so each key is wrapped back: a name that itself starts and ends with
/// brackets (`"[y]"` from `'[[y]]'`) then keeps them, as with Angular's linker. The static
/// attributes go into `hostAttrs` (`build_host_attrs`), but for `animate.*`.
fn host_metadata_input(
    host: &DeclaredHost<'_>,
    angular_version: Option<AngularVersion>,
) -> crate::component::HostMetadataInput {
    let wrap = |entries: &[(Cow<'_, str>, Cow<'_, str>)], open: char, close: char| {
        entries
            .iter()
            .map(|(key, value)| (format!("{open}{key}{close}"), value.to_string()))
            .collect()
    };
    crate::component::HostMetadataInput {
        properties: wrap(&host.properties, '[', ']'),
        attributes: host
            .attributes
            .iter()
            .filter_map(|(key, value)| {
                let value = host_animation_attribute(key, *value, angular_version)?;
                Some((key.to_string(), value.into_owned()))
            })
            .collect(),
        listeners: wrap(&host.listeners, '(', ')'),
        ..Default::default()
    }
}

/// The value of a static `animate.*` host attribute. Angular's linker
/// ingests it with the other host attributes (`ingestHostAttribute`), and
/// binding specialization makes it `ɵɵanimateEnter` / `ɵɵanimateLeave("value")`
/// rather than a `hostAttrs` entry. Before v20.2 it stays in `hostAttrs`.
fn host_animation_attribute<'m>(
    key: &str,
    value: AstValue<'m>,
    angular_version: Option<AngularVersion>,
) -> Option<Cow<'m, str>> {
    if !key.starts_with("animate.")
        || angular_version.is_some_and(|v| !v.supports_animate_instructions())
    {
        return None;
    }
    value.as_string()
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
/// { propertyName: "child", first: true, predicate: SomeType, descendants: true, static: true }
/// ```
fn build_queries(
    queries: &[AstValue<'_>],
    source: &str,
    ns: &str,
    type_name: &str,
    is_content_query: bool,
    pool: &mut ConstantPool<'_>,
    angular_version: Option<AngularVersion>,
) -> Result<Option<String>, LinkError> {
    if queries.is_empty() {
        return Ok(None);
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

    for query in queries {
        let query = query.object()?;

        // The predicate is an array of strings, split into its refs and pooled as a
        // constant (Angular's `getConstLiteral(..., true)`), or a type reference, whose
        // forwardRef() is unwrapped (TS linker: extractForwardRef(predicateExpr)).
        let predicate = query.value("predicate")?;
        let predicate = if predicate.is_array() {
            let selectors = predicate.strings()?;
            let refs = query_refs(&selectors);
            JsEmitter::for_linker().emit_expression(&pool_string_array(pool, &refs)).into()
        } else {
            predicate.unwrap_forward_ref()?.0.source(source)
        };

        let prop_name = query.value("propertyName")?.string()?;
        let first = query.boolean("first")?.unwrap_or(false);
        let descendants = query.boolean("descendants")?.unwrap_or(false);
        let emit_distinct = query.boolean("emitDistinctChangesOnly")?.unwrap_or(true);
        let read = query.source("read", source);
        let is_static = query.boolean("static")?.unwrap_or(false);
        let is_signal = query.boolean("isSignal")?.unwrap_or(false);

        // Calculate flags: DESCENDANTS=1, IS_STATIC=2, EMIT_DISTINCT_CHANGES_ONLY=4
        // (`toQueryFlags`). ngtsc writes `descendants: true` for every view query.
        let mut flags = 0u32;
        if descendants {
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

    Ok(Some(if is_content_query {
        format!(
            "function {type_name}_ContentQueries(rf, ctx, dirIndex) {{\nif (rf & 1) {{\n{create_block};\n}}\nif (rf & 2) {{\n{update_block};\n}}\n}}"
        )
    } else {
        format!(
            "function {type_name}_Query(rf, ctx) {{\nif (rf & 1) {{\n{create_block};\n}}\nif (rf & 2) {{\n{update_block};\n}}\n}}"
        )
    }))
}

/// The refs of a string array query predicate.
///
/// Each entry may hold comma-separated refs (`"a, b"`), split and trimmed with
/// the empty parts kept (`"x, "` gives `x` and an empty ref), as Angular's
/// `getQueryPredicate` does (see [`split_query_predicate`]).
fn query_refs<'s>(selectors: &'s [Cow<'_, str>]) -> Vec<&'s str> {
    selectors.iter().flat_map(|selector| split_query_predicate(selector)).collect()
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
    meta: AstObject<'_>,
    source: &str,
    ns: &str,
    type_name: &str,
    angular_version: Option<AngularVersion>,
) -> Result<LinkedQueries, LinkError> {
    let mut pool = link_pool.open(allocator);
    let queries = meta.array("queries")?;
    let content_queries =
        build_queries(&queries, source, ns, type_name, true, &mut pool, angular_version)?;
    let view_queries = meta.array("viewQueries")?;
    let view_query =
        build_queries(&view_queries, source, ns, type_name, false, &mut pool, angular_version)?;

    let declarations_js = declare_pooled_constants_js(&mut pool, ns);
    link_pool.close(&mut pool);
    Ok(LinkedQueries { content_queries, view_query, declarations_js })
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
///
/// Order is important: ProvidersFeature → InputTransformsFeature → HostDirectivesFeature → InheritDefinitionFeature → NgOnChangesFeature → ControlFeature
/// (see packages/compiler/src/render3/view/compiler.ts:119-161)
fn build_features(
    meta: AstObject<'_>,
    host: Option<&DeclaredHost<'_>>,
    has_input_transform: bool,
    source: &str,
    ns: &str,
    angular_version: Option<AngularVersion>,
    template_animations_feature: bool,
) -> Result<Option<String>, LinkError> {
    let mut features: Vec<String> = Vec::new();

    // 1. ProvidersFeature — must come before InheritDefinitionFeature
    let providers = meta.source("providers", source);
    let view_providers = meta.source("viewProviders", source);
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

    // InputTransformsFeature — before v19.1.7, for an input with a transform
    if has_input_transform && angular_version.is_some_and(|v| v.needs_input_transforms_feature()) {
        features.push(format!("{ns}.\u{0275}\u{0275}InputTransformsFeature"));
    }

    // 2. HostDirectivesFeature — must come before InheritDefinitionFeature
    if let Some(host_directives) = host_directives_feature_arg(meta, source)? {
        features.push(format!("{ns}.\u{0275}\u{0275}HostDirectivesFeature({host_directives})"));
    }

    // 3. InheritDefinitionFeature
    if meta.boolean("usesInheritance")? == Some(true) {
        features.push(format!("{ns}.\u{0275}\u{0275}InheritDefinitionFeature"));
    }

    // 4. NgOnChangesFeature
    if meta.boolean("usesOnChanges")? == Some(true) {
        features.push(format!("{ns}.\u{0275}\u{0275}NgOnChangesFeature"));
    }

    // 5. ControlFeature — for signal form directives declaring controlCreate
    //    `controlCreate: { passThroughInput: "formField" | null }`
    //    emits `ɵɵControlFeature("formField")` or `ɵɵControlFeature(null)`,
    //    which an older core doesn't have and an older linker doesn't read
    if angular_version.is_none_or(|v| v.supports_control_feature())
        && let Some(control_create) = meta.object("controlCreate")?
    {
        let pass_through = control_create.value("passThroughInput")?;
        let pass_through = if pass_through.is_null() {
            "null".to_string()
        } else {
            escape_string_for_linker(&pass_through.string()?)
        };
        features.push(format!("{ns}.\u{0275}\u{0275}ControlFeature({pass_through})"));
    }

    // 6. AnimationsFeature — v20.2.0 to v20.3.0, for a host `animate.leave`
    //    or one in a component's template (`template_animations_feature`)
    if angular_version.is_some_and(|v| v.needs_animations_feature())
        && (template_animations_feature || host.is_some_and(has_animate_leave_host))
    {
        features.push(format!("{ns}.\u{0275}\u{0275}AnimationsFeature()"));
    }

    Ok((!features.is_empty()).then(|| format!("[{}]", features.join(", "))))
}

/// The `ɵɵHostDirectivesFeature` argument for a partial `hostDirectives`
/// array, rebuilt like Angular's linker (`toHostDirectivesMetadata` then
/// `createHostDirectivesFeatureArg`): `{ directive: forwardRef(() => X) }`
/// becomes `X`, an entry with no mapping is the bare directive, and any
/// forward reference wraps the list in `function () { return [...]; }` so
/// it's read after the classes are defined. `None` for an empty array, which
/// gets no feature (`meta.hostDirectives?.length`).
fn host_directives_feature_arg(
    meta: AstObject<'_>,
    source: &str,
) -> Result<Option<String>, LinkError> {
    let host_directives = meta.array("hostDirectives")?;
    if host_directives.is_empty() {
        return Ok(None);
    }
    let mut entries = Vec::with_capacity(host_directives.len());
    let mut has_forward_ref = false;
    for host_directive in host_directives {
        let host_directive = host_directive.object()?;
        let (directive, is_forward_ref) =
            host_directive.value("directive")?.unwrap_forward_ref()?;
        let directive = directive.source(source);
        has_forward_ref |= is_forward_ref;
        let mut mappings = Vec::new();
        for key in ["inputs", "outputs"] {
            let mapping = host_directive_binding_mapping(&host_directive.array(key)?)?;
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
            entries.push(directive.into_owned());
        } else {
            entries.push(format!("{{ directive: {directive}, {} }}", mappings.join(", ")));
        }
    }
    let list = format!("[{}]", entries.join(", "));
    Ok(Some(if has_forward_ref { format!("function () {{ return {list}; }}") } else { list }))
}

/// The fields of a host directive's `inputs` or `outputs`, each with its alias.
type BindingMapping<'a> = Vec<(Cow<'a, str>, Cow<'a, str>)>;

/// A partial host directive `inputs` / `outputs` array read like Angular's
/// `getHostDirectiveBindingMapping`: pairs collected into an object, so a
/// trailing odd element is dropped, a field listed twice keeps its first
/// place and its last alias, and array-index fields come first.
fn host_directive_binding_mapping<'a>(
    names: &[AstValue<'a>],
) -> Result<BindingMapping<'a>, LinkError> {
    let mut mapping = BindingMapping::new();
    for [field, alias] in names.as_chunks::<2>().0 {
        let (field, alias) = (field.string()?, alias.string()?);
        match mapping.iter_mut().find(|(f, _)| *f == field) {
            Some(entry) => entry.1 = alias,
            None => mapping.push((field, alias)),
        }
    }
    into_object_order(&mut mapping);
    Ok(mapping)
}

/// Whether the partial `host: { attributes, properties, listeners }` has an
/// `animate.leave` key, as ngtsc's `hasAnimationHostBinding` checks.
fn has_animate_leave_host(host: &DeclaredHost<'_>) -> bool {
    crate::directive::has_animate_leave_host_binding(
        host.attributes.iter().map(|(key, _)| &**key),
        host.properties.iter().map(|(key, _)| &**key),
        host.listeners.iter().map(|(key, _)| &**key),
    )
}

/// The error for a partial directive or component whose `host` has errors, like
/// the `FatalLinkerError` Angular's `toR3DirectiveMeta` throws from 22.3.0-rc.0
/// (see [`AngularVersion::links_with_host_binding_checks`]; before, the linker
/// ignores these errors): the errors of `verifyHostBindings`, joined with "\n",
/// at the `host` object. The declaration stays as it is.
///
/// The listeners include the `@HostListener` names, which ngtsc merges into the
/// partial `host.listeners` without checking them, so `@HostListener('@fade')`
/// compiles with ngtsc but fails to link.
///
/// What Angular throws when it emits the host bindings, such as for a listener on an unknown
/// global target, is reported by [`host_pipeline_error`].
fn check_host(
    host: &DeclaredHost<'_>,
    lines: &LineIndex<'_>,
    filename: &str,
    options: &LinkOptions,
) -> Result<(), LinkError> {
    if !options.angular_version.is_none_or(|v| v.links_with_host_binding_checks()) {
        return Ok(());
    }
    let input = host_metadata_input(host, None);
    let entries = input.listeners.iter().chain(&input.properties);
    let entries = entries.map(|(key, value)| (key.as_str(), value.as_str()));
    let errors =
        crate::directive::host_errors(&Allocator::default(), entries, options.angular_version);
    if errors.is_empty() {
        return Ok(());
    }
    let (line, column) = lines.line_and_column(host.span.start);
    let errors: Vec<String> = errors
        .iter()
        .map(|error| with_parser_position(error, filename, line - 1, column - 1))
        .collect();
    Err(LinkError::new(errors.join("\n"), host.span))
}

/// The error for a partial directive or component whose host bindings the pipeline cannot
/// compile, at the `host` object. Angular's linker rethrows it as a `FatalLinkerError`.
fn host_pipeline_error(diagnostics: &[OxcDiagnostic], host: &DeclaredHost<'_>) -> LinkError {
    let messages: Vec<&str> = diagnostics.iter().map(|error| &*error.message).collect();
    LinkError::new(messages.join("\n"), host.span)
}

/// An error with the label `span` and its `file:line:column` as help.
fn located_error(error: LinkError, lines: &LineIndex<'_>, filename: &str) -> OxcDiagnostic {
    let diagnostic = OxcDiagnostic::error(error.message);
    let Some(span) = error.span else { return diagnostic };
    let (line, column) = lines.line_and_column(span.start);
    diagnostic.with_label(span).with_help(format!("{filename}:{line}:{column}"))
}

/// The error for a partial component whose template has errors, like the `FatalLinkerError`
/// Angular's `PartialComponentLinkerVersion1` throws: "Errors found in the template:" and each
/// error, at the `template` string.
fn template_errors(diagnostics: &[OxcDiagnostic], template: Span) -> LinkError {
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
    LinkError::new(message, template)
}

/// The classes a template uses, from a component's `dependencies`.
#[derive(Default)]
struct Dependencies {
    types: Vec<String>,
    /// Whether one of them was a `forwardRef()`, which makes the list a function
    /// (`DeclarationListEmitMode.Closure`).
    has_forward_ref: bool,
    /// Whether one is a directive, a component or an NgModule. Only the new style of
    /// declaration tells, as in Angular's linker.
    has_directives: bool,
}

impl Dependencies {
    /// Reads the dependencies of a component. There are two ways to declare them: libraries of
    /// v14 and later have a unified `dependencies` array, older ones an array of `components`,
    /// one of `directives`, and an object of `pipes` by name.
    fn read(meta: AstObject<'_>, source: &str) -> Result<Self, LinkError> {
        let mut dependencies = Self::default();
        for name in ["components", "directives"] {
            for directive in meta.array(name)? {
                let directive = directive.object()?;
                let ty = dependencies.read_type(directive.value("type")?, source)?;
                check_directive_dependency(directive)?;
                dependencies.types.push(ty);
            }
        }
        if let Some(pipes) = meta.object("pipes")? {
            for (_, pipe) in pipes.entries() {
                let ty = dependencies.read_type(pipe, source)?;
                dependencies.types.push(ty);
            }
        }
        for dependency in meta.array("dependencies")? {
            let dependency = dependency.object()?;
            let ty = dependencies.read_type(dependency.value("type")?, source)?;
            match &*dependency.value("kind")?.string()? {
                "directive" | "component" => {
                    dependencies.has_directives = true;
                    check_directive_dependency(dependency)?;
                }
                "pipe" => {
                    dependency.value("name")?.string()?;
                }
                "ngmodule" => dependencies.has_directives = true,
                // Unknown kinds of dependencies are skipped.
                _ => continue,
            }
            dependencies.types.push(ty);
        }
        Ok(dependencies)
    }

    /// Aligns with TS linker's `extractDeclarationTypeExpr`, which calls `extractForwardRef`
    /// on each dependency type.
    fn read_type(&mut self, ty: AstValue<'_>, source: &str) -> Result<String, LinkError> {
        let (ty, is_forward_ref) = ty.unwrap_forward_ref()?;
        self.has_forward_ref |= is_forward_ref;
        Ok(ty.source(source).into_owned())
    }
}

/// Checks the shape of a directive or component a template uses, which Angular's linker reads
/// for its metadata (`makeDirectiveMetadata`). None of it goes into the definition.
fn check_directive_dependency(directive: AstObject<'_>) -> Result<(), LinkError> {
    directive.value("selector")?.string()?;
    for name in ["inputs", "outputs", "exportAs"] {
        directive.strings(name)?;
    }
    Ok(())
}

/// The markers of a component's `interpolation` (`parseInterpolationConfig`), which the linkers
/// before Angular 21.0.0-next.6 read.
fn read_interpolation<'a>(
    meta: AstObject<'_>,
    options: &LinkOptions,
    allocator: &'a Allocator,
) -> Result<Option<InterpolationMarkers<'a>>, LinkError> {
    if !options.angular_version.is_some_and(|v| v.reads_interpolation_markers()) {
        return Ok(None);
    }
    let Some(value) = meta.get("interpolation") else { return Ok(None) };
    let markers =
        value.array()?.into_iter().map(AstValue::string).collect::<Result<Vec<_>, _>>()?;
    let [start, end] = markers.as_slice() else {
        return Err(LinkError::new(
            "Unsupported interpolation config, expected an array containing exactly two strings",
            value.span(),
        ));
    };
    let markers =
        InterpolationMarkers { start: allocator.alloc_str(start), end: allocator.alloc_str(end) };
    markers.error().map_or(Ok(Some(markers)), |message| Err(LinkError::new(message, value.span())))
}

/// The value of the `ViewEncapsulation` member an `encapsulation` reads.
fn read_encapsulation(value: AstValue<'_>) -> Result<u32, LinkError> {
    match value.symbol_name() {
        Some("Emulated") => Ok(0),
        Some("None") => Ok(2),
        Some("ShadowDom") => Ok(3),
        Some("ExperimentalIsolatedShadowDom") => Ok(4),
        Some(_) => Err(LinkError::new("Unsupported encapsulation", value.span())),
        None => Err(LinkError::new("Expected encapsulation to have a symbol name", value.span())),
    }
}

/// Whether the `ChangeDetectionStrategy` member a `changeDetection` reads is `OnPush`.
fn read_is_on_push(value: AstValue<'_>) -> Result<bool, LinkError> {
    match value.symbol_name() {
        Some("OnPush") => Ok(true),
        Some("Default" | "Eager") => Ok(false),
        Some(_) => Err(LinkError::new("Unsupported change detection strategy", value.span())),
        None => Err(LinkError::new(
            "Expected change detection strategy to have a symbol name",
            value.span(),
        )),
    }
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
    meta: AstObject<'_>,
    lines: &LineIndex<'_>,
    filename: &str,
    ns: &str,
    version: &DeclarationVersion,
    options: &LinkOptions,
    allocator: &'a Allocator,
    pool: &mut LinkPool<'a>,
) -> Result<(EmittedCode, EmittedCode), LinkError> {
    let source = lines.text();
    let template_value = meta.value("template")?;
    let Some(template) = template_value.as_string() else {
        return Err(LinkError::new(
            format!(
                "Expected the template string to be wrapped in quotes but got: {}",
                template_value.source(source)
            ),
            template_value.span(),
        ));
    };
    meta.boolean("isInline")?;
    let syntax = crate::component::LinkerTemplateSyntax {
        preserve_whitespaces: meta.boolean("preserveWhitespaces")?.unwrap_or(false),
        blocks: version.is_since(17, 0),
        let_declarations: version.is_since(18, 1),
        interpolation: read_interpolation(meta, options, allocator)?,
    };
    let dependencies = Dependencies::read(meta, source)?;

    // `deferBlockDependencies: [() => [import("./a").then(m => m.A)], null]`,
    // one entry per `@defer` block, emitted as written.
    let defer_block_deps: Vec<Option<Cow<'_, str>>> = meta
        .array("deferBlockDependencies")?
        .into_iter()
        .map(|deps| (!deps.is_null()).then(|| deps.source(source)))
        .collect();

    // Angular's `compileComponentFromMetadata` compiles the queries and the
    // host bindings (in `baseDirectiveFields`) before the template, with one
    // pool: the query predicates come first, then the host bindings'
    // constants, and the template reuses equal ones.
    let DirectiveFields {
        ty,
        selector,
        host,
        is_standalone,
        legacy_optional_chaining,
        has_input_transform,
        parts,
        declarations_js: directive_declarations_js,
    } = link_directive_fields(meta, lines, filename, ns, version, options, allocator, pool)?;

    // Pool the `attrs` const when the first selector has attributes, after the
    // host bindings and before the template. Only Angular before
    // v22.0.0-next.4 adds it, in `compileComponentFromMetadata` after
    // `baseDirectiveFields`.
    let mut attrs_pool = pool.open(allocator);
    let attrs = selector
        .as_deref()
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
        allocator.alloc_str(&template),
        (lines, template_value.span()),
        ty.name,
        filename,
        &syntax,
        ns,
        options.angular_version,
        &defer_block_deps,
        !is_standalone || dependencies.has_directives,
        legacy_optional_chaining,
        pool.next_index,
        &mut pool.shared,
        options.sourcemap,
    )
    .map_err(|diagnostics| template_errors(&diagnostics, template_value.span()))?;
    pool.next_index = template_output.next_pool_index;

    let mut definition = EmittedCode::from(format!(
        "/*@__PURE__*/ {ns}.\u{0275}\u{0275}defineComponent({{ {}",
        parts.join(", ")
    ));

    // features
    if let Some(features) = build_features(
        meta,
        host.as_ref(),
        has_input_transform,
        source,
        ns,
        options.angular_version,
        template_output.animations_feature,
    )? {
        definition.push_property("features", &features);
    }

    // attrs (pooled above, before Angular v22)
    if let Some(attrs) = attrs {
        definition.push_property("attrs", &attrs);
    }

    // ngContentSelectors, decls, vars, consts and template, from template compilation
    if let Some(ref ng_content_selectors) = template_output.ng_content_selectors_js {
        definition.push_property("ngContentSelectors", ng_content_selectors);
    }
    definition.push_property("decls", &template_output.decls.to_string());
    definition.push_property("vars", &template_output.vars.to_string());
    if let Some(ref consts) = template_output.consts_js {
        definition.push_property("consts", "");
        definition.push_code(consts);
    }
    definition.push_property("template", "");
    definition.push_code(&template_output.template_fn_js);

    // dependencies
    if !dependencies.types.is_empty() {
        // DeclarationListEmitMode.Closure: wrap in arrow function
        let arrow = if dependencies.has_forward_ref { "() => " } else { "" };
        definition
            .push_property("dependencies", &format!("{arrow}[{}]", dependencies.types.join(", ")));
    }

    // styles + encapsulation (interdependent)
    let encapsulation = meta.get("encapsulation").map_or(Ok(0), read_encapsulation)?;
    let is_emulated = encapsulation == 0;

    // Process styles: apply CSS scoping for Emulated encapsulation
    let mut has_styles = false;
    let mut styles_declarations_js = String::new();
    let styles = meta.strings("styles")?;
    if !styles.is_empty() {
        // A long style is shared once the scope uses it twice (Angular's
        // `constantPool.getConstLiteral(literal(style))`, after the template)
        let mut styles_pool = pool.open(allocator);
        let emitter = JsEmitter::with_core_namespace(ns);
        let mut scoped_styles: Vec<OutputExpression<'a>> = Vec::new();
        for style in &styles {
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
            definition.push_property("styles", &format!("[{}]", scoped_styles.join(", ")));
        }
    }

    // Encapsulation: downgrade Emulated → None when no styles
    // (per Angular compiler.ts: "If there is no style, don't generate css selectors on elements")
    if !is_emulated {
        definition.push_property("encapsulation", &encapsulation.to_string());
    } else if !has_styles {
        definition.push_property("encapsulation", "2");
    }
    // else: Emulated with styles is the default (0), no need to emit

    // data (animations)
    if let Some(animations) = meta.source("animations", source) {
        definition.push_property("data", &format!("{{ animation: {animations} }}"));
    }

    // changeDetection — resolve the enum member to its numeric value.
    // Angular v22: OnPush = 0, Eager = 1 (Default is a deprecated alias for
    // Eager). The runtime computes `onPush = changeDetection !== Eager`.
    //
    // A linker before v22 (when the app's version is known) defaults to
    // `Default` and leaves that out, like its compiler, which only writes a
    // strategy other than `Default` (`compileComponentFromMetadata`). So there
    // only an explicit OnPush gives a field.
    let pre_v22_linker =
        options.angular_version.is_some_and(|v| !v.change_detection_default_is_on_push());
    match meta.get("changeDetection").map(read_is_on_push).transpose()? {
        // Emitted explicitly unless the runtime is known to default to OnPush.
        // The TS compiler ships with the runtime it targets; this linker may
        // not know the consumer's version (`LinkOptions.angular_version` is
        // optional) and supports back to v19. Pre-v22 runtimes compute
        // `onPush = changeDetection === OnPush`, so an absent field reads as
        // Default there and the component would silently lose OnPush. `0` is
        // correct on both.
        Some(true) if pre_v22_linker || options.angular_version.is_none() => {
            definition.push_property("changeDetection", "0");
        }
        Some(true) => {}
        _ if pre_v22_linker => {}
        Some(false) => definition.push_property("changeDetection", "1"),
        // Omitted. Which strategy that meant depends on the version the library
        // was compiled against (Angular v22 made OnPush the default), and the
        // runtime reads an absent field as OnPush, so a pre-v22 declaration has
        // to say Eager out loud. Without this a component silently switches from
        // Eager to OnPush and stops re-rendering on anything that is not a signal
        // or input change.
        None if !version.is_since(22, 0) => definition.push_property("changeDetection", "1"),
        None => {}
    }

    definition.push_str(" })");

    // The query, host binding, attrs, template and style declarations, in the
    // order they were pooled
    let mut declarations = EmittedCode::from(directive_declarations_js);
    declarations.push_str(&attrs_declarations_js);
    declarations.push_code(&template_output.declarations_js);
    if !declarations.is_empty() && !declarations.code.ends_with('\n') {
        declarations.push_str("\n");
    }
    declarations.push_str(&styles_declarations_js);
    Ok((definition, declarations))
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
    fn test_link_factory_plain_dep_is_an_error() {
        // A dependency is an object with a token, never the token itself.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyPipe {
}
MyPipe.ɵfac = i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyPipe, deps: [SomeService], target: i0.ɵɵFactoryTarget.Pipe });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert_eq!(result.errors[0].message, "Unsupported syntax, expected an object literal.");
        assert_eq!(result.code, code);
    }

    #[test]
    fn test_link_factory_dep_without_token_is_an_error() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyPipe {
}
MyPipe.ɵfac = i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyPipe, deps: [{ optional: true }], target: i0.ɵɵFactoryTarget.Pipe });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert_eq!(result.errors[0].message, "Expected property 'token' to be present.");
        assert_eq!(result.code, code);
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
        // Angular's linker takes any token as written, so `null` throws when injected.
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
            result.code.contains("(i0.ɵɵinject(i0.Renderer2), i0.ɵɵinject(null))"),
            "token: null should be injected as written, got: {}",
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
            result.code.contains("=> (Maybe?.cls).\u{0275}fac(__ngFactoryType__)"),
            "optional chain should be parenthesized, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("=> (flag ? A : B).\u{0275}fac(__ngFactoryType__)"),
            "conditional should be parenthesized, got:\n{}",
            result.code
        );
        assert!(
            result.code.contains("=> Ns.Other.\u{0275}fac(__ngFactoryType__)"),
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
            result.code.contains(r#"name: [1, "name"]"#),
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
        let options = LinkOptions {
            angular_version: Some(AngularVersion::new(22, 2, 0)),
            ..LinkOptions::default()
        };
        let result = link_with_options(&allocator, code, "test.mjs", &options);
        assert!(result.linked);
        assert!(
            result.code.contains("signals: true"),
            "Signal directive should have signals: true, got:\n{}",
            result.code
        );
        // Angular's linker no longer reads `isSignal` from 22.3.0-rc.0
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(!result.code.contains("signals: true"), "{}", result.code);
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
        let options = LinkOptions {
            angular_version: Some(AngularVersion::new(22, 2, 0)),
            ..LinkOptions::default()
        };
        let result = link_with_options(&allocator, code, "test.mjs", &options);
        assert!(result.linked);
        assert!(
            result.code.contains("signals: true"),
            "Signal component should have signals: true, got:\n{}",
            result.code
        );
        // Angular's linker no longer reads `isSignal` from 22.3.0-rc.0
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(!result.code.contains("signals: true"), "{}", result.code);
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
    fn test_link_component_v19_prerelease_defaults_standalone_false() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyComponent {}
MyComponent.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "14.0.0", version: "19.0.0-rc.1", ngImport: i0, type: MyComponent, selector: "my-comp", template: "<div>Hello</div>" });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        assert!(
            result.code.contains("standalone: false"),
            "v19.0.0-rc.1 is before 19.0.0, from which standalone is the default, got:\n{}",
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
            result.code.contains("(function () {") && result.code.contains("})()"),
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
    fn test_link_injectable_use_class_same_type_no_deps() {
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {
}
MyService.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, useClass: MyService, providedIn: 'root' });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked);
        // The class may have constructor dependencies, which only its own factory knows.
        assert!(
            result
                .code
                .contains("factory: (__ngFactoryType__) => MyService.ɵfac(__ngFactoryType__)"),
            "useClass===type without deps should use the class's factory, got: {}",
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
            result.code.contains("dependencies: [i2.ChildComponent, i1.NgIf, i1.AsyncPipe]"),
            "Should list the components, then the directives and pipes, got:\n{}",
            result.code
        );
    }

    #[test]
    fn test_link_ng_module_list_that_is_no_array_is_an_error() {
        for list in ["SHARED", "function() { return foo(), [A]; }", "() => { return {a: A}; }"] {
            let allocator = Allocator::default();
            let code = format!(
                "import * as i0 from \"@angular/core\";\nclass M {{}}\nM.ɵmod = i0.ɵɵngDeclareNgModule({{ minVersion: \"14.0.0\", version: \"20.0.0\", ngImport: i0, type: M, exports: {list} }});\n"
            );
            let result = link(&allocator, &code, "test.mjs");
            assert_eq!(result.errors[0].message, "Unsupported syntax, expected an array literal.");
            assert_eq!(result.code, code);
        }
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
        // `providedIn` is read when the class is evaluated, so its forwardRef stays,
        // as Angular's linker writes it: an arrow on the `ngImport` namespace.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {}
MyService.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, providedIn: forwardRef(function() { return SomeModule; }) });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert!(result.linked, "Should have linked");
        assert!(
            result.code.contains("providedIn: i0.forwardRef(() => SomeModule)"),
            "providedIn should keep its forwardRef, got:\n{}",
            result.code
        );
    }

    // Angular's own fesm bundles reference core through the `i0` namespace import,
    // so every forwardRef they ship is `i0.forwardRef(...)` rather than a bare
    // `forwardRef(...)`. The TS linker matches on `callee.getSymbolName()`, which
    // returns the property name for a member expression, so both forms are read.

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
            result.code.contains("providedIn: i0.forwardRef(() => SomeModule)"),
            "providedIn should keep its forwardRef, got:\n{}",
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
    fn test_link_injectable_non_forward_ref_member_call_is_an_error() {
        // Only a callee *named* `forwardRef` unwraps. Angular's linker takes no other call.
        let allocator = Allocator::default();
        let code = r#"
import * as i0 from "@angular/core";
class MyService {}
MyService.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: MyService, useValue: config.getDefault(() => Fallback) });
"#;
        let result = link(&allocator, code, "test.mjs");
        assert_eq!(
            result.errors[0].message,
            "Unsupported expression, expected a `forwardRef()` call or a type reference"
        );
        assert_eq!(result.code, code);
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
