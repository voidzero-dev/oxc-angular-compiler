//! What the project knows of a file: the record that is made once from its text and kept.
//!
//! **One pass, one file.** A record is a function of the text of one file and the options, so
//! files are read in any order and on any thread, and a file is read again only when it changes.
//! What another file decides is left open in it: a class is named by the import it comes from
//! ([`SymbolRef`]), and a list such as `imports` is a [`Value`] with such names. The registry
//! follows them ([`crate::registry`]). A declaration file has the same record as a source file.
//!
//! **No syntax tree.** The tree is dropped with the arena it is in. What is written into a check
//! file later is here as text: types ([`TypeText`]) and host bindings ([`HostBindings`]). The text
//! of the file is not kept either. Only the block of an inline template or of a host binding and
//! an inline type constructor need it, and the caller has it or reads it again.
//!
//! **Positions.** A [`SourceRange`] is in UTF-16 units, which upstream counts in, and a
//! [`Span`](oxc_span::Span) in bytes, which the text is sliced by.
//!
//! **Equality.** Two records are equal if no other file can tell them apart. So all positions are
//! in a [`Local`], and so is what only the check file of the class itself needs: a `Local` is
//! equal to any other. An update compares the old record of a file with the new one, and leaves the
//! other files alone if they are equal. Think of this for each field that is added.
//!
//! **Order.** All lists have the order of upstream's, which is that of the source text. Names that
//! are looked up are sorted ([`FileRecord::declaration`]); there is no hash map in a record.

mod class;
mod directive;
mod types;
mod value;

use oxc_angular_binder::offsets::SourceRange;
use oxc_str::CompactStr;

pub use class::{
    BaseClass, ClassError, ClassPlace, ClassRecord, Constructor, InjectableRecord, InjectedType,
    NgModuleRecord, PipeRecord, RelatedError, StaticMember, WrongValue,
};
pub use directive::{
    AnimationTriggerNames, ComponentRecord, DeferredImports, DirectiveRecord, GuardKind,
    HostBindingMember, HostBindings, HostListenerMember, HostLiteralBinding, HostNode,
    HostNodeKind, InheritedMembers, InputRecord, InputTransform, Interpolation, KeptImport,
    NgContentSelectors, OutputRecord, StyleSource, TemplateGuard, TemplateSource,
    TransformFunction,
};
pub use types::{FunctionRecord, TransformParameter, TypeHole, TypeParameter, TypeText};
pub use value::{
    EnumValue, Expression, Foreign, ForeignFile, FunctionExpression, Open, OwningModule, Parameter,
    Property, Referenced, Returned, Root, SymbolRef, Text, Value,
};

/// A name or a short text that a record owns. Up to 24 bytes are stored in place.
pub type Name = CompactStr;

/// What does not make two records different: a position, or what other files do not depend on.
///
/// It is equal to every other `Local`; see the module's documentation.
#[derive(Clone, Copy, Debug, Default)]
pub struct Local<T>(pub T);

impl<T> PartialEq for Local<T> {
    fn eq(&self, _: &Self) -> bool {
        true
    }
}

/// Where something is written in its file.
pub type Place = Local<SourceRange>;

impl<T> Eq for Local<T> {}

impl Place {
    /// From the first UTF-16 unit to the one after the last.
    pub fn new(start: u32, end: u32) -> Self {
        Self(SourceRange { start, end })
    }
}

/// A file.
#[derive(Clone, Debug, PartialEq)]
pub enum FileContent {
    /// A source file, a declaration file or a JSON file.
    Module(Box<FileRecord>),
    /// A template in a file of its own.
    Template(TemplateRecord),
}

/// What other files know of a template: a project has it for `templateUrl` too.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TemplateRecord {
    /// The `select` of each `<ng-content>`, and `*` for one without.
    pub ng_content_selectors: Box<[Name]>,
    /// The names that it uses, if it is selectorless
    /// ([`ComponentRecord::local_referenced_symbols`]).
    pub local_referenced_symbols: Option<Box<[Name]>>,
    /// Whether an element has `animate.enter` or `animate.leave`. A component with `animations`
    /// cannot use them.
    pub has_animations: bool,
    /// The stylesheets that it links (`ParsedTemplateWithSource.styleUrls`).
    pub style_urls: Box<[Name]>,
}

/// A source file, a declaration file or a JSON file. Also a `declare module` or `declare global` in
/// one, which has names and exports like a file.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct FileRecord {
    /// Whether it is a declaration file.
    pub is_declaration_file: bool,
    /// The whole file, if it is a JSON file. Its declarations are the properties.
    pub json: Option<Place>,
    /// Whether it has an import or export. The names of a file without one are global.
    pub is_module: bool,
    /// Whether its default export is all of it for those that import it
    /// (`canHaveSyntheticDefault`).
    pub is_own_default: bool,
    /// Whether it is a `declare module 'name';` without a block. Whatever is imported from it is all
    /// of it.
    pub is_shorthand: bool,
    /// The specifiers of the import and export declarations, each once. They are resolved when
    /// one is first needed ([`Project::module`](crate::project::Project::module)).
    pub modules: Box<[Name]>,
    /// Those of `modules` that ngtsc takes for loaded when the file runs (`ImportGraph.importsOf`),
    /// in the order of the text. One can be there more than once.
    pub loaded_modules: Box<[u32]>,
    /// What the import declarations bind.
    pub imports: Box<[ImportBinding]>,
    /// The exports, but for the `export *`.
    pub exports: Box<[Export]>,
    /// The modules of the `export * from`, as places in `modules`.
    pub star_exports: Box<[u32]>,
    /// What the file declares at its top level, sorted by name. A name has one entry: that of its
    /// value, if it is a value and a type. The namespace that belongs to something else with its name
    /// has one of its own, see [`merged_namespace`].
    pub declarations: Box<[Declaration]>,
    /// The classes with a name, also those that are not at the top level, in the order of the
    /// text. Also those without a decorator: they are base classes, and get listed where they do
    /// not belong.
    pub classes: Box<[ClassRecord]>,
    /// What says that a source file has a record of nothing, because the parser cannot read it.
    pub fatal_error: Option<Box<ClassError>>,
}

impl FileRecord {
    /// What a name of the top level is.
    pub fn declaration(&self, name: &str) -> Option<&Declaration> {
        let index = self.declarations.binary_search_by(|known| known.name.as_str().cmp(name)).ok();
        index.map(|index| &self.declarations[index])
    }

    /// Whether a name is one of the file, and not a global.
    pub fn binds(&self, name: &str) -> bool {
        self.declaration(name).is_some() || self.imports.iter().any(|import| import.local == name)
    }

    /// The class of a name at the top level, as its place in `classes`.
    pub fn class_named(&self, name: &str) -> Option<u32> {
        match self.declaration(name)?.kind {
            DeclarationKind::Class(index) => Some(index),
            _ => None,
        }
    }
}

/// A name that an import declaration binds.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ImportBinding {
    /// The name in this file. Empty for the module of an `import("module").X` type, which is
    /// here as well in a declaration file.
    pub local: Name,
    /// The module, as its place in [`FileRecord::modules`].
    pub module: u32,
    /// The export that it is, `default` for a default import; `None` for a namespace.
    pub imported: Option<Name>,
    /// Whether it is `import type` or `import { type X }`.
    pub is_type_only: bool,
    /// Whether it is in the file around a `declare module`, not in that. What the module exports comes
    /// before it.
    pub is_around: bool,
}

/// An export with a name.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Export {
    /// The name for other files: `default`, or `export=` for `export = X`.
    pub name: Name,
    /// What it is.
    pub target: ExportTarget,
    /// Whether the declaration itself has the `export`, as in `export class A`, and there is no
    /// `export { A }` or `export default A`. In a `declare module`, TypeScript finds only these by the
    /// name that they have in the file.
    pub is_declaration: bool,
}

/// What an export is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportTarget {
    /// A name of this file: something it declares, or that an import binds.
    Local(Name),
    /// An export of another module: `export { name } from`.
    From {
        /// The module, as its place in [`FileRecord::modules`].
        module: u32,
        /// The name there.
        name: Name,
    },
    /// All exports of another module: `export * as x from`.
    Namespace {
        /// The module, as its place in [`FileRecord::modules`].
        module: u32,
    },
    /// This file as a whole: the default export of a JSON file.
    File,
}

/// The name that the record has for the namespace of a class, function or enum, which TypeScript
/// merges with that: no declaration has a name with a dot.
pub fn merged_namespace(name: &str) -> Name {
    Name::from(format!("{name}."))
}

/// Something declared at the top level of a file or of a namespace.
#[derive(Clone, Debug, PartialEq)]
pub struct Declaration {
    /// Its name.
    pub name: Name,
    /// What it is.
    pub kind: DeclarationKind,
}

/// What a declaration is, as far as metadata or a check file can refer to it.
#[derive(Clone, Debug, PartialEq)]
pub enum DeclarationKind {
    /// A class, as its place in [`FileRecord::classes`].
    Class(u32),
    /// A variable. In a declaration file, the value that its type stands for.
    Variable(Value),
    /// An enum, with the values of its members.
    Enum(Box<[(Name, Value)]>),
    /// A function.
    Function(Box<FunctionRecord>),
    /// An interface or a type alias.
    Type,
    /// A namespace, with what it exports, sorted by name.
    Namespace(Box<[Declaration]>),
    /// A property of a JSON file, and where it is.
    Property(Place),
    /// What `export default a.b` names, unless a namespace of this file has it.
    Entity(Box<Entity>),
}

/// `a.b` after `export default` or `export =`. For TypeScript that is a name and no expression, so
/// the export is what declares it (`getTargetOfAliasLikeExpression`): `b` itself, and not its value.
#[derive(Clone, Debug, PartialEq)]
pub struct Entity {
    /// The name, if it starts with an import. It can be that of a declaration of another file.
    pub symbol: Option<SymbolRef>,
    /// The value of `a`.
    pub object: Value,
    /// `b`
    pub name: Name,
}
