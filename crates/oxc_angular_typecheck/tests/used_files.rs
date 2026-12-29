//! The list of the files that the reports of a program depend on.

use oxc_angular_typecheck::driver::read_configuration;
use oxc_angular_typecheck::{NgProgram, Overlay};

use crate::cases;
use crate::updates::{Watched, expect_codes, tsconfig_with_packages};

const MAIN: &str = "import { Component } from '@angular/core';
import { some } from 'some';
import { data } from './data';
@Component({ selector: 'app-main', templateUrl: './main.html', styleUrl: './main.css' })
export class Main { name = some; data = data; }
";

/// What a watcher has to look at, after each change.
#[test]
fn lists_the_files_of_a_project() {
    let tsconfig = r#"{ "extends": "./config/base.json", "include": ["src"] }"#;
    let base = tsconfig_with_packages();
    let html = "<link rel=\"stylesheet\" href=\"./linked.css\" />{{ name }}{{ data }}";
    let mut watched = Watched::new(
        "used-files",
        &[
            ("package.json", "{}"),
            ("tsconfig.json", tsconfig),
            ("config/base.json", r#"{ "extends": "./packages.json" }"#),
            ("config/packages.json", &base),
            ("src/main.ts", MAIN),
            ("src/main.html", html),
            ("src/main.css", ""),
            ("src/linked.css", ""),
            ("src/unused.css", ""),
            ("src/data.ts", "export const data = 1;\n"),
            ("node_modules/some/package.json", r#"{ "name": "some", "types": "index.d.ts" }"#),
            ("node_modules/some/index.d.ts", "export declare const some: string;\n"),
            ("types/later.d.ts", "export declare const later: string;\n"),
        ],
    );
    let configs = ["config/base.json", "config/packages.json", "package.json"];
    let expect = |watched: &Watched, sources: &[&str]| {
        let mut expected = [&configs[..], sources, &["tsconfig.json"]].concat();
        expected.sort_unstable();
        assert_eq!(watched.used_files(), expected);
    };
    let all = ["src/data.ts", "src/linked.css", "src/main.css", "src/main.html", "src/main.ts"];
    expect(&watched, &all);

    watched.write("src/more.ts", "import type { later } from '../types/later';\n");
    watched.follow("a file with an import of a type", &["src/more.ts"]);
    expect(&watched, &[&all[..], &["src/more.ts", "types/later.d.ts"]].concat());
    watched.write("src/more.ts", "export const more = 1;\n");
    watched.follow("no import", &["src/more.ts"]);
    expect(&watched, &[&all[..], &["src/more.ts"]].concat());
    watched.remove("src/more.ts");
    watched.follow("no file", &["src/more.ts"]);
    expect(&watched, &all);

    watched.write("src/main.html", "{{ name }}");
    watched.follow("no link in the template", &["src/main.html"]);
    expect(&watched, &["src/data.ts", "src/main.css", "src/main.html", "src/main.ts"]);
    watched.write("src/main.ts", MAIN.replace("styleUrl: './main", "styleUrl: './unused"));
    watched.follow("another style", &["src/main.ts"]);
    expect(&watched, &["src/data.ts", "src/main.html", "src/main.ts", "src/unused.css"]);
    watched.write("src/main.ts", MAIN.replace("Url: './main.html'", ": ''"));
    watched.follow("no template", &["src/main.ts"]);
    expect(&watched, &["src/data.ts", "src/main.css", "src/main.ts"]);

    // What is not there can be found by who looks at the directories.
    watched.write("src/main.ts", MAIN);
    watched.write("src/main.html", html);
    watched.remove("src/main.css");
    watched.remove("src/data.ts");
    let found = watched.follow("some are gone", &["src"]);
    expect_codes(&found, &["TS2307", "NG2008"], &[]);
    expect(&watched, &["src/linked.css", "src/main.html", "src/main.ts"]);
    watched.remove("package.json");
    watched.write("src/main.css", "");
    watched.write("src/data.ts", "export const data = 1;\n");
    watched.follow("no package", &["package.json", "src"]);
    assert_eq!(watched.used_files(), [&configs[..2], &all, &["tsconfig.json"]].concat());
}

/// Someone who repairs the tsconfig has to be noticed, and so has a change of a source in between.
#[test]
fn lists_the_files_of_a_wrong_tsconfig() {
    let tsconfig = r#"{ "extends": "./base.json", "include": ["src"] }"#;
    let mut watched = Watched::new(
        "used-files-of-a-wrong-tsconfig",
        &[
            ("tsconfig.json", tsconfig),
            ("base.json", &tsconfig_with_packages()),
            ("broken.json", "{ \"compilerOptions\": "),
            ("src/main.ts", "export const main = 1;\n"),
        ],
    );
    let all = ["base.json", "src/main.ts", "tsconfig.json"];
    assert_eq!(watched.used_files(), all);
    watched.write("tsconfig.json", tsconfig.replace("base", "broken"));
    let found = watched.follow("another base", &["tsconfig.json"]);
    assert!(found.contains("broken.json"), "{found}");
    assert_eq!(watched.used_files(), ["broken.json", "src/main.ts", "tsconfig.json"]);
    watched.write("broken.json", tsconfig_with_packages());
    watched.follow("its repair", &["broken.json"]);
    assert_eq!(watched.used_files(), ["broken.json", "src/main.ts", "tsconfig.json"]);

    // For a program there has to be a tsconfig that is right.
    let overlay = Overlay::in_memory();
    let project = "/app/tsconfig.json";
    let used = |tsconfig: &str| {
        overlay.set(project, tsconfig);
        let config = read_configuration(project, "/", &overlay);
        assert_ne!(config.errors.len(), 0);
        config.used_files()
    };
    assert_eq!(used("{ \"include\": "), [project]);
    assert_eq!(used(r#"{ "extends": "./base.json" }"#), [project]);
    overlay.set("/app/base.json", "{ \"compilerOptions\": ");
    assert_eq!(used(r#"{ "extends": "./base.json" }"#), ["/app/base.json", project]);
    assert_eq!(used("{ \"files\": [] }"), [project]);
    let config = read_configuration("/none/tsconfig.json", "/", &overlay);
    assert_eq!((config.errors.len(), config.used_files().len()), (1, 0));
}

/// A project of another tsconfig is read like all that is imported. What its tsconfig says has no
/// meaning here, as in ngc.
#[test]
fn lists_the_files_of_a_composite_project() {
    let lib = "import { Component } from '@angular/core';
@Component({ selector: 'lib-lib', templateUrl: './lib.html' })
export class Lib {}
";
    let tsconfig = tsconfig_with_packages().replace(
        "\"compilerOptions\": {",
        "\"references\": [{ \"path\": \"./lib\" }], \"compilerOptions\": { \"composite\": true,",
    );
    let mut watched = Watched::new(
        "used-files-of-a-composite-project",
        &[
            ("tsconfig.json", &tsconfig),
            ("lib/tsconfig.json", r#"{ "compilerOptions": { "composite": true } }"#),
            ("lib/index.ts", "export * from './lib';\n"),
            ("lib/lib.ts", lib),
            ("lib/lib.html", ""),
            ("lib/unused.ts", ""),
            ("src/main.ts", "export {};\n"),
        ],
    );
    assert_eq!(watched.used_files(), ["src/main.ts", "tsconfig.json"]);
    watched.write("src/main.ts", "export * from '../lib';\n");
    watched.follow("an import", &["src/main.ts"]);
    let all = ["lib/index.ts", "lib/lib.html", "lib/lib.ts", "src/main.ts", "tsconfig.json"];
    assert_eq!(watched.used_files(), all);
}

/// A package can have a project, as that of a tool that builds an app of its own.
#[test]
fn lists_the_files_of_a_project_in_a_package() {
    let some = "node_modules/some";
    let tsconfig = tsconfig_with_packages();
    let watched = Watched::new(
        "used-files-of-a-package/node_modules/app",
        &[
            ("tsconfig.json", &tsconfig),
            ("config/tsconfig.json", &tsconfig.replace("\"src\"", "\"../src\"")),
            ("src/main.ts", "export * from 'some';\n"),
            (&format!("{some}/package.json"), r#"{ "name": "some", "types": "index.d.ts" }"#),
            (&format!("{some}/index.d.ts"), "export declare const some: string;\n"),
        ],
    );
    assert_eq!(watched.used_files(), ["src/main.ts", "tsconfig.json"]);

    // The tsconfig can be beside the sources too.
    let overlay = Overlay::on_disk();
    let config = read_configuration(&watched.path("config"), "/", &overlay);
    let program = NgProgram::open(config, &overlay, cases::one_checker());
    let mut used = program.used_files();
    // The directory of the tests is in a package of its own if it is in the repository.
    used.retain(|name| name.starts_with(&watched.path("")));
    let all = ["config/tsconfig.json", "src/main.ts"].map(|name| watched.path(name));
    assert_eq!(used, all);

    let overlay = Overlay::in_memory();
    let base = "node_modules/base/tsconfig.json";
    let extended = format!(r#"{{ "extends": "./{base}", "files": [] }}"#);
    for directory in ["/", "/node_modules/", "/node_modules/app/"] {
        let project = format!("{directory}tsconfig.json");
        overlay.set(&project, extended.as_str());
        overlay.set(&format!("{directory}{base}"), "{}");
        let config = read_configuration(&project, "/", &overlay);
        assert_eq!(config.used_files(), [project]);
    }
}

/// Someone edits the files of a package of the workspace where they are, not where the link is that
/// an import leads to.
#[test]
#[cfg(unix)]
fn lists_the_files_of_linked_packages() {
    use std::os::unix::fs::symlink;

    let lib = "import { Component } from '@angular/core';
import { some } from 'some';
@Component({ selector: 'lib-lib', templateUrl: './lib.html', styleUrl: './lib.css' })
export class Lib { some = some; }
";
    let tsconfig = r#"{ "extends": "@scope/config/tsconfig.json", "include": ["src"] }"#;
    let some = "store/node_modules/some";
    let base = tsconfig_with_packages();
    let mut watched = Watched::new(
        "used-files-of-linked-packages",
        &[
            ("tsconfig.json", &base),
            ("src/main.ts", "export * from '@scope/lib';\nexport * from 'some';\n"),
            ("packages/config/package.json", r#"{ "name": "@scope/config" }"#),
            ("packages/config/tsconfig.json", &base.replace("\"src\"", "\"none\"")),
            ("packages/lib/package.json", r#"{ "name": "@scope/lib", "types": "lib.ts" }"#),
            ("packages/lib/lib.ts", lib),
            ("packages/lib/lib.html", "{{ some }}"),
            ("packages/lib/lib.css", ""),
            (&format!("{some}/package.json"), r#"{ "name": "some", "types": "index.d.ts" }"#),
            (&format!("{some}/index.d.ts"), "export declare const some: string;\n"),
        ],
    );
    std::fs::create_dir_all(watched.path("node_modules/@scope")).unwrap();
    std::fs::create_dir_all(watched.path("packages/lib/node_modules")).unwrap();
    for (link, to) in [
        ("node_modules/@scope/config", "packages/config"),
        ("node_modules/@scope/lib", "packages/lib"),
        ("node_modules/some", some),
        ("packages/lib/node_modules/some", some),
    ] {
        symlink(watched.path(to), watched.path(link)).unwrap();
    }
    watched.write("tsconfig.json", tsconfig);
    let links = ["tsconfig.json", "node_modules", "packages/lib/node_modules"];
    let found = watched.follow("the links", &links);
    expect_codes(&found, &[], &["TS2307", "TS2339", "NG2008"]);
    let mut all = [
        "packages/config/package.json",
        "packages/config/tsconfig.json",
        "packages/lib/lib.css",
        "packages/lib/lib.html",
        "packages/lib/lib.ts",
        "packages/lib/package.json",
        "src/main.ts",
        "tsconfig.json",
    ];
    assert_eq!(watched.used_files(), all);

    // The names are the same if the paths of the links are kept.
    watched.write(
        "tsconfig.json",
        tsconfig.replace(
            " \"include\"",
            " \"compilerOptions\": { \"preserveSymlinks\": true }, \"include\"",
        ),
    );
    let found = watched.follow("the paths of the links", &["tsconfig.json"]);
    expect_codes(&found, &[], &["TS2307", "TS2339", "NG2008"]);
    all.sort_unstable();
    assert_eq!(watched.used_files(), all);
}
