//! A constant that is another name of a class (`const MatSpinner = MatProgressSpinner`), in the
//! lists of an `@NgModule`: ngtsc lists it by the name that the file has for it, and its `.d.ts`
//! has the class itself. A `typeof` of the constant is an error for the compiler that reads the
//! `.d.ts`.
//!
//! What is expected is what `@angular/compiler-cli` 19.2.17 and 22.3.4 write. Since 22.3 ngtsc
//! writes `x.one` as the file does (`import * as x`), which is the same class.

#![cfg(feature = "cross_file_elision")]

use std::path::Path;

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    CompilationMode, TransformOptions, TransformResult, transform_angular_file,
};
use oxc_diagnostics::Severity;
use tempfile::TempDir;

const MAT: &str = r"import * as i0 from '@angular/core';
declare class MatProgressSpinner {
  static ɵfac: i0.ɵɵFactoryDeclaration<MatProgressSpinner, never>;
  static ɵcmp: i0.ɵɵComponentDeclaration<MatProgressSpinner, 'mat-spinner', never, {}, {}, never, never, true, never>;
}
declare const MatSpinner: typeof MatProgressSpinner;
declare class MatButtonModule {
  static ɵfac: i0.ɵɵFactoryDeclaration<MatButtonModule, never>;
  static ɵmod: i0.ɵɵNgModuleDeclaration<MatButtonModule, never, never, never>;
  static ɵinj: i0.ɵɵInjectorDeclaration<MatButtonModule>;
}
declare const LEGACY: readonly [typeof MatSpinner, typeof MatButtonModule];
export { LEGACY, MatButtonModule, MatProgressSpinner, MatSpinner };
";

const X: &str = r"import { Directive, ModuleWithProviders, NgModule } from '@angular/core';
import { MatSpinner } from 'mat';
@Directive({ selector: '[c]' }) export class Cc {}
@NgModule({}) export class Mod {
  static forRoot(): ModuleWithProviders<Mod> { return { ngModule: Mod, providers: [] }; }
}
export const one = Cc;
export const two = one;
export const spinner = MatSpinner;
export const module = Mod;
export const list = [two, spinner];
export const lists = list;
export const o = { a: one, l: [two] };
export const forwarded = forwardRef(() => Cc);
export function get() { return one; }
export { Cc as Renamed };
import { forwardRef } from '@angular/core';
";

const Y: &str = r"import { one } from './x';
import * as x from './x';
export * from './x';
export { two as three } from './x';
export const four = x.two;
const five = one;
export default five;
";

/// Other names that only TypeScript has: `import X = ns.A`.
const Z: &str = r"import * as x from './x';
import { inner } from './index';
export import Alias = x.Cc;
export import AliasMod = x.Mod;
export import AliasOne = x.one;
export import Nested = inner.Cc;
import Own = x.Cc;
export { Own as RenamedAlias };
export const viaOwn = Own;
export const ownList = [Own, x.Mod];
";

const HEAD: &str = r"import { NgModule } from '@angular/core';
import { LEGACY, MatButtonModule, MatSpinner } from 'mat';
import { Renamed, forwarded, get, lists, module, o, one, spinner, two } from './x';
import * as x from './x';
import five, { four, three } from './y';
import * as y from './y';
import { Alias, AliasMod, AliasOne, Nested, RenamedAlias, ownList, viaOwn } from './index';
import * as z from './z';
";

fn write(dir: &TempDir, name: &str, text: &str) -> std::path::PathBuf {
    let path = dir.path().join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, text).unwrap();
    path
}

fn project() -> TempDir {
    let dir = TempDir::new().unwrap();
    write(&dir, "node_modules/mat/package.json", r#"{"name": "mat", "types": "index.d.ts"}"#);
    write(&dir, "node_modules/mat/index.d.ts", MAT);
    write(&dir, "src/x.ts", X);
    write(&dir, "src/y.ts", Y);
    write(&dir, "src/z.ts", Z);
    write(&dir, "src/index.ts", "export * as inner from './x';\nexport * from './z';\n");
    dir
}

fn transform(path: &Path, source: &str, compilation_mode: CompilationMode) -> TransformResult {
    let options = TransformOptions {
        compilation_mode,
        resolve_imported_values: true,
        ..TransformOptions::default()
    };
    let allocator = Allocator::default();
    transform_angular_file(&allocator, path.to_str().unwrap(), source, Some(&options), None)
}

/// What is between `before` and `after` in `code`, without whitespace, where `i1.X` of an
/// `import * as i1 from './x'` in `imports` is `./x#X`.
fn list(code: &str, before: &str, after: &str, imports: &[(String, String)]) -> String {
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    let (_, code) = code.split_once(before).unwrap_or_else(|| panic!("{before}: {code}"));
    let (list, _) = code.split_once(after).unwrap_or_else(|| panic!("{after}: {code}"));
    let named = |list: String, (name, module): &(String, String)| {
        list.replace(&format!("{name}."), &format!("{module}#"))
    };
    imports.iter().fold(list.replace('"', "'"), named)
}

fn namespace_imports(code: &str) -> Vec<(String, String)> {
    let import = |line: &str| {
        let (name, module) = line.strip_prefix("import * as i")?.split_once(" from ")?;
        let module = module.trim_end_matches(';').trim_matches(['\'', '"']);
        Some((format!("i{name}"), module.to_string()))
    };
    code.lines().filter_map(import).collect()
}

/// `imports: list` of an NgModule after `consts`: what full and partial compilation write, and the
/// `.d.ts`.
const LISTS: [(&str, &str, &str, &str); 34] = [
    ("", "[MatSpinner]", "[MatSpinner]", "[typeofi1.MatProgressSpinner]"),
    (
        "const LIST = [MatSpinner, MatButtonModule];",
        "LIST",
        "[MatSpinner,MatButtonModule]",
        "[typeofi1.MatProgressSpinner,typeofi1.MatButtonModule]",
    ),
    (
        "const LIST = [MatSpinner, MatButtonModule];",
        "[LIST]",
        "[MatSpinner,MatButtonModule]",
        "[typeofi1.MatProgressSpinner,typeofi1.MatButtonModule]",
    ),
    (
        "const LIST = [MatSpinner, MatButtonModule];",
        "[...LIST]",
        "[MatSpinner,MatButtonModule]",
        "[typeofi1.MatProgressSpinner,typeofi1.MatButtonModule]",
    ),
    (
        "",
        "LEGACY",
        "[mat#MatProgressSpinner,mat#MatButtonModule]",
        "[typeofi1.MatProgressSpinner,typeofi1.MatButtonModule]",
    ),
    (
        "",
        "[one, two, spinner]",
        "[one,two,spinner]",
        "[typeofi1.Cc,typeofi1.Cc,typeofi2.MatProgressSpinner]",
    ),
    ("const LIST = [one, two];", "[LIST]", "[one,two]", "[typeofi1.Cc,typeofi1.Cc]"),
    ("const own = two;", "[own]", "[two]", "[typeofi1.Cc]"),
    (
        "const own = MatSpinner;\nconst LIST = [own];",
        "[...LIST]",
        "[MatSpinner]",
        "[typeofi1.MatProgressSpinner]",
    ),
    (
        "",
        "[x.two, x.spinner]",
        "[./x#Cc,mat#MatProgressSpinner]",
        "[typeofi1.Cc,typeofi2.MatProgressSpinner]",
    ),
    ("const LIST = [x.one];", "[LIST]", "[./x#Cc]", "[typeofi1.Cc]"),
    ("const own = x.two;", "[own]", "[own]", "[typeofi1.Cc]"),
    ("const own = x.o.a, LIST = [own];", "LIST", "[own]", "[typeofi1.Cc]"),
    ("const own = [x.one];", "[own]", "[./x#Cc]", "[typeofi1.Cc]"),
    ("", "[three, four, five]", "[three,four,five]", "[typeofi1.Cc,typeofi1.Cc,typeofi1.Cc]"),
    (
        "",
        "[y.two, y.three, y.four, y.default]",
        "[./x#Cc,./x#Cc,./x#Cc,./x#Cc]",
        "[typeofi1.Cc,typeofi1.Cc,typeofi1.Cc,typeofi1.Cc]",
    ),
    ("", "lists", "[./x#Cc,mat#MatProgressSpinner]", "[typeofi1.Cc,typeofi2.MatProgressSpinner]"),
    (
        "",
        "[...lists]",
        "[./x#Cc,mat#MatProgressSpinner]",
        "[typeofi1.Cc,typeofi2.MatProgressSpinner]",
    ),
    (
        "",
        "[x.lists]",
        "[./x#Cc,mat#MatProgressSpinner]",
        "[typeofi1.Cc,typeofi2.MatProgressSpinner]",
    ),
    ("", "[o.a, ...o.l]", "[./x#Cc,./x#Cc]", "[typeofi1.Cc,typeofi1.Cc]"),
    ("const LIST = [o.a, ...x.o.l];", "[LIST]", "[./x#Cc,./x#Cc]", "[typeofi1.Cc,typeofi1.Cc]"),
    ("", "[Renamed]", "[Renamed]", "[typeofi1.Cc]"),
    ("", "[forwarded]", "[./x#Cc]", "[typeofi1.Cc]"),
    ("", "[get()]", "[./x#Cc]", "[typeofi1.Cc]"),
    ("function own() { return one; }", "[own()]", "[one]", "[typeofi1.Cc]"),
    ("", "[module.forRoot()]", "[./x#Mod]", "[typeofi1.Mod]"),
    ("const LIST = [x.module.forRoot()];", "[LIST]", "[./x#Mod]", "[typeofi1.Mod]"),
    ("", "[Alias, AliasOne]", "[Alias,AliasOne]", "[typeofi1.Cc,typeofi1.Cc]"),
    ("", "[Nested, RenamedAlias]", "[Nested,RenamedAlias]", "[typeofi1.Cc,typeofi1.Cc]"),
    ("", "[viaOwn]", "[viaOwn]", "[typeofi1.Cc]"),
    ("", "[z.Alias, z.viaOwn]", "[./x#Cc,./x#Cc]", "[typeofi1.Cc,typeofi1.Cc]"),
    ("", "[ownList]", "[./x#Cc,./x#Mod]", "[typeofi1.Cc,typeofi1.Mod]"),
    ("const LIST = [Alias];", "[LIST]", "[Alias]", "[typeofi1.Cc]"),
    ("", "[AliasMod.forRoot()]", "[./x#Mod]", "[typeofi1.Mod]"),
];

#[test]
fn an_alias_of_a_class_is_the_class_in_a_declaration_file() {
    let dir = project();
    let mut wrong = Vec::new();
    for (consts, imports, code, types) in LISTS {
        let source =
            format!("{HEAD}{consts}\n@NgModule({{ imports: {imports} }}) export class M {{}}\n");
        let path = write(&dir, "src/m.ts", &source);
        for (mode, before, after) in [
            (CompilationMode::Full, "ɵɵsetNgModuleScope(M,{imports:", "})"),
            (CompilationMode::Partial, "ngImport:i0,type:M,imports:", "})"),
        ] {
            let result = transform(&path, &source, mode);
            assert!(result.diagnostics.is_empty(), "{consts} {imports}: {:?}", result.diagnostics);
            let found = list(&result.code, before, after, &namespace_imports(&result.code));
            let [members] = &result.dts_declarations[..] else { panic!("{imports}") };
            let found_types =
                list(&members.members, "ɵɵNgModuleDeclaration<M,never,", ",never>", &[]);
            if found != code || found_types != types {
                wrong.push(format!("{consts} {imports}\n  {found}\n  {found_types}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}

/// A library has to know what its declaration files leave out.
#[test]
fn an_entry_that_cannot_be_read_is_a_warning_in_partial_mode() {
    let dir = project();
    let compile = |consts: &str, fields: &str, mode| {
        let source = format!(
            "import {{ NgModule }} from '@angular/core';\nimport {{ Unknown, UNKNOWN }} from \
             'not-installed';\n{consts}\n@NgModule({{ {fields} }}) export class M {{}}\n"
        );
        let path = write(&dir, "src/m.ts", &source);
        let result = transform(&path, &source, mode);
        let warnings: Vec<_> = result
            .diagnostics
            .iter()
            .map(|warning| {
                assert_eq!(warning.severity, Severity::Warning, "{warning:?}");
                warning.message.to_string()
            })
            .collect();
        warnings
    };
    for (consts, fields, unread) in [
        ("", "imports: [Unknown]", &[("Unknown", "imports")][..]),
        ("", "imports: UNKNOWN", &[("UNKNOWN", "imports")]),
        (
            "",
            "imports: [...UNKNOWN], exports: [Unknown.a]",
            &[("...UNKNOWN", "imports"), ("Unknown.a", "exports")],
        ),
        ("const LIST = [Unknown];", "declarations: [LIST]", &[("LIST", "declarations")]),
        ("const LIST = [Unknown];", "bootstrap: [LIST]", &[]),
        // Long ones are cut off.
        (
            "",
            "imports: [Unknown.forRoot([\r\n  { path: 'a' },\r\n])]",
            &[("Unknown.forRoot([...", "imports")],
        ),
        (
            "",
            "exports: [Unknown.with('é23456789012345678901234567890123456789012345678', 'x')]",
            &[("Unknown.with('é234567890123456789012345678901234567890123456...", "exports")],
        ),
    ] {
        let expected: Vec<_> = unread
            .iter()
            .map(|(entry, field)| {
                format!("Could not read what '{entry}' in '@NgModule.{field}' of 'M' is.")
            })
            .collect();
        assert_eq!(compile(consts, fields, CompilationMode::Partial), expected, "{fields}");
        // The runtime reads the lists of an application.
        assert_eq!(compile(consts, fields, CompilationMode::Full), [""; 0], "{fields}");
    }
}

/// What is listed as one class can well be right. Only what is left out makes the declaration file
/// of a library wrong in any case.
#[test]
fn the_warning_tells_whether_the_entry_is_listed() {
    let dir = project();
    let is_listed = "The declaration file lists it as one class.";
    let is_left_out = "The declaration file does not list the classes that it gives.";
    for (imports, help, types) in [
        ("[Unknown]", is_listed, "[typeofi1.Unknown]"),
        ("[Renamed]", is_listed, "[typeofi1.Other]"),
        ("[Default]", is_listed, "[typeofi1.default]"),
        ("[forwardRef(() => Unknown)]", is_listed, "[typeofi1.Unknown]"),
        ("[Unknown.forRoot()]", is_listed, "[typeofi1.Unknown]"),
        ("Unknown", is_left_out, "never"),
        ("[...Unknown]", is_left_out, "never"),
        ("[Unknown.a]", is_left_out, "never"),
        ("[ns.Unknown]", is_left_out, "never"),
        // No declaration file has this constant.
        ("[LIST]", is_left_out, "[typeofLIST]"),
    ] {
        let source = format!(
            "import {{ NgModule, forwardRef }} from '@angular/core';\nimport Default, {{ Unknown, \
             Other as Renamed }} from 'not-installed';\nimport * as ns from \
             'not-installed';\nconst LIST = [Unknown];\n@NgModule({{ imports: {imports} }}) export \
             class M {{}}\n"
        );
        let result =
            transform(&write(&dir, "src/m.ts", &source), &source, CompilationMode::Partial);
        let [warning] = &result.diagnostics[..] else { panic!("{:?}", result.diagnostics) };
        assert_eq!(warning.help.as_deref(), Some(help), "{imports}");
        let [members] = &result.dts_declarations[..] else { panic!("{imports}") };
        let found = list(&members.members, "ɵɵNgModuleDeclaration<M,never,", ",never>", &[]);
        assert_eq!(found, types, "{imports}");
    }
}

/// A path is no URL: TypeScript finds the file.
#[test]
fn a_path_can_have_a_number_sign() {
    let dir = project();
    for name in ["#in/x", "x#y", "x#", "a#b/x#y"] {
        write(&dir, &format!("src/{name}.ts"), X);
        let source = format!(
            "import {{ NgModule }} from '@angular/core';\nimport {{ Cc, two }} from \
             './{name}';\n@NgModule({{ imports: [Cc, two] }}) export class M {{}}\n"
        );
        let result =
            transform(&write(&dir, "src/m.ts", &source), &source, CompilationMode::Partial);
        assert!(result.diagnostics.is_empty(), "{name}: {:?}", result.diagnostics);
        let [members] = &result.dts_declarations[..] else { panic!("{name}") };
        let found = list(&members.members, "ɵɵNgModuleDeclaration<M,never,", ",never>", &[]);
        assert_eq!(found, "[typeofi1.Cc,typeofi1.Cc]", "{name}");
    }
}

/// A package can export a class only as an alias.
#[test]
fn a_class_of_a_package_can_have_the_name_of_an_alias() {
    let dir = project();
    write(&dir, "node_modules/ui/package.json", r#"{"name": "ui", "types": "index.d.ts"}"#);
    let index = "import * as mat from '../mat/index';
import Own = mat.MatButtonModule;
export import MatProgressSpinner = mat.MatProgressSpinner;
export import Spinner = mat.MatSpinner;
export { Own as ButtonModule };
";
    write(&dir, "node_modules/ui/index.d.ts", index);
    let source = "import { NgModule } from '@angular/core';
import { ButtonModule, Spinner } from 'ui';
import * as ui from 'ui';
@NgModule({ imports: [Spinner, ButtonModule], exports: [ui.ButtonModule] }) export class M {}
";
    let path = write(&dir, "src/m.ts", source);
    for mode in [CompilationMode::Full, CompilationMode::Partial] {
        let result = transform(&path, source, mode);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        let [members] = &result.dts_declarations[..] else { panic!("one class") };
        let types = list(&members.members, "ɵɵNgModuleDeclaration<M,never,", ">;", &[]);
        assert_eq!(
            types,
            "[typeofi1.MatProgressSpinner,typeofi1.ButtonModule],[typeofi1.ButtonModule]"
        );
    }
}
