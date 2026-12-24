//! Where the helpers of lowered decorators come from: `importHelpers` of the compiler options, as
//! in TypeScript. The declarations are those of TypeScript 6.0.3.

use std::path::PathBuf;

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, transform_angular_file};

const DECORATE: &str = r#"var __decorate = (this && this.__decorate) || function (decorators, target, key, desc) {
    var c = arguments.length, r = c < 3 ? target : desc === null ? desc = Object.getOwnPropertyDescriptor(target, key) : desc, d;
    if (typeof Reflect === "object" && typeof Reflect.decorate === "function") r = Reflect.decorate(decorators, target, key, desc);
    else for (var i = decorators.length - 1; i >= 0; i--) if (d = decorators[i]) r = (c < 3 ? d(r) : c > 3 ? d(target, key, r) : d(target, key)) || r;
    return c > 3 && r && Object.defineProperty(target, key, r), r;
};
"#;
const PARAM: &str = "var __param = (this && this.__param) || function (paramIndex, decorator) {
    return function (target, key) { decorator(target, key, paramIndex); }
};
";
const SOURCE: &str = "import { Component } from '@angular/core';
import { Foo } from './foo';
@Component({ jit: true, template: '' })
export class A { constructor(@Foo() a: string) {} }
";

fn compile(source: &str, options: &TransformOptions) -> String {
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "/app/a.ts", source, Some(options), None);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    result.code
}

#[test]
fn declares_the_helpers_by_default() {
    let code = compile(SOURCE, &TransformOptions::default());
    assert!(code.contains(DECORATE), "{code}");
    assert!(code.contains(PARAM), "{code}");
    assert!(!code.contains("tslib"), "{code}");
    // Before all else, but not before a directive, nor comments apart from the code.
    assert!(code.starts_with(&format!("{DECORATE}{PARAM}import ")), "{code}");
    for above in ["// a", "/* a */\n// b", "'use strict';\n// a"] {
        let code = compile(&format!("{above}\n{SOURCE}"), &TransformOptions::default());
        let comments = above.trim_start_matches("'use strict';\n");
        let expected = format!("{DECORATE}{PARAM}{comments}\nimport ");
        assert!(code.contains(&expected), "expected\n{expected}\nin\n{code}");
    }
    for above in ["/** a */\n", "// a\n// b\n", "#!/usr/bin/env node\n// a\n"] {
        for below in ["", "// c\n", "// c\n\n// d\n"] {
            let source = format!("{above}\n{below}{SOURCE}");
            let code = compile(&source, &TransformOptions::default());
            let expected = format!("{above}{DECORATE}{PARAM}\n{below}import ");
            assert!(code.starts_with(&expected), "expected\n{expected}\nin\n{code}");
        }
    }
    for above in ["'use strict';", "#!/usr/bin/env node", "#!/usr/bin/env node\n'use strict';"] {
        let code = compile(&format!("{above}\n{SOURCE}"), &TransformOptions::default());
        assert!(code.starts_with(&format!("{above}\n{DECORATE}{PARAM}import ")), "{code}");
    }
    let code = compile(&format!("\u{FEFF}{SOURCE}"), &TransformOptions::default());
    assert!(code.starts_with(&format!("\u{FEFF}{DECORATE}{PARAM}import ")), "{code}");
}

/// JIT mode prints the file anew, but the helpers stay as they are above.
#[test]
fn declares_the_same_helpers_in_jit_mode() {
    let options = TransformOptions { jit: true, ..Default::default() };
    let code = compile(SOURCE, &options);
    assert!(code.starts_with(&format!("{DECORATE}{PARAM}import ")), "{code}");
    assert!(!code.contains("tslib"), "{code}");
    // Not in a comment that has the text the compiler writes in their place
    for above in ["#!/usr/bin/env node\n", "\"use strict\";\n", "// a\n", "// var __ngHelpers;\n"] {
        let code = compile(&format!("{above}\n{SOURCE}"), &options);
        assert!(code.starts_with(&format!("{above}{DECORATE}{PARAM}import ")), "{code}");
    }
}

#[test]
fn declares_only_the_helpers_it_calls() {
    let code = compile(&SOURCE.replace("@Foo() ", ""), &TransformOptions::default());
    assert!(code.contains(DECORATE) && !code.contains("__param"), "{code}");
    // A helper's name is one no identifier of the file has.
    let code = compile(&format!("{SOURCE}export const __decorate = 1;"), &Default::default());
    assert!(code.contains("var __decorate_1 = (this && this.__decorate) || function"), "{code}");
    assert!(code.contains("A = __decorate_1(["), "{code}");
    // Nothing to lower.
    let source = SOURCE.replace("jit: true, ", "").replace("@Foo() a: string", "");
    let code = compile(&source, &TransformOptions::default());
    assert!(!code.contains("function (decorators"), "{code}");
}

#[test]
fn imports_the_helpers_from_tslib() {
    for jit in [false, true] {
        let options = TransformOptions { jit, import_helpers: Some(true), ..Default::default() };
        let code = compile(SOURCE, &options);
        assert!(code.contains("import { __decorate, __param } from \"tslib\";"), "{code}");
        assert!(!code.contains("var __decorate"), "{code}");
    }
}

/// The value of the project the file belongs to, through `extends`.
#[cfg(feature = "cross_file_elision")]
#[test]
fn follows_the_tsconfig() {
    let dir = tempfile::TempDir::new().unwrap();
    let write = |name: &str, text: &str| -> PathBuf {
        let path = dir.path().join(name);
        std::fs::write(&path, text).unwrap();
        path
    };
    write(
        "base.json",
        r#"{ "compilerOptions": { "importHelpers": true, "experimentalDecorators": true } }"#,
    );
    let tsconfig = |name: &str, own: &str| {
        write(name, &format!(r#"{{ "extends": "./base.json", "compilerOptions": {{ {own} }} }}"#))
    };
    let inherits = tsconfig("inherits.json", r#""target": "ES2022", "lib": ["ES2022"]"#);
    let overrides = tsconfig("overrides.json", r#""importHelpers": false"#);
    for (path, import_helpers, cross_file_elision, expected) in [
        (&inherits, None, true, true),
        (&overrides, None, true, false),
        // The option wins.
        (&inherits, Some(false), true, false),
        (&overrides, Some(true), true, true),
        // The tsconfig is only read where other files are.
        (&inherits, None, false, false),
    ] {
        for jit in [false, true] {
            let options = TransformOptions {
                jit,
                import_helpers,
                cross_file_elision,
                tsconfig_path: Some(path.clone()),
                ..Default::default()
            };
            let code = compile(SOURCE, &options);
            assert_eq!(code.contains("from \"tslib\""), expected, "{path:?}\n{code}");
        }
    }
}
