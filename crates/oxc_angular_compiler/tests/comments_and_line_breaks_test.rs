//! What the source has between its tokens doesn't change the output: a comment
//! can hold any word, and a line break can stand for a `;`. The output is
//! edited text, where TypeScript prints a tree with all of its `;`.
//!
//! What the sources without the comments give is what ngtsc prints for all of
//! them (`@angular/compiler-cli` 22.3.3).

use oxc_allocator::Allocator;
use oxc_angular_compiler::{CompilationMode, TransformOptions, transform_angular_file};
use oxc_parser::Parser;
use oxc_span::SourceType;

/// The output of `source`, printed again without its comments, and without the
/// line that its `setClassDebugInfo` has the class on.
fn printed(source: &str, options: &TransformOptions) -> String {
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "a.ts", source, Some(options), None);
    assert!(result.diagnostics.is_empty(), "{source}\n{:?}", result.diagnostics);
    let parsed = Parser::new(&allocator, &result.code, SourceType::ts()).parse();
    assert!(parsed.diagnostics.is_empty(), "{:?}\n{}", parsed.diagnostics, result.code);
    let code = oxc_codegen::Codegen::new()
        .with_options(oxc_codegen::CodegenOptions {
            comments: oxc_codegen::CommentOptions::disabled(),
            ..oxc_codegen::CodegenOptions::default()
        })
        .build(&parsed.program)
        .code;
    code.lines()
        .filter(|line| !line.trim_start().starts_with("lineNumber: "))
        .collect::<Vec<_>>()
        .join("\n")
}

fn modes() -> [(&'static str, TransformOptions); 5] {
    let options = TransformOptions::default;
    [
        ("full", options()),
        ("partial", TransformOptions { compilation_mode: CompilationMode::Partial, ..options() }),
        ("JIT", TransformOptions { jit: true, ..options() }),
        ("JIT with tslib", TransformOptions { jit: true, import_helpers: Some(true), ..options() }),
        (
            "JIT with the decorators of JavaScript",
            TransformOptions { jit: true, experimental_decorators: Some(false), ..options() },
        ),
    ]
}

/// `source` with each of `comments` at every `~` gives the output of `source`
/// without them.
#[track_caller]
fn comments_change_nothing(source: &str, comments: &[&str]) {
    for (mode, options) in modes() {
        let expected = printed(&source.replace('~', " "), &options);
        for comment in comments {
            for (at, _) in source.match_indices('~') {
                let (before, after) = (&source[..at], &source[at + 1..]);
                // With a line break behind it, `abstract` is no keyword.
                if before.ends_with("abstract") && comment.contains('\n') {
                    continue;
                }
                let commented =
                    format!("{}{comment}{}", before.replace('~', " "), after.replace('~', " "));
                assert_eq!(printed(&commented, &options), expected, "{mode}\n{commented}");
            }
        }
    }
}

const COMMENTS: [&str; 5] = [
    " // eslint-disable-next-line @angular-eslint/directive-class-suffix\n",
    " /** An abstract base. */ ",
    " /* abstract class { */ ",
    " // it's abstract\n",
    "\n/* class\n abstract */\n",
];

/// JIT output is `let A = class A {}`: the `abstract` goes, and only it.
#[test]
fn a_comment_ahead_of_an_abstract_class_changes_nothing() {
    for class in [
        "@Directive()~export~abstract~class~A { abstract a: string }",
        "@Directive()~abstract~class~A { abstract a: string }\nexport { A }",
        "@Directive()~export~default~abstract~class~A { abstract a: string }",
        "@Directive()~@Other()~export~abstract~class~A { abstract a: string }",
        "~@Component({ selector: 'a-a', template: '', jit: true })~export~abstract~class~A { abstract a: string }",
    ] {
        let source = format!(
            "import {{ Component, Directive }} from '@angular/core';\nimport {{ Other }} from './other';\n{class}\n"
        );
        comments_change_nothing(&source, &COMMENTS);
    }
}

/// The compiler adds its imports below the last one, which can end without a
/// `;`, with a comment on its line, or with the file.
#[test]
fn a_comment_behind_the_last_import_changes_nothing() {
    const CLASS: &str = "@Component({ selector: 'a-a', template: '<b [c]=\"[1, d]\"></b>', styles: ['a {}'] })\nexport class A { d = 1 }\n";
    const IMPORT: &str = "import { Component } from '@angular/core'";
    let comments = [" /* ; */ ", " /* a */ /* b */", " // eslint-disable-line"];
    for source in [
        format!("{IMPORT}~\n{CLASS}"),
        format!("{IMPORT};~\n{CLASS}"),
        format!("{IMPORT}\nimport {{ Unused }} from './unused'~\n{CLASS}"),
        format!("{CLASS}{IMPORT}~"),
        format!("{CLASS}{IMPORT};~"),
    ] {
        comments_change_nothing(&source, &comments);
    }
    // Something follows on the line.
    comments_change_nothing(&format!("{IMPORT}~;~{CLASS}"), &comments[..2]);
    comments_change_nothing(&format!("{IMPORT};~{CLASS}"), &["/* \n */", "// a\n"]);
    // A comment with a line break ends the import as well.
    let options = TransformOptions::default();
    assert_eq!(
        printed(&format!("{IMPORT}/*\n*/{CLASS}"), &options),
        printed(&format!("{IMPORT};{CLASS}"), &options)
    );
}

/// The comment stays with its import, as in TypeScript's output.
#[test]
fn a_comment_behind_the_last_import_stays_on_its_line() {
    let allocator = Allocator::default();
    let source = "import { Component } from '@angular/core'; // the framework\n@Component({ selector: 'a-a', template: '' })\nexport class A {}\n";
    let code = transform_angular_file(&allocator, "a.ts", source, None, None).code;
    assert!(
        code.starts_with(
            "import { Component } from '@angular/core'; // the framework\nimport * as i0 from '@angular/core';\n"
        ),
        "{code}"
    );
}

/// `a = 1` and `['b'] = 2` on the next line are two properties as long as the
/// decorator of the second one stands between them.
#[test]
fn a_member_doesn_t_run_into_the_next_one_without_its_decorator() {
    for (members, separated) in [
        ("a = 1\n  @Input() ['b'] = 2", "a = 1;\n  @Input() ['b'] = 2;"),
        ("a = 1\n  @Input() /* c */ ['b'] = 2", "a = 1;\n  @Input() ['b'] = 2;"),
        ("a = 1 // c\n  @Input() @Input()\n  ['b'] = 2", "a = 1;\n  @Input() @Input() ['b'] = 2;"),
        ("a = f\n  @HostListener('x') *b() {}", "a = f;\n  @HostListener('x') *b() {}"),
        ("a = 1\n  @Input() in = 2", "a = 1;\n  @Input() in = 2;"),
        ("a = 1\n  @Input() instanceof = 2", "a = 1;\n  @Input() instanceof = 2;"),
        ("a = 1\n  @Input() b = 2", "a = 1;\n  @Input() b = 2;"),
        ("@Input() get\n  @Input() b = 2", "@Input() get;\n  @Input() b = 2;"),
        ("@Input() static\n  @Input() b = 2", "@Input() static;\n  @Input() b = 2;"),
        ("accessor a = 1\n  @Input() ['b'] = 2", "accessor a = 1;\n  @Input() ['b'] = 2;"),
        ("a = 1\n  @Other() ['b'] = 2", "a = 1;\n  @Other() ['b'] = 2;"),
    ] {
        let source = |members: &str| {
            format!(
                "import {{ Directive, HostListener, Input }} from '@angular/core';\nimport {{ Other, f }} from './other';\n@Directive({{ selector: 'a' }})\nexport class A {{\n  {members}\n}}\n"
            )
        };
        for (mode, options) in modes() {
            assert_eq!(
                printed(&source(members), &options),
                printed(&source(separated), &options),
                "{mode}: {members}"
            );
        }
    }
}
