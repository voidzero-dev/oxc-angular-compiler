//! The bindings of the functions and blocks a class is declared in.
//!
//! ngtsc resolves the names in a class's metadata with TypeScript's checker,
//! so a class nested in a function sees that function's variables, parameters
//! and types. [`EnclosingBindings`] finds them for the partial evaluator.

use std::cell::Cell;

use oxc_ast::{
    AstKind,
    ast::{
        BindingIdentifier, BindingPattern, CatchParameter, Class, FormalParameter,
        FormalParameterRest, Function, Program, TSEnumDeclaration, TSInterfaceDeclaration,
        TSTypeAliasDeclaration, TSTypeParameter, VariableDeclarator,
    },
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::Scoping;
use oxc_span::{GetSpan, Span};
use oxc_syntax::{
    scope::{ScopeFlags, ScopeId},
    symbol::SymbolId,
};
use rustc_hash::FxHashMap;

/// What declares a name in a function or block.
#[derive(Clone, Copy)]
pub(crate) enum LocalDeclaration<'a> {
    Variable(&'a VariableDeclarator<'a>),
    /// A plain parameter.
    Parameter,
    /// A plain `catch` parameter.
    Caught,
    /// A name in a destructured parameter, or anything else ngtsc doesn't
    /// evaluate.
    Unknown,
    Function(&'a Function<'a>),
    Class(&'a Class<'a>),
    Enum(&'a TSEnumDeclaration<'a>),
    /// An interface or type alias.
    Type,
    TypeParameter,
}

/// One name of a scope, and where it's declared.
pub(crate) struct LocalBinding<'a> {
    pub name: &'a str,
    pub declaration: LocalDeclaration<'a>,
    /// The declaration, or the name of a parameter.
    pub span: Span,
}

/// A function or block around a class.
pub(crate) struct LocalScope<'a> {
    pub span: Span,
    pub bindings: std::vec::Vec<LocalBinding<'a>>,
}

/// Every declaration of a file by its symbol, and where its scopes are.
#[derive(Default)]
pub(crate) struct EnclosingBindings<'a> {
    declarations: FxHashMap<SymbolId, std::vec::Vec<(LocalDeclaration<'a>, Span)>>,
    scopes: FxHashMap<ScopeId, Span>,
    /// The nodes being visited, outermost first.
    nodes: std::vec::Vec<Span>,
}

impl<'a> EnclosingBindings<'a> {
    pub(crate) fn collect(program: &'a Program<'a>) -> Self {
        let mut bindings = Self::default();
        bindings.visit_program(program);
        bindings
    }

    /// The functions and blocks around `class`, up to the namespace body or
    /// file it's in, outermost first.
    pub(crate) fn scopes_around(
        &self,
        class: &Class<'_>,
        scoping: &'a Scoping,
    ) -> std::vec::Vec<LocalScope<'a>> {
        let Some(scope) = class.scope_id.get().and_then(|id| scoping.scope_parent_id(id)) else {
            return std::vec::Vec::new();
        };
        let mut scopes: std::vec::Vec<_> = scoping
            .scope_ancestors(scope)
            .take_while(|&id| {
                id != scoping.root_scope_id() && !scoping.scope_flags(id).is_ts_module_block()
            })
            .filter_map(|id| {
                let bindings: std::vec::Vec<_> = scoping
                    .iter_bindings_in(id)
                    .flat_map(|symbol| {
                        let name = scoping.symbol_name(symbol);
                        self.declarations.get(&symbol).into_iter().flatten().map(
                            move |&(declaration, span)| LocalBinding { name, declaration, span },
                        )
                    })
                    .collect();
                (!bindings.is_empty()).then(|| LocalScope {
                    span: self.scopes.get(&id).copied().unwrap_or_default(),
                    bindings,
                })
            })
            .collect();
        scopes.reverse();
        scopes
    }

    fn declare(
        &mut self,
        id: &BindingIdentifier<'a>,
        declaration: LocalDeclaration<'a>,
        span: Span,
    ) {
        if let Some(symbol) = id.symbol_id.get() {
            self.declarations.entry(symbol).or_default().push((declaration, span));
        }
    }

    /// The names of a parameter: `plain` for one that isn't destructured.
    fn parameter(&mut self, pattern: &BindingPattern<'a>, plain: LocalDeclaration<'a>) {
        let declaration = match pattern {
            BindingPattern::BindingIdentifier(_) => plain,
            _ => LocalDeclaration::Unknown,
        };
        for id in pattern.get_binding_identifiers() {
            self.declare(id, declaration, id.span);
        }
    }
}

impl<'a> Visit<'a> for EnclosingBindings<'a> {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        self.nodes.push(kind.span());
    }

    fn leave_node(&mut self, _: AstKind<'a>) {
        self.nodes.pop();
    }

    fn enter_scope(&mut self, _: ScopeFlags, id: &Cell<Option<ScopeId>>) {
        if let (Some(id), Some(span)) = (id.get(), self.nodes.last()) {
            self.scopes.insert(id, *span);
        }
    }

    fn visit_variable_declarator(&mut self, it: &VariableDeclarator<'a>) {
        let declaration = LocalDeclaration::Variable(self.alloc(it));
        for id in it.id.get_binding_identifiers() {
            self.declare(id, declaration, it.span);
        }
        walk::walk_variable_declarator(self, it);
    }

    fn visit_formal_parameter(&mut self, it: &FormalParameter<'a>) {
        self.parameter(&it.pattern, LocalDeclaration::Parameter);
        walk::walk_formal_parameter(self, it);
    }

    fn visit_formal_parameter_rest(&mut self, it: &FormalParameterRest<'a>) {
        self.parameter(&it.rest.argument, LocalDeclaration::Parameter);
        walk::walk_formal_parameter_rest(self, it);
    }

    fn visit_catch_parameter(&mut self, it: &CatchParameter<'a>) {
        self.parameter(&it.pattern, LocalDeclaration::Caught);
        walk::walk_catch_parameter(self, it);
    }

    fn visit_function(&mut self, it: &Function<'a>, flags: ScopeFlags) {
        if let Some(id) = &it.id {
            self.declare(id, LocalDeclaration::Function(self.alloc(it)), it.span);
        }
        walk::walk_function(self, it, flags);
    }

    fn visit_class(&mut self, it: &Class<'a>) {
        if let Some(id) = &it.id {
            self.declare(id, LocalDeclaration::Class(self.alloc(it)), it.span);
        }
        walk::walk_class(self, it);
    }

    fn visit_ts_enum_declaration(&mut self, it: &TSEnumDeclaration<'a>) {
        self.declare(&it.id, LocalDeclaration::Enum(self.alloc(it)), it.span);
        walk::walk_ts_enum_declaration(self, it);
    }

    fn visit_ts_interface_declaration(&mut self, it: &TSInterfaceDeclaration<'a>) {
        self.declare(&it.id, LocalDeclaration::Type, it.span);
        walk::walk_ts_interface_declaration(self, it);
    }

    fn visit_ts_type_alias_declaration(&mut self, it: &TSTypeAliasDeclaration<'a>) {
        self.declare(&it.id, LocalDeclaration::Type, it.span);
        walk::walk_ts_type_alias_declaration(self, it);
    }

    fn visit_ts_type_parameter(&mut self, it: &TSTypeParameter<'a>) {
        self.declare(&it.name, LocalDeclaration::TypeParameter, it.span);
        walk::walk_ts_type_parameter(self, it);
    }
}
