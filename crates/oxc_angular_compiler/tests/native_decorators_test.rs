//! Decorators of other packages without TypeScript's `experimentalDecorators`: they are those of
//! JavaScript, called with a context object. ngtsc leaves them to TypeScript, which lowers them to
//! `__esDecorate`. The expected classes are what ngtsc 22.3.4's JIT transform makes of the source.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, transform_angular_file};

const SOURCE: &str =
    "import { Component, Input, Inject, HostListener, input, ElementRef } from '@angular/core';
import { Dep, type DepType } from './dep';
import { log, WithConfig, cls } from './deco';
@cls('x')
@Component({ selector: 'app-root', templateUrl: './a.html', styleUrl: './a.css' })
export class App extends Base {
  @Input() @WithConfig() size: string = 'default';
  @Input() other = 1;
  @WithConfig() plain = 2;
  sig = input(3);
  @log @HostListener('click', ['$event']) click(e: unknown) { return e; }
  @log get a() { return 1; }
  constructor(private el: ElementRef, @Inject(Dep) private dep: Dep) { super(); }
}
@cls('y') export class Plain { @log m() {} }
";

fn compile(source: &str, options: &TransformOptions) -> String {
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "/app/a.ts", source, Some(options), None);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    result.code
}

fn native(jit: bool) -> TransformOptions {
    TransformOptions { jit, experimental_decorators: Some(false), ..Default::default() }
}

const CLASS: &str = "@cls('x')
@Component({ selector: 'app-root', template: __NG_CLI_RESOURCE__0, styles: [__NG_CLI_RESOURCE__1] })
export class App extends Base {
  @WithConfig() size: string = 'default';
  other = 1;
  @WithConfig() plain = 2;
  sig = input(3);
  @log click(e: unknown) { return e; }
  @log get a() { return 1; }
  constructor(private el: ElementRef, private dep: Dep) { super(); }

static ctorParameters = () => [
    { type: ElementRef },
    { type: Dep, decorators: [{ type: Inject, args: [Dep] }] }
];
static propDecorators = {
    size: [{ type: Input }],
    other: [{ type: Input }],
    sig: [{ type: i0.Input, args: [{ isSignal: true, alias: \"sig\", required: false }] }],
    click: [{ type: HostListener, args: ['click', ['$event']] }]
};
}
@cls('y') export class Plain { @log m() {} }
";

#[test]
fn jit_mode_leaves_them_to_typescript() {
    let code = compile(SOURCE, &native(true));
    assert!(code.ends_with(CLASS), "{code}");
    assert!(code.contains("import __NG_CLI_RESOURCE__0 from "), "{code}");
    assert!(code.contains("import * as i0 from \"@angular/core\";"), "{code}");
    assert!(!code.contains("__decorate"), "{code}");
}

#[test]
fn so_do_the_classes_with_jit_true() {
    let source = SOURCE.replace("@Component({ ", "@Component({ jit: true, ");
    let code = compile(&source, &native(false));
    // The names of signals for debugging are those of the AOT program.
    let expected = CLASS.replace("@Component({ ", "@Component({ jit: true, ").replace(
        "input(3)",
        "input(3, /* @ts-ignore */ ...(ngDevMode ? [{ debugName: \"sig\" }] : /* istanbul ignore next */ []))",
    );
    assert!(code.ends_with(&expected), "{code}");
    assert!(!code.contains("__decorate"), "{code}");
    // One of only Angular's decorators does not need TypeScript.
    let code = compile(
        &format!("{source}@Component({{ jit: true, template: '' }}) class B {{}}\n"),
        &native(false),
    );
    assert!(code.contains("let B = class B {};\nB = __decorate(["), "{code}");
    assert!(!code.contains("App = __decorate("), "{code}");
}

#[test]
fn a_file_with_only_decorators_of_angular_is_javascript() {
    let source = "import { Component, Input } from '@angular/core';
@Component({ template: '' }) export class A { @Input() a: string = ''; }
";
    let code = compile(source, &native(true));
    assert_eq!(code, compile(source, &TransformOptions { jit: true, ..Default::default() }));
    assert!(code.contains("A = __decorate(["), "{code}");
    // Unless it is a local one of that name.
    let shadowed = "import { Component, Input } from '@angular/core';
@Component({ template: '' }) export class A {
  m(Input) { class B { @Input() a = 1; } }
}
";
    let code = compile(shadowed, &native(true));
    assert!(code.contains("class B { @Input() a = 1; }"), "{code}");
    assert!(code.contains("@Component({ template: '' }) export class A {"), "{code}");
}

#[test]
fn experimental_decorators_get_their_arguments() {
    for experimental_decorators in [None, Some(true)] {
        let options = TransformOptions { jit: true, experimental_decorators, ..Default::default() };
        let code = compile(SOURCE, &options);
        assert!(code.contains("__decorate([WithConfig()], App.prototype, \"size\", void 0)"));
        assert!(code.contains("App = __decorate(["), "{code}");
    }
}

/// The extra members of an `@Injectable()` class, and the statements after it.
#[test]
fn an_injectable_keeps_its_definitions() {
    let source = "import { Component, Injectable } from '@angular/core';
import { cls } from './deco';
@cls() @Injectable() @Component({ jit: true, template: '' })
export default class A {}
";
    let code = compile(source, &native(false));
    let class = "@cls() @Injectable() @Component({ jit: true, template: '' })
export default class A {
static ɵfac = ";
    assert!(code.contains(class), "{code}");
    assert!(code.contains("setClassMetadata(A,"), "{code}");
}

#[cfg(feature = "cross_file_elision")]
mod in_a_project {
    use super::*;

    fn project(files: &[(&str, &str)]) -> tempfile::TempDir {
        let dir = tempfile::TempDir::new().unwrap();
        for (name, text) in files {
            std::fs::write(dir.path().join(name), text).unwrap();
        }
        dir
    }

    fn compile_in(dir: &tempfile::TempDir, source: &str, options: TransformOptions) -> String {
        let allocator = Allocator::default();
        let path = dir.path().join("a.ts");
        let options = TransformOptions {
            tsconfig_path: Some(dir.path().join("tsconfig.json")),
            base_dir: Some(dir.path().to_path_buf()),
            resolve_imported_values: true,
            ..options
        };
        let path = path.to_str().unwrap();
        transform_angular_file(&allocator, path, source, Some(&options), None).code
    }

    #[test]
    fn follows_the_tsconfig() {
        for (tsconfig, option, native) in [
            (r#"{ "extends": "./base.json" }"#, None, false),
            (r#"{ "compilerOptions": { "target": "ES2022" } }"#, None, true),
            (r#"{ "compilerOptions": { "experimentalDecorators": false } }"#, None, true),
            (
                r#"{ "extends": "./base", "compilerOptions": { "experimentalDecorators": null } }"#,
                None,
                true,
            ),
            // Not known.
            (r#"{ "extends": "./missing.json" }"#, None, false),
            // The option wins.
            (r#"{ "extends": "./base.json" }"#, Some(false), true),
            (r#"{ "compilerOptions": {} }"#, Some(true), false),
        ] {
            let dir = project(&[
                ("tsconfig.json", tsconfig),
                ("base.json", r#"{ "compilerOptions": { "experimentalDecorators": true } }"#),
            ]);
            let options = TransformOptions {
                jit: true,
                experimental_decorators: option,
                ..Default::default()
            };
            let code = compile_in(&dir, SOURCE, options);
            assert_eq!(code.contains("@WithConfig() size"), native, "{tsconfig}\n{code}");
            assert_eq!(code.contains("__decorate(["), !native, "{tsconfig}\n{code}");
        }
    }

    /// `emitDecoratorMetadata` needs `experimentalDecorators` (TS5052).
    #[test]
    fn has_no_metadata() {
        let dir = project(&[(
            "tsconfig.json",
            r#"{ "compilerOptions": { "emitDecoratorMetadata": true } }"#,
        )]);
        let options = TransformOptions { jit: true, ..Default::default() };
        let code = compile_in(&dir, SOURCE, options);
        assert!(code.ends_with(CLASS), "{code}");
        assert!(!code.contains("metadata"), "{code}");
    }

    /// TypeScript needs the other files for these.
    #[test]
    fn has_no_reads_of_ambient_enums() {
        let dir = project(&[
            ("tsconfig.json", "{}"),
            ("t.d.ts", "export declare const enum E { K = 5 }\nexport interface I {}"),
        ]);
        let source = "import { Component, Input } from '@angular/core';
import { log } from './deco';
import { E, I } from './t';
declare const enum L { K = 7 }
@Component({ template: '', styles: [String(E.K)] })
export class A { @Input(String(E.K)) @log a = E.K; b = L.K; constructor(i: I) {} }
export { I };
";
        let code = compile_in(&dir, source, native(true));
        assert!(code.contains("@log a = 5 /* E.K */; b = 7 /* L.K */;"), "{code}");
        assert!(code.contains("styles: [String(5 /* E.K */)]"), "{code}");
        assert!(code.contains("a: [{ type: Input, args: [String(5 /* E.K */)] }]"), "{code}");
        assert!(code.contains("{ type: undefined }"), "{code}");
        assert!(!code.contains("export { I }"), "{code}");
    }
}
