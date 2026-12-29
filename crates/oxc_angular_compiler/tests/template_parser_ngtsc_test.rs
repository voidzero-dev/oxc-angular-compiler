//! What the template parser makes of unusual markup, checked against ngtsc.
//!
//! Every expected template function, message and offset is what
//! `@angular/compiler-cli` 22.3.3 gives for the same inline template.

#[path = "utils/parser_error.rs"]
mod parser_error;

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, TransformResult, transform_angular_file};
use parser_error::without_parser_position;

const PREFIX: &str = "import { Component } from '@angular/core';\n\
     @Component({ selector: 'x', standalone: false, template: `";

fn transform(template: &str) -> TransformResult {
    let source = format!("{PREFIX}{template}` }})\nexport class X {{ [k: string]: any }}\n");
    let allocator = Allocator::default();
    transform_angular_file(&allocator, "x.ts", &source, Some(&TransformOptions::default()), None)
}

/// `code` without the whitespace outside its strings, and without the parentheses this emitter
/// puts around a whole argument or directly inside other ones.
fn compact(code: &str) -> String {
    let mut out: Vec<char> = Vec::with_capacity(code.len());
    let mut quote = None;
    // The start of each open pair of parentheses, and of the pair that ended last.
    let mut open = Vec::new();
    let mut last_pair = None;
    let mut chars = code.chars();
    while let Some(c) = chars.next() {
        match quote {
            Some(_) if c == '\\' => {
                out.push(c);
                out.extend(chars.next());
                continue;
            }
            Some(q) if c == q => quote = None,
            Some(_) => {}
            None if matches!(c, '"' | '\'' | '`') => quote = Some(c),
            None if c.is_whitespace() => continue,
            None => {
                if let Some((start, end)) = last_pair
                    && matches!(c, ',' | ')')
                    && end == out.len()
                    && start > 0
                    && matches!(out[start - 1], ',' | '(')
                {
                    out.pop();
                    out.remove(start);
                }
                if c == '(' {
                    open.push(out.len());
                } else if c == ')' {
                    let start = open.pop().expect("balanced parentheses");
                    last_pair = Some((start, out.len() + 1));
                }
            }
        }
        out.push(c);
    }
    out.into_iter().collect()
}

/// Checks the body of the template function of each `(template, body)`, written without
/// whitespace and without the `i0.ɵɵ` of the instructions.
#[track_caller]
fn assert_output(cases: &[(&str, &str)]) {
    for (template, expected) in cases {
        let result = transform(template);
        assert!(result.diagnostics.is_empty(), "`{template}`: {:?}", result.diagnostics);
        let code = compact(&result.code);
        let start = code.find("functionX_Template(").expect("a template function");
        let start = start + code[start..].find('{').expect("a body") + 1;
        let end = start + code[start..].find("},dependencies:").expect("the end of the body");
        assert_eq!(&code[start..end].replace("i0.ɵɵ", ""), expected, "`{template}`");
    }
}

/// Checks the errors of each `(template, [(offset, message)])`, in order. A `...` in a message
/// stands for the hint Angular gives with an unexpected closing tag.
#[track_caller]
fn assert_errors(cases: &[(&str, &[(usize, &str)])]) {
    const HINT: &str = " It may happen when the tag has already been closed by another tag. For more info see https://www.w3.org/TR/html5/syntax.html#closing-elements-that-have-implied-end-tags";
    for (template, expected) in cases {
        let diagnostics = transform(template).diagnostics;
        let errors: Vec<(usize, String)> = diagnostics
            .iter()
            .map(|d| {
                let label = d.labels.first().unwrap_or_else(|| panic!("expected a label: {d:?}"));
                (
                    label.offset() as usize - PREFIX.len(),
                    without_parser_position(&d.message.replace(HINT, "...")),
                )
            })
            .collect();
        let errors: Vec<(usize, &str)> = errors.iter().map(|(at, m)| (*at, m.as_str())).collect();
        assert_eq!(&errors, expected, "`{template}`");
    }
}

/// A void element is open like any other until the next text, comment, block, `@let` or tag
/// closes it, so its parent is not closed by that tag.
#[test]
fn void_elements_are_open_until_the_next_node() {
    assert_output(&[
        (
            "<ul><li>a<br><li>b</ul>",
            "if(rf&1){elementStart(0,\"ul\")(1,\"li\");text(2,\"a\");element(3,\"br\");elementStart(4,\"li\");text(5,\"b\");elementEnd()()();}",
        ),
        (
            "<p>a<img><div>b</div></p>",
            "if(rf&1){elementStart(0,\"p\");text(1,\"a\");element(2,\"img\");elementStart(3,\"div\");text(4,\"b\");elementEnd()();}",
        ),
        ("<br><!-- c --><br>x", "if(rf&1){element(0,\"br\")(1,\"br\");text(2,\"x\");}"),
        (
            "<br>@if (a) {<hr>}<br>",
            "if(rf&1){element(0,\"br\");conditionalCreate(1,X_Conditional_1_Template,1,0,\"hr\");element(2,\"br\");}if(rf&2){advance();conditional(ctx.a?1:-1);}",
        ),
        (
            "@if (a) {<br>}<br>@let v = a;{{ v }}",
            "if(rf&1){conditionalCreate(0,X_Conditional_0_Template,1,0,\"br\");element(1,\"br\");text(2);}if(rf&2){conditional(ctx.a?0:-1);constv_r1=ctx.a;advance(2);textInterpolate(v_r1);}",
        ),
        ("<br><![CDATA[x]]>", "if(rf&1){element(0,\"br\");text(1,\"x\");}"),
        ("<p><input></p>", "if(rf&1){elementStart(0,\"p\");element(1,\"input\");elementEnd();}"),
    ]);
    assert_errors(&[
        ("<p>a<img> <div>b</div></p>", &[(22, "Unexpected closing tag \"p\"....")]),
        ("<br></br>", &[(4, "Void elements do not have end tags \"br\"")]),
    ]);
}

/// A start tag closes the innermost element only, even if it could close the next one too.
#[test]
fn an_implied_end_tag_closes_one_element() {
    assert_output(&[
        (
            "<select><optgroup><option>a<optgroup><option>b</select>",
            "if(rf&1){elementStart(0,\"select\")(1,\"optgroup\")(2,\"option\");text(3,\"a\");elementEnd();elementStart(4,\"optgroup\")(5,\"option\");text(6,\"b\");elementEnd()()()();}",
        ),
        (
            "<ruby><rtc><rt>a<rb>b</ruby>",
            "if(rf&1){elementStart(0,\"ruby\")(1,\"rtc\")(2,\"rt\");text(3,\"a\");elementEnd();elementStart(4,\"rb\");text(5,\"b\");elementEnd()()();}",
        ),
        (
            "<p>a<p>b<p>c",
            "if(rf&1){elementStart(0,\"p\");text(1,\"a\");elementEnd();elementStart(2,\"p\");text(3,\"b\");elementEnd();elementStart(4,\"p\");text(5,\"c\");elementEnd();}",
        ),
    ]);
}

/// Tag definitions are looked up by the full name: `:svg:p` is closed by no child or parent, keeps
/// its first line feed, and `:svg:pre` is not exempt from whitespace removal.
#[test]
fn elements_in_a_namespace_have_no_html_tag_definition() {
    assert_output(&[
        (
            "<svg><p>a<div>b</div></p></svg>",
            "if(rf&1){namespaceSVG();elementStart(0,\"svg\")(1,\"p\");text(2,\"a\");elementStart(3,\"div\");text(4,\"b\");elementEnd()()();}",
        ),
        (
            "<svg><li>a<li>b</li></li></svg>",
            "if(rf&1){namespaceSVG();elementStart(0,\"svg\")(1,\"li\");text(2,\"a\");elementStart(3,\"li\");text(4,\"b\");elementEnd()()();}",
        ),
        (
            "<svg><br>x</br></svg>",
            "if(rf&1){namespaceSVG();elementStart(0,\"svg\")(1,\"br\");text(2,\"x\");elementEnd()();}",
        ),
        (
            "<svg><g><pre>\nx</pre></g></svg>",
            "if(rf&1){namespaceSVG();elementStart(0,\"svg\")(1,\"g\")(2,\"pre\");text(3,\"\\nx\");elementEnd()()();}",
        ),
        (
            "<svg><pre>  a  b </pre></svg>",
            "if(rf&1){namespaceSVG();elementStart(0,\"svg\")(1,\"pre\");text(2,\" a b \");elementEnd()();}",
        ),
        ("<pre>\nx</pre>", "if(rf&1){elementStart(0,\"pre\");text(1,\"x\");elementEnd();}"),
        (
            "<pre>  a  b </pre>",
            "if(rf&1){elementStart(0,\"pre\");text(1,\"  a  b \");elementEnd();}",
        ),
    ]);
    assert_errors(&[("<svg><li>a</svg>", &[(10, "Unexpected closing tag \":svg:svg\"....")])]);
}

/// An end tag takes the namespace of the element it is in, as a start tag does.
#[test]
fn end_tags_match_the_full_name() {
    assert_output(&[
        (
            "<svg:rect>x</rect>",
            "if(rf&1){namespaceSVG();elementStart(0,\"rect\");text(1,\"x\");elementEnd();}",
        ),
        (
            "<svg:g><rect></rect></g>",
            "if(rf&1){namespaceSVG();elementStart(0,\"g\");element(1,\"rect\");elementEnd();}",
        ),
        (
            "<svg><g></svg:g></svg>",
            "if(rf&1){namespaceSVG();elementStart(0,\"svg\");element(1,\"g\");elementEnd();}",
        ),
        (
            "<svg:foreignObject><p>a</p></svg:foreignObject>",
            "if(rf&1){namespaceSVG();elementStart(0,\"foreignObject\");namespaceHTML();elementStart(1,\"p\");text(2,\"a\");elementEnd()();}",
        ),
    ]);
    assert_errors(&[(
        "<div><svg:rect>a</div>b</div>",
        &[
            (16, "Unexpected closing tag \":svg:div\"...."),
            (23, "Unexpected closing tag \":svg:div\"...."),
        ],
    )]);
}

/// The first line feed in `<pre>`, `<textarea>` and `<listing>` is dropped, but not one written as
/// an entity. A CDATA section is read as any text.
#[test]
fn only_a_written_first_line_feed_is_dropped() {
    assert_output(&[
        ("<pre>&#10;x</pre>", "if(rf&1){elementStart(0,\"pre\");text(1,\"\\nx\");elementEnd();}"),
        (
            "<textarea>&#10;x</textarea>",
            "if(rf&1){elementStart(0,\"textarea\");text(1,\"\\n\");text(2,\"x\");elementEnd();}",
        ),
        (
            "<listing>&#10;x</listing>",
            "if(rf&1){elementStart(0,\"listing\");text(1,\"\\nx\");elementEnd();}",
        ),
        ("<pre>\n&#10;x</pre>", "if(rf&1){elementStart(0,\"pre\");text(1,\"\\nx\");elementEnd();}"),
        (
            "<pre>\n{{ a }}</pre>",
            "if(rf&1){elementStart(0,\"pre\");text(1);elementEnd();}if(rf&2){advance();textInterpolate(ctx.a);}",
        ),
        (
            "<pre><![CDATA[\nx]]></pre>",
            "if(rf&1){elementStart(0,\"pre\");text(1,\"x\");elementEnd();}",
        ),
        ("<b><![CDATA[]]></b>", "if(rf&1){element(0,\"b\");}"),
    ]);
}

/// The text after a self-closed `<style/>`, `<script/>`, `<title/>` or `<textarea/>` is raw text up
/// to the next end tag of that name.
#[test]
fn self_closed_raw_text_elements_read_raw_text() {
    assert_output(&[(
        "<svg:title/><b>x</b>",
        "if(rf&1){namespaceSVG();element(0,\"title\");namespaceHTML();elementStart(1,\"b\");text(2,\"x\");elementEnd();}",
    )]);
    assert_errors(&[
        ("<svg><style/><path d=\"M0 0\"/></svg>", &[(35, "Unexpected character \"EOF\"")]),
        (
            "<textarea/>abc",
            &[
                (14, "Unexpected character \"EOF\""),
                (0, "Only void, custom and foreign elements can be self closed \"textarea\""),
            ],
        ),
        (
            "<script/>a",
            &[
                (10, "Unexpected character \"EOF\""),
                (0, "Only void, custom and foreign elements can be self closed \"script\""),
            ],
        ),
        ("<svg><title/><g/></svg>", &[(23, "Unexpected character \"EOF\"")]),
        ("<svg><style/>a</style></svg>", &[(14, "Unexpected closing tag \":svg:style\"....")]),
    ]);
}

/// Between the cases of an ICU, `{{` starts a case with an empty value, and a `<` that starts no
/// tag is a text.
#[test]
fn a_brace_or_less_than_between_icu_cases() {
    assert_errors(&[
        (
            "{a, plural, {{b}} {y}}",
            &[
                (
                    22,
                    "Unexpected character \"EOF\" (Do you have an unescaped \"{\" in your template? Use \"{{ '{' }}\") to escape it.)",
                ),
                (12, "Invalid ICU message. Missing '}'."),
            ],
        ),
        ("{a, plural, < {x}}", &[(12, "Invalid ICU message. Missing '}'.")]),
    ]);
}

/// Two references to the halves of a surrogate pair make their character, and one half stays as it
/// is. A hexadecimal digit may be in a decimal reference, where it ends the number.
#[test]
fn numeric_character_references() {
    assert_output(&[
        ("&#xD83D;&#xDE00;", "if(rf&1){text(0,\"\\uD83D\\uDE00\");}"),
        ("<b title=\"&#55357;&#56832;x\"></b>", "if(rf&1){element(0,\"b\",0);}"),
        ("&#xD83D;x&#xDE00;", "if(rf&1){text(0,\"\\uD83Dx\\uDE00\");}"),
        ("a\\uD83D&#xDE00;b", "if(rf&1){text(0,\"a\\uD83D\\uDE00b\");}"),
        (
            "&#xD83D;{{ a }}&#xDE00;",
            "if(rf&1){text(0);}if(rf&2){textInterpolate1(\"\\uD83D\",ctx.a,\"\\uDE00\");}",
        ),
        (
            "{{ \"&#xD83D;&#xDE00;\" }}",
            "if(rf&1){text(0);}if(rf&2){textInterpolate(\"\\uD83D\\uDE00\");}",
        ),
        ("&#12a;", ""),
    ]);
    assert_errors(&[
        (
            "&#a;",
            &[(4, "Unknown entity \"&#a;\" - use the \"&#<decimal>;\" or  \"&#x<hex>;\" syntax")],
        ),
        (
            "&#;",
            &[(3, "Unknown entity \"&#;\" - use the \"&#<decimal>;\" or  \"&#x<hex>;\" syntax")],
        ),
        (
            "&#1114112;",
            &[(
                10,
                "Unknown entity \"&#1114112;\" - use the \"&#<decimal>;\" or  \"&#x<hex>;\" syntax",
            )],
        ),
        (
            "&#1g;",
            &[(
                4,
                "Unable to parse entity \"&#1g\" - decimal character reference entities must end with \";\"",
            )],
        ),
        (
            "{{ a &&amp; b }}",
            &[(
                0,
                "Binding expression cannot contain chained expression at column 11 in [ a &&amp; b ]",
            )],
        ),
        ("&#xD83D;&#xDE00;{{ >= }}", &[(0, "Unexpected token >= at column 2 in [ >= ]")]),
        (
            "<b title=\"&#xD83D;&#xDE00;{{ >= }}\"></b>",
            &[(10, "Unexpected token >= at column 2 in [ >= ]")],
        ),
    ]);
}

/// With a `[` left open, an attribute name ends at a newline only. Without one, the lexer runs into
/// the end of the input.
#[test]
fn an_open_bracket_in_an_attribute_name() {
    assert_output(&[
        ("<b [a\n>x</b>", "if(rf&1){elementStart(0,\"b\",0);text(1,\"x\");elementEnd();}"),
        (
            "<b [a[b]\n=\"c\">x</b>",
            "if(rf&1){elementStart(0,\"b\",0);text(1,\"x\");elementEnd();}if(rf&2){property(\"a[b\",ctx.c);}",
        ),
    ]);
    assert_errors(&[
        ("<b [a>x</b>", &[(11, "Unexpected character \"EOF\"")]),
        ("<div><b [a=\"b\">x</b></div>", &[(26, "Unexpected character \"EOF\"")]),
    ]);
}

/// The character after each `//` in an interpolation is part of it, so a `}}` there does not end
/// it. An expression that has no token of its own is reported at the whole text.
#[test]
fn comments_in_interpolations() {
    assert_output(&[
        ("{{ a //}} b }}", "if(rf&1){text(0);}if(rf&2){textInterpolate1(\"\",ctx.a,\" b }}\");}"),
        (
            "{{ a // b //}} c }}",
            "if(rf&1){text(0);}if(rf&2){textInterpolate1(\"\",ctx.a,\" c }}\");}",
        ),
        (
            "<b title=\"{{ a //}} b }}\"></b>",
            "if(rf&1){element(0,\"b\",0);}if(rf&2){property(\"title\",interpolate1(\"\",ctx.a,\" b }}\"));}",
        ),
    ]);
    assert_errors(&[
        (
            "{{ a //}} y {{ >= }}",
            &[(0, "Unexpected token >= at column 2 in [{{ a //}} y {{ >= }}]")],
        ),
        ("&amp;{{ a //}} y {{ >= }}", &[(5, "Unexpected token >= at column 2 in [ >= ]")]),
        (
            "<b title=\"{{ a //}} y {{ >= }}\"></b>",
            &[(10, "Unexpected token >= at column 2 in [{{ a //}} y {{ >= }}]")],
        ),
        ("{{ a //", &[(7, "Unexpected character \"EOF\"")]),
        ("<b title=\"{{ a //\"></b>", &[(23, "Unexpected character \"EOF\"")]),
        ("<b title={{a//}}y>x</b>", &[(0, "Opening tag \"b\" not terminated.")]),
    ]);
}

/// As in a text, an interpolation in an attribute value ends at a tag start, but the value is read
/// as a whole.
#[test]
fn a_tag_start_ends_an_interpolation_in_an_attribute() {
    assert_output(&[(
        "<b title=\"{{ a <b }}\"></b>",
        "if(rf&1){element(0,\"b\",0);}if(rf&2){property(\"title\",interpolate(ctx.a<ctx.b));}",
    )]);
    assert_errors(&[(
        "<b title=\"{{ a <b >= }}\"></b>",
        &[(10, "Unexpected end of expression:  a <b >=  at the end of the expression [ a <b >= ]")],
    )]);
}

/// Unlike `a = b` and `a.b = c`, a keyed write is allowed in a binding. Its value is in the context
/// of the key, where an `=` ends the skipping after an error.
#[test]
fn keyed_writes_in_bindings() {
    assert_output(&[
        (
            "<b [title]=\"a[b] = c\"></b>",
            "if(rf&1){element(0,\"b\",0);}if(rf&2){property(\"title\",ctx.a[ctx.b]=ctx.c);}",
        ),
        ("{{ a[b] ??= c }}", "if(rf&1){text(0);}if(rf&2){textInterpolate(ctx.a[ctx.b]??=ctx.c);}"),
        (
            "<b [title]=\"a[b] = c | async\"></b>",
            "if(rf&1){element(0,\"b\",0);pipe(1,\"async\");}if(rf&2){property(\"title\",pipeBind1(1,1,ctx.a[ctx.b]=ctx.c));}",
        ),
    ]);
    assert_errors(&[
        (
            "<b [title]=\"a?.[b] = c\"></b>",
            &[(
                12,
                "The '?.' operator cannot be used in the assignment at column 10 in [a?.[b] = c]",
            )],
        ),
        (
            "<b [title]=\"a.b = c\"></b>",
            &[(12, "Bindings cannot contain assignments at column 7 in [a.b = c]")],
        ),
        (
            "<b (click)=\"a[0] = ) = 1\"></b>",
            &[
                (12, "Unexpected token ) at column 8 in [a[0] = ) = 1]"),
                (12, "Unexpected token '=' at column 10 in [a[0] = ) = 1]"),
            ],
        ),
        (
            "<b (click)=\"a[b = ) = c]\"></b>",
            &[(12, "Unexpected token ) at column 7 in [a[b = ) = c]]")],
        ),
        (
            "<b (click)=\"a[b[c] = ) = d] = 2\"></b>",
            &[(12, "Unexpected token ) at column 10 in [a[b[c] = ) = d] = 2]")],
        ),
    ]);
}

/// A key is one or several names joined by `-`, and a key that is missing is reported as one.
#[test]
fn keys_of_structural_directives() {
    assert_output(&[
        (
            "<b *foo=\"a; x-y: b\"></b>",
            "if(rf&1){template(0,X_b_0_Template,1,0,\"b\",0);}if(rf&2){property(\"foo\",ctx.a)(\"fooX-y\",ctx.b);}",
        ),
        ("<b *foo=\"let x of -a\"></b>", "if(rf&1){template(0,X_b_0_Template,1,0,\"b\",0);}"),
    ]);
    assert_errors(&[
        (
            "<b *foo=\"a; x-: b\"></b>",
            &[(
                3,
                "Unexpected token :, expected identifier, keyword, or string at column 6 in [a; x-: b]",
            )],
        ),
        (
            "<b *foo=\"let\"></b>",
            &[(
                3,
                "Unexpected end of input, expected identifier, keyword, or string at the end of the expression [let]",
            )],
        ),
        (
            "<b *foo=\"a as\"></b>",
            &[(
                3,
                "Unexpected end of input, expected identifier, keyword, or string at the end of the expression [a as]",
            )],
        ),
        (
            "<b *foo=\"let ; b\"></b>",
            &[(
                3,
                "Unexpected token ;, expected identifier, keyword, or string at column 5 in [let ; b]",
            )],
        ),
    ]);
}

/// The value of a structural directive has no comments: a `//` starts a regular expression.
#[test]
fn no_comments_in_structural_directives() {
    assert_errors(&[
        (
            "<b *foo=\"a // hello\"></b>",
            &[
                (
                    3,
                    "Unexpected token Lexer Error: Unterminated regular expression at column 10 in expression [a // hello] at column 11 in [a // hello]",
                ),
                (
                    3,
                    "Lexer Error: Unterminated regular expression at column 10 in expression [a // hello] at the end of the expression [a // hello]",
                ),
            ],
        ),
        (
            "<b *foo=\"a; b: c // d; e: f\"></b>",
            &[
                (
                    3,
                    "Unexpected token Lexer Error: Unterminated regular expression at column 18 in expression [a; b: c // d; e: f] at column 19 in [a; b: c // d; e: f]",
                ),
                (
                    3,
                    "Lexer Error: Unterminated regular expression at column 18 in expression [a; b: c // d; e: f] at the end of the expression [a; b: c // d; e: f]",
                ),
            ],
        ),
    ]);
}

/// An interpolation is reported as one only where the expression starts with it.
#[test]
fn interpolation_in_a_binding() {
    assert_errors(&[
        (
            "<b [title]=\"{{ b }}\"></b>",
            &[
                (
                    12,
                    "Got interpolation ({{}}) where expression was expected at column 0 in [{{ b }}]",
                ),
                (
                    12,
                    "Unexpected token {, expected identifier, keyword, or string at column 2 in [{{ b }}]",
                ),
                (12, "Unexpected token '}' at column 7 in [{{ b }}]"),
            ],
        ),
        (
            "<b [title]=\"a {{ b }}\"></b>",
            &[(12, "Unexpected token '{' at column 3 in [a {{ b }}]")],
        ),
        (
            "<b [title]=\" {{ b }}\"></b>",
            &[
                (
                    13,
                    "Unexpected token {, expected identifier, keyword, or string at column 3 in [ {{ b }}]",
                ),
                (13, "Unexpected token '}' at column 8 in [ {{ b }}]"),
            ],
        ),
        (
            "<b (click)=\"a({{ b }})\"></b>",
            &[
                (
                    12,
                    "Unexpected token {, expected identifier, keyword, or string at column 4 in [a({{ b }})]",
                ),
                (12, "Missing expected ) at column 9 in [a({{ b }})]"),
                (12, "Unexpected token ')' at column 10 in [a({{ b }})]"),
            ],
        ),
        (
            "<b [title]=\"{{ b\"></b>",
            &[
                (
                    12,
                    "Unexpected token {, expected identifier, keyword, or string at column 2 in [{{ b]",
                ),
                (12, "Missing expected } at the end of the expression [{{ b]"),
            ],
        ),
    ]);
}

/// Only an unknown or repeated flag is an error. A regular expression with both `u` and `v`, or with a
/// line break, is emitted as it is.
#[test]
fn regular_expressions_are_not_checked_further() {
    assert_output(&[
        (
            "<b [title]=\"/x/guv.test(a)\"></b>",
            "if(rf&1){element(0,\"b\",0);}if(rf&2){property(\"title\",/x/guv.test(ctx.a));}",
        ),
        (
            "<b [title]=\"/x\ny/g.test(a)\"></b>",
            "if(rf&1){element(0,\"b\",0);}if(rf&2){property(\"title\",/xy/g.test(ctx.a));}",
        ),
    ]);
    assert_errors(&[
        (
            "<b [title]=\"/x/uu.test(a)\"></b>",
            &[(12, "Duplicate regular expression flag \"u\" at column 11 in [/x/uu.test(a)]")],
        ),
        (
            "<b [title]=\"/x\"></b>",
            &[
                (
                    12,
                    "Unexpected token Lexer Error: Unterminated regular expression at column 2 in expression [/x] at column 3 in [/x]",
                ),
                (
                    12,
                    "Lexer Error: Unterminated regular expression at column 2 in expression [/x] at the end of the expression [/x]",
                ),
            ],
        ),
    ]);
}

/// The message quotes the text at the index in the template, not in the expression.
#[test]
fn the_text_of_an_incomplete_conditional() {
    assert_errors(&[
        (
            "{{ a ? b }}",
            &[(
                0,
                "Conditional expression ? b  requires all 3 expressions at the end of the expression [ a ? b ]",
            )],
        ),
        (
            "x{{ aaaa ? b }}",
            &[(
                1,
                "Conditional expression a ? b  requires all 3 expressions at the end of the expression [ aaaa ? b ]",
            )],
        ),
        (
            "<b [title]=\"a ? b\"></b>",
            &[(
                12,
                "Conditional expression a ? b requires all 3 expressions at the end of the expression [a ? b]",
            )],
        ),
        (
            "{{ a //}} y {{ a ? b }}",
            &[(
                0,
                "Conditional expression a ? b requires all 3 expressions at the end of the expression [{{ a //}} y {{ a ? b }}]",
            )],
        ),
    ]);
}

/// U+FEFF is a blank, as in `String.prototype.trim`, and U+0085 is not.
#[test]
fn blank_is_what_javascript_trims() {
    assert_output(&[
        (
            "@if (a) {x}\u{feff}@else {y}",
            "if(rf&1){conditionalCreate(0,X_Conditional_0_Template,1,0)(1,X_Conditional_1_Template,1,0);}if(rf&2){conditional(ctx.a?0:1);}",
        ),
        (
            "@for (a of b; track a; let i\u{feff}=\u{feff}$index) {{{ i }}}",
            "if(rf&1){repeaterCreate(0,X_For_1_Template,1,1,null,null,repeaterTrackByIdentity);}if(rf&2){repeater(ctx.b);}",
        ),
    ]);
    assert_errors(&[
        (
            "{{\u{feff}}}",
            &[
                (
                    0,
                    "Blank expressions are not allowed in interpolated strings at column 0 in [{{\u{feff}}}]",
                ),
                (
                    0,
                    "Unexpected token Lexer Error: Unexpected character [\u{feff}] at column 1 in expression [\u{feff}] at column 2 in [\u{feff}]",
                ),
                (
                    0,
                    "Lexer Error: Unexpected character [\u{feff}] at column 1 in expression [\u{feff}] at the end of the expression [\u{feff}]",
                ),
            ],
        ),
        (
            "{{\u{85}}}",
            &[
                (
                    0,
                    "Unexpected token Lexer Error: Unexpected character [\u{85}] at column 1 in expression [\u{85}] at column 2 in [\u{85}]",
                ),
                (
                    0,
                    "Lexer Error: Unexpected character [\u{85}] at column 1 in expression [\u{85}] at the end of the expression [\u{85}]",
                ),
            ],
        ),
        (
            "&amp;{{\u{feff}}}",
            &[
                (
                    0,
                    "Blank expressions are not allowed in interpolated strings at column 1 in [&{{\u{feff}}}]",
                ),
                (
                    0,
                    "Unexpected token Lexer Error: Unexpected character [\u{feff}] at column 1 in expression [\u{feff}] at column 2 in [\u{feff}]",
                ),
                (
                    0,
                    "Lexer Error: Unexpected character [\u{feff}] at column 1 in expression [\u{feff}] at the end of the expression [\u{feff}]",
                ),
            ],
        ),
        (
            "@if (a) {x}\u{85}@else {y}",
            &[(13, "@else block can only be used after an @if or @else if block.")],
        ),
    ]);
}

/// The errors of all bindings come before the others, and a structural directive is parsed with the
/// other attributes of its element.
#[test]
fn order_of_template_errors() {
    assert_errors(&[
        (
            "<b #a-b></b>@empty {}<b (click)=\"a +\"></b>",
            &[
                (33, "Unexpected end of expression: a + at the end of the expression [a +]"),
                (3, "\"-\" is not allowed in reference names"),
                (12, "@empty block can only be used after an @for block."),
            ],
        ),
        (
            "<b [a]=\"a +\" *foo=\"b +\" [c]=\"c +\">{{ d + }}</b>",
            &[
                (8, "Unexpected end of expression: a + at the end of the expression [a +]"),
                (13, "Unexpected end of expression: b + at the end of the expression [b +]"),
                (29, "Unexpected end of expression: c + at the end of the expression [c +]"),
                (34, "Unexpected end of expression:  d +  at the end of the expression [ d + ]"),
            ],
        ),
        (
            "<b [a]=\"a +\" *foo=\"b; c: c +\" [:x]=\"d\" #a-b>{{ e + }}</b>",
            &[
                (8, "Unexpected end of expression: a + at the end of the expression [a +]"),
                (
                    13,
                    "Unexpected end of expression: b; c: c + at the end of the expression [b; c: c +]",
                ),
                (44, "Unexpected end of expression:  e +  at the end of the expression [ e + ]"),
                (30, "Invalid property name ':x'. Property names cannot start with a colon."),
                (39, "\"-\" is not allowed in reference names"),
            ],
        ),
        (
            "<b [:x]=\"b\" *foo><b [:y]=\"c\" (x)=\"d +\"></b></b>",
            &[
                (34, "Unexpected end of expression: d + at the end of the expression [d +]"),
                (20, "Invalid property name ':y'. Property names cannot start with a colon."),
                (3, "Invalid property name ':x'. Property names cannot start with a colon."),
            ],
        ),
        (
            "<ng-template [a]=\"a +\" *foo=\"b +\" [c]=\"c +\">{{ d + }}</ng-template>",
            &[
                (18, "Unexpected end of expression: a + at the end of the expression [a +]"),
                (23, "Unexpected end of expression: b + at the end of the expression [b +]"),
                (39, "Unexpected end of expression: c + at the end of the expression [c +]"),
                (44, "Unexpected end of expression:  d +  at the end of the expression [ d + ]"),
            ],
        ),
        (
            "@let a = ;<b #a-b [(x)]=\"a + b\"></b>",
            &[
                (18, "Unsupported expression in a two-way binding"),
                (9, "@let declaration value cannot be empty"),
                (13, "\"-\" is not allowed in reference names"),
            ],
        ),
    ]);
}

/// The errors of a block come after those of its children. The children of a block that is left out
/// are not visited.
#[test]
fn order_of_block_errors() {
    assert_errors(&[
        (
            "@if (a; foo) {<b #a-b></b>} @else (c) {<b #c-d></b>}",
            &[
                (17, "\"-\" is not allowed in reference names"),
                (42, "\"-\" is not allowed in reference names"),
                (28, "@else block cannot have parameters"),
                (8, "Unrecognized conditional parameter \"foo\""),
            ],
        ),
        (
            "@for (a of b; track a | p; foo) {<b #a-b></b>} @empty (x) {<b #c-d></b>}",
            &[
                (36, "\"-\" is not allowed in reference names"),
                (27, "Unrecognized @for loop parameter \"foo\""),
                (47, "@empty block cannot have parameters"),
                (14, "Cannot use pipes in track expressions"),
            ],
        ),
        (
            "@for (a of b) {<b #a-b></b>} @empty {<b #c-d></b>} @empty {<b #e-f></b>}",
            &[
                (40, "\"-\" is not allowed in reference names"),
                (18, "\"-\" is not allowed in reference names"),
                (51, "@for loop can only have one @empty block"),
                (0, "@for loop must have a \"track\" expression"),
            ],
        ),
        (
            "@for (a) {<b #a-b></b>} @empty {<b #c-d></b>}",
            &[
                (35, "\"-\" is not allowed in reference names"),
                (
                    6,
                    "Cannot parse expression. @for loop expression must match the pattern \"<identifier> of <expression>\"",
                ),
            ],
        ),
        (
            "@defer (on foo; when a +) {<b #a-b></b>} @placeholder (x; y) {<b #c-d></b>}",
            &[
                (16, "Unexpected end of expression: a + at the end of the expression [a +]"),
                (30, "\"-\" is not allowed in reference names"),
                (41, "Unrecognized parameter in @placeholder block: \"x\""),
                (11, "Unrecognized trigger type \"foo\""),
            ],
        ),
        (
            "@defer {<b #a-b></b>} @loading (after 1; after 2; foo) {<b #c-d></b>} @loading {<b #e-f></b>} @loading {{{ a + }}}",
            &[
                (83, "\"-\" is not allowed in reference names"),
                (11, "\"-\" is not allowed in reference names"),
                (22, "@loading block can only have one \"after\" parameter"),
                (94, "@defer block can only have one @loading block"),
            ],
        ),
        (
            "@defer {<b #a-b></b>} @error (x) {<b #c-d></b>} @error {<b #e-f></b>}",
            &[
                (59, "\"-\" is not allowed in reference names"),
                (11, "\"-\" is not allowed in reference names"),
                (22, "@error block cannot have parameters"),
            ],
        ),
        (
            "@boundary (x) {<b #a-b></b>} @error (c) {<b #c-d></b>}",
            &[
                (44, "\"-\" is not allowed in reference names"),
                (18, "\"-\" is not allowed in reference names"),
                (0, "@boundary block cannot have parameters"),
                (37, "Unrecognized @error block parameter \"c\""),
            ],
        ),
    ]);
}

/// The cases are checked before anything in them is parsed, and only if `@switch` has its parameter.
#[test]
fn errors_of_a_switch() {
    assert_errors(&[
        (
            "@switch (a) {@case {x} @case (1; 2) {<b #a-b></b>} t}",
            &[
                (40, "\"-\" is not allowed in reference names"),
                (13, "@case block must have exactly one parameter"),
                (23, "@case block must have exactly one parameter"),
                (51, "@switch block can only contain @case and @default blocks"),
            ],
        ),
        ("@switch (a; b) {@case {x} t}", &[(0, "@switch block must have exactly one parameter")]),
        (
            "@switch (a) {@default (x) {<b #a-b></b>} @default {} @empty {}}",
            &[
                (30, "\"-\" is not allowed in reference names"),
                (13, "@default block cannot have parameters"),
                (41, "@switch block can only have one @default block"),
                (53, "@switch block can only contain @case and @default blocks"),
            ],
        ),
        (
            "@switch (a) {@default {} @default never;}",
            &[(25, "@switch block can only have one @default block")],
        ),
        (
            "@switch (a) {@default never; @default never(b +); @case (1) {x}}",
            &[
                (44, "Unexpected end of expression: b + at the end of the expression [b +]"),
                (29, "@switch block can only have one @default block"),
                (29, "@default block with \"never\" parameter must be the last case in a switch"),
                (50, "@default block with \"never\" parameter must be the last case in a switch"),
            ],
        ),
        (
            "@switch (a) {@case (1) @default never;}",
            &[(
                23,
                "A @case block with no body cannot be followed by a @default block with \"never\" parameter",
            )],
        ),
        (
            "@switch (a) {@default never {x}}",
            &[(13, "@default block with \"never\" parameter cannot have a body")],
        ),
    ]);
}

/// ngtsc does not transform a template with one, also if it is in a block that would be left out.
#[test]
fn an_i18n_error_hides_the_others() {
    assert_errors(&[
        (
            "{{ a + }}<b i18n-innerHTML=\"x\" innerHTML=\"{{ b + }}\" #a-b></b><b i18n-outerHTML=\"y\" outerHTML=\"z\"></b>",
            &[
                (12, "Translating attribute 'innerHTML' is disallowed for security reasons."),
                (65, "Translating attribute 'outerHTML' is disallowed for security reasons."),
            ],
        ),
        (
            "@switch (a) {<b i18n-innerHTML=\"x\" innerHTML=\"b\"></b>}",
            &[(16, "Translating attribute 'innerHTML' is disallowed for security reasons.")],
        ),
        (
            "@defer {} @error (x) {<b i18n-innerHTML=\"x\" innerHTML=\"b\"></b>}",
            &[(25, "Translating attribute 'innerHTML' is disallowed for security reasons.")],
        ),
    ]);
}

/// The error is after the white space of the value.
#[test]
fn events_without_a_handler() {
    assert_errors(&[
        ("<b (click)=\"\"></b>", &[(12, "Empty expressions are not allowed")]),
        ("<b (click)=\"  \"></b>", &[(14, "Empty expressions are not allowed")]),
        ("<b [(x)]=\" \\n \"></b>", &[(14, "Empty expressions are not allowed")]),
        ("<b (click)=\" // c\"></b>", &[(13, "Empty expressions are not allowed")]),
        ("<b on-x></b>", &[(3, "Empty expressions are not allowed")]),
    ]);
}
