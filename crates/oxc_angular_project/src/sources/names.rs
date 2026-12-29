//! What the names in a file are bound to.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`, `src/ngtsc/reflection/src/typescript.ts`
//! (`getDeclarationOfIdentifier`, `getImportOfIdentifier`, `getMembersOfClass`), where TypeScript's
//! checker answers this.
//!
//! A name is looked up in the scopes around it, from the inside to the file, and then among the
//! imports. Most classes are at the top level, so the scopes of functions and blocks are only kept
//! around a class.

use std::cell::OnceCell;

use oxc_angular_compiler::component::metadata_reader::{is_library_global, skip_trivia};
use oxc_ast::AstKind;
use oxc_ast::ast::{
    ArrayExpression, ArrayExpressionElement, BindingPattern, Class, ClassElement,
    Declaration as DeclarationNode, ExportDefaultDeclarationKind, Expression, FormalParameters,
    Function, ImportDeclaration, ImportDeclarationSpecifier, MethodDefinitionKind,
    ModuleExportName, PropertyKey, Statement, TSEnumDeclaration, TSImportEqualsDeclaration,
    TSImportType, TSModuleReference, TSNamespaceDeclaration, TSNamespaceDeclarationBody,
    TSQualifiedName, TSType, TSTypeAnnotation, TSTypeName, TSTypeParameterDeclaration,
    TSTypeParameterInstantiation, VariableDeclarator,
};
use oxc_ast_visit::Visit;
use oxc_span::{GetSpan, Span};
use rustc_hash::FxHashMap;

use super::ambient::AmbientBlock;
use crate::parsed::ParsedFile;
use crate::record::{ImportBinding, Name, Root, SymbolRef};

/// The module of Angular's decorators.
pub(super) const CORE: &str = "@angular/core";

/// A scope, as its place in the scopes of [`Names`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ScopeId(u32);

impl ScopeId {
    /// The top level of the file, or of the block that the names are those of.
    pub const FILE: Self = Self(0);
}

/// The statements of a file, a namespace, a function or a block, with what they declare.
struct Scope<'a> {
    parent: Option<ScopeId>,
    statements: &'a [Statement<'a>],
    parameters: Option<&'a FormalParameters<'a>>,
    bindings: OnceCell<FxHashMap<&'a str, Declared<'a>>>,
}

/// What a scope declares by a name.
#[derive(Clone, Copy)]
pub struct Declared<'a> {
    /// The value. Of more than one it is the one that TypeScript takes (`valueDeclaration`): the
    /// first, but anything before a namespace.
    pub value: Option<Bound<'a>>,
    /// Whether it is a type, or the name of a namespace.
    pub is_type: bool,
}

/// The declaration of a value.
#[derive(Clone, Copy)]
pub enum Bound<'a> {
    /// A variable.
    Variable {
        /// The declaration, which can declare more names.
        declarator: &'a VariableDeclarator<'a>,
        /// Whether it is after a `declare`.
        is_declared: bool,
    },
    /// A class with a name, as its place in the classes of the file.
    Class(u32),
    /// A function.
    Function {
        /// The first declaration, which is the one that upstream looks at.
        first: &'a Function<'a>,
        /// The number of declarations without a body.
        overloads: u32,
    },
    /// An enum. Of an enum in parts, the first.
    Enum(&'a TSEnumDeclaration<'a>),
    /// A namespace. Of a namespace in parts, the first.
    Namespace(&'a TSNamespaceDeclaration<'a>),
    /// `import A = B.C`.
    Alias(&'a TSImportEqualsDeclaration<'a>),
    /// `export default expression` with the name `default`, or `export = expression` with the name
    /// `export=`. Not if the expression is a name: then the export is what that names.
    Expression(&'a Expression<'a>),
    /// `export default class {}`, with the name `default`. It has no name for ngtsc, which makes it
    /// no class.
    UnnamedClass(&'a Class<'a>),
}

/// What `import A = B.C` names.
pub enum AliasTarget<'a> {
    /// Something of the file, by its name in a scope.
    Name(ScopeId, &'a str),
    /// Something of another file.
    Symbol(SymbolRef),
}

/// How many aliases of aliases there can be in a name, which can also lead to itself.
pub const MAX_ALIASES: u32 = 100;

/// What a name means where it is used.
#[derive(Clone, Copy)]
pub enum Meaning<'a> {
    /// A declaration of the file, and its scope.
    Bound(ScopeId, Bound<'a>),
    /// What an import binds, as its place in the imports of the file.
    Import(u32),
    /// A parameter of a function around it.
    Parameter,
    /// Nothing that the file has.
    Unknown,
}

impl Meaning<'_> {
    /// The start of a [`SymbolRef`] for a name that other files decide.
    fn root(&self, name: &str) -> Option<Root> {
        match self {
            Self::Import(import) => Some(Root::Import(*import)),
            Self::Unknown => Some(unknown_root(name)).filter(Root::is_open),
            Self::Bound(..) | Self::Parameter => None,
        }
    }

    /// The same for a name with something after it.
    fn qualifier(&self, name: &str) -> Option<Root> {
        match self {
            Self::Unknown => Some(unknown_qualifier(name)).filter(Root::is_open),
            _ => self.root(name),
        }
    }
}

/// The namespace that a statement declares.
pub fn namespace_declaration<'s>(
    statement: &'s Statement<'_>,
) -> Option<&'s TSNamespaceDeclaration<'s>> {
    match statement {
        Statement::TSNamespaceDeclaration(namespace) => Some(namespace),
        Statement::ExportDeclaration(export) => match &export.declaration {
            DeclarationNode::TSNamespaceDeclaration(namespace) => Some(namespace),
            _ => None,
        },
        _ => None,
    }
}

/// What a name is that the file does not have. The libraries of TypeScript have the first
/// declarations of their names, whatever other files declare.
pub fn unknown_root(name: &str) -> Root {
    if name == "undefined" || name == "globalThis" || is_library_global(name) {
        Root::Global(Name::from(name))
    } else {
        Root::Ambient(Name::from(name))
    }
}

/// The same for a name with something after it: other files can add to a namespace of the libraries,
/// such as `Intl`.
pub fn unknown_qualifier(name: &str) -> Root {
    if name == "undefined" || name == "globalThis" {
        Root::Global(Name::from(name))
    } else {
        Root::Ambient(Name::from(name))
    }
}

/// A class with a name.
#[derive(Clone, Copy)]
pub struct ClassNode<'a> {
    /// The class.
    pub class: &'a Class<'a>,
    /// Where the token before it ends, in bytes (`node.pos`).
    pub full_start: u32,
    /// Where its first decorator or modifier starts, in bytes (`node.getStart()`).
    pub start: u32,
    /// The scope that it is declared in.
    pub scope: ScopeId,
}

/// The names of a file, or of a `declare module` or `declare global` in it: then the file is what
/// is around that, as far as it is not said otherwise.
pub struct Names<'f, 'a> {
    /// The file.
    pub file: &'f ParsedFile<'a>,
    /// The statements of its top level.
    pub body: &'a [Statement<'a>],
    /// The declaration of the block.
    pub block: Option<Span>,
    /// Whether it is a declaration file. A block is like one.
    pub is_declaration_file: bool,
    /// The specifiers of its imports and exports, each once.
    pub modules: Vec<Name>,
    /// See [`FileRecord::loaded_modules`](crate::record::FileRecord::loaded_modules).
    pub loaded_modules: Vec<u32>,
    /// What its import declarations bind.
    pub imports: Vec<ImportBinding>,
    /// Its classes with a name, in the order of the text.
    pub classes: Vec<ClassNode<'a>>,
    module_places: FxHashMap<&'a str, u32>,
    import_places: FxHashMap<&'a str, u32>,
    /// The imports without a name for `import("module").X` types, by their module.
    type_import_places: FxHashMap<&'a str, u32>,
    class_places: FxHashMap<u32, u32>,
    /// The first one is that of the file.
    scopes: Vec<Scope<'a>>,
    /// The scopes of the namespaces, by the byte where their block starts.
    namespaces: FxHashMap<u32, ScopeId>,
}

impl<'f, 'a> Names<'f, 'a> {
    /// Looks for the classes and imports of a file.
    ///
    /// # Panics
    /// If the file has more than 4 GB. The parser takes no text of that length.
    pub fn new(file: &'f ParsedFile<'a>, is_declaration_file: bool) -> Self {
        let mut collector = Collector::default();
        collector.visit_program(file.program);
        Self::collected(file, &file.program.body, is_declaration_file, collector, &[])
    }

    /// The names of a block of a file. What the file declares is none of them, but its imports are.
    ///
    /// # Panics
    /// Like [`Self::new`].
    pub fn of_block(file: &'f ParsedFile<'a>, block: &AmbientBlock<'a>) -> Self {
        let mut collector = Collector::default();
        let span = block.span;
        let body: &'a [Statement<'a>] = if let Some(block) = block.body {
            collector.visit_ts_module_block(block);
            &block.body
        } else {
            collector.open(&[], span.end);
            collector.scope();
            &[]
        };
        Self { block: Some(span), ..Self::collected(file, body, true, collector, &block.around) }
    }

    fn collected(
        file: &'f ParsedFile<'a>,
        body: &'a [Statement<'a>],
        is_declaration_file: bool,
        collector: Collector<'a>,
        around: &[&'a [Statement<'a>]],
    ) -> Self {
        let Collector { classes, scopes, namespaces, .. } = collector;
        let place = |index: usize| u32::try_from(index).expect("a file is shorter than 4 GB");
        let class_places = classes.iter().enumerate();
        let class_places = class_places.map(|(i, node)| (node.class.span.start, place(i)));
        let mut names = Self {
            file,
            body,
            block: None,
            is_declaration_file,
            modules: Vec::new(),
            loaded_modules: Vec::new(),
            imports: Vec::new(),
            class_places: class_places.collect(),
            classes,
            module_places: FxHashMap::default(),
            import_places: FxHashMap::default(),
            type_import_places: FxHashMap::default(),
            scopes,
            namespaces,
        };
        body.iter().for_each(|statement| names.read_import(statement));
        let own = names.imports.len();
        around.iter().copied().flatten().for_each(|statement| names.read_import(statement));
        names.imports[own..].iter_mut().for_each(|import| import.is_around = true);
        // In a source file no list of classes has such a type.
        let mut type_imports = TypeImports::default();
        if is_declaration_file && file.text.contains("import(") {
            body.iter().for_each(|statement| type_imports.visit_statement(statement));
        }
        for specifier in type_imports.0 {
            if !names.type_import_places.contains_key(specifier)
                && let Ok(place) = u32::try_from(names.imports.len())
            {
                names.type_import_places.insert(specifier, place);
                let module = names.add_module(Some(specifier));
                names.add_import("", module, None, true);
            }
        }
        names
    }

    fn read_import(&mut self, statement: &'a Statement<'a>) {
        match statement {
            Statement::ImportDeclaration(import) => {
                let module = self.add_module(import.source.value.as_str());
                if !is_type_only_import(import, self.file.text) {
                    self.loaded_modules.extend(module);
                }
                for specifier in import.specifiers.iter().flatten() {
                    let (local, imported, is_type_only) = match specifier {
                        ImportDeclarationSpecifier::ImportSpecifier(import) => {
                            (&import.local, Some(export_name(&import.imported)), {
                                import.import_kind.is_type()
                            })
                        }
                        ImportDeclarationSpecifier::ImportDefaultSpecifier(import) => {
                            (&import.local, Some(Name::from("default")), false)
                        }
                        ImportDeclarationSpecifier::ImportNamespaceSpecifier(import) => {
                            (&import.local, None, false)
                        }
                    };
                    let is_type_only = is_type_only || import.import_kind.is_type();
                    self.add_import(local.name.as_str(), module, imported, is_type_only);
                }
            }
            // Whether it is `export type` makes no difference to ngtsc.
            Statement::ExportFromDeclaration(export) => {
                let module = self.add_module(export.source.value.as_str());
                self.loaded_modules.extend(module);
            }
            Statement::ExportAllDeclaration(export) => {
                let module = self.add_module(export.source.value.as_str());
                self.loaded_modules.extend(module);
            }
            Statement::TSImportEqualsDeclaration(import) => self.read_require(import),
            Statement::ExportDeclaration(export) => {
                if let DeclarationNode::TSImportEqualsDeclaration(import) = &export.declaration {
                    self.read_require(import);
                }
            }
            _ => {}
        }
    }

    /// `import name = require('module')`.
    fn read_require(&mut self, import: &'a TSImportEqualsDeclaration<'a>) {
        if let TSModuleReference::ExternalModuleReference(reference) = &import.module_reference {
            let module = self.add_module(reference.expression.value.as_str());
            self.add_import(import.id.name.as_str(), module, None, import.import_kind.is_type());
        }
    }

    fn add_module(&mut self, specifier: Option<&'a str>) -> Option<u32> {
        let specifier = specifier?;
        let next = u32::try_from(self.modules.len()).ok()?;
        Some(*self.module_places.entry(specifier).or_insert_with(|| {
            self.modules.push(Name::from(specifier));
            next
        }))
    }

    fn add_import(
        &mut self,
        local: &'a str,
        module: Option<u32>,
        imported: Option<Name>,
        is_type_only: bool,
    ) {
        let (Some(module), Ok(place)) = (module, u32::try_from(self.imports.len())) else {
            return;
        };
        self.import_places.entry(local).or_insert(place);
        self.imports.push(ImportBinding {
            local: Name::from(local),
            module,
            imported,
            is_type_only,
            is_around: false,
        });
    }

    /// The place of a specifier in the modules of the file.
    pub fn module(&self, specifier: &str) -> Option<u32> {
        self.module_places.get(specifier).copied()
    }

    /// What an import binds, as its place in the imports of the file.
    pub fn import(&self, local: &str) -> Option<u32> {
        self.import_places.get(local).copied()
    }

    /// The import of an `import("module").X` type of a declaration file.
    pub fn type_import(&self, import: &TSImportType<'_>) -> Option<u32> {
        self.type_import_places.get(import.source.value.as_str()?).copied()
    }

    /// The module and the export of an import. The export is `None` for a namespace.
    pub fn imported(&self, import: u32) -> (&str, Option<&str>) {
        let import = &self.imports[import as usize];
        (&self.modules[import.module as usize], import.imported.as_deref())
    }

    /// The place of a class with a name in the classes of the file.
    pub fn class(&self, class: &Class<'_>) -> Option<u32> {
        self.class_places.get(&class.span.start).copied()
    }

    /// What a scope declares.
    pub fn bindings(&self, scope: ScopeId) -> &FxHashMap<&'a str, Declared<'a>> {
        let scope = &self.scopes[scope.0 as usize];
        scope.bindings.get_or_init(|| {
            let mut bindings = Bindings { names: self, bindings: FxHashMap::default() };
            for statement in scope.statements {
                bindings.add_statement(statement);
            }
            bindings.bindings
        })
    }

    /// The scopes around something in a scope up to that of the file, which is not one of them.
    pub fn blocks(&self, scope: ScopeId) -> Box<[u32]> {
        let parent = |scope: &ScopeId| self.scopes[scope.0 as usize].parent;
        let scopes = std::iter::successors(Some(scope), parent);
        scopes.filter(|scope| *scope != ScopeId::FILE).map(|scope| scope.0).collect()
    }

    /// The statements of a scope.
    pub fn statements(&self, scope: ScopeId) -> &'a [Statement<'a>] {
        self.scopes[scope.0 as usize].statements
    }

    /// The blocks of a namespace, which can have more than one.
    pub fn namespace_blocks(&self, scope: ScopeId, name: &str) -> Vec<ScopeId> {
        let declarations = self.statements(scope).iter().filter_map(namespace_declaration);
        let namespaces = declarations.filter(|namespace| namespace.id.name == name);
        namespaces.filter_map(|namespace| self.namespace_block(namespace)).collect()
    }

    /// The same for a name in the blocks of a namespace, each of which can have some.
    pub fn all_namespace_blocks(&self, scopes: &[ScopeId], name: &str) -> Vec<ScopeId> {
        scopes.iter().flat_map(|scope| self.namespace_blocks(*scope, name)).collect()
    }

    /// The blocks of the namespace that a name with its qualifiers is, if the file declares it.
    pub fn namespace(&self, name: &TSTypeName<'_>, scope: ScopeId) -> Option<Vec<ScopeId>> {
        self.namespace_at(name, scope, 0)
    }

    fn namespace_at(
        &self,
        name: &TSTypeName<'_>,
        scope: ScopeId,
        depth: u32,
    ) -> Option<Vec<ScopeId>> {
        match name {
            TSTypeName::IdentifierReference(id) => self.namespace_named(&id.name, scope, depth),
            TSTypeName::QualifiedName(entity) => {
                let blocks = self.namespace_at(&entity.left, scope, depth + 1)?;
                self.namespace_in_blocks(&entity.right.name, &blocks, depth)
            }
            TSTypeName::ThisExpression(_) => None,
        }
    }

    /// The blocks of a namespace that is a member of another one.
    fn namespace_in_blocks(
        &self,
        name: &str,
        blocks: &[ScopeId],
        depth: u32,
    ) -> Option<Vec<ScopeId>> {
        let blocks = blocks.iter().filter_map(|block| self.namespace_in(name, *block, depth));
        Some(blocks.flatten().collect::<Vec<_>>()).filter(|blocks| !blocks.is_empty())
    }

    fn namespace_named(&self, name: &str, scope: ScopeId, depth: u32) -> Option<Vec<ScopeId>> {
        let Meaning::Bound(scope, _) = self.value(scope, name) else { return None };
        self.namespace_in(name, scope, depth)
    }

    /// The same for a name that the scope declares itself.
    fn namespace_in(&self, name: &str, scope: ScopeId, depth: u32) -> Option<Vec<ScopeId>> {
        if depth > MAX_ALIASES {
            return None;
        }
        let blocks = match self.bindings(scope).get(name)?.value {
            Some(Bound::Alias(import)) => match &import.module_reference {
                TSModuleReference::IdentifierReference(id) => {
                    self.namespace_named(&id.name, scope, depth + 1)?
                }
                TSModuleReference::QualifiedName(entity) => {
                    let blocks = self.namespace_at(&entity.left, scope, depth + 1)?;
                    self.all_namespace_blocks(&blocks, &entity.right.name)
                }
                TSModuleReference::ExternalModuleReference(_) => return None,
            },
            _ => self.namespace_blocks(scope, name),
        };
        Some(blocks).filter(|blocks| !blocks.is_empty())
    }

    /// Where a name leads to that one of the blocks of a namespace declares or exports.
    pub fn member_of_namespace<'n>(
        &self,
        name: &'n str,
        blocks: &[ScopeId],
    ) -> Option<(ScopeId, &'n str)>
    where
        'a: 'n,
    {
        let has_value = |block: &ScopeId| {
            self.bindings(*block).get(name).is_some_and(|declared| declared.value.is_some())
        };
        let found = blocks.iter().copied().find(has_value).map(|block| (block, name));
        // The declaration files of Angular before 19.2 have `declare namespace i1 { export { A } }`
        // for the modules that they were made of.
        found.or_else(|| {
            blocks.iter().find_map(|&block| Some((block, self.exported_from(block, name)?)))
        })
    }

    /// What the last name of a path is in the namespaces that the other ones are.
    pub fn member<'n>(&self, path: &[&'n str]) -> Option<(ScopeId, &'n str)>
    where
        'a: 'n,
    {
        let [namespace, inner @ .., name] = path else { return None };
        let outer = self.namespace_in(namespace, ScopeId::FILE, 0)?;
        let mut inner = inner.iter();
        let blocks =
            inner.try_fold(outer, |blocks, name| self.namespace_in_blocks(name, &blocks, 0))?;
        self.member_of_namespace(name, &blocks)
    }

    /// What `import A = B.C` in a scope names (`getAliasedSymbol`).
    pub fn alias<'n>(
        &self,
        import: &'n TSImportEqualsDeclaration<'_>,
        scope: ScopeId,
    ) -> Option<AliasTarget<'n>>
    where
        'a: 'n,
    {
        self.alias_at(import, scope, 0)
    }

    fn is_namespace_or_enum(
        &self,
        name: &str,
        bound: Bound<'a>,
        scope: ScopeId,
        depth: u32,
    ) -> bool {
        match bound {
            Bound::Enum(_) | Bound::Namespace(_) => true,
            Bound::Alias(_) if depth > MAX_ALIASES => false,
            Bound::Alias(import) => match self.alias_at(import, scope, depth + 1) {
                Some(AliasTarget::Name(scope, name)) => {
                    let bound = self.bindings(scope).get(name).and_then(|declared| declared.value);
                    bound.is_some_and(|it| self.is_namespace_or_enum(name, it, scope, depth + 1))
                }
                Some(AliasTarget::Symbol(_)) => true,
                None => false,
            },
            _ => !self.namespace_blocks(scope, name).is_empty(),
        }
    }

    fn alias_at<'n>(
        &self,
        import: &'n TSImportEqualsDeclaration<'_>,
        scope: ScopeId,
        depth: u32,
    ) -> Option<AliasTarget<'n>>
    where
        'a: 'n,
    {
        match &import.module_reference {
            TSModuleReference::IdentifierReference(id) => {
                let name = id.name.as_str();
                // TypeScript only looks for an enum or namespace there.
                match self.value(scope, name) {
                    Meaning::Bound(scope, bound) => self
                        .is_namespace_or_enum(name, bound, scope, depth)
                        .then_some(AliasTarget::Name(scope, name)),
                    meaning => Some(AliasTarget::Symbol(SymbolRef::new(meaning.root(name)?))),
                }
            }
            TSModuleReference::QualifiedName(entity) => self.qualified(entity, scope),
            TSModuleReference::ExternalModuleReference(_) => None,
        }
    }

    /// What `B.C` in a scope names, if `B` is a namespace of the file or starts with an import or a
    /// name of another file. That need not have it.
    pub fn qualified<'n>(
        &self,
        entity: &'n TSQualifiedName<'_>,
        scope: ScopeId,
    ) -> Option<AliasTarget<'n>>
    where
        'a: 'n,
    {
        let name = entity.right.name.as_str();
        let blocks = self.namespace(&entity.left, scope).unwrap_or_default();
        if let Some((scope, name)) = self.member_of_namespace(name, &blocks) {
            return Some(AliasTarget::Name(scope, name));
        }
        let (root, mut path) = self.foreign_entity(&entity.left, scope, 0)?;
        path.push(Name::from(name));
        Some(AliasTarget::Symbol(SymbolRef { root, path: path.into_boxed_slice() }))
    }

    /// The import or the name of another file that a name with its qualifiers starts with, and what is
    /// read from it. Also a namespace of the file, since others can add something to that.
    fn foreign_entity(
        &self,
        name: &TSTypeName<'_>,
        scope: ScopeId,
        depth: u32,
    ) -> Option<(Root, Vec<Name>)> {
        if depth > MAX_ALIASES {
            return None;
        }
        let (left, right) = match name {
            TSTypeName::IdentifierReference(id) => match self.value(scope, &id.name) {
                Meaning::Bound(scope, Bound::Alias(import)) => match &import.module_reference {
                    TSModuleReference::IdentifierReference(id) => {
                        let root = self.value(scope, &id.name).qualifier(&id.name)?;
                        return Some((root, Vec::new()));
                    }
                    TSModuleReference::QualifiedName(entity) => {
                        (self.foreign_entity(&entity.left, scope, depth + 1)?, &entity.right)
                    }
                    TSModuleReference::ExternalModuleReference(_) => return None,
                },
                Meaning::Bound(ScopeId::FILE, _) => {
                    self.namespace_named(&id.name, ScopeId::FILE, depth)?;
                    return Some((Root::Declaration(Name::from(id.name.as_str())), Vec::new()));
                }
                meaning => return Some((meaning.qualifier(&id.name)?, Vec::new())),
            },
            TSTypeName::QualifiedName(entity) => {
                (self.foreign_entity(&entity.left, scope, depth + 1)?, &entity.right)
            }
            TSTypeName::ThisExpression(_) => return None,
        };
        let (root, mut path) = left;
        path.push(Name::from(right.name.as_str()));
        Some((root, path))
    }

    /// What `object.name` names for `export default object.name` (`getTargetOfAliasLikeExpression`), if
    /// a namespace of the file has it, or it starts with an import or a name of another file. That need
    /// not have it.
    pub fn entity<'n>(&self, object: &Expression<'_>, name: &'n str) -> Option<AliasTarget<'n>>
    where
        'a: 'n,
    {
        let blocks = self.namespace_of(object).unwrap_or_default();
        if let Some((scope, name)) = self.member_of_namespace(name, &blocks) {
            return Some(AliasTarget::Name(scope, name));
        }
        let mut path = vec![Name::from(name)];
        let mut object = object;
        while let Expression::StaticMemberExpression(member) = object {
            path.push(Name::from(member.property.name.as_str()));
            object = &member.object;
        }
        path.reverse();
        let Expression::Identifier(id) = object else { return None };
        let root = self.value(ScopeId::FILE, &id.name).qualifier(&id.name)?;
        Some(AliasTarget::Symbol(SymbolRef { root, path: path.into_boxed_slice() }))
    }

    /// The blocks of a namespace of the file that an expression names.
    fn namespace_of(&self, name: &Expression<'_>) -> Option<Vec<ScopeId>> {
        match name {
            Expression::Identifier(id) => self.namespace_named(&id.name, ScopeId::FILE, 0),
            Expression::StaticMemberExpression(member) => {
                let blocks = self.namespace_of(&member.object)?;
                self.namespace_in_blocks(&member.property.name, &blocks, 0)
            }
            _ => None,
        }
    }

    /// The name in a namespace of what `export { name }` in it exports.
    pub fn exported_from(&self, scope: ScopeId, name: &str) -> Option<&'a str> {
        self.statements(scope).iter().find_map(|statement| {
            let Statement::ExportNamedDeclaration(export) = statement else { return None };
            let mut specifiers = export.specifiers.iter();
            let specifier = specifiers.find(|it| local_name(&it.exported) == name)?;
            Some(local_name(&specifier.local))
        })
    }

    /// The block of a namespace; `None` for the outer one of `namespace A.B {}`.
    fn namespace_block(&self, namespace: &TSNamespaceDeclaration<'_>) -> Option<ScopeId> {
        match &namespace.body {
            TSNamespaceDeclarationBody::TSModuleBlock(block) => {
                self.namespaces.get(&block.span.start).copied()
            }
            TSNamespaceDeclarationBody::TSNamespaceDeclaration(_) => None,
        }
    }

    /// What a name means as a value.
    pub fn value(&self, scope: ScopeId, name: &str) -> Meaning<'a> {
        let mut next = Some(scope);
        while let Some(id) = next {
            if let Some(bound) = self.bindings(id).get(name).and_then(|declared| declared.value) {
                return Meaning::Bound(id, bound);
            }
            let scope = &self.scopes[id.0 as usize];
            if scope.parameters.is_some_and(|parameters| declares_parameter(parameters, name)) {
                return Meaning::Parameter;
            }
            next = scope.parent;
        }
        self.import(name).map_or(Meaning::Unknown, Meaning::Import)
    }

    /// Whether the file has a name, whatever that is.
    pub fn has(&self, scope: ScopeId, name: &str) -> bool {
        let parent = |scope: &ScopeId| self.scopes[scope.0 as usize].parent;
        let mut scopes = std::iter::successors(Some(scope), parent);
        scopes.any(|scope| self.bindings(scope).contains_key(name)) || self.import(name).is_some()
    }

    /// What the first name of a type is. Something that is declared in a function has no name for
    /// another file, like a global.
    pub fn type_root(&self, scope: ScopeId, name: &str) -> Root {
        let mut next = Some(scope);
        while let Some(id) = next {
            if let Some(declared) = self.bindings(id).get(name) {
                return match declared.value {
                    Some(Bound::Class(class)) => Root::Class(class),
                    _ if id == ScopeId::FILE => Root::Declaration(Name::from(name)),
                    _ => Root::Global(Name::from(name)),
                };
            }
            next = self.scopes[id.0 as usize].parent;
        }
        self.import(name).map_or_else(|| Root::Global(Name::from(name)), Root::Import)
    }

    /// Whether a name is an export of `@angular/core`: imported by it, or a member of the imported
    /// namespace (`getImportOfIdentifier`).
    pub fn is_core_type(&self, scope: ScopeId, name: &TSTypeName<'_>, export: &str) -> bool {
        match name {
            TSTypeName::IdentifierReference(id) => match self.type_root(scope, &id.name) {
                Root::Import(import) => self.imported(import) == (CORE, Some(export)),
                _ => false,
            },
            TSTypeName::QualifiedName(name) => match &name.left {
                TSTypeName::IdentifierReference(id) if name.right.name == export => {
                    match self.type_root(scope, &id.name) {
                        Root::Import(import) => self.imported(import) == (CORE, None),
                        _ => false,
                    }
                }
                _ => false,
            },
            TSTypeName::ThisExpression(_) => false,
        }
    }
}

/// Whether a name in the type of a function is that of one of its type parameters, which hide what
/// the file declares and imports.
pub(super) fn is_type_parameter(function: &Function<'_>, name: &TSTypeName<'_>) -> bool {
    let TSTypeName::IdentifierReference(id) = name else { return false };
    let parameters = function.type_parameters.iter().flat_map(|parameters| &parameters.params);
    parameters.into_iter().any(|parameter| parameter.name.name == id.name)
}

/// The end of the punctuation behind a node, with nothing but whitespace, comments and the
/// parentheses of the node between them.
pub(super) fn end_of_next(text: &str, node: Span, punctuation: char) -> Option<u32> {
    let mut start = node.end as usize;
    loop {
        start = skip_trivia(text, start);
        match text.get(start..)?.chars().next()? {
            next if next == punctuation => return u32::try_from(start + next.len_utf8()).ok(),
            ')' => start += 1,
            _ => return None,
        }
    }
}

/// The place of the hole that a list has at an index. For TypeScript it has no width and is right
/// behind the token before it.
pub(super) fn hole(text: &str, list: &ArrayExpression<'_>, index: usize) -> Span {
    let before = index.checked_sub(1).and_then(|index| list.elements.get(index));
    Span::empty(match before {
        None => list.span.start + 1,
        // That of a hole is the comma behind it here.
        Some(ArrayExpressionElement::Elision(hole)) => hole.span.end,
        Some(element) => {
            let element = element.span();
            end_of_next(text, element, ',').unwrap_or(element.end)
        }
    })
}

/// The parts of `a.b`, if that is a name for TypeScript (`isEntityNameExpression`).
pub(super) fn entity_name<'e, 'a>(
    expression: &'e Expression<'a>,
) -> Option<(&'e Expression<'a>, &'a str)> {
    let Expression::StaticMemberExpression(member) = expression else { return None };
    let mut root = &member.object;
    while let Expression::StaticMemberExpression(member) = root {
        root = &member.object;
    }
    matches!(root, Expression::Identifier(_))
        .then(|| (&member.object, member.property.name.as_str()))
}

/// The name of an export or import.
pub(super) fn export_name(name: &ModuleExportName<'_>) -> Name {
    Name::from(local_name(name))
}

/// The name of something of the file that is exported.
pub(super) fn local_name<'a>(name: &'a ModuleExportName<'a>) -> &'a str {
    match name {
        ModuleExportName::IdentifierName(name) => name.name.as_str(),
        ModuleExportName::IdentifierReference(name) => name.name.as_str(),
        ModuleExportName::StringLiteral(name) => name.value.as_str().unwrap_or_default(),
    }
}

/// Whether a function has a parameter of a name.
pub(super) fn declares_parameter(parameters: &FormalParameters<'_>, name: &str) -> bool {
    let rest = parameters.rest.iter().map(|rest| &rest.rest.argument);
    let patterns = parameters.items.iter().map(|parameter| &parameter.pattern).chain(rest);
    patterns.into_iter().any(|pattern| {
        pattern.any_binding_identifiers(&mut |identifier: &_| identifier.name == name)
    })
}

/// Collects what the statements of a scope declare.
struct Bindings<'n, 'f, 'a> {
    names: &'n Names<'f, 'a>,
    bindings: FxHashMap<&'a str, Declared<'a>>,
}

impl<'a> Bindings<'_, '_, 'a> {
    fn add_statement(&mut self, statement: &'a Statement<'a>) {
        match statement {
            Statement::ExportDeclaration(export) => self.add_declaration(&export.declaration),
            Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                ExportDefaultDeclarationKind::ClassDeclaration(class) => match &class.id {
                    Some(_) => self.add_class(class),
                    None => self.add_value("default", Bound::UnnamedClass(class)),
                },
                ExportDefaultDeclarationKind::FunctionDeclaration(function) => {
                    let name = function.id.as_ref().map_or("default", |id| id.name.as_str());
                    self.add_function(name, function);
                }
                ExportDefaultDeclarationKind::TSInterfaceDeclaration(interface) => {
                    self.add_type(interface.id.name.as_str());
                }
                declaration => {
                    if let Some(expression) = declaration.as_expression() {
                        self.add_expression("default", expression);
                    }
                }
            },
            Statement::TSExportAssignment(export) => {
                self.add_expression("export=", &export.expression);
            }
            _ => {
                if let Some(declaration) = statement.as_declaration() {
                    self.add_declaration(declaration);
                }
            }
        }
    }

    fn add_declaration(&mut self, declaration: &'a DeclarationNode<'a>) {
        match declaration {
            DeclarationNode::VariableDeclaration(variable) => {
                for declarator in &variable.declarations {
                    let bound = Bound::Variable { declarator, is_declared: variable.declare };
                    add_names(&declarator.id, &mut |name| self.add_value(name, bound));
                }
            }
            DeclarationNode::FunctionDeclaration(function) => {
                if let Some(id) = &function.id {
                    self.add_function(id.name.as_str(), function);
                }
            }
            DeclarationNode::ClassDeclaration(class) => self.add_class(class),
            DeclarationNode::TSTypeAliasDeclaration(alias) => {
                self.add_type(alias.id.name.as_str());
            }
            DeclarationNode::TSInterfaceDeclaration(interface) => {
                self.add_type(interface.id.name.as_str());
            }
            DeclarationNode::TSEnumDeclaration(declaration) => {
                let name = declaration.id.name.as_str();
                self.add_value(name, Bound::Enum(declaration));
                self.add_type(name);
            }
            DeclarationNode::TSNamespaceDeclaration(namespace) => {
                let name = namespace.id.name.as_str();
                self.add_type(name);
                if has_values(namespace) {
                    self.add_value(name, Bound::Namespace(namespace));
                }
            }
            DeclarationNode::TSImportEqualsDeclaration(import) => {
                let is_alias = !matches!(
                    import.module_reference,
                    TSModuleReference::ExternalModuleReference(_)
                );
                if is_alias {
                    let name = import.id.name.as_str();
                    self.add_value(name, Bound::Alias(import));
                    self.add_type(name);
                }
            }
            DeclarationNode::TSExternalModuleDeclaration(_)
            | DeclarationNode::TSGlobalDeclaration(_) => {}
        }
    }

    fn add_class(&mut self, class: &'a Class<'a>) {
        if let (Some(id), Some(place)) = (&class.id, self.names.class(class)) {
            self.add_value(id.name.as_str(), Bound::Class(place));
            self.add_type(id.name.as_str());
        }
    }

    fn add_expression(&mut self, name: &'static str, expression: &'a Expression<'a>) {
        if !matches!(expression, Expression::Identifier(_)) {
            self.add_value(name, Bound::Expression(expression));
        }
    }

    fn add_function(&mut self, name: &'a str, function: &'a Function<'a>) {
        let declared = self.entry(name);
        let is_overload = u32::from(function.body.is_none());
        if let Some(Bound::Function { overloads, .. }) = &mut declared.value {
            *overloads += is_overload;
        } else {
            let bound = Bound::Function { first: function, overloads: is_overload };
            self.add_value(name, bound);
        }
    }

    fn entry(&mut self, name: &'a str) -> &mut Declared<'a> {
        self.bindings.entry(name).or_insert(Declared { value: None, is_type: false })
    }

    fn add_value(&mut self, name: &'a str, bound: Bound<'a>) {
        let declared = self.entry(name);
        if matches!(declared.value, None | Some(Bound::Namespace(_))) {
            let is_namespace = matches!(bound, Bound::Namespace(_));
            if declared.value.is_none() || !is_namespace {
                declared.value = Some(bound);
            }
        }
    }

    fn add_type(&mut self, name: &'a str) {
        self.entry(name).is_type = true;
    }
}

/// Calls a function with each name that a pattern binds.
pub(super) fn add_names<'a>(pattern: &'a BindingPattern<'a>, add: &mut impl FnMut(&'a str)) {
    match pattern {
        BindingPattern::BindingIdentifier(id) => add(id.name.as_str()),
        BindingPattern::ObjectPattern(object) => {
            for property in &object.properties {
                add_names(&property.value, add);
            }
            if let Some(rest) = &object.rest {
                add_names(&rest.argument, add);
            }
        }
        BindingPattern::ArrayPattern(array) => {
            for element in array.elements.iter().filter_map(|element| element.as_binding_pattern())
            {
                add_names(element, add);
            }
            if let Some(rest) = &array.rest {
                add_names(&rest.argument, add);
            }
        }
        BindingPattern::AssignmentPattern(assignment) => add_names(&assignment.left, add),
    }
}

/// A step from the value of a pattern to that of a name in it (`ts.BindingElement`).
pub(super) struct BindingElement<'a> {
    /// What it takes of the value. `None` if that is not looked at.
    pub key: Option<ElementKey<'a>>,
    pub span: Span,
}

/// Which part of a value an element of a pattern takes.
pub(super) enum ElementKey<'a> {
    Name(&'a str),
    Index(usize),
}

/// The steps to a name in a pattern. There are none if it is the name itself, or does not have it.
///
/// Upstream looks neither at the default of an element nor at the `...` before it.
pub(super) fn path_to_binding<'a>(
    pattern: &'a BindingPattern<'a>,
    name: &str,
) -> Vec<BindingElement<'a>> {
    let mut path = Vec::new();
    let mut next = Some(pattern);
    while let Some(pattern) = next.take() {
        let has_name = |pattern: &BindingPattern<'_>| {
            pattern.any_binding_identifiers(&mut |id| id.name == name)
        };
        let (key, span, inner) = match pattern {
            BindingPattern::BindingIdentifier(_) => break,
            BindingPattern::AssignmentPattern(assignment) => {
                next = Some(&assignment.left);
                continue;
            }
            BindingPattern::ObjectPattern(object) => {
                let property = object.properties.iter().find(|it| has_name(&it.value));
                if let Some(property) = property {
                    let key = match &property.key {
                        PropertyKey::StaticIdentifier(key) => {
                            Some(ElementKey::Name(key.name.as_str()))
                        }
                        _ => None,
                    };
                    (key, property.span, &property.value)
                } else if let Some(rest) = &object.rest {
                    let key = match &rest.argument {
                        BindingPattern::BindingIdentifier(id) => {
                            Some(ElementKey::Name(id.name.as_str()))
                        }
                        _ => None,
                    };
                    (key, rest.span, &rest.argument)
                } else {
                    break;
                }
            }
            BindingPattern::ArrayPattern(array) => {
                let mut elements = array
                    .elements
                    .iter()
                    .enumerate()
                    .filter_map(|(index, it)| Some((index, it.as_binding_pattern()?)));
                if let Some((index, element)) = elements.find(|(_, element)| has_name(element)) {
                    (Some(ElementKey::Index(index)), element.span(), element)
                } else if let Some(rest) = &array.rest {
                    (Some(ElementKey::Index(array.elements.len())), rest.span, &rest.argument)
                } else {
                    break;
                }
            }
        };
        path.push(BindingElement { key, span });
        next = Some(inner);
    }
    path
}

/// Whether ngtsc takes an import for one of types only (`isTypeOnlyImportClause`): if it is one, and
/// if none of the names in braces is that of a value, also with a default import before them.
fn is_type_only_import(import: &ImportDeclaration<'_>, text: &str) -> bool {
    let Some(specifiers) = &import.specifiers else { return false };
    let mut has_names = false;
    for specifier in specifiers {
        if let ImportDeclarationSpecifier::ImportSpecifier(name) = specifier {
            if !name.import_kind.is_type() && !import.import_kind.is_type() {
                return false;
            }
            has_names = true;
        }
    }
    let has_no_name = || match specifiers.as_slice() {
        [] => true,
        // `import value, {} from` has the same specifiers as `import value from`.
        [ImportDeclarationSpecifier::ImportDefaultSpecifier(value)] => {
            let rest = text.get(value.span.end as usize..import.source.span.start as usize);
            rest.is_some_and(|rest| rest.trim_start().starts_with(','))
        }
        _ => false,
    };
    import.import_kind.is_type() || has_names || has_no_name()
}

/// Whether a namespace has a value (`getModuleInstanceState`). One that only has types is none.
fn has_values(namespace: &TSNamespaceDeclaration<'_>) -> bool {
    let is_value = |declaration: &DeclarationNode<'_>| match declaration {
        DeclarationNode::TSInterfaceDeclaration(_) | DeclarationNode::TSTypeAliasDeclaration(_) => {
            false
        }
        DeclarationNode::TSNamespaceDeclaration(namespace) => has_values(namespace),
        _ => true,
    };
    match &namespace.body {
        TSNamespaceDeclarationBody::TSNamespaceDeclaration(namespace) => has_values(namespace),
        TSNamespaceDeclarationBody::TSModuleBlock(block) => {
            block.body.iter().any(|statement| match statement {
                Statement::ExportDeclaration(export) => is_value(&export.declaration),
                // Whether the names are only those of types is not looked at.
                Statement::ExportNamedDeclaration(export) => !export.specifiers.is_empty(),
                _ => statement.as_declaration().is_none_or(is_value),
            })
        }
    }
}

/// A list of statements that is being visited.
struct Open<'a> {
    statements: &'a [Statement<'a>],
    /// Where the first statement can start: after a `{`.
    start: u32,
    parameters: Option<&'a FormalParameters<'a>>,
    scope: Option<ScopeId>,
}

/// Finds the classes with a name.
#[derive(Default)]
struct Collector<'a> {
    classes: Vec<ClassNode<'a>>,
    scopes: Vec<Scope<'a>>,
    namespaces: FxHashMap<u32, ScopeId>,
    open: Vec<Open<'a>>,
}

impl<'a> Collector<'a> {
    fn open(&mut self, statements: &'a [Statement<'a>], start: u32) {
        self.open.push(Open { statements, start, parameters: None, scope: None });
    }

    /// The scope of the innermost list, which is kept from now on.
    fn scope(&mut self) -> ScopeId {
        let mut parent = None;
        for open in &mut self.open {
            let scope = *open.scope.get_or_insert_with(|| {
                let id = u32::try_from(self.scopes.len()).expect("a file is shorter than 4 GB");
                self.scopes.push(Scope {
                    parent,
                    statements: open.statements,
                    parameters: open.parameters,
                    bindings: OnceCell::new(),
                });
                ScopeId(id)
            });
            parent = Some(scope);
        }
        parent.unwrap_or(ScopeId::FILE)
    }

    fn add_class(&mut self, class: &'a Class<'a>) {
        if class.id.is_none() || !class.is_declaration() {
            return;
        }
        let scope = self.scope();
        let Some(open) = self.open.last() else { return };
        let at = open.statements.partition_point(|s| s.span().end < class.span.end);
        let before = at.checked_sub(1).map(|before| open.statements[before].span().end);
        let statement = open.statements.get(at).map(GetSpan::span);
        let decorator = class.decorators.first().map(|decorator| decorator.span);
        let starts = [Some(class.span), statement, decorator].into_iter().flatten();
        self.classes.push(ClassNode {
            class,
            full_start: before.unwrap_or(open.start),
            start: starts.map(|span| span.start).min().unwrap_or(class.span.start),
            scope,
        });
    }
}

/// The modules of the `import("module").X` types of a file.
#[derive(Default)]
struct TypeImports<'a>(Vec<&'a str>);

impl<'a> Visit<'a> for TypeImports<'a> {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        if let AstKind::TSImportType(import) = kind {
            self.0.extend(import.source.value.as_str());
        }
    }
}

impl<'a> Visit<'a> for Collector<'a> {
    fn enter_node(&mut self, kind: AstKind<'a>) {
        let after = |start: u32, directives: &[oxc_ast::ast::Directive<'a>]| {
            directives.last().map_or(start, |directive| directive.span.end)
        };
        match kind {
            AstKind::Program(program) => {
                self.open(&program.body, after(0, &program.directives));
                self.scope();
            }
            AstKind::Function(function) => {
                self.open(&[], 0);
                self.parameters(&function.params);
            }
            AstKind::ArrowFunctionExpression(function) => {
                self.open(&[], 0);
                self.parameters(&function.params);
            }
            AstKind::FunctionBody(body) => {
                self.open(&body.statements, after(body.span.start + 1, &body.directives));
            }
            AstKind::BlockStatement(block) => self.open(&block.body, block.span.start + 1),
            AstKind::SwitchCase(case) => {
                // The statements start after the `:`, which has no place of its own.
                let start = case.consequent.first().map_or(case.span.end, |s| s.span().start);
                self.open(&case.consequent, start);
            }
            AstKind::TSModuleBlock(block) => {
                self.open(&block.body, after(block.span.start + 1, &block.directives));
                let scope = self.scope();
                self.namespaces.insert(block.span.start, scope);
            }
            AstKind::Class(class) => self.add_class(class),
            _ => {}
        }
    }

    fn leave_node(&mut self, kind: AstKind<'a>) {
        if matches!(
            kind,
            AstKind::Program(_)
                | AstKind::Function(_)
                | AstKind::ArrowFunctionExpression(_)
                | AstKind::FunctionBody(_)
                | AstKind::BlockStatement(_)
                | AstKind::SwitchCase(_)
                | AstKind::TSModuleBlock(_)
        ) {
            self.open.pop();
        }
    }

    // No type has a class.
    fn visit_ts_type(&mut self, _: &TSType<'a>) {}
    fn visit_ts_type_annotation(&mut self, _: &TSTypeAnnotation<'a>) {}
    fn visit_ts_type_parameter_declaration(&mut self, _: &TSTypeParameterDeclaration<'a>) {}
    fn visit_ts_type_parameter_instantiation(&mut self, _: &TSTypeParameterInstantiation<'a>) {}
}

impl<'a> Collector<'a> {
    fn parameters(&mut self, parameters: &'a FormalParameters<'a>) {
        if let Some(open) = self.open.last_mut() {
            open.parameters = Some(parameters);
        }
    }
}

/// A static member of a class.
#[derive(Clone, Copy)]
pub enum StaticNode<'a> {
    /// A property with a value.
    Value(&'a Expression<'a>),
    /// A property without a value, with its type.
    Declared(Option<&'a TSType<'a>>),
    /// A method, and the number of its declarations without a body.
    Method(&'a Function<'a>, u32),
    /// A getter or setter.
    Accessor,
}

/// The static members of a class with their names, each name once: of the declarations of a method
/// the first.
pub fn static_members<'a>(class: &'a Class<'a>) -> Vec<(&'a str, StaticNode<'a>)> {
    let mut members: Vec<(&'a str, StaticNode<'a>)> = Vec::new();
    for element in &class.body.body {
        let (key, node) = match element {
            ClassElement::PropertyDefinition(member) if member.r#static => {
                (&member.key, property(member.value.as_ref(), member.type_annotation.as_deref()))
            }
            ClassElement::AccessorProperty(member) if member.r#static => {
                (&member.key, property(member.value.as_ref(), member.type_annotation.as_deref()))
            }
            ClassElement::MethodDefinition(member) if member.r#static => {
                let node = if member.kind == MethodDefinitionKind::Method {
                    StaticNode::Method(&member.value, u32::from(member.value.body.is_none()))
                } else {
                    StaticNode::Accessor
                };
                (&member.key, node)
            }
            _ => continue,
        };
        let Some(name) = static_key(key) else { continue };
        match members.iter_mut().find(|(known, _)| *known == name) {
            Some((_, StaticNode::Method(_, overloads))) => {
                if let StaticNode::Method(_, more) = node {
                    *overloads += more;
                }
            }
            Some(_) => {}
            None => members.push((name, node)),
        }
    }
    members
}

fn property<'a>(
    value: Option<&'a Expression<'a>>,
    annotation: Option<&'a TSTypeAnnotation<'a>>,
) -> StaticNode<'a> {
    value.map_or_else(
        || StaticNode::Declared(annotation.map(|annotation| &annotation.type_annotation)),
        StaticNode::Value,
    )
}

/// The name of a member that is written as an identifier or a string. Upstream knows no member by
/// another one (`reflectClassMember`).
pub(super) fn static_key<'a>(key: &'a PropertyKey<'a>) -> Option<&'a str> {
    match key {
        PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
        PropertyKey::StaticStringLiteral(literal) => literal.value.as_str(),
        _ => None,
    }
}
