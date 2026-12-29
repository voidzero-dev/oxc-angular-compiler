//! `ModuleCache::evict`: after an edit of a file, files compile with the cache
//! as they do without one.
//!
//! The projects and their edits are random, from fixed seeds. Files declare
//! what the compiler reads of other files (directives, NgModules, lists,
//! strings, enums, functions, types, base classes), or re-export it, one of
//! them as a declaration file, and an edit turns any of it into something else.
//! A package reads some of it, too.
//! `EVICT_SEEDS=0..5000 cargo test ... --test module_cache_evict_test` runs more.

#![cfg(feature = "cross_file_elision")]

use std::fmt::Write as _;
use std::path::{Path, PathBuf};

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    CompilationMode, ComponentHmrUpdateInput, ModuleCache, TransformOptions,
    compile_component_hmr_update, transform_angular_file,
};
use tempfile::TempDir;

/// Files that declare something, and export it by [`SYMBOLS`] names. The last
/// one is a declaration file.
const FILES: usize = 7;
const SYMBOLS: usize = 3;
/// Files that only re-export.
const BARRELS: usize = 3;
/// The files compiled.
const MAINS: usize = 2;
/// An edit changes one of the parts of a file.
const PARTS: usize = SYMBOLS + 1;

/// `@lib/f0` is `./f0`, imported as a library is: what the output adds of it
/// is imported by the name it exports. A package imports it so, too.
const TSCONFIG: &str = r#"{ "compilerOptions": {
  "paths": { "@lib/*": ["./*"] },
  "experimentalDecorators": true,
  "emitDecoratorMetadata": true
} }"#;

/// SplitMix64
struct Random(u64);

impl Random {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, end: usize) -> usize {
        (self.next() % end as u64) as usize
    }

    /// What a file, or the package after the last one, may export.
    fn symbol(&mut self) -> (usize, String) {
        let file = self.below(FILES + 1);
        (file, format!("S{file}{}", self.below(SYMBOLS)))
    }

    /// A module that may export a symbol of `file`.
    fn module(&mut self, file: usize) -> String {
        match self.below(5) {
            _ if file == FILES => "package".to_string(),
            0 => format!("./f{file}"),
            1 => format!("./f{file}.js"),
            2 => format!("@lib/f{file}"),
            3 => format!("./b{}", self.below(BARRELS)),
            _ => format!("@lib/b{}", self.below(BARRELS)),
        }
    }
}

/// The import statements of a file, and the names it uses.
struct Imports<'r> {
    random: &'r mut Random,
    own: Option<usize>,
    text: String,
    names: Vec<String>,
}

impl Imports<'_> {
    /// A name to use as a class, list or type.
    fn name(&mut self) -> String {
        let (file, name) = self.random.symbol();
        if self.names.contains(&name) || self.own == Some(file) {
            return name;
        }
        let module = self.random.module(file);
        writeln!(self.text, "import {{ {name} }} from '{module}';").unwrap();
        self.names.push(name.clone());
        name
    }

    fn list(&mut self) -> String {
        let mut items = Vec::new();
        for _ in 0..self.random.below(4) {
            let spread = if self.random.below(3) == 0 { "..." } else { "" };
            items.push(format!("{spread}{}", self.name()));
        }
        format!("[{}]", items.join(", "))
    }

    /// A string, or the name of something that may be one.
    fn string(&mut self, quoted: &[&str]) -> String {
        match self.random.below(quoted.len() * 2) {
            n if n < quoted.len() => format!("'{}'", quoted[n]),
            n if n % 2 == 0 => format!("{}.A", self.name()),
            _ => self.name(),
        }
    }
}

const SELECTORS: &[&str] = &["s-0", "s-1", "s-2", "s-3"];
/// Names of inputs and outputs, and of directives in a template.
const NAMES: &[&str] = &["a", "b"];

/// The text of `f{FILES - 1}.d.ts`, and of the declaration file of the package.
fn typings(parts: [u64; PARTS], file: usize) -> String {
    let mut head = String::new();
    let mut text = String::new();
    let mut names = Vec::new();
    for (symbol, seed) in parts.into_iter().take(SYMBOLS).enumerate() {
        let random = &mut Random(seed);
        let mut imports = Imports { random, own: Some(file), text: String::new(), names };
        let name = format!("S{file}{symbol}");
        let selector = SELECTORS[imports.random.below(SELECTORS.len())];
        let declaration = match imports.random.below(11) {
            0 | 1 => format!(
                "class {name} {{ static ɵdir: i0.ɵɵDirectiveDeclaration<{name}, \"{selector}\", [\"a\"], {{ \"{}\": \"a\" }}, {{}}, never, never, true, never>; }}",
                NAMES[imports.random.below(2)]
            ),
            2 => {
                let [declared, imported, exported] = [(); 3].map(|()| {
                    let types = [(); 2].map(|()| format!("typeof {}", imports.name()));
                    format!("[{}]", types[imports.random.below(2)..].join(", "))
                });
                format!(
                    "class {name} {{ static ɵmod: i0.ɵɵNgModuleDeclaration<{name}, {declared}, {imported}, {exported}>; }}"
                )
            }
            3 => {
                let list = [(); 2].map(|()| format!("typeof {}", imports.name()));
                format!("const {name}: readonly [{}];", list.join(", "))
            }
            4 => format!("const {name}: \"{selector}\";"),
            5 | 6 => format!("const {name}: typeof {};", imports.name()),
            7 => format!("enum {name} {{ A = \"{selector}\" }}"),
            8 => format!("class {name} {{ static readonly A: \"{selector}\"; }}"),
            9 => format!("type {name} = {};", imports.name()),
            _ => {
                let base = imports.name();
                format!("class {name} extends {base} {{ constructor(a: {base}); }}")
            }
        };
        writeln!(text, "export declare {declaration}").unwrap();
        head += &imports.text;
        names = imports.names;
    }
    format!("import * as i0 from '@angular/core';\n{head}{text}")
}

/// The text of `f{file}.ts`: its declarations and what it exports.
fn declarations(parts: [u64; PARTS], file: usize) -> String {
    let [declared @ .., exported] = parts;
    let mut head = String::new();
    let mut text = String::new();
    let mut names = Vec::new();
    for (symbol, seed) in declared.into_iter().enumerate() {
        let random = &mut Random(seed);
        let mut imports = Imports { random, own: Some(file), text: String::new(), names };
        let name = format!("C{symbol}");
        let selector = imports.string(SELECTORS);
        let standalone = ["", ", standalone: false"][imports.random.below(2)];
        let declaration = match imports.random.below(24) {
            0..2 => format!("@Directive({{ selector: {selector}{standalone} }}) class {name} {{}}"),
            2 => {
                let [input, output, export_as] = [(); 3].map(|()| imports.string(NAMES));
                format!(
                    "@Directive({{ selector: {selector}, inputs: ['a: ' + {input}], outputs: ['b: ' + {output}], exportAs: {export_as}{standalone} }}) class {name} {{}}"
                )
            }
            3 => {
                let list = imports.list();
                format!(
                    "@Component({{ selector: {selector}, template: '', imports: {list}{standalone} }}) class {name} {{}}"
                )
            }
            4 => format!("@Pipe({{ name: 'p{symbol}'{standalone} }}) class {name} {{}}"),
            5..8 => {
                let [declared, imported, exported] = [(); 3].map(|()| imports.list());
                format!(
                    "@NgModule({{ declarations: {declared}, imports: {imported}, exports: {exported} }}) class {name} {{}}"
                )
            }
            8 => format!("const {name} = {};", imports.list()),
            9 => format!("const {name} = 's-{}';", imports.random.below(4)),
            10 => format!("const {name} = {selector} + '';"),
            11 => format!("const enum {name} {{ A = {} }}", imports.random.below(9)),
            12 => format!("interface {name} {{}}"),
            13 => format!("enum {name} {{ A = 's-{}' }}", imports.random.below(4)),
            14 => format!("class {name} {{ static readonly A = {selector}; }}"),
            15 => format!("function {name}(value: {}) {{ return value; }}", imports.name()),
            16 => format!("function {name}() {{ return {selector}; }}"),
            17 => format!("type {name} = {};", imports.name()),
            18 => format!("type {name} = {};", ["string", "number"][imports.random.below(2)]),
            19 => format!("class {name} {{ constructor(a: {}) {{}} }}", imports.name()),
            20 => format!("const {name} = {{ provide: 0, useClass: {} }};", imports.name()),
            21 => format!("function {name}(value) {{ return [value, {}]; }}", imports.name()),
            22 => format!("const {name} = {}({});", imports.name(), imports.name()),
            _ => {
                let base = imports.name();
                format!(
                    "@Injectable() class {name} extends {base} {{ constructor(a: {base}) {{ super(); }} }}"
                )
            }
        };
        writeln!(text, "{declaration}").unwrap();
        head += &imports.text;
        names = imports.names;
    }
    let random = &mut Random(exported);
    for symbol in 0..SYMBOLS {
        let name = format!("S{file}{symbol}");
        match random.below(10) {
            0 => {}
            1 => {
                let (from, other) = random.symbol();
                let module = random.module(from);
                writeln!(text, "export {{ {other} as {name} }} from '{module}';").unwrap();
            }
            n => {
                let local = if n < 7 { symbol } else { random.below(SYMBOLS) };
                writeln!(text, "export {{ C{local} as {name} }};").unwrap();
            }
        }
    }
    format!(
        "import {{ Component, Directive, Injectable, NgModule, Pipe }} from '@angular/core';\n{head}{text}"
    )
}

/// The text of `b{file}.ts`.
fn barrel(parts: [u64; PARTS]) -> String {
    let mut text = String::new();
    for seed in parts {
        let random = &mut Random(seed);
        match random.below(6) {
            0 => writeln!(text, "export * from './b{}';", random.below(BARRELS)),
            1 => {
                let (file, name) = random.symbol();
                let as_name = random.symbol().1;
                writeln!(text, "export {{ {name} as {as_name} }} from './f{file}';")
            }
            _ => writeln!(text, "export * from './f{}';", random.below(FILES)),
        }
        .unwrap();
    }
    text
}

/// The text of `main{n}.ts`.
fn main(parts: [u64; PARTS]) -> String {
    let random = &mut Random(parts.into_iter().fold(0, u64::wrapping_add));
    let mut imports = Imports { random, own: None, text: String::new(), names: Vec::new() };
    let [used, declared, imported] = [(); 3].map(|()| imports.list());
    let [template, selector, host, param, read, base, called] = [(); 7].map(|()| imports.name());
    let [transform, method, property] = [(); 3].map(|()| imports.name());
    let [input, listener] = [(); 2].map(|()| imports.string(NAMES));
    let providers = imports.list();
    let provider = format!("{}({})", imports.name(), imports.name());
    format!(
        "import {{ Component, HostListener, Input, NgModule }} from '@angular/core';
{}@Component({{ selector: {selector}, template: '<s-0 a=\"1\" (b)=\"v\" #x=\"a\"/><s-1 #x=\"b\"/><s-2/><s-3/>{{{{ 1 | p0 | p1 }}}}@defer {{<s-1 b=\"1\"/>}}' + {template}, imports: {used}, hostDirectives: [{host}], providers: [{providers}, {provider}] }})
export class A {{
  constructor(a: {param}) {{}}
  v = {read}.A;
  @Input({{ alias: {input}, transform: {transform} }}) i: {property};
  @HostListener({listener}, [{called}()]) m(a: {method}): {property} {{}}
}}
@Component({{ selector: 'b-c', template: '<s-0 b=\"1\"/><s-1 (a)=\"v\"/><s-2/>', standalone: false }})
export class B extends {base} {{}}
@NgModule({{ declarations: [B, ...{declared}], imports: {imported} }})
export class M {{}}
",
        imports.text
    )
}

struct Project {
    dir: TempDir,
    /// With links resolved, as the build tool names the files
    root: PathBuf,
    files: Vec<[u64; PARTS]>,
}

impl Project {
    fn new(random: &mut Random) -> Self {
        let dir = TempDir::new().unwrap();
        let root = real_path(dir.path());
        let files = (0..FILES + BARRELS + MAINS).map(|_| [(); PARTS].map(|()| random.next()));
        let project = Self { dir, root, files: files.collect() };
        for file in 0..project.files.len() {
            project.write(file);
        }
        std::fs::write(project.root.join("tsconfig.json"), TSCONFIG).unwrap();
        let package = project.root.join("node_modules/package");
        std::fs::create_dir_all(&package).unwrap();
        std::fs::write(
            package.join("package.json"),
            r#"{ "name": "package", "types": "index.d.ts" }"#,
        )
        .unwrap();
        let text = typings([(); PARTS].map(|()| random.next()), FILES);
        std::fs::write(package.join("index.d.ts"), text).unwrap();
        project
    }

    fn path(&self, file: usize) -> PathBuf {
        self.root.join(if file == FILES - 1 {
            format!("f{file}.d.ts")
        } else if file < FILES {
            format!("f{file}.ts")
        } else if file < FILES + BARRELS {
            format!("b{}.ts", file - FILES)
        } else {
            format!("main{}.ts", file - FILES - BARRELS)
        })
    }

    fn write(&self, file: usize) {
        let parts = self.files[file];
        let text = if file == FILES - 1 {
            typings(parts, file)
        } else if file < FILES {
            declarations(parts, file)
        } else if file < FILES + BARRELS {
            barrel(parts)
        } else {
            main(parts)
        };
        std::fs::write(self.path(file), text).unwrap();
    }

    /// Changes a part of a file.
    fn edit(&mut self, random: &mut Random) -> PathBuf {
        let file = random.below(self.files.len());
        self.files[file][random.below(PARTS)] = random.next();
        self.write(file);
        self.path(file)
    }

    fn compile(&self, cache: &ModuleCache) -> Vec<String> {
        let files = FILES + BARRELS..self.files.len();
        files.flat_map(|file| compile(&self.path(file), cache)).collect()
    }
}

#[test]
fn an_edited_file_is_read_again() {
    // Each of these has an edit of something that a file declares, loads or
    // re-exports. What other files have of it is in the next test.
    let seeds = std::env::var("EVICT_SEEDS").unwrap_or_else(|_| "21..24".to_string());
    let (start, end) = seeds.split_once("..").unwrap();
    let mut changed = 0;
    let mut edits = 0;
    for seed in start.parse().unwrap()..end.parse().unwrap() {
        let random = &mut Random(seed);
        let mut project = Project::new(random);
        let cache = ModuleCache::default();
        let mut before = project.compile(&cache);
        for edit in 0..12 {
            let file = project.edit(random);
            cache.evict(&file);
            let after = project.compile(&cache);
            let expected = project.compile(&ModuleCache::default());
            for (after, expected) in after.iter().zip(&expected) {
                if after != expected {
                    let root = project.dir.keep();
                    std::fs::write(root.join("diff.cached"), after).unwrap();
                    std::fs::write(root.join("diff.fresh"), expected).unwrap();
                    panic!("seed {seed}, edit {edit}, of {} (see `diff.*` there)", file.display());
                }
            }
            changed += usize::from(after != before);
            edits += 1;
            before = after;
        }
    }
    // An edit of a file that no main file reads changes nothing.
    assert!(changed * 4 > edits, "{changed} of {edits} edits changed something");
}

/// What the cache knows of other files than the edited one.
#[test]
fn what_other_files_have_of_it_is_read_again() {
    const DIRECTIVE: &str = "import { Directive } from '@angular/core';\n";
    const MODULE: &str = "import { NgModule } from '@angular/core';\n";
    let main = |import: &str| {
        format!(
            "import {{ Component }} from '@angular/core';
import {{ M }} from '{import}';
@Component({{ selector: 'a-a', template: '<s-0/>', imports: [M] }})
export class A {{}}
"
        )
    };
    let module = |names: &str| {
        format!(
            "{MODULE}import {{ {names} }} from './f';\n@NgModule({{ exports: [{names}] }}) export class M {{}}\n"
        )
    };
    // A `paths` entry of the tsconfig leads from the package to the workspace, too.
    let of_package = |used: &str, declared: &str, value: &str, edited: &str| {
        let package = format!("import {{ V }} from '@lib/v';\nexport declare {declared};\n");
        let main = format!(
            "import {{ Component, Input }} from '@angular/core';
import {{ P }} from 'package';
{used}
"
        );
        let files = vec![
            ("main.ts", main),
            (
                "node_modules/package/package.json",
                r#"{ "name": "package", "types": "index.d.ts" }"#.to_string(),
            ),
            ("node_modules/package/index.d.ts", package),
            ("v.ts", value.to_string()),
        ];
        (files, edited.to_string())
    };
    let [value_of_package, transform_of_package, type_of_package] = [
        of_package(
            "@Component({ selector: P, template: '' }) export class A {}",
            "const P: typeof V",
            "export const V = 's-0';\n",
            "export const V = 's-1';\n",
        ),
        of_package(
            "@Component({ selector: 'a-a', template: '' }) export class A { @Input({ transform: P }) i; }",
            "const P: typeof V",
            "export function V(value: string) {}\n",
            "export function V(value) {}\n",
        ),
        of_package(
            "function d(..._: unknown[]) {}\n@Component({ selector: 'a-a', template: '' }) export class A { @d i: P; }",
            "type P = V",
            "export type V = string;\n",
            "export type V = number;\n",
        ),
    ];
    for (what, files, edited) in [
        ("a value that a package has of it", value_of_package.0, value_of_package.1),
        ("a function that a package has of it", transform_of_package.0, transform_of_package.1),
        ("a type that a package has of it", type_of_package.0, type_of_package.1),
        (
            "the inputs of a class",
            vec![
                ("main.ts", main("./m")),
                ("m.ts", module("D")),
                (
                    "f.ts",
                    format!(
                        "{DIRECTIVE}@Directive({{ selector: 's-0', inputs: ['a'] }}) export class D {{}}\n"
                    ),
                ),
            ],
            format!(
                "{DIRECTIVE}@Directive({{ selector: 's-0', inputs: ['b'] }}) export class D {{}}\n"
            ),
        ),
        (
            "a value in the inputs of a class",
            vec![
                ("main.ts", main("./m")),
                ("m.ts", module("D")),
                (
                    "f.ts",
                    format!(
                        "{DIRECTIVE}import {{ INPUT }} from './v';\n@Directive({{ selector: 's-0', inputs: [INPUT] }}) export class D {{}}\n"
                    ),
                ),
                ("v.ts", "export const INPUT = 'a';\n".to_string()),
            ],
            "export const INPUT = 'b';\n".to_string(),
        ),
        (
            "the name that a module which re-exports it has for a class",
            vec![
                ("main.ts", main("@lib/b")),
                ("b.ts", "export * from './f';\nexport * from './m';\n".to_string()),
                ("m.ts", module("D2")),
                (
                    "f.ts",
                    format!(
                        "{DIRECTIVE}@Directive({{ selector: 's-0' }}) class C {{}}\nexport {{ C as D1, C as D2 }};\n"
                    ),
                ),
            ],
            format!(
                "{DIRECTIVE}@Directive({{ selector: 's-0' }}) class C {{}}\nexport {{ C as D2 }};\n"
            ),
        ),
        (
            "a value in the decorator of a class",
            vec![
                ("main.ts", main("./m")),
                ("m.ts", module("D")),
                (
                    "f.ts",
                    format!(
                        "{DIRECTIVE}import {{ SELECTOR }} from './v';\n@Directive({{ selector: SELECTOR }}) export class D {{}}\n"
                    ),
                ),
                ("v.ts", "export const SELECTOR = 's-0';\n".to_string()),
            ],
            "export const SELECTOR = 's-1';\n".to_string(),
        ),
        (
            "the files that a module has every export of",
            vec![
                (
                    "main.ts",
                    "import { Component } from '@angular/core';
import { INPUT } from './b';
@Component({ selector: 'a-a', template: '', inputs: [INPUT] })
export class A {}
"
                    .to_string(),
                ),
                ("v.ts", "export const INPUT = 'a';\n".to_string()),
                ("w.ts", "export const INPUT = 'b';\n".to_string()),
                ("b.ts", "export * from './v';\n".to_string()),
            ],
            "export * from './w';\n".to_string(),
        ),
        (
            "an export behind two `export *`",
            vec![
                (
                    "main.ts",
                    "import { Component } from '@angular/core';
import { INPUT } from './b';
@Component({ selector: 'a-a', template: '', inputs: [INPUT] })
export class A {}
"
                    .to_string(),
                ),
                ("v.ts", "export const INPUT = 'a';\n".to_string()),
                ("w.ts", "export const INPUT = 'b';\n".to_string()),
                ("b.ts", "export * from './input';\nexport * from './c';\n".to_string()),
                ("input.ts", "export const OTHER = 1;\n".to_string()),
                ("c.ts", "export * from './v';\n".to_string()),
            ],
            "export * from './w';\n".to_string(),
        ),
        (
            "a value that the value of another file is computed from",
            vec![
                (
                    "main.ts",
                    "import { Component } from '@angular/core';
import { INPUTS } from './b';
@Component({ selector: 'a-a', template: '', inputs: INPUTS })
export class A {}
"
                    .to_string(),
                ),
                (
                    "b.ts",
                    "import { input } from './c';\nexport const INPUTS = [input('a')];\n".to_string(),
                ),
                (
                    "c.ts",
                    "import { END } from './v';\nexport function input(name) { return name + END; }\n"
                        .to_string(),
                ),
                ("v.ts", "export const END = 'b';\n".to_string()),
            ],
            "export const END = 'c';\n".to_string(),
        ),
        (
            "the decorator of a class in a list of providers",
            vec![
                (
                    "main.ts",
                    "import { Component } from '@angular/core';
import { PROVIDERS } from './b';
@Component({ selector: 'a-a', template: '', providers: [PROVIDERS] })
export class A {}
"
                    .to_string(),
                ),
                (
                    "b.ts",
                    "import { S } from './s';\nexport const PROVIDERS = [S];\n".to_string(),
                ),
                (
                    "s.ts",
                    "import { Injectable } from '@angular/core';\n@Injectable() export class S { constructor(a: Date) {} }\n"
                        .to_string(),
                ),
            ],
            "export class S { constructor(a: Date) {} }\n".to_string(),
        ),
        (
            "the classes in a list",
            vec![
                ("main.ts", main("./m")),
                ("m.ts", module("LIST")),
                ("f.ts", "export { LIST } from './l';\n".to_string()),
                (
                    "d.ts",
                    format!(
                        "{DIRECTIVE}@Directive({{ selector: 's-0' }}) export class D {{}}\n@Directive({{ selector: 's-1' }}) export class E {{}}\n"
                    ),
                ),
                ("l.ts", "import { D, E } from './d';\nexport const LIST = [D, E];\n".to_string()),
            ],
            "import { D, E } from './d';\nexport const LIST = [E];\n".to_string(),
        ),
    ] {
        let dir = TempDir::new().unwrap();
        let root = real_path(dir.path());
        for (name, text) in &files {
            std::fs::create_dir_all(root.join(name).parent().unwrap()).unwrap();
            std::fs::write(root.join(name), text).unwrap();
        }
        std::fs::write(root.join("tsconfig.json"), TSCONFIG).unwrap();
        let main = root.join("main.ts");
        let cache = ModuleCache::default();
        let before = compile(&main, &cache);
        let has_scope = files.iter().any(|(name, _)| *name == "m.ts");
        assert!(!has_scope || before[1].contains("dependencies:"), "{what}: {}", before[1]);
        // What is read of other files is there.
        assert!(!before.iter().any(|output| output.contains("NG1010")), "{what}: {before:#?}");
        let file = root.join(files.last().unwrap().0);
        std::fs::write(&file, edited).unwrap();
        cache.evict(&file);
        let after = compile(&main, &cache);
        assert_ne!(after, before, "{what}");
        assert_eq!(after, compile(&main, &ModuleCache::default()), "{what}");
    }
}

/// `path` with links resolved, as a build tool names the files.
fn real_path(path: &Path) -> PathBuf {
    let real = std::fs::canonicalize(path).unwrap();
    let real = real.to_string_lossy();
    PathBuf::from(real.strip_prefix(r"\\?\").unwrap_or(&real))
}

/// All that a file compiles to in both modes and for JIT, and an HMR update of
/// its class `A`.
fn compile(path: &Path, cache: &ModuleCache) -> [String; 4] {
    let source = std::fs::read_to_string(path).unwrap();
    let tsconfig = path.with_file_name("tsconfig.json");
    let path = path.to_str().unwrap();
    let options = TransformOptions {
        tsconfig_path: Some(tsconfig),
        resolve_imported_values: true,
        emit_class_metadata: true,
        hmr: true,
        module_cache: Some(cache.clone()),
        ..TransformOptions::default()
    };
    // The one that lists what the NgModules in a component's `imports` export
    let partial = TransformOptions {
        compilation_mode: CompilationMode::Partial,
        hmr: false,
        ..options.clone()
    };
    let jit = TransformOptions { jit: true, hmr: false, ..options.clone() };
    let allocator = Allocator::default();
    let transform = |options: &TransformOptions| {
        format!("{:#?}", transform_angular_file(&allocator, path, &source, Some(options), None))
    };
    let input = ComponentHmrUpdateInput { class_name: "A", ..Default::default() };
    let update =
        compile_component_hmr_update(&allocator, path, &source, &input, Some(&options), None);
    [transform(&options), transform(&partial), transform(&jit), format!("{update:#?}")]
}
