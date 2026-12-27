//! The errors ngtsc gives for the classes of a file, and for no other class.
//!
//! `fixtures/ngtsc_diagnostics.json` holds, for each case, its files, the
//! `angularCompilerOptions` it sets and every `NGxxxx` diagnostic of
//! `@angular/compiler-cli` (the version it names): the code, the position
//! (`line:column+length`), the message and the related information. A case has
//! the classes ngtsc accepts next to those it rejects, so an error too many
//! fails as well as a missing one.
//!
//! Messages are compared without the link to a guide, with runs of whitespace
//! (`"\n  Value is of type"`) as one space, and without the `Parser Error: `
//! prefix and ` in file@line:column` suffix of an expression's error, as the file
//! is another one here.

#[path = "utils/parser_error.rs"]
mod parser_error;

use oxc_allocator::Allocator;
use oxc_angular_compiler::{AngularVersion, TransformOptions, transform_angular_file};
use oxc_diagnostics::Severity;
use serde_json::Value;

use parser_error::without_parser_position;

const FIXTURES: &str = include_str!("fixtures/ngtsc_diagnostics.json");

/// `line:column+length` of the UTF-8 span, in UTF-16 units as TypeScript counts.
fn position(source: &str, start: usize, length: usize) -> String {
    let units = |text: &str| text.encode_utf16().count();
    let line_start = source[..start].rfind('\n').map_or(0, |i| i + 1);
    let line = source[..start].matches('\n').count() + 1;
    let column = units(&source[line_start..start]) + 1;
    format!("{line}:{column}+{}", units(&source[start..start + length]))
}

fn message(text: &str) -> String {
    let text = without_parser_position(text);
    let text = text.split(" Find more at ").next().unwrap();
    let text = text.split_whitespace().collect::<Vec<_>>().join(" ");
    text.strip_suffix('.').unwrap_or(&text).to_string()
}

/// A case's option, `false` when it doesn't set it.
fn flag(case: &Value, name: &str) -> bool {
    case["options"][name].as_bool().unwrap_or_default()
}

#[test]
fn reports_the_errors_of_ngtsc() {
    let fixtures: Value = serde_json::from_str(FIXTURES).unwrap();
    let mut failures = Vec::new();
    for case in fixtures["cases"].as_array().unwrap() {
        let name = case["name"].as_str().unwrap();
        let files = case["files"].as_object().unwrap();
        let several = files.len() > 1;
        if several && !cfg!(feature = "cross_file_elision") {
            continue;
        }
        // Only a case with several files reads them from the disk.
        let dir = several.then(|| tempfile::TempDir::new().unwrap());
        for (file, source) in files.iter().filter(|_| several) {
            let path = dir.as_ref().unwrap().path().join(file);
            std::fs::create_dir_all(path.parent().unwrap()).unwrap();
            std::fs::write(path, source.as_str().unwrap()).unwrap();
        }
        let options = TransformOptions {
            strict_injection_parameters: flag(case, "strictInjectionParameters"),
            strict_standalone: flag(case, "strictStandalone"),
            #[cfg(feature = "cross_file_elision")]
            resolve_imported_values: several,
            ..TransformOptions::default()
        };
        for (file, source) in files {
            if !file.ends_with(".ts") || file.ends_with(".d.ts") {
                continue;
            }
            let source = source.as_str().unwrap();
            let expected: Vec<String> = case["errors"]
                .as_array()
                .unwrap()
                .iter()
                .filter(|error| !several || error["file"] == file.as_str())
                .map(|error| {
                    let text = |key: &str| error[key].as_str().unwrap();
                    let related = error["related"].as_array().into_iter().flatten();
                    let related =
                        related.map(|r| r.as_str().unwrap()).map(|r| format!("\n    {r}"));
                    let kind = if error["warning"] == true { " (warning)" } else { "" };
                    let (at, code, message) = (text("at"), text("code"), text("message"));
                    format!("{at} {code}{kind} {message}{}", related.collect::<String>())
                })
                .collect();
            let path = dir.as_ref().map_or_else(
                || file.clone(),
                |dir| dir.path().join(file).to_string_lossy().into_owned(),
            );
            let allocator = Allocator::default();
            let result = transform_angular_file(&allocator, &path, source, Some(&options), None);
            let mut actual: Vec<(usize, String)> = result
                .diagnostics
                .iter()
                .map(|d| {
                    let mut labels = d.labels.iter();
                    let start = labels.next().map_or(0, |l| l.offset() as usize);
                    let at = d.labels.first().map_or_else(
                        || "?".to_string(),
                        |l| position(source, l.offset() as usize, l.len() as usize),
                    );
                    let related = labels.map(|l| {
                        let at = position(source, l.offset() as usize, l.len() as usize);
                        format!("\n    {at} {}", message(l.label().unwrap_or_default()))
                    });
                    let kind = if d.severity == Severity::Error { "" } else { " (warning)" };
                    let related = related.collect::<String>();
                    // The rest of ngtsc's message, unless it is a position.
                    let help = d.help.as_deref().unwrap_or_default();
                    let help = if help.ends_with(|c: char| c.is_ascii_digit()) { "" } else { help };
                    let text = format!("{}. {help}", message(&d.message));
                    let text = message(text.strip_suffix(". ").unwrap_or(&text));
                    (start, format!("{at} {}{kind} {text}{related}", d.code))
                })
                .collect();
            actual.sort_by_key(|(start, _)| *start);
            let actual: Vec<String> = actual.into_iter().map(|(_, error)| error).collect();
            let missing = expected.iter().filter(|e| !actual.contains(e));
            let extra = actual.iter().filter(|e| !expected.contains(e));
            let lines: Vec<String> = missing
                .map(|e| format!("  missing {e}"))
                .chain(extra.map(|e| format!("  extra   {e}")))
                .collect();
            if !lines.is_empty() || expected.len() != actual.len() {
                failures.push(format!("{name}/{file}:\n{}", lines.join("\n")));
            }
        }
    }
    assert!(failures.is_empty(), "{}", failures.join("\n"));
}

/// The codes of the errors for `source` with `version`.
fn codes_with_version(source: &str, version: &str) -> Vec<String> {
    let options = TransformOptions {
        angular_version: AngularVersion::parse(version),
        ..TransformOptions::default()
    };
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "test.ts", source, Some(&options), None);
    result.diagnostics.iter().map(|d| d.code.to_string()).collect()
}

/// The first release of `@angular/compiler-cli` that has each check, and the
/// one before it.
#[test]
fn checks_only_what_the_version_checks() {
    let mixed_animations = "import { Component } from '@angular/core';
        @Component({ animations: [], template: '<p animate.enter=\"x\"></p>' })
        export class A {}";
    let early_read = "import { Directive, input } from '@angular/core';
        @Directive() export class A { a = input.required<string>(); b = this.a(); }";
    for (source, code, before, since) in [
        (mixed_animations, "NG2027", "21.0.0-next.8", "21.0.0-next.9"),
        (early_read, "NG8118", "20.3.0", "20.3.1"),
        (early_read, "NG8118", "21.0.0-next.3", "21.0.0-next.4"),
    ] {
        assert_eq!(codes_with_version(source, before), Vec::<String>::new(), "{before}");
        assert_eq!(codes_with_version(source, since), [code], "{since}");
    }
}

/// ngtsc throws this one when it writes the file, so it is not among its
/// diagnostics: `Code: 9001, Message: Injectables cannot contain a static ɵprov
/// property, because the compiler is going to generate one.`
#[test]
fn reports_a_static_prov() {
    for (decorator, kind) in [("Injectable", "Injectables"), ("Service", "Services")] {
        let source = format!(
            "import {{ {decorator} }} from '@angular/core';
            @{decorator}() export class A {{ static ɵprov = 1; }}
            @{decorator}() export class B {{ static ɵfoo = 1; }}
            export class C {{ static ɵprov = 1; }}"
        );
        let allocator = Allocator::default();
        let result = transform_angular_file(&allocator, "test.ts", &source, None, None);
        let errors: Vec<String> = result.diagnostics.iter().map(ToString::to_string).collect();
        let expected = format!(
            "{kind} cannot contain a static ɵprov property, because the compiler is going to \
             generate one."
        );
        assert_eq!(errors, [expected]);
        assert_eq!(result.diagnostics[0].code.to_string(), "NG9001");
    }
}

/// What a base class oxc can't read may add to a host directive is unknown, so
/// neither an input it doesn't have nor a required one is reported. Base classes
/// that extend each other are an error.
#[cfg(feature = "cross_file_elision")]
#[test]
fn a_host_directive_with_an_unknown_base_class() {
    let dir = tempfile::TempDir::new().unwrap();
    let extended = |class| {
        format!("'{class}' is referenced directly or indirectly in its own base expression.")
    };
    let circular = "RangeError: Maximum call stack size exceeded";
    let files = [
        (
            "main.ts",
            "import { Directive, Input } from '@angular/core';
            import { Base } from './missing';
            @Directive() export class D extends Base { @Input({ required: true }) r: any; }
            @Directive({ hostDirectives: [{ directive: D, inputs: ['x'] }] }) export class C {}",
            vec![],
        ),
        (
            "b.ts",
            "import { Directive } from '@angular/core';
            import { A } from './a';
            @Directive() export class B extends A {}
            @Directive({ hostDirectives: [B, A] }) export class C {}",
            vec![extended('A'), circular.to_string(), circular.to_string()],
        ),
        (
            "a.ts",
            "import { Directive } from '@angular/core';
            import { B } from './b';
            @Directive() export class A extends B {}",
            vec![extended('B')],
        ),
    ];
    for (file, source, _) in &files {
        std::fs::write(dir.path().join(file), source).unwrap();
    }
    let options = TransformOptions { resolve_imported_values: true, ..TransformOptions::default() };
    let allocator = Allocator::default();
    for (file, source, expected) in files {
        let path = dir.path().join(file);
        let path = path.to_str().unwrap();
        let result = transform_angular_file(&allocator, path, source, Some(&options), None);
        let errors: Vec<_> = result.diagnostics.iter().map(ToString::to_string).collect();
        assert_eq!(errors, expected, "{file}");
    }
}
