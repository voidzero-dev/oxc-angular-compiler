//! From Angular 22.3.2 on, ngtsc writes a constructor parameter's type through the file's
//! own import (`reusableImport` in compiler-cli's `typeToValue`), and keeps that import.
//! Every expected value is @angular/compiler-cli 22.3.3's.

#![cfg(feature = "cross_file_elision")]

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    AngularVersion, CompilationMode, TransformOptions, transform_angular_file,
};
use tempfile::TempDir;

const SERVICES: &str = "import { Injectable } from '@angular/core';
@Injectable() export class Svc {}
export default class Dflt {}
export interface I { a: number }
export namespace NS { export class Inner {} }
export { Svc as Re } from './s2';
export type { Svc as TypeOnly } from './s2';
export class M_Factory {}
";

fn compile(source: &str, version: Option<(u32, u32, u32)>, partial: bool) -> String {
    compile_with(source, &[], version, partial)
}

fn compile_with(
    source: &str,
    files: &[(&str, &str)],
    version: Option<(u32, u32, u32)>,
    partial: bool,
) -> String {
    let dir = TempDir::new().unwrap();
    let core = dir.path().join("node_modules/@angular/core");
    std::fs::create_dir_all(&core).unwrap();
    std::fs::write(core.join("package.json"), r#"{ "types": "index.d.ts" }"#).unwrap();
    std::fs::write(core.join("index.d.ts"), "export declare class ElementRef {}").unwrap();
    std::fs::write(dir.path().join("s.ts"), SERVICES).unwrap();
    std::fs::write(dir.path().join("s2.ts"), "export class Svc {}").unwrap();
    for (name, content) in files {
        std::fs::write(dir.path().join(name), content).unwrap();
    }
    let path = dir.path().join("a.ts");
    std::fs::write(&path, source).unwrap();
    let options = TransformOptions {
        cross_file_elision: true,
        resolve_imported_values: true,
        angular_version: version
            .map(|(major, minor, patch)| AngularVersion::new(major, minor, patch)),
        compilation_mode: if partial { CompilationMode::Partial } else { CompilationMode::Full },
        ..Default::default()
    };
    let allocator = Allocator::default();
    let result =
        transform_angular_file(&allocator, path.to_str().unwrap(), source, Some(&options), None);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    result.code.replace('\'', "\"").chars().filter(|c| !c.is_whitespace()).collect()
}

fn check(code: &str, expected: &[&str]) {
    for expected in expected {
        assert!(code.contains(expected), "expected {expected} in\n{code}");
    }
}

const SOURCE: &str =
    "import { Component, ElementRef, Injectable, NgModule, Optional } from '@angular/core';
import { Svc, Svc as Al, NS, Re, M_Factory } from './s';
import Dflt from './s';
import * as s from './s';
@Injectable() export class A {
  constructor(a: Svc, b: Al, c: s.Svc, d: Dflt, e: NS.Inner, f: s.NS.Inner, g: Re | null) {}
}
@Component({ selector: 'c', template: '' }) export class C {
  constructor(e: ElementRef, a: Svc, @Optional() b: Al) {}
}
@NgModule({}) export class M { constructor(a: Svc, b: M_Factory) {} }";

#[test]
fn a_type_is_written_through_its_own_import() {
    for version in [(22, 3, 2), (22, 3, 4), (23, 0, 0)] {
        let code = compile(SOURCE, Some(version), false);
        check(
            &code,
            &[
                "import{Component,ElementRef,Injectable,NgModule,Optional}from\"@angular/core\";",
                // `M_Factory` is the name of the module's own factory.
                "import{Svc,SvcasAl,NS,Re}from\"./s\";",
                "importDfltfrom\"./s\";import*assfrom\"./s\";",
                "(i0.ɵɵinject(Svc),i0.ɵɵinject(Al),i0.ɵɵinject(s.Svc),i0.ɵɵinject(Dflt),i0.ɵɵinject(NS.Inner),i0.ɵɵinject(s.NS.Inner),i0.ɵɵinject(Re))",
                "()=>[{type:Svc},{type:Al},{type:s.Svc},{type:Dflt},{type:NS.Inner},{type:s.NS.Inner},{type:Re}],",
                "(i0.ɵɵdirectiveInject(ElementRef),i0.ɵɵdirectiveInject(Svc),i0.ɵɵdirectiveInject(Al,8))",
                "()=>[{type:ElementRef},{type:Svc},{type:Al,decorators:[{type:Optional}]}],",
                "(i0.ɵɵinject(Svc),i0.ɵɵinject(i1.M_Factory))",
                "()=>[{type:Svc},{type:i1.M_Factory}],",
            ],
        );
    }
    let code = compile(SOURCE, Some((22, 3, 3)), true);
    check(
        &code,
        &[
            "deps:[{token:Svc},{token:Al},{token:s.Svc},{token:Dflt},{token:NS.Inner},{token:s.NS.Inner},{token:Re}]",
            "deps:[{token:ElementRef},{token:Svc},{token:Al,optional:true}]",
            "deps:[{token:Svc},{token:i1.M_Factory}]",
            "ctorParameters:()=>[{type:Svc},{type:i1.M_Factory}]",
        ],
    );
}

/// Without a version Oxc writes the older form, which reads the same bindings.
#[test]
fn an_older_version_writes_a_generated_import() {
    for version in [None, Some((19, 0, 0)), Some((22, 3, 0))] {
        let code = compile(SOURCE, version, false);
        check(
            &code,
            &[
                "import{Component,Injectable,NgModule,Optional}from\"@angular/core\";",
                "import*asi1from\"./s\";",
                "(i0.ɵɵinject(i1.Svc),i0.ɵɵinject(i1.Svc),i0.ɵɵinject(i1.Svc),i0.ɵɵinject(Dflt),i0.ɵɵinject(i1.NS.Inner),i0.ɵɵinject(i1.NS.Inner),i0.ɵɵinject(i1.Re))",
                "()=>[{type:i0.ElementRef},{type:i1.Svc},{type:i1.Svc,decorators:[{type:Optional}]}],",
            ],
        );
        assert!(!code.contains("import{Svc"), "{code}");
    }
}

/// `isReusableImport` reads the name at the class: a parameter or type parameter of that
/// name hides the import there, and only there.
#[test]
fn a_hidden_import_is_not_reused() {
    let code = compile(
        "import { Injectable } from '@angular/core';
import { Svc } from './s';
@Injectable() export class J { constructor(b: Svc) {} }
@Injectable() export class G<Svc> { constructor(a: Svc) {} }
export function f() {
  @Injectable() class L { constructor(a: Svc) {} }
  return L;
}
export function g(Svc: any) {
  @Injectable() class N { constructor(a: Svc) {} }
  return N;
}",
        Some((22, 3, 3)),
        false,
    );
    check(
        &code,
        &[
            "||J)(i0.ɵɵinject(Svc))",
            "G_Factory(__ngFactoryType__){i0.ɵɵinvalidFactory();}",
            "||L)(i0.ɵɵinject(Svc))",
            "||N)(i0.ɵɵinject(i1.Svc))",
            "ɵsetClassMetadata(N,[{type:Injectable}],()=>[{type:i1.Svc}],null)",
        ],
    );
}

/// The import has to name a value of the module (`hasValueExport`): `import { TypeOnly }`
/// of an `export type { TypeOnly }` does not link, nor does an unknown export. ngtsc still
/// takes the class as the token.
#[test]
fn an_import_without_a_value_is_not_reused() {
    let code = compile(
        "import { Injectable } from '@angular/core';
import { TypeOnly } from './s';
import { Missing } from './missing';
@Injectable() export class T { constructor(a: TypeOnly, b: Missing) {} }",
        Some((22, 3, 3)),
        false,
    );
    check(&code, &["(i0.ɵɵinject(i1.TypeOnly),i0.ɵɵinject(i2.Missing))"]);
    assert!(!code.contains("import{TypeOnly") && !code.contains("import{Missing"), "{code}");
}

/// The class of an `export default` is a value of its module like any other, named or not,
/// and with an interface of its name.
#[test]
fn an_import_of_a_default_class_is_reused() {
    let source = "import { Injectable } from '@angular/core';
import { Dx, An, Mx, Fx } from './barrel';
import { default as Dy } from './named';
import Dz from './named';
import Anon from './unnamed';
@Injectable() export class A {
  constructor(a: Dx, b: Dy, c: Dz, d: An, e: Mx, f: Fx, g: Anon) {}
}";
    let files = [
        ("named.ts", "export default class Named {}"),
        ("unnamed.ts", "export default class {}"),
        ("merged.ts", "export default interface M { a: 1 }\nexport default class M {}"),
        ("function.ts", "export default function F() {}\nexport default interface F { a: 1 }"),
        (
            "barrel.ts",
            "export { default as Dx } from './named';
export { default as An } from './unnamed';
export { default as Mx } from './merged';
export { default as Fx } from './function';",
        ),
    ];
    let code = compile_with(source, &files, Some((22, 3, 2)), false);
    check(
        &code,
        &[
            "import{Dx,An,Mx,Fx}from\"./barrel\";import{defaultasDy}from\"./named\";importDzfrom\"./named\";importAnonfrom\"./unnamed\";",
            "(i0.ɵɵinject(Dx),i0.ɵɵinject(Dy),i0.ɵɵinject(Dz),i0.ɵɵinject(An),i0.ɵɵinject(Mx),i0.ɵɵinject(Fx),i0.ɵɵinject(Anon))",
            "()=>[{type:Dx},{type:Dy},{type:Dz},{type:An},{type:Mx},{type:Fx},{type:Anon}],",
        ],
    );
    let code = compile_with(source, &files, Some((22, 3, 0)), false);
    check(
        &code,
        &[
            "(i0.ɵɵinject(i1.Dx),i0.ɵɵinject(i2.default),i0.ɵɵinject(Dz),i0.ɵɵinject(i1.An),i0.ɵɵinject(i1.Mx),i0.ɵɵinject(i1.Fx),i0.ɵɵinject(Anon))",
            "import*asi1from\"./barrel\";import*asi2from\"./named\";",
        ],
    );
    assert!(!code.contains("import{Dx"), "{code}");
}
