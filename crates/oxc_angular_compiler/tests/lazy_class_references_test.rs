//! `lazy_class_references`: the runtime reads the classes that `ɵsetClassMetadata` and
//! `ɵɵsetNgModuleScope` name when it needs them, as a class of a file that imports this one may not
//! exist yet when this file runs.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{CompilationMode, TransformOptions, transform_angular_file};

const SOURCE: &str = "import { Component, NgModule, ViewChild } from '@angular/core';
import { Child } from './child';
@Component({ selector: 'a-b', template: '', standalone: false })
export class Cmp { @ViewChild(Child) child; constructor(a: Child) {} }
@NgModule({ declarations: [Cmp, Child], id: 'x' }) export class Mod {}
";

/// The code without white space.
fn compile(options: &TransformOptions) -> String {
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "a.ts", SOURCE, Some(options), None);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    result.code.split_whitespace().collect()
}

#[test]
fn metadata_has_getters_and_a_scope_has_functions() {
    let options = TransformOptions { lazy_class_references: true, ..Default::default() };
    let code = compile(&options);
    for expected in [
        r#"{type:Component,getargs(){return[{selector:"a-b",template:"",standalone:false}];}}"#,
        "{child:[{type:ViewChild,getargs(){return[Child];}}]}",
        r#"{type:NgModule,getargs(){return[{declarations:[Cmp,Child],id:"x"}];}}"#,
        "i0.ɵɵsetNgModuleScope(Mod,{declarations:()=>[Cmp,Child]});",
    ] {
        assert!(code.contains(expected), "no {expected} in {code}");
    }
}

/// As `ngc` writes them.
#[test]
fn they_are_read_at_once_by_default() {
    let code = compile(&TransformOptions::default());
    assert!(!code.contains("getargs"), "{code}");
    assert!(code.contains("{type:ViewChild,args:[Child]}"), "{code}");
    assert!(code.contains("i0.ɵɵsetNgModuleScope(Mod,{declarations:[Cmp,Child]});"), "{code}");
}

#[test]
fn a_partial_declaration_does_not_change() {
    let partial = |lazy_class_references| {
        let compilation_mode = CompilationMode::Partial;
        compile(&TransformOptions { compilation_mode, lazy_class_references, ..Default::default() })
    };
    assert_eq!(partial(true), partial(false));
}
