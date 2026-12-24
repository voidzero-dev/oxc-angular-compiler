//! What the names of a file lead to, through imports and re-exports.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`, `src/ngtsc/reflection/src/typescript.ts`
//! (`getExportsOfModule`, `getDeclarationOfIdentifier`), where TypeScript's checker answers this,
//! and the module context of `partial_evaluator/src/interpreter.ts` (`joinModuleContext`).

use rustc_hash::FxHashMap;

use super::Project;
use crate::ids::{ClassId, FileId};
use crate::record::{Declaration, Name, StaticMember, SymbolRef};
use crate::reference::Owner;

/// The exports of a file by their name, also those of its `export * from`.
///
/// The map has no order. What upstream takes from the order of the exports (the name that it
/// imports a class by, if the file exports it under several names) is in [`ExportedSymbol`].
#[derive(Clone, Debug, Default)]
pub struct ExportMap {
    /// What each name is.
    pub by_name: FxHashMap<Name, ExportedSymbol>,
    /// The name that a declaration is imported by, by its file and its name there
    /// (`AbsoluteModuleStrategy.enumerateExportsOfModule`): its own name if it is exported by it,
    /// and otherwise the last.
    pub names: FxHashMap<(FileId, Name), Name>,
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
    /// The file itself: `ns` of `import * as ns`.
    Module,
    /// A name that no file of the project declares.
    Global(&'p str),
}

impl Project {
    /// The exports of a file.
    ///
    /// Not ported yet: there are none.
    pub fn exports(&self, file: FileId) -> &ExportMap {
        super::publish(&self.files.slot(file).exports, ExportMap::default)
    }

    /// What a name in a file is. `None` if it leads nowhere: a module that is not found, or has no
    /// such export.
    ///
    /// Not ported yet: every name leads nowhere.
    pub fn resolve<'p>(&'p self, _file: FileId, _symbol: &'p SymbolRef) -> Option<Symbol<'p>> {
        None
    }
}
