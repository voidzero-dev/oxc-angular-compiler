//! What `emitDecoratorMetadata` adds to the decorators of a class lowered for
//! JIT: `__metadata("design:type", T)`, `"design:paramtypes"` and
//! `"design:returntype"`, which `Reflect.getMetadata` reads.
//!
//! See `ts.ts` (`getTypeMetadata`) and `typeSerializer.ts` in TypeScript's
//! `compiler/transformers`. TypeScript asks its checker what a name is, and
//! writes `Number` or `String` for an enum and what a type alias stands for.
//! Here that is known for those of this file, and the `const enum`s of others:
//! another enum of another file is the enum itself, and a type alias is
//! `Object`. A name that can't be resolved is written as the oxc transformer
//! writes it in other classes: `typeof X === "undefined" ? Object : X`.

use std::path::Path;

use oxc_ast::ast::{
    Class, ClassElement, Expression, FormalParameters, ImportDeclarationSpecifier,
    MethodDefinition, MethodDefinitionKind, Statement, TSEnumDeclaration, TSLiteral, TSType,
    TSTypeAliasDeclaration, TSTypeAnnotation, TSTypeName, TSTypeOperatorOperator,
};
use oxc_ast_visit::Visit;
use oxc_semantic::{ScopeId, Scoping, SymbolId};
use oxc_span::Span;
use oxc_syntax::constant_value::ConstantValue;

use super::ambient_enum_reads::{EnumMembers, enum_members};
use super::cross_file_elision::{CrossFileAnalyzer, PathEnd};
use super::lib_type_names::is_unshadowed_lib_type;
use super::transform::{MetadataCall, TypeMetadata};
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
            _ => OBJECT,
        }
        .into()
    }

    /// `serializeUnionOrIntersectionConstituents`: what all `types` have in
    /// common, or `Object`.
    fn of_types<'t, 'b: 't>(
        &self,
        types: impl Iterator<Item = &'t TSType<'b>>,
        is_intersection: bool,
        at: Place,
    ) -> String {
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
        if path.len() == 1
            && let Some(ty) = self.of_declaration(symbol, at)
        {
            return ty;
        }
        let flags = self.scoping.symbol_flags(symbol);
        if at.aliases > 0 || self.runs_later(symbol, root.span, at) {
            OBJECT.into()
        } else if let Some(imported) = self.imported(symbol, &path) {
            imported
        } else if flags.is_class() && path.len() == 1 {
            path[0].into()
        } else if flags.can_be_referenced_by_value() {
            guarded(&path)
        } else {
            OBJECT.into()
        }
    }

    /// The type the enum or type alias `symbol` of this file stands for.
    fn of_declaration(&self, symbol: SymbolId, at: Place) -> Option<String> {
        let flags = self.scoping.symbol_flags(symbol);
        if !flags.is_enum() && !flags.is_type_alias() || at.aliases == ALIAS_LIMIT {
            return None;
        }
        let mut declaration = Declaration { types: self, symbol, at, found: None };
        declaration.visit_program(self.consts.program()?);
        declaration.found
    }

    /// Whether the class or namespace `symbol`, named by the type `reference`,
    /// is declared after the decorated class and runs with it. TypeScript
    /// writes its name, which throws "Cannot access 'X' before initialization"
    /// when the file is loaded, also for a parameter with `forwardRef(() =>
    /// X)`: `ctorParameters` is a function to allow that.
    fn runs_later(&self, symbol: SymbolId, reference: Span, at: Place) -> bool {
        if self.scoping.symbol_span(symbol).start < reference.start {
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

    /// The type `path` names, if its first name is the import `symbol`.
    fn imported(&self, symbol: SymbolId, path: &[&str]) -> Option<String> {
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
            return Some(OBJECT.into());
        }
        if let Some(members) = self.analyzer.const_enum_members(module, &exported, self.file, false)
        {
            return Some(of_enum(&members, members.len()).into());
        }
        let (end, exported_as_type) = self.analyzer.export_end(module, &exported, self.file);
        Some(match (end, type_only || exported_as_type) {
            // The class is there, but not its value.
            (PathEnd::Value, true) => "Function".into(),
            (PathEnd::Value, false) => path.join("."),
            (PathEnd::NoValue, _) | (_, true) => OBJECT.into(),
            (_, false) => guarded(path),
        })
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

impl<'a> Visit<'a> for Declaration<'_, '_, 'a> {
    fn visit_ts_type_alias_declaration(&mut self, alias: &TSTypeAliasDeclaration<'a>) {
        if alias.id.symbol_id.get() == Some(self.symbol) {
            self.found = Some(self.types.of_type(&alias.type_annotation, self.at.in_alias()));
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
