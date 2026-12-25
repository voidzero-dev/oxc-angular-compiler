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
//! @angular/build 22.3.0). Only with a `module` of Node.js, which the CLI
//! doesn't use, it is what TypeScript derives (see [`module_has_iterator`]).
//!
//! Also [`isolated_modules`], [`import_helpers`] and
//! [`use_define_for_class_fields`], which oxc_resolver's tsconfig leaves out.

use std::path::{Path, PathBuf};
use std::sync::{LazyLock, Mutex, PoisonError};

use oxc_allocator::Allocator;
use oxc_ast::ast::{Expression, ObjectExpression, ObjectPropertyKind, PropertyKey};
use oxc_span::SourceType;
use rustc_hash::FxHashMap;

use crate::util::file_stamp::FileStamp;
use crate::util::read_text::{Resolver, read_text};

/// The libs in which `Iterator` has a value (TypeScript 6.0.3's `libMap`
/// maps `esnext.iterator` to `lib.es2025.iterator.d.ts`).
const ITERATOR_VALUE_LIBS: [&str; 6] =
    ["es2025", "es2025.full", "es2025.iterator", "esnext", "esnext.full", "esnext.iterator"];

/// Bounds the `extends` chain followed.
const MAX_EXTENDS: usize = 32;

/// Files, each with its [`FileStamp`] when it was read.
type StampedPaths = Vec<(PathBuf, Option<FileStamp>)>;

/// What one read of a tsconfig chain found, and each file it read with its
/// [`FileStamp`] then.
struct Entry {
    values: Values,
    files: StampedPaths,
}

/// Tsconfig path -> what its chain gave, so each transform doesn't read the
/// chain again while none of its files changed.
type Cache = FxHashMap<PathBuf, Entry>;

/// What this module reads from a tsconfig.
#[derive(Clone, Copy)]
struct Values {
    iterator: IteratorValue,
    /// `iterator` with TypeScript 6.
    iterator_in_typescript_6: IteratorValue,
    isolated_modules: bool,
    import_helpers: bool,
    use_define_for_class_fields: Option<bool>,
    experimental_decorators: Option<bool>,
}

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

/// Whether the global `Iterator` has a value under the tsconfig at `path`, for
/// TypeScript 6 or an older version. `false` when it can't be read.
pub(crate) fn iterator_has_value(path: &Path, typescript_6: bool) -> IteratorValue {
    let values = options_of(path);
    if typescript_6 { values.iterator_in_typescript_6 } else { values.iterator }
}

/// Whether the tsconfig at `path` sets `isolatedModules`. `false` when it
/// can't be read.
pub fn isolated_modules(path: &Path) -> bool {
    options_of(path).isolated_modules
}

/// Whether the tsconfig at `path` sets `importHelpers`. `false` when it
/// can't be read.
pub fn import_helpers(path: &Path) -> bool {
    options_of(path).import_helpers
}

/// `useDefineForClassFields` under the tsconfig at `path`: without it, whether
/// `target` is ES2022 or newer, as in TypeScript. A missing `target` counts as
/// an older one, whatever `module` is, as for Vite's TypeScript transform and
/// the Angular CLI (which then raises it to ES2022). `None` when a config that could set them can't
/// be read.
pub(crate) fn use_define_for_class_fields(path: &Path) -> Option<bool> {
    options_of(path).use_define_for_class_fields
}

/// `experimentalDecorators` under the tsconfig at `path`, `false` without it.
/// `None` when a config that could set it can't be read.
pub(crate) fn experimental_decorators(path: &Path) -> Option<bool> {
    options_of(path).experimental_decorators
}

fn options_of(path: &Path) -> Values {
    if let Some(entry) = CACHE.lock().unwrap_or_else(PoisonError::into_inner).get(path)
        && entry.files.iter().all(|(file, read_at)| FileStamp::of(file) == *read_at)
    {
        return entry.values;
    }
    let (options, known, files) = read_options(path);
    let lib = options.lib.flatten();
    let target = options.target.flatten();
    let has_value = |typescript_6| match (&lib, &target) {
        (Some(libs), _) => libs.iter().any(|lib| ITERATOR_VALUE_LIBS.contains(&lib.as_str())),
        (None, Some(target)) => matches!(target.as_str(), "es2025" | "esnext"),
        (None, None) => options
            .module
            .as_ref()
            .and_then(Option::as_deref)
            .is_some_and(|module| module_has_iterator(module, typescript_6)),
    };
    let use_define_for_class_fields =
        options.use_define_for_class_fields.flatten().or_else(|| match &target {
            Some(target) => Some(is_es2022_or_newer(target)),
            None => known.then_some(false),
        });
    let values = Values {
        iterator: IteratorValue { has_value: has_value(false), known },
        iterator_in_typescript_6: IteratorValue { has_value: has_value(true), known },
        isolated_modules: options.isolated_modules.flatten().unwrap_or_default(),
        import_helpers: options.import_helpers.flatten().unwrap_or_default(),
        use_define_for_class_fields,
        experimental_decorators: options
            .experimental_decorators
            .map(Option::unwrap_or_default)
            .or_else(|| known.then_some(false)),
    };
    let mut cache = CACHE.lock().unwrap_or_else(PoisonError::into_inner);
    match files {
        Some(files) => {
            cache.insert(path.to_path_buf(), Entry { values, files });
        }
        // An `extends` that names no file yet: read the chain again next time.
        None => {
            cache.remove(path);
        }
    }
    values
}

/// Whether `Iterator` has a value with `module` and neither `lib` nor `target`.
/// TypeScript 5 derives the target from it: ESNext for `nodenext`, ES2022 or
/// ES2023 for `node16` to `node20`, none of which declares one. TypeScript 6
/// takes ES2025.
fn module_has_iterator(module: &str, typescript_6: bool) -> bool {
    match module {
        "nodenext" => true,
        "node16" | "node18" | "node20" => typescript_6,
        _ => false,
    }
}

/// Whether `target`, in lower case, is `es2022` to `es20..` or `esnext`.
fn is_es2022_or_newer(target: &str) -> bool {
    match target.strip_prefix("es") {
        Some("next") => true,
        Some(year) => year.parse::<u32>().is_ok_and(|year| year >= 2022),
        None => false,
    }
}

/// A compiler option in a config: `None` where the config doesn't have it,
/// `Some(None)` for a `null`, or a value of another type. TypeScript takes the
/// option as unset then, whatever a base config says.
type Setting<T> = Option<Option<T>>;

/// The `lib`, `target` and `module` of a tsconfig, lowercased, and its
/// `isolatedModules`, `importHelpers`, `useDefineForClassFields` and
/// `experimentalDecorators`.
#[derive(Default)]
struct LibOptions {
    lib: Setting<Vec<String>>,
    target: Setting<String>,
    module: Setting<String>,
    isolated_modules: Setting<bool>,
    import_helpers: Setting<bool>,
    use_define_for_class_fields: Setting<bool>,
    experimental_decorators: Setting<bool>,
}

/// The options of the tsconfig at `path`, each from the first config
/// of the chain that sets it: the file itself, then its `extends` (the last
/// of an array first, as TypeScript applies them in order). Also whether
/// every config that could set `lib` and `target` was read (`false` when one
/// can't be read or parsed, or an `extends` entry can't be resolved), and the
/// files read with their stamps before reading, or `None` when an `extends`
/// names no file: no stamp would see that file appear.
fn read_options(path: &Path) -> (LibOptions, bool, Option<StampedPaths>) {
    let mut options = LibOptions::default();
    let mut complete = true;
    let mut files = Some(Vec::new());
    let mut pending = vec![path.to_path_buf()];
    let mut read = 0;
    while let Some(file) = pending.pop() {
        let lib_is_known = options.lib.is_some() && options.target.is_some();
        if lib_is_known
            && options.isolated_modules.is_some()
            && options.import_helpers.is_some()
            && options.use_define_for_class_fields.is_some()
            && options.experimental_decorators.is_some()
        {
            break;
        }
        read += 1;
        if read > MAX_EXTENDS {
            complete &= lib_is_known;
            break;
        }
        // Stamped before reading: an edit made while reading is seen next time.
        let read_at = FileStamp::of(&file);
        let text = read_text(&file);
        if let Some(files) = &mut files {
            files.push((file.clone(), read_at));
        }
        let Some(config) = text.ok().and_then(|text| parse_config(&text)) else {
            complete &= lib_is_known;
            continue;
        };
        let Config { options: set, extends } = config;
        options = LibOptions {
            lib: options.lib.or(set.lib),
            target: options.target.or(set.target),
            module: options.module.or(set.module),
            isolated_modules: options.isolated_modules.or(set.isolated_modules),
            import_helpers: options.import_helpers.or(set.import_helpers),
            use_define_for_class_fields: options
                .use_define_for_class_fields
                .or(set.use_define_for_class_fields),
            experimental_decorators: options
                .experimental_decorators
                .or(set.experimental_decorators),
        };
        let dir = file.parent().unwrap_or_else(|| Path::new(""));
        // Pushed in order, so the last `extends` entry is read first.
        for spec in &extends {
            match resolve_extends(dir, spec) {
                Some(base) => pending.push(base),
                None => {
                    complete &= lib_is_known;
                    files = None;
                }
            }
        }
    }
    (options, complete, files)
}

/// What one tsconfig file sets.
struct Config {
    options: LibOptions,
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
    let option = |name| options.and_then(|options| property(options, name));
    let lib = option("lib").map(|lib| match lib {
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
    let lowercased =
        |name| option(name).map(|value| string(value).map(|value| value.to_ascii_lowercase()));
    let boolean = |name| {
        option(name).map(|value| match value {
            Expression::BooleanLiteral(value) => Some(value.value),
            _ => None,
        })
    };
    let options = LibOptions {
        lib,
        target: lowercased("target"),
        module: lowercased("module"),
        isolated_modules: boolean("isolatedModules"),
        import_helpers: boolean("importHelpers"),
        use_define_for_class_fields: boolean("useDefineForClassFields"),
        experimental_decorators: boolean("experimentalDecorators"),
    };
    let extends = match property(root, "extends") {
        Some(Expression::ArrayExpression(array)) => array
            .elements
            .iter()
            .filter_map(|element| element.as_expression().and_then(string))
            .collect(),
        Some(expr) => string(expr).into_iter().collect(),
        None => Vec::new(),
    };
    Some(Config { options, extends })
}

/// `es2022`, also when written `ES2022` or `lib.es2022.d.ts`.
fn normalize_lib(lib: &str) -> String {
    let lib = lib.to_ascii_lowercase();
    lib.strip_prefix("lib.")
        .and_then(|l| l.strip_suffix(".d.ts"))
        .map_or(lib.clone(), str::to_string)
}

/// The value of the last property `name` of `object`.
pub(super) fn property<'b, 'a>(
    object: &'b ObjectExpression<'a>,
    name: &str,
) -> Option<&'b Expression<'a>> {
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
/// config (when only the package is named, the file its package.json names as
/// `tsconfig`, else its `tsconfig.json`).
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
    let resolver = Resolver::new(oxc_resolver::ResolveOptions {
        extensions: vec![".json".into()],
        main_fields: vec!["tsconfig".into()],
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
        assert_eq!(iterator_has_value(&child, true), known(true));
        let es2022 = write(
            "es2022.json",
            "{ \"extends\": \"./base.json\", \"compilerOptions\": { \"lib\": [\"es2022\"] } }",
        );
        assert_eq!(iterator_has_value(&es2022, true), known(false));
        let target = write("target.json", "{ \"compilerOptions\": { \"target\": \"ESNext\" } }");
        assert_eq!(iterator_has_value(&target, true), known(true));
        let none = write("none.json", "{}");
        assert_eq!(iterator_has_value(&none, true), known(false));
        // A config that can't be read, or whose `extends` can't be, gives a
        // guess.
        let guess = |has_value| IteratorValue { has_value, known: false };
        assert_eq!(iterator_has_value(&dir.path().join("missing.json"), true), guess(false));
        let broken = write(
            "broken.json",
            "{ \"extends\": \"./missing\", \"compilerOptions\": { \"lib\": [\"esnext\"] } }",
        );
        assert_eq!(iterator_has_value(&broken, true), guess(true));
        // Saved as Windows-1252, as TypeScript reads it too.
        let windows_1252 = dir.path().join("windows-1252.json");
        let text = b"{ // gr\xf6\xdfe\n\"compilerOptions\": { \"lib\": [\"esnext\"] } }";
        std::fs::write(&windows_1252, text).unwrap();
        assert_eq!(iterator_has_value(&windows_1252, true), known(true));
    }

    /// Checked with `Iterator` as a value under TypeScript 5.6.3, 5.8.3, 5.9.3
    /// and 6.0.3.
    #[test]
    fn derives_the_target_from_a_module_of_node() {
        for (options, older, typescript_6) in [
            ("\"module\": \"Node16\"", false, true),
            ("\"module\": \"node18\"", false, true),
            ("\"module\": \"node20\"", false, true),
            ("\"module\": \"NodeNext\"", true, true),
            ("\"module\": \"nodenext\", \"target\": \"es2022\"", false, false),
            ("\"module\": \"nodenext\", \"lib\": [\"es2024\"]", false, false),
            ("\"module\": \"node16\", \"target\": \"esnext\"", true, true),
            ("\"module\": \"esnext\"", false, false),
        ] {
            let dir = tempfile::TempDir::new().unwrap();
            let base = dir.path().join("base.json");
            let path = dir.path().join("tsconfig.json");
            std::fs::write(&base, format!("{{ \"compilerOptions\": {{ {options} }} }}")).unwrap();
            std::fs::write(&path, "{ \"extends\": \"./base.json\" }").unwrap();
            let known = |has_value| IteratorValue { has_value, known: true };
            assert_eq!(iterator_has_value(&path, false), known(older), "{options}");
            assert_eq!(iterator_has_value(&path, true), known(typescript_6), "{options}");
        }
    }

    #[test]
    fn reads_isolated_modules_through_extends() {
        let dir = tempfile::TempDir::new().unwrap();
        let write = |name: &str, text: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, text).unwrap();
            path
        };
        let base = write("base.json", "{ \"compilerOptions\": { \"isolatedModules\": true } }");
        assert!(isolated_modules(&base));
        // `lib` and `target` are known already: the base is still read.
        let child = write(
            "tsconfig.json",
            "{ \"extends\": \"./base.json\", \"compilerOptions\": { \"lib\": [], \"target\": \"es2022\" } }",
        );
        assert!(isolated_modules(&child));
        let off = write(
            "off.json",
            "{ \"extends\": \"./base.json\", \"compilerOptions\": { \"isolatedModules\": false } }",
        );
        assert!(!isolated_modules(&off));
        assert!(!isolated_modules(&dir.path().join("missing.json")));
    }

    #[test]
    fn reads_use_define_for_class_fields_through_extends() {
        let dir = tempfile::TempDir::new().unwrap();
        let write = |name: &str, text: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, text).unwrap();
            path
        };
        write("off.json", "{ \"compilerOptions\": { \"useDefineForClassFields\": false } }");
        for (options, expected) in [
            ("", Some(false)),
            ("\"module\": \"nodenext\"", Some(false)),
            ("\"target\": \"ES2021\"", Some(false)),
            ("\"target\": \"es5\"", Some(false)),
            ("\"target\": \"ES2022\"", Some(true)),
            ("\"target\": \"es2025\"", Some(true)),
            ("\"target\": \"ESNext\"", Some(true)),
            ("\"target\": \"ES2015\", \"useDefineForClassFields\": true", Some(true)),
        ] {
            let path = write("a.json", &format!("{{ \"compilerOptions\": {{ {options} }} }}"));
            assert_eq!(use_define_for_class_fields(&path), expected, "{options}");
            std::fs::remove_file(&path).unwrap();
        }
        // `lib` and `target` are known already: the base is still read.
        let child = write(
            "child.json",
            "{ \"extends\": \"./off.json\", \"compilerOptions\": { \"lib\": [], \"target\": \"es2022\" } }",
        );
        assert_eq!(use_define_for_class_fields(&child), Some(false));
        assert_eq!(use_define_for_class_fields(&dir.path().join("missing.json")), None);
    }

    /// TypeScript 6.0.3 gives the default for each, not the value of the base.
    #[test]
    fn null_unsets_an_option_of_the_base() {
        let dir = tempfile::TempDir::new().unwrap();
        let write = |name: &str, text: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, text).unwrap();
            path
        };
        write(
            "base.json",
            r#"{ "compilerOptions": { "target": "ES2022", "lib": ["esnext"], "isolatedModules": true,
                 "importHelpers": true, "useDefineForClassFields": false } }"#,
        );
        let child = |name: &str, options: &str| {
            let text = format!(r#"{{ "extends": "./base", "compilerOptions": {{ {options} }} }}"#);
            write(name, &text)
        };
        let none = child("none.json", "");
        assert!(isolated_modules(&none) && import_helpers(&none));
        assert!(iterator_has_value(&none, true).has_value);
        assert_eq!(use_define_for_class_fields(&none), Some(false));
        let null = child(
            "null.json",
            r#""lib": null, "isolatedModules": null, "importHelpers": null, "useDefineForClassFields": null"#,
        );
        assert!(!isolated_modules(&null) && !import_helpers(&null));
        // By the `target` of the base.
        assert!(!iterator_has_value(&null, true).has_value);
        assert_eq!(use_define_for_class_fields(&null), Some(true));
    }

    /// `main` names the package's code, not a config.
    #[test]
    fn a_package_names_its_config_in_its_package_json() {
        let dir = tempfile::TempDir::new().unwrap();
        let write = |name: &str, text: &str| {
            let path = dir.path().join(name);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(&path, text).unwrap();
            path
        };
        let on = r#"{ "compilerOptions": { "importHelpers": true } }"#;
        write("node_modules/@acme/a/package.json", r#"{ "tsconfig": "./cfg/s.json" }"#);
        write("node_modules/@acme/a/cfg/s.json", on);
        write("node_modules/@acme/b/package.json", r#"{ "main": "./index.js" }"#);
        write("node_modules/@acme/b/index.js", "");
        write("node_modules/@acme/b/tsconfig.json", on);
        for package in ["a", "b"] {
            let text = format!(r#"{{ "extends": "@acme/{package}" }}"#);
            assert!(import_helpers(&write(&format!("{package}.json"), &text)), "{package}");
        }
    }

    /// An edit to a base config is seen, also when the tsconfig itself is
    /// unchanged, and so is a base config that appears after the first read.
    #[test]
    fn rereads_the_chain_when_a_base_changes() {
        let dir = tempfile::TempDir::new().unwrap();
        let write = |name: &str, text: &str| {
            let path = dir.path().join(name);
            std::fs::write(&path, text).unwrap();
            path
        };
        let child = write("tsconfig.json", "{ \"extends\": [\"./a.json\", \"./b.json\"] }");
        write("a.json", "{ \"compilerOptions\": { \"lib\": [\"esnext\"] } }");
        // `b.json` doesn't exist yet: `a.json` gives the lib.
        assert!(iterator_has_value(&child, true).has_value);
        write("b.json", "{ \"compilerOptions\": { \"lib\": [\"es2022\"] } }");
        assert!(!iterator_has_value(&child, true).has_value);
        // Same size: a later modification time.
        let b = write("b.json", "{ \"compilerOptions\": { \"lib\": [\"es2025\"] } }");
        let later = std::time::SystemTime::now() + std::time::Duration::from_secs(10);
        std::fs::File::options().write(true).open(&b).unwrap().set_modified(later).unwrap();
        assert!(iterator_has_value(&child, true).has_value);
    }
}
