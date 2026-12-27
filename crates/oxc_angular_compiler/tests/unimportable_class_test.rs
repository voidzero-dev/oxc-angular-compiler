//! NG3004 for a class in a list of an NgModule or in `hostDirectives` that the output can't
//! import: a package or a file that doesn't export it, or a relative path that leaves the
//! `rootDirs` of the tsconfig. Expected errors are ngtsc's, of 19.0.0 to 22.3.4.
#![cfg(feature = "cross_file_elision")]

use std::path::Path;

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, transform_angular_file};
use tempfile::TempDir;

/// The errors for `app/app.ts` in `dir`, whose text is `source`, each with the text it is at and
/// its help.
fn errors(dir: &Path, source: &str, files: &[(&str, &str)]) -> Vec<String> {
    let source = format!("import {{NgModule}} from '@angular/core';\n{source}");
    for (name, text) in files.iter().chain(&[("app/app.ts", source.as_str())]) {
        let path = dir.join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    let path = dir.join("app/app.ts");
    let tsconfig = dir.join("tsconfig.json");
    let options = TransformOptions {
        cross_file_elision: true,
        resolve_imported_values: true,
        base_dir: Some(dir.join("app")),
        tsconfig_path: tsconfig.is_file().then_some(tsconfig),
        ..Default::default()
    };
    let allocator = Allocator::default();
    let result =
        transform_angular_file(&allocator, &path.to_string_lossy(), &source, Some(&options), None);
    // As the compiler writes it: `/tmp` is a link on macOS.
    let root = std::fs::canonicalize(dir).unwrap().to_string_lossy().replace('\\', "/");
    let root = root.trim_start_matches("//?/");
    let errors = result.diagnostics.iter().map(|error| {
        let label = error.labels.first().unwrap();
        let marked = &source[label.offset() as usize..][..label.len() as usize];
        let code = error.code.number.as_deref().unwrap_or_default();
        let message = error.message.replace("\n  ", " ").replace(root, "");
        let help = error.help.as_deref().unwrap_or_default();
        format!("{code} {marked}: {message} {help}").trim_end().to_string()
    });
    errors.collect()
}

const INDEX: &str = "import * as i0 from '@angular/core';
import {Hidden, HiddenDir, Renamed} from './hidden';
import {Star} from './star';
export * from './star';
export {Renamed as Other, Options} from './hidden';
export declare class Lib {
  static hidden(): i0.ModuleWithProviders<Hidden>;
  static star(): i0.ModuleWithProviders<Star>;
  static renamed(): i0.ModuleWithProviders<Renamed>;
  static here(): i0.ModuleWithProviders<NotExported>;
  static itself(): i0.ModuleWithProviders<Lib>;
  static ɵmod: i0.ɵɵNgModuleDeclaration<Lib, never, never, never>;
}
declare class NotExported { static ɵmod: i0.ɵɵNgModuleDeclaration<NotExported, never, never, never>; }
export declare const LIST: readonly [typeof Lib, typeof HiddenDir];
export declare const FINE: readonly [typeof Lib, typeof Star];
";

const HIDDEN: &str = "import * as i0 from '@angular/core';
export interface Options { a: string }
export declare class Hidden { static ɵmod: i0.ɵɵNgModuleDeclaration<Hidden, never, never, never>; }
export declare class Renamed { static ɵmod: i0.ɵɵNgModuleDeclaration<Renamed, never, never, never>; }
export declare class HiddenDir { static ɵdir: i0.ɵɵDirectiveDeclaration<HiddenDir, 'h', never, {}, {}, never, never, true, never>; }
";

const STAR: &str = "import * as i0 from '@angular/core';
export declare class Star { static ɵmod: i0.ɵɵNgModuleDeclaration<Star, never, never, never>; }
";

fn not_exported(module: &str, class: &str) -> String {
    format!(
        "NG3004 {module}: Unable to import class {class}. The symbol is not exported from \
         /node_modules/lib/index.d.ts (module 'lib')."
    )
}

#[test]
fn class_that_its_package_does_not_export_cannot_be_imported() {
    let files = [
        ("node_modules/lib/package.json", r#"{"name": "lib", "types": "./index.d.ts"}"#),
        ("node_modules/lib/index.d.ts", INDEX),
        ("node_modules/lib/hidden.d.ts", HIDDEN),
        ("node_modules/lib/star.d.ts", STAR),
    ];
    let source = "import {Lib, LIST, FINE} from 'lib';
@NgModule({imports: [Lib.hidden()]}) export class M1 {}
@NgModule({exports: [LIST]}) export class M2 {}
@NgModule({imports: [Lib, Lib.here(), Lib.hidden()]}) export class M3 {}
@NgModule({imports: [Lib, Lib.star(), Lib.renamed(), Lib.itself(), ...FINE]}) export class M4 {}
";
    let expected = [
        not_exported("M1", "Hidden"),
        not_exported("M2", "HiddenDir"),
        not_exported("M3", "NotExported"),
    ];
    let dir = TempDir::new().unwrap();
    assert_eq!(errors(dir.path(), source, &files), expected);

    // One of these files could export it.
    for index in [
        format!("{INDEX}export * from './missing';\n"),
        format!("{INDEX}export {{Unknown}} from './missing';\n"),
        format!("{INDEX}export * from 'gone';\n"),
    ] {
        let dir = TempDir::new().unwrap();
        let mut files = files;
        files[1].1 = &index;
        assert_eq!(errors(dir.path(), source, &files), [""; 0], "{index}");
    }
}

/// The classes of a list that a declaration file has the type of.
#[test]
fn host_directive_of_a_list_that_its_package_does_not_export() {
    let index = "import {Hidden, Renamed} from './hidden';
import {Gone} from './gone';
export {Renamed as Other} from './hidden';
export declare const HIDDEN: readonly [typeof Hidden];
export declare const FINE: readonly [typeof Renamed];
export declare const GONE: readonly [typeof Gone];
";
    let hidden = "import * as i0 from '@angular/core';
export declare class Hidden { static ɵdir: i0.ɵɵDirectiveDeclaration<Hidden, 'h', never, {}, {}, never, never, true, never>; }
export declare class Renamed { static ɵdir: i0.ɵɵDirectiveDeclaration<Renamed, 'r', never, {}, {}, never, never, true, never>; }
";
    let files = [
        ("node_modules/lib/package.json", r#"{"name": "lib", "types": "./index.d.ts"}"#),
        ("node_modules/lib/index.d.ts", index),
        ("node_modules/lib/hidden.d.ts", hidden),
    ];
    let source = "import {Directive} from '@angular/core';
import {HIDDEN, FINE, GONE} from 'lib';
@Directive({hostDirectives: HIDDEN}) export class D1 {}
@Directive({hostDirectives: [HIDDEN[0]]}) export class D2 {}
@Directive({hostDirectives: [{directive: HIDDEN[0]}]}) export class D3 {}
@Directive({hostDirectives: FINE}) export class D4 {}
@Directive({hostDirectives: GONE}) export class D5 {}
";
    let expected = [
        not_exported("HIDDEN", "Hidden"),
        not_exported("HIDDEN[0]", "Hidden"),
        not_exported("HIDDEN[0]", "Hidden"),
        " GONE: @Directive.hostDirectives depends on 'GONE', whose value could not be read from the \
         module it is imported from. The class is compiled as if it was not there."
            .to_string(),
    ];
    let dir = TempDir::new().unwrap();
    assert_eq!(errors(dir.path(), source, &files), expected);
}

/// TypeScript resolves an alias (`import X = ns.A`) in what a module exports, so ngtsc finds the class
/// there.
#[test]
fn class_that_a_module_exports_as_an_alias_can_be_imported() {
    let declared = "import * as i0 from '@angular/core';
export declare class Same { static ɵdir: i0.ɵɵDirectiveDeclaration<Same, 's', never, {}, {}, never, never, true, never>; }
export declare class Renamed { static ɵdir: i0.ɵɵDirectiveDeclaration<Renamed, 'r', never, {}, {}, never, never, true, never>; }
export declare class Hidden { static ɵdir: i0.ɵɵDirectiveDeclaration<Hidden, 'h', never, {}, {}, never, never, true, never>; }
export declare class Mod { static ɵmod: i0.ɵɵNgModuleDeclaration<Mod, never, [typeof Same], [typeof Same]>; }
export declare const LIST: readonly [typeof Hidden];
";
    let written = "import {Directive, NgModule} from '@angular/core';
@Directive({selector: 's'}) export class Same {}
@Directive({selector: 'r'}) export class Renamed {}
@Directive({selector: 'h'}) export class Hidden {}
@NgModule({imports: [Same], exports: [Same]}) export class Mod {}
export const LIST = [Hidden];
";
    let index = "import * as classes from './classes';
import {inner} from './inner';
import Whole = classes;
import Own = Whole.Renamed;
export import Same = classes.Same;
export {Own as Other, Whole};
export import AMod = inner.Mod;
export {LIST} from './classes';
";
    let source = "import {Directive, forwardRef} from '@angular/core';
import {Same, Other, AMod, LIST} from 'lib';
import * as lib from 'lib';
const OWN = [Same, Other];
@NgModule({imports: [Same, Other, AMod], exports: [lib.Same, lib.Other, lib.AMod]}) export class M1 {}
@NgModule({imports: [OWN], exports: [...OWN]}) export class M2 {}
@NgModule({imports: [Other], exports: [forwardRef(() => Other)]}) export class M3 {}
@NgModule({imports: [...LIST]}) export class M4 {}
@Directive({hostDirectives: [Same, forwardRef(() => Other)]}) export class D1 {}
";
    let package = [
        ("node_modules/lib/package.json", r#"{"name": "lib", "types": "./index.d.ts"}"#),
        ("node_modules/lib/index.d.ts", index),
        ("node_modules/lib/inner.d.ts", "export * as inner from './classes';\n"),
        ("node_modules/lib/classes.d.ts", declared),
    ];
    let paths = [
        ("tsconfig.json", r#"{"compilerOptions": {"paths": {"lib": ["./lib/index.ts"]}}}"#),
        ("lib/index.ts", index),
        ("lib/inner.ts", "export * as inner from './classes';\n"),
        ("lib/classes.ts", written),
    ];
    let expected = not_exported("M4", "Hidden");
    let of_paths = expected.replace("/node_modules/lib/index.d.ts", "/lib/index.ts");
    for (files, expected) in [(package, expected), (paths, of_paths)] {
        let dir = TempDir::new().unwrap();
        assert_eq!(errors(dir.path(), source, &files), [expected]);

        // An alias that can't be followed could be the class.
        for alias in ["import * as gone from './gone';\nexport import X = gone.X;\n", LOCAL] {
            let dir = TempDir::new().unwrap();
            let index = format!("{index}{alias}");
            let mut files = files;
            files[1].1 = &index;
            assert_eq!(errors(dir.path(), source, &files), [""; 0], "{alias}");
        }
    }
}

const LOCAL: &str = "export declare namespace Local { class K {} }\nexport import X = Local.K;\n";

const OUTSIDE: &str = "import {Directive, NgModule, ModuleWithProviders} from '@angular/core';
@Directive({selector: 'd', standalone: false}) export class Dir {}
@Directive({selector: 's'}) export class Alone {}
@NgModule({}) export class Mod {
  static forRoot(): ModuleWithProviders<Mod> { return {ngModule: Mod}; }
}
export const LIST = [Alone, Mod];
export class Plain {}
";

fn outside(marked: &str, class: &str) -> String {
    format!(
        "NG3004 {marked}: Unable to import class {class}. The file /lib/dir.ts is outside of the \
         configured 'rootDir'."
    )
}

#[test]
fn class_that_its_file_does_not_export_cannot_be_imported() {
    let lib = "import {Directive, NgModule} from '@angular/core';
@Directive({selector: 'd'}) class Hidden {}
@Directive({selector: 'r'}) class Renamed {}
@Directive({selector: 'u'}) class Used {}
class Exported {}
export const HIDDEN = [Hidden];
export const FINE = [Renamed];
export const Alias = Hidden;
export {Renamed as Other};
export default Used;
export const USED = [Used];
";
    let source = "import {Directive} from '@angular/core';
import {HIDDEN, FINE, USED, Alias} from '../lib/dir';
const Again = Alias;
@NgModule({imports: [HIDDEN]}) export class M1 {}
@NgModule({exports: [...HIDDEN]}) export class M2 {}
@NgModule({imports: [Alias]}) export class M3 {}
@NgModule({imports: [Again]}) export class M4 {}
@NgModule({imports: [FINE, USED]}) export class M5 {}
@Directive({hostDirectives: HIDDEN}) export class D1 {}
@Directive({hostDirectives: [Alias]}) export class D2 {}
@Directive({hostDirectives: [FINE[0], USED[0]]}) export class D3 {}
";
    let hidden = |marked: &str| {
        format!(
            "NG3004 {marked}: Unable to import class Hidden. The symbol is not exported from \
             /lib/dir.ts."
        )
    };
    let expected = ["M1", "M2", "Alias", "Again", "HIDDEN", "Alias"].map(hidden);
    let dir = TempDir::new().unwrap();
    assert_eq!(errors(dir.path(), source, &[("lib/dir.ts", lib)]), expected);
}

/// ngtsc has the error at the name that the entry gives the class.
#[test]
fn error_for_another_name_of_a_class_is_at_the_entry() {
    let index = "import * as i0 from '@angular/core';
declare class K { static ɵdir: i0.ɵɵDirectiveDeclaration<K, 'k', never, {}, {}, never, never, true, never>; }
export declare const X: typeof K;
export {};
";
    let files = [
        ("node_modules/lib/package.json", r#"{"name": "lib", "types": "./index.d.ts"}"#),
        ("node_modules/lib/index.d.ts", index),
    ];
    let source = "import {forwardRef} from '@angular/core';
import {X} from 'lib';
import * as lib from 'lib';
const Q = X;
const LIST = [X];
@NgModule({imports: [X]}) export class M1 {}
@NgModule({exports: [Q]}) export class M2 {}
@NgModule({imports: [forwardRef(() => X)]}) export class M3 {}
@NgModule({imports: [lib.X]}) export class M4 {}
@NgModule({imports: [LIST]}) export class M5 {}
";
    let expected = ["X", "Q", "X", "M4", "M5"].map(|marked| not_exported(marked, "K"));
    let dir = TempDir::new().unwrap();
    assert_eq!(errors(dir.path(), source, &files), expected);
}

#[test]
fn class_outside_the_root_dirs_cannot_be_imported() {
    let source = "import {forwardRef} from '@angular/core';
import {Dir, Mod, Alone, LIST, Plain} from '../lib/dir';
import {Near} from './near';
@NgModule({declarations: [Dir]}) export class M1 {}
@NgModule({declarations: [Near, Alone], imports: [Mod]}) export class M2 {}
@NgModule({imports: [LIST]}) export class M3 {}
@NgModule({imports: [forwardRef(() => Mod)]}) export class M4 {}
@NgModule({imports: [Mod.forRoot()]}) export class M5 {}
@NgModule({exports: [Plain]}) export class M6 {}
@NgModule({bootstrap: [Dir], imports: [Mod]}) export class M7 {}
@NgModule({declarations: [Near]}) export class M8 {}
";
    let near = "import {Directive} from '@angular/core';\n\
                @Directive({selector: 'n', standalone: false}) export class Near {}\n";
    let base = r#"{"compilerOptions": {"rootDirs": ["./app"]}}"#;
    let files = [
        ("base.json", base),
        ("tsconfig.json", r#"{"extends": "./base.json"}"#),
        ("lib/dir.ts", OUTSIDE),
        ("app/near.ts", near),
    ];
    let expected = [
        outside("Dir", "Dir"),
        outside("Alone", "Alone"),
        outside("M3", "Alone"),
        outside("Mod", "Mod"),
        outside("M5", "Mod"),
        outside("Plain", "Plain"),
        outside("Dir", "Dir"),
    ];
    let dir = TempDir::new().unwrap();
    assert_eq!(errors(dir.path(), source, &files), expected);

    // Without `rootDirs`, whatever `rootDir` is, or with one more.
    let expected = [
        "NG6008 Alone: Directive Alone is standalone, and cannot be declared in an NgModule. Did \
         you mean to import it instead?",
        "NG6003 Plain: 'Plain' does not appear to be an NgModule, Component, Directive, or Pipe \
         class. Is it missing an Angular annotation?",
    ];
    for base in [
        "{}",
        r#"{"compilerOptions": {"rootDir": "./app"}}"#,
        r#"{"compilerOptions": {"rootDirs": ["./app", "./lib"]}}"#,
    ] {
        let dir = TempDir::new().unwrap();
        let mut files = files;
        files[0].1 = base;
        assert_eq!(errors(dir.path(), source, &files), expected, "{base}");
    }
}

#[test]
fn host_directive_outside_the_root_dirs_cannot_be_imported() {
    // ngtsc has the error at the class, in its file.
    let source = "import {Component, Directive, forwardRef} from '@angular/core';
import {Alone, Dir, Plain} from '../lib/dir';
import * as lib from '../lib/dir';
import {Near} from './near';
const HOST = [Alone];
@Component({selector: 'a', template: '<x>', hostDirectives: [Near, Alone]}) export class A {}
@Directive({hostDirectives: [{directive: Alone, inputs: ['x']}]}) export class B {}
@Directive({hostDirectives: [forwardRef(() => lib.Alone)]}) export class C {}
@Directive({hostDirectives: HOST}) export class D {}
@Directive({hostDirectives: [Dir, Plain]}) export class E {}
@Directive({hostDirectives: [Near]}) export class F {}
";
    let near = "import {Directive} from '@angular/core';\n\
                @Directive({selector: 'n'}) export class Near {}\n";
    let files = [
        ("tsconfig.json", r#"{"compilerOptions": {"rootDirs": ["./app"]}}"#),
        ("lib/dir.ts", OUTSIDE),
        ("app/near.ts", near),
    ];
    let expected = [
        outside("Alone", "Alone"),
        outside("Alone", "Alone"),
        outside("forwardRef(() => lib.Alone)", "Alone"),
        outside("HOST", "Alone"),
        outside("Dir", "Dir"),
    ];
    let dir = TempDir::new().unwrap();
    assert_eq!(errors(dir.path(), source, &files), expected);
}
