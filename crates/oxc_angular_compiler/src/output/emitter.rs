//! JavaScript code emitter for Angular template compilation.
//!
//! This module emits JavaScript code from the Output AST after all
//! IR transformation phases are complete.
//!
//! Ported from Angular's `output/abstract_emitter.ts` and `output/abstract_js_emitter.ts`.
//!
//! ## Source Map Support
//!
//! On request, the emitter records which parts of the code come from where, as
//! [`Mark`]s: at the start and the end of the nodes that ngtsc's translator gives a
//! source map range.
//!
//! See: `packages/compiler-cli/src/ngtsc/translator/src/translator.ts`

use std::borrow::Cow;
use std::rc::Rc;

use oxc_diagnostics::OxcDiagnostic;
use oxc_span::Span;
use oxc_str::Ident;

use super::ast::{
    ArrowFunctionBody, BinaryOperator, DeclareVarStmt, DynamicImportUrl, FnParam, LeadingComment,
    LiteralArrayExpr, LiteralValue, OutputExpression, OutputStatement, UnaryOperator,
};
use super::source_map::{ClassNames, EmittedCode, Mark, is_file_node};
use crate::AngularVersion;
use crate::util::lone_surrogate::{Piece, has_lone_surrogate, pieces, split_first_piece};

// ============================================================================
// Constants
// ============================================================================

const INDENT_WITH: &str = "  ";
const LINE_LENGTH_LIMIT: usize = 80;
const PURE_COMMENT: &str = "/*@__PURE__*/ ";

// ============================================================================
// Emitter Context
// ============================================================================

/// A single emitted line.
///
/// See: `packages/compiler/src/output/abstract_emitter.ts:18-23`
#[derive(Debug)]
struct EmittedLine {
    /// Current indentation level.
    indent: usize,
    /// Where its text starts in [`EmitterContext::text`]. It ends where the
    /// next line's starts.
    start: usize,
    /// Length of its text in characters.
    parts_length: usize,
    /// The index of its first mark in [`EmitterContext::marks`].
    first_mark: usize,
}

/// Context for emitting code, managing indentation and lines.
///
/// See: `packages/compiler/src/output/abstract_emitter.ts:45-126`
#[derive(Debug)]
pub struct EmitterContext {
    /// Current indentation level.
    indent: usize,
    /// The text of all lines, one after the other, without their indentation
    /// and line breaks.
    text: String,
    /// All emitted lines.
    lines: Vec<EmittedLine>,
    /// Where the parts of [`Self::text`] come from, by their offsets in it. `None` when
    /// nothing needs them.
    marks: Option<Vec<Mark>>,
    /// Diagnostics collected during emission.
    pub diagnostics: std::vec::Vec<OxcDiagnostic>,
}

impl EmitterContext {
    /// Create a new root context.
    pub fn new() -> Self {
        Self {
            indent: 0,
            text: String::new(),
            lines: vec![EmittedLine { indent: 0, start: 0, parts_length: 0, first_mark: 0 }],
            marks: None,
            diagnostics: std::vec::Vec::new(),
        }
    }

    /// Create a new context that records where the code comes from.
    pub fn with_marks() -> Self {
        Self { marks: Some(Vec::new()), ..Self::new() }
    }

    /// Records that the text from here on comes from `position`, after `skip` more bytes.
    #[expect(clippy::cast_possible_truncation, reason = "the code of a file is under 4 GiB")]
    fn mark(&mut self, skip: usize, position: u32) {
        if let Some(marks) = &mut self.marks {
            marks.push(Mark { offset: (self.text.len() + skip) as u32, position });
        }
    }

    /// Get the current line.
    ///
    /// # Invariant
    /// Lines is always non-empty: initialized with one element in `new()`,
    /// and `println()` only pushes (never pops below 1).
    fn current_line(&self) -> &EmittedLine {
        // Invariant: lines is always non-empty (initialized with one element in new(),
        // and println() only pushes, never pops below 1).
        &self.lines[self.lines.len() - 1]
    }

    /// Get the current line mutably.
    ///
    /// # Invariant
    /// Lines is always non-empty: initialized with one element in `new()`,
    /// and `println()` only pushes (never pops below 1).
    fn current_line_mut(&mut self) -> &mut EmittedLine {
        // Invariant: lines is always non-empty (initialized with one element in new(),
        // and println() only pushes, never pops below 1).
        let len = self.lines.len();
        &mut self.lines[len - 1]
    }

    /// Records that a node from `span` starts here.
    fn mark_start(&mut self, span: Option<Span>) {
        if let Some(span) = span {
            self.mark(0, span.start);
        }
    }

    /// Marks the words of `text`, the next to print, which was copied from `span`.
    fn mark_copy(&mut self, text: &str, span: Option<Span>) {
        if let (Some(marks), Some(span)) = (&mut self.marks, span) {
            let offset = self.text.len() as u32;
            marks.extend(word_starts(text).map(|start| Mark {
                offset: offset + start as u32,
                position: span.start + start as u32,
            }));
        }
    }

    /// Records that a node from `span` ends here.
    fn mark_end(&mut self, span: Option<Span>) {
        if let Some(span) = span {
            self.mark(0, span.end);
        }
    }

    /// Print a string to the current line.
    ///
    /// See: `packages/compiler/src/output/abstract_emitter.ts:89-98`
    pub fn print(&mut self, part: &str) {
        if !part.is_empty() {
            // Count Unicode characters, not bytes.
            // This matches Angular's JavaScript behavior where "ɵɵ" counts as 2 chars.
            let chars = if part.is_ascii() { part.len() } else { part.chars().count() };
            self.current_line_mut().parts_length += chars;
            self.text.push_str(part);
        }
    }

    /// Print a string and start a new line.
    pub fn println(&mut self, part: &str) {
        self.print(part);
        self.newline();
    }

    /// Start a new line.
    pub fn newline(&mut self) {
        self.lines.push(EmittedLine {
            indent: self.indent,
            start: self.text.len(),
            parts_length: 0,
            first_mark: self.marks.as_ref().map_or(0, Vec::len),
        });
    }

    /// Check if the current line is empty.
    pub fn line_is_empty(&self) -> bool {
        self.current_line().start == self.text.len()
    }

    /// Get the current line length including indentation.
    pub fn line_length(&self) -> usize {
        let line = self.current_line();
        line.indent * INDENT_WITH.len() + line.parts_length
    }

    /// Increase indentation.
    pub fn inc_indent(&mut self) {
        self.indent += 1;
        if self.line_is_empty() {
            self.current_line_mut().indent = self.indent;
        }
    }

    /// Decrease indentation.
    pub fn dec_indent(&mut self) {
        self.indent = self.indent.saturating_sub(1);
        if self.line_is_empty() {
            self.current_line_mut().indent = self.indent;
        }
    }

    /// Remove the last line if it's empty.
    pub fn remove_empty_last_line(&mut self) {
        if self.line_is_empty() && self.lines.len() > 1 {
            self.lines.pop();
        }
    }

    /// The lines, without the last one when it's empty, each with its text.
    fn source_lines(&self) -> impl Iterator<Item = (&EmittedLine, &str)> {
        let count = if self.line_is_empty() { self.lines.len() - 1 } else { self.lines.len() };
        let ends = self.lines.iter().skip(1).map(|next| next.start).chain([self.text.len()]);
        self.lines
            .iter()
            .zip(ends)
            .take(count)
            .map(|(line, end)| (line, &self.text[line.start..end]))
    }

    /// Convert the context to a source string.
    pub fn to_source(&self) -> String {
        let indents: usize = self.lines.iter().map(|line| line.indent * INDENT_WITH.len()).sum();
        let mut source = String::with_capacity(self.text.len() + indents + self.lines.len());
        for (index, (line, text)) in self.source_lines().enumerate() {
            if index > 0 {
                source.push('\n');
            }
            if !text.is_empty() {
                for _ in 0..line.indent {
                    source.push_str(INDENT_WITH);
                }
                source.push_str(text);
            }
        }
        source
    }

    /// Convert the context to its source, with the marks if they were recorded.
    pub fn into_code(self) -> EmittedCode {
        let code = self.to_source();
        let Some(mut marks) = self.marks else { return code.into() };
        // The marks move by the indentation and the line breaks up to their line.
        let mut inserted = 0;
        for (index, line) in self.lines.iter().enumerate() {
            let next = self.lines.get(index + 1);
            let end = next.map_or(self.text.len(), |next| next.start);
            if line.start < end {
                inserted += line.indent * INDENT_WITH.len();
            }
            let end_mark = next.map_or(marks.len(), |next| next.first_mark);
            for mark in &mut marks[line.first_mark..end_mark] {
                mark.offset += inserted as u32;
            }
            inserted += 1;
        }
        EmittedCode { code, marks }
    }
}

impl Default for EmitterContext {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// JavaScript Emitter
// ============================================================================

// ============================================================================
// JavaScript Emitter
// ============================================================================

/// JavaScript code emitter.
///
/// Converts Output AST to JavaScript source code.
pub struct JsEmitter {
    /// Whether to escape $ in strings.
    escape_dollar_in_strings: bool,
    /// Name to print instead of `i0` for the `@angular/core` namespace.
    core_namespace: Option<String>,
    /// How string literals print text outside ASCII.
    non_ascii: NonAscii,
    /// What to print before code that may have type errors ([`ts_ignore_comment`]).
    ts_ignore: &'static str,
    /// Whether to record where the code comes from.
    marks: bool,
    /// Where a class that the code mentions is declared.
    class_names: Option<Rc<ClassNames>>,
}

const TS_IGNORE: &str = "/* @ts-ignore */ ";

/// What `version` of Angular (`None`: the latest) writes before generated code that may have
/// type errors, if it does ([`AngularVersion::emits_ts_ignore_comments`]).
pub(crate) fn ts_ignore_comment(version: Option<AngularVersion>) -> &'static str {
    if version.is_none_or(|v| v.emits_ts_ignore_comments()) { TS_IGNORE } else { "" }
}

impl JsEmitter {
    /// Create a new JavaScript emitter. Strings print like ngtsc prints them: text
    /// outside ASCII as `\uXXXX` escapes (see [`escape_string`]).
    pub fn new() -> Self {
        Self {
            escape_dollar_in_strings: false,
            core_namespace: None,
            non_ascii: NonAscii::Escape,
            ts_ignore: TS_IGNORE,
            marks: false,
            class_names: None,
        }
    }

    /// An emitter for linker output: strings print like the Angular linker's Babel
    /// generator prints them (see [`escape_string_for_linker`]).
    pub fn for_linker() -> Self {
        Self { non_ascii: NonAscii::Linker, ..Self::new() }
    }

    /// A linker emitter (see [`JsEmitter::for_linker`]) that prints `ns` instead of `i0`
    /// for the `@angular/core` namespace, because a minified library may import
    /// `@angular/core` under any name.
    pub fn with_core_namespace(ns: &str) -> Self {
        Self { core_namespace: Some(ns.to_string()), ..Self::for_linker() }
    }

    /// This emitter for the output of `version` (`None`: the latest), which decides about
    /// [`ts_ignore_comment`].
    #[must_use]
    pub fn for_version(mut self, version: Option<AngularVersion>) -> Self {
        self.ts_ignore = ts_ignore_comment(version);
        self
    }

    /// This emitter, with whether [`Self::emit_expression_code`] and
    /// [`Self::emit_statement_code`] record where the code comes from.
    #[must_use]
    pub fn with_marks(mut self, marks: bool) -> Self {
        self.marks = marks;
        self
    }

    /// This emitter, with where the classes that the code mentions are declared.
    #[must_use]
    pub fn with_class_names(mut self, class_names: Option<&Rc<ClassNames>>) -> Self {
        self.class_names = class_names.cloned();
        self
    }

    /// The context for code with marks, if the emitter records them.
    fn code_context(&self) -> EmitterContext {
        if self.marks { EmitterContext::with_marks() } else { EmitterContext::new() }
    }

    /// Emit an expression, with its marks if [asked for](Self::with_marks).
    pub fn emit_expression_code(&self, expr: &OutputExpression<'_>) -> EmittedCode {
        let mut ctx = self.code_context();
        self.visit_expression(expr, &mut ctx);
        ctx.into_code()
    }

    /// Emit a statement, with its marks if [asked for](Self::with_marks).
    pub fn emit_statement_code(&self, stmt: &OutputStatement<'_>) -> EmittedCode {
        let mut ctx = self.code_context();
        self.visit_statement(stmt, &mut ctx);
        ctx.into_code()
    }

    /// Emit multiple statements, with their marks if [asked for](Self::with_marks).
    pub fn emit_statements_code(&self, stmts: &[OutputStatement<'_>]) -> EmittedCode {
        let mut ctx = self.code_context();
        self.visit_all_statements(stmts, &mut ctx);
        ctx.into_code()
    }

    /// `s` as a quoted string literal, in this emitter's style.
    fn quote(&self, s: &str) -> String {
        escape_string_with(s, self.escape_dollar_in_strings, self.non_ascii)
    }

    /// Emit an expression to a string.
    pub fn emit_expression<'a>(&self, expr: &OutputExpression<'a>) -> String {
        let mut ctx = EmitterContext::new();
        self.visit_expression(expr, &mut ctx);
        ctx.to_source()
    }

    /// Emit a statement to a string.
    pub fn emit_statement<'a>(&self, stmt: &OutputStatement<'a>) -> String {
        let mut ctx = EmitterContext::new();
        self.visit_statement(stmt, &mut ctx);
        ctx.to_source()
    }

    /// Emit multiple statements to a string.
    pub fn emit_statements<'a>(&self, stmts: &[OutputStatement<'a>]) -> String {
        let mut ctx = EmitterContext::new();
        self.visit_all_statements(stmts, &mut ctx);
        ctx.to_source()
    }

    // ========================================================================
    // Statement Visitors
    // ========================================================================

    fn visit_statement<'a>(&self, stmt: &OutputStatement<'a>, ctx: &mut EmitterContext) {
        match stmt {
            OutputStatement::DeclareVar(s) => self.visit_declare_var_stmt(s, ctx),
            OutputStatement::DeclareFunction(s) => self.visit_declare_function_stmt(s, ctx),
            OutputStatement::Expression(s) => self.visit_expression_stmt(&s.expr, ctx),
            OutputStatement::Return(s) => self.visit_return_stmt(&s.value, ctx),
            OutputStatement::If(s) => self.visit_if_stmt(s, ctx),
            OutputStatement::TsIgnore => ctx.print(self.ts_ignore),
        }
    }

    /// Visit all statements, adding blank lines between top-level const/function declarations.
    ///
    /// This matches Angular's output formatting which adds a blank line between:
    /// - Consecutive const declarations
    /// - Consecutive function declarations
    /// - Between const and function declarations
    fn visit_all_statements<'a>(&self, stmts: &[OutputStatement<'a>], ctx: &mut EmitterContext) {
        for (i, stmt) in stmts.iter().enumerate() {
            // Add blank line between top-level declarations (const/function)
            if i > 0 {
                let prev_stmt = &stmts[i - 1];
                let needs_blank_line = matches!(
                    (prev_stmt, stmt),
                    (OutputStatement::DeclareVar(_), OutputStatement::DeclareVar(_))
                        | (OutputStatement::DeclareVar(_), OutputStatement::DeclareFunction(_))
                        | (
                            OutputStatement::DeclareFunction(_),
                            OutputStatement::DeclareFunction(_)
                        )
                        | (OutputStatement::DeclareFunction(_), OutputStatement::DeclareVar(_))
                );
                if needs_blank_line {
                    ctx.newline();
                }
            }
            self.visit_statement(stmt, ctx);
        }
    }

    fn visit_declare_var_stmt(&self, stmt: &DeclareVarStmt<'_>, ctx: &mut EmitterContext) {
        // Print leading comment if present
        // See: packages/compiler/src/output/abstract_emitter.ts:218-235
        if let Some(ref comment) = stmt.leading_comment {
            self.print_leading_comment(comment, ctx);
        }

        // Use 'const' for FINAL modifier, 'let' otherwise
        // This matches Angular's TypeScript translator behavior:
        // See: packages/compiler-cli/src/ngtsc/translator/src/translator.ts:87-101
        // Angular's abstract_js_emitter always uses 'var' for downleveled output,
        // but the TypeScript translator uses const/let for modern output.
        let keyword =
            if stmt.modifiers.has(super::ast::StmtModifier::FINAL) { "const " } else { "let " };
        ctx.print(keyword);
        ctx.print(&stmt.name);
        if let Some(ref value) = stmt.value {
            ctx.print(" = ");
            // `goog` of a message for Closure may not be declared.
            if matches!(stmt.leading_comment, Some(LeadingComment::JSDoc(_))) {
                ctx.print(self.ts_ignore);
            }
            self.visit_expression(value, ctx);
        }
        ctx.println(";");
    }

    /// Print a leading comment.
    ///
    /// See: `packages/compiler/src/output/abstract_emitter.ts:218-235`
    fn print_leading_comment(&self, comment: &LeadingComment<'_>, ctx: &mut EmitterContext) {
        match comment {
            LeadingComment::JSDoc(jsdoc) => {
                // Format JSDoc comment with @desc, @meaning, and @suppress tags
                // See: packages/compiler/src/output/output_jit_trusted_types.ts
                ctx.print("/**");
                // `@` in the text is escaped, as Angular's `tagToString` does, so it starts no tag.
                if let Some(ref desc) = jsdoc.description {
                    ctx.print(" @desc ");
                    ctx.print(&desc.as_str().replace('@', "\\@"));
                } else {
                    ctx.print(" @suppress {msgDescriptions}");
                }
                if let Some(ref meaning) = jsdoc.meaning {
                    ctx.print(" @meaning ");
                    ctx.print(&meaning.as_str().replace('@', "\\@"));
                }
                ctx.println(" */");
            }
            LeadingComment::SingleLine(text) => {
                ctx.print("// ");
                ctx.println(text.as_str());
            }
            LeadingComment::MultiLine(text) => {
                // Format multi-line comments with proper leading space before * on continuation lines.
                // Angular outputs:
                //   /*
                //    * @license
                //    * Copyright Google LLC
                //    */
                // Note the space before * on each line.
                let formatted = text
                    .as_str()
                    .lines()
                    .enumerate()
                    .map(|(i, line)| {
                        if i == 0 {
                            // First line: just the content (will be prefixed with /*)
                            line.to_string()
                        } else {
                            // Continuation lines: ensure leading space before *
                            let trimmed = line.trim_start();
                            if trimmed.starts_with('*') {
                                format!(" {trimmed}")
                            } else {
                                format!(" * {line}")
                            }
                        }
                    })
                    .collect::<Vec<_>>()
                    .join("\n");
                ctx.print("/*");
                ctx.print(&formatted);
                ctx.println(" */");
            }
        }
    }

    fn visit_declare_function_stmt(
        &self,
        stmt: &super::ast::DeclareFunctionStmt<'_>,
        ctx: &mut EmitterContext,
    ) {
        ctx.print("function ");
        ctx.print(&stmt.name);
        ctx.print("(");
        self.visit_params(&stmt.params, ctx);
        ctx.println(") {");
        ctx.inc_indent();
        for s in &stmt.statements {
            self.visit_statement(s, ctx);
        }
        ctx.dec_indent();
        ctx.println("}");
    }

    fn visit_expression_stmt<'a>(&self, expr: &OutputExpression<'a>, ctx: &mut EmitterContext) {
        // A statement may not start with `{` or `function`: that would be a block or a
        // declaration. Ported from TypeScript's `parenthesizeExpressionOfExpressionStatement`.
        let parenthesize = emits_leading_brace(expr)
            || matches!(leftmost_expression(expr), OutputExpression::Function(_));
        self.visit_parenthesized_if(parenthesize, expr, ctx);
        ctx.println(";");
    }

    fn visit_return_stmt<'a>(&self, value: &OutputExpression<'a>, ctx: &mut EmitterContext) {
        ctx.print("return ");
        self.visit_expression(value, ctx);
        ctx.println(";");
    }

    fn visit_if_stmt(&self, stmt: &super::ast::IfStmt<'_>, ctx: &mut EmitterContext) {
        ctx.print("if (");
        self.visit_expression(&stmt.condition, ctx);
        ctx.print(") {");

        let has_else = !stmt.false_case.is_empty();
        if stmt.true_case.len() <= 1 && !has_else {
            ctx.print(" ");
            for s in &stmt.true_case {
                self.visit_statement(s, ctx);
            }
            ctx.remove_empty_last_line();
            ctx.print(" ");
        } else {
            ctx.newline();
            ctx.inc_indent();
            for s in &stmt.true_case {
                self.visit_statement(s, ctx);
            }
            ctx.dec_indent();
            if has_else {
                ctx.println("} else {");
                ctx.inc_indent();
                for s in &stmt.false_case {
                    self.visit_statement(s, ctx);
                }
                ctx.dec_indent();
            }
        }
        ctx.println("}");
    }

    // ========================================================================
    // Expression Visitors
    // ========================================================================

    fn visit_expression(&self, expr: &OutputExpression<'_>, ctx: &mut EmitterContext) {
        if ctx.marks.is_some() {
            let span = match expr {
                OutputExpression::ReadVar(name) if name.source_span.is_none() => self
                    .class_names
                    .as_ref()
                    .and_then(|names| names.get(name.name.as_str()).copied()),
                _ => mapped_span(expr),
            };
            self.visit_expression_at(expr, span, ctx);
        } else {
            self.print_expression(expr, ctx);
        }
    }

    /// Visits an expression that comes from `span` if there is one, wherever it says it does.
    fn visit_expression_or_at(
        &self,
        expr: &OutputExpression<'_>,
        span: Option<Span>,
        ctx: &mut EmitterContext,
    ) {
        if span.is_some() && ctx.marks.is_some() {
            self.visit_expression_at(expr, span, ctx);
        } else {
            self.visit_expression(expr, ctx);
        }
    }

    /// Visits an expression that comes from `span`, marking its start and its end, as
    /// TypeScript's emitter maps those of a node with a source map range.
    fn visit_expression_at(
        &self,
        expr: &OutputExpression<'_>,
        span: Option<Span>,
        ctx: &mut EmitterContext,
    ) {
        let Some(span) = span else { return self.print_expression(expr, ctx) };
        // The node starts after its comment.
        let comment = match expr {
            OutputExpression::InvokeFunction(call) if call.pure => PURE_COMMENT.len(),
            _ => 0,
        };
        ctx.mark(comment, span.start);
        self.print_expression(expr, ctx);
        ctx.mark(0, span.end);
    }

    fn print_expression<'a>(&self, expr: &OutputExpression<'a>, ctx: &mut EmitterContext) {
        match expr {
            OutputExpression::Literal(e) => self.visit_literal(&e.value, ctx),
            OutputExpression::LiteralArray(e) => self.visit_literal_array(e, ctx),
            OutputExpression::LiteralMap(e) => self.visit_literal_map(&e.entries, ctx),
            OutputExpression::RegularExpressionLiteral(e) => {
                ctx.print("/");
                ctx.print(&e.body);
                ctx.print("/");
                if let Some(ref flags) = e.flags {
                    ctx.print(flags);
                }
            }
            OutputExpression::TemplateLiteral(e) => self.visit_template_literal(e, ctx),
            OutputExpression::TaggedTemplateLiteral(e) => {
                self.visit_tagged_template_literal(e, ctx);
            }
            OutputExpression::ReadVar(e) => {
                let name = match &self.core_namespace {
                    Some(ns) if e.name == crate::r3::CORE_ALIAS => ns.as_str(),
                    _ => e.name.as_str(),
                };
                ctx.print(name);
            }
            OutputExpression::ReadProp(e) => {
                self.visit_receiver(&e.receiver, ctx);
                // A name with a stored lone surrogate (`'q\uD800'`) can only be
                // written as a key (ngtsc prints it raw, as U+FFFD).
                if has_lone_surrogate(&e.name) {
                    ctx.print(if e.optional { "?.[" } else { "[" });
                    let key = self.quote(&e.name);
                    ctx.print(&key);
                    ctx.print("]");
                } else {
                    // The first dot after an integer belongs to the number: `1..toFixed()`.
                    if !e.optional && is_integer_literal_text(&e.receiver) {
                        ctx.print(".");
                    }
                    ctx.print(if e.optional { "?." } else { "." });
                    // The name is a node of its own, at the end.
                    if let Some(span) = e.source_span.filter(|span| is_file_node(*span)) {
                        ctx.mark(0, span.end - e.name.len() as u32);
                    }
                    ctx.print(&e.name);
                }
            }
            OutputExpression::ReadKey(e) => {
                self.visit_receiver(&e.receiver, ctx);
                if e.optional {
                    ctx.print("?.[");
                } else {
                    ctx.print("[");
                }
                self.visit_expression(&e.index, ctx);
                ctx.print("]");
            }
            OutputExpression::BinaryOperator(e) => {
                ctx.print("(");
                // Parentheses are required when mixing nullish coalescing (??) with logical
                // operators (&&, ||) to avoid JavaScript syntax errors.
                //
                // Required cases:
                // 1. `(a && b) ?? c` or `(a || b) ?? c` - logical on left of ??
                // 2. `a ?? (b && c)` or `a ?? (b || c)` - logical on right of ??
                // 3. `(a ?? b) && c` or `(a ?? b) || c` - ?? on left of logical
                // 4. `(a ? b : c) ?? d` - conditional on left of ??
                //
                // See: angular/packages/compiler/src/template/pipeline/src/phases/strip_nonrequired_parentheses.ts
                let lhs_needs_extra_parens = self.needs_extra_parens_for_lhs(e.operator, &e.lhs);
                let rhs_needs_extra_parens = self.needs_extra_parens_for_rhs(e.operator, &e.rhs);

                self.visit_parenthesized_if(lhs_needs_extra_parens, &e.lhs, ctx);
                ctx.print(" ");
                ctx.print(binary_operator_to_str(e.operator));
                ctx.print(" ");
                self.visit_parenthesized_if(rhs_needs_extra_parens, &e.rhs, ctx);
                ctx.print(")");
            }
            OutputExpression::UnaryOperator(e) => {
                if e.parens {
                    ctx.print("(");
                }
                let op = unary_operator_to_str(e.operator);
                if e.is_prefix {
                    ctx.print(op);
                    // `- --a` must not print as `---a`, which parses as `--(-a)`.
                    if starts_with_operator_char(&e.expr, op.as_bytes()[0]) {
                        ctx.print(" ");
                    }
                    self.visit_operand(&e.expr, ctx);
                } else {
                    self.visit_operand(&e.expr, ctx);
                    ctx.print(op);
                }
                if e.parens {
                    ctx.print(")");
                }
            }
            OutputExpression::Conditional(e) => {
                ctx.print("(");
                // The TypeScript printer has no parentheses around an arrow function here,
                // so `((x) => x) ? a : b` becomes an arrow function that returns a ternary.
                // The linker prints with Babel, which has them.
                let arrow_needs_parens = self.non_ascii == NonAscii::Linker
                    && matches!(e.condition.as_ref(), OutputExpression::ArrowFunction(_));
                self.visit_parenthesized_if(arrow_needs_parens, &e.condition, ctx);
                ctx.print("? ");
                self.visit_expression(&e.true_case, ctx);
                ctx.print(": ");
                if let Some(ref false_case) = e.false_case {
                    self.visit_expression(false_case, ctx);
                } else {
                    ctx.print("null");
                }
                ctx.print(")");
            }
            OutputExpression::Not(e) => {
                ctx.print("!");
                self.visit_operand(&e.condition, ctx);
            }
            OutputExpression::Typeof(e) => {
                ctx.print("typeof ");
                self.visit_operand(&e.expr, ctx);
            }
            OutputExpression::Void(e) => {
                ctx.print("void ");
                self.visit_operand(&e.expr, ctx);
            }
            OutputExpression::Parenthesized(e) => {
                // Keep the parens. `Parenthesized` carries source parens —
                // ngtsc emits such expressions verbatim via WrappedNodeExpr —
                // or a required paren the strip_nonrequired_parentheses phase
                // kept. Dropping them breaks `({a: 1}).a`, `(-1) ** 2`,
                // `(1).toString()` and `(obj?.m)()` (issue #510). Upstream's
                // emitter drops ParenthesizedExpr parens only because it
                // re-adds them contextually via `shouldParenthesize` and never
                // sees source parens at all.
                //
                // Skip printing when the inner expression already wraps
                // itself, or `((a + b))` sources would emit double parens.
                let self_parenthesized = matches!(
                    e.expr.as_ref(),
                    OutputExpression::BinaryOperator(_)
                        | OutputExpression::Conditional(_)
                        | OutputExpression::Comma(_)
                ) || matches!(&e.expr.as_ref(), OutputExpression::UnaryOperator(u) if u.parens);
                if !self_parenthesized {
                    ctx.print("(");
                }
                self.visit_expression(&e.expr, ctx);
                if !self_parenthesized {
                    ctx.print(")");
                }
            }
            OutputExpression::Comma(e) => {
                ctx.print("(");
                self.visit_all_expressions(&e.parts, ctx, ",");
                ctx.print(")");
            }
            OutputExpression::Function(e) => {
                ctx.print("function");
                if let Some(ref name) = e.name {
                    ctx.print(" ");
                    ctx.print(name);
                }
                ctx.print("(");
                self.visit_params(&e.params, ctx);
                ctx.println(") {");
                ctx.inc_indent();
                for s in &e.statements {
                    self.visit_statement(s, ctx);
                }
                ctx.dec_indent();
                ctx.print("}");
            }
            OutputExpression::ArrowFunction(e) => {
                ctx.print("(");
                self.visit_params(&e.params, ctx);
                ctx.print(") =>");
                match &e.body {
                    ArrowFunctionBody::Expression(body_expr) => {
                        // The body needs parens when its emitted text starts
                        // with `{` — a bare object literal, or an expression
                        // whose leftmost token is one, like
                        // `({value: v}).value` (issue #510). A `Parenthesized`
                        // body prints its own parens when needed, so a raw
                        // `LiteralMap` inside it is still covered.
                        let needs_parens = emits_leading_brace(body_expr);
                        self.visit_parenthesized_if(needs_parens, body_expr, ctx);
                    }
                    ArrowFunctionBody::Statements(stmts) => {
                        ctx.println("{");
                        ctx.inc_indent();
                        for s in stmts {
                            self.visit_statement(s, ctx);
                        }
                        ctx.dec_indent();
                        ctx.print("}");
                    }
                }
            }
            OutputExpression::InvokeFunction(e) => self.visit_call(e, ctx),
            OutputExpression::Instantiate(e) => {
                ctx.print("new ");
                // A user `useClass` like `makeClass()` must not take the
                // constructor arguments: ngtsc emits `new (makeClass())(dep)`.
                let should_parenthesize = new_callee_needs_parens(&e.class_expr);
                self.visit_parenthesized_if(should_parenthesize, &e.class_expr, ctx);
                ctx.print("(");
                self.visit_all_expressions(&e.args, ctx, ",");
                ctx.print(")");
            }
            OutputExpression::DynamicImport(e) => {
                // TypeScript may want an extension in the path of a deferred dependency.
                if matches!(e.url, DynamicImportUrl::String(_)) {
                    ctx.print(self.ts_ignore);
                }
                ctx.print("import(");
                // Emit url_comment if present (e.g., /* @vite-ignore */)
                if let Some(comment) = &e.url_comment {
                    ctx.print("/* ");
                    ctx.print(comment);
                    ctx.print(" */ ");
                }
                match &e.url {
                    DynamicImportUrl::String(s) => {
                        ctx.print(&self.quote(s));
                    }
                    DynamicImportUrl::Expression(expr) => {
                        self.visit_expression(expr, ctx);
                    }
                }
                ctx.print(")");
            }
            OutputExpression::External(e) => {
                // External references are handled by the module system
                if let Some(ref name) = e.value.name {
                    ctx.print(name);
                }
            }
            OutputExpression::LocalizedString(e) => {
                self.visit_localized_string(e, ctx);
            }
            OutputExpression::WrappedNode(e) => {
                // A wrapped node of the class's file is emitted as written, as
                // ngtsc's `ExpressionTranslatorVisitor.visitWrappedNodeExpr`
                // does.
                ctx.print(&e.node_id);
            }
            OutputExpression::WrappedIrNode(_) => {
                // Wrapped IR expressions should not appear in JavaScript output.
                // They should be resolved during the reify phase before emission.
                ctx.diagnostics.push(OxcDiagnostic::error(
                    "Cannot emit a WrappedIrExpr in JavaScript. WrappedIrExpr should be resolved before emission."
                ));
                // Emit undefined as fallback
                ctx.print("undefined");
            }
            OutputExpression::SpreadElement(e) => {
                ctx.print("...");
                self.visit_expression(&e.expr, ctx);
            }
            OutputExpression::RawSource(e) => {
                if e.is_copy {
                    ctx.mark_copy(&e.source, e.source_span);
                }
                ctx.print(&e.source);
            }
        }
    }

    fn visit_literal(&self, value: &LiteralValue<'_>, ctx: &mut EmitterContext) {
        match value {
            LiteralValue::Null => ctx.print("null"),
            LiteralValue::Undefined => ctx.print("undefined"),
            LiteralValue::Boolean(b) => ctx.print(if *b { "true" } else { "false" }),
            // Use JS-compatible formatting to match Angular's template literal coercion
            LiteralValue::Number(n) => ctx.print(&format_number_like_js(*n)),
            LiteralValue::String(s) => ctx.print(&self.quote(s)),
        }
    }

    /// Visit a literal array expression.
    ///
    /// When the array would exceed the line length limit, formats it as multi-line
    /// with each element on its own line and a trailing comma after the last element.
    /// This matches the TypeScript printer behavior used by Angular's ngtsc compiler.
    ///
    /// Single-line: `[a,b,c]`
    /// Multi-line:
    /// ```text
    /// [element1,element2,element3,
    ///     element4,
    ///     element5]
    /// ```
    fn visit_literal_array(&self, array: &LiteralArrayExpr<'_>, ctx: &mut EmitterContext) {
        // ngtsc's translator maps each entry, not the array, to the span of the array.
        let entry_span = array.source_span.filter(|span| !is_file_node(*span));
        ctx.print("[");
        self.visit_all_expressions_at(&array.entries, entry_span, ctx, ",");
        ctx.print("]");
    }

    /// Visit a literal map (object literal) expression.
    ///
    /// Handles line-breaking for large objects - when line length exceeds 80 chars,
    /// entries are wrapped to new lines with double indent for continuations.
    ///
    /// See: `packages/compiler/src/output/abstract_emitter.ts:455-471` (visitLiteralMapExpr)
    /// See: `packages/compiler/src/output/abstract_emitter.ts:492-520` (visitAllObjects)
    fn visit_literal_map<'a>(
        &self,
        entries: &[super::ast::LiteralMapEntry<'a>],
        ctx: &mut EmitterContext,
    ) {
        ctx.print("{");
        let mut incremented_indent = false;
        for (i, entry) in entries.iter().enumerate() {
            if i > 0 {
                // Check line length and break if needed
                if ctx.line_length() > LINE_LENGTH_LIMIT {
                    ctx.println(",");
                    if !incremented_indent {
                        // Continuation lines are marked with double indent
                        ctx.inc_indent();
                        ctx.inc_indent();
                        incremented_indent = true;
                    }
                } else {
                    ctx.print(",");
                }
            }
            if let Some((before, _)) = &entry.comments {
                ctx.print(before);
            }
            if entry.is_spread {
                ctx.mark_start(entry.key_span);
                ctx.print("...");
                self.visit_expression(&entry.value, ctx);
                ctx.mark_end(entry.key_span);
            } else if entry.is_shorthand() {
                self.visit_expression(&entry.value, ctx);
            } else {
                if entry.is_getter {
                    ctx.print("get ");
                }
                ctx.mark_start(entry.key_span);
                if entry.key_as_written {
                    ctx.print(&entry.key);
                } else {
                    let key = escape_identifier(
                        &entry.key,
                        self.escape_dollar_in_strings,
                        entry.quoted,
                        self.non_ascii,
                    );
                    ctx.print(&key);
                }
                ctx.mark_end(entry.key_span);
                ctx.print(if entry.is_getter { "() { return " } else { ":" });
                self.visit_expression(&entry.value, ctx);
                if entry.is_getter {
                    ctx.print("; }");
                }
            }
            if let Some((_, after)) = &entry.comments {
                ctx.print(after);
            }
        }
        if incremented_indent {
            ctx.dec_indent();
            ctx.dec_indent();
        }
        ctx.print("}");
    }

    fn visit_template_literal(
        &self,
        expr: &super::ast::TemplateLiteralExpr<'_>,
        ctx: &mut EmitterContext,
    ) {
        ctx.print("`");
        for (i, element) in expr.elements.iter().enumerate() {
            // The braces belong to the elements, as they do in TypeScript's AST. ngtsc's
            // translator maps the first element together with the literal.
            let span = element.source_span.or(expr.source_span);
            let span = span.filter(|span| i > 0 || is_file_node(*span));
            ctx.mark_start(span);
            if i > 0 {
                ctx.print("}");
            }
            ctx.print(&template_part_text(&element.raw_text));
            // An expression without a part after it is left out, as by Angular: before 22.2.4 its
            // parser took a literal that does not end (`` `${a {b}` ``).
            let expression = expr.expressions.get(i).filter(|_| i + 1 < expr.elements.len());
            ctx.print(if expression.is_some() { "${" } else { "`" });
            ctx.mark_end(span);
            if let Some(expression) = expression {
                self.visit_expression(expression, ctx);
            }
        }
    }

    /// Visits `expr`, inside parentheses when `parenthesize` is set.
    fn visit_parenthesized_if(
        &self,
        parenthesize: bool,
        expr: &OutputExpression<'_>,
        ctx: &mut EmitterContext,
    ) {
        if parenthesize {
            ctx.print("(");
        }
        self.visit_expression(expr, ctx);
        if parenthesize {
            ctx.print(")");
        }
    }

    /// Visits the receiver of a property or keyed read, or the callee of a call.
    fn visit_receiver(&self, receiver: &OutputExpression<'_>, ctx: &mut EmitterContext) {
        self.visit_parenthesized_if(!is_left_hand_side(receiver), receiver, ctx);
    }

    /// Visits a call. The calls of a chain (`ɵɵviewQuery(a)(b)…` has one for each query of the
    /// class) are visited in a loop, so that a long chain needs no deep stack. As with
    /// [`Self::visit_expression_at`], each has a mark at its start and one at its end; those of the
    /// outermost one are the caller's.
    fn visit_call(&self, mut call: &super::ast::InvokeFunctionExpr<'_>, ctx: &mut EmitterContext) {
        let mut outer_calls = Vec::new();
        loop {
            // Emit /*@__PURE__*/ annotation if this is a pure call
            if call.pure {
                ctx.print(PURE_COMMENT);
            }
            let OutputExpression::InvokeFunction(callee) = &*call.fn_expr else { break };
            outer_calls.push(call);
            call = callee;
            if let Some(span) = call.source_span {
                ctx.mark(if call.pure { PURE_COMMENT.len() } else { 0 }, span.start);
            }
        }
        self.visit_receiver(&call.fn_expr, ctx);
        self.visit_call_arguments(call, ctx);
        while let Some(outer) = outer_calls.pop() {
            ctx.mark_end(call.source_span);
            call = outer;
            self.visit_call_arguments(call, ctx);
        }
    }

    fn visit_call_arguments(
        &self,
        call: &super::ast::InvokeFunctionExpr<'_>,
        ctx: &mut EmitterContext,
    ) {
        // Use optional chaining syntax if this is an optional call
        ctx.print(if call.optional { "?.(" } else { "(" });
        self.visit_all_expressions(&call.args, ctx, ",");
        ctx.print(")");
    }

    /// Visits the operand of a unary operator. Of the expressions that don't print their
    /// own parentheses, only an arrow function binds less tightly there (TypeScript's
    /// `parenthesizeOperandOfPrefixUnary`).
    fn visit_operand(&self, operand: &OutputExpression<'_>, ctx: &mut EmitterContext) {
        let parenthesize = matches!(operand, OutputExpression::ArrowFunction(_));
        self.visit_parenthesized_if(parenthesize, operand, ctx);
    }

    fn visit_tagged_template_literal(
        &self,
        expr: &super::ast::TaggedTemplateLiteralExpr<'_>,
        ctx: &mut EmitterContext,
    ) {
        // Emitted natively, as ngtsc does, so the tag receives the same strings array on
        // every call. An optional chain can't be a tag: `(a?.b)\`t\``, as Babel prints it.
        // Nor can a unary operator: `(a++)\`t\``, as TypeScript's printer re-inserts it.
        let parenthesize = is_optional_chain(&expr.tag) || !is_left_hand_side(&expr.tag);
        self.visit_parenthesized_if(parenthesize, &expr.tag, ctx);
        let first_element = expr.template.elements.first().and_then(|first| first.source_span);
        let span = match expr.template.source_span {
            Some(span) if is_file_node(span) => Some(span),
            span => first_element.or(span),
        };
        ctx.mark_start(span);
        self.visit_template_literal(&expr.template, ctx);
        ctx.mark_end(span);
    }

    fn visit_localized_string(
        &self,
        expr: &super::ast::LocalizedStringExpr<'_>,
        ctx: &mut EmitterContext,
    ) {
        // Emitted natively, as Angular's `AbstractEmitterVisitor.visitLocalizedString` and
        // ngtsc (for ES2015+ targets) do: $localize `raw0${expr0}raw1...`. Only the raw
        // strings are printed; the engine derives the cooked strings from them.
        ctx.print("$localize ");
        let part_span =
            |i: usize| expr.message_part_spans.get(i).copied().flatten().or(expr.source_span);
        // ngtsc's translator maps the first part together with the literal.
        ctx.mark_start(part_span(0));
        ctx.print("`");
        for (i, raw) in expr.raw_message_parts.iter().enumerate() {
            let span = part_span(i).filter(|_| i > 0);
            ctx.mark_start(span);
            if i > 0 {
                ctx.print("}");
            }
            ctx.print(&template_raw_text(raw));
            let is_last = i + 1 == expr.raw_message_parts.len();
            ctx.print(if is_last { "`" } else { "${" });
            ctx.mark_end(span);
            if !is_last && let Some(expression) = expr.expressions.get(i) {
                let placeholder = expr.placeholder_spans.get(i).copied().flatten();
                self.visit_expression_or_at(expression, placeholder.or(expr.source_span), ctx);
            }
        }
        ctx.mark_end(part_span(0));
    }

    fn visit_params(&self, params: &[FnParam<'_>], ctx: &mut EmitterContext) {
        let mut incremented_indent = false;
        for (i, param) in params.iter().enumerate() {
            if i > 0 {
                if ctx.line_length() > LINE_LENGTH_LIMIT {
                    ctx.println(",");
                    if !incremented_indent {
                        ctx.inc_indent();
                        ctx.inc_indent();
                        incremented_indent = true;
                    }
                } else {
                    ctx.print(",");
                }
            }
            ctx.print(&param.name);
        }
        if incremented_indent {
            ctx.dec_indent();
            ctx.dec_indent();
        }
    }

    fn visit_all_expressions(
        &self,
        expressions: &[OutputExpression<'_>],
        ctx: &mut EmitterContext,
        separator: &str,
    ) {
        self.visit_all_expressions_at(expressions, None, ctx, separator);
    }

    /// Visits expressions that come from `span` if there is one, wherever they say they do.
    fn visit_all_expressions_at(
        &self,
        expressions: &[OutputExpression<'_>],
        span: Option<Span>,
        ctx: &mut EmitterContext,
        separator: &str,
    ) {
        let mut incremented_indent = false;
        for (i, expr) in expressions.iter().enumerate() {
            if i > 0 {
                if ctx.line_length() > LINE_LENGTH_LIMIT {
                    ctx.println(separator);
                    if !incremented_indent {
                        // Continuation lines are marked with double indent
                        ctx.inc_indent();
                        ctx.inc_indent();
                        incremented_indent = true;
                    }
                } else {
                    ctx.print(separator);
                }
            }
            self.visit_expression_or_at(expr, span, ctx);
        }
        if incremented_indent {
            ctx.dec_indent();
            ctx.dec_indent();
        }
    }

    // ========================================================================
    // Parentheses Helpers
    // ========================================================================

    /// Check if the LHS of a binary operator needs extra parentheses.
    ///
    /// Required when:
    /// - `??` operator with logical AND/OR or conditional on the left
    /// - `&&`/`||` operator with `??` on the left
    /// - an arrow function on the left
    fn needs_extra_parens_for_lhs(&self, op: BinaryOperator, lhs: &OutputExpression<'_>) -> bool {
        if matches!(lhs, OutputExpression::ArrowFunction(_)) {
            return true;
        }
        match op {
            BinaryOperator::NullishCoalesce => {
                // (a && b) ?? c, (a || b) ?? c, (a ? b : c) ?? d
                matches!(lhs, OutputExpression::Conditional(_)) || is_logical_and_or(lhs)
            }
            BinaryOperator::And | BinaryOperator::Or => {
                // (a ?? b) && c, (a ?? b) || c
                is_nullish_coalesce(lhs)
            }
            _ => false,
        }
    }

    /// Check if the RHS of a binary operator needs extra parentheses.
    ///
    /// Required when:
    /// - `??` operator with logical AND/OR or conditional on the right
    /// - an arrow function on the right of an operator other than an assignment
    fn needs_extra_parens_for_rhs(&self, op: BinaryOperator, rhs: &OutputExpression<'_>) -> bool {
        if matches!(rhs, OutputExpression::ArrowFunction(_)) {
            return !op.is_assignment();
        }
        match op {
            BinaryOperator::NullishCoalesce => {
                // a ?? (b && c), a ?? (b || c), a ?? (b ? c : d)
                matches!(rhs, OutputExpression::Conditional(_)) || is_logical_and_or(rhs)
            }
            _ => false,
        }
    }
}

impl Default for JsEmitter {
    fn default() -> Self {
        Self::new()
    }
}

// ============================================================================
// Helper Functions
// ============================================================================

/// Where the words and the punctuation characters of `text` start.
fn word_starts(text: &str) -> impl Iterator<Item = usize> {
    let mut in_word = false;
    text.char_indices().filter_map(move |(start, c)| {
        let was_in_word = in_word;
        in_word = c.is_alphanumeric() || matches!(c, '_' | '$');
        (!c.is_whitespace() && !(in_word && was_in_word)).then_some(start)
    })
}

/// The span to map `expr` to. For a node from the template, that is what ngtsc's translator gives
/// a source map range (`setSourceMapRange` in its `translator.ts`). A node from the class's file
/// is a TypeScript node there, and TypeScript's emitter maps every one of those.
fn mapped_span(expr: &OutputExpression<'_>) -> Option<Span> {
    let span = match expr {
        OutputExpression::Literal(e) => return e.source_span,
        OutputExpression::LiteralMap(e) => return e.source_span,
        OutputExpression::RegularExpressionLiteral(e) => return e.source_span,
        OutputExpression::TemplateLiteral(e) => return e.source_span,
        OutputExpression::TaggedTemplateLiteral(e) => return e.source_span,
        OutputExpression::ReadVar(e) => return e.source_span,
        OutputExpression::InvokeFunction(e) => return e.source_span,
        OutputExpression::LocalizedString(e) => return e.source_span,
        OutputExpression::SpreadElement(e) => return e.source_span,
        OutputExpression::LiteralArray(e) => e.source_span,
        OutputExpression::ReadProp(e) => e.source_span,
        OutputExpression::ReadKey(e) => e.source_span,
        OutputExpression::BinaryOperator(e) => e.source_span,
        OutputExpression::UnaryOperator(e) => e.source_span,
        OutputExpression::Conditional(e) => e.source_span,
        OutputExpression::Not(e) => e.source_span,
        OutputExpression::Typeof(e) => e.source_span,
        OutputExpression::Void(e) => e.source_span,
        OutputExpression::Parenthesized(e) => e.source_span,
        OutputExpression::Comma(e) => e.source_span,
        OutputExpression::Function(e) => e.source_span,
        OutputExpression::ArrowFunction(e) => e.source_span,
        OutputExpression::Instantiate(e) => e.source_span,
        OutputExpression::DynamicImport(e) => e.source_span,
        OutputExpression::External(e) => e.source_span,
        OutputExpression::WrappedNode(e) => e.source_span,
        OutputExpression::WrappedIrNode(e) => e.source_span,
        OutputExpression::RawSource(e) => e.source_span,
    };
    span.filter(|span| is_file_node(*span))
}

/// Convert a binary operator to its JavaScript string representation.
/// Whether the emitted text of `expr` begins with `{` — the JavaScript
/// block-statement hazard that requires parentheses. Walks the leftmost
/// token through member access, calls and tagged templates
/// (`({a: 1}).a`, `({a: 1})()`, `({a: 1})`t``). `Parenthesized` is never
/// "leading `{`": it prints its own parens whenever its inner expression
/// would need them.
///
/// Expressions that self-parenthesize (`BinaryOperator`, `Conditional`,
/// `Comma`) or print an operator/keyword first (`new `, `!`, `typeof`,
/// `void`, unary `+`/`-`) return `false` — their first token isn't `{`.
fn emits_leading_brace(expr: &OutputExpression<'_>) -> bool {
    match leftmost_expression(expr) {
        OutputExpression::LiteralMap(_) => true,
        OutputExpression::RawSource(raw) => raw.source.starts_with('{'),
        _ => false,
    }
}

/// The expression that prints the first token of `expr`.
fn leftmost_expression<'e, 'a>(mut expr: &'e OutputExpression<'a>) -> &'e OutputExpression<'a> {
    loop {
        expr = match expr {
            OutputExpression::ReadProp(e) => &e.receiver,
            OutputExpression::ReadKey(e) => &e.receiver,
            OutputExpression::InvokeFunction(e) => &e.fn_expr,
            OutputExpression::TaggedTemplateLiteral(e) => &e.tag,
            _ => return expr,
        };
    }
}

/// Whether `expr` can be a receiver, a callee or a template tag without parentheses.
/// Ported from TypeScript's `parenthesizeLeftSideOfAccess`, which `ts.factory` applies
/// there. A binary operator, a ternary and a comma print their own parentheses.
///
/// A `RawSource` is user code ngtsc emits verbatim (WrappedNodeExpr), so
/// `() => {...}` becomes `(() => {...})()` while `makeIt` and `function () {...}`
/// stay bare.
fn is_left_hand_side(expr: &OutputExpression<'_>) -> bool {
    match expr {
        OutputExpression::ArrowFunction(_)
        | OutputExpression::Not(_)
        | OutputExpression::Typeof(_)
        | OutputExpression::Void(_) => false,
        OutputExpression::UnaryOperator(u) => u.parens,
        // ngtsc writes a negative number as a unary minus.
        OutputExpression::Literal(e) => !matches!(e.value, LiteralValue::Number(n) if n < 0.0),
        OutputExpression::RawSource(raw) => is_left_hand_side_source(&raw.source),
        _ => true,
    }
}

/// Whether `expr` prints as an integer without a dot or an exponent, whose next `.`
/// would be read as part of the number. Mirrors the TypeScript printer's
/// `mayNeedDotDotForPropertyAccess`.
fn is_integer_literal_text(expr: &OutputExpression<'_>) -> bool {
    matches!(expr, OutputExpression::Literal(e)
        if matches!(e.value, LiteralValue::Number(n)
            if format_number_like_js(n).bytes().all(|b| b.is_ascii_digit())))
}

/// Whether raw JavaScript source parses as a left-hand-side expression, one
/// that can be called without parentheses. Ported from TypeScript's
/// `parenthesizeLeftSideOfAccess` (via `isLeftHandSideExpression`), which
/// `ts.factory.createCallExpression` applies to the callee when ngtsc
/// translates `meta.useFactory.callFn([])` over a WrappedNodeExpr. A `new`
/// without an argument list is not one: `new X()` would call the class.
/// Source that does not parse is treated as needing parentheses, which is
/// always valid.
pub(crate) fn is_left_hand_side_source(source: &str) -> bool {
    use oxc_ast::ast::Expression;
    use oxc_span::GetSpan;

    // A name or a dotted path needs no parse.
    if source.bytes().all(|b| b.is_ascii_alphanumeric() || matches!(b, b'_' | b'$' | b'.')) {
        return true;
    }
    let allocator = oxc_allocator::Allocator::default();
    let Ok(expr) =
        oxc_parser::Parser::new(&allocator, source, oxc_span::SourceType::mjs()).parse_expression()
    else {
        return false;
    };
    match &expr {
        // `new X(a)` has an argument list after its callee; `new X` does not.
        Expression::NewExpression(new_expr) => {
            source[new_expr.callee.span().end as usize..].contains('(')
        }
        Expression::Identifier(_)
        | Expression::BooleanLiteral(_)
        | Expression::NullLiteral(_)
        | Expression::NumericLiteral(_)
        | Expression::BigIntLiteral(_)
        | Expression::RegExpLiteral(_)
        | Expression::StringLiteral(_)
        | Expression::TemplateLiteral(_)
        | Expression::ArrayExpression(_)
        | Expression::ObjectExpression(_)
        | Expression::FunctionExpression(_)
        | Expression::ClassExpression(_)
        | Expression::ThisExpression(_)
        | Expression::Super(_)
        | Expression::ParenthesizedExpression(_)
        | Expression::CallExpression(_)
        | Expression::ChainExpression(_)
        | Expression::TaggedTemplateExpression(_)
        | Expression::ImportMeta(_)
        | Expression::NewTarget(_)
        | Expression::ImportExpression(_)
        | Expression::ComputedMemberExpression(_)
        | Expression::StaticMemberExpression(_)
        | Expression::PrivateFieldExpression(_) => true,
        _ => false,
    }
}

/// Whether the callee of a `new` needs parentheses. Ported from TypeScript's
/// `parenthesizeExpressionOfNew`, which `ts.factory.createNewExpression`
/// applies when ngtsc translates `new useClass(...deps)`: a call on the
/// callee's left spine would take the arguments (`new f()(a)` constructs
/// `f`), and an optional chain is not allowed there (`new a?.b()` is a
/// SyntaxError).
fn new_callee_needs_parens(expr: &OutputExpression<'_>) -> bool {
    match expr {
        OutputExpression::InvokeFunction(_) | OutputExpression::ArrowFunction(_) => true,
        OutputExpression::ReadProp(e) => e.optional || new_callee_needs_parens(&e.receiver),
        OutputExpression::ReadKey(e) => e.optional || new_callee_needs_parens(&e.receiver),
        OutputExpression::RawSource(raw) => !is_left_hand_side_source(&raw.source),
        _ => false,
    }
}

fn binary_operator_to_str(op: BinaryOperator) -> &'static str {
    match op {
        BinaryOperator::Equals => "==",
        BinaryOperator::NotEquals => "!=",
        BinaryOperator::Assign => "=",
        BinaryOperator::Identical => "===",
        BinaryOperator::NotIdentical => "!==",
        BinaryOperator::Minus => "-",
        BinaryOperator::Plus => "+",
        BinaryOperator::Divide => "/",
        BinaryOperator::Multiply => "*",
        BinaryOperator::Modulo => "%",
        BinaryOperator::And => "&&",
        BinaryOperator::Or => "||",
        BinaryOperator::BitwiseOr => "|",
        BinaryOperator::BitwiseAnd => "&",
        BinaryOperator::BitwiseXor => "^",
        BinaryOperator::LeftShift => "<<",
        BinaryOperator::RightShift => ">>",
        BinaryOperator::UnsignedRightShift => ">>>",
        BinaryOperator::Lower => "<",
        BinaryOperator::LowerEquals => "<=",
        BinaryOperator::Bigger => ">",
        BinaryOperator::BiggerEquals => ">=",
        BinaryOperator::NullishCoalesce => "??",
        BinaryOperator::Exponentiation => "**",
        BinaryOperator::In => "in",
        BinaryOperator::Instanceof => "instanceof",
        BinaryOperator::AdditionAssignment => "+=",
        BinaryOperator::SubtractionAssignment => "-=",
        BinaryOperator::MultiplicationAssignment => "*=",
        BinaryOperator::DivisionAssignment => "/=",
        BinaryOperator::RemainderAssignment => "%=",
        BinaryOperator::ExponentiationAssignment => "**=",
        BinaryOperator::AndAssignment => "&&=",
        BinaryOperator::OrAssignment => "||=",
        BinaryOperator::NullishCoalesceAssignment => "??=",
    }
}

/// Convert a unary operator to its JavaScript string representation.
fn unary_operator_to_str(op: UnaryOperator) -> &'static str {
    match op {
        UnaryOperator::Minus => "-",
        UnaryOperator::Plus => "+",
        UnaryOperator::Increment => "++",
        UnaryOperator::Decrement => "--",
    }
}

/// Whether `expr` is emitted starting with the `+`/`-` character `ch`, so a
/// prefix operator printed right before it would merge into another token.
fn starts_with_operator_char(expr: &OutputExpression<'_>, ch: u8) -> bool {
    match expr {
        OutputExpression::UnaryOperator(u) if !u.parens => {
            if u.is_prefix {
                unary_operator_to_str(u.operator).as_bytes()[0] == ch
            } else {
                starts_with_operator_char(&u.expr, ch)
            }
        }
        OutputExpression::Literal(lit) => {
            ch == b'-' && matches!(lit.value, LiteralValue::Number(n) if n.is_sign_negative())
        }
        _ => false,
    }
}

/// Check if an expression is a logical AND or OR binary operation.
///
/// Used to detect cases where parentheses are required when mixing with `??`.
fn is_logical_and_or(expr: &OutputExpression<'_>) -> bool {
    if let OutputExpression::BinaryOperator(bin) = expr {
        matches!(bin.operator, BinaryOperator::And | BinaryOperator::Or)
    } else {
        false
    }
}

/// Check if an expression is a nullish coalescing binary operation.
///
/// Used to detect cases where parentheses are required when mixing with `&&`/`||`.
fn is_nullish_coalesce(expr: &OutputExpression<'_>) -> bool {
    if let OutputExpression::BinaryOperator(bin) = expr {
        matches!(bin.operator, BinaryOperator::NullishCoalesce)
    } else {
        false
    }
}

/// How a string literal prints text outside ASCII.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum NonAscii {
    /// As `\uXXXX` escapes, one per UTF-16 code unit, like the TypeScript printer
    /// that writes ngtsc's output (`escapeNonAsciiString`).
    Escape,
    /// As raw UTF-8, except the Unicode spaces that the Angular linker's Babel 8
    /// generator escapes (jsesc with `minimal: true`).
    Linker,
}

/// Escape a string for JavaScript output, the way ngtsc prints a string literal
/// it creates.
///
/// Uses double quotes to match Angular's output style.
/// Escapes `"`, `\`, `\n`, `\r`, `$` (when requested), and ASCII control characters
/// as `\uNNNN` sequences. Text outside ASCII is escaped as `\uXXXX`, one escape per
/// UTF-16 code unit in upper-case hex (`é` is `é`, `😀` is `😀`),
/// like the TypeScript printer (`escapeNonAsciiString`) that writes ngtsc's output.
/// A literal that ngtsc copies from the source keeps the source text instead
/// (a `RawSource` expression).
pub(crate) fn escape_string(input: &str, escape_dollar: bool) -> String {
    escape_string_with(input, escape_dollar, NonAscii::Escape)
}

/// Escape a string for linker output, the way the Angular linker prints a string
/// literal it creates: its Babel 8 generator (jsesc with `minimal: true`) keeps text
/// outside ASCII as raw UTF-8, but escapes the Unicode spaces (`\xA0`, `\u2028`, ...).
pub(crate) fn escape_string_for_linker(input: &str) -> String {
    escape_string_with(input, false, NonAscii::Linker)
}

fn escape_string_with(input: &str, escape_dollar: bool, non_ascii: NonAscii) -> String {
    let mut result = String::with_capacity(input.len() + 2);
    result.push('"');
    let mut rest = input;
    loop {
        // Most characters are printed as they are.
        let plain = rest
            .bytes()
            .take_while(|byte| {
                matches!(byte, b' '..=b'~')
                    && !matches!(byte, b'"' | b'\\')
                    && !(escape_dollar && *byte == b'$')
            })
            .count();
        result.push_str(&rest[..plain]);
        let Some((piece, after)) = split_first_piece(&rest[plain..]) else { break };
        rest = after;
        let c = match piece {
            // A stored lone surrogate is printed as its `\uXXXX` escape.
            Piece::Lone(unit) => {
                push_unicode_escape(&mut result, u32::from(unit));
                continue;
            }
            Piece::Char(c) => c,
        };
        match c {
            '"' => result.push_str("\\\""),
            '\\' => result.push_str("\\\\"),
            '\n' => result.push_str("\\n"),
            '\r' => result.push_str("\\r"),
            '$' if escape_dollar => result.push_str("\\$"),
            // DEL (0x7F) is an ASCII control character and must be escaped
            '\x7F' => push_unicode_escape(&mut result, 0x7F),
            c if (c as u32) > 0x7F => match non_ascii {
                NonAscii::Escape => {
                    for unit in c.encode_utf16(&mut [0u16; 2]) {
                        push_unicode_escape(&mut result, u32::from(*unit));
                    }
                }
                // jsesc's `regexWhitespace`; `\xA0` gets the short form.
                NonAscii::Linker => match c {
                    '\u{A0}' => result.push_str("\\xA0"),
                    '\u{1680}'
                    | '\u{2000}'..='\u{200A}'
                    | '\u{2028}'
                    | '\u{2029}'
                    | '\u{202F}'
                    | '\u{205F}'
                    | '\u{3000}' => push_unicode_escape(&mut result, c as u32),
                    c => result.push(c),
                },
            },
            // ASCII control characters (0x00-0x1F) are escaped as \uNNNN.
            c => {
                push_unicode_escape(&mut result, c as u32);
            }
        }
    }
    result.push('"');
    result
}

/// `s` with each character outside ASCII written as `\uXXXX` escapes, one per
/// UTF-16 code unit, as the TypeScript printer writes a string ngtsc creates
/// (for a module specifier in an import line the compiler adds).
pub(crate) fn escape_non_ascii(s: &str) -> Cow<'_, str> {
    if s.is_ascii() {
        return Cow::Borrowed(s);
    }
    let mut result = String::with_capacity(s.len() + 8);
    for c in s.chars() {
        if c.is_ascii() {
            result.push(c);
        } else {
            for unit in c.encode_utf16(&mut [0u16; 2]) {
                push_unicode_escape(&mut result, u32::from(*unit));
            }
        }
    }
    Cow::Owned(result)
}

/// The raw text of a template literal part, printed verbatim like the TypeScript printer
/// prints a template's `rawText`. The raw text is already escaped for a template literal
/// (backslashes, backticks and `${`); a stored lone surrogate, which UTF-8 output can't hold,
/// is printed as its `\uXXXX` escape so the cooked string still holds that code unit.
fn template_raw_text(raw: &str) -> Cow<'_, str> {
    if !has_lone_surrogate(raw) {
        return Cow::Borrowed(raw);
    }
    let mut result = String::with_capacity(raw.len() + 4);
    for piece in pieces(raw) {
        match piece {
            Piece::Lone(unit) => push_unicode_escape(&mut result, u32::from(unit)),
            Piece::Char(c) => result.push(c),
        }
    }
    Cow::Owned(result)
}

/// The raw text of a template literal part as ngtsc prints it. The TypeScript printer
/// writes the raw text verbatim, and a lone surrogate there (`\`\uD83D\`` in a template
/// expression, which Angular cooks to the code unit) comes out of its UTF-8 output as
/// U+FFFD, so the runtime string holds U+FFFD too.
fn template_part_text(raw: &str) -> Cow<'_, str> {
    if !has_lone_surrogate(raw) {
        return Cow::Borrowed(raw);
    }
    Cow::Owned(
        pieces(raw)
            .map(|piece| match piece {
                Piece::Lone(_) => char::REPLACEMENT_CHARACTER,
                Piece::Char(c) => c,
            })
            .collect(),
    )
}

/// Push a `\uXXXX` escape sequence for a 16-bit code unit.
fn push_unicode_escape(buf: &mut String, code: u32) {
    const HEX: &[u8; 16] = b"0123456789ABCDEF";
    buf.push_str("\\u");
    buf.push(HEX[((code >> 12) & 0xF) as usize] as char);
    buf.push(HEX[((code >> 8) & 0xF) as usize] as char);
    buf.push(HEX[((code >> 4) & 0xF) as usize] as char);
    buf.push(HEX[(code & 0xF) as usize] as char);
}

/// Escape an identifier for use as a property key.
fn escape_identifier(
    input: &Ident<'_>,
    escape_dollar: bool,
    always_quote: bool,
    non_ascii: NonAscii,
) -> String {
    // Check if the identifier is a valid JavaScript identifier
    fn is_legal_identifier(s: &str) -> bool {
        let mut chars = s.chars();
        // Use if-let pattern to avoid unwrap - first char must exist and be valid
        let Some(first) = chars.next() else {
            return false;
        };
        if !first.is_alphabetic() && first != '_' && first != '$' {
            return false;
        }
        chars.all(|c| c.is_alphanumeric() || c == '_' || c == '$')
    }

    if always_quote || !is_legal_identifier(input) {
        escape_string_with(input, escape_dollar, non_ascii)
    } else {
        input.to_string()
    }
}

/// Format a number exactly like JavaScript's `Number.prototype.toString()`.
///
/// JavaScript and Rust differ in their formatting of `f64` values:
/// - JS uses scientific notation for exponents >= 21 (e.g., `1e+21`), Rust uses decimal
/// - JS uses scientific notation for very small numbers (e.g., `1e-7`), Rust uses decimal
/// - JS outputs `Infinity`/`-Infinity`, Rust outputs `inf`/`-inf`
/// - JS outputs `0` for negative zero, Rust outputs `-0`
///
/// This function matches the ECMAScript specification for `Number::toString()`
/// (ECMA-262, 7.1.12.1) to ensure the emitted code matches Angular's TypeScript compiler
/// which uses JavaScript's template literal coercion (`${value}`).
pub fn format_number_like_js(value: f64) -> String {
    // 1. NaN
    if value.is_nan() {
        return "NaN".to_string();
    }
    // 2. +0 or -0 => "0"
    if value == 0.0 {
        return "0".to_string();
    }
    // 3. Negative: prepend "-" and format the absolute value
    if value < 0.0 {
        return format!("-{}", format_number_like_js(-value));
    }
    // 4. Infinity
    if value.is_infinite() {
        return "Infinity".to_string();
    }

    // An integer that `f64` holds exactly, with its neighbors, prints all its digits.
    if value < 9_007_199_254_740_992.0 && value.fract() == 0.0 {
        #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        return (value as u64).to_string();
    }

    // 5. For finite positive numbers, extract the significant digits and exponent.
    //
    // We use Rust's {:e} (scientific notation) formatting to get the shortest
    // representation in a form we can parse: "d.dddde±N" or "deN".
    let sci = format!("{value:e}");

    // Parse the scientific notation string to extract digits and exponent.
    // Format is like "3.14159265358979e0" or "1e-7" or "1.5e21"
    let (mantissa_str, exp_str) = sci.split_once('e').unwrap_or((&sci, "0"));
    let exp: i32 = exp_str.parse().unwrap_or(0);

    // Extract all significant digits (removing the decimal point)
    let digits: String = mantissa_str.chars().filter(|c| *c != '.').collect();
    let k = digits.len() as i32; // number of significant digits

    // n is the position of the decimal point relative to the first digit.
    // In scientific notation a.bcd * 10^e, the integer is abcd (k=4 digits)
    // and value = abcd * 10^(e - k + 1), so n = e + 1 (where n means:
    // digits represent an integer s, and value = s * 10^(n-k))
    let n = exp + 1;

    // 6. Format according to ECMAScript spec rules:
    if k <= n && n <= 21 {
        // Case: k <= n <= 21
        // Example: 1e8 -> digits="1", k=1, n=9 -> "1" + "00000000" = "100000000"
        let mut result = digits;
        for _ in 0..(n - k) {
            result.push('0');
        }
        result
    } else if 0 < n && n <= 21 {
        // Case: 0 < n <= 21 (and n < k since we passed the first case)
        // Example: 42.5 -> digits="425", k=3, n=2 -> "42.5"
        let n = n as usize;
        format!("{}.{}", &digits[..n], &digits[n..])
    } else if -6 < n && n <= 0 {
        // Case: -6 < n <= 0
        // Example: 0.000001 (1e-6) -> digits="1", k=1, exp=-6, n=-5
        // Format: "0." + "0"*(-n) + digits
        let zeros = "0".repeat((-n) as usize);
        format!("0.{zeros}{digits}")
    } else if k == 1 {
        // Single digit with scientific notation
        // Example: 1e+21 -> digits="1", k=1, n=22
        let exp_val = n - 1;
        if exp_val > 0 { format!("{digits}e+{exp_val}") } else { format!("{digits}e{exp_val}") }
    } else {
        // Multiple digits with scientific notation
        // Example: 1.5e+21 -> digits="15", k=2, n=22
        let exp_val = n - 1;
        if exp_val > 0 {
            format!("{}e+{exp_val}", format!("{}.{}", &digits[..1], &digits[1..]))
        } else {
            format!("{}e{exp_val}", format!("{}.{}", &digits[..1], &digits[1..]))
        }
    }
}

// ============================================================================
// Tests
// ============================================================================

/// Whether `expr` is an optional chain, like `a?.b.c` or `a?.()`.
fn is_optional_chain(expr: &OutputExpression<'_>) -> bool {
    match expr {
        OutputExpression::ReadProp(read) => read.optional || is_optional_chain(&read.receiver),
        OutputExpression::ReadKey(read) => read.optional || is_optional_chain(&read.receiver),
        OutputExpression::InvokeFunction(call) => call.optional || is_optional_chain(&call.fn_expr),
        _ => false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::ast::{InvokeFunctionExpr, LiteralExpr, LiteralValue, ReadVarExpr};
    use oxc_allocator::{Allocator, Box};
    use oxc_str::Ident;

    #[test]
    fn test_emit_literal_null() {
        let emitter = JsEmitter::new();
        let alloc = Allocator::default();
        let expr = OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Null, source_span: None },
            &&alloc,
        ));
        assert_eq!(emitter.emit_expression(&expr), "null");
    }

    #[test]
    fn test_emit_literal_boolean() {
        let emitter = JsEmitter::new();
        let alloc = Allocator::default();
        let expr = OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Boolean(true), source_span: None },
            &&alloc,
        ));
        assert_eq!(emitter.emit_expression(&expr), "true");
    }

    #[test]
    fn test_emit_literal_number() {
        let emitter = JsEmitter::new();
        let alloc = Allocator::default();
        let expr = OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Number(42.5), source_span: None },
            &&alloc,
        ));
        assert_eq!(emitter.emit_expression(&expr), "42.5");
    }

    #[test]
    fn test_format_number_like_js() {
        // Leading zero for decimals: "0.3" not ".3"
        assert_eq!(format_number_like_js(0.3), "0.3");

        // Integer: no decimal point
        assert_eq!(format_number_like_js(42.0), "42");

        // Decimal
        assert_eq!(format_number_like_js(42.5), "42.5");

        // Negative integer
        assert_eq!(format_number_like_js(-1.0), "-1");

        // Zero (including negative zero)
        assert_eq!(format_number_like_js(0.0), "0");
        assert_eq!(format_number_like_js(-0.0), "0");

        // Large integer: decimal notation, not scientific
        assert_eq!(format_number_like_js(1e8), "100000000");
        assert_eq!(format_number_like_js(1e20), "100000000000000000000");

        // Very large: scientific notation with e+
        assert_eq!(format_number_like_js(1e21), "1e+21");
        assert_eq!(format_number_like_js(1.5e21), "1.5e+21");

        // Small numbers: JS uses scientific notation for exponent < -6
        assert_eq!(format_number_like_js(1e-7), "1e-7");
        assert_eq!(format_number_like_js(5e-7), "5e-7");
        assert_eq!(format_number_like_js(1.5e-7), "1.5e-7");

        // Small numbers: decimal notation for exponent >= -6
        assert_eq!(format_number_like_js(1e-6), "0.000001");
        assert_eq!(format_number_like_js(0.1), "0.1");
        assert_eq!(format_number_like_js(0.01), "0.01");

        // Special values
        assert_eq!(format_number_like_js(f64::NAN), "NaN");
        assert_eq!(format_number_like_js(f64::INFINITY), "Infinity");
        assert_eq!(format_number_like_js(f64::NEG_INFINITY), "-Infinity");

        // Negative decimal
        assert_eq!(format_number_like_js(-0.3), "-0.3");
    }

    #[test]
    fn test_emit_literal_string() {
        let emitter = JsEmitter::new();
        let alloc = Allocator::default();
        let expr = OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::String(Ident::from("hello")), source_span: None },
            &&alloc,
        ));
        // Uses double quotes to match Angular's output style
        assert_eq!(emitter.emit_expression(&expr), "\"hello\"");
    }

    #[test]
    fn test_emit_variable() {
        let emitter = JsEmitter::new();
        let alloc = Allocator::default();
        let expr = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("myVar"), source_span: None },
            &&alloc,
        ));
        assert_eq!(emitter.emit_expression(&expr), "myVar");
    }

    #[test]
    fn test_emit_raw_source_callee_parens() {
        // A raw user expression called with no args, as in `useFactory`.
        // Arrows (and other non-left-hand-side expressions) need parens,
        // like ngtsc's TS printer adds; names, member access, function
        // expressions and already parenthesized source stay as written.
        let emitter = JsEmitter::new();
        let alloc = Allocator::default();
        let call = |source: &str| {
            let raw = OutputExpression::RawSource(Box::new_in(
                crate::output::ast::RawSourceExpr {
                    source: Ident::from(alloc.alloc_str(source)),
                    is_copy: false,
                    source_span: None,
                },
                &&alloc,
            ));
            let expr = OutputExpression::InvokeFunction(Box::new_in(
                crate::output::ast::InvokeFunctionExpr {
                    fn_expr: Box::new_in(raw, &&alloc),
                    args: oxc_allocator::Vec::new_in(&&alloc),
                    pure: false,
                    optional: false,
                    source_span: None,
                },
                &&alloc,
            ));
            emitter.emit_expression(&expr)
        };
        assert_eq!(
            call("() => { const q = 1; return q; }"),
            "(() => { const q = 1; return q; })()"
        );
        assert_eq!(call("() => ({ v: 2 })"), "(() => ({ v: 2 }))()");
        assert_eq!(call("async () => { return 4; }"), "(async () => { return 4; })()");
        assert_eq!(call("x => x"), "(x => x)()");
        assert_eq!(call("a ? b : c"), "(a ? b : c)()");
        assert_eq!(call("new Foo"), "(new Foo)()");
        assert_eq!(call("function () { return 3; }"), "function () { return 3; }()");
        assert_eq!(call("(() => 5)"), "(() => 5)()");
        assert_eq!(call("makeIt"), "makeIt()");
        assert_eq!(call("Factories.make"), "Factories.make()");
        assert_eq!(call("new Foo(1)"), "new Foo(1)()");
        assert_eq!(call("class { v = 1; }"), "class { v = 1; }()");
    }

    #[test]
    fn test_escape_string() {
        // Uses double quotes to match Angular's output style
        assert_eq!(escape_string("hello", false), "\"hello\"");
        assert_eq!(escape_string("it's", false), "\"it's\"");
        assert_eq!(escape_string("say \"hi\"", false), "\"say \\\"hi\\\"\"");
        assert_eq!(escape_string("line\nbreak", false), "\"line\\nbreak\"");
        assert_eq!(escape_string("$var", true), "\"\\$var\"");
        assert_eq!(escape_string("$var", false), "\"$var\"");
    }

    #[test]
    fn test_escape_string_non_ascii_like_typescript_printer() {
        // ngtsc's output goes through the TypeScript printer, which writes text
        // outside ASCII in a string literal it creates as `\uXXXX`, one escape per
        // UTF-16 code unit, upper-case hex (`escapeNonAsciiString`). Expected
        // strings are what `ts.factory.createStringLiteral(s)` prints.
        assert_eq!(escape_string("\u{00E9}", false), "\"\\u00E9\""); // é
        assert_eq!(escape_string("\u{00D7}", false), "\"\\u00D7\""); // &times;
        assert_eq!(escape_string("\u{00A0}", false), "\"\\u00A0\""); // &nbsp;
        assert_eq!(escape_string("\u{2013}", false), "\"\\u2013\""); // &ndash;
        assert_eq!(escape_string("a\u{00D7}b", false), "\"a\\u00D7b\"");
        // Outside the BMP: a surrogate pair.
        assert_eq!(escape_string("\u{1F600}", false), "\"\\uD83D\\uDE00\"");
        assert_eq!(escape_string("\u{10000}", false), "\"\\uD800\\uDC00\"");
        assert_eq!(escape_string("\u{00E9}\u{1F600}", false), "\"\\u00E9\\uD83D\\uDE00\"");
        assert_eq!(escape_string("\u{2028}\u{FEFF}", false), "\"\\u2028\\uFEFF\"");

        // ASCII printable chars (0x20-0x7E) should remain literal
        assert_eq!(escape_string(" ~", false), "\" ~\"");
        assert_eq!(escape_string("abc123!@#", false), "\"abc123!@#\"");
    }

    #[test]
    fn test_escape_string_for_linker_like_babel_generator() {
        // The Angular linker's Babel 8 generator (jsesc, `minimal: true`) keeps text
        // outside ASCII as raw UTF-8 and escapes only the Unicode spaces. Expected
        // strings are what `@babel/generator` 8.0.1 prints for `t.stringLiteral(s)`.
        assert_eq!(escape_string_for_linker("\u{00E9}\u{1F600}"), "\"\u{00E9}\u{1F600}\"");
        assert_eq!(
            escape_string_for_linker("\u{00D7}\u{FEFF}\u{0085}"),
            "\"\u{00D7}\u{FEFF}\u{0085}\""
        );
        assert_eq!(escape_string_for_linker("a\u{00A0}b"), "\"a\\xA0b\"");
        assert_eq!(escape_string_for_linker("a\u{2028}b\u{2029}c"), "\"a\\u2028b\\u2029c\"");
        assert_eq!(
            escape_string_for_linker("\u{1680}\u{2000}\u{200A}\u{202F}\u{205F}\u{3000}"),
            "\"\\u1680\\u2000\\u200A\\u202F\\u205F\\u3000\""
        );
    }

    #[test]
    fn test_emitter_string_style() {
        let alloc = Allocator::default();
        let value = OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::String("\u{00FC}".into()), source_span: None },
            &&alloc,
        ));
        assert_eq!(JsEmitter::new().emit_expression(&value), "\"\\u00FC\"");
        assert_eq!(JsEmitter::for_linker().emit_expression(&value), "\"\u{00FC}\"");
        assert_eq!(JsEmitter::with_core_namespace("ng").emit_expression(&value), "\"\u{00FC}\"");
    }

    #[test]
    fn test_escape_string_control_characters() {
        // ASCII control characters (other than \n and \r) should be escaped
        assert_eq!(escape_string("\u{0000}", false), "\"\\u0000\""); // NUL
        assert_eq!(escape_string("\u{0001}", false), "\"\\u0001\""); // SOH
        assert_eq!(escape_string("\u{0008}", false), "\"\\u0008\""); // BS
        assert_eq!(escape_string("\u{000B}", false), "\"\\u000B\""); // VT
        assert_eq!(escape_string("\u{001F}", false), "\"\\u001F\""); // US
        assert_eq!(escape_string("\u{007F}", false), "\"\\u007F\""); // DEL

        // \n and \r have their own named escapes
        assert_eq!(escape_string("\n", false), "\"\\n\"");
        assert_eq!(escape_string("\r", false), "\"\\r\"");
    }

    // ========================================================================
    // Source Map Tests
    // ========================================================================

    /// The tokens of the map of `ctx`'s code, whose spans are offsets in `source`:
    /// (generated line, generated column, source line, source column).
    fn map_tokens(ctx: EmitterContext, source: &str) -> Vec<(u32, u32, u32, u32)> {
        let (_, map) = ctx.into_code().into_code_and_map("test.ts", source, Some("test.js"));
        let map = map.expect("should generate source map");
        assert!(map.get_sources().any(|s| s == Some("test.ts")));
        map.get_tokens()
            .map(|t| (t.get_dst_line(), t.get_dst_col(), t.get_src_line(), t.get_src_col()))
            .collect()
    }

    fn print_with_span(ctx: &mut EmitterContext, text: &str, span: Span) {
        ctx.mark_start(Some(span));
        ctx.print(text);
        ctx.mark_end(Some(span));
    }

    #[test]
    fn test_source_map_not_requested_records_nothing() {
        let mut ctx = EmitterContext::new();
        print_with_span(&mut ctx, "let x = 1;", Span::new(0, 10));
        let code = ctx.into_code();
        assert!(code.marks.is_empty());
        assert!(code.into_code_and_map("test.ts", "let x = 1;", None).1.is_none());
    }

    #[test]
    fn test_source_map_with_source_but_no_mappings() {
        let mut ctx = EmitterContext::with_marks();
        ctx.print("let x = 1;");
        assert!(ctx.into_code().into_code_and_map("test.ts", "let x = 1;", None).1.is_none());
    }

    #[test]
    fn test_source_map_basic_mapping() {
        let mut ctx = EmitterContext::with_marks();
        print_with_span(&mut ctx, "let x = 1;", Span::new(0, 10));
        assert_eq!(map_tokens(ctx, "let x = 1;"), [(0, 0, 0, 0), (0, 10, 0, 10)]);
    }

    #[test]
    fn test_source_map_multiple_lines() {
        let mut ctx = EmitterContext::with_marks();
        print_with_span(&mut ctx, "let x = 1;", Span::new(0, 10));
        ctx.println("");
        print_with_span(&mut ctx, "let y = 2;", Span::new(11, 21));

        // The spans of the second line are offsets after its line break.
        assert_eq!(
            map_tokens(ctx, "let x = 1;\nlet y = 2;"),
            [(0, 0, 0, 0), (0, 10, 0, 10), (1, 0, 1, 0), (1, 10, 1, 10)]
        );
    }

    #[test]
    fn test_source_map_deduplicates_consecutive_same_spans() {
        let mut ctx = EmitterContext::with_marks();
        // Two nodes, one in the other, that start and end at the same places.
        let span = Span::new(0, 10);
        ctx.mark_start(Some(span));
        print_with_span(&mut ctx, "let x = 1;", span);
        ctx.mark_end(Some(span));
        assert_eq!(map_tokens(ctx, "let x = 1;"), [(0, 0, 0, 0), (0, 10, 0, 10)]);
    }

    #[test]
    fn test_source_map_different_spans_creates_multiple_tokens() {
        let mut ctx = EmitterContext::with_marks();
        ctx.print("let x = ");
        print_with_span(&mut ctx, "yy", Span::new(8, 9)); // 'y'
        ctx.print(" + ");
        print_with_span(&mut ctx, "zz", Span::new(12, 13)); // 'z'
        assert_eq!(
            map_tokens(ctx, "let x = y + z;"),
            [(0, 8, 0, 8), (0, 10, 0, 9), (0, 13, 0, 12), (0, 15, 0, 13)]
        );
    }

    /// A chain of calls is printed in a loop, with the mappings of calls printed in one another.
    #[test]
    fn test_source_map_of_chained_calls() {
        let alloc = Allocator::default();
        let variable = |name: &'static str| {
            let name = Ident::from(name);
            OutputExpression::ReadVar(Box::new_in(ReadVarExpr { name, source_span: None }, &&alloc))
        };
        let call = |fn_expr, arg, pure, source_span| {
            let mut args = oxc_allocator::Vec::new_in(&&alloc);
            args.push(variable(arg));
            let call = InvokeFunctionExpr {
                fn_expr: Box::new_in(fn_expr, &&alloc),
                args,
                pure,
                optional: false,
                source_span,
            };
            OutputExpression::InvokeFunction(Box::new_in(call, &&alloc))
        };
        let chain = call(variable("f"), "a", true, Some(Span::new(1, 2)));
        let chain = call(chain, "b", false, None);
        let chain = call(chain, "c", false, Some(Span::new(5, 6)));
        let code = JsEmitter::new().with_marks(true).emit_expression_code(&chain);
        assert_eq!(code.code, "/*@__PURE__*/ f(a)(b)(c)");
        let marks: Vec<_> = code.marks.iter().map(|mark| (mark.offset, mark.position)).collect();
        assert_eq!(marks, [(0, 5), (14, 1), (18, 2), (24, 6)]);
    }

    #[test]
    fn test_source_map_with_indentation() {
        let mut ctx = EmitterContext::with_marks();
        ctx.print("function foo() {");
        ctx.println("");
        ctx.inc_indent();
        print_with_span(&mut ctx, "return 1;", Span::new(19, 28)); // 'return 1;'
        ctx.println("");
        ctx.dec_indent();
        ctx.print("}");

        assert!(ctx.to_source().contains("  return 1;")); // indented with 2 spaces
        let tokens = map_tokens(ctx, "function foo() {\n  return 1;\n}");
        assert_eq!(tokens, [(1, 2, 1, 2), (1, 11, 1, 11)]);
    }

    #[test]
    fn test_emit_jsdoc_comment() {
        use super::super::ast::{DeclareVarStmt, JsDocComment, LeadingComment, StmtModifier};
        use oxc_str::Ident;

        let emitter = JsEmitter::new();

        // Create a statement with a JSDoc comment
        let stmt = DeclareVarStmt {
            name: Ident::from("MSG_HELLO"),
            value: None,
            modifiers: StmtModifier::FINAL,
            leading_comment: Some(LeadingComment::JSDoc(JsDocComment {
                description: Some(Ident::from("Hello world")),
                meaning: Some(Ident::from("greeting")),
            })),
            source_span: None,
        };

        let output = emitter.emit_statement(&crate::output::ast::OutputStatement::DeclareVar(
            oxc_allocator::Box::new_in(stmt, &&oxc_allocator::Allocator::default()),
        ));

        assert!(output.contains("/** @desc Hello world @meaning greeting */"));
        assert!(output.contains("const MSG_HELLO;"));
    }

    #[test]
    fn test_emit_jsdoc_with_suppress() {
        use super::super::ast::{DeclareVarStmt, JsDocComment, LeadingComment, StmtModifier};
        use oxc_str::Ident;

        let emitter = JsEmitter::new();

        // Create a statement with @suppress
        let stmt = DeclareVarStmt {
            name: Ident::from("MSG_HELLO"),
            value: None,
            modifiers: StmtModifier::FINAL,
            leading_comment: Some(LeadingComment::JSDoc(JsDocComment {
                description: None,
                meaning: None,
            })),
            source_span: None,
        };

        let output = emitter.emit_statement(&crate::output::ast::OutputStatement::DeclareVar(
            oxc_allocator::Box::new_in(stmt, &&oxc_allocator::Allocator::default()),
        ));

        assert!(output.contains("/** @suppress {msgDescriptions} */"));
        assert!(output.contains("const MSG_HELLO;"));
    }

    #[test]
    fn test_emit_single_line_comment() {
        use super::super::ast::{DeclareVarStmt, LeadingComment, StmtModifier};
        use oxc_str::Ident;

        let emitter = JsEmitter::new();

        let stmt = DeclareVarStmt {
            name: Ident::from("x"),
            value: None,
            modifiers: StmtModifier::NONE,
            leading_comment: Some(LeadingComment::SingleLine(Ident::from("test comment"))),
            source_span: None,
        };

        let output = emitter.emit_statement(&crate::output::ast::OutputStatement::DeclareVar(
            oxc_allocator::Box::new_in(stmt, &&oxc_allocator::Allocator::default()),
        ));

        assert!(output.contains("// test comment"));
        assert!(output.contains("let x;"));
    }

    #[test]
    fn test_emit_multi_line_comment() {
        use super::super::ast::{DeclareVarStmt, LeadingComment, StmtModifier};
        use oxc_str::Ident;

        let emitter = JsEmitter::new();

        let stmt = DeclareVarStmt {
            name: Ident::from("x"),
            value: None,
            modifiers: StmtModifier::NONE,
            leading_comment: Some(LeadingComment::MultiLine(Ident::from("multi\nline"))),
            source_span: None,
        };

        let output = emitter.emit_statement(&crate::output::ast::OutputStatement::DeclareVar(
            oxc_allocator::Box::new_in(stmt, &&oxc_allocator::Allocator::default()),
        ));

        // Multi-line comments get " * " prefix on continuation lines
        assert!(output.contains("/*multi\n * line */"));
        assert!(output.contains("let x;"));
    }

    #[test]
    fn test_emit_multi_line_comment_with_asterisk() {
        use super::super::ast::{DeclareVarStmt, LeadingComment, StmtModifier};
        use oxc_str::Ident;

        let emitter = JsEmitter::new();

        // Test license-style comment with asterisks
        let stmt = DeclareVarStmt {
            name: Ident::from("x"),
            value: None,
            modifiers: StmtModifier::NONE,
            leading_comment: Some(LeadingComment::MultiLine(Ident::from(
                "\n* @license\n* Copyright Google LLC\n",
            ))),
            source_span: None,
        };

        let output = emitter.emit_statement(&crate::output::ast::OutputStatement::DeclareVar(
            oxc_allocator::Box::new_in(stmt, &&oxc_allocator::Allocator::default()),
        ));

        // Should have space before * on each continuation line
        assert!(output.contains(" * @license"));
        assert!(output.contains(" * Copyright Google LLC"));
        assert!(output.contains("let x;"));
    }

    #[test]
    fn test_emit_conditional_expression() {
        use super::super::ast::{ConditionalExpr, LiteralExpr, LiteralValue, ReadVarExpr};
        use oxc_allocator::{Allocator, Box};
        use oxc_str::Ident;

        let emitter = JsEmitter::new();
        let alloc = Allocator::default();

        // Build: (condition? true: false)
        let condition = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("condition"), source_span: None },
            &&alloc,
        ));
        let true_case = OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Number(2.0), source_span: None },
            &&alloc,
        ));
        let false_case = OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Number(-1.0), source_span: None },
            &&alloc,
        ));

        let expr = OutputExpression::Conditional(Box::new_in(
            ConditionalExpr {
                condition: Box::new_in(condition, &&alloc),
                true_case: Box::new_in(true_case, &&alloc),
                false_case: Some(Box::new_in(false_case, &&alloc)),
                source_span: None,
            },
            &&alloc,
        ));

        let output = emitter.emit_expression(&expr);
        // Matches Angular compiler output format: no space before ?, space after ? and :
        assert_eq!(output, "(condition? 2: -1)");
    }

    #[test]
    fn test_emit_nested_conditional_expression() {
        use super::super::ast::{
            BinaryOperatorExpr, ConditionalExpr, LiteralExpr, LiteralValue, ReadVarExpr,
        };
        use oxc_allocator::{Allocator, Box};
        use oxc_str::Ident;

        let emitter = JsEmitter::new();
        let alloc = Allocator::default();

        // Build: ((tmp === "month")? 2: ((tmp === "year")? 3: -1))
        // Inner conditional: (tmp === "year")? 3: -1
        let inner_condition = OutputExpression::BinaryOperator(Box::new_in(
            BinaryOperatorExpr {
                operator: super::super::ast::BinaryOperator::Identical,
                lhs: Box::new_in(
                    OutputExpression::ReadVar(Box::new_in(
                        ReadVarExpr { name: Ident::from("tmp"), source_span: None },
                        &&alloc,
                    )),
                    &&alloc,
                ),
                rhs: Box::new_in(
                    OutputExpression::Literal(Box::new_in(
                        LiteralExpr {
                            value: LiteralValue::String(Ident::from("year")),
                            source_span: None,
                        },
                        &&alloc,
                    )),
                    &&alloc,
                ),
                source_span: None,
            },
            &&alloc,
        ));

        let inner_cond_expr = OutputExpression::Conditional(Box::new_in(
            ConditionalExpr {
                condition: Box::new_in(inner_condition, &&alloc),
                true_case: Box::new_in(
                    OutputExpression::Literal(Box::new_in(
                        LiteralExpr { value: LiteralValue::Number(3.0), source_span: None },
                        &&alloc,
                    )),
                    &&alloc,
                ),
                false_case: Some(Box::new_in(
                    OutputExpression::Literal(Box::new_in(
                        LiteralExpr { value: LiteralValue::Number(-1.0), source_span: None },
                        &&alloc,
                    )),
                    &&alloc,
                )),
                source_span: None,
            },
            &&alloc,
        ));

        // Outer conditional: (tmp === "month")? 2: inner
        let outer_condition = OutputExpression::BinaryOperator(Box::new_in(
            BinaryOperatorExpr {
                operator: super::super::ast::BinaryOperator::Identical,
                lhs: Box::new_in(
                    OutputExpression::ReadVar(Box::new_in(
                        ReadVarExpr { name: Ident::from("tmp"), source_span: None },
                        &&alloc,
                    )),
                    &&alloc,
                ),
                rhs: Box::new_in(
                    OutputExpression::Literal(Box::new_in(
                        LiteralExpr {
                            value: LiteralValue::String(Ident::from("month")),
                            source_span: None,
                        },
                        &&alloc,
                    )),
                    &&alloc,
                ),
                source_span: None,
            },
            &&alloc,
        ));

        let expr = OutputExpression::Conditional(Box::new_in(
            ConditionalExpr {
                condition: Box::new_in(outer_condition, &&alloc),
                true_case: Box::new_in(
                    OutputExpression::Literal(Box::new_in(
                        LiteralExpr { value: LiteralValue::Number(2.0), source_span: None },
                        &&alloc,
                    )),
                    &&alloc,
                ),
                false_case: Some(Box::new_in(inner_cond_expr, &&alloc)),
                source_span: None,
            },
            &&alloc,
        ));

        let output = emitter.emit_expression(&expr);
        // Matches Angular compiler output format for nested conditionals (uses double quotes)
        assert_eq!(output, "((tmp === \"month\")? 2: ((tmp === \"year\")? 3: -1))");
    }

    #[test]
    fn test_emit_spread_element_in_array() {
        use super::super::ast::{LiteralArrayExpr, SpreadElementExpr};

        let emitter = JsEmitter::new();
        let alloc = Allocator::default();

        // Build: [...arr, 1, 2]
        let arr_var = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("arr"), source_span: None },
            &&alloc,
        ));
        let spread_expr = OutputExpression::SpreadElement(Box::new_in(
            SpreadElementExpr { expr: Box::new_in(arr_var, &&alloc), source_span: None },
            &&alloc,
        ));
        let one = OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Number(1.0), source_span: None },
            &&alloc,
        ));
        let two = OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Number(2.0), source_span: None },
            &&alloc,
        ));

        let mut entries = oxc_allocator::Vec::new_in(&&alloc);
        entries.push(spread_expr);
        entries.push(one);
        entries.push(two);

        let array_expr = OutputExpression::LiteralArray(Box::new_in(
            LiteralArrayExpr { entries, source_span: None },
            &&alloc,
        ));

        let output = emitter.emit_expression(&array_expr);
        assert_eq!(output, "[...arr,1,2]");
    }

    #[test]
    fn test_emit_multiple_spread_elements() {
        use super::super::ast::{LiteralArrayExpr, SpreadElementExpr};

        let emitter = JsEmitter::new();
        let alloc = Allocator::default();

        // Build: [...a, ...b]
        let a_var = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("a"), source_span: None },
            &&alloc,
        ));
        let b_var = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("b"), source_span: None },
            &&alloc,
        ));
        let spread_a = OutputExpression::SpreadElement(Box::new_in(
            SpreadElementExpr { expr: Box::new_in(a_var, &&alloc), source_span: None },
            &&alloc,
        ));
        let spread_b = OutputExpression::SpreadElement(Box::new_in(
            SpreadElementExpr { expr: Box::new_in(b_var, &&alloc), source_span: None },
            &&alloc,
        ));

        let mut entries = oxc_allocator::Vec::new_in(&&alloc);
        entries.push(spread_a);
        entries.push(spread_b);

        let array_expr = OutputExpression::LiteralArray(Box::new_in(
            LiteralArrayExpr { entries, source_span: None },
            &&alloc,
        ));

        let output = emitter.emit_expression(&array_expr);
        assert_eq!(output, "[...a,...b]");
    }

    // ========================================================================
    // Nullish Coalescing / Logical Operator Mixing Tests
    // ========================================================================

    #[test]
    fn test_emit_nullish_coalescing_with_logical_and_on_left() {
        use super::super::ast::BinaryOperatorExpr;
        use oxc_allocator::{Allocator, Box};
        use oxc_str::Ident;

        let emitter = JsEmitter::new();
        let alloc = Allocator::default();

        // Build: (a && b) ?? c
        let a = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("a"), source_span: None },
            &&alloc,
        ));
        let b = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("b"), source_span: None },
            &&alloc,
        ));
        let c = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("c"), source_span: None },
            &&alloc,
        ));

        // a && b
        let and_expr = OutputExpression::BinaryOperator(Box::new_in(
            BinaryOperatorExpr {
                operator: super::super::ast::BinaryOperator::And,
                lhs: Box::new_in(a, &&alloc),
                rhs: Box::new_in(b, &&alloc),
                source_span: None,
            },
            &&alloc,
        ));

        // (a && b) ?? c
        let expr = OutputExpression::BinaryOperator(Box::new_in(
            BinaryOperatorExpr {
                operator: super::super::ast::BinaryOperator::NullishCoalesce,
                lhs: Box::new_in(and_expr, &&alloc),
                rhs: Box::new_in(c, &&alloc),
                source_span: None,
            },
            &&alloc,
        ));

        let output = emitter.emit_expression(&expr);
        // The logical && on left of ?? needs extra parentheses
        assert_eq!(output, "(((a && b)) ?? c)");
    }

    #[test]
    fn test_emit_nullish_coalescing_with_logical_or_on_right() {
        use super::super::ast::BinaryOperatorExpr;
        use oxc_allocator::{Allocator, Box};
        use oxc_str::Ident;

        let emitter = JsEmitter::new();
        let alloc = Allocator::default();

        // Build: a ?? (b || c)
        let a = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("a"), source_span: None },
            &&alloc,
        ));
        let b = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("b"), source_span: None },
            &&alloc,
        ));
        let c = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("c"), source_span: None },
            &&alloc,
        ));

        // b || c
        let or_expr = OutputExpression::BinaryOperator(Box::new_in(
            BinaryOperatorExpr {
                operator: super::super::ast::BinaryOperator::Or,
                lhs: Box::new_in(b, &&alloc),
                rhs: Box::new_in(c, &&alloc),
                source_span: None,
            },
            &&alloc,
        ));

        // a ?? (b || c)
        let expr = OutputExpression::BinaryOperator(Box::new_in(
            BinaryOperatorExpr {
                operator: super::super::ast::BinaryOperator::NullishCoalesce,
                lhs: Box::new_in(a, &&alloc),
                rhs: Box::new_in(or_expr, &&alloc),
                source_span: None,
            },
            &&alloc,
        ));

        let output = emitter.emit_expression(&expr);
        // The logical || on right of ?? needs extra parentheses
        assert_eq!(output, "(a ?? ((b || c)))");
    }

    #[test]
    fn test_emit_logical_and_with_nullish_coalescing_on_left() {
        use super::super::ast::BinaryOperatorExpr;
        use oxc_allocator::{Allocator, Box};
        use oxc_str::Ident;

        let emitter = JsEmitter::new();
        let alloc = Allocator::default();

        // Build: (a ?? b) && c
        let a = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("a"), source_span: None },
            &&alloc,
        ));
        let b = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("b"), source_span: None },
            &&alloc,
        ));
        let c = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("c"), source_span: None },
            &&alloc,
        ));

        // a ?? b
        let nullish_expr = OutputExpression::BinaryOperator(Box::new_in(
            BinaryOperatorExpr {
                operator: super::super::ast::BinaryOperator::NullishCoalesce,
                lhs: Box::new_in(a, &&alloc),
                rhs: Box::new_in(b, &&alloc),
                source_span: None,
            },
            &&alloc,
        ));

        // (a ?? b) && c
        let expr = OutputExpression::BinaryOperator(Box::new_in(
            BinaryOperatorExpr {
                operator: super::super::ast::BinaryOperator::And,
                lhs: Box::new_in(nullish_expr, &&alloc),
                rhs: Box::new_in(c, &&alloc),
                source_span: None,
            },
            &&alloc,
        ));

        let output = emitter.emit_expression(&expr);
        // The ?? on left of && needs extra parentheses
        assert_eq!(output, "(((a ?? b)) && c)");
    }

    #[test]
    fn test_emit_nullish_coalescing_with_conditional_on_left() {
        use super::super::ast::{BinaryOperatorExpr, ConditionalExpr};
        use oxc_allocator::{Allocator, Box};
        use oxc_str::Ident;

        let emitter = JsEmitter::new();
        let alloc = Allocator::default();

        // Build: (a ? b : c) ?? d
        let a = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("a"), source_span: None },
            &&alloc,
        ));
        let b = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("b"), source_span: None },
            &&alloc,
        ));
        let c = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("c"), source_span: None },
            &&alloc,
        ));
        let d = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("d"), source_span: None },
            &&alloc,
        ));

        // a ? b : c
        let cond_expr = OutputExpression::Conditional(Box::new_in(
            ConditionalExpr {
                condition: Box::new_in(a, &&alloc),
                true_case: Box::new_in(b, &&alloc),
                false_case: Some(Box::new_in(c, &&alloc)),
                source_span: None,
            },
            &&alloc,
        ));

        // (a ? b : c) ?? d
        let expr = OutputExpression::BinaryOperator(Box::new_in(
            BinaryOperatorExpr {
                operator: super::super::ast::BinaryOperator::NullishCoalesce,
                lhs: Box::new_in(cond_expr, &&alloc),
                rhs: Box::new_in(d, &&alloc),
                source_span: None,
            },
            &&alloc,
        ));

        let output = emitter.emit_expression(&expr);
        // The conditional on left of ?? needs extra parentheses
        assert_eq!(output, "(((a? b: c)) ?? d)");
    }

    // ========================================================================
    // Arrow Function Paren Tests
    // ========================================================================

    #[test]
    fn test_emit_arrow_function_single_param_with_parens() {
        use super::super::ast::{
            ArrowFunctionBody, ArrowFunctionExpr, BinaryOperatorExpr, FnParam,
        };

        let emitter = JsEmitter::new();
        let alloc = Allocator::default();

        // Build: (x) =>(x + 1)
        let x_var = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("x"), source_span: None },
            &&alloc,
        ));
        let one = OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Number(1.0), source_span: None },
            &&alloc,
        ));
        let body = OutputExpression::BinaryOperator(Box::new_in(
            BinaryOperatorExpr {
                operator: super::super::ast::BinaryOperator::Plus,
                lhs: Box::new_in(x_var, &&alloc),
                rhs: Box::new_in(one, &&alloc),
                source_span: None,
            },
            &&alloc,
        ));

        let mut params = oxc_allocator::Vec::new_in(&&alloc);
        params.push(FnParam { name: Ident::from("x") });

        let expr = OutputExpression::ArrowFunction(Box::new_in(
            ArrowFunctionExpr {
                params,
                body: ArrowFunctionBody::Expression(Box::new_in(body, &&alloc)),
                source_span: None,
            },
            &&alloc,
        ));

        let output = emitter.emit_expression(&expr);
        // Single param: always wrap in parens, matches Angular's abstract_js_emitter behavior
        assert_eq!(output, "(x) =>(x + 1)");
    }

    #[test]
    fn test_emit_arrow_function_multiple_params_with_parens() {
        use super::super::ast::{
            ArrowFunctionBody, ArrowFunctionExpr, BinaryOperatorExpr, FnParam,
        };

        let emitter = JsEmitter::new();
        let alloc = Allocator::default();

        // Build: (x, y) =>(x + y)
        let x_var = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("x"), source_span: None },
            &&alloc,
        ));
        let y_var = OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("y"), source_span: None },
            &&alloc,
        ));
        let body = OutputExpression::BinaryOperator(Box::new_in(
            BinaryOperatorExpr {
                operator: super::super::ast::BinaryOperator::Plus,
                lhs: Box::new_in(x_var, &&alloc),
                rhs: Box::new_in(y_var, &&alloc),
                source_span: None,
            },
            &&alloc,
        ));

        let mut params = oxc_allocator::Vec::new_in(&&alloc);
        params.push(FnParam { name: Ident::from("x") });
        params.push(FnParam { name: Ident::from("y") });

        let expr = OutputExpression::ArrowFunction(Box::new_in(
            ArrowFunctionExpr {
                params,
                body: ArrowFunctionBody::Expression(Box::new_in(body, &&alloc)),
                source_span: None,
            },
            &&alloc,
        ));

        let output = emitter.emit_expression(&expr);
        // Multiple params: with parens
        assert_eq!(output, "(x,y) =>(x + y)");
    }

    #[test]
    fn test_emit_arrow_function_zero_params_with_parens() {
        use super::super::ast::{ArrowFunctionBody, ArrowFunctionExpr};

        let emitter = JsEmitter::new();
        let alloc = Allocator::default();

        // Build: () =>42
        let body = OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Number(42.0), source_span: None },
            &&alloc,
        ));

        let params = oxc_allocator::Vec::new_in(&&alloc);

        let expr = OutputExpression::ArrowFunction(Box::new_in(
            ArrowFunctionExpr {
                params,
                body: ArrowFunctionBody::Expression(Box::new_in(body, &&alloc)),
                source_span: None,
            },
            &&alloc,
        ));

        let output = emitter.emit_expression(&expr);
        // Zero params: with parens
        assert_eq!(output, "() =>42");
    }

    #[test]
    fn test_emit_localized_string_as_tagged_template() {
        use crate::output::ast::LocalizedStringExpr;

        let emitter = JsEmitter::new();
        let alloc = Allocator::default();

        // Simple $localize with a single message part and no expressions
        let mut message_parts = oxc_allocator::Vec::new_in(&&alloc);
        message_parts.push(Ident::from("Hello"));

        let placeholder_names = oxc_allocator::Vec::new_in(&&alloc);
        let expressions = oxc_allocator::Vec::new_in(&&alloc);

        let expr = OutputExpression::LocalizedString(Box::new_in(
            LocalizedStringExpr {
                description: None,
                meaning: None,
                custom_id: None,
                raw_message_parts: {
                    let mut raw = oxc_allocator::Vec::new_in(&&alloc);
                    raw.extend(message_parts.iter().copied());
                    raw
                },
                message_parts,
                message_part_spans: oxc_allocator::Vec::new_in(&&alloc),
                placeholder_names,
                placeholder_spans: oxc_allocator::Vec::new_in(&&alloc),
                expressions,
                source_span: None,
            },
            &&alloc,
        ));

        let output = emitter.emit_expression(&expr);
        // A native tagged template, as ngtsc emits for ES2015+ targets
        assert_eq!(output, "$localize `Hello`");
    }

    #[test]
    fn test_emit_localized_string_with_expressions() {
        use crate::output::ast::LocalizedStringExpr;

        let emitter = JsEmitter::new();
        let alloc = Allocator::default();

        // $localize with interpolation: "Hello {$name}!"
        let mut message_parts = oxc_allocator::Vec::new_in(&&alloc);
        message_parts.push(Ident::from("Hello "));
        message_parts.push(Ident::from("!"));

        let mut placeholder_names = oxc_allocator::Vec::new_in(&&alloc);
        placeholder_names.push(Ident::from("name"));

        let mut expressions = oxc_allocator::Vec::new_in(&&alloc);
        expressions.push(OutputExpression::ReadVar(Box::new_in(
            ReadVarExpr { name: Ident::from("name"), source_span: None },
            &&alloc,
        )));

        let expr = OutputExpression::LocalizedString(Box::new_in(
            LocalizedStringExpr {
                description: None,
                meaning: None,
                custom_id: None,
                raw_message_parts: {
                    let mut raw = oxc_allocator::Vec::new_in(&&alloc);
                    raw.extend(message_parts.iter().copied());
                    raw
                },
                message_parts,
                message_part_spans: oxc_allocator::Vec::new_in(&&alloc),
                placeholder_names,
                placeholder_spans: oxc_allocator::Vec::new_in(&&alloc),
                expressions,
                source_span: None,
            },
            &&alloc,
        ));

        let output = emitter.emit_expression(&expr);
        assert_eq!(output, "$localize `Hello ${name}!`");
    }

    #[test]
    fn test_emit_localized_string_prints_raw_text_verbatim() {
        use crate::output::ast::LocalizedStringExpr;

        let emitter = JsEmitter::new();
        let alloc = Allocator::default();

        // Cooked `:m|d:x@@id:a ` ${ \` + lone U+D800 + `\nb`, with its raw text escaped as
        // Angular's `createCookedRawString` does. The lone surrogate is stored as U+FDD0
        // followed by U+10F800 (see `util::lone_surrogate`).
        let mut message_parts = oxc_allocator::Vec::new_in(&&alloc);
        message_parts.push(Ident::from(":m|d:x@@id:a ` ${ \\\u{FDD0}\u{10F800}\nb"));
        let mut raw_message_parts = oxc_allocator::Vec::new_in(&&alloc);
        raw_message_parts.push(Ident::from(":m|d\\:x@@id:a \\` $\\{ \\\\\u{FDD0}\u{10F800}\nb"));

        let expr = OutputExpression::LocalizedString(Box::new_in(
            LocalizedStringExpr {
                description: None,
                meaning: None,
                custom_id: None,
                message_parts,
                raw_message_parts,
                message_part_spans: oxc_allocator::Vec::new_in(&&alloc),
                placeholder_names: oxc_allocator::Vec::new_in(&&alloc),
                placeholder_spans: oxc_allocator::Vec::new_in(&&alloc),
                expressions: oxc_allocator::Vec::new_in(&&alloc),
                source_span: None,
            },
            &&alloc,
        ));

        let output = emitter.emit_expression(&expr);
        // The raw text is printed as is, line terminators included, like the TypeScript
        // printer prints `rawText`; only the lone surrogate becomes its escape.
        assert_eq!(output, "$localize `:m|d\\:x@@id:a \\` $\\{ \\\\\\uD800\nb`");
    }

    // ========================================================================
    // Empty Body Tests
    // ========================================================================

    #[test]
    fn test_emit_empty_function_expression_body() {
        use super::super::ast::FunctionExpr;
        use oxc_allocator::{Allocator, Box};

        let emitter = JsEmitter::new();
        let alloc = Allocator::default();

        let expr = OutputExpression::Function(Box::new_in(
            FunctionExpr {
                name: None,
                params: oxc_allocator::Vec::new_in(&&alloc),
                statements: oxc_allocator::Vec::new_in(&&alloc),
                source_span: None,
            },
            &&alloc,
        ));

        let output = emitter.emit_expression(&expr);
        assert_eq!(output, "function() {\n}");
    }

    #[test]
    fn test_emit_empty_arrow_function_statement_body() {
        use super::super::ast::ArrowFunctionExpr;
        use oxc_allocator::{Allocator, Box};

        let emitter = JsEmitter::new();
        let alloc = Allocator::default();

        let expr = OutputExpression::ArrowFunction(Box::new_in(
            ArrowFunctionExpr {
                params: oxc_allocator::Vec::new_in(&&alloc),
                body: ArrowFunctionBody::Statements(oxc_allocator::Vec::new_in(&&alloc)),
                source_span: None,
            },
            &&alloc,
        ));

        let output = emitter.emit_expression(&expr);
        assert_eq!(output, "() =>{\n}");
    }

    #[test]
    fn test_emit_empty_if_body() {
        use super::super::ast::{IfStmt, LiteralExpr, LiteralValue};
        use oxc_allocator::{Allocator, Box};

        let emitter = JsEmitter::new();
        let alloc = Allocator::default();

        let condition = OutputExpression::Literal(Box::new_in(
            LiteralExpr { value: LiteralValue::Boolean(true), source_span: None },
            &&alloc,
        ));

        let stmt = OutputStatement::If(Box::new_in(
            IfStmt {
                condition,
                true_case: oxc_allocator::Vec::new_in(&&alloc),
                false_case: oxc_allocator::Vec::new_in(&&alloc),
                source_span: None,
            },
            &&alloc,
        ));

        let output = emitter.emit_statement(&stmt);
        assert_eq!(output, "if (true) {  }");
    }

    #[test]
    fn test_emit_empty_declare_function_body() {
        use super::super::ast::{DeclareFunctionStmt, StmtModifier};
        use oxc_allocator::{Allocator, Box};
        use oxc_str::Ident;

        let emitter = JsEmitter::new();
        let alloc = Allocator::default();

        let stmt = OutputStatement::DeclareFunction(Box::new_in(
            DeclareFunctionStmt {
                name: Ident::from("foo"),
                params: oxc_allocator::Vec::new_in(&&alloc),
                statements: oxc_allocator::Vec::new_in(&&alloc),
                modifiers: StmtModifier::NONE,
                source_span: None,
            },
            &&alloc,
        ));

        let output = emitter.emit_statement(&stmt);
        assert_eq!(output, "function foo() {\n}");
    }

    // ========================================================================
    // Arrow Function Object Literal Paren Tests (issue #43)
    // ========================================================================

    #[test]
    fn test_emit_arrow_function_direct_object_literal_body() {
        use super::super::ast::{
            ArrowFunctionBody, ArrowFunctionExpr, LiteralMapEntry, LiteralMapExpr,
        };

        let emitter = JsEmitter::new();
        let alloc = Allocator::default();

        // Build: () =>({showMenu:signal(true)})
        let signal_call = OutputExpression::InvokeFunction(Box::new_in(
            super::super::ast::InvokeFunctionExpr {
                fn_expr: Box::new_in(
                    OutputExpression::ReadVar(Box::new_in(
                        ReadVarExpr { name: Ident::from("signal"), source_span: None },
                        &&alloc,
                    )),
                    &&alloc,
                ),
                args: {
                    let mut args = oxc_allocator::Vec::new_in(&&alloc);
                    args.push(OutputExpression::Literal(Box::new_in(
                        LiteralExpr { value: LiteralValue::Boolean(true), source_span: None },
                        &&alloc,
                    )));
                    args
                },
                pure: false,
                optional: false,
                source_span: None,
            },
            &&alloc,
        ));

        let mut entries = oxc_allocator::Vec::new_in(&&alloc);
        entries.push(LiteralMapEntry::new(Ident::from("showMenu"), signal_call, false));

        let obj_literal = OutputExpression::LiteralMap(Box::new_in(
            LiteralMapExpr { entries, source_span: None },
            &&alloc,
        ));

        let params = oxc_allocator::Vec::new_in(&&alloc);

        let expr = OutputExpression::ArrowFunction(Box::new_in(
            ArrowFunctionExpr {
                params,
                body: ArrowFunctionBody::Expression(Box::new_in(obj_literal, &&alloc)),
                source_span: None,
            },
            &&alloc,
        ));

        let output = emitter.emit_expression(&expr);
        // Object literal body must be wrapped in parens to avoid ambiguity with block
        assert!(output.contains("=>({"), "Expected parens around object literal, got: {output}");
        assert!(output.ends_with(")"), "Expected closing paren, got: {output}");
    }

    #[test]
    fn test_emit_arrow_function_parenthesized_object_literal_body() {
        use super::super::ast::{
            ArrowFunctionBody, ArrowFunctionExpr, LiteralMapEntry, LiteralMapExpr,
            ParenthesizedExpr,
        };

        let emitter = JsEmitter::new();
        let alloc = Allocator::default();

        // Build: () =>({showMenu:signal(true)})
        // But the body is Parenthesized(LiteralMap(...)) as would come from OXC AST conversion
        let signal_call = OutputExpression::InvokeFunction(Box::new_in(
            super::super::ast::InvokeFunctionExpr {
                fn_expr: Box::new_in(
                    OutputExpression::ReadVar(Box::new_in(
                        ReadVarExpr { name: Ident::from("signal"), source_span: None },
                        &&alloc,
                    )),
                    &&alloc,
                ),
                args: {
                    let mut args = oxc_allocator::Vec::new_in(&&alloc);
                    args.push(OutputExpression::Literal(Box::new_in(
                        LiteralExpr { value: LiteralValue::Boolean(true), source_span: None },
                        &&alloc,
                    )));
                    args
                },
                pure: false,
                optional: false,
                source_span: None,
            },
            &&alloc,
        ));

        let mut entries = oxc_allocator::Vec::new_in(&&alloc);
        entries.push(LiteralMapEntry::new(Ident::from("showMenu"), signal_call, false));

        let obj_literal = OutputExpression::LiteralMap(Box::new_in(
            LiteralMapExpr { entries, source_span: None },
            &&alloc,
        ));

        // Wrap in Parenthesized (this is what convert_oxc_expression produces)
        let parenthesized = OutputExpression::Parenthesized(Box::new_in(
            ParenthesizedExpr { expr: Box::new_in(obj_literal, &&alloc), source_span: None },
            &&alloc,
        ));

        let params = oxc_allocator::Vec::new_in(&&alloc);

        let expr = OutputExpression::ArrowFunction(Box::new_in(
            ArrowFunctionExpr {
                params,
                body: ArrowFunctionBody::Expression(Box::new_in(parenthesized, &&alloc)),
                source_span: None,
            },
            &&alloc,
        ));

        let output = emitter.emit_expression(&expr);
        // Even when wrapped in Parenthesized, the object literal body must have parens
        assert!(
            output.contains("=>({"),
            "Expected parens around parenthesized object literal, got: {output}"
        );
        assert!(output.ends_with(")"), "Expected closing paren, got: {output}");
    }
}
