//! What the constructor of a class injects by.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`, `src/ngtsc/annotations/common/src/di.ts`
//! (`getConstructorDependencies`, `createUnsuitableInjectionTokenError`) and
//! `src/ngtsc/reflection/src/type_to_value.ts`. The compiler finds the errors that the file of the
//! class decides; what is here is for the types of other files.

use oxc_angular_compiler::component::metadata_reader::type_declaration;
use oxc_ast::ast::{
    BindingPattern, Class, ClassElement, Decorator, Function, MethodDefinitionKind, TSType,
    TSTypeAnnotation, TSTypeName,
};
use oxc_span::GetSpan;

use super::again::in_file;
use super::members::core_decorator;
use super::names::{Bound, ClassNode, Meaning, Names, ScopeId, unknown_root};
use crate::ids::{ClassId, FileId};
use crate::project::{Project, Symbol, SymbolKind};
use crate::record::{
    ClassError, DeclarationKind, InjectedType, Local, Name, Place, RelatedError, Root, SymbolRef,
};

const PARAM_MISSING_TOKEN: u32 = 2003;

/// The types of other files that a constructor injects by.
pub fn injected_types<'a>(names: &Names<'_, 'a>, node: &ClassNode<'a>) -> Box<[InjectedType]> {
    let Some(constructor) = constructor(node.class, false) else { return Box::default() };
    let parameters = &constructor.params;
    let items = parameters.items.iter().map(|parameter| {
        (&parameter.decorators, parameter.type_annotation.as_deref(), &parameter.pattern)
    });
    let rest = parameters
        .rest
        .iter()
        .map(|rest| (&rest.decorators, rest.type_annotation.as_deref(), &rest.rest.argument));
    let injected = items.chain(rest).enumerate().filter_map(|(index, parameter)| {
        let (decorators, annotation, pattern) = parameter;
        let has_token = |decorator: &Decorator<'a>| {
            let name = core_decorator(names, node.scope, &decorator.expression);
            matches!(name, Some("Inject" | "Attribute"))
        };
        if decorators.iter().any(has_token) {
            return None;
        }
        let ty = type_name(annotation?)?;
        let symbol = foreign(names, node, ty)?;
        let (name, at) = match pattern {
            BindingPattern::BindingIdentifier(id) => (Name::from(id.name.as_str()), id.span),
            pattern => (Name::from(index.to_string()), pattern.span()),
        };
        Some(InjectedType {
            symbol,
            // With the type arguments.
            place: Local(names.file.place(type_reference(annotation?)?.span())),
            parameter: Local((name, names.file.place(at))),
        })
    });
    injected.collect()
}

/// The constructor of a class. A source file can have overloads before it, without a body.
pub fn constructor<'c, 'a>(
    class: &'c Class<'a>,
    is_declaration_file: bool,
) -> Option<&'c Function<'a>> {
    class.body.body.iter().find_map(|member| match member {
        ClassElement::MethodDefinition(method)
            if method.kind == MethodDefinitionKind::Constructor
                && (is_declaration_file || method.value.body.is_some()) =>
        {
            Some(&*method.value)
        }
        _ => None,
    })
}

/// The type of a parameter, without `| null` (`getConstructorParameters`).
fn type_reference<'t, 'a>(annotation: &'t TSTypeAnnotation<'a>) -> Option<&'t TSType<'a>> {
    let TSType::TSUnionType(union) = &annotation.type_annotation else {
        return Some(&annotation.type_annotation);
    };
    let mut types = union.types.iter().filter(|ty| !matches!(ty, TSType::TSNullKeyword(_)));
    match (types.next(), types.next()) {
        (ty, None) => ty,
        _ => None,
    }
}

fn type_name<'t, 'a>(annotation: &'t TSTypeAnnotation<'a>) -> Option<&'t TSTypeName<'a>> {
    match type_reference(annotation)? {
        TSType::TSTypeReference(reference) => Some(&reference.type_name),
        _ => None,
    }
}

/// The name of a type, if another file decides its first part.
fn foreign(
    names: &Names<'_, '_>,
    node: &ClassNode<'_>,
    name: &TSTypeName<'_>,
) -> Option<SymbolRef> {
    let mut path = Vec::new();
    let mut first = name;
    while let TSTypeName::QualifiedName(name) = first {
        path.push(Name::from(name.right.name.as_str()));
        first = &name.left;
    }
    path.reverse();
    let TSTypeName::IdentifierReference(id) = first else { return None };
    let root = match names.type_root(node.scope, &id.name) {
        Root::Global(name) if !names.has(node.scope, &name) => unknown_root(&name),
        root => root,
    };
    let is_foreign = matches!(root, Root::Import(_) | Root::Ambient(_));
    is_foreign.then(|| SymbolRef { root, path: path.into_boxed_slice() })
}

/// The error for the first of the types that has no value. `injected` are those of the class.
pub(super) fn missing_token(
    project: &Project,
    class: ClassId,
    name: &str,
    injected: &[InjectedType],
) -> Option<ClassError> {
    injected.iter().find_map(|injected| {
        let related =
            |file, place, message: &str| RelatedError { file, place, message: message.into() };
        let mut explained = vec![related(
            None,
            injected.place.0,
            "This type does not have a value, so it cannot be used as injection token.",
        )];
        let first = match (&injected.symbol.root, project.record(class.file)) {
            (Root::Import(import), Some(record)) => {
                record.imports[*import as usize].imported.as_ref()
            }
            (Root::Ambient(name), _) => Some(name),
            _ => None,
        };
        match project.resolve_with(class.file, &injected.symbol, &mut |_| {}) {
            // It is a type, or a member of something with a value.
            Some((Symbol { kind: SymbolKind::Declaration(declaration), file, .. }, []))
                if match declaration.kind {
                    DeclarationKind::Type => true,
                    DeclarationKind::Enum(_) => is_const_enum(project, file, &declaration.name),
                    _ => false,
                } =>
            {
                let place =
                    declaration_place(project, file, first, &injected.symbol, &declaration.name);
                let place = place.map(|place| {
                    related(Some(project.text_file(file)), place, "The type is declared here.")
                });
                explained.extend(place);
            }
            Some(_) => return None,
            // What declares it is not known.
            None if matches!(injected.symbol.root, Root::Ambient(_)) => return None,
            // The module is not there, or has no such export.
            None => {}
        }
        let Local((parameter, place)) = &injected.parameter;
        Some(ClassError {
            code: PARAM_MISSING_TOKEN,
            is_warning: false,
            file: None,
            place: *place,
            message: format!(
                "No suitable injection token for parameter '{parameter}' of class '{name}'.\n  \
                 Consider using the @Inject decorator to specify an injection token."
            )
            .into(),
            related: explained.into(),
            value: None,
        })
    })
}

/// Whether an enum is a `const enum`, which has no value. The record of its file does not say so:
/// hardly any constructor takes an enum.
fn is_const_enum(project: &Project, file: FileId, name: &str) -> bool {
    let is_const = in_file(project, file, |names| match names.value(ScopeId::FILE, name) {
        Meaning::Bound(_, Bound::Enum(declaration)) => declaration.r#const,
        _ => false,
    });
    is_const.unwrap_or_default()
}

/// Where a type is declared. The record of its file does not say so, and only an error needs it.
///
/// `first` is the imported or global name.
fn declaration_place(
    project: &Project,
    file: FileId,
    first: Option<&Name>,
    symbol: &SymbolRef,
    name: &str,
) -> Option<Place> {
    in_file(project, file, |names| {
        // `Shape` is at the top level. Else it is a member of a namespace: `Space.Shape`.
        let top = type_declaration(names.body, &[name]);
        let members = || {
            let path: Vec<_> = first.into_iter().chain(&symbol.path).map(Name::as_str).collect();
            (0..path.len()).find_map(|start| type_declaration(names.body, &path[start..]))
        };
        top.or_else(members).map(|span| names.file.place(span))
    })?
}
