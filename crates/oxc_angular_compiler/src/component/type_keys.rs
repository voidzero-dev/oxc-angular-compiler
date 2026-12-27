//! The imports that the computed keys of types name (`type T = { [K]: string }`).
//!
//! TypeScript checks such a key as an expression, so its import has a use as a
//! value and stays in the output, though the type goes. This holds for every
//! member of a type literal and of an interface, and for the abstract members
//! of a class, unless they are in something `declare`d.
//!
//! See: `checkComputedPropertyName` and `markIdentifierAliasReferenced` in
//! TypeScript's `compiler/checker.ts`

use oxc_ast::ast::{
    AccessorProperty, Class, Function, IdentifierReference, MethodDefinition, Program,
    PropertyDefinition, PropertyKey, TSClassImplements, TSEnumDeclaration,
    TSExternalModuleDeclaration, TSGlobalDeclaration, TSInterfaceDeclaration, TSInterfaceHeritage,
    TSMethodSignature, TSNamespaceDeclaration, TSPropertySignature, TSType, TSTypeAliasDeclaration,
    VariableDeclaration,
};
use oxc_ast_visit::{Visit, walk};
use oxc_semantic::{ReferenceId, Scoping};
use oxc_str::Ident;
use oxc_syntax::scope::ScopeFlags;
use rustc_hash::FxHashMap;

/// The computed keys of types that name an import.
#[derive(Debug, Clone, Copy)]
pub(super) struct KeyUse {
    /// The first of them.
    pub(super) reference: ReferenceId,
    /// Whether one is a use as a value: not in something `declare`d.
    pub(super) is_value: bool,
    /// Whether one is not inside a type: the key of an interface or of an
    /// abstract or `declare`d member.
    pub(super) outside_types: bool,
}

/// The imports of `program` that a computed key of a type names, by their local names. Few files
/// have such a key at all: see [`classes_and_type_keys`](crate::util::classes_and_type_keys).
pub(super) fn imports_in_type_keys<'a>(
    program: &Program<'a>,
    scoping: &Scoping,
) -> FxHashMap<Ident<'a>, KeyUse> {
    let mut keys = TypeKeys {
        scoping,
        in_key: false,
        in_type: false,
        is_declared: false,
        uses: FxHashMap::default(),
    };
    keys.visit_program(program);
    keys.uses
}

struct TypeKeys<'s, 'a> {
    scoping: &'s Scoping,
    /// In the computed key of a member that has no code.
    in_key: bool,
    in_type: bool,
    is_declared: bool,
    uses: FxHashMap<Ident<'a>, KeyUse>,
}

impl<'a> TypeKeys<'_, 'a> {
    fn key(&mut self, key: &PropertyKey<'a>) {
        if let Some(key) = key.as_expression() {
            self.in_key = true;
            self.visit_expression(key);
            self.in_key = false;
        }
    }

    fn in_type(&mut self, walk: impl FnOnce(&mut Self)) {
        let outer = (self.in_key, self.in_type);
        (self.in_key, self.in_type) = (false, true);
        walk(self);
        (self.in_key, self.in_type) = outer;
    }

    fn declared(&mut self, declare: bool, walk: impl FnOnce(&mut Self)) {
        let outer = self.is_declared;
        self.is_declared |= declare;
        walk(self);
        self.is_declared = outer;
    }
}

impl<'a> Visit<'a> for TypeKeys<'_, 'a> {
    fn visit_identifier_reference(&mut self, id: &IdentifierReference<'a>) {
        if self.in_key
            && let Some(reference) = id.reference_id.get()
            && let Some(symbol) = self.scoping.get_reference(reference).symbol_id()
            && self.scoping.symbol_flags(symbol).is_import()
        {
            let key = KeyUse { reference, is_value: false, outside_types: false };
            let key = self.uses.entry(id.name).or_insert(key);
            key.is_value |= !self.is_declared;
            key.outside_types |= !self.in_type;
        }
    }

    fn visit_ts_property_signature(&mut self, member: &TSPropertySignature<'a>) {
        self.key(&member.key);
        walk::walk_ts_property_signature(self, member);
    }

    fn visit_ts_method_signature(&mut self, member: &TSMethodSignature<'a>) {
        self.key(&member.key);
        walk::walk_ts_method_signature(self, member);
    }

    fn visit_property_definition(&mut self, member: &PropertyDefinition<'a>) {
        self.declared(member.declare, |this| {
            if member.r#type.is_abstract() || this.is_declared {
                this.key(&member.key);
            }
            walk::walk_property_definition(this, member);
        });
    }

    fn visit_accessor_property(&mut self, member: &AccessorProperty<'a>) {
        if member.r#type.is_abstract() || self.is_declared {
            self.key(&member.key);
        }
        walk::walk_accessor_property(self, member);
    }

    fn visit_method_definition(&mut self, member: &MethodDefinition<'a>) {
        if member.r#type.is_abstract() || self.is_declared {
            self.key(&member.key);
        }
        walk::walk_method_definition(self, member);
    }

    fn visit_ts_type(&mut self, ty: &TSType<'a>) {
        self.in_type(|this| walk::walk_ts_type(this, ty));
    }

    fn visit_ts_interface_heritage(&mut self, heritage: &TSInterfaceHeritage<'a>) {
        self.in_type(|this| walk::walk_ts_interface_heritage(this, heritage));
    }

    fn visit_ts_class_implements(&mut self, implements: &TSClassImplements<'a>) {
        self.in_type(|this| walk::walk_ts_class_implements(this, implements));
    }

    fn visit_class(&mut self, class: &Class<'a>) {
        self.declared(class.declare, |this| walk::walk_class(this, class));
    }

    fn visit_function(&mut self, function: &Function<'a>, flags: ScopeFlags) {
        self.declared(function.declare, |this| walk::walk_function(this, function, flags));
    }

    fn visit_variable_declaration(&mut self, declaration: &VariableDeclaration<'a>) {
        self.declared(declaration.declare, |this| {
            walk::walk_variable_declaration(this, declaration);
        });
    }

    fn visit_ts_type_alias_declaration(&mut self, declaration: &TSTypeAliasDeclaration<'a>) {
        self.declared(declaration.declare, |this| {
            walk::walk_ts_type_alias_declaration(this, declaration);
        });
    }

    fn visit_ts_interface_declaration(&mut self, declaration: &TSInterfaceDeclaration<'a>) {
        self.declared(declaration.declare, |this| {
            walk::walk_ts_interface_declaration(this, declaration);
        });
    }

    fn visit_ts_enum_declaration(&mut self, declaration: &TSEnumDeclaration<'a>) {
        self.declared(declaration.declare, |this| {
            walk::walk_ts_enum_declaration(this, declaration);
        });
    }

    fn visit_ts_namespace_declaration(&mut self, declaration: &TSNamespaceDeclaration<'a>) {
        self.declared(declaration.declare, |this| {
            walk::walk_ts_namespace_declaration(this, declaration);
        });
    }

    fn visit_ts_global_declaration(&mut self, declaration: &TSGlobalDeclaration<'a>) {
        self.declared(true, |this| walk::walk_ts_global_declaration(this, declaration));
    }

    fn visit_ts_external_module_declaration(
        &mut self,
        declaration: &TSExternalModuleDeclaration<'a>,
    ) {
        self.declared(true, |this| walk::walk_ts_external_module_declaration(this, declaration));
    }
}
