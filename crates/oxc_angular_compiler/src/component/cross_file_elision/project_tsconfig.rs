//! The tsconfig the cross-file reader resolves modules with, read once per
//! process for each `tsconfig_path` and read again only when one of its
//! files changes.
//!
//! ```text
//! tsconfig_path ──▶ CACHE hit, every file's stamp unchanged? ── yes ─▶ Loaded
//!                        │ no
//!                        ▼
//!                  oxc_resolver loads it: `extends` chain, `references`
//!                  (each with its own `extends`), JSON with comments
//!                        │
//!                        ▼
//!                  Loaded + stamps of every file read
//!
//! Loaded ── owner of the compiled file ──▶ TsConfig the analyzer uses
//!           (the project among the tsconfig and the ones it references
//!            whose `files` / `include` / `exclude` list the file, as
//!            TypeScript picks it; else the tsconfig itself)
//! ```
//!
//! A tsconfig that can't be found, read or parsed gives `None`: the analyzer
//! then resolves without one, so relative imports are still read. Like
//! TypeScript, a tsconfig still loads when something it `extends` or
//! references is missing or broken; such a tsconfig is not kept, since no
//! stamp would see the missing file appear.

use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex, PoisonError};
use std::time::SystemTime;

use oxc_resolver::{
    ResolveError, ResolveOptions, Resolver, TsConfig, TsconfigDiscovery, TsconfigOptions,
    TsconfigReferences,
};
use rustc_hash::{FxHashMap, FxHashSet};

/// When a file was last changed, and its size; `None` when it can't be read.
type FileStamp = Option<(Option<SystemTime>, u64)>;

fn stamp(path: &Path) -> FileStamp {
    std::fs::metadata(path).ok().map(|meta| (meta.modified().ok(), meta.len()))
}

/// A loaded tsconfig, with the resolver that loaded it: it finds the
/// project a file belongs to among the tsconfigs already loaded.
struct Loaded {
    resolver: Resolver,
    tsconfig: Arc<TsConfig>,
}

/// What one load of a tsconfig gave, and each file it read with its stamp.
struct Entry {
    loaded: Option<Arc<Loaded>>,
    files: Vec<(PathBuf, FileStamp)>,
}

/// `tsconfig_path` as given -> its last load.
static CACHE: LazyLock<Mutex<FxHashMap<PathBuf, Entry>>> = LazyLock::new(Mutex::default);

/// The tsconfig `file` is compiled with under the tsconfig at `tsconfig_path`:
/// the project among it and the projects it references whose `files`,
/// `include` and `exclude` list `file` (`tsconfig.app.json` for `src/app/x.ts`
/// under the solution-style `tsconfig.json` of `ng new`), else the tsconfig
/// itself. `None` when the tsconfig can't be found, read or parsed.
pub(super) fn tsconfig_for(tsconfig_path: &Path, file: &Path) -> Option<Arc<TsConfig>> {
    let loaded = load(tsconfig_path)?;
    let owner =
        if file.is_absolute() { loaded.resolver.find_tsconfig(file).ok().flatten() } else { None };
    Some(owner.unwrap_or_else(|| Arc::clone(&loaded.tsconfig)))
}

fn load(tsconfig_path: &Path) -> Option<Arc<Loaded>> {
    if let Some(entry) = CACHE.lock().unwrap_or_else(PoisonError::into_inner).get(tsconfig_path)
        && entry.files.iter().all(|(file, read_at)| stamp(file) == *read_at)
    {
        return entry.loaded.clone();
    }
    // By its real path, as bundlers hand over module ids: a project's
    // directory is then a prefix of the files it owns.
    let config_file = PathBuf::from(super::real_path(tsconfig_path));
    // Stamped before reading: an edit made while reading is seen next time.
    let mut files = vec![(config_file.clone(), stamp(&config_file))];
    let resolver = Resolver::new(ResolveOptions {
        tsconfig: Some(TsconfigDiscovery::Manual(TsconfigOptions {
            config_file: config_file.clone(),
            references: TsconfigReferences::Auto,
        })),
        ..ResolveOptions::default()
    });
    let (loaded, keep) = match resolver.resolve_tsconfig(&config_file) {
        Ok(tsconfig) => {
            let complete = collect_files(&tsconfig, &mut files);
            (Some(Arc::new(Loaded { resolver, tsconfig })), complete)
        }
        // Not used; read again once the file changes or appears.
        Err(ResolveError::TsconfigNotFound(_) | ResolveError::TsconfigLoadFailed { .. }) => {
            (None, true)
        }
        Err(_) => (None, false),
    };
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    if keep {
        cache.insert(tsconfig_path.to_path_buf(), Entry { loaded: loaded.clone(), files });
    } else {
        cache.remove(tsconfig_path);
    }
    loaded
}

/// Add to `files` each file `tsconfig` was read from (itself, what it
/// `extends`, what it references, transitively), with its stamp now.
/// Returns whether every one of them loaded.
fn collect_files(tsconfig: &Arc<TsConfig>, files: &mut Vec<(PathBuf, FileStamp)>) -> bool {
    let mut seen: FxHashSet<PathBuf> = files.iter().map(|(file, _)| file.clone()).collect();
    let mut complete = true;
    let mut pending = vec![Arc::clone(tsconfig)];
    let mut visited = FxHashSet::default();
    while let Some(tsconfig) = pending.pop() {
        if !visited.insert(tsconfig.path().to_path_buf()) {
            continue;
        }
        complete &= tsconfig.diagnostics().is_empty();
        let referenced =
            tsconfig.references.iter().map(|reference| tsconfig.directory().join(&reference.path));
        let read = std::iter::once(tsconfig.path().to_path_buf())
            .chain(tsconfig.extended_paths().iter().cloned())
            .chain(referenced);
        for file in read {
            if seen.insert(file.clone()) {
                let read_at = stamp(&file);
                files.push((file, read_at));
            }
        }
        pending.extend(tsconfig.references_resolved.iter().cloned());
    }
    complete
}
