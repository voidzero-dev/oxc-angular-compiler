//! An inline template written as one string or template literal is parsed by ngtsc
//! from the literal's raw text with Angular's `EscapedCharacterCursor`, so what
//! Angular compiles is what that cursor reads. It is the literal's value except for
//! a few escapes the cursor reads another way (`\400`, line continuations), and a
//! lone surrogate (`\uD83D`) is a template character like any other.
//!
//! Every expected value is what ngtsc 22.3.0 emits or reports for the same file
//! (full mode, with whitespace removed from the output).

#[path = "utils/parser_error.rs"]
mod parser_error;

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, transform_angular_file};
use parser_error::without_parser_position;

fn source(literal: &str) -> String {
    format!(
        "import {{ Component }} from '@angular/core';\n@Component({{\n  selector: 'x-cut',\n  \
         template: {literal},\n}})\nexport class Cut {{ a = 1 }}\n"
    )
}

/// The output without whitespace, and the diagnostics (message first line, help).
fn compile_with(literal: &str, options: &TransformOptions) -> (String, Vec<String>) {
    let allocator = Allocator::default();
    let source = source(literal);
    let result = transform_angular_file(&allocator, "/w/cut.ts", &source, Some(options), None);
    let code = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    let diagnostics = result
        .diagnostics
        .iter()
        .map(|d| {
            let message = without_parser_position(d.message.lines().next().unwrap_or_default());
            format!("{message} @{}", d.help.as_deref().unwrap_or_default())
        })
        .collect();
    (code, diagnostics)
}

fn compile(literal: &str) -> String {
    let (code, diagnostics) = compile_with(literal, &TransformOptions::default());
    assert!(diagnostics.is_empty(), "{literal:?}: {diagnostics:?}");
    code
}

/// The `ɵɵtext(1, ...)` call of the template `<p>a{escape}b</p>`.
fn text_of(escape: &str, quote: char) -> String {
    let code = compile(&format!("{quote}<p>a{escape}b</p>{quote}"));
    let start = code.find("ɵɵtext(1,").unwrap_or_else(|| panic!("{escape:?}: no text in {code}"));
    let end = start + code[start..].find(");").unwrap();
    code[start..end + 2].to_string()
}

#[test]
fn escapes_angular_reads_another_way_than_javascript() {
    for (escape, quote, expected) in [
        // Three octal digits: JavaScript reads `\40` then `0`.
        (r"\400", '\'', r#"ɵɵtext(1,"a\u0100b");"#),
        (r"\777", '\'', r#"ɵɵtext(1,"a\u01FFb");"#),
        // A line continuation skips one character: the LF of a CR LF stays, and so do
        // U+2028 and U+2029.
        ("\\\r\n", '\'', r#"ɵɵtext(1,"a\nb");"#),
        ("\\\r\n", '`', r#"ɵɵtext(1,"a\nb");"#),
        ("\\\u{2028}", '\'', r#"ɵɵtext(1,"a\u2028b");"#),
        ("\\\u{2029}", '`', r#"ɵɵtext(1,"a\u2029b");"#),
        // After `\` LF or `\` CR, the next character is read as written.
        ("\\\n\\n", '\'', r#"ɵɵtext(1,"a\\nb");"#),
        ("\\\r\\n", '\'', r#"ɵɵtext(1,"a\\nb");"#),
        ("\\\n\\n", '`', r#"ɵɵtext(1,"a\\nb");"#),
        ("\\\n\\\n", '\'', r#"ɵɵtext(1,"a\\\nb");"#),
        // Where both read the same.
        ("\\\n", '\'', r#"ɵɵtext(1,"ab");"#),
        ("\\\r", '\'', r#"ɵɵtext(1,"ab");"#),
        (r"\101", '\'', r#"ɵɵtext(1,"aAb");"#),
        (r"\3777", '\'', r#"ɵɵtext(1,"a\u00FF7b");"#),
        (r"\8", '\'', r#"ɵɵtext(1,"a8b");"#),
    ] {
        assert_eq!(text_of(escape, quote), expected, "{quote}{escape:?}{quote}");
    }
}

/// A template with a lone surrogate used to be left uncompiled, with no error.
#[test]
fn lone_surrogates() {
    for (escape, expected) in [
        (r"\uD83D", r#"ɵɵtext(1,"a\uD83Db");"#),
        (r"\uDE00", r#"ɵɵtext(1,"a\uDE00b");"#),
        (r"\u{D83D}", r#"ɵɵtext(1,"a\uD83Db");"#),
        (r"\uDE00\uD83D", r#"ɵɵtext(1,"a\uDE00\uD83Db");"#),
        (r"\uD83D\uD83D", r#"ɵɵtext(1,"a\uD83D\uD83Db");"#),
        (r"\uD83D\u{DE00}", r#"ɵɵtext(1,"a\uD83D\uDE00b");"#),
    ] {
        assert_eq!(text_of(escape, '\''), expected, "{escape:?}");
        assert_eq!(text_of(escape, '`'), expected, "{escape:?}");
    }
    let code = compile(r#"'<p title="x\uD83Dy">a</p>'"#);
    assert!(code.contains(r#"consts:[["title","x\uD83Dy"]]"#), "{code}");
}

/// The message ids hash the text Angular reads; `TextEncoder` writes a lone surrogate
/// as U+FFFD.
#[test]
fn i18n_message_ids() {
    for (literal, id) in [
        ("'<p i18n>a\\\r\nb</p>'", "7644962709890836549"),
        (r"'<p i18n>a\400b</p>'", "2735989238855312684"),
        (r"'<p i18n>a\uD83Db</p>'", "3477124521808493947"),
        ("'<p>{a, select, x {X\\\r\ny}}</p>'", "7292333455433783452"),
    ] {
        let code = compile(literal);
        assert!(code.contains(&format!("MSG_EXTERNAL_{id}$$")), "{literal:?}: {code}");
    }
}

#[test]
fn source_locations() {
    let options = TransformOptions {
        enable_template_source_locations: true,
        root_dirs: Some(vec!["/w".to_string()]),
        ..Default::default()
    };
    for (escape, expected) in [
        ("\\uD83D\\uDE00".to_string(), "[[0,90,3,13],[2,111,3,34]]"),
        (r"\uD83D".to_string(), "[[0,90,3,13],[2,105,3,28]]"),
        (r"\uDE00\uD83D".to_string(), "[[0,90,3,13],[2,111,3,34]]"),
        (r"\101".to_string(), "[[0,90,3,13],[2,103,3,26]]"),
        (r"\400".to_string(), "[[0,90,3,13],[2,103,3,26]]"),
        (r"\777".to_string(), "[[0,90,3,13],[2,103,3,26]]"),
        (r"\8".to_string(), "[[0,90,3,13],[2,101,3,24]]"),
        // NUL ends Angular's template: only the `<p>` is left.
        (r"\00".to_string(), "[[0,90,3,13]]"),
        ("\\\n\\n".to_string(), "[[0,90,3,13],[2,103,4,7]]"),
        ("\\\u{2028}".to_string(), "[[0,90,3,13],[2,101,3,24]]"),
        ("\\\r\n".to_string(), "[[0,90,3,13],[2,102,4,5]]"),
    ] {
        let literal = format!("'<p>a{escape}b</p><b>x</b>'");
        let (code, diagnostics) = compile_with(&literal, &options);
        assert!(diagnostics.is_empty(), "{literal:?}: {diagnostics:?}");
        let call = format!(r#"attachSourceLocations("cut.ts",{expected});"#);
        assert!(code.contains(&call), "{literal:?}: {code}");
    }
}

/// An octal escape is a syntax error in a template literal. oxc reports it, and
/// like ngtsc (which reports TS1487) the template is still compiled, as Angular's
/// cursor reads it.
#[test]
fn octal_escape_in_a_template_literal() {
    let (code, diagnostics) = compile_with("`<p>a\\101b</p>`", &TransformOptions::default());
    assert!(code.contains(r#"ɵɵtext(1,"aAb");"#), "{code}");
    assert_eq!(diagnostics, ["Bad escape sequence in untagged template literal @"]);

    let (_, diagnostics) = compile_with("`<p>\\101</p>{{ a + }}`", &TransformOptions::default());
    assert_eq!(
        diagnostics,
        [
            "Bad escape sequence in untagged template literal @",
            "Unexpected end of expression:  a +  at the end of the expression [ a + ] @/w/cut.ts:4:25",
        ]
    );
}

/// ngc's message holds the lone code unit, which reads as U+FFFD once written out as
/// UTF-8; ours shows U+FFFD. A column counts the lone surrogate as one unit.
#[test]
fn lone_surrogate_in_error_messages() {
    for (literal, expected) in [
        (
            r#"'<p>{{ "\uD83D" b }}</p>'"#,
            "Unexpected token 'b' at column 6 in [ \"\u{FFFD}\" b ] @/w/cut.ts:4:17",
        ),
        (
            r#"'<p>{{ "\uD83D" }}{{ a b }}</p>'"#,
            "Unexpected token 'b' at column 4 in [ a b ] @/w/cut.ts:4:31",
        ),
        (
            r#"'<p [title]="\'\uD83D\uD83D\' b">x</p>'"#,
            "Unexpected token 'b' at column 6 in ['\u{FFFD}\u{FFFD}' b] @/w/cut.ts:4:26",
        ),
        (
            r"'<p>\uD83D{{ a b }}</p>'",
            "Unexpected token 'b' at column 4 in [ a b ] @/w/cut.ts:4:23",
        ),
        (
            r"'<p>x</q\uD83D>'",
            "Unexpected closing tag \"q\u{FFFD}\". It may happen when the tag has already been \
             closed by another tag. For more info see \
             https://www.w3.org/TR/html5/syntax.html#closing-elements-that-have-implied-end-tags \
             @/w/cut.ts:4:18",
        ),
    ] {
        let (_, diagnostics) = compile_with(literal, &TransformOptions::default());
        assert_eq!(diagnostics, [expected], "{literal:?}");
    }
    // A bare lone surrogate is an unexpected character to Angular's lexer, as `@` or
    // `é` is: the parser reports the error token, then the lexer error itself.
    let (_, diagnostics) = compile_with(r"'<p>{{ a \uD83D }}</p>'", &TransformOptions::default());
    assert_eq!(
        diagnostics,
        [
            "Unexpected token 'Lexer Error: Unexpected character [\u{FFFD}] at column 4 in \
             expression [ a \u{FFFD} ]' at column 5 in [ a \u{FFFD} ] @/w/cut.ts:4:17",
            "Lexer Error: Unexpected character [\u{FFFD}] at column 4 in expression [ a \u{FFFD} ] \
             at the end of the expression [ a \u{FFFD} ] @/w/cut.ts:4:17",
        ]
    );
}

/// Angular's `sanitizeIdentifier` (`/\W/g`) writes one `_` for a lone code unit.
#[test]
fn lone_surrogate_in_names() {
    let code = compile(r#"'<p (cl\uD83Dk)="a = 1">x</p>'"#);
    assert!(code.contains("functionCut_Template_p_cl_k_0_listener()"), "{code}");
    let code = compile(r#"'<p\uD83D *ngIf="a">x</p\uD83D>'"#);
    assert!(code.contains("functionCut_p__0_Template(rf,ctx)"), "{code}");
    let code = compile(r#"'<p i18n="@@a\uD83Db">x</p>'"#);
    assert!(code.contains("MSG_EXTERNAL_a_b$$"), "{code}");
}
