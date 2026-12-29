//! What the Angular CLI says besides the tsconfig: `fileReplacements`, and `aot: false`.

use oxc_angular_typecheck::driver::DriverOptions;

use crate::cases;
use crate::updates::{Watched, expect_codes, tsconfig_with_packages};

/// Pairs of names in the project, as `angular.json` has them.
fn replacing(directory: &str, files: &[(&str, &str)]) -> DriverOptions {
    let path = |name: &str| format!("{directory}/{name}");
    DriverOptions {
        file_replacements: files.iter().map(|(from, to)| (path(from), path(to))).collect(),
        ..cases::one_checker()
    }
}

/// A component whose input has this type, and which has this property.
fn card(input: &str, property: &str, template: &str) -> String {
    format!(
        "import {{ Component, input }} from '@angular/core';
@Component({{ selector: 'app-card', template: '{{{{ title() }}}}{{{{ {template} }}}}' }})
export class Card {{ readonly title = input.required<{input}>(); {property} = 1; }}
"
    )
}

/// An import of a file that is replaced has the types of the other one. The Angular CLI finds the same
/// in such a project.
#[test]
fn replaces_files() {
    let tsconfig = tsconfig_with_packages()
        .replace("\"paths\": {", "\"paths\": { \"@env/*\": [\"./src/env/*\"],");
    let main = "import { Component } from '@angular/core';
import { Card } from './card';
import { env } from './env/env';
import { env as aliased } from '@env/env';
@Component({ selector: 'app-main', imports: [Card], templateUrl: './main.html' })
export class Main { env = env; first: string = env.name; second: string = aliased.name; }
";
    let mut watched = Watched::with(
        "replacements",
        &[
            ("tsconfig.json", &tsconfig),
            ("src/main.ts", main),
            ("src/main.html", "<app-card title=\"a\" />{{ env.name }}{{ env.level }}"),
            ("src/card.ts", &card("string", "original", "original")),
            ("src/env/env.ts", "export const env = { name: 'dev' };\n"),
            ("other/card.ts", &card("number", "other", "other")),
            ("other/env.ts", "export const env = { level: 1 };\n"),
        ],
        |directory| {
            let files = [("src/env/env.ts", "other/env.ts"), ("src/card.ts", "other/card.ts")];
            replacing(directory, &files)
        },
    );
    let found = watched.follow("nothing", &[]);
    // Both imports and the template, and an input.
    assert_eq!(found.matches("TS2339").count(), 4, "{found}");
    assert_eq!(found.matches("'name' does not exist on type '{ level: number; }'").count(), 3);
    assert_eq!(found.matches("TS2322").count(), 1, "{found}");
    // The type-check file of a component that is replaced imports the other one too.
    assert!(found.contains("src/card.ts:") && found.contains("'original' does not exist"));
    let all = [
        "other/card.ts",
        "other/env.ts",
        "src/card.ts",
        "src/env/env.ts",
        "src/main.html",
        "src/main.ts",
        "tsconfig.json",
    ];
    assert_eq!(watched.used_files(), all);

    // The other file is followed like any other one.
    watched.write("other/env.ts", "export const env = { level: 1, name: 'prod' };\n");
    let found = watched.follow("the name", &["other/env.ts"]);
    expect_codes(&found, &["TS2322"], &["'name'"]);
    watched.write("other/card.ts", card("string", "original", "original"));
    let found = watched.follow("the card", &["other/card.ts"]);
    expect_codes(&found, &[], &["TS2322", "TS2339"]);
    watched.write("other/card.ts", card("string", "original", "missing"));
    let found = watched.follow("its template", &["other/card.ts"]);
    assert!(found.contains("other/card.ts:") && !found.contains("src/card.ts:"), "{found}");
    watched.write("other/card.ts", card("string", "original", "original"));
    watched.follow("the template again", &["other/card.ts"]);

    // The tsconfig still has the original, which nothing else uses.
    watched.write("src/env/env.ts", "export const env: string = 1;\n");
    let found = watched.follow("the original", &["src/env/env.ts"]);
    assert_eq!(found.matches("Error ").count(), 1, "{found}");
    assert!(found.contains("src/env/env.ts:"), "{found}");
    watched.write("tsconfig.json", tsconfig.replace("[\"src\"]", "[\"src/main.ts\"]"));
    let found = watched.follow("no original", &["tsconfig.json"]);
    assert!(!found.contains("Error "), "{found}");
    assert!(!watched.used_files().iter().any(|name| name == "src/env/env.ts"));

    // It takes the original for an import to lead anywhere.
    watched.remove("other/env.ts");
    let found = watched.follow("no other file", &["other/env.ts"]);
    expect_codes(&found, &["TS2307", "'./env/env'", "'@env/env'"], &[]);
    watched.write("other/env.ts", "export const env = { level: 1, name: 1 };\n");
    let found = watched.follow("the other file again", &["other/env.ts"]);
    expect_codes(&found, &["TS2322"], &["TS2307"]);
    watched.remove("src/env/env.ts");
    let found = watched.follow("neither", &["src/env/env.ts"]);
    expect_codes(&found, &["TS2307"], &[]);
    watched.write("src/env/env.ts", "");
    let found = watched.follow("the original again", &["src/env/env.ts"]);
    expect_codes(&found, &["TS2322"], &["TS2307"]);
}

/// Each import is replaced once. A file that imports the one whose place it takes has itself.
#[test]
fn replaces_an_import_once() {
    let mut watched = Watched::with(
        "replacements-in-a-row",
        &[
            ("tsconfig.json", &tsconfig_with_packages().replace("[\"src\"]", "[\"src/main.ts\"]")),
            ("src/main.ts", "import { a } from './a';\nexport const main: string = a;\n"),
            ("src/a.ts", "export const a = 'a';\n"),
            ("src/b.ts", "export const a = 1;\n"),
            ("src/c.ts", "export const a = true;\n"),
        ],
        |directory| replacing(directory, &[("src/a.ts", "src/b.ts"), ("src/b.ts", "src/c.ts")]),
    );
    let found = watched.follow("nothing", &[]);
    expect_codes(&found, &["Type 'number' is not assignable"], &["boolean"]);
    watched.write("src/b.ts", "import * as own from './a';\nexport const a = own.a;\n");
    let found = watched.follow("an import of itself", &["src/b.ts"]);
    expect_codes(&found, &["TS7022"], &["TS2322"]);
}

/// The type-check file of a replaced component can be the only one with an import of the other file.
/// Then nobody compiles that one, also not if the replaced file adds something to it.
#[test]
fn compiles_no_file_that_only_type_check_files_import() {
    let main = "declare module './main' { interface Added { more: string } }\n";
    let main = format!("{main}{}", card("string", "original", "original"));
    let mut watched = Watched::with(
        "replacements-of-roots",
        &[
            ("tsconfig.json", &tsconfig_with_packages().replace("[\"src\"]", "[\"src/main.ts\"]")),
            ("src/main.ts", &main),
            ("src/other.ts", &card("string", "original", "missing")),
        ],
        |directory| replacing(directory, &[("src/main.ts", "src/other.ts")]),
    );
    watched.write("src/more.ts", "export const more = 1;\n");
    watched.write("src/main.ts", format!("import './more';\n{main}"));
    let found = watched.follow("an import", &["src/main.ts", "src/more.ts"]);
    expect_codes(&found, &[], &["TS2339"]);
}

/// Whoever reads `angular.json` can have the real paths of the files, and the program those of a link.
#[test]
#[cfg(unix)]
fn replaces_files_by_their_real_paths() {
    let main = "import { env } from './env';\nexport const main: string = env;\n";
    let mut watched = Watched::with(
        "replacements-by-real-paths",
        &[
            ("tsconfig.json", &tsconfig_with_packages()),
            ("real/main.ts", main),
            ("real/env.ts", "export const env = 'dev';\n"),
            ("real/env.prod.ts", "export const env = 1;\n"),
        ],
        |directory| replacing(directory, &[("real/env.ts", "real/env.prod.ts")]),
    );
    std::os::unix::fs::symlink(watched.path("real"), watched.path("src")).unwrap();
    let found = watched.follow("a link", &["src"]);
    expect_codes(&found, &["TS2322"], &["TS2307"]);
    // There is only one name for each file.
    assert_eq!(
        watched.used_files(),
        ["src/env.prod.ts", "src/env.ts", "src/main.ts", "tsconfig.json"]
    );
    watched.write("real/env.prod.ts", "export const env = 'prod';\n");
    let found = watched.follow("the other file", &["real/env.prod.ts"]);
    expect_codes(&found, &[], &["TS2322"]);
}

/// The Angular CLI has only the errors of TypeScript with `aot: false`.
#[test]
fn has_only_typescript_without_ahead_of_time_compilation() {
    let angular_options = "\"angularCompilerOptions\": {";
    let checks = "\"extendedDiagnostics\": { \"checks\": { \"none\": \"error\" } },";
    let tsconfig =
        tsconfig_with_packages().replace(angular_options, &format!("{angular_options} {checks}"));
    let main = "import { Component } from '@angular/core';
@Component({ selector: 'app-main', templateUrl: './none.html', styleUrl: './none.css' })
export class Main { name: string = 1; }
@Component({ selector: 'app-other', imports: [Main], template: '<app-none />{{ missing }}' })
export class Other {}
";
    let files = [("tsconfig.json", tsconfig.as_str()), ("src/main.ts", main)];
    let found = Watched::new("no-jit", &files).follow("nothing", &[]);
    expect_codes(&found, &["NG4005", "TS2322"], &[]);
    let mut watched =
        Watched::with("jit", &files, |_| DriverOptions { is_jit: true, ..cases::one_checker() });
    let found = watched.follow("nothing", &[]);
    assert_eq!(found.matches("Error ").count(), 1, "{found}");
    expect_codes(&found, &["TS2322"], &[]);
    assert_eq!(watched.used_files(), ["src/main.ts", "tsconfig.json"]);
    watched.write("src/main.ts", main.replace(" = 1", ""));
    let found = watched.follow("one that TypeScript finds", &["src/main.ts"]);
    assert_eq!(found.matches("Error ").count(), 1, "{found}");
    expect_codes(&found, &["TS2564"], &[]);
    watched.write("src/more.ts", main.replace(": string = 1", " = 1"));
    watched.write("src/main.ts", "export {};\n");
    let found = watched.follow("another file", &["src/more.ts", "src/main.ts"]);
    assert!(!found.contains("Error "), "{found}");

    // The options of TypeScript still count, and there are no other files that miss a root file.
    let options = |more: &str| {
        let options = "\"compilerOptions\": {";
        tsconfig.replace(options, &format!("{options} {more},"))
    };
    watched.write("tsconfig.json", options("\"mapRoot\": \".\""));
    let found = watched.follow("an option", &["tsconfig.json"]);
    assert_eq!(found.matches("Error ").count(), 1, "{found}");
    expect_codes(&found, &["TS5069"], &[]);
    watched.write("tsconfig.json", options("\"rootDir\": \"./app\""));
    let found = watched.follow("a directory", &["tsconfig.json"]);
    assert_eq!(found.matches("Error TS6059").count(), 2, "{found}");
    assert_eq!(found.matches("Error ").count(), 2, "{found}");
    let files = "\"files\": [\"src/main.ts\", \"src/none.ts\"]";
    watched.write("tsconfig.json", tsconfig.replace("\"include\": [\"src\"]", files));
    let found = watched.follow("a file that is not there", &["tsconfig.json"]);
    assert_eq!(found.matches("Error ").count(), 1, "{found}");
    expect_codes(&found, &["TS6053"], &[]);
}
