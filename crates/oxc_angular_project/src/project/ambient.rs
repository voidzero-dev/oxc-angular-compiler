//! What the files declare for all others: global names, and `declare module 'name'`.
//!
//! Owner: graph. Ported from TypeScript's checker, where this is `initializeTypeChecker`,
//! `mergeSymbol`, `mergeModuleAugmentation` and `resolveExternalModule`.
//!
//! A `declare module` or `declare global` is like a file: it has an id and a [record](Project::record)
//! of its own, which is made when somebody asks for it. The [`Host`](crate::host::Host) says where
//! they are, and what declares a global name.
//!
//! ```text
//! declare module 'a' { .. }       the first one is the module, and each other block with the name and
//! declare module 'a' { .. }       each augmentation adds its exports to it (`Project::extensions`);
//! declare module './b' { .. }     in a file that is a module: the same for the exports of a file
//! ```

use std::sync::{OnceLock, PoisonError};

use rustc_hash::FxHashMap;

use super::{ExportedSymbol, Project, Symbol, SymbolKind};
use crate::host::{AmbientModule, DeclaringFile, GlobalDeclaration};
use crate::ids::FileId;
use crate::record::{
    Declaration, DeclarationKind, Export, ExportTarget, FileRecord, ImportBinding, Name,
    merged_namespace,
};
use crate::reference::Owner;

/// A global name.
#[derive(Debug, PartialEq, Eq)]
pub(super) struct Global {
    /// What declares it.
    declaration: DeclaredBy,
    /// The files and blocks with a namespace of the name.
    namespaces: Box<[FileId]>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum DeclaredBy {
    Unknown,
    Nowhere,
    Library,
    /// A file or block that declares it.
    File(FileId),
    /// A file with an `export as namespace` of the name.
    Module(FileId),
}

/// What a name is that a file does not have.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Found<T> {
    /// Something of a file.
    Symbol(T),
    /// Something of a library of TypeScript.
    Library,
    /// Nothing.
    Nowhere,
    /// Nobody can say it.
    Unknown,
}

/// The `declare module 'name'` of the files, by what they are for.
#[derive(Default)]
pub(super) struct Ambient {
    /// All of them.
    declared: Vec<AmbientModule>,
    /// Those of each file, with their names.
    blocks: FxHashMap<FileId, Vec<(String, FileId)>>,
    /// Those with a name, each by its first block.
    modules: FxHashMap<String, FileId>,
    /// Those whose name has a `*`, with what is before and after it.
    patterns: Vec<(String, String, FileId)>,
    /// The modules that a pattern has, with what is added to only this one.
    augmented: FxHashMap<String, FileId>,
    /// The other blocks of a module, by its file or first block.
    extensions: FxHashMap<FileId, Vec<FileId>>,
    /// The file or first block of each block, which is that itself for the first one.
    extended: FxHashMap<FileId, FileId>,
}

impl Ambient {
    fn extend(&mut self, module: FileId, block: FileId) {
        self.extensions.entry(module).or_default().push(block);
        self.extended.insert(block, module);
    }

    /// `tryFindAmbientModule`
    fn module(&self, specifier: &str) -> Option<FileId> {
        self.modules.get(specifier).copied().filter(|_| !is_relative(specifier))
    }

    /// The module whose name has a `*` for a part of a specifier. Of more than one it is the one with
    /// the longest text before that (`findBestPatternMatch`).
    fn pattern(&self, specifier: &str) -> Option<FileId> {
        let mut best: Option<&(String, String, FileId)> = None;
        for pattern in &self.patterns {
            let (before, after, _) = pattern;
            if specifier.len() >= before.len() + after.len()
                && specifier.starts_with(&**before)
                && specifier.ends_with(&**after)
                && best.is_none_or(|(best, ..)| before.len() > best.len())
            {
                best = Some(pattern);
            }
        }
        best.map(|(_, _, module)| *module)
    }
}

/// `isExternalModuleNameRelative`
fn is_relative(specifier: &str) -> bool {
    matches!(specifier, "." | "..")
        || ["./", "../", "/"].iter().any(|start| specifier.starts_with(start))
}

impl Project {
    fn ambient_modules(&self) -> &Ambient {
        super::publish(&self.ambient, || self.read_ambient_modules(self.host.ambient_modules()))
    }

    fn read_ambient_modules(&self, declared: Vec<AmbientModule>) -> Ambient {
        let mut ambient = Ambient::default();
        let block = |module: &AmbientModule| self.files.block(&module.path, module.block);
        for module in &declared {
            let blocks = ambient.blocks.entry(self.file(&module.path)).or_default();
            blocks.push((module.name.clone(), block(module)));
        }
        for module in declared.iter().filter(|module| !module.is_augmentation) {
            let block = block(module);
            if let Some(&first) = ambient.modules.get(&module.name) {
                ambient.extend(first, block);
                continue;
            }
            ambient.modules.insert(module.name.clone(), block);
            ambient.extended.insert(block, block);
            if let Some((before, after)) = module.name.split_once('*')
                && !after.contains('*')
            {
                ambient.patterns.push((before.to_owned(), after.to_owned(), block));
            }
        }
        for module in declared.iter().filter(|module| module.is_augmentation) {
            let block = block(module);
            let name = module.name.as_str();
            let is_pattern = |file| ambient.patterns.iter().any(|(.., pattern)| *pattern == file);
            let known = ambient.module(name).filter(|&known| !is_pattern(known));
            let known = known.or_else(|| ambient.augmented.get(name).copied());
            let known = known.or_else(|| self.resolve_file(&module.path, name));
            if let Some(known) = known {
                ambient.extend(known, block);
            } else if let Some(pattern) = ambient.pattern(name) {
                let others = ambient.extensions.get(&pattern).cloned().unwrap_or_default();
                ambient.augmented.insert(name.to_owned(), block);
                ambient.extensions.insert(block, [vec![pattern], others].concat());
                ambient.extended.insert(block, block);
            } else {
                ambient.extended.insert(block, block);
            }
        }
        Ambient { declared, ..ambient }
    }

    fn resolve_file(&self, from: &str, specifier: &str) -> Option<FileId> {
        Some(self.file(&self.host.resolve_module(specifier, from)?))
    }

    /// The file or block that a specifier of a file leads to (`resolveExternalModule`).
    pub(super) fn find_module(&self, file: FileId, specifier: &str) -> Option<FileId> {
        let ambient = self.ambient_modules();
        let found = ambient.module(specifier);
        let found = found.or_else(|| self.resolve_file(self.path(file), specifier));
        let found = found.or_else(|| ambient.augmented.get(specifier).copied());
        found.or_else(|| ambient.pattern(specifier))
    }

    /// The blocks that add their exports to those of a file or block, in the order in which
    /// TypeScript merges them.
    pub(super) fn extensions(&self, file: FileId) -> &[FileId] {
        self.ambient_modules().extensions.get(&file).map_or(&[], Vec::as_slice)
    }

    /// Whether a file is a `declare module` or `declare global`.
    pub(crate) fn is_block(&self, file: FileId) -> bool {
        self.files.place(file).is_some()
    }

    /// The file whose text a file or block has.
    pub(crate) fn text_file(&self, file: FileId) -> FileId {
        if self.is_block(file) { self.file(self.path(file)) } else { file }
    }

    /// The place of a block in its file, see [`AmbientModule::block`].
    pub(crate) fn block(&self, file: FileId) -> Option<u32> {
        self.files.place(file)
    }

    /// The text that has the id of a file or a block of one.
    pub(crate) fn key(&self, file: FileId) -> &str {
        self.files.key(file)
    }

    /// What a name is that a file neither declares nor imports. `visit` gets what decides that, like
    /// for [`Self::resolve_with`].
    pub(crate) fn ambient<'p>(
        &'p self,
        file: FileId,
        name: &str,
        visit: &mut dyn FnMut(FileId),
    ) -> Found<Symbol<'p>> {
        let symbol = |file, kind| Found::Symbol(Symbol { file, kind, owner: Owner::Ambient });
        match self.find_ambient(file, name, visit) {
            Found::Symbol(ExportedSymbol::Namespace(file)) => symbol(file, SymbolKind::Module),
            Found::Symbol(ExportedSymbol::Declaration { file, name }) => {
                self.declared(file, &name).map_or(Found::Unknown, |kind| symbol(file, kind))
            }
            Found::Library | Found::Symbol(ExportedSymbol::Global { .. }) => Found::Library,
            Found::Nowhere => Found::Nowhere,
            Found::Unknown => Found::Unknown,
        }
    }

    /// `resolveName`, without the names that the file or block has itself.
    pub(super) fn find_ambient(
        &self,
        file: FileId,
        name: &str,
        visit: &mut dyn FnMut(FileId),
    ) -> Found<ExportedSymbol> {
        if self.is_block(file)
            && let Some(declared_in) =
                self.find_in_module(file, name).or_else(|| self.find_around(file, name))
        {
            visit(declared_in);
            return declaration(declared_in, name);
        }
        let global = self.files.global(name);
        visit(global);
        self.remember_global(file, global);
        match self.global(global).declaration {
            DeclaredBy::Unknown => Found::Unknown,
            DeclaredBy::Nowhere => Found::Nowhere,
            DeclaredBy::Library => Found::Library,
            DeclaredBy::File(file) => {
                visit(file);
                declaration(file, name)
            }
            DeclaredBy::Module(file) => {
                visit(file);
                let whole = self.find_whole(file, &mut Vec::new());
                whole.map_or(Found::Unknown, Found::Symbol)
            }
        }
    }

    /// The file around a block, if that declares a name. The names of a script are global.
    fn find_around(&self, block: FileId, name: &str) -> Option<FileId> {
        let file = self.file(self.path(block));
        let record = self.record(file).filter(|record| record.is_module)?;
        record.declaration(name).filter(|it| is_value(it)).map(|_| file)
    }

    /// What the name of an import is in a `declare module`, if the module exports something by it.
    pub(crate) fn instead_of_import(
        &self,
        block: FileId,
        import: &ImportBinding,
        visit: &mut dyn FnMut(FileId),
    ) -> Option<Symbol<'_>> {
        if !import.is_around {
            return None;
        }
        let file = self.find_in_module(block, &import.local)?;
        visit(file);
        let kind = self.declared(file, &import.local)?;
        Some(Symbol { file, kind, owner: Owner::Ambient })
    }

    /// The other file or block of the module of a block that declares and exports a name.
    fn find_in_module(&self, block: FileId, name: &str) -> Option<FileId> {
        let module = self.ambient_modules().extended.get(&block).copied().unwrap_or(block);
        let mut found: Option<(FileId, &Declaration)> = None;
        for (file, record) in self.declaring(module, name).filter(|(file, _)| *file != block) {
            if let Some(declaration) = record.declaration(name).filter(|it| is_value(it))
                && found.is_none_or(|(_, known)| gives_way(known, declaration))
            {
                found = Some((file, declaration));
            }
        }
        found.map(|(file, _)| file)
    }

    /// The files and blocks of a module that declare a name and export the declaration. The text of
    /// each block knows it by the name, also that of a default export.
    fn declaring<'p>(
        &'p self,
        module: FileId,
        name: &str,
    ) -> impl Iterator<Item = (FileId, &'p FileRecord)> {
        let files = std::iter::once(module).chain(self.extensions(module).iter().copied());
        let records = files.filter_map(|file| Some((file, self.record(file)?)));
        records.filter(move |(_, record)| {
            let is_name = |export: &&Export| {
                let ExportTarget::Local(declared) = &export.target else { return false };
                export.name == name || export.name == "default" && declared == name
            };
            record.exports.iter().filter(is_name).any(|export| export.is_declaration)
        })
    }

    /// Whether the text of a `declare module` in a file knows a declaration of the module by a name:
    /// one with a value or, for `for_namespace`, with a namespace.
    pub(crate) fn is_known_in_module(
        &self,
        file: FileId,
        specifier: &str,
        name: &str,
        for_namespace: bool,
    ) -> bool {
        let ambient = self.ambient_modules();
        let mut blocks = ambient.blocks.get(&file).into_iter().flatten();
        let Some((_, block)) = blocks.find(|(name, _)| name == specifier) else { return false };
        let module = ambient.extended.get(block).copied().unwrap_or(*block);
        self.declaring(module, name).any(|(_, record)| {
            let names = [Name::from(name), merged_namespace(name)];
            let mut declarations = names.iter().filter_map(|name| record.declaration(name));
            declarations.any(if for_namespace { is_namespace } else { is_value })
        })
    }

    fn remember_global(&self, file: FileId, global: FileId) {
        let globals = &self.files.slot(file).globals;
        let mut globals = globals.lock().unwrap_or_else(PoisonError::into_inner);
        if let Err(place) = globals.binary_search(&global) {
            globals.insert(place, global);
        }
    }

    fn global(&self, global: FileId) -> &Global {
        super::publish(&self.files.slot(global).global, || self.find_global(global))
    }

    fn find_global(&self, global: FileId) -> Global {
        let name = self.files.global_name(global).unwrap_or_default();
        let name = self.host.global_name(name);
        let file = |DeclaringFile { path, block }: DeclaringFile| match block {
            Some(place) => self.files.block(&path, place),
            None => self.file(&path),
        };
        Global {
            declaration: match name.declaration {
                GlobalDeclaration::Unknown => DeclaredBy::Unknown,
                GlobalDeclaration::Nowhere => DeclaredBy::Nowhere,
                GlobalDeclaration::Library => DeclaredBy::Library,
                GlobalDeclaration::File(place) => DeclaredBy::File(file(place)),
                GlobalDeclaration::Module { path } => DeclaredBy::Module(self.file(&path)),
            },
            namespaces: name.namespaces.into_iter().map(file).collect(),
        }
    }

    /// The files and blocks with a namespace of a global name. `visit` gets what decides that.
    pub(super) fn global_namespaces(
        &self,
        file: FileId,
        name: &str,
        visit: &mut dyn FnMut(FileId),
    ) -> Vec<FileId> {
        let global = self.files.global(name);
        visit(global);
        self.remember_global(file, global);
        let namespaces = &self.global(global).namespaces;
        namespaces.iter().for_each(|file| visit(*file));
        namespaces.to_vec()
    }

    /// The other files and blocks with a namespace that TypeScript merges with what a file declares.
    pub(super) fn merged_files(
        &self,
        file: FileId,
        name: &str,
        visit: &mut dyn FnMut(FileId),
    ) -> Vec<FileId> {
        let ambient = self.ambient_modules();
        let mut others = if let Some(module) = ambient.extended.get(&file) {
            [&[*module], self.extensions(*module)].concat()
        } else if self.record(file).is_some_and(|it| it.is_module) && !self.is_block(file) {
            self.extensions(file).to_vec()
        } else {
            self.global_namespaces(file, name, visit)
        };
        others.retain(|other| *other != file);
        others.iter().for_each(|file| visit(*file));
        others
    }

    /// The files and blocks that a file leads to by what is ambient, as far as that was asked for.
    pub(super) fn ambient_edges(&self, file: FileId) -> Vec<FileId> {
        let slot = self.files.slot(file);
        let globals = slot.globals.lock().unwrap_or_else(PoisonError::into_inner);
        let mut edges = globals.clone();
        if let Some(Global { declaration, namespaces }) = slot.global.get() {
            if let DeclaredBy::File(target) | DeclaredBy::Module(target) = declaration {
                edges.push(*target);
            }
            edges.extend(namespaces);
        }
        if let Some(ambient) = self.ambient.get() {
            edges.extend(ambient.extensions.get(&file).into_iter().flatten());
            edges.extend(ambient.extended.get(&file));
            // See `is_known_in_module`.
            edges.extend(ambient.blocks.get(&file).into_iter().flatten().map(|(_, block)| block));
        }
        if self.is_block(file) {
            edges.push(self.file(self.path(file)));
        }
        edges
    }

    /// Asks the host again what is ambient. Returns the global names that something else declares now,
    /// and the modules that other blocks add to; the last is whether there are other modules at all.
    pub(super) fn ask_again(&mut self) -> (Vec<FileId>, bool) {
        let mut altered = Vec::new();
        for file in self.files.all() {
            let Some(known) = self.files.slot(file).global.get() else { continue };
            let found = self.find_global(file);
            if found != *known {
                self.files.slot_mut(file).global = OnceLock::from(found);
                altered.push(file);
            }
        }
        let Some(known) = self.ambient.get() else { return (altered, false) };
        let found = self.read_ambient_modules(self.host.ambient_modules());
        let is_other = found.declared != known.declared;
        let modules = known.extensions.keys().chain(found.extensions.keys());
        altered.extend(
            modules.filter(|module| known.extensions.get(module) != found.extensions.get(module)),
        );
        self.ambient = OnceLock::from(found);
        (altered, is_other)
    }
}

fn declaration(file: FileId, name: &str) -> Found<ExportedSymbol> {
    Found::Symbol(ExportedSymbol::Declaration { file, name: Name::from(name) })
}

/// Whether a declaration has a value, and is not only a type.
pub(super) fn is_value(declaration: &Declaration) -> bool {
    match &declaration.kind {
        DeclarationKind::Type => false,
        DeclarationKind::Namespace(members) => members.iter().any(is_value),
        _ => true,
    }
}

/// Whether a declaration is one that `import A = B.C` can look into for `B`
/// (`SymbolFlags.Namespace`).
pub(super) fn is_namespace(declaration: &Declaration) -> bool {
    matches!(declaration.kind, DeclarationKind::Namespace(_) | DeclarationKind::Enum(_))
}

/// Whether a symbol that is merged into another has the declaration of its value
/// (`setValueDeclaration`): a namespace before a function, class or enum does not count.
pub(super) fn gives_way(known: &Declaration, other: &Declaration) -> bool {
    use DeclarationKind::{Class, Enum, Function, Namespace};
    match &known.kind {
        _ if !is_value(other) => false,
        _ if !is_value(known) => true,
        Namespace(_) => matches!(other.kind, Class(_) | Function(_) | Enum(_)),
        _ => false,
    }
}
