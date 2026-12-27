//! What the names of a file lead to, through imports and re-exports.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`, `src/ngtsc/reflection/src/typescript.ts`
//! (`getExportsOfModule`, `getDeclarationOfIdentifier`), where TypeScript's checker answers this,
//! and the module context of `partial_evaluator/src/interpreter.ts` (`joinModuleContext`).
//!
//! # How the exports of a file are found
//!
//! ```text
//! index.ts    export { A as B } from './a'      the own exports come first,
//!             export * from './b'               then those of each `export *` in order;
//!             export * from './c'               the first one with a name has it
//! ```
//!
//! The map of a file is made from those of the files it re-exports, each of which is made once.
//! Files that re-export all of each other are the exception: what TypeScript finds in such a cycle
//! depends on where it starts. A map that was made in one is therefore only used for its own file
//! ([`ExportMap::is_in_cycle`]).
//!
//! # What all of a file is
//!
//! `ns` of `import * as ns` and of `export * as ns` is not always a module:
//!
//! | the file                                    | `ns`, and a constant that has it   | `ns.x`       |
//! | ------------------------------------------- | ---------------------------------- | ------------ |
//! | has imports or exports                      | its exports                        | the export   |
//! | has an `export = X`                         | what `X` is                        | a member of it |
//! | is a JSON file                              | dynamic, with the file as reason   | dynamic      |
//! | is no module, not there, or without types   | dynamic; nothing in an `export`    | dynamic      |
//!
//! `import name from` gets the same from a CommonJS module, even if that has a `default`, and from a
//! declaration file without a `default`, unless one of them has a `__esModule`
//! ([`FileRecord::is_own_default`]). `ns.default` is only what a file exports by that name.
//!
//! A `declare module` has exports like a file, and all of it is a declaration without a name: dynamic
//! where something is read from it. One without a block (`declare module 'name';`) is also that for
//! each name that is imported from it.

use rustc_hash::{FxHashMap, FxHashSet};

use super::Project;
use super::ambient::{Found, gives_way, is_namespace, is_value};
use crate::ids::{ClassId, FileId};
use crate::record::{
    Declaration, DeclarationKind, ExportTarget, FileRecord, Name, OwningModule, Root, StaticMember,
    SymbolRef, merged_namespace,
};
use crate::reference::Owner;

/// The name of the export of a file with `export = X`.
const EXPORT_EQUALS: &str = "export=";

/// The exports of a file by their name, also those of its `export * from`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct ExportMap {
    /// What each name is.
    pub by_name: FxHashMap<Name, ExportedSymbol>,
    /// The name that a declaration is imported by, by its file and its name there
    /// (`AbsoluteModuleStrategy.enumerateExportsOfModule`): its own name if it is exported by it,
    /// and otherwise the last.
    pub names: FxHashMap<(FileId, Name), Name>,
    /// The names in the order of upstream's map: those of the file, then those of each `export *`.
    order: Vec<Name>,
    /// The names of the exports that lead nowhere. An `export *` after them does not give them a
    /// meaning.
    dangling: FxHashSet<Name>,
    /// Whether the file is reached again by its `export * from`.
    is_in_cycle: bool,
}

/// What an export is, after all re-exports.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ExportedSymbol {
    /// Something that a file declares at its top level.
    Declaration {
        /// The file.
        file: FileId,
        /// The name there.
        name: Name,
    },
    /// All exports of a file.
    Namespace(FileId),
    /// `export default NAME` of a name that a library of TypeScript declares.
    Global {
        /// The file with the export.
        file: FileId,
        /// The name.
        name: Name,
    },
}

/// What a [`SymbolRef`] leads to.
#[derive(Clone, Copy, Debug)]
pub struct Symbol<'p> {
    /// The file that declares it.
    pub file: FileId,
    /// What it is.
    pub kind: SymbolKind<'p>,
    /// The module by which the file that names it knows it (`viaModule`).
    pub owner: Owner<'p>,
}

/// The kinds of a [`Symbol`].
#[derive(Clone, Copy, Debug)]
pub enum SymbolKind<'p> {
    /// A class.
    Class(ClassId),
    /// Something else at the top level of the file.
    Declaration(&'p Declaration),
    /// A static member of a class.
    Member(ClassId, &'p StaticMember),
    /// The file itself: `ns` of `import * as ns`. It can be a JSON file, of which ngtsc knows no
    /// exports then. It can also be a [block](Project::is_block), which ngtsc only knows as a
    /// declaration.
    Module,
    /// A name that no file of the project declares.
    Global(&'p str),
}

/// What a member of a symbol is.
enum Member<'p> {
    /// There is no such member.
    None,
    /// Only the value of the symbol says it.
    Value,
    /// A declaration, and the others that TypeScript merges with it.
    Symbol(Symbol<'p>, Vec<Symbol<'p>>),
}

/// What a file has by a name.
enum Export {
    /// It has no such export.
    None,
    /// An export that leads nowhere.
    Dangling,
    /// An export of this.
    Symbol(ExportedSymbol),
}

impl ExportMap {
    /// The name by which to import a declaration of a file, if this one exports it.
    pub fn name_of(&self, file: FileId, name: &str) -> Option<&str> {
        self.names.get(&(file, Name::from(name))).map(Name::as_str)
    }

    /// Adds an export unless the name is taken.
    fn add(&mut self, name: &Name, symbol: ExportedSymbol) {
        if self.by_name.contains_key(name) || self.dangling.contains(name) {
            return;
        }
        if let ExportedSymbol::Declaration { file, name: declared } = &symbol {
            let known = self.names.entry((*file, declared.clone())).or_insert_with(|| name.clone());
            if known != declared {
                *known = name.clone();
            }
        }
        self.by_name.insert(name.clone(), symbol);
        self.order.push(name.clone());
    }

    /// Adds an export, or changes what it is.
    fn replace(&mut self, name: &Name, symbol: ExportedSymbol) {
        if let Some(known) = self.by_name.get_mut(name) {
            *known = symbol;
        } else {
            self.dangling.remove(name);
            self.add(name, symbol);
        }
    }

    /// Adds an export that leads nowhere unless the name is taken.
    fn add_dangling(&mut self, name: &Name) {
        if !self.by_name.contains_key(name) {
            self.dangling.insert(name.clone());
        }
    }

    /// Adds the exports of an `export * from`.
    fn add_all(&mut self, other: &Self) {
        for name in
            other.order.iter().filter(|name| !matches!(name.as_str(), "default" | EXPORT_EQUALS))
        {
            self.add(name, other.by_name[name].clone());
        }
        other.dangling.iter().filter(|name| *name != "default").for_each(|name| {
            self.add_dangling(name);
        });
    }

    /// Whether the map is the same wherever TypeScript starts.
    fn is_complete(&self) -> bool {
        !self.is_in_cycle
    }
}

impl Project {
    /// The exports of a file.
    pub fn exports(&self, file: FileId) -> &ExportMap {
        super::publish(&self.files.slot(file).exports, || {
            self.find_exports(file, &mut Vec::new()).0
        })
    }

    /// Makes the map of a file. `path` has the files that ask for it, each re-exporting the next.
    /// Also returns the first place in `path` that the file leads back to by `export *`.
    fn find_exports(&self, file: FileId, path: &mut Vec<FileId>) -> (ExportMap, usize) {
        let mut map = ExportMap::default();
        let own_place = path.len();
        let mut leads_to = usize::MAX;
        let Some(record) = self.record(file) else { return (map, leads_to) };
        path.push(file);
        self.add_own_exports(&mut map, file, record, path);
        let extensions = self.extensions(file);
        // What `export *` has comes last, but is there before a block adds to it.
        let mut others = ExportMap::default();
        let stars = if extensions.is_empty() { &mut map } else { &mut others };
        for target in self.star_exports(file) {
            if let Some(known) = self.complete_exports(target) {
                stars.add_all(known);
            } else if let Some(place) = path.iter().position(|known| *known == target) {
                leads_to = leads_to.min(place);
            } else {
                let (found, place) = self.find_exports(target, path);
                stars.add_all(&found);
                leads_to = leads_to.min(place);
                if place == usize::MAX {
                    super::publish(&self.files.slot(target).exports, || found);
                }
            }
        }
        if !extensions.is_empty() {
            for &block in extensions {
                let Some(record) = self.record(block) else { continue };
                let mut more = ExportMap::default();
                self.add_own_exports(&mut more, block, record, path);
                for name in &more.order {
                    let own = map.by_name.get(name).or_else(|| others.by_name.get(name)).cloned();
                    map.replace(name, self.merged(own, more.by_name[name].clone()));
                }
                more.dangling.iter().for_each(|name| map.add_dangling(name));
            }
            map.add_all(&others);
        }
        path.pop();
        map.is_in_cycle = leads_to != usize::MAX;
        // What leads back to this file or to one after it does not matter to those before.
        (map, if leads_to >= own_place { usize::MAX } else { leads_to })
    }

    fn add_own_exports(
        &self,
        map: &mut ExportMap,
        file: FileId,
        record: &FileRecord,
        path: &mut Vec<FileId>,
    ) {
        for export in &record.exports {
            if let Some((module, _)) = re_exported(record, &export.target)
                && let Some(target) = self.module(file, module)
            {
                self.prepare_exports(target, path);
            }
            match self.follow(file, record, &export.target, &mut Vec::new()) {
                Some(symbol) => map.add(&export.name, symbol),
                None => map.add_dangling(&export.name),
            }
        }
    }

    /// The symbol of an export that a block adds to a module that has one with the name already
    /// (`mergeSymbol`): the first of the declarations, as far as a value is concerned.
    fn merged(&self, known: Option<ExportedSymbol>, other: ExportedSymbol) -> ExportedSymbol {
        let declaration = |symbol: &ExportedSymbol| match symbol {
            ExportedSymbol::Declaration { file, name } => self.record(*file)?.declaration(name),
            ExportedSymbol::Namespace(_) | ExportedSymbol::Global { .. } => None,
        };
        match known {
            None => other,
            Some(known) => match (declaration(&known), declaration(&other)) {
                (Some(first), Some(second)) if gives_way(first, second) => other,
                _ => known,
            },
        }
    }

    /// The files of the `export * from` in a file, and in the blocks that add to it. A JSON file has
    /// nothing for one: for TypeScript it is an `export =` of its object.
    fn star_exports(&self, file: FileId) -> impl Iterator<Item = FileId> {
        let files = std::iter::once(file).chain(self.extensions(file).iter().copied());
        let records = files.filter_map(|file| Some((file, self.record(file)?)));
        let files = records.flat_map(move |(file, record)| {
            record.star_exports.iter().filter_map(move |&module| self.module(file, module))
        });
        files.filter(|&file| self.record(file).is_none_or(|record| record.json.is_none()))
    }

    /// What `ns` of `import * as ns` is, if it leads to a file. `None` if the file is no module, or
    /// not there.
    pub(crate) fn whole<'p>(&'p self, file: FileId, owner: Owner<'p>) -> Option<Symbol<'p>> {
        Some(match self.find_whole(file, &mut Vec::new())? {
            ExportedSymbol::Namespace(file) => Symbol { file, kind: SymbolKind::Module, owner },
            ExportedSymbol::Declaration { file, name } => {
                Symbol { file, kind: self.declared(file, &name)?, owner }
            }
            ExportedSymbol::Global { file, name } => {
                Symbol { file, kind: SymbolKind::Global(self.keep(&name)), owner }
            }
        })
    }

    /// `resolveESModuleSymbol`: the exports of the file, or what its `export =` names.
    pub(super) fn find_whole(
        &self,
        file: FileId,
        trail: &mut Vec<(FileId, Name)>,
    ) -> Option<ExportedSymbol> {
        let record = self.record(file).filter(|record| record.is_module)?;
        if record.exports.iter().all(|export| export.name != EXPORT_EQUALS) {
            return Some(ExportedSymbol::Namespace(file));
        }
        match self.find_export(file, &Name::from(EXPORT_EQUALS), trail) {
            Export::Symbol(symbol) => Some(symbol),
            Export::None | Export::Dangling => None,
        }
    }

    /// Makes the map of a file that another one re-exports a name of, so that names are looked up in
    /// it, unless that file is being made.
    fn prepare_exports(&self, file: FileId, path: &mut Vec<FileId>) {
        if self.files.slot(file).exports.get().is_none() && !path.contains(&file) {
            let (map, _) = self.find_exports(file, path);
            if map.is_complete() {
                super::publish(&self.files.slot(file).exports, || map);
            }
        }
    }

    /// The files that an `export` of a file leads to, as far as that was asked for.
    pub(super) fn re_exports(&self, file: FileId) -> Vec<FileId> {
        let mut found = self.ambient_edges(file);
        // A global name has none, and is no file to read.
        let Some(modules) = self.files.slot(file).modules.get() else { return found };
        let Some(record) = self.record(file) else { return found };
        let own = record.exports.iter().filter_map(|export| re_exported(record, &export.target));
        let all = own.map(|(module, _)| module).chain(record.star_exports.iter().copied());
        found.extend(all.filter_map(|module| *modules.get(module as usize)?.get()?));
        found
    }

    /// The map of a file, if there is one already and it can be used for another file.
    fn complete_exports(&self, file: FileId) -> Option<&ExportMap> {
        self.files.slot(file).exports.get().filter(|map| map.is_complete())
    }

    /// What an export of a file is. `trail` has the exports that lead to it.
    fn follow(
        &self,
        file: FileId,
        record: &FileRecord,
        target: &ExportTarget,
        trail: &mut Vec<(FileId, Name)>,
    ) -> Option<ExportedSymbol> {
        if let Some((module, name)) = re_exported(record, target) {
            let target = self.module(file, module)?;
            return match name.filter(|name| !self.is_all_of(target, name)) {
                Some(name) => match self.find_export(target, name, trail) {
                    Export::Symbol(symbol) => Some(symbol),
                    Export::None | Export::Dangling => None,
                },
                None => self.find_whole(target, trail),
            };
        }
        match target {
            ExportTarget::Local(name) if record.declaration(name).is_some() => {
                Some(ExportedSymbol::Declaration { file, name: name.clone() })
            }
            // `export default NAME` of a global name.
            ExportTarget::Local(name) if name != "default" && name != EXPORT_EQUALS => {
                match self.find_ambient(file, name, &mut |_| {}) {
                    Found::Symbol(symbol) => Some(symbol),
                    Found::Library => Some(ExportedSymbol::Global { file, name: name.clone() }),
                    Found::Nowhere | Found::Unknown => None,
                }
            }
            ExportTarget::File => Some(ExportedSymbol::Namespace(file)),
            _ => None,
        }
    }

    /// The export of a file with a name.
    fn find_export(&self, file: FileId, name: &Name, trail: &mut Vec<(FileId, Name)>) -> Export {
        if let Some(known) = self.complete_exports(file) {
            return match known.get(name) {
                Some(symbol) => Export::Symbol(symbol.clone()),
                None if known.dangling.contains(name) => Export::Dangling,
                None => Export::None,
            };
        }
        if trail.iter().any(|(known, of)| *known == file && of == name) {
            return Export::None;
        }
        trail.push((file, name.clone()));
        let mut found = self.find_own_export(file, name, trail);
        let extensions = self.extensions(file);
        if !matches!(found, Export::None) && extensions.is_empty() {
            return found;
        }
        if name != "default" && matches!(found, Export::None) {
            let targets =
                self.star_exports(file).map(|target| self.find_export(target, name, trail));
            let mut targets = targets.filter(|found| !matches!(found, Export::None));
            found = targets.next().unwrap_or(Export::None);
        }
        for &block in extensions {
            let more = self.find_own_export(block, name, trail);
            found = match (found, more) {
                (Export::Symbol(known), Export::Symbol(other)) => {
                    Export::Symbol(self.merged(Some(known), other))
                }
                (Export::None | Export::Dangling, Export::Symbol(other)) => Export::Symbol(other),
                (Export::None, more) => more,
                (found, _) => found,
            };
        }
        found
    }

    /// The same without what `export *` and other blocks have.
    fn find_own_export(
        &self,
        file: FileId,
        name: &Name,
        trail: &mut Vec<(FileId, Name)>,
    ) -> Export {
        let Some(record) = self.record(file) else { return Export::None };
        let Some(export) = record.exports.iter().find(|export| export.name == *name) else {
            return Export::None;
        };
        let symbol = self.follow(file, record, &export.target, trail);
        symbol.map_or(Export::Dangling, Export::Symbol)
    }

    /// What a name in the type of a file is. `None` if it leads nowhere: a module that is not found,
    /// or has no such export.
    pub fn resolve<'p>(&'p self, file: FileId, name: &'p SymbolRef) -> Option<Symbol<'p>> {
        let (mut symbol, rest) = self.resolve_with(file, name, &mut |_| {})?;
        // `getImportOfNamespacedIdentifier` only knows `import * as namespace`. The member of
        // another namespace is not imported for upstream, so it is like a global.
        let is_member = matches!(&name.root, Root::Import(import) if !name.path.is_empty()
            && self.record(file)?.imports[*import as usize].imported.is_some());
        if is_member && symbol.file != file {
            symbol.owner = Owner::Ambient;
        }
        rest.is_empty().then_some(symbol)
    }

    /// The class that a name in a file is. `visit` gets the files whose record decides that.
    pub(crate) fn resolve_class(
        &self,
        file: FileId,
        symbol: &SymbolRef,
        visit: &mut dyn FnMut(FileId),
    ) -> Option<ClassId> {
        match self.resolve_with(file, symbol, visit)? {
            (Symbol { kind: SymbolKind::Class(class), .. }, []) => Some(class),
            _ => None,
        }
    }

    /// Like [`Self::resolve`], but a member that is only known by its value is left to the caller:
    /// it gets the members after the last one that is a [`Symbol`]. `visit` gets the files whose
    /// record decides the answer; that of a file with re-exports stands for those it leads to, see
    /// [`Self::update`].
    pub(crate) fn resolve_with<'p>(
        &'p self,
        file: FileId,
        symbol: &'p SymbolRef,
        visit: &mut dyn FnMut(FileId),
    ) -> Option<(Symbol<'p>, &'p [Name])> {
        let own = |kind| Symbol { file, kind, owner: Owner::None };
        let at = match &symbol.root {
            Root::Class(index) => own(SymbolKind::Class(ClassId { file, index: *index })),
            Root::Declaration(name) => own(self.declared(file, name)?),
            Root::Global(name) => {
                let global = Symbol { owner: Owner::Ambient, ..own(SymbolKind::Global(name)) };
                return Some((global, &symbol.path));
            }
            Root::Ambient(name) => match self.ambient(file, name, visit) {
                Found::Symbol(symbol) => symbol,
                Found::Library | Found::Unknown => {
                    Symbol { owner: Owner::Ambient, ..own(SymbolKind::Global(name)) }
                }
                Found::Nowhere => return None,
            },
            Root::Alias(symbol) => self.aliased(file, symbol, visit)?,
            Root::TypeParameter(_) => return None,
            Root::Foreign(foreign) => {
                let origin = foreign.origin;
                visit(origin.file);
                let kind = kind_of(origin.file, &foreign.declaration);
                Symbol { file: origin.file, kind, owner: self.owner(origin.owner) }
            }
            Root::Import(index) => self.imported(file, *index, visit)?,
        };
        self.member(at, &symbol.path, visit)
    }

    /// The name by which to import a class of a namespace, which a file exports as `import A = B.C`.
    pub(crate) fn alias_of(&self, file: FileId, class: ClassId) -> Option<&str> {
        let exports = self.exports(file);
        let is_class = |name: &&Name| match exports.by_name.get(name.as_str()) {
            Some(ExportedSymbol::Declaration { file, name }) => {
                matches!(self.declared(*file, name), Some(SymbolKind::Class(known)) if known == class)
            }
            _ => false,
        };
        // Like for others, the last one is it, unless there is one with the name of the class.
        let name = &self.incomplete_class(class).name;
        let own = exports.order.iter().find(|known| *known == name).filter(is_class);
        own.or_else(|| exports.order.iter().rev().find(is_class)).map(Name::as_str)
    }

    /// What `import A = ns.B` names, by the import or global name that it starts with. ngtsc does not
    /// see that it is an import (`getImportOfIdentifier`), so it has no owner.
    pub(crate) fn aliased(
        &self,
        file: FileId,
        symbol: &SymbolRef,
        visit: &mut dyn FnMut(FileId),
    ) -> Option<Symbol<'_>> {
        let own = |kind| Symbol { file, kind, owner: Owner::None };
        let at = match &symbol.root {
            Root::Import(index) => self.imported(file, *index, visit)?,
            Root::Declaration(name) => own(self.declared(file, name)?),
            Root::Ambient(name) => match self.ambient(file, name, visit) {
                Found::Symbol(symbol) => symbol,
                Found::Library => own(SymbolKind::Global(self.keep(name))),
                Found::Nowhere | Found::Unknown => return None,
            },
            _ => return None,
        };
        match self.member(at, &symbol.path, visit)? {
            (Symbol { kind: SymbolKind::Global(_), .. }, _) => None,
            (symbol, []) => Some(Symbol { owner: Owner::None, ..symbol }),
            _ => None,
        }
    }

    /// What an import of a file binds.
    fn imported(
        &self,
        file: FileId,
        index: u32,
        visit: &mut dyn FnMut(FileId),
    ) -> Option<Symbol<'_>> {
        let record = self.record(file)?;
        let binding = record.imports.get(index as usize)?;
        if let Some(own) = self.instead_of_import(file, binding, visit) {
            return Some(own);
        }
        let target = self.module(file, binding.module)?;
        visit(target);
        let specifier = record.modules[binding.module as usize].as_str();
        let owner = if specifier.starts_with('.') {
            Owner::None
        } else {
            Owner::Module { specifier, from: file }
        };
        let module = Symbol { file: target, kind: SymbolKind::Module, owner };
        match &binding.imported {
            Some(name) if self.is_all_of(target, name) => {
                let found = self.whole(target, owner)?;
                visit(found.file);
                Some(found)
            }
            Some(name) => self.exported(module, name, visit),
            None => Some(module),
        }
    }

    /// Whether what a file imports by a name is a namespace or has one. TypeScript also takes an import
    /// for one that leads nowhere.
    pub(crate) fn imports_namespace(&self, file: FileId, name: &str) -> bool {
        let mut imports = (0..).zip(self.record(file).into_iter().flat_map(|it| &it.imports));
        let Some((index, _)) = imports.find(|(_, import)| import.local == name) else {
            return false;
        };
        let Some(symbol) = self.imported(file, index, &mut |_| {}) else { return true };
        let mut all = std::iter::once(symbol).chain(self.merged_with(symbol, &mut |_| {}));
        all.any(|symbol| match symbol.kind {
            SymbolKind::Module | SymbolKind::Global(_) => true,
            SymbolKind::Declaration(declaration) => is_namespace(declaration),
            SymbolKind::Class(_) | SymbolKind::Member(..) => false,
        })
    }

    /// Whether all of a file is what an import or `export from` with this name gets.
    pub(crate) fn is_all_of(&self, file: FileId, name: &str) -> bool {
        self.record(file)
            .is_some_and(|record| name == "default" && record.is_own_default || record.is_shorthand)
    }

    /// The member of a symbol that a path leads to. `None` if there is none. The rest of the path is
    /// what only the value of the last symbol says.
    fn member<'p, 'n>(
        &'p self,
        mut at: Symbol<'p>,
        mut path: &'n [Name],
        visit: &mut dyn FnMut(FileId),
    ) -> Option<(Symbol<'p>, &'n [Name])> {
        // The other declarations of the same symbol.
        let mut others = Vec::new();
        while let Some((name, rest)) = path.split_first() {
            match self.next_member(at, &others, name, visit) {
                Member::Symbol(member, more) => (at, others) = (member, more),
                Member::Value => break,
                Member::None => return None,
            }
            path = rest;
        }
        Some((at, path))
    }

    fn next_member<'p>(
        &'p self,
        of: Symbol<'p>,
        others: &[Symbol<'p>],
        name: &str,
        visit: &mut dyn FnMut(FileId),
    ) -> Member<'p> {
        let mut members = Vec::new();
        let mut has_value = self.add_members(of, name, &mut members, visit);
        let more = if others.is_empty() { &*self.merged_with(of, visit) } else { others };
        for other in more {
            has_value |= self.add_members(*other, name, &mut members, visit);
        }
        let mut members = members.into_iter();
        let Some(mut member) = members.next() else {
            return if has_value { Member::Value } else { Member::None };
        };
        let others = members.map(|other| {
            let is_other = match (member.kind, other.kind) {
                (SymbolKind::Declaration(known), SymbolKind::Declaration(other)) => {
                    gives_way(known, other)
                }
                (SymbolKind::Declaration(known), SymbolKind::Class(_)) => {
                    !is_value(known) || matches!(known.kind, DeclarationKind::Namespace(_))
                }
                _ => false,
            };
            if is_other { std::mem::replace(&mut member, other) } else { other }
        });
        let others = others.collect();
        Member::Symbol(member, others)
    }

    /// Adds the declarations that a declaration has of a member. Returns whether it can have others
    /// that only its value says.
    fn add_members<'p>(
        &'p self,
        of: Symbol<'p>,
        name: &str,
        members: &mut Vec<Symbol<'p>>,
        visit: &mut dyn FnMut(FileId),
    ) -> bool {
        match of.kind {
            SymbolKind::Module => {
                members.extend(self.exported(of, name, visit));
                false
            }
            SymbolKind::Declaration(Declaration {
                kind: DeclarationKind::Namespace(declarations),
                ..
            }) => {
                for name in [name, &merged_namespace(name)] {
                    let place = declarations.binary_search_by(|it| it.name.as_str().cmp(name));
                    let kind = place.ok().map(|place| kind_of(of.file, &declarations[place]));
                    members.extend(kind.map(|kind| Symbol { kind, ..of }));
                }
                false
            }
            SymbolKind::Class(class) => {
                let mut statics = self.incomplete_class(class).statics.iter();
                let member = statics.find(|(known, _)| known == name);
                let kind = member.map(|(_, member)| SymbolKind::Member(class, member));
                members.extend(kind.map(|kind| Symbol { kind, ..of }));
                kind.is_none()
            }
            _ => true,
        }
    }

    /// The other declarations that TypeScript merges with one at the top level of a file: a namespace
    /// with the same name, and those of other files if it is global, in a `declare module`, or in a
    /// module that others add something to.
    fn merged_with<'p>(
        &'p self,
        known: Symbol<'p>,
        visit: &mut dyn FnMut(FileId),
    ) -> Vec<Symbol<'p>> {
        let file = known.file;
        let name = match known.kind {
            SymbolKind::Class(class) => &*self.incomplete_class(class).name,
            SymbolKind::Declaration(declaration) => &*declaration.name,
            SymbolKind::Global(name) => name,
            SymbolKind::Member(..) | SymbolKind::Module => return Vec::new(),
        };
        let namespace = merged_namespace(name);
        let (own, files) = match (self.declared(file, name), known.kind) {
            (_, SymbolKind::Global(_)) => (None, self.global_namespaces(file, name, visit)),
            (Some(SymbolKind::Class(declared)), SymbolKind::Class(class)) if declared == class => {
                (self.declared(file, &namespace), self.merged_files(file, name, visit))
            }
            (Some(SymbolKind::Declaration(declared)), SymbolKind::Declaration(declaration))
                if std::ptr::eq(declared, declaration) =>
            {
                (self.declared(file, &namespace), self.merged_files(file, name, visit))
            }
            // A member of a namespace.
            _ => return Vec::new(),
        };
        let own = own.map(|kind| Symbol { kind, ..known });
        let others = files.into_iter().flat_map(|file| {
            let kinds = [self.declared(file, name), self.declared(file, &namespace)];
            kinds.into_iter().flatten().map(move |kind| Symbol { file, kind, ..known })
        });
        own.into_iter().chain(others).collect()
    }

    /// An export of a file, by its name.
    pub(crate) fn export(&self, file: FileId, name: &str) -> Option<Symbol<'_>> {
        let module = Symbol { file, kind: SymbolKind::Module, owner: Owner::None };
        self.exported(module, name, &mut |_| {})
    }

    /// The module that something of another file is known by.
    pub(crate) fn owner(&self, owner: Option<OwningModule>) -> Owner<'_> {
        let module = |owner: OwningModule| {
            let specifier = self.record(owner.from)?.modules.get(owner.module as usize)?;
            Some(Owner::Module { specifier, from: owner.from })
        };
        owner.and_then(module).unwrap_or(Owner::None)
    }

    /// The same for a record.
    pub(crate) fn owning_module(&self, owner: Owner<'_>) -> Option<OwningModule> {
        let Owner::Module { specifier, from } = owner else { return None };
        let mut modules = (0..).zip(&self.record(from)?.modules);
        let (module, _) = modules.find(|(_, module)| *module == specifier)?;
        Some(OwningModule { from, module })
    }

    /// An export of a module, by its name.
    pub(crate) fn exported<'p>(
        &'p self,
        module: Symbol<'p>,
        name: &str,
        visit: &mut dyn FnMut(FileId),
    ) -> Option<Symbol<'p>> {
        let exports = self.exports(module.file);
        let (file, kind) = match exports.get(name)? {
            ExportedSymbol::Namespace(file) => (*file, SymbolKind::Module),
            // Of `export = NAME`, the others are members of its value.
            ExportedSymbol::Global { .. } if !exports.by_name.contains_key(name) => return None,
            ExportedSymbol::Global { file, name } => (*file, SymbolKind::Global(name)),
            ExportedSymbol::Declaration { file, name: declared } => {
                let kind = self.declared(*file, declared)?;
                // Whether it is a member of `export = X`, which can also be a class or function with a
                // namespace.
                let is_member = name != "default" && !exports.by_name.contains_key(name);
                if is_member {
                    visit(*file);
                    let exported = Symbol { file: *file, kind, owner: module.owner };
                    return match self.next_member(exported, &[], name, visit) {
                        Member::Symbol(member, _) => Some(member),
                        Member::Value => Some(exported),
                        Member::None => None,
                    };
                }
                (*file, kind)
            }
        };
        visit(file);
        Some(Symbol { file, kind, owner: module.owner })
    }

    /// Something that a file declares at its top level.
    pub(crate) fn declared(&self, file: FileId, name: &str) -> Option<SymbolKind<'_>> {
        Some(kind_of(file, self.record(file)?.declaration(name)?))
    }
}

impl ExportMap {
    /// The names of the exports in the order of upstream's map (`getExportsOfModule`).
    pub(crate) fn ordered_names(&self) -> impl Iterator<Item = &Name> {
        self.order.iter()
    }

    /// An export by its name. A file with `export = X` has that as its default export, and what X has
    /// as the others.
    fn get(&self, name: &str) -> Option<&ExportedSymbol> {
        self.by_name.get(name).or_else(|| self.by_name.get(EXPORT_EQUALS))
    }
}

/// The module that an export of a file is re-exported from, and its name there; `None` for all of
/// the module.
fn re_exported<'r>(
    record: &'r FileRecord,
    target: &'r ExportTarget,
) -> Option<(u32, Option<&'r Name>)> {
    match target {
        ExportTarget::From { module, name } => Some((*module, Some(name))),
        ExportTarget::Namespace { module } => Some((*module, None)),
        ExportTarget::File => None,
        ExportTarget::Local(name) => {
            if record.declaration(name).is_some() {
                return None;
            }
            let binding = record.imports.iter().find(|binding| binding.local == *name)?;
            Some((binding.module, binding.imported.as_ref()))
        }
    }
}

fn kind_of(file: FileId, declaration: &Declaration) -> SymbolKind<'_> {
    match declaration.kind {
        DeclarationKind::Class(index) => SymbolKind::Class(ClassId { file, index }),
        _ => SymbolKind::Declaration(declaration),
    }
}
