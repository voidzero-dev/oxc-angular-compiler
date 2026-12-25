//! `strictInjectionParameters`: NG2016 for a constructor inherited from a
//! base class declared in another file.
//!
//! ngtsc's `checkInheritanceOfInjectable` (annotations/common/src/
//! diagnostics.ts) reads the base class through the whole program: imports,
//! re-exports, `export *`, default exports, namespace imports, `const`
//! aliases and tsconfig path aliases. oxc follows the same imports when
//! `resolve_imported_values` is on (the Vite plugin always sets it); without
//! it only bases declared in the same file are checked
//! (`ng2016_inherited_ctor_test.rs`).
//!
//! Every expectation was checked against @angular/compiler-cli 22.3.0
//! (`NgtscProgram` over the same files, `strictInjectionParameters` on,
//! structural and semantic diagnostics, full and partial mode give the same
//! result; with the option off there is no NG2016).

#![cfg(feature = "cross_file_elision")]

use oxc_allocator::Allocator;
use oxc_angular_compiler::{CompilationMode, TransformOptions, TransformResult};
use tempfile::TempDir;

const MODES: [CompilationMode; 2] = [CompilationMode::Full, CompilationMode::Partial];

fn write(dir: &TempDir, name: &str, content: &str) -> String {
    let path = dir.path().join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, content).unwrap();
    path.to_string_lossy().into_owned()
}

fn options(mode: CompilationMode) -> TransformOptions {
    TransformOptions {
        compilation_mode: mode,
        strict_injection_parameters: true,
        resolve_imported_values: true,
        ..Default::default()
    }
}

/// Write `files` to a new directory and compile its `main.ts` with
/// `options` (`tsconfig.json`, when one of the files, is set as
/// `tsconfig_path`).
fn transform(files: &[(&str, &str)], mut options: TransformOptions) -> TransformResult {
    let dir = TempDir::new().unwrap();
    for (name, content) in files {
        let path = write(&dir, name, content);
        if *name == "tsconfig.json" {
            options.tsconfig_path = Some(path.into());
        }
    }
    let (_, source) = files.iter().find(|(name, _)| *name == "main.ts").unwrap();
    let allocator = Allocator::default();
    let path = dir.path().join("main.ts").to_string_lossy().into_owned();
    oxc_angular_compiler::transform_angular_file(&allocator, &path, source, Some(&options), None)
}

/// `(kind, class, base)` of each NG2016 for `main.ts`, in order, with
/// ` (NG2006)` after the kind for a base without a decorator, and the other
/// error messages.
fn ng2016_of(
    files: &[(&str, &str)],
    result: &TransformResult,
) -> (Vec<(String, String, String)>, Vec<String>) {
    let (_, source) = files.iter().find(|(name, _)| *name == "main.ts").unwrap();
    let mut found = Vec::new();
    let mut other = Vec::new();
    for d in &result.diagnostics {
        let message = d.message.to_string();
        let parsed = message.strip_prefix("The ").and_then(|rest| {
            let (head, tail) = rest.split_once(" inherits its constructor from ")?;
            let (kind, class) = head.split_once(' ')?;
            Some((kind.to_string(), class.to_string(), tail.split_once(',')?.0.to_string()))
        });
        let Some((kind, class, base)) = parsed else {
            other.push(message);
            continue;
        };
        // The message names the derived class, which the label points at.
        let label = &d.labels.as_slice()[0];
        let start = label.offset() as usize;
        assert_eq!(&source[start..start + label.len() as usize], class);
        // The help is the base's, as in the same-file check.
        if d.code.to_string() == "NG2006" {
            found.push((format!("{kind} (NG2006)"), class, base));
            continue;
        }
        assert!(
            message.ends_with(&format!(
                "Either add an explicit constructor to {class} or change {base}'s constructor to \
                 use parameters that are valid for DI."
            )),
            "{message}"
        );
        found.push((kind, class, base));
    }
    (found, other)
}

/// [`ng2016_of`] in full and partial mode, which must agree.
fn ng2016(files: &[(&str, &str)]) -> (Vec<(String, String, String)>, Vec<String>) {
    let [full, partial] = MODES.map(|mode| ng2016_of(files, &transform(files, options(mode))));
    assert_eq!(full, partial, "full and partial mode differ");
    full
}

fn triples(list: &[(&str, &str, &str)]) -> Vec<(String, String, String)> {
    list.iter().map(|(k, c, b)| (k.to_string(), c.to_string(), b.to_string())).collect()
}

fn assert_ng2016(files: &[(&str, &str)], expected: &[(&str, &str, &str)]) {
    let (found, other) = ng2016(files);
    assert_eq!(found, triples(expected));
    assert!(other.is_empty(), "unexpected errors: {other:?}");
}

const DIRECTIVE_BASE: &str = "\
import {Directive} from '@angular/core';
@Directive()
export abstract class Base { constructor(x: string) {} }
";

const C_EXTENDS_BASE: &str = "\
import {Component} from '@angular/core';
import {Base} from './base';
@Component({selector: 'c', template: ''})
export class C extends Base {}
";

/// c01, c02: an abstract `@Directive()` or abstract `@Injectable()` base in
/// another file.
#[test]
fn abstract_directive_and_injectable_bases() {
    assert_ng2016(
        &[("base.ts", DIRECTIVE_BASE), ("main.ts", C_EXTENDS_BASE)],
        &[("component", "C", "Base")],
    );
    assert_ng2016(
        &[
            (
                "base.ts",
                "import {Injectable} from '@angular/core';
                 @Injectable()
                 export abstract class Base { constructor(x: string) {} }",
            ),
            (
                "main.ts",
                "import {Injectable} from '@angular/core';
                 import {Base} from './base';
                 @Injectable()
                 export class S extends Base {}",
            ),
        ],
        &[("injectable", "S", "Base")],
    );
}

/// Without `resolve_imported_values` only same-file bases are checked, and
/// nothing is read; without `strictInjectionParameters` there is no NG2016.
#[test]
fn options_off_report_nothing_and_read_nothing() {
    let files = [("base.ts", DIRECTIVE_BASE), ("main.ts", C_EXTENDS_BASE)];
    for mode in MODES {
        let no_values = TransformOptions { resolve_imported_values: false, ..options(mode) };
        let result = transform(&files, no_values);
        assert_eq!(ng2016_of(&files, &result), (vec![], vec![]));
        assert!(result.dependencies.is_empty(), "{:?}", result.dependencies);

        let not_strict = TransformOptions { strict_injection_parameters: false, ..options(mode) };
        let result = transform(&files, not_strict);
        assert_eq!(ng2016_of(&files, &result), (vec![], vec![]));
    }
}

/// The base file (and the barrel it is read through) is a dependency of the
/// result, so an edit to it compiles the derived file again.
#[test]
fn base_files_are_dependencies() {
    let files = [
        ("base.ts", DIRECTIVE_BASE),
        ("index.ts", "export * from './base';"),
        (
            "main.ts",
            "import {Component} from '@angular/core';
             import {Base} from './index';
             @Component({selector: 'c', template: ''})
             export class C extends Base {}",
        ),
    ];
    for mode in MODES {
        let result = transform(&files, options(mode));
        let (found, _) = ng2016_of(&files, &result);
        assert_eq!(found, triples(&[("component", "C", "Base")]));
        for name in ["base.ts", "index.ts"] {
            assert!(
                result.dependencies.iter().any(|dep| {
                    std::path::Path::new(dep).file_name().is_some_and(|file| file == name)
                }),
                "{name} not in {:?}",
                result.dependencies
            );
        }
    }
}

/// c03, c04, c18: a base that ngtsc reports with NG2006 (no Angular
/// decorator, a handler that failed: a directive with a selector, a concrete
/// `@Injectable()`, `jit: true`) gets no NG2016, and oxc reports no NG2006.
/// A lenient handler (abstract `@Injectable({providedIn})`, `useValue`)
/// registers the base as invalid. An abstract derived class, a pipe, a
/// `useFactory` injectable and a `jit` directive are not checked.
#[test]
fn which_bases_and_derived_classes_count() {
    assert_ng2016(
        &[
            ("base.ts", "export abstract class Base { constructor(x: string) {} }"),
            ("main.ts", C_EXTENDS_BASE),
        ],
        &[("component (NG2006)", "C", "Base")],
    );
    assert_ng2016(
        &[
            (
                "base.ts",
                "import {Injectable} from '@angular/core';
                 @Injectable() export class Base { constructor(x: string) {} }",
            ),
            ("main.ts", C_EXTENDS_BASE),
        ],
        &[],
    );
    assert_ng2016(
        &[
            (
                "base.ts",
                "import {Directive, Injectable} from '@angular/core';
                 @Directive({selector: '[b]'}) export class BSel { constructor(x: string) {} }
                 @Directive() export abstract class Base { constructor(x: string) {} }
                 @Injectable({providedIn: 'root'}) export abstract class BRoot { constructor(x: string) {} }
                 @Directive({jit: true}) export abstract class BJit { constructor(x: string) {} }
                 @Injectable({providedIn: 'root', useValue: 1}) export class BUse { constructor(x: string) {} }",
            ),
            (
                "main.ts",
                "import {Component, Directive, Injectable, Pipe} from '@angular/core';
                 import {BSel, Base, BRoot, BJit, BUse} from './base';
                 @Component({selector: 'a', template: ''}) export class CSel extends BSel {}
                 @Component({selector: 'b', template: ''}) export abstract class CAbs extends Base {}
                 @Injectable() export class CRoot extends BRoot {}
                 @Component({selector: 'c', template: ''}) export class CJit extends BJit {}
                 @Component({selector: 'd', template: ''}) export class CUse extends BUse {}
                 @Pipe({name: 'p'}) export class P extends Base { transform() {} }
                 @Injectable({providedIn: 'root', useFactory: () => null}) export class IUse extends Base {}
                 @Directive({selector: '[x]', jit: true}) export class DJit extends Base {}",
            ),
        ],
        &[
            ("injectable", "CRoot", "BRoot"),
            ("component (NG2006)", "CJit", "BJit"),
            ("component", "CUse", "BUse"),
        ],
    );
}

/// c05: a chain across files, through an undecorated base with no
/// constructor; the message names the base that has the constructor. Also
/// through a decorated intermediate with no constructor.
#[test]
fn chains_across_files() {
    assert_ng2016(
        &[
            (
                "main.ts",
                "import {Component} from '@angular/core';
                 import {B} from './b';
                 @Component({selector: 'c', template: ''})
                 export class C extends B {}",
            ),
            ("b.ts", "import {CBase} from './c';\nexport abstract class B extends CBase {}"),
            (
                "c.ts",
                "import {Directive} from '@angular/core';
                 @Directive()
                 export abstract class CBase { constructor(x: string) {} }",
            ),
        ],
        &[("component", "C", "CBase")],
    );
    assert_ng2016(
        &[
            (
                "main.ts",
                "import {Component} from '@angular/core';
                 import {B} from './b';
                 @Component({selector: 'c', template: ''})
                 export class C extends B {}",
            ),
            (
                "b.ts",
                "import {Directive} from '@angular/core';
                 import {Mid} from './mid';
                 @Directive() export abstract class B extends Mid {}",
            ),
            (
                "mid.ts",
                "import {CBase} from './c';
                 abstract class Local extends CBase {}
                 export abstract class Mid extends Local {}",
            ),
            (
                "c.ts",
                "import {Directive} from '@angular/core';
                 @Directive()
                 export abstract class CBase { constructor(x: string) {} }",
            ),
        ],
        &[("component", "C", "CBase")],
    );
}

/// c06, c30: barrels, `export {X as Y} from`, and `import {X}; export {X}`.
#[test]
fn barrels_and_re_exports() {
    assert_ng2016(
        &[
            ("base.ts", DIRECTIVE_BASE),
            ("index.ts", "export * from './base';"),
            ("named.ts", "export {Base as B2} from './index';"),
            (
                "reexp.ts",
                "import {Base} from './base';
                 export {Base as B3};",
            ),
            (
                "main.ts",
                "import {Component} from '@angular/core';
                 import {Base} from './index';
                 import {B2} from './named';
                 import {B3} from './reexp';
                 @Component({selector: 'c', template: ''})
                 export class C extends Base {}
                 @Component({selector: 'd', template: ''})
                 export class D extends B2 {}
                 @Component({selector: 'e', template: ''})
                 export class E extends B3 {}",
            ),
        ],
        &[("component", "C", "Base"), ("component", "D", "Base"), ("component", "E", "Base")],
    );
}

/// c07: a default export imported under another name; the message names
/// the declaration.
#[test]
fn default_export() {
    assert_ng2016(
        &[
            (
                "base.ts",
                "import {Directive} from '@angular/core';
                 @Directive()
                 export default abstract class Base { constructor(x: string) {} }",
            ),
            (
                "main.ts",
                "import {Component} from '@angular/core';
                 import Whatever from './base';
                 import {default as Named} from './base';
                 @Component({selector: 'c', template: ''})
                 export class C extends Whatever {}
                 @Component({selector: 'd', template: ''})
                 export class D extends Named {}",
            ),
        ],
        &[("component", "C", "Base"), ("component", "D", "Base")],
    );
}

/// c08: a namespace import member, and a tsconfig `paths` alias.
#[test]
fn namespace_import_and_path_alias() {
    assert_ng2016(
        &[
            ("base.ts", DIRECTIVE_BASE),
            (
                "tsconfig.json",
                r#"{"compilerOptions": {"baseUrl": ".", "paths": {"@app/*": ["./*"]}}}"#,
            ),
            (
                "main.ts",
                "import {Component} from '@angular/core';
                 import * as b from './base';
                 import {Base as Aliased} from '@app/base';
                 @Component({selector: 'c', template: ''})
                 export class C extends b.Base {}
                 @Component({selector: 'd', template: ''})
                 export class D extends Aliased {}",
            ),
        ],
        &[("component", "C", "Base"), ("component", "D", "Base")],
    );
}

/// c10: a generic base whose constructor takes the class's type parameter.
#[test]
fn generic_base() {
    assert_ng2016(
        &[
            (
                "base.ts",
                "import {Directive} from '@angular/core';
                 @Directive()
                 export abstract class Base<T> { constructor(x: T) {} }
                 @Directive()
                 export abstract class Ok<T> { constructor(x: Array<T>) {} }",
            ),
            (
                "main.ts",
                "import {Component} from '@angular/core';
                 import {Base, Ok} from './base';
                 @Component({selector: 'c', template: ''})
                 export class C extends Base<string> {}
                 @Component({selector: 'd', template: ''})
                 export class D extends Ok<string> {}",
            ),
        ],
        &[("component", "C", "Base")],
    );
}

/// c11, c40: a mixin call is not followed; a `const` alias is, in the base
/// file (also of an imported class) and in the derived file.
#[test]
fn mixins_and_const_aliases() {
    assert_ng2016(
        &[
            (
                "base.ts",
                "import {Directive} from '@angular/core';
                 @Directive()
                 export abstract class Base { constructor(x: string) {} }
                 export function mixin<T extends abstract new (...a: any[]) => any>(b: T) { abstract class M extends b {} return M; }
                 export const Alias = Base;",
            ),
            (
                "mid.ts",
                "import {Base} from './base';
                 export const Re = Base;",
            ),
            (
                "main.ts",
                "import {Component} from '@angular/core';
                 import {Base, mixin, Alias} from './base';
                 import {Re} from './mid';
                 const Local = Base;
                 @Component({selector: 'c', template: ''})
                 export class C extends mixin(Base) {}
                 @Component({selector: 'd', template: ''})
                 export class D extends Alias {}
                 @Component({selector: 'e', template: ''})
                 export class E extends Re {}
                 @Component({selector: 'f', template: ''})
                 export class F extends Local {}",
            ),
        ],
        &[("component", "D", "Base"), ("component", "E", "Base"), ("component", "F", "Base")],
    );
}

/// c12: a base in a declaration file, of a package or not, has no factory
/// without `ɵfac`. What its parameters are is never checked.
#[test]
fn declaration_file_bases() {
    let files = &[
        ("node_modules/lib/package.json", r#"{"name": "lib", "types": "index.d.ts"}"#),
        (
            "node_modules/lib/index.d.ts",
            "import * as i0 from '@angular/core';
             declare abstract class Compiled {
               constructor(x: string);
               static ɵfac: i0.ɵɵFactoryDeclaration<Compiled, never>;
               static ɵdir: i0.ɵɵDirectiveDeclaration<Compiled, never, never, {}, {}, never, never, true, never>;
             }
             declare abstract class Plain { constructor(x: string); }
             declare abstract class Overloaded { constructor(); constructor(x: string); }
             declare class Inherits extends Plain {}
             declare const Mixed: {new (x: string): Plain};
             declare class Mixin extends Mixed {}
             export { Compiled, Plain as Renamed, Overloaded, Inherits, Mixed, Mixin };",
        ),
        ("node_modules/untyped/package.json", r#"{"name": "untyped", "main": "index.js"}"#),
        ("node_modules/untyped/index.js", "export class Plain { constructor(x) {} }"),
        (
            "local.d.ts",
            "export declare abstract class InDts { constructor(x: string); static ɵfac: any; }
             export declare class Plain { private constructor(x?: string); }",
        ),
        ("base.ts", "import {Renamed} from 'lib'; export class Base extends Renamed {}"),
        (
            "main.ts",
            "import {Component, Injectable} from '@angular/core';
             import {Compiled, Renamed, Overloaded, Inherits, Mixed, Mixin} from 'lib';
             import {InDts, Plain} from './local';
             import {Plain as Untyped} from 'untyped';
             import {Base} from './base';
             @Component({selector: 'a', template: ''}) export class A extends Compiled {}
             @Component({selector: 'b', template: ''}) export class B extends Renamed {}
             @Component({selector: 'c', template: ''}) export class C extends Overloaded {}
             @Component({selector: 'd', template: ''}) export class D extends InDts {}
             @Injectable() export class E extends Plain {}
             @Component({selector: 'f', template: ''}) export class F extends Inherits {}
             @Component({selector: 'g', template: ''}) export class G extends Mixed {}
             @Component({selector: 'h', template: ''}) export class H extends Mixin {}
             @Component({selector: 'i', template: ''}) export class I extends Untyped {}
             @Component({selector: 'j', template: ''}) export class J extends Base {}",
        ),
    ];
    let no_decorator = "component (NG2006)";
    assert_ng2016(
        files,
        &[
            (no_decorator, "B", "Plain"),
            ("injectable (NG2006)", "E", "Plain"),
            (no_decorator, "F", "Plain"),
            (no_decorator, "J", "Plain"),
        ],
    );
}

/// c13: why the base's parameter has no token, read in the base file:
/// imported interface, `import type` class, imported `const enum`, a lib
/// type (`Partial<T>`), imported type alias, a namespace import's interface,
/// a local interface, no type. A class, `@Inject` or `T | null` is a token.
#[test]
fn base_parameter_reasons() {
    assert_ng2016(
        &[
            (
                "types.ts",
                "export interface Foo { a: number }
                 export class Svc {}
                 export const enum Kind { A }
                 export type Alias = Foo;",
            ),
            (
                "bases.ts",
                "import {Directive, Inject} from '@angular/core';
                 import {Foo, Svc, Kind, Alias} from './types';
                 import type {Svc as TSvc} from './types';
                 import * as t from './types';
                 @Directive() export abstract class BIface { constructor(x: Foo) {} }
                 @Directive() export abstract class BTypeOnly { constructor(x: TSvc) {} }
                 @Directive() export abstract class BClass { constructor(x: Svc) {} }
                 @Directive() export abstract class BInject { constructor(@Inject('tok') x: Foo) {} }
                 @Directive() export abstract class BEnum { constructor(x: Kind) {} }
                 @Directive() export abstract class BLib { constructor(x: Partial<Svc>) {} }
                 @Directive() export abstract class BAlias { constructor(x: Alias) {} }
                 @Directive() export abstract class BNs { constructor(x: t.Foo) {} }
                 interface Local {}
                 @Directive() export abstract class BLocal { constructor(x: Local) {} }
                 @Directive() export abstract class BNoType { constructor(x) {} }
                 @Directive() export abstract class BUnion { constructor(x: Svc | null) {} }",
            ),
            (
                "main.ts",
                "import {Component} from '@angular/core';
                 import {BIface, BTypeOnly, BClass, BInject, BEnum, BLib, BAlias, BNs, BLocal, BNoType, BUnion} from './bases';
                 @Component({selector: 'BIface', template: ''}) export class CBIface extends BIface {}
                 @Component({selector: 'BTypeOnly', template: ''}) export class CBTypeOnly extends BTypeOnly {}
                 @Component({selector: 'BClass', template: ''}) export class CBClass extends BClass {}
                 @Component({selector: 'BInject', template: ''}) export class CBInject extends BInject {}
                 @Component({selector: 'BEnum', template: ''}) export class CBEnum extends BEnum {}
                 @Component({selector: 'BLib', template: ''}) export class CBLib extends BLib {}
                 @Component({selector: 'BAlias', template: ''}) export class CBAlias extends BAlias {}
                 @Component({selector: 'BNs', template: ''}) export class CBNs extends BNs {}
                 @Component({selector: 'BLocal', template: ''}) export class CBLocal extends BLocal {}
                 @Component({selector: 'BNoType', template: ''}) export class CBNoType extends BNoType {}
                 @Component({selector: 'BUnion', template: ''}) export class CBUnion extends BUnion {}",
            ),
        ],
        &[
            ("component", "CBIface", "BIface"),
            ("component", "CBTypeOnly", "BTypeOnly"),
            ("component", "CBEnum", "BEnum"),
            ("component", "CBLib", "BLib"),
            ("component", "CBAlias", "BAlias"),
            ("component", "CBNs", "BNs"),
            ("component", "CBLocal", "BLocal"),
            ("component", "CBNoType", "BNoType"),
        ],
    );
}

/// c30: a package interface (`Signal<T>` of `@angular/core`) has no value; a
/// package class (`ElementRef`) is a token. A base inside a namespace
/// (`NS.Inner`, `b.NS.Inner`) is not reported by ngtsc either.
#[test]
fn package_types_and_namespace_bases() {
    assert_ng2016(
        &[
            (
                "node_modules/@angular/core/package.json",
                r#"{"name": "@angular/core", "types": "index.d.ts"}"#,
            ),
            (
                "node_modules/@angular/core/index.d.ts",
                "export declare const Component: any;
                 export declare const Directive: any;
                 export interface Signal<T> { (): T }
                 export declare class ElementRef<T = any> { nativeElement: T }",
            ),
            (
                "base.ts",
                "import {Directive, Signal, ElementRef} from '@angular/core';
                 @Directive() export abstract class BSig { constructor(x: Signal<number>) {} }
                 @Directive() export abstract class BEl { constructor(x: ElementRef) {} }
                 export namespace NS { @Directive() export abstract class Inner { constructor(x: string) {} } }",
            ),
            (
                "reexp.ts",
                "import {BSig} from './base';
                 export {BSig};
                 export {BEl as default} from './base';",
            ),
            (
                "main.ts",
                "import {Component} from '@angular/core';
                 import {BSig} from './reexp';
                 import Def from './reexp';
                 import {NS} from './base';
                 import * as b from './base';
                 @Component({selector: 'a', template: ''}) export class CSig extends BSig {}
                 @Component({selector: 'b', template: ''}) export class CEl extends Def {}
                 @Component({selector: 'c', template: ''}) export class CNs extends NS.Inner {}
                 @Component({selector: 'd', template: ''}) export class CNs2 extends b.NS.Inner {}",
            ),
        ],
        &[("component", "CSig", "BSig")],
    );
}

/// c40: a namespace re-export (`export * as nsx`), read off a named import
/// (`nsx.Base`) or a namespace import (`m.nsx.Base`), also through `export *`
/// and an exported `import * as`.
#[test]
fn namespace_re_exports() {
    assert_ng2016(
        &[
            ("base.ts", DIRECTIVE_BASE),
            ("mid.ts", "export * as nsx from './base';"),
            ("star.ts", "export * from './mid';"),
            ("ns.ts", "import * as nsy from './base';\nexport {nsy};"),
            (
                "main.ts",
                "import {Component} from '@angular/core';
                 import {nsx} from './mid';
                 import * as m from './mid';
                 import * as s from './star';
                 import {nsy} from './ns';
                 @Component({selector: 'a', template: ''}) export class C extends nsx.Base {}
                 @Component({selector: 'b', template: ''}) export class E extends m.nsx.Base {}
                 @Component({selector: 'c', template: ''}) export class F extends s.nsx.Base {}
                 @Component({selector: 'd', template: ''}) export class G extends nsy.Base {}",
            ),
        ],
        &[
            ("component", "C", "Base"),
            ("component", "E", "Base"),
            ("component", "F", "Base"),
            ("component", "G", "Base"),
        ],
    );
}

/// A `const` alias of a member read off a namespace re-export, in the
/// derived file (`const A = nsx.Base`, `const N = nsx` then `N.Base`) or in
/// the file the base is imported from (`export const Re = m.nsx.Base`).
#[test]
fn const_aliases_of_namespace_members() {
    assert_ng2016(
        &[
            ("base.ts", DIRECTIVE_BASE),
            ("barrel.ts", "export * as nsx from './base';"),
            ("re.ts", "import * as m from './barrel';\nexport const Re = m.nsx.Base;"),
            (
                "main.ts",
                "import {Component} from '@angular/core';
                 import {nsx} from './barrel';
                 import {Re} from './re';
                 const A = nsx.Base;
                 const N = nsx;
                 @Component({selector: 'a', template: ''}) export class C1 extends A {}
                 @Component({selector: 'b', template: ''}) export class C2 extends Re {}
                 @Component({selector: 'c', template: ''}) export class C3 extends N.Base {}",
            ),
        ],
        &[("component", "C1", "Base"), ("component", "C2", "Base"), ("component", "C3", "Base")],
    );
}

/// An anonymous `export default class` is no class to ngtsc's
/// `readBaseClass` (`isNamedClassDeclaration`): the walk stops there, both
/// when it has the constructor and when its own base does.
#[test]
fn anonymous_default_class_bases() {
    assert_ng2016(
        &[
            (
                "root.ts",
                "import {Directive} from '@angular/core';
                 @Directive() export abstract class Root { constructor(x: string) {} }",
            ),
            (
                "anon.ts",
                "import {Root} from './root';\nexport default abstract class extends Root {}",
            ),
            (
                "anon2.ts",
                "import {Directive} from '@angular/core';
                 @Directive() export default abstract class { constructor(x: string) {} }",
            ),
            (
                "main.ts",
                "import {Component} from '@angular/core';
                 import Anon from './anon';
                 import Anon2 from './anon2';
                 @Component({selector: 'a', template: ''}) export class C5 extends Anon {}
                 @Component({selector: 'b', template: ''}) export class C6 extends Anon2 {}",
            ),
        ],
        &[],
    );
}

/// Files that import each other: a base file importing the derived file
/// (c40), and an `extends` cycle across files, which TypeScript reports (TS2506).
#[test]
fn import_cycles_terminate() {
    assert_ng2016(
        &[
            ("base.ts", DIRECTIVE_BASE),
            (
                "mid.ts",
                "import {Base} from './base';
                 export const Re = Base;
                 import {D} from './main';
                 export abstract class UsesMain { d = D; }",
            ),
            (
                "main.ts",
                "import {Component} from '@angular/core';
                 import {Re} from './mid';
                 @Component({selector: 'b', template: ''}) export class D extends Re {}",
            ),
        ],
        &[("component", "D", "Base")],
    );
    let (found, other) = ng2016(&[
        ("a.ts", "import {B} from './b';\nexport abstract class A extends B {}"),
        ("b.ts", "import {A} from './a';\nexport abstract class B extends A {}"),
        (
            "main.ts",
            "import {Component} from '@angular/core';
                 import {A} from './a';
                 @Component({selector: 'c', template: ''}) export class C extends A {}",
        ),
    ]);
    assert!(found.is_empty(), "{found:?}");
    assert_eq!(other, ["'A' is referenced directly or indirectly in its own base expression."]);
}

/// Bases oxc cannot follow give no error: an unresolvable module, a missing
/// export. A `fileReplacements` replacement is read in place of the file it
/// replaces.
#[test]
fn unresolvable_bases_and_file_replacements() {
    assert_ng2016(
        &[
            ("base.ts", DIRECTIVE_BASE),
            (
                "main.ts",
                "import {Component} from '@angular/core';
                 import {Missing} from './nowhere';
                 import {Nope} from './base';
                 @Component({selector: 'a', template: ''}) export class A extends Missing {}
                 @Component({selector: 'b', template: ''}) export class B extends Nope {}",
            ),
        ],
        &[],
    );

    let dir = TempDir::new().unwrap();
    let base = write(&dir, "base.ts", "export abstract class Base {}");
    let replacement = write(&dir, "base.prod.ts", DIRECTIVE_BASE);
    let main = write(&dir, "main.ts", C_EXTENDS_BASE);
    for mode in MODES {
        let options = TransformOptions {
            file_replacements: Some([(base.clone().into(), replacement.clone().into())].into()),
            ..options(mode)
        };
        let allocator = Allocator::default();
        let result = oxc_angular_compiler::transform_angular_file(
            &allocator,
            &main,
            C_EXTENDS_BASE,
            Some(&options),
            None,
        );
        let files = [("main.ts", C_EXTENDS_BASE)];
        assert_eq!(ng2016_of(&files, &result).0, triples(&[("component", "C", "Base")]));
    }
}
