//! The type of `ɵprov` in the `.d.ts` (compiler's `createInjectableType`):
//! `ɵɵInjectableDeclaration<any>` from 22.1.6 and 22.2.0-next.6 on, the class with
//! `any` for each type parameter before. 22.1.5 and 22.1.6, and 22.2.0-next.5 and
//! 22.2.0-next.6, are the published `@angular/compiler` packages on both sides of
//! the change.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{AngularVersion, TransformOptions, transform_angular_file};

/// The type argument of `ɵprov` for every class `version` compiles.
fn prov_types(version: Option<&str>) -> Vec<String> {
    let allocator = Allocator::default();
    let source =
        "import {Component, Directive, Injectable, NgModule, Pipe, Service} from '@angular/core';
@Injectable() export class A<T, U> {}
@Injectable() @Component({selector: 'b', template: ''}) export class B {}
@Injectable() @Directive({selector: 'c'}) export class C {}
@Injectable() @Pipe({name: 'd'}) export class D {}
@Injectable() @NgModule({}) export class E {}
@Service() export class F {}";
    let options = TransformOptions {
        angular_version: version.map(|v| AngularVersion::parse(v).expect("a version")),
        ..Default::default()
    };
    let result = transform_angular_file(&allocator, "a.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    result
        .dts_declarations
        .iter()
        .flat_map(|class| class.members.lines())
        .filter_map(|line| line.strip_prefix("static ɵprov: i0.ɵɵInjectableDeclaration<"))
        .map(|rest| rest.trim_end_matches(">;").to_string())
        .collect()
}

#[test]
fn it_is_any_from_22_1_6_and_22_2_0_next_6() {
    for version in [None, Some("22.1.6"), Some("22.2.0-next.6"), Some("22.2.0"), Some("22.3.4")] {
        assert_eq!(prov_types(version), ["any"; 6], "{version:?}");
    }
}

#[test]
fn it_is_the_class_before() {
    for version in ["22.0.8", "22.1.5", "22.2.0-next.5"] {
        assert_eq!(
            prov_types(Some(version)),
            ["A<any, any>", "B", "C", "D", "E", "F"],
            "{version}"
        );
    }
}
