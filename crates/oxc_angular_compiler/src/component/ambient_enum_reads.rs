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
//!   file's ambient `const enum` (`D.X`, `ns.D.X`, a re-export), whose import
//!   is then dropped: the other module exports no `D` at runtime.
//!
//! The AOT output is edited as text, like TypeScript prints it:
//! `5 /* NS.E.K */`, `(-1 /* D.N */).toFixed()`, `3 - -1 /* D.N */`. The JIT
//! output is rewritten in the AST, and its printer leaves out the comment.

use oxc_allocator::TakeIn;
use oxc_ast::ast::{
    ComputedMemberExpression, Declaration, Expression, IdentifierReference,
    ImportDeclarationSpecifier, ImportOrExportKind, PrivateFieldExpression, Program, Statement,
    StaticMemberExpression, TSEnumDeclaration, TSNamespaceDeclarationBody, UnaryOperator,
};
use oxc_ast_visit::Visit;
use oxc_semantic::Scoping;
use oxc_span::{GetSpan, Span};
use oxc_syntax::constant_value::ConstantValue;
use oxc_syntax::symbol::SymbolId;
use rustc_hash::{FxHashMap, FxHashSet};

/// The member values of a `const enum`, by member name.
pub(crate) type EnumMembers = FxHashMap<String, ConstantValue>;

/// The reads of other files' ambient `const enum`s found in a file (see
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
    /// exports no value for them).
    pub(crate) dropped_imports: FxHashSet<String>,
}

/// A read to inline in the AOT output (see [`inlined_text`]).
#[derive(Debug)]
pub(crate) struct ReadSite {
    pub(crate) span: Span,
    pub(crate) value: ConstantValue,
    /// The read is the object of a member access (`D.N.toFixed()`).
    pub(crate) member_object: bool,
}

/// The text TypeScript writes for the read `site` of `source`:
/// `5 /* D.X */`, `"b" /* E[`B`] */`, `Infinity /* D.H */`. A negative
/// number read as an object is wrapped, `(-1 /* D.N */).toFixed()`, and one
/// right after a `-` gets a space, `3 - -1` (TypeScript writes `--1` for a
/// unary `-D.N`, which does not parse).
pub(crate) fn inlined_text(site: &ReadSite, source: &str) -> String {
    let written = &source[site.span.start as usize..site.span.end as usize];
    let (literal, number) = match &site.value {
        ConstantValue::Number(n) => (crate::output::emitter::format_number_like_js(*n), Some(*n)),
        ConstantValue::String(s) => {
            (crate::output::emitter::escape_string(s.as_str(), false), None)
        }
    };
    // A `*/` in the source would end the comment early.
    let comment = !written.contains("*/");
    let text = if comment { format!("{literal} /* {written} */") } else { literal };
    let negative = number.is_some_and(|n| n < 0.0);
    // Without the comment, `5.toFixed` would read `5.` as the number.
    let bare_digits = !comment && number.is_some_and(f64::is_finite);
    if site.member_object && (negative || bare_digits) {
        return format!("({text})");
    }
    if negative && source[..site.span.start as usize].ends_with('-') {
        return format!(" {text}");
    }
    text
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
#[derive(Default)]
struct AmbientEnums {
    namespaced: FxHashMap<Vec<String>, EnumMembers>,
    global: FxHashMap<Vec<String>, EnumMembers>,
}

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

/// The members of `e` whose value `scoping` (built with enum evaluation)
/// holds.
fn enum_members(e: &TSEnumDeclaration<'_>, scoping: &Scoping) -> EnumMembers {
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
                self.found.insert(symbol, enum_members(it, self.scoping));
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
    /// The unqualified reads to inline (AOT only).
    by_symbol: Option<FxHashMap<SymbolId, EnumMembers>>,
}

impl Resolver<'_> {
    /// The value `expr` reads, when it is one of the reads to inline.
    fn value_of(&self, expr: &Expression<'_>) -> Option<&ConstantValue> {
        let (head, path) = read_path(expr)?;
        let (member, enum_path) = path.split_last()?;
        let symbol = head
            .reference_id
            .get()
            .and_then(|reference| self.scoping.get_reference(reference).symbol_id());
        let Some(symbol) = symbol else {
            // An unbound name: a global a `declare global` block declares.
            let mut name = vec![head.name.to_string()];
            name.extend(enum_path.iter().map(|s| (*s).to_string()));
            return self.enums.global.get(&name)?.get(*member);
        };
        let at_root = self.scoping.symbol_scope_id(symbol) == self.scoping.root_scope_id();
        let flags = self.scoping.symbol_flags(symbol);
        if at_root && flags.is_import() {
            let mut name = vec![head.name.to_string()];
            name.extend(path.iter().map(|s| (*s).to_string()));
            return self.imported?.reads.get(&name);
        }
        // `E.K` of a `declare const enum E`, in any scope.
        if enum_path.is_empty() {
            return self.by_symbol.as_ref()?.get(&symbol)?.get(*member);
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
        let mut name = vec![head.name.to_string()];
        name.extend(enum_path.iter().map(|s| (*s).to_string()));
        self.enums.namespaced.get(&name)?.get(*member)
    }
}

/// The reads of the file's own ambient `const enum`s in `program` (see the
/// module docs), for the AOT output. `scoping` has to be built with enum
/// evaluation.
pub(crate) fn collect_local_reads(program: &Program<'_>, scoping: &Scoping) -> Vec<ReadSite> {
    let by_symbol = ambient_enums_by_symbol(program, scoping);
    let enums = AmbientEnums::collect(program, scoping);
    if by_symbol.is_empty() && enums.namespaced.is_empty() && enums.global.is_empty() {
        return Vec::new();
    }
    let resolver = Resolver { scoping, enums, imported: None, by_symbol: Some(by_symbol) };
    let mut sites = Vec::new();
    let mut visitor = Sites {
        member_object: false,
        on_read: |expr: &Expression<'_>, member_object| {
            let Some(value) = resolver.value_of(expr) else { return false };
            sites.push(ReadSite { span: expr.span(), value: value.clone(), member_object });
            true
        },
    };
    visitor.visit_program(program);
    sites
}

/// Walks a program's expressions, calling `on_read` with each and whether
/// it is the object of a member access. `on_read` returns whether to skip
/// what the expression holds.
struct Sites<F> {
    member_object: bool,
    on_read: F,
}

impl<'a, F: FnMut(&Expression<'a>, bool) -> bool> Visit<'a> for Sites<F> {
    fn visit_expression(&mut self, it: &Expression<'a>) {
        let member_object = std::mem::take(&mut self.member_object);
        if (self.on_read)(it, member_object) {
            return;
        }
        oxc_ast_visit::walk::walk_expression(self, it);
    }

    fn visit_static_member_expression(&mut self, it: &StaticMemberExpression<'a>) {
        self.member_object = true;
        self.visit_expression(&it.object);
    }

    fn visit_computed_member_expression(&mut self, it: &ComputedMemberExpression<'a>) {
        self.member_object = true;
        self.visit_expression(&it.object);
        self.visit_expression(&it.expression);
    }

    fn visit_private_field_expression(&mut self, it: &PrivateFieldExpression<'a>) {
        self.member_object = true;
        self.visit_expression(&it.object);
    }
}

/// Rewrites the reads described in the module docs. Run before the
/// transformer, with the scoping the transformer gets.
pub(crate) struct InlineAmbientEnumReads<'s, 'a> {
    resolver: Resolver<'s>,
    ast: oxc_ast::builder::AstBuilder<'a>,
    pub(crate) changed: bool,
}

impl<'s, 'a> InlineAmbientEnumReads<'s, 'a> {
    pub(crate) fn new(
        program: &Program<'a>,
        scoping: &'s Scoping,
        ast: oxc_ast::builder::AstBuilder<'a>,
        imported: Option<&'s ImportedEnumReads>,
    ) -> Self {
        let enums = AmbientEnums::collect(program, scoping);
        let resolver = Resolver { scoping, enums, imported, by_symbol: None };
        Self { resolver, ast, changed: false }
    }

    /// Whether there is nothing to rewrite.
    pub(crate) fn is_empty(&self) -> bool {
        self.resolver.enums.namespaced.is_empty()
            && self.resolver.enums.global.is_empty()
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

    /// Drop the imports of [`ImportedEnumReads::dropped_imports`]: each
    /// specifier becomes `type`, which the transformer removes.
    pub(crate) fn drop_imports(&self, program: &mut Program<'a>) {
        let Some(imported) = self.resolver.imported else { return };
        if imported.dropped_imports.is_empty() {
            return;
        }
        for stmt in &mut program.body {
            let Statement::ImportDeclaration(import) = stmt else { continue };
            let Some(specifiers) = &mut import.specifiers else { continue };
            let before = specifiers.len();
            specifiers.retain(|spec| match spec {
                ImportDeclarationSpecifier::ImportSpecifier(spec) => {
                    !imported.dropped_imports.contains(spec.local.name.as_str())
                }
                ImportDeclarationSpecifier::ImportDefaultSpecifier(spec) => {
                    !imported.dropped_imports.contains(spec.local.name.as_str())
                }
                ImportDeclarationSpecifier::ImportNamespaceSpecifier(spec) => {
                    !imported.dropped_imports.contains(spec.local.name.as_str())
                }
            });
            // Nothing left: the import goes, like TypeScript's elision.
            if specifiers.is_empty() && before > 0 {
                import.import_kind = ImportOrExportKind::Type;
            }
        }
    }
}

impl<'a> oxc_ast_visit::VisitMut<'a> for InlineAmbientEnumReads<'_, 'a> {
    fn visit_expression(&mut self, it: &mut Expression<'a>) {
        if let Some(value) = self.resolver.value_of(it) {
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
    member_object: bool,
    local: String,
    path: Vec<String>,
}

/// The reads of other files' ambient `const enum`s in `program`, through
/// its imports, with `analyzer` resolving them from `path`, and the imports
/// to drop (see [`ImportedEnumReads::dropped_imports`]): TypeScript elides
/// them, and oxc's JIT output keeps imports otherwise.
#[cfg(feature = "cross_file_elision")]
pub(crate) fn collect_imported_reads(
    program: &Program<'_>,
    scoping: &Scoping,
    analyzer: &super::CrossFileAnalyzer,
    path: &str,
) -> ImportedEnumReads {
    use oxc_syntax::reference::ReferenceId;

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
    if imports.is_empty() {
        return ImportedEnumReads::default();
    }

    // Every member chain from an import, outer ones first: `D.N.toFixed`,
    // then `D.N`, which is the enum read.
    let mut found: Vec<Found> = Vec::new();
    let mut visitor = Sites {
        member_object: false,
        on_read: |expr: &Expression<'_>, member_object| {
            if let Some((head, path)) = read_path(expr)
                && let Some(reference) = head.reference_id.get()
                && let Some(symbol) = scoping.get_reference(reference).symbol_id()
                && scoping.symbol_scope_id(symbol) == scoping.root_scope_id()
                && scoping.symbol_flags(symbol).is_import()
            {
                found.push(Found {
                    reference,
                    span: expr.span(),
                    member_object,
                    local: head.name.to_string(),
                    path: path.iter().map(|s| (*s).to_string()).collect(),
                });
            }
            false
        },
    };
    visitor.visit_program(program);

    let from = std::path::Path::new(path);
    let mut result = ImportedEnumReads::default();
    // The heads of the reads that get inlined.
    let mut inlined: FxHashSet<ReferenceId> = FxHashSet::default();
    let mut inlined_locals: FxHashSet<String> = FxHashSet::default();
    let mut members_of: FxHashMap<(String, Vec<String>), Option<EnumMembers>> =
        FxHashMap::default();
    for Found { reference, span, member_object, local, path } in found {
        // Inside a read already inlined.
        if inlined.contains(&reference) {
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
            analyzer.ambient_const_enum_members(imported.module, &export_path, from)
        });
        if let Some(value) = members.as_ref().and_then(|members| members.get(member)) {
            inlined.insert(reference);
            inlined_locals.insert(local.clone());
            result.sites.push(ReadSite { span, value: value.clone(), member_object });
            let mut name = vec![local];
            name.extend(path.iter().cloned());
            result.reads.insert(name, value.clone());
        }
    }

    // An import with no value use left: dropped when every value use was an
    // inlined read, or when the other file shows no runtime value for it.
    for (local, imported) in &imports {
        let Some(symbol) = scoping.get_root_binding((*local).into()) else { continue };
        let value_uses_left = scoping.get_resolved_reference_ids(symbol).iter().any(|id| {
            let reference = scoping.get_reference(*id);
            reference.is_value() && !inlined.contains(id)
        });
        if value_uses_left {
            continue;
        }
        if inlined_locals.contains(*local) {
            result.dropped_imports.insert((*local).to_string());
            continue;
        }
        let Some(name) = imported.name else { continue };
        let export_path = [name];
        let no_value = match analyzer.type_path_end(imported.module, &export_path, from) {
            super::cross_file_elision::PathEnd::NoValue => true,
            super::cross_file_elision::PathEnd::ConstEnum => {
                analyzer.ambient_const_enum_members(imported.module, &export_path, from).is_some()
            }
            super::cross_file_elision::PathEnd::Unknown => false,
        };
        if no_value {
            result.dropped_imports.insert((*local).to_string());
        }
    }
    result
}
