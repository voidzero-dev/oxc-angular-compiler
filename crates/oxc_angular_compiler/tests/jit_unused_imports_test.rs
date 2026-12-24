//! Imports without a value use, in JIT mode. Its output is JavaScript, in which
//! the next build step can't tell that a name was only a type.
//!
//! The expected code is what ngtsc's JIT transform followed by TypeScript's emit
//! gives (compiler-cli 22.3.4).

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, transform_angular_file};

const SOURCE: &str = "import { Component, HostBinding, Input, type OnInit } from '@angular/core';
import { Param, Property, Shadowed, Unused, used } from './dep';
import * as unused from './dep';
import Default, { type Type } from './types';
import {} from './empty';
import './effect';
@Component({ selector: 'a-a', template: '' })
export class A {
  @Input() a?: Property;
  b = [used, (Shadowed: Default) => Shadowed];
  constructor(param: Param) {}
}
";

/// The import lines of the output.
fn imports(options: TransformOptions) -> Vec<String> {
    let allocator = Allocator::default();
    let options = TransformOptions { jit: true, import_helpers: Some(true), ..options };
    let path = options
        .base_dir
        .as_ref()
        .map_or_else(|| "a.ts".into(), |dir| dir.join("a.ts").to_string_lossy().into_owned());
    let result = transform_angular_file(&allocator, &path, SOURCE, Some(&options), None);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    result.code.lines().filter(|line| line.starts_with("import ")).map(str::to_string).collect()
}

#[test]
fn an_import_without_a_value_use_is_removed() {
    assert_eq!(
        imports(TransformOptions::default()),
        [
            "import { Component, Input } from \"@angular/core\";",
            "import { Param, used } from \"./dep\";",
            "import \"./effect\";",
            "import { __decorate } from \"tslib\";",
        ]
    );
}

#[cfg(feature = "cross_file_elision")]
#[test]
fn verbatim_module_syntax_keeps_it() {
    let dir = tempfile::TempDir::new().unwrap();
    let tsconfig = dir.path().join("tsconfig.json");
    std::fs::write(&tsconfig, r#"{ "compilerOptions": { "verbatimModuleSyntax": true } }"#)
        .unwrap();
    std::fs::write(dir.path().join("a.ts"), SOURCE).unwrap();
    let imports = imports(TransformOptions {
        resolve_imported_values: true,
        base_dir: Some(dir.path().to_path_buf()),
        tsconfig_path: Some(tsconfig),
        ..TransformOptions::default()
    });
    assert_eq!(
        imports,
        [
            "import { Component, HostBinding, Input } from \"@angular/core\";",
            "import { Param, Property, Shadowed, Unused, used } from \"./dep\";",
            "import * as unused from \"./dep\";",
            "import Default from \"./types\";",
            "import \"./empty\";",
            "import \"./effect\";",
            "import { __decorate } from \"tslib\";",
        ]
    );
}
