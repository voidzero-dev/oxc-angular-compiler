//! What `emitDecoratorMetadata` adds to the decorators of a class lowered for
//! JIT: `__metadata("design:type", T)`, `"design:paramtypes"` and
//! `"design:returntype"`, which `Reflect.getMetadata` reads.
//!
//! See `ts.ts` (`getTypeMetadata`) and `typeSerializer.ts` in TypeScript's
//! `compiler/transformers`. TypeScript asks its checker what a name is
//! (`getTypeReferenceSerializationKind`), and writes `Number` or `String` for
//! an enum and what a type alias stands for. Here the declaration says it, in
//! this file or another one. What only a checker knows (`keyof X`, `typeof x`)
//! is `Object`, and a name that can't be resolved is written as the oxc
//! transformer writes it in other classes: `typeof X === "undefined" ? Object :
//! X`.

use std::path::Path;

use oxc_ast::ast::{
    Class, ClassElement, Expression, FormalParameters, ImportDeclarationSpecifier,
    MethodDefinition, MethodDefinitionKind, Statement, TSEnumDeclaration, TSInterfaceDeclaration,
    TSLiteral, TSNamespaceDeclaration, TSType, TSTypeAliasDeclaration, TSTypeAnnotation,
    TSTypeName, TSTypeOperatorOperator, TSTypeQueryExprName, VariableDeclarator,
};
use oxc_ast_visit::Visit;
use oxc_ast_visit::walk::{walk_ts_namespace_declaration, walk_variable_declarator};
use oxc_semantic::{ScopeId, Scoping, SymbolId};
use oxc_span::Span;
use oxc_str::Ident;
use oxc_syntax::constant_value::ConstantValue;

use super::ambient_enum_reads::{EnumMembers, enum_members};
use super::cross_file_elision::{CrossFileAnalyzer, ExportedType, PathEnd, can_be_called};
use super::lib_type_names::is_unshadowed_lib_type;
use super::transform::{MetadataCall, TypeMetadata};
use super::value_types::{may_be_class, type_of_keys, type_of_values};
use crate::directive::{StringConsts, is_es_global};
use crate::util::{ctor_params, find_constructor};

const OBJECT: &str = "Object";
const UNDEFINED: &str = "void 0";

/// How many type aliases are followed: they can name each other in a circle.
const ALIAS_LIMIT: u8 = 8;

/// Where a type is written.
#[derive(Clone, Copy)]
struct Place {
    /// The scope of the decorated class.
    class: Option<ScopeId>,
    /// How many type aliases stand for it. TypeScript then has a type, not the
    /// name of a class.
    aliases: u8,
}

impl Place {
    fn of(class: &Class<'_>) -> Self {
        Self { class: class.scope_id.get(), aliases: 0 }
    }

    fn in_alias(self) -> Self {
        Self { aliases: self.aliases + 1, ..self }
    }
}

/// Describes the types of a file as TypeScript does for
/// `emitDecoratorMetadata`.
pub(super) struct DecoratorMetadata<'s, 'a> {
    scoping: &'s Scoping,
    consts: &'s StringConsts<'a>,
    analyzer: &'s CrossFileAnalyzer,
    file: &'s Path,
    strict_null_checks: bool,
}

impl<'s, 'a> DecoratorMetadata<'s, 'a> {
    /// `None` when the project doesn't set `emitDecoratorMetadata`.
    pub(super) fn new(
        scoping: &'s Scoping,
        consts: &'s StringConsts<'a>,
        analyzer: Option<&'s CrossFileAnalyzer>,
        file: &'s str,
        strict_by_default: bool,
    ) -> Option<Self> {
        let analyzer = analyzer?;
        let strict_null_checks = analyzer.emits_decorator_metadata(strict_by_default)?;
        Some(Self { scoping, consts, analyzer, file: Path::new(file), strict_null_checks })
    }

    fn params(&self, params: &FormalParameters<'_>, at: Place) -> String {
        let types: std::vec::Vec<String> = ctor_params(params)
            .map(|param| {
                let ty = param.type_annotation.map(|annotation| &annotation.type_annotation);
                // A rest parameter has the type of its elements.
                let ty = match ty {
                    Some(TSType::TSArrayType(array)) if param.is_rest => Some(&array.element_type),
                    Some(TSType::TSTypeReference(reference)) if param.is_rest => {
                        match reference
                            .type_arguments
                            .as_ref()
                            .map(|arguments| arguments.params.as_slice())
                        {
                            Some([element]) => Some(element),
                            _ => None,
                        }
                    }
                    ty => ty.filter(|_| !param.is_rest),
                };
                ty.map_or_else(|| OBJECT.into(), |ty| self.of_type(ty, at))
            })
            .collect();
        format!("[{}]", types.join(", "))
    }

    fn annotation(&self, annotation: Option<&TSTypeAnnotation<'_>>, at: Place) -> String {
        annotation.map_or_else(
            || OBJECT.into(),
            |annotation| self.of_type(&annotation.type_annotation, at),
        )
    }

    /// `serializeTypeNode`.
    fn of_type(&self, ty: &TSType<'_>, at: Place) -> String {
        match ty.without_parenthesized() {
            TSType::TSVoidKeyword(_)
            | TSType::TSUndefinedKeyword(_)
            | TSType::TSNullKeyword(_)
            | TSType::TSNeverKeyword(_) => UNDEFINED,
            TSType::TSFunctionType(_) => "Function",
            TSType::TSConstructorType(_) if at.aliases == 0 => "Function",
            TSType::TSArrayType(_) | TSType::TSTupleType(_) => "Array",
            TSType::TSTypePredicate(predicate) if predicate.asserts => UNDEFINED,
            TSType::TSTypePredicate(_) | TSType::TSBooleanKeyword(_) => "Boolean",
            TSType::TSTemplateLiteralType(_) | TSType::TSStringKeyword(_) => "String",
            TSType::TSNumberKeyword(_) => "Number",
            TSType::TSBigIntKeyword(_) => "BigInt",
            TSType::TSSymbolKeyword(_) => "Symbol",
            TSType::TSLiteralType(literal) => match &literal.literal {
                TSLiteral::BooleanLiteral(_) => "Boolean",
                TSLiteral::BigIntLiteral(_) => "BigInt",
                TSLiteral::StringLiteral(_) | TSLiteral::TemplateLiteral(_) => "String",
                TSLiteral::UnaryExpression(unary)
                    if matches!(unary.argument, Expression::BigIntLiteral(_)) =>
                {
                    "BigInt"
                }
                TSLiteral::NumericLiteral(_) | TSLiteral::UnaryExpression(_) => "Number",
            },
            TSType::TSTypeReference(reference) => {
                return self.of_name(&reference.type_name, at);
            }
            TSType::TSTypeLiteral(literal) if at.aliases > 0 && can_be_called(&literal.members) => {
                "Function"
            }
            TSType::TSUnionType(union) => {
                return self.of_types(union.types.iter(), false, at);
            }
            TSType::TSIntersectionType(intersection) => {
                return self.of_types(intersection.types.iter(), true, at);
            }
            TSType::TSConditionalType(conditional) if at.aliases == 0 => {
                let types = [&conditional.true_type, &conditional.false_type];
                return self.of_types(types.into_iter(), false, at);
            }
            TSType::TSTypeOperatorType(operator)
                if operator.operator == TSTypeOperatorOperator::Readonly =>
            {
                return self.of_type(&operator.type_annotation, at);
            }
            TSType::TSTypeOperatorType(_) | TSType::TSIndexedAccessType(_) if at.aliases > 0 => {
                self.of_constant(ty).unwrap_or(OBJECT)
            }
            _ => OBJECT,
        }
        .into()
    }

    /// `serializeUnionOrIntersectionConstituents`: what all `types` have in
    /// common, or `Object`. For those of a type alias, see
    /// [`Self::of_checked_types`].
    fn of_types<'t, 'b: 't>(
        &self,
        types: impl Iterator<Item = &'t TSType<'b>>,
        is_intersection: bool,
        at: Place,
    ) -> String {
        if at.aliases > 0 {
            return self.of_checked_types(types, is_intersection, at);
        }
        let mut common: Option<String> = None;
        for ty in types {
            match ty.without_parenthesized() {
                TSType::TSNeverKeyword(_) if is_intersection => return UNDEFINED.into(),
                TSType::TSUnknownKeyword(_) if !is_intersection => return OBJECT.into(),
                TSType::TSNeverKeyword(_) | TSType::TSUnknownKeyword(_) => continue,
                TSType::TSNullKeyword(_) | TSType::TSUndefinedKeyword(_)
                    if !self.strict_null_checks =>
                {
                    continue;
                }
                _ => {}
            }
            let ty = self.of_type(ty, at);
            if ty == OBJECT || common.as_ref().is_some_and(|common| *common != ty) {
                return OBJECT.into();
            }
            common = Some(ty);
        }
        common.unwrap_or_else(|| UNDEFINED.into())
    }

    /// What `getTypeReferenceSerializationKind` says of the union or
    /// intersection of `types`: only a primitive type is found in one.
    fn of_checked_types<'t, 'b: 't>(
        &self,
        types: impl Iterator<Item = &'t TSType<'b>>,
        is_intersection: bool,
        at: Place,
    ) -> String {
        const PRIMITIVES: [&str; 6] =
            [UNDEFINED, "Boolean", "Number", "BigInt", "String", "Symbol"];
        let mut found: std::vec::Vec<String> = std::vec::Vec::new();
        let mut has_null = false;
        for ty in types {
            match ty.without_parenthesized() {
                TSType::TSNeverKeyword(_) if is_intersection => return UNDEFINED.into(),
                TSType::TSAnyKeyword(_) => return OBJECT.into(),
                TSType::TSUnknownKeyword(_) if is_intersection => {}
                TSType::TSNeverKeyword(_) => {}
                // The checker drops them from a union.
                TSType::TSNullKeyword(_) | TSType::TSUndefinedKeyword(_)
                    if !self.strict_null_checks && !is_intersection => {}
                ty => {
                    has_null |= matches!(ty, TSType::TSNullKeyword(_));
                    let ty = self.of_type(ty, at);
                    if ty == OBJECT && !is_intersection {
                        return ty;
                    }
                    found.push(ty);
                }
            }
        }
        if let [ty] = found.as_slice() {
            return ty.clone();
        }
        // `string & { brand: 'Id' }` is a string.
        if is_intersection {
            found.retain(|ty| PRIMITIVES.contains(&ty.as_str()));
        }
        found.dedup();
        match found.as_slice() {
            [] if is_intersection => OBJECT.into(),
            [] => UNDEFINED.into(),
            // `null` is not `undefined`, nor the other way around.
            [ty] if ty == UNDEFINED && has_null && !is_intersection => OBJECT.into(),
            [ty] if PRIMITIVES.contains(&ty.as_str()) => ty.clone(),
            // `string & number` is `never`.
            [_, _, ..] if is_intersection => UNDEFINED.into(),
            _ => OBJECT.into(),
        }
    }

    /// `serializeTypeReferenceNode`.
    fn of_name(&self, name: &TSTypeName<'_>, at: Place) -> String {
        let mut path = std::vec::Vec::new();
        let mut leftmost = name;
        let root = loop {
            match leftmost {
                TSTypeName::IdentifierReference(root) => break root,
                TSTypeName::QualifiedName(qualified) => {
                    path.push(qualified.right.name.as_str());
                    leftmost = &qualified.left;
                }
                TSTypeName::ThisExpression(_) => return OBJECT.into(),
            }
        };
        path.push(root.name.as_str());
        path.reverse();

        let symbol =
            root.reference_id.get().and_then(|id| self.scoping.get_reference(id).symbol_id());
        let Some(symbol) = symbol else {
            return match path.as_slice() {
                ["Array" | "ReadonlyArray"] => "Array".into(),
                // These have a value that is no class.
                ["Atomics" | "BigInt" | "JSON" | "Math" | "Symbol"] => OBJECT.into(),
                _ if at.aliases > 0 || self.is_global_type(&path) => OBJECT.into(),
                [name] if is_es_global(name) => (*name).into(),
                _ => guarded(&path),
            };
        };
        if let Some(ty) = self.of_declaration(symbol, &path[1..], at) {
            return ty;
        }
        let imported = self.imported(symbol, &path);
        if let Some(ty) = imported.as_ref().and_then(|imported| self.of_exported(imported, at)) {
            return ty;
        }
        // `E.A`, a member of an enum: what the enum is.
        if let [of_enum @ .., _] = path.as_slice()
            && !of_enum.is_empty()
            && imported.as_ref().is_none_or(|imported| imported.end == PathEnd::Unknown)
        {
            let imported = || self.of_exported(&self.imported(symbol, of_enum)?, at);
            if let Some(ty) = self.of_declaration(symbol, &of_enum[1..], at).or_else(imported) {
                return ty;
            }
        }
        let flags = self.scoping.symbol_flags(symbol);
        if at.aliases > 0 || self.runs_later(symbol, root.span, at) {
            OBJECT.into()
        } else if let Some(imported) = imported {
            match (imported.end, imported.type_only) {
                (PathEnd::Value, _) if imported.is_type_first => OBJECT.into(),
                // The class is there, but not its value.
                (PathEnd::Value, true) => "Function".into(),
                (PathEnd::Value, false) => path.join("."),
                (PathEnd::NoValue, _) | (_, true) => OBJECT.into(),
                (_, false) => guarded(&path),
            }
        } else if self
            .member(symbol, &path[1..])
            .is_some_and(|member| self.scoping.symbol_flags(member).is_class())
        {
            path.join(".")
        } else if flags.can_be_referenced_by_value() && !self.is_type_first(symbol, &path[1..]) {
            guarded(&path)
        } else {
            OBJECT.into()
        }
    }

    /// What the enum, type alias or interface that `path`, read off the
    /// `symbol` of this file, names is at runtime. `None` for anything else, and
    /// when a value of that name says more.
    fn of_declaration<S: AsRef<str>>(
        &self,
        symbol: SymbolId,
        path: &[S],
        at: Place,
    ) -> Option<String> {
        if at.aliases == ALIAS_LIMIT {
            return None;
        }
        let symbol = self.member(symbol, path)?;
        let flags = self.scoping.symbol_flags(symbol);
        if flags.is_class() || !(flags.is_enum() || flags.is_type_alias() || flags.is_interface()) {
            return None;
        }
        let program = self.consts.program()?;
        let mut declaration = Declaration { types: self, symbol, at, found: None };
        if self.scoping.symbol_scope_id(symbol) == self.scoping.root_scope_id() {
            for statement in &program.body {
                declaration.look_at(statement);
            }
        } else {
            declaration.visit_program(program);
        }
        // Of `type X = InstanceType<typeof X>` and `const X = mixin()` only the
        // value is known.
        let is_known = |ty: &String| {
            ty != OBJECT || !flags.is_type_alias() || !flags.can_be_referenced_by_value()
        };
        declaration.found.filter(is_known)
    }

    /// See [`ExportedType::is_type_first`].
    fn is_type_first(&self, symbol: SymbolId, path: &[&str]) -> bool {
        let Some(symbol) = self.member(symbol, path) else { return false };
        let flags = self.scoping.symbol_flags(symbol);
        (flags.is_interface() || flags.is_type_alias())
            && !flags.is_class()
            && !self.variable(symbol, |variable| may_be_class(variable)).unwrap_or(false)
    }

    /// What `read` says of the variable `symbol` of this file.
    fn variable<T>(
        &self,
        symbol: SymbolId,
        read: impl FnMut(&VariableDeclarator<'a>) -> T,
    ) -> Option<T> {
        let mut variable = Variable { symbol, read, found: None };
        variable.visit_program(self.consts.program()?);
        variable.found
    }

    /// The type of the values or the keys of a constant of this file (`keyof typeof X`, see
    /// [`type_of_values`]), which only an alias of it shows to the checker.
    fn of_constant(&self, ty: &TSType<'_>) -> Option<&'static str> {
        let constant = |ty: &TSType<'_>| match ty.without_parenthesized() {
            TSType::TSTypeQuery(query) => match &query.expr_name {
                TSTypeQueryExprName::IdentifierReference(name) => {
                    self.scoping.get_reference(name.reference_id.get()?).symbol_id()
                }
                _ => None,
            },
            _ => None,
        };
        let keys_of = |ty: &TSType<'_>| match ty.without_parenthesized() {
            TSType::TSTypeOperatorType(operator)
                if operator.operator == TSTypeOperatorOperator::Keyof =>
            {
                constant(&operator.type_annotation)
            }
            _ => None,
        };
        if let Some(symbol) = keys_of(ty) {
            return self.variable(symbol, |variable| type_of_keys(variable))?;
        }
        let TSType::TSIndexedAccessType(access) = ty.without_parenthesized() else { return None };
        let symbol = constant(&access.object_type)?;
        let of_array = matches!(access.index_type, TSType::TSNumberKeyword(_));
        if !of_array && keys_of(&access.index_type) != Some(symbol) {
            return None;
        }
        self.variable(symbol, |variable| type_of_values(variable, of_array))?
    }

    /// The symbol `path`, read off the namespace `symbol` of this file, names.
    fn member<S: AsRef<str>>(&self, symbol: SymbolId, path: &[S]) -> Option<SymbolId> {
        let Some((name, rest)) = path.split_first() else { return Some(symbol) };
        let flags = self.scoping.symbol_flags(symbol);
        if !flags.is_value_module() && !flags.is_namespace_module() {
            return None;
        }
        let mut bodies = Bodies { symbol, scopes: std::vec::Vec::new() };
        bodies.visit_program(self.consts.program()?);
        let name = Ident::from(name.as_ref());
        bodies
            .scopes
            .into_iter()
            .filter_map(|scope| self.scoping.get_binding(scope, name))
            .find_map(|member| self.member(member, rest))
    }

    /// What an enum, type alias or interface of another file is at runtime.
    /// `None` for anything else.
    fn of_exported(&self, exported: &ExportedType, at: Place) -> Option<String> {
        if let Some(members) = &exported.const_enum {
            return Some(of_enum(members, members.len()).into());
        }
        let declared = exported.declared.as_ref()?;
        if at.aliases == ALIAS_LIMIT {
            return None;
        }
        self.analyzer.described_type(declared, |scoping, consts, file| {
            let (analyzer, strict_null_checks) = (self.analyzer, self.strict_null_checks);
            let types = DecoratorMetadata { scoping, consts, analyzer, file, strict_null_checks };
            let (name, path) = declared.path().split_first()?;
            let symbol = scoping.get_root_binding(Ident::from(name.as_str()))?;
            types.of_declaration(symbol, path, Place { class: None, ..at })
        })
    }

    /// Whether the class or namespace `symbol`, named by the type `reference`,
    /// is declared after the decorated class and runs with it. TypeScript
    /// writes its name, which throws "Cannot access 'X' before initialization"
    /// when the file is loaded, also for a parameter with `forwardRef(() =>
    /// X)`: `ctorParameters` is a function to allow that. An import runs before
    /// everything else, wherever it stands.
    fn runs_later(&self, symbol: SymbolId, reference: Span, at: Place) -> bool {
        if self.scoping.symbol_span(symbol).start < reference.start
            || self.scoping.symbol_flags(symbol).is_import()
        {
            return false;
        }
        let declared_in = self.scoping.symbol_scope_id(symbol);
        let Some(class) = at.class else { return false };
        self.scoping
            .scope_ancestors(class)
            .take_while(|&scope| scope != declared_in)
            .all(|scope| !self.scoping.scope_flags(scope).is_function())
    }

    /// Whether the global `path` names is only a type (`Partial`).
    fn is_global_type(&self, path: &[&str]) -> bool {
        self.consts.local_decls().is_some_and(|decls| {
            is_unshadowed_lib_type(decls, path, self.consts.iterator_has_value())
        })
    }

    /// What `path` names, if its first name is the import `symbol`.
    fn imported(&self, symbol: SymbolId, path: &[&str]) -> Option<ExportedType> {
        let mut imports = self.consts.program()?.body.iter().filter_map(|stmt| match stmt {
            Statement::ImportDeclaration(import) => Some(import),
            _ => None,
        });
        let (import, specifier) = imports.find_map(|import| {
            let mut specifiers = import.specifiers.iter().flatten();
            let specifier = specifiers.find(|it| it.local().symbol_id.get() == Some(symbol))?;
            Some((import, specifier))
        })?;
        let (name, is_type) = match specifier {
            ImportDeclarationSpecifier::ImportSpecifier(specifier) => {
                (Some(specifier.imported.name()), specifier.import_kind.is_type())
            }
            ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => {
                (Some("default".into()), false)
            }
            ImportDeclarationSpecifier::ImportNamespaceSpecifier(_) => (None, false),
        };
        let type_only = is_type || import.import_kind.is_type();
        let exported: std::vec::Vec<&str> =
            name.as_deref().into_iter().chain(path[1..].iter().copied()).collect();
        let module = import.source.value.as_str()?;
        if exported.is_empty() {
            return Some(ExportedType { end: PathEnd::NoValue, ..ExportedType::default() });
        }
        let mut found = self.analyzer.exported_type(module, &exported, self.file);
        found.type_only |= type_only;
        Some(found)
    }
}

impl TypeMetadata for DecoratorMetadata<'_, '_> {
    fn of_class(&self, class: &Class<'_>) -> std::vec::Vec<MetadataCall> {
        find_constructor(class)
            .map(|constructor| {
                ("design:paramtypes", self.params(&constructor.value.params, Place::of(class)))
            })
            .into_iter()
            .collect()
    }

    fn of_member(
        &self,
        class: &Class<'_>,
        element: &ClassElement<'_>,
    ) -> std::vec::Vec<MetadataCall> {
        let at = Place::of(class);
        match element {
            ClassElement::PropertyDefinition(property) => {
                vec![("design:type", self.annotation(property.type_annotation.as_deref(), at))]
            }
            ClassElement::AccessorProperty(property) => {
                vec![("design:type", self.annotation(property.type_annotation.as_deref(), at))]
            }
            ClassElement::MethodDefinition(method)
                if method.kind == MethodDefinitionKind::Method =>
            {
                let returned = match method.value.return_type.as_deref() {
                    Some(returned) => self.annotation(Some(returned), at),
                    None if method.value.r#async && !method.value.generator => "Promise".into(),
                    None => UNDEFINED.into(),
                };
                vec![
                    ("design:type", "Function".into()),
                    ("design:paramtypes", self.params(&method.value.params, at)),
                    ("design:returntype", returned),
                ]
            }
            ClassElement::MethodDefinition(method) => {
                let half = |is_wanted: fn(&MethodDefinitionKind) -> bool| {
                    if is_wanted(&method.kind) {
                        return Some(&**method);
                    }
                    other_accessor(class, method)
                };
                let setter = half(|kind| kind.is_set());
                let getter = half(|kind| kind.is_get());
                let written = setter
                    .and_then(|setter| setter.value.params.items.first())
                    .and_then(|param| param.type_annotation.as_deref())
                    .or_else(|| getter?.value.return_type.as_deref());
                vec![
                    ("design:type", self.annotation(written, at)),
                    ("design:paramtypes", self.params(&setter.unwrap_or(method).value.params, at)),
                ]
            }
            _ => std::vec::Vec::new(),
        }
    }
}

/// Finds what [`DecoratorMetadata::of_declaration`] looks for.
struct Declaration<'t, 's, 'a> {
    types: &'t DecoratorMetadata<'s, 'a>,
    symbol: SymbolId,
    at: Place,
    found: Option<String>,
}

impl<'a> Declaration<'_, '_, 'a> {
    /// Look at the declaration `statement` is, if it is of a type.
    fn look_at(&mut self, statement: &Statement<'a>) {
        use oxc_ast::ast::{Declaration, ExportDefaultDeclarationKind};
        let declaration = match statement {
            Statement::ExportDeclaration(export) => Some(&export.declaration),
            Statement::ExportDefaultDeclaration(export) => {
                if let ExportDefaultDeclarationKind::TSInterfaceDeclaration(interface) =
                    &export.declaration
                {
                    self.visit_ts_interface_declaration(interface);
                }
                None
            }
            _ => statement.as_declaration(),
        };
        match declaration {
            Some(Declaration::TSTypeAliasDeclaration(alias)) => {
                self.visit_ts_type_alias_declaration(alias);
            }
            Some(Declaration::TSEnumDeclaration(declaration)) => {
                self.visit_ts_enum_declaration(declaration);
            }
            Some(Declaration::TSInterfaceDeclaration(interface)) => {
                self.visit_ts_interface_declaration(interface);
            }
            _ => {}
        }
    }
}

impl<'a> Visit<'a> for Declaration<'_, '_, 'a> {
    fn visit_ts_type_alias_declaration(&mut self, alias: &TSTypeAliasDeclaration<'a>) {
        if alias.id.symbol_id.get() == Some(self.symbol) {
            self.found = Some(self.types.of_type(&alias.type_annotation, self.at.in_alias()));
        }
    }

    fn visit_ts_interface_declaration(&mut self, interface: &TSInterfaceDeclaration<'a>) {
        if interface.id.symbol_id.get() == Some(self.symbol) && can_be_called(&interface.body.body)
        {
            self.found = Some("Function".into());
        }
    }

    /// Each declaration of a merged enum adds its members.
    fn visit_ts_enum_declaration(&mut self, declaration: &TSEnumDeclaration<'a>) {
        if declaration.id.symbol_id.get() != Some(self.symbol) {
            return;
        }
        let members = enum_members(declaration, self.types.scoping);
        let ty = of_enum(&members, declaration.body.members.len());
        let is_mixed = self.found.as_ref().is_some_and(|found| found != ty);
        self.found = Some(if is_mixed { OBJECT } else { ty }.into());
    }
}

/// Reads the variable `symbol`.
struct Variable<F, T> {
    symbol: SymbolId,
    read: F,
    found: Option<T>,
}

impl<'a, T, F: FnMut(&VariableDeclarator<'a>) -> T> Visit<'a> for Variable<F, T> {
    fn visit_variable_declarator(&mut self, variable: &VariableDeclarator<'a>) {
        let mut names = variable.id.get_binding_identifiers().into_iter();
        if names.any(|name| name.symbol_id.get() == Some(self.symbol)) {
            self.found = Some((self.read)(variable));
        } else if self.found.is_none() {
            walk_variable_declarator(self, variable);
        }
    }
}

/// The scopes of the namespaces that declare `symbol`.
struct Bodies {
    symbol: SymbolId,
    scopes: std::vec::Vec<ScopeId>,
}

impl<'a> Visit<'a> for Bodies {
    fn visit_ts_namespace_declaration(&mut self, namespace: &TSNamespaceDeclaration<'a>) {
        if namespace.id.symbol_id.get() == Some(self.symbol) {
            self.scopes.extend(namespace.scope_id.get());
        } else {
            walk_ts_namespace_declaration(self, namespace);
        }
    }
}

/// What an enum with `count` members has for a type. `members` are those with
/// a known value: any other is a number.
fn of_enum(members: &EnumMembers, count: usize) -> &'static str {
    match members.values().filter(|value| matches!(value, ConstantValue::String(_))).count() {
        0 => "Number",
        strings if strings == count => "String",
        _ => OBJECT,
    }
}

/// The accessor of `class` that `accessor` makes a pair with.
fn other_accessor<'p, 'a>(
    class: &'p Class<'a>,
    accessor: &MethodDefinition<'_>,
) -> Option<&'p MethodDefinition<'a>> {
    let name = accessor.key.static_name()?;
    class.body.body.iter().find_map(|element| match element {
        ClassElement::MethodDefinition(other)
            if other.kind.is_accessor()
                && other.kind != accessor.kind
                && other.r#static == accessor.r#static
                && other.key.static_name().as_ref() == Some(&name) =>
        {
            Some(&**other)
        }
        _ => None,
    })
}

/// `path` where all of it exists, `Object` elsewhere.
fn guarded(path: &[&str]) -> String {
    let tests: std::vec::Vec<String> = (1..=path.len())
        .map(|end| format!("typeof {} === \"undefined\"", path[..end].join(".")))
        .collect();
    format!("{} ? Object : {}", tests.join(" || "), path.join("."))
}
