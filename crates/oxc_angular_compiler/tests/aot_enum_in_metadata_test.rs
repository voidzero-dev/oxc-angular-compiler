//! An `enum` inside a decorator's metadata expression (a `useFactory` arrow,
//! a function or class expression) is lowered by oxc's TypeScript transform,
//! which needs the semantic model built with `with_enum_eval`. Without it,
//! this panicked in both full and partial compilation.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{CompilationMode, TransformOptions, transform_angular_file};

const SOURCE: &str = r"
import {Component, InjectionToken} from '@angular/core';

export const T = new InjectionToken<number>('t');

@Component({
  selector: 'c',
  template: '',
  providers: [
    {provide: T, useFactory: () => { enum E { A = 1 } return E.A; }},
    {provide: T, useFactory: function () { enum F { B = 2 } return F.B; }},
  ],
})
export class C {}
";

fn compact(options: &TransformOptions) -> String {
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "test.ts", SOURCE, Some(options), None);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    result.code.chars().filter(|c| !c.is_whitespace()).collect()
}

const ARROW: &str =
    "useFactory:()=>{letE=/*@__PURE__*/function(E){E[E[\"A\"]=1]=\"A\";returnE;}({});returnE.A;}";
const FUNCTION: &str = "useFactory:function(){letF=/*@__PURE__*/function(F){F[F[\"B\"]=2]=\"B\";returnF;}({});returnF.B;}";

#[test]
fn enum_in_metadata_is_lowered_in_full_mode() {
    let code = compact(&TransformOptions::default());
    // `ɵɵProvidersFeature` and `ɵsetClassMetadata` each carry the factories.
    assert_eq!(code.matches(ARROW).count(), 2, "{code}");
    assert_eq!(code.matches(FUNCTION).count(), 2, "{code}");
}

#[test]
fn enum_in_metadata_is_lowered_in_partial_mode() {
    let code = compact(&TransformOptions {
        compilation_mode: CompilationMode::Partial,
        ..Default::default()
    });
    assert_eq!(code.matches(ARROW).count(), 2, "{code}");
    assert_eq!(code.matches(FUNCTION).count(), 2, "{code}");
}
