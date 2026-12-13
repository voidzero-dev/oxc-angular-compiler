//! Which lib globals gain a value from a project's `compilerOptions.lib` and
//! `target`, read from its tsconfig (with its `extends` chain).
//!
//! Of the names [`super::lib_type_names`] lists as type-only, only
//! `Iterator` has a value in some TypeScript 6.0.3 lib: `es2025.iterator`
//! (also named `esnext.iterator`) declares `abstract class Iterator`, and
//! `es2025`, `es2025.full`, `esnext` and `esnext.full` reference it. ngtsc then writes `type: Iterator` for a
//! constructor parameter of that type (full, partial and JIT, checked with
//! @angular/compiler-cli 22.3.0), and `type: undefined` under the ES2022 lib
//! the Angular CLI sets up.
//!
//! Without `lib`, TypeScript picks the default lib of `target`
//! (`lib.es2025.full.d.ts` for ES2025, `lib.esnext.full.d.ts` for ESNext).
//! A missing `target` counts as ES2022: the Angular CLI raises any `target`
//! below ES2022, or none, to ES2022 (`transformCompilerOptions` in
//! @angular/build 22.3.0).

use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};
use std::time::SystemTime;

use oxc_allocator::Allocator;
use oxc_ast::ast::{Expression, ObjectExpression, ObjectPropertyKind, PropertyKey};
use oxc_span::SourceType;
use rustc_hash::FxHashMap;

/// The libs in which `Iterator` has a value (TypeScript 6.0.3's `libMap`
/// maps `esnext.iterator` to `lib.es2025.iterator.d.ts`).
const ITERATOR_VALUE_LIBS: [&str; 6] =
    ["es2025", "es2025.full", "es2025.iterator", "esnext", "esnext.full", "esnext.iterator"];

/// Bounds the `extends` chain followed.
const MAX_EXTENDS: usize = 32;

/// Tsconfig path -> (when it was last changed, whether `Iterator` has a
/// value), so each transform doesn't read the chain again.
type Cache = FxHashMap<PathBuf, (Option<SystemTime>, IteratorValue)>;

/// Whether `Iterator` has a value under a tsconfig.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) struct IteratorValue {
    /// What the configs read give (`false` when none could be read).
    pub has_value: bool,
    /// Whether every config of the chain was read: otherwise `has_value` is
    /// a guess.
    pub known: bool,
}

static CACHE: LazyLock<Mutex<Cache>> = LazyLock::new(Mutex::default);

/// Whether the global `Iterator` has a value under the tsconfig at `path`.
/// `false` when it can't be read.
pub(crate) fn iterator_has_value(path: &Path) -> IteratorValue {
    let modified = std::fs::metadata(path).and_then(|meta| meta.modified()).ok();
    if let Some((stamp, value)) =
        CACHE.lock().unwrap_or_else(PoisonError::into_inner).get(path).copied()
        && stamp == modified
    {
        return value;
    }
    let (options, known) = read_options(path);
    let has_value = match (&options.lib, &options.target) {
        (Some(libs), _) => libs.iter().any(|lib| ITERATOR_VALUE_LIBS.contains(&lib.as_str())),
        (None, Some(target)) => matches!(target.as_str(), "es2025" | "esnext"),
        (None, None) => false,
    };
    let value = IteratorValue { has_value, known };
    CACHE
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .insert(path.to_path_buf(), (modified, value));
    value
}

/// The `lib` and `target` a tsconfig ends up with, lowercased.
#[derive(Default)]
struct LibOptions {
    lib: Option<Vec<String>>,
    target: Option<String>,
}

/// `lib` and `target` of the tsconfig at `path`, each from the first config
/// of the chain that sets it: the file itself, then its `extends` (the last
/// of an array first, as TypeScript applies them in order). Also whether
/// every config that could set them was read: `false` when one can't be
/// read or parsed, or an `extends` entry can't be resolved.
fn read_options(path: &Path) -> (LibOptions, bool) {
    let mut options = LibOptions::default();
    let mut complete = true;
    let mut pending = vec![path.to_path_buf()];
    let mut read = 0;
    while let Some(file) = pending.pop() {
        if options.lib.is_some() && options.target.is_some() {
            break;
        }
        read += 1;
        if read > MAX_EXTENDS {
            complete = false;
            break;
        }
        let Some(config) = std::fs::read_to_string(&file).ok().and_then(|text| parse_config(&text))
        else {
            complete = false;
            continue;
        };
        if options.lib.is_none() {
            options.lib = config.lib;
        }
        if options.target.is_none() {
            options.target = config.target;
        }
        let dir = file.parent().unwrap_or_else(|| Path::new(""));
        // Pushed in order, so the last `extends` entry is read first.
        for spec in &config.extends {
            match resolve_extends(dir, spec) {
                Some(file) => pending.push(file),
                None => complete = false,
            }
        }
    }
    (options, complete)
}

/// What one tsconfig file sets.
struct Config {
    lib: Option<Vec<String>>,
    target: Option<String>,
    extends: Vec<String>,
}

/// Read a tsconfig: JSON with comments and trailing commas, which parses as
/// a JavaScript expression.
fn parse_config(text: &str) -> Option<Config> {
    let allocator = Allocator::default();
    let wrapped = format!("({text}\n)");
    let expr =
        oxc_parser::Parser::new(&allocator, &wrapped, SourceType::mjs()).parse_expression().ok()?;
    let Expression::ObjectExpression(root) = expr.without_parentheses() else { return None };
    let options = match property(root, "compilerOptions") {
        Some(Expression::ObjectExpression(options)) => Some(options),
        _ => None,
    };
    let string = |expr: &Expression<'_>| match expr {
        Expression::StringLiteral(s) => s.value.as_str().map(str::to_string),
        _ => None,
    };
    let lib = options.and_then(|options| match property(options, "lib")? {
        Expression::ArrayExpression(array) => Some(
            array
                .elements
                .iter()
                .filter_map(|element| element.as_expression().and_then(string))
                .map(|lib| normalize_lib(&lib))
                .collect(),
        ),
        _ => None,
    });
    let target = options
        .and_then(|options| property(options, "target"))
        .and_then(string)
        .map(|target| target.to_ascii_lowercase());
    let extends = match property(root, "extends") {
        Some(Expression::ArrayExpression(array)) => array
            .elements
            .iter()
            .filter_map(|element| element.as_expression().and_then(string))
            .collect(),
        Some(expr) => string(expr).into_iter().collect(),
        None => Vec::new(),
    };
    Some(Config { lib, target, extends })
}

/// `es2022`, also when written `ES2022` or `lib.es2022.d.ts`.
fn normalize_lib(lib: &str) -> String {
    let lib = lib.to_ascii_lowercase();
    lib.strip_prefix("lib.")
        .and_then(|l| l.strip_suffix(".d.ts"))
        .map_or(lib.clone(), str::to_string)
}

/// The value of the last property `name` of `object`.
fn property<'b, 'a>(object: &'b ObjectExpression<'a>, name: &str) -> Option<&'b Expression<'a>> {
    object.properties.iter().rev().find_map(|property| match property {
        ObjectPropertyKind::ObjectProperty(property) => {
            let key = match &property.key {
                PropertyKey::StaticStringLiteral(s) => s.value.as_str(),
                PropertyKey::StaticIdentifier(id) => Some(id.name.as_str()),
                _ => None,
            };
            (key == Some(name)).then_some(&property.value)
        }
        _ => None,
    })
}

/// The file an `extends` entry names, from the directory `dir` of the
/// config that has it: a path (`.json` added when missing), or a package's
/// config (its `tsconfig.json` when only the package is named).
fn resolve_extends(dir: &Path, spec: &str) -> Option<PathBuf> {
    let is_path =
        spec.starts_with("./") || spec.starts_with("../") || Path::new(spec).is_absolute();
    if is_path {
        let file = dir.join(spec);
        if file.is_file() {
            return Some(file);
        }
        let with_json = dir.join(format!("{spec}.json"));
        return with_json.is_file().then_some(with_json);
    }
    let resolver = oxc_resolver::Resolver::new(oxc_resolver::ResolveOptions {
        extensions: vec![".json".into()],
        main_files: vec!["tsconfig".into()],
        ..Default::default()
    });
    resolver
        .resolve(dir, spec)
        .or_else(|_| resolver.resolve(dir, &format!("{spec}/tsconfig.json")))
        .ok()
        .map(|resolution| resolution.full_path())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_lib_and_target_through_extends() {
        let dir = tempfile::TempDir::new().unwrap();
        let write = |name: &str, text: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, text).unwrap();
            path
        };
        write("base.json", "{ /* c */ \"compilerOptions\": { \"lib\": [\"ESNext\", \"dom\",], } }");
        let child = write(
            "tsconfig.json",
            "{ \"extends\": \"./base\", \"compilerOptions\": { \"target\": \"ES2022\" } }",
        );
        let known = |has_value| IteratorValue { has_value, known: true };
        assert_eq!(iterator_has_value(&child), known(true));
        let es2022 = write(
            "es2022.json",
            "{ \"extends\": \"./base.json\", \"compilerOptions\": { \"lib\": [\"es2022\"] } }",
        );
        assert_eq!(iterator_has_value(&es2022), known(false));
        let target = write("target.json", "{ \"compilerOptions\": { \"target\": \"ESNext\" } }");
        assert_eq!(iterator_has_value(&target), known(true));
        let none = write("none.json", "{}");
        assert_eq!(iterator_has_value(&none), known(false));
        // A config that can't be read, or whose `extends` can't be, gives a
        // guess.
        let guess = |has_value| IteratorValue { has_value, known: false };
        assert_eq!(iterator_has_value(&dir.path().join("missing.json")), guess(false));
        let broken = write(
            "broken.json",
            "{ \"extends\": \"./missing\", \"compilerOptions\": { \"lib\": [\"esnext\"] } }",
        );
        assert_eq!(iterator_has_value(&broken), guess(true));
    }
}
