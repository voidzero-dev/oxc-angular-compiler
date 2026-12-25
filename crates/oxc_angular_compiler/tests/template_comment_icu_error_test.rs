//! Errors of `{{ }}` that hold only a comment, of blank `{{ }}` after an HTML entity, and
//! of ICU messages (`{count, plural, ...}`): their message, count, order and position
//! are Angular's.
//!
//! Before, `{{ // c }}` gave no error, an ICU's switch value and case interpolations
//! gave none either, a start tag in an ICU case printed only its expression as the
//! input (`[a +]` for `[<b title="{{a +}}">]`), blank `{{ }}` after an entity was put at
//! the `{{ }}`, and columns before a non-ASCII character counted bytes.

use std::collections::HashMap;

use oxc_allocator::Allocator;
use oxc_angular_compiler::{ResolvedResources, TransformOptions, transform_angular_file};

/// Templates, and each error `parseTemplate` (Angular 22.3.0, which `ngc` agrees with)
/// reports for them: its message (without the `Parser Error: ` prefix and the
/// ` in file@line:col` suffix) and its `line:column` in a `templateUrl` file.
const CASES: &[(&str, &[(&str, &str)])] = &[
    // A block start in an ICU case is a placeholder too: its raw source is parsed
    // with no tokens. A repeated one gives 1 error, at the last.
    (
        "{count, plural, other {@default never('{{ b + }}');x}}",
        &[(
            "Unexpected end of expression: @default never('{{ b + }}'); at the end of the expression [@default never('{{ b + }}');]",
            "1:24",
        )],
    ),
    (
        "{count, plural, =0 {@default never('{{ b + }}');x} other {@default never('{{ b + }}');y}}",
        &[(
            "Unexpected end of expression: @default never('{{ b + }}'); at the end of the expression [@default never('{{ b + }}');]",
            "1:59",
        )],
    ),
    (
        "{{ // c }}",
        &[(
            "Interpolation expression cannot only contain a comment at column 0 in [{{ // c }}]",
            "1:1",
        )],
    ),
    (
        "ab {{a}} {{ // c }}",
        &[(
            "Interpolation expression cannot only contain a comment at column 9 in [ab {{a}} {{ // c }}]",
            "1:1",
        )],
    ),
    (
        "{{ // c }} {{ // d }}",
        &[
            (
                "Interpolation expression cannot only contain a comment at column 0 in [{{ // c }} {{ // d }}]",
                "1:1",
            ),
            (
                "Interpolation expression cannot only contain a comment at column 11 in [{{ // c }} {{ // d }}]",
                "1:1",
            ),
        ],
    ),
    (
        "<div title=\"x {{ // c }}\"></div>",
        &[(
            "Interpolation expression cannot only contain a comment at column 2 in [x {{ // c }}]",
            "1:13",
        )],
    ),
    (
        "<div title=\"  {{ // c }}\"></div>",
        &[(
            "Interpolation expression cannot only contain a comment at column 2 in [  {{ // c }}]",
            "1:15",
        )],
    ),
    (
        "&amp; {{ // c }}",
        &[(
            "Interpolation expression cannot only contain a comment at column 2 in [& {{ // c }}]",
            "1:1",
        )],
    ),
    ("{{ a // c }}", &[]),
    ("<b [x]=\"// c\"></b>", &[]),
    ("<b [x]=\"a // c\"></b>", &[]),
    ("@if (// c) {x}", &[]),
    ("{{ /* c */ }}", &[]),
    ("<b (x)=\"// c\"></b>", &[("Empty expressions are not allowed", "1:9")]),
    (
        "&amp; {{ }}",
        &[(
            "Blank expressions are not allowed in interpolated strings at column 2 in [& {{ }}]",
            "1:1",
        )],
    ),
    (
        "<span i18n>{count, plural, =0 {none} other {{{ a + }}}}</span>",
        &[(
            "Unexpected end of expression: {{ a + }} at the end of the expression [{{ a + }}]",
            "1:45",
        )],
    ),
    (
        "{count, plural, =0 {none} other {{{ a + }}}}",
        &[(
            "Unexpected end of expression: {{ a + }} at the end of the expression [{{ a + }}]",
            "1:34",
        )],
    ),
    (
        "<span i18n>{a +, plural, =0 {x}}</span>",
        &[("Unexpected end of expression: a + at the end of the expression [a +]", "1:13")],
    ),
    (
        "{a +, plural, =0 {x}}",
        &[("Unexpected end of expression: a + at the end of the expression [a +]", "1:2")],
    ),
    (
        "{ a +, plural, =0 {x}}",
        &[("Unexpected end of expression:  a + at the end of the expression [ a +]", "1:3")],
    ),
    ("{a b, plural, =0 {x}}", &[("Unexpected token 'b' at column 3 in [a b]", "1:2")]),
    (
        "{c | x: , plural, =0 {y}}",
        &[("Unexpected end of expression: c | x:  at the end of the expression [c | x: ]", "1:2")],
    ),
    (
        "{c, plural, =0 {{a +, select, x {y}}}}",
        &[("Unexpected end of expression: a + at the end of the expression [a +]", "1:18")],
    ),
    ("<span i18n>{count, select, a {x}}</span>", &[]),
    ("{count, select, a {x}}", &[]),
    (
        "<span i18n>{count, plural, =0 {{{ // c }}}}</span>",
        &[(
            "Interpolation expression cannot only contain a comment at column 0 in [{{ // c }}]",
            "1:32",
        )],
    ),
    (
        "<span i18n>{count, plural, =0 {{{ }}}}</span>",
        &[(
            "Blank expressions are not allowed in interpolated strings at column 0 in [{{ }}]",
            "1:32",
        )],
    ),
    ("{c, plural, =0 {{{a b}}}}", &[("Unexpected token 'b' at column 3 in [{{a b}}]", "1:17")]),
    (
        "{c, plural, =0 {{{a | }}}}",
        &[(
            "Unexpected end of input, expected identifier or keyword at the end of the expression [{{a | }}]",
            "1:17",
        )],
    ),
    (
        "{c, plural, =0 {{{a +}}} =1 {{{a +}}}}",
        &[("Unexpected end of expression: {{a +}} at the end of the expression [{{a +}}]", "1:30")],
    ),
    (
        "{c, plural, =0 {{{a +}}} =1 {{{ a +}}}}",
        &[
            (
                "Unexpected end of expression: {{a +}} at the end of the expression [{{a +}}]",
                "1:17",
            ),
            (
                "Unexpected end of expression: {{ a +}} at the end of the expression [{{ a +}}]",
                "1:30",
            ),
        ],
    ),
    (
        "{c, plural, =0 {&amp;{{a +}}}}",
        &[("Unexpected end of expression: {{a +}} at the end of the expression [{{a +}}]", "1:22")],
    ),
    (
        "<span i18n>{count, plural, =0 {<b title=\"{{ a + }}\">x</b>}}</span>",
        &[(
            "Unexpected end of expression: <b title=\"{{ a + }}\"> at the end of the expression [<b title=\"{{ a + }}\">]",
            "1:32",
        )],
    ),
    (
        "{c, plural, =0 {<b title=\"x {{a b}}\">y</b>}}",
        &[("Unexpected token 'b' at column 3 in [<b title=\"x {{a b}}\">]", "1:17")],
    ),
    (
        "{c, plural, =0 {<b title=\"{{a +}} {{b +}}\">x</b>}}",
        &[
            (
                "Unexpected end of expression: <b title=\"{{a +}} {{b +}}\"> at the end of the expression [<b title=\"{{a +}} {{b +}}\">]",
                "1:17",
            ),
            (
                "Unexpected end of expression: <b title=\"{{a +}} {{b +}}\"> at the end of the expression [<b title=\"{{a +}} {{b +}}\">]",
                "1:17",
            ),
        ],
    ),
    (
        "{c, plural, =0 {<b title=\"{{ // c }}\">y</b>}}",
        &[(
            "Interpolation expression cannot only contain a comment at column 10 in [<b title=\"{{ // c }}\">]",
            "1:17",
        )],
    ),
    (
        "{a +, plural, =0 {{{b +}}} =1 {{c +, select, x {{{d +}}}}}}",
        &[
            (
                "Unexpected end of expression: {{b +}} at the end of the expression [{{b +}}]",
                "1:19",
            ),
            (
                "Unexpected end of expression: {{d +}} at the end of the expression [{{d +}}]",
                "1:49",
            ),
            ("Unexpected end of expression: c + at the end of the expression [c +]", "1:33"),
            ("Unexpected end of expression: a + at the end of the expression [a +]", "1:2"),
        ],
    ),
    (
        "<span i18n>{{x +}} {a +, plural, =0 {{{b +}}}} {{y +}}</span>",
        &[
            ("Unexpected end of expression: x + at the end of the expression [x +]", "1:12"),
            (
                "Unexpected end of expression: {{b +}} at the end of the expression [{{b +}}]",
                "1:38",
            ),
            ("Unexpected end of expression: a + at the end of the expression [a +]", "1:21"),
            ("Unexpected end of expression: y + at the end of the expression [y +]", "1:48"),
        ],
    ),
    ("<div ngNonBindable>{c, plural, =0 {<b title=\"{{a +}}\">x</b>}}</div>", &[]),
    (
        "{a; b, plural, =0 {x}}",
        &[("Binding expression cannot contain chained expression at column 4 in [a; b]", "1:2")],
    ),
    (
        "<b [x]=\"a; b\"></b>",
        &[("Binding expression cannot contain chained expression at column 4 in [a; b]", "1:9")],
    ),
    (
        "<p>{{a; b}}</p>",
        &[("Binding expression cannot contain chained expression at column 4 in [a; b]", "1:4")],
    ),
    (
        "{c, plural, =0 {<b title=\"{{a +}}\">x</b> <b  title=\"{{a +}}\">y</b>}}",
        &[(
            "Unexpected end of expression: <b  title=\"{{a +}}\"> at the end of the expression [<b  title=\"{{a +}}\">]",
            "1:42",
        )],
    ),
    (
        "{c, plural, =0 {<b title=\"{{a +}}\">x</b> <b title=\"{{a +}}\">y</b>}}",
        &[(
            "Unexpected end of expression: <b title=\"{{a +}}\"> at the end of the expression [<b title=\"{{a +}}\">]",
            "1:42",
        )],
    ),
    (
        "{c, plural, =0 {{{a &amp;&amp; b}}}}",
        &[
            ("Unexpected token '&' at column 3 in [{{a &amp;&amp; b}}]", "1:17"),
            ("Unexpected token ; at column 7 in [{{a &amp;&amp; b}}]", "1:17"),
            (
                "Binding expression cannot contain chained expression at column 8 in [{{a &amp;&amp; b}}]",
                "1:17",
            ),
        ],
    ),
    (
        "{c, plural, =0 {{{\"&amp;\" + }}}}",
        &[(
            "Unexpected end of expression: {{\"&amp;\" + }} at the end of the expression [{{\"&amp;\" + }}]",
            "1:17",
        )],
    ),
    (
        "{{ // c }}{{a +}}",
        &[
            (
                "Interpolation expression cannot only contain a comment at column 0 in [{{ // c }}{{a +}}]",
                "1:1",
            ),
            ("Unexpected end of expression: a + at the end of the expression [a +]", "1:11"),
        ],
    ),
    (
        "{{a // c}} {{ // d }}",
        &[(
            "Interpolation expression cannot only contain a comment at column 11 in [{{a // c}} {{ // d }}]",
            "1:1",
        )],
    ),
    (
        "é {{ }}",
        &[(
            "Blank expressions are not allowed in interpolated strings at column 2 in [é {{ }}]",
            "1:1",
        )],
    ),
    (
        "é {{ // c }}",
        &[(
            "Interpolation expression cannot only contain a comment at column 2 in [é {{ // c }}]",
            "1:1",
        )],
    ),
    (
        "<div title=\"&amp; {{ // c }}\"></div>",
        &[(
            "Interpolation expression cannot only contain a comment at column 2 in [& {{ // c }}]",
            "1:13",
        )],
    ),
    (
        "<div title=\"&amp; {{ }}\"></div>",
        &[(
            "Blank expressions are not allowed in interpolated strings at column 2 in [& {{ }}]",
            "1:13",
        )],
    ),
    (
        "{c, plural, =0 {<b title=\"{{a +}}\">{{d +}}</b>}}",
        &[
            (
                "Unexpected end of expression: {{d +}} at the end of the expression [{{d +}}]",
                "1:36",
            ),
            (
                "Unexpected end of expression: <b title=\"{{a +}}\"> at the end of the expression [<b title=\"{{a +}}\">]",
                "1:17",
            ),
        ],
    ),
    (
        "{c, plural, =0 {<br title=\"{{a +}}\">}}",
        &[(
            "Unexpected end of expression: <br title=\"{{a +}}\"> at the end of the expression [<br title=\"{{a +}}\">]",
            "1:17",
        )],
    ),
    (
        "{c, plural, =0 {<b title=\"{{ }}\">x</b>}}",
        &[(
            "Blank expressions are not allowed in interpolated strings at column 10 in [<b title=\"{{ }}\">]",
            "1:17",
        )],
    ),
    (
        "<ng-template>{c, plural, =0 {{{a +}}}}</ng-template>",
        &[("Unexpected end of expression: {{a +}} at the end of the expression [{{a +}}]", "1:30")],
    ),
    (
        "@if (x) {{c, plural, =0 {{{a +}}}}}",
        &[("Unexpected end of expression: {{a +}} at the end of the expression [{{a +}}]", "1:26")],
    ),
    (
        "<span i18n>{c, plural, =0 {x}} {d +, select, y {z}}</span>",
        &[("Unexpected end of expression: d + at the end of the expression [d +]", "1:33")],
    ),
    (
        "<div i18n=\"m|d\">{a +, plural, =0 {x}}</div>",
        &[("Unexpected end of expression: a + at the end of the expression [a +]", "1:18")],
    ),
    ("<div ngNonBindable>{a +, plural, =0 {x}}</div>", &[]),
    ("<div ngNonBindable>{c, plural, =0 {{{a +}}}}</div>", &[]),
    (
        "{c, plural, =0 {\n {{a +}}}}",
        &[("Unexpected end of expression: {{a +}} at the end of the expression [{{a +}}]", "2:2")],
    ),
    (
        "{c, plural, =0 {{{a; b}}}}",
        &[(
            "Binding expression cannot contain chained expression at column 4 in [{{a; b}}]",
            "1:17",
        )],
    ),
    (
        "{c, plural, =0 {{{a ? b}}}}",
        &[(
            "Conditional expression a ? b requires all 3 expressions at the end of the expression [{{a ? b}}]",
            "1:17",
        )],
    ),
    (
        "{{a +}}{{ }}",
        &[
            (
                "Blank expressions are not allowed in interpolated strings at column 7 in [{{a +}}{{ }}]",
                "1:1",
            ),
            ("Unexpected end of expression: a + at the end of the expression [a +]", "1:1"),
        ],
    ),
    (
        "é &amp; {{ }}",
        &[(
            "Blank expressions are not allowed in interpolated strings at column 4 in [é & {{ }}]",
            "1:1",
        )],
    ),
    (
        "é &amp; {{ // c }}",
        &[(
            "Interpolation expression cannot only contain a comment at column 4 in [é & {{ // c }}]",
            "1:1",
        )],
    ),
    (
        "{c, plural, =0 {é {{ // c }}}}",
        &[(
            "Interpolation expression cannot only contain a comment at column 0 in [{{ // c }}]",
            "1:19",
        )],
    ),
    (
        "{c, plural, =0 {<b title=\"é {{ }}\">x</b>}}",
        &[(
            "Blank expressions are not allowed in interpolated strings at column 12 in [<b title=\"é {{ }}\">]",
            "1:17",
        )],
    ),
    (
        "{c, plural, =0 {{{a + // c}}}}",
        &[(
            "Unexpected end of expression: {{a + // c}} at the end of the expression [{{a + // c}}]",
            "1:17",
        )],
    ),
    (
        "{c, plural, =0 {<svg><circle title=\"{{a +}}\"></circle></svg>}}",
        &[(
            "Unexpected end of expression: <circle title=\"{{a +}}\"> at the end of the expression [<circle title=\"{{a +}}\">]",
            "1:22",
        )],
    ),
    (
        "{c, plural, =0 {<b title=\"{{a +}}\" i18n-title>x</b>}}",
        &[(
            "Unexpected end of expression: <b title=\"{{a +}}\" i18n-title> at the end of the expression [<b title=\"{{a +}}\" i18n-title>]",
            "1:17",
        )],
    ),
    (
        "{c, plural, =0 {<b title=\"{{a +}}\">x</b>} =1 {<b title=\"{{a +}}\">y</b>}}",
        &[(
            "Unexpected end of expression: <b title=\"{{a +}}\"> at the end of the expression [<b title=\"{{a +}}\">]",
            "1:47",
        )],
    ),
    (
        "{c, plural, =0 {<b>{d +, select, x {y}}</b>}}",
        &[("Unexpected end of expression: d + at the end of the expression [d +]", "1:21")],
    ),
    (
        "{c, plural, =0 {{{a + // i18n(ph=\"X\")}}} =1 {{{a + // i18n(ph=\"X\")}}}}",
        &[(
            "Unexpected end of expression: {{a + // i18n(ph=\"X\")}} at the end of the expression [{{a + // i18n(ph=\"X\")}}]",
            "1:46",
        )],
    ),
    (
        "{c, plural, =0 {{{a + // i18n(ph=\"X\")}}} =1 {{{a +}}}}",
        &[
            (
                "Unexpected end of expression: {{a + // i18n(ph=\"X\")}} at the end of the expression [{{a + // i18n(ph=\"X\")}}]",
                "1:17",
            ),
            (
                "Unexpected end of expression: {{a +}} at the end of the expression [{{a +}}]",
                "1:46",
            ),
        ],
    ),
    (
        "{c, plural, =0 {\r\n{{a +}}}}",
        &[("Unexpected end of expression: {{a +}} at the end of the expression [{{a +}}]", "2:1")],
    ),
    (
        "{c, plural, =0 {{{'é' +}}}}",
        &[(
            "Unexpected end of expression: {{'é' +}} at the end of the expression [{{'é' +}}]",
            "1:17",
        )],
    ),
    ("{c, plural, =0 {{{'é' b}}}}", &[("Unexpected token 'b' at column 5 in [{{'é' b}}]", "1:17")]),
    (
        "{c, plural, =0 {&amp;{{ }}}}",
        &[(
            "Blank expressions are not allowed in interpolated strings at column 0 in [{{ }}]",
            "1:22",
        )],
    ),
    (
        "{c, plural, =0 {<b title=\"{{a +}}\"><i title=\"{{b +}}\">x</i></b>}}",
        &[
            (
                "Unexpected end of expression: <i title=\"{{b +}}\"> at the end of the expression [<i title=\"{{b +}}\">]",
                "1:36",
            ),
            (
                "Unexpected end of expression: <b title=\"{{a +}}\"> at the end of the expression [<b title=\"{{a +}}\">]",
                "1:17",
            ),
        ],
    ),
    ("{a // c, plural, =0 {x}}", &[]),
    (
        "{c, plural, =0 {<b>&amp;{{a +}}</b>}}",
        &[("Unexpected end of expression: {{a +}} at the end of the expression [{{a +}}]", "1:25")],
    ),
    (
        "@for (x of xs; track x) {{c, plural, =0 {{{a +}}}}}",
        &[("Unexpected end of expression: {{a +}} at the end of the expression [{{a +}}]", "1:42")],
    ),
    (
        "@switch (x) { @case (1) {{c, plural, =0 {{{a +}}}}} }",
        &[("Unexpected end of expression: {{a +}} at the end of the expression [{{a +}}]", "1:42")],
    ),
    ("<div ngNonBindable i18n>{c, plural, =0 {{{a +}}}}</div>", &[]),
    ("<div ngNonBindable><span>{a +, plural, =0 {x}}</span></div>", &[]),
    (
        "<span i18n>a {c, plural, =0 {{{a +}}}} b</span>",
        &[("Unexpected end of expression: {{a +}} at the end of the expression [{{a +}}]", "1:30")],
    ),
    (
        "{c, plural, =0 {{{a +}}} =1 {{c, plural, =0 {{{a +}}}}}}",
        &[("Unexpected end of expression: {{a +}} at the end of the expression [{{a +}}]", "1:46")],
    ),
    (
        "{c, plural, =0 {<b title=\"{{a +}}\">x</b>} =1 {<b title=\"{{a +}}\" class=\"y\">y</b>}}",
        &[
            (
                "Unexpected end of expression: <b title=\"{{a +}}\"> at the end of the expression [<b title=\"{{a +}}\">]",
                "1:17",
            ),
            (
                "Unexpected end of expression: <b title=\"{{a +}}\" class=\"y\"> at the end of the expression [<b title=\"{{a +}}\" class=\"y\">]",
                "1:47",
            ),
        ],
    ),
    (
        "{c, plural, =0 {<b title='{{a +}}'>x</b> <b title=\"{{a +}}\">y</b>}}",
        &[(
            "Unexpected end of expression: <b title=\"{{a +}}\"> at the end of the expression [<b title=\"{{a +}}\">]",
            "1:42",
        )],
    ),
    (
        "{c, plural, =0 {<b title=\"{{a +}}\" [x]=\"1 +\">x</b>}}",
        &[(
            "Unexpected end of expression: <b title=\"{{a +}}\" [x]=\"1 +\"> at the end of the expression [<b title=\"{{a +}}\" [x]=\"1 +\">]",
            "1:17",
        )],
    ),
    (
        "&amp;{{ // c }}{{a +}}",
        &[
            (
                "Interpolation expression cannot only contain a comment at column 1 in [&{{ // c }}{{a +}}]",
                "1:1",
            ),
            ("Unexpected end of expression: a + at the end of the expression [a +]", "1:6"),
        ],
    ),
    (
        "<div title=\"&amp;{{ // c }}{{a +}}\"></div>",
        &[
            (
                "Interpolation expression cannot only contain a comment at column 1 in [&{{ // c }}{{a +}}]",
                "1:13",
            ),
            ("Unexpected end of expression: a + at the end of the expression [a +]", "1:18"),
        ],
    ),
    (
        "<div title=\"{{ // c }}{{a +}}\"></div>",
        &[
            (
                "Interpolation expression cannot only contain a comment at column 0 in [{{ // c }}{{a +}}]",
                "1:13",
            ),
            ("Unexpected end of expression: a + at the end of the expression [a +]", "1:23"),
        ],
    ),
    (
        "&amp; {{ }}{{a +}}{{ }}",
        &[
            (
                "Blank expressions are not allowed in interpolated strings at column 2 in [& {{ }}{{a +}}{{ }}]",
                "1:1",
            ),
            (
                "Blank expressions are not allowed in interpolated strings at column 14 in [& {{ }}{{a +}}{{ }}]",
                "1:1",
            ),
            ("Unexpected end of expression: a + at the end of the expression [a +]", "1:7"),
        ],
    ),
    (
        "{{ // c }}{{ }}",
        &[
            (
                "Blank expressions are not allowed in interpolated strings at column 10 in [{{ // c }}{{ }}]",
                "1:1",
            ),
            (
                "Interpolation expression cannot only contain a comment at column 0 in [{{ // c }}{{ }}]",
                "1:1",
            ),
        ],
    ),
    (
        "&ngsp;{{ // c }}",
        &[(
            "Interpolation expression cannot only contain a comment at column 1 in [ {{ // c }}]",
            "1:1",
        )],
    ),
    (
        "<b title=\"é{{ // c }}\"></b>",
        &[(
            "Interpolation expression cannot only contain a comment at column 1 in [é{{ // c }}]",
            "1:11",
        )],
    ),
    (
        "😀 {{ }}",
        &[(
            "Blank expressions are not allowed in interpolated strings at column 3 in [😀 {{ }}]",
            "1:1",
        )],
    ),
    (
        "😀 &amp; {{ // c }}",
        &[(
            "Interpolation expression cannot only contain a comment at column 5 in [😀 & {{ // c }}]",
            "1:1",
        )],
    ),
    (
        "{c, plural, =0 {😀 <b title=\"😀 {{ }}\">x</b>}}",
        &[(
            "Blank expressions are not allowed in interpolated strings at column 13 in [<b title=\"😀 {{ }}\">]",
            "1:20",
        )],
    ),
    (
        "{{\u{a0}// c }}",
        &[(
            "Interpolation expression cannot only contain a comment at column 0 in [{{\u{a0}// c }}]",
            "1:1",
        )],
    ),
    (
        "{{ \u{b}// c }}",
        &[(
            "Interpolation expression cannot only contain a comment at column 0 in [{{ // c }}]",
            "1:1",
        )],
    ),
    (
        "{c, plural, =0 {{{a +}}}}{c, plural, =0 {{{a +}}}}",
        &[
            (
                "Unexpected end of expression: {{a +}} at the end of the expression [{{a +}}]",
                "1:17",
            ),
            (
                "Unexpected end of expression: {{a +}} at the end of the expression [{{a +}}]",
                "1:42",
            ),
        ],
    ),
    (
        "{c, select, a {{{x +}}} other {<i title=\"{{ }}\">z</i>}}",
        &[
            (
                "Unexpected end of expression: {{x +}} at the end of the expression [{{x +}}]",
                "1:16",
            ),
            (
                "Blank expressions are not allowed in interpolated strings at column 10 in [<i title=\"{{ }}\">]",
                "1:32",
            ),
        ],
    ),
    (
        "{c, plural, =0 {{{a +}}<br>{{a +}}}}",
        &[("Unexpected end of expression: {{a +}} at the end of the expression [{{a +}}]", "1:28")],
    ),
];

/// An ICU's switch value is parsed as Angular's `parseInterpolationExpression`, which does
/// not report `{{ }}` in it (outer, nested, and in an i18n element).
const SWITCH_VALUE_CASES: &[(&str, &[(&str, &str)])] = &[
    ("{a {{b}}, plural, =0 {x}}", &[("Unexpected token '{' at column 3 in [a {{b}}]", "1:2")]),
    (
        "{c, plural, =0 {{d {{e}}, select, x {y}}}}",
        &[("Unexpected token '{' at column 3 in [d {{e}}]", "1:18")],
    ),
    (
        "<span i18n>{a {{b}}, plural, =0 {x}}</span>",
        &[("Unexpected token '{' at column 3 in [a {{b}}]", "1:13")],
    ),
    ("{a }}, plural, =0 {x}}", &[("Unexpected token '}' at column 3 in [a }}]", "1:2")]),
];

/// Angular reports an ICU's placeholders in JavaScript object key order: a custom name
/// that is an array index (`ph="1"`, not `01`, and only the first `1`; later ones are
/// `1_1`) comes first, in numeric order.
const ARRAY_INDEX_NAME_CASES: &[(&str, &[(&str, &str)])] = &[
    (
        "{c, plural, =0 {{{b +}}{{a + //i18n(ph=\"1\")}}}}",
        &[
            (
                "Unexpected end of expression: {{a + //i18n(ph=\"1\")}} at the end of the expression [{{a + //i18n(ph=\"1\")}}]",
                "1:24",
            ),
            (
                "Unexpected end of expression: {{b +}} at the end of the expression [{{b +}}]",
                "1:17",
            ),
        ],
    ),
    (
        "{c, plural, =0 {{{b +}}{{a + //i18n(ph=\"01\")}}}}",
        &[
            (
                "Unexpected end of expression: {{b +}} at the end of the expression [{{b +}}]",
                "1:17",
            ),
            (
                "Unexpected end of expression: {{a + //i18n(ph=\"01\")}} at the end of the expression [{{a + //i18n(ph=\"01\")}}]",
                "1:24",
            ),
        ],
    ),
    (
        "{c, plural, =0 {{{b +}}{{a + //i18n(ph=\"x\")}}{{d + //i18n(ph=\"2\")}}{{e + //i18n(ph=\"1\")}}}}",
        &[
            (
                "Unexpected end of expression: {{e + //i18n(ph=\"1\")}} at the end of the expression [{{e + //i18n(ph=\"1\")}}]",
                "1:68",
            ),
            (
                "Unexpected end of expression: {{d + //i18n(ph=\"2\")}} at the end of the expression [{{d + //i18n(ph=\"2\")}}]",
                "1:46",
            ),
            (
                "Unexpected end of expression: {{b +}} at the end of the expression [{{b +}}]",
                "1:17",
            ),
            (
                "Unexpected end of expression: {{a + //i18n(ph=\"x\")}} at the end of the expression [{{a + //i18n(ph=\"x\")}}]",
                "1:24",
            ),
        ],
    ),
    (
        "{c, plural, =0 {{{b + //i18n(ph=\"1\")}}{{a + //i18n(ph=\"1\")}}}}",
        &[
            (
                "Unexpected end of expression: {{b + //i18n(ph=\"1\")}} at the end of the expression [{{b + //i18n(ph=\"1\")}}]",
                "1:17",
            ),
            (
                "Unexpected end of expression: {{a + //i18n(ph=\"1\")}} at the end of the expression [{{a + //i18n(ph=\"1\")}}]",
                "1:39",
            ),
        ],
    ),
    (
        "{c, plural, =0 {{{b +}}{{a + //i18n(ph=\"0\")}}{{b +}}}}",
        &[
            (
                "Unexpected end of expression: {{a + //i18n(ph=\"0\")}} at the end of the expression [{{a + //i18n(ph=\"0\")}}]",
                "1:24",
            ),
            (
                "Unexpected end of expression: {{b +}} at the end of the expression [{{b +}}]",
                "1:46",
            ),
        ],
    ),
    (
        "{c +, plural, =0 {{{b + //i18n(ph=\"1\")}}}}",
        &[
            (
                "Unexpected end of expression: {{b + //i18n(ph=\"1\")}} at the end of the expression [{{b + //i18n(ph=\"1\")}}]",
                "1:19",
            ),
            ("Unexpected end of expression: c + at the end of the expression [c +]", "1:2"),
        ],
    ),
    (
        "{c, plural, =0 {<b title=\"{{x +}}\">y</b>{{a + //i18n(ph=\"3\")}}}}",
        &[
            (
                "Unexpected end of expression: {{a + //i18n(ph=\"3\")}} at the end of the expression [{{a + //i18n(ph=\"3\")}}]",
                "1:41",
            ),
            (
                "Unexpected end of expression: <b title=\"{{x +}}\"> at the end of the expression [<b title=\"{{x +}}\">]",
                "1:17",
            ),
        ],
    ),
];

/// After an HTML entity, an interpolation's expression gets Angular's `offset` (the
/// index just past its `{{` in the template text, entities counted encoded), which the
/// "Expected identifier for property access" location adds to a span end.
const ENTITY_OFFSET_CASES: &[(&str, &[(&str, &str)])] = &[
    (
        "&amp;{{a.}}",
        &[
            (
                "Unexpected end of input, expected identifier or keyword at the end of the expression [a.]",
                "1:1",
            ),
            ("Expected identifier for property access at the end of the expression [a.]", "1:1"),
        ],
    ),
    (
        "<b title=\"&amp;{{a.}}\"></b>",
        &[
            (
                "Unexpected end of input, expected identifier or keyword at the end of the expression [a.]",
                "1:11",
            ),
            ("Expected identifier for property access at the end of the expression [a.]", "1:11"),
        ],
    ),
    (
        "&amp;{{a. + b + c + d + e}}",
        &[
            (
                "Unexpected token +, expected identifier or keyword at column 4 in [a. + b + c + d + e]",
                "1:1",
            ),
            ("Expected identifier for property access at column 16 in [a. + b + c + d + e]", "1:1"),
        ],
    ),
    (
        "&amp;&amp;&amp;{{a. + b + c + d + e + f + g + h + i}}",
        &[
            (
                "Unexpected token +, expected identifier or keyword at column 4 in [a. + b + c + d + e + f + g + h + i]",
                "1:1",
            ),
            (
                "Expected identifier for property access at the end of the expression [a. + b + c + d + e + f + g + h + i]",
                "1:1",
            ),
        ],
    ),
    (
        "x &amp; y {{a. + b + c + d + e + f + g + h + i}}",
        &[
            (
                "Unexpected token +, expected identifier or keyword at column 4 in [a. + b + c + d + e + f + g + h + i]",
                "1:3",
            ),
            (
                "Expected identifier for property access at column 26 in [a. + b + c + d + e + f + g + h + i]",
                "1:3",
            ),
        ],
    ),
    (
        "&amp;{{ x }}{{a. + b + c + d + e + f + g}}",
        &[
            (
                "Unexpected token +, expected identifier or keyword at column 4 in [a. + b + c + d + e + f + g]",
                "1:6",
            ),
            (
                "Expected identifier for property access at the end of the expression [a. + b + c + d + e + f + g]",
                "1:6",
            ),
        ],
    ),
    (
        "<b title=\"&amp;{{a. + b + c + d + e}}\"></b>",
        &[
            (
                "Unexpected token +, expected identifier or keyword at column 4 in [a. + b + c + d + e]",
                "1:11",
            ),
            (
                "Expected identifier for property access at column 16 in [a. + b + c + d + e]",
                "1:11",
            ),
        ],
    ),
    (
        "&lt;{{ '&amp;' }}{{a. + b + c + d + e + f + g + h}}",
        &[
            (
                "Unexpected token +, expected identifier or keyword at column 4 in [a. + b + c + d + e + f + g + h]",
                "1:5",
            ),
            (
                "Expected identifier for property access at column 26 in [a. + b + c + d + e + f + g + h]",
                "1:5",
            ),
        ],
    ),
    (
        "é &amp;{{a. + b + c + d}}",
        &[
            (
                "Unexpected token +, expected identifier or keyword at column 4 in [a. + b + c + d]",
                "1:3",
            ),
            (
                "Expected identifier for property access at the end of the expression [a. + b + c + d]",
                "1:3",
            ),
        ],
    ),
    (
        "   &amp;{{a. + b + c + d + e + f}}",
        &[
            (
                "Unexpected token +, expected identifier or keyword at column 4 in [a. + b + c + d + e + f]",
                "1:4",
            ),
            (
                "Expected identifier for property access at column 18 in [a. + b + c + d + e + f]",
                "1:4",
            ),
        ],
    ),
];

fn errors(template: &str) -> Vec<(String, String)> {
    let source = "import { Component } from '@angular/core';
@Component({ selector: 'x-cut', templateUrl: './cut.html' })
export class Cut {}
";
    let mut templates = HashMap::new();
    templates.insert("./cut.html".to_string(), template.to_string());
    let resources = ResolvedResources { templates, styles: HashMap::new() };
    let allocator = Allocator::default();
    let options = TransformOptions::default();
    let result =
        transform_angular_file(&allocator, "/x/cut.ts", source, Some(&options), Some(&resources));
    result
        .diagnostics
        .iter()
        .map(|diagnostic| {
            let message = diagnostic.message.to_string();
            let message = message.strip_prefix("Parser Error: ").unwrap_or(&message);
            let message = message.rsplit_once(" in /x/cut.html@").map_or(message, |(m, _)| m);
            let help = diagnostic.help.as_deref().unwrap_or_default();
            let position = help.strip_prefix("./cut.html:").unwrap_or(help);
            (message.to_string(), position.to_string())
        })
        .collect()
}

fn check(cases: &[(&str, &[(&str, &str)])]) {
    let mut mismatches = Vec::new();
    for (template, expected) in cases {
        let expected: Vec<(String, String)> =
            expected.iter().map(|(m, at)| (m.to_string(), at.to_string())).collect();
        let actual = errors(template);
        if actual != expected {
            mismatches
                .push(format!("{template:?}\n  expected {expected:?}\n  actual   {actual:?}"));
        }
    }
    assert!(mismatches.is_empty(), "{} mismatches:\n{}", mismatches.len(), mismatches.join("\n"));
}

#[test]
fn comment_only_interpolations_and_icu_errors_are_angulars() {
    check(CASES);
}

#[test]
fn icu_switch_values_do_not_report_interpolation() {
    check(SWITCH_VALUE_CASES);
}

#[test]
fn icu_placeholders_with_array_index_names_come_first() {
    check(ARRAY_INDEX_NAME_CASES);
}

#[test]
fn interpolations_after_an_entity_get_angulars_offset() {
    check(ENTITY_OFFSET_CASES);
}
