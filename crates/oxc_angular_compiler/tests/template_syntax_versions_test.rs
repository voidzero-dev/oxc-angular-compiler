//! Template syntax that not every supported Angular version has.
//!
//! An older compiler rejects it (or reads it as something else), and its runtime lacks the
//! instructions of the newer output. Every expectation comes from the published
//! `@angular/compiler` of the version it names (JIT facade).

#[path = "utils/parser_error.rs"]
mod parser_error;

use oxc_allocator::Allocator;
use oxc_angular_compiler::{AngularVersion, TransformOptions, transform_angular_file};
use parser_error::without_parser_position;

/// The code of a component with this template without white space, or the errors.
fn compile(template: &str, version: &str) -> Result<String, Vec<String>> {
    let allocator = Allocator::default();
    let source = format!(
        "import {{ Component }} from '@angular/core';
import {{ Foo }} from './foo';
@Component({{ selector: 'c', imports: [Foo], template: {template:?} }})
export class C {{}}"
    );
    let options =
        TransformOptions { angular_version: AngularVersion::parse(version), ..Default::default() };
    let result = transform_angular_file(&allocator, "/x/c.ts", &source, Some(&options), None);
    if result.diagnostics.is_empty() {
        Ok(result.code.chars().filter(|c| !c.is_whitespace()).collect())
    } else {
        Err(result.diagnostics.iter().map(|d| without_parser_position(&d.message)).collect())
    }
}

/// `template` compiles for `version`, to code with `needle`.
#[track_caller]
fn assert_code(template: &str, version: &str, needle: &str) {
    match compile(template, version) {
        Ok(code) => assert!(code.contains(needle), "{version}: no `{needle}` in:\n{code}"),
        Err(errors) => panic!("{version}: {errors:?}"),
    }
}

/// The errors of `template` for `version` are those with these texts, in order.
#[track_caller]
fn assert_errors(template: &str, version: &str, expected: &[&str]) {
    let errors = match compile(template, version) {
        Ok(code) => panic!("{version}: no error in:\n{code}"),
        Err(errors) => errors,
    };
    assert!(
        errors.len() == expected.len()
            && errors.iter().zip(expected).all(|(error, text)| error.contains(text)),
        "{version}: {errors:#?}"
    );
}

/// `template` has `errors` for the version `before`, and code with `needle` for `since`.
struct Added {
    template: &'static str,
    before: &'static [&'static str],
    errors: &'static [&'static str],
    since: &'static [&'static str],
    needle: &'static str,
}

#[track_caller]
fn assert_added(cases: &[Added]) {
    for Added { template, before, errors, since, needle } in cases {
        for version in *before {
            assert_errors(template, version, errors);
        }
        for version in *since {
            assert_code(template, version, needle);
        }
    }
}

// ---------------------------------------------------------------------------
// Expressions
// ---------------------------------------------------------------------------

#[test]
fn operators_are_errors_before_the_version_that_added_them() {
    const LAST_19: &str = "19.2.25";
    assert_added(&[
        Added {
            template: "{{ a ** b }}",
            before: &["19.0.0", LAST_19],
            errors: &["Unexpected token *"],
            since: &["20.0.0-next.0", "22.3.4"],
            needle: "ctx.a**ctx.b",
        },
        Added {
            template: "{{ void a }}",
            before: &["19.0.0", LAST_19],
            errors: &["Unexpected token 'a'"],
            since: &["20.0.0-next.0", "22.3.4"],
            needle: "voidctx.a",
        },
        Added {
            template: "{{ 'a' in b }}",
            before: &[LAST_19, "20.0.0-next.7"],
            errors: &["Unexpected token 'in'"],
            since: &["20.0.0-next.8", "22.3.4"],
            needle: r#""a"inctx.b"#,
        },
        Added {
            template: "{{ a instanceof b }}",
            before: &[LAST_19, "20.3.0", "21.1.6"],
            errors: &["Unexpected token 'instanceof'"],
            since: &["21.2.0-next.0", "22.3.4"],
            needle: "ctx.ainstanceofctx.b",
        },
        Added {
            template: r#"<b (click)="a += 1"></b>"#,
            before: &[LAST_19, "20.0.7"],
            errors: &["Unexpected token ="],
            since: &["20.1.0-next.3", "22.3.4"],
            needle: "ctx.a+=1",
        },
        Added {
            template: r#"<b (click)="a ??= 1"></b>"#,
            before: &[LAST_19, "20.0.7"],
            errors: &["Unexpected token ="],
            since: &["20.1.0-next.3", "22.3.4"],
            needle: "ctx.a??=1",
        },
        Added {
            template: r#"<b (click)="a++"></b>"#,
            before: &["21.0.0", "22.2.5"],
            errors: &["Unexpected end of expression: a++"],
            since: &["22.3.0-next.0", "22.3.4"],
            needle: "ctx.a++",
        },
    ]);
}

#[test]
fn literals_are_errors_before_the_version_that_added_them() {
    assert_added(&[
        Added {
            template: "{{ `a` }}",
            before: &["19.0.0", "19.1.8"],
            errors: &["Lexer Error: Unexpected character [`]"; 3],
            since: &["19.2.0-next.0", "22.3.4"],
            needle: "`a`",
        },
        Added {
            template: "{{ tag`a` }}",
            before: &["19.2.25", "20.0.0-next.0"],
            errors: &["Unexpected token 'a'"],
            since: &["20.0.0-next.1", "22.3.4"],
            needle: "ctx.tag`a`",
        },
        Added {
            template: "{{ [...a] }}",
            before: &["20.0.7", "21.1.0-next.4"],
            errors: &["Unexpected token ."],
            since: &["21.1.0-rc.0", "22.3.4"],
            needle: "[...a0]",
        },
        Added {
            template: r#"<b [x]="a.map(b => b)"></b>"#,
            before: &["19.2.25", "20.3.0", "21.1.6"],
            errors: &["Bindings cannot contain assignments"],
            since: &["21.2.0-next.0", "22.3.4"],
            needle: "b=>b",
        },
    ]);
    assert_errors("{{ /a/.test(b) }}", "20.3.0", &["Unexpected token /"]);
    assert_code("{{ /a/.test(b) }}", "21.0.0-next.5", "/a/");
}

/// A name that a later version made a keyword.
#[test]
fn keywords_are_names_before_the_version_that_added_them() {
    for (name, before, since, error) in [
        ("void", "19.2.25", "20.0.0-next.0", "Unexpected end of expression"),
        // `{{ in }}` was read as the string `'in'` then.
        ("instanceof", "21.1.6", "21.2.0-next.0", "Unexpected token instanceof"),
    ] {
        let template = format!("{{{{ {name} }}}}");
        assert_code(&template, before, &format!("(ctx.{name})"));
        assert_errors(&template, since, &[error]);
    }
    assert_code("{{ in }}", "19.2.25", "(ctx.in)");
    assert_code("{{ in }}", "20.0.0", r#"("in")"#);
    assert_code("{{ in }}", "21.2.0", r#"("in")"#);
    assert_errors("{{ in }}", "22.0.0-next.0", &["Unexpected token in"]);
}

/// After an error in an object literal the parser goes on at the first `}`, which can be the one of
/// a `${`. What follows it is then a tagged template literal: no error of its own. Before v20.3.3 the
/// `}` of a `${` was no brace. Expected values from ngtsc of the versions named here.
#[test]
fn an_error_before_a_template_literal() {
    const KEY: &str = "Unexpected token 1, expected identifier, keyword, or string at column 2";
    let template = r#"<b [a]="{1: `${a}`, 'w': a}"></b>"#;
    for version in ["19.2.17", "20.0.7", "20.3.0"] {
        assert_errors(template, version, &[KEY]);
    }
    let middle = r#"<b [a]="{1: `a${b}c${d}e`, w: a}"></b>"#;
    for version in ["20.3.36", "21.0.0", "21.2.28", "22.0.8", "22.3.4"] {
        assert_errors(template, version, &[KEY, "Unexpected token ',' at column 11"]);
        assert_errors(middle, version, &[KEY, "Unexpected token ',' at column 18"]);
    }
}

/// A template literal with an error before or in it still has its other parts. Expected values from
/// `parseTemplate` of the versions named here.
#[test]
fn a_template_literal_with_an_error() {
    let key = "{{ {`a${b}c`} }}";
    const COLON: &str = "Missing expected : at column 5";
    for version in ["19.2.17", "20.3.0"] {
        assert_errors(key, version, &[COLON, "Unexpected token } at column 11"]);
    }
    for version in ["21.0.0", "21.2.0", "22.0.0", "22.2.0", "22.3.4"] {
        let rest = ["Unexpected token } at column 8", "Unexpected token '}' at column 11"];
        assert_errors(key, version, &[COLON, rest[0], rest[1]]);
    }
    // Before v20 a template literal had no tag: what comes after the inner one is skipped. A `${`
    // without its `}` is an error since v22.2.4.
    let nested = "{{ `a${`b${c}``d${`e${c}}f` }}";
    assert_code(nested, "19.2.17", "ɵɵtextInterpolate(`a${`b${ctx.c}`}d`)");
    for version in ["20.3.0", "21.2.0", "22.2.0"] {
        assert_code(nested, version, "ɵɵtextInterpolate(`a`)");
    }
    const BRACE: &str = "Missing expected } at the end of the expression";
    assert_errors(nested, "22.3.4", &[BRACE, BRACE]);
}

/// Before 20.0.0-next.2 `()` is an empty expression after its error too. Expected values from
/// ngtsc of the versions named here.
#[test]
fn empty_parentheses() {
    const LOOP: &str = "@for loop must have a \"track\" expression";
    let cases = [
        ("{{ b[()] }}", "column 5", "Key access cannot be empty at column 6"),
        ("{{ b[(())] }}", "column 6", "Key access cannot be empty at column 8"),
        (r#"<b (click)="()"></b>"#, "column 2", "Empty expressions are not allowed"),
        ("@for (i of a; track ()) {x}", "column 2", LOOP),
    ];
    for (template, column, empty) in cases {
        let token = format!("Unexpected token ) at {column}");
        assert_errors(template, "19.2.17", &[&token, empty]);
        for version in ["20.0.7", "22.3.4"] {
            assert_errors(template, version, &[&token]);
        }
    }
}

/// Where a lexer error is located when it is skipped after another error. Expected values from
/// ngtsc of the versions named here.
#[test]
fn a_skipped_lexer_error() {
    const TOKEN: &str = "Unexpected token 'b' at column 3";
    const QUOTE: &str = "Lexer Error: Unterminated quote at column 6 in expression [a b 'y]";
    let template = r#"<b [a]="a b 'y"></b>"#;
    for version in ["19.2.17", "20.0.7"] {
        assert_errors(template, version, &[TOKEN, &format!("{QUOTE} at column 7")]);
    }
    for version in ["20.3.0", "20.3.36", "22.3.4"] {
        assert_errors(
            template,
            version,
            &[TOKEN, &format!("{QUOTE} at the end of the expression")],
        );
    }
}

// ---------------------------------------------------------------------------
// HTML
// ---------------------------------------------------------------------------

/// Before 20.1.1 / 20.2.0-next.1 every `@` started a block.
#[test]
fn an_unknown_block_name_is_an_error_before_20_1_1() {
    for version in ["19.0.0", "19.2.25", "20.0.0", "20.1.0", "20.2.0-next.0"] {
        assert_errors(
            "me@example.com",
            version,
            &[
                r#"Incomplete block "example". If you meant to write the @ character, you should use the "&#64;" HTML entity instead."#,
            ],
        );
        assert_errors("@foo {a}", version, &["Unrecognized block @foo."]);
        assert_errors(
            "@boundary {a} @error {b}",
            version,
            &[
                "Unrecognized block @boundary.",
                "@error block can only be used after an @defer block.",
            ],
        );
        assert_code("@let x = 1; {{ x }}", version, "constx_r1=1;");
        assert_code(r#"<b title="a@b.c"></b>"#, version, "a@b.c");
    }
    for version in ["20.1.1", "20.2.0-next.1", "21.0.0", "22.3.4"] {
        assert_code("me@example.com", version, r#""me@example.com""#);
        assert_code("@foo {{ a }}", version, r#"("@foo",ctx.a)"#);
    }
}

/// The name of a block ends at the first character that is no letter, digit or `_`. An empty one
/// takes no white space, so the `{` after it opens no block. Expected values from ngtsc of the
/// versions named here.
#[test]
fn the_name_of_a_block_has_only_letters_digits_and_underscores() {
    const EOF: &str = r#"Unexpected character "EOF" (Do you have an unescaped "{" in your template? Use "{{ '{' }}") to escape it.)"#;
    const ICU: &str = "Invalid ICU message. Missing '}'.";
    for version in ["19.2.17", "20.0.7"] {
        assert_errors("a@ {{ b }}", version, &[r#"Incomplete block ""."#]);
        assert_errors("a@$ {b}", version, &[EOF, r#"Incomplete block ""."#, ICU]);
    }
    for version in ["19.2.17", "20.0.7", "20.3.36", "21.2.28", "22.3.4"] {
        assert_errors("@if$ (a) {a} b", version, &[EOF, r#"Incomplete block "if"."#, ICU]);
    }
    assert_code("a@ {{ b }}", "22.3.4", r#"("a@",ctx.b)"#);
}

/// `@content` was text between 20.1.1 and 22.1.0-next.0. The error for the block is ngtsc's:
/// the JIT compiler throws "Unsupported template node: ContentBlock".
#[test]
fn content_blocks_since_22_1() {
    let template = "@content (a) {x}";
    assert_errors(template, "20.1.0", &["Unrecognized block @content."]);
    for version in ["20.1.1", "22.0.0"] {
        assert_code("@content x", version, r#""@contentx""#);
        assert_errors(
            template,
            version,
            &["Unexpected character \"EOF\"", "Invalid ICU message. Missing '}'."],
        );
    }
    for version in ["22.1.0-next.0", "22.1.0"] {
        assert_errors(
            template,
            version,
            &["@content blocks are only valid as direct children of foreign components."],
        );
    }
}

/// `@boundary` was text between 20.1.1 and 22.2.0-next.6.
#[test]
fn boundary_blocks_are_text_before_22_2() {
    for version in ["20.1.1", "21.2.0", "22.1.0", "22.2.0-next.5"] {
        assert_code("@boundary x", version, r#""@boundaryx""#);
        assert_errors("@error {a}", version, &["can only be used after an @defer block."]);
        assert_errors(
            "@boundary {a}",
            version,
            &["Unexpected character \"EOF\"", "Invalid ICU message. Missing '}'."],
        );
    }
    for version in ["22.2.0-next.6", "22.3.4"] {
        assert_code("@boundary {a} @error {b}", version, "ɵɵboundaryCreate");
        assert_errors(
            "@error {a}",
            version,
            &["@error block can only be used after an @defer or @boundary block."],
        );
    }
}

/// Before 21.2.0-rc.0 the error did not name the element left open.
#[test]
fn unexpected_closing_block_error_per_version() {
    let template = "@if (a) {<div>}";
    let end = r#"character, you should use the "&#125;" HTML entity instead."#;
    let start = "Unexpected closing block. The block may have been closed earlier.";
    for (version, middle) in [
        ("19.2.25", "If you meant to write the }"),
        ("21.2.0-next.3", "If you meant to write the }"),
        ("21.2.0-rc.0", "Did you forget to close the <div> element? If you meant to write the `}`"),
    ] {
        assert_errors(template, version, &[&format!("{start} {middle} {end}")]);
    }
}

#[test]
fn cases_without_a_body_since_21_1() {
    let template = "@switch (a) { @case (1) @case (2) {x} @default {y} }";
    for version in ["19.2.25", "20.3.0", "21.1.0-next.4"] {
        assert_errors(template, version, &[r#"Incomplete block "case"."#]);
    }
    for version in ["21.1.0-rc.0", "22.3.4"] {
        assert_code(template, version, "===1");
    }
}

#[test]
fn default_never_since_21_2() {
    let plain = "@switch (a) { @case (1) {x} @default never; }";
    let expression = "@switch (a) { @case (1) {x} @default never(a); }";
    let spaces = "@switch (a) { @case (1) {x} @default  never; }";
    let incomplete = &[r#"Incomplete block "default never"."#][..];
    assert_errors(plain, "21.1.6", incomplete);
    assert_errors(plain, "21.2.0-next.3", incomplete);
    assert_code(plain, "21.2.0-rc.0", "ɵɵconditional(");
    assert_errors(expression, "21.2.0", incomplete);
    assert_errors(expression, "22.0.0-next.4", incomplete);
    assert_code(expression, "22.0.0-next.5", "ɵɵconditional(");
    // Any white space between the words, except for a line break.
    assert_errors(spaces, "22.1.0-next.3", &[r#"Incomplete block "default  never"."#]);
    assert_code(spaces, "22.1.0-next.4", "ɵɵconditional(");
    assert_errors(
        "@switch (a) { @case (1) {x} @default\nnever; }",
        "22.3.4",
        &["Incomplete block \"default\nnever\"."],
    );
}

/// `ELSE_IF_PATTERN` (`/^else[^\S\r\n]+if/`) matches no line break.
#[test]
fn else_if_on_two_lines_is_an_unknown_block() {
    for version in ["19.2.25", "22.0.0", "22.3.4"] {
        assert_code("@if (a) {b} @else \t if (c) {d}", version, "(ctx.a?0:(ctx.c?1:-1))");
        assert_errors("@if (a) {b} @else\nif (c) {d}", version, &["Unrecognized block @else\nif."]);
    }
}

#[test]
fn comments_in_tags_since_22() {
    for (template, since) in [
        ("<b // x\n a=\"1\"></b>", r#"consts:[["a","1"]]"#),
        ("<b /* x */ a=\"1\"></b>", r#"consts:[["a","1"]]"#),
    ] {
        for version in ["19.2.25", "21.2.0", "22.0.0-next.4"] {
            assert_errors(
                template,
                version,
                &[r#"Opening tag "b" not terminated."#, r#"Unexpected closing tag "b"."#],
            );
        }
        for version in ["22.0.0-next.5", "22.3.4"] {
            assert_code(template, version, since);
        }
    }
}

/// `<?` was text before 22.0.7 / 22.1.0-next.6.
#[test]
fn processing_instructions_since_22_0_7() {
    for version in ["19.2.25", "22.0.6", "22.1.0-next.5"] {
        assert_code("a <?x?> b", version, r#""a<?x?>b""#);
    }
    for version in ["22.0.7", "22.1.0-next.6", "22.3.4"] {
        assert_code("a <?x?> b", version, r#"ɵɵtext(0,"a");i0.ɵɵtext(1,"b");"#);
    }
}

#[test]
fn spaces_in_bracketed_class_names_since_20_2() {
    let template = r#"<b [class.a[b c]]="d"></b>"#;
    assert_code(template, "20.2.0-next.1", r#"consts:[["[class.a[b","","c]]","d"]]"#);
    assert_code(template, "20.2.0-next.2", r#"ɵɵclassProp("a[bc]",ctx.d)"#);
}

// ---------------------------------------------------------------------------
// Blocks
// ---------------------------------------------------------------------------

#[test]
fn alias_of_else_if_since_20_2() {
    let template = "@if (a) {b} @else if (c; as x) {{{ x }}}";
    for version in ["19.2.25", "20.1.0", "20.2.0-next.6"] {
        assert_errors(
            template,
            version,
            &[r#""as" expression is only allowed on the primary @if block"#],
        );
    }
    for version in ["20.2.0-rc.0", "22.3.4"] {
        assert_code(template, version, "(tmp_");
    }
}

#[test]
fn names_of_aliases_are_checked_since_19_2_5() {
    let template = "@if (a; as b.c) { x }";
    assert_code(template, "19.2.4", "ɵɵconditional(");
    for version in ["19.2.5", "20.0.0", "22.0.0"] {
        assert_errors(
            template,
            version,
            &[r#""as" expression must be a valid JavaScript identifier"#],
        );
    }
}

/// Before 21.0.0-next.8 the parameter of a trigger was the name of an element, which is not
/// found here.
#[test]
fn viewport_options_since_21() {
    let template = r#"@defer (on viewport({rootMargin: "1px"})) {a} @placeholder {<b></b>}"#;
    for version in ["20.1.0", "20.3.0", "21.0.0-next.7"] {
        assert_code(template, version, "ɵɵdeferOnViewport(null");
    }
    for version in ["21.0.0-next.8", "22.3.4"] {
        assert_code(template, version, r#"ɵɵdeferOnViewport(0,-1,{rootMargin:"1px"})"#);
    }
    let hydrate = r#"@defer (hydrate on viewport({rootMargin: "1px"})) {a}"#;
    assert_errors(hydrate, "20.3.0", &[r#"Hydration trigger "viewport" cannot have parameters"#]);
    assert_code(hydrate, "21.0.0", r#"ɵɵdeferHydrateOnViewport({rootMargin:"1px"})"#);
}

/// Before 20.0.1 / 20.1.0-next.0 the parser looked for the element of a trigger without
/// parameters.
#[test]
fn trigger_without_placeholder_is_an_error_before_20_0_1() {
    let error =
        "trigger with no parameters can only be placed on an @defer that has a @placeholder block";
    for version in ["19.0.0", "19.2.25", "20.0.0"] {
        for (template, name, end) in [
            ("@defer (on hover) {a}", "hover", ""),
            (
                "@defer (on viewport) {a} @placeholder {b}",
                "viewport",
                " with exactly one root element node",
            ),
            (
                "@defer (prefetch on interaction) {a} @placeholder {<b></b><i></i>}",
                "interaction",
                " with exactly one root element node",
            ),
        ] {
            assert_errors(template, version, &[&format!(r#""{name}" {error}{end}"#)]);
        }
        let template = "@defer (on hover) {a} @placeholder { <b></b> }";
        assert_code(template, version, "ɵɵdeferOnHover(0,-1)");
    }
    let template = "@defer (on hover) {a} @placeholder {b}";
    assert_code(template, "20.0.1", "ɵɵdeferOnHover(null");
}

#[test]
fn interpolation_errors_are_at_the_whole_text_before_20_1() {
    let errors = |version: &str| {
        let allocator = Allocator::default();
        let source = "import { Component } from '@angular/core';
@Component({ selector: 'c', template: `<p title=\"x {{ a b }}\">x {{ c d }} {{ e( }}</p>` })
export class C {}";
        let options = TransformOptions {
            angular_version: AngularVersion::parse(version),
            ..Default::default()
        };
        transform_angular_file(&allocator, "/x/c.ts", source, Some(&options), None)
            .diagnostics
            .iter()
            .map(|d| {
                let message = without_parser_position(&d.message);
                format!("{} {message}", d.help.as_deref().unwrap_or_default())
            })
            .collect::<Vec<_>>()
    };
    for version in ["19.0.0", "19.2.20", "20.0.7", "20.1.0-next.3"] {
        assert_eq!(
            errors(version),
            [
                "/x/c.ts:2:50 Unexpected token 'b' at column 4 in [x {{ a b }}]",
                "/x/c.ts:2:63 Unexpected token 'd' at column 4 in [x {{ c d }} {{ e( }}]",
                "/x/c.ts:2:63 Unexpected end of expression: x {{ c d }} {{ e( }} at the end of the \
                 expression [x {{ c d }} {{ e( }}]",
                "/x/c.ts:2:63 Missing expected ) at the end of the expression \
                 [x {{ c d }} {{ e( }}]",
            ],
            "{version}"
        );
    }
    for version in ["20.1.0-rc.0", "20.3.0", "22.3.0"] {
        assert_eq!(
            errors(version),
            [
                "/x/c.ts:2:52 Unexpected token 'b' at column 4 in [ a b ]",
                "/x/c.ts:2:65 Unexpected token 'd' at column 4 in [ c d ]",
                "/x/c.ts:2:75 Unexpected end of expression:  e(  at the end of the expression \
                 [ e( ]",
                "/x/c.ts:2:75 Missing expected ) at the end of the expression [ e( ]",
            ],
            "{version}"
        );
    }
}

#[test]
fn entities_with_digits_in_their_names_since_21_2_5() {
    for version in ["19.0.0", "21.2.4", "22.0.0-next.3"] {
        assert_code("&sup2; &x1;", version, r#"ɵɵtext(0,"&sup2;&x1;")"#);
    }
    for version in ["21.2.5", "22.0.0-next.4", "22.3.4"] {
        assert_code("&sup2;", version, r#"ɵɵtext(0,"\u00B2")"#);
        assert_errors("&x1;", version, &["Unknown entity \"x1\""]);
    }
}

#[test]
fn numbers_of_entities_are_checked_since_20_3_7() {
    for version in ["19.0.0", "20.3.6", "21.0.0-next.8"] {
        assert_code("&#x110041;", version, r#"ɵɵtext(0,"A")"#);
    }
    for version in ["20.3.7", "21.0.0-next.9", "22.3.4"] {
        assert_errors("&#x110041;", version, &["Unknown entity \"&#x110041;\""]);
        assert_errors("&#;", version, &["Unknown entity \"&#;\""]);
    }
}

#[test]
fn names_of_loop_variables_are_checked_since_22_2() {
    let name = "@for (a of b; track a; let c-d = $index) {x}";
    let twice = "@for (a of b; track a; let i = $foo, i = $index) {x}";
    let unknown = "Unknown \"let\" parameter variable \"$foo\"";
    for version in ["19.0.0", "22.2.0-next.5"] {
        assert_code(name, version, "ɵɵrepeaterCreate(");
        assert_errors(twice, version, &[unknown]);
    }
    for version in ["22.2.0-next.6", "22.3.4"] {
        assert_errors(name, version, &["\"let\" parameter must be a valid JavaScript identifier"]);
        // A variable with an error is there too.
        let errors = [unknown, "Duplicate \"let\" parameter variable \"$index\""];
        assert_errors(twice, version, &errors);
    }
}
