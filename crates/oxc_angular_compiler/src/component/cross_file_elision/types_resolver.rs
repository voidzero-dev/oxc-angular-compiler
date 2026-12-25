//! Where imports lead for type checking.

use std::path::Path;
use std::sync::{Arc, PoisonError, RwLock};

use rustc_hash::FxHashMap;

use super::modules::Modules;
use super::project_tsconfig;

/// Finds the files that imports lead to as TypeScript does (`ts.resolveModuleName` with
/// `moduleResolution: "bundler"`), with the `paths`, `baseUrl` and `customConditions` of a
/// tsconfig. All threads can use it at once.
///
/// It is the resolver that [`super::CrossFileAnalyzer`] has for the types of packages, for
/// somebody who only asks for files.
pub struct TypesResolver {
    modules: RwLock<Arc<Modules>>,
}

impl TypesResolver {
    /// The resolver for the project of `tsconfig`. `file` is one of its files: of a tsconfig that
    /// only references others, the one is used that has the file. A tsconfig that can't be found,
    /// read or parsed is not used.
    pub fn new(tsconfig: Option<&Path>, file: &Path) -> Self {
        let tsconfig = tsconfig.and_then(|path| project_tsconfig::tsconfig_for(path, file));
        let modules = Modules::new(tsconfig, FxHashMap::default(), None);
        Self { modules: RwLock::new(Arc::new(modules)) }
    }

    /// The file that `specifier` in the file `from` leads to: a declaration file of a package, or
    /// a source.
    pub fn resolve(&self, specifier: &str, from: &str) -> Option<String> {
        let modules = Arc::clone(&self.modules.read().unwrap_or_else(PoisonError::into_inner));
        let found = modules.types_from(modules.id(from), specifier)?;
        Some(modules.path(found))
    }

    /// Forgets which files there are.
    pub fn clear(&self) {
        let mut modules = self.modules.write().unwrap_or_else(PoisonError::into_inner);
        *modules = Arc::new(modules.emptied());
    }
}

impl std::fmt::Debug for TypesResolver {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("TypesResolver").finish_non_exhaustive()
    }
}
