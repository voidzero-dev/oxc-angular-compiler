//! `useDefineForClassFields: false` in JIT mode, whose output is JavaScript.
//!
//! A field initializer then runs in the constructor, after the parameter
//! properties are assigned: Angular code reads injected services there
//! (`b = this.svc.v`), and the Angular CLI sets the option for an app.
//!
//! The expected code was compared with ngtsc's JIT transform followed by
//! TypeScript's emit (compiler-cli 22.3.4, `target: ES2022`). Only the names of
//! temporaries differ.

#[cfg(feature = "cross_file_elision")]
use std::path::Path;

use oxc_allocator::Allocator;
use oxc_angular_compiler::{CompilationMode, TransformOptions, transform_angular_file};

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
        "exportclassBextendsA{constructor(){super(...arguments);this.c=2;}}",
        "exportclassCextendsA{constructor(z){constbefore=1;super(z,z);this.z=z;\
         this.y=this.z.v;console.log(this.y,before);}}",
    ] {
        assert!(code.contains(expected), "missing `{expected}`:\n{code}");
    }
}

/// The classes TypeScript 6.0.3 writes a constructor for, which Angular reads as
/// an inherited one by this very text (`isDelegateCtor`).
#[test]
fn writes_the_constructor_of_a_derived_class_as_typescript_does() {
    let source = "import { Directive, Input } from '@angular/core';
class B { constructor(a?: any) {} }
@Directive({ providers: [{ provide: 'x', useValue: class In extends B { x = 1 } }] })
export class A1 extends B { @Input() x = 1; #y = 2; }
class A2 extends B { #x = 1; }
class A3 extends B { x; }
class A4 extends B { static x = 1; }
class A5 extends B { accessor x = 1; }
abstract class A6 extends B { abstract z: any; declare w: any; m() {} }
class A7 extends B { constructor(a: any) { super(a); } x = 1; }
class A8 { x = 1; }
const mixin = (Base: any) => class extends Base { x = 1; };
";
    let options =
        TransformOptions { use_define_for_class_fields: Some(false), ..Default::default() };
    let code = jit(source, options);
    let delegating = "constructor(){super(...arguments);this.x=1;}";
    for expected in [
        "useValue:classInextendsB{constructor(){super(...arguments);this.x=1;}}",
        "letA1=classA1extendsB{constructor(){super(...arguments);this.x=1;this.#y=2;}#y;",
        "classA2extendsB{#x=1;}",
        "classA3extendsB{}",
        "classA4extendsB{static{this.x=1;}}",
        "classA5extendsB{#_x_accessor_storage=1;",
        "classA6extendsB{m(){}}",
        "classA7extendsB{constructor(a){super(a);this.x=1;}}",
        "classA8{constructor(){this.x=1;}}",
        "=>classextendsBase{constructor(){super(...arguments);this.x=1;}}",
    ] {
        assert!(code.contains(expected), "missing `{expected}`:\n{code}");
    }
    assert_eq!(code.matches(delegating).count(), 2, "{code}");
    assert!(!code.contains("_args"), "{code}");
}

/// The transform that strips the types of AOT output keeps a constructor that
/// is there. ngtsc's own output has it too.
#[test]
fn aot_output_has_the_constructor_of_a_derived_class() {
    let source = "import { Component, Directive } from '@angular/core';
@Directive({}) class B { constructor(a?: any) {} }
class Plain extends B { x = 1; }
@Component({ selector: 'a-a', template: '' }) export class A extends Plain { x = 2; }
@Directive({ jit: true }) export class J extends B { x = 3; }
@Directive({}) export class N extends B { #x = 3; static s = 1; y?: number; }
@Directive({}) export class O extends B { constructor() { super(1); } x = 3; }
";
    let compile = |use_define: bool| {
        let options = TransformOptions {
            use_define_for_class_fields: Some(use_define),
            ..Default::default()
        };
        let allocator = Allocator::default();
        let result = transform_angular_file(&allocator, "a.ts", source, Some(&options), None);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        result.code
    };
    let code = compile(false);
    for expected in [
        "class Plain extends B { constructor() { super(...arguments); } x = 1; }",
        "class A extends Plain { constructor() { super(...arguments); } x = 2;",
        "class J extends B { constructor() { super(...arguments); } x = 3;",
        "class N extends B { #x = 3;",
        "class O extends B { constructor() { super(1); } x = 3;",
    ] {
        assert!(code.contains(expected), "missing `{expected}`:\n{code}");
    }
    assert!(!compile(true).contains("super(...arguments)"));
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
#[cfg(feature = "cross_file_elision")]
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

/// With `emitDecoratorMetadata`, a constructor in the source gives a class with
/// a decorator a `design:paramtypes` of its own. TypeScript writes none for a
/// constructor that it adds, so another package's dependency injection finds
/// the one of the base class.
#[cfg(feature = "cross_file_elision")]
#[test]
fn writes_no_constructor_that_decorator_metadata_would_list() {
    const CONSTRUCTOR: &str = "{ constructor() { super(...arguments); }";
    let dir = tempfile::TempDir::new().unwrap();
    let tsconfig = dir.path().join("tsconfig.json");
    let compile = |source: &str, metadata: bool, options: TransformOptions| {
        let config = format!(
            r#"{{ "compilerOptions": {{ "target": "ES2022", "useDefineForClassFields": false, "experimentalDecorators": true, "emitDecoratorMetadata": {metadata} }} }}"#
        );
        std::fs::write(&tsconfig, config).unwrap();
        let options = TransformOptions {
            tsconfig_path: Some(tsconfig.clone()),
            resolve_imported_values: true,
            ..options
        };
        let path = dir.path().join("a.ts");
        let allocator = Allocator::default();
        let path = path.to_str().unwrap();
        let result = transform_angular_file(&allocator, path, source, Some(&options), None);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        result.code
    };
    let default = TransformOptions::default;
    let partial = || TransformOptions { compilation_mode: CompilationMode::Partial, ..default() };
    let jit = || TransformOptions { jit: true, ..default() };

    let service = "import { Service } from 'typedi';
import { Base } from './base';
@Service() export class A extends Base { x = 1; }
";
    for options in [default(), partial(), jit()] {
        let code = compile(service, true, options.clone());
        assert_eq!(code, service);
        let code = compile(service, false, options);
        assert!(code.contains(CONSTRUCTOR), "{code}");
    }

    // The runtime compiler reads the text first, so what Angular may compile in the browser keeps
    // the constructor, and so does a class without metadata.
    let source = "import { Component, Directive, Injectable } from '@angular/core';
import { Field, Service } from 'typedi';
import { Base } from './base';
@Service() export class A extends Base { x = 1; }
@Service() @Injectable() export class B extends Base { x = 1; }
@Injectable() export class C extends Base { x = 1; }
export class D extends Base { @Field() x = 1; }
@Service() @Component({ selector: 'e-e', template: '' }) export class E extends Base { x = 1; }
@Directive({ jit: true }) @Service() export class F extends Base { x = 1; }
";
    for options in [default(), partial()] {
        let code = compile(source, true, options.clone());
        for (class, has_constructor) in
            [("A", false), ("B", false), ("C", true), ("D", true), ("E", true), ("F", true)]
        {
            let constructor = format!("class {class} extends Base {CONSTRUCTOR}");
            assert_eq!(code.contains(&constructor), has_constructor, "{class}:\n{code}");
        }
        assert_eq!(compile(source, false, options).matches(CONSTRUCTOR).count(), 6);
    }
    // There, the metadata is written here.
    let code = compile(source, true, jit());
    assert_eq!(code.matches("super(...arguments);").count(), 6, "{code}");
    assert!(!code.contains("design:paramtypes"), "{code}");
}
