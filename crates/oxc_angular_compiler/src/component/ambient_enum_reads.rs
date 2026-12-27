//! Inlining reads of ambient `const enum` members, as TypeScript (without
//! `isolatedModules`) does. An ambient `const enum` (`declare const enum`,
//! one in a `declare namespace` or `declare global` block, or one in a
//! `.d.ts` file) has no runtime object, so a read left in the output throws.
//!
//! The reads inlined:
//!
//! - a qualified read of the file's own namespaces, `NS.E.K` for
//!   `namespace NS { export declare const enum E { K = 5 } }` or
//!   `declare namespace DN { const enum E { K = 5 } }`;
//! - a read of a `declare global` `const enum`, `G.A`;
//! - in AOT output only, `E.K` of the file's own `declare const enum E`
//!   (in JIT output oxc's transformer inlines it);
//! - with `resolve_imported_values`, a read through an import of another
//!   file's `const enum` (`D.X`, `ns.D.X`, a re-export), whose import is
//!   then dropped when nothing else uses it. An ambient one has no runtime
//!   `D` at all. A `const enum` with a body keeps its object in oxc's output
//!   of its own file, as under `isolatedModules`. Its reads in other files
//!   are inlined, unless the project sets `isolatedModules` or
//!   `verbatimModuleSyntax`: ngtsc then writes them, and the import, as they
//!   are. TypeScript rejects a read of an ambient one there (TS2748), which
//!   is still inlined.
//!
//! The AOT output is edited as text, the way TypeScript prints an inlined
//! read: `5 /* NS.E.K */`, `"a\tb" /* E.S */`, `(-1 /* D.N */).toFixed()`.
//! Where TypeScript's text does not parse, the edit adds parentheses or a
//! space instead: `(-1 /* D.N */) ** 2` (TypeScript writes `-1 ** 2`) and
//! `- -1 /* D.N */` for `-D.N` (TypeScript writes `--1`). The JIT output is
//! rewritten in the AST, and its printer, which adds the parentheses itself,
//! leaves out the comment.

use oxc_allocator::TakeIn;
use oxc_ast::ast::{
    BinaryExpression, BinaryOperator, CallExpression, ComputedMemberExpression, Declaration,
    ExportDefaultDeclarationKind, Expression, IdentifierReference, NewExpression,
    PrivateFieldExpression, Program, Statement, StaticMemberExpression, TSEnumDeclaration,
    TSNamespaceDeclarationBody, TaggedTemplateExpression, UnaryOperator,
};
#[cfg(feature = "cross_file_elision")]
use oxc_ast::ast::{Class, ClassElement, ImportDeclarationSpecifier};
use oxc_ast_visit::Visit;
use oxc_semantic::Scoping;
use oxc_span::{GetSpan, Span};
use oxc_syntax::constant_value::ConstantValue;
use oxc_syntax::reference::ReferenceId;
use oxc_syntax::symbol::SymbolId;
use rustc_hash::{FxHashMap, FxHashSet};

#[cfg(feature = "cross_file_elision")]
use super::cross_file_elision::PathEnd;

/// The member values of a `const enum`, by member name.
pub(crate) type EnumMembers = FxHashMap<String, ConstantValue>;

/// The reads of other files' `const enum`s found in a file (see
/// [`collect_imported_reads`]).
#[derive(Debug, Default)]
pub(crate) struct ImportedEnumReads {
    /// The value of each read, by its names from the import's local name:
    /// `["D", "X"]` for `D.X`, `["ns", "D", "X"]` for `ns.D.X`.
    pub(crate) reads: FxHashMap<Vec<String>, ConstantValue>,
    /// Each read in the file, to edit in the AOT output.
    #[cfg_attr(not(feature = "cross_file_elision"), expect(dead_code))]
    pub(crate) sites: Vec<ReadSite>,
    /// The local names of the imports to drop: those whose every value use
    /// is an inlined read, and named or default imports, used only in types,
    /// of an ambient `const enum`, interface or type alias (the other module
    /// exports no value for them), and namespace imports used only in
    /// constructor parameter types that have no value (`a: t.I1`). The
    /// output names none of them, also in a `jit: true` class.
    ///
    /// The imports with no value use whose drop needs another file read are
    /// added by [`Self::drop_valueless`]. JIT mode needs both only for the
    /// imports that the key of a type or a dropped decorator names (see
    /// [`Self::is_valueless`]): its output has the others with a value use left.
    #[cfg_attr(not(feature = "cross_file_elision"), expect(dead_code))]
    pub(crate) dropped_imports: FxHashSet<String>,
    /// The exports that name no runtime value, which TypeScript leaves out:
    /// the other module exports only an interface, a type alias or an ambient
    /// `const enum` under that name, so a kept one fails to link. By the
    /// module and its export for `export { I } from './t'`, and by `None` and
    /// the import's local name for `export { I }` and `export default I`.
    pub(crate) dropped_exports: FxHashSet<(Option<String>, String)>,
    /// The imports with no value use left and no inlined read: dropped when
    /// the other file shows no runtime value for them (see
    /// [`Self::drop_valueless`]).
    #[cfg(feature = "cross_file_elision")]
    valueless: Vec<ValuelessImport>,
}

/// An import with no value use left (see [`ImportedEnumReads::valueless`]).
#[cfg(feature = "cross_file_elision")]
#[derive(Debug)]
struct ValuelessImport {
    local: String,
    module: String,
    /// The name it imports, `None` for `import * as`.
    name: Option<String>,
    /// The constructor parameter types that start at it (`["t", "I1"]`).
    param_paths: Vec<Vec<String>>,
}

#[cfg(feature = "cross_file_elision")]
impl ImportedEnumReads {
    /// Add to [`Self::dropped_imports`] the imports with no value use whose
    /// other file shows no runtime value for them, of those `may_be_kept`
    /// says the output could still name: the others are left unread, since
    /// dropping them changes nothing (an AOT import the output elides
    /// already). Files read are recorded in the analyzer's dependencies.
    pub(crate) fn drop_valueless(
        &mut self,
        analyzer: &super::CrossFileAnalyzer,
        path: &str,
        may_be_kept: impl Fn(&str) -> bool,
    ) {
        for import in std::mem::take(&mut self.valueless) {
            if may_be_kept(&import.local) && import.shows_no_value(analyzer, path) {
                self.dropped_imports.insert(import.local);
            }
        }
    }

    /// Whether the import `local`, which has no value use, is a `const enum`
    /// whose members are inlined. TypeScript then keeps it for none of them, not
    /// for a computed key of a type (`{ [E.A]: string }`) either.
    pub(crate) fn names_const_enum(
        &self,
        analyzer: &super::CrossFileAnalyzer,
        path: &str,
        local: &str,
    ) -> bool {
        self.valueless.iter().filter(|import| import.local == local).any(|import| {
            import.name.as_deref().is_some_and(|name| {
                let from = std::path::Path::new(path);
                let members = |ambient_only| {
                    analyzer.const_enum_members(&import.module, &[name], from, ambient_only)
                };
                members(false).is_some()
                    && (!analyzer.isolated_modules() || members(true).is_some())
            })
        })
    }

    /// Whether the other file of the import `local`, which has no value use,
    /// shows no runtime value for it, as in [`Self::drop_valueless`].
    pub(crate) fn is_valueless(
        &self,
        analyzer: &super::CrossFileAnalyzer,
        path: &str,
        local: &str,
    ) -> bool {
        self.valueless
            .iter()
            .any(|import| import.local == local && import.shows_no_value(analyzer, path))
    }
}

#[cfg(feature = "cross_file_elision")]
impl ValuelessImport {
    fn shows_no_value(&self, analyzer: &super::CrossFileAnalyzer, path: &str) -> bool {
        let from = std::path::Path::new(path);
        let imported = Imported { module: &self.module, name: self.name.as_deref() };
        let param_types = param_types_of(&self.param_paths, &imported, analyzer, from);
        if param_types == ParamTypes::Value {
            return false;
        }
        match imported.name {
            Some(name) => has_no_value(analyzer, imported.module, name, from),
            // `import * as t` used only in types: dropped when constructor
            // parameter types name it, all with no value (`a: t.I1`).
            None => param_types == ParamTypes::NoValue,
        }
    }
}

/// Whether `module`, as `from` writes it, exports `name` with no runtime value:
/// an interface, a type alias or an ambient `const enum`, or anything exported
/// with `export type`.
#[cfg(feature = "cross_file_elision")]
fn has_no_value(
    analyzer: &super::CrossFileAnalyzer,
    module: &str,
    name: &str,
    from: &std::path::Path,
) -> bool {
    match analyzer.export_end(module, &[name], from) {
        (_, true) | (PathEnd::NoValue, _) => true,
        (PathEnd::ConstEnum, _) => {
            analyzer.const_enum_members(module, &[name], from, true).is_some()
        }
        (PathEnd::Value | PathEnd::Unknown, _) => false,
    }
}

/// A read to inline in the AOT output (see [`inlined_text`]).
#[derive(Debug)]
pub(crate) struct ReadSite {
    pub(crate) span: Span,
    pub(crate) value: ConstantValue,
    pub(crate) operand: Operand,
    /// When the read starts an expression statement that follows another
    /// statement (or a directive) in a statement list: where that one ends.
    pub(crate) after_statement: Option<u32>,
}

/// What a read is the operand of, for the parentheses its inlined value
/// needs.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Operand {
    #[default]
    Other,
    /// The object of a member access: `D.N.toFixed()`, `D.N?.[0]`, also
    /// through a non-null assertion (`D.N!.toFixed()`).
    Object,
    /// Where a negative number needs parentheses too: a callee (`D.N()`,
    /// `new D.N()`), a tag (`` D.N`t` ``), the left side of `**` and a
    /// class's `extends` clause.
    Tight,
}

/// The text for the read `site` of `source`, as TypeScript writes it where
/// that parses: `5 /* D.X */`, `"b" /* E[`B`] */`, `Infinity /* D.H */`,
/// `(-1 /* D.N */).toFixed()`, `new (-1 /* D.N */)()`. A negative number on
/// the left of `**` is wrapped too, `(-1 /* D.N */) ** 2`, and one right
/// after a `-` gets a space, `3 - -1`, `- -1` (TypeScript writes `-1 ** 2`
/// and `--1`, which do not parse). The edit keeps the source's missing
/// semicolons, so a text starting with `(` or `-` at the start of a
/// statement after another one gets a `;`, `;(-1 /* D.N */).toFixed()`, or
/// it could continue the statement before (TypeScript prints the `;`). The
/// `;` is added even when the source's previous statement ends with one:
/// the same edit may remove that statement (an inlined `import T2 = T;`, a
/// dropped enum import), and an extra `;` is only an empty statement.
pub(crate) fn inlined_text(site: &ReadSite, source: &str) -> String {
    let text = operand_text(site, source);
    let continues_previous = site.after_statement.is_some() && text.starts_with(['(', '-']);
    if continues_previous { format!(";{text}") } else { text }
}

/// [`inlined_text`] without the statement's `;`.
fn operand_text(site: &ReadSite, source: &str) -> String {
    let written = &source[site.span.start as usize..site.span.end as usize];
    let (literal, number) = match &site.value {
        ConstantValue::Number(n) => (crate::output::emitter::format_number_like_js(*n), Some(*n)),
        ConstantValue::String(s) => (typescript_string_literal(s.as_str()), None),
    };
    // A `*/` in the source would end the comment early.
    let comment = !written.contains("*/");
    let text = if comment { format!("{literal} /* {written} */") } else { literal };
    let negative = number.is_some_and(|n| n < 0.0);
    // Without the comment, `5.toFixed` would read `5.` as the number.
    let bare_digits = !comment && number.is_some_and(f64::is_finite);
    let parenthesize = match site.operand {
        Operand::Object => negative || bare_digits,
        Operand::Tight => negative,
        Operand::Other => false,
    };
    if parenthesize {
        return format!("({text})");
    }
    if negative && source[..site.span.start as usize].ends_with('-') {
        return format!(" {text}");
    }
    text
}

/// `value` as a string literal, the way TypeScript's printer writes one it
/// creates (`escapeString` and `escapeNonAsciiString` in its utilities):
/// `\t`, `\v`, `\f`, `\b`, `\r`, `\n` and `\0` (`\x00` before a digit),
/// `\uXXXX` for the other control characters and for each UTF-16 unit
/// outside ASCII, and DEL as it is.
fn typescript_string_literal(value: &str) -> String {
    use crate::util::lone_surrogate::{Piece, pieces};
    fn push_escape(out: &mut String, unit: u32) {
        use std::fmt::Write;
        let _ = write!(out, "\\u{unit:04X}");
    }
    let pieces: Vec<Piece> = pieces(value).collect();
    let mut out = String::with_capacity(value.len() + 2);
    out.push('"');
    for (i, piece) in pieces.iter().enumerate() {
        let c = match *piece {
            Piece::Lone(unit) => {
                push_escape(&mut out, u32::from(unit));
                continue;
            }
            Piece::Char(c) => c,
        };
        match c {
            '\0' => {
                let digit_next =
                    matches!(pieces.get(i + 1), Some(Piece::Char(next)) if next.is_ascii_digit());
                out.push_str(if digit_next { "\\x00" } else { "\\0" });
            }
            '\t' => out.push_str("\\t"),
            '\u{0B}' => out.push_str("\\v"),
            '\u{0C}' => out.push_str("\\f"),
            '\u{08}' => out.push_str("\\b"),
            '\r' => out.push_str("\\r"),
            '\n' => out.push_str("\\n"),
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            c if c < ' ' => push_escape(&mut out, c as u32),
            c if c.is_ascii() => out.push(c),
            c => {
                for unit in c.encode_utf16(&mut [0u16; 2]) {
                    push_escape(&mut out, u32::from(*unit));
                }
            }
        }
    }
    out.push('"');
    out
}

/// The names of a member read: `NS.E['K']` gives `NS` and `["E", "K"]`.
/// Only plain names and string keys (`['K']`, `` [`K`] ``) are read.
fn read_path<'b, 'a>(
    expr: &'b Expression<'a>,
) -> Option<(&'b IdentifierReference<'a>, Vec<&'b str>)> {
    let (object, key) = match expr {
        Expression::StaticMemberExpression(member) if !member.optional => {
            (&member.object, member.property.name.as_str())
        }
        Expression::ComputedMemberExpression(member) if !member.optional => {
            let key = match &member.expression {
                Expression::StringLiteral(literal) => literal.value.as_str()?,
                Expression::TemplateLiteral(template) if template.expressions.is_empty() => {
                    template.quasis.first()?.value.cooked.as_ref()?.as_str()?
                }
                _ => return None,
            };
            (&member.object, key)
        }
        _ => return None,
    };
    if let Expression::Identifier(id) = object {
        return Some((id, vec![key]));
    }
    let (id, mut path) = read_path(object)?;
    path.push(key);
    Some((id, path))
}

/// The ambient `const enum`s a file declares, by qualified name: those in
/// its namespaces (`["NS", "E"]`) and those in its `declare global` blocks.
/// Also the file's top-level `import X = NS.E` aliases.
#[derive(Default)]
struct AmbientEnums {
    namespaced: FxHashMap<Vec<String>, EnumMembers>,
    global: FxHashMap<Vec<String>, EnumMembers>,
    aliases: FxHashMap<SymbolId, Alias>,
}

/// A top-level `import X = NS.E`: the symbol `NS` resolves to, and `E`.
struct Alias {
    head: SymbolId,
    /// The reference to `NS`.
    head_reference: ReferenceId,
    rest: Vec<String>,
    /// The statement, when not exported.
    statement: Option<Span>,
}

/// Bounds a chain of aliases (`import A = NS; import B = A.E`).
const MAX_ALIAS_CHAIN: usize = 8;

impl AmbientEnums {
    fn collect(program: &Program<'_>, scoping: &Scoping) -> Self {
        let mut enums = Self::default();
        for stmt in &program.body {
            let decl = match stmt {
                Statement::ExportDeclaration(export) => &export.declaration,
                stmt => match stmt.as_declaration() {
                    Some(decl) => decl,
                    None => continue,
                },
            };
            match decl {
                Declaration::TSNamespaceDeclaration(ns) => {
                    let mut prefix = vec![ns.id.name.to_string()];
                    enums.namespace(&ns.body, ns.declare, &mut prefix, scoping, false);
                }
                Declaration::TSGlobalDeclaration(global) => {
                    for stmt in &global.body.body {
                        enums.member(stmt, true, &mut Vec::new(), scoping, true);
                    }
                }
                Declaration::TSImportEqualsDeclaration(d) if !d.import_kind.is_type() => {
                    if let Some(symbol) = d.id.symbol_id.get()
                        && let Some(mut alias) = Alias::of(d, scoping)
                    {
                        if matches!(stmt, Statement::TSImportEqualsDeclaration(_)) {
                            alias.statement = Some(stmt.span());
                        }
                        enums.aliases.insert(symbol, alias);
                    }
                }
                _ => {}
            }
        }
        enums
    }

    fn table(&mut self, global: bool) -> &mut FxHashMap<Vec<String>, EnumMembers> {
        if global { &mut self.global } else { &mut self.namespaced }
    }

    /// Record the members of a namespace body under `prefix`. `ambient` is
    /// whether it is `declare`d, where every member is visible.
    fn namespace(
        &mut self,
        body: &TSNamespaceDeclarationBody<'_>,
        ambient: bool,
        prefix: &mut Vec<String>,
        scoping: &Scoping,
        global: bool,
    ) {
        match body {
            TSNamespaceDeclarationBody::TSModuleBlock(block) => {
                for stmt in &block.body {
                    self.member(stmt, ambient, prefix, scoping, global);
                }
            }
            TSNamespaceDeclarationBody::TSNamespaceDeclaration(nested) => {
                prefix.push(nested.id.name.to_string());
                self.namespace(&nested.body, ambient || nested.declare, prefix, scoping, global);
                prefix.pop();
            }
        }
    }

    /// Record `stmt`, a member of the namespace (or global block) `prefix`.
    fn member(
        &mut self,
        stmt: &Statement<'_>,
        ambient: bool,
        prefix: &mut Vec<String>,
        scoping: &Scoping,
        global: bool,
    ) {
        let decl = match stmt {
            Statement::ExportDeclaration(export) => &export.declaration,
            stmt if ambient => match stmt.as_declaration() {
                Some(decl) => decl,
                None => return,
            },
            _ => return,
        };
        match decl {
            Declaration::TSEnumDeclaration(e) if e.r#const && (ambient || e.declare) => {
                prefix.push(e.id.name.to_string());
                let members = enum_members(e, scoping);
                self.table(global).entry(prefix.clone()).or_default().extend(members);
                prefix.pop();
            }
            Declaration::TSNamespaceDeclaration(ns) => {
                prefix.push(ns.id.name.to_string());
                self.namespace(&ns.body, ambient || ns.declare, prefix, scoping, global);
                prefix.pop();
            }
            _ => {}
        }
    }
}

impl Alias {
    /// What `import X = NS.E` names; `None` for `import X = require(...)`.
    fn of(d: &oxc_ast::ast::TSImportEqualsDeclaration<'_>, scoping: &Scoping) -> Option<Self> {
        use oxc_ast::ast::{TSModuleReference, TSTypeName};
        let mut rest = Vec::new();
        let mut name = match &d.module_reference {
            TSModuleReference::IdentifierReference(id) => return Self::new(id, rest, scoping),
            TSModuleReference::QualifiedName(name) => name,
            TSModuleReference::ExternalModuleReference(_) => return None,
        };
        loop {
            rest.push(name.right.name.to_string());
            match &name.left {
                TSTypeName::IdentifierReference(id) => {
                    rest.reverse();
                    return Self::new(id, rest, scoping);
                }
                TSTypeName::QualifiedName(left) => name = left,
                TSTypeName::ThisExpression(_) => return None,
            }
        }
    }

    fn new(head: &IdentifierReference<'_>, rest: Vec<String>, scoping: &Scoping) -> Option<Self> {
        let head_reference = head.reference_id.get()?;
        let head = scoping.get_reference(head_reference).symbol_id()?;
        Some(Self { head, head_reference, rest, statement: None })
    }
}

impl AmbientEnums {
    /// The statements of the aliases whose reads were all inlined
    /// (`inlined` holds the heads of those reads): TypeScript then drops
    /// them, and `var T2 = T` would throw for an ambient `T`. An exported
    /// alias, or one still read, stays. With `types_read`, a use in a type
    /// counts as a read too: the AOT class metadata may print it
    /// (`type: E3`).
    fn unused_aliases(
        &self,
        scoping: &Scoping,
        inlined: &FxHashSet<ReferenceId>,
        types_read: bool,
    ) -> Vec<Span> {
        let mut gone = inlined.clone();
        // A reference from another alias (`import N4 = N2`) counts as a read.
        let alias_heads: FxHashSet<ReferenceId> =
            self.aliases.values().map(|alias| alias.head_reference).collect();
        let mut removed: FxHashSet<SymbolId> = FxHashSet::default();
        let mut spans = Vec::new();
        loop {
            let mut progress = false;
            for (symbol, alias) in &self.aliases {
                let Some(statement) = alias.statement else { continue };
                if removed.contains(symbol) {
                    continue;
                }
                let references = scoping.get_resolved_reference_ids(*symbol);
                let read_left = references.iter().any(|id| {
                    !gone.contains(id)
                        && (types_read
                            || scoping.get_reference(*id).is_value()
                            || alias_heads.contains(id))
                });
                if read_left || !references.iter().any(|id| gone.contains(id)) {
                    continue;
                }
                removed.insert(*symbol);
                gone.insert(alias.head_reference);
                spans.push(statement);
                progress = true;
            }
            if !progress {
                return spans;
            }
        }
    }
}

/// The reference id of the head of the member read `expr` (`NS` of
/// `NS.E.K`).
fn head_reference(expr: &Expression<'_>) -> Option<ReferenceId> {
    read_path(expr)?.0.reference_id.get()
}

/// The symbol `id` resolves to.
fn reference_symbol(id: &IdentifierReference<'_>, scoping: &Scoping) -> Option<SymbolId> {
    scoping.get_reference(id.reference_id.get()?).symbol_id()
}

/// The members of `e` whose value `scoping` (built with enum evaluation)
/// holds.
pub(super) fn enum_members(e: &TSEnumDeclaration<'_>, scoping: &Scoping) -> EnumMembers {
    let mut members = EnumMembers::default();
    let Some(scope) = e.body.scope_id.get() else { return members };
    for member in &e.body.members {
        let Some(name) = member.id.static_name().as_str() else { continue };
        if let Some(value) = scoping
            .get_binding(scope, name.into())
            .and_then(|symbol| scoping.get_enum_member_value(symbol))
        {
            members.insert(name.to_string(), value.clone());
        }
    }
    members
}

/// The `declare`d `const enum`s of a file (also those in a `declare`
/// block), by symbol, for an unqualified read (`E.K`).
fn ambient_enums_by_symbol(
    program: &Program<'_>,
    scoping: &Scoping,
) -> FxHashMap<SymbolId, EnumMembers> {
    struct Collect<'s> {
        scoping: &'s Scoping,
        ambient: u32,
        found: FxHashMap<SymbolId, EnumMembers>,
    }
    impl<'a> Visit<'a> for Collect<'_> {
        fn visit_ts_enum_declaration(&mut self, it: &TSEnumDeclaration<'a>) {
            if it.r#const
                && (it.declare || self.ambient > 0)
                && let Some(symbol) = it.id.symbol_id.get()
            {
                // A merged declaration adds its members to the earlier ones'.
                self.found.entry(symbol).or_default().extend(enum_members(it, self.scoping));
            }
        }

        fn visit_ts_namespace_declaration(
            &mut self,
            it: &oxc_ast::ast::TSNamespaceDeclaration<'a>,
        ) {
            self.ambient += u32::from(it.declare);
            oxc_ast_visit::walk::walk_ts_namespace_declaration(self, it);
            self.ambient -= u32::from(it.declare);
        }

        fn visit_ts_global_declaration(&mut self, it: &oxc_ast::ast::TSGlobalDeclaration<'a>) {
            self.ambient += 1;
            oxc_ast_visit::walk::walk_ts_global_declaration(self, it);
            self.ambient -= 1;
        }

        fn visit_ts_external_module_declaration(
            &mut self,
            it: &oxc_ast::ast::TSExternalModuleDeclaration<'a>,
        ) {
            self.ambient += 1;
            oxc_ast_visit::walk::walk_ts_external_module_declaration(self, it);
            self.ambient -= 1;
        }

        // Expressions hold no enum declarations.
        fn visit_expression(&mut self, _it: &Expression<'a>) {}
    }
    let mut collect = Collect { scoping, ambient: 0, found: FxHashMap::default() };
    collect.visit_program(program);
    collect.found
}

/// Finds the value of a read to inline (see the module docs).
struct Resolver<'s> {
    scoping: &'s Scoping,
    enums: AmbientEnums,
    imported: Option<&'s ImportedEnumReads>,
    /// The `declare const enum`s, by symbol.
    by_symbol: FxHashMap<SymbolId, EnumMembers>,
    /// Whether `E.K` of a `declare const enum E` is inlined (AOT only: in JIT
    /// output oxc's transformer does it). Through an alias it always is.
    unqualified: bool,
}

impl Resolver<'_> {
    /// The value `expr` reads, when it is one of the reads to inline.
    fn value_of(&self, expr: &Expression<'_>) -> Option<&ConstantValue> {
        let (head, path) = read_path(expr)?;
        let Some(mut symbol) = reference_symbol(head, self.scoping) else {
            // An unbound name: a global a `declare global` block declares.
            let (member, enum_path) = path.split_last()?;
            let mut name = vec![head.name.to_string()];
            name.extend(enum_path.iter().map(|s| (*s).to_string()));
            return self.enums.global.get(&name)?.get(*member);
        };
        // The names read, from the namespace or enum the head names.
        let mut names: Vec<&str> = path;
        let mut head_name = head.name.as_str();
        let mut aliased = false;
        // `import N2 = NS` or `import E3 = NS.E`: TypeScript inlines through
        // the alias (`5 /* E3.K */`).
        for _ in 0..MAX_ALIAS_CHAIN {
            let Some(alias) = self.enums.aliases.get(&symbol) else { break };
            symbol = alias.head;
            head_name = self.scoping.symbol_name(symbol);
            names = alias.rest.iter().map(String::as_str).chain(names).collect();
            aliased = true;
        }
        let (member, enum_path) = names.split_last()?;
        let at_root = self.scoping.symbol_scope_id(symbol) == self.scoping.root_scope_id();
        let flags = self.scoping.symbol_flags(symbol);
        if at_root && flags.is_import() {
            if aliased {
                return None;
            }
            let mut name = vec![head_name.to_string()];
            name.extend(names.iter().map(|s| (*s).to_string()));
            return self.imported?.reads.get(&name);
        }
        // `E.K` of a `declare const enum E`, in any scope.
        if enum_path.is_empty() {
            if !(self.unqualified || aliased) {
                return None;
            }
            return self.by_symbol.get(&symbol)?.get(*member);
        }
        // A file-level namespace (`NS.E.K`).
        if !at_root
            || !flags.intersects(
                oxc_syntax::symbol::SymbolFlags::NamespaceModule
                    | oxc_syntax::symbol::SymbolFlags::ValueModule,
            )
        {
            return None;
        }
        let mut name = vec![head_name.to_string()];
        name.extend(enum_path.iter().map(|s| (*s).to_string()));
        self.enums.namespaced.get(&name)?.get(*member)
    }
}

/// The reads of the file's own ambient `const enum`s in `program` (see the
/// module docs), for the AOT output. `scoping` has to be built with enum
/// evaluation.
pub(crate) fn collect_local_reads(
    program: &Program<'_>,
    scoping: &Scoping,
) -> (Vec<ReadSite>, Vec<Span>) {
    let by_symbol = ambient_enums_by_symbol(program, scoping);
    let enums = AmbientEnums::collect(program, scoping);
    if by_symbol.is_empty() && enums.namespaced.is_empty() && enums.global.is_empty() {
        return (Vec::new(), Vec::new());
    }
    let resolver = Resolver { scoping, enums, imported: None, by_symbol, unqualified: true };
    let mut sites = Vec::new();
    let mut inlined = FxHashSet::default();
    let mut visitor = Sites {
        operand: Operand::Other,
        directives_end: None,
        statement_starts: FxHashMap::default(),
        on_read: |expr: &Expression<'_>, operand, after_statement| {
            let Some(value) = resolver.value_of(expr) else { return false };
            sites.push(ReadSite {
                span: expr.span(),
                value: value.clone(),
                operand,
                after_statement,
            });
            inlined.extend(head_reference(expr));
            true
        },
    };
    visitor.visit_program(program);
    let aliases = resolver.enums.unused_aliases(scoping, &inlined, true);
    (sites, aliases)
}

/// Walks a program's expressions, calling `on_read` with each, what it is
/// the operand of and, when it starts an expression statement after
/// another statement, where that one ends ([`ReadSite::after_statement`]).
/// `on_read` returns whether to skip what the expression holds.
struct Sites<F> {
    operand: Operand,
    /// The end of the directives just visited, for the statements after.
    directives_end: Option<u32>,
    /// The start of each expression statement that follows another
    /// statement in a list, to where that one ends.
    statement_starts: FxHashMap<u32, u32>,
    on_read: F,
}

impl<'a, F: FnMut(&Expression<'a>, Operand, Option<u32>) -> bool> Visit<'a> for Sites<F> {
    fn visit_directives(&mut self, it: &oxc_allocator::Vec<'a, oxc_ast::ast::Directive<'a>>) {
        self.directives_end = it.last().map(|directive| directive.span.end);
        oxc_ast_visit::walk::walk_directives(self, it);
    }

    fn visit_statements(&mut self, it: &oxc_allocator::Vec<'a, Statement<'a>>) {
        // `"use strict"` then `E.N.toFixed()` continues the directive too.
        let mut previous_end = self.directives_end.take();
        for stmt in it {
            if let (Statement::ExpressionStatement(expr), Some(end)) = (stmt, previous_end) {
                self.statement_starts.insert(expr.span.start, end);
            }
            previous_end = Some(stmt.span().end);
        }
        oxc_ast_visit::walk::walk_statements(self, it);
    }

    fn visit_expression(&mut self, it: &Expression<'a>) {
        let operand = std::mem::take(&mut self.operand);
        // Only the expression a statement starts with starts where it does.
        let after_statement = self.statement_starts.get(&it.span().start).copied();
        if (self.on_read)(it, operand, after_statement) {
            return;
        }
        // `D.N!.toFixed()`: the assertion is no operator in the output.
        if matches!(it, Expression::TSNonNullExpression(_)) {
            self.operand = operand;
        }
        oxc_ast_visit::walk::walk_expression(self, it);
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        self.operand = Operand::Object;
        self.visit_expression(&it.object);
    }

    fn visit_computed_member_expression(&mut self, it: &ComputedMemberExpression<'a>) {
        self.operand = Operand::Object;
        self.visit_expression(&it.object);
        self.visit_expression(&it.expression);
    }

    fn visit_private_field_expression(&mut self, it: &PrivateFieldExpression<'a>) {
        self.operand = Operand::Object;
        self.visit_expression(&it.object);
    }

    fn visit_call_expression(&mut self, it: &CallExpression<'a>) {
        self.operand = Operand::Tight;
        self.visit_expression(&it.callee);
        self.visit_arguments(&it.arguments);
    }

    fn visit_new_expression(&mut self, it: &NewExpression<'a>) {
        self.operand = Operand::Tight;
        self.visit_expression(&it.callee);
        self.visit_arguments(&it.arguments);
    }

    fn visit_tagged_template_expression(&mut self, it: &TaggedTemplateExpression<'a>) {
        self.operand = Operand::Tight;
        self.visit_expression(&it.tag);
        self.visit_template_literal(&it.quasi);
    }

    fn visit_binary_expression(&mut self, it: &BinaryExpression<'a>) {
        if it.operator == BinaryOperator::Exponential {
            self.operand = Operand::Tight;
        }
        self.visit_expression(&it.left);
        self.visit_expression(&it.right);
    }

    /// `class K extends (-2 /* E.N */) {}`: `extends -2` does not parse.
    fn visit_class_heritage(&mut self, it: &oxc_ast::ast::ClassHeritage<'a>) {
        self.operand = Operand::Tight;
        oxc_ast_visit::walk::walk_class_heritage(self, it);
    }
}

/// Rewrites the reads described in the module docs. Run before the
/// transformer, with the scoping the transformer gets.
pub(crate) struct InlineAmbientEnumReads<'s, 'a> {
    resolver: Resolver<'s>,
    ast: oxc_ast::builder::AstBuilder<'a>,
    pub(crate) changed: bool,
    /// The heads of the reads inlined.
    inlined: FxHashSet<ReferenceId>,
}

impl<'s, 'a> InlineAmbientEnumReads<'s, 'a> {
    pub(crate) fn new(
        program: &Program<'a>,
        scoping: &'s Scoping,
        ast: oxc_ast::builder::AstBuilder<'a>,
        imported: Option<&'s ImportedEnumReads>,
    ) -> Self {
        let enums = AmbientEnums::collect(program, scoping);
        // Only reads through an alias need them.
        let by_symbol = if enums.aliases.is_empty() {
            FxHashMap::default()
        } else {
            ambient_enums_by_symbol(program, scoping)
        };
        let resolver = Resolver { scoping, enums, imported, by_symbol, unqualified: false };
        Self { resolver, ast, changed: false, inlined: FxHashSet::default() }
    }

    /// Whether there is nothing to rewrite.
    pub(crate) fn is_empty(&self) -> bool {
        self.resolver.enums.namespaced.is_empty()
            && self.resolver.enums.global.is_empty()
            && self.resolver.by_symbol.is_empty()
            && self.resolver.imported.is_none_or(|imported| imported.reads.is_empty())
    }

    /// `value` as an expression: `5`, `-1`, `"b"`, `Infinity`, `NaN`.
    fn literal(&self, value: &ConstantValue, span: Span) -> Expression<'a> {
        let negate = |expr| {
            Expression::new_unary_expression(span, UnaryOperator::UnaryNegation, expr, &self.ast)
        };
        match value {
            ConstantValue::Number(n) if n.is_nan() => {
                Expression::new_identifier(span, "NaN", &self.ast)
            }
            ConstantValue::Number(n) if n.is_infinite() => {
                let infinity = Expression::new_identifier(span, "Infinity", &self.ast);
                if *n < 0.0 { negate(infinity) } else { infinity }
            }
            ConstantValue::Number(n) if *n < 0.0 => {
                negate(Expression::new_numeric_literal(span, -n, None, &self.ast))
            }
            // `-0` prints `0`, as in TypeScript.
            ConstantValue::Number(n) => {
                Expression::new_numeric_literal(span, n.abs(), None, &self.ast)
            }
            ConstantValue::String(s) => {
                let s: &'a str =
                    oxc_allocator::GetAllocator::allocator(&self.ast).alloc_str(s.as_str());
                Expression::new_string_literal(span, s, None, &self.ast)
            }
        }
    }

    /// Drop the top-level `import X = NS.E` aliases whose reads were all
    /// inlined (see [`AmbientEnums::unused_aliases`]).
    pub(crate) fn drop_aliases(&self, program: &mut Program<'a>) {
        // The JIT `ctorParameters` are in the program already: a type use
        // left is erased.
        let spans = self.resolver.enums.unused_aliases(self.resolver.scoping, &self.inlined, false);
        if !spans.is_empty() {
            program.body.retain(|stmt| !spans.contains(&stmt.span()));
        }
    }

    /// Drop the exports of [`ImportedEnumReads::dropped_exports`].
    pub(crate) fn drop_exports(&self, program: &mut Program<'a>) {
        if let Some(imported) = self.resolver.imported
            && !imported.dropped_exports.is_empty()
        {
            drop_exports(program, &imported.dropped_exports);
        }
    }
}

/// Remove the exports `dropped` names (see [`ImportedEnumReads::dropped_exports`]).
fn drop_exports(program: &mut Program<'_>, dropped: &FxHashSet<(Option<String>, String)>) {
    let is_dropped = |module: Option<&str>, name: &str| {
        dropped.contains(&(module.map(str::to_string), name.to_string()))
    };
    program.body.retain_mut(|stmt| match stmt {
        Statement::ExportNamedDeclaration(export) => {
            let before = export.specifiers.len();
            export.specifiers.retain(|spec| !is_dropped(None, spec.local.name().as_str()));
            before == export.specifiers.len() || !export.specifiers.is_empty()
        }
        Statement::ExportFromDeclaration(export) => {
            let before = export.specifiers.len();
            let module = export.source.value.as_str();
            export
                .specifiers
                .retain(|spec| module.is_none() || !is_dropped(module, spec.local.name().as_str()));
            before == export.specifiers.len() || !export.specifiers.is_empty()
        }
        Statement::ExportDefaultDeclaration(export) => !matches!(
            &export.declaration,
            ExportDefaultDeclarationKind::Identifier(id) if is_dropped(None, id.name.as_str())
        ),
        _ => true,
    });
}

impl<'a> oxc_ast_visit::VisitMut<'a> for InlineAmbientEnumReads<'_, 'a> {
    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        if let Some(value) = self.resolver.value_of(it) {
            self.inlined.extend(head_reference(it));
            let literal = self.literal(value, it.span());
            let _ = it.take_in(&self.ast);
            *it = literal;
            self.changed = true;
            return;
        }
        oxc_ast_visit::walk_mut::walk_expression(self, it);
    }
}

/// How a local name is imported: its module, and the name it exports
/// (`None` for `import * as ns`).
#[cfg(feature = "cross_file_elision")]
struct Imported<'p> {
    module: &'p str,
    name: Option<&'p str>,
}

/// A member read whose head is an import: the head's reference, its local
/// name and the names read.
#[cfg(feature = "cross_file_elision")]
struct Found {
    reference: oxc_syntax::reference::ReferenceId,
    span: Span,
    operand: Operand,
    after_statement: Option<u32>,
    local: String,
    path: Vec<String>,
}

/// The reads of other files' `const enum`s in `program`, through its
/// imports, with `analyzer` resolving them from `path`, and the imports
/// to drop (see [`ImportedEnumReads::dropped_imports`]): TypeScript elides
/// them, and oxc's JIT output keeps imports otherwise.
///
/// Only the reads that the definitions of the class `only` can print, for an
/// HMR update of it. It has no imports to drop.
#[cfg(feature = "cross_file_elision")]
pub(crate) fn collect_imported_reads<'a>(
    program: &Program<'a>,
    classes: &[crate::util::DeclaredClass<'_, 'a>],
    only: Option<&Class<'a>>,
    scoping: &Scoping,
    analyzer: &super::CrossFileAnalyzer,
    path: &str,
) -> ImportedEnumReads {
    let mut imports: FxHashMap<&str, Imported<'_>> = FxHashMap::default();
    for stmt in &program.body {
        let Statement::ImportDeclaration(import) = stmt else { continue };
        if import.import_kind.is_type() {
            continue;
        }
        let Some(module) = import.source.value.as_str() else { continue };
        for spec in import.specifiers.iter().flatten() {
            let (local, name) = match spec {
                ImportDeclarationSpecifier::ImportSpecifier(spec) => {
                    if spec.import_kind.is_type() {
                        continue;
                    }
                    (spec.local.name.as_str(), Some(spec.imported.name().as_str()))
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(spec) => {
                    (spec.local.name.as_str(), Some("default"))
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(spec) => {
                    (spec.local.name.as_str(), None)
                }
            };
            imports.insert(local, Imported { module, name });
        }
    }
    let from = std::path::Path::new(path);
    let mut result = ImportedEnumReads::default();
    // The reads that get inlined, by their heads, and the exports left out.
    let mut inlined: FxHashSet<ReferenceId> = FxHashSet::default();
    if only.is_none() {
        drop_valueless_exports(program, &imports, analyzer, from, &mut result, &mut inlined);
    }
    if imports.is_empty() {
        return result;
    }

    // Every member chain from an import, outer ones first: `D.N.toFixed`,
    // then `D.N`, which is the enum read.
    let mut found: Vec<Found> = Vec::new();
    let mut visitor = Sites {
        operand: Operand::Other,
        directives_end: None,
        statement_starts: FxHashMap::default(),
        on_read: |expr: &Expression<'_>, operand, after_statement| {
            if let Some((head, path)) = read_path(expr)
                && let Some(reference) = head.reference_id.get()
                && let Some(symbol) = scoping.get_reference(reference).symbol_id()
                && scoping.symbol_scope_id(symbol) == scoping.root_scope_id()
                && scoping.symbol_flags(symbol).is_import()
            {
                found.push(Found {
                    reference,
                    span: expr.span(),
                    operand,
                    after_statement,
                    local: head.name.to_string(),
                    path: path.iter().map(|s| (*s).to_string()).collect(),
                });
            }
            false
        },
    };
    match only {
        Some(class) => visit_printed(&mut visitor, class),
        None => visitor.visit_program(program),
    }
    // A chain that is called (`U.x()`, `new U.x()`, `` U.x`t` ``) is no
    // enum member read: a member's value can't be called. Its file is not
    // read for it. (`D.N.toFixed()` still reads `D.N`, found on its own.)
    let callees = if found.is_empty() { FxHashSet::default() } else { callee_spans(program, only) };

    let mut inlined_locals: FxHashSet<String> = FxHashSet::default();
    let mut members_of: FxHashMap<(String, Vec<String>), Option<EnumMembers>> =
        FxHashMap::default();
    let isolated_modules = std::cell::OnceCell::new();
    for Found { reference, span, operand, after_statement, local, path } in found {
        // Inside a read already inlined.
        if inlined.contains(&reference) || callees.contains(&span) {
            continue;
        }
        let Some(imported) = imports.get(local.as_str()) else { continue };
        // The last name is the member, the rest leads to the enum: `ns.NS.E.K`
        // reads `K` of `NS.E` in the module `ns` names.
        let Some((member, enum_path)) = path.split_last() else { continue };
        let mut export_path: Vec<&str> = Vec::with_capacity(path.len());
        export_path.extend(imported.name);
        export_path.extend(enum_path.iter().map(String::as_str));
        if export_path.is_empty() {
            continue;
        }
        let members = members_of.entry((local.clone(), enum_path.to_vec())).or_insert_with(|| {
            let members = |ambient_only| {
                analyzer.const_enum_members(imported.module, &export_path, from, ambient_only)
            };
            let found = members(false)?;
            if *isolated_modules.get_or_init(|| analyzer.isolated_modules()) {
                return members(true);
            }
            Some(found)
        });
        if let Some(value) = members.as_ref().and_then(|members| members.get(member)) {
            inlined.insert(reference);
            inlined_locals.insert(local.clone());
            result.sites.push(ReadSite { span, value: value.clone(), operand, after_statement });
            let mut name = vec![local];
            name.extend(path.iter().cloned());
            result.reads.insert(name, value.clone());
        }
    }

    if only.is_some() {
        return result;
    }

    // An import with no value use left: dropped when every value use was an
    // inlined read, or when the other file shows no runtime value for it
    // (looked up by [`ImportedEnumReads::drop_valueless`], only where the
    // output could still name it). A constructor parameter type that names
    // it and has a value keeps it: `ctorParameters` (JIT, a `jit: true`
    // class) and the class metadata write `type: P2.T`.
    let param_paths = ctor_param_type_paths(classes);
    for (local, imported) in &imports {
        let Some(symbol) = scoping.get_root_binding((*local).into()) else { continue };
        let value_uses_left = scoping.get_resolved_reference_ids(symbol).iter().any(|id| {
            let reference = scoping.get_reference(*id);
            reference.is_value() && !inlined.contains(id)
        });
        if value_uses_left {
            continue;
        }
        let param_paths: Vec<Vec<String>> = param_paths
            .iter()
            .filter(|path| path[0].as_str() == *local)
            .map(|path| path.iter().map(|name| name.as_str().to_string()).collect())
            .collect();
        if inlined_locals.contains(*local) {
            if param_types_of(&param_paths, imported, analyzer, from) != ParamTypes::Value {
                result.dropped_imports.insert((*local).to_string());
            }
            continue;
        }
        result.valueless.push(ValuelessImport {
            local: (*local).to_string(),
            module: imported.module.to_string(),
            name: imported.name.map(str::to_string),
            param_paths,
        });
    }
    result
}

/// Collect [`ImportedEnumReads::dropped_exports`], and the references to
/// `imports` in them into `dropped`: they no longer keep the import.
#[cfg(feature = "cross_file_elision")]
fn drop_valueless_exports(
    program: &Program<'_>,
    imports: &FxHashMap<&str, Imported<'_>>,
    analyzer: &super::CrossFileAnalyzer,
    from: &std::path::Path,
    result: &mut ImportedEnumReads,
    dropped: &mut FxHashSet<ReferenceId>,
) {
    let mut drop_local = |id: &IdentifierReference<'_>| {
        if let Some(&Imported { module, name: Some(name) }) = imports.get(id.name.as_str())
            && has_no_value(analyzer, module, name, from)
        {
            dropped.extend(id.reference_id.get());
            result.dropped_exports.insert((None, id.name.to_string()));
        }
    };
    for stmt in &program.body {
        match stmt {
            Statement::ExportNamedDeclaration(export) if !export.export_kind.is_type() => {
                for spec in export.specifiers.iter().filter(|spec| !spec.export_kind.is_type()) {
                    if let oxc_ast::ast::ModuleExportName::IdentifierReference(id) = &spec.local {
                        drop_local(id);
                    }
                }
            }
            Statement::ExportDefaultDeclaration(export) => {
                if let ExportDefaultDeclarationKind::Identifier(id) = &export.declaration {
                    drop_local(id);
                }
            }
            _ => {}
        }
    }
    for stmt in &program.body {
        let Statement::ExportFromDeclaration(export) = stmt else { continue };
        let Some(module) = export.source.value.as_str().filter(|_| !export.export_kind.is_type())
        else {
            continue;
        };
        for spec in export.specifiers.iter().filter(|spec| !spec.export_kind.is_type()) {
            let name = spec.local.name();
            if has_no_value(analyzer, module, name.as_str(), from) {
                result.dropped_exports.insert((Some(module.to_string()), name.to_string()));
            }
        }
    }
}

/// The spans of the callees of the calls, `new` expressions and tagged
/// templates in `program`, without their parentheses.
#[cfg(feature = "cross_file_elision")]
fn callee_spans<'a>(program: &Program<'a>, only: Option<&Class<'a>>) -> FxHashSet<Span> {
    #[derive(Default)]
    struct Callees(FxHashSet<Span>);
    impl<'a> Visit<'a> for Callees {
        fn visit_call_expression(&mut self, it: &oxc_ast::ast::CallExpression<'a>) {
            self.0.insert(it.callee.without_parentheses().span());
            oxc_ast_visit::walk::walk_call_expression(self, it);
        }
        fn visit_new_expression(&mut self, it: &oxc_ast::ast::NewExpression<'a>) {
            self.0.insert(it.callee.without_parentheses().span());
            oxc_ast_visit::walk::walk_new_expression(self, it);
        }
        fn visit_tagged_template_expression(
            &mut self,
            it: &oxc_ast::ast::TaggedTemplateExpression<'a>,
        ) {
            self.0.insert(it.tag.without_parentheses().span());
            oxc_ast_visit::walk::walk_tagged_template_expression(self, it);
        }
    }
    let mut callees = Callees::default();
    match only {
        Some(class) => visit_printed(&mut callees, class),
        None => callees.visit_program(program),
    }
    callees.0
}

/// Visits what the definitions of `class` can print of it: its decorators, and
/// the initializers of its fields (`viewChild(TOKEN)`), but no method bodies.
#[cfg(feature = "cross_file_elision")]
fn visit_printed<'a>(visitor: &mut impl Visit<'a>, class: &Class<'a>) {
    visitor.visit_decorators(&class.decorators);
    for element in &class.body.body {
        match element {
            ClassElement::MethodDefinition(method) => {
                visitor.visit_decorators(&method.decorators);
                for param in &method.value.params.items {
                    visitor.visit_decorators(&param.decorators);
                }
            }
            _ => visitor.visit_class_element(element),
        }
    }
}

/// What the constructor parameter types that name an import end at.
#[cfg(feature = "cross_file_elision")]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ParamTypes {
    /// None names it.
    None,
    /// Each is a `const enum`, interface or type alias: the class metadata
    /// and `ctorParameters` write `type: undefined`.
    NoValue,
    /// One has a value, or can't be followed: the output names the import.
    Value,
}

/// The constructor parameter types of the file's `classes`, as names
/// (`["t", "I1"]` for `a: t.I1`, after `T | null` narrowing).
#[cfg(feature = "cross_file_elision")]
fn ctor_param_type_paths<'a>(
    classes: &[crate::util::DeclaredClass<'_, 'a>],
) -> Vec<Vec<oxc_str::Ident<'a>>> {
    let mut paths = Vec::new();
    for site in classes {
        let Some(ctor) = crate::util::find_constructor(site.class) else { continue };
        for param in &ctor.value.params.items {
            paths.extend(
                param
                    .type_annotation
                    .as_ref()
                    .and_then(|annotation| {
                        crate::class_metadata::param_type_reference(&annotation.type_annotation)
                    })
                    .and_then(|type_ref| crate::class_metadata::entity_path(&type_ref.type_name)),
            );
        }
    }
    paths
}

/// [`ParamTypes`] of an import, from the [`ctor_param_type_paths`] that
/// start at it (`a: t.I1`, `t: P2.T`).
#[cfg(feature = "cross_file_elision")]
fn param_types_of(
    param_paths: &[Vec<String>],
    imported: &Imported<'_>,
    analyzer: &super::CrossFileAnalyzer,
    from: &std::path::Path,
) -> ParamTypes {
    let mut found = ParamTypes::None;
    for type_path in param_paths {
        let export_path: Vec<&str> =
            imported.name.into_iter().chain(type_path[1..].iter().map(String::as_str)).collect();
        if export_path.is_empty()
            || matches!(
                analyzer.type_path_end(imported.module, &export_path, from),
                PathEnd::Value | PathEnd::Unknown
            )
        {
            return ParamTypes::Value;
        }
        found = ParamTypes::NoValue;
    }
    found
}
