//! `TransformOptions::file_replacements`: when the cross-file analysis reads
//! another file (`resolve_imported_values`), a module that resolves to a
//! replaced file reads the replacement instead, like the Angular CLI's
//! compiler host (`fileReplacements` in `angular.json`). The replacement's own
//! imports resolve from its directory, and it is the dependency reported.

#![cfg(feature = "cross_file_elision")]

use std::collections::HashMap;
use std::path::{Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    ResolvedResources, TransformOptions, TransformResult, extract_component_resource_urls,
    transform_angular_file,
};
use tempfile::TempDir;

fn write(dir: &Path, name: &str, content: &str) -> PathBuf {
    let path = dir.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, content).unwrap();
    path
}

/// An app whose `env.ts` is replaced by `replacements/env.prod.ts`, which
/// imports `./suffix` from its own directory (there is no `app/suffix.ts`).
fn app() -> TempDir {
    let dir = TempDir::new().unwrap();
    write(
        dir.path(),
        "app/env.ts",
        "export const TPL = 'DEV_TEMPLATE';\n\
         export const URL = './dev.html';\n\
         export enum Mode { A = 1 }\n",
    );
    write(
        dir.path(),
        "app/replacements/env.prod.ts",
        "import { SUFFIX } from './suffix';\n\
         export const TPL = 'PROD_TEMPLATE' + SUFFIX;\n\
         export const URL = './prod.html';\n\
         export const enum Mode { A = 1 }\n",
    );
    write(dir.path(), "app/replacements/suffix.ts", "export const SUFFIX = '_SUFFIX';\n");
    dir
}

/// `app/env.ts` -> `app/replacements/env.prod.ts`, spelled through the temp
/// dir as given (on macOS a link: `/var` -> `/private/var`).
fn replacements(dir: &TempDir) -> HashMap<PathBuf, PathBuf> {
    HashMap::from([(
        dir.path().join("app/env.ts"),
        dir.path().join("app/replacements/env.prod.ts"),
    )])
}

/// [`replacements`] as the Vite plugin sends them: real paths.
fn real_replacements(dir: &TempDir) -> HashMap<PathBuf, PathBuf> {
    replacements(dir)
        .into_iter()
        .map(|(from, to)| (from.canonicalize().unwrap(), to.canonicalize().unwrap()))
        .collect()
}

fn options(dir: &TempDir) -> TransformOptions {
    TransformOptions {
        resolve_imported_values: true,
        file_replacements: Some(replacements(dir)),
        ..Default::default()
    }
}

fn transform_with(
    dir: &TempDir,
    source: &str,
    options: &TransformOptions,
    resources: Option<&ResolvedResources>,
) -> TransformResult {
    let path = write(dir.path(), "app/test.ts", source);
    let allocator = Allocator::default();
    transform_angular_file(&allocator, path.to_str().unwrap(), source, Some(options), resources)
}

fn transform(dir: &TempDir, source: &str, options: &TransformOptions) -> TransformResult {
    transform_with(dir, source, options, None)
}

fn errors(result: &TransformResult) -> String {
    result.diagnostics.iter().map(ToString::to_string).collect::<Vec<_>>().join("\n")
}

/// Whether `result` reports `file` (`dir`-relative) as a dependency, comparing
/// canonical paths (macOS `/private/var`, Windows `\\?\` and 8.3 names).
fn has_dependency(result: &TransformResult, dir: &TempDir, file: &str) -> bool {
    let file = std::fs::canonicalize(dir.path().join(file)).unwrap();
    result.dependencies.iter().any(|dep| std::fs::canonicalize(dep).is_ok_and(|dep| dep == file))
}

const TEMPLATE_FROM_ENV: &str = "import { Component } from '@angular/core';
import { TPL } from './env';
@Component({ selector: 'a-cmp', template: TPL })
export class A {}
";

/// (A) An imported `template` comes from the replacement, which reads its own
/// `./suffix`.
#[test]
fn imported_value_comes_from_the_replacement() {
    let dir = app();
    let result = transform(&dir, TEMPLATE_FROM_ENV, &options(&dir));

    assert!(!result.has_errors(), "{}", errors(&result));
    assert!(result.code.contains("PROD_TEMPLATE_SUFFIX"), "{}", result.code);
    assert!(!result.code.contains("DEV_TEMPLATE"), "{}", result.code);
    assert!(
        has_dependency(&result, &dir, "app/replacements/env.prod.ts"),
        "{:?}",
        result.dependencies
    );
    assert!(
        has_dependency(&result, &dir, "app/replacements/suffix.ts"),
        "{:?}",
        result.dependencies
    );
    assert!(!has_dependency(&result, &dir, "app/env.ts"), "{:?}", result.dependencies);
}

/// (A) The exports of `import * as host` (`{ ...host }`) are the
/// replacement's.
#[test]
fn namespace_spread_comes_from_the_replacement() {
    let dir = app();
    write(dir.path(), "app/host.ts", "export const role = 'DEV_ROLE';\n");
    write(dir.path(), "app/replacements/host.prod.ts", "export const role = 'PROD_ROLE';\n");
    let options = TransformOptions {
        file_replacements: Some(HashMap::from([(
            dir.path().join("app/host.ts"),
            dir.path().join("app/replacements/host.prod.ts"),
        )])),
        ..options(&dir)
    };
    let source = "import { Component } from '@angular/core';
import * as host from './host';
@Component({ selector: 'a-cmp', template: '', host: { ...host } })
export class A {}
";
    let result = transform(&dir, source, &options);

    assert!(!result.has_errors(), "{}", errors(&result));
    assert!(result.code.contains("PROD_ROLE"), "{}", result.code);
    assert!(!result.code.contains("DEV_ROLE"), "{}", result.code);
    assert!(!has_dependency(&result, &dir, "app/host.ts"), "{:?}", result.dependencies);
}

/// (B) An imported `templateUrl` is the replacement's, both when the build
/// tool asks which URLs to read and in the transform.
#[test]
fn imported_template_url_comes_from_the_replacement() {
    let dir = app();
    let source = "import { Component } from '@angular/core';
import { URL } from './env';
@Component({ selector: 'a-cmp', templateUrl: URL })
export class A {}
";
    let path = write(dir.path(), "app/test.ts", source);
    let options = options(&dir);
    let allocator = Allocator::default();
    let urls =
        extract_component_resource_urls(&allocator, path.to_str().unwrap(), source, Some(&options));
    assert_eq!(urls.template_urls, vec!["./prod.html"]);

    let resources = ResolvedResources {
        templates: HashMap::from([("./prod.html".to_string(), "PROD_HTML".to_string())]),
        styles: HashMap::new(),
    };
    let result = transform_with(&dir, source, &options, Some(&resources));
    assert!(!result.has_errors(), "{}", errors(&result));
    assert!(result.code.contains("PROD_HTML"), "{}", result.code);
}

/// (C) A constructor parameter typed by an enum the replacement declares
/// `const` gets `type: undefined`, read through the `.d.ts`-aware resolver.
#[test]
fn const_enum_comes_from_the_replacement() {
    let dir = app();
    let source = "import { Injectable, Inject } from '@angular/core';
import { Mode } from './env';
@Injectable()
export class Svc {
  constructor(@Inject('M') m: Mode) {}
}
";
    let compact = |code: &str| code.chars().filter(|c| !c.is_whitespace()).collect::<String>();

    let original = TransformOptions { resolve_imported_values: true, ..Default::default() };
    let result = transform(&dir, source, &original);
    assert!(!result.has_errors(), "{}", errors(&result));
    assert!(compact(&result.code).contains("{type:i1.Mode,"), "{}", result.code);

    let result = transform(&dir, source, &options(&dir));
    assert!(!result.has_errors(), "{}", errors(&result));
    assert!(compact(&result.code).contains("{type:undefined,"), "{}", result.code);
    assert!(
        has_dependency(&result, &dir, "app/replacements/env.prod.ts"),
        "{:?}",
        result.dependencies
    );
    assert!(!has_dependency(&result, &dir, "app/env.ts"), "{:?}", result.dependencies);
}

/// (D) A map that names no file read changes nothing, and neither does any
/// map without `resolve_imported_values`.
#[test]
fn output_does_not_change_without_a_matching_replacement() {
    let dir = app();
    let without = TransformOptions { resolve_imported_values: true, ..Default::default() };
    let unrelated = TransformOptions {
        file_replacements: Some(HashMap::from([(
            dir.path().join("app/other.ts"),
            dir.path().join("app/replacements/env.prod.ts"),
        )])),
        ..without.clone()
    };
    let a = transform(&dir, TEMPLATE_FROM_ENV, &without);
    let b = transform(&dir, TEMPLATE_FROM_ENV, &unrelated);
    assert!(a.code.contains("DEV_TEMPLATE"), "{}", a.code);
    assert_eq!(a.code, b.code);
    let (mut a_deps, mut b_deps) = (a.dependencies, b.dependencies);
    a_deps.sort();
    b_deps.sort();
    assert_eq!(a_deps, b_deps);

    let off = TransformOptions::default();
    let off_with_map =
        TransformOptions { file_replacements: Some(replacements(&dir)), ..off.clone() };
    let a = transform(&dir, TEMPLATE_FROM_ENV, &off);
    let b = transform(&dir, TEMPLATE_FROM_ENV, &off_with_map);
    assert!(!a.code.contains("PROD_TEMPLATE"), "{}", a.code);
    assert_eq!(errors(&a), errors(&b));
    assert_eq!(a.code, b.code);
}

/// (E) Through a barrel: `export *`, a named re-export, and a named re-export
/// with an absolute specifier.
#[test]
fn barrel_re_exports_read_the_replacement() {
    for name in ["export *", "named", "absolute"] {
        let dir = app();
        let barrel = match name {
            "export *" => "export * from './env';\n".to_string(),
            "named" => "export { TPL } from './env';\n".to_string(),
            // As written, through the temp dir's link on macOS.
            _ => format!("export {{ TPL }} from {:?};\n", dir.path().join("app/env.ts")),
        };
        write(dir.path(), "app/barrel.ts", &barrel);
        let source = TEMPLATE_FROM_ENV.replace("'./env'", "'./barrel'");
        // Real-path keys, as the plugin sends: the absolute specifier above
        // is written through the link, and must still match.
        let options =
            TransformOptions { file_replacements: Some(real_replacements(&dir)), ..options(&dir) };
        let result = transform(&dir, &source, &options);

        assert!(!result.has_errors(), "{name}: {}", errors(&result));
        assert!(result.code.contains("PROD_TEMPLATE_SUFFIX"), "{name}: {}", result.code);
        assert!(!result.code.contains("DEV_TEMPLATE"), "{name}: {}", result.code);
        assert!(
            has_dependency(&result, &dir, "app/barrel.ts"),
            "{name}: {:?}",
            result.dependencies
        );
        assert!(!has_dependency(&result, &dir, "app/env.ts"), "{name}: {:?}", result.dependencies);
    }
}

/// One level only, like the CLI, also through an `export *` barrel: with
/// `env.ts` and `env.prod.ts` replacing each other, `./env` reads `env.prod.ts`.
#[test]
fn star_re_export_is_replaced_once() {
    let dir = app();
    write(dir.path(), "app/barrel.ts", "export * from './env';\n");
    let source = TEMPLATE_FROM_ENV.replace("'./env'", "'./barrel'");
    let mut swap = real_replacements(&dir);
    let (from, to) = swap.iter().next().map(|(k, v)| (k.clone(), v.clone())).unwrap();
    swap.insert(to, from);
    let options = TransformOptions { file_replacements: Some(swap), ..options(&dir) };
    let result = transform(&dir, &source, &options);

    assert!(!result.has_errors(), "{}", errors(&result));
    assert!(result.code.contains("PROD_TEMPLATE_SUFFIX"), "{}", result.code);
    assert!(!result.code.contains("DEV_TEMPLATE"), "{}", result.code);
}
