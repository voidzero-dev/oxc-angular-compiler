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

/// The import lines of the output for [`SOURCE`] in the file `path`.
fn imports(path: &str, options: TransformOptions) -> Vec<String> {
    imports_of(SOURCE, path, options)
}

fn imports_of(source: &str, path: &str, options: TransformOptions) -> Vec<String> {
    let allocator = Allocator::default();
    let options = TransformOptions { jit: true, import_helpers: Some(true), ..options };
    let result = transform_angular_file(&allocator, path, source, Some(&options), None);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    result.code.lines().filter(|line| line.starts_with("import ")).map(str::to_string).collect()
}

#[test]
fn an_import_without_a_value_use_is_removed() {
    assert_eq!(
        imports("a.ts", TransformOptions::default()),
        [
            "import { Component, Input } from \"@angular/core\";",
            "import { Param, used } from \"./dep\";",
            "import \"./effect\";",
            "import { __decorate } from \"tslib\";",
        ]
    );
}

/// ngtsc drops the decorators of a parameter or a lowered member that it can't
/// read. TypeScript has seen what they name by then.
#[test]
fn an_import_that_a_dropped_decorator_uses_stays() {
    let source =
        "import { Directive, Inject, InjectionToken, Input, Optional } from '@angular/core';
import { P, type Type } from './p';
import { Q, Shadowed } from './q';
import * as ns from './ns';
import Default from './default';
import { OnlyType } from './type';
const T = new InjectionToken<number>('t');
export class Plain { constructor(@(P) a: string) {} }
export class Two { constructor(@(Q) a: string, @Optional() b: string) {} }
@Directive({ selector: 'a' })
export class A {
  @(Inject(T)) @Input() a = 1;
  @((Shadowed: any) => (Default as Type, Shadowed as OnlyType)) @Input() b = 1;
  constructor(@ns.a.b() a: string) {}
}
";
    assert_eq!(
        imports_of(source, "a.ts", TransformOptions::default()),
        [
            "import { Directive, Inject, InjectionToken, Input, Optional } from \"@angular/core\";",
            "import { P } from \"./p\";",
            "import { Q } from \"./q\";",
            "import * as ns from \"./ns\";",
            "import Default from \"./default\";",
            "import { __decorate } from \"tslib\";",
        ]
    );
}

/// TypeScript writes the value of a member for its name, so the enum has no use.
#[cfg(feature = "cross_file_elision")]
#[test]
fn an_import_of_a_const_enum_that_a_dropped_decorator_reads_goes() {
    let dir = tempfile::TempDir::new().unwrap();
    let values = "export const enum E { A = 1 } export function dec(a: number): any {}";
    std::fs::write(dir.path().join("values.ts"), values).unwrap();
    let source = "import { Injectable } from '@angular/core';
import { E, dec } from './values';
@Injectable()
export class A { constructor(@(dec(E.A)) a: string) {} }
";
    let file = dir.path().join("a.ts");
    std::fs::write(&file, source).unwrap();
    let options = TransformOptions {
        resolve_imported_values: true,
        base_dir: Some(dir.path().to_path_buf()),
        ..TransformOptions::default()
    };
    assert_eq!(
        imports_of(source, file.to_str().unwrap(), options),
        [
            "import { Injectable } from \"@angular/core\";",
            "import { dec } from \"./values\";",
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
    let file = dir.path().join("a.ts");
    std::fs::write(&file, SOURCE).unwrap();
    let options = TransformOptions {
        resolve_imported_values: true,
        base_dir: Some(dir.path().to_path_buf()),
        tsconfig_path: Some(tsconfig),
        ..TransformOptions::default()
    };
    let imports = imports(&file.to_string_lossy(), options);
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
