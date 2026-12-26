//! What another file exports by default (`export default [A, B]`) and the members of its namespace
//! (`import * as names`) are read as what is imported by name is: in the `imports` of a component
//! and in the lists of an `@NgModule`.
//!
//! What is expected is what `@angular/compiler-cli` 19.2.17 writes. 22.3.4 has the same classes, and
//! writes `names.one` as the file does.

#![cfg(feature = "cross_file_elision")]

use std::path::Path;

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    AngularVersion, CompilationMode, TransformOptions, TransformResult, transform_angular_file,
};
use tempfile::TempDir;

/// What each of the other files starts with.
const HEAD: &str = r"import { Cc, Dd } from './base';
import * as base from './base';
";

const FILES: [(&str, &str); 8] = [
    (
        "list.ts",
        r"export default [Cc, Dd];
",
    ),
    (
        "object.ts",
        r"export default { list: [Cc, Dd], one: Cc };
",
    ),
    (
        "cast.ts",
        r"export default (Cc as any);
",
    ),
    (
        "member.ts",
        r"export default base.Cc;
",
    ),
    (
        "spread.ts",
        r"import list from './list';
export default [...list, base.Dd];
",
    ),
    (
        "anonymous.ts",
        r"export default function () { return [Cc, Dd]; }
",
    ),
    (
        "named.ts",
        r"export default function named() { return [Cc, Dd]; }
",
    ),
    (
        "names.ts",
        r"export const LIST = [Cc, Dd];
export const one = Cc;
export const o = { list: [Cc, Dd], one: Cc };
export function get() { return [Cc, Dd]; }
export function pick(directive: any) { return directive; }
export class Lists { static all = [Cc, Dd]; static get() { return [Cc, Dd]; } }
",
    ),
];

const BASE: &str = r"import { Component, Directive } from '@angular/core';
@Component({ selector: 'c-c', template: '' }) export class Cc {}
@Directive({ selector: '[d-d]' }) export class Dd {}
";

const AGAIN: &str = r"export { default } from './list';
export { default as cast } from './cast';
export { default as list } from './list';
export { default as named } from './named';
export * as names from './names';
";

fn project() -> TempDir {
    let dir = TempDir::new().unwrap();
    let write = |name: &str, text: &str| std::fs::write(dir.path().join(name), text).unwrap();
    write("base.ts", BASE);
    write("again.ts", AGAIN);
    for (name, text) in FILES {
        write(name, &format!("{HEAD}{text}"));
    }
    dir
}

fn transform(path: &Path, source: &str, version: AngularVersion) -> TransformResult {
    let options = TransformOptions {
        angular_version: Some(version),
        compilation_mode: CompilationMode::Partial,
        resolve_imported_values: true,
        ..TransformOptions::default()
    };
    let allocator = Allocator::default();
    transform_angular_file(&allocator, path.to_str().unwrap(), source, Some(&options), None)
}

/// What is between `before` and `after` in `code`, without whitespace.
fn between(code: &str, before: &str, after: &str) -> String {
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    let (_, code) = code.split_once(before).unwrap_or_else(|| panic!("{before}: {code}"));
    let (found, _) = code.split_once(after).unwrap_or_else(|| panic!("{after}: {code}"));
    found.replace('"', "'")
}

/// An import, an entry of `imports`, the classes that the template of the component uses, and those
/// in the types of the NgModule. Since 22.3.2 ngtsc names a class by [`MEMBERS`].
const ENTRIES: [(&str, &str, &str, &str); 42] = [
    ("import x from './list';", "x", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import * as ns from './list';", "ns.default", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import x from './object';", "x.list", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import * as ns from './object';", "ns.default.list", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import x from './object';", "x.one", "i1.Cc", "i1.Cc"),
    ("import * as ns from './object';", "ns.default.one", "i1.Cc", "i1.Cc"),
    ("import x from './cast';", "x", "x", "i1.Cc"),
    ("import * as ns from './cast';", "ns.default", "i1.Cc", "i1.Cc"),
    ("import x from './member';", "x", "x", "i1.Cc"),
    ("import * as ns from './member';", "ns.default", "i1.Cc", "i1.Cc"),
    ("import x from './spread';", "x", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd,i1.Dd"),
    ("import * as ns from './spread';", "ns.default", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd,i1.Dd"),
    ("import x from './anonymous';", "x()", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import * as ns from './anonymous';", "ns.default()", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import x from './named';", "x()", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import * as ns from './named';", "ns.default()", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import x from './again';", "x", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import * as ns from './again';", "ns.default", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import { cast } from './again';", "cast", "cast", "i1.Cc"),
    (
        "import { list, named } from './again';",
        "[list, named()]",
        "i1.Cc,i1.Dd",
        "i1.Cc,i1.Dd,i1.Cc,i1.Dd",
    ),
    (
        "import * as ns from './again';",
        "[ns.list, ns.cast, ns.named()]",
        "i1.Cc,i1.Dd",
        "i1.Cc,i1.Dd,i1.Cc,i1.Cc,i1.Dd",
    ),
    ("import * as names from './names';", "names.LIST", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import { names } from './again';", "names.LIST", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import * as ns from './again';", "ns.names.LIST", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import * as names from './names';", "names.one", "i1.Cc", "i1.Cc"),
    ("import { names } from './again';", "names.one", "i1.Cc", "i1.Cc"),
    ("import * as ns from './again';", "ns.names.one", "i1.Cc", "i1.Cc"),
    ("import * as names from './names';", "names.o.list", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import { names } from './again';", "names.o.list", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import * as ns from './again';", "ns.names.o.list", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import * as names from './names';", "names.get()", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import { names } from './again';", "names.get()", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import * as ns from './again';", "ns.names.get()", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import * as names from './names';", "names.pick(names.one)", "i1.Cc", "i1.Cc"),
    ("import { names } from './again';", "names.pick(names.one)", "i1.Cc", "i1.Cc"),
    ("import * as names from './names';", "names.Lists.all", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import { names } from './again';", "names.Lists.all", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import * as ns from './again';", "ns.names.Lists.all", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import * as names from './names';", "names.Lists.get()", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import { names } from './again';", "names.Lists.get()", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import * as ns from './again';", "ns.names.Lists.get()", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
    ("import * as names from './names';", "names['LIST']", "i1.Cc,i1.Dd", "i1.Cc,i1.Dd"),
];

/// The entries that name a class by a member of a namespace import.
const MEMBERS: [(&str, &str); 4] = [
    ("import * as ns from './cast';", "ns.default"),
    ("import * as ns from './member';", "ns.default"),
    ("import * as names from './names';", "names.one"),
    ("import * as names from './names';", "names.pick(names.one)"),
];

#[test]
fn default_exports_and_members_of_a_namespace_are_read() {
    let dir = project();
    let path = dir.path().join("m.ts");
    let mut wrong = Vec::new();
    let versions = [AngularVersion::new(19, 2, 17), AngularVersion::new(22, 3, 4)];
    for (import, entry, dependencies, types, version) in versions.into_iter().flat_map(|version| {
        ENTRIES.map(|(import, entry, in_19, types)| {
            let is_member = version.major == 22 && MEMBERS.contains(&(import, entry));
            let member = if entry == "ns.default" { entry } else { "names.one" };
            (import, entry, if is_member { member } else { in_19 }, types, version)
        })
    }) {
        for (list, constant) in [
            (format!("[{entry}]"), String::new()),
            ("LIST".to_string(), format!("const LIST = [{entry}];\n")),
        ] {
            let source = format!(
                "import {{ Component, NgModule }} from '@angular/core';\n{import}\n{constant}\
                 @Component({{ selector: 'a-a', template: '<c-c d-d />', imports: {list} }}) \
                 export class A {{}}\n@NgModule({{ imports: {list} }}) export class M {{}}\n"
            );
            std::fs::write(&path, &source).unwrap();
            let result = transform(&path, &source, version);
            let messages: Vec<_> = result.diagnostics.iter().map(|d| &d.message).collect();
            let listed = between(&result.code, "dependencies:[", "]});");
            let expected = dependencies
                .split(',')
                .map(|class| {
                    let (kind, selector) = if class.ends_with(".Dd") {
                        ("directive", "[d-d]")
                    } else {
                        ("component", "c-c")
                    };
                    format!("{{kind:'{kind}',type:{class},selector:'{selector}'}}")
                })
                .collect::<Vec<_>>()
                .join(",");
            let module = result.dts_declarations.iter().find(|class| class.class_name == "M");
            let found = between(
                &module.expect("the types of the NgModule").members,
                "ɵɵNgModuleDeclaration<M,never,[",
                "],never>",
            );
            if !messages.is_empty() || listed != expected || found.replace("typeof", "") != types {
                wrong
                    .push(format!("{import} {list} {constant}{messages:?}\n  {listed}\n  {found}"));
            }
        }
    }
    assert!(wrong.is_empty(), "{}", wrong.join("\n"));
}
