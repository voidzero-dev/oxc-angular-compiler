//! What the Angular CLI says besides the tsconfig: `aot: false`.

use oxc_angular_typecheck::driver::DriverOptions;

use crate::cases;
use crate::updates::{Watched, expect_codes, tsconfig_with_packages};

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
