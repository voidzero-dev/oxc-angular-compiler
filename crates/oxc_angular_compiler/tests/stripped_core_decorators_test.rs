//! ngtsc removes every decorator that is imported from `@angular/core` from
//! the members and the constructor parameters of a class that it compiles
//! (`_stripAngularDecorators` in `transform/src/transform.ts`): the import
//! decides, not the name. `@Optional()` on a property is listed in
//! `setClassMetadata` and gone from the class. One that stays is lowered to
//! `__decorate([Optional()], A.prototype, "s", void 0)`, which defines a
//! property of the prototype that `this.s = ...` can't write.
//!
//! The expected decorators are what ngtsc (`@angular/compiler-cli` 22.3.3)
//! leaves for the same sources.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{CompilationMode, TransformOptions, transform_angular_file};

const HEADER: &str = "\
import { Attribute, Component, Directive, Host, Inject, Injectable, NgModule, Optional, Pipe, Self as Me, SkipSelf } from '@angular/core'
import * as core from '@angular/core'
import * as lib from './lib'
import { Other, Input } from './lib'
";

const MEMBERS: &str = "\
  @Optional() a = 1
  @Inject(lib.TOKEN) b = 2
  @Me() c() {}
  @core.SkipSelf() get d() { return 1 }
  @Component({}) set e(value: number) {}
  @Host() static f = 3
  @Attribute accessor g = 4
  @Optional() 'h-h' = 5
  @Optional() ['i'] = 6
  @Optional() @Other() j = 7
  @Other() @Injectable() k = 8
  @Input() l = 9
  @lib.Optional() m = 10
  n(@Optional() value: number) {}
";

/// The decorators on the members (and their parameters) that the output still
/// has: all but the first line of a member's text that starts with `@`.
fn left(source: &str, options: &TransformOptions) -> Vec<String> {
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "a.ts", source, Some(options), None);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let class = result.code.find("class A").expect("the class");
    let body = &result.code[class..];
    let end = body.find("static ɵ").unwrap_or(body.len());
    body[..end]
        .match_indices('@')
        .map(|(at, _)| {
            let name = &body[at + 1..];
            name[..name.find(|c: char| !c.is_alphanumeric() && c != '.').unwrap()].to_string()
        })
        .collect()
}

fn class_with(decorator: &str, modifiers: &str) -> String {
    format!("{HEADER}{decorator}\nexport {modifiers}class A {{\n{MEMBERS}}}\n")
}

#[test]
fn every_core_decorator_of_a_member_is_removed_from_a_compiled_class() {
    for decorator in [
        "@Component({ selector: 'a-a', template: '' })",
        "@Directive({ selector: '[a]' })",
        "@Directive()",
        "@Pipe({ name: 'a' })",
        "@Injectable()",
        "@NgModule({})",
        "@core.Injectable({ providedIn: 'root' })",
    ] {
        for compilation_mode in [CompilationMode::Full, CompilationMode::Partial] {
            for emit_class_metadata in [true, false] {
                let options = TransformOptions {
                    compilation_mode,
                    emit_class_metadata,
                    ..TransformOptions::default()
                };
                assert_eq!(
                    left(&class_with(decorator, ""), &options),
                    ["Other", "Other", "Input", "lib.Optional", "Optional"],
                    "{decorator} {compilation_mode:?} {emit_class_metadata}"
                );
            }
        }
    }
}

/// `@Service` (22.0) is compiled on its own path.
#[test]
fn every_core_decorator_of_a_member_is_removed_from_a_service() {
    let source = class_with("@core.Service()", "");
    assert_eq!(
        left(&source, &TransformOptions::default()),
        ["Other", "Other", "Input", "lib.Optional", "Optional"]
    );
}

/// ngtsc leaves a class alone that has no Angular class decorator.
#[test]
fn a_class_that_is_not_compiled_keeps_its_decorators() {
    let source = format!("{HEADER}@Other()\nexport class A {{ @Optional() a = 1 }}\n");
    assert_eq!(left(&source, &TransformOptions::default()), ["Optional"]);
    let source = format!("{HEADER}export class A {{ constructor(@Optional() a: any) {{}} }}\n");
    assert_eq!(left(&source, &TransformOptions::default()), ["Optional"]);
}

/// The removed decorator is still listed in `setClassMetadata`, which names
/// its import.
#[test]
fn a_removed_decorator_stays_in_the_class_metadata() {
    let allocator = Allocator::default();
    let source = "\
import { Component, Optional, inject } from '@angular/core'
import { S } from './s'
@Component({ selector: 'a-a', template: '' })
export class A { @Optional() s = inject(S, { optional: true }) }
";
    let options = TransformOptions { emit_class_metadata: true, ..TransformOptions::default() };
    let code = transform_angular_file(&allocator, "a.ts", source, Some(&options), None).code;
    let one_line = code.split_whitespace().collect::<Vec<_>>().join("");
    assert!(code.contains("export class A { s = inject(S, { optional: true })"), "{code}");
    assert!(code.contains("import { Component, Optional, inject } from '@angular/core'"), "{code}");
    assert!(one_line.contains("{s:[{type:Optional}]}"), "{code}");
}
