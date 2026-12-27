//! The names of a file: what it imports, exports and declares.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`, `src/ngtsc/reflection/src/typescript.ts`,
//! where TypeScript's checker answers this.

use oxc_allocator::Box as ArenaBox;
use oxc_angular_binder::offsets::SourceRange;
use oxc_ast::ast::{
    AssignmentExpression, AssignmentTarget, Class, Declaration as DeclarationNode,
    ExportDefaultDeclarationKind, Expression, FormalParameters, Function, ObjectExpression,
    ObjectPropertyKind, PropertyKey, Statement, StaticMemberExpression, TSImportEqualsDeclaration,
    TSModuleReference, TSTypeParameterDeclaration,
};
use oxc_span::Span;
use rustc_hash::FxHashSet;

use super::injection::constructor;
use super::names::{
    AliasTarget, Bound, ClassNode, Declared, MAX_ALIASES, Meaning, Names, ScopeId, StaticNode,
    add_names, entity_name, export_name, local_name, namespace_declaration, static_members,
};
use super::types::{TypeScope, print_type, type_parameters};
use super::values::Interpreter;
use crate::record::{
    BaseClass, ClassPlace, ClassRecord, Constructor, Declaration, DeclarationKind, Entity, Export,
    ExportTarget, FileRecord, FunctionRecord, Local, Name, Returned, Root, StaticMember, SymbolRef,
    TransformParameter, Value, merged_namespace,
};

/// Reads everything of a file but the metadata of its classes. For that, `read_metadata` gets each
/// class with the record that is made of it, in the order of the text.
///
/// Both kinds of files use it: in a declaration file the constants are read from their types
/// (`declare const LIST: readonly [typeof A]`).
pub fn read_names<'a>(
    values: &Interpreter<'_, '_, 'a>,
    mut read_metadata: impl FnMut(&'a Class<'a>, &mut ClassRecord),
) -> FileRecord {
    let names = values.names();
    let reader = Reader { names, values };
    let mut exports = Exports::default();
    exports.read(names);
    // What a module does not export has no meaning for another file, and what this file makes of it is
    // in the values already. A `declare module` in it is like another file.
    let is_block = |statement: &Statement<'_>| {
        matches!(
            statement,
            Statement::TSExternalModuleDeclaration(_) | Statement::TSGlobalDeclaration(_)
        )
    };
    let is_all_visible =
        names.is_declaration_file || !exports.is_module || names.body.iter().any(is_block);
    let is_visible = |name: &str| is_all_visible || exports.locals.contains(name);
    let bindings = names.bindings(ScopeId::FILE).iter();
    let mut declarations = bindings
        .map(|(name, declared)| Declaration {
            name: Name::from(*name),
            kind: reader.declaration(name, declared, ScopeId::FILE, is_visible(name)),
        })
        .chain(std::mem::take(&mut exports.properties))
        .collect::<Vec<_>>();
    declarations.extend(reader.merged_namespaces(&[ScopeId::FILE]));
    declarations.sort_unstable_by(|a, b| a.name.as_str().cmp(b.name.as_str()));
    let classes = names.classes.iter().map(|node| {
        let mut class = reader.class(node);
        read_metadata(node.class, &mut class);
        class
    });
    let classes = classes.collect();
    reader.add_named_functions(&mut declarations);
    FileRecord {
        is_declaration_file: names.is_declaration_file,
        json: None,
        is_module: exports.is_module,
        is_own_default: exports.is_own_default,
        is_shorthand: false,
        modules: names.modules.clone().into_boxed_slice(),
        loaded_modules: names.loaded_modules.clone().into_boxed_slice(),
        imports: names.imports.clone().into_boxed_slice(),
        exports: exports.named.into_boxed_slice(),
        star_exports: exports.stars.into_boxed_slice(),
        declarations: declarations.into_boxed_slice(),
        classes,
        fatal_error: None,
    }
}

/// The exports of a file.
#[derive(Default)]
struct Exports<'a> {
    /// Whether the file has an import or export (`externalModuleIndicator`).
    is_module: bool,
    /// Whether an import of its default export gets all of it.
    is_own_default: bool,
    named: Vec<Export>,
    /// How many of `named` are declarations of functions. TypeScript binds these first
    /// (`bindEachFunctionsFirst`).
    functions: usize,
    /// The modules of each `export *`.
    stars: Vec<u32>,
    /// The names of the file that are exported.
    locals: FxHashSet<&'a str>,
    /// What a CommonJS module exports that is no name of the file, by the name of the export.
    properties: Vec<Declaration>,
}

impl<'a> Exports<'a> {
    fn read(&mut self, names: &Names<'_, 'a>) {
        // Without such a statement, all that is declared in a declaration file is exported.
        let mut is_explicit = !names.is_declaration_file;
        self.is_module = names.block.is_some();
        let mut declared = Vec::new();
        let mut has_aliases = false;
        for statement in names.body {
            match statement {
                Statement::ImportDeclaration(_) => self.is_module = true,
                Statement::TSImportEqualsDeclaration(import) => {
                    has_aliases = true;
                    let module = &import.module_reference;
                    self.is_module |=
                        matches!(module, TSModuleReference::ExternalModuleReference(_));
                }
                Statement::ExportDeclaration(export) => {
                    self.is_module = true;
                    has_aliases |=
                        matches!(export.declaration, DeclarationNode::TSImportEqualsDeclaration(_));
                    self.add_declaration(&export.declaration);
                }
                Statement::ExportDefaultDeclaration(export) => {
                    self.is_module = true;
                    // `export default expression`, and not `export default class`.
                    let expression = export.declaration.as_expression();
                    is_explicit |= expression.is_some();
                    has_aliases |= expression.is_some_and(|it| entity_name(it).is_some());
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
                    has_aliases |= entity_name(&export.expression).is_some();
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
                self.add_declaration(declaration);
            }
        }
        if has_aliases {
            self.follow_aliases(names);
        }
        let is_common_js = !self.is_module && is_script(names.file.path);
        if is_common_js {
            self.read_common_js(names);
        }
        let has = |name| self.named.iter().any(|export| export.name == name);
        // For a package it depends on its `package.json`: that of Angular has modules.
        let can_be_common_js = names.block.is_some()
            || names.is_declaration_file
                && !names.file.path.contains("/node_modules/")
                && !names.file.path.ends_with(".d.mts");
        let can_be = is_common_js || can_be_common_js && !has("default");
        self.is_own_default = self.is_module && can_be && !has("__esModule");
    }

    /// Reads `exports.name = value` and `module.exports = value` of a file without an import or
    /// export (`getAssignmentDeclarationKind` of TypeScript's binder), as statements of the file.
    ///
    /// A name of the file is exported as what it is. For ngtsc everything else is a property, which
    /// has no value that it knows.
    fn read_common_js(&mut self, names: &Names<'_, 'a>) {
        let is_exports = |object: &Expression<'a>| match object {
            Expression::Identifier(id) => id.name == "exports",
            Expression::StaticMemberExpression(member) => {
                member.property.name == "exports"
                    && matches!(&member.object, Expression::Identifier(id) if id.name == "module")
            }
            _ => false,
        };
        for statement in names.body {
            let Some((target, assignment)) = assigned_property(statement) else { continue };
            if is_exports(&target.object) {
                self.is_module = true;
                let name = &target.property;
                self.add_property(names, name.name.as_str(), &assignment.right, name.span);
            } else if assigned_exports(statement).is_some() {
                self.is_module = true;
                let Expression::ObjectExpression(object) = &assignment.right else {
                    self.add_expression("export=", &assignment.right);
                    continue;
                };
                self.read_exports_object(names, object);
            }
        }
    }

    /// Reads the object of `module.exports = { … }`. If it has nothing but names, they are the
    /// exports. Otherwise the object is the module, like a namespace.
    fn read_exports_object(&mut self, names: &Names<'_, 'a>, object: &'a ObjectExpression<'a>) {
        let mut properties = Vec::new();
        let mut has_only_names = true;
        for property in &object.properties {
            let ObjectPropertyKind::ObjectProperty(property) = property else {
                has_only_names = false;
                continue;
            };
            has_only_names &= property.shorthand;
            if let PropertyKey::StaticIdentifier(name) = &property.key {
                properties.push((name.name.as_str(), &property.value, name.span));
            }
        }
        if has_only_names {
            for (name, value, span) in properties {
                self.add_property(names, name, value, span);
            }
            return;
        }
        let properties = properties.into_iter().map(|(name, _, span)| Declaration {
            name: Name::from(name),
            kind: DeclarationKind::Property(names.file.place(span)),
        });
        let mut properties: Vec<_> = properties.collect();
        properties.sort_by(|a, b| a.name.as_str().cmp(b.name.as_str()));
        properties.dedup_by(|a, b| a.name == b.name);
        if !self.named.iter().any(|export| export.name == "export=") {
            let kind = DeclarationKind::Namespace(properties.into());
            self.properties.push(Declaration { name: Name::from("export="), kind });
            self.add_default("export=", "export=");
        }
    }

    fn add_property(
        &mut self,
        names: &Names<'_, 'a>,
        name: &'a str,
        value: &'a Expression<'a>,
        span: Span,
    ) {
        if self.named.iter().any(|export| export.name == name) {
            return;
        }
        let known = names.bindings(ScopeId::FILE);
        let value = value.get_identifier_reference().map(|value| value.name.as_str());
        let target = match value {
            Some(local) if known.contains_key(local) => {
                self.locals.insert(local);
                local
            }
            // A name of the file that has nothing to do with it.
            _ if known.contains_key(name) => return,
            _ => {
                let kind = DeclarationKind::Property(names.file.place(span));
                self.properties.push(Declaration { name: Name::from(name), kind });
                name
            }
        };
        self.add(Name::from(name), ExportTarget::Local(Name::from(target)));
    }

    /// An `import A = B.C` that is exported is an export of what it names, if other files can name
    /// that (`getAliasedSymbol`). `export default b.c` is the same.
    fn follow_aliases(&mut self, names: &Names<'_, 'a>) {
        for export in &mut self.named {
            // An alias can lead to itself.
            for _ in 0..MAX_ALIASES {
                let ExportTarget::Local(local) = &export.target else { break };
                let declared = names.bindings(ScopeId::FILE).get(local.as_str());
                let named = match declared.and_then(|it| it.value) {
                    Some(Bound::Alias(import)) => names.alias(import, ScopeId::FILE),
                    Some(Bound::Expression(expression)) => entity_name(expression)
                        .and_then(|(object, name)| names.entity(object, name)),
                    _ => None,
                };
                let target = match named {
                    Some(AliasTarget::Name(ScopeId::FILE, name)) => {
                        self.locals.insert(name);
                        ExportTarget::Local(Name::from(name))
                    }
                    Some(AliasTarget::Symbol(SymbolRef { root: Root::Import(place), path })) => {
                        let import = &names.imports[place as usize];
                        match (&*path, &import.imported) {
                            ([], _) => ExportTarget::Local(import.local.clone()),
                            ([name], None) => {
                                ExportTarget::From { module: import.module, name: name.clone() }
                            }
                            _ => break,
                        }
                    }
                    _ => break,
                };
                export.target = target;
            }
        }
    }

    fn add(&mut self, name: Name, target: ExportTarget) {
        self.named.push(Export { name, target, is_declaration: false });
    }

    fn add_declaration(&mut self, declaration: &'a DeclarationNode<'a>) {
        let is_function = matches!(declaration, DeclarationNode::FunctionDeclaration(_));
        add_declared(declaration, &mut |name| {
            if self.locals.insert(name) {
                let target = ExportTarget::Local(Name::from(name));
                self.named.push(Export { name: Name::from(name), target, is_declaration: true });
                if is_function {
                    self.move_last_to_functions();
                }
            }
        });
    }

    fn move_last_to_functions(&mut self) {
        self.named[self.functions..].rotate_right(1);
        self.functions += 1;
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
        let exports = self.named.len();
        self.add_default("default", name.map_or("default", |id| id.name.as_str()));
        if let Some(export) = self.named.get_mut(exports) {
            export.is_declaration = true;
            if matches!(declaration, ExportDefaultDeclarationKind::FunctionDeclaration(_)) {
                self.move_last_to_functions();
            }
        }
    }

    fn add_expression(&mut self, name: &'static str, expression: &'a Expression<'a>) {
        // `(name)` and `name as any` are values like any other (`exportAssignmentIsAlias`).
        self.add_default(
            name,
            match expression {
                Expression::Identifier(id) => id.name.as_str(),
                _ => name,
            },
        );
    }

    /// Adds an export of something by the name that it has in the file.
    fn add_default(&mut self, name: &'static str, target: &'a str) {
        self.locals.insert(target);
        // The overloads of a default export are one export.
        if !self.named.iter().any(|export| export.name == name) {
            self.add(Name::from(name), ExportTarget::Local(Name::from(target)));
        }
    }
}

/// `object.name = value`
fn assigned_property<'n, 'a>(
    statement: &'n Statement<'a>,
) -> Option<(&'n StaticMemberExpression<'a>, &'n AssignmentExpression<'a>)> {
    let Statement::ExpressionStatement(statement) = statement else { return None };
    let Expression::AssignmentExpression(assignment) = &statement.expression else { return None };
    let AssignmentTarget::StaticMemberExpression(target) = &assignment.left else { return None };
    Some((target, assignment))
}

/// `module.exports = value`
pub(super) fn assigned_exports<'n, 'a>(
    statement: &'n Statement<'a>,
) -> Option<&'n AssignmentExpression<'a>> {
    let (target, assignment) = assigned_property(statement)?;
    let is_module = matches!(&target.object, Expression::Identifier(id) if id.name == "module");
    (is_module && target.property.name == "exports").then_some(assignment)
}

/// Whether a path is that of a JavaScript file.
fn is_script(path: &str) -> bool {
    [".js", ".jsx", ".mjs", ".cjs"].iter().any(|extension| path.ends_with(extension))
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

struct Reader<'r, 'n, 'f, 'a> {
    names: &'n Names<'f, 'a>,
    values: &'r Interpreter<'n, 'f, 'a>,
}

impl<'a> Reader<'_, '_, '_, 'a> {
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
                // Without a value of its own a constant is a reference to itself, also here.
                DeclarationKind::Variable(if is_visible || is_declared {
                    self.values.evaluate_variable(name, declarator, is_declared, scope)
                } else {
                    Value::UNKNOWN
                })
            }
            Some(Bound::Enum(declaration)) => {
                DeclarationKind::Enum(self.values.evaluate_enum(declaration, scope))
            }
            Some(Bound::Function { first, overloads }) => {
                DeclarationKind::Function(Box::new(if is_visible {
                    self.function(first, overloads, scope)
                } else {
                    let transform = TransformParameter::None;
                    FunctionRecord { returns: Returned::unknown(), transform }
                }))
            }
            Some(Bound::Alias(import)) => self.aliased(name, import, scope, is_visible),
            Some(Bound::Expression(expression)) => match entity_name(expression) {
                Some((object, name)) => self.entity(object, name, is_visible),
                None => DeclarationKind::Variable(self.values.evaluate_constant(expression, scope)),
            },
            Some(Bound::UnnamedClass(_)) => DeclarationKind::Type,
            Some(Bound::Namespace(_)) | None => self.namespace_or_type(name, &[scope]),
        }
    }

    fn namespace_or_type(&self, name: &str, scopes: &[ScopeId]) -> DeclarationKind {
        let blocks = self.names.all_namespace_blocks(scopes, name);
        if blocks.is_empty() {
            DeclarationKind::Type
        } else {
            DeclarationKind::Namespace(self.namespace(&blocks))
        }
    }

    /// What `export default object.name` names.
    fn entity(
        &self,
        object: &'a Expression<'a>,
        name: &'a str,
        is_visible: bool,
    ) -> DeclarationKind {
        let symbol = match self.names.entity(object, name) {
            Some(AliasTarget::Name(scope, name)) => {
                let declared = self.names.bindings(scope).get(name);
                return declared.map_or(DeclarationKind::Variable(Value::UNKNOWN), |declared| {
                    self.declaration(name, declared, scope, is_visible)
                });
            }
            Some(AliasTarget::Symbol(symbol)) => Some(symbol),
            None => None,
        };
        let object = self.values.evaluate_constant(object, ScopeId::FILE);
        DeclarationKind::Entity(Box::new(Entity { symbol, object, name: Name::from(name) }))
    }

    /// What `import A = B.C` names. For the file that declares it, it is the same.
    fn aliased(
        &self,
        name: &'a str,
        mut import: &'a TSImportEqualsDeclaration<'a>,
        declared_in: ScopeId,
        is_visible: bool,
    ) -> DeclarationKind {
        let mut scope = declared_in;
        // An alias can lead to itself.
        for _ in 0..MAX_ALIASES {
            let Some(AliasTarget::Name(at, name)) = self.names.alias(import, scope) else {
                // The reader of the metadata asks for an imported one too, so it is always known.
                return DeclarationKind::Variable(self.values.evaluate_name(name, declared_in));
            };
            match self.names.bindings(at).get(name) {
                Some(Declared { value: Some(Bound::Alias(next)), .. }) => {
                    (import, scope) = (next, at);
                }
                Some(declared) => return self.declaration(name, declared, at, is_visible),
                None => break,
            }
        }
        DeclarationKind::Variable(Value::UNKNOWN)
    }

    fn function(
        &self,
        function: &'a Function<'a>,
        overloads: u32,
        scope: ScopeId,
    ) -> FunctionRecord {
        FunctionRecord {
            returns: self.values.returns(function, scope),
            transform: transform_parameter(self.names, function, overloads, scope),
        }
    }

    /// Adds what the functions return that a value names, whether they are exported or not. Each can
    /// name others.
    fn add_named_functions(&self, declarations: &mut [Declaration]) {
        let mut known = FxHashSet::default();
        loop {
            let named = self.values.functions();
            let mut is_done = true;
            for name in named {
                if !known.insert(name) {
                    continue;
                }
                is_done = false;
                let declared = self.names.bindings(ScopeId::FILE).get(name);
                let place = declarations.binary_search_by(|it| it.name.as_str().cmp(name));
                if let Some(Bound::Function { first, overloads }) = declared.and_then(|it| it.value)
                    && let Ok(place) = place
                {
                    let function = self.function(first, overloads, ScopeId::FILE);
                    declarations[place].kind = DeclarationKind::Function(Box::new(function));
                }
            }
            if is_done {
                return;
            }
        }
    }

    /// The namespaces in the parts of a scope that have the name of something else there, by the name
    /// that the record has for them.
    fn merged_namespaces(&self, scopes: &[ScopeId]) -> Vec<Declaration> {
        let mut names = Vec::new();
        for statement in scopes.iter().flat_map(|scope| self.names.statements(*scope)) {
            if let Some(namespace) = namespace_declaration(statement) {
                let name = namespace.id.name.as_str();
                let mut values =
                    scopes.iter().filter_map(|scope| self.names.bindings(*scope).get(name)?.value);
                let is_other =
                    values.any(|it| !matches!(it, Bound::Namespace(_) | Bound::Alias(_)));
                if is_other && !names.contains(&name) {
                    names.push(name);
                }
            }
        }
        let namespace = |name| self.namespace(&self.names.all_namespace_blocks(scopes, name));
        let namespaces = names.into_iter().map(|name| Declaration {
            name: merged_namespace(name),
            kind: DeclarationKind::Namespace(namespace(name)),
        });
        namespaces.collect()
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
                    // Each block of the namespace can have a block of this one.
                    Some(Declared { value: Some(Bound::Namespace(_)) | None, .. }) => {
                        self.namespace_or_type(local, blocks)
                    }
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
        declarations.extend(self.merged_namespaces(blocks));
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
        let base =
            base.map(|heritage| self.values.evaluate_strictly(&heritage.expression, node.scope));
        ClassRecord {
            name: Name::from(id.map_or("", |id| id.name.as_str())),
            place: Local(place),
            is_top_level: node.scope == ScopeId::FILE,
            blocks: self.names.blocks(node.scope),
            needs_others: false,
            is_pending: false,
            type_parameters: type_parameters(
                self.names,
                node.scope,
                class.type_parameters.as_deref(),
            ),
            base: base.map_or(BaseClass::None, |base| BaseClass::Extends(base.value)),
            statics: self.statics(node),
            directive: None,
            pipe: None,
            ng_module: None,
            constructor: constructor_of(class, self.names.is_declaration_file),
            injected: Box::default(),
            injectable: None,
            is_abstract: class.r#abstract,
            is_injectable: false,
            is_compiled: false,
            has_invalid_constructor: false,
            is_undecorated: false,
            errors: Local::default(),
        }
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
                        StaticMember::Property(self.values.evaluate_property(value, node.scope))
                    }
                    StaticNode::Method(function, overloads) => {
                        let function = self.function(function, overloads, node.scope);
                        StaticMember::Method(Box::new(function))
                    }
                    StaticNode::Declared(_) | StaticNode::Accessor => StaticMember::Declared,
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
    if overloads > 1 && function.type_parameters.is_none() {
        return TransformParameter::Overloaded;
    }
    parameter_type(names, &function.type_parameters, &function.params, scope)
}

/// The type of the first parameter. A `this` is not one of them here.
pub fn parameter_type<'a>(
    names: &Names<'_, 'a>,
    type_parameters: &Option<ArenaBox<'a, TSTypeParameterDeclaration<'a>>>,
    parameters: &'a FormalParameters<'a>,
    scope: ScopeId,
) -> TransformParameter {
    if type_parameters.is_some() {
        return TransformParameter::Generic;
    }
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
