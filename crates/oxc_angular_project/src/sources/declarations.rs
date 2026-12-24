//! The names of a file: what it imports, exports and declares.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`, `src/ngtsc/reflection/src/typescript.ts`,
//! where TypeScript's checker answers this.

use oxc_angular_binder::offsets::SourceRange;
use oxc_ast::ast::{
    Class, Declaration as DeclarationNode, ExportDefaultDeclarationKind, Expression, Function,
    Statement, TSModuleReference,
};
use oxc_span::GetSpan;
use rustc_hash::FxHashSet;

use super::injection::constructor;
use super::names::{
    Bound, ClassNode, Declared, Meaning, Names, ScopeId, StaticNode, add_names, export_name,
    local_name, static_members,
};
use super::types::{TypeScope, print_type, type_parameters};
use super::values::{Interpreter, is_pending};
use crate::parsed::ParsedFile;
use crate::record::{
    BaseClass, ClassPlace, ClassRecord, Constructor, Declaration, DeclarationKind, Export,
    ExportTarget, FileRecord, FunctionRecord, Local, Name, Root, StaticMember, SymbolRef,
    TransformParameter, Value,
};

/// Reads everything of a file but the metadata of its classes. For that, `read_metadata` gets each
/// class with the record that is made of it, in the order of the text.
///
/// Both kinds of files use it: in a declaration file the constants are read from their types
/// (`declare const LIST: readonly [typeof A]`).
pub fn read_file<'a>(
    file: &ParsedFile<'a>,
    is_declaration_file: bool,
    read_metadata: impl FnMut(&'a Class<'a>, &mut ClassRecord),
) -> FileRecord {
    read_names(&Names::new(file, is_declaration_file), read_metadata)
}

/// Like [`read_file`], if the names of the file are known already.
pub fn read_names<'a>(
    names: &Names<'_, 'a>,
    mut read_metadata: impl FnMut(&'a Class<'a>, &mut ClassRecord),
) -> FileRecord {
    let reader = Reader { names, values: Interpreter::new(names, None) };
    let mut exports = Exports::default();
    exports.read(names);
    // What is not exported has no meaning for another file, and what this file makes of it is in
    // the values already.
    let is_visible = |name: &str| names.is_declaration_file || exports.locals.contains(name);
    let bindings = names.bindings(ScopeId::FILE).iter();
    let mut declarations = bindings
        .map(|(name, declared)| Declaration {
            name: Name::from(*name),
            kind: reader.declaration(name, declared, ScopeId::FILE, is_visible(name)),
        })
        .chain(exports.expression.map(|(name, value)| Declaration {
            name: Name::from(name),
            kind: DeclarationKind::Variable(match value {
                Some(value) => reader.values.evaluate(value, ScopeId::FILE).value,
                None => dynamic(),
            }),
        }))
        .collect::<Vec<_>>();
    declarations.sort_unstable_by(|a, b| a.name.as_str().cmp(b.name.as_str()));
    let classes = names.classes.iter().map(|node| {
        let mut class = reader.class(node);
        read_metadata(node.class, &mut class);
        class
    });
    let classes = classes.collect();
    FileRecord {
        is_declaration_file: names.is_declaration_file,
        is_module: exports.is_module,
        modules: names.modules.clone().into_boxed_slice(),
        imports: names.imports.clone().into_boxed_slice(),
        exports: exports.named.into_boxed_slice(),
        star_exports: exports.stars.into_boxed_slice(),
        declarations: declarations.into_boxed_slice(),
        classes,
    }
}

/// A value that is not known.
fn dynamic() -> Value {
    Value::Dynamic(Local(SourceRange { start: 0, end: 0 }))
}

/// The exports of a file.
#[derive(Default)]
struct Exports<'a> {
    /// Whether the file has an import or export (`externalModuleIndicator`).
    is_module: bool,
    named: Vec<Export>,
    /// The modules of each `export *`.
    stars: Vec<u32>,
    /// The names of the file that are exported.
    locals: FxHashSet<&'a str>,
    /// `export default expression` or `export = expression`, by the name of its declaration. Not
    /// if the expression is a name: then the export is what that names. Without the expression it
    /// is a class or function without a name.
    expression: Option<(&'static str, Option<&'a Expression<'a>>)>,
}

impl<'a> Exports<'a> {
    fn read(&mut self, names: &Names<'_, 'a>) {
        let statements = &names.file.program.body;
        // Without such a statement, all that is declared in a declaration file is exported.
        let mut is_explicit = !names.is_declaration_file;
        let mut declared = Vec::new();
        for statement in statements {
            match statement {
                Statement::ImportDeclaration(_) => self.is_module = true,
                Statement::TSImportEqualsDeclaration(import) => {
                    let module = &import.module_reference;
                    self.is_module |=
                        matches!(module, TSModuleReference::ExternalModuleReference(_));
                }
                Statement::ExportDeclaration(export) => {
                    self.is_module = true;
                    add_declared(&export.declaration, &mut |name| {
                        if self.locals.insert(name) {
                            self.add(Name::from(name), ExportTarget::Local(Name::from(name)));
                        }
                    });
                }
                Statement::ExportDefaultDeclaration(export) => {
                    self.is_module = true;
                    // `export default expression`, and not `export default class`.
                    is_explicit |= export.declaration.as_expression().is_some();
                    self.read_default(&export.declaration);
                }
                Statement::ExportNamedDeclaration(export) => {
                    self.is_module = true;
                    is_explicit = true;
                    for specifier in &export.specifiers {
                        let local = local_name(&specifier.local);
                        self.locals.insert(local);
                        let target = ExportTarget::Local(Name::from(local));
                        self.add(export_name(&specifier.exported), target);
                    }
                }
                Statement::ExportFromDeclaration(export) => {
                    self.is_module = true;
                    is_explicit = true;
                    let specifier = export.source.value.as_str();
                    let Some(module) = specifier.and_then(|name| names.module(name)) else {
                        continue;
                    };
                    for specifier in &export.specifiers {
                        let name = export_name(&specifier.local);
                        let target = ExportTarget::From { module, name };
                        self.add(export_name(&specifier.exported), target);
                    }
                }
                Statement::ExportAllDeclaration(export) => {
                    self.is_module = true;
                    is_explicit = true;
                    let specifier = export.source.value.as_str();
                    let Some(module) = specifier.and_then(|name| names.module(name)) else {
                        continue;
                    };
                    match &export.exported {
                        Some(name) => {
                            self.add(export_name(name), ExportTarget::Namespace { module });
                        }
                        None if !self.stars.contains(&module) => {
                            self.stars.push(module);
                        }
                        None => {}
                    }
                }
                Statement::TSExportAssignment(export) => {
                    self.is_module = true;
                    is_explicit = true;
                    self.add_expression("export=", &export.expression);
                }
                _ => {
                    if names.is_declaration_file
                        && let Some(declaration) = statement.as_declaration()
                    {
                        declared.push(declaration);
                    }
                }
            }
        }
        if !is_explicit && self.is_module {
            for declaration in declared {
                add_declared(declaration, &mut |name| {
                    if self.locals.insert(name) {
                        self.add(Name::from(name), ExportTarget::Local(Name::from(name)));
                    }
                });
            }
        }
    }

    fn add(&mut self, name: Name, target: ExportTarget) {
        self.named.push(Export { name, target });
    }

    fn read_default(&mut self, declaration: &'a ExportDefaultDeclarationKind<'a>) {
        let name = match declaration {
            ExportDefaultDeclarationKind::ClassDeclaration(class) => class.id.as_ref(),
            ExportDefaultDeclarationKind::FunctionDeclaration(function) => function.id.as_ref(),
            ExportDefaultDeclarationKind::TSInterfaceDeclaration(interface) => Some(&interface.id),
            declaration => {
                if let Some(expression) = declaration.as_expression() {
                    self.add_expression("default", expression);
                }
                return;
            }
        };
        let target = if let Some(id) = name {
            self.locals.insert(id.name.as_str());
            Name::from(id.name.as_str())
        } else {
            self.expression = Some(("default", None));
            Name::from("default")
        };
        self.add(Name::from("default"), ExportTarget::Local(target));
    }

    fn add_expression(&mut self, name: &'static str, expression: &'a Expression<'a>) {
        let target = if let Expression::Identifier(id) = expression {
            self.locals.insert(id.name.as_str());
            id.name.as_str()
        } else {
            self.expression = Some((name, Some(expression)));
            name
        };
        // The overloads of a default export are one export.
        if !self.named.iter().any(|export| export.name == name) {
            self.add(Name::from(name), ExportTarget::Local(Name::from(target)));
        }
    }
}

/// Calls a function with each name that a declaration declares.
fn add_declared<'a>(declaration: &'a DeclarationNode<'a>, add: &mut impl FnMut(&'a str)) {
    let id = match declaration {
        DeclarationNode::VariableDeclaration(variable) => {
            for declarator in &variable.declarations {
                add_names(&declarator.id, add);
            }
            return;
        }
        DeclarationNode::FunctionDeclaration(function) => function.id.as_ref(),
        DeclarationNode::ClassDeclaration(class) => class.id.as_ref(),
        DeclarationNode::TSTypeAliasDeclaration(alias) => Some(&alias.id),
        DeclarationNode::TSInterfaceDeclaration(interface) => Some(&interface.id),
        DeclarationNode::TSEnumDeclaration(declaration) => Some(&declaration.id),
        DeclarationNode::TSNamespaceDeclaration(namespace) => Some(&namespace.id),
        DeclarationNode::TSImportEqualsDeclaration(import) => Some(&import.id),
        DeclarationNode::TSExternalModuleDeclaration(_)
        | DeclarationNode::TSGlobalDeclaration(_) => None,
    };
    if let Some(id) = id {
        add(id.name.as_str());
    }
}

struct Reader<'n, 'f, 'a> {
    names: &'n Names<'f, 'a>,
    values: Interpreter<'n, 'f, 'a>,
}

impl<'a> Reader<'_, '_, 'a> {
    /// What a name is in its scope. Without `is_visible` nothing outside of the file uses it, and
    /// it has no value.
    fn declaration(
        &self,
        name: &'a str,
        declared: &Declared<'a>,
        scope: ScopeId,
        is_visible: bool,
    ) -> DeclarationKind {
        match declared.value {
            Some(Bound::Class(class)) => DeclarationKind::Class(class),
            Some(Bound::Variable { declarator, is_declared }) => {
                DeclarationKind::Variable(if is_visible {
                    self.values.evaluate_variable(name, declarator, is_declared, scope)
                } else {
                    dynamic()
                })
            }
            Some(Bound::Enum(declaration)) => {
                DeclarationKind::Enum(self.values.evaluate_enum(declaration, scope))
            }
            Some(Bound::Function { first, overloads }) => {
                DeclarationKind::Function(Box::new(if is_visible {
                    FunctionRecord {
                        returns: self.values.returns(first, scope),
                        transform: transform_parameter(self.names, first, overloads, scope),
                    }
                } else {
                    let transform = TransformParameter::None;
                    FunctionRecord { returns: dynamic(), transform }
                }))
            }
            Some(Bound::Alias(_)) => {
                DeclarationKind::Variable(self.values.evaluate_name(name, scope))
            }
            Some(Bound::Namespace(_)) | None => {
                let blocks = self.names.namespace_blocks(scope, name);
                if blocks.is_empty() {
                    DeclarationKind::Type
                } else {
                    DeclarationKind::Namespace(self.namespace(&blocks))
                }
            }
        }
    }

    /// What a namespace exports.
    fn namespace(&self, blocks: &[ScopeId]) -> Box<[Declaration]> {
        let mut seen = FxHashSet::default();
        let mut declarations = Vec::new();
        for &scope in blocks {
            let bindings = self.names.bindings(scope);
            let mut add = |exported: Name, local: &'a str| {
                if !seen.insert(exported.clone()) {
                    return;
                }
                let kind = match bindings.get(local) {
                    Some(declared) => self.declaration(local, declared, scope, true),
                    None => self.outer_declaration(local, scope),
                };
                declarations.push(Declaration { name: exported, kind });
            };
            for statement in self.names.statements(scope) {
                match statement {
                    Statement::ExportDeclaration(export) => {
                        add_declared(&export.declaration, &mut |name| add(Name::from(name), name));
                    }
                    Statement::ExportNamedDeclaration(export) => {
                        for specifier in &export.specifiers {
                            let local = local_name(&specifier.local);
                            add(export_name(&specifier.exported), local);
                        }
                    }
                    _ => {
                        // What is declared in an ambient namespace is exported.
                        if self.names.is_declaration_file
                            && let Some(declaration) = statement.as_declaration()
                        {
                            add_declared(declaration, &mut |name| add(Name::from(name), name));
                        }
                    }
                }
            }
        }
        declarations.sort_unstable_by(|a, b| a.name.as_str().cmp(b.name.as_str()));
        declarations.into_boxed_slice()
    }

    /// What `export { name }` in a namespace exports, if the name is that of something around it.
    fn outer_declaration(&self, name: &'a str, scope: ScopeId) -> DeclarationKind {
        match self.names.value(scope, name) {
            Meaning::Bound(scope, _) => {
                let declared = self.names.bindings(scope).get(name);
                declared.map_or(DeclarationKind::Type, |declared| {
                    self.declaration(name, declared, scope, true)
                })
            }
            Meaning::Import(_) => DeclarationKind::Variable(self.values.evaluate_name(name, scope)),
            Meaning::Parameter | Meaning::Unknown => DeclarationKind::Type,
        }
    }

    fn class(&self, node: &ClassNode<'a>) -> ClassRecord {
        let file = self.names.file;
        let class = node.class;
        let id = class.id.as_ref();
        let place = ClassPlace {
            full_start: file.units.at(node.full_start),
            class: SourceRange {
                start: file.units.at(node.start),
                end: file.units.at(class.span.end),
            },
            name: id.map_or(SourceRange { start: 0, end: 0 }, |id| file.range(id.span)),
        };
        let base = class.heritage.as_ref();
        let base = base.map(|heritage| self.base(&heritage.expression, node.scope));
        ClassRecord {
            name: Name::from(id.map_or("", |id| id.name.as_str())),
            place: Local(place),
            is_top_level: node.scope == ScopeId::FILE,
            is_pending: base.as_ref().is_some_and(is_pending),
            type_parameters: type_parameters(
                self.names,
                node.scope,
                class.type_parameters.as_deref(),
            ),
            base: base.map_or(BaseClass::None, BaseClass::Extends),
            statics: self.statics(node),
            directive: None,
            pipe: None,
            ng_module: None,
            constructor: constructor_of(class, self.names.is_declaration_file),
            injected: Box::default(),
            injectable: None,
            is_abstract: class.r#abstract,
            is_injectable: false,
            has_invalid_constructor: false,
            is_undecorated: false,
            errors: Local::default(),
        }
    }

    /// `readBaseClass`, of which there are two. That for a declaration file does not evaluate: a
    /// constant with the type of a class is no class to it.
    fn base(&self, expression: &'a Expression<'a>, scope: ScopeId) -> Value {
        if self.names.is_declaration_file
            && let Expression::Identifier(id) = expression
            && let Meaning::Bound(_, Bound::Variable { .. }) = self.names.value(scope, &id.name)
        {
            return Value::Dynamic(self.names.file.place(expression.span()));
        }
        self.values.evaluate(expression, scope).value
    }

    fn statics(&self, node: &ClassNode<'a>) -> Box<[(Name, StaticMember)]> {
        let members = static_members(node.class).into_iter();
        // These are for type checking and for the runtime. No expression reads them.
        let is_special = |name: &str| {
            name.starts_with('ɵ')
                || name.starts_with("ngAcceptInputType_")
                || name.starts_with("ngTemplateGuard_")
        };
        members
            .filter(|(name, _)| !is_special(name))
            .map(|(name, member)| {
                let member = match member {
                    StaticNode::Value(value) => {
                        StaticMember::Property(self.values.evaluate(value, node.scope).value)
                    }
                    StaticNode::Method(function, _) => {
                        StaticMember::Method(self.values.returns(function, node.scope))
                    }
                    StaticNode::Declared(_) | StaticNode::Accessor => {
                        StaticMember::Property(dynamic())
                    }
                };
                (Name::from(name), member)
            })
            .collect()
    }
}

/// The parameter of a function that is the `transform` of an input
/// (`parseDecoratorInputTransformFunction`).
pub fn transform_parameter<'a>(
    names: &Names<'_, 'a>,
    function: &'a Function<'a>,
    overloads: u32,
    scope: ScopeId,
) -> TransformParameter {
    // An implementation counts as a signature if it is the only one.
    if function.type_parameters.is_some() {
        return TransformParameter::Generic;
    }
    if overloads > 1 {
        return TransformParameter::Overloaded;
    }
    parameter_type(names, function.params.as_ref(), scope)
}

/// The type of the first parameter.
pub fn parameter_type<'a>(
    names: &Names<'_, 'a>,
    parameters: &'a oxc_ast::ast::FormalParameters<'a>,
    scope: ScopeId,
) -> TransformParameter {
    let annotation = match (parameters.items.first(), &parameters.rest) {
        (Some(parameter), _) => parameter.type_annotation.as_deref(),
        (None, Some(rest)) if rest.type_annotation.is_some() => return TransformParameter::Rest,
        (None, Some(_)) => None,
        (None, None) => return TransformParameter::None,
    };
    let scope = TypeScope { scope, parameters: None };
    annotation.map_or(TransformParameter::Untyped, |annotation| {
        TransformParameter::Typed(print_type(names, scope, &annotation.type_annotation))
    })
}

/// The name of a class of the file.
pub fn class_symbol(class: u32) -> SymbolRef {
    SymbolRef::new(Root::Class(class))
}

/// The constructor of a class (`getConstructorParameters`).
fn constructor_of(class: &Class<'_>, is_declaration_file: bool) -> Constructor {
    match constructor(class, is_declaration_file) {
        None => Constructor::Inherited,
        Some(function) if function.params.has_parameter() => Constructor::WithParameters,
        Some(_) => Constructor::Empty,
    }
}
