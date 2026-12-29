//! How the cross-file reader (`resolve_imported_values`) reads modules with a
//! `tsconfig_path`, the way TypeScript resolves them under that tsconfig:
//!
//! - `compilerOptions.paths`, with or without `baseUrl` (TypeScript 4.1+
//!   takes them from the tsconfig's directory without one), also set in a
//!   base config it `extends`;
//! - a solution-style tsconfig (`files: []` plus `references`, as the root
//!   `tsconfig.json` of `ng new`): each file takes the `paths` of the
//!   referenced project whose `include` / `exclude` list it, as TypeScript
//!   picks a file's project;
//! - `customConditions` for the `.d.ts` a `const enum` is read from;
//! - a `paths` alias to a `.d.ts`, wherever the project is;
//! - `moduleSuffixes` and `rootDirs`;
//! - a tsconfig that can't be read or parsed, or that does not exist, is not
//!   used: relative imports are still read, and nothing fails or panics;
//! - a tsconfig reached through a symlinked directory works like its real
//!   path (the files a bundler hands over are real paths);
//! - an edited tsconfig is read again in the same process.

#![cfg(feature = "cross_file_elision")]

use std::path::{Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, TransformResult, transform_angular_file};
use tempfile::TempDir;

fn write(root: &Path, name: &str, content: &str) -> PathBuf {
    let path = root.join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, content).unwrap();
    path
}

/// A temporary directory by its real path (macOS `/var` -> `/private/var`),
/// as Vite hands over module ids: on Windows without the `\\?\` prefix
/// `canonicalize` adds (`windows_path_forms_pick_the_same_project` compiles
/// with it).
fn real_dir() -> (TempDir, PathBuf) {
    let dir = TempDir::new().unwrap();
    let root = std::fs::canonicalize(dir.path()).unwrap();
    let root = match root.to_str().and_then(|root| root.strip_prefix(r"\\?\")) {
        Some(local) if !local.starts_with(r"UNC\") => PathBuf::from(local),
        _ => root,
    };
    (dir, root)
}

const VALUES: &str =
    "export const SELECTOR = 'app-x';\nexport const enum Color { Red = 1, Green = 2 }\n";

/// A component reading a selector and a `const enum` member through `spec`.
fn component(spec: &str) -> String {
    format!(
        "import {{ Component }} from '@angular/core';\n\
         import {{ Color, SELECTOR }} from '{spec}';\n\
         @Component({{ selector: SELECTOR, template: '' }})\n\
         export class X {{ c = Color.Green; }}\n"
    )
}

fn compile(file: &Path, source: &str, tsconfig: Option<&Path>) -> TransformResult {
    let options = TransformOptions {
        resolve_imported_values: true,
        tsconfig_path: tsconfig.map(Path::to_path_buf),
        ..Default::default()
    };
    let allocator = Allocator::default();
    transform_angular_file(&allocator, file.to_str().unwrap(), source, Some(&options), None)
}

/// Whether `spec`, imported from `src/app/x.ts` under `root`, was read: the
/// selector and the `const enum` member come from the file it names.
fn reads(root: &Path, spec: &str, tsconfig: Option<&Path>) -> bool {
    let source = component(spec);
    let file = write(root, "src/app/x.ts", &source);
    let result = compile(&file, &source, tsconfig);
    let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    let read = code.contains(r#"selectors:[["app-x"]]"#) && code.contains("c=2/*Color.Green*/");
    assert_eq!(read, result.diagnostics.is_empty(), "{:?}\n{}", result.diagnostics, result.code);
    read
}

#[test]
fn paths_without_base_url_are_taken_from_the_tsconfig_dir() {
    let (_dir, root) = real_dir();
    write(&root, "src/app/shared/values.ts", VALUES);
    let tsconfig = write(
        &root,
        "tsconfig.json",
        r#"{ "compilerOptions": { "paths": { "@app/*": ["./src/app/*"] } } }"#,
    );
    assert!(reads(&root, "@app/shared/values", Some(&tsconfig)));
    assert!(!reads(&root, "@app/shared/values", None));
}

#[test]
fn paths_with_base_url() {
    let (_dir, root) = real_dir();
    write(&root, "src/app/shared/values.ts", VALUES);
    let tsconfig = write(
        &root,
        "tsconfig.json",
        r#"{ "compilerOptions": { "baseUrl": "./src", "paths": { "@app/*": ["app/*"] } } }"#,
    );
    assert!(reads(&root, "@app/shared/values", Some(&tsconfig)));
    // `baseUrl` alone also maps bare specifiers.
    assert!(reads(&root, "app/shared/values", Some(&tsconfig)));
}

/// Once a `paths` pattern matches, `baseUrl` is not tried, even when none
/// of its targets exist: TypeScript's `tryLoadModuleUsingPaths` returns
/// `{ value: undefined }` and `tryLoadModuleUsingOptionalResolutionSettings`
/// returns that without calling `tryLoadModuleUsingBaseUrl`.
#[test]
fn no_base_url_after_a_matching_paths_pattern() {
    let (_dir, root) = real_dir();
    write(&root, "src/app/shared/values.ts", VALUES);
    // A wildcard pattern matches every specifier.
    let tsconfig = write(
        &root,
        "tsconfig.json",
        r#"{ "compilerOptions": { "baseUrl": "./src", "paths": { "*": ["generated/*"] } } }"#,
    );
    assert!(!reads(&root, "app/shared/values", Some(&tsconfig)));

    // A pattern for this very specifier.
    let (_dir, root) = real_dir();
    write(&root, "src/app/shared/values.ts", VALUES);
    let tsconfig = write(
        &root,
        "tsconfig.json",
        r#"{ "compilerOptions": { "baseUrl": "./src", "paths": { "app/shared/values": ["./nowhere/values"] } } }"#,
    );
    assert!(!reads(&root, "app/shared/values", Some(&tsconfig)));
}

/// A `paths` target that exists wins over `baseUrl`.
#[test]
fn paths_target_wins_over_base_url() {
    let (_dir, root) = real_dir();
    write(&root, "src/app/shared/values.ts", &VALUES.replace("app-x", "app-base-url"));
    write(&root, "src/generated/app/shared/values.ts", VALUES);
    let tsconfig = write(
        &root,
        "tsconfig.json",
        r#"{ "compilerOptions": { "baseUrl": "./src", "paths": { "*": ["generated/*"] } } }"#,
    );
    assert!(reads(&root, "app/shared/values", Some(&tsconfig)));
}

#[test]
fn paths_from_an_extended_config() {
    let (_dir, root) = real_dir();
    write(&root, "src/app/shared/values.ts", VALUES);
    // Relative to the base config's directory, where `paths` is set.
    write(
        &root,
        "config/tsconfig.base.json",
        r#"{ "compilerOptions": { "paths": { "@app/*": ["../src/app/*"] } } }"#,
    );
    let tsconfig = write(
        &root,
        "tsconfig.json",
        // Comments and trailing commas, as tsconfigs have them.
        "{\n  // the shared options\n  \"extends\": \"./config/tsconfig.base.json\",\n}\n",
    );
    assert!(reads(&root, "@app/shared/values", Some(&tsconfig)));
}

/// The root `tsconfig.json` of `ng new`: compiler options (and here `paths`)
/// for every project, no files, and the app and spec projects as references.
#[test]
fn solution_style_tsconfig_with_paths_at_the_root() {
    let (_dir, root) = real_dir();
    write(&root, "src/app/shared/values.ts", VALUES);
    write(
        &root,
        "tsconfig.app.json",
        r#"{ "extends": "./tsconfig.json", "compilerOptions": { "types": [] }, "include": ["src/**/*.ts"] }"#,
    );
    write(
        &root,
        "tsconfig.spec.json",
        r#"{ "extends": "./tsconfig.json", "include": ["src/**/*.spec.ts"] }"#,
    );
    let tsconfig = write(
        &root,
        "tsconfig.json",
        r#"{
  "compilerOptions": { "target": "ES2022", "paths": { "@app/*": ["./src/app/*"] } },
  "files": [],
  "references": [{ "path": "./tsconfig.app.json" }, { "path": "./tsconfig.spec.json" }]
}"#,
    );
    assert!(reads(&root, "@app/shared/values", Some(&tsconfig)));
}

/// `paths` set only in the referenced app project, as `ng build` (which
/// compiles with `tsconfig.app.json`) sees them.
#[test]
fn solution_style_tsconfig_with_paths_in_a_reference() {
    let (_dir, root) = real_dir();
    write(&root, "src/app/shared/values.ts", VALUES);
    write(
        &root,
        "tsconfig.app.json",
        r#"{ "extends": "./tsconfig.json", "compilerOptions": { "paths": { "@app/*": ["./src/app/*"] } }, "include": ["src/**/*.ts"] }"#,
    );
    let tsconfig = write(
        &root,
        "tsconfig.json",
        r#"{ "compilerOptions": {}, "files": [], "references": [{ "path": "./tsconfig.app.json" }] }"#,
    );
    assert!(reads(&root, "@app/shared/values", Some(&tsconfig)));
}

/// The same, with the tsconfig named through a symlinked directory while the
/// compiled file has its real path.
#[cfg(unix)]
#[test]
fn tsconfig_through_a_symlinked_dir() {
    let (_dir, root) = real_dir();
    let project = root.join("project");
    write(&project, "src/app/shared/values.ts", VALUES);
    write(
        &project,
        "tsconfig.app.json",
        r#"{ "extends": "./tsconfig.json", "compilerOptions": { "paths": { "@app/*": ["./src/app/*"] } }, "include": ["src/**/*.ts"] }"#,
    );
    write(
        &project,
        "tsconfig.json",
        r#"{ "files": [], "references": [{ "path": "./tsconfig.app.json" }] }"#,
    );
    let link = root.join("link");
    std::os::unix::fs::symlink(&project, &link).unwrap();
    assert!(reads(&project, "@app/shared/values", Some(&link.join("tsconfig.json"))));
}

/// A relative `tsconfig_path` names the tsconfig under the current
/// directory at the time of the transform: after a `chdir`, the same
/// relative path is another project's tsconfig, and that one is read, not
/// the one cached for the first project.
///
/// The only test here that changes the current directory: the others give
/// absolute paths, so it can run beside them.
#[test]
fn relative_tsconfig_path_follows_the_current_directory() {
    struct RestoreDir(PathBuf);
    impl Drop for RestoreDir {
        fn drop(&mut self) {
            let _ = std::env::set_current_dir(&self.0);
        }
    }
    let _restore = RestoreDir(std::env::current_dir().unwrap());
    let selector = |root: &Path| {
        let source = component("@lib/values");
        let file = write(root, "src/app/x.ts", &source);
        let code: String = compile(&file, &source, Some(Path::new("tsconfig.json")))
            .code
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        code.split_once("selectors:[[\"")
            .map(|(_, rest)| rest.split('"').next().unwrap().to_string())
    };
    let project = |name: &str| {
        let (dir, root) = real_dir();
        write(&root, &format!("{name}/values.ts"), &VALUES.replace("app-x", name));
        write(
            &root,
            "tsconfig.json",
            &format!(r#"{{ "compilerOptions": {{ "paths": {{ "@lib/*": ["./{name}/*"] }} }} }}"#),
        );
        (dir, root)
    };
    let (_a, a) = project("app-a");
    let (_b, b) = project("app-b");
    std::env::set_current_dir(&a).unwrap();
    assert_eq!(selector(&a).as_deref(), Some("app-a"));
    std::env::set_current_dir(&b).unwrap();
    assert_eq!(selector(&b).as_deref(), Some("app-b"));
}

#[test]
fn unparsable_tsconfig_is_not_used() {
    let (_dir, root) = real_dir();
    write(&root, "src/app/values.ts", VALUES);
    let tsconfig = write(&root, "tsconfig.json", r#"{ "compilerOptions": { "#);
    assert!(reads(&root, "./values", Some(&tsconfig)));
    // Not JSON at all, and not an object.
    write(&root, "tsconfig.json", "<<<");
    assert!(reads(&root, "./values", Some(&tsconfig)));
    write(&root, "tsconfig.json", "[]");
    assert!(reads(&root, "./values", Some(&tsconfig)));
}

#[test]
fn missing_tsconfig_is_not_used() {
    let (_dir, root) = real_dir();
    write(&root, "src/app/values.ts", VALUES);
    assert!(reads(&root, "./values", Some(&root.join("tsconfig.json"))));
    assert!(reads(&root, "./values", Some(&root.join("missing/dir/tsconfig.app.json"))));
}

/// A tsconfig that `extends` a package that is not installed still applies
/// its own options, as in TypeScript.
#[test]
fn tsconfig_extending_a_missing_package() {
    let (_dir, root) = real_dir();
    write(&root, "src/app/shared/values.ts", VALUES);
    let tsconfig = write(
        &root,
        "tsconfig.json",
        r#"{ "extends": "@tsconfig/not-installed/tsconfig.json", "compilerOptions": { "paths": { "@app/*": ["./src/app/*"] } } }"#,
    );
    assert!(reads(&root, "@app/shared/values", Some(&tsconfig)));
    assert!(reads(&root, "./shared/values", Some(&tsconfig)));
}

/// Each transform reads the tsconfig as it is now: an edit to it, to a base
/// it extends, or a tsconfig created after a first transform, is seen by
/// the next transform in the same process.
#[test]
fn edited_tsconfig_is_read_again() {
    let (_dir, root) = real_dir();
    write(&root, "src/app/shared/values.ts", VALUES);
    let tsconfig = root.join("tsconfig.json");
    assert!(!reads(&root, "@app/shared/values", Some(&tsconfig)));

    write(
        &root,
        "base.json",
        r#"{ "compilerOptions": { "paths": { "@app/*": ["./src/app/*"] } } }"#,
    );
    write(&root, "tsconfig.json", r#"{ "extends": "./base.json" }"#);
    assert!(reads(&root, "@app/shared/values", Some(&tsconfig)));

    write(
        &root,
        "base.json",
        r#"{ "compilerOptions": { "paths": { "@shared/*": ["./src/app/*"] } } }"#,
    );
    assert!(!reads(&root, "@app/shared/values", Some(&tsconfig)));
    assert!(reads(&root, "@shared/shared/values", Some(&tsconfig)));

    write(&root, "tsconfig.json", r#"{ "compilerOptions": { "#);
    assert!(!reads(&root, "@shared/shared/values", Some(&tsconfig)));
    assert!(reads(&root, "./shared/values", Some(&tsconfig)));
}

/// The tsconfig's `customConditions` pick a package's `exports` entry for the
/// `.d.ts` a `const enum` is read from, as in TypeScript.
#[test]
fn custom_conditions_pick_the_declaration_file() {
    let (_dir, root) = real_dir();
    write(
        &root,
        "node_modules/lib/package.json",
        r#"{ "name": "lib", "exports": { ".": { "custom": { "types": "./custom.d.ts" }, "types": "./index.d.ts" } } }"#,
    );
    write(&root, "node_modules/lib/index.d.ts", "export declare const enum E { A = 1 }\n");
    write(&root, "node_modules/lib/custom.d.ts", "export declare const enum E { A = 7 }\n");
    let source = "import { Component } from '@angular/core';\n\
                  import { E } from 'lib';\n\
                  @Component({ selector: 'x', template: '' })\n\
                  export class X { e = E.A; }\n";
    let file = write(&root, "src/app/x.ts", source);
    let inlined = |tsconfig: Option<&Path>| {
        let code: String =
            compile(&file, source, tsconfig).code.chars().filter(|c| !c.is_whitespace()).collect();
        code.split_once("e=").map(|(_, rest)| rest[..1].to_string())
    };
    let tsconfig = write(
        &root,
        "tsconfig.json",
        r#"{ "compilerOptions": { "customConditions": ["custom"] } }"#,
    );
    assert_eq!(inlined(Some(&tsconfig)).as_deref(), Some("7"));
    assert_eq!(inlined(None).as_deref(), Some("1"));
}

/// `./values` is `values.ios.ts` where that exists, with the suffixes in their order.
#[test]
fn module_suffixes_pick_the_file() {
    let config = |suffixes: &str| {
        format!(
            r#"{{ "compilerOptions": {{ "moduleSuffixes": {suffixes}, "paths": {{ "@app/*": ["./src/app/*"] }} }} }}"#
        )
    };
    let (_dir, root) = real_dir();
    let other = VALUES.replace("app-x", "app-y");
    write(&root, "src/app/shared/values.ts", &other);
    write(&root, "src/app/shared/values.ios.ts", VALUES);
    write(&root, "src/app/shared/plain.ts", VALUES);
    write(&root, "src/app/shared/dir/index.ios.ts", VALUES);
    let tsconfig = write(&root, "tsconfig.json", &config(r#"[".ios", ""]"#));
    for spec in [
        "./shared/values",
        "./shared/values.js",
        "@app/shared/values",
        "./shared/plain",
        "./shared/dir",
    ] {
        assert!(reads(&root, spec, Some(&tsconfig)), "{spec}");
    }
    // TypeScript finds no file without a suffix then.
    let (_dir, root) = real_dir();
    write(&root, "src/app/shared/plain.ts", VALUES);
    let tsconfig = write(&root, "tsconfig.json", &config(r#"[".ios"]"#));
    assert!(!reads(&root, "./shared/plain", Some(&tsconfig)));
}

/// TypeScript takes a file that a package.json names with its extension by that name, also when it
/// has a `moduleSuffixes` sibling, and one that it finds by its name without it by the suffix.
#[test]
fn a_package_names_its_file_without_a_module_suffix() {
    for (package, file, spec, takes_suffix) in [
        (r#""types": "./t.d.ts""#, "t", "lib", false),
        (r#""typings": "t.d.ts""#, "t", "lib", false),
        (r#""main": "./t.d.ts""#, "t", "lib", false),
        (r#""exports": { ".": { "types": "./dist/t.d.ts" } }"#, "dist/t", "lib", false),
        (r#""exports": { "./*": ["./dist/*.d.ts"] }"#, "dist/a/t", "lib/a/t", false),
        (r#""types": "./t""#, "t", "lib", true),
        (r#""main": "./t.js""#, "t", "lib", true),
        (r#""exports": "./t.js""#, "t", "lib", true),
        (r#""files": ["index.d.ts"]"#, "index", "lib", true),
        (r#""types": "./other.d.ts""#, "t", "lib/t", true),
    ] {
        let (_dir, root) = real_dir();
        let json = format!(r#"{{ "name": "lib", {package} }}"#);
        write(&root, "node_modules/lib/package.json", &json);
        let text = |value: &str| format!("export declare const enum E {{ A = {value} }}\n");
        write(&root, &format!("node_modules/lib/{file}.d.ts"), &text("1"));
        write(&root, &format!("node_modules/lib/{file}.ios.d.ts"), &text("7"));
        let source = format!(
            "import {{ Component }} from '@angular/core';\nimport {{ E }} from '{spec}';\n\
             @Component({{ selector: 'x', template: '' }})\nexport class X {{ e = E.A; }}\n"
        );
        let app = write(&root, "src/app/x.ts", &source);
        let config = r#"{ "compilerOptions": { "moduleSuffixes": [".ios", ""] } }"#;
        let tsconfig = write(&root, "tsconfig.json", config);
        let code = compile(&app, &source, Some(&tsconfig)).code;
        let value = if takes_suffix { "7" } else { "1" };
        assert!(code.contains(&format!("e = {value}")), "{package}\n{code}");
    }
}

/// A relative path is looked up in each of the `rootDirs`.
#[test]
fn root_dirs_are_one_directory() {
    let (_dir, root) = real_dir();
    write(&root, "generated/app/shared/values.ts", VALUES);
    let tsconfig = write(
        &root,
        "tsconfig.json",
        r#"{ "compilerOptions": { "rootDirs": ["./src", "./generated"] } }"#,
    );
    assert!(reads(&root, "./shared/values", Some(&tsconfig)));
    write(&root, "generated/other/values.ts", VALUES);
    assert!(reads(&root, "../other/values.js", Some(&tsconfig)));
    // The file beside the importing one comes first.
    write(&root, "src/other/values.ts", VALUES);
    write(&root, "generated/other/values.ts", "export {};");
    assert!(reads(&root, "../other/values", Some(&tsconfig)));
}

/// ngtsc has no value for an import when no root has the file. An importing file that isn't in the
/// `rootDirs` as they are written can be in one that is reached by a link.
#[test]
fn a_file_that_no_root_has_is_an_error() {
    let (_dir, root) = real_dir();
    let tsconfig = write(
        &root,
        "tsconfig.json",
        r#"{ "compilerOptions": { "rootDirs": ["./src", "./generated"] } }"#,
    );
    let source = component("./values");
    for (importing, is_error) in [("src/app/x.ts", true), ("other/app/x.ts", false)] {
        let file = write(&root, importing, &source);
        let result = compile(&file, &source, Some(&tsconfig));
        assert_eq!(result.has_errors(), is_error, "{:?}", result.diagnostics);
        let message = if is_error {
            "selector must be a string Value could not be determined statically."
        } else {
            "@Component.selector depends on 'SELECTOR', whose value could not be read from the \
             module it is imported from."
        };
        assert_eq!(result.diagnostics[0].message, message);
    }
}

/// TypeScript finds these files, so ngtsc has a value.
#[test]
fn a_file_that_only_the_resolver_misses_is_no_error() {
    let (_dir, root) = real_dir();
    let tsconfig = write(&root, "tsconfig.json", "{}");
    let compile = |spec: &str| {
        let source = component(spec);
        compile(&write(&root, "x.ts", &source), &source, Some(&tsconfig))
    };
    write(&root, "lib/values.ts", VALUES);
    write(&root, "lib/package.json", "// a comment\n{ \"name\": \"lib\", }\n");
    // Windows has no file with a `?` in its name. A module can have one:
    // `declare module '*?raw/values' {}`.
    for spec in ["./lib/values", "./a?raw/values"] {
        let result = compile(spec);
        assert!(!result.has_errors(), "{spec}: {:?}", result.diagnostics);
        assert_eq!(
            result.diagnostics[0].message,
            "@Component.selector depends on 'SELECTOR', whose value could not be read from the \
             module it is imported from."
        );
    }
    assert!(compile("./other/values").has_errors());
}

/// `..` isn't in the root that it names, `../` is.
#[test]
fn a_root_itself_is_not_in_the_root_dirs() {
    let (_dir, root) = real_dir();
    write(&root, "generated/index.ts", VALUES);
    write(&root, "generated/app/index.ts", VALUES);
    let config = r#"{ "compilerOptions": { "rootDirs": ["./src", "./generated"] } }"#;
    let tsconfig = write(&root, "tsconfig.json", config);
    assert!(!reads(&root, "..", Some(&tsconfig)));
    assert!(reads(&root, "../", Some(&tsconfig)));
    // The directory `app` in both roots.
    assert!(reads(&root, ".", Some(&tsconfig)));
}

/// A `paths` alias to a `.d.ts` (a library built to `dist`, as `ng g
/// library` maps it) is read for its `const enum`, also in a directory whose
/// name has a `#`: the mapped path is a path, not a specifier with a
/// fragment (nor, on Windows, one with the URL scheme `C:`).
#[test]
fn paths_alias_to_a_declaration_file() {
    let (_dir, real) = real_dir();
    // A `#` in the project's directory, in the target's directory only, and
    // in the target's own name.
    for (root, lib) in [
        (real.join("app"), "dist/my-lib"),
        (real.join("c#app"), "dist/my-lib"),
        (real.join("app2"), "c#dist/my-lib"),
        (real.join("app3"), "dist/my#lib"),
    ] {
        write(&root, &format!("{lib}/index.d.ts"), "export declare const enum E { A = 7 }\n");
        write(
            &root,
            &format!("{lib}/package.json"),
            r#"{ "name": "my-lib", "types": "./index.d.ts" }"#,
        );
        let tsconfig = write(
            &root,
            "tsconfig.json",
            &format!(r#"{{ "compilerOptions": {{ "paths": {{ "my-lib": ["./{lib}"] }} }} }}"#),
        );
        let source = "import { Component } from '@angular/core';\n\
                      import { E } from 'my-lib';\n\
                      @Component({ selector: 'x', template: '' })\n\
                      export class X { e = E.A; }\n";
        let file = write(&root, "src/app/x.ts", source);
        let code: String = compile(&file, source, Some(&tsconfig))
            .code
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        assert!(code.contains("e=7"), "{}\n{code}", root.display());
    }
}

/// Each file takes the `paths` of the referenced project that includes it:
/// a spec file the app project excludes gets the spec project's.
#[test]
fn each_file_takes_the_paths_of_its_project() {
    let (_dir, root) = real_dir();
    write(&root, "src/app/shared/values.ts", VALUES);
    write(&root, "src/testing/values.ts", &VALUES.replace("app-x", "app-test"));
    write(
        &root,
        "tsconfig.app.json",
        r#"{ "compilerOptions": { "paths": { "@x/*": ["./src/app/shared/*"] } }, "include": ["src/**/*.ts"], "exclude": ["src/**/*.spec.ts"] }"#,
    );
    write(
        &root,
        "tsconfig.spec.json",
        r#"{ "compilerOptions": { "paths": { "@x/*": ["./src/testing/*"] } }, "include": ["src/**/*.spec.ts"] }"#,
    );
    let tsconfig = write(
        &root,
        "tsconfig.json",
        r#"{ "files": [], "references": [{ "path": "./tsconfig.app.json" }, { "path": "./tsconfig.spec.json" }] }"#,
    );
    let selector = |name: &str| {
        let source = component("@x/values");
        let file = write(&root, name, &source);
        let code: String = compile(&file, &source, Some(&tsconfig))
            .code
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        code.split_once("selectors:[[\"")
            .map(|(_, rest)| rest.split('"').next().unwrap().to_string())
    };
    assert_eq!(selector("src/app/x.ts").as_deref(), Some("app-x"));
    assert_eq!(selector("src/app/x.spec.ts").as_deref(), Some("app-test"));
}

/// On Windows, a file and its tsconfig take the same project whichever way
/// their paths are written: verbatim (`\\?\C:\...`, what `canonicalize`
/// gives), with `\` (Node's `path`), with `/` (Vite's module ids), or mixed.
#[cfg(windows)]
#[test]
fn windows_path_forms_pick_the_same_project() {
    let (_dir, root) = real_dir();
    let plain = root.to_str().unwrap().to_string();
    assert!(!plain.starts_with(r"\\"), "{plain}");
    let forms = |relative: &str| {
        let backslash = format!(r"{plain}\{}", relative.replace('/', r"\"));
        let forward = backslash.replace('\\', "/");
        let mixed = format!("{plain}/{relative}");
        [format!(r"\\?\{backslash}"), backslash, forward, mixed]
    };
    write(&root, "src/app/shared/values.ts", VALUES);
    write(&root, "src/testing/values.ts", &VALUES.replace("app-x", "app-test"));
    write(
        &root,
        "tsconfig.app.json",
        r#"{ "compilerOptions": { "paths": { "@x/*": ["./src/app/shared/*"] } }, "include": ["src/**/*.ts"], "exclude": ["src/**/*.spec.ts"] }"#,
    );
    write(
        &root,
        "tsconfig.spec.json",
        r#"{ "compilerOptions": { "paths": { "@x/*": ["./src/testing/*"] } }, "include": ["src/**/*.spec.ts"] }"#,
    );
    write(
        &root,
        "tsconfig.json",
        r#"{ "files": [], "references": [{ "path": "./tsconfig.app.json" }, { "path": "./tsconfig.spec.json" }] }"#,
    );
    let source = component("@x/values");
    write(&root, "src/app/x.ts", &source);
    write(&root, "src/app/x.spec.ts", &source);
    for tsconfig in forms("tsconfig.json") {
        for (name, expected) in [("src/app/x.ts", "app-x"), ("src/app/x.spec.ts", "app-test")] {
            for file in forms(name) {
                let code: String = compile(Path::new(&file), &source, Some(Path::new(&tsconfig)))
                    .code
                    .chars()
                    .filter(|c| !c.is_whitespace())
                    .collect();
                let selector = code
                    .split_once("selectors:[[\"")
                    .map(|(_, rest)| rest.split('"').next().unwrap().to_string());
                assert_eq!(selector.as_deref(), Some(expected), "{file} under {tsconfig}");
            }
        }
    }

    // `lib` from the project of the file too: the app project's ES2025 lib
    // gives `Iterator` a value, the root's ES2022 does not.
    write(
        &root,
        "tsconfig.json",
        r#"{ "compilerOptions": { "lib": ["es2022", "dom"] }, "files": [], "references": [{ "path": "./tsconfig.app.json" }] }"#,
    );
    write(
        &root,
        "tsconfig.app.json",
        r#"{ "compilerOptions": { "lib": ["es2025", "dom"] }, "include": ["src/**/*.ts"] }"#,
    );
    let source = "import { Injectable } from '@angular/core';\n\
                  @Injectable({ providedIn: 'root' })\n\
                  export class Svc { constructor(it: Iterator<number>) {} }\n";
    write(&root, "src/app/svc.ts", source);
    for tsconfig in forms("tsconfig.json") {
        for file in forms("src/app/svc.ts") {
            let errors = strict_errors_at(&file, source, Path::new(&tsconfig));
            assert_eq!(errors, Vec::<String>::new(), "{file} under {tsconfig}");
        }
    }
}

/// The errors of compiling `source` as `src/app/svc.ts` under `root` with
/// `strictInjectionParameters`.
fn strict_errors(root: &Path, source: &str, tsconfig: &Path) -> Vec<String> {
    let file = write(root, "src/app/svc.ts", source);
    strict_errors_at(file.to_str().unwrap(), source, tsconfig)
}

/// The errors of compiling `source` as `file` with `strictInjectionParameters`.
fn strict_errors_at(file: &str, source: &str, tsconfig: &Path) -> Vec<String> {
    let options = TransformOptions {
        resolve_imported_values: true,
        strict_injection_parameters: true,
        tsconfig_path: Some(tsconfig.to_path_buf()),
        ..Default::default()
    };
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, file, source, Some(&options), None);
    result.diagnostics.iter().map(ToString::to_string).collect()
}

/// `lib` / `target` (whether the global `Iterator` has a value) come from the
/// referenced project that includes the file, as for `paths`: ngtsc compiles
/// `src/app` with `tsconfig.app.json`, not with the solution-style root.
#[test]
fn iterator_lib_comes_from_the_project_of_the_file() {
    let (_dir, root) = real_dir();
    let source = "import { Injectable } from '@angular/core';\n\
                  @Injectable({ providedIn: 'root' })\n\
                  export class Svc { constructor(it: Iterator<number>) {} }\n";
    let tsconfig = write(
        &root,
        "tsconfig.json",
        r#"{ "files": [], "references": [{ "path": "./tsconfig.app.json" }] }"#,
    );
    // The app project's ES2025 lib gives `Iterator` a value: no NG2003.
    write(
        &root,
        "tsconfig.app.json",
        r#"{ "compilerOptions": { "target": "ES2022", "lib": ["es2025", "dom"] }, "include": ["src/**/*.ts"] }"#,
    );
    assert_eq!(strict_errors(&root, source, &tsconfig), Vec::<String>::new());

    // Root lib ESNext, app project lib ES2022 (from `extends`, as `ng new`
    // writes it): no value, so NG2003 as in ngtsc.
    write(
        &root,
        "tsconfig.json",
        r#"{ "compilerOptions": { "lib": ["esnext"] }, "files": [], "references": [{ "path": "./tsconfig.app.json" }] }"#,
    );
    write(&root, "tsconfig.base.json", r#"{ "compilerOptions": { "lib": ["es2022", "dom"] } }"#);
    write(
        &root,
        "tsconfig.app.json",
        r#"{ "extends": "./tsconfig.base.json", "include": ["src/**/*.ts"] }"#,
    );
    let errors = strict_errors(&root, source, &tsconfig);
    assert!(
        errors.len() == 1 && errors[0].contains("No suitable injection token for parameter 'it'"),
        "{errors:?}"
    );
}

/// A reference to a tsconfig that does not exist (`ng new`'s
/// `tsconfig.spec.json` deleted) leaves the tsconfig cached, and is read
/// once it appears.
#[test]
fn missing_reference_is_read_once_it_appears() {
    let (_dir, root) = real_dir();
    write(&root, "src/app/shared/values.ts", VALUES);
    let tsconfig = write(
        &root,
        "tsconfig.json",
        r#"{ "files": [], "references": [{ "path": "./tsconfig.app.json" }, { "path": "./tsconfig.spec.json" }] }"#,
    );
    write(
        &root,
        "tsconfig.app.json",
        r#"{ "compilerOptions": { "paths": { "@app/*": ["./src/app/*"] } }, "include": ["src/**/*.ts"], "exclude": ["src/**/*.spec.ts"] }"#,
    );
    assert!(reads(&root, "@app/shared/values", Some(&tsconfig)));
    let spec_source = component("@spec/shared/values");
    let spec = write(&root, "src/app/x.spec.ts", &spec_source);
    let spec_reads = || {
        let code: String = compile(&spec, &spec_source, Some(&tsconfig))
            .code
            .chars()
            .filter(|c| !c.is_whitespace())
            .collect();
        code.contains(r#"selectors:[["app-x"]]"#)
    };
    assert!(!spec_reads());
    write(
        &root,
        "tsconfig.spec.json",
        r#"{ "compilerOptions": { "paths": { "@spec/*": ["./src/app/*"] } }, "include": ["src/**/*.spec.ts"] }"#,
    );
    assert!(spec_reads());
}
