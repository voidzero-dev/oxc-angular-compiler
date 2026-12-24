//! `ModuleCache::evict`: after an edit of a file, files compile with the cache
//! as they do without one.
//!
//! The projects and their edits are random, from fixed seeds. Files declare
//! what the compiler reads of other files (directives, NgModules, lists,
//! strings, `const enum`s, types, base classes), or re-export it, and an edit
//! turns any of it into something else.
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

/// Files that declare something, and export it by [`SYMBOLS`] names.
const FILES: usize = 7;
const SYMBOLS: usize = 3;
/// Files that only re-export.
const BARRELS: usize = 3;
/// The files compiled.
const MAINS: usize = 2;
/// An edit changes one of the parts of a file.
const PARTS: usize = SYMBOLS + 1;

/// `@lib/f0` is `./f0`, imported as a library is: what the output adds of it
/// is imported by the name it exports.
const TSCONFIG: &str = r#"{ "compilerOptions": { "paths": { "@lib/*": ["./*"] } } }"#;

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

    fn symbol(&mut self) -> (usize, String) {
        let file = self.below(FILES);
        (file, format!("S{file}{}", self.below(SYMBOLS)))
    }

    /// A file that may export a symbol of `file`.
    fn module(&mut self, file: usize) -> String {
        match self.below(5) {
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
        let selector = match imports.random.below(8) {
            n @ 0..4 => format!("'s-{n}'"),
            _ => imports.name(),
        };
        let standalone = ["", ", standalone: false"][imports.random.below(2)];
        let declaration = match imports.random.below(14) {
            0..3 => format!("@Directive({{ selector: {selector}{standalone} }}) class {name} {{}}"),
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
    let [template, selector, host, param, read, base] = [(); 6].map(|()| imports.name());
    format!(
        "import {{ Component, NgModule }} from '@angular/core';
{}@Component({{ selector: {selector}, template: '<s-0/><s-1/><s-2/><s-3/>{{{{ 1 | p0 | p1 }}}}' + {template}, imports: {used}, hostDirectives: [{host}] }})
export class A {{ constructor(a: {param}) {{}} v = {read}.A; }}
@Component({{ selector: 'b-c', template: '<s-0/><s-1/><s-2/>', standalone: false }})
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
        project
    }

    fn path(&self, file: usize) -> PathBuf {
        self.root.join(if file < FILES {
            format!("f{file}.ts")
        } else if file < FILES + BARRELS {
            format!("b{}.ts", file - FILES)
        } else {
            format!("main{}.ts", file - FILES - BARRELS)
        })
    }

    fn write(&self, file: usize) {
        let parts = self.files[file];
        let text = if file < FILES {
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
    let seeds = std::env::var("EVICT_SEEDS").unwrap_or_else(|_| "8..11".to_string());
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
    for (what, files, edited) in [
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
            std::fs::write(root.join(name), text).unwrap();
        }
        std::fs::write(root.join("tsconfig.json"), TSCONFIG).unwrap();
        let main = root.join("main.ts");
        let cache = ModuleCache::default();
        let before = compile(&main, &cache);
        assert!(before[1].contains("dependencies:"), "{what}: {}", before[1]);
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

/// All that a file compiles to in both modes, and an HMR update of its class
/// `A`.
fn compile(path: &Path, cache: &ModuleCache) -> [String; 3] {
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
    let allocator = Allocator::default();
    let transform = |options: &TransformOptions| {
        format!("{:#?}", transform_angular_file(&allocator, path, &source, Some(options), None))
    };
    let input = ComponentHmrUpdateInput { class_name: "A", ..Default::default() };
    let update =
        compile_component_hmr_update(&allocator, path, &source, &input, Some(&options), None);
    [transform(&options), transform(&partial), format!("{update:#?}")]
}
