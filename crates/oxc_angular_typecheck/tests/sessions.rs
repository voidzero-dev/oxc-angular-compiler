//! A session that lives through changes reports what a new one does, and gives memory back.

use std::sync::Arc;

use oxc_angular_project::host::Host;
use oxc_angular_typecheck::diagnostic::code_text;
use oxc_angular_typecheck::{Config, Diagnostic, Overlay, ProgramChanges, Session, UpdateStats};

const TSCONFIG: &str = r#"{
  "compilerOptions": { "strict": true, "lib": ["es2022"], "noEmit": true },
  "include": ["src"]
}"#;

fn files() -> Arc<Overlay> {
    let overlay = Overlay::in_memory();
    for (name, text) in [
        ("/tsconfig.json", TSCONFIG),
        ("/src/model.ts", "export interface User { name: string; age: number }\n"),
        (
            "/src/user.ts",
            "import {User} from './model';\nexport const user: User = {name: '', age: ''};\n",
        ),
        ("/src/app.ts", "import {user} from './user';\nexport const app: string = user.age;\n"),
    ] {
        overlay.set(name, text);
    }
    overlay
}

fn open(overlay: &Arc<Overlay>) -> Session {
    let config = Config::read("/tsconfig.json", "/", None, overlay);
    assert!(config.errors.is_empty(), "{:?}", config.errors);
    Session::open(config, Arc::clone(overlay), None)
}

fn describe(diagnostics: impl IntoIterator<Item = Diagnostic>) -> Vec<String> {
    let place = |diagnostic: &Diagnostic| {
        let location = diagnostic.location.as_ref()?;
        Some(format!("{}:{}+{}", location.file.name, location.start, location.length))
    };
    diagnostics
        .into_iter()
        .map(|it| format!("{} {}", place(&it).unwrap_or_default(), code_text(it.code)))
        .collect()
}

fn all(session: &Session) -> Vec<String> {
    let mut found = describe(session.options_diagnostics());
    found.extend(describe(session.syntactic_diagnostics()));
    found.extend(describe(session.semantic_diagnostics().into_iter().flatten()));
    found
}

#[test]
fn follows_changes() {
    let overlay = files();
    let mut session = open(&overlay);
    assert_eq!(all(&session), ["/src/user.ts:67+3 TS2322", "/src/app.ts:42+3 TS2322"]);

    // A text that keeps its imports is replaced in place.
    overlay.set("/src/model.ts", "export interface User { name: string; age: string }\n");
    let stats =
        session.update(ProgramChanges { changed: &["/src/model.ts"], ..ProgramChanges::default() });
    assert_eq!(stats, UpdateStats { replaced: 1, rebuilt: false });
    assert_eq!(all(&session), [""; 0]);

    // An import of a file that was not in the program.
    overlay.set("/src/other.ts", "export const other = 1;\n");
    overlay
        .set("/src/app.ts", "import {other} from './other';\nexport const app: string = other;\n");
    let names = Config::read("/tsconfig.json", "/", None, &overlay).file_names().to_vec();
    let changes = ProgramChanges {
        changed: &["/src/app.ts"],
        file_names: Some(&names),
        ..ProgramChanges::default()
    };
    assert!(session.update(changes).rebuilt);
    assert_eq!(all(&session), ["/src/app.ts:44+3 TS2322"]);
    assert_eq!(all(&session), all(&open(&overlay)));
    let host = session.host();
    assert_eq!(host.resolve_module("./other", "/src/app.ts").as_deref(), Some("/src/other.ts"));
    assert_eq!(host.resolve_module("./user", "/src/app.ts"), None);

    // A file that is gone.
    overlay.remove("/src/other.ts");
    let names = Config::read("/tsconfig.json", "/", None, &overlay).file_names().to_vec();
    assert!(
        session
            .update(ProgramChanges { file_names: Some(&names), ..ProgramChanges::default() })
            .rebuilt
    );
    assert_eq!(all(&session), ["/src/app.ts:20+9 TS2307"]);
    assert_eq!(host.resolve_module("./other", "/src/app.ts"), None);

    // Type-check files are in the program, and are none of its files.
    let check_file = "import * as i0 from './user';\nconst a: number = i0.user.age;\n";
    let changes = ProgramChanges {
        check_files: &[("/src/user.ngtypecheck.ts", check_file)],
        ..ProgramChanges::default()
    };
    assert!(session.update(changes).rebuilt);
    assert_eq!(all(&session), ["/src/app.ts:20+9 TS2307"]);
    assert!(session.source_files().all(|name| !name.ends_with(".ngtypecheck.ts")));
    // The same text again is no change.
    assert_eq!(session.update(changes), UpdateStats::default());
    let gone = ProgramChanges {
        removed_check_files: &["/src/user.ngtypecheck.ts"],
        ..ProgramChanges::default()
    };
    assert!(session.update(gone).rebuilt);

    // Another tsconfig.
    overlay.set("/tsconfig.json", TSCONFIG.replace("true, \"lib\"", "false, \"lib\""));
    overlay.set("/src/app.ts", "export const app: string = null;\n");
    session.reconfigure(Config::read("/tsconfig.json", "/", None, &overlay));
    assert_eq!(all(&session), [""; 0]);

    drop(session);
    assert_eq!(host.resolve_module("./model", "/src/user.ts"), None, "there is no program");
}

/// The resident memory of the process in MB, where Linux tells it.
pub fn resident_memory() -> usize {
    let status = std::fs::read_to_string("/proc/self/statm").unwrap_or_default();
    let pages = status.split(' ').nth(1).and_then(|pages| pages.parse().ok());
    pages.map_or(0, |pages: usize| pages * 4 / 1024)
}

/// Alone in its process, or the other tests are measured too.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "has to run alone"]
#[expect(clippy::print_stdout, reason = "the numbers are for who runs it")]
fn gives_memory_back() {
    let overlay = files();
    let before = resident_memory();
    let mut session = open(&overlay);
    all(&session);
    let first = resident_memory();
    let mut run = |count: usize, with_rebuild: bool| {
        for index in 0..count {
            let import = if with_rebuild && index % 2 == 0 { "import './model';\n" } else { "" };
            overlay.set(
                "/src/app.ts",
                format!("{import}import {{user}} from './user';\nexport const app: string = user.age + {index};\n"),
            );
            session
                .update(ProgramChanges { changed: &["/src/app.ts"], ..ProgramChanges::default() });
            assert_eq!(all(&session).len(), 2);
        }
        resident_memory()
    };
    let replaced = [run(50, false), run(200, false), run(200, false)];
    let rebuilt = [run(50, true), run(100, true), run(100, true)];
    drop(session);
    println!(
        "{before} MB before, {first} MB after the first check, {replaced:?} MB with files replaced, \
         {rebuilt:?} MB with programs rebuilt, {} MB after the session",
        resident_memory()
    );
    assert!(replaced[2] < replaced[1] + 20, "each update keeps some");
    assert!(rebuilt[2] < rebuilt[1] + 20, "each program keeps some");
}

/// tsrs has 32 GiB of addresses for all it keeps, and none is given back that a file still needs a
/// part of. Alone in its process, or the other tests are measured too.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "has to run alone"]
fn takes_few_addresses_for_an_edited_file() {
    const FILES: usize = 100;
    // What is in use of the addresses that tsrs has.
    let used = || {
        let number = |text| usize::from_str_radix(text, 16).unwrap();
        let mappings = std::fs::read_to_string("/proc/self/maps").unwrap();
        let used = mappings.lines().filter(|line| line.contains(" rw")).filter_map(|line| {
            let (start, end) = line.split_once(' ')?.0.split_once('-')?;
            let (start, end) = (number(start), number(end));
            (start >> 32 >= 0x4001 && end >> 32 < 0x4009).then_some(end - start)
        });
        used.sum::<usize>() >> 20
    };
    let overlay = files();
    let name = |index: usize| format!("/src/file{index}.ts");
    for index in 0..FILES {
        overlay.set(&name(index), "export const value = 1;\n");
    }
    let mut session = open(&overlay);
    all(&session);
    let first = used();
    assert!(first > 0, "it is somewhere else now, and this test needs a change");
    for index in 0..FILES {
        let name = name(index);
        overlay.set(&name, "export const value = 2;\n");
        session.update(ProgramChanges { changed: &[&name], ..ProgramChanges::default() });
        all(&session);
    }
    let taken = used().saturating_sub(first) / FILES;
    assert!(taken <= 2, "{taken} MiB for each file");
}

/// Alone in its process: nothing may have used tsrs before.
#[cfg(target_os = "linux")]
#[test]
#[ignore = "has to run alone"]
fn does_nothing_before_it_is_used() {
    let threads = || std::fs::read_dir("/proc/self/task").unwrap().count();
    let mappings = || std::fs::read_to_string("/proc/self/maps").unwrap();
    // tsrs keeps its data at this address.
    let is_reserved = || mappings().lines().any(|line| line.starts_with("400100000000-"));
    let before = threads();
    assert!(!is_reserved(), "memory is reserved when the program is loaded");
    let overlay = files();
    assert!(overlay.read("/src/app.ts").is_some());
    assert_eq!(threads(), before);
    assert!(!is_reserved());
    let session = open(&overlay);
    assert!(is_reserved(), "it is somewhere else now, and this test needs a change");
    assert!(threads() > before);
    drop(session);
}

/// What an `import * as f` is depends on the module, which can change, and on the options.
#[test]
fn follows_changes_of_modules_with_export_equals() {
    let overlay = Overlay::in_memory();
    let tsconfig = |options: &str| {
        let options = format!(r#""strict": true, "lib": ["es2022"], "noEmit": true{options}"#);
        overlay.set(
            "/tsconfig.json",
            format!(r#"{{ "compilerOptions": {{ {options} }}, "files": ["main.ts"] }}"#),
        );
    };
    tsconfig("");
    let call = "import * as run from './run';\nrun((a) => a.nope);\n";
    overlay.set("/main.ts", call);
    let variable = "declare const run: (a: (b: number) => void) => void;\nexport = run;\n";
    let function = "declare function run(a: (b: number) => void): void;\nexport = run;\n";
    overlay.set("/run.d.ts", variable);
    let mut session = open(&overlay);
    let (no_call, no_module, no_property) = (
        ["/main.ts:30+3 TS2349", "/main.ts:35+1 TS7006"],
        ["/main.ts:21+7 TS2497", "/main.ts:43+4 TS2339"],
        ["/main.ts:43+4 TS2339"],
    );
    assert_eq!(all(&session), no_call);
    let changes = ProgramChanges { changed: &["/run.d.ts"], ..ProgramChanges::default() };
    let replaced = UpdateStats { replaced: 1, rebuilt: false };
    overlay.set("/run.d.ts", function);
    assert_eq!(session.update(changes), replaced);
    assert_eq!(all(&session), no_module);
    overlay.set("/run.d.ts", variable);
    assert_eq!(session.update(changes), replaced);
    assert_eq!(all(&session), no_call);

    for (options, expected) in [
        (r#", "esModuleInterop": false, "ignoreDeprecations": "6.0""#, &no_property[..]),
        ("", &no_call),
    ] {
        tsconfig(options);
        session.reconfigure(Config::read("/tsconfig.json", "/", None, &overlay));
        assert_eq!(all(&session), expected, "{options}");
    }
}
