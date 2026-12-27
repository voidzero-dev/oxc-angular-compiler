//! Parity with ngtsc for `inputs:` / `outputs:` / `queries:` decorator metadata
//! and input transforms.
//!
//! `fixtures/decorator_metadata_ngtsc.json` is a snapshot of ngtsc's output
//! (`@angular/compiler-cli` 22.1.7) for each case. Each case's `origin` says
//! where it comes from: an Angular spec (sources taken verbatim from
//! angular/angular) or a probe of ngtsc's partial evaluator and `.d.ts`
//! printer. Cases ngtsc and oxc can't agree on by design carry a `skip`
//! reason (mostly: they need declarations from another file). For every case this
//! compares the diagnostics word for word and, when ngtsc accepts the file,
//! each class's `inputs`/`outputs` maps and query functions (ignoring
//! whitespace and parentheses, which the two emitters place differently) and
//! its `.d.ts` members (ignoring whitespace, whose layout TypeScript's printer
//! derives from source positions).

use std::collections::{BTreeMap, HashMap};

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    AngularVersion, TransformOptions, TransformResult, transform_angular_file,
};
use oxc_diagnostics::Severity;
use serde_json::Value;

const FIXTURES: &str = include_str!("fixtures/decorator_metadata_ngtsc.json");

/// `s` without the characters `drop` matches, except inside string literals:
/// `"a b"` stays `"a b"`, so a stray space in an emitted name is a mismatch.
fn strip_outside_strings(s: &str, drop: impl Fn(char) -> bool) -> String {
    let mut out = String::with_capacity(s.len());
    let mut chars = s.chars();
    while let Some(c) = chars.next() {
        if matches!(c, '"' | '\'' | '`') {
            out.push(c);
            while let Some(inner) = chars.next() {
                out.push(inner);
                if inner == '\\' {
                    out.extend(chars.next());
                } else if inner == c {
                    break;
                }
            }
        } else if !drop(c) {
            out.push(c);
        }
    }
    out
}

fn strip(s: &str) -> String {
    strip_outside_strings(s, char::is_whitespace)
}

fn strip_parens(s: &str) -> String {
    strip_outside_strings(s, |c| c == '(' || c == ')')
}

/// A UTF-16 offset (what ngtsc reports) as a byte offset into `source`.
fn byte_offset(source: &str, utf16: u64) -> usize {
    let mut units = 0;
    for (at, c) in source.char_indices() {
        if units >= utf16 {
            return at;
        }
        units += c.len_utf16() as u64;
    }
    source.len()
}

/// The balanced `{...}` / `(...)` / `[...]` starting at byte `open`.
fn balanced(text: &str, open: usize) -> &str {
    let bytes = text.as_bytes();
    let mut stack = Vec::new();
    let mut i = open;
    while i < bytes.len() {
        match bytes[i] {
            q @ (b'"' | b'\'' | b'`') => {
                i += 1;
                while i < bytes.len() && bytes[i] != q {
                    i += if bytes[i] == b'\\' { 2 } else { 1 };
                }
            }
            b'{' => stack.push(b'}'),
            b'(' => stack.push(b')'),
            b'[' => stack.push(b']'),
            c if stack.last() == Some(&c) => {
                stack.pop();
                if stack.is_empty() {
                    return &text[open..=i];
                }
            }
            _ => {}
        }
        i += 1;
    }
    &text[open..]
}

/// ngtsc adds a docs link to a few diagnostics when it formats them; the link
/// depends on the Angular release, so it isn't part of the comparison.
fn without_docs_link(message: &str) -> &str {
    let Some(at) = message.find(" Find more at https://") else { return message };
    message[..at].strip_suffix('.').unwrap_or(&message[..at])
}

/// Per class, what the fixture records: `inputs`/`outputs`/`contentQueries`/
/// `viewQuery` from the JS (whitespace removed, `_cN` constants inlined) and
/// `dts:<member>` from the `.d.ts`.
fn oxc_classes(
    js: &str,
    dts: &[oxc_angular_compiler::dts::DtsDeclaration],
) -> BTreeMap<String, BTreeMap<String, String>> {
    let mut consts = BTreeMap::new();
    for (at, _) in js.match_indices("const _c") {
        let rest = &js[at + 6..];
        let Some(eq) = rest.find(" = ") else { continue };
        let name = rest[..eq].to_string();
        consts.insert(name, strip(balanced(rest, eq + 3)));
    }
    let inline = |s: String| {
        let mut out = s;
        // Longest names first so `_c10` isn't replaced as `_c1` + `0`.
        let mut names: Vec<&String> = consts.keys().collect();
        names.sort_by_key(|n| std::cmp::Reverse(n.len()));
        for name in names {
            out = out.replace(name.as_str(), &consts[name]);
        }
        out
    };

    let mut classes: BTreeMap<String, BTreeMap<String, String>> = BTreeMap::new();
    for marker in ["ɵɵdefineDirective(", "ɵɵdefineComponent("] {
        for (at, _) in js.match_indices(marker) {
            let def = balanced(js, at + marker.len() - 1);
            let compact = strip(def);
            let Some(name) = compact
                .strip_prefix("({type:")
                .map(|r| r.split(|c: char| !c.is_alphanumeric() && c != '_').next().unwrap())
            else {
                continue;
            };
            let entry = classes.entry(name.to_string()).or_default();
            for key in ["inputs", "outputs"] {
                if let Some(pos) = compact.find(&format!(",{key}:{{")) {
                    let open = pos + key.len() + 2;
                    entry.insert(key.into(), balanced(&compact, open).to_string());
                }
            }
            for key in ["contentQueries", "viewQuery"] {
                if let Some(pos) = def
                    .find(&format!("{key}: function"))
                    .or_else(|| def.find(&format!("{key}:function")))
                {
                    let params_end = pos + def[pos..].find(')').unwrap();
                    let open = params_end + def[params_end..].find('{').unwrap();
                    entry.insert(key.into(), inline(strip(balanced(def, open))));
                }
            }
        }
    }
    for decl in dts {
        let entry = classes.entry(decl.class_name.clone()).or_default();
        for line in decl.members.lines() {
            let line = line.trim();
            let Some(rest) = line.strip_prefix("static ") else { continue };
            let member = rest.split(':').next().unwrap().trim_matches('"');
            if member == "ɵdir" || member == "ɵcmp" || member.starts_with("ngAcceptInputType_") {
                entry.insert(format!("dts:{member}"), strip(line));
            }
        }
    }
    classes
}

/// Fixtures with a name that no file of ngtsc's program declares, or that another file declares as
/// a namespace. As a variable of another script it has a value, so that there is no error for it
/// where only this file is read. What is told instead, if anything.
const DECLARED_ELSEWHERE: [(&str, Option<(&str, &str)>); 5] = [
    ("eval-unknownName", Some(("@Directive.inputs", "FOO"))),
    ("eval-unknownNameElem", Some(("@Directive.inputs", "FOO"))),
    ("shorthandRef-globalShorthandMissing", None),
    ("transform-global-projectNamespaceMember", Some(("@Input", "AmbNs"))),
    ("transform-global-member-undeclaredName_foo", Some(("@Input", "undeclaredName"))),
];

#[test]
fn decorator_metadata_matches_ngtsc() {
    let fixtures: Value = serde_json::from_str(FIXTURES).unwrap();
    let mut failures = Vec::new();
    let mut compared = 0;

    for fixture in fixtures["fixtures"].as_array().unwrap() {
        if fixture.get("skip").is_some() {
            continue;
        }
        compared += 1;
        let name = fixture["name"].as_str().unwrap();
        let source = fixture["files"]["test.ts"].as_str().unwrap();
        let allocator = Allocator::default();
        let result = transform_angular_file(
            &allocator,
            "test.ts",
            source,
            // The version the snapshot was taken with.
            Some(&TransformOptions {
                angular_version: Some(AngularVersion::new(22, 1, 7)),
                ..TransformOptions::default()
            }),
            None,
        );

        let probe = name.strip_prefix("probe: ").unwrap_or(name);
        if let Some((_, told)) = DECLARED_ELSEWHERE.iter().find(|(name, _)| *name == probe) {
            let warnings: Vec<_> =
                result.diagnostics.iter().map(|d| (d.severity, d.message.to_string())).collect();
            let told = told.map(|(subject, name)| {
                let message = format!(
                    "{subject} depends on '{name}', which is declared outside of the file."
                );
                (Severity::Warning, message)
            });
            assert_eq!(warnings, Vec::from_iter(told), "{name}");
            continue;
        }

        let expected: Vec<&str> = fixture["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| without_docs_link(d.as_str().unwrap()))
            .collect();
        let actual: Vec<String> = result
            .diagnostics
            .iter()
            .filter(|d| d.severity == Severity::Error)
            .map(|d| without_docs_link(&d.message).to_string())
            .collect();
        if actual != expected {
            failures.push(format!(
                "{name}\n  diagnostics\n    ngtsc: {expected:?}\n    oxc:   {actual:?}"
            ));
        }
        // Where each diagnostic points, when the fixture records it.
        if let Some(spans) = fixture.get("diagnosticSpans").and_then(Value::as_array) {
            let expected: Vec<Option<(usize, usize)>> = spans
                .iter()
                .map(|span| {
                    let span = span.as_array()?;
                    let offset = |i: usize| byte_offset(source, span[i].as_u64().unwrap());
                    Some((offset(0), offset(1)))
                })
                .collect();
            let actual: Vec<Option<(usize, usize)>> = result
                .diagnostics
                .iter()
                .filter(|d| d.severity == Severity::Error)
                .map(|d| {
                    let label = d.labels.first()?;
                    let (offset, len) = (label.offset() as usize, label.len() as usize);
                    Some((offset, offset + len))
                })
                .collect();
            if actual != expected {
                let text = |spans: &[Option<(usize, usize)>]| {
                    spans
                        .iter()
                        .map(|s| s.map(|(start, end)| &source[start..end]))
                        .collect::<Vec<_>>()
                };
                failures.push(format!(
                    "{name}\n  diagnostic spans\n    ngtsc: {:?}\n    oxc:   {:?}",
                    text(&expected),
                    text(&actual)
                ));
            }
        }

        // ngtsc emits nothing for a class it rejects.
        if !expected.is_empty() {
            continue;
        }
        // oxc reuses a file's existing `import * as X from '@angular/core'`
        // instead of emitting a fresh `i0` namespace; both are the same
        // binding, so compare with the alias renamed back to `i0`.
        let mut code = result.code.clone();
        for (at, _) in source.match_indices("import * as ") {
            let rest = &source[at + "import * as ".len()..];
            let end =
                rest.find(|c: char| !c.is_alphanumeric() && c != '_' && c != '$').unwrap_or(0);
            let alias = &rest[..end];
            let tail = rest[end..].trim_start();
            if !alias.is_empty()
                && (tail.starts_with("from '@angular/core'")
                    || tail.starts_with("from \"@angular/core\""))
            {
                code = code.replace(&format!("{alias}.ɵɵ"), "i0.ɵɵ");
            }
        }
        let oxc = oxc_classes(&code, &result.dts_declarations);
        for (class, members) in fixture["classes"].as_object().unwrap() {
            for (key, value) in members.as_object().unwrap() {
                // A `static ngAcceptInputType_*` the class declares itself comes
                // from TypeScript's declaration emit, not from ngtsc; oxc only
                // writes the members it generates.
                if key.starts_with("dts:ngAcceptInputType_")
                    && source.contains(&format!("static {}:", &key["dts:".len()..]))
                {
                    continue;
                }
                let expected = value.as_str().unwrap();
                let actual =
                    oxc.get(class).and_then(|m| m.get(key)).map_or("<missing>", String::as_str);
                let same = if key.starts_with("dts:") {
                    actual == expected
                } else {
                    strip_parens(actual) == strip_parens(expected)
                };
                if !same {
                    failures.push(format!(
                        "{name}\n  {class}.{key}\n    ngtsc: {expected}\n    oxc:   {actual}"
                    ));
                }
            }
        }
    }

    assert!(
        failures.is_empty(),
        "{} mismatches with ngtsc:\n\n{}",
        failures.len(),
        failures.join("\n\n")
    );
    assert_eq!(compared, 1042, "fixtures compared");
}

fn transform(source: &str) -> TransformResult {
    transform_for(source, None)
}

fn transform_for(source: &str, angular_version: Option<AngularVersion>) -> TransformResult {
    let allocator = Allocator::default();
    let options = TransformOptions { angular_version, ..TransformOptions::default() };
    transform_angular_file(&allocator, "test.ts", source, Some(&options), None)
}

/// Each error's message and the source text it points at.
fn errors(result: &TransformResult, source: &str) -> Vec<(String, String)> {
    result
        .diagnostics
        .iter()
        .filter(|d| d.severity == Severity::Error)
        .map(|d| {
            let label = d
                .labels
                .first()
                .map_or("", |l| &source[l.offset() as usize..(l.offset() + l.len()) as usize]);
            (d.message.to_string(), label.to_string())
        })
        .collect()
}

/// ngtsc reads a value imported from another file and compiles these (checked
/// with @angular/compiler-cli 22.1.7 and the export in a second file). oxc sees
/// one file, so it can't, and says so rather than guessing: a dropped alias or
/// `required` flag would compile a different binding.
#[test]
fn values_imported_from_another_module_are_reported_as_unreadable() {
    let cases = [
        ("inputs: SHARED", "SHARED", "SHARED", "inputs"),
        ("inputs: [...SHARED, 'x']", "SHARED", "[...SHARED, 'x']", "inputs"),
        ("inputs: [NAME]", "NAME", "[NAME]", "inputs"),
        ("inputs: [ns.NAME]", "NAME", "[ns.NAME]", "inputs"),
        ("inputs: [{name: 'x', alias: ALIAS}]", "ALIAS", "[{name: 'x', alias: ALIAS}]", "inputs"),
        ("inputs: [{name: 'x', required: REQ}]", "REQ", "[{name: 'x', required: REQ}]", "inputs"),
        ("inputs: SHARED.concat(['x'])", "SHARED", "SHARED.concat(['x'])", "inputs"),
        ("inputs: [`${NAME}x`]", "NAME", "[`${NAME}x`]", "inputs"),
        ("inputs: C ? ['a'] : ['b']", "C", "C ? ['a'] : ['b']", "inputs"),
        // `&&` / `||` need an import only when it decides or is the result
        // (the snapshot's `shortCircuit-*` probes are the ones that don't).
        ("inputs: [NAME || 'x']", "NAME", "[NAME || 'x']", "inputs"),
        ("inputs: ['' || NAME]", "NAME", "['' || NAME]", "inputs"),
        ("inputs: ['x' && NAME]", "NAME", "['x' && NAME]", "inputs"),
        ("inputs: 1 ? SHARED : ['x']", "SHARED", "1 ? SHARED : ['x']", "inputs"),
        ("outputs: [0 || NAME]", "NAME", "[0 || NAME]", "outputs"),
        ("inputs: mk()", "mk", "mk()", "inputs"),
        ("outputs: [...OUTS]", "OUTS", "[...OUTS]", "outputs"),
    ];
    for (meta, name, span, field) in cases {
        let source = format!(
            "import {{Directive}} from '@angular/core';
import {{SHARED, NAME, ALIAS, REQ, OUTS, C, mk}} from './shared';
import * as ns from './shared';
@Directive({{selector: '[d]', {meta}}})
export class Dir {{}}
"
        );
        let result = transform(&source);
        let message = format!(
            "@Directive.{field} depends on '{name}', which is imported from another module. \
             OXC reads the values of other files only with `resolveImportedValues`."
        );
        assert_eq!(errors(&result, &source), vec![(message, span.to_string())], "{meta}");
    }

    // A reference is all a transform needs: nothing to evaluate.
    let source = "import {Directive} from '@angular/core';
import {fn} from './shared';
@Directive({selector: '[d]', inputs: [{name: 'x', transform: fn}]})
export class Dir {}
";
    let result = transform(source);
    assert!(errors(&result, source).is_empty(), "{:?}", errors(&result, source));
    assert!(strip(&result.code).contains(r#"inputs:{x:[2,"x","x",fn]}"#), "{}", result.code);

    // A value computed from an import (`!FLAG`, a call, a member, a condition
    // or a deciding `&&` / `||`) isn't the import: ngtsc evaluates it with
    // the other file (`!FLAG` is a boolean, ngtsc 22.1.7: "must be a
    // function"; `fn || a` is `fn`), oxc can't, so it's reported, in
    // `inputs:` and in `@Input`. An import the expression only passes through
    // (`0 || fn`) is that import, as above.
    let cases = [
        ("!FLAG", "FLAG"),
        ("fn()", "fn"),
        ("fn.f", "fn"),
        ("FLAG ? a : a", "FLAG"),
        ("fn || a", "fn"),
        ("FLAG && a", "FLAG"),
    ];
    for (transform_expr, name) in cases {
        for (meta, member, subject, span) in [
            (
                format!("inputs: [{{name: 'x', transform: {transform_expr}}}]"),
                "x: any;".to_string(),
                "@Directive.inputs",
                format!("[{{name: 'x', transform: {transform_expr}}}]"),
            ),
            (
                String::new(),
                format!("@Input({{transform: {transform_expr}}}) x: any;"),
                "@Input",
                format!("{{transform: {transform_expr}}}"),
            ),
        ] {
            let source = format!(
                "import {{Directive, Input}} from '@angular/core';
import {{fn, FLAG}} from './shared';
export function a(v: string) {{ return 1; }}
@Directive({{selector: '[d]', {meta}}})
export class Dir {{
  {member}
}}
"
            );
            let message = format!(
                "{subject} depends on '{name}', which is imported from another module. \
                 OXC reads the values of other files only with `resolveImportedValues`."
            );
            assert_eq!(errors(&transform(&source), &source), vec![(message, span)], "{source}");
        }
    }
    for transform_expr in ["0 || fn", "a && fn", "1 ? fn : a"] {
        let source = format!(
            "import {{Directive, Input}} from '@angular/core';
import {{fn}} from './shared';
export function a(v: string) {{ return 1; }}
@Directive({{selector: '[d]', inputs: [{{name: 'x', transform: {transform_expr}}}]}})
export class Dir {{
  x: any;
  @Input({{transform: {transform_expr}}}) y: any;
}}
"
        );
        let result = transform(&source);
        assert!(errors(&result, &source).is_empty(), "{:?}", errors(&result, &source));
        let code = strip(&result.code);
        assert!(code.contains(r#"inputs:{x:[2,"x","x",fn],y:[2,"y","y",fn]}"#), "{code}");
    }
}

/// The same for an `@Input(...)` argument: ngtsc 22.1.7 reads these from
/// `./shared` (with `export const OPTS = {alias: 'y'}`, it compiles the input
/// as `y`). oxc can't, so it reports them instead of compiling the input
/// without its alias, `required` flag or transform.
#[test]
fn input_decorator_options_imported_from_another_module_are_reported() {
    let cases = [
        ("@Input(OPTS) x: any;", "OPTS", "OPTS"),
        ("@Input((OPTS)) x: any;", "OPTS", "(OPTS)"),
        ("@Input(NAME) x: any;", "NAME", "NAME"),
        ("@Input(ns.OPTS) x: any;", "OPTS", "ns.OPTS"),
        ("@Input({...OPTS}) x: any;", "OPTS", "{...OPTS}"),
        ("@Input({alias: 'z', ...OPTS}) x: any;", "OPTS", "{alias: 'z', ...OPTS}"),
        ("@Input(LOCAL) x: any;", "OPTS", "LOCAL"),
        ("@Input({alias: NAME}) x: any;", "NAME", "{alias: NAME}"),
        ("@Input({required: REQ}) x: any;", "REQ", "{required: REQ}"),
        ("@Input(OPTS) set x(v: any) {}", "OPTS", "OPTS"),
    ];
    for (member, name, span) in cases {
        let source = format!(
            "import {{Directive, Input}} from '@angular/core';
import {{OPTS, NAME, REQ}} from './shared';
import * as ns from './shared';
const LOCAL = OPTS;
@Directive({{selector: '[d]'}})
export class Dir {{
  {member}
}}
"
        );
        let message = format!(
            "@Input depends on '{name}', which is imported from another module. \
             OXC reads the values of other files only with `resolveImportedValues`."
        );
        assert_eq!(
            errors(&transform(&source), &source),
            vec![(message, span.to_string())],
            "{member}"
        );
    }

    // An imported transform is a reference: nothing to evaluate.
    let source = "import {Directive, Input} from '@angular/core';
import {fn} from './shared';
@Directive({selector: '[d]'})
export class Dir {
  @Input({alias: 'y', transform: fn}) x: any;
}
";
    let result = transform(source);
    assert!(errors(&result, source).is_empty(), "{:?}", errors(&result, source));
    assert!(strip(&result.code).contains(r#"inputs:{x:[2,"y","x",fn]}"#), "{}", result.code);
}

/// The same for an `@Output(...)` alias: ngtsc 22.1.7 reads it from `./shared`
/// (with `export const NAME = 'y'`, it compiles the output as `y`). oxc can't,
/// so it reports it instead of compiling the output under its property name.
#[test]
fn output_decorator_alias_imported_from_another_module_is_reported() {
    let cases = [
        ("@Output(NAME) e = new EventEmitter();", "NAME", "NAME"),
        ("@Output((NAME)) e = new EventEmitter();", "NAME", "(NAME)"),
        ("@Output(ns.NAME) e = new EventEmitter();", "NAME", "ns.NAME"),
        ("@Output(LOCAL) e = new EventEmitter();", "NAME", "LOCAL"),
        ("@Output(`${NAME}`) e = new EventEmitter();", "NAME", "`${NAME}`"),
        ("@Output(NAME) accessor e = new EventEmitter();", "NAME", "NAME"),
    ];
    for (member, name, span) in cases {
        let source = format!(
            "import {{Directive, EventEmitter, Output}} from '@angular/core';
import {{NAME}} from './shared';
import * as ns from './shared';
const LOCAL = NAME;
@Directive({{selector: '[d]'}})
export class Dir {{
  {member}
}}
"
        );
        let message = format!(
            "@Output depends on '{name}', which is imported from another module. \
             OXC reads the values of other files only with `resolveImportedValues`."
        );
        assert_eq!(
            errors(&transform(&source), &source),
            vec![(message, span.to_string())],
            "{member}"
        );
    }
}

/// The same for what `@HostBinding(...)` and `@HostListener(...)` bind, as in `host`.
#[test]
fn host_decorator_arguments_imported_from_another_module_are_reported() {
    let cases = [
        ("@HostBinding(NAME) x: any;", "@HostBinding", "NAME", "@HostBinding(NAME)"),
        (
            "@HostBinding(`attr.${NAME}`) x: any;",
            "@HostBinding",
            "NAME",
            "@HostBinding(`attr.${NAME}`)",
        ),
        ("@HostListener(NAME) x() {}", "@HostListener", "NAME", "NAME"),
        ("@HostListener('click', ARGS) x(a: any) {}", "@HostListener", "ARGS", "ARGS"),
        ("@HostListener('click', [ns.NAME]) x(a: any) {}", "@HostListener", "NAME", "[ns.NAME]"),
    ];
    for (member, subject, name, span) in cases {
        let source = format!(
            "import {{Directive, HostBinding, HostListener}} from '@angular/core';
import {{NAME, ARGS}} from './shared';
import * as ns from './shared';
@Directive({{selector: '[d]'}})
export class Dir {{
  {member}
}}
"
        );
        let message = format!(
            "{subject} depends on '{name}', which is imported from another module. \
             OXC reads the values of other files only with `resolveImportedValues`."
        );
        assert_eq!(
            errors(&transform(&source), &source),
            vec![(message, span.to_string())],
            "{member}"
        );
    }
}

/// A transform returned by a function the metadata calls is emitted where the
/// directive is compiled, outside that function. A parameter becomes the
/// argument it was passed (the snapshot's `scope-*` probes), and a reference
/// read through one the name it was first given (`booleanAttribute` for `o.t`,
/// `probe: shorthandRef-helperParamMember`); anything else that uses the
/// function's parameters would mean something else there, or nothing. ngtsc
/// 22.1.7 emits `(v) => v + name` as written (`name` is then `window.name`);
/// oxc reports these instead. (`this` and `arguments` there aren't analyzable,
/// so ngtsc rejects those itself: `scope-this`, `scope-arguments`.)
#[test]
fn transforms_using_the_parameters_of_a_called_function_are_reported() {
    let cases = [
        (
            "function make(name: string) { return [{ name, transform: (v: string) => v + name }]; }",
            "inputs: make('x')",
            "@Directive.inputs",
            "make('x')",
        ),
        (
            "function opts(n: string) { return { transform: (v: string) => v + n }; }",
            "",
            "@Input",
            "opts('a')",
        ),
        // Scoped like JavaScript: only a nested non-arrow function has its own
        // `arguments`, and a name declared in a block isn't in scope after it
        // (the snapshot's `scope-shadowed*` probes are the names that are).
        (
            "function make(name: string) { return [{ name, transform: (v: string) => arguments.length }]; }",
            "inputs: make('x')",
            "@Directive.inputs",
            "make('x')",
        ),
        (
            "function make(name: string) { return [{ name, transform: (v: string) => { { const name = v; } return name; } }]; }",
            "inputs: make('x')",
            "@Directive.inputs",
            "make('x')",
        ),
        (
            "function make(name: string) { return [{ name, transform: (v: string) => ({ [name]: v }) }]; }",
            "inputs: make('x')",
            "@Directive.inputs",
            "make('x')",
        ),
        (
            "function make(name: string) { return [{ name, transform: (v: string) => { switch (name) { case 'x': let name = v; return name; } return v; } }]; }",
            "inputs: make('x')",
            "@Directive.inputs",
            "make('x')",
        ),
        (
            "function make(name: string) { return [{ name, transform: function (v: string) { return (() => name)(); } }]; }",
            "inputs: make('x')",
            "@Directive.inputs",
            "make('x')",
        ),
        // Types are erased (the snapshot's `scope-typeOnly-*` probes), but the
        // runtime parts next to them aren't: the expression inside `x!`, `as`,
        // `satisfies` and `<T>x`, a parameter's default and a call's arguments.
        (
            "function make(name: string) { return [{ name: 'x', transform: (v: string) => name! }]; }",
            "inputs: make('x')",
            "@Directive.inputs",
            "make('x')",
        ),
        (
            "function make(name: string) { return [{ name: 'x', transform: (v: string) => name as typeof name }]; }",
            "inputs: make('x')",
            "@Directive.inputs",
            "make('x')",
        ),
        (
            "function make(name: string) { return [{ name: 'x', transform: (v: string) => name satisfies string }]; }",
            "inputs: make('x')",
            "@Directive.inputs",
            "make('x')",
        ),
        (
            "function make(name: string) { return [{ name: 'x', transform: (v: string) => <typeof name>name }]; }",
            "inputs: make('x')",
            "@Directive.inputs",
            "make('x')",
        ),
        (
            "function make(name: string) { return [{ name: 'x', transform: (v: string, d: typeof name = name) => v }]; }",
            "inputs: make('x')",
            "@Directive.inputs",
            "make('x')",
        ),
        (
            "function id<T>(v: T) { return v; }
function make(name: string) { return [{ name: 'x', transform: (v: string) => id<typeof name>(name) }]; }",
            "inputs: make('x')",
            "@Directive.inputs",
            "make('x')",
        ),
    ];
    for (helper, meta, subject, span) in cases {
        let member = if meta.is_empty() { "@Input(opts('a')) x: any;" } else { "x: any;" };
        let source = format!(
            "import {{Directive, Input, booleanAttribute}} from '@angular/core';
{helper}
@Directive({{selector: '[d]', {meta}}})
export class Dir {{ {member} }}
"
        );
        let result = transform(&source);
        let message = format!(
            "{subject}: the transform of \"x\" uses a parameter of the function it's \
             written in. OXC can't emit it outside that function."
        );
        assert_eq!(errors(&result, &source), vec![(message, span.to_string())], "{helper}");
    }
}

/// A value ngtsc reads through `typeof NS.X` is written in the namespace, so a
/// transform in it that uses the namespace's declarations means nothing where
/// the directive is compiled. ngtsc 22.1.7 emits these as written (`fn`,
/// `(v) => P`), which throws a ReferenceError when the module loads; oxc
/// reports them. The snapshot's `r6-ns-*` probes cover the values it reads.
#[test]
fn transforms_using_a_namespace_s_declarations_are_reported() {
    let cases = [
        (
            "namespace NS { export function fn(v: string) { return 1; } export const INPUTS = [{ name: 'x', transform: fn }]; }",
            "typeof NS.INPUTS",
            "X",
            "NS",
        ),
        (
            "namespace NS { const P = 1; export const INPUTS = [{ name: 'x', transform: (v: string) => P }]; }",
            "typeof NS.INPUTS",
            "X",
            "NS",
        ),
        (
            "namespace NS { const P = 1; export namespace Inner { export const INPUTS = [{ name: 'x', transform: (v: string) => P }]; } }",
            "typeof NS.Inner.INPUTS",
            "X",
            "NS.Inner",
        ),
        (
            "namespace NS { const P = 1; export function make() { return [{ name: 'x', transform: (v: string) => P }]; } }",
            "typeof NS.make",
            "X()",
            "NS",
        ),
    ];
    for (namespace, ty, inputs, name) in cases {
        let source = format!(
            "import {{Directive}} from '@angular/core';
{namespace}
declare const X: {ty};
@Directive({{selector: '[d]', inputs: {inputs}}})
export class Dir {{ x: any; }}
"
        );
        let result = transform(&source);
        let message = format!(
            "@Directive.inputs: the transform of \"x\" uses a declaration of namespace {name}, \
             which isn't in scope outside it. OXC can't emit it there."
        );
        assert_eq!(errors(&result, &source), vec![(message, inputs.to_string())], "{namespace}");
    }

    // Names that resolve at the top level are emitted: the transform's own
    // parameters, a top-level function and an import.
    let source = "import {Directive, booleanAttribute} from '@angular/core';
function top(v: string) { return 1; }
namespace NS {
  export const INPUTS = [
    { name: 'a', transform: (v: string) => v.length },
    { name: 'b', transform: top },
    { name: 'c', transform: booleanAttribute },
  ];
}
declare const X: typeof NS.INPUTS;
@Directive({selector: '[d]', inputs: X})
export class Dir { a: any; b: any; c: any; }
";
    let result = transform(source);
    assert!(errors(&result, source).is_empty(), "{:?}", errors(&result, source));
    assert!(
        strip(&result.code).contains(
            r#"inputs:{a:[2,"a","a",(v)=>v.length],b:[2,"b","b",top],c:[2,"c","c",booleanAttribute]}"#
        ),
        "{}",
        result.code
    );
}

/// ngtsc reports a signal input or output also listed in `inputs:` /
/// `outputs:` only for Angular's own `input()`, `model()`, `output()` and
/// `outputFromObservable()`: imported from their module by name (under any
/// alias) or through a namespace import. ngtsc 22.1.7 compiles these without
/// an error, since `input` here isn't Angular's. The snapshot's
/// `initializerApi-*` probes cover the ones ngtsc rejects, and the outputs.
///
/// Such a member is a plain property, so `value` is the metadata's plain input
/// (the snapshot's `signal-*Listed` probes compare the same with ngtsc).
#[test]
fn only_angular_initializer_apis_collide_with_metadata() {
    let cases = [
        ("import * as local from './other';", "local.input()"),
        ("import {input} from './other';", "input()"),
        ("import {input} from './other';", "input.required()"),
        ("import {model} from './other';", "model()"),
    ];
    for (import, initializer) in cases {
        let source = format!(
            "import {{Directive}} from '@angular/core';
{import}
@Directive({{selector: '[d]', inputs: ['value']}})
export class Dir {{ value = {initializer}; }}
"
        );
        let result = transform(&source);
        assert_eq!(errors(&result, &source), vec![], "{import} {initializer}");
        let code = strip(&result.code);
        assert!(code.contains(r#"inputs:{value:"value"}"#), "{import} {initializer}\n{code}");
    }
}

/// The same for a signal query also declared in `queries:`: ngtsc 22.1.7
/// reports it only for Angular's `viewChild()`, `contentChild()`, ... (the
/// snapshot's `initializerApi-viewChild*` probes), and compiles these, whose
/// functions aren't Angular's: the member is a plain property, and only the
/// decorator's query is compiled.
#[test]
fn only_angular_signal_queries_collide_with_decorator_queries() {
    let cases = [
        ("import {viewChild} from './other';", "viewChild('x')", "ViewChild"),
        ("import * as other from './other';", "other.viewChild('x')", "ViewChild"),
        (
            "function contentChild(x: string): any { return null; }",
            "contentChild('x')",
            "ContentChild",
        ),
    ];
    for (declaration, initializer, query) in cases {
        let source = format!(
            "import {{Directive, {query}}} from '@angular/core';
{declaration}
@Directive({{selector: '[d]', queries: {{foo: new {query}('x')}}}})
export class Dir {{ foo = {initializer}; }}
"
        );
        let result = transform(&source);
        assert_eq!(errors(&result, &source), vec![], "{declaration} {initializer}");
        assert!(
            !result.code.contains("QuerySignal"),
            "{declaration} {initializer}\n{}",
            result.code
        );
    }
}

/// Inputs ngtsc can't compile either (it overflows its stack on the recursive
/// ones and on a chain of 3000 consts) must not overflow oxc's stack or hang.
#[test]
fn evaluation_is_bounded() {
    let header = "import {Directive} from '@angular/core';\n";
    let class = |inputs: &str| {
        format!("@Directive({{selector: '[d]', inputs: {inputs}}})\nexport class Dir {{}}\n")
    };
    let chain = |n: usize, link: &dyn Fn(usize) -> String| {
        let mut source = format!("{header}const X0 = ['a'];\n");
        for i in 1..n {
            source += &format!("const X{i} = {};\n", link(i - 1));
        }
        source + &class(&format!("X{}", n - 1))
    };
    let overflow = "RangeError: Maximum call stack size exceeded";
    let cases = [
        // Long chains are evaluated one link at a time.
        (chain(3000, &|prev| format!("X{prev}")), None),
        (chain(3000, &|prev| format!("[...X{prev}]")), None),
        (
            format!(
                "{header}{}const X3000 = ['a'];\n{}",
                (0..3000).map(|i| format!("const X{i} = [...X{}];\n", i + 1)).collect::<String>(),
                class("X0")
            ),
            None,
        ),
        // ... also in a namespace, read through `typeof`.
        (
            format!(
                "{header}namespace NS {{\nconst X0 = ['a'];\n{}export const Y = X2999;\n}}\ndeclare const Z: typeof NS.Y;\n{}",
                (1..3000).map(|i| format!("const X{i} = [...X{}];\n", i - 1)).collect::<String>(),
                class("Z")
            ),
            None,
        ),
        // Cycles and recursion.
        (format!("{header}const A: any = B;\nconst B: any = A;\n{}", class("A")), Some(overflow)),
        (format!("{header}function f(): any {{ return f(); }}\n{}", class("f()")), Some(overflow)),
        (
            format!(
                "{header}function f(x: any): any {{ return x ? f(x) : f(x); }}\n{}",
                class("f(1)")
            ),
            Some(overflow),
        ),
        (format!("{header}class U {{ static a: any = U.a; }}\n{}", class("U.a")), Some(overflow)),
        (format!("{header}enum E {{ A = E.A }}\n{}", class("[`${E.A}`]")), None),
        // ... also where a spread argument's elements were written.
        (
            format!(
                "{header}const A: any[] = [...A];\nfunction f(...a: any[]) {{ return a; }}\n{}",
                class("f(...A)")
            ),
            None,
        ),
        // Exponential growth.
        (
            format!(
                "{header}const A0 = ['a'];\n{}{}",
                (1..64)
                    .map(|i| format!("const A{i} = [...A{0}, ...A{0}];\n", i - 1))
                    .collect::<String>(),
                class("A63")
            ),
            None,
        ),
        (
            format!(
                "{header}const A0 = ['a'];\n{}function f(...a: any[]) {{ return a; }}\n{}",
                (1..64)
                    .map(|i| format!("const A{i} = [...A{0}, ...A{0}];\n", i - 1))
                    .collect::<String>(),
                class("f(...A63)")
            ),
            None,
        ),
        (
            format!(
                "{header}function f(n: number): any {{ return n > 0 ? [...f(n - 1), ...f(n - 1)] : ['a']; }}\n{}",
                class("f(64)")
            ),
            None,
        ),
    ];
    for (source, expected) in cases {
        let result = transform(&source);
        let messages: Vec<String> = errors(&result, &source).into_iter().map(|e| e.0).collect();
        match expected {
            Some(expected) => assert_eq!(messages, vec![expected.to_string()]),
            // Anything but a crash (a dynamic element is reported, not compiled).
            None => assert!(messages.len() <= 1, "{messages:?}"),
        }
    }

    // What is too large to be written has no error, but isn't left out silently.
    let list: String =
        (1..64).map(|i| format!("const A{i} = [...A{0}, ...A{0}];\n", i - 1)).collect();
    let result = transform(&format!("{header}const A0 = ['a'];\n{list}{}", class("A63")));
    let [warning] = &result.diagnostics[..] else { panic!("{:?}", result.diagnostics) };
    assert_eq!(warning.severity, Severity::Warning);
    assert_eq!(warning.message, "@Directive.inputs has a value that OXC can't evaluate.");
}

/// ngtsc emits the method's bare name for `transform: Utils.coerce` (a static
/// method), which here would silently bind the unrelated top-level `coerce`.
/// oxc keeps the expression as written.
#[test]
fn static_method_transform_is_not_confused_with_a_same_named_function() {
    let source = "import {Directive, Input} from '@angular/core';
export function coerce(v: string) { return 1; }
class Utils { static coerce(v: boolean) { return 2; } }
@Directive({selector: '[d]'})
export class Dir { @Input({transform: Utils.coerce}) x: any; }";
    let result = transform(source);
    let code = strip(&result.code);
    assert!(code.contains(r#"inputs:{x:[2,"x","x",Utils.coerce]}"#), "{code}");
    let dts = &result.dts_declarations[0].members;
    assert!(dts.contains("static ngAcceptInputType_x: boolean;"), "{dts}");
}

/// A transform read through a namespace import (`core.booleanAttribute`):
/// before 22.3.2 ngtsc reports that it can't reference it, at the declaration
/// in @angular/core's `.d.ts`, which the snapshot can't record (see
/// `probe: eval-nsImportMember`). oxc reports it on the expression.
///
/// Since 22.3.2 `ns.f` itself is a name for it, wherever in the file it is
/// written. `f['x']` and a member of a variable that holds the module aren't,
/// but a variable that holds the function is one in every version.
#[test]
fn namespace_imported_transform_is_referenced_by_its_expression() {
    let error = |at: &str| {
        let message = "Input transform function could not be referenced \
                       Value is a reference to 'booleanAttribute'.";
        vec![(message.to_string(), at.to_string())]
    };
    for (before, transform, compiled, old, new) in [
        ("", "core.booleanAttribute", "core.booleanAttribute", true, false),
        ("", "core['booleanAttribute']", "", true, true),
        ("const o = { f: core.booleanAttribute };", "o.f", "o.f", true, false),
        ("const n = core;", "n.booleanAttribute", "", true, true),
        ("const t = core.booleanAttribute;", "t", "t", false, false),
        ("const n = core, t = n['booleanAttribute'];", "t", "t", false, false),
    ] {
        let source = format!(
            "import {{Directive, Input}} from '@angular/core';
import * as core from '@angular/core';
{before}
@Directive({{selector: '[d]'}})
export class Dir {{ @Input({{transform: {transform}}}) v: any; }}
"
        );
        for (version, fails) in [
            (Some(AngularVersion::new(22, 2, 0)), old),
            (Some(AngularVersion::new(22, 3, 2)), new),
            (None, new),
        ] {
            let result = transform_for(&source, version);
            if fails {
                assert_eq!(errors(&result, &source), error(transform), "{version:?} {source}");
            } else {
                assert_eq!(errors(&result, &source), vec![], "{version:?} {source}");
                let inputs = format!(r#"inputs:{{v:[2,"v","v",{compiled}]}}"#);
                assert!(strip(&result.code).contains(&inputs), "{}", result.code);
            }
        }
    }
}

/// A transform declared in another file (an import, a namespace member or a
/// global from TypeScript's lib, like `Intl` or the DOM's `atob`): ngtsc
/// 22.1.7 reports these at that declaration, which the snapshot can't record
/// (the fixtures below are skipped for that reason, with the diagnostics ngtsc
/// reported). oxc reports the same message on the expression.
#[test]
fn transform_declared_in_another_file_is_reported_on_the_expression() {
    let fixtures: Value = serde_json::from_str(FIXTURES).unwrap();
    let cases = [
        ("probe: transform-clashImported", "booleanAttribute"),
        ("probe: transform-clashImportedMeta", "booleanAttribute"),
        ("probe: transform-clashGlobal", "parseInt"),
        ("probe: transform-globalNumber", "Number"),
        ("probe: transform-globalNumberClash", "Number"),
        ("probe: transform-globalString", "String"),
        ("probe: transform-nsClash", "u.toNum"),
        ("probe: transform-global-Intl", "Intl"),
        ("probe: transform-global-Reflect", "Reflect"),
        ("probe: transform-global-clashAtob", "atob"),
    ];
    for (name, expression) in cases {
        let fixture = fixtures["fixtures"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["name"] == name)
            .unwrap_or_else(|| panic!("{name}"));
        let source = fixture["files"]["test.ts"].as_str().unwrap();
        let expected: Vec<(String, String)> = fixture["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .map(|d| (d.as_str().unwrap().to_string(), expression.to_string()))
            .collect();
        assert_eq!(errors(&transform(source), source), expected, "{name}");
    }
}

/// A name the file declares as a namespace or an `import x = ...` alias isn't
/// a global declared elsewhere, so it isn't assumed to be a function the way
/// `atob` is: it's resolved like ngtsc 22.1.7 does. `transform: U` is a
/// reference to the namespace (at its declaration), and `transform: f` is the
/// function the alias names, emitted by the alias's name. The snapshot's
/// `r6-nsval-*` and `r6-alias-*` probes cover more forms.
#[test]
fn file_namespaces_and_aliases_are_not_assumed_to_be_global_functions() {
    let namespace = "namespace U { export function f(v: string) { return 1; } }";
    let source = |pre: &str, expr: &str| {
        format!(
            "import {{Directive, Input}} from '@angular/core';\n{pre}\n\
             @Directive({{selector: '[d]'}})\n\
             export class Dir {{\n  @Input({{transform: {expr}}}) x: any;\n}}\n"
        )
    };

    let with_namespace = source(namespace, "U");
    assert_eq!(
        errors(&transform(&with_namespace), &with_namespace),
        vec![(
            "Input transform must be a function Value is a reference to 'U'.".to_string(),
            namespace.to_string()
        )]
    );

    let with_alias = source(&format!("{namespace}\nimport f = U.f;"), "f");
    let result = transform(&with_alias);
    assert_eq!(errors(&result, &with_alias), vec![]);
    assert!(strip(&result.code).contains(r#"inputs:{x:[2,"x","x",f]}"#), "{}", result.code);
}

/// `import A = B` stands for the enum `B`, and for the class `B` when a
/// namespace has its name, however many aliases lead there. ngtsc 22.3.4
/// reads their members like those of `B`.
#[test]
fn import_equals_aliases_of_enums_and_classes_are_read() {
    let source = "import {Directive} from '@angular/core';
enum E { A = 'a' }
class K { static s = 'k'; }
namespace K { export const z = 'z'; }
import E2 = E;
import E3 = E2;
import K2 = K;
namespace N { export import E4 = E3; export import K3 = K2; }
import K4 = N.K3;
@Directive({selector: `[${E2.A}-${E3.A}-${K2.s}-${K4.s}]`})
export class Dir {}
";
    let result = transform(source);
    assert_eq!(errors(&result, source), vec![]);
    assert!(strip(&result.code).contains(r#"selectors:[["","a-a-k-k",""]]"#), "{}", result.code);
}

/// A shorthand `{ transform }` naming a global is assumed to be a function, like
/// `transform: atob`: with `declare function transform(value: string): number;`
/// in another file, ngtsc 19.2.17, 20.3.0, 21.2.0 and 22.3.4 compile it to
/// `[2, "x", "x", transform]`. When nothing declares it, they have an error.
#[test]
fn shorthand_transform_naming_a_global_is_taken_for_a_function() {
    let source = "import {Directive} from '@angular/core';
@Directive({selector: '[d]', inputs: [{name: 'x', transform}]})
export class Dir {
  x!: any;
}
";
    let result = transform(source);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let code = strip(&result.code);
    assert!(code.contains(r#"inputs:{x:[2,"x","x",transform]}"#), "{code}");
}

/// A global declared outside the file (`atob`, from a lib or `.d.ts`) is a reference in ngtsc's
/// evaluator, so ngtsc 22.1.7 compiles `transform: atob` to `atob`, and `window ? atob : btoa` too.
/// A name of another script can have a value: with `declare const DEBUG: false` it is `false`,
/// which one file can't tell. Nothing that is computed from it (`DEBUG ? atob : btoa`) is known
/// then, and there is a warning.
#[test]
fn what_is_computed_from_a_global_is_unknown() {
    let compile = |input: &str| {
        let source = format!(
            "import {{Directive, Input}} from '@angular/core';
const no = false;
const yes = true;
@Directive({{selector: '[d]'}})
export class Dir {{
  @Input({{transform: {input}}}) x: any;
}}
@Directive({{selector: '[e]', inputs: [{{name: 'x', transform: {input}}}]}})
export class E {{}}
"
        );
        let result = transform(&source);
        let found = result.diagnostics.iter().map(|d| (d.severity, d.message.to_string()));
        (found.collect::<Vec<_>>(), strip(&result.code))
    };
    // `undefined` isn't a global, and a declared const evaluates as itself.
    for (input, written) in [
        ("atob", "atob"),
        ("window ? atob : btoa", "atob"),
        ("document ? btoa : atob", "btoa"),
        ("undefined ? atob : btoa", "btoa"),
        ("no ? atob : btoa", "btoa"),
        ("yes ? unknownGlobal : btoa", "unknownGlobal"),
    ] {
        let (found, code) = compile(input);
        assert!(found.is_empty(), "{input}: {found:?}");
        let inputs = format!(r#"inputs:{{x:[2,"x","x",{written}]}}"#);
        assert_eq!(code.matches(&inputs).count(), 2, "{input}\n{code}");
    }
    for (input, global) in [
        ("DEBUG ? atob : btoa", "DEBUG"),
        ("!DEBUG ? atob : btoa", "DEBUG"),
        ("DEBUG || btoa", "DEBUG"),
        ("DEBUG && atob", "DEBUG"),
        ("DEBUG.value ? atob : btoa", "DEBUG"),
        ("DEBUG.atob", "DEBUG"),
    ] {
        let (found, code) = compile(input);
        let expected = ["@Input", "@Directive.inputs"].map(|field| {
            let message =
                format!("{field} depends on '{global}', which is declared outside of the file.");
            (Severity::Warning, message)
        });
        assert_eq!(found, expected, "{input}");
        assert_eq!(code.matches(r#"inputs:{x:"x"}"#).count(), 2, "{input}\n{code}");
    }
    // ngtsc doesn't evaluate `??`, whatever its operands are, and reads no member of `window`.
    for input in ["DEBUG ?? atob", "window.location ? atob : btoa"] {
        let (found, _) = compile(input);
        let message =
            "Input transform must be a function Value could not be determined statically.";
        assert_eq!(found, vec![(Severity::Error, message.to_string()); 2], "{input}");
    }
}

/// ngtsc checks an overloaded static method's first declaration, not its
/// implementation (checked with @angular/compiler-cli 22.1.7, which compiles
/// this; the snapshot can't hold it because ngtsc emits the method's bare name,
/// see `static_method_transform_is_not_confused_with_a_same_named_function`).
#[test]
fn overloaded_static_method_transform_is_checked_at_its_first_declaration() {
    let source = "import {Directive, Input} from '@angular/core';
interface Foo {}
class U { static c(v: string): number; static c(v: string | Foo) { return 1; } }
@Directive({selector: '[d]'})
export class Dir { @Input({transform: U.c}) x!: number; }
";
    let result = transform(source);
    assert_eq!(errors(&result, source), vec![]);
    let code = strip(&result.code);
    assert!(code.contains(r#"inputs:{x:[2,"x","x",U.c]}"#), "{code}");
}

/// Member decorators through a namespace import are Angular's only when the
/// namespace imports `@angular/core` (ngtsc 22.1.7 compiles the query, host
/// binding and listener below for `core`, and none of them for `foreign`).
/// The snapshot compares the inputs and outputs of both
/// (`probe: transform-coreNamespaceMembers` and
/// `probe: transform-foreignNamespaceMembers`).
#[test]
fn namespaced_member_decorators_need_an_angular_core_namespace() {
    let members = "
export class Cmp {
  @NS.ViewChild('ref') ref: any;
  @NS.HostBinding('class.a') a = true;
  @NS.HostListener('click') onClick() {}
}
";
    let core = "import * as NS from '@angular/core';
@NS.Component({selector: 'c', template: '<div #ref></div>'})";
    let foreign = "import {Component} from '@angular/core';
import * as NS from 'foreign-decorators';
@Component({selector: 'c', template: '<div #ref></div>'})";
    let core_directive = "import * as NS from '@angular/core';
@NS.Directive({selector: '[d]'})";
    let foreign_directive = "import {Directive} from '@angular/core';
import * as NS from 'foreign-decorators';
@Directive({selector: '[d]'})";
    for (header, compiled) in
        [(core, true), (foreign, false), (core_directive, true), (foreign_directive, false)]
    {
        let code = transform(&format!("{header}{members}")).code;
        for part in ["viewQuery", "ɵɵclassProp(\"a\"", "ɵɵlistener(\"click\""] {
            assert_eq!(code.contains(part), compiled, "{part} in\n{code}");
        }
    }
}

/// `resolved_imports` points an imported name at the file that declares it
/// (past a barrel). It doesn't change which module the import is from, so
/// `@core.Input()` through `import * as core from '@angular/core'` is still
/// Angular's when `core` is mapped.
#[test]
fn namespaced_member_decorators_ignore_resolved_import_paths() {
    let source = "import {Component} from '@angular/core';
import * as core from '@angular/core';
@Component({selector: 'c', template: ''})
export class Cmp {
  @core.Input() x: any;
  @core.Output() y: any;
}
";
    let options = TransformOptions {
        resolved_imports: Some(HashMap::from([(
            "core".to_string(),
            "../node_modules/@angular/core/fesm2022/core.mjs".to_string(),
        )])),
        ..TransformOptions::default()
    };
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "test.ts", source, Some(&options), None);
    let code = strip(&result.code);
    assert!(code.contains(r#"inputs:{x:"x"}"#), "{}", result.code);
    assert!(code.contains(r#"outputs:{y:"y"}"#), "{}", result.code);
}

/// The same through the extraction API (what the NAPI
/// `extractComponentMetadataSync` reports): given the file, `@NS.Input()` and
/// friends count only for a namespace import of `@angular/core`; without it,
/// none do.
#[test]
fn namespaced_member_decorators_through_the_extraction_api() {
    use oxc_angular_compiler::{
        collect_string_consts, extract_class_queries, extract_input_metadata,
        extract_input_metadata_in, extract_output_metadata_in,
    };
    use oxc_ast::ast::{Declaration, Statement};
    let members = "
export class Cmp {
  @NS.Input() value!: string;
  @NS.Output() changed: any;
  @NS.ViewChild('ref') ref: any;
}
";
    for (module, extracted) in [("@angular/core", 1), ("foreign-decorators", 0)] {
        let source = format!("import * as NS from '{module}';\n{members}");
        let allocator = Allocator::default();
        let program = oxc_parser::Parser::new(&allocator, &source, oxc_span::SourceType::ts())
            .parse()
            .program;
        let program = allocator.alloc(program);
        let class = program
            .body
            .iter()
            .find_map(|stmt| match stmt {
                Statement::ExportDeclaration(export) => match &export.declaration {
                    Declaration::ClassDeclaration(class) => Some(class.as_ref()),
                    _ => None,
                },
                _ => None,
            })
            .unwrap();
        let consts = collect_string_consts(&allocator, program);
        let inputs = extract_input_metadata_in(&allocator, class, Some(&source), Some(&consts));
        let outputs = extract_output_metadata_in(&allocator, class, Some(&consts));
        let (view, _) = extract_class_queries(&allocator, class, Some(&source), &consts);
        assert_eq!((inputs.len(), outputs.len(), view.len()), (extracted, extracted, extracted));
        // Without the file's imports no namespace is known to be Angular's.
        assert!(extract_input_metadata(&allocator, class, Some(&source)).is_empty());
    }
}

/// Query values imported from another file: ngtsc 22.1.7 reads the file
/// and compiles all of these (`probe: queries-imported*`, with
/// `export const FLAG = true; export const SELS = ['a', 'b']; export const SEL
/// = 'b';` in `./flags`). oxc can't, and says so rather than reporting
/// ngtsc's wrong-type error for a value it hasn't read.
#[test]
fn imported_query_values_are_reported_as_unreadable() {
    let cases = [
        (
            "new ContentChildren('el', {descendants: FLAG})",
            "@ContentChildren options.descendants",
            "FLAG",
            "FLAG",
        ),
        ("new ViewChild('el', {static: FLAG})", "@ViewChild options.static", "FLAG", "'el'"),
        (
            "new ContentChildren('el', {emitDistinctChangesOnly: FLAG})",
            "@ContentChildren options.emitDistinctChangesOnly",
            "FLAG",
            "FLAG",
        ),
        (
            "new ContentChildren('el', {descendants: flags.FLAG})",
            "@ContentChildren options.descendants",
            "FLAG",
            "flags.FLAG",
        ),
        ("new ViewChild([...SELS])", "@ViewChild predicate", "SELS", "[...SELS]"),
        ("new ViewChild(['a', SEL])", "@ViewChild predicate", "SEL", "['a', SEL]"),
        ("new ViewChild(['a', flags.SEL])", "@ViewChild predicate", "SEL", "['a', flags.SEL]"),
    ];
    for (query, subject, name, span) in cases {
        let source = format!(
            "import {{Component, ViewChild, ContentChildren}} from '@angular/core';
import {{FLAG, SELS, SEL}} from './flags';
import * as flags from './flags';
@Component({{selector: 'c', template: '', queries: {{el: {query}}}}})
export class Cmp {{
  el: any;
}}
"
        );
        let message = format!(
            "{subject} depends on '{name}', which is imported from another module. \
             OXC reads the values of other files only with `resolveImportedValues`."
        );
        assert_eq!(
            errors(&transform(&source), &source),
            vec![(message, span.to_string())],
            "{query}"
        );
    }

    // The same options on member decorators, read by the same code as ngtsc
    // does (`probe: queries-member-*`; ngtsc 22.1.7 compiles these with
    // `export const FLAG = false` in the other file).
    let cases = [
        (
            "@ViewChildren('el', {emitDistinctChangesOnly: FLAG})",
            "@ViewChildren options.emitDistinctChangesOnly",
            "FLAG",
        ),
        (
            "@ContentChildren('el', {descendants: flags.FLAG})",
            "@ContentChildren options.descendants",
            "flags.FLAG",
        ),
        ("@ViewChild('el', {static: FLAG})", "@ViewChild options.static", "'el'"),
        ("@ContentChild(['a', SEL])", "@ContentChild predicate", "['a', SEL]"),
    ];
    for (decorator, subject, span) in cases {
        let source = format!(
            "import {{Component, ViewChild, ViewChildren, ContentChild, ContentChildren}} from '@angular/core';
import {{FLAG, SEL}} from './flags';
import * as flags from './flags';
@Component({{selector: 'c', template: ''}})
export class Cmp {{
  {decorator} el: any;
}}
"
        );
        let name = if subject.ends_with("predicate") { "SEL" } else { "FLAG" };
        let message = format!(
            "{subject} depends on '{name}', which is imported from another module. \
             OXC reads the values of other files only with `resolveImportedValues`."
        );
        assert_eq!(
            errors(&transform(&source), &source),
            vec![(message, span.to_string())],
            "{decorator}"
        );
    }
}

/// Like ngtsc, a member decorator is Angular's only when it's imported from
/// `@angular/core`, under any alias or through a namespace import. Only those
/// are compiled (the snapshot's `memberDecorator-*` probes), removed from the
/// class and listed in `setClassMetadata`. Another module's `@Input` is left on
/// the class and its options aren't checked, as ngtsc 22.1.7 does. Such
/// foreign-decorated members still get a `propDecorators` entry — with an
/// empty array, since none of their decorators are Angular's (issue #511).
#[test]
fn only_angular_member_decorators_are_compiled_and_removed() {
    let source = "import {Directive, Input as In} from '@angular/core';
import * as core from '@angular/core';
import {Input, HostListener} from './other';
@Directive({selector: '[d]'})
export class Dir {
  @In() a: any;
  @core.Output() b: any;
  @Input({transform: 5}) c: any;
  @HostListener('click') d() {}
}
";
    let result = transform(source);
    assert!(errors(&result, source).is_empty(), "{:?}", errors(&result, source));
    let code = strip(&result.code);
    assert!(!code.contains("@In()") && !code.contains("@core.Output()"), "{}", result.code);
    assert!(code.contains("@Input({transform:5})c:any;"), "{}", result.code);
    assert!(code.contains("@HostListener('click')d(){}"), "{}", result.code);
    assert!(code.contains(r#"inputs:{a:"a"},outputs:{b:"b"}}"#), "{}", result.code);
    assert!(code.contains("{a:[{type:In}],b:[{type:core.Output}],c:[],d:[]}"), "{}", result.code);
}

/// A query predicate that isn't statically evaluable is emitted as written
/// (ngtsc's `WrappedNodeExpr`, github issue #516): `extractQueryMetadata`
/// wraps `Reference`/`DynamicValue` predicates and the signal queries'
/// `parseLocator` wraps any non-string locator. A class expression is such a
/// value, so `@ViewChild(class Foo {})` is `ɵɵviewQuery(class Foo {}, 5)`,
/// not "predicate cannot be interpreted".
#[test]
fn unevaluated_query_predicates_are_emitted_as_written() {
    // Member decorator and `queries:` metadata.
    let source = "import {Component, ViewChild} from '@angular/core';
@Component({selector: 'c', template: '', queries: {q2: new ViewChild(class Bar {})}})
export class C {
  @ViewChild(class Foo {}) q1: any;
  q2: any;
}
";
    let result = transform(source);
    assert!(errors(&result, source).is_empty(), "{:?}", errors(&result, source));
    let code = strip(&result.code);
    // Member queries precede `queries:` ones in one chained `ɵɵviewQuery`.
    assert!(code.contains("ɵɵviewQuery(classFoo{},5)(classBar{},5)"), "{}", result.code);

    // Signal query locator (upstream `parseLocator` wraps non-strings as written).
    let source = "import {Component, viewChild} from '@angular/core';
@Component({selector: 'c', template: ''})
export class C {
  q = viewChild(class Foo {});
}
";
    let result = transform(source);
    assert!(errors(&result, source).is_empty(), "{:?}", errors(&result, source));
    assert!(strip(&result.code).contains("ɵɵviewQuerySignal(ctx.q,classFoo{}"), "{}", result.code);
}

/// The predicates ngtsc rejects are still rejected: anything that is neither
/// a string, a string array, nor a reference/dynamic value it can emit
/// verbatim (a number, an object literal, a non-string array member, ...).
#[test]
fn uninterpretable_query_predicates_are_still_errors() {
    let cases = [
        ("@ViewChild(42) q: any;", "q", "42"),
        ("@ViewChild({}) q: any;", "q", "{}"),
        ("@ViewChild(true) q: any;", "q", "true"),
        ("@ViewChild(null) q: any;", "q", "null"),
    ];
    for (member, _, predicate) in cases {
        let source = format!(
            "import {{Component, ViewChild}} from '@angular/core';
@Component({{selector: 'c', template: ''}})
export class C {{
  {member}
}}
"
        );
        let message = match predicate {
            "{}" => "@ViewChild predicate cannot be interpreted Value is of type '{}'.",
            "null" => "@ViewChild predicate cannot be interpreted Value is of type 'null'.",
            "true" => "@ViewChild predicate cannot be interpreted Value is of type 'boolean'.",
            _ => "@ViewChild predicate cannot be interpreted Value is of type 'number'.",
        };
        assert_eq!(
            errors(&transform(&source), &source),
            vec![(message.to_string(), predicate.to_string())],
            "{member}"
        );
    }

    // The options argument is still checked literally (NG1001), even when it
    // names a same-file const: ngtsc requires an object literal node.
    let source = "import {Component, ViewChild} from '@angular/core';
const OPTS = {static: true};
@Component({selector: 'c', template: ''})
export class C {
  @ViewChild('a', OPTS) q: any;
}
";
    assert_eq!(
        errors(&transform(source), source),
        vec![(
            "@ViewChild options must be an object literal. \
             Find more at https://angular.dev/errors/NG1001"
                .to_string(),
            "OPTS".to_string()
        )]
    );
}

/// ngtsc reads `read`, `descendants`, `emitDistinctChangesOnly` and `static`, in this order, and
/// stops at the first error.
#[test]
fn the_options_of_a_query_are_read_in_the_order_of_ngtsc() {
    let source = "import { ContentChild, Directive } from '@angular/core';
const n: any = 1;
@Directive({ selector: 'a' }) export class A {
  @ContentChild('x', { static: n, read: Object, descendants: n }) x: any;
}
";
    let errors = errors(&transform(source), source);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert!(
        errors[0].0.starts_with("@ContentChild options.descendants must be a boolean"),
        "{errors:?}"
    );
}

/// Angular 20 keeps a class of which it can't read the template (since 20.0.0-next.2) or the
/// schemas (since 20.0.0-rc.1). Before, there was nothing else about the class, and others had none
/// to use. The messages were recorded from ngc 19.2.25 and 20.3.36.
#[test]
fn errors_of_templates_and_schemas_were_fatal_before_angular_20() {
    let source = "import { Component, NgModule } from '@angular/core';
const n: any = 1;
const s: any = 's';
@Component({ selector: 'a', template: n, imports: [s] }) export class Template {}
@Component({ selector: 'b', template: '', imports: [Template] }) export class UsesTemplate {}
@NgModule({ schemas: n, bootstrap: [Template] }) export class Schemas {}
@NgModule({ imports: [Schemas] }) export class UsesSchemas {}
";
    let messages = |version: &str| -> Vec<String> {
        errors(&transform_for(source, AngularVersion::parse(version)), source)
            .into_iter()
            .map(|(message, _)| {
                message.split(" Value is of type").next().unwrap_or_default().to_string()
            })
            .collect()
    };
    assert_eq!(
        messages("19.2.25"),
        [
            "template must be a string",
            "Component imports must be standalone components, directives, pipes, or must be \
             NgModules.",
            "NgModule.schemas must be an array",
            "'Schemas' does not appear to be an NgModule class.",
        ]
    );
    assert_eq!(
        messages("20.3.36"),
        [
            "'imports' must be an array of components, directives, pipes, or NgModules.",
            "template must be a string",
            "The `Template` class is a standalone component, which can not be used in the \
             `@NgModule.bootstrap` array. Use the `bootstrapApplication` function for \
             bootstrap instead.",
            "NgModule.schemas must be an array",
        ]
    );
}
