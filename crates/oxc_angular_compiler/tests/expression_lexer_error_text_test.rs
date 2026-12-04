//! The expression lexer works as Angular's: its errors are error tokens with Angular's
//! text (`Lexer Error: ... at column N in expression [input]`, N in UTF-16 units), and
//! the parser reports each one when it reaches it, as Angular's does (so the count and
//! the order follow the parse). Numbers and strings read as Angular reads them.

use std::collections::HashMap;

use oxc_allocator::Allocator;
use oxc_angular_compiler::parser::expression::{Lexer, TokenType};
use oxc_angular_compiler::{ResolvedResources, TransformOptions, transform_angular_file};

/// A template and each error it gives: the message (without Angular's `Parser Error: `
/// prefix and ` in file@line:col` suffix) and the `line:column` in the `templateUrl` file.
type Case = (&'static str, &'static [(&'static str, &'static str)]);

/// Each error, in order, `parseTemplate` from `@angular/compiler` 22.3.0 gives for the
/// template.
const ANGULAR_ERRORS: &[Case] = &[
    (
        "<p [x]=\"a ~ b\"></p>",
        &[
            (
                "Unexpected token 'Lexer Error: Unexpected character [~] at column 3 in expression [a ~ b]' at column 4 in [a ~ b]",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [~] at column 3 in expression [a ~ b] at the end of the expression [a ~ b]",
                "1:9",
            ),
        ],
    ),
    (
        "{{ a ~ b }}",
        &[
            (
                "Unexpected token 'Lexer Error: Unexpected character [~] at column 4 in expression [ a ~ b ]' at column 5 in [ a ~ b ]",
                "1:1",
            ),
            (
                "Lexer Error: Unexpected character [~] at column 4 in expression [ a ~ b ] at the end of the expression [ a ~ b ]",
                "1:1",
            ),
        ],
    ),
    (
        "<p (click)=\"a ~ b\"></p>",
        &[
            (
                "Unexpected token 'Lexer Error: Unexpected character [~] at column 3 in expression [a ~ b]' at column 4 in [a ~ b]",
                "1:13",
            ),
            (
                "Lexer Error: Unexpected character [~] at column 3 in expression [a ~ b] at the end of the expression [a ~ b]",
                "1:13",
            ),
        ],
    ),
    (
        "<p *ngIf=\"a ~ b\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Unexpected character [~] at column 3 in expression [a ~ b], expected identifier, keyword, or string at column 4 in [a ~ b]",
                "1:4",
            ),
            (
                "Lexer Error: Unexpected character [~] at column 3 in expression [a ~ b] at the end of the expression [a ~ b]",
                "1:4",
            ),
        ],
    ),
    (
        "@if (a ~ b) {x}",
        &[
            (
                "Unexpected token 'Lexer Error: Unexpected character [~] at column 3 in expression [a ~ b]' at column 4 in [a ~ b]",
                "1:6",
            ),
            (
                "Lexer Error: Unexpected character [~] at column 3 in expression [a ~ b] at the end of the expression [a ~ b]",
                "1:6",
            ),
        ],
    ),
    (
        "{a ~ b, plural, =0 {x}}",
        &[
            (
                "Unexpected token 'Lexer Error: Unexpected character [~] at column 3 in expression [a ~ b]' at column 4 in [a ~ b]",
                "1:2",
            ),
            (
                "Lexer Error: Unexpected character [~] at column 3 in expression [a ~ b] at the end of the expression [a ~ b]",
                "1:2",
            ),
        ],
    ),
    (
        "<p [x]=\"a + #\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Invalid character [#] at column 4 in expression [a + #] at column 5 in [a + #]",
                "1:9",
            ),
            (
                "Lexer Error: Invalid character [#] at column 4 in expression [a + #] at the end of the expression [a + #]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"#\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Invalid character [#] at column 0 in expression [#] at column 1 in [#]",
                "1:9",
            ),
            (
                "Lexer Error: Invalid character [#] at column 0 in expression [#] at column 1 in [#]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"1_\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Invalid numeric separator at column 1 in expression [1_] at column 2 in [1_]",
                "1:9",
            ),
            (
                "Lexer Error: Invalid numeric separator at column 1 in expression [1_] at column 2 in [1_]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"1__0\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Invalid numeric separator at column 1 in expression [1__0] at column 2 in [1__0]",
                "1:9",
            ),
            (
                "Lexer Error: Invalid numeric separator at column 1 in expression [1__0] at column 2 in [1__0]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"1._5\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Invalid numeric separator at column 2 in expression [1._5] at column 3 in [1._5]",
                "1:9",
            ),
            (
                "Lexer Error: Invalid numeric separator at column 2 in expression [1._5] at the end of the expression [1._5]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"'abc\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Unterminated quote at column 4 in expression ['abc] at column 5 in ['abc]",
                "1:9",
            ),
            (
                "Lexer Error: Unterminated quote at column 4 in expression ['abc] at the end of the expression ['abc]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"&quot;abc\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Unterminated quote at column 4 in expression [\"abc] at column 5 in [\"abc]",
                "1:9",
            ),
            (
                "Lexer Error: Unterminated quote at column 4 in expression [\"abc] at the end of the expression [\"abc]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"'\\u12'\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Invalid unicode escape [\\u12'] at column 2 in expression ['\\u12'] at column 3 in ['\\u12']",
                "1:9",
            ),
            (
                "Lexer Error: Invalid unicode escape [\\u12'] at column 2 in expression ['\\u12'] at column 7 in ['\\u12']",
                "1:9",
            ),
            (
                "Lexer Error: Unterminated quote at column 6 in expression ['\\u12'] at the end of the expression ['\\u12']",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"'\\u{41}'\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Invalid unicode escape [\\u{41}] at column 2 in expression ['\\u{41}'] at column 3 in ['\\u{41}']",
                "1:9",
            ),
            (
                "Lexer Error: Invalid unicode escape [\\u{41}] at column 2 in expression ['\\u{41}'] at column 4 in ['\\u{41}']",
                "1:9",
            ),
            (
                "Lexer Error: Unterminated quote at column 8 in expression ['\\u{41}'] at the end of the expression ['\\u{41}']",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"'\\u'\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Invalid unicode escape [\\u'] at column 2 in expression ['\\u'] at column 3 in ['\\u']",
                "1:9",
            ),
            (
                "Lexer Error: Invalid unicode escape [\\u'] at column 2 in expression ['\\u'] at column 5 in ['\\u']",
                "1:9",
            ),
            (
                "Lexer Error: Unterminated quote at column 4 in expression ['\\u'] at the end of the expression ['\\u']",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"'a\\\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Unterminated quote at column 4 in expression ['a\\] at column 5 in ['a\\]",
                "1:9",
            ),
            (
                "Lexer Error: Unterminated quote at column 4 in expression ['a\\] at the end of the expression ['a\\]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"\u{e9} +\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Unexpected character [\u{e9}] at column 1 in expression [\u{e9} +] at column 2 in [\u{e9} +]",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [\u{e9}] at column 1 in expression [\u{e9} +] at column 3 in [\u{e9} +]",
                "1:9",
            ),
        ],
    ),
    (
        "{\u{e9} +, plural, =0 {x}}",
        &[
            (
                "Unexpected token Lexer Error: Unexpected character [\u{e9}] at column 1 in expression [\u{e9} +] at column 2 in [\u{e9} +]",
                "1:2",
            ),
            (
                "Lexer Error: Unexpected character [\u{e9}] at column 1 in expression [\u{e9} +] at column 3 in [\u{e9} +]",
                "1:2",
            ),
        ],
    ),
    (
        "<p [x]=\"a.\u{e9}\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Unexpected character [\u{e9}] at column 3 in expression [a.\u{e9}], expected identifier or keyword at column 4 in [a.\u{e9}]",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [\u{e9}] at column 3 in expression [a.\u{e9}] at the end of the expression [a.\u{e9}]",
                "1:9",
            ),
            ("Expected identifier for property access at column 2 in [a.\u{e9}]", "1:9"),
        ],
    ),
    (
        "<p [x]=\"\u{65e5}\u{672c}\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Unexpected character [\u{65e5}] at column 1 in expression [\u{65e5}\u{672c}] at column 2 in [\u{65e5}\u{672c}]",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [\u{65e5}] at column 1 in expression [\u{65e5}\u{672c}] at column 3 in [\u{65e5}\u{672c}]",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [\u{672c}] at column 2 in expression [\u{65e5}\u{672c}] at the end of the expression [\u{65e5}\u{672c}]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"`${a b`\"></p>",
        &[
            ("Missing expected } at column 6 in [`${a b`]", "1:9"),
            (
                "Lexer Error: Unterminated template literal at column 7 in expression [`${a b`] at the end of the expression [`${a b`]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"`a\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Unterminated template literal at column 2 in expression [`a] at column 3 in [`a]",
                "1:9",
            ),
            (
                "Lexer Error: Unterminated template literal at column 2 in expression [`a] at the end of the expression [`a]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"`${a}\"></p>",
        &[(
            "Lexer Error: Unterminated template literal at column 5 in expression [`${a}] at column 6 in [`${a}]",
            "1:9",
        )],
    ),
    (
        "<p [x]=\"`${a ~}b`\"></p>",
        &[
            ("Missing expected } at column 7 in [`${a ~}b`]", "1:9"),
            (
                "Lexer Error: Unexpected character [~] at column 6 in expression [`${a ~}b`] at the end of the expression [`${a ~}b`]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"1.e\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Invalid exponent at column 2 in expression [1.e] at column 3 in [1.e]",
                "1:9",
            ),
            (
                "Lexer Error: Invalid exponent at column 2 in expression [1.e] at the end of the expression [1.e]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"1e\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Invalid exponent at column 1 in expression [1e] at column 2 in [1e]",
                "1:9",
            ),
            (
                "Lexer Error: Invalid exponent at column 1 in expression [1e] at the end of the expression [1e]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"1e+\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Invalid exponent at column 2 in expression [1e+] at column 3 in [1e+]",
                "1:9",
            ),
            (
                "Lexer Error: Invalid exponent at column 2 in expression [1e+] at the end of the expression [1e+]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"1ex\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Invalid exponent at column 1 in expression [1ex] at column 2 in [1ex]",
                "1:9",
            ),
            (
                "Lexer Error: Invalid exponent at column 1 in expression [1ex] at column 3 in [1ex]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"..\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Unexpected character [.] at column 2 in expression [..] at column 3 in [..]",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [.] at column 2 in expression [..] at the end of the expression [..]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"a..b\"></p>",
        &[
            (
                "Unexpected token 'Lexer Error: Unexpected character [.] at column 3 in expression [a..b]' at column 4 in [a..b]",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [.] at column 3 in expression [a..b] at the end of the expression [a..b]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"@\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Unexpected character [@] at column 1 in expression [@] at column 2 in [@]",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [@] at column 1 in expression [@] at the end of the expression [@]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"\\\\\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Unexpected character [\\] at column 1 in expression [\\\\] at column 2 in [\\\\]",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [\\] at column 1 in expression [\\\\] at column 3 in [\\\\]",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [\\] at column 2 in expression [\\\\] at the end of the expression [\\\\]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"a ~ b ~ c\"></p>",
        &[
            (
                "Unexpected token 'Lexer Error: Unexpected character [~] at column 3 in expression [a ~ b ~ c]' at column 4 in [a ~ b ~ c]",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [~] at column 3 in expression [a ~ b ~ c] at column 8 in [a ~ b ~ c]",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [~] at column 7 in expression [a ~ b ~ c] at the end of the expression [a ~ b ~ c]",
                "1:9",
            ),
        ],
    ),
    (
        "<p (x)=\"a ~ b; c ~ d\"></p>",
        &[
            (
                "Unexpected token 'Lexer Error: Unexpected character [~] at column 3 in expression [a ~ b; c ~ d]' at column 4 in [a ~ b; c ~ d]",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [~] at column 3 in expression [a ~ b; c ~ d] at column 6 in [a ~ b; c ~ d]",
                "1:9",
            ),
            ("Unexpected token ; at column 6 in [a ~ b; c ~ d]", "1:9"),
            (
                "Unexpected token 'Lexer Error: Unexpected character [~] at column 10 in expression [a ~ b; c ~ d]' at column 11 in [a ~ b; c ~ d]",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [~] at column 10 in expression [a ~ b; c ~ d] at the end of the expression [a ~ b; c ~ d]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"f(a, ~, b)\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Unexpected character [~] at column 6 in expression [f(a, ~, b)] at column 7 in [f(a, ~, b)]",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [~] at column 6 in expression [f(a, ~, b)] at column 9 in [f(a, ~, b)]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"a ~ b // c\"></p>",
        &[
            (
                "Unexpected token 'Lexer Error: Unexpected character [~] at column 3 in expression [a ~ b ]' at column 4 in [a ~ b // c]",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [~] at column 3 in expression [a ~ b ] at the end of the expression [a ~ b // c]",
                "1:9",
            ),
        ],
    ),
    (
        "<p (click)=\"a = 1_; b ~\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Invalid numeric separator at column 5 in expression [a = 1_; b ~] at column 6 in [a = 1_; b ~]",
                "1:13",
            ),
            (
                "Lexer Error: Invalid numeric separator at column 5 in expression [a = 1_; b ~] at column 9 in [a = 1_; b ~]",
                "1:13",
            ),
            (
                "Unexpected token 'Lexer Error: Unexpected character [~] at column 11 in expression [a = 1_; b ~]' at column 12 in [a = 1_; b ~]",
                "1:13",
            ),
            (
                "Lexer Error: Unexpected character [~] at column 11 in expression [a = 1_; b ~] at the end of the expression [a = 1_; b ~]",
                "1:13",
            ),
        ],
    ),
    ("<p [x]=\"0x10\"></p>", &[("Unexpected token 'x10' at column 2 in [0x10]", "1:9")]),
    ("<p [x]=\"0b11\"></p>", &[("Unexpected token 'b11' at column 2 in [0b11]", "1:9")]),
    (
        "<p [x]=\"/abc\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Unterminated regular expression at column 4 in expression [/abc] at column 5 in [/abc]",
                "1:9",
            ),
            (
                "Lexer Error: Unterminated regular expression at column 4 in expression [/abc] at the end of the expression [/abc]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"/a/xq\"></p>",
        &[
            (
                "Unsupported regular expression flag \"x\". The supported flags are: \"d\", \"g\", \"i\", \"m\", \"s\", \"u\", \"v\", \"y\" at the end of the expression [/a/xq]",
                "1:9",
            ),
            (
                "Unsupported regular expression flag \"q\". The supported flags are: \"d\", \"g\", \"i\", \"m\", \"s\", \"u\", \"v\", \"y\" at the end of the expression [/a/xq]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"/a/gg\"></p>",
        &[("Duplicate regular expression flag \"g\" at the end of the expression [/a/gg]", "1:9")],
    ),
    ("<p [x]=\"typeof /a/\"></p>", &[("Unexpected token / at column 8 in [typeof /a/]", "1:9")]),
    (
        "<p [x]=\"a ~ (b\"></p>",
        &[
            (
                "Unexpected token 'Lexer Error: Unexpected character [~] at column 3 in expression [a ~ (b]' at column 4 in [a ~ (b]",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [~] at column 3 in expression [a ~ (b] at column 6 in [a ~ (b]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"a\u{a0}~\"></p>",
        &[
            (
                "Unexpected token 'Lexer Error: Unexpected character [~] at column 3 in expression [a\u{a0}~]' at column 4 in [a\u{a0}~]",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [~] at column 3 in expression [a\u{a0}~] at the end of the expression [a\u{a0}~]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"a\u{2028}b\"></p>",
        &[
            (
                "Unexpected token 'Lexer Error: Unexpected character [\u{2028}] at column 2 in expression [a\u{2028}b]' at column 3 in [a\u{2028}b]",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [\u{2028}] at column 2 in expression [a\u{2028}b] at column 3 in [a\u{2028}b]",
                "1:9",
            ),
        ],
    ),
    (
        "@defer (on ~) {x}",
        &[(
            "Unexpected token \"Lexer Error: Unexpected character [~] at column 1 in expression [~]\"",
            "1:13",
        )],
    ),
    ("@defer (on 1e21) {x}", &[("Unexpected token \"1e+21\"", "1:12")]),
    ("@defer (on 100000000000000000000000) {x}", &[("Unexpected token \"1e+23\"", "1:12")]),
    ("@defer (on `abc`) {x}", &[("Unexpected token \"abc\"", "1:12")]),
    (
        "<p *ngFor=\"let x of a ~ b\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Unexpected character [~] at column 12 in expression [let x of a ~ b], expected identifier, keyword, or string at column 13 in [let x of a ~ b]",
                "1:4",
            ),
            (
                "Lexer Error: Unexpected character [~] at column 12 in expression [let x of a ~ b] at the end of the expression [let x of a ~ b]",
                "1:4",
            ),
        ],
    ),
    (
        "@let v = a ~ b;",
        &[
            (
                "Unexpected token 'Lexer Error: Unexpected character [~] at column 3 in expression [a ~ b]' at column 4 in [a ~ b]",
                "1:10",
            ),
            (
                "Lexer Error: Unexpected character [~] at column 3 in expression [a ~ b] at the end of the expression [a ~ b]",
                "1:10",
            ),
        ],
    ),
    (
        "<p x=\"{{a ~ b}}\"></p>",
        &[
            (
                "Unexpected token 'Lexer Error: Unexpected character [~] at column 3 in expression [a ~ b]' at column 4 in [a ~ b]",
                "1:7",
            ),
            (
                "Lexer Error: Unexpected character [~] at column 3 in expression [a ~ b] at the end of the expression [a ~ b]",
                "1:7",
            ),
        ],
    ),
    // `\u` with fewer than four digits at the end still reads, and the lexer moves on
    // five places, past the end of the input.
    (
        "<p [x]=\"'\\u41\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Unterminated quote at column 7 in expression ['\\u41] at column 8 in ['\\u41]",
                "1:9",
            ),
            (
                "Lexer Error: Unterminated quote at column 7 in expression ['\\u41] at the end of the expression ['\\u41]",
                "1:9",
            ),
        ],
    ),
    // A lexer error token is a parameter's first token, so the parameter's text starts
    // with the space after the bad character, which Angular's `TIME_PATTERN` rejects.
    ("@defer (on timer(~ 1)) {x}", &[("Could not parse time value of trigger \"timer\"", "1:12")]),
    ("@defer (on timer(é 1)) {x}", &[("Could not parse time value of trigger \"timer\"", "1:12")]),
    ("@defer (on idle(~ 1)) {x}", &[("Could not parse time value of trigger \"idle\"", "1:12")]),
];

/// Templates where ours knowingly differs from Angular 22.3.0, with what ours reports.
const KNOWN_DIFFERENCES: &[Case] = &[
    // Angular reads the halves of `😀` one at a time, and prints each as a lone
    // surrogate (which a terminal shows as U+FFFD); a Rust string holds U+FFFD.
    (
        "<p [x]=\"a + \u{1f600}\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Unexpected character [\u{fffd}] at column 5 in expression [a + \u{1f600}] at column 6 in [a + \u{1f600}]",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [\u{fffd}] at column 5 in expression [a + \u{1f600}] at the end of the expression [a + \u{1f600}]",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [\u{fffd}] at column 6 in expression [a + \u{1f600}] at the end of the expression [a + \u{1f600}]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"'\\u12\u{1f600}'\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Invalid unicode escape [\\u12\u{1f600}] at column 2 in expression ['\\u12\u{1f600}'] at column 3 in ['\\u12\u{1f600}']",
                "1:9",
            ),
            (
                "Lexer Error: Invalid unicode escape [\\u12\u{1f600}] at column 2 in expression ['\\u12\u{1f600}'] at column 7 in ['\\u12\u{1f600}']",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [\u{fffd}] at column 6 in expression ['\\u12\u{1f600}'] at the end of the expression ['\\u12\u{1f600}']",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [\u{fffd}] at column 7 in expression ['\\u12\u{1f600}'] at the end of the expression ['\\u12\u{1f600}']",
                "1:9",
            ),
            (
                "Lexer Error: Unterminated quote at column 8 in expression ['\\u12\u{1f600}'] at the end of the expression ['\\u12\u{1f600}']",
                "1:9",
            ),
        ],
    ),
    // A token holding a lone surrogate: Angular's message holds the code unit, which
    // ngc's UTF-8 output prints as U+FFFD; a Rust string holds U+FFFD, as above.
    (
        "@let v = 1'\\uD83D';",
        &[("Unexpected token '\u{fffd}' at column 2 in [1'\\uD83D']", "1:10")],
    ),
    (
        "@if (?? |'\\uD83D' '\\u12') {x}",
        &[
            ("Unexpected token ?? at column 1 in [?? |'\\uD83D' '\\u12']", "1:6"),
            (
                "Unexpected token \u{fffd}, expected identifier or keyword at column 5 in [?? |'\\uD83D' '\\u12']",
                "1:6",
            ),
            (
                "Lexer Error: Invalid unicode escape [\\u12'] at column 15 in expression [?? |'\\uD83D' '\\u12'] at the end of the expression [?? |'\\uD83D' '\\u12']",
                "1:6",
            ),
            (
                "Lexer Error: Unterminated quote at column 19 in expression [?? |'\\uD83D' '\\u12'] at the end of the expression [?? |'\\uD83D' '\\u12']",
                "1:6",
            ),
        ],
    ),
    (
        "@defer (on b'\\uD83D') {x}",
        &[("Unexpected token \"\u{fffd}\"", "1:13"), ("Unexpected token \"\u{fffd}\"", "1:13")],
    ),
    ("@defer (on '\\uD83D'+) {x}", &[("Unexpected token \"\u{fffd}\"", "1:12")]),
    // Angular's parser does not check that `u` and `v` go together; ours keeps the
    // error it reported before.
    (
        "<p [x]=\"/a/uv\"></p>",
        &[(
            "Regular expression flags 'u' and 'v' cannot be used together at column 4 in [/a/uv]",
            "1:9",
        )],
    ),
    (
        "<p [x]=\"/a/uv + b\"></p>",
        &[(
            "Regular expression flags 'u' and 'v' cannot be used together at column 4 in [/a/uv + b]",
            "1:9",
        )],
    ),
    // Angular reads a line break inside a regex as part of it, and ngc then emits
    // invalid JavaScript (`/a\nb/`) with no error. We report the regex as unterminated,
    // as we did before. The HTML parser turns CRLF into LF first.
    (
        "<p [x]=\"/a\nb/\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Unterminated regular expression at column 2 in expression [/a\nb/] at column 3 in [/a\nb/]",
                "1:9",
            ),
            (
                "Lexer Error: Unterminated regular expression at column 2 in expression [/a\nb/] at column 5 in [/a\nb/]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"/a\\\r\nb/\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Unterminated regular expression at column 3 in expression [/a\\\nb/] at column 4 in [/a\\\nb/]",
                "1:9",
            ),
            (
                "Lexer Error: Unterminated regular expression at column 3 in expression [/a\\\nb/] at the end of the expression [/a\\\nb/]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"/[a\u{2028}]/\"></p>",
        &[
            (
                "Unexpected token Lexer Error: Unterminated regular expression at column 3 in expression [/[a\u{2028}]/] at column 4 in [/[a\u{2028}]/]",
                "1:9",
            ),
            (
                "Lexer Error: Unterminated regular expression at column 3 in expression [/[a\u{2028}]/] at column 6 in [/[a\u{2028}]/]",
                "1:9",
            ),
            (
                "Lexer Error: Unexpected character [\u{2028}] at column 4 in expression [/[a\u{2028}]/] at the end of the expression [/[a\u{2028}]/]",
                "1:9",
            ),
        ],
    ),
];

/// Each error `template` gives through a `templateUrl`: its message and `line:column`.
fn errors(template: &str) -> Vec<(String, String)> {
    let source = "import { Component } from '@angular/core';
@Component({ selector: 'x-cut', templateUrl: './cut.html' })
export class Cut { value = 1 }
";
    let mut templates = HashMap::new();
    templates.insert("./cut.html".to_string(), template.to_string());
    let resources = ResolvedResources { templates, styles: HashMap::new() };
    let allocator = Allocator::default();
    let options = TransformOptions::default();
    transform_angular_file(&allocator, "/x/cut.ts", source, Some(&options), Some(&resources))
        .diagnostics
        .iter()
        .map(|diagnostic| {
            let help = diagnostic.help.as_deref().unwrap_or_default();
            let position = help.strip_prefix("./cut.html:").unwrap_or(help);
            (diagnostic.message.to_string(), position.to_string())
        })
        .collect()
}

fn mismatches(cases: &[Case]) -> Vec<String> {
    cases
        .iter()
        .filter_map(|(template, expected)| {
            let expected: Vec<(String, String)> =
                expected.iter().map(|(m, at)| (m.to_string(), at.to_string())).collect();
            let actual = errors(template);
            (actual != expected)
                .then(|| format!("{template:?}\n  expected: {expected:?}\n  actual:   {actual:?}"))
        })
        .collect()
}

#[test]
fn lexer_errors_match_angular() {
    let mismatches = mismatches(ANGULAR_ERRORS);
    assert!(
        mismatches.is_empty(),
        "{} of {}:\n{}",
        mismatches.len(),
        ANGULAR_ERRORS.len(),
        mismatches.join("\n")
    );
}

#[test]
fn lexer_errors_that_knowingly_differ_from_angular() {
    let mismatches = mismatches(KNOWN_DIFFERENCES);
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

/// The value of the only token of `text`, which must be a number.
fn number(text: &str) -> f64 {
    let allocator = Allocator::default();
    let tokens = Lexer::new(&allocator, text).tokenize();
    let [token] = tokens.as_slice() else { panic!("{text:?}: {} tokens", tokens.len()) };
    assert_eq!(token.token_type, TokenType::Number, "{text:?}");
    assert_eq!((token.index, token.end), (0, u32::try_from(text.len()).unwrap()), "{text:?}");
    token.num_value
}

/// Numbers read as Angular's `parseInt` / `parseFloat` read them.
#[test]
fn numbers_read_like_javascript() {
    for (text, value) in [
        ("100000000000000000000000", 1e23),
        ("123456789012345678901234567890", 1.234_567_890_123_456_8e29),
        ("9007199254740993", 9_007_199_254_740_992.0),
        ("007", 7.0),
        ("1_000", 1000.0),
        ("1_000.5_5", 1000.55),
        ("0.1", 0.1),
        (".5", 0.5),
        ("1.", 1.0),
        ("1e21", 1e21),
        ("1e400", f64::INFINITY),
        ("5e-324", 5e-324),
        // `parseFloat` reads the longest prefix that is a number.
        ("1.2.3", 1.2),
        ("1e5e5", 1e5),
        ("1e5.5", 1e5),
        ("1.e5", 1e5),
    ] {
        assert_eq!(number(text), value, "{text:?}");
    }
}

/// Angular has no hexadecimal, octal or binary numbers: `0x10` is `0`, then `x10`.
#[test]
fn no_radix_prefixes() {
    let allocator = Allocator::default();
    for (text, rest) in [("0x10", "x10"), ("0b11", "b11"), ("0o7", "o7")] {
        let tokens = Lexer::new(&allocator, text).tokenize();
        assert_eq!(tokens.len(), 2, "{text:?}");
        assert_eq!((tokens[0].token_type, tokens[0].num_value), (TokenType::Number, 0.0));
        assert_eq!(
            (tokens[1].token_type, tokens[1].str_value.as_str()),
            (TokenType::Identifier, rest)
        );
    }
}

/// The text of the only token of `text`, a string.
fn string(text: &str) -> String {
    let allocator = Allocator::default();
    let tokens = Lexer::new(&allocator, text).tokenize();
    let [token] = tokens.as_slice() else { panic!("{text:?}: {} tokens", tokens.len()) };
    assert_eq!(token.token_type, TokenType::String, "{text:?}");
    token.str_value.to_string()
}

/// Only `\n`, `\f`, `\r`, `\t`, `\v` and `\uXXXX` are escapes in Angular; any other
/// character after a backslash stands for itself.
#[test]
fn string_escapes_like_angular() {
    for (text, value) in [
        (r"'\x41'", "x41"),
        (r"'\b\0'", "b0"),
        (r"'\q\\\''", "q\\'"),
        (r"'\n\f\r\t\v'", "\n\u{c}\r\t\u{b}"),
        (r"'\u0041'", "A"),
        (r"'\uD83D\uDE00'", "\u{1F600}"),
        ("'\\\u{1F600}'", "\u{1F600}"),
    ] {
        assert_eq!(string(text), value, "{text:?}");
    }
}

/// The compiled code of a component whose `templateUrl` is `template`.
fn compiled(template: &str) -> String {
    let source = "import { Component } from '@angular/core';
@Component({ selector: 'x-cut', templateUrl: './cut.html' })
export class Cut { a = 1 }
";
    let mut templates = HashMap::new();
    templates.insert("./cut.html".to_string(), template.to_string());
    let resources = ResolvedResources { templates, styles: HashMap::new() };
    let allocator = Allocator::default();
    let options = TransformOptions::default();
    let result =
        transform_angular_file(&allocator, "/x/cut.ts", source, Some(&options), Some(&resources));
    assert!(result.diagnostics.is_empty(), "{template:?}: {:?}", result.diagnostics);
    result.code
}

/// Number and string literals compile to what `ngc` 22.3.0 emits for them (its
/// `ɵɵdomProperty("x", value)`, spaces aside).
#[test]
fn literals_compile_like_ngc() {
    for (expression, value) in [
        ("100000000000000000000000", "1e+23"),
        ("123456789012345678901234567890", "1.2345678901234568e+29"),
        ("1.2.3", "1.2"),
        ("1e5e5", "100000"),
        ("1_000.5_5", "1000.55"),
        (r"'\x41'", "\"x41\""),
        (r"'\b\0'", "\"b0\""),
        (r"'\uD83D\uDE00'", r#""\uD83D\uDE00""#),
        (r"'\uD83D'", r#""\uD83D""#),
        (r"`a\x41${a}\u0041`", "`ax41${ctx.a}A`"),
        // A lone surrogate in a template literal part: the TypeScript printer writes the
        // raw text as is, and its UTF-8 output turns the lone code unit into U+FFFD.
        (r"`\uD83D`", "`\u{fffd}`"),
        (r"`a\uD83D${a}b`", "`a\u{fffd}${ctx.a}b`"),
        (r"`${a}\uD83D${a}`", "`${ctx.a}\u{fffd}${ctx.a}`"),
        (r"`A${a}\uD83D`", "`A${ctx.a}\u{fffd}`"),
        (r"a`\uD83D`", "ctx.a`\u{fffd}`"),
        (r"a`a${a}\uD83D`", "ctx.a`a${ctx.a}\u{fffd}`"),
        ("a ? /x/ : 1", "(ctx.a? /x/: 1)"),
    ] {
        let code = compiled(&format!("<p [x]=\"{expression}\"></p>"));
        let expected = format!("\u{275}\u{275}domProperty(\"x\",{value})");
        assert!(code.contains(&expected), "{expression}: expected {expected} in\n{code}");
    }
}
