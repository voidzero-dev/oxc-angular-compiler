//! Input that is wrong must be reported, and not end the process: a release build aborts on a
//! panic.

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::Arc;

use oxc_angular_project::host::typescript_path;
use oxc_angular_typecheck::compile::{Compilation, Stage, Stages};
use oxc_angular_typecheck::driver::{DriverOptions, read_configuration};
use oxc_angular_typecheck::extended::ExtendedTemplateChecker;
use oxc_angular_typecheck::format::{
    FormatHost, error_summary_text, format_diagnostics, format_diagnostics_with_color_and_context,
};
use oxc_angular_typecheck::{Changes, Config, Diagnostic, NgProgram, Overlay, Session};
use serde_json::{Value, json};
use tsrs_tsoptions::OPTIONS_DECLARATIONS;

use crate::cases;

/// A session that is used again until something panics in it.
struct Projects {
    overlay: Arc<Overlay>,
    session: Option<Session>,
    panics: Vec<String>,
}

impl Projects {
    fn new() -> Self {
        Self { overlay: Overlay::in_memory(), session: None, panics: Vec::new() }
    }

    /// Calls something, and notes if it panics.
    fn catch(&mut self, name: &str, run: impl FnOnce(&mut Self)) {
        if catch_unwind(AssertUnwindSafe(|| run(self))).is_err() {
            self.panics.push(name.to_string());
            // Nobody knows what state it is in.
            std::mem::forget(self.session.take());
        }
    }

    /// Everything that is asked of a project, and what is done with the answer.
    fn check(&mut self, tsconfig: &str, directory: &str) -> Vec<Diagnostic> {
        let config = Config::read(tsconfig, directory, None, &self.overlay);
        let host = FormatHost::new(&config);
        // A program is made in any case, although ngc stops at an error of the tsconfig.
        let mut diagnostics = config.errors.clone();
        let compilation = Compilation::new(&config);
        let angular = config.angular.clone();
        let removed_options = config.removed_options.clone();
        let _ = ExtendedTemplateChecker::new(&angular, config.compiler_options().into());
        let session = match &mut self.session {
            Some(session) => {
                session.reconfigure(config);
                session
            }
            session => session.insert(Session::open(config, Arc::clone(&self.overlay), Some(1))),
        };
        let stages = Stages::new(session, &angular, &removed_options, &compilation);
        diagnostics.extend(stages.options());
        diagnostics.extend(stages.syntactic());
        diagnostics.extend(stages.semantic());
        diagnostics.extend(stages.angular());
        let _ = format_diagnostics_with_color_and_context(&diagnostics, &host);
        let _ = format_diagnostics(&diagnostics, &host);
        let _ = error_summary_text(&diagnostics, &host);
        diagnostics
    }

    fn finish(self) {
        assert!(self.panics.is_empty(), "panics: {:#?}", self.panics);
    }
}

/// Values that an option can have by mistake.
fn odd_values() -> Vec<Value> {
    vec![
        json!(null),
        json!(true),
        json!(false),
        json!(0),
        json!(-1),
        json!(1.5),
        json!(1e300),
        json!(""),
        json!("x"),
        json!("/"),
        json!(".."),
        json!("../../../.."),
        json!("${configDir}/x"),
        json!("**/*"),
        json!("http://x/y"),
        json!("C:\\x"),
        json!("\u{0}"),
        json!([]),
        json!([null]),
        json!([1, "x", ["y"]]),
        json!(["*", "**/*", ""]),
        json!({}),
        json!({ "*": ["*"], "": [""], "a*": "x", "b*": [1], "c*": [], "d": null }),
        json!([{ "path": "" }, { "path": "/" }, { "path": 1 }, { "name": "x" }]),
    ]
}

/// Each option with some of the values, or with all if `ALL_VALUES` is in the environment.
#[test]
fn odd_options() {
    let is_all = std::env::var_os("ALL_VALUES").is_some();
    let mut projects = Projects::new();
    projects
        .overlay
        .set("/project/main.ts", "import {a} from 'a';\nexport const main: string = a;\n");
    projects.overlay.set("/project/node_modules/a/index.d.ts", "export declare const a: number;\n");
    let compiler_options = OPTIONS_DECLARATIONS.iter().map(|option| option.name.to_string());
    let names = compiler_options
        .map(|name| ("compilerOptions", name))
        .chain(
            ["files", "include", "exclude", "extends", "references", "compileOnSave"]
                .map(|name| ("", name.to_string())),
        )
        .chain(
            ["compilerOptions", "angularCompilerOptions", "typeAcquisition", "watchOptions"]
                .map(|name| ("", name.to_string())),
        )
        .chain(
            ["strictTemplates", "extendedDiagnostics", "flatModuleOutFile"]
                .map(|name| ("angularCompilerOptions", name.to_string())),
        )
        .collect::<Vec<_>>();
    for (index, (parent, name)) in names.iter().enumerate() {
        for (number, value) in odd_values().into_iter().enumerate() {
            if !is_all && (index + number) % 8 != 0 {
                continue;
            }
            // With these it is faster, because most of the time goes into the library.
            let mut config =
                json!({ "compilerOptions": { "skipLibCheck": true, "lib": ["es5"], "types": [] } });
            let options = if parent.is_empty() { &mut config } else { &mut config[*parent] };
            options[name] = value;
            let text = config.to_string();
            projects.overlay.set("/project/tsconfig.json", text.as_str());
            projects.catch(&text, |projects| {
                projects.check("/project", "/");
            });
        }
    }
    projects.finish();
}

#[test]
fn odd_tsconfigs() {
    let mut projects = Projects::new();
    projects.overlay.set("/project/main.ts", "export const main: string = 1;\n");
    projects.overlay.set("/project/self.json", r#"{"extends": "./self.json"}"#);
    projects.overlay.set("/project/a.json", r#"{"extends": ["./b.json", "./a"]}"#);
    projects
        .overlay
        .set("/project/b.json", r#"{"extends": "./a.json", "angularCompilerOptions": 1}"#);
    projects.overlay.set("/project/broken.json", "{\"compilerOptions\": {");
    let deep = format!("{{\"compilerOptions\": {}{}}}", "[".repeat(2000), "]".repeat(2000));
    let texts = [
        "",
        " ",
        "\u{feff}",
        "\u{0}",
        "{",
        "}",
        "[]",
        "[",
        "1",
        "null",
        "\"x\"",
        "// x",
        "/*",
        "{}{}",
        "{\"files\": [\"main.ts\"",
        "{files: ['main.ts']}",
        "{\"files\": [\"main.ts\"], \"files\": 1}",
        "{\"\": 1}",
        "{\"\\u0000\": \"\\ud800\"}",
        "{\"files\": [\"\\ud800.ts\"]}",
        "{,}",
        "{\"a\":}",
        "{\"compilerOptions\": {\"strict\": tru}}",
        "\u{1f600}",
        deep.as_str(),
        r#"{"extends": "./self.json"}"#,
        r#"{"extends": "./tsconfig.json"}"#,
        r#"{"extends": "./a.json"}"#,
        r#"{"extends": "./broken.json"}"#,
        r#"{"extends": "."}"#,
        r#"{"extends": ".."}"#,
        r#"{"extends": "/"}"#,
        r#"{"extends": "missing"}"#,
        r#"{"extends": "@scope"}"#,
        r#"{"extends": "@scope/"}"#,
        r#"{"extends": "../../../../x"}"#,
        r#"{"files": ["main.ts", "main.ts", "./main.ts", "../project/main.ts", "."]}"#,
        r#"{"files": ["/", "C:/x.ts", "http://x/a.ts", "^/x.ts", ""]}"#,
        r#"{"include": ["{a,b}/*", "[a-z]*", "\\*", "***", "a/**/b/**/c"]}"#,
        r#"{"references": [{"path": "."}, {"path": "./missing"}], "compilerOptions": {"composite": true}}"#,
        r#"{"compilerOptions": {"plugins": [{"name": "x"}], "types": ["*", "", ".", "/", "@"]}}"#,
        r#"{"compilerOptions": {"baseUrl": "", "paths": {"*": ["*"]}}}"#,
        r#"{"compilerOptions": {"baseUrl": "\u0000", "paths": {"*": [""]}}}"#,
    ];
    for text in texts {
        projects.overlay.set("/project/tsconfig.json", text);
        projects.catch(&text.chars().take(80).collect::<String>(), |projects| {
            projects.check("tsconfig.json", "/project");
        });
    }
    for (project, directory) in [
        ("", ""),
        ("", "/project"),
        (".", "."),
        ("missing", "/project"),
        ("../..", "/project"),
        ("/", "/"),
        ("tsconfig.json", "project"),
        ("C:\\project", "C:\\"),
        ("\u{0}", "/"),
        ("http://x/y", "/"),
        ("/project/main.ts", "/project"),
        ("//server/share", "/"),
    ] {
        projects.catch(&format!("{project} in {directory}"), |projects| {
            projects.check(project, directory);
        });
    }
    projects.finish();
}

/// Files by their names, whose texts nobody would write.
fn odd_texts() -> Vec<(&'static str, String)> {
    let nested = |open: &str, close: &str, depth: usize| {
        format!("export const x = {}1{};\n", open.repeat(depth), close.repeat(depth))
    };
    vec![
        ("empty.ts", String::new()),
        ("mark.ts", "\u{feff}export const a: string = 1;\n".into()),
        ("zero.ts", "\u{0}\u{0}\u{0}".into()),
        ("binary.ts", (0..=255_u8).map(char::from).cycle().take(4096).collect()),
        ("conflict.ts", "<<<<<<< HEAD\nconst a = 1;\n=======\nconst a = 2;\n>>>>>>> x\n".into()),
        ("open.ts", "export class A { m() { return `${".into()),
        ("string.ts", "export const a: string = '\\u{110000}' + \"\n".into()),
        ("comment.ts", "/* @ts-ignore \n export const a = 1;".into()),
        ("lines.ts", "a\r\nb\rc\u{2028}d\u{2029}e: string = 1\r\n".into()),
        ("parentheses.ts", nested("(", ")", 5000)),
        ("arrays.ts", nested("[", "]", 500)),
        ("binary-operators.ts", format!("export const x = 1{};\n", " + 1".repeat(5000))),
        ("members.ts", format!("export const x = ({{}} as any){};\n", ".a".repeat(5000))),
        ("types.ts", format!("export type X = {}string{};\n", "Array<".repeat(400), ">".repeat(400))),
        ("circle.ts", "export type A = A[0]; export class B extends B {}\nexport const c = c + 1;\n".into()),
        ("own.d.ts", "export const a = 1 +;\ndeclare module '' { export * from ''; }\n".into()),
        ("module.mts", "import a = require('./common.cjs'); export = a;\n".into()),
        ("common.cts", "import './module.mjs'; await 1; export {};\n".into()),
        ("view.tsx", "export const a = <div>{</div>;\n".into()),
        ("script.js", "/** @type {{} */ /** @param {x */ export const a = <T>1;\n".into()),
        ("data.json", "{\"a\": [1,, }".into()),
        ("decorators.ts", "@(a.b) @c() export class A { @d() @e e; constructor(@f() f) {} }\n".into()),
        ("global.ts", "declare global { interface String { a: number } }\nexport {};\n''.a.b;\n".into()),
        ("references.ts", "/// <reference path=\"\" />\n/// <reference types=\"\" />\n/// <reference lib=\"x\" />\nimport ''; import '.'; import '/'; import 'a/'; import '\\u0000';\n".into()),
        ("self.ts", "import * as self from './self'; export * from './self'; export default self;\n".into()),
        ("shim.ngtypecheck.ts", "export const a: string = 1;\n".into()),
    ]
}

#[test]
fn odd_sources() {
    let sources = odd_texts();
    let mut projects = Projects::new();
    let check = |projects: &mut Projects, name: &str, files: &[&str]| {
        let config = json!({
            "files": files,
            "compilerOptions": { "skipLibCheck": true, "allowJs": true, "checkJs": true, "noEmit": true, "resolveJsonModule": true, "jsx": "preserve", "strict": true },
        });
        projects.overlay.set("/project/tsconfig.json", config.to_string());
        projects.catch(name, |projects| {
            projects.check("/project", "/");
        });
    };
    for (name, text) in &sources {
        projects.overlay.set(&format!("/project/{name}"), text.as_str());
        check(&mut projects, name, &[name]);
    }
    let names: Vec<&str> = sources.iter().map(|(name, _)| *name).collect();
    check(&mut projects, "all of them", &names);
    projects.finish();
}

/// Files that are no text, or no files.
#[test]
fn odd_files() {
    let directory = std::path::Path::new(env!("CARGO_TARGET_TMPDIR")).join("odd_files");
    let _ = std::fs::remove_dir_all(&directory);
    std::fs::create_dir_all(directory.join("directory.ts")).unwrap();
    let text = "export const a: string = 1; // \u{e9}\n";
    let utf16 = |bytes: fn(u16) -> [u8; 2]| {
        format!("\u{feff}{text}").encode_utf16().flat_map(bytes).collect::<Vec<_>>()
    };
    let little = utf16(u16::to_le_bytes);
    let mut half = little.clone();
    half.pop();
    let latin: Vec<u8> = text.chars().map(|character| character as u8).collect();
    let files: [(&str, &[u8]); 7] = [
        ("little.ts", &little),
        ("big.ts", &utf16(u16::to_be_bytes)),
        ("half.ts", &half),
        ("latin.ts", &latin),
        ("mark.ts", b"\xef\xbb"),
        ("bytes.ts", b"\xff\xfe\x00\xd8\xff"),
        ("cut.ts", b"export const a = '\xf0\x9f\x98"),
    ];
    let mut names = vec!["directory.ts", "missing.ts"];
    for (name, bytes) in files {
        std::fs::write(directory.join(name), bytes).unwrap();
        names.push(name);
    }
    let directory = &*typescript_path(directory.to_str().unwrap());
    let mut projects = Projects { overlay: Overlay::on_disk(), session: None, panics: Vec::new() };
    let config = json!({ "files": names, "compilerOptions": { "skipLibCheck": true } });
    std::fs::write(format!("{directory}/tsconfig.json"), config.to_string()).unwrap();
    projects.catch("files", |projects| {
        let found = projects.check(directory, "/");
        assert!(found.iter().filter(|it| it.code == 2322).count() >= 3, "{found:#?}");
    });
    std::fs::write(format!("{directory}/tsconfig.json"), little).unwrap();
    projects.catch("tsconfig", |projects| {
        projects.check(directory, "/");
    });
    projects.finish();
}

/// Templates that nest as deep as no one writes them.
fn deep_templates(depth: usize) -> Vec<(&'static str, String)> {
    let nested = |open: &str, inner: &str, close: &str| {
        format!("{}{inner}{}", open.repeat(depth), close.repeat(depth))
    };
    vec![
        ("empty", String::new()),
        ("zero", "\\0{{ \\0 }}".into()),
        ("open", "<div (click)=\"a(\" [b]=\"{{\" @if (".into()),
        ("elements", nested("<div>", "{{ value }}", "</div>")),
        ("open elements", "<b>".repeat(depth)),
        ("blocks", nested("@if (value) {", "{{ value }}", "}")),
        ("loops", nested("@for (a of [value]; track a) {", "{{ a }}", "}")),
        ("parentheses", format!("{{{{ {} }}}}", nested("(", "value", ")"))),
        ("arrays", format!("{{{{ {} }}}}", nested("[", "value", "]"))),
        ("conditions", format!("{{{{ {}1 }}}}", "value ? 2 : ".repeat(depth))),
        ("operators", format!("{{{{ value{} }}}}", " + value".repeat(depth))),
        ("coalescing", format!("{{{{ value{} }}}}", " ?? value".repeat(depth))),
        ("members", format!("{{{{ value{} }}}}", "?.a".repeat(depth))),
        ("calls", format!("{{{{ value{} }}}}", "()".repeat(depth))),
        ("not", format!("{{{{ {}value }}}}", "!".repeat(depth))),
        ("pipes", format!("{{{{ value{} }}}}", " | missing".repeat(depth))),
        ("messages", nested("{value, plural, other {", "x", "}}")),
        ("statements", format!("<b (click)=\"value{}\"></b>", "; value".repeat(depth))),
    ]
}

/// Everything is made from the templates. The compiler rejects them if they nest deeper than 2000.
#[test]
fn odd_templates() {
    let templates = [100, 1900, 3000].map(deep_templates).concat();
    let mut file = cases::read("template_typecheck.json");
    file.cases.truncate(1);
    let case = &file.cases[0];
    let mut programs = cases::Programs::new();
    let mut panics = Vec::new();
    for (name, template) in &templates {
        let result = catch_unwind(AssertUnwindSafe(|| {
            let config = case.config(&file, &mut programs);
            let source = format!(
                "import {{Component}} from '@angular/core';\n\
                 @Component({{template: `{template}`}})\n\
                 export class TestCmp {{ value: any; }}\n"
            );
            programs.overlay().set("/test.ts", source);
            let found = programs.compile(config).stages().gather();
            let host = FormatHost::without_options("/");
            let _ = format_diagnostics_with_color_and_context(&found, &host);
        }));
        if result.is_err() {
            panics.push(*name);
            programs.give_up();
        }
    }
    assert!(panics.is_empty(), "panics: {panics:#?}");
}

/// What ngtsc throws is an error of the class. ngc says nothing else then, and not where it is.
#[test]
fn thrown_errors() {
    let mut file = cases::read("template_typecheck.json");
    file.cases.truncate(1);
    let mut programs = cases::Programs::new();
    let config = file.cases[0].config(&file, &mut programs);
    let source = "import {Component, Directive} from '@angular/core';\n\
                  @Directive({selector: 'a:not(b:not(c))'}) export class Dir {}\n\
                  @Component({selector: 'cmp', template: '{{ missing }}'}) export class Cmp {}\n";
    programs.overlay().set("/test.ts", source);
    let found = programs.compile(config).stages().gather();
    // The lines end as the platform's do.
    let found = format_diagnostics(&found, &FormatHost::without_options("/")).replace("\r\n", "\n");
    let (thrown, others) = found.split_once('\n').expect("two lines");
    let message = "Error: Nesting :not in a selector is not allowed";
    assert_eq!(thrown, format!("test.ts(2,23): error TS500: {message}"));
    assert!(others.contains("Property 'missing' does not exist on type 'Cmp'."), "{others}");
}

/// The same texts, but in a program that is there before them.
#[test]
fn odd_updates() {
    let overlay = Overlay::in_memory();
    overlay.set("/node_modules/@angular/core/index.d.ts", "export declare const Component: any;\n");
    overlay.set("/node_modules/@angular/core/package.json", r#"{ "types": "index.d.ts" }"#);
    let tsconfig = r#"{ "compilerOptions": { "strict": true, "types": [], "lib": ["es2022"],
        "allowJs": true, "checkJs": true, "resolveJsonModule": true, "jsx": "preserve",
        "moduleResolution": "bundler", "module": "es2022" }, "include": ["src", "src/data.json"] }"#;
    overlay.set("/tsconfig.json", tsconfig);
    overlay.set("/src/user.ts", "import * as all from './main';\nexport const x: string = all;\n");

    let mut texts: Vec<(&str, String, String)> = Vec::new();
    for (name, text) in odd_texts() {
        texts.push((name, format!("/src/{name}"), text.clone()));
        texts.push((name, "/src/main.ts".to_string(), text));
    }
    for (name, template) in deep_templates(1900) {
        let source = format!(
            "import {{ Component }} from '@angular/core';\n\
             @Component({{ template: `{template}` }})\n\
             export class Main {{ value: any; }}\n"
        );
        texts.push((name, "/src/main.ts".to_string(), source));
    }
    // The newest version. Older ones ask for the type of each part of `a ?? b`, which is made again
    // for each.
    let options = DriverOptions { checkers: Some(1), ..DriverOptions::default() };
    let open = || {
        let config = read_configuration("/tsconfig.json", "/", &overlay);
        NgProgram::open(config, &overlay, options.clone())
    };
    let mut program = Some(open());
    let mut panics = Vec::new();
    for (name, path, text) in texts {
        // Another text that means the same, and then it is gone.
        let other = (!text.contains("@Component")).then(|| format!("{text}\n"));
        for text in [Some(Some(text)), other.map(Some), Some(None)].into_iter().flatten() {
            let texts = vec![(path.clone(), text.map(Arc::from))];
            let updated = catch_unwind(AssertUnwindSafe(|| {
                let program = program.take().unwrap_or_else(open);
                let program = program.update(&Changes { texts, ..Changes::default() });
                for stage in Stage::ALL {
                    drop(program.stages().run(stage));
                }
                program
            }));
            match updated {
                Ok(updated) => program = Some(updated),
                Err(_) => panics.push(format!("{name} as {path}")),
            }
        }
    }
    assert!(panics.is_empty(), "panics: {panics:#?}");
}

/// A generator of numbers that are the same in each run (SplitMix64).
struct Random(u64);

impl Random {
    fn below(&mut self, end: usize) -> usize {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        usize::try_from((z ^ (z >> 31)) % end.max(1) as u64).unwrap()
    }
}

/// Texts that change how what follows is read.
const TOKENS: [&str; 24] = [
    "(",
    ")",
    "{",
    "}",
    "[",
    "]",
    "<",
    ">",
    "'",
    "`",
    "\"",
    "/*",
    "*/",
    ";",
    ",",
    ".",
    "?.",
    "=>",
    "${",
    " as ",
    "class ",
    "@",
    "\n",
    "\u{1f600}",
];

/// Changes a text a little, as an editor does between two states that compile.
fn edit(text: &str, random: &mut Random) -> String {
    let place = |random: &mut Random| {
        let mut at = random.below(text.len() + 1);
        while !text.is_char_boundary(at) {
            at -= 1;
        }
        at
    };
    let (a, b) = (place(random), place(random));
    let from = a.min(b);
    let mut to = a.max(b).min(from + 40);
    while !text.is_char_boundary(to) {
        to -= 1;
    }
    match random.below(5) {
        // Something is gone.
        0 => format!("{}{}", &text[..from], &text[to..]),
        // It ends too early.
        1 => text[..from].to_string(),
        // Something is there twice.
        2 => format!("{}{}", &text[..to], &text[from..]),
        // Something is at another place.
        3 => format!("{}{}{}", &text[..to], TOKENS[random.below(TOKENS.len())], &text[to..]),
        _ => {
            let token = TOKENS[random.below(TOKENS.len())];
            format!("{}{token}{}", &text[..from], &text[to..])
        }
    }
}

/// `RANDOM_EDITS=<count>[,<first>] cargo test … -- --ignored random_edits` changes the files of
/// each case a number of times. With `OWN_CHECK_FILES=1`, the type-check files are made from what
/// the files are then.
#[test]
#[ignore = "takes long"]
#[expect(clippy::print_stdout, reason = "the number of runs is for who runs it")]
fn random_edits() {
    let settings = std::env::var("RANDOM_EDITS").unwrap_or_default();
    let (count, first) = settings.split_once(',').unwrap_or((&settings, "0"));
    let (count, first): (u64, u64) = (count.parse().unwrap_or(5), first.parse().unwrap());
    let is_own = std::env::var_os("OWN_CHECK_FILES").is_some();
    let mut panics = Vec::new();
    let mut programs = cases::Programs::new();
    let (mut runs, mut found) = (0, 0);
    for name in ["diagnostics", "extended", "template_typecheck", "authoring"] {
        let file = cases::read(&format!("{name}.json"));
        for (index, case) in file.cases.iter().enumerate() {
            for seed in first..first + count {
                let mut random = Random(seed.wrapping_mul(1_000_003) + index as u64);
                let result = catch_unwind(AssertUnwindSafe(|| {
                    let config = case.config(&file, &mut programs);
                    let mut compilation = Compilation::new(&config);
                    let extended = ExtendedTemplateChecker::new(
                        &config.angular,
                        config.compiler_options().into(),
                    );
                    if !is_own {
                        compilation.check_files = case.check_files(&file);
                        case.check_templates(&file, &mut compilation.check_files, &extended);
                    }
                    let angular = config.angular.clone();
                    // The files change, and what is known of the templates is from before.
                    let mut names: Vec<&String> = case.files.iter().map(|(name, _)| name).collect();
                    names.retain(|name| {
                        std::path::Path::new(name).extension() == Some("ts".as_ref())
                    });
                    if !names.is_empty() {
                        let name = names[random.below(names.len())];
                        let text = programs.overlay().text(name).unwrap_or_default();
                        let text = edit(&text, &mut random);
                        programs.overlay().set(name, text);
                    }
                    if !compilation.check_files.is_empty() && random.below(2) == 0 {
                        let index = random.below(compilation.check_files.len());
                        let text = &mut compilation.check_files[index].text;
                        *text = edit(text, &mut random);
                    }
                    let stages = if is_own {
                        programs.compile(config).stages()
                    } else {
                        let session = programs.open(config);
                        session.set_check_files(&compilation.check_files);
                        Stages::new(session, &angular, &[], &compilation)
                    };
                    let mut diagnostics = stages.options();
                    diagnostics.extend(stages.syntactic());
                    diagnostics.extend(stages.semantic());
                    diagnostics.extend(stages.angular());
                    let host = FormatHost::without_options("/");
                    let _ = format_diagnostics_with_color_and_context(&diagnostics, &host);
                    diagnostics.len()
                }));
                runs += 1;
                if let Ok(count) = result {
                    found += count;
                } else {
                    panics.push(format!("{name} {index} with {seed}: {}", case.name));
                    programs.give_up();
                }
            }
        }
    }
    println!("{runs} programs with {found} diagnostics");
    assert!(panics.is_empty(), "panics: {panics:#?}");
}

/// Projects that are larger than most, opened and changed.
#[test]
fn large_projects() {
    let overlay = Overlay::in_memory();
    overlay.set(
        "/node_modules/@angular/core/index.d.ts",
        "export declare const Component: any;\nexport declare const Directive: any;\n",
    );
    overlay.set("/node_modules/@angular/core/package.json", r#"{ "types": "index.d.ts" }"#);
    let tsconfig = r#"{ "compilerOptions": { "strict": true, "types": [], "lib": ["es2022", "dom"],
        "moduleResolution": "bundler", "module": "es2022" }, "include": ["src"] }"#;
    overlay.set("/tsconfig.json", tsconfig);
    let component = |name: &str, template: &str| {
        format!(
            "import {{ Component }} from '@angular/core';\n\
             @Component({{ selector: 'x-{name}', template: `{template}` }})\n\
             export class {name} {{ value: string = ''; }}\n"
        )
    };
    // Few of the files have a component, and each imports the next one: the last one the first.
    let count = 5000;
    for index in 0..count {
        let next = (index + 1) % count;
        let text = format!(
            "import {{ f{next} }} from './f{next}';\n\
             export function f{index}(): number {{ return f{next}() + {index}; }}\n"
        );
        overlay.set(&format!("/src/f{index}.ts"), text);
    }
    // TypeScript looks for the type of a property in all that comes before it in the function.
    let elements = format!(
        "<b [title]=\"value\" (click)=\"value = ''\">{{{{ value }}}}</b>{}\n",
        "<i>text</i>".repeat(9),
    )
    .repeat(1000);
    overlay.set("/src/elements.ts", component("Elements", &elements));
    overlay.set("/src/small.ts", component("Small", "{{ value }}"));
    let statements = "export const text: string = 'a line of a file that nobody has written';\n";
    let long: String =
        (0..20_000).map(|index| statements.replace("text", &format!("t{index}"))).collect();
    overlay.set("/src/long.ts", long.as_str());

    let options = cases::one_checker();
    let config = read_configuration("/tsconfig.json", "/", &overlay);
    let mut program = NgProgram::open(config, &overlay, options);
    let codes = |program: &NgProgram| -> Vec<i32> {
        program.stages().gather().iter().map(|diagnostic| diagnostic.code).collect()
    };
    assert_eq!(codes(&program), Vec::<i32>::new());
    let edits = [
        ("/src/elements.ts", component("Elements", &elements.replace("{{ value }}", "{{ x }}"))),
        ("/src/small.ts", component("Small", "{{ missing }}")),
        ("/src/long.ts", long + "export const last: number = t0;\n"),
        ("/src/f0.ts", "export function f0(): string { return ''; }\n".to_string()),
    ];
    // Templates are only checked if there is no other error.
    for ((path, text), count) in edits.into_iter().zip([1000, 1001, 1, 2]) {
        let texts = vec![(path.to_string(), Some(Arc::from(text)))];
        program = program.update(&Changes { texts, ..Changes::default() });
        assert_eq!(codes(&program).len(), count, "{path}");
    }
}
