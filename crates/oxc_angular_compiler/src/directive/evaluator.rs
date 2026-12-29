//! A single-file model of ngtsc's partial evaluator.
//!
//! Decorator metadata such as `inputs:`, `outputs:` and `queries:` is read by
//! ngtsc through its partial evaluator
//! (packages/compiler-cli/src/ngtsc/partial_evaluator), and its diagnostics
//! describe values the way that evaluator resolves them. This module reproduces
//! the parts of it that can be answered from the current file, so the compiled
//! metadata and the diagnostics match ngtsc word for word. Imported bindings
//! can't be seen into and are treated as opaque references; anything computed
//! from one stays a reference to that import (see [`Value::is_import`]).

use std::borrow::Cow;
use std::cell::{Cell, OnceCell, RefCell};
use std::ops::Deref;
use std::rc::Rc;

use oxc_ast::ast::{
    Argument, ArrayExpression, ArrayExpressionElement, ArrowFunctionBody, ArrowFunctionExpression,
    BinaryExpression, BindingPattern, BlockStatement, CallExpression, CatchClause, ChainElement,
    Class, ClassElement, ComputedMemberExpression, ConditionalExpression, Declaration,
    ExportDefaultDeclarationKind, Expression, ForInStatement, ForOfStatement, ForStatement,
    ForStatementInit, ForStatementLeft, FormalParameters, Function, FunctionBody,
    IdentifierReference, ImportDeclarationSpecifier, LogicalExpression, MethodDefinition,
    MethodDefinitionKind, ModuleExportName, ObjectExpression, ObjectProperty, ObjectPropertyKind,
    Program, PropertyKey, Statement, StaticBlock, StaticMemberExpression, Super, SwitchStatement,
    TSCallSignatureDeclaration, TSConditionalType, TSConstructSignatureDeclaration,
    TSConstructorType, TSEnumDeclaration, TSEnumMemberName, TSFunctionType, TSImportType,
    TSImportTypeQualifier, TSInferType, TSInterfaceDeclaration, TSIntersectionType, TSLiteral,
    TSMappedType, TSMethodSignature, TSModuleReference, TSNamespaceDeclaration,
    TSNamespaceDeclarationBody, TSQualifiedName, TSTupleType, TSType, TSTypeAliasDeclaration,
    TSTypeName, TSTypeOperatorOperator, TSTypeParameterDeclaration, TSTypeParameterInstantiation,
    TSTypeQueryExprName, TSTypeReference, TemplateLiteral, ThisExpression, UnaryExpression,
    VariableDeclaration, VariableDeclarationKind,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Scoping;
use oxc_span::{GetSpan, Span};
use oxc_str::{Ident, JSStr};
use oxc_syntax::operator::{BinaryOperator, LogicalOperator, UnaryOperator};
use oxc_syntax::scope::{ScopeFlags, ScopeId};
use rustc_hash::{FxHashMap as HashMap, FxHashSet as HashSet};

pub(crate) mod run_time;
mod trace;
pub(crate) use trace::Tracer;

use super::enclosing::{
    EnclosingBindings, LocalBinding, LocalDeclaration, LocalScope, enclosing_scopes,
};
use crate::class_metadata::LocalDecls;
use crate::diagnostics::{ErrorCode, FatalError};
#[cfg(feature = "cross_file_elision")]
use crate::ng_module::module_with_providers::OutsideCall;
use crate::ng_module::module_with_providers::{has_module_type, typed_module};
use crate::output::emitter::format_number_like_js;
use crate::r3::CORE;
use crate::util::lone_surrogate::{encode_utf16, js_str_to_str};

/// What the metadata being compiled can name in its file: the file's
/// [`Declarations`], from the place where the class is.
#[derive(Default)]
pub(crate) struct FileScope<'a> {
    /// One for all classes of the file: a view of it costs no more than the
    /// names around the class.
    file: Rc<Declarations<'a>>,
    /// The block the metadata being compiled is written in (`None`: the top
    /// level), for a class nested in a function, block or namespace (see
    /// [`Self::nested`]). Its names are in scope where the definitions go.
    home: Option<usize>,
    /// The names of the file's top level that a function, block or namespace
    /// around the class binds too.
    hidden: Rc<HashSet<&'a str>>,
}

impl<'a> Deref for FileScope<'a> {
    type Target = Declarations<'a>;

    fn deref(&self) -> &Self::Target {
        &self.file
    }
}

/// Where a type that the `.d.ts` names has to be exported.
#[derive(Clone, Copy)]
enum ExportedBy {
    /// At its declaration, in the file that is compiled.
    Itself,
    /// By another module, whose top level is exported without `export` too when
    /// `exports_all`.
    #[cfg(feature = "cross_file_elision")]
    Module { exports_all: bool },
}

/// Everything declared at the top level of a file that the evaluator can
/// resolve, and in the namespaces, functions and blocks around its classes.
#[derive(Default)]
pub(crate) struct Declarations<'a> {
    /// `const`/`let`/`var` bindings. The first declaration of a name wins, as
    /// it's TypeScript's value declaration (`var X = ['a']; var X = ['b'];`).
    variables: HashMap<&'a str, Variable<'a>>,
    /// Function declarations: the implementation (the first declaration when
    /// there's none) and how many body-less declarations (overloads,
    /// `declare function`) come with it.
    functions: HashMap<&'a str, (&'a Function<'a>, usize)>,
    /// The first declaration of each function (its first overload, if any),
    /// which is the one ngtsc checks as an input transform.
    first_functions: HashMap<&'a str, &'a Function<'a>>,
    enums: HashMap<&'a str, &'a TSEnumDeclaration<'a>>,
    classes: HashMap<&'a str, &'a Class<'a>>,
    imports: HashMap<&'a str, Import<'a>>,
    /// Names exported from the file (`export ...`, `export { ... }` and
    /// `export default name`).
    exported: HashSet<&'a str>,
    /// Interfaces, type aliases, classes and enums declared in the file, and
    /// whether the first declaration of each is itself marked `export`, and
    /// where it is.
    types: HashMap<&'a str, (bool, Span)>,
    /// Namespaces (`namespace NS {}`, `declare namespace NS {}`, `module NS {}`),
    /// with every declaration of each (TypeScript merges them).
    namespaces: HashMap<&'a str, std::vec::Vec<&'a TSNamespaceDeclaration<'a>>>,
    /// Every declaration of each enum (TypeScript merges them).
    enum_declarations: HashMap<&'a str, std::vec::Vec<&'a TSEnumDeclaration<'a>>>,
    /// Import-equals aliases (`import A = NS.T`, `export import A = NS`,
    /// `import A = require('m')`): what each stands for.
    aliases: HashMap<&'a str, &'a TSModuleReference<'a>>,
    /// Where each top-level function, class and variable is first declared, as
    /// ngtsc's diagnostics point at it: the whole statement (with `export`) for
    /// a function or class, the declarator (`x: T`) for a variable.
    declaration_spans: HashMap<&'a str, Span>,
    /// Namespaces and `import x = ...` aliases: declared in the file, but not
    /// read by the evaluator (their values are dynamic).
    unread: HashSet<&'a str>,
    /// [`Self::has_values`], once it is known.
    has_values: OnceCell<bool>,
    /// The bodies of the file's namespaces (`namespace NS { ... }`, nested
    /// ones included), which ngtsc reads through `typeof NS.X`, and the
    /// functions and blocks around its nested classes.
    blocks: std::vec::Vec<NamespaceBlock<'a>>,
    /// The id of each top-level namespace (see [`NamespaceBlock::namespace`]).
    namespace_ids: HashMap<&'a str, usize>,
    /// The id of the namespace exported as `name` from namespace `n`, by `(n, name)`.
    member_namespaces: HashMap<(usize, &'a str), usize>,
    /// The block each function, class and static method declared in a
    /// namespace is written in, by the address of its node.
    declared_in: HashMap<usize, usize>,
    /// The name of each namespace, by id.
    namespace_names: std::vec::Vec<&'a str>,
    /// The ids of the instantiated namespaces: those that declare a value
    /// (a variable, function, class or enum, or an instantiated namespace),
    /// which makes the namespace a value too. TypeScript gives the others no
    /// value (`M` in `namespace M { type T = 1; }` isn't one).
    instantiated: HashSet<usize>,
}

/// The body of a namespace declaration (`namespace NS { ... }`), or a
/// function or block around a nested class (see [`FileScope::nested`]).
#[derive(Default)]
struct NamespaceBlock<'a> {
    /// The namespace it belongs to. TypeScript merges namespaces declared with
    /// the same name in the same place (`namespace NS {}` twice, or
    /// `namespace A.B {}` and `namespace A { export namespace B {} }`), so
    /// their bodies share the id.
    namespace: usize,
    /// The block it's written in, or `None` at the top level.
    parent: Option<usize>,
    /// Its declarations, collected like the top level's (with `export`ed
    /// names in `exported`).
    scope: Declarations<'a>,
    /// The namespaces declared directly in it, with their ids.
    namespaces: HashMap<&'a str, usize>,
    /// The namespace's name, qualified from the top level (`A.B`).
    name: String,
    span: Span,
    /// The statement that declares it (with `export`), where ngtsc's
    /// diagnostics point.
    statement: Span,
    name_span: Span,
}

/// What `typeof A.B.X` names, for `A.B` a namespace the file declares.
enum Qualified<'a> {
    /// The value `X` declared (and exported) in a namespace block.
    Declared(usize, &'a str),
    /// The (instantiated) namespace `X`, its id, and the block it's in.
    Namespace(&'a str, usize, usize),
    /// Nothing TypeScript can resolve: `X` isn't exported, or doesn't exist.
    Missing,
}

/// Whether an enum `e` declares the member `member`, however its name is
/// written (`A`, `'A'`, `['A']` or `` [`A`] ``).
fn enum_declares_member(e: &TSEnumDeclaration<'_>, member: &str) -> bool {
    e.body.members.iter().any(|m| match &m.id {
        TSEnumMemberName::Identifier(id) => id.name == member,
        TSEnumMemberName::String(s) | TSEnumMemberName::ComputedString(s) => s.value == member,
        TSEnumMemberName::ComputedTemplateString(t) => {
            t.single_quasi().is_some_and(|q| q == member)
        }
    })
}

/// Whether the namespace `ns` declares the enum `path` (`["M", "E"]` for
/// `M.E`, with `M` a namespace in `ns`) with the member `member`.
fn namespace_declares_enum_member(
    ns: &TSNamespaceDeclaration<'_>,
    path: &[&str],
    member: &str,
) -> bool {
    let statements = match &ns.body {
        // `namespace A.B {}`: `B` is the only member of `A`.
        TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => {
            return match path {
                [name, rest @ ..] if !rest.is_empty() && inner.id.name == *name => {
                    namespace_declares_enum_member(inner, rest, member)
                }
                _ => false,
            };
        }
        TSNamespaceDeclarationBody::TSModuleBlock(block) => &block.body,
    };
    statements.iter().any(|statement| {
        let decl = match statement {
            Statement::ExportDeclaration(export) => Some(&export.declaration),
            _ => statement.as_declaration(),
        };
        match (decl, path) {
            (Some(Declaration::TSEnumDeclaration(e)), [name]) => {
                e.id.name == *name && enum_declares_member(e, member)
            }
            (Some(Declaration::TSNamespaceDeclaration(inner)), [name, rest @ ..])
                if !rest.is_empty() && inner.id.name == *name =>
            {
                namespace_declares_enum_member(inner.as_ref(), rest, member)
            }
            _ => false,
        }
    })
}

/// What an import-equals alias stands for (see [`FileScope::alias`]).
pub(crate) enum AliasTarget<'a> {
    /// `import A = require('m')`: the module `m`.
    Module(&'a str),
    /// `import A = NS.T`: the entity's parts, head first (`["NS", "T"]`).
    Entity(std::vec::Vec<&'a str>),
}

impl<'a> AliasTarget<'a> {
    fn of(reference: &'a TSModuleReference<'a>) -> Option<Self> {
        fn parts<'a>(name: &'a TSTypeName<'a>, out: &mut std::vec::Vec<&'a str>) -> Option<()> {
            match name {
                TSTypeName::IdentifierReference(id) => out.push(id.name.as_str()),
                TSTypeName::QualifiedName(q) => {
                    parts(&q.left, out)?;
                    out.push(q.right.name.as_str());
                }
                TSTypeName::ThisExpression(_) => return None,
            }
            Some(())
        }
        Some(match reference {
            TSModuleReference::ExternalModuleReference(m) => {
                AliasTarget::Module(m.expression.value.as_str()?)
            }
            TSModuleReference::IdentifierReference(id) => {
                AliasTarget::Entity(std::vec![id.name.as_str()])
            }
            TSModuleReference::QualifiedName(q) => {
                let mut out = std::vec::Vec::new();
                parts(&q.left, &mut out)?;
                out.push(q.right.name.as_str());
                AliasTarget::Entity(out)
            }
        })
    }
}

/// A declaration directly in a namespace, as far as names resolve through it.
enum NamespaceMember<'a> {
    Namespace(&'a TSNamespaceDeclaration<'a>),
    Alias(&'a TSModuleReference<'a>),
    Other,
}

/// The declarations directly in the namespace `ns`, by name.
fn namespace_members<'a>(
    ns: &'a TSNamespaceDeclaration<'a>,
) -> std::vec::Vec<(&'a str, NamespaceMember<'a>)> {
    let statements = match &ns.body {
        // `namespace A.B {}`: `B` is the only member of `A`.
        TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => {
            return std::vec![(inner.id.name.as_str(), NamespaceMember::Namespace(inner))];
        }
        TSNamespaceDeclarationBody::TSModuleBlock(block) => &block.body,
    };
    let mut members = std::vec::Vec::new();
    for statement in statements {
        let decl = match statement {
            Statement::ExportDeclaration(export) => &export.declaration,
            _ => match statement.as_declaration() {
                Some(decl) => decl,
                None => continue,
            },
        };
        match decl {
            Declaration::TSNamespaceDeclaration(inner) => {
                members.push((inner.id.name.as_str(), NamespaceMember::Namespace(inner)));
            }
            Declaration::TSImportEqualsDeclaration(alias) => {
                members.push((
                    alias.id.name.as_str(),
                    NamespaceMember::Alias(&alias.module_reference),
                ));
            }
            Declaration::VariableDeclaration(vars) => {
                for var in &vars.declarations {
                    let mut bindings = std::vec::Vec::new();
                    collect_bindings(&var.id, &mut std::vec::Vec::new(), &mut bindings);
                    members
                        .extend(bindings.into_iter().map(|(id, _)| (id, NamespaceMember::Other)));
                }
            }
            Declaration::FunctionDeclaration(f) => {
                members.extend(f.id.as_ref().map(|id| (id.name.as_str(), NamespaceMember::Other)));
            }
            Declaration::ClassDeclaration(c) => {
                members.extend(c.id.as_ref().map(|id| (id.name.as_str(), NamespaceMember::Other)));
            }
            Declaration::TSEnumDeclaration(e) => {
                members.push((e.id.name.as_str(), NamespaceMember::Other));
            }
            Declaration::TSInterfaceDeclaration(i) => {
                members.push((i.id.name.as_str(), NamespaceMember::Other));
            }
            Declaration::TSTypeAliasDeclaration(t) => {
                members.push((t.id.name.as_str(), NamespaceMember::Other));
            }
            _ => {}
        }
    }
    members
}

/// A top-level variable binding.
enum Variable<'a> {
    /// A name bound by a declaration with an initializer, and the path to it
    /// when it's destructured (`const { a: [x] } = init` binds `x` at `a`, `0`).
    Init(&'a Expression<'a>, std::vec::Vec<PathKey<'a>>),
    /// `declare const X: T`: evaluated from its type when that's a literal.
    Declared(Option<&'a TSType<'a>>),
    /// `let x;`: `undefined`.
    Uninitialized,
    /// A name ngtsc finds no value for (in a destructured parameter).
    Unknown,
}

/// A step into a destructured initializer, as ngtsc's `visitBindingElement` reads it.
#[derive(Clone, Copy)]
enum PathKey<'a> {
    Index(usize),
    Key(&'a str),
    /// A key ngtsc doesn't follow (a string literal or computed property name).
    Unknown,
}

/// An import binding: the module it comes from and, unless it's a namespace
/// import, the name it's exported under.
#[derive(Clone, Copy)]
pub(crate) struct Import<'a> {
    pub module: &'a str,
    pub imported: Option<&'a str>,
}

impl<'a> FileScope<'a> {
    pub(crate) fn collect(program: &'a Program<'a>) -> Self {
        Self { file: Rc::new(Declarations::collect(program)), ..Self::default() }
    }

    /// The scope of each of `classes`, given by its span and the scope it's
    /// declared in: classes nested in functions, blocks and namespaces, whose
    /// names resolve from there.
    pub(crate) fn nested(
        program: &'a Program<'a>,
        classes: &[(Span, ScopeId)],
        scoping: &'a Scoping,
    ) -> std::vec::Vec<Self> {
        let bindings = EnclosingBindings::collect(program);
        let mut file = Declarations::collect(program);
        // The block the names in each function or block resolve from.
        let mut blocks: HashMap<ScopeId, Option<usize>> = HashMap::default();
        let homes: std::vec::Vec<_> = classes
            .iter()
            .map(|&(class, scope)| {
                let mut added = std::vec::Vec::new();
                let around = enclosing_scopes(scope, scoping).find_map(|id| {
                    let block = blocks.get(&id).copied();
                    if block.is_none() {
                        added.push(id);
                    }
                    block
                });
                let mut home = around.unwrap_or_else(|| file.block_at(class));
                for id in added.into_iter().rev() {
                    if let Some(scope) = bindings.scope(id, scoping) {
                        home = Some(file.nest(scope, home));
                    }
                    blocks.insert(id, home);
                }
                home
            })
            .collect();
        let hidden = file.hidden_names(scoping);
        let file = Rc::new(file);
        homes
            .into_iter()
            .map(|home| Self {
                file: Rc::clone(&file),
                home,
                hidden: home.map(|block| Rc::clone(&hidden[block])).unwrap_or_default(),
            })
            .collect()
    }

    /// The blocks around the class being compiled, innermost first.
    fn home_chain(&self) -> impl Iterator<Item = &NamespaceBlock<'a>> {
        std::iter::successors(self.home.map(|b| &self.blocks[b]), |block| {
            block.parent.map(|b| &self.blocks[b])
        })
    }

    /// Whether the class being compiled is nested in a function, block or
    /// namespace whose names are known here.
    pub(crate) fn is_nested(&self) -> bool {
        self.home.is_some()
    }

    /// The names of the file's top level that something around the class being
    /// compiled binds too, so they aren't the file's there.
    pub(crate) fn hidden(&self) -> &HashSet<&'a str> {
        &self.hidden
    }

    /// Whether a variable with an initializer called `name` is around the class
    /// being compiled.
    pub(crate) fn is_home_variable(&self, name: &str) -> bool {
        self.home_chain()
            .any(|block| matches!(block.scope.variables.get(name), Some(Variable::Init(..))))
    }

    /// The block whose declaration `name` refers to where the metadata being
    /// compiled is written (`None`: the top level).
    fn home_block(&self, name: &str) -> Option<usize> {
        self.home.and_then(|home| self.declaring_block(home, name))
    }

    /// Whether a namespace around `span` declares the value `name`, in the body
    /// `span` is in or as an export of another one.
    pub(crate) fn is_exported_around(&self, span: Span, name: &str) -> bool {
        self.declaration_around(span, name).is_some()
    }

    /// Where a namespace around `span` declares the value `name` (see
    /// [`Self::is_exported_around`]).
    pub(crate) fn declaration_around(&self, span: Span, name: &str) -> Option<Span> {
        let block = self.declaring_block(self.block_at(span)?, name)?;
        Some(self.blocks[block].scope.declaration_spans.get(name).copied().unwrap_or_default())
    }

    /// Where the type `name` is declared in the functions, blocks and
    /// namespaces around the class being compiled.
    pub(crate) fn home_type(&self, name: &str) -> Option<Span> {
        self.home_chain().find_map(|block| block.scope.types.get(name)).map(|(_, span)| *span)
    }

    /// The type and value declarations the class being compiled sees: those of
    /// the `file`, with those around the class before them.
    pub(crate) fn home_decls(&self, file: Rc<LocalDecls<'a>>) -> LocalDecls<'a> {
        let mut decls = LocalDecls::inside(file);
        let blocks: std::vec::Vec<_> = self.home_chain().collect();
        for block in blocks.into_iter().rev() {
            // A namespace's name is its path from the top level.
            if !block.name.is_empty() {
                decls.enter_namespace(block.name.rsplit('.').next().unwrap_or(&block.name));
                continue;
            }
            let scope = &block.scope;
            let values = (scope.variables.keys())
                .chain(scope.functions.keys())
                .chain(scope.classes.keys())
                .chain(scope.enums.keys())
                .copied();
            let const_enums = scope
                .enum_declarations
                .iter()
                .filter(|(_, decls)| decls.iter().any(|e| e.r#const))
                .map(|(name, _)| *name);
            decls.shadow(LocalDecls::of_names(scope.types.keys().copied(), values, const_enums));
        }
        decls
    }

    /// Whether `function` is the function declaration that `name` is in scope
    /// for where the metadata is compiled, rather than a static method.
    pub(crate) fn is_named_function(&self, name: &str, function: &Function<'_>) -> bool {
        self.declarations(self.home_block(name)).is_top_level_function(name, function)
    }

    /// The import `name` is bound by, unless something around the class being
    /// compiled shadows it.
    pub(crate) fn import(&self, name: &str) -> Option<Import<'a>> {
        self.imports.get(name).filter(|_| !self.hidden.contains(name)).copied()
    }

    /// Whether the file imports `name` from `@angular/core`, or all of it as a namespace.
    pub(crate) fn imports_from_core(&self, name: &str) -> bool {
        self.imports.values().any(|import| {
            import.module == crate::r3::CORE && import.imported.is_none_or(|import| import == name)
        })
    }

    /// Whether `expr`, written in the metadata, names an import itself: the
    /// binding (`X`), a member of a namespace import (`ns.X`), or a variable
    /// initialized with one (`const R = X`). ngtsc resolves those to a
    /// `Reference`, not to the `DynamicValue` of a value computed from an import
    /// (`X.y`, `f()`).
    pub(crate) fn names_import(&self, expr: &Expression<'_>) -> bool {
        let mut expr = expr.get_inner_expression();
        let mut block = self.home;
        let import = |block: Option<usize>, name: &str| {
            let declared = block.and_then(|from| self.declaring_block(from, name));
            if declared.is_some() { None } else { self.imports.get(name) }
        };
        // A chain of variables, each initialized with the next.
        for _ in 0..64 {
            match expr {
                Expression::Identifier(id) => {
                    if let Some(import) = import(block, &id.name) {
                        // A namespace import itself is the module, not a reference.
                        return import.imported.is_some();
                    }
                    block = block.and_then(|from| self.declaring_block(from, &id.name));
                    let Some(init) = self.declarations(block).own_initializer(&id.name) else {
                        return false;
                    };
                    expr = init.get_inner_expression();
                }
                Expression::StaticMemberExpression(m) => {
                    return matches!(m.object.get_inner_expression(), Expression::Identifier(ns)
                        if import(block, &ns.name).is_some_and(|import| import.imported.is_none()));
                }
                _ => return false,
            }
        }
        false
    }

    /// Whether `expr`, written in the metadata, names a variable, function or enum of the file, or
    /// a member of a class of it.
    pub(crate) fn names_value(&self, expr: &Expression<'a>) -> bool {
        struct Names<'s, 'a>(&'s FileScope<'a>, bool);
        impl<'a> Visit<'a> for Names<'_, 'a> {
            fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
                let declared = self.0.declarations(self.0.home_block(&id.name));
                let name = id.name.as_str();
                self.1 |= declared.variables.contains_key(name)
                    || declared.functions.contains_key(name)
                    || declared.enums.contains_key(name)
                    || declared.aliases.contains_key(name);
            }

            fn visit_static_member_expression(&mut self, member: &StaticMemberExpression<'a>) {
                self.1 |= matches!(&member.object, Expression::Identifier(id)
                    if self.0.declarations(self.0.home_block(&id.name))
                        .classes.contains_key(id.name.as_str()));
                walk::walk_static_member_expression(self, member);
            }
        }
        let mut names = Names(self, false);
        if self.has_values() {
            names.visit_expression(expr);
        }
        names.1
    }

    /// [`Self::own_initializer`] of the variable `name` refers to where the
    /// metadata is written.
    pub(crate) fn initializer(&self, name: &str) -> Option<&'a Expression<'a>> {
        self.declarations(self.home_block(name)).own_initializer(name)
    }

    /// Has `visitor` read what `name`, written in the metadata, stands for: the initializer of a
    /// variable, the body of a function, or `member` of a class.
    pub(crate) fn visit_declaration(
        &self,
        name: &str,
        member: Option<&str>,
        visitor: &mut impl Visit<'a>,
    ) {
        let declarations = self.declarations(self.home_block(name));
        if let Some(init) = declarations.own_initializer(name) {
            visitor.visit_expression(init);
        } else if let Some((function, _)) = declarations.functions.get(name) {
            if let Some(body) = &function.body {
                visitor.visit_function_body(body);
            }
        } else if let (Some(class), Some(member)) = (declarations.classes.get(name), member) {
            let is_member = |element: &&ClassElement<'a>| {
                element.r#static()
                    && element
                        .property_key()
                        .and_then(PropertyKey::static_name)
                        .is_some_and(|key| key == member)
            };
            class.body.body.iter().filter(is_member).for_each(|e| visitor.visit_class_element(e));
        }
    }

    /// The qualified name of the namespace `expr` is written in, when it uses
    /// that namespace's declarations (or an enclosing one's), which don't
    /// resolve at the top level.
    pub(crate) fn namespace_used_by(&self, expr: &Expression<'a>) -> Option<&str> {
        let block = self.block_at(expr.span())?;
        let frame = Frame::at(Some(block));
        let mut uses = UsesFrame::new(&frame, self);
        uses.visit_expression(expr);
        uses.found.then(|| self.blocks[block].name.as_str())
    }
}

impl<'a> Declarations<'a> {
    /// Whether the file declares more than classes without static members.
    fn has_values(&self) -> bool {
        *self.has_values.get_or_init(|| {
            !(self.variables.is_empty()
                && self.functions.is_empty()
                && self.enums.is_empty()
                && self.aliases.is_empty()
                && self.blocks.is_empty())
                || self
                    .classes
                    .values()
                    .any(|class| class.body.body.iter().any(ClassElement::r#static))
        })
    }

    fn collect(program: &'a Program<'a>) -> Self {
        let mut scope = Self::default();
        for stmt in &program.body {
            match stmt {
                Statement::ImportDeclaration(import) => {
                    let Some(module) = import.source.value.as_str() else { continue };
                    for spec in import.specifiers.iter().flatten() {
                        let (local, imported) = match spec {
                            ImportDeclarationSpecifier::ImportSpecifier(s) => {
                                let imported = match &s.imported {
                                    ModuleExportName::IdentifierName(n) => n.name.as_str(),
                                    ModuleExportName::IdentifierReference(n) => n.name.as_str(),
                                    ModuleExportName::StringLiteral(n) => match n.value.as_str() {
                                        Some(name) => name,
                                        None => continue,
                                    },
                                };
                                (s.local.name.as_str(), Some(imported))
                            }
                            ImportDeclarationSpecifier::ImportDefaultSpecifier(s) => {
                                (s.local.name.as_str(), Some("default"))
                            }
                            ImportDeclarationSpecifier::ImportNamespaceSpecifier(s) => {
                                (s.local.name.as_str(), None)
                            }
                        };
                        scope.imports.insert(local, Import { module, imported });
                    }
                }
                Statement::ExportDeclaration(export) => {
                    scope.declaration(&export.declaration, true, export.span);
                }
                Statement::ExportNamedDeclaration(export) => {
                    for spec in &export.specifiers {
                        if let ModuleExportName::IdentifierReference(local) = &spec.local {
                            scope.exported.insert(local.name.as_str());
                        }
                    }
                }
                Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                    ExportDefaultDeclarationKind::ClassDeclaration(class) => {
                        scope.class(class, true, export.span);
                    }
                    ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                        scope.function(function, true, export.span);
                    }
                    ExportDefaultDeclarationKind::TSInterfaceDeclaration(i) => {
                        scope.types.entry(i.id.name.as_str()).or_insert((true, export.span));
                    }
                    ExportDefaultDeclarationKind::Identifier(id) => {
                        scope.exported.insert(id.name.as_str());
                    }
                    _ => {}
                },
                _ => match stmt.as_declaration() {
                    Some(decl) => scope.declaration(decl, false, decl.span()),
                    None => HoistedVars(&mut scope).visit_statement(stmt),
                },
            }
        }
        for stmt in &program.body {
            let (decl, exported) = match stmt {
                Statement::ExportDeclaration(export) => (&export.declaration, true),
                _ => match stmt.as_declaration() {
                    Some(decl) => (decl, false),
                    None => continue,
                },
            };
            match decl {
                Declaration::TSNamespaceDeclaration(ns) => {
                    scope.unread.insert(ns.id.name.as_str());
                    scope.namespace(ns, None, exported, false, stmt.span());
                }
                Declaration::TSImportEqualsDeclaration(alias) => {
                    scope.unread.insert(alias.id.name.as_str());
                }
                _ => {}
            }
        }
        scope.mark_instantiated();
        scope
    }

    /// Collects the namespace `ns`, declared in `parent` (`None`: at the top
    /// level) by `statement`, and in an ambient context (`declare namespace`)
    /// if `ambient`.
    fn namespace(
        &mut self,
        ns: &'a TSNamespaceDeclaration<'a>,
        parent: Option<usize>,
        exported: bool,
        ambient: bool,
        statement: Span,
    ) {
        let name = ns.id.name.as_str();
        // Every declaration in an ambient namespace is exported, with or
        // without `export` (TypeScript's `ExportContext`).
        let ambient = ambient || ns.declare;
        // Top-level namespaces merge by name, exported ones by the namespace
        // they're a member of, and others only within their block.
        let next = self.namespace_names.len();
        let id = match parent {
            None => *self.namespace_ids.entry(name).or_insert(next),
            Some(p) if exported => {
                let key = (self.blocks[p].namespace, name);
                *self.member_namespaces.entry(key).or_insert(next)
            }
            Some(p) => self.blocks[p].namespaces.get(name).copied().unwrap_or(next),
        };
        if id == next {
            self.namespace_names.push(name);
        }
        let qualified = match parent {
            Some(p) => format!("{}.{name}", self.blocks[p].name),
            None => name.to_string(),
        };
        if let Some(p) = parent {
            self.blocks[p].namespaces.insert(name, id);
            if exported {
                self.blocks[p].scope.exported.insert(name);
            }
        }
        let index = self.blocks.len();
        self.blocks.push(NamespaceBlock {
            namespace: id,
            parent,
            name: qualified,
            span: ns.span,
            statement,
            name_span: ns.id.span,
            ..NamespaceBlock::default()
        });
        let statements = match &ns.body {
            // `namespace A.B {}`: `B` is an exported member of `A`.
            TSNamespaceDeclarationBody::TSNamespaceDeclaration(inner) => {
                self.namespace(inner, Some(index), true, ambient, inner.span);
                return;
            }
            TSNamespaceDeclarationBody::TSModuleBlock(block) => &block.body,
        };
        let mut scope = Declarations::default();
        let mut nested = std::vec::Vec::new();
        for stmt in statements {
            let (decl, exported, span) = match stmt {
                Statement::ExportDeclaration(export) => (&export.declaration, true, export.span),
                _ => match stmt.as_declaration() {
                    Some(decl) => (decl, false, decl.span()),
                    None => {
                        HoistedVars(&mut scope).visit_statement(stmt);
                        continue;
                    }
                },
            };
            scope.declaration(decl, exported, span);
            // Without `export` it isn't statically exported for ngtsc (see
            // `UnexportedType`), but still visible outside the namespace.
            let exported = exported || ambient;
            if exported {
                scope.exported.extend(value_names(decl));
            }
            match decl {
                Declaration::FunctionDeclaration(f) => {
                    self.declared_in.insert(std::ptr::from_ref::<Function>(f) as usize, index);
                }
                Declaration::ClassDeclaration(class) => self.declare_class_in(class, index),
                Declaration::TSNamespaceDeclaration(inner) => {
                    nested.push((&**inner, exported, span));
                }
                _ => {}
            }
        }
        self.blocks[index].scope = scope;
        for (inner, exported, span) in nested {
            self.namespace(inner, Some(index), exported, ambient, span);
        }
    }

    /// Adds a function or block around a class, itself in the block `parent`,
    /// and gives its index.
    fn nest(&mut self, around: LocalScope<'a>, parent: Option<usize>) -> usize {
        let index = self.blocks.len();
        let mut scope = Declarations::default();
        for LocalBinding { name, declaration, span } in around.bindings {
            let variable = match declaration {
                LocalDeclaration::Variable(var) => {
                    let mut names = std::vec::Vec::new();
                    collect_bindings(&var.id, &mut std::vec::Vec::new(), &mut names);
                    let path = names.into_iter().find(|(id, _)| *id == name);
                    match (&var.init, path) {
                        (Some(init), Some((_, path))) => Variable::Init(init, path),
                        (None, Some((_, path))) if path.is_empty() => Variable::Uninitialized,
                        _ => Variable::Unknown,
                    }
                }
                LocalDeclaration::Parameter => Variable::Declared(None),
                LocalDeclaration::Caught => Variable::Uninitialized,
                LocalDeclaration::Unknown => Variable::Unknown,
                LocalDeclaration::Function(function) => {
                    self.declared_in
                        .insert(std::ptr::from_ref::<Function>(function) as usize, index);
                    scope.function(function, false, span);
                    continue;
                }
                LocalDeclaration::Class(class) => {
                    self.declare_class_in(class, index);
                    scope.class(class, false, span);
                    continue;
                }
                LocalDeclaration::Enum(e) => {
                    scope.enums.entry(name).or_insert(e);
                    scope.enum_declarations.entry(name).or_default().push(e);
                    scope.types.entry(name).or_insert((false, span));
                    continue;
                }
                LocalDeclaration::Type => {
                    scope.types.entry(name).or_insert((false, span));
                    continue;
                }
                // ngtsc never asks for a type parameter to be exported.
                LocalDeclaration::TypeParameter => {
                    scope.types.entry(name).or_insert((true, span));
                    continue;
                }
            };
            scope.variables.entry(name).or_insert(variable);
            scope.declaration_spans.entry(name).or_insert(span);
        }
        // An id no namespace has.
        let namespace = self.namespace_names.len();
        self.namespace_names.push("");
        self.blocks.push(NamespaceBlock {
            namespace,
            parent,
            scope,
            span: around.span,
            ..NamespaceBlock::default()
        });
        index
    }

    /// The names of the file's top level that each block, or one around it,
    /// binds too.
    fn hidden_names(&self, scoping: &Scoping) -> std::vec::Vec<Rc<HashSet<&'a str>>> {
        let hides = |name: &&'a str| scoping.get_root_binding(Ident::from(*name)).is_some();
        // What each namespace exports is in scope in all its bodies.
        let mut exported: HashMap<usize, std::vec::Vec<&'a str>> = HashMap::default();
        for (index, block) in self.blocks.iter().enumerate() {
            let names = block.scope.exported.iter().copied().filter(hides);
            let names = names.filter(|name| self.block_declares(index, name));
            exported.entry(block.namespace).or_default().extend(names);
        }
        let none = Rc::default();
        let mut hidden: std::vec::Vec<Rc<HashSet<&'a str>>> =
            std::vec::Vec::with_capacity(self.blocks.len());
        for block in &self.blocks {
            // A block comes after the one it's in.
            let around = block.parent.map_or(&none, |parent| &hidden[parent]);
            let scope = &block.scope;
            let names: std::vec::Vec<_> = (scope.types.keys())
                .chain(scope.variables.keys())
                .chain(scope.functions.keys())
                .chain(scope.aliases.keys())
                .chain(block.namespaces.keys())
                .copied()
                .filter(hides)
                .chain(exported[&block.namespace].iter().copied())
                .collect();
            hidden.push(if names.is_empty() {
                Rc::clone(around)
            } else {
                Rc::new(around.iter().copied().chain(names).collect())
            });
        }
        hidden
    }

    /// Records that `class` and its static methods are declared in `block`.
    fn declare_class_in(&mut self, class: &Class<'_>, block: usize) {
        self.declared_in.insert(std::ptr::from_ref::<Class>(class) as usize, block);
        for element in &class.body.body {
            if let ClassElement::MethodDefinition(m) = element {
                let method = std::ptr::from_ref::<Function>(&m.value) as usize;
                self.declared_in.insert(method, block);
            }
        }
    }

    /// Marks the namespaces that declare a value as instantiated (see
    /// [`Self::instantiated`]), once they're all collected.
    fn mark_instantiated(&mut self) {
        loop {
            let before = self.instantiated.len();
            for b in 0..self.blocks.len() {
                if self.block_has_values(b) {
                    self.instantiated.insert(self.blocks[b].namespace);
                }
            }
            if self.instantiated.len() == before {
                break;
            }
        }
    }

    /// Whether the namespace block `b` declares a value: a variable,
    /// function, class or enum, or an instantiated namespace.
    fn block_has_values(&self, b: usize) -> bool {
        let block = &self.blocks[b];
        let scope = &block.scope;
        !scope.variables.is_empty()
            || !scope.functions.is_empty()
            || !scope.classes.is_empty()
            || !scope.enums.is_empty()
            || block.namespaces.values().any(|id| self.instantiated.contains(id))
    }

    /// A reference to the (instantiated) namespace `name` with the id `id`,
    /// which ngtsc points at the first declaration of it that declares a value.
    fn namespace_reference<'v>(&self, name: &str, id: usize) -> Value<'v> {
        let (node, name_node) = (0..self.blocks.len())
            .find(|&b| self.blocks[b].namespace == id && self.block_has_values(b))
            .map_or_else(Default::default, |b| {
                (self.blocks[b].statement, self.blocks[b].name_span)
            });
        Value::Reference { name: name.into(), kind: RefKind::Namespace(node, name_node) }
    }

    /// The innermost namespace block whose declaration contains `span`.
    fn block_at(&self, span: Span) -> Option<usize> {
        (0..self.blocks.len())
            .filter(|&b| self.blocks[b].span.contains_inclusive(span))
            .min_by_key(|&b| self.blocks[b].span.size())
    }

    /// For a type named `name` in the namespace block `block` (`None`: at the
    /// top level), the declaration it resolves to when ngtsc's
    /// `isStaticallyExported` doesn't hold for it (see
    /// [`Self::type_is_exported`]): in a namespace, when it isn't marked
    /// `export`. `None` too for a name the file doesn't declare as a type.
    ///
    /// [`ExportedBy::Module`]: when the module doesn't export it under any
    /// name (`findExportedNameOfNode`).
    fn unexported_type(
        &self,
        block: Option<usize>,
        name: &str,
        exported_by: ExportedBy,
    ) -> Option<Span> {
        let mut current = block;
        while let Some(b) = current {
            let namespace = self.blocks[b].namespace;
            if let Some((exported, declaration)) = self.blocks[b].scope.types.get(name) {
                let is_exported = *exported && matches!(exported_by, ExportedBy::Itself);
                return (!is_exported).then_some(*declaration);
            }
            // Exported from another body of the namespace.
            if self.blocks.iter().any(|o| {
                o.namespace == namespace
                    && o.scope.types.get(name).is_some_and(|(exported, _)| *exported)
            }) {
                return None;
            }
            current = self.blocks[b].parent;
        }
        let (_, declaration) = self.types.get(name)?;
        let is_exported = match exported_by {
            ExportedBy::Itself => self.type_is_exported(name) == Some(true),
            #[cfg(feature = "cross_file_elision")]
            ExportedBy::Module { exports_all } => exports_all || self.exported.contains(name),
        };
        (!is_exported).then_some(*declaration)
    }

    /// The declarations of the scope (a namespace block or the top level) the
    /// function, static method or class `node` is declared in.
    fn scope_of<T>(&self, node: &T) -> &Declarations<'a> {
        self.declarations(self.block_of(node))
    }

    /// Whether the namespace block `b` itself declares the value `name`: a
    /// variable, function, class, enum, import-equals alias or instantiated
    /// namespace.
    fn block_declares(&self, b: usize, name: &str) -> bool {
        let block = &self.blocks[b];
        block.namespaces.get(name).is_some_and(|id| self.instantiated.contains(id))
            || block.scope.aliases.contains_key(name)
            || block.scope.variables.contains_key(name)
            || block.scope.functions.contains_key(name)
            || block.scope.enums.contains_key(name)
            || block.scope.classes.contains_key(name)
    }

    /// A block of the namespace `namespace` that exports the value or namespace `name`.
    fn exporting_block(&self, namespace: usize, name: &str) -> Option<usize> {
        (0..self.blocks.len()).find(|&b| {
            self.blocks[b].namespace == namespace
                && self.blocks[b].scope.exported.contains(name)
                && self.block_declares(b, name)
        })
    }

    /// The namespace block whose declaration `name` refers to inside block
    /// `from`: the block's own, one its namespace exports from another of its
    /// bodies, or the same for each enclosing block. `None` when the name is
    /// resolved at the top level.
    fn declaring_block(&self, from: usize, name: &str) -> Option<usize> {
        let mut current = Some(from);
        while let Some(b) = current {
            if self.block_declares(b, name) {
                return Some(b);
            }
            if let Some(other) = self.exporting_block(self.blocks[b].namespace, name) {
                return Some(other);
            }
            current = self.blocks[b].parent;
        }
        None
    }

    /// The id of the namespace `name` names in `from` (`None`: the top level),
    /// as the head of a qualified name: a namespace, or an import-equals alias
    /// of one, declared there or in an enclosing block. `None` when `name` is
    /// something else.
    fn namespace_of(&self, from: Option<usize>, name: &str, depth: u16) -> Option<usize> {
        if depth > MAX_ALIASES {
            return None;
        }
        let mut current = from;
        while let Some(b) = current {
            let block = &self.blocks[b];
            if let Some(id) = block.namespaces.get(name) {
                return Some(*id);
            }
            if let Some(reference) = block.scope.aliases.get(name) {
                return self.alias_namespace(Some(b), reference, depth + 1);
            }
            if self.block_declares(b, name) {
                return None;
            }
            if let Some(id) = self.member_namespaces.get(&(block.namespace, name)) {
                return Some(*id);
            }
            if let Some(other) = self.exporting_block(block.namespace, name) {
                let reference = self.blocks[other].scope.aliases.get(name)?;
                return self.alias_namespace(Some(other), reference, depth + 1);
            }
            current = block.parent;
        }
        if let Some(id) = self.namespace_ids.get(name) {
            return Some(*id);
        }
        let reference = self.aliases.get(name)?;
        self.alias_namespace(None, reference, depth + 1)
    }

    /// The id of the namespace an import-equals alias declared in `block`
    /// stands for, if it's one.
    fn alias_namespace(
        &self,
        block: Option<usize>,
        reference: &TSModuleReference<'_>,
        depth: u16,
    ) -> Option<usize> {
        let parts = match reference {
            TSModuleReference::IdentifierReference(id) => std::vec![id.name.as_str()],
            TSModuleReference::QualifiedName(q) => qualified_parts(q)?,
            TSModuleReference::ExternalModuleReference(_) => return None,
        };
        let mut id = self.namespace_of(block, parts[0], depth)?;
        for part in &parts[1..] {
            id = *self.member_namespaces.get(&(id, *part))?;
        }
        Some(id)
    }

    /// Whether `name` is an import in `block`, or an alias like `import x = ns.y`.
    fn names_alias(&self, block: Option<usize>, name: &str) -> bool {
        let block = block.and_then(|from| self.declaring_block(from, name));
        self.declarations(block).aliases.contains_key(name)
            || block.is_none() && self.imports.contains_key(name)
    }

    /// Whether the import-equals alias `reference`, written in `block`, leads back to itself through
    /// others: `import A = B; import B = A.C;`.
    #[cold]
    fn is_circular_alias(
        &self,
        block: Option<usize>,
        reference: &'a TSModuleReference<'a>,
    ) -> bool {
        let mut seen = HashSet::default();
        let mut next = Some((block, reference));
        while let Some((block, reference)) = next {
            if !seen.insert(std::ptr::from_ref(reference)) {
                return true;
            }
            let parts = match reference {
                TSModuleReference::IdentifierReference(id) => Some(vec![id.name.as_str()]),
                TSModuleReference::QualifiedName(q) => qualified_parts(q),
                TSModuleReference::ExternalModuleReference(_) => None,
            };
            next = parts.and_then(|parts| {
                let (block, name) = match self.qualified(block, &parts) {
                    Some(Qualified::Declared(block, member)) => (Some(block), member),
                    _ => (block.and_then(|from| self.declaring_block(from, parts[0])), parts[0]),
                };
                Some((block, *self.declarations(block).aliases.get(name)?))
            });
        }
        false
    }

    /// Whether `name`, declared in the block `from` or at the top level, is
    /// what TypeScript looks for as `B` of `import A = B`: a namespace, an
    /// enum, or an alias of one. An alias of an import counts as one.
    fn is_namespace_or_enum(&self, from: Option<usize>, name: &str, depth: u16) -> bool {
        if depth > MAX_ALIASES {
            return false;
        }
        let declarations = self.declarations(from);
        let Some(reference) = declarations.aliases.get(name) else {
            return declarations.enums.contains_key(name)
                || self.namespace_of(from, name, depth).is_some();
        };
        match reference {
            TSModuleReference::IdentifierReference(id) => {
                let name = id.name.as_str();
                let from = from.and_then(|from| self.declaring_block(from, name));
                (from.is_none() && self.imports.contains_key(name))
                    || self.is_namespace_or_enum(from, name, depth + 1)
            }
            TSModuleReference::QualifiedName(q) => {
                let qualified = qualified_parts(q).map(|parts| self.qualified(from, &parts));
                match qualified {
                    Some(Some(Qualified::Declared(b, member))) => {
                        self.is_namespace_or_enum(Some(b), member, depth + 1)
                    }
                    Some(None | Some(Qualified::Namespace(..))) => true,
                    Some(Some(Qualified::Missing)) | None => false,
                }
            }
            TSModuleReference::ExternalModuleReference(_) => true,
        }
    }

    /// The declarations of the block `block`, or of the top level for `None`.
    fn declarations(&self, block: Option<usize>) -> &Declarations<'a> {
        block.map_or(self, |b| &self.blocks[b].scope)
    }

    /// The block a function, static method or class declared in a namespace is
    /// written in, or `None` for one declared at the top level.
    fn block_of<T>(&self, node: &T) -> Option<usize> {
        self.declared_in.get(&(std::ptr::from_ref(node) as usize)).copied()
    }

    /// What the qualified name `parts` (`["A", "B", "X"]` for `A.B.X`),
    /// written in `from`, names when its head is a namespace the file
    /// declares, as TypeScript resolves it: each part after the head is an
    /// exported member of the namespace before it. `None` when the head, or a
    /// part before the last, isn't a namespace.
    fn qualified(&self, from: Option<usize>, parts: &[&'a str]) -> Option<Qualified<'a>> {
        let (head, rest) = parts.split_first()?;
        let (last, middle) = rest.split_last()?;
        let mut namespace = self.namespace_of(from, head, 0)?;
        for part in middle {
            match self.member_namespaces.get(&(namespace, *part)) {
                Some(id) => namespace = *id,
                None if self.exporting_block(namespace, part).is_some() => return None,
                None => return Some(Qualified::Missing),
            }
        }
        let Some(b) = self.exporting_block(namespace, last) else {
            return Some(Qualified::Missing);
        };
        Some(match self.blocks[b].namespaces.get(last) {
            Some(id) => Qualified::Namespace(last, *id, b),
            None => Qualified::Declared(b, last),
        })
    }

    /// The declaration that the import-equals alias `reference`, written in `block`, names: the
    /// block it's in, and its name there. `None` when the file has none for it, and `Some(None)`
    /// when TypeScript finds nothing either.
    fn aliased(
        &self,
        block: Option<usize>,
        reference: &'a TSModuleReference<'a>,
    ) -> Option<Option<(Option<usize>, &'a str)>> {
        match reference {
            // TypeScript resolves `import A = B` only as a namespace or enum.
            TSModuleReference::IdentifierReference(id) => {
                let name = id.name.as_str();
                let from = block.and_then(|from| self.declaring_block(from, name));
                self.is_namespace_or_enum(from, name, 0).then_some(Some((from, name)))
            }
            TSModuleReference::QualifiedName(q) => {
                Some(match self.qualified(block, &qualified_parts(q)?)? {
                    Qualified::Declared(b, member) | Qualified::Namespace(member, _, b) => {
                        Some((Some(b), member))
                    }
                    Qualified::Missing => None,
                })
            }
            TSModuleReference::ExternalModuleReference(_) => None,
        }
    }

    /// The import or global the entity `parts` (`["A", "B", "X"]` for `A.B.X`),
    /// written in `from`, starts with, and the names that are read from it.
    /// `None` when the file declares the entity.
    #[cfg(feature = "cross_file_elision")]
    fn foreign_entity(
        &self,
        from: Option<usize>,
        parts: &[&'a str],
        depth: u16,
    ) -> Option<(&'a str, std::vec::Vec<&'a str>)> {
        if depth > MAX_ALIASES {
            return None;
        }
        let (head, mut rest) = parts.split_first()?;
        let mut name = *head;
        let mut block = from.and_then(|from| self.declaring_block(from, name));
        if block.is_none() && !self.declares(name) {
            // Other files can add to a namespace of the libraries, such as `Intl`.
            let is_known =
                matches!(name, "undefined" | "globalThis") || rest.is_empty() && is_es_global(name);
            let is_global = !is_known && !self.unread.contains(name);
            if is_global || self.imports.contains_key(name) {
                return Some((name, rest.to_vec()));
            }
        }
        loop {
            if let Some(reference) = self.declarations(block).aliases.get(name) {
                let parts = match reference {
                    TSModuleReference::IdentifierReference(id) => std::vec![id.name.as_str()],
                    TSModuleReference::QualifiedName(q) => qualified_parts(q)?,
                    TSModuleReference::ExternalModuleReference(_) => {
                        return block.is_none().then(|| (name, rest.to_vec()));
                    }
                };
                if let Some((start, mut path)) = self.foreign_entity(block, &parts, depth + 1) {
                    path.extend(rest);
                    return Some((start, path));
                }
            }
            // The alias can be in a namespace of the file.
            let namespace = match block {
                Some(b) if name != *head => *self.blocks[b].namespaces.get(name)?,
                _ => self.namespace_of(block, name, depth)?,
            };
            (name, rest) = rest.split_first().map(|(name, rest)| (*name, rest))?;
            block = Some(self.exporting_block(namespace, name)?);
        }
    }

    fn declaration(&mut self, decl: &'a Declaration<'a>, exported: bool, span: Span) {
        let name = |scope: &mut Self, name: &'a str| {
            if exported {
                scope.exported.insert(name);
            }
        };
        match decl {
            Declaration::VariableDeclaration(vars) => self.declare_variables(vars, exported),
            Declaration::FunctionDeclaration(function) => self.function(function, exported, span),
            Declaration::ClassDeclaration(class) => self.class(class, exported, span),
            Declaration::TSEnumDeclaration(e) => {
                let id = e.id.name.as_str();
                self.enums.entry(id).or_insert(e);
                self.enum_declarations.entry(id).or_default().push(e);
                self.types.entry(id).or_insert((exported, span));
                name(self, id);
            }
            Declaration::TSInterfaceDeclaration(i) => {
                self.types.entry(i.id.name.as_str()).or_insert((exported, span));
                name(self, i.id.name.as_str());
            }
            Declaration::TSTypeAliasDeclaration(t) => {
                self.types.entry(t.id.name.as_str()).or_insert((exported, span));
                name(self, t.id.name.as_str());
            }
            Declaration::TSImportEqualsDeclaration(alias) => {
                self.aliases.entry(alias.id.name.as_str()).or_insert(&alias.module_reference);
                name(self, alias.id.name.as_str());
            }
            Declaration::TSNamespaceDeclaration(ns) => {
                self.namespaces.entry(ns.id.name.as_str()).or_default().push(ns);
            }
            _ => {}
        }
    }

    fn declare_variables(&mut self, vars: &'a VariableDeclaration<'a>, exported: bool) {
        for var in &vars.declarations {
            let mut bindings = std::vec::Vec::new();
            collect_bindings(&var.id, &mut std::vec::Vec::new(), &mut bindings);
            for (id, path) in bindings {
                let variable = match &var.init {
                    Some(init) => Variable::Init(init, path),
                    None if vars.declare => {
                        Variable::Declared(var.type_annotation.as_ref().map(|t| &t.type_annotation))
                    }
                    None => Variable::Uninitialized,
                };
                self.variables.entry(id).or_insert(variable);
                self.declaration_spans.entry(id).or_insert(var.span);
                if exported {
                    self.exported.insert(id);
                }
            }
        }
    }

    /// Whether the file declares `name` at its top level: a namespace, class,
    /// function, variable, enum, interface or type alias.
    pub(crate) fn declares(&self, name: &str) -> bool {
        self.namespaces.contains_key(name)
            || self.types.contains_key(name)
            || self.classes.contains_key(name)
            || self.enums.contains_key(name)
            || self.functions.contains_key(name)
            || self.variables.contains_key(name)
    }

    /// Whether `path.member` (`["NS", "E"]` and `A` for `NS.E.A`) is a member
    /// of an enum the file declares: at its top level, or in a namespace it
    /// declares (a class or function merged with one included).
    pub(crate) fn is_enum_member(&self, path: &[&str], member: &str) -> bool {
        match path {
            [] => false,
            [name] => self
                .enum_declarations
                .get(name)
                .is_some_and(|decls| decls.iter().any(|e| enum_declares_member(e, member))),
            [head, rest @ ..] => self.namespaces.get(head).is_some_and(|decls| {
                decls.iter().any(|ns| namespace_declares_enum_member(ns, rest, member))
            }),
        }
    }

    /// What `name` stands for when it's a top-level import-equals alias.
    pub(crate) fn alias(&self, name: &str) -> Option<AliasTarget<'a>> {
        AliasTarget::of(self.aliases.get(name)?)
    }

    /// For the qualified name `parts` (head first) whose head is a namespace
    /// the file declares, the first member that's an import-equals alias
    /// declared in the namespace before it (`NS.A` for
    /// `namespace NS { export import A = X; }`): how many parts it covers, and
    /// what they stand for. The alias's target is named from inside its
    /// namespace, so its head resolves there first, then in the enclosing
    /// namespaces, then at the top level: `X` is `["NS", "X"]` when `NS`
    /// declares `X`.
    pub(crate) fn namespace_alias<'p>(&self, parts: &[&'p str]) -> Option<(usize, AliasTarget<'p>)>
    where
        'a: 'p,
    {
        let mut decls = self.namespaces.get(parts.first()?)?.clone();
        // The members of `parts[..=k]`, for each namespace `k` walked through.
        let mut scopes: std::vec::Vec<std::vec::Vec<(&'a str, NamespaceMember<'a>)>> =
            std::vec::Vec::new();
        for (i, name) in parts.iter().enumerate().skip(1) {
            let members: std::vec::Vec<_> =
                decls.iter().flat_map(|ns| namespace_members(ns)).collect();
            let alias = members.iter().find_map(|(n, m)| match m {
                NamespaceMember::Alias(reference) if n == name => Some(*reference),
                _ => None,
            });
            decls = members
                .iter()
                .filter_map(|(n, m)| match m {
                    NamespaceMember::Namespace(ns) if n == name => Some(*ns),
                    _ => None,
                })
                .collect();
            scopes.push(members);
            if let Some(reference) = alias {
                return Some((
                    i + 1,
                    match AliasTarget::of(reference)? {
                        AliasTarget::Module(m) => AliasTarget::Module(m),
                        AliasTarget::Entity(target) => {
                            let head = target[0];
                            let path = match scopes
                                .iter()
                                .rposition(|members| members.iter().any(|(n, _)| *n == head))
                            {
                                Some(k) => parts[..=k].iter().copied().chain(target).collect(),
                                None => target,
                            };
                            AliasTarget::Entity(path)
                        }
                    },
                ));
            }
            if decls.is_empty() {
                return None;
            }
        }
        None
    }

    /// Whether `function` is the function declaration called `name` of this
    /// scope, rather than a static method.
    fn is_top_level_function(&self, name: &str, function: &Function<'_>) -> bool {
        self.functions.get(name).is_some_and(|(f, _)| std::ptr::eq(*f, function))
    }

    /// The first declaration of the function or static method `name` whose
    /// implementation is `function`: its first overload, if any. That's
    /// TypeScript's value declaration, the one ngtsc checks as a transform.
    pub(crate) fn first_declaration(
        &self,
        name: &str,
        function: &'a Function<'a>,
    ) -> &'a Function<'a> {
        // In the namespace it's declared in, if any.
        let scope = self.scope_of(function);
        if scope.is_top_level_function(name, function) {
            return scope.first_functions.get(name).copied().unwrap_or(function);
        }
        scope.first_static_method(function).map_or(function, |m| &m.value)
    }

    /// The first declaration of the static method whose implementation is
    /// `function`.
    fn first_static_method(&self, function: &Function<'_>) -> Option<&'a MethodDefinition<'a>> {
        self.classes.values().find_map(|class| {
            let methods = || {
                class.body.body.iter().filter_map(|el| match el {
                    ClassElement::MethodDefinition(m) if m.r#static => Some(&**m),
                    _ => None,
                })
            };
            let method = methods().find(|m| std::ptr::eq(&*m.value, function))?;
            let name = method.key.static_name()?;
            methods().find(|m| m.key.static_name().is_some_and(|n| n == name))
        })
    }

    /// The names a reader in another file finds the declaration `value` by (see
    /// [`ForeignRef::path`]), when it's at the top level or a static member of
    /// a class there.
    #[cfg(feature = "cross_file_elision")]
    fn path_of(&self, value: &Value<'_>) -> Option<Vec<String>> {
        let Value::Reference { name, kind } = value else { return None };
        let name = &*without_place(name);
        let static_member = |is_it: &dyn Fn(&ClassElement<'_>) -> bool| {
            let (class, _) =
                self.classes.iter().find(|(_, class)| class.body.body.iter().any(is_it))?;
            Some(vec![(*class).to_string(), name.clone()])
        };
        match kind {
            RefKind::Class(class) => {
                let top_level = self.classes.get(name.as_str())?;
                std::ptr::addr_eq(*top_level, *class).then(|| vec![name.clone()])
            }
            RefKind::Function(function, _) => {
                if self.is_top_level_function(name, function) {
                    return Some(vec![name.clone()]);
                }
                static_member(&|element| {
                    matches!(element, ClassElement::MethodDefinition(m)
                        if std::ptr::addr_eq(&raw const *m.value, *function))
                })
            }
            RefKind::StaticMember(declaration, _) => {
                static_member(&|element| element.span() == *declaration)
            }
            RefKind::Namespace(declaration, _) => {
                let id = *self.namespace_ids.get(name.as_str())?;
                let top_level = self.namespace_reference(name, id);
                matches!(top_level, Value::Reference { kind: RefKind::Namespace(span, _), .. }
                    if span == *declaration)
                .then(|| vec![name.clone()])
            }
            // `declare const X: string`, or a member of an enum, which nothing
            // finds by an empty name.
            RefKind::Other => Some(match self.variables.get(name.as_str()) {
                Some(Variable::Declared(_)) => vec![name.clone()],
                _ => vec![String::new(), name.clone()],
            }),
            _ => None,
        }
    }

    fn function(&mut self, function: &'a Function<'a>, exported: bool, span: Span) {
        let Some(id) = &function.id else { return };
        let id = id.name.as_str();
        if exported {
            self.exported.insert(id);
        }
        self.declaration_spans.entry(id).or_insert(span);
        self.first_functions.entry(id).or_insert(function);
        // Overloads are body-less declarations followed by the implementation.
        let entry = self.functions.entry(id).or_insert((function, 0));
        if function.body.is_none() {
            entry.1 += 1;
        }
        if function.body.is_some() || entry.0.body.is_none() {
            entry.0 = function;
        }
    }

    fn class(&mut self, class: &'a Class<'a>, exported: bool, span: Span) {
        let Some(id) = &class.id else { return };
        let id = id.name.as_str();
        self.classes.insert(id, class);
        self.declaration_spans.entry(id).or_insert(span);
        self.types.entry(id).or_insert((exported, span));
        if exported {
            self.exported.insert(id);
        }
    }

    /// For a type declared in the file, whether ngtsc's `isStaticallyExported`
    /// holds for the declaration the name resolves to: `None` for a name the
    /// file doesn't declare as a type.
    ///
    /// A name with a value declaration (a class or enum, or a variable or
    /// function merged with the type) resolves to it, and a value is also
    /// exported by `export { X }` or `export default X`. An interface or type
    /// alias has no value declaration: only its own `export` counts.
    fn type_is_exported(&self, name: &str) -> Option<bool> {
        let (exported_itself, _) = *self.types.get(name)?;
        let has_value = self.classes.contains_key(name)
            || self.enums.contains_key(name)
            || self.variables.contains_key(name)
            || self.functions.contains_key(name);
        Some(if has_value { self.exported.contains(name) } else { exported_itself })
    }

    /// The expression this scope's variable `name` is initialized with: its
    /// initializer or, destructured from an object or array literal, the part
    /// it binds (`transform` in `const { transform } = { transform: f }` is `f`).
    fn own_initializer(&self, name: &str) -> Option<&'a Expression<'a>> {
        let Variable::Init(init, path) = self.variables.get(name)? else { return None };
        let mut init: &'a Expression<'a> = init;
        for key in path {
            init = match (key, init.without_parentheses()) {
                (PathKey::Key(k), Expression::ObjectExpression(obj)) => {
                    // A spread could replace the property: only a literal one counts.
                    let spread = |p: &ObjectPropertyKind<'_>| {
                        matches!(p, ObjectPropertyKind::SpreadProperty(_))
                    };
                    if obj.properties.iter().any(spread) {
                        return None;
                    }
                    // The last property with the key wins; a method there
                    // holds no expression, so the path is unknown.
                    obj.properties.iter().rev().find_map(|p| {
                        let (key, value) = match p {
                            ObjectPropertyKind::ObjectProperty(p) => (&p.key, Some(&p.value)),
                            ObjectPropertyKind::MethodProperty(m) => (&m.key, None),
                            ObjectPropertyKind::SpreadProperty(_) => return None,
                        };
                        (!key.is_computed() && key.static_name().is_some_and(|n| n == *k))
                            .then_some(value)
                    })??
                }
                // Up to the element, every one must be a plain expression.
                (PathKey::Index(i), Expression::ArrayExpression(arr)) => {
                    let before = arr.elements.get(..=*i)?;
                    if !before.iter().all(ArrayExpressionElement::is_expression) {
                        return None;
                    }
                    before[*i].as_expression()?
                }
                _ => return None,
            };
        }
        Some(init)
    }

    /// The type parameters of the innermost same-file function or static
    /// method (the functions the evaluator calls) whose body contains `span`.
    fn enclosing_type_parameters(&self, span: Span) -> Option<&'a TSTypeParameterDeclaration<'a>> {
        // Declared at the top level or in a namespace.
        let scopes = || std::iter::once(self).chain(self.blocks.iter().map(|b| &b.scope));
        let methods = scopes().flat_map(|scope| scope.classes.values()).flat_map(|class| {
            class.body.body.iter().filter_map(|el| match el {
                ClassElement::MethodDefinition(m) if m.r#static => Some(&*m.value),
                _ => None,
            })
        });
        scopes()
            .flat_map(|scope| scope.functions.values())
            .map(|(function, _)| *function)
            .chain(methods)
            .filter(|f| f.body.as_ref().is_some_and(|body| body.span.contains_inclusive(span)))
            .min_by_key(|f| f.span.size())
            .and_then(|f| f.type_parameters.as_deref())
    }
}

/// The values a declaration declares (not its types, or a namespace).
fn value_names<'a>(decl: &'a Declaration<'a>) -> std::vec::Vec<&'a str> {
    let mut names = std::vec::Vec::new();
    match decl {
        Declaration::VariableDeclaration(vars) => {
            for var in &vars.declarations {
                let mut bindings = std::vec::Vec::new();
                collect_bindings(&var.id, &mut std::vec::Vec::new(), &mut bindings);
                names.extend(bindings.into_iter().map(|(name, _)| name));
            }
        }
        Declaration::FunctionDeclaration(f) => {
            names.extend(f.id.as_ref().map(|id| id.name.as_str()))
        }
        Declaration::ClassDeclaration(c) => names.extend(c.id.as_ref().map(|id| id.name.as_str())),
        Declaration::TSEnumDeclaration(e) => names.push(e.id.name.as_str()),
        Declaration::TSImportEqualsDeclaration(a) => names.push(a.id.name.as_str()),
        _ => {}
    }
    names
}

/// The names a binding pattern declares, each with its path into the initializer.
fn collect_bindings<'a>(
    pattern: &'a BindingPattern<'a>,
    path: &mut std::vec::Vec<PathKey<'a>>,
    out: &mut std::vec::Vec<(&'a str, std::vec::Vec<PathKey<'a>>)>,
) {
    match pattern {
        BindingPattern::BindingIdentifier(id) => out.push((id.name.as_str(), path.clone())),
        // A default value isn't evaluated (`const { a = 1 } = {}` is `undefined`).
        BindingPattern::AssignmentPattern(p) => collect_bindings(&p.left, path, out),
        BindingPattern::ObjectPattern(p) => {
            for prop in &p.properties {
                path.push(match &prop.key {
                    PropertyKey::StaticIdentifier(id) => PathKey::Key(id.name.as_str()),
                    _ => PathKey::Unknown,
                });
                collect_bindings(&prop.value, path, out);
                path.pop();
            }
            // ngtsc reads `{ ...rest }` as the property named after the binding.
            if let Some(rest) = &p.rest {
                path.push(match &rest.argument {
                    BindingPattern::BindingIdentifier(id) => PathKey::Key(id.name.as_str()),
                    _ => PathKey::Unknown,
                });
                collect_bindings(&rest.argument, path, out);
                path.pop();
            }
        }
        BindingPattern::ArrayPattern(p) => {
            for (i, element) in p.elements.iter().enumerate() {
                if let Some(element) = element.as_binding_pattern() {
                    path.push(PathKey::Index(i));
                    collect_bindings(element, path, out);
                    path.pop();
                }
            }
            // ... and `[a, ...rest]` as the element at the rest element's position.
            if let Some(rest) = &p.rest {
                path.push(PathKey::Index(p.elements.len()));
                collect_bindings(&rest.argument, path, out);
                path.pop();
            }
        }
    }
}

/// The parts of a qualified name, head first (`["A", "B", "X"]` for `A.B.X`).
fn qualified_parts_of<'a>(name: &TSTypeName<'a>) -> Option<std::vec::Vec<&'a str>> {
    fn parts<'a>(name: &TSTypeName<'a>, out: &mut std::vec::Vec<&'a str>) -> Option<()> {
        match name {
            TSTypeName::IdentifierReference(id) => out.push(id.name.as_str()),
            TSTypeName::QualifiedName(q) => {
                parts(&q.left, out)?;
                out.push(q.right.name.as_str());
            }
            TSTypeName::ThisExpression(_) => return None,
        }
        Some(())
    }
    let mut out = std::vec::Vec::new();
    parts(name, &mut out)?;
    Some(out)
}

/// [`qualified_parts_of`] for the name in `typeof A.B.X`.
fn qualified_parts<'a>(name: &TSQualifiedName<'a>) -> Option<std::vec::Vec<&'a str>> {
    let mut out = qualified_parts_of(&name.left)?;
    out.push(name.right.name.as_str());
    Some(out)
}

/// A function definition ngtsc's `getDefinitionOfFunction` accepts.
#[derive(Clone, Copy)]
pub(crate) enum FnDef<'a> {
    Function(&'a Function<'a>),
    Arrow(&'a ArrowFunctionExpression<'a>),
}

impl<'a> FnDef<'a> {
    fn is_generic(self) -> bool {
        match self {
            FnDef::Function(f) => f.type_parameters.is_some(),
            FnDef::Arrow(f) => f.type_parameters.is_some(),
        }
    }

    pub(crate) fn params(self) -> &'a FormalParameters<'a> {
        match self {
            FnDef::Function(f) => &f.params,
            FnDef::Arrow(f) => &f.params,
        }
    }

    fn span(self) -> Span {
        match self {
            FnDef::Function(f) => f.span,
            FnDef::Arrow(f) => f.span,
        }
    }

    /// The type annotation of the first parameter (after any `this` parameter,
    /// which oxc keeps separately): `Ok(None)` when there are no parameters,
    /// `Err(())` when the first one has no type.
    pub(crate) fn first_param_type(self) -> Result<Option<&'a TSType<'a>>, ()> {
        let params = self.params();
        let annotation = match (params.items.first(), &params.rest) {
            (Some(param), _) => &param.type_annotation,
            (None, Some(rest)) => &rest.type_annotation,
            (None, None) => return Ok(None),
        };
        annotation.as_ref().map(|t| Some(&t.type_annotation)).ok_or(())
    }
}

/// What a file refers to a value of another file by, when it isn't the local
/// name of an import (`Reference.getExpressionIn`).
///
/// It is small because every step of the recursive evaluator holds values.
#[derive(Clone, Copy)]
pub(crate) enum NamedBy {
    /// Nothing: `OBJ.x`, or `ns.x` before 22.3.2.
    Nothing,
    /// `ns.x` itself (since 22.3.2).
    Member,
    /// The first variable that holds it: where the file reads it, and the
    /// length of its name (see [`Self::variable`]).
    Variable(u32, u16),
}

impl NamedBy {
    fn read(id: &IdentifierReference<'_>) -> Self {
        u16::try_from(id.span.size())
            .map_or(Self::Nothing, |len| Self::Variable(id.span.start, len))
    }

    /// The name of the variable, as `source` has it.
    pub(crate) fn variable(self, source: &str) -> Option<&str> {
        let Self::Variable(start, len) = self else { return None };
        Span::sized(start, u32::from(len)).source_text(source).into()
    }
}

/// What a declaration reference resolves to.
#[derive(Clone)]
pub(crate) enum RefKind<'a> {
    /// A function declaration or static method in this file, with the number of
    /// body-less declarations (overloads) that come with it.
    Function(&'a Function<'a>, usize),
    Class(&'a Class<'a>),
    /// An imported binding, `ns.x` through `import * as ns`
    /// (`namespace_member`), or a value computed from one: its value is in
    /// another file.
    Import {
        namespace_member: bool,
        /// For the binding itself, the local name it was first reached by in
        /// this file (`ba` for `import { booleanAttribute as ba }`), which is
        /// what ngtsc emits for it (the reference's identity in this file).
        local: Option<&'a str>,
        /// For `ns.x` itself (not a value computed from it), the local name
        /// `ns` of the `import * as ns` it is read off; the reference's name
        /// is then the export name `x`.
        namespace: Option<&'a str>,
        /// What this file refers to it by when it has no `local`.
        named: NamedBy,
        /// The class, function or module it is, when the resolver found it.
        target: Option<std::sync::Arc<ForeignRef>>,
    },
    /// An identifier with no declaration in this file that names a standard
    /// ECMAScript global (see [`ES_GLOBALS`]), or one of [`HOST_GLOBALS`].
    Global,
    /// Any other identifier this file doesn't declare or import: a global
    /// declared outside it, in a lib such as the DOM's (`atob`, `alert`) or in
    /// a project `.d.ts`, which ngtsc resolves to a reference to that
    /// declaration, or a name declared nowhere, which ngtsc can't resolve
    /// (`DynamicValue`). A `declare const DEBUG: false` has the value of its
    /// type for ngtsc. oxc can't tell these apart, so only the name itself is
    /// a reference, for an input transform, and what is computed from it (`!`,
    /// `?:`, `&&`, `||`, member access, calls, spreads, ...) is
    /// [`Self::Unknown`].
    Ambient,
    /// What ngtsc may have a value for, which this evaluator can't tell: one
    /// computed from something it doesn't read, or past its limits.
    Unknown {
        cause: Unread,
        /// It stands for any number of values: `...x` in an array or a call.
        is_spread: bool,
    },
    /// What a function gives whose type says that it's a `ModuleWithProviders`,
    /// in a list where ngtsc reads that (see [`Evaluator::reads_modules`]),
    /// with the reference to its NgModule when that's a class.
    TypedModule(Option<Box<Value<'a>>>),
    /// A static getter or setter, or a static property without an
    /// initializer: the span of its declaration and of its name.
    StaticMember(Span, Span),
    /// A namespace that declares a value: the span of its first declaration
    /// that does, and of the name there.
    Namespace(Span, Span),
    /// Any other declaration (a `declare`d variable, an enum member, ...).
    Other,
}

/// Why a value is unknown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Unread {
    /// It comes from an import that isn't read, or can't be.
    Import,
    /// It is a function expression of another file. Only the property it's written as has it:
    /// ngtsc has no value for the expression that reads it (see [`Value::Function`]).
    Function,
    /// It comes from a name declared outside the file ([`RefKind::Ambient`]).
    Global,
    /// It is a member of such a name, as `ns.x`, or of another one. ngtsc has a reference to it,
    /// or no value: the values of a namespace or an object of another file aren't read.
    GlobalMember,
    /// It is too large, or nested too deep.
    Limit,
}

/// What the declaration that a reference leads to is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DeclarationKind {
    /// A class.
    Class,
    /// `declare const X: string`
    Variable,
    /// Something else, such as a function.
    Other,
}

/// A value as ngtsc's partial evaluator resolves it.
pub(crate) enum Value<'a> {
    Null,
    Undefined,
    Bool(bool),
    Number(f64),
    String(String),
    Array(Vec<Value<'a>>),
    Object(Vec<Prop<'a>>),
    /// `import * as ns`, with the module specifier it was imported from so
    /// member access can ask the resolver about `ns`'s exports, and the local
    /// name `ns` of the import. `is_read`: whether a resolver has found that
    /// it's an object of them: the module can have an `export =`.
    Module {
        specifier: &'a str,
        local: &'a str,
        is_read: bool,
    },
    Reference {
        name: String,
        kind: RefKind<'a>,
    },
    /// `forwardRef(() => X)` with a reference `X`, in an evaluator that reads
    /// it (ngtsc's synthetic reference; see [`Evaluator::with_forward_refs`]).
    /// Anything else takes it for a dynamic value.
    Forward(Box<Value<'a>>),
    /// A member of an enum declared in this file, or of one of the
    /// `@angular/core` enums in [`CORE_ENUMS`] (ngtsc's `EnumValue`): the enum's
    /// name, the member's value, and for one of Angular's, the member's name.
    Enum {
        name: String,
        value: Box<Value<'a>>,
        core_member: Option<&'static str>,
    },
    /// `array.slice`, `array.concat` or `string.concat`, which ngtsc can call.
    Builtin(Builtin<'a>),
    Dynamic,
    /// An arrow or function expression written directly as a property value;
    /// the only place ngtsc keeps a function expression analyzable.
    Function(FnDef<'a>),
    /// The same for one in another file, as far as an input `transform` needs it. Only where the
    /// classes are checked: nothing can write the function into this file.
    #[cfg_attr(not(feature = "cross_file_elision"), allow(dead_code))]
    ForeignFunction(TransformFunction),
}

/// As if derived, but without recursion for the values in one another, which nest up to
/// [`MAX_NESTING`] deep.
impl Clone for Value<'_> {
    fn clone(&self) -> Self {
        let mut clone = match Unfinished::of(self) {
            Ok(clone) => clone,
            Err(clone) => return clone,
        };
        let mut around = std::vec::Vec::new();
        loop {
            match clone.rest().map(Unfinished::of) {
                Some(Ok(inner)) => around.push(std::mem::replace(&mut clone, inner)),
                Some(Err(part)) => clone.add(part),
                None => {
                    let part = clone.finish();
                    let Some(outer) = around.pop() else { return part };
                    clone = outer;
                    clone.add(part);
                }
            }
        }
    }
}

/// A value with parts, and the clones of the first ones.
enum Unfinished<'v, 'a> {
    Object(&'v [Prop<'a>], std::vec::Vec<Prop<'a>>),
    /// Any other `whole` with these parts.
    Values {
        whole: &'v Value<'a>,
        parts: &'v [Value<'a>],
        clones: std::vec::Vec<Value<'a>>,
    },
}

impl<'v, 'a> Unfinished<'v, 'a> {
    /// `Err` has the clone of a value without parts that nest.
    fn of(value: &'v Value<'a>) -> Result<Self, Value<'a>> {
        Err(match value {
            Value::Object(props) => {
                return Ok(Self::Object(props, std::vec::Vec::with_capacity(props.len())));
            }
            Value::Array(items)
            | Value::Builtin(Builtin::ArraySlice(items) | Builtin::ArrayConcat(items)) => {
                return Ok(Self::values(value, items));
            }
            Value::Enum { value: member, .. }
                if matches!(**member, Value::Array(_) | Value::Object(_)) =>
            {
                return Ok(Self::values(value, std::slice::from_ref(member)));
            }
            Value::Reference { name, kind } => {
                Value::Reference { name: name.clone(), kind: kind.clone() }
            }
            Value::Enum { name, value, core_member } => {
                Value::Enum { name: name.clone(), value: value.clone(), core_member: *core_member }
            }
            Value::Module { specifier, local, is_read } => {
                Value::Module { specifier, local, is_read: *is_read }
            }
            Value::Builtin(Builtin::StringConcat(text)) => {
                Value::Builtin(Builtin::StringConcat(text.clone()))
            }
            Value::Forward(value) => Value::Forward(value.clone()),
            Value::Function(function) => Value::Function(*function),
            Value::ForeignFunction(function) => Value::ForeignFunction(function.clone()),
            Value::String(text) => Value::String(text.clone()),
            Value::Number(value) => Value::Number(*value),
            Value::Bool(value) => Value::Bool(*value),
            Value::Null => Value::Null,
            Value::Undefined => Value::Undefined,
            Value::Dynamic => Value::Dynamic,
        })
    }

    fn values(whole: &'v Value<'a>, parts: &'v [Value<'a>]) -> Self {
        Self::Values { whole, parts, clones: std::vec::Vec::with_capacity(parts.len()) }
    }

    /// The first part that has no clone.
    fn rest(&self) -> Option<&'v Value<'a>> {
        match self {
            Self::Object(props, clones) => props.get(clones.len()).map(|prop| &prop.value),
            Self::Values { parts, clones, .. } => parts.get(clones.len()),
        }
    }

    /// Adds the clone of that part.
    fn add(&mut self, part: Value<'a>) {
        match self {
            Self::Object(props, clones) => {
                let Prop { key, expr, origin, .. } = &props[clones.len()];
                let (key, expr, origin) = (key.clone(), *expr, *origin);
                clones.push(Prop { key, value: part, expr, origin });
            }
            Self::Values { clones, .. } => clones.push(part),
        }
    }

    fn finish(self) -> Value<'a> {
        match self {
            Self::Object(_, clones) => Value::Object(clones),
            Self::Values { whole, mut clones, .. } => match whole {
                Value::Enum { name, core_member, .. } => Value::Enum {
                    name: name.clone(),
                    value: Box::new(clones.swap_remove(0)),
                    core_member: *core_member,
                },
                Value::Builtin(Builtin::ArraySlice(_)) => {
                    Value::Builtin(Builtin::ArraySlice(clones))
                }
                Value::Builtin(_) => Value::Builtin(Builtin::ArrayConcat(clones)),
                _ => Value::Array(clones),
            },
        }
    }
}

/// A value read from another file, in the owned form an
/// [`ImportValueResolver`] hands the evaluator. ngtsc resolves imported
/// bindings through the whole program's checker; a resolver answers the same
/// question for the bindings it can see (`cross_file_elision`'s
/// `CrossFileAnalyzer`), so an exported `const` evaluates the way it does
/// here.
#[derive(Clone, Debug)]
// Only `to_static` (feature-gated) builds these; without the feature the enum
// is just the resolver's return type.
#[cfg_attr(not(feature = "cross_file_elision"), allow(dead_code))]
pub enum StaticValue {
    /// `null`.
    Null,
    /// `undefined`.
    Undefined,
    /// A boolean.
    Bool(bool),
    /// A number.
    Number(f64),
    /// A string.
    String(String),
    /// An array.
    Array(Vec<StaticValue>),
    /// Object literal properties. Later duplicates win, like [`Value::prop`].
    Object(Vec<(String, StaticValue)>),
    /// A member of an enum in the resolved file. Identity is kept (ngtsc
    /// preserves `EnumValue` across module resolution) so a reader that
    /// rejects enums — `styles: [Enum.A]` is a `Value is of type 'Enum'`
    /// error, not a string — rejects them from an import too.
    Enum {
        /// The enum's name.
        name: String,
        /// The member's value.
        value: Box<StaticValue>,
        /// The member's name, for an enum of `@angular/core`.
        core_member: Option<&'static str>,
    },
    /// A class, function or module: read or called in its own file.
    Reference(std::sync::Arc<ForeignRef>),
    /// `forwardRef(() => X)`, with the reference `X` (see [`Value::Forward`]).
    Forward(std::sync::Arc<ForeignRef>),
    /// A value ngtsc can't evaluate either (`DynamicValue`).
    Dynamic,
    /// A function expression, dynamic except as the property it's written as
    /// (see [`Unread::Function`]). What it is as an input `transform`, for a file that asks
    /// for nothing else (see [`ImportValueResolver::checks_only`]), or that is its own.
    Function(Option<TransformFunction>),
    /// A standard global that isn't a function (`Boolean`), by its name. Any
    /// global where the classes are only checked.
    Global(String),
    /// A part the reader's file can't evaluate (see [`RefKind::Unknown`]).
    Unknown {
        /// It stands for any number of values.
        is_spread: bool,
    },
    /// See [`RefKind::TypedModule`].
    TypedModule(Option<std::sync::Arc<ForeignRef>>),
    /// A value that needs itself (see [`Evaluator::is_circular`]): never a part of another one.
    Circular,
}

/// A part of a value for another file that isn't known.
#[cfg(feature = "cross_file_elision")]
const UNKNOWN: StaticValue = StaticValue::Unknown { is_spread: false };

/// The calls that ngtsc's foreign function resolver gives a value, for a field that has one.
#[derive(Clone, Copy, Default)]
struct ReadCalls {
    /// Whether `forwardRef(() => X)` is `X` (see [`Value::Forward`]).
    forward_refs: bool,
    /// See [`Evaluator::reads_modules`].
    modules: bool,
}

/// The `name` of a reference without what [`Value::set_place`] adds.
fn without_place(name: &String) -> Cow<'_, String> {
    match name.split_once('\0') {
        Some((name, _)) => Cow::Owned(name.to_string()),
        None => Cow::Borrowed(name),
    }
}

/// A reference or function expression that a function of another file is passed, which what it
/// returns can have (see [`ForeignRef::argument`]), with the expression for it (as in [`Prop`]).
#[cfg(feature = "cross_file_elision")]
struct Given<'a> {
    value: Value<'a>,
    expr: Option<&'a Expression<'a>>,
    origin: Option<&'a Expression<'a>>,
}

/// A class, function or static method, or a module, of another file.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ForeignRef {
    /// The file, as the resolver names it.
    pub file: String,
    /// The name the file declares it by at its top level, and for a static
    /// method its own name (`["K", "make"]`). Empty for the module itself.
    /// Before the name can be what the resolver finds something else by.
    pub path: Vec<String>,
    /// The non-relative module specifier it was reached through, if any
    /// (ngtsc's `bestGuessOwningModule`).
    pub owner: Option<String>,
    /// Whether the file that asks for the value has an identifier for it, and
    /// not only one that asks it in return: it declares it, or an import cycle
    /// leads through a name of it (ngtsc's `getIdentityIn`).
    pub is_named: bool,
    /// For a reference in the arguments of a function of another file, its place among them. The
    /// file with the call knows what it is, and what it calls it. If nobody else does, `file` is
    /// empty.
    pub argument: Option<usize>,
}

impl ForeignRef {
    /// The name in the declaration, if it's known.
    pub(crate) fn declared_name(&self) -> Option<&str> {
        self.path.last().map(String::as_str).filter(|name| *name != "default")
    }
}

#[cfg(feature = "cross_file_elision")]
impl StaticValue {
    /// `value` as a [`StaticValue`]. A part that can't leave its file (a
    /// computed import) is [`Self::Unknown`], and one more than [`MAX_FOREIGN_NESTING`] deep.
    /// `file` is the one `consts` was collected from, when its name is known. `depth` counts the
    /// values around this one.
    fn to_static(
        value: &Value<'_>,
        file: Option<&str>,
        consts: &super::StringConsts<'_>,
        depth: u16,
    ) -> Self {
        if depth > MAX_FOREIGN_NESTING {
            return UNKNOWN;
        }
        let part = |value: &Value<'_>| Self::to_static(value, file, consts, depth + 1);
        match value {
            Value::Null => Self::Null,
            Value::Undefined => Self::Undefined,
            Value::Bool(b) => Self::Bool(*b),
            Value::Number(n) => Self::Number(*n),
            Value::String(s) => Self::String(s.clone()),
            Value::Array(items) => Self::Array(items.iter().map(part).collect()),
            Value::Object(props) => {
                Self::Object(props.iter().map(|p| (p.key.clone(), part(&p.value))).collect())
            }
            // An enum member keeps its enum identity, like ngtsc's EnumValue
            // travelling across module resolution.
            Value::Enum { name, value, core_member } => match part(value) {
                value @ Self::Unknown { .. } => value,
                value => Self::Enum {
                    name: name.clone(),
                    value: Box::new(value),
                    core_member: *core_member,
                },
            },
            Value::Reference {
                kind: RefKind::Import { target: Some(target), local, named, .. },
                ..
            } => {
                let mut target = std::sync::Arc::clone(target);
                let has_name = local.is_some() || !matches!(named, NamedBy::Nothing);
                if consts.checks_only() && has_name && !target.is_named {
                    std::sync::Arc::make_mut(&mut target).is_named = true;
                }
                Self::Reference(target)
            }
            Value::Forward(value) => match part(value) {
                Self::Reference(target) => Self::Forward(target),
                _ => UNKNOWN,
            },
            Value::Module { specifier, .. } => consts
                .resolver()
                .and_then(|resolver| {
                    let module = || Some(Self::Reference(resolver.module(specifier)?.into()));
                    resolver.assigned(specifier).or_else(module)
                })
                .unwrap_or(UNKNOWN),
            Value::Dynamic => Self::Dynamic,
            Value::Function(def) => {
                Self::Function(consts.checks_only().then(|| TransformFunction::read(*def, 1)))
            }
            Value::ForeignFunction(function) => Self::Function(Some(function.clone())),
            Value::Reference { kind: RefKind::Unknown { is_spread, .. }, .. } => {
                Self::Unknown { is_spread: *is_spread }
            }
            Value::Reference { kind: RefKind::TypedModule(module), .. } => {
                Self::TypedModule(module.as_deref().and_then(|module| match part(module) {
                    Self::Reference(target) => Some(target),
                    _ => None,
                }))
            }
            Value::Reference { name, kind: RefKind::Global }
                if es_global_function_param(name).is_none() =>
            {
                Self::Global(name.clone())
            }
            // The index has the same names, and nothing to write into the file.
            Value::Reference { name, kind: RefKind::Global | RefKind::Ambient }
                if consts.checks_only() =>
            {
                Self::Global(name.clone())
            }
            _ => file
                .zip(consts.scope().path_of(value))
                .map(|(file, path)| ForeignRef {
                    file: file.to_string(),
                    path,
                    owner: None,
                    is_named: consts.checks_only(),
                    argument: None,
                })
                .map_or(UNKNOWN, |target| Self::Reference(std::sync::Arc::new(target))),
        }
    }

    /// `value`, written as `expr`, for a function of another file. Its references and function
    /// expressions go to `given` (see [`ForeignRef::argument`]). The rest is as for
    /// [`Self::to_static`].
    fn to_argument<'a>(
        value: &Value<'a>,
        expr: Option<&'a Expression<'a>>,
        origin: Option<&'a Expression<'a>>,
        given: &mut std::vec::Vec<Given<'a>>,
        file: Option<&str>,
        consts: &super::StringConsts<'_>,
        depth: u16,
    ) -> Self {
        if depth > MAX_FOREIGN_NESTING {
            return UNKNOWN;
        }
        let mut give = || {
            given.push(Given { value: value.clone(), expr, origin });
            given.len() - 1
        };
        match value {
            Value::Function(_) => Self::Function(Some(TransformFunction::Argument(give()))),
            Value::Reference { name, .. } if value.is_known() => {
                let target = match Self::to_static(value, file, consts, depth) {
                    Self::Reference(target) => ForeignRef::clone(&target),
                    _ => ForeignRef {
                        file: String::new(),
                        path: vec![name.clone()],
                        owner: None,
                        is_named: false,
                        argument: None,
                    },
                };
                let argument = Some(give());
                Self::Reference(std::sync::Arc::new(ForeignRef { argument, ..target }))
            }
            Value::Forward(value) => {
                match Self::to_argument(value, None, None, given, file, consts, depth) {
                    Self::Reference(target) => Self::Forward(target),
                    _ => UNKNOWN,
                }
            }
            Value::Array(items) => {
                let mut array = Vec::with_capacity(items.len());
                for item in items {
                    array.push(Self::to_argument(item, None, None, given, file, consts, depth + 1));
                }
                Self::Array(array)
            }
            Value::Object(props) => {
                let mut object = Vec::with_capacity(props.len());
                for Prop { key, value, expr, origin } in props {
                    let value =
                        Self::to_argument(value, *expr, *origin, given, file, consts, depth + 1);
                    object.push((key.clone(), value));
                }
                Self::Object(object)
            }
            value => Self::to_static(value, file, consts, depth),
        }
    }

    /// Record that the references in this value that have no `owner` yet were
    /// reached through the module specifier `owner`.
    pub(crate) fn set_owner(&mut self, owner: &str) {
        match self {
            Self::Array(items) => items.iter_mut().for_each(|item| item.set_owner(owner)),
            Self::Object(props) => props.iter_mut().for_each(|(_, value)| value.set_owner(owner)),
            Self::Reference(target) | Self::Forward(target) | Self::TypedModule(Some(target))
                if target.owner.is_none() =>
            {
                std::sync::Arc::make_mut(target).owner = Some(owner.to_string());
            }
            _ => {}
        }
    }

    /// The [`Value`] an identifier bound to this import resolves to; `name`
    /// stands for a part of it that isn't known, and `calls` has what the
    /// evaluator reads. Built from owned data, so it fits any arena lifetime.
    fn to_value(&self, name: &str, calls: ReadCalls) -> Value<'static> {
        match self {
            Self::Null => Value::Null,
            Self::Undefined => Value::Undefined,
            Self::Bool(b) => Value::Bool(*b),
            Self::Number(n) => Value::Number(*n),
            Self::String(s) => Value::String(s.clone()),
            Self::Array(items) => {
                Value::Array(items.iter().map(|item| item.to_value(name, calls)).collect())
            }
            Self::Object(props) => Value::Object(
                props
                    .iter()
                    .map(|(key, value)| Prop {
                        key: key.clone(),
                        value: value.to_value(name, calls),
                        expr: None,
                        origin: None,
                    })
                    .collect(),
            ),
            Self::Enum { name, value, core_member } => Value::Enum {
                name: name.clone(),
                value: Box::new(value.to_value(name, calls)),
                core_member: *core_member,
            },
            Self::Reference(target) => Value::Reference {
                name: target.declared_name().unwrap_or(name).into(),
                kind: RefKind::Import {
                    namespace_member: false,
                    local: None,
                    namespace: None,
                    named: NamedBy::Nothing,
                    target: Some(std::sync::Arc::clone(target)),
                },
            },
            Self::Forward(target) if calls.forward_refs => Value::Forward(Box::new(
                Self::Reference(std::sync::Arc::clone(target)).to_value(name, calls),
            )),
            Self::TypedModule(module) if calls.modules => {
                let module = module.as_ref().map(|target| {
                    let class = Self::Reference(std::sync::Arc::clone(target));
                    Box::new(class.to_value(name, calls))
                });
                Value::Reference { name: name.into(), kind: RefKind::TypedModule(module) }
            }
            Self::Dynamic | Self::Forward(_) | Self::TypedModule(_) => Value::Dynamic,
            Self::Global(name) => Value::Reference { name: name.clone(), kind: RefKind::Global },
            Self::Unknown { is_spread } => Value::unknown(name, Unread::Import, *is_spread),
            Self::Function(Some(function)) => Value::ForeignFunction(function.clone()),
            // ngtsc knows the function as the property it's written as. This doesn't: the metadata
            // can't have the code of another file.
            Self::Function(None) => Value::unknown(name, Unread::Function, false),
            // [`Evaluator::foreign`] has told the evaluator.
            Self::Circular => Value::Dynamic,
        }
    }
}

/// Answers the value an imported binding has in the file it's exported from.
///
/// The evaluator consults it where a [`Value`] is built from an `import` (the
/// identifier itself, and a member of `import * as ns`), and where a class,
/// function or module of another file is read or called. `None` falls back to
/// the opaque import reference, so every diagnostic and emit a missing or
/// unresolvable value produced before is unchanged.
#[cfg(feature = "cross_file_elision")]
pub(crate) trait ImportValueResolver {
    /// The exported value of `name` in `module`, as `module` is written in
    /// the importing file (`import { name } from 'module'`), or `None` when
    /// it can't be resolved or read statically.
    fn resolve(&self, module: &str, name: &str) -> Option<StaticValue>;

    /// The file whose imports this resolves, as [`ForeignRef::file`] has it.
    fn own_file(&self) -> Option<String> {
        None
    }

    /// Whether a value of another file was read that comes from [`Self::own_file`]: that file
    /// imports this one, or calls a function that it was passed.
    fn reads_own_file(&self) -> bool {
        false
    }

    /// How many `forwardRef`s around each other have a list in them in what `module` exports as
    /// `path`, a name and its members.
    fn forwarded_lists(&self, module: &str, path: &[&str]) -> u8 {
        let _ = (module, path);
        0
    }

    /// What an import binds that has the name there. For ngtsc it can be another
    /// value than that of the export: `default` of a CommonJS module is all of it.
    fn resolve_import(&self, module: &str, name: &str) -> Option<StaticValue> {
        self.resolve(module, name)
    }

    /// Whether nothing can read a value that this has none for. Else the value may only not be
    /// known yet.
    fn is_final(&self) -> bool {
        true
    }

    /// Whether the classes are only checked, and not compiled: by the index of a project. It says
    /// itself why ngtsc can't tell a value (see [`Subject`](crate::diagnostics::Subject)), and
    /// what is only an error because it can't be written into the output is none.
    fn checks_only(&self) -> bool {
        false
    }

    /// Whether `module` was read and exports no `name`.
    fn lacks(&self, module: &str, name: &str) -> bool {
        let _ = (module, name);
        false
    }

    /// The value of `module` itself when that isn't an object of its exports: what it has with
    /// `export =`, and nothing for a file without an import or export (a JSON file), or for none.
    fn assigned(&self, module: &str) -> Option<StaticValue> {
        let _ = module;
        None
    }

    /// Whether `module` can be read, and has exports that are no `export =`.
    fn is_module(&self, module: &str) -> bool {
        let _ = module;
        false
    }

    /// The static member or export `key` of `target`, evaluated in its file.
    fn member(&self, target: &ForeignRef, key: &str) -> Option<StaticValue> {
        let _ = (target, key);
        None
    }

    /// What the function `target` returns for `args`, evaluated in its file
    /// within `budget`.
    fn call(
        &self,
        target: &ForeignRef,
        args: &[StaticValue],
        budget: &Budget,
    ) -> Option<StaticValue> {
        let _ = (target, args, budget);
        None
    }

    /// What `name.A.B` is in an import-equals alias of the resolver's file:
    /// a symbol, and not what a value has by the names. `name` is what the
    /// file calls an import, or a [`Self::global`].
    fn entity(&self, name: &str, path: &[&str]) -> Option<StaticValue> {
        let _ = (name, path);
        None
    }

    /// What a name is that the resolver's file neither declares nor imports, or
    /// `None` when that isn't known.
    fn global(&self, name: &str) -> Option<StaticValue> {
        let _ = name;
        None
    }

    /// The module `module`, as an object of its exports.
    fn module(&self, module: &str) -> Option<ForeignRef> {
        let _ = module;
        None
    }

    /// How the resolver's file, whose text is `source`, names the class
    /// `target`: like ngtsc's `ReferenceEmitter`, by its export from the
    /// file that declares it, or from the module it was reached through.
    fn imported_name(
        &self,
        target: &ForeignRef,
        source: &str,
    ) -> Option<crate::component::ImportedName> {
        let _ = (target, source);
        None
    }

    /// The name of the class `target`, and why the output can't import it. `None` when it can.
    fn import_failure(&self, target: &ForeignRef) -> Option<(String, String)> {
        let _ = target;
        None
    }

    /// What a `hostDirectives` that names the class `target` is checked with.
    /// `depth` counts the classes that inherit from it.
    fn host_directive(
        &self,
        target: &ForeignRef,
        implicit_standalone: bool,
        depth: u32,
    ) -> Option<crate::component::HostDirective> {
        let _ = (target, implicit_standalone, depth);
        None
    }

    /// [`HostDirectiveWalk::is_circular`] for the class `target`.
    ///
    /// [`HostDirectiveWalk::is_circular`]: crate::component::HostDirectiveWalk::is_circular
    fn is_circular_host(
        &self,
        target: &ForeignRef,
        walk: &mut crate::component::HostDirectiveWalk,
    ) -> bool {
        let _ = (target, walk);
        false
    }

    /// The name of the class `target` when it can't be a provider: it has a
    /// constructor with parameters, and no Angular decorator. `None` for a
    /// compiled one, which ngtsc doesn't check.
    fn uninjectable_class(&self, target: &ForeignRef) -> Option<String> {
        let _ = target;
        None
    }

    /// What the class or function `target` is to an input `transform`. `None`
    /// when it can't be read.
    fn transform_function(&self, target: &ForeignRef) -> Option<TransformFunction> {
        let _ = target;
        None
    }

    /// What a call of `path[0]`, an export of `module`, gives, or one of its
    /// static method `path[1]`: when that is a `ModuleWithProviders` (if
    /// `modules`), or what ngtsc has an error for. `None` for any other, and
    /// one that can't be read.
    fn module_call(&self, module: &str, path: &[&str], modules: bool) -> Option<OutsideCall> {
        let _ = (module, path, modules);
        None
    }

    /// What `target` is. `None` when its file can't be read.
    fn declaration_kind(&self, target: &ForeignRef) -> Option<DeclarationKind> {
        let _ = target;
        None
    }

    /// Every value the module `module` (see [`Self::module`]) exports, like
    /// `ResolvedModule.getExports()`: the only way `{ ...ns }` (`import * as
    /// ns`) can be evaluated, since [`Self::resolve`] answers per-name lookups.
    /// `None` for an export whose value can't be read.
    fn exports(&self, module: &ForeignRef) -> Option<Vec<(String, Option<StaticValue>)>> {
        let _ = module;
        None
    }
}

/// ngtsc's `KnownFn`s (partial_evaluator/src/builtin.ts), bound to their receiver.
pub(crate) enum Builtin<'a> {
    ArraySlice(Vec<Value<'a>>),
    ArrayConcat(Vec<Value<'a>>),
    StringConcat(String),
}

/// An object literal property: its key, value, and the source expression it came from.
#[derive(Clone)]
pub(crate) struct Prop<'a> {
    pub key: String,
    pub value: Value<'a>,
    pub expr: Option<&'a Expression<'a>>,
    /// `expr` as it can be written where the metadata is compiled, if it can
    /// (see [`Evaluator::origin`]): the same expression outside a function,
    /// the argument a parameter was passed, or `None` for an expression that
    /// uses the parameters of the function it's written in.
    pub origin: Option<&'a Expression<'a>>,
}

impl<'a> Value<'a> {
    pub(crate) fn prop(&self, key: &str) -> Option<&Prop<'a>> {
        match self {
            Value::Object(props) => props.iter().rev().find(|p| p.key == key),
            _ => None,
        }
    }

    pub(crate) fn as_str(&self) -> Option<&str> {
        match self {
            Value::String(s) => Some(s),
            _ => None,
        }
    }

    /// The value for a reader in another file, `None` when nothing of it is
    /// known (see [`StaticValue::to_static`]).
    #[cfg(feature = "cross_file_elision")]
    pub(crate) fn as_static(
        &self,
        file: &str,
        consts: &super::StringConsts<'_>,
    ) -> Option<StaticValue> {
        match StaticValue::to_static(self, Some(file), consts, 0) {
            StaticValue::Unknown { .. } => None,
            value => Some(value),
        }
    }

    /// Puts what a function of another file was `given` in the place of what it returns for it.
    #[cfg(feature = "cross_file_elision")]
    fn restore_arguments(&mut self, given: &[Given<'a>]) {
        match self {
            Value::Array(items) => {
                items.iter_mut().for_each(|item| item.restore_arguments(given));
            }
            Value::Object(props) => {
                for prop in props {
                    match prop.value.argument().and_then(|place| given.get(place)) {
                        Some(argument) => {
                            prop.expr = argument.expr;
                            prop.origin = argument.origin;
                            prop.value = argument.value.clone();
                        }
                        None => prop.value.restore_arguments(given),
                    }
                }
            }
            Value::Forward(value) => value.restore_arguments(given),
            value => {
                if let Some(argument) = value.argument().and_then(|place| given.get(place)) {
                    *value = argument.value.clone();
                }
            }
        }
    }

    /// See [`ForeignRef::argument`].
    #[cfg(feature = "cross_file_elision")]
    fn argument(&self) -> Option<usize> {
        match self {
            Value::ForeignFunction(TransformFunction::Argument(place)) => Some(*place),
            value => value.foreign()?.argument,
        }
    }

    /// Whether this is an imported binding (or a value computed from one), which
    /// can't be evaluated without reading another file.
    pub(crate) fn is_import(&self) -> bool {
        matches!(
            self,
            Value::Reference {
                kind: RefKind::Import { .. } | RefKind::Unknown { cause: Unread::Import, .. },
                ..
            } | Value::Module { is_read: false, .. }
        )
    }

    /// Whether this is an import that no resolver found, or another value that ngtsc may have
    /// and the evaluator can't tell (see [`RefKind::Unknown`]).
    pub(crate) fn is_unread(&self) -> bool {
        self.is_computed_unread()
            || matches!(self, Value::Reference { kind: RefKind::Import { target: None, .. }, .. })
    }

    /// Whether this is [`RefKind::Unknown`]: computed from something unread, such as `x()`. A
    /// module that isn't read is no object of its exports for certain, or a reference.
    pub(crate) fn is_computed_unread(&self) -> bool {
        matches!(
            self,
            Value::Reference { kind: RefKind::Unknown { .. }, .. }
                | Value::Module { is_read: false, .. }
        )
    }

    /// Whether ngtsc has this value too: it's neither unread nor a name declared outside the file.
    pub(crate) fn is_known(&self) -> bool {
        !self.is_unread() && !self.is_ambient()
    }

    /// Whether this is a name declared outside the file (see [`RefKind::Ambient`]).
    pub(crate) fn is_ambient(&self) -> bool {
        matches!(self, Value::Reference { kind: RefKind::Ambient, .. })
    }

    /// Whether this stands for any number of values (see [`RefKind::Unknown`]).
    fn is_unread_spread(&self) -> bool {
        matches!(self, Value::Reference { kind: RefKind::Unknown { is_spread: true, .. }, .. })
    }

    /// This value, or for an array those in it and in the arrays there. A `forwardRef` stands for
    /// its value.
    pub(crate) fn listed(&self) -> impl Iterator<Item = &Self> {
        let mut rest = vec![self];
        std::iter::from_fn(move || {
            loop {
                match rest.pop()? {
                    Value::Array(values) => rest.extend(values.iter().rev()),
                    Value::Forward(value) => rest.push(value),
                    value => return Some(value),
                }
            }
        })
    }

    /// The first value in this one, which can be an array or object, that isn't known.
    pub(crate) fn unread_part(&self) -> Option<&Self> {
        let mut rest = std::vec::Vec::new();
        let mut value = self;
        loop {
            match value {
                Value::Array(items) => rest.extend(items.iter().rev()),
                Value::Object(props) => rest.extend(props.iter().rev().map(|prop| &prop.value)),
                Value::Enum { value, .. } => rest.push(value),
                value if !value.is_known() => return Some(value),
                _ => {}
            }
            value = rest.pop()?;
        }
    }

    /// A value that is too much for the evaluator, or for the output.
    pub(crate) fn beyond_limits() -> Self {
        Self::unknown("", Unread::Limit, false)
    }

    fn unknown(name: &str, cause: Unread, is_spread: bool) -> Self {
        Value::Reference { name: name.into(), kind: RefKind::Unknown { cause, is_spread } }
    }

    /// The value of what is computed from this one, when this one isn't known.
    fn if_unread(&self) -> Option<Self> {
        let (name, kind) = match self {
            Value::Reference { name, kind } => (name, kind),
            Value::Module { local, is_read: false, .. } => {
                return Some(Self::unknown(local, Unread::Import, false));
            }
            _ => return None,
        };
        let cause = match kind {
            RefKind::Import { target: None, .. } => Unread::Import,
            RefKind::Ambient | RefKind::Unknown { cause: Unread::GlobalMember, .. } => {
                Unread::Global
            }
            RefKind::Unknown { cause, .. } => *cause,
            _ => return None,
        };
        Some(Self::unknown(name, cause, false))
    }

    /// The value of a member of this one, which isn't an object that the evaluator has.
    fn unread_member(&self) -> Self {
        match self {
            Value::Reference {
                name,
                kind:
                    RefKind::Ambient
                    | RefKind::Unknown { cause: Unread::GlobalMember, is_spread: false },
            } => Self::unknown(name, Unread::GlobalMember, false),
            _ => self.unread_or_dynamic(),
        }
    }

    /// The value of what is computed from this one, when nothing can be.
    fn unread_or_dynamic(&self) -> Self {
        self.if_unread().unwrap_or(Value::Dynamic)
    }

    /// The value of `...x` for this value of `x`, when this one isn't known.
    pub(crate) fn unread_spread(&self) -> Option<Self> {
        let mut value = self.if_unread()?;
        if let Value::Reference { kind: RefKind::Unknown { is_spread, .. }, .. } = &mut value {
            *is_spread = true;
        }
        Some(value)
    }

    /// This value read by an expression that names it in this file. The first
    /// identifier counts, and before `ns.x`.
    fn with_name_in_file(mut self, by: NamedBy) -> Self {
        if let Value::Reference { kind: RefKind::Import { named, .. }, .. } = &mut self
            && !matches!(named, NamedBy::Variable(..))
        {
            *named = by;
        }
        self
    }

    /// For [`ListedOrigins`]: puts the `place` of the identifier that has given this reference
    /// behind its name.
    #[cold]
    fn set_place(&mut self, place: Span) {
        if let Value::Reference { name, kind } = self
            && !matches!(kind, RefKind::Unknown { .. } | RefKind::TypedModule(_))
        {
            name.push_str(&format!("\0{} {}", place.start, place.end));
        }
    }

    /// The place that [`Self::set_place`] has given this reference.
    fn place(&self) -> Option<Span> {
        let Value::Reference { name, .. } = self else { return None };
        let (start, end) = name.split_once('\0')?.1.split_once(' ')?;
        Some(Span::new(start.parse().ok()?, end.parse().ok()?))
    }

    /// Whether nothing can be read from the value: it's dynamic, or a name
    /// declared outside the file or nowhere (`RefKind::Ambient`).
    pub(crate) fn is_dynamic(&self) -> bool {
        matches!(
            self,
            Value::Dynamic | Value::Forward(_) | Value::Reference { kind: RefKind::Ambient, .. }
        )
    }

    /// Whether this is a function expression, which has a value only as the property it's written as.
    fn is_function(&self) -> bool {
        matches!(
            self,
            Value::Function(_)
                | Value::ForeignFunction(_)
                | Value::Reference { kind: RefKind::Unknown { cause: Unread::Function, .. }, .. }
        )
    }

    /// Makes the value of a variable what its name stands for: a function expression isn't
    /// analyzable through that (ngtsc wraps it in a dynamic value for the identifier).
    fn read_by_name(&mut self) {
        if self.is_function() {
            *self = Value::Dynamic;
        }
    }

    pub(crate) fn is_array(&self) -> bool {
        matches!(self, Value::Array(_))
    }

    /// ngtsc's `describeResolvedType`, one level deep like its diagnostics.
    pub(crate) fn describe(&self) -> String {
        self.describe_to(1)
    }

    fn describe_to(&self, depth: u16) -> String {
        match self {
            Value::Null => "null".into(),
            Value::Undefined => "undefined".into(),
            Value::Bool(_) => "boolean".into(),
            Value::Number(_) => "number".into(),
            Value::String(_) => "string".into(),
            Value::Object(_) if depth == 0 => "object".into(),
            Value::Object(props) if props.is_empty() => "{}".into(),
            Value::Object(props) => {
                let mut seen = HashSet::default();
                // Later duplicates win but keep the first key's position, like a Map.
                let entries: std::vec::Vec<String> = props
                    .iter()
                    .filter(|p| seen.insert(p.key.as_str()))
                    .map(|p| {
                        let value = self.prop(&p.key).map_or(&p.value, |p| &p.value);
                        format!("{}: {}", quote_key(&p.key), value.describe_to(depth - 1))
                    })
                    .collect();
                format!("{{ {} }}", entries.join("; "))
            }
            Value::Array(_) if depth == 0 => "Array".into(),
            Value::Array(items) => format!(
                "[{}]",
                items
                    .iter()
                    .map(|v| v.describe_to(depth - 1))
                    .collect::<std::vec::Vec<_>>()
                    .join(", ")
            ),
            Value::Module { .. } => "(module)".into(),
            Value::Forward(value) => value.describe_to(depth),
            _ if self.is_foreign_module() => "(module)".into(),
            _ if self.is_dynamic() || self.is_computed_unread() => {
                "(not statically analyzable)".into()
            }
            Value::Reference { kind: RefKind::TypedModule(_), .. } => "unknown".into(),
            Value::Reference { name, .. } => {
                self.foreign_name(name).unwrap_or("(anonymous)").to_string()
            }
            Value::Enum { name, .. } => name.clone(),
            Value::Builtin(_) => "Function".into(),
            Value::Dynamic | Value::Function(_) | Value::ForeignFunction(_) => {
                "(not statically analyzable)".into()
            }
        }
    }

    /// The chained line ngtsc's `createValueHasWrongTypeError` adds after a message.
    pub(crate) fn wrong_type_suffix(&self) -> String {
        match self {
            Value::Forward(value) => value.wrong_type_suffix(),
            Value::Function(_) | Value::ForeignFunction(_) => {
                " Value could not be determined statically.".into()
            }
            _ if self.is_dynamic() || self.is_computed_unread() => {
                " Value could not be determined statically.".into()
            }
            Value::Reference { kind: RefKind::TypedModule(_), .. } => {
                " Value is of type 'unknown'.".into()
            }
            Value::Reference { name, .. } if !self.is_foreign_module() => {
                match self.foreign_name(name) {
                    Some(name) => format!(" Value is a reference to '{name}'."),
                    None => " Value is a reference to an anonymous declaration.".into(),
                }
            }
            _ => format!(" Value is of type '{}'.", self.describe()),
        }
    }

    /// The declaration in another file that the value refers to.
    #[cfg(feature = "cross_file_elision")]
    fn foreign(&self) -> Option<&ForeignRef> {
        match self {
            Value::Reference { kind: RefKind::Import { target, .. }, .. } => target.as_deref(),
            _ => None,
        }
    }

    /// Whether this is a class or function of another file that has no name there.
    pub(crate) fn is_nameless_import(&self) -> bool {
        #[cfg(feature = "cross_file_elision")]
        return self
            .foreign()
            .is_some_and(|target| !target.path.is_empty() && target.declared_name().is_none());
        #[cfg(not(feature = "cross_file_elision"))]
        false
    }

    /// Whether the value is another module as an object of its exports.
    fn is_foreign_module(&self) -> bool {
        #[cfg(feature = "cross_file_elision")]
        return self.foreign().is_some_and(|target| target.path.is_empty());
        #[cfg(not(feature = "cross_file_elision"))]
        false
    }

    /// The name of the declaration that the value, a reference `name`, refers
    /// to. `None` for one without a name.
    fn foreign_name<'n>(&'n self, name: &'n str) -> Option<&'n str> {
        #[cfg(feature = "cross_file_elision")]
        if let Some(target) = self.foreign() {
            return target.declared_name();
        }
        Some(name)
    }

    /// ngtsc's `createValueHasWrongTypeError`: `message`, reported at `span`,
    /// and a line that describes the value. Where this file declares what the
    /// value refers to, that declaration is related information.
    #[cold]
    pub(crate) fn wrong_type_error(
        &self,
        message: &str,
        span: Span,
        scope: &FileScope<'_>,
    ) -> FatalError {
        FatalError::new(
            ErrorCode::ValueHasWrongType,
            format!("{message}{}", self.wrong_type_suffix()),
            span,
        )
        .with_related(
            self.declaration_name(scope).map(|name| (name, "Reference is declared here.".into())),
        )
    }

    /// The name in the declaration a reference resolves to (or the declaration,
    /// when it has no identifier for a name), if this file has it.
    fn declaration_name(&self, scope: &FileScope<'_>) -> Option<Span> {
        let Value::Reference { name, kind } = self else { return None };
        match kind {
            RefKind::Function(function, _) => {
                let scope = scope.scope_of(*function);
                if scope.is_top_level_function(name, function) {
                    let first = scope.first_functions.get(name.as_str())?;
                    return first.id.as_ref().map(|id| id.span);
                }
                scope.first_static_method(function).map(|m| name_node(&m.key, m.span))
            }
            RefKind::Class(class) => Some(class.id.as_ref().map_or(class.span, |id| id.span)),
            RefKind::StaticMember(_, name) | RefKind::Namespace(_, name) => Some(*name),
            RefKind::Other => {
                match scope.declarations(scope.home_block(name)).variables.get(name.as_str()) {
                    Some(Variable::Declared(_)) => scope
                        .declarations(scope.home_block(name))
                        .declaration_spans
                        .get(name.as_str())
                        .map(|declarator| Span::sized(declarator.start, name.len() as u32)),
                    _ => None,
                }
            }
            RefKind::Import { .. }
            | RefKind::Global
            | RefKind::Ambient
            | RefKind::Unknown { .. }
            | RefKind::TypedModule(_) => None,
        }
    }

    /// JavaScript truthiness. Arrays, objects and references are objects.
    fn truthy(&self) -> bool {
        match self {
            Value::Null | Value::Undefined => false,
            Value::Bool(b) => *b,
            Value::Number(n) => *n != 0.0 && !n.is_nan(),
            Value::String(s) => !s.is_empty(),
            _ => true,
        }
    }

    /// Whether the value, which isn't dynamic, is truthy, or else the value of what that decides.
    /// A reference is truthy, but not one that can have the value of its type (see
    /// [`RefKind::Ambient`]).
    fn truth(&self) -> Result<bool, Self> {
        self.if_unread().map_or_else(|| Ok(self.truthy()), Err)
    }

    /// Whether the value is truthy, when ngtsc can tell (a reference is).
    pub(crate) fn known_truthy(&self) -> Option<bool> {
        (!self.is_dynamic() && self.is_known()).then(|| self.truthy())
    }

    /// A rough size, to charge for copying the value, or more than there is fuel for a value that
    /// nests more than `levels` deep.
    fn weight(&self, levels: u16) -> u32 {
        let Some(levels) = levels.checked_sub(1) else { return u32::MAX };
        let mut weight = 1u32;
        match self {
            Value::Array(items)
            | Value::Builtin(Builtin::ArraySlice(items) | Builtin::ArrayConcat(items)) => {
                for item in items {
                    weight = weight.saturating_add(item.weight(levels));
                }
            }
            Value::Object(props) => {
                for prop in props {
                    weight = weight.saturating_add(prop.value.weight(levels));
                }
            }
            Value::Enum { value, .. } => weight = weight.saturating_add(value.weight(levels)),
            Value::String(text) => {
                let size = u32::try_from(text.len() / 16).unwrap_or(u32::MAX);
                weight = weight.saturating_add(size);
            }
            _ => {}
        }
        weight
    }
}

/// ngtsc's `identifierOfNode` for a class member at `span`: its name when
/// that's an identifier, or else the member.
fn name_node(key: &PropertyKey<'_>, span: Span) -> Span {
    if matches!(key, PropertyKey::StaticIdentifier(_)) { key.span() } else { span }
}

fn quote_key(key: &str) -> String {
    if !key.is_empty() && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '_') {
        key.to_string()
    } else {
        format!("'{}'", key.replace('\'', "\\'"))
    }
}

/// An enum's name, and the name and value of each member.
type CoreEnum = (&'static str, &'static [(&'static str, f64)]);

/// The enums of `@angular/core` that decorator metadata takes a member of.
const CORE_ENUMS: &[CoreEnum] = &[
    (
        "ViewEncapsulation",
        &[
            ("Emulated", 0.0),
            ("None", 2.0),
            ("ShadowDom", 3.0),
            ("ExperimentalIsolatedShadowDom", 4.0),
        ],
    ),
    ("ChangeDetectionStrategy", &[("OnPush", 0.0), ("Default", 1.0), ("Eager", 1.0)]),
];

/// The enum in [`CORE_ENUMS`] that `module` exports as `name`.
fn core_enum(module: &str, name: &str) -> Option<CoreEnum> {
    CORE_ENUMS.iter().copied().find(|(core_enum, _)| module == CORE && *core_enum == name)
}

/// The name of a member of one of `@angular/core`'s enums that metadata can have, as
/// [`StaticValue::Enum::core_member`] has it.
#[cfg(feature = "cross_file_elision")]
pub fn core_enum_member(name: &str, member: &str) -> Option<&'static str> {
    let (_, members) = core_enum(CORE, without_alias(name))?;
    members.iter().map(|(known, _)| *known).find(|known| *known == member)
}

/// The name of an export of `@angular/core` without the number that the bundler of its declarations
/// can add: `ViewEncapsulation$1` (`isAngularCoreReferenceWithPotentialAliasing`).
fn without_alias(name: &str) -> &str {
    let number = name.rfind('$').map(|dollar| (dollar, &name[dollar + 1..]));
    match number {
        Some((dollar, number))
            if !number.is_empty() && number.bytes().all(|digit| digit.is_ascii_digit()) =>
        {
            &name[..dollar]
        }
        _ => name,
    }
}

/// ngtsc's `resolveEnumValue`: the member of `@angular/core`'s enum `name` that
/// `expr` evaluates to, or else its value.
pub fn evaluate_core_enum<'a>(
    expr: &'a Expression<'a>,
    name: &str,
    consts: &super::StringConsts<'a>,
) -> Result<&'static str, Value<'a>> {
    match Evaluator::new(consts).evaluate(expr) {
        Value::Enum { name: of, core_member: Some(member), .. } if without_alias(&of) == name => {
            Ok(member)
        }
        value => Err(value),
    }
}

/// `expr` as the boolean ngtsc's evaluator reads, or else its value.
pub fn evaluate_boolean<'a>(
    expr: &'a Expression<'a>,
    consts: &super::StringConsts<'a>,
) -> Result<bool, Value<'a>> {
    if let Expression::BooleanLiteral(literal) = expr {
        return Ok(literal.value);
    }
    match Evaluator::new(consts).evaluate(expr) {
        Value::Bool(value) => Ok(value),
        value => Err(value),
    }
}

/// Variables that the library of the DOM, or Node's typings, declare. Whatever a
/// project declares by these names instead, ngtsc has no value for a member of it, or a call.
const HOST_GLOBALS: &[&str] = &[
    "console",
    "crypto",
    "document",
    "history",
    "localStorage",
    "location",
    "navigator",
    "performance",
    "process",
    "screen",
    "self",
    "sessionStorage",
    "window",
];

/// The `declare var` / `declare function` / `declare namespace` globals of
/// TypeScript's ES2022 library (lib.es5.d.ts ... lib.es2022.*.d.ts), which
/// ngtsc resolves to a reference to their declaration. Other globals (the
/// DOM's, a project's `.d.ts`) depend on the program, and are
/// [`RefKind::Ambient`].
const ES_GLOBALS: &[&str] = &[
    "AggregateError",
    "Array",
    "ArrayBuffer",
    "Atomics",
    "BigInt",
    "BigInt64Array",
    "BigUint64Array",
    "Boolean",
    "DataView",
    "Date",
    "decodeURI",
    "decodeURIComponent",
    "encodeURI",
    "encodeURIComponent",
    "Error",
    "escape",
    "eval",
    "EvalError",
    "FinalizationRegistry",
    "Float32Array",
    "Float64Array",
    "Function",
    "Infinity",
    "Int16Array",
    "Int32Array",
    "Int8Array",
    "Intl",
    "isFinite",
    "isNaN",
    "JSON",
    "Map",
    "Math",
    "NaN",
    "Number",
    "Object",
    "parseFloat",
    "parseInt",
    "Promise",
    "Proxy",
    "RangeError",
    "ReferenceError",
    "Reflect",
    "RegExp",
    "Set",
    "SharedArrayBuffer",
    "String",
    "Symbol",
    "SyntaxError",
    "TypeError",
    "Uint16Array",
    "Uint32Array",
    "Uint8Array",
    "Uint8ClampedArray",
    "unescape",
    "URIError",
    "WeakMap",
    "WeakRef",
    "WeakSet",
];

/// Generic types of the same library that are no values.
const ES_TYPES: &[&str] = &[
    "Awaited",
    "Exclude",
    "Extract",
    "InstanceType",
    "Iterable",
    "NonNullable",
    "Omit",
    "Parameters",
    "Partial",
    "Pick",
    "Readonly",
    "ReadonlyArray",
    "ReadonlyMap",
    "ReadonlySet",
    "Record",
    "Required",
    "ReturnType",
];

/// Whether `name` is a global of [`ES_GLOBALS`].
pub(crate) fn is_es_global(name: &str) -> bool {
    ES_GLOBALS.contains(&name)
}

/// The globals in [`ES_GLOBALS`] declared as functions (`declare function`),
/// each with a single signature, and the type of its first parameter as
/// TypeScript's `lib.es5.d.ts` declares it; the others are `declare var`s.
const ES_GLOBAL_FUNCTIONS: &[(&str, &str)] = &[
    ("decodeURI", "string"),
    ("decodeURIComponent", "string"),
    ("encodeURI", "string"),
    ("encodeURIComponent", "string | number | boolean"),
    ("escape", "string"),
    ("eval", "string"),
    ("isFinite", "number"),
    ("isNaN", "number"),
    ("parseFloat", "string"),
    ("parseInt", "string"),
    ("unescape", "string"),
];

/// The first parameter type of [`ES_GLOBAL_FUNCTIONS`]'s `name`.
pub(crate) fn es_global_function_param(name: &str) -> Option<&'static str> {
    ES_GLOBAL_FUNCTIONS.iter().find(|(n, _)| *n == name).map(|(_, ty)| *ty)
}

/// Bounds a chain of import-equals aliases (`import A = B; import B = A;`).
const MAX_ALIASES: u16 = 64;

/// Bounds expression nesting (including calls), to keep deeply nested values
/// off the end of the stack; an unoptimized build uses up to 2.4 KiB per level
/// (`tests/evaluator_stack_test.rs`). Chains of consts don't nest (see
/// [`Evaluator::evaluate_dependencies`]).
pub const MAX_DEPTH: u16 = 500;

/// Bounds how deep values nest, which [`MAX_DEPTH`] doesn't when each is in the next one
/// (`const B = [A]; const C = [B]`). What reads all of a value has to do so without recursion, or
/// with little stack for a level. ngtsc overflows its stack before that.
const MAX_NESTING: u16 = 4_000;

/// Bounds how deep values for another file nest. What converts them recurses, with up to 1.9 KiB
/// of stack per level in an unoptimized build.
#[cfg(feature = "cross_file_elision")]
const MAX_FOREIGN_NESTING: u16 = MAX_DEPTH;

/// Bounds the total work of one evaluator: values that grow exponentially
/// (`const B = [...A, ...A]`, `const B = A + A`, recursive calls) become dynamic
/// instead of hanging or taking all memory.
const FUEL: u32 = 1 << 22;

/// Parameter bindings of the function being evaluated, or the members of the
/// enum whose initializers are being evaluated.
#[derive(Default)]
struct Frame<'a> {
    bindings: HashMap<&'a str, Binding<'a>>,
    /// Evaluating the body of a called function, whose parameters, `this` and
    /// `arguments` don't exist where the metadata is compiled.
    in_call: bool,
    /// The namespace block the code being evaluated is written in, whose
    /// names resolve before the top level's (`None`: the top level).
    block: Option<usize>,
}

impl Frame<'_> {
    /// The frame for code written directly in `block`.
    fn at(block: Option<usize>) -> Self {
        Self { block, ..Self::default() }
    }
}

/// Counts one of [`Evaluator::entered`] while it lives.
struct Entered<'e>(&'e Cell<u16>);

impl Drop for Entered<'_> {
    fn drop(&mut self) {
        self.0.update(|entered| entered - 1);
    }
}

/// A variable or enum the evaluator caches: the namespace block that declares
/// it (`None`: the top level) and its name.
type Slot<'a> = (Option<usize>, &'a str);

/// The variables and enums that `root` needs, and what those need.
struct Dependencies<'a> {
    root: Slot<'a>,
    /// Those that are looked at, and whether what they mention is on top of them.
    stack: std::vec::Vec<(Slot<'a>, bool)>,
    /// All that were on the stack but the `root`.
    seen: HashSet<Slot<'a>>,
}

impl<'a> Dependencies<'a> {
    fn of(root: Slot<'a>) -> Self {
        Self { root, stack: vec![(root, false)], seen: HashSet::default() }
    }
}

/// The value of a [`Slot`].
struct Stored<'a> {
    value: Value<'a>,
    weight: u32,
    /// See [`Evaluator::is_circular`].
    circular: bool,
}

/// A name bound in a [`Frame`].
#[derive(Clone)]
struct Binding<'a> {
    value: Value<'a>,
    /// For a parameter, the argument it was passed, when that can be written
    /// where the metadata is compiled (see [`Evaluator::origin`]).
    origin: Option<&'a Expression<'a>>,
    /// For a rest parameter, where each of its elements was written, like
    /// `origin` (see [`Evaluator::element_origins`]).
    elements: Option<std::vec::Vec<Option<&'a Expression<'a>>>>,
}

impl<'a> Binding<'a> {
    fn new(value: Value<'a>, origin: Option<&'a Expression<'a>>) -> Self {
        Self { value, origin, elements: None }
    }
}

/// A property key or index, as ngtsc's `accessHelper` receives it.
#[derive(Clone, Copy)]
enum Key<'k> {
    Str(&'k str),
    Num(f64),
}

impl Key<'_> {
    fn text(&self) -> Cow<'_, str> {
        match self {
            Key::Str(s) => Cow::Borrowed(s),
            Key::Num(n) => Cow::Owned(format_number_like_js(*n)),
        }
    }
}

/// The arguments of a call.
#[derive(Default)]
struct Passed<'a> {
    values: std::vec::Vec<Value<'a>>,
    /// Where each of them was written (see [`Evaluator::origin`]).
    origins: std::vec::Vec<Option<&'a Expression<'a>>>,
    /// The function expression that each of the first ones is. Passed as an argument (or as a
    /// default value) it stays analyzable in the parameter it's bound to, as ngtsc binds the
    /// value as it is; but not after a spread, or in a rest parameter.
    functions: std::vec::Vec<Option<Value<'a>>>,
}

impl<'a> Passed<'a> {
    /// Arguments that this file doesn't have, only their `values`.
    fn new(values: std::vec::Vec<Value<'a>>) -> Self {
        Self { values, ..Self::default() }
    }

    /// What follows an unknown number of arguments can be for any parameter.
    fn unknown_from(&self) -> Option<usize> {
        self.values.iter().position(Value::is_unread_spread)
    }

    /// Whether the default of a parameter counts instead of the argument at `i`. `unknown`: see
    /// [`Self::unknown_from`].
    fn is_default(&self, i: usize, unknown: Option<usize>) -> bool {
        unknown.is_none_or(|at| at > i)
            && matches!(self.values.get(i), None | Some(Value::Undefined))
    }

    /// Binds a parameter to the argument at `i`.
    #[inline(never)]
    fn bind(
        &self,
        scope: &mut Frame<'a>,
        pattern: &'a BindingPattern<'a>,
        i: usize,
        unknown: Option<usize>,
    ) {
        if let Some(at) = unknown.filter(|at| *at <= i) {
            let unknown = self.values[at].if_unread().unwrap_or(Value::Undefined);
            return bind_value(scope, pattern, unknown, None);
        }
        let function = self.functions.get(i).cloned().flatten();
        let value = function.or_else(|| self.values.get(i).cloned()).unwrap_or(Value::Undefined);
        bind_value(scope, pattern, value, self.origins.get(i).copied().flatten());
    }

    /// Binds a rest parameter to the arguments from `start` on.
    #[inline(never)]
    fn bind_rest(&self, scope: &mut Frame<'a>, pattern: &'a BindingPattern<'a>, start: usize) {
        let values = self.values.get(start..).map_or_else(std::vec::Vec::new, <[_]>::to_vec);
        let origins = self.origins.get(start..).map_or_else(std::vec::Vec::new, <[_]>::to_vec);
        let binding =
            Binding { value: Value::Array(values), origin: None, elements: Some(origins) };
        bind(scope, pattern, binding);
    }
}

/// How much an evaluator has left for what it calls in another file. How deep
/// it is counts anew there: the [`ImportValueResolver`] bounds the stack.
#[cfg(feature = "cross_file_elision")]
pub struct Budget {
    fuel: Cell<u32>,
}

pub(crate) struct Evaluator<'s, 'a> {
    /// The file's declarations are only looked at when an identifier is resolved.
    consts: &'s super::StringConsts<'a>,
    /// Variables and enums already evaluated (with their weight), so a chain
    /// of consts that each reference the previous one several times stays
    /// linear. `None` while one is being evaluated, which makes a circular
    /// reference dynamic (ngtsc overflows its stack on those).
    variables: RefCell<HashMap<Slot<'a>, Option<Stored<'a>>>>,
    fuel: Cell<u32>,
    /// See [`Self::is_circular`].
    circular: Cell<bool>,
    /// How many functions, static members and aliases are being evaluated, each in the one before.
    entered: Cell<u16>,
    calls: ReadCalls,
    /// Whether other files are read (see [`Evaluator::this_file`]).
    #[cfg(feature = "cross_file_elision")]
    reads_imports: bool,
    /// The list that is evaluated for [`ListedOrigins`].
    places_in: Option<Span>,
}

/// ngtsc's `Reference.getOriginForDiagnostics`: which identifiers of a list have given the
/// references in it.
#[derive(Default)]
pub(crate) struct ListedOrigins<'a> {
    /// The last list, and its value with their places.
    list: RefCell<Option<(Span, Value<'a>)>>,
}

impl<'a> ListedOrigins<'a> {
    /// The identifier in `list` that has given the reference at `indices`: in the array, in the
    /// one there, and so on. In an object, the reference is the property `key`. `None` when no
    /// identifier has, as in `[ns.X]` and `[...LIST]`.
    ///
    /// The reference is told from others to the same class: in `[on ? A : A]` and `[second(A, A)]`,
    /// one of the names has given it. `evaluator` is the one that reads the list.
    pub(crate) fn find(
        &self,
        list: &'a Expression<'a>,
        indices: impl IntoIterator<Item = usize>,
        key: &str,
        evaluator: &Evaluator<'_, 'a>,
    ) -> Option<Span> {
        let span = list.span();
        let mut last = self.list.borrow_mut();
        if last.as_ref().is_none_or(|(last, _)| *last != span) {
            *last = Some((span, evaluator.with_places(list)));
        }
        let mut value = &last.as_ref()?.1;
        let mut indices = indices.into_iter();
        loop {
            value = match value {
                Value::Array(values) => values.get(indices.next()?)?,
                Value::Forward(value) => value,
                Value::Reference { .. } => return value.place(),
                value => &value.prop(key)?.value,
            };
        }
    }
}

impl<'s, 'a> Evaluator<'s, 'a> {
    pub(crate) fn new(consts: &'s super::StringConsts<'a>) -> Self {
        Self {
            consts,
            variables: RefCell::default(),
            fuel: Cell::new(FUEL),
            circular: Cell::new(false),
            entered: Cell::new(0),
            calls: ReadCalls::default(),
            #[cfg(feature = "cross_file_elision")]
            reads_imports: true,
            places_in: None,
        }
    }

    /// An evaluator that reads no other file, for a check that only looks at
    /// what this one declares: an import stays a reference to an unknown
    /// value, whatever it is.
    pub(crate) fn this_file(consts: &'s super::StringConsts<'a>) -> Self {
        Self {
            calls: ReadCalls { forward_refs: true, modules: false },
            #[cfg(feature = "cross_file_elision")]
            reads_imports: false,
            ..Self::new(consts)
        }
    }

    /// This evaluator without ngtsc's forward-ref resolver.
    pub(crate) fn without_forward_refs(self) -> Self {
        Self { calls: ReadCalls { forward_refs: false, ..self.calls }, ..self }
    }

    /// This evaluator with ngtsc's resolver for a `ModuleWithProviders`, which `imports` and
    /// `exports` have: see [`RefKind::TypedModule`].
    pub(crate) fn reads_modules(self) -> Self {
        Self { calls: ReadCalls { modules: true, ..self.calls }, ..self }
    }

    #[cfg(feature = "cross_file_elision")]
    fn resolver(&self) -> Option<&'s dyn ImportValueResolver> {
        self.consts.resolver().filter(|_| self.reads_imports)
    }

    /// Whether the classes are only checked (see
    /// [`ImportValueResolver::checks_only`]).
    fn checks_only(&self) -> bool {
        #[cfg(feature = "cross_file_elision")]
        return self.resolver().is_some_and(|resolver| resolver.checks_only());
        #[cfg(not(feature = "cross_file_elision"))]
        false
    }

    /// Whether what isn't read has no value for ngtsc either: for the index of a project, once it
    /// has the other files.
    fn knows_all(&self) -> bool {
        #[cfg(feature = "cross_file_elision")]
        return self
            .resolver()
            .is_some_and(|resolver| resolver.checks_only() && resolver.is_final());
        #[cfg(not(feature = "cross_file_elision"))]
        false
    }

    /// The value of `name`, which isn't read.
    #[cold]
    fn unread(&self, name: &str, cause: Unread) -> Value<'a> {
        if self.knows_all() { Value::Dynamic } else { Value::unknown(name, cause, false) }
    }

    /// An evaluator with ngtsc's forward-ref resolver: `forwardRef(() => X)`
    /// is a [`Value::Forward`] when `X` is a reference.
    pub(crate) fn with_forward_refs(consts: &'s super::StringConsts<'a>) -> Self {
        Self { calls: ReadCalls { forward_refs: true, modules: false }, ..Self::new(consts) }
    }

    /// A string value; a lone surrogate (`'\uD800'`) is stored as
    /// [`crate::util::lone_surrogate`] describes.
    fn string(&self, value: JSStr<'_>) -> Value<'a> {
        Value::String(js_str_to_str(value).into_owned())
    }

    pub(crate) fn evaluate(&self, expr: &'a Expression<'a>) -> Value<'a> {
        self.circular.set(false);
        let value = self.eval(expr, 0, &self.home());
        if self.is_circular() {
            self.consts.found_circular(expr.span());
        }
        value
    }

    /// Whether what was evaluated last needs its own value, as in `const A = [...A]`, however many
    /// variables, functions, static members or files are in between. ngtsc overflows its stack
    /// there, and the circular part is a dynamic value here.
    ///
    /// The same goes for functions that call each other more than [`MAX_DEPTH`] deep, which mostly
    /// never end.
    pub(crate) fn is_circular(&self) -> bool {
        self.circular.get()
    }

    /// The value of something that can't be told since it needs itself. Nothing more is evaluated:
    /// each part of it can need itself several times.
    #[cold]
    fn never_ends(&self) -> Value<'a> {
        self.circular.set(true);
        self.fuel.set(0);
        Value::Dynamic
    }

    /// The value of something that is nested more than [`MAX_DEPTH`] deep: as code is written, or
    /// because it is evaluated in itself.
    #[cold]
    fn too_deep(&self) -> Value<'a> {
        if self.entered.get() > 1 { self.never_ends() } else { self.beyond_limits() }
    }

    /// The value of something that takes more fuel than there is.
    #[cold]
    fn beyond_limits(&self) -> Value<'a> {
        // The index has an error for it.
        if self.is_circular() || self.checks_only() {
            Value::Dynamic
        } else {
            Value::beyond_limits()
        }
    }

    /// For what is evaluated while the result lives: it is written elsewhere, and only its depth
    /// tells that it needs itself.
    fn enter(&self) -> Entered<'_> {
        self.entered.update(|entered| entered + 1);
        Entered(&self.entered)
    }

    /// `value`, read from another file.
    #[cfg(feature = "cross_file_elision")]
    fn foreign(&self, value: Option<StaticValue>) -> Option<StaticValue> {
        if matches!(value, Some(StaticValue::Circular)) {
            self.never_ends();
        }
        value
    }

    /// `value`, read from another file, as the value of `name` here.
    #[cfg(feature = "cross_file_elision")]
    fn foreign_value(&self, value: Option<&StaticValue>, name: &str) -> Value<'a> {
        value.map_or_else(
            || self.unread(name, Unread::Import),
            |value| match value {
                StaticValue::Function(_) => Value::Dynamic,
                value => value.to_value(name, self.calls),
            },
        )
    }

    /// `value`, which this has evaluated last, for a reader in another file (see
    /// [`Value::as_static`]).
    #[cfg(feature = "cross_file_elision")]
    pub(crate) fn to_static(&self, value: &Value<'a>, file: &str) -> Option<StaticValue> {
        if self.is_circular() {
            return Some(StaticValue::Circular);
        }
        value.as_static(file, self.consts)
    }

    /// The value `name` resolves to where the metadata is read. Used by
    /// cross-file value resolution to read an export by its name.
    pub(crate) fn evaluate_name(&self, name: &'a str) -> Value<'a> {
        self.circular.set(false);
        self.identifier(name, 0, &self.home())
    }

    /// The value of `list` for [`ListedOrigins`].
    #[cold]
    fn with_places(&self, list: &'a Expression<'a>) -> Value<'a> {
        let evaluator = Self {
            calls: self.calls,
            #[cfg(feature = "cross_file_elision")]
            reads_imports: self.reads_imports,
            places_in: Some(list.span()),
            ..Self::new(self.consts)
        };
        evaluator.eval(list, 0, &evaluator.home())
    }

    /// The frame for code written in the metadata.
    fn home(&self) -> Frame<'a> {
        Frame::at(self.consts.scope().home)
    }

    /// `expr` (evaluated in `frame`) as it can be written where the metadata is
    /// compiled. Outside a called function that's `expr` itself. In one, a
    /// parameter stands for the argument it was passed (ngtsc emits the
    /// identifier the argument's reference was first named by, or the argument
    /// itself); any other expression is kept only if it doesn't use the
    /// function's parameters, `this` or `arguments`, which don't exist there.
    ///
    /// The same goes for an expression written in a namespace: it's kept only
    /// if it doesn't use the namespace's declarations, which aren't in scope
    /// at the top level either.
    fn origin(&self, expr: &'a Expression<'a>, frame: &Frame<'a>) -> Option<&'a Expression<'a>> {
        if !frame.in_call && (frame.block.is_none() || frame.block == self.consts.scope().home) {
            return Some(expr);
        }
        if let Expression::Identifier(id) = expr
            && let Some(binding) = frame.bindings.get(id.name.as_str())
        {
            return binding.origin;
        }
        // `args[1]`, with `args` a parameter: the element's own origin.
        if let Expression::ComputedMemberExpression(m) = expr
            && let Expression::Identifier(id) = &m.object
            && frame.bindings.contains_key(id.name.as_str())
        {
            return match self.eval(&m.expression, 0, frame) {
                Value::Number(i) if i >= 0.0 && i.fract() == 0.0 => self
                    .element_origins(&m.object, frame)
                    .and_then(|elements| elements.get(i as usize).copied().flatten()),
                _ => None,
            };
        }
        let mut uses = UsesFrame::new(frame, self.consts.scope());
        uses.visit_expression(expr);
        (!uses.found).then_some(expr)
    }

    /// Where each element of the array `expr` (evaluated in `frame`) was
    /// written, as [`Self::origin`] gives it, when that's known: for an array
    /// literal, a top-level variable initialized with one, or a parameter
    /// passed one (a rest parameter gets its arguments'). One entry per value
    /// [`Self::spread`] gives for `expr`.
    fn element_origins(
        &self,
        expr: &'a Expression<'a>,
        frame: &Frame<'a>,
    ) -> Option<std::vec::Vec<Option<&'a Expression<'a>>>> {
        self.element_origins_at(expr, frame, 0)
    }

    fn element_origins_at(
        &self,
        expr: &'a Expression<'a>,
        frame: &Frame<'a>,
        depth: u16,
    ) -> Option<std::vec::Vec<Option<&'a Expression<'a>>>> {
        // Bounded like `eval`: cycles (`const A = [...A]`) and arrays that grow
        // exponentially give up instead of overflowing or hanging.
        if depth > MAX_DEPTH || !self.spend(1) {
            return None;
        }
        let depth = depth + 1;
        match expr {
            Expression::ParenthesizedExpression(e) => {
                self.element_origins_at(&e.expression, frame, depth)
            }
            Expression::TSAsExpression(e) => self.element_origins_at(&e.expression, frame, depth),
            Expression::TSNonNullExpression(e) => {
                self.element_origins_at(&e.expression, frame, depth)
            }
            Expression::ArrayExpression(arr) => {
                let mut origins = std::vec::Vec::new();
                for el in &arr.elements {
                    match el {
                        ArrayExpressionElement::SpreadElement(spread) => {
                            let inner = self.element_origins_at(&spread.argument, frame, depth)?;
                            if !self.spend(inner.len() as u32) {
                                return None;
                            }
                            origins.extend(inner);
                        }
                        ArrayExpressionElement::Elision(_) => origins.push(None),
                        _ => origins.push(self.origin(el.to_expression(), frame)),
                    }
                }
                Some(origins)
            }
            Expression::Identifier(id) => {
                let name = id.name.as_str();
                if let Some(binding) = frame.bindings.get(name) {
                    return match &binding.elements {
                        Some(elements) => Some(elements.clone()),
                        // An origin is written where the metadata is compiled.
                        None => self.element_origins_at(binding.origin?, &self.home(), depth),
                    };
                }
                let scope = self.consts.scope();
                // A namespace's declarations are written where they don't
                // resolve at the top level.
                let block = frame.block.and_then(|from| scope.declaring_block(from, name));
                if block.is_some() && block != scope.home_block(name) {
                    return None;
                }
                match scope.declarations(block).variables.get(name)? {
                    // Top-level declarations don't see the caller's parameters.
                    Variable::Init(init, path) if path.is_empty() => {
                        self.element_origins_at(init, &Frame::at(block), depth)
                    }
                    _ => None,
                }
            }
            _ => None,
        }
    }

    /// `value`, a copy of one that can be read again, for what it takes of the fuel.
    fn copy(&self, value: Value<'a>) -> Value<'a> {
        if self.spend(value.weight(MAX_NESTING)) { value } else { self.beyond_limits() }
    }

    /// Use up `amount` of the fuel; `false` once it has run out.
    fn spend(&self, amount: u32) -> bool {
        let left = self.fuel.get();
        self.fuel.set(left.saturating_sub(amount));
        left >= amount
    }

    /// Evaluates `expr`.
    ///
    /// Each level of nesting takes the stack frames of the functions that lead back here, and an
    /// unoptimized build has a place in them for every value of every branch. So these functions
    /// only evaluate the parts of an expression, one kind each, and leave what the value of the
    /// whole is to functions that evaluate nothing.
    fn eval(&self, expr: &'a Expression<'a>, depth: u16, frame: &Frame<'a>) -> Value<'a> {
        let (mut expr, mut depth) = (expr, depth);
        loop {
            if depth > MAX_DEPTH || !self.spend(1) {
                return self.cut_off(depth);
            }
            depth += 1;
            expr = match expr {
                Expression::ParenthesizedExpression(e) => &e.expression,
                Expression::TSAsExpression(e) => &e.expression,
                Expression::TSNonNullExpression(e) => &e.expression,
                Expression::ConditionalExpression(c) => match self.branch(c, depth, frame) {
                    Ok(branch) => branch,
                    Err(value) => return value,
                },
                // `a?.b` and `f?.()` evaluate like `a.b` and `f()`.
                Expression::ChainExpression(chain) => match &chain.expression {
                    ChainElement::TSNonNullExpression(e) => &e.expression,
                    ChainElement::CallExpression(call) => return self.call(call, depth, frame),
                    ChainElement::StaticMemberExpression(m) => {
                        return self.static_member_expr(m, depth, frame);
                    }
                    ChainElement::ComputedMemberExpression(m) => {
                        return self.computed_member_expr(m, depth, frame);
                    }
                    ChainElement::PrivateFieldExpression(_) => return Value::Dynamic,
                },
                Expression::Identifier(id) => return self.name(id, depth, frame),
                Expression::TemplateLiteral(tpl) => return self.template(tpl, depth, frame),
                Expression::ArrayExpression(arr) => return self.array(arr, depth, frame),
                Expression::ObjectExpression(obj) => return self.object(obj, depth, frame),
                Expression::StaticMemberExpression(m) => {
                    return self.static_member_expr(m, depth, frame);
                }
                Expression::ComputedMemberExpression(m) => {
                    return self.computed_member_expr(m, depth, frame);
                }
                Expression::CallExpression(call) => return self.call(call, depth, frame),
                Expression::UnaryExpression(u) => return self.unary_expr(u, depth, frame),
                Expression::BinaryExpression(b) => return self.binary_expr(b, depth, frame),
                Expression::LogicalExpression(l) => return self.logical_expr(l, depth, frame),
                _ => return self.primitive(expr),
            };
        }
    }

    /// The value of what is `depth` levels deep, when that is too deep or there is no fuel left.
    #[cold]
    #[inline(never)]
    fn cut_off(&self, depth: u16) -> Value<'a> {
        if depth > MAX_DEPTH { self.too_deep() } else { self.beyond_limits() }
    }

    /// The value of an expression without parts.
    fn primitive(&self, expr: &Expression<'a>) -> Value<'a> {
        match expr {
            Expression::NullLiteral(_) => Value::Null,
            Expression::BooleanLiteral(b) => Value::Bool(b.value),
            Expression::NumericLiteral(n) => Value::Number(n.value),
            Expression::StringLiteral(s) => self.string(s.value),
            // Everything else is syntax ngtsc doesn't evaluate: `satisfies`,
            // `<T>x`, functions, `typeof`, `new`, ...
            _ => Value::Dynamic,
        }
    }

    fn name(&self, id: &'a IdentifierReference<'a>, depth: u16, frame: &Frame<'a>) -> Value<'a> {
        let mut value = self.identifier(id.name.as_str(), depth, frame);
        if let Value::Module { specifier, local, .. } = value {
            value = self.module(specifier, local);
        }
        let mut value = value.with_name_in_file(NamedBy::read(id));
        if self.places_in.is_some_and(|list| list.contains_inclusive(id.span)) {
            value.set_place(id.span);
        }
        value
    }

    /// Forgets that an identifier has given `value`, for [`ListedOrigins`].
    fn forget_place(&self, value: &mut Value<'a>) {
        if self.places_in.is_some()
            && let Value::Reference { name, .. } = value
        {
            *name = without_place(name).into_owned();
        }
    }

    #[inline(never)]
    fn template(&self, tpl: &'a TemplateLiteral<'a>, depth: u16, frame: &Frame<'a>) -> Value<'a> {
        let mut out = String::new();
        for (i, quasi) in tpl.quasis.iter().enumerate() {
            let Some(cooked) = quasi.value.cooked else { return Value::Dynamic };
            out.push_str(&js_str_to_str(cooked));
            if let Some(e) = tpl.expressions.get(i) {
                let value = self.eval(e, depth, frame);
                if let Err(unknown) = add_text(&mut out, value) {
                    return unknown;
                }
            }
        }
        Value::String(out)
    }

    #[inline(never)]
    fn array(&self, arr: &'a ArrayExpression<'a>, depth: u16, frame: &Frame<'a>) -> Value<'a> {
        let mut items = std::vec::Vec::new();
        for el in &arr.elements {
            match el {
                ArrayExpressionElement::SpreadElement(spread) => {
                    items.extend(self.spread(&spread.argument, depth, frame));
                }
                ArrayExpressionElement::Elision(_) => items.push(Value::Dynamic),
                _ => items.push(self.eval(el.to_expression(), depth, frame)),
            }
        }
        Value::Array(items)
    }

    #[inline(never)]
    fn object(&self, obj: &'a ObjectExpression<'a>, depth: u16, frame: &Frame<'a>) -> Value<'a> {
        let mut props = std::vec::Vec::new();
        for prop in &obj.properties {
            let added = match prop {
                ObjectPropertyKind::MethodProperty(_) => Err(Value::Dynamic),
                ObjectPropertyKind::ObjectProperty(p) => self.property(p, depth, frame, &mut props),
                ObjectPropertyKind::SpreadProperty(spread) => {
                    let value = self.eval(&spread.argument, depth, frame);
                    self.add_properties(value, &mut props)
                }
            };
            if let Err(unknown) = added {
                return unknown;
            }
        }
        Value::Object(props)
    }

    /// Adds the property `p` to `props`. `Err` has the value of the object when it has none.
    fn property(
        &self,
        p: &'a ObjectProperty<'a>,
        depth: u16,
        frame: &Frame<'a>,
        props: &mut std::vec::Vec<Prop<'a>>,
    ) -> Result<(), Value<'a>> {
        let key = self.property_key(&p.key, p.key.is_computed(), depth, frame)?;
        let value = if p.shorthand
            && let Expression::Identifier(id) = &p.value
        {
            self.shorthand(p, id, depth, frame)
        } else {
            self.eval_or_function(&p.value, depth, frame)
        };
        self.add_property(p, key, value, frame, props);
        Ok(())
    }

    /// The value of `expr`, which is analyzable when it is a function expression.
    fn eval_or_function(
        &self,
        expr: &'a Expression<'a>,
        depth: u16,
        frame: &Frame<'a>,
    ) -> Value<'a> {
        if is_function(expr) {
            return function_value(expr).unwrap_or(Value::Dynamic);
        }
        self.eval(expr, depth, frame)
    }

    /// The value of `id`, written as the property `p`, `{ transform }`. That reads a parameter as
    /// it is: ngtsc looks a shorthand up by its declaration, which doesn't make a function
    /// expression opaque the way naming it does (see `identifier`).
    #[inline(never)]
    fn shorthand(
        &self,
        p: &'a ObjectProperty<'a>,
        id: &'a IdentifierReference<'a>,
        depth: u16,
        frame: &Frame<'a>,
    ) -> Value<'a> {
        let name = id.name.as_str();
        if let Some(binding) = frame.bindings.get(name) {
            return self.copy(binding.value.clone());
        }
        if let Some(slot) = self.slot(frame.block, name) {
            return self.stored(slot, depth);
        }
        // An import has no value declaration for TypeScript's
        // `getShorthandAssignmentValueSymbol` to find (it returns the alias), so ngtsc
        // can't evaluate `{ transform }` naming one. The same for `import x = ns.y`.
        if self.consts.scope().names_alias(frame.block, name) {
            return Value::Dynamic;
        }
        let mut value = self.eval(&p.value, depth, frame);
        self.forget_place(&mut value);
        value
    }

    fn add_property(
        &self,
        p: &'a ObjectProperty<'a>,
        key: String,
        value: Value<'a>,
        frame: &Frame<'a>,
        props: &mut std::vec::Vec<Prop<'a>>,
    ) {
        let mut expr = &p.value;
        let mut origin = self.origin(&p.value, frame);
        // A shorthand for a variable stands for its initializer
        // (what ngtsc emits, or points its error at).
        if let Expression::Identifier(id) = &p.value
            && p.shorthand
            && !frame.bindings.contains_key(id.name.as_str())
            && let Some((block, name)) = self.slot(frame.block, id.name.as_str())
            && let Some(init) = self.consts.scope().declarations(block).own_initializer(name)
            && matches!(value, Value::Function(_) | Value::ForeignFunction(_) | Value::Dynamic)
        {
            expr = init;
            origin = self.origin(init, &Frame::at(block));
        }
        props.push(Prop { key, value, expr: Some(expr), origin });
    }

    /// Adds the properties of `value` to `props`, for `{ ...value }`. `Err` has the value of the
    /// object when they aren't known.
    #[inline(never)]
    fn add_properties(
        &self,
        value: Value<'a>,
        props: &mut std::vec::Vec<Prop<'a>>,
    ) -> Result<(), Value<'a>> {
        let added = match value {
            Value::Object(inner) => inner,
            value
                if !matches!(value, Value::Module { .. })
                    && let Some(unknown) = value.if_unread() =>
            {
                return Err(unknown);
            }
            // `{ ...ns }` (`import * as ns`): ngtsc merges every export of the
            // `ResolvedModule` into the object's map (interpreter.ts's
            // `visitObjectLiteralExpression`). The resolver enumerates them.
            value => self.module_exports(&value)?,
        };
        if !self.spend(added.len() as u32) {
            return Err(self.beyond_limits());
        }
        props.extend(added);
        Ok(())
    }

    #[inline(never)]
    fn static_member_expr(
        &self,
        m: &'a StaticMemberExpression<'a>,
        depth: u16,
        frame: &Frame<'a>,
    ) -> Value<'a> {
        let object = self.member_object(&m.object, depth, frame);
        if self.is_namespace(&object, &m.object) {
            return self.namespace_member(object, m, depth);
        }
        self.member(object, Key::Str(m.property.name.as_str()), depth)
    }

    /// The value of `object`, written before a name that is read of it.
    fn member_object(
        &self,
        object: &'a Expression<'a>,
        depth: u16,
        frame: &Frame<'a>,
    ) -> Value<'a> {
        // What the module is doesn't matter for a name that it exports.
        if let Expression::Identifier(id) = object {
            return self
                .identifier(id.name.as_str(), depth, frame)
                .with_name_in_file(NamedBy::read(id));
        }
        self.eval(object, depth, frame)
    }

    /// Whether `object`, with this `value`, is an `import * as object`: a member of it is named
    /// `object.x` in the file, unlike one of a variable that holds the module.
    fn is_namespace(&self, value: &Value<'a>, object: &Expression<'a>) -> bool {
        matches!((object, value),
            (Expression::Identifier(id), Value::Module { local, .. }) if id.name == *local)
            && self.consts.names_namespace_members()
    }

    /// The value of `m`, a member of the `module` that [`Self::is_namespace`] is about.
    #[inline(never)]
    fn namespace_member(
        &self,
        module: Value<'a>,
        m: &'a StaticMemberExpression<'a>,
        depth: u16,
    ) -> Value<'a> {
        self.member(module, Key::Str(m.property.name.as_str()), depth)
            .with_name_in_file(NamedBy::Member)
    }

    #[inline(never)]
    fn computed_member_expr(
        &self,
        m: &'a ComputedMemberExpression<'a>,
        depth: u16,
        frame: &Frame<'a>,
    ) -> Value<'a> {
        let object = self.eval(&m.object, depth, frame);
        if matches!(object, Value::Dynamic | Value::Forward(_)) {
            return Value::Dynamic;
        }
        let key = self.eval(&m.expression, depth, frame);
        match &key {
            Value::String(key) => self.member(object, Key::Str(key), depth),
            Value::Number(n) => self.member(object, Key::Num(*n), depth),
            key => key.unread_or_dynamic(),
        }
    }

    /// The branch of `c` that its test takes, or else the value of `c`.
    #[inline(never)]
    fn branch(
        &self,
        c: &'a ConditionalExpression<'a>,
        depth: u16,
        frame: &Frame<'a>,
    ) -> Result<&'a Expression<'a>, Value<'a>> {
        let test = self.eval(&c.test, depth, frame);
        if matches!(test, Value::Dynamic) {
            return Err(Value::Dynamic);
        }
        test.truth().map(|test| if test { &c.consequent } else { &c.alternate })
    }

    #[inline(never)]
    fn unary_expr(&self, u: &'a UnaryExpression<'a>, depth: u16, frame: &Frame<'a>) -> Value<'a> {
        if !matches!(
            u.operator,
            UnaryOperator::UnaryNegation
                | UnaryOperator::UnaryPlus
                | UnaryOperator::LogicalNot
                | UnaryOperator::BitwiseNot
        ) {
            return Value::Dynamic;
        }
        let value = self.eval(&u.argument, depth, frame);
        self.unary_value(u.operator, &value)
    }

    fn unary_value(&self, operator: UnaryOperator, value: &Value<'a>) -> Value<'a> {
        match value {
            Value::Dynamic => Value::Dynamic,
            value if operator == UnaryOperator::LogicalNot => {
                value.truth().map_or_else(|unknown| unknown, |truth| Value::Bool(!truth))
            }
            value => value.if_unread().unwrap_or_else(|| unary(operator, value)),
        }
    }

    #[inline(never)]
    fn binary_expr(&self, b: &'a BinaryExpression<'a>, depth: u16, frame: &Frame<'a>) -> Value<'a> {
        let Some((first, mut operations)) = operations(b) else { return Value::Dynamic };
        let mut left = literal(self.eval(first, depth, frame));
        while let Some(b) = operations.pop() {
            let right = self.eval(&b.right, depth, frame);
            left = operation(b.operator, left, right);
        }
        left
    }

    #[inline(never)]
    fn logical_expr(
        &self,
        l: &'a LogicalExpression<'a>,
        depth: u16,
        frame: &Frame<'a>,
    ) -> Value<'a> {
        // `??` isn't one of ngtsc's operators.
        if l.operator == LogicalOperator::Coalesce {
            return Value::Dynamic;
        }
        let left = self.eval(&l.left, depth, frame);
        let right = self.eval(&l.right, depth, frame);
        self.logical_value(l.operator, left, right)
    }

    /// ngtsc evaluates both operands, and either being dynamic makes the
    /// result dynamic. An import only matters when it's the left operand
    /// (which picks the result) or the operand picked: `'a' || NAME` is
    /// `'a'` whatever `NAME` is, unless it is an error that `NAME` has no value.
    fn logical_value(
        &self,
        operator: LogicalOperator,
        left: Value<'a>,
        right: Value<'a>,
    ) -> Value<'a> {
        if matches!(left, Value::Dynamic) || matches!(right, Value::Dynamic) {
            return Value::Dynamic;
        }
        match (operator, left.truth()) {
            (_, Err(unknown)) => unknown,
            _ if self.checks_only()
                && let Some(unknown) = right.if_unread() =>
            {
                unknown
            }
            (LogicalOperator::And, Ok(true)) | (LogicalOperator::Or, Ok(false)) => right,
            _ => left,
        }
    }

    /// The elements `...expr` adds to an array or an argument list.
    fn spread(
        &self,
        expr: &'a Expression<'a>,
        depth: u16,
        frame: &Frame<'a>,
    ) -> std::vec::Vec<Value<'a>> {
        let value = self.eval(expr, depth, frame);
        self.elements(value)
    }

    /// The elements `...value` adds.
    fn elements(&self, value: Value<'a>) -> std::vec::Vec<Value<'a>> {
        match value {
            Value::Array(inner) if self.spend(inner.len() as u32) => inner,
            Value::Array(_) => {
                let unknown = self.beyond_limits();
                vec![unknown.unread_spread().unwrap_or(unknown)]
            }
            // ngtsc marks only this element as dynamic, not the whole array.
            value => vec![value.unread_spread().unwrap_or(Value::Dynamic)],
        }
    }

    /// `value` of another file, read by `name`.
    #[cfg(feature = "cross_file_elision")]
    fn read(&self, value: &StaticValue, name: &str) -> Value<'a> {
        self.copy(self.foreign_value(Some(value), name))
    }

    /// The value of the module `specifier`, read by `name`, when that is no object of its exports:
    /// what it has with `export =`.
    #[cfg(feature = "cross_file_elision")]
    #[cold]
    fn assigned(&self, specifier: &str, name: &'a str) -> Option<Value<'a>> {
        let resolver = self.resolver()?;
        let value = self.foreign(resolver.assigned(specifier))?;
        // The index doesn't write the name into the file.
        Some(if resolver.checks_only() && !name.is_empty() {
            self.imported_value(value, name)
        } else {
            self.read(&value, name)
        })
    }

    /// The value of `import * as local from 'specifier'`.
    #[cold]
    #[inline(never)]
    fn module(&self, specifier: &'a str, local: &'a str) -> Value<'a> {
        #[cfg(feature = "cross_file_elision")]
        if let Some(resolver) = self.resolver() {
            return self.assigned(specifier, local).unwrap_or_else(|| {
                let is_read = resolver.is_module(specifier);
                Value::Module { specifier, local, is_read }
            });
        }
        // Angular has no `export =`.
        Value::Module { specifier, local, is_read: specifier.starts_with("@angular/") }
    }

    /// The exports of the module `value` as object properties, for `{ ...ns }`
    /// (see [`Evaluator::object`]): of `import * as ns from 'module'`, or a
    /// namespace that another file exports. `Err` has the value of the object
    /// when it is none, no resolver is attached or the module can't be read.
    fn module_exports(&self, value: &Value<'a>) -> Result<std::vec::Vec<Prop<'a>>, Value<'a>> {
        let name = match value {
            Value::Module { local, .. } => *local,
            Value::Reference { name, .. } if value.is_foreign_module() => name,
            _ => return Err(Value::Dynamic),
        };
        #[cfg(feature = "cross_file_elision")]
        if let Some(resolver) = self.resolver()
            && let Some(exports) = match value {
                Value::Module { specifier, .. } => {
                    resolver.module(specifier).and_then(|module| resolver.exports(&module))
                }
                value => value.foreign().and_then(|module| resolver.exports(module)),
            }
        {
            return Ok(exports
                .into_iter()
                .map(|(key, value)| Prop {
                    value: match self.foreign(value) {
                        Some(value) => value.to_value(&key, self.calls),
                        None => self.unread(&key, Unread::Import),
                    },
                    key,
                    expr: None,
                    origin: None,
                })
                .collect());
        }
        Err(self.unread(name, Unread::Import))
    }

    /// The name of a property, or the value of the whole object when `key`
    /// has none.
    fn property_key(
        &self,
        key: &'a PropertyKey<'a>,
        computed: bool,
        depth: u16,
        frame: &Frame<'a>,
    ) -> Result<String, Value<'a>> {
        if !computed {
            return written_key(key).ok_or(Value::Dynamic);
        }
        // A computed key has to evaluate to a string (`{ [1]: x }` doesn't).
        match self.eval(key.to_expression(), depth, frame) {
            Value::String(s) => Ok(s),
            value => Err(value.unread_or_dynamic()),
        }
    }

    fn identifier(&self, name: &'a str, depth: u16, frame: &Frame<'a>) -> Value<'a> {
        if let Some(binding) = frame.bindings.get(name) {
            return self.bound_value(binding);
        }
        // Inside a namespace, its declarations (and its enclosing ones') come first.
        let block = match frame.block {
            Some(from) => self.consts.scope().declaring_block(from, name),
            None => None,
        };
        if let Some(value) = self.declared(block, name, depth) {
            return value;
        }
        if block.is_some() { Value::Dynamic } else { self.undeclared(name) }
    }

    /// The value of a parameter by its name (see [`Self::declared`] for a function expression).
    fn bound_value(&self, binding: &Binding<'a>) -> Value<'a> {
        let value = &binding.value;
        if value.is_function() { Value::Dynamic } else { self.copy(value.clone()) }
    }

    /// The value of `name`, which is imported or not declared in the file.
    fn undeclared(&self, name: &'a str) -> Value<'a> {
        let scope = self.consts.scope();
        if let Some(import) = scope.imports.get(name) {
            return match import.imported {
                Some(imported) => {
                    // `imported` is the name the other file exports it under
                    // ("default" for a default import); an import resolver
                    // reads its value across the file boundary like ngtsc's
                    // checker, and everything unresolvable keeps the opaque
                    // reference and its diagnostics.
                    #[cfg(not(feature = "cross_file_elision"))]
                    let target: Option<std::sync::Arc<ForeignRef>> = None;
                    #[cfg(feature = "cross_file_elision")]
                    let resolver =
                        self.resolver().filter(|_| core_enum(import.module, imported).is_none());
                    #[cfg(feature = "cross_file_elision")]
                    let target = match resolver.and_then(|resolver| {
                        self.foreign(resolver.resolve_import(import.module, imported))
                    }) {
                        Some(StaticValue::Reference(target)) => Some(target),
                        Some(value) => return self.read(&value, name),
                        // It can be exported as a type.
                        None if resolver
                            .is_some_and(|resolver| resolver.lacks(import.module, imported))
                            || resolver.is_some() && self.knows_all() =>
                        {
                            return Value::Dynamic;
                        }
                        None => None,
                    };
                    let declared = if imported == "default" { name } else { imported };
                    let declared = match &target {
                        Some(target) => target.declared_name().unwrap_or(declared),
                        None => declared,
                    };
                    Value::Reference {
                        name: declared.into(),
                        kind: RefKind::Import {
                            namespace_member: false,
                            local: Some(name),
                            namespace: None,
                            named: NamedBy::Nothing,
                            target,
                        },
                    }
                }
                // The name of a member is that of the value here.
                None if self.checks_only() => self.module(import.module, name),
                None => Value::Module { specifier: import.module, local: name, is_read: false },
            };
        }
        match name {
            "undefined" => Value::Undefined,
            // The index knows what the project has for the others.
            _ if is_es_global(name) || HOST_GLOBALS.contains(&name) && !self.checks_only() => {
                Value::Reference { name: name.into(), kind: RefKind::Global }
            }
            // TypeScript has no declaration of these.
            "globalThis" | "arguments" => Value::Dynamic,
            _ if scope.unread.contains(name) => Value::Dynamic,
            #[cfg(feature = "cross_file_elision")]
            _ if let Some(value) = self.resolver().and_then(|resolver| resolver.global(name)) => {
                self.imported_value(value, name)
            }
            _ => Value::Reference { name: name.into(), kind: RefKind::Ambient },
        }
    }

    /// What is imported as `name`, by its value.
    #[cfg(feature = "cross_file_elision")]
    fn imported_value(&self, value: StaticValue, name: &'a str) -> Value<'a> {
        match value {
            StaticValue::Circular => self.never_ends(),
            StaticValue::Reference(target) => Value::Reference {
                name: target.declared_name().unwrap_or(name).into(),
                kind: RefKind::Import {
                    namespace_member: false,
                    local: Some(name),
                    namespace: None,
                    named: NamedBy::Nothing,
                    target: Some(target),
                },
            },
            value => self.read(&value, name),
        }
    }

    /// The value of `name` when `block` (`None`: the top level) declares it
    /// as a variable, enum, function, class or namespace. A namespace is a
    /// reference to it, and an `import x = ...` alias in a namespace is dynamic.
    fn declared(&self, block: Option<usize>, name: &'a str, depth: u16) -> Option<Value<'a>> {
        let scope = self.consts.scope().declarations(block);
        if scope.variables.contains_key(name) || scope.enums.contains_key(name) {
            let mut value = self.stored((block, name), depth);
            value.read_by_name();
            return Some(value);
        }
        self.declared_otherwise(block, name, depth)
    }

    /// The value of `name`, which is no variable or enum, when `block` declares it.
    fn declared_otherwise(
        &self,
        block: Option<usize>,
        name: &'a str,
        depth: u16,
    ) -> Option<Value<'a>> {
        let scope = self.consts.scope().declarations(block);
        if let Some(reference) = scope.aliases.get(name)
            && !scope.functions.contains_key(name)
            && !scope.classes.contains_key(name)
        {
            return Some(self.alias(block, name, reference, depth));
        }
        self.declaration(block, name)
    }

    /// The function, class or namespace `name` that `block` declares, as a reference to it.
    fn declaration(&self, block: Option<usize>, name: &'a str) -> Option<Value<'a>> {
        let file = self.consts.scope();
        let scope = file.declarations(block);
        if let Some((function, overloads)) = scope.functions.get(name) {
            let kind = RefKind::Function(function, *overloads);
            return Some(Value::Reference { name: name.into(), kind });
        }
        if let Some(class) = scope.classes.get(name) {
            return Some(Value::Reference { name: name.into(), kind: RefKind::Class(class) });
        }
        let namespace = match block {
            Some(b) => file.blocks[b]
                .namespaces
                .get(name)
                .or_else(|| file.member_namespaces.get(&(file.blocks[b].namespace, name))),
            None => file.namespace_ids.get(name),
        };
        namespace
            .filter(|id| file.instantiated.contains(id))
            .map(|id| file.namespace_reference(name, *id))
    }

    /// The value of the import-equals alias `name` declared in `block`: what
    /// its entity names (`import f = NS.f` is `NS.f`), resolved where the
    /// alias is written.
    fn alias(
        &self,
        block: Option<usize>,
        name: &'a str,
        reference: &'a TSModuleReference<'a>,
        depth: u16,
    ) -> Value<'a> {
        if depth > MAX_DEPTH || !self.spend(1) {
            let is_circular =
                depth > MAX_DEPTH && self.consts.scope().is_circular_alias(block, reference);
            return if is_circular { Value::Dynamic } else { self.cut_off(depth) };
        }
        let depth = depth + 1;
        match self.consts.scope().aliased(block, reference) {
            Some(Some((block, name))) => {
                let _entered = self.enter();
                self.declared(block, name, depth).unwrap_or(Value::Dynamic)
            }
            Some(None) => Value::Dynamic,
            None => self.unknown_alias(block, name, reference, depth),
        }
    }

    /// The value of an alias of `parts`, written in `block`: a name in what this file imports, or
    /// another alias. Only what a module exports is read: ngtsc finds any other member (of a
    /// namespace, an enum) by its declaration.
    fn import_alias(
        &self,
        block: Option<usize>,
        parts: &[&'a str],
        depth: u16,
    ) -> Option<Value<'a>> {
        let scope = self.consts.scope();
        let (head, members) = parts.split_first()?;
        let block = block.and_then(|from| scope.declaring_block(from, head));
        let value = if scope.declarations(block).aliases.contains_key(head) {
            self.declared(block, head, depth)?
        } else if block.is_none() && scope.imports.contains_key(head) {
            self.identifier(head, depth, &Frame::at(None))
        } else {
            return None;
        };
        self.import_members(value, members, depth)
    }

    /// The value of the alias of `members` of `value` (see [`Self::import_alias`]).
    #[inline(never)]
    fn import_members(
        &self,
        value: Value<'a>,
        members: &[&'a str],
        depth: u16,
    ) -> Option<Value<'a>> {
        let mut value = value;
        // For TypeScript, `A` is a namespace in `import B = A` and `import B = A.x`.
        if !matches!(value, Value::Reference { .. } | Value::Module { .. }) {
            return Some(Value::Dynamic);
        }
        for member in members {
            if !matches!(value, Value::Module { .. }) && !value.is_foreign_module() {
                let is_reference = value.is_import() && !value.is_computed_unread();
                let value = value.unread_member();
                return Some(value).filter(|_| !is_reference);
            }
            #[cfg(feature = "cross_file_elision")]
            if let Value::Module { specifier, .. } = &value
                && self.resolver().is_some_and(|resolver| resolver.lacks(specifier, member))
            {
                return Some(Value::Dynamic);
            }
            value = self.member(value, Key::Str(member), depth);
        }
        Some(value).filter(|value| !matches!(value, Value::Module { .. }))
    }

    /// The value of an alias that names nothing this file declares, or itself.
    #[cold]
    fn unknown_alias(
        &self,
        block: Option<usize>,
        name: &'a str,
        reference: &'a TSModuleReference<'a>,
        depth: u16,
    ) -> Value<'a> {
        // TypeScript finds nothing for these.
        if self.consts.scope().is_circular_alias(block, reference) {
            return Value::Dynamic;
        }
        match AliasTarget::of(reference) {
            Some(AliasTarget::Module(module)) => {
                self.module(module, if self.checks_only() { name } else { "" })
            }
            Some(AliasTarget::Entity(parts)) => {
                let value = if self.checks_only() {
                    self.foreign_entity(block, &parts, name)
                } else {
                    self.import_alias(block, &parts, depth)
                };
                value.unwrap_or_else(|| self.unknown_entity(block, &parts))
            }
            None => self.unread("", Unread::Global),
        }
    }

    /// The value of `parts`, written in `block`, when they start with an import or a global, and
    /// a resolver knows such an entity: the one of the index. `name` is what the file calls it.
    #[cfg_attr(not(feature = "cross_file_elision"), expect(unused_variables))]
    fn foreign_entity(
        &self,
        block: Option<usize>,
        parts: &[&'a str],
        name: &'a str,
    ) -> Option<Value<'a>> {
        #[cfg(feature = "cross_file_elision")]
        if let Some(resolver) = self.resolver()
            && let Some((start, path)) = self.consts.scope().foreign_entity(block, parts, 0)
            && let Some(value) = resolver.entity(start, &path)
        {
            return Some(self.imported_value(value, name));
        }
        None
    }

    /// The value of an alias of `parts`, written in `block`, that aren't followed.
    fn unknown_entity(&self, block: Option<usize>, parts: &[&'a str]) -> Value<'a> {
        let scope = self.consts.scope();
        // There is nothing to wait for when the index is not asked for them.
        #[cfg(feature = "cross_file_elision")]
        if self.checks_only() && scope.foreign_entity(block, parts, 0).is_none() {
            return Value::Dynamic;
        }
        let head = parts.first().copied().unwrap_or_default();
        let block = block.and_then(|from| scope.declaring_block(from, head));
        if scope.imports.contains_key(head) {
            self.unread(head, Unread::Import)
        } else if block.is_some() || scope.declares(head) {
            Value::Dynamic
        } else {
            self.unread(head, Unread::GlobalMember)
        }
    }

    /// A variable's or enum's value, evaluated once.
    fn stored(&self, slot: Slot<'a>, depth: u16) -> Value<'a> {
        if let Some(value) = self.known(&slot) {
            return value;
        }
        self.evaluate_dependencies(slot, depth);
        self.evaluate_top_level(slot, depth)
    }

    /// The value of `slot`, when it was evaluated before, or is being evaluated.
    fn known(&self, slot: &Slot<'a>) -> Option<Value<'a>> {
        let variables = self.variables.borrow();
        let cached = variables.get(slot)?;
        if cached.as_ref().is_none_or(|stored| stored.circular) {
            self.circular.set(true);
        }
        Some(match cached {
            Some(stored) if self.spend(stored.weight) => stored.value.clone(),
            _ => self.beyond_limits(),
        })
    }

    /// Where the variable or enum `name`, mentioned in code written in
    /// `block`, is declared, if it's one.
    fn slot(&self, block: Option<usize>, name: &'a str) -> Option<Slot<'a>> {
        let scope = self.consts.scope();
        let block = block.and_then(|from| scope.declaring_block(from, name));
        let declarations = scope.declarations(block);
        (declarations.variables.contains_key(name) || declarations.enums.contains_key(name))
            .then_some((block, name))
    }

    /// Evaluates the top-level bindings `root`'s initializer mentions (and theirs)
    /// before `root`, deepest first, so a long chain of consts
    /// (`const X2 = [...X1]`) is evaluated one link at a time instead of
    /// recursively through the whole chain.
    fn evaluate_dependencies(&self, root: Slot<'a>, depth: u16) {
        let mut dependencies = Dependencies::of(root);
        while let Some(slot) = self.next_dependency(&mut dependencies) {
            // Nothing may need it, so it doesn't make anything else circular.
            let (circular, fuel) = (self.is_circular(), self.fuel.get());
            self.evaluate_top_level(slot, depth);
            if self.circular.replace(circular) != circular {
                self.fuel.set(fuel);
            }
        }
    }

    /// The next one to evaluate of the `dependencies`.
    fn next_dependency(&self, dependencies: &mut Dependencies<'a>) -> Option<Slot<'a>> {
        let Dependencies { root, stack, seen } = dependencies;
        let scope = self.consts.scope();
        let pending = |slot: &Slot<'a>| !self.variables.borrow().contains_key(slot);
        while let Some((slot, ready)) = stack.pop() {
            if ready {
                if slot != *root && pending(&slot) {
                    return Some(slot);
                }
                continue;
            }
            stack.push((slot, true));
            let mut mentions = Mentions(std::vec::Vec::new());
            let declarations = scope.declarations(slot.0);
            match (declarations.variables.get(slot.1), declarations.enums.get(slot.1)) {
                (Some(Variable::Init(init, _)), _) => mentions.visit_expression(init),
                (_, Some(e)) => mentions.visit_ts_enum_declaration(e),
                _ => {}
            }
            for dep in mentions.0 {
                if let Some(dep) = self.slot(slot.0, dep)
                    && dep != *root
                    && pending(&dep)
                    && seen.insert(dep)
                {
                    stack.push((dep, false));
                }
            }
        }
        None
    }

    fn evaluate_top_level(&self, slot: Slot<'a>, depth: u16) -> Value<'a> {
        let scope = self.consts.scope().declarations(slot.0);
        let around = self.open(slot);
        let value = if let Some(variable) = scope.variables.get(slot.1) {
            self.variable(slot, variable, depth)
        } else if let Some(e) = scope.enums.get(slot.1) {
            self.enumeration(e, depth, slot.0)
        } else {
            Value::Dynamic
        };
        self.store(slot, &value, around);
        value
    }

    /// Notes that `slot` is being evaluated. The result is whether what is evaluated around it
    /// needs itself, so far.
    fn open(&self, slot: Slot<'a>) -> bool {
        self.variables.borrow_mut().insert(slot, None);
        self.circular.replace(false)
    }

    /// Keeps the `value` of `slot`.
    fn store(&self, slot: Slot<'a>, value: &Value<'a>, around: bool) {
        let circular = self.is_circular();
        self.circular.set(around || circular);
        let stored = Stored { value: value.clone(), weight: value.weight(MAX_NESTING), circular };
        self.variables.borrow_mut().insert(slot, Some(stored));
    }

    fn variable(&self, slot: Slot<'a>, variable: &Variable<'a>, depth: u16) -> Value<'a> {
        match variable {
            Variable::Init(init, path) => self.initialized(slot, init, path, depth),
            Variable::Declared(ty) => {
                // A literal type is its value; otherwise it's a reference to the variable.
                if let Some(ty) = ty {
                    let value = self.eval_type(ty, depth, slot.0);
                    if !matches!(value, Value::Dynamic) {
                        return value;
                    }
                }
                declared_variable(slot.1)
            }
            Variable::Uninitialized => Value::Undefined,
            Variable::Unknown => Value::Dynamic,
        }
    }

    /// The value of the variable `slot`: what its pattern reads of `init` along `path`.
    fn initialized(
        &self,
        slot: Slot<'a>,
        init: &'a Expression<'a>,
        path: &[PathKey<'a>],
        depth: u16,
    ) -> Value<'a> {
        let (block, name) = slot;
        // A function expression initializer stays analyzable (ngtsc visits
        // it as is); naming the variable makes it opaque (see
        // `identifier`), but a shorthand property doesn't (see `object`).
        let own = self.consts.scope().declarations(block).own_initializer(name);
        if let Some(function) = own.filter(|own| is_function(own)) {
            return function_value(function).unwrap_or(Value::Dynamic);
        }
        // Declarations don't see the caller's parameters.
        let value = self.eval(init, depth, &Frame::at(block));
        if path.is_empty() { value } else { self.destructured(value, path, depth) }
    }

    /// What a pattern reads of `value` along `path`.
    #[inline(never)]
    fn destructured(&self, value: Value<'a>, path: &[PathKey<'a>], depth: u16) -> Value<'a> {
        let mut value = value;
        for key in path {
            value = match key {
                PathKey::Index(i) => self.member(value, Key::Num(*i as f64), depth),
                // Destructuring reads a property as it is, so a
                // function expression there stays analyzable too.
                PathKey::Key(k) if matches!(value, Value::Object(_)) => own_property(value, k),
                PathKey::Key(k) => self.member(value, Key::Str(k), depth),
                PathKey::Unknown => return Value::Dynamic,
            };
            if matches!(value, Value::Dynamic) {
                break;
            }
        }
        value
    }

    /// ngtsc's `visitEnumDeclaration`: a map of members to enum values. A member
    /// without an initializer is its index (not the previous member plus one),
    /// undefined before [`crate::component::AngularVersion::numbers_enum_members`].
    #[inline(never)]
    fn enumeration(
        &self,
        e: &'a TSEnumDeclaration<'a>,
        depth: u16,
        block: Option<usize>,
    ) -> Value<'a> {
        let frame = enum_frame(e, block);
        let mut props = std::vec::Vec::with_capacity(e.body.members.len());
        for (index, member) in e.body.members.iter().enumerate() {
            let Some(key) = enum_member_name(&member.id) else { continue };
            let value = match &member.initializer {
                Some(init) => self.eval(init, depth, &frame),
                None if self.consts.numbers_enum_members() => Value::Number(index as f64),
                None => Value::Undefined,
            };
            add_enum_member(&mut props, e, key, value);
        }
        Value::Object(props)
    }

    /// ngtsc's `visitType`, for `declare const X: T` written in `block`
    /// (`None`: at the top level).
    fn eval_type(&self, ty: &'a TSType<'a>, depth: u16, block: Option<usize>) -> Value<'a> {
        let (mut ty, mut depth) = (ty, depth);
        loop {
            if depth > MAX_DEPTH || !self.spend(1) {
                return self.cut_off(depth);
            }
            depth += 1;
            ty = match ty {
                TSType::TSNullKeyword(_) => return Value::Null,
                TSType::TSLiteralType(lit) => return self.literal_type(&lit.literal, depth, block),
                TSType::TSTupleType(tuple) => return self.tuple(tuple, depth, block),
                TSType::TSNamedTupleMember(member) => match member.element_type.as_ts_type() {
                    Some(ty) => ty,
                    None => return Value::Dynamic,
                },
                TSType::TSTypeOperatorType(op)
                    if op.operator == TSTypeOperatorOperator::Readonly =>
                {
                    &op.type_annotation
                }
                TSType::TSParenthesizedType(inner) if self.consts.reads_intersection_types() => {
                    &inner.type_annotation
                }
                TSType::TSIntersectionType(intersection)
                    if self.consts.reads_intersection_types() =>
                {
                    return self.intersection(intersection, depth, block);
                }
                TSType::TSImportType(import) => return self.import_type(import, depth),
                TSType::TSTypeQuery(query) => {
                    return self.type_query(&query.expr_name, depth, block);
                }
                TSType::TSTypeReference(reference) if self.consts.reads_type_references() => {
                    return self.type_reference(reference, depth, block);
                }
                _ => return Value::Dynamic,
            };
        }
    }

    #[inline(never)]
    fn literal_type(
        &self,
        literal: &'a TSLiteral<'a>,
        depth: u16,
        block: Option<usize>,
    ) -> Value<'a> {
        match literal {
            TSLiteral::BooleanLiteral(b) => Value::Bool(b.value),
            TSLiteral::NumericLiteral(n) => Value::Number(n.value),
            TSLiteral::StringLiteral(s) => self.string(s.value),
            TSLiteral::TemplateLiteral(t) if t.expressions.is_empty() => t
                .quasis
                .first()
                .and_then(|q| q.value.cooked)
                .map_or(Value::Dynamic, |c| self.string(c)),
            TSLiteral::UnaryExpression(u) => {
                match self.eval(&u.argument, depth, &Frame::at(block)) {
                    Value::Dynamic => Value::Dynamic,
                    value => unary(u.operator, &value),
                }
            }
            _ => Value::Dynamic,
        }
    }

    #[inline(never)]
    fn tuple(&self, tuple: &'a TSTupleType<'a>, depth: u16, block: Option<usize>) -> Value<'a> {
        let mut items = std::vec::Vec::with_capacity(tuple.element_types.len());
        for element in &tuple.element_types {
            items.push(match element.as_ts_type() {
                Some(ty) => self.eval_type(ty, depth, block),
                None => Value::Dynamic,
            });
        }
        Value::Array(items)
    }

    /// The value of the first member that has one of its own: what is
    /// only a reference to a variable says no more than the type of it.
    #[inline(never)]
    fn intersection(
        &self,
        intersection: &'a TSIntersectionType<'a>,
        depth: u16,
        block: Option<usize>,
    ) -> Value<'a> {
        for member in &intersection.types {
            let value = self.eval_type(member, depth, block);
            if !matches!(value, Value::Dynamic)
                && self.declaration_kind(&value) != Some(DeclarationKind::Variable)
            {
                return value;
            }
        }
        Value::Dynamic
    }

    fn type_query(
        &self,
        name: &'a TSTypeQueryExprName<'a>,
        depth: u16,
        block: Option<usize>,
    ) -> Value<'a> {
        match name {
            TSTypeQueryExprName::TSImportType(import) => self.import_type(import, depth),
            TSTypeQueryExprName::IdentifierReference(id) => {
                self.identifier(id.name.as_str(), depth, &Frame::at(block))
            }
            TSTypeQueryExprName::QualifiedName(name)
                if self.consts.reads_qualified_type_queries() =>
            {
                self.qualified_type_query(name, depth, block)
            }
            _ => Value::Dynamic,
        }
    }

    /// The value of `typeof NS.X`.
    fn qualified_type_query(
        &self,
        name: &'a TSQualifiedName<'a>,
        depth: u16,
        block: Option<usize>,
    ) -> Value<'a> {
        // `typeof NS.X`, for a namespace `NS` the file declares,
        // is the value `X` the namespace exports.
        let scope = self.consts.scope();
        match qualified_parts(name).and_then(|parts| scope.qualified(block, &parts)) {
            Some(Qualified::Declared(b, member)) => {
                self.declared(Some(b), member, depth).unwrap_or(Value::Dynamic)
            }
            Some(Qualified::Namespace(name, id, _)) => scope.namespace_reference(name, id),
            Some(Qualified::Missing) => Value::Dynamic,
            None => self.undeclared_type_query(name, depth, block),
        }
    }

    /// The value of `typeof X.Y`, for an `X` that isn't a namespace of the file.
    #[inline(never)]
    fn undeclared_type_query(
        &self,
        name: &'a TSQualifiedName<'a>,
        depth: u16,
        block: Option<usize>,
    ) -> Value<'a> {
        // `typeof ns.X`, with an `import * as ns`
        if let TSTypeName::IdentifierReference(root) = &name.left
            && let module @ Value::Module { .. } =
                self.identifier(root.name.as_str(), depth, &Frame::at(block))
        {
            return self.member(module, Key::Str(name.right.name.as_str()), depth);
        }
        // `typeof NS.X`, for a namespace of another file
        if self.checks_only()
            && let Some(parts) = qualified_parts(name)
            && let Some(value) = self.foreign_entity(block, &parts, name.right.name.as_str())
            && !matches!(value, Value::Dynamic)
        {
            return value;
        }
        // Otherwise, `typeof E.A` is a reference to the declaration of `A`.
        let mut left = &name.left;
        while let TSTypeName::QualifiedName(q) = left {
            left = &q.left;
        }
        let imported = matches!(left, TSTypeName::IdentifierReference(id)
            if self.consts.scope().imports.contains_key(id.name.as_str()));
        // The index found no value of the import.
        if imported && !self.knows_all() {
            return Value::unknown(&name.right.name, Unread::Import, false);
        }
        declared_variable(&name.right.name)
    }

    /// The value of a type that names a class, which is a reference to it.
    #[inline(never)]
    fn type_reference(
        &self,
        reference: &'a TSTypeReference<'a>,
        depth: u16,
        block: Option<usize>,
    ) -> Value<'a> {
        let scope = self.consts.scope();
        let from = block;
        let (block, name) = match &reference.type_name {
            TSTypeName::IdentifierReference(id) => {
                let name = id.name.as_str();
                (block.and_then(|from| scope.declaring_block(from, name)), name)
            }
            TSTypeName::QualifiedName(q) => {
                match qualified_parts_of(&reference.type_name)
                    .and_then(|parts| scope.qualified(block, &parts))
                {
                    Some(Qualified::Declared(b, name)) => (Some(b), name),
                    Some(_) => return Value::Dynamic,
                    None => (None, q.right.name.as_str()),
                }
            }
            TSTypeName::ThisExpression(_) => return Value::Dynamic,
        };
        if let Some(class) = scope.declarations(block).classes.get(name) {
            return Value::Reference { name: name.into(), kind: RefKind::Class(class) };
        }
        let value = match &reference.type_name {
            TSTypeName::QualifiedName(_) if block.is_none() && self.checks_only() => {
                let parts = qualified_parts_of(&reference.type_name).unwrap_or_default();
                self.foreign_entity(from, &parts, name)
                    .unwrap_or_else(|| self.unknown_entity(from, &parts))
            }
            // `ns.X`, with an `import * as ns`
            TSTypeName::QualifiedName(q) if block.is_none() => {
                let mut left = &q.left;
                while let TSTypeName::QualifiedName(q) = left {
                    left = &q.left;
                }
                let TSTypeName::IdentifierReference(root) = left else {
                    return Value::Dynamic;
                };
                match self.identifier(root.name.as_str(), depth, &Frame::at(None)) {
                    module @ Value::Module { .. } if std::ptr::eq(left, &raw const q.left) => {
                        self.member(module, Key::Str(name), depth)
                    }
                    value => value.if_unread().unwrap_or(Value::Dynamic),
                }
            }
            _ if block.is_none() && scope.imports.contains_key(name) => {
                self.identifier(name, depth, &Frame::at(None))
            }
            _ if scope.declarations(block).types.contains_key(name)
                || is_es_global(name)
                || ES_TYPES.contains(&name) =>
            {
                Value::Dynamic
            }
            // A project can declare a class for every file.
            #[cfg(feature = "cross_file_elision")]
            _ if let Some(value) = self.resolver().and_then(|resolver| resolver.global(name)) => {
                self.imported_value(value, name)
            }
            _ => self.unread(name, Unread::Global),
        };
        match self.declaration_kind(&value) {
            Some(DeclarationKind::Class) => value,
            None if value.is_unread() && !self.lacks(&value) => value,
            _ => Value::Dynamic,
        }
    }

    /// ngtsc's `visitImportType`: `import('./a').X`, also after `typeof`.
    #[inline(never)]
    fn import_type(&self, import: &'a TSImportType<'a>, depth: u16) -> Value<'a> {
        if !self.consts.reads_type_references() {
            return Value::Dynamic;
        }
        let (Some(TSImportTypeQualifier::Identifier(name)), Some(specifier)) =
            (&import.qualifier, import.source.value.as_str())
        else {
            return Value::Dynamic;
        };
        let module = Value::Module { specifier, local: "", is_read: false };
        self.member(module, Key::Str(&name.name), depth)
    }

    /// Whether `value` is an import of what the other file doesn't export as a value: a type.
    pub(crate) fn lacks(&self, value: &Value<'a>) -> bool {
        #[cfg(feature = "cross_file_elision")]
        if let Value::Reference { name, kind: RefKind::Import { local, namespace, .. } } = value
            && let Some(import) =
                (*local).or(*namespace).and_then(|local| self.consts.scope().import(local))
            && let Some(resolver) = self.resolver()
        {
            return resolver.lacks(import.module, import.imported.unwrap_or(name));
        }
        let _ = value;
        false
    }

    /// What `value` is a reference to. `None` when it's no reference, or one
    /// to a file that can't be read.
    pub(crate) fn declaration_kind(&self, value: &Value<'a>) -> Option<DeclarationKind> {
        let Value::Reference { name, kind } = value else { return None };
        Some(match kind {
            RefKind::Class(_) => DeclarationKind::Class,
            #[cfg(feature = "cross_file_elision")]
            RefKind::Import { target, .. } => {
                return self.resolver()?.declaration_kind(target.as_ref()?);
            }
            #[cfg(not(feature = "cross_file_elision"))]
            RefKind::Import { .. } => return None,
            RefKind::Other
                if matches!(
                    self.consts.scope().variables.get(name.as_str()),
                    Some(Variable::Declared(_))
                ) =>
            {
                DeclarationKind::Variable
            }
            _ => DeclarationKind::Other,
        })
    }

    /// ngtsc's `visitCallExpression`: builtins, and same-file functions whose
    /// body is a single `return`.
    fn call(&self, call: &'a CallExpression<'a>, depth: u16, frame: &Frame<'a>) -> Value<'a> {
        if self.calls.forward_refs
            && let Some(inner) = super::property_decorators::forward_ref_target(call, self.consts)
        {
            return self.forward(inner, depth, frame);
        }
        let mut callee = self.eval(&call.callee, depth, frame);
        self.forget_place(&mut callee);
        match &callee {
            Value::Reference { name, kind: RefKind::Function(function, overloads) } => {
                let Some(result) = returned(function, *overloads) else {
                    return self.not_evaluated(name, function);
                };
                let args = self.passed(call, depth, frame);
                let value = self.apply(function, result, &args, depth);
                if matches!(value, Value::Dynamic) {
                    return self.not_evaluated(name, function);
                }
                value
            }
            _ => self.call_other(call, callee, depth, frame),
        }
    }

    /// The value of `forwardRef(() => expr)`.
    #[inline(never)]
    fn forward(&self, expr: &'a Expression<'a>, depth: u16, frame: &Frame<'a>) -> Value<'a> {
        match self.eval(expr, depth, frame) {
            value @ Value::Reference { .. } => Value::Forward(Box::new(value)),
            value => value,
        }
    }

    /// What `call` gives, whose `callee` is no function of this file.
    #[inline(never)]
    fn call_other(
        &self,
        call: &'a CallExpression<'a>,
        callee: Value<'a>,
        depth: u16,
        frame: &Frame<'a>,
    ) -> Value<'a> {
        match callee {
            Value::Builtin(builtin) => {
                let args = self.arguments(call, depth, frame);
                self.call_builtin(builtin, args)
            }
            // An imported function runs in another file.
            #[cfg(feature = "cross_file_elision")]
            Value::Reference { name, kind: RefKind::Import { target: Some(target), .. } }
                if let Some(resolver) = self.resolver() =>
            {
                // A function of a declaration file has no body that needs its arguments, and these
                // can name many other files (`RouterModule.forRoot(routes)`).
                let passed = if crate::component::is_declaration_file(target.file.as_ref()) {
                    Passed::default()
                } else {
                    self.passed(call, depth, frame)
                };
                self.call_foreign(resolver, &name, &target, call, &passed)
            }
            callee => self.unread_call(&callee),
        }
    }

    /// The arguments of `call`, for a function of this file.
    #[inline(never)]
    fn passed(&self, call: &'a CallExpression<'a>, depth: u16, frame: &Frame<'a>) -> Passed<'a> {
        let mut passed = Passed::default();
        let mut spread_seen = false;
        for arg in &call.arguments {
            if let Argument::SpreadElement(spread) = arg {
                spread_seen = true;
                let values = self.spread(&spread.argument, depth, frame);
                self.pass_elements(&mut passed, &spread.argument, values, frame);
            } else {
                let expr = arg.to_expression();
                if !spread_seen {
                    passed.functions.push(function_value(expr));
                }
                passed.values.push(self.eval(expr, depth, frame));
                passed.origins.push(self.origin(expr, frame));
            }
        }
        passed
    }

    /// Adds the arguments `values` of `...expr`.
    fn pass_elements(
        &self,
        passed: &mut Passed<'a>,
        expr: &'a Expression<'a>,
        values: std::vec::Vec<Value<'a>>,
        frame: &Frame<'a>,
    ) {
        let known = self.element_origins(expr, frame).filter(|known| known.len() == values.len());
        passed.origins.extend(known.unwrap_or_else(|| vec![None; values.len()]));
        passed.values.extend(values);
    }

    /// What the function `target` of another file, called `name`, returns for the arguments
    /// `passed` of `call`.
    #[cfg(feature = "cross_file_elision")]
    #[inline(never)]
    fn call_foreign(
        &self,
        resolver: &dyn ImportValueResolver,
        name: &str,
        target: &ForeignRef,
        call: &'a CallExpression<'a>,
        passed: &Passed<'a>,
    ) -> Value<'a> {
        let own_file = if passed.values.is_empty() { None } else { resolver.own_file() };
        let file = own_file.as_deref();
        let mut given = std::vec::Vec::new();
        let args: std::vec::Vec<_> = passed
            .values
            .iter()
            .enumerate()
            .map(|(i, value)| {
                let (value, expr) = match passed.functions.get(i) {
                    Some(Some(function)) => (function, call.arguments[i].as_expression()),
                    _ => (value, None),
                };
                // The index knows this file too.
                if resolver.checks_only() {
                    return StaticValue::to_static(value, file, self.consts, 0);
                }
                let origin = passed.origins.get(i).copied().flatten();
                StaticValue::to_argument(value, expr, origin, &mut given, file, self.consts, 0)
            })
            .collect();
        let budget = Budget { fuel: Cell::new(self.fuel.get()) };
        let value = resolver.call(target, &args, &budget);
        self.fuel.set(budget.fuel.get());
        let mut value = self.foreign_value(self.foreign(value).as_ref(), name);
        if !given.is_empty() {
            value.restore_arguments(&given);
        }
        value
    }

    /// What a call of `callee` gives, which is no function that this evaluator can read.
    #[inline(never)]
    fn unread_call(&self, callee: &Value<'a>) -> Value<'a> {
        if self.is_of_angular(callee) {
            return Value::Dynamic;
        }
        callee.if_unread().unwrap_or(Value::Dynamic)
    }

    /// Whether `callee` is imported from `@angular/core`, whose typings have no bodies.
    fn is_of_angular(&self, callee: &Value<'a>) -> bool {
        matches!(callee, Value::Reference { kind: RefKind::Import { local, namespace, .. }, .. }
            if local
                .or(*namespace)
                .and_then(|name| self.consts.scope().import(name))
                .is_some_and(|import| import.module == crate::r3::CORE))
    }

    /// What a call of `function`, called `name`, gives when ngtsc has no value of its body.
    fn not_evaluated(&self, name: &str, function: &'a Function<'a>) -> Value<'a> {
        if self.calls.modules
            && !self.is_circular()
            && let function = self.consts.scope().first_declaration(name, function)
            && has_module_type(function, self.consts)
        {
            let is_own = |module: &TSTypeName<'_>| {
                let parameters = function.type_parameters.iter().flat_map(|types| &types.params);
                matches!(module, TSTypeName::IdentifierReference(id)
                    if parameters.clone().any(|parameter| parameter.name.name == id.name))
            };
            let module = typed_module(function).filter(|module| !is_own(module));
            let module = module.and_then(|module| {
                let frame = Frame::at(self.consts.scope().block_of(function));
                let module = self.type_name(module, &frame);
                matches!(
                    module,
                    Value::Reference { kind: RefKind::Class(_) | RefKind::Import { .. }, .. }
                )
                .then(|| Box::new(module))
            });
            return Value::Reference { name: name.into(), kind: RefKind::TypedModule(module) };
        }
        Value::Dynamic
    }

    /// The value of the name `name` of a type, read as an expression (`typeNodeToValueExpr`).
    fn type_name(&self, name: &TSTypeName<'a>, frame: &Frame<'a>) -> Value<'a> {
        match name {
            TSTypeName::IdentifierReference(id) => self.identifier(id.name.as_str(), 0, frame),
            TSTypeName::QualifiedName(name) => {
                let object = self.type_name(&name.left, frame);
                self.member(object, Key::Str(&name.right.name), 0)
            }
            TSTypeName::ThisExpression(_) => Value::Dynamic,
        }
    }

    /// What `function`, whose body returns `result`, returns for `args` (see
    /// [`Self::bound`]).
    #[inline(never)]
    fn apply(
        &self,
        function: &'a Function<'a>,
        result: Option<&'a Expression<'a>>,
        args: &Passed<'a>,
        depth: u16,
    ) -> Value<'a> {
        let _entered = self.enter();
        let frame = self.bound(function, args, depth);
        match result {
            Some(result) => self.eval(result, depth, &frame),
            None => Value::Undefined,
        }
    }

    /// The frame of the body of `function` called with `args`.
    #[inline(never)]
    fn bound(&self, function: &'a Function<'a>, args: &Passed<'a>, depth: u16) -> Frame<'a> {
        // Its body sees the declarations where it's written.
        let block = self.consts.scope().block_of(function);
        let mut scope = Frame { bindings: HashMap::default(), in_call: true, block };
        // ngtsc counts a `this` parameter as the first one.
        let offset = usize::from(function.this_param.is_some());
        let unknown = args.unknown_from();
        for (i, param) in function.params.items.iter().enumerate() {
            match &param.initializer {
                Some(init) if args.is_default(i + offset, unknown) => {
                    self.bind_default(&mut scope, &param.pattern, init, depth);
                }
                _ => args.bind(&mut scope, &param.pattern, i + offset, unknown),
            }
        }
        if let Some(rest) = &function.params.rest {
            let start = function.params.items.len() + offset;
            let start = unknown.map_or(start, |at| at.min(start));
            args.bind_rest(&mut scope, &rest.rest.argument, start);
        }
        scope
    }

    /// Binds a parameter to its default `init`, which can use the parameters before it.
    #[inline(never)]
    fn bind_default(
        &self,
        scope: &mut Frame<'a>,
        pattern: &'a BindingPattern<'a>,
        init: &'a Expression<'a>,
        depth: u16,
    ) {
        let value = self.eval_or_function(init, depth, scope);
        let origin = self.origin(init, scope);
        bind_value(scope, pattern, value, origin);
    }

    /// The member `keys[0]` of `value`, then `keys[1]` of that, and so on.
    pub(crate) fn follow<'k>(
        &self,
        value: Value<'a>,
        keys: impl IntoIterator<Item = &'k str>,
    ) -> Value<'a> {
        keys.into_iter().fold(value, |value, key| self.member(value, Key::Str(key), 0))
    }

    /// What `callee`, a function of this file, returns for the `args` another
    /// file calls it with, within the `budget` that file has left.
    #[cfg(feature = "cross_file_elision")]
    pub(crate) fn call_with(
        &self,
        callee: &Value<'a>,
        args: &[StaticValue],
        budget: &Budget,
    ) -> Value<'a> {
        // Like ngtsc, which finds no body in a declaration file.
        let Value::Reference { name, kind: RefKind::Function(function, overloads) } = callee else {
            return callee.if_unread().unwrap_or(Value::Dynamic);
        };
        let Some(result) = returned(function, *overloads) else {
            return self.not_evaluated(name, function);
        };
        let args = args.iter().map(|arg| arg.to_value("argument", self.calls)).collect();
        self.fuel.set(budget.fuel.get());
        let value = self.apply(function, result, &Passed::new(args), 0);
        budget.fuel.set(self.fuel.get());
        match value {
            Value::Dynamic => self.not_evaluated(name, function),
            value => value,
        }
    }

    fn arguments(
        &self,
        call: &'a CallExpression<'a>,
        depth: u16,
        frame: &Frame<'a>,
    ) -> std::vec::Vec<Value<'a>> {
        let mut args = std::vec::Vec::new();
        for arg in &call.arguments {
            match arg {
                Argument::SpreadElement(spread) => {
                    args.extend(self.spread(&spread.argument, depth, frame));
                }
                _ => args.push(self.eval(arg.to_expression(), depth, frame)),
            }
        }
        args
    }

    fn call_builtin(&self, builtin: Builtin<'a>, args: std::vec::Vec<Value<'a>>) -> Value<'a> {
        match builtin {
            Builtin::ArraySlice(items) if args.is_empty() => Value::Array(items),
            Builtin::ArraySlice(_) => Value::Dynamic,
            Builtin::ArrayConcat(mut items) => {
                for arg in args {
                    match arg {
                        Value::Array(inner) if self.spend(inner.len() as u32) => {
                            items.extend(inner);
                        }
                        Value::Array(_) => return self.beyond_limits(),
                        // It can be a list.
                        arg => items.push(arg.unread_spread().unwrap_or(arg)),
                    }
                }
                Value::Array(items)
            }
            Builtin::StringConcat(mut s) => {
                for arg in args {
                    let arg = match arg {
                        Value::Enum { value, .. } => *value,
                        arg => arg,
                    };
                    match arg {
                        Value::Null
                        | Value::Undefined
                        | Value::Bool(_)
                        | Value::Number(_)
                        | Value::String(_) => s.push_str(&to_js_string(&arg)),
                        arg => return arg.if_unread().unwrap_or(Value::Dynamic),
                    }
                }
                Value::String(s)
            }
        }
    }

    /// ngtsc's `accessHelper`: `object.key` / `object[key]`.
    fn member(&self, object: Value<'a>, key: Key<'_>, depth: u16) -> Value<'a> {
        match &object {
            Value::Module { specifier, local, .. } => {
                self.module_member(specifier, local, key.text().into_owned(), depth)
            }
            Value::Reference { kind: RefKind::Class(class), .. } => {
                self.static_member(class, key, depth)
            }
            _ => self.own_member(object, key),
        }
    }

    /// The member `key` of `object`, which is no class or module of this file.
    #[inline(never)]
    fn own_member(&self, object: Value<'a>, key: Key<'_>) -> Value<'a> {
        match object {
            // A function expression reached through a property access isn't
            // analyzable (`({ f: (v: string) => 1 }).f`).
            Value::Object(props) => {
                let key = key.text();
                match props.into_iter().rev().find(|p| p.key == key) {
                    Some(Prop { value, .. }) if value.is_function() => Value::Dynamic,
                    Some(p) => p.value,
                    None => Value::Undefined,
                }
            }
            Value::Array(items) => match key {
                Key::Str("length") | Key::Num(_)
                    if let Some(at) = items.iter().position(Value::is_unread_spread)
                        && !matches!(key, Key::Num(n) if n >= 0.0 && n < at as f64 || n.fract() != 0.0) =>
                {
                    items[at].if_unread().unwrap_or(Value::Dynamic)
                }
                Key::Str("length") => Value::Number(items.len() as f64),
                Key::Str("slice") => Value::Builtin(Builtin::ArraySlice(items)),
                Key::Str("concat") => Value::Builtin(Builtin::ArrayConcat(items)),
                // Only an integer indexes an array; `X['0']` doesn't.
                Key::Num(n) if n.fract() == 0.0 => {
                    if n >= 0.0 && n < items.len() as f64 {
                        items.into_iter().nth(n as usize).unwrap_or(Value::Undefined)
                    } else {
                        Value::Undefined
                    }
                }
                _ => Value::Dynamic,
            },
            Value::String(s) if matches!(key, Key::Str("concat")) => {
                Value::Builtin(Builtin::StringConcat(s))
            }
            object @ Value::Reference { kind: RefKind::Import { .. }, .. } => {
                self.foreign_member(&object, &key.text())
            }
            // Including a member of a global (`Math.round`): ngtsc only
            // resolves the global's own declaration.
            object => object.unread_member(),
        }
    }

    /// The export `key` of the module `specifier`, which `local` is in this file.
    #[cfg_attr(not(feature = "cross_file_elision"), expect(unused_variables))]
    fn module_member(
        &self,
        specifier: &'a str,
        local: &'a str,
        key: String,
        depth: u16,
    ) -> Value<'a> {
        // `ns.x`: the resolver answers with `x`'s value in `module`,
        // like the identifier path does for `import { x }`.
        #[cfg(not(feature = "cross_file_elision"))]
        let target = None;
        #[cfg(feature = "cross_file_elision")]
        let resolver = self.resolver().filter(|_| core_enum(specifier, &key).is_none());
        #[cfg(feature = "cross_file_elision")]
        let target =
            match resolver.and_then(|resolver| self.foreign(resolver.resolve(specifier, &key))) {
                Some(StaticValue::Reference(target)) => Some(target),
                Some(value) => return self.read(&value, &key),
                None if resolver.is_some_and(|resolver| resolver.lacks(specifier, &key)) => {
                    return Value::Undefined;
                }
                // `ns.x` with `export = OBJECT`.
                None if resolver.is_some()
                    && let Some(value) = self.assigned(specifier, local) =>
                {
                    return match value.if_unread() {
                        Some(unknown) => unknown,
                        None => self.member(value, Key::Str(&key), depth),
                    };
                }
                None if resolver.is_some() && self.knows_all() => return Value::Dynamic,
                None => None,
            };
        Value::Reference {
            name: key,
            kind: RefKind::Import {
                namespace_member: true,
                local: None,
                namespace: Some(local),
                named: NamedBy::Nothing,
                target,
            },
        }
    }

    /// The member `key` of `object`, which another file has, and so its member, unless it's
    /// an enum of `@angular/core` whose members are known.
    fn foreign_member(&self, object: &Value<'a>, key: &str) -> Value<'a> {
        #[cfg(feature = "cross_file_elision")]
        if let Value::Reference { name, kind: RefKind::Import { target: Some(target), .. } } =
            object
            && let Some(resolver) = self.resolver()
        {
            let value = self.foreign(resolver.member(target, key));
            return self.foreign_value(value.as_ref(), name);
        }
        let Some((name, members)) = self.imported_core_enum(object) else {
            let is_default = matches!(
                object,
                Value::Reference { kind: RefKind::Import { local: Some(_), .. }, .. }
            );
            if is_default && self.consts.is_json(object) {
                return Value::Dynamic;
            }
            return object.if_unread().unwrap_or(Value::Dynamic);
        };
        let version = self.consts.angular_version();
        let is_member = |member: &str| {
            member == key && version.is_none_or(|version| version.has_enum_member(member))
        };
        match members.iter().find(|(member, _)| is_member(member)) {
            Some((member, value)) => Value::Enum {
                name: name.into(),
                value: Box::new(Value::Number(*value)),
                core_member: Some(member),
            },
            None => Value::Undefined,
        }
    }

    /// The enum in [`CORE_ENUMS`] that `reference` imports, by name or through
    /// a namespace import.
    fn imported_core_enum(&self, reference: &Value<'a>) -> Option<CoreEnum> {
        let Value::Reference { name, kind: RefKind::Import { local, namespace, .. } } = reference
        else {
            return None;
        };
        let import = self.consts.scope().import((*local).or(*namespace)?)?;
        core_enum(import.module, import.imported.unwrap_or(name))
    }

    #[inline(never)]
    fn static_member(&self, class: &'a Class<'a>, key: Key<'_>, depth: u16) -> Value<'a> {
        let value = match static_property(class, &key.text()) {
            Ok(value) => value,
            Err(member) => return member,
        };
        let _entered = self.enter();
        self.eval(value, depth, &Frame::at(self.consts.scope().block_of(class)))
    }
}

/// A reference to the variable `name`, which has no value here.
fn declared_variable<'a>(name: &str) -> Value<'a> {
    Value::Reference { name: name.into(), kind: RefKind::Other }
}

/// What the static property `key` of `class` starts with, or else the value of the member.
fn static_property<'a>(class: &'a Class<'a>, key: &str) -> Result<&'a Expression<'a>, Value<'a>> {
    let mut overloads = 0;
    let mut method = None;
    for element in &class.body.body {
        match element {
            ClassElement::MethodDefinition(m)
                if m.r#static && m.key.static_name().is_some_and(|n| n == key) =>
            {
                if m.kind != MethodDefinitionKind::Method {
                    let kind = RefKind::StaticMember(m.span, name_node(&m.key, m.span));
                    return Err(Value::Reference { name: key.into(), kind });
                }
                if m.value.body.is_none() {
                    overloads += 1;
                }
                if m.value.body.is_some() || method.is_none() {
                    method = Some(&*m.value);
                }
            }
            ClassElement::PropertyDefinition(p)
                if method.is_none()
                    && p.r#static
                    && p.key.static_name().is_some_and(|n| n == key) =>
            {
                return p.value.as_ref().ok_or_else(|| {
                    let kind = RefKind::StaticMember(p.span, name_node(&p.key, p.span));
                    Value::Reference { name: key.into(), kind }
                });
            }
            _ => {}
        }
    }
    Err(method.map_or(Value::Undefined, |method| Value::Reference {
        name: key.into(),
        kind: RefKind::Function(method, overloads),
    }))
}

/// The value of the property `key` of the object literal `value` as it is.
fn own_property<'a>(value: Value<'a>, key: &str) -> Value<'a> {
    let Value::Object(props) = value else { return Value::Dynamic };
    props.into_iter().rev().find(|p| p.key == key).map_or(Value::Undefined, |p| p.value)
}

/// The name of a property that isn't computed.
fn written_key(key: &PropertyKey<'_>) -> Option<String> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.to_string()),
        PropertyKey::StaticStringLiteral(s) | PropertyKey::StringLiteral(s) => {
            s.value.as_str().map(str::to_string)
        }
        PropertyKey::StaticNumericLiteral(n) | PropertyKey::NumericLiteral(n) => {
            Some(format_number_like_js(n.value))
        }
        _ => None,
    }
}

fn enum_member_name<'a>(member: &'a TSEnumMemberName<'a>) -> Option<&'a str> {
    match member {
        TSEnumMemberName::Identifier(id) => Some(id.name.as_str()),
        TSEnumMemberName::String(s) | TSEnumMemberName::ComputedString(s) => s.value.as_str(),
        TSEnumMemberName::ComputedTemplateString(t) => {
            t.quasis.first().and_then(|q| q.value.cooked?.as_str())
        }
    }
}

/// Inside the initializers of `e`, a member's name refers to the member.
fn enum_frame<'a>(e: &'a TSEnumDeclaration<'a>, block: Option<usize>) -> Frame<'a> {
    let names = e.body.members.iter().filter_map(|member| enum_member_name(&member.id));
    let bindings = names
        .map(|name| {
            let value = Value::Reference { name: name.into(), kind: RefKind::Other };
            (name, Binding::new(value, None))
        })
        .collect();
    Frame { bindings, in_call: false, block }
}

/// Adds the member `key` of the enum `e` to `props`.
fn add_enum_member<'a>(
    props: &mut std::vec::Vec<Prop<'a>>,
    e: &TSEnumDeclaration<'a>,
    key: &str,
    value: Value<'a>,
) {
    let value =
        Value::Enum { name: e.id.name.to_string(), value: Box::new(value), core_member: None };
    props.push(Prop { key: key.to_string(), value, expr: None, origin: None });
}

/// Appends what `value` is in a template literal to `text`. `Err` has the value of the template
/// when it can't be told.
fn add_text<'a>(text: &mut String, value: Value<'a>) -> Result<(), Value<'a>> {
    match literal(value) {
        Value::Dynamic => return Err(Value::Dynamic),
        value if let Some(unknown) = value.if_unread() => return Err(unknown),
        value => text.push_str(&to_js_string(&value)),
    }
    Ok(())
}

/// The first operand of `b`, and the operations with the others, the last one first: `a + b + c`
/// is `(a + b) + c`, as deep as there are operands, such as the lines of a template. `None` for an
/// operator that isn't evaluated.
fn operations<'a>(
    b: &'a BinaryExpression<'a>,
) -> Option<(&'a Expression<'a>, std::vec::Vec<&'a BinaryExpression<'a>>)> {
    let is_known = |b: &BinaryExpression<'a>| {
        !matches!(b.operator, BinaryOperator::In | BinaryOperator::Instanceof)
    };
    if !is_known(b) {
        return None;
    }
    let mut operations = vec![b];
    let mut first = b;
    while let Expression::BinaryExpression(left) = &first.left
        && is_known(left)
    {
        operations.push(left);
        first = left;
    }
    Some((&first.left, operations))
}

/// The value of `left` and `right` with `operator` between them. Operands must be primitives (an
/// enum member counts as its value).
#[inline(never)]
fn operation<'a>(operator: BinaryOperator, left: Value<'a>, right: Value<'a>) -> Value<'a> {
    match (left, literal(right)) {
        (Value::Dynamic, _) | (_, Value::Dynamic) => Value::Dynamic,
        (value, _) | (_, value) if let Some(unknown) = value.if_unread() => unknown,
        (Value::String(mut text), right) if operator == BinaryOperator::Addition => {
            text.push_str(&to_js_string(&right));
            Value::String(text)
        }
        (left, right) => binary(operator, &left, &right),
    }
}

// =============================================================================
// Input transforms
// =============================================================================

const NO_FUNCTION: &str = "Input transform must be a function";

/// What ngtsc checks of the function an input `transform` names.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TransformFunction {
    /// Not a function: a class, or a constant whose type is one.
    #[cfg(feature = "cross_file_elision")]
    No,
    /// It has type parameters, which ngtsc rejects.
    Generic,
    /// It has more than one signature, which ngtsc rejects.
    Overloaded,
    /// Its first parameter has no type, which ngtsc rejects.
    UntypedParameter,
    /// Its first parameter is a rest parameter, which ngtsc rejects.
    SpreadParameter,
    /// The type of its first parameter names this type, which the file of the
    /// function doesn't export. Only for a function of another file.
    #[cfg(feature = "cross_file_elision")]
    UnexportedType(String),
    /// A function expression in the arguments of a function of another file, by its place among
    /// them (see [`ForeignRef::argument`]).
    #[cfg(feature = "cross_file_elision")]
    Argument(usize),
    /// One that ngtsc takes.
    Valid,
}

impl TransformFunction {
    fn read(def: FnDef<'_>, signatures: usize) -> Self {
        if def.is_generic() {
            return Self::Generic;
        }
        if signatures > 1 {
            return Self::Overloaded;
        }
        match def.first_param_type() {
            Err(()) => Self::UntypedParameter,
            Ok(Some(_)) if def.params().items.is_empty() => Self::SpreadParameter,
            Ok(_) => Self::Valid,
        }
    }

    /// The one that `value`, declared in the file of `consts`, names.
    #[cfg(feature = "cross_file_elision")]
    pub(crate) fn of(value: &Value<'_>, consts: &super::StringConsts<'_>) -> Option<Self> {
        match value {
            Value::Reference { name, kind: RefKind::Function(function, overloads) } => {
                let def = FnDef::Function(consts.scope().first_declaration(name, function));
                Some(match (Self::read(def, *overloads), def.first_param_type()) {
                    (Self::Valid, Ok(Some(ty))) => {
                        let mut check = UnexportedType::new(consts.scope(), def.span());
                        check.exported_by = ExportedBy::Module {
                            exports_all: consts
                                .program()
                                .is_some_and(crate::util::exports_every_declaration),
                        };
                        check.visit_ts_type(ty);
                        let found = check.found.map(|(name, _)| name.to_string());
                        found.map_or(Self::Valid, Self::UnexportedType)
                    }
                    (function, _) => function,
                })
            }
            Value::Reference {
                kind:
                    RefKind::Class(_)
                    | RefKind::StaticMember(..)
                    | RefKind::Namespace(..)
                    | RefKind::Other,
                ..
            } => Some(Self::No),
            _ => None,
        }
    }

    /// ngtsc's error, with whether it comes before the checks that look at
    /// the class of the input.
    fn error(&self) -> Option<(&'static str, bool)> {
        Some(match self {
            #[cfg(feature = "cross_file_elision")]
            Self::No => (NO_FUNCTION, true),
            Self::Generic => ("Input transform function cannot be generic", true),
            Self::Overloaded => ("Input transform function cannot have multiple signatures", true),
            Self::UntypedParameter => {
                ("Input transform function first parameter must have a type", false)
            }
            Self::SpreadParameter => {
                ("Input transform function first parameter cannot be a spread parameter", false)
            }
            #[cfg(feature = "cross_file_elision")]
            Self::UnexportedType(_) | Self::Argument(_) => return None,
            Self::Valid => return None,
        })
    }
}

/// ngtsc's checks on an input `transform`
/// (`parseDecoratorInputTransformFunction` in
/// packages/compiler-cli/src/ngtsc/annotations/directive/src/shared.ts), with
/// the node each error points at.
///
/// `position` is the index in the `inputs:` array, `None` for
/// `@Input({ transform })`; `container` is the `inputs:` value or the `@Input`
/// argument, where ngtsc reports a transform that isn't even a reference.
pub(crate) fn transform_error<'a>(
    transform: &Prop<'a>,
    position: Option<usize>,
    input_name: &str,
    class: &Class<'a>,
    consts: &super::StringConsts<'a>,
    container: Span,
) -> Option<FatalError> {
    let scope = consts.scope();
    let value = &transform.value;
    // For the index, all errors are where the value is.
    let located = |error: FatalError| {
        if !consts.checks_only() {
            return error;
        }
        let position = position.map(|position| position.to_string());
        let path: std::vec::Vec<_> =
            position.as_deref().into_iter().chain(std::iter::once("transform")).collect();
        error.about(container, &path, true)
    };
    let wrong_type = |message: &str, span: Span| {
        let error = value.wrong_type_error(message, span, scope);
        Some(match transform.expr {
            _ if consts.checks_only() => located(error),
            Some(expr) => error.traced(value, expr, &Evaluator::new(consts)),
            None => error,
        })
    };
    let expr_span = transform.expr.map_or(container, GetSpan::span);
    // ngtsc's `value.node`: where the reference is declared, or the expression
    // that isn't analyzable. For a declaration in another file, the nearest
    // thing in this one is the expression.
    let node = || value_node_span(value, expr_span, scope);
    let conflicting = format!("ngAcceptInputType_{input_name}");
    let clash = || {
        class
            .body
            .body
            .iter()
            .any(|el| {
                el.r#static()
                    && el
                        .property_key()
                        .and_then(PropertyKey::static_name)
                        .is_some_and(|n| js_str_to_str(n.as_js_str()) == conflicting.as_str())
            })
            .then(|| {
                located(FatalError::new(
                    ErrorCode::ConflictingInputTransform,
                    format!(
                        "Class cannot have both a transform function on Input {input_name} and a static member called {conflicting}"
                    ),
                    node(),
                ))
            })
    };
    #[cfg(feature = "cross_file_elision")]
    let unexported = |function: &TransformFunction, file: &str| {
        let TransformFunction::UnexportedType(name) = function else { return None };
        // ngtsc has the error at the type, in the other file.
        let message = format!("Unable to import type {name}.");
        let reason = format!("The symbol is not exported from {}.", file.replace('\\', "/"));
        let code = ErrorCode::ImportGenerationFailure;
        Some(located(FatalError::new(code, message, node()).with_help(reason)))
    };
    // A value that isn't even a reference.
    let no_function = || match position {
        Some(i) => format!(
            "Transform of value at position {i} of @Directive.inputs array must be a function"
        ),
        None => NO_FUNCTION.to_string(),
    };
    if consts.is_local()
        && !value.is_foreign_module()
        && matches!(
            value,
            Value::Function(_)
                | Value::ForeignFunction(_)
                | Value::Reference { .. }
                | Value::Dynamic
        )
    {
        return None;
    }
    let def = match value {
        Value::Function(def) => *def,
        Value::ForeignFunction(function) => {
            let error = function.error();
            if let Some((message, true)) = error {
                return wrong_type(message, node());
            }
            return clash().or_else(|| {
                #[cfg(feature = "cross_file_elision")]
                if let Some(error) = unexported(function, "") {
                    return Some(error);
                }
                error.and_then(|(message, _)| wrong_type(message, node()))
            });
        }
        Value::Reference { name, kind: RefKind::Function(function, _) } => {
            FnDef::Function(scope.first_declaration(name, function))
        }
        _ if value.is_foreign_module() => return wrong_type(&no_function(), container),
        // One of this file that another file only passes on.
        #[cfg(feature = "cross_file_elision")]
        Value::Reference {
            kind: RefKind::Import { target: Some(target), local: None, .. },
            ..
        } if name_in_file(target, consts).is_some() => {
            return clash();
        }
        // An imported function is read by the resolver. Without one, whether
        // it's generic or overloaded is unknown, and only the import itself is
        // assumed to be a function, not a value computed from it (`!FLAG`,
        // `make()`), which the caller reports as imported. `ns.f` and `OBJ.f`
        // are functions ngtsc can't name in the compiled file.
        Value::Reference { kind: RefKind::Import { local, named, target, .. }, .. } => {
            #[cfg(feature = "cross_file_elision")]
            let function = target.as_ref().zip(consts.resolver()).and_then(|(target, resolver)| {
                Some((target, resolver.transform_function(target)?))
            });
            #[cfg(not(feature = "cross_file_elision"))]
            let function: Option<((), TransformFunction)> = {
                let _ = target;
                None
            };
            let error = function.as_ref().and_then(|(_, function)| function.error());
            if let Some((message, true)) = error {
                return wrong_type(message, node());
            }
            // A function of this file that another file has called: ngtsc names it like the
            // parameter there, or not at all.
            #[cfg(feature = "cross_file_elision")]
            let can_be_named = target.as_ref().is_some_and(|target| target.is_named)
                || consts.resolver().is_some_and(ImportValueResolver::reads_own_file);
            #[cfg(not(feature = "cross_file_elision"))]
            let can_be_named = false;
            return clash().or_else(|| {
                if local.is_none() && matches!(named, NamedBy::Nothing) && !can_be_named {
                    return wrong_type("Input transform function could not be referenced", node());
                }
                #[cfg(feature = "cross_file_elision")]
                if let Some((target, function)) = &function
                    && let Some(error) = unexported(function, &target.file)
                {
                    return Some(error);
                }
                error.and_then(|(message, _)| wrong_type(message, node()))
            });
        }
        // A `declare function` of TypeScript's library: neither generic nor
        // overloaded. The index can have found another global, which is assumed to be one.
        Value::Reference { name, kind: RefKind::Global }
            if es_global_function_param(name).is_some()
                || !is_es_global(name) && !HOST_GLOBALS.contains(&name.as_str()) =>
        {
            return clash();
        }
        // A global declared outside the file (`atob`) is assumed to be a
        // function, like an imported one.
        Value::Reference { kind: RefKind::Ambient, .. } => return clash(),
        Value::Reference { .. } | Value::Dynamic => return wrong_type(NO_FUNCTION, node()),
        _ => return wrong_type(&no_function(), container),
    };
    let signatures = match value {
        Value::Reference { kind: RefKind::Function(_, overloads), .. } => *overloads,
        _ => 1,
    };
    let error = TransformFunction::read(def, signatures).error();
    if let Some((message, true)) = error {
        return wrong_type(message, node());
    }
    if let Some(error) = clash() {
        return Some(error);
    }
    if let Some((message, _)) = error {
        return wrong_type(message, node());
    }
    match def.first_param_type() {
        Ok(None) | Err(()) => None,
        Ok(Some(ty)) => {
            // An arrow written in a member's `@Input` sees the class's type
            // parameters.
            let in_class = matches!(value, Value::Function(_))
                && class.body.span.contains_inclusive(def.span());
            let class_params = class.type_parameters.as_deref().filter(|_| in_class);
            // One written in a function the metadata calls sees that
            // function's type parameters.
            let helper_params = match value {
                Value::Function(_) => scope.enclosing_type_parameters(def.span()),
                _ => None,
            };
            let mut check = UnexportedType::new(scope, def.span());
            check.with_params(helper_params, |check| {
                check.with_params(class_params, |check| check.visit_ts_type(ty));
            });
            check.found.map(|(_, declaration)| {
                FatalError::new(
                    ErrorCode::SymbolNotExported,
                    "Symbol must be exported in order to be used as the type of an Input transform function",
                    ty.span(),
                )
                .with_related([(declaration, "The symbol is declared here.".to_string())])
            })
        }
    }
}

/// The name this file has for the function `target`, when a value of another file has it from here:
/// that file imports this one.
#[cfg(feature = "cross_file_elision")]
pub(crate) fn name_in_file<'t, 'a: 't>(
    target: &'t ForeignRef,
    consts: &super::StringConsts<'a>,
) -> Option<&'t str> {
    let resolver = consts.resolver()?;
    let [name] = target.path.as_slice() else { return None };
    if !resolver.reads_own_file() {
        return None;
    }
    if resolver.own_file().is_some_and(|file| file == target.file) {
        return Some(name);
    }
    consts.scope().imports.iter().find_map(|(name, import)| {
        let value = resolver.resolve(import.module, import.imported?)?;
        matches!(value, StaticValue::Reference(found)
            if found.file == target.file && found.path == target.path)
        .then_some(*name)
    })
}

/// The node of ngtsc's `value.node`: a function expression, the declaration a
/// reference resolves to, or else the expression written.
pub fn value_node_span(value: &Value<'_>, expr_span: Span, scope: &FileScope<'_>) -> Span {
    let visible = |name: &str| scope.declarations(scope.home_block(name));
    let span = match value {
        Value::Function(def) => Some(def.span()),
        // Declared at the top level or in a namespace.
        Value::Reference { name, kind: RefKind::Function(function, _) } => {
            let scope = scope.scope_of(*function);
            if scope.is_top_level_function(name, function) {
                scope.declaration_spans.get(name.as_str()).copied()
            } else {
                scope.first_static_method(function).map(|m| m.span)
            }
        }
        Value::Reference { kind: RefKind::Class(class), .. } => class
            .id
            .as_ref()
            .and_then(|id| scope.scope_of(*class).declaration_spans.get(id.name.as_str()).copied()),
        Value::Reference {
            kind: RefKind::StaticMember(span, _) | RefKind::Namespace(span, _),
            ..
        } => Some(*span),
        Value::Reference { name, kind: RefKind::Other }
            if matches!(
                visible(name).variables.get(name.as_str()),
                Some(Variable::Declared(_))
            ) =>
        {
            visible(name).declaration_spans.get(name.as_str()).copied()
        }
        _ => None,
    };
    span.unwrap_or(expr_span)
}

/// Finds what ngtsc's `assertEmittableInputType` rejects in a transform's
/// parameter type: a type reference whose name is a plain identifier that
/// resolves to a declaration in the file of the function that isn't exported,
/// which can't be written into the `.d.ts`. A type parameter never is. `typeof X` and the
/// left side of `X.Y` aren't type references, so they're never checked.
struct UnexportedType<'s, 'a> {
    scope: &'s FileScope<'a>,
    /// The namespace block the function is written in (`None`: the top level).
    block: Option<usize>,
    /// The type parameters in scope and their declarations, innermost last.
    type_params: std::vec::Vec<(&'a str, Span)>,
    exported_by: ExportedBy,
    /// The name and the declaration of the first one found.
    found: Option<(&'a str, Span)>,
}

impl<'s, 'a> UnexportedType<'s, 'a> {
    /// For a function at `span`: its types resolve where it's written, in a
    /// namespace or not.
    fn new(scope: &'s FileScope<'a>, span: Span) -> Self {
        let block = scope.block_at(span);
        Self {
            scope,
            block,
            type_params: std::vec::Vec::new(),
            exported_by: ExportedBy::Itself,
            found: None,
        }
    }

    /// Visits `walk` with `params` in scope.
    fn with_params(
        &mut self,
        params: Option<&TSTypeParameterDeclaration<'a>>,
        walk: impl FnOnce(&mut Self),
    ) {
        let len = self.type_params.len();
        self.type_params.extend(
            params.into_iter().flat_map(|d| &d.params).map(|p| (p.name.name.as_str(), p.span)),
        );
        walk(self);
        self.type_params.truncate(len);
    }
}

impl<'a> Visit<'a> for UnexportedType<'_, 'a> {
    fn visit_ts_type_reference(&mut self, reference: &TSTypeReference<'a>) {
        if let TSTypeName::IdentifierReference(id) = &reference.type_name {
            let name = id.name.as_str();
            // Innermost first: a type parameter shadows a declaration.
            let type_param = self.type_params.iter().rev().find(|(param, _)| *param == name);
            if self.found.is_none() {
                self.found = type_param
                    .map(|(_, span)| *span)
                    .or_else(|| self.scope.unexported_type(self.block, name, self.exported_by))
                    .map(|declaration| (name, declaration));
            }
        }
        if let Some(args) = &reference.type_arguments {
            self.visit_ts_type_parameter_instantiation(args);
        }
    }

    fn visit_ts_mapped_type(&mut self, ty: &TSMappedType<'a>) {
        let len = self.type_params.len();
        self.type_params.push((ty.key.name.as_str(), ty.key.span));
        walk::walk_ts_mapped_type(self, ty);
        self.type_params.truncate(len);
    }

    fn visit_ts_function_type(&mut self, ty: &TSFunctionType<'a>) {
        self.with_params(ty.type_parameters.as_deref(), |v| walk::walk_ts_function_type(v, ty));
    }

    fn visit_ts_constructor_type(&mut self, ty: &TSConstructorType<'a>) {
        self.with_params(ty.type_parameters.as_deref(), |v| walk::walk_ts_constructor_type(v, ty));
    }

    fn visit_ts_method_signature(&mut self, sig: &TSMethodSignature<'a>) {
        self.with_params(sig.type_parameters.as_deref(), |v| {
            walk::walk_ts_method_signature(v, sig)
        });
    }

    fn visit_ts_call_signature_declaration(&mut self, sig: &TSCallSignatureDeclaration<'a>) {
        self.with_params(sig.type_parameters.as_deref(), |v| {
            walk::walk_ts_call_signature_declaration(v, sig);
        });
    }

    fn visit_ts_construct_signature_declaration(
        &mut self,
        sig: &TSConstructSignatureDeclaration<'a>,
    ) {
        self.with_params(sig.type_parameters.as_deref(), |v| {
            walk::walk_ts_construct_signature_declaration(v, sig);
        });
    }

    /// `infer U` declares `U` for the `extends` clause and the true branch.
    fn visit_ts_conditional_type(&mut self, ty: &TSConditionalType<'a>) {
        self.visit_ts_type(&ty.check_type);
        let mut infers = InferNames(std::vec::Vec::new());
        infers.visit_ts_type(&ty.extends_type);
        let len = self.type_params.len();
        self.type_params.extend(infers.0);
        self.visit_ts_type(&ty.extends_type);
        self.visit_ts_type(&ty.true_type);
        self.type_params.truncate(len);
        self.visit_ts_type(&ty.false_type);
    }
}

/// The type parameters `infer` declares in a conditional type's `extends`
/// clause (not those of a conditional type nested in it).
struct InferNames<'a>(std::vec::Vec<(&'a str, Span)>);

impl<'a> Visit<'a> for InferNames<'a> {
    fn visit_ts_infer_type(&mut self, ty: &TSInferType<'a>) {
        self.0.push((ty.type_parameter.name.name.as_str(), ty.type_parameter.span));
    }

    fn visit_ts_conditional_type(&mut self, _: &TSConditionalType<'a>) {}
}

/// The identifiers an expression mentions.
struct Mentions<'a>(std::vec::Vec<&'a str>);

impl<'a> Visit<'a> for Mentions<'a> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        self.0.push(id.name.as_str());
    }
}

/// What `function`, with `overloads` body-less declarations, returns when its
/// body is just a `return`: the only one ngtsc evaluates. A body-less first
/// declaration (an overload, `declare function`) isn't.
fn returned<'a>(
    function: &'a Function<'a>,
    overloads: usize,
) -> Option<Option<&'a Expression<'a>>> {
    let body = function.body.as_ref().filter(|_| overloads == 0)?;
    let [Statement::ReturnStatement(ret)] = body.statements.as_slice() else { return None };
    body.directives.is_empty().then_some(ret.argument.as_ref())
}

fn is_function(expr: &Expression<'_>) -> bool {
    matches!(expr, Expression::ArrowFunctionExpression(_) | Expression::FunctionExpression(_))
}

/// An arrow or function expression written in place, which ngtsc can analyze
/// as an input transform.
fn function_value<'a>(expr: &'a Expression<'a>) -> Option<Value<'a>> {
    match expr {
        Expression::ArrowFunctionExpression(f) => Some(Value::Function(FnDef::Arrow(f))),
        Expression::FunctionExpression(f) => Some(Value::Function(FnDef::Function(f))),
        _ => None,
    }
}

/// Binds a parameter to the `value` that is written as `origin`.
fn bind_value<'a>(
    frame: &mut Frame<'a>,
    pattern: &'a BindingPattern<'a>,
    value: Value<'a>,
    origin: Option<&'a Expression<'a>>,
) {
    bind(frame, pattern, Binding::new(value, origin));
}

/// Bind a parameter: a destructured parameter's names aren't evaluated.
fn bind<'a>(frame: &mut Frame<'a>, pattern: &'a BindingPattern<'a>, binding: Binding<'a>) {
    if let BindingPattern::BindingIdentifier(id) = pattern {
        frame.bindings.insert(id.name.as_str(), binding);
        return;
    }
    let mut names = std::vec::Vec::new();
    collect_bindings(pattern, &mut std::vec::Vec::new(), &mut names);
    for (name, _) in names {
        frame.bindings.insert(name, Binding::new(Value::Dynamic, None));
    }
}

/// Whether an expression uses a name bound in a called function's frame, or
/// that function's `this` or `arguments`. Names are scoped like JavaScript
/// does: a parameter, variable, function or class the expression declares
/// itself (in a nested function, block, loop or `catch`) hides the frame's,
/// and a nested non-arrow function has its own `this` and `arguments`.
struct UsesFrame<'f, 'a> {
    frame: &'f Frame<'a>,
    /// Resolves the names of the namespace block the frame is in, if any.
    scope: &'f FileScope<'a>,
    found: bool,
    /// The names each scope entered inside the expression declares, innermost last.
    scopes: std::vec::Vec<std::vec::Vec<String>>,
    /// How many functions entered inside the expression have their own
    /// `arguments` (non-arrow functions) ...
    own_arguments: usize,
    /// ... and their own `this` (those, and class bodies).
    own_this: usize,
}

impl<'f, 'a> UsesFrame<'f, 'a> {
    fn new(frame: &'f Frame<'a>, scope: &'f FileScope<'a>) -> Self {
        Self {
            frame,
            scope,
            found: false,
            scopes: std::vec::Vec::new(),
            own_arguments: 0,
            own_this: 0,
        }
    }

    fn declared(&self, name: &str) -> bool {
        self.scopes.iter().any(|scope| scope.iter().any(|n| n == name))
    }

    /// Visits `f` with `names` in scope.
    fn scoped(&mut self, names: std::vec::Vec<String>, f: impl FnOnce(&mut Self)) {
        self.scopes.push(names);
        f(self);
        self.scopes.pop();
    }
}

/// The names a binding pattern declares.
fn bound_names(pattern: &BindingPattern<'_>, out: &mut std::vec::Vec<String>) {
    match pattern {
        BindingPattern::BindingIdentifier(id) => out.push(id.name.to_string()),
        BindingPattern::AssignmentPattern(p) => bound_names(&p.left, out),
        BindingPattern::ObjectPattern(p) => {
            for prop in &p.properties {
                bound_names(&prop.value, out);
            }
            if let Some(rest) = &p.rest {
                bound_names(&rest.argument, out);
            }
        }
        BindingPattern::ArrayPattern(p) => {
            for element in
                p.elements.iter().filter_map(oxc_ast::ast::ArrayPatternElement::as_binding_pattern)
            {
                bound_names(element, out);
            }
            if let Some(rest) = &p.rest {
                bound_names(&rest.argument, out);
            }
        }
    }
}

/// The names a function's parameters declare.
fn parameter_names(params: &FormalParameters<'_>, out: &mut std::vec::Vec<String>) {
    for param in &params.items {
        bound_names(&param.pattern, out);
    }
    if let Some(rest) = &params.rest {
        bound_names(&rest.rest.argument, out);
    }
}

/// The names `let`, `const`, `class` and `function` declarations directly in
/// a block declare, for the whole block.
fn lexical_names(statements: &[Statement<'_>], out: &mut std::vec::Vec<String>) {
    for statement in statements {
        match statement {
            Statement::VariableDeclaration(decl) if decl.kind != VariableDeclarationKind::Var => {
                for d in &decl.declarations {
                    bound_names(&d.id, out);
                }
            }
            Statement::FunctionDeclaration(f) => {
                out.extend(f.id.as_ref().map(|id| id.name.to_string()));
            }
            Statement::ClassDeclaration(c) => {
                out.extend(c.id.as_ref().map(|id| id.name.to_string()));
            }
            _ => {}
        }
    }
}

/// The names `var` declarations in a function body declare (in nested blocks
/// too, but not in nested functions or classes), for the whole function.
struct VarNames<'n>(&'n mut std::vec::Vec<String>);

impl<'a> Visit<'a> for VarNames<'_> {
    fn visit_variable_declaration(&mut self, decl: &VariableDeclaration<'a>) {
        if decl.kind == VariableDeclarationKind::Var {
            for d in &decl.declarations {
                bound_names(&d.id, self.0);
            }
        }
    }

    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}

    fn visit_arrow_function_expression(&mut self, _: &ArrowFunctionExpression<'a>) {}

    fn visit_class(&mut self, _: &Class<'a>) {}
}

/// Adds the `var`s in the blocks of a statement to the file or namespace body
/// it is in, which they belong to.
struct HoistedVars<'s, 'a>(&'s mut Declarations<'a>);

impl<'a> Visit<'a> for HoistedVars<'_, 'a> {
    fn visit_variable_declaration(&mut self, declaration: &VariableDeclaration<'a>) {
        if declaration.kind == VariableDeclarationKind::Var {
            self.0.declare_variables(self.alloc(declaration), false);
        }
    }

    fn visit_expression(&mut self, _: &Expression<'a>) {}

    fn visit_function(&mut self, _: &Function<'a>, _: ScopeFlags) {}

    fn visit_class(&mut self, _: &Class<'a>) {}
}

/// The names a function body declares: its `var`s and its lexical declarations.
fn body_names(body: &FunctionBody<'_>, out: &mut std::vec::Vec<String>) {
    let mut vars = VarNames(out);
    for statement in &body.statements {
        vars.visit_statement(statement);
    }
    lexical_names(&body.statements, out);
}

impl<'a> Visit<'a> for UsesFrame<'_, 'a> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        let name = id.name.as_str();
        // One the class is in too is in scope where its metadata is compiled.
        let in_namespace = || {
            let block = self.frame.block.and_then(|from| self.scope.declaring_block(from, name));
            block.is_some() && block != self.scope.home_block(name)
        };
        self.found |= if name == "arguments" && self.frame.in_call {
            self.own_arguments == 0 && !self.declared(name)
        } else {
            (self.frame.bindings.contains_key(name) || in_namespace()) && !self.declared(name)
        };
    }

    fn visit_this_expression(&mut self, _: &ThisExpression) {
        self.found |= self.frame.in_call && self.own_this == 0;
    }

    fn visit_super(&mut self, _: &Super) {
        self.found |= self.frame.in_call && self.own_this == 0;
    }

    // Types are erased from the emitted code, so a name used only in one
    // (`(v: string): typeof name => v`, `v as typeof name`, `id<typeof name>(v)`)
    // doesn't need to be in scope where the transform is emitted. The runtime
    // parts around them (a parameter's default, the expression inside `as`,
    // `satisfies`, `<T>x` and `x!`) are still visited.
    fn visit_ts_type(&mut self, _: &TSType<'a>) {}

    fn visit_ts_type_parameter_declaration(&mut self, _: &TSTypeParameterDeclaration<'a>) {}

    fn visit_ts_type_parameter_instantiation(&mut self, _: &TSTypeParameterInstantiation<'a>) {}

    fn visit_ts_type_alias_declaration(&mut self, _: &TSTypeAliasDeclaration<'a>) {}

    fn visit_ts_interface_declaration(&mut self, _: &TSInterfaceDeclaration<'a>) {}

    fn visit_function(&mut self, f: &Function<'a>, flags: ScopeFlags) {
        let mut names = std::vec::Vec::new();
        // A function expression's own name is in scope in its body; a
        // declaration's is declared in the enclosing block.
        names.extend(f.id.as_ref().map(|id| id.name.to_string()));
        parameter_names(&f.params, &mut names);
        if let Some(body) = &f.body {
            body_names(body, &mut names);
        }
        self.own_arguments += 1;
        self.own_this += 1;
        self.scoped(names, |v| walk::walk_function(v, f, flags));
        self.own_arguments -= 1;
        self.own_this -= 1;
    }

    fn visit_arrow_function_expression(&mut self, f: &ArrowFunctionExpression<'a>) {
        let mut names = std::vec::Vec::new();
        parameter_names(&f.params, &mut names);
        if let ArrowFunctionBody::FunctionBody(body) = &f.body {
            body_names(body, &mut names);
        }
        self.scoped(names, |v| walk::walk_arrow_function_expression(v, f));
    }

    fn visit_class(&mut self, class: &Class<'a>) {
        // A class expression's own name is in scope in its body.
        let names = class.id.iter().map(|id| id.name.to_string()).collect();
        self.scoped(names, |v| {
            if let Some(heritage) = &class.heritage {
                v.visit_expression(&heritage.expression);
            }
            v.own_this += 1;
            v.visit_class_body(&class.body);
            v.own_this -= 1;
        });
    }

    fn visit_static_block(&mut self, block: &StaticBlock<'a>) {
        let mut names = std::vec::Vec::new();
        let mut vars = VarNames(&mut names);
        for statement in &block.body {
            vars.visit_statement(statement);
        }
        lexical_names(&block.body, &mut names);
        self.scoped(names, |v| walk::walk_static_block(v, block));
    }

    fn visit_block_statement(&mut self, block: &BlockStatement<'a>) {
        let mut names = std::vec::Vec::new();
        lexical_names(&block.body, &mut names);
        self.scoped(names, |v| walk::walk_block_statement(v, block));
    }

    fn visit_for_statement(&mut self, stmt: &ForStatement<'a>) {
        let mut names = std::vec::Vec::new();
        if let Some(ForStatementInit::VariableDeclaration(decl)) = &stmt.init
            && decl.kind != VariableDeclarationKind::Var
        {
            for d in &decl.declarations {
                bound_names(&d.id, &mut names);
            }
        }
        self.scoped(names, |v| walk::walk_for_statement(v, stmt));
    }

    fn visit_for_in_statement(&mut self, stmt: &ForInStatement<'a>) {
        let names = loop_names(&stmt.left);
        self.scoped(names, |v| walk::walk_for_in_statement(v, stmt));
    }

    fn visit_for_of_statement(&mut self, stmt: &ForOfStatement<'a>) {
        let names = loop_names(&stmt.left);
        self.scoped(names, |v| walk::walk_for_of_statement(v, stmt));
    }

    fn visit_switch_statement(&mut self, stmt: &SwitchStatement<'a>) {
        // The discriminant is outside the cases' block.
        self.visit_expression(&stmt.discriminant);
        let mut names = std::vec::Vec::new();
        for case in &stmt.cases {
            lexical_names(&case.consequent, &mut names);
        }
        self.scoped(names, |v| {
            for case in &stmt.cases {
                v.visit_switch_case(case);
            }
        });
    }

    fn visit_catch_clause(&mut self, clause: &CatchClause<'a>) {
        let mut names = std::vec::Vec::new();
        if let Some(param) = &clause.param {
            bound_names(&param.pattern, &mut names);
        }
        self.scoped(names, |v| walk::walk_catch_clause(v, clause));
    }
}

/// The names a `for (let ... of/in ...)` head declares for the loop.
fn loop_names(left: &ForStatementLeft<'_>) -> std::vec::Vec<String> {
    let mut names = std::vec::Vec::new();
    if let ForStatementLeft::VariableDeclaration(decl) = left
        && decl.kind != VariableDeclarationKind::Var
    {
        for d in &decl.declarations {
            bound_names(&d.id, &mut names);
        }
    }
    names
}

/// ngtsc's `literal()`: an operand of a binary operator or a template literal
/// must be a primitive, and an enum member counts as its value.
fn literal(value: Value<'_>) -> Value<'_> {
    let value = match value {
        Value::Enum { value, .. } => *value,
        value => value,
    };
    match value {
        Value::Dynamic
        | Value::Null
        | Value::Undefined
        | Value::Bool(_)
        | Value::Number(_)
        | Value::String(_) => value,
        value => value.if_unread().unwrap_or(Value::Dynamic),
    }
}

/// `String(value)` for a primitive.
pub(crate) fn to_js_string(value: &Value<'_>) -> String {
    match value {
        Value::Null => "null".into(),
        Value::Undefined => "undefined".into(),
        Value::Bool(b) => b.to_string(),
        Value::Number(n) => format_number_like_js(*n),
        Value::String(s) => s.clone(),
        // The strings of the arrays in it are joined with a comma too.
        Value::Array(items) => {
            let mut texts = std::vec::Vec::new();
            let mut rest: std::vec::Vec<_> = items.iter().rev().collect();
            while let Some(item) = rest.pop() {
                match item {
                    Value::Array(items) if !items.is_empty() => rest.extend(items.iter().rev()),
                    Value::Array(_) | Value::Null | Value::Undefined => texts.push(String::new()),
                    item => texts.push(to_js_string(item)),
                }
            }
            texts.join(",")
        }
        _ => "[object Object]".into(),
    }
}

/// `Number(value)`. Arrays convert through their string form, like in JavaScript.
fn to_number(value: &Value<'_>) -> f64 {
    match value {
        Value::Null => 0.0,
        Value::Bool(b) => f64::from(u8::from(*b)),
        Value::Number(n) => *n,
        Value::String(s) => string_to_number(s),
        Value::Array(_) => string_to_number(&to_js_string(value)),
        _ => f64::NAN,
    }
}

/// JavaScript's `StringToNumber`.
fn string_to_number(s: &str) -> f64 {
    let is_js_space = |c: char| {
        matches!(
            c,
            '\t' | '\n' | '\u{b}' | '\u{c}' | '\r' | ' ' | '\u{a0}' | '\u{1680}' | '\u{2000}'
                ..='\u{200a}'
                    | '\u{2028}'
                    | '\u{2029}'
                    | '\u{202f}'
                    | '\u{205f}'
                    | '\u{3000}'
                    | '\u{feff}'
        )
    };
    let s = s.trim_matches(is_js_space);
    if s.is_empty() {
        return 0.0;
    }
    let radix = |digits: &str, radix: u32| {
        if digits.is_empty() {
            return f64::NAN;
        }
        digits
            .chars()
            .try_fold(0.0, |acc: f64, c| {
                c.to_digit(radix).map(|d| acc * f64::from(radix) + f64::from(d))
            })
            .unwrap_or(f64::NAN)
    };
    match s.get(..2) {
        Some("0x" | "0X") => return radix(&s[2..], 16),
        Some("0o" | "0O") => return radix(&s[2..], 8),
        Some("0b" | "0B") => return radix(&s[2..], 2),
        _ => {}
    }
    let unsigned = s.strip_prefix(['+', '-']).unwrap_or(s);
    if unsigned == "Infinity" {
        return if s.starts_with('-') { f64::NEG_INFINITY } else { f64::INFINITY };
    }
    // Rust also parses `inf`, `nan`, ...: only accept JavaScript's decimal syntax.
    let (mantissa, exponent) = match unsigned.find(['e', 'E']) {
        Some(at) => (&unsigned[..at], Some(&unsigned[at + 1..])),
        None => (unsigned, None),
    };
    let (int, frac) = mantissa.split_once('.').unwrap_or((mantissa, ""));
    let digits = |s: &str| s.bytes().all(|b| b.is_ascii_digit());
    let valid_mantissa = digits(int) && digits(frac) && !(int.is_empty() && frac.is_empty());
    let valid_exponent = exponent.is_none_or(|e| {
        let e = e.strip_prefix(['+', '-']).unwrap_or(e);
        !e.is_empty() && digits(e)
    });
    if valid_mantissa && valid_exponent { s.parse().unwrap_or(f64::NAN) } else { f64::NAN }
}

/// JavaScript's `ToInt32`.
fn to_int32(n: f64) -> i32 {
    if !n.is_finite() {
        return 0;
    }
    (n.trunc().rem_euclid(4_294_967_296.0) as u32) as i32
}

pub(crate) fn unary<'a>(operator: UnaryOperator, value: &Value<'a>) -> Value<'a> {
    let value = match value {
        // An enum member is an object at runtime.
        Value::Enum { .. } => &Value::Dynamic,
        value => value,
    };
    let number = || if matches!(value, Value::Dynamic) { f64::NAN } else { to_number(value) };
    match operator {
        UnaryOperator::UnaryNegation => Value::Number(-number()),
        UnaryOperator::UnaryPlus => Value::Number(number()),
        UnaryOperator::LogicalNot => Value::Bool(!value.truthy()),
        UnaryOperator::BitwiseNot => Value::Number(f64::from(!to_int32(number()))),
        _ => Value::Dynamic,
    }
}

/// A binary operator on two primitives.
pub(crate) fn binary<'a>(
    operator: BinaryOperator,
    left: &Value<'a>,
    right: &Value<'a>,
) -> Value<'a> {
    let (l, r) = (to_number(left), to_number(right));
    let shift = || to_int32(r) as u32 & 31;
    match operator {
        BinaryOperator::Addition => match (left, right) {
            (Value::String(_), _) | (_, Value::String(_)) => {
                Value::String(to_js_string(left) + &to_js_string(right))
            }
            _ => Value::Number(l + r),
        },
        BinaryOperator::Subtraction => Value::Number(l - r),
        BinaryOperator::Multiplication => Value::Number(l * r),
        BinaryOperator::Division => Value::Number(l / r),
        BinaryOperator::Remainder => Value::Number(l % r),
        BinaryOperator::Exponential => {
            Value::Number(if r.is_nan() || (l.abs() == 1.0 && r.is_infinite()) {
                f64::NAN
            } else {
                l.powf(r)
            })
        }
        BinaryOperator::BitwiseAnd => Value::Number(f64::from(to_int32(l) & to_int32(r))),
        BinaryOperator::BitwiseOR => Value::Number(f64::from(to_int32(l) | to_int32(r))),
        BinaryOperator::BitwiseXOR => Value::Number(f64::from(to_int32(l) ^ to_int32(r))),
        BinaryOperator::ShiftLeft => Value::Number(f64::from(to_int32(l).wrapping_shl(shift()))),
        BinaryOperator::ShiftRight => Value::Number(f64::from(to_int32(l) >> shift())),
        BinaryOperator::ShiftRightZeroFill => {
            Value::Number(f64::from((to_int32(l) as u32) >> shift()))
        }
        BinaryOperator::LessThan => Value::Bool(compare(left, right, false)),
        BinaryOperator::GreaterThan => Value::Bool(compare(right, left, false)),
        BinaryOperator::LessEqualThan => Value::Bool(compare(left, right, true)),
        BinaryOperator::GreaterEqualThan => Value::Bool(compare(right, left, true)),
        BinaryOperator::Equality => Value::Bool(loose_equals(left, right)),
        BinaryOperator::Inequality => Value::Bool(!loose_equals(left, right)),
        BinaryOperator::StrictEquality => Value::Bool(strict_equals(left, right)),
        BinaryOperator::StrictInequality => Value::Bool(!strict_equals(left, right)),
        BinaryOperator::In | BinaryOperator::Instanceof => Value::Dynamic,
    }
}

/// `a < b` (or `a <= b`): strings compare by UTF-16 code units, anything else as numbers.
fn compare(a: &Value<'_>, b: &Value<'_>, or_equal: bool) -> bool {
    let ordering = match (a, b) {
        (Value::String(a), Value::String(b)) => Some(encode_utf16(a).cmp(encode_utf16(b))),
        _ => to_number(a).partial_cmp(&to_number(b)),
    };
    ordering.is_some_and(|o| o.is_lt() || (or_equal && o.is_eq()))
}

fn strict_equals(a: &Value<'_>, b: &Value<'_>) -> bool {
    match (a, b) {
        (Value::Null, Value::Null) | (Value::Undefined, Value::Undefined) => true,
        (Value::Bool(a), Value::Bool(b)) => a == b,
        (Value::Number(a), Value::Number(b)) => a == b,
        // By code units: `'\uD800' + '\uDC00'` is `'😀'`.
        (Value::String(a), Value::String(b)) => encode_utf16(a).eq(encode_utf16(b)),
        _ => false,
    }
}

fn loose_equals(a: &Value<'_>, b: &Value<'_>) -> bool {
    match (a, b) {
        (Value::Null | Value::Undefined, Value::Null | Value::Undefined) => true,
        (Value::Null | Value::Undefined, _) | (_, Value::Null | Value::Undefined) => false,
        (Value::String(_), Value::String(_)) => strict_equals(a, b),
        _ => to_number(a) == to_number(b),
    }
}

// =============================================================================
// `.d.ts` input transform types
// =============================================================================

/// An input transform whose first parameter the `.d.ts` can be typed with.
#[derive(Clone)]
enum Transform<'a> {
    /// A function defined in this file (its first declaration).
    Def(FnDef<'a>),
    /// A function of TypeScript's library: the type of its first parameter.
    Lib(&'static str),
    /// The export `.1` of the module `.0`.
    Import(&'a str, String),
}

/// Writes the type of the first parameter of a function of another module
/// (specifier, export name), with the function that names an export of a
/// module in the `.d.ts`: `i1.Opts`.
type TransformParam<'f> =
    &'f dyn Fn(&str, &str, &mut dyn FnMut(&str, &str) -> String) -> Option<String>;

/// The `.d.ts` type of each input transform's first parameter, for
/// `static ngAcceptInputType_<name>: T;`.
///
/// `transform_param` gives the type for a function of another module, `None`
/// when that isn't known. Such inputs are left out. `type_ref` names an export
/// of another module (specifier, export name).
pub fn input_transform_types<'a>(
    class: &'a Class<'a>,
    consts: &super::StringConsts<'a>,
    source: &'a str,
    comments: &'a [oxc_ast::ast::Comment],
    core_namespace: &str,
    transform_param: TransformParam<'_>,
    type_ref: &mut dyn FnMut(&str, &str) -> String,
) -> std::collections::HashMap<String, String> {
    let evaluator = Evaluator::new(consts);
    let scope = consts.scope();
    // The transform that ends up compiled for each input: a member `@Input`
    // overrides an `inputs:` entry, like the compiled inputs map.
    let mut transforms: std::vec::Vec<(String, Option<Transform<'a>>)> = std::vec::Vec::new();
    let mut record = |name: String, value: &Value<'a>| {
        let transform = match value {
            Value::Function(def) => Some(Transform::Def(*def)),
            // An overloaded function or static method is typed from its first
            // declaration, as ngtsc does.
            Value::Reference { name, kind: RefKind::Function(function, _) } => {
                Some(Transform::Def(FnDef::Function(scope.first_declaration(name, function))))
            }
            Value::Reference { name, kind: RefKind::Global } => {
                es_global_function_param(name).map(Transform::Lib)
            }
            // `toNum` of `import {toNum}`, or `ns.toNum` of `import * as ns`
            Value::Reference { name, kind: RefKind::Import { local, namespace, .. } } => {
                match (local, namespace) {
                    (Some(local), None) => scope.import(local).and_then(|import| {
                        Some(Transform::Import(import.module, import.imported?.to_string()))
                    }),
                    (_, Some(namespace)) => scope
                        .import(namespace)
                        .map(|import| Transform::Import(import.module, name.clone())),
                    _ => None,
                }
            }
            _ => None,
        };
        match transforms.iter_mut().find(|(n, _)| *n == name) {
            Some(entry) => entry.1 = transform,
            None => transforms.push((name, transform)),
        }
    };
    if let Some((Some(config), _)) = super::angular_decorator_config(class, consts)
        && let Some(inputs) = super::decorator::config_property(config, "inputs")
        && let Value::Array(items) = evaluator.evaluate(inputs)
    {
        for item in &items {
            if let (Some(Value::String(name)), Some(transform)) =
                (item.prop("name").map(|p| &p.value), item.prop("transform"))
            {
                record(name.clone(), &transform.value);
            }
        }
    }
    for element in &class.body.body {
        let (key, decorators) = match element {
            ClassElement::PropertyDefinition(p) => (&p.key, &p.decorators),
            ClassElement::AccessorProperty(p) => (&p.key, &p.decorators),
            ClassElement::MethodDefinition(m) => (&m.key, &m.decorators),
            _ => continue,
        };
        // Named like the input, whose lone surrogates (`'\uD800'`) are stored
        // as [`crate::util::lone_surrogate`] describes.
        let Some(name) = key.static_name() else { continue };
        if let Some(options) =
            super::property_decorators::input_decorator_options(decorators, consts)
            && let Some(transform) = evaluator.evaluate(options).prop("transform")
        {
            record(js_str_to_str(name.as_js_str()).into_owned(), &transform.value);
        }
    }

    let lexed = std::rc::Rc::new(super::dts_type::Lexed::from_comments(comments));
    transforms
        .into_iter()
        .filter_map(|(name, transform)| {
            let ty = match transform? {
                Transform::Def(def) => transform_param_type(
                    def,
                    scope,
                    source,
                    &lexed,
                    core_namespace,
                    false,
                    &mut |module, export| Some(type_ref(module?, export)),
                )?,
                Transform::Lib(ty) => ty.to_string(),
                Transform::Import(module, export) => transform_param(module, &export, type_ref)?,
            };
            Some((name, ty))
        })
        .collect()
}

/// [`input_transform_types`] for the top-level function `name` of another
/// file, `program`, whose own types `other_type` names too, without a
/// specifier.
#[cfg(feature = "cross_file_elision")]
pub fn imported_transform_type<'a>(
    consts: &super::StringConsts<'a>,
    program: &'a Program<'a>,
    name: &str,
    core_namespace: &str,
    other_type: &mut dyn FnMut(Option<&str>, &str) -> Option<String>,
) -> Option<String> {
    let scope = consts.scope();
    // Its first declaration, as in the file itself
    let def = FnDef::Function(scope.first_functions.get(name).copied()?);
    // An error in ngtsc
    if def.is_generic() {
        return None;
    }
    let lexed = std::rc::Rc::new(super::dts_type::Lexed::from_comments(&program.comments));
    let source = program.source_text;
    transform_param_type(def, scope, source, &lexed, core_namespace, true, other_type)
}

/// The type of the first parameter of `def`, as ngtsc writes it into the
/// `.d.ts`: see [`super::dts_type::TypePrinter`].
fn transform_param_type<'a>(
    def: FnDef<'a>,
    scope: &FileScope<'a>,
    source: &'a str,
    lexed: &std::rc::Rc<super::dts_type::Lexed>,
    core_ns: &str,
    foreign: bool,
    other_type: &mut dyn FnMut(Option<&str>, &str) -> Option<String>,
) -> Option<String> {
    let Some(ty) = def.first_param_type().ok()? else { return Some("unknown".to_string()) };
    let mut printer = super::dts_type::TypePrinter {
        scope,
        source,
        core_ns,
        other_type,
        foreign,
        other_module: false,
        container_pos: u32::MAX,
        container_end: u32::MAX,
        indent: 1,
        lexed: lexed.clone(),
    };
    let ty = printer.print(ty);
    (!printer.other_module).then_some(ty)
}

#[cfg(test)]
mod tests {
    use oxc_allocator::Allocator;
    use oxc_ast::ast::Statement;
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    use super::{Evaluator, Value};
    use crate::directive::collect_string_consts;

    /// The value of the last statement of `source`, a variable, read with `fuel`.
    fn value_of(source: &str, fuel: u32) -> (String, u32) {
        let allocator = Allocator::default();
        let program = Parser::new(&allocator, source, SourceType::ts()).parse().program;
        let consts = collect_string_consts(&allocator, &program);
        let evaluator = Evaluator::new(&consts);
        evaluator.fuel.set(fuel);
        let Some(Statement::VariableDeclaration(last)) = program.body.last() else {
            panic!("{source}")
        };
        let value = evaluator.evaluate(last.declarations[0].init.as_ref().unwrap());
        let text = if value.is_dynamic() { "dynamic".to_string() } else { value.describe() };
        (text, evaluator.fuel.get())
    }

    /// A copy of a value takes as much of the fuel as the value is large: one that doubles with
    /// each step doesn't take all memory. What it would be isn't known then.
    #[test]
    fn values_that_double_come_to_an_end() {
        let strings: String =
            (1..60).map(|i| format!("const v{i} = v{0} + v{0};", i - 1)).collect();
        for source in [
            "function f(a) { return f([a, a]); } const v = f(1);",
            "function f(a) { return f({ a, b: a }); } const v = f(1);",
            "function f(a) { return f(a + a); } const v = f('x');",
            &format!("const v0 = 'x';{strings} const v = v59;"),
        ] {
            let unknown = Value::beyond_limits().describe();
            assert_eq!(value_of(source, 1 << 12), (unknown, 0), "{source}");
        }
        let (text, left) =
            value_of("function f(a) { return [a, a]; } const v = f(['x']);", 1 << 12);
        assert_eq!(text, "[Array, Array]");
        assert!(left > 4000, "{left}");
    }
}
