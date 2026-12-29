//! What the members of a class mean for type checking.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`, `src/ngtsc/metadata/src/util.ts`
//! (`extractDirectiveTypeCheckMeta`), `annotations/directive/src/shared.ts` (`isStructural`) and
//! `reflection/src/typescript.ts` (`reflectClassMember`, `getConstructorParameters`). The reader of
//! declaration files uses it too: these members are the same there.

use oxc_ast::ast::{
    Class, ClassElement, Expression, FormalParameter, Function, ImportDeclarationSpecifier,
    MethodDefinitionKind, PropertyKey, Statement, TSAccessibility, TSLiteral, TSType, TSTypeName,
};
use rustc_hash::{FxHashMap, FxHashSet};

use super::names::{CORE, Meaning, Names, ScopeId, local_name};
use crate::parsed::ParsedFile;
use crate::record::{DirectiveRecord, GuardKind, Name, TemplateGuard};

/// Adds to a directive what its class says about type checking (`DirectiveTypeCheckMeta`), and
/// whether it is structural.
///
/// These are the template guards, and the fields of
/// [`InheritedMembers`](crate::record::InheritedMembers) next to the inputs and outputs. The inputs
/// are read before, and so is whether it is a component.
///
/// This is for a class of a declaration file. That of a source file also needs all parameters of
/// its constructor to have a value ([`is_structural`]).
pub fn read_type_check_members(
    file: &ParsedFile<'_>,
    class: &Class<'_>,
    directive: &mut DirectiveRecord,
) {
    add_members(class, directive);
    if directive.component.is_none() {
        let mut parameters = constructor(class, true).into_iter().flat_map(|c| &c.params.items);
        directive.members.is_structural = parameters.any(|parameter| {
            type_name(parameter).is_some_and(|name| imports_template_ref(file, name))
        });
    }
}

/// `extractDirectiveTypeCheckMeta`
pub fn add_members(class: &Class<'_>, directive: &mut DirectiveRecord) {
    let mut guards = Vec::new();
    let mut coerced = Vec::new();
    let mut public_methods = Vec::new();
    let mut by_name = FxHashMap::default();
    for element in &class.body.body {
        if let ClassElement::PropertyDefinition(property) = element
            && let PropertyKey::Identifier(id) = &property.key
        {
            directive.has_ng_field_directive |= id.name == "ɵNgFieldDirective";
        }
        let Some(member) = Member::of(element) else { continue };
        by_name.entry(member.name).or_insert(member);
        if !member.is_static {
            if member.kind == MemberKind::Method && !member.is_hidden {
                public_methods.push(member.name);
            }
            continue;
        }
        if let Some(kind) = member.name.strip_prefix("ngTemplateGuard_").and(member.guard()) {
            guards.push(TemplateGuard { input_name: after_underscore(member.name), kind });
        }
        let is_method = member.kind == MemberKind::Method;
        directive.has_ng_template_context_guard |=
            is_method && member.name == "ngTemplateContextGuard";
        if member.kind == MemberKind::Property && member.name.starts_with("ngAcceptInputType_") {
            coerced.push(after_underscore(member.name));
        }
    }
    let members = &mut directive.members;
    // The transform of a signal input is in its type, which counts instead of such a member.
    let signals = members.inputs.iter().filter(|input| input.is_signal);
    let signals = signals.map(|input| input.class_property_name.as_str()).collect::<FxHashSet<_>>();
    coerced.retain(|name| !signals.contains(name.as_str()));
    let (mut restricted, mut strings, mut undeclared) = (Vec::new(), Vec::new(), Vec::new());
    for input in &members.inputs {
        let name = &input.class_property_name;
        let Some(member) = by_name.get(name.as_str()) else {
            undeclared.push(name.clone());
            continue;
        };
        if member.is_hidden || member.is_readonly {
            restricted.push(name.clone());
        }
        if member.is_string {
            strings.push(name.clone());
        }
        if input.transform.is_some() {
            coerced.push(name.clone());
        }
    }
    members.coerced_input_fields = unique(coerced);
    members.restricted_input_fields = unique(restricted);
    members.string_literal_input_fields = unique(strings);
    members.undeclared_input_fields = unique(undeclared);
    members.public_methods = unique(public_methods.into_iter().map(Name::from).collect());
    directive.ng_template_guards = guards.into_boxed_slice();
}

/// A set of names in the order in which they were added.
pub(super) fn unique(mut names: Vec<Name>) -> Box<[Name]> {
    if names.len() > 1 {
        let mut known = FxHashSet::default();
        names.retain(|name| known.insert(name.clone()));
    }
    names.into_boxed_slice()
}

/// `afterUnderscore`
fn after_underscore(name: &str) -> Name {
    Name::from(name.split_once('_').map_or("", |(_, after)| after))
}

/// The kind of a [`Member`].
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) enum MemberKind {
    Constructor,
    Accessor,
    Property,
    Method,
}

/// A member with a name that upstream knows (`ClassMember`).
#[derive(Clone, Copy)]
pub(super) struct Member<'m, 'a> {
    pub name: &'m str,
    pub kind: MemberKind,
    pub is_static: bool,
    /// Whether it is private or protected.
    is_hidden: bool,
    is_readonly: bool,
    /// Whether the name is written as a string.
    is_string: bool,
    ty: Option<&'m TSType<'a>>,
}

impl<'m, 'a> Member<'m, 'a> {
    /// `reflectClassMember`. `None` for a computed name, a number, or a private `#name`: nothing
    /// that uses members can name that.
    pub fn of(element: &'m ClassElement<'a>) -> Option<Self> {
        let is_hidden = |accessibility: Option<TSAccessibility>| {
            matches!(accessibility, Some(TSAccessibility::Private | TSAccessibility::Protected))
        };
        let (key, kind, is_static, accessibility, is_readonly, ty) = match element {
            ClassElement::PropertyDefinition(p) => {
                let ty = p.type_annotation.as_deref();
                (&p.key, MemberKind::Property, p.r#static, p.accessibility, p.readonly, ty)
            }
            ClassElement::AccessorProperty(p) => {
                let ty = p.type_annotation.as_deref();
                (&p.key, MemberKind::Property, p.r#static, p.accessibility, false, ty)
            }
            ClassElement::MethodDefinition(m) => {
                let kind = match m.kind {
                    MethodDefinitionKind::Constructor => MemberKind::Constructor,
                    MethodDefinitionKind::Method => MemberKind::Method,
                    MethodDefinitionKind::Get | MethodDefinitionKind::Set => MemberKind::Accessor,
                };
                (&m.key, kind, m.r#static, m.accessibility, false, None)
            }
            ClassElement::StaticBlock(_) | ClassElement::TSIndexSignature(_) => return None,
        };
        let (name, is_string) = match key {
            PropertyKey::StaticIdentifier(id) => (id.name.as_str(), false),
            PropertyKey::StaticStringLiteral(literal) => (literal.value.as_str()?, true),
            _ => return None,
        };
        let is_hidden = is_hidden(accessibility);
        let ty = ty.map(|annotation| &annotation.type_annotation);
        Some(Self { name, kind, is_static, is_hidden, is_readonly, is_string, ty })
    }

    /// The kind of an `ngTemplateGuard_*` member (`extractTemplateGuard`).
    fn guard(&self) -> Option<GuardKind> {
        match self.kind {
            MemberKind::Method => Some(GuardKind::Invocation),
            // A property is only a guard with the type `'binding'`.
            MemberKind::Property => match self.ty? {
                TSType::TSLiteralType(ty) => match &ty.literal {
                    TSLiteral::StringLiteral(literal) if literal.value == "binding" => {
                        Some(GuardKind::Binding)
                    }
                    _ => None,
                },
                _ => None,
            },
            MemberKind::Accessor | MemberKind::Constructor => None,
        }
    }
}

/// The constructor of a class (`getConstructorParameters`). In a source file it is the one with a
/// body, and in a declaration file the first.
fn constructor<'c, 'a>(class: &'c Class<'a>, is_declared: bool) -> Option<&'c Function<'a>> {
    class.body.body.iter().find_map(|element| match element {
        ClassElement::MethodDefinition(method)
            if method.kind == MethodDefinitionKind::Constructor
                && (is_declared || method.value.body.is_some()) =>
        {
            Some(&*method.value)
        }
        _ => None,
    })
}

/// The name of the type of a parameter, if that can be injected: `Service` or `Service | null`.
fn type_name<'c, 'a>(parameter: &'c FormalParameter<'a>) -> Option<&'c TSTypeName<'a>> {
    let mut ty = &parameter.type_annotation.as_ref()?.type_annotation;
    if let TSType::TSUnionType(union) = ty {
        let mut others = union.types.iter().filter(|ty| !matches!(ty, TSType::TSNullKeyword(_)));
        ty = others.next().filter(|_| others.next().is_none())?;
    }
    match ty {
        TSType::TSTypeReference(reference) => Some(&reference.type_name),
        _ => None,
    }
}

/// Whether a name is that of the `TemplateRef` which a file imports.
fn imports_template_ref(file: &ParsedFile<'_>, name: &TSTypeName<'_>) -> bool {
    let (root, member) = match name {
        TSTypeName::IdentifierReference(id) => (id, None),
        TSTypeName::QualifiedName(qualified) => match &qualified.left {
            TSTypeName::IdentifierReference(id) => (id, Some(qualified.right.name.as_str())),
            _ => return false,
        },
        TSTypeName::ThisExpression(_) => return false,
    };
    if member.is_some_and(|member| member != "TemplateRef") {
        return false;
    }
    let imports = file.program.body.iter().filter_map(|statement| match statement {
        Statement::ImportDeclaration(import) if !import.import_kind.is_type() => Some(import),
        _ => None,
    });
    let mut specifiers = imports
        .filter(|import| import.source.value == CORE)
        .flat_map(|import| import.specifiers.iter().flatten());
    specifiers.any(|specifier| match specifier {
        ImportDeclarationSpecifier::ImportSpecifier(import) => {
            member.is_none()
                && import.local.name == root.name
                && !import.import_kind.is_type()
                && local_name(&import.imported) == "TemplateRef"
        }
        ImportDeclarationSpecifier::ImportNamespaceSpecifier(import) => {
            member.is_some() && import.local.name == root.name
        }
        ImportDeclarationSpecifier::ImportDefaultSpecifier(_) => false,
    })
}

/// Whether a directive of a source file injects a `TemplateRef`. If one of the other parameters
/// cannot be injected, upstream has no dependencies of an abstract directive.
pub fn is_structural(names: &Names<'_, '_>, scope: ScopeId, class: &Class<'_>) -> bool {
    let Some(constructor) = constructor(class, false) else { return false };
    let mut is_structural = false;
    for parameter in &constructor.params.items {
        let mut decorators = parameter.decorators.iter();
        let is_token = decorators.any(|decorator| {
            let name = core_decorator(names, scope, &decorator.expression);
            matches!(name, Some("Inject" | "Attribute"))
        });
        if is_token {
            continue;
        }
        let Some(name) = type_name(parameter) else { return false };
        match injected(names, scope, name) {
            Injected::Nothing => return false,
            Injected::TemplateRef => is_structural = true,
            Injected::Other => {}
        }
    }
    is_structural
}

/// What the type of a parameter stands for (`typeToValue`).
enum Injected {
    TemplateRef,
    Other,
    /// It has no value.
    Nothing,
}

fn injected(names: &Names<'_, '_>, scope: ScopeId, name: &TSTypeName<'_>) -> Injected {
    let mut root = name;
    while let TSTypeName::QualifiedName(qualified) = root {
        root = &qualified.left;
    }
    let TSTypeName::IdentifierReference(id) = root else { return Injected::Nothing };
    match names.value(scope, &id.name) {
        Meaning::Import(import) => {
            let binding = &names.imports[import as usize];
            let is_namespace = binding.imported.is_none();
            let is_whole = matches!(name, TSTypeName::IdentifierReference(_));
            if binding.is_type_only || (is_namespace && is_whole) {
                Injected::Nothing
            } else if names.is_core_type(scope, name, "TemplateRef") {
                Injected::TemplateRef
            } else {
                Injected::Other
            }
        }
        Meaning::Bound(..) => Injected::Other,
        // A global that has no declaration here, such as `ElementRef` without an import, or
        // `HTMLElement` and `Document`, which have a value.
        Meaning::Parameter | Meaning::Unknown => {
            if names.bindings(ScopeId::FILE).contains_key(id.name.as_str()) {
                Injected::Nothing
            } else {
                Injected::Other
            }
        }
    }
}

/// The name of a decorator of `@angular/core`, by the name that the module exports it by
/// (`isAngularDecorator`).
pub fn core_decorator<'n>(
    names: &'n Names<'_, '_>,
    scope: ScopeId,
    decorator: &'n Expression<'_>,
) -> Option<&'n str> {
    let name = match decorator {
        Expression::CallExpression(call) => &call.callee,
        name => name,
    };
    let import = |id: &str| match names.value(scope, id) {
        Meaning::Import(import) => Some(names.imported(import)),
        _ => None,
    };
    match name {
        Expression::Identifier(id) => match import(&id.name)? {
            (CORE, name) => name,
            _ => None,
        },
        Expression::StaticMemberExpression(member) => match &member.object {
            Expression::Identifier(id) if import(&id.name)? == (CORE, None) => {
                Some(member.property.name.as_str())
            }
            _ => None,
        },
        _ => None,
    }
}
