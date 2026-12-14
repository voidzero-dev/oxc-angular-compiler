//! The tsconfig the cross-file reader resolves modules with, read once per
//! process for each `tsconfig_path` and read again only when one of its
//! files changes.
//!
//! ```text
//! tsconfig_path ──▶ CACHE hit, same real path, every file's stamp
//!                   unchanged? ── yes ─▶ Loaded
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
//! references is missing or broken. It is kept when the missing or broken
//! file has a path (a reference to a deleted `tsconfig.spec.json`): that
//! path is stamped, so the tsconfig is read again once the file appears. It
//! is not kept when no stamp would see the file appear (an `extends` of a
//! package that is not installed).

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
    /// The real path of `tsconfig_path` when it was read: once a link on
    /// the way points elsewhere, it names a file never stamped.
    config_file: PathBuf,
    loaded: Option<Arc<Loaded>>,
    files: Vec<(PathBuf, FileStamp)>,
}

/// `tsconfig_path`, relative to the current directory when it is relative,
/// -> its last load.
static CACHE: LazyLock<Mutex<FxHashMap<PathBuf, Entry>>> = LazyLock::new(Mutex::default);

/// The tsconfig `file` is compiled with under the tsconfig at `tsconfig_path`:
/// the project among it and the projects it references whose `files`,
/// `include` and `exclude` list `file` (`tsconfig.app.json` for `src/app/x.ts`
/// under the solution-style `tsconfig.json` of `ng new`), else the tsconfig
/// itself. `None` when the tsconfig can't be found, read or parsed.
pub(super) fn tsconfig_for(tsconfig_path: &Path, file: &Path) -> Option<Arc<TsConfig>> {
    let loaded = load(tsconfig_path)?;
    let owner = if file.is_absolute() {
        // Written as the tsconfig's own path is (see `load`): oxc_resolver
        // matches `files` / `include` / `exclude` as strings with `/`
        // separators, where `\\?\C:\app\src\x.ts` reads `//?/C:/app/...`
        // and misses `C:/app/src/**/*.ts`. `\` and `/` both match.
        let file = file.to_string_lossy();
        let file = super::without_verbatim_prefix(&file);
        loaded.resolver.find_tsconfig(Path::new(file.as_ref())).ok().flatten()
    } else {
        None
    };
    Some(owner.unwrap_or_else(|| Arc::clone(&loaded.tsconfig)))
}

fn load(tsconfig_path: &Path) -> Option<Arc<Loaded>> {
    // A relative path is looked up under the current directory now: after
    // a `chdir` it names another project's tsconfig.
    let absolute;
    let tsconfig_path = if tsconfig_path.is_absolute() {
        tsconfig_path
    } else {
        absolute = std::env::current_dir().ok()?.join(tsconfig_path);
        &absolute
    };
    // By its real path, as bundlers hand over module ids: a project's
    // directory is then a prefix of the files it owns.
    let config_file = PathBuf::from(super::real_path(tsconfig_path));
    if let Some(entry) = CACHE.lock().unwrap_or_else(PoisonError::into_inner).get(tsconfig_path)
        && entry.config_file == config_file
        && entry.files.iter().all(|(file, read_at)| stamp(file) == *read_at)
    {
        return entry.loaded.clone();
    }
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
        cache.insert(
            tsconfig_path.to_path_buf(),
            Entry { config_file, loaded: loaded.clone(), files },
        );
    } else {
        cache.remove(tsconfig_path);
    }
    loaded
}

/// Add to `files` each file `tsconfig` was read from (itself, what it
/// `extends`, what it references, transitively), and each file it tried to
/// read but could not, with its stamp now. Returns whether a change to the
/// files stamped shows every change that would load differently: `false`
/// when something it names could not be loaded from a known path.
fn collect_files(tsconfig: &Arc<TsConfig>, files: &mut Vec<(PathBuf, FileStamp)>) -> bool {
    let mut seen: FxHashSet<PathBuf> = files.iter().map(|(file, _)| file.clone()).collect();
    let mut complete = true;
    let mut pending = vec![Arc::clone(tsconfig)];
    let mut visited = FxHashSet::default();
    while let Some(tsconfig) = pending.pop() {
        if !visited.insert(tsconfig.path().to_path_buf()) {
            continue;
        }
        let mut missing = Vec::new();
        for diagnostic in tsconfig.diagnostics() {
            match &diagnostic.error {
                // A missing `extends` path or reference: oxc_resolver reads
                // `<path>`, `<path>/tsconfig.json` (a directory) or
                // `<path>.json`, so each is stamped. A bare `extends`
                // package names no path.
                ResolveError::TsconfigNotFound(path) if path.is_absolute() => {
                    let mut with_json = path.clone().into_os_string();
                    with_json.push(".json");
                    missing.push(path.clone());
                    missing.push(path.join("tsconfig.json"));
                    missing.push(PathBuf::from(with_json));
                }
                // A file that exists but does not parse, or a tsconfig that
                // references itself: the file is stamped.
                ResolveError::TsconfigLoadFailed { path, .. }
                | ResolveError::TsconfigSelfReference(path) => missing.push(path.clone()),
                _ => complete = false,
            }
        }
        let referenced =
            tsconfig.references.iter().map(|reference| tsconfig.directory().join(&reference.path));
        let read = std::iter::once(tsconfig.path().to_path_buf())
            .chain(tsconfig.extended_paths().iter().cloned())
            .chain(referenced)
            .chain(missing);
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

#[cfg(test)]
mod tests {
    use super::*;

    fn cached(tsconfig: &Path) -> Option<Arc<Loaded>> {
        let cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
        cache.get(tsconfig).and_then(|entry| entry.loaded.clone())
    }

    /// A reference to a tsconfig that does not exist (`ng new`'s
    /// `tsconfig.spec.json` deleted) keeps the tsconfig cached, so each
    /// transform doesn't read it again; it is read again once the file
    /// appears, as a file, as `<path>.json` or as a directory.
    #[test]
    fn missing_reference_stays_cached_until_it_appears() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let tsconfig = root.join("tsconfig.json");
        std::fs::write(
            &tsconfig,
            r#"{ "files": [], "references": [{ "path": "./tsconfig.spec.json" }, { "path": "./lib" }, { "path": "./e2e" }] }"#,
        )
        .unwrap();
        let first = load(&tsconfig).unwrap();
        assert_eq!(first.tsconfig.diagnostics().len(), 3);
        let again = load(&tsconfig).unwrap();
        assert!(Arc::ptr_eq(&first, &again), "read again with nothing changed");
        assert!(cached(&tsconfig).is_some());

        let mut last = again;
        let appear: [&dyn Fn(); 3] = [
            &|| std::fs::write(root.join("tsconfig.spec.json"), "{}").unwrap(),
            &|| std::fs::write(root.join("lib.json"), "{}").unwrap(),
            &|| {
                std::fs::create_dir(root.join("e2e")).unwrap();
                std::fs::write(root.join("e2e/tsconfig.json"), "{}").unwrap();
            },
        ];
        for (index, appear) in appear.iter().enumerate() {
            appear();
            let next = load(&tsconfig).unwrap();
            assert!(!Arc::ptr_eq(&last, &next), "file {index} appeared, not read again");
            assert_eq!(next.tsconfig.references_resolved.len(), index + 1);
            assert!(Arc::ptr_eq(&next, &load(&tsconfig).unwrap()));
            last = next;
        }
        assert_eq!(last.tsconfig.diagnostics(), []);
    }

    /// A tsconfig named through a link is read again once the link points
    /// at another file, though the file it pointed at is unchanged.
    #[cfg(unix)]
    #[test]
    fn repointed_link_is_read_again() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        std::fs::write(root.join("a.json"), r#"{ "compilerOptions": { "baseUrl": "./a" } }"#)
            .unwrap();
        std::fs::write(root.join("b.json"), r#"{ "compilerOptions": { "baseUrl": "./b" } }"#)
            .unwrap();
        let tsconfig = root.join("tsconfig.json");
        std::os::unix::fs::symlink(root.join("a.json"), &tsconfig).unwrap();
        let first = load(&tsconfig).unwrap();
        assert_eq!(first.tsconfig.path(), root.join("a.json"));
        std::fs::remove_file(&tsconfig).unwrap();
        std::os::unix::fs::symlink(root.join("b.json"), &tsconfig).unwrap();
        let next = load(&tsconfig).unwrap();
        assert_eq!(next.tsconfig.path(), root.join("b.json"));
        assert!(Arc::ptr_eq(&next, &load(&tsconfig).unwrap()));
    }

    /// An `extends` of a package that is not installed names no file a
    /// stamp could watch: the tsconfig is read again each time.
    #[test]
    fn missing_extends_package_is_not_cached() {
        let dir = tempfile::TempDir::new().unwrap();
        let root = std::fs::canonicalize(dir.path()).unwrap();
        let tsconfig = root.join("tsconfig.json");
        std::fs::write(&tsconfig, r#"{ "extends": "@tsconfig/not-installed/tsconfig.json" }"#)
            .unwrap();
        assert!(load(&tsconfig).is_some());
        assert!(!CACHE.lock().unwrap_or_else(PoisonError::into_inner).contains_key(&tsconfig));
    }
}
