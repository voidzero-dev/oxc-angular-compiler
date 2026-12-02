//! The expression parser reports errors with Angular's text, count and order: each
//! message ends with Angular's location (`at column N in [input]`, with N counted in
//! UTF-16 units, or `at the end of the expression [input]`), a token that starts no
//! expression is reported where Angular's `parsePrimary` reports it, and recovery
//! skips the tokens Angular's `skip` skips.

use std::collections::HashMap;

use oxc_allocator::Allocator;
use oxc_angular_compiler::{ResolvedResources, TransformOptions, transform_angular_file};

/// A template and each error it gives: the message (without Angular's `Parser Error: `
/// prefix and ` in file@line:col` suffix) and the `line:column` in the `templateUrl` file.
type Case = (&'static str, &'static [(&'static str, &'static str)]);

/// Each error, in order, `parseTemplate` from `@angular/compiler` 22.3.0 gives for the
/// template.
const ANGULAR_ERRORS: &[Case] = &[
    (
        "<p [x]=\"a(\"></p>",
        &[
            ("Unexpected end of expression: a( at the end of the expression [a(]", "1:9"),
            ("Missing expected ) at the end of the expression [a(]", "1:9"),
        ],
    ),
    (
        "<p [x]=\"true ?\"></p>",
        &[
            ("Unexpected end of expression: true ? at the end of the expression [true ?]", "1:9"),
            (
                "Conditional expression true ? requires all 3 expressions at the end of the expression [true ?]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"a[\"></p>",
        &[
            ("Unexpected end of expression: a[ at the end of the expression [a[]", "1:9"),
            ("Key access cannot be empty at the end of the expression [a[]", "1:9"),
            ("Missing expected ] at the end of the expression [a[]", "1:9"),
        ],
    ),
    (
        "<p [x]=\"a ?\"></p>",
        &[
            ("Unexpected end of expression: a ? at the end of the expression [a ?]", "1:9"),
            (
                "Conditional expression a ? requires all 3 expressions at the end of the expression [a ?]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"value | 1\"></p>",
        &[("Unexpected token 1, expected identifier or keyword at column 9 in [value | 1]", "1:9")],
    ),
    (
        "<p [x]=\"a = 1\"></p>",
        &[("Bindings cannot contain assignments at column 5 in [a = 1]", "1:9")],
    ),
    ("<p [x]=\"a + as\"></p>", &[("Unexpected token as at column 5 in [a + as]", "1:9")]),
    (
        "<p *ngIf=\"value | pipe: as v\"></p>",
        &[("Unexpected token as at column 15 in [value | pipe: as v]", "1:4")],
    ),
    (
        "<p [x]=\"a++ | p\"></p>",
        &[("Bindings cannot contain assignments at column 5 in [a++ | p]", "1:9")],
    ),
    ("{{ a = 1 }}", &[("Bindings cannot contain assignments at column 6 in [ a = 1 ]", "1:1")]),
    ("<p [x]=\"a(1 2\"></p>", &[("Missing expected ) at column 5 in [a(1 2]", "1:9")]),
    ("<p [x]=\"(a b\"></p>", &[("Missing closing parentheses at column 4 in [(a b]", "1:9")]),
    (
        "<p [x]=\"a ? b c\"></p>",
        &[(
            "Conditional expression a ? b  requires all 3 expressions at column 7 in [a ? b c]",
            "1:9",
        )],
    ),
    (
        "<p [x]=\"a ? b \"></p>",
        &[(
            "Conditional expression a ? b requires all 3 expressions at the end of the expression [a ? b ]",
            "1:9",
        )],
    ),
    (
        "<p [x]=\"a ? b\"></p>",
        &[(
            "Conditional expression a ? b requires all 3 expressions at the end of the expression [a ? b]",
            "1:9",
        )],
    ),
    (
        "<p [x]=\"a?.b = 1\"></p>",
        &[("The '?.' operator cannot be used in the assignment at column 8 in [a?.b = 1]", "1:9")],
    ),
    (
        "<p [x]=\"a.\"></p>",
        &[
            (
                "Unexpected end of input, expected identifier or keyword at the end of the expression [a.]",
                "1:9",
            ),
            ("Expected identifier for property access at column 2 in [a.]", "1:9"),
        ],
    ),
    (
        "<p [x]=\"abc.\"></p>",
        &[
            (
                "Unexpected end of input, expected identifier or keyword at the end of the expression [abc.]",
                "1:9",
            ),
            ("Expected identifier for property access at the end of the expression [abc.]", "1:9"),
        ],
    ),
    (
        "<p [x]=\"a.b.\"></p>",
        &[
            (
                "Unexpected end of input, expected identifier or keyword at the end of the expression [a.b.]",
                "1:9",
            ),
            ("Expected identifier for property access at column 4 in [a.b.]", "1:9"),
        ],
    ),
    (
        "<p [x]=\"a.#b\"></p>",
        &[
            (
                "Private identifiers are not supported. Unexpected private identifier: #b, expected identifier or keyword at column 3 in [a.#b]",
                "1:9",
            ),
            ("Expected identifier for property access at column 2 in [a.#b]", "1:9"),
        ],
    ),
    (
        "<p (x)=\"a | p\"></p>",
        &[
            ("Cannot have a pipe in an action expression at column 5 in [a | p]", "1:9"),
            (
                "Unexpected end of input, expected identifier or keyword at the end of the expression [a | p]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"a; b\"></p>",
        &[("Binding expression cannot contain chained expression at column 4 in [a; b]", "1:9")],
    ),
    (
        "<p [x]=\"a;\"></p>",
        &[(
            "Binding expression cannot contain chained expression at the end of the expression [a;]",
            "1:9",
        )],
    ),
    (
        "<p [x]=\"--a\"></p>",
        &[("Bindings cannot contain assignments at the end of the expression [--a]", "1:9")],
    ),
    (
        "<p [x]=\"a.b = 1\"></p>",
        &[("Bindings cannot contain assignments at column 7 in [a.b = 1]", "1:9")],
    ),
    (
        "<p [x]=\"a =\"></p>",
        &[("Bindings cannot contain assignments at the end of the expression [a =]", "1:9")],
    ),
    (
        "<p [x]=\"a[]\"></p>",
        &[
            ("Unexpected token ] at column 3 in [a[]]", "1:9"),
            ("Key access cannot be empty at column 3 in [a[]]", "1:9"),
        ],
    ),
    (
        "<p [x]=\"{1: 2}\"></p>",
        &[(
            "Unexpected token 1, expected identifier, keyword, or string at column 2 in [{1: 2}]",
            "1:9",
        )],
    ),
    (
        "<p [x]=\"value | 1.50\"></p>",
        &[(
            "Unexpected token 1.5, expected identifier or keyword at column 9 in [value | 1.50]",
            "1:9",
        )],
    ),
    ("<p [x]=\"a 1\"></p>", &[("Unexpected token '1' at column 3 in [a 1]", "1:9")]),
    ("<p [x]=\"a + in\"></p>", &[("Unexpected token in at column 5 in [a + in]", "1:9")]),
    ("<p [x]=\"a | p: as\"></p>", &[("Unexpected token as at column 8 in [a | p: as]", "1:9")]),
    (
        "<p [x]=\"value |\"></p>",
        &[(
            "Unexpected end of input, expected identifier or keyword at the end of the expression [value |]",
            "1:9",
        )],
    ),
    ("<p [x]=\"a(b,)\"></p>", &[("Unexpected token ) at column 5 in [a(b,)]", "1:9")]),
    (
        "<p [x]=\"a ? : b\"></p>",
        &[
            ("Unexpected token : at column 5 in [a ? : b]", "1:9"),
            (
                "Conditional expression a ? : b requires all 3 expressions at the end of the expression [a ? : b]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"(a ?)\"></p>",
        &[
            ("Unexpected token ) at column 5 in [(a ?)]", "1:9"),
            ("Conditional expression a ? requires all 3 expressions at column 5 in [(a ?)]", "1:9"),
        ],
    ),
    (
        "<p [x]=\"a[)]\"></p>",
        &[
            ("Unexpected token ) at column 3 in [a[)]]", "1:9"),
            ("Key access cannot be empty at column 4 in [a[)]]", "1:9"),
        ],
    ),
    ("<p [x]=\"f(])\"></p>", &[("Unexpected token ] at column 3 in [f(])]", "1:9")]),
    ("<p [x]=\"[,]\"></p>", &[("Unexpected token , at column 2 in [[,]]", "1:9")]),
    (
        "<p [x]=\"a(1 2)\"></p>",
        &[
            ("Missing expected ) at column 5 in [a(1 2)]", "1:9"),
            ("Unexpected token ')' at column 6 in [a(1 2)]", "1:9"),
        ],
    ),
    (
        "<p [x]=\"[\"></p>",
        &[
            ("Unexpected end of expression: [ at the end of the expression [[]", "1:9"),
            ("Missing expected ] at the end of the expression [[]", "1:9"),
        ],
    ),
    (
        "<p [x]=\"{\"></p>",
        &[
            (
                "Unexpected end of input, expected identifier, keyword, or string at the end of the expression [{]",
                "1:9",
            ),
            ("Missing expected } at the end of the expression [{]", "1:9"),
        ],
    ),
    (
        "<p [x]=\"{{a}}\"></p>",
        &[
            (
                "Got interpolation ({{}}) where expression was expected at column 0 in [{{a}}]",
                "1:9",
            ),
            (
                "Unexpected token {, expected identifier, keyword, or string at column 2 in [{{a}}]",
                "1:9",
            ),
            ("Unexpected token '}' at column 5 in [{{a}}]", "1:9"),
        ],
    ),
    (
        "@if (a ?) { x }",
        &[
            ("Unexpected end of expression: a ? at the end of the expression [a ?]", "1:6"),
            (
                "Conditional expression a ? requires all 3 expressions at the end of the expression [a ?]",
                "1:6",
            ),
        ],
    ),
    (
        "@switch (value | 1) { @case (1) {} }",
        &[(
            "Unexpected token 1, expected identifier or keyword at column 9 in [value | 1]",
            "1:10",
        )],
    ),
    ("<p [x]=\"{a: 1 2}\"></p>", &[("Missing expected } at column 7 in [{a: 1 2}]", "1:9")]),
    ("<p [x]=\"{a: 1 2} c\"></p>", &[("Missing expected } at column 7 in [{a: 1 2} c]", "1:9")]),
    (
        "<p [x]=\"{'a' b}\"></p>",
        &[
            ("Missing expected : at column 6 in [{'a' b}]", "1:9"),
            ("Unexpected token } at column 7 in [{'a' b}]", "1:9"),
        ],
    ),
    (
        "<p [x]=\"#a | p\"></p>",
        &[(
            "Private identifiers are not supported. Unexpected private identifier: #a at column 1 in [#a | p]",
            "1:9",
        )],
    ),
    (
        "<p [x]=\"a.#b | p\"></p>",
        &[
            (
                "Private identifiers are not supported. Unexpected private identifier: #b, expected identifier or keyword at column 3 in [a.#b | p]",
                "1:9",
            ),
            ("Expected identifier for property access at column 2 in [a.#b | p]", "1:9"),
        ],
    ),
    (
        "<p [x]=\"(#a)\"></p>",
        &[(
            "Private identifiers are not supported. Unexpected private identifier: #a at column 2 in [(#a)]",
            "1:9",
        )],
    ),
    (
        "<p (x)=\"#a; b\"></p>",
        &[(
            "Private identifiers are not supported. Unexpected private identifier: #a at column 1 in [#a; b]",
            "1:9",
        )],
    ),
    (
        "<p [x]=\"a 1 | p\"></p>",
        &[
            ("Unexpected token '1' at column 3 in [a 1 | p]", "1:9"),
            ("Unexpected token | at column 5 in [a 1 | p]", "1:9"),
        ],
    ),
    (
        "<p [x]=\"a b c; d\"></p>",
        &[
            ("Unexpected token 'b' at column 3 in [a b c; d]", "1:9"),
            ("Unexpected token ; at column 6 in [a b c; d]", "1:9"),
            (
                "Binding expression cannot contain chained expression at column 8 in [a b c; d]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"a = b ? c\"></p>",
        &[("Bindings cannot contain assignments at column 5 in [a = b ? c]", "1:9")],
    ),
    ("<p [x]=\"a + as | p\"></p>", &[("Unexpected token as at column 5 in [a + as | p]", "1:9")]),
    (
        "<p [x]=\"a.b(1 2)\"></p>",
        &[
            ("Missing expected ) at column 7 in [a.b(1 2)]", "1:9"),
            ("Unexpected token ')' at column 8 in [a.b(1 2)]", "1:9"),
        ],
    ),
    (
        "<p [x]=\"a(1 2) + b\"></p>",
        &[
            ("Missing expected ) at column 5 in [a(1 2) + b]", "1:9"),
            ("Unexpected token ')' at column 6 in [a(1 2) + b]", "1:9"),
        ],
    ),
    (
        "<p [x]=\"a?.b(\"></p>",
        &[
            ("Unexpected end of expression: a?.b( at the end of the expression [a?.b(]", "1:9"),
            ("Missing expected ) at the end of the expression [a?.b(]", "1:9"),
        ],
    ),
    (
        "<p [x]=\"a?.[\"></p>",
        &[
            ("Unexpected end of expression: a?.[ at the end of the expression [a?.[]", "1:9"),
            ("Key access cannot be empty at the end of the expression [a?.[]", "1:9"),
            ("Missing expected ] at the end of the expression [a?.[]", "1:9"),
        ],
    ),
    (
        "<p *ngFor=\"let x of; trackBy: f\"></p>",
        &[("Unexpected token ; at column 9 in [let x of; trackBy: f]", "1:4")],
    ),
    ("<p *ngIf=\"a; else ,\"></p>", &[("Unexpected token , at column 9 in [a; else ,]", "1:4")]),
    ("<p *ngIf=\"; else b\"></p>", &[("Unexpected token ; at column 1 in [; else b]", "1:4")]),
    ("<p *ngIf=\"as x\"></p>", &[]),
    (
        "<p *ngFor=\"let x of a; trackBy: as\"></p>",
        &[(
            "Unexpected end of input, expected identifier, keyword, or string at the end of the expression [let x of a; trackBy: as]",
            "1:4",
        )],
    ),
    (
        "<p *ngFor=\"let x of a(1 2)\"></p>",
        &[
            ("Missing expected ) at column 14 in [let x of a(1 2)]", "1:4"),
            (
                "Unexpected token ), expected identifier, keyword, or string at column 15 in [let x of a(1 2)]",
                "1:4",
            ),
        ],
    ),
    (
        "<p *ngIf=\"a ) b\"></p>",
        &[(
            "Unexpected token ), expected identifier, keyword, or string at column 3 in [a ) b]",
            "1:4",
        )],
    ),
    ("<p [x]=\"'é' 1\"></p>", &[("Unexpected token '1' at column 5 in ['é' 1]", "1:9")]),
    ("<p [x]=\"'😀' b\"></p>", &[("Unexpected token 'b' at column 6 in ['😀' b]", "1:9")]),
    (
        "{{ a; b }}",
        &[("Binding expression cannot contain chained expression at column 5 in [ a; b ]", "1:1")],
    ),
    (
        "<p [x]=\"a.b++\"></p>",
        &[("Bindings cannot contain assignments at the end of the expression [a.b++]", "1:9")],
    ),
    (
        "{{a.b.c.}}",
        &[
            (
                "Unexpected end of input, expected identifier or keyword at the end of the expression [a.b.c.]",
                "1:1",
            ),
            (
                "Expected identifier for property access at the end of the expression [a.b.c.]",
                "1:1",
            ),
        ],
    ),
    (
        "<p (x)=\"y => {}\"></p>",
        &[(
            "Multi-line arrow functions are not supported. If you meant to return an object literal, wrap it with parentheses. at column 6 in [y => {}]",
            "1:9",
        )],
    ),
    (
        "<p [x]=\"[1,\"></p>",
        &[
            ("Unexpected end of expression: [1, at the end of the expression [[1,]", "1:9"),
            ("Missing expected ] at the end of the expression [[1,]", "1:9"),
        ],
    ),
    (
        "<p [x]=\"{a: 1,\"></p>",
        &[
            (
                "Unexpected end of input, expected identifier, keyword, or string at the end of the expression [{a: 1,]",
                "1:9",
            ),
            ("Missing expected } at the end of the expression [{a: 1,]", "1:9"),
        ],
    ),
    (
        "<p *ngIf=\"a(\"></p>",
        &[
            ("Unexpected end of expression: a( at the end of the expression [a(]", "1:4"),
            ("Missing expected ) at the end of the expression [a(]", "1:4"),
        ],
    ),
    (
        "{{ a( }}",
        &[
            ("Unexpected end of expression:  a(  at the end of the expression [ a( ]", "1:1"),
            ("Missing expected ) at the end of the expression [ a( ]", "1:1"),
        ],
    ),
    (
        "@let x = a ?;",
        &[
            ("Unexpected end of expression: a ? at the end of the expression [a ?]", "1:10"),
            (
                "Conditional expression a ? requires all 3 expressions at the end of the expression [a ?]",
                "1:10",
            ),
        ],
    ),
    ("@if (a = 1) { x }", &[("Bindings cannot contain assignments at column 5 in [a = 1]", "1:6")]),
    (
        "<p [x]=\"a; b; c\"></p>",
        &[("Binding expression cannot contain chained expression at column 4 in [a; b; c]", "1:9")],
    ),
    (
        "<p [x]=\"a.b = 1 + c\"></p>",
        &[("Bindings cannot contain assignments at column 7 in [a.b = 1 + c]", "1:9")],
    ),
    (
        "<p [x]=\"a ? b : c ? d\"></p>",
        &[(
            "Conditional expression c ? d requires all 3 expressions at the end of the expression [a ? b : c ? d]",
            "1:9",
        )],
    ),
    ("<p [x]=\"{a: 1 2}.b\"></p>", &[("Missing expected } at column 7 in [{a: 1 2}.b]", "1:9")]),
    (
        "<p [x]=\"(a.) + 1\"></p>",
        &[
            ("Unexpected token ), expected identifier or keyword at column 4 in [(a.) + 1]", "1:9"),
            ("Expected identifier for property access at column 3 in [(a.) + 1]", "1:9"),
        ],
    ),
    (
        "<p *ngFor=\"let x of a; let i = ,\"></p>",
        &[(
            "Unexpected token ,, expected identifier, keyword, or string at column 21 in [let x of a; let i = ,]",
            "1:4",
        )],
    ),
    (
        "<p *ngFor=\"let ; x\"></p>",
        &[(
            "Unexpected token ;, expected identifier, keyword, or string at column 5 in [let ; x]",
            "1:4",
        )],
    ),
    (
        "<p *ngIf=\"a as\"></p>",
        &[(
            "Unexpected end of input, expected identifier, keyword, or string at the end of the expression [a as]",
            "1:4",
        )],
    ),
    (
        "<p *ngIf=\"a as 1\"></p>",
        &[(
            "Unexpected token 1, expected identifier, keyword, or string at column 6 in [a as 1]",
            "1:4",
        )],
    ),
    (
        "<p [x]=\"{#a: 1}\"></p>",
        &[(
            "Private identifiers are not supported. Unexpected private identifier: #a, expected identifier, keyword or string at column 2 in [{#a: 1}]",
            "1:9",
        )],
    ),
    (
        "<p [x]=\"#a\"></p>",
        &[(
            "Private identifiers are not supported. Unexpected private identifier: #a at column 1 in [#a]",
            "1:9",
        )],
    ),
    (
        "<p [x]=\"a?.[0] = 1\"></p>",
        &[(
            "The '?.' operator cannot be used in the assignment at column 10 in [a?.[0] = 1]",
            "1:9",
        )],
    ),
    (
        "<p (x)=\"a?.[0] = 1\"></p>",
        &[
            (
                "The '?.' operator cannot be used in the assignment at column 10 in [a?.[0] = 1]",
                "1:9",
            ),
            ("Empty expressions are not allowed", "1:9"),
        ],
    ),
    (
        "<p [x]=\"1.5e3 1e21\"></p>",
        &[("Unexpected token '1e+21' at column 7 in [1.5e3 1e21]", "1:9")],
    ),
    ("<p [x]=\"a 0.1\"></p>", &[("Unexpected token '0.1' at column 3 in [a 0.1]", "1:9")]),
    (
        "<p [x]=\"`${}`\"></p>",
        &[
            ("Unexpected token } at column 4 in [`${}`]", "1:9"),
            ("Template literal interpolation cannot be empty at column 4 in [`${}`]", "1:9"),
        ],
    ),
    (
        "<p (x)=\"a | p | q\"></p>",
        &[
            ("Cannot have a pipe in an action expression at column 5 in [a | p | q]", "1:9"),
            (
                "Unexpected token |, expected identifier or keyword at column 7 in [a | p | q]",
                "1:9",
            ),
        ],
    ),
    (
        "<p [x]=\"a. = 1\"></p>",
        &[
            ("Unexpected token =, expected identifier or keyword at column 4 in [a. = 1]", "1:9"),
            ("Expected identifier for property access at column 2 in [a. = 1]", "1:9"),
            ("Bindings cannot contain assignments at column 6 in [a. = 1]", "1:9"),
        ],
    ),
    (
        "<p (x)=\"a. = 1\"></p>",
        &[
            ("Unexpected token =, expected identifier or keyword at column 4 in [a. = 1]", "1:9"),
            ("Expected identifier for property access at column 2 in [a. = 1]", "1:9"),
        ],
    ),
    (
        "<p [x]=\"a?. = 1\"></p>",
        &[
            ("Unexpected token =, expected identifier or keyword at column 5 in [a?. = 1]", "1:9"),
            ("Expected identifier for property access at column 2 in [a?. = 1]", "1:9"),
            ("The '?.' operator cannot be used in the assignment at column 7 in [a?. = 1]", "1:9"),
        ],
    ),
    (
        "<p [x]=\"-a ** 2\"></p>",
        &[
            (
                "Unary operator used immediately before exponentiation expression. Parenthesis must be used to disambiguate operator precedence at column 4 in [-a ** 2]",
                "1:9",
            ),
            ("Unexpected end of expression: -a ** 2 at the end of the expression [-a ** 2]", "1:9"),
        ],
    ),
    (
        "<p [x]=\"-a ** 2 | p\"></p>",
        &[(
            "Unary operator used immediately before exponentiation expression. Parenthesis must be used to disambiguate operator precedence at column 4 in [-a ** 2 | p]",
            "1:9",
        )],
    ),
    (
        "<p [x]=\"(-a ** 2) + 1\"></p>",
        &[
            (
                "Unary operator used immediately before exponentiation expression. Parenthesis must be used to disambiguate operator precedence at column 5 in [(-a ** 2) + 1]",
                "1:9",
            ),
            ("Missing closing parentheses at the end of the expression [(-a ** 2) + 1]", "1:9"),
        ],
    ),
    (
        "<p (x)=\"(a, b => 1\"></p>",
        &[("Missing closing parentheses at column 3 in [(a, b => 1]", "1:9")],
    ),
    (
        "<p (x)=\"(a b) => 1\"></p>",
        &[
            ("Missing expected , at column 4 in [(a b) => 1]", "1:9"),
            ("Unexpected token ) at column 5 in [(a b) => 1]", "1:9"),
            ("Missing expected operator => at column 5 in [(a b) => 1]", "1:9"),
            (
                "Unexpected end of expression: (a b) => 1 at the end of the expression [(a b) => 1]",
                "1:9",
            ),
        ],
    ),
    ("<p *ngFor=\"let 'x' of a\"></p>", &[]),
    ("<p *ngIf=\"a as 'b'\"></p>", &[]),
    (
        "<p *ngIf=\"a;;\"></p>",
        &[
            (
                "Unexpected token ;, expected identifier, keyword, or string at column 3 in [a;;]",
                "1:4",
            ),
            ("Unexpected token ; at column 3 in [a;;]", "1:4"),
        ],
    ),
    (
        "<p title=\"x{{a.}}\"></p>",
        &[
            (
                "Unexpected end of input, expected identifier or keyword at the end of the expression [a.]",
                "1:12",
            ),
            ("Expected identifier for property access at the end of the expression [a.]", "1:12"),
        ],
    ),
    (
        "{{a.}}",
        &[
            (
                "Unexpected end of input, expected identifier or keyword at the end of the expression [a.]",
                "1:1",
            ),
            ("Expected identifier for property access at the end of the expression [a.]", "1:1"),
        ],
    ),
    (
        "<p [x]=\"a?.b.c.\"></p>",
        &[
            (
                "Unexpected end of input, expected identifier or keyword at the end of the expression [a?.b.c.]",
                "1:9",
            ),
            (
                "Expected identifier for property access at the end of the expression [a?.b.c.]",
                "1:9",
            ),
        ],
    ),
    // An `as` after `;` is a key, not an alias; a leading `:` is optional before the
    // first value; `}` is expected in a template literal while it is a recovery point.
    ("<p *ngIf=\"a; b; as\"></p>", &[("Unexpected token ; at column 5 in [a; b; as]", "1:4")]),
    ("<p *ngIf=\"a; b: c; as\"></p>", &[]),
    ("<p *ngFor=\"let x of xs; as\"></p>", &[]),
    (
        "<p *ngFor=\"let x of xs; index; as\"></p>",
        &[("Unexpected token ; at column 19 in [let x of xs; index; as]", "1:4")],
    ),
    ("<p *ngIf=\"a; b: c, as\"></p>", &[]),
    ("<p *ngIf=\":\"></p>", &[]),
    ("<p *ngIf=\": a\"></p>", &[]),
    ("<p *ngIf=\"::\"></p>", &[("Unexpected token : at column 2 in [::]", "1:4")]),
    ("<p *ngIf=\": ;\"></p>", &[("Unexpected token ; at column 3 in [: ;]", "1:4")]),
    ("<p *ngFor=\": let x of xs\"></p>", &[]),
    ("<p [x]=\"`${a b}`\"></p>", &[("Missing expected } at column 6 in [`${a b}`]", "1:9")]),
    ("<p (x)=\"`${a b}`\"></p>", &[("Missing expected } at column 6 in [`${a b}`]", "1:9")]),
    ("<p [x]=\"`${a; b}`\"></p>", &[("Missing expected } at column 5 in [`${a; b}`]", "1:9")]),
    ("<p (x)=\"`${a; b}`\"></p>", &[("Missing expected } at column 5 in [`${a; b}`]", "1:9")]),
    (
        "<p [x]=\"`${a b}x${c d}`\"></p>",
        &[
            ("Missing expected } at column 6 in [`${a b}x${c d}`]", "1:9"),
            ("Missing expected } at column 13 in [`${a b}x${c d}`]", "1:9"),
        ],
    ),
    (
        "<p [x]=\"tag`${}`\"></p>",
        &[
            ("Unexpected token } at column 7 in [tag`${}`]", "1:9"),
            ("Template literal interpolation cannot be empty at column 7 in [tag`${}`]", "1:9"),
        ],
    ),
    (
        "<p [x]=\"tag`${a; b}x${c}`\"></p>",
        &[("Missing expected } at column 8 in [tag`${a; b}x${c}`]", "1:9")],
    ),
];

/// Templates where ours knowingly differs from Angular 22.3.0, with what ours reports.
const KNOWN_DIFFERENCES: &[Case] = &[
    // Angular takes the text of an incomplete conditional in an interpolation from
    // positions shifted by the `{{`'s offset (`Conditional expression ?  requires`,
    // `Conditional expression   requires`); ours takes the expression's own text.
    (
        "{{ a ? }}",
        &[
            ("Unexpected end of expression:  a ?  at the end of the expression [ a ? ]", "1:1"),
            (
                "Conditional expression a ? requires all 3 expressions at the end of the expression [ a ? ]",
                "1:1",
            ),
        ],
    ),
    (
        "{{ a ? b }}",
        &[(
            "Conditional expression a ? b requires all 3 expressions at the end of the expression [ a ? b ]",
            "1:1",
        )],
    ),
    (
        "xx {{ a ? b }}",
        &[(
            "Conditional expression a ? b requires all 3 expressions at the end of the expression [ a ? b ]",
            "1:4",
        )],
    ),
    (
        "{{ 'é' ? b }}",
        &[(
            "Conditional expression 'é' ? b requires all 3 expressions at the end of the expression [ 'é' ? b ]",
            "1:1",
        )],
    ),
    (
        "é{{ a ? b }}",
        &[(
            "Conditional expression a ? b requires all 3 expressions at the end of the expression [ a ? b ]",
            "1:2",
        )],
        // Angular reports no error for a keyed write in a binding (only `ngc`'s unknown
        // property); ours keeps reporting it.
    ),
    (
        "<p [x]=\"a[0] = 1\"></p>",
        &[("Bindings cannot contain assignments at column 6 in [a[0] = 1]", "1:9")],
        // Angular reports `Got interpolation` only when the input starts with `{{`; ours
        // also reports a later one.
    ),
    (
        "<p [x]=\"a + {{b}}\"></p>",
        &[
            (
                "Got interpolation ({{}}) where expression was expected at column 4 in [a + {{b}}]",
                "1:9",
            ),
            (
                "Unexpected token {, expected identifier, keyword, or string at column 6 in [a + {{b}}]",
                "1:9",
            ),
            ("Unexpected token '}' at column 9 in [a + {{b}}]", "1:9"),
        ],
    ),
    (
        "<p [x]=\" {{b}}\"></p>",
        &[
            (
                "Got interpolation ({{}}) where expression was expected at column 1 in [ {{b}}]",
                "1:10",
            ),
            (
                "Unexpected token {, expected identifier, keyword, or string at column 3 in [ {{b}}]",
                "1:10",
            ),
            ("Unexpected token '}' at column 6 in [ {{b}}]", "1:10"),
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
fn expression_errors_match_angular() {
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
fn expression_errors_that_knowingly_differ_from_angular() {
    let mismatches = mismatches(KNOWN_DIFFERENCES);
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}
