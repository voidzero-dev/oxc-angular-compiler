//! `useDefineForClassFields: false` in JIT mode, whose output is JavaScript.
//!
//! A field initializer then runs in the constructor, after the parameter
//! properties are assigned: Angular code reads injected services there
//! (`b = this.svc.v`), and the Angular CLI sets the option for an app.
//!
//! The expected code was compared with ngtsc's JIT transform followed by
//! TypeScript's emit (compiler-cli 22.3.4, `target: ES2022`). Only the names of
//! temporaries differ.

use std::path::Path;

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, transform_angular_file};

const SOURCE: &str = "import { Component, Input } from '@angular/core';
export class Svc { v = 1; }
const key = () => 'k';
@Component({ selector: 'a-a', template: '' })
export class A {
  static count = 0;
  static label: string;
  b = this.svc.v;
  c?: number;
  declare d: number;
  @Input() e = this.b;
  @Input() f?: string;
  #g = this.e;
  [key()] = this.#g;
  'h-i' = 3;
  accessor j = this.b;
  k = this.j;
  constructor(private svc: Svc, public readonly t: Svc) {
    'use strict';
    console.log(this.k);
  }
}
export class B extends A {
  c = 2;
  svc2;
}
export class C extends A {
  y = this.z.v;
  constructor(private z: Svc) {
    const before = 1;
    super(z, z);
    console.log(this.y, before);
  }
}
";

fn jit(source: &str, options: TransformOptions) -> String {
    let options = TransformOptions { jit: true, ..options };
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "a.ts", source, Some(&options), None);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    result.code.chars().filter(|c| !c.is_whitespace()).collect()
}

#[test]
fn moves_initializers_into_the_constructor() {
    let options =
        TransformOptions { use_define_for_class_fields: Some(false), ..Default::default() };
    let code = jit(SOURCE, options);
    for expected in [
        "exportclassSvc{constructor(){this.v=1;}}",
        "letA=classA{static{_key=key();}static{this.count=0;}#g;#_j_accessor_storage;\
         getj(){returnthis.#_j_accessor_storage;}\
         setj(value){this.#_j_accessor_storage=value;}\
         constructor(svc,t){\"usestrict\";this.svc=svc;this.t=t;\
         this.b=this.svc.v;this.e=this.b;this.#g=this.e;this[_key]=this.#g;this[\"h-i\"]=3;\
         this.#_j_accessor_storage=this.b;this.k=this.j;console.log(this.k);}\
         static{this.ctorParameters=()=>[{type:Svc},{type:Svc}];}\
         static{this.propDecorators={e:[{type:Input}],f:[{type:Input}]};}};",
        "exportclassBextendsA{constructor(..._args){super(..._args);this.c=2;}}",
        "exportclassCextendsA{constructor(z){constbefore=1;super(z,z);this.z=z;\
         this.y=this.z.v;console.log(this.y,before);}}",
    ] {
        assert!(code.contains(expected), "missing `{expected}`:\n{code}");
    }
}

/// TypeScript declares the parameter properties too (`svc;`).
#[test]
fn keeps_class_fields_otherwise() {
    let source = "import { Directive } from '@angular/core';
@Directive({}) export class A { a = 1; b?: number; constructor(private c: number) {} }
class D { c: number; }";
    let expected = "classA{c;a=1;b;constructor(c){this.c=c;}staticctorParameters=";
    for use_define_for_class_fields in [None, Some(true)] {
        let code =
            jit(source, TransformOptions { use_define_for_class_fields, ..Default::default() });
        assert!(code.contains(expected), "{code}");
        assert!(code.contains("classD{c;}"), "{code}");
    }
}

/// Without the option, the tsconfig decides where other files are read.
#[test]
fn reads_the_tsconfig() {
    let source = "import { Directive } from '@angular/core';
@Directive({}) export class A { a = 1; }";
    let dir = tempfile::TempDir::new().unwrap();
    let tsconfig = dir.path().join("tsconfig.json");
    let compile = |config: &str, options: TransformOptions| {
        std::fs::write(&tsconfig, config).unwrap();
        let tsconfig_path = Some(tsconfig.clone());
        let base_dir = Some(Path::to_path_buf(dir.path()));
        jit(source, TransformOptions { tsconfig_path, base_dir, ..options })
    };
    let read = || TransformOptions { resolve_imported_values: true, ..Default::default() };
    let off = r#"{ "compilerOptions": { "target": "ES2022", "useDefineForClassFields": false } }"#;
    let on = r#"{"compilerOptions":{"target":"ES2022"}}"#;
    assert!(compile(off, read()).contains("constructor(){this.a=1;}"));
    assert!(compile("{}", read()).contains("constructor(){this.a=1;}"));
    assert!(compile(on, read()).contains("classA{a=1;"));
    // The option wins, and no file is read without `resolve_imported_values`.
    let set = TransformOptions { use_define_for_class_fields: Some(true), ..read() };
    assert!(compile(off, set).contains("classA{a=1;"));
    assert!(compile(off, TransformOptions::default()).contains("classA{a=1;"));
}
