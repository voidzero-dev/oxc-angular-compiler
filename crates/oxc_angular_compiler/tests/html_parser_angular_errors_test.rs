//! HTML lexer and parser errors carry Angular's message, count, order and span, and
//! block parameters keep their text as written. Every expected message and labelled
//! text below is what `ngc` from `@angular/compiler-cli` 22.3.0 reports for the same
//! inline template. An empty Angular span is widened to one character, as `ngc` does.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, compile_template_to_js, transform_angular_file};

fn inline_source(template: &str) -> String {
    format!(
        "import {{ Component }} from '@angular/core';\n@Component({{ selector: 'x-cut', \
         template: `{template}` }})\nexport class Cut {{ value = 1 }}\n"
    )
}

/// Each error of the inline `template` as `(message, labelled text)`.
fn errors(template: &str) -> Vec<(String, String)> {
    let source = inline_source(template);
    let allocator = Allocator::default();
    let options = TransformOptions::default();
    let result = transform_angular_file(&allocator, "/x/cut.ts", &source, Some(&options), None);
    result
        .diagnostics
        .iter()
        .map(|d| {
            let label = d.labels.first().unwrap_or_else(|| panic!("expected a label: {d:?}"));
            let start = label.offset() as usize;
            let text = &source[start..start + label.len() as usize];
            (d.message.to_string(), text.to_string())
        })
        .collect()
}

/// `(template, [(message, labelled text)])`.
const CASES: &[(&str, &[(&str, &str)])] = &[
    (
        "<div></span>",
        &[(
            "Unexpected closing tag \"span\". It may happen when the tag has already been closed by another tag. For more info see https://www.w3.org/TR/html5/syntax.html#closing-elements-that-have-implied-end-tags",
            "</span>",
        )],
    ),
    (
        "<svg></svg></svg>",
        &[(
            "Unexpected closing tag \":svg:svg\". It may happen when the tag has already been closed by another tag. For more info see https://www.w3.org/TR/html5/syntax.html#closing-elements-that-have-implied-end-tags",
            "</svg>",
        )],
    ),
    ("<input></input>", &[("Void elements do not have end tags \"input\"", "</input>")]),
    ("@if (a) {", &[("Unclosed block \"if\"", "@if (a) {")]),
    (
        "@if (a) {@for (x of y; track x) {",
        &[
            ("Unclosed block \"if\"", "@if (a) {"),
            ("Unclosed block \"for\"", "@for (x of y; track x) {"),
        ],
    ),
    ("<div a=\"1\"<p></p>", &[("Opening tag \"div\" not terminated.", "<div a=\"1\"")]),
    ("<div a=\"1\"", &[("Opening tag \"div\" not terminated.", "<div a=\"1\"")]),
    ("<div/>", &[("Only void, custom and foreign elements can be self closed \"div\"", "<div")]),
    (
        "@let x = 1",
        &[(
            "Incomplete @let declaration \"x\". @let declarations must be written as `@let <name> = <value>;`",
            "@let x = 1",
        )],
    ),
    (
        "@let x;",
        &[(
            "Incomplete @let declaration \"x\". @let declarations must be written as `@let <name> = <value>;`",
            "@let x",
        )],
    ),
    ("{a, select, b {c}", &[("Invalid ICU message. Missing '}'.", "`")]),
    (
        "{a, select, b c}}",
        &[
            (
                "Unexpected character \"EOF\" (Do you have an unescaped \"{\" in your template? Use \"{{ '{' }}\") to escape it.)",
                "`",
            ),
            ("Invalid ICU message. Missing '}'.", "`"),
        ],
    ),
    (
        "<div>}",
        &[(
            "Unexpected closing block. The block may have been closed earlier. If you meant to write the `}` character, you should use the \"&#125;\" HTML entity instead.",
            "}",
        )],
    ),
    ("<div>@if (a) {<p>}</div>", &[]),
    ("<div>@if (a) {<p>x}</div>", &[]),
    (
        "&unknown;",
        &[(
            "Unknown entity \"unknown\" - use the \"&#<decimal>;\" or  \"&#x<hex>;\" syntax",
            "&unknown;",
        )],
    ),
    ("&#;", &[("Unknown entity \"&#;\" - use the \"&#<decimal>;\" or  \"&#x<hex>;\" syntax", "`")]),
    (
        "&#x;",
        &[("Unknown entity \"&#x;\" - use the \"&#<decimal>;\" or  \"&#x<hex>;\" syntax", "`")],
    ),
    (
        "&#x110000;",
        &[(
            "Unknown entity \"&#x110000;\" - use the \"&#<decimal>;\" or  \"&#x<hex>;\" syntax",
            "`",
        )],
    ),
    ("&;", &[("Unknown entity \"\" - use the \"&#<decimal>;\" or  \"&#x<hex>;\" syntax", "&;")]),
    ("<?a", &[("Unexpected character \"EOF\"", "`")]),
    ("<!DOCTYPE html", &[("Unexpected character \"EOF\"", "`")]),
    ("<textarea>a", &[("Unexpected character \"EOF\"", "`")]),
    ("@iffy (a) {x}", &[("Unrecognized block @iffy.", "@iffy (a) {x}")]),
    ("@ifx {x}", &[("Unrecognized block @ifx.", "@ifx {x}")]),
    (
        "<div :a=\"1\"></div>",
        &[("Invalid attribute name ':a'. Attribute names cannot start with a colon.", ":a")],
    ),
    ("<a b=\"c", &[("Unexpected character \"EOF\"", "`")]),
    ("</div", &[("Unexpected character \"EOF\"", "`")]),
    (
        "@if (a ? ) {x}",
        &[
            ("Unexpected end of expression: a ?  at the end of the expression [a ? ]", "a ? "),
            (
                "Conditional expression a ? requires all 3 expressions at the end of the expression [a ? ]",
                "a ? ",
            ),
        ],
    ),
    (
        "@for (x of a(; track x) {x}",
        &[
            ("Unexpected end of expression: a( at the end of the expression [a(]", "x of a("),
            ("Missing expected ) at the end of the expression [a(]", "x of a("),
        ],
    ),
    (
        "@for ((x of a; track x) {x}",
        &[
            ("Unclosed parentheses in expression", "(x of a"),
            (
                "Cannot parse expression. @for loop expression must match the pattern \"<identifier> of <expression>\"",
                "(x of a",
            ),
        ],
    ),
    (
        "@defer {x} @placeholder (minimum 1s ) {y}",
        &[("Could not parse time value of parameter \"minimum\"", "@placeholder (minimum 1s ) {")],
    ),
    ("<p>a<?b?>c</p>", &[]),
    (
        "@if (a) {<svg><g>}",
        &[(
            "Unexpected closing block. The block may have been closed earlier. Did you forget to close the <:svg:g> element? If you meant to write the `}` character, you should use the \"&#125;\" HTML entity instead.",
            "}",
        )],
    ),
    // `@` in an ICU case is text (Angular's `_isTextEnd`); a nested ICU with an error
    // drops its case only; `@content` is lexed as a block; `a@letter` is an
    // incomplete `@let`; a tag's namespace is read through the blocks around it.
    ("<span i18n>{n, plural, =1 {write to me@forum.com} other {x}}</span>", &[]),
    ("{n, plural, other {see a@iffy}}", &[]),
    ("<p>{n, select, x {user@elsewhere.org}}</p>", &[]),
    ("{a, select, x {a<b>b@iffy</b>}}", &[]),
    ("{a, select, x {a@error.com}}", &[]),
    ("{a, select, x {a@letter}}", &[]),
    (
        "{a, select, x {{b, select, y {</i>}}}}",
        &[(
            "Unexpected closing tag \"i\". It may happen when the tag has already been closed by another tag. For more info see https://www.w3.org/TR/html5/syntax.html#closing-elements-that-have-implied-end-tags",
            "</i>",
        )],
    ),
    (
        "<p>{a, select, x {{b, select, y {<br></br>}}}}</p>",
        &[("Void elements do not have end tags \"br\"", "</br>")],
    ),
    (
        "{a, select, x {{b select}}}",
        &[
            (
                "Unexpected character \"EOF\" (Do you have an unescaped \"{\" in your template? Use \"{{ '{' }}\") to escape it.)",
                "`",
            ),
            ("Invalid ICU message. Missing '}'.", "{"),
        ],
    ),
    (
        "{a, select, x {</i>} y {</b>}}",
        &[
            (
                "Unexpected closing tag \"i\". It may happen when the tag has already been closed by another tag. For more info see https://www.w3.org/TR/html5/syntax.html#closing-elements-that-have-implied-end-tags",
                "</i>",
            ),
            (
                "Unexpected closing tag \"b\". It may happen when the tag has already been closed by another tag. For more info see https://www.w3.org/TR/html5/syntax.html#closing-elements-that-have-implied-end-tags",
                "</b>",
            ),
        ],
    ),
    ("<div title=\"&#12", &[("Unexpected character \"EOF\"", "`")]),
    ("<div title=&#12", &[("Unexpected character \"EOF\"", "`")]),
    ("<div title=a&amp;b></div>", &[]),
    (
        "<p>@contentChild</p>",
        &[(
            "Incomplete block \"contentChild\". If you meant to write the @ character, you should use the \"&#64;\" HTML entity instead.",
            "@contentChild",
        )],
    ),
    ("@contents {x}", &[("Unrecognized block @contents.", "@contents {x}")]),
    (
        "<p>a@letter</p>",
        &[(
            "Incomplete @let declaration \"@let\". @let declarations must be written as `@let <name> = <value>;`",
            "@let",
        )],
    ),
    (
        "a@let",
        &[(
            "Incomplete @let declaration \"@let\". @let declarations must be written as `@let <name> = <value>;`",
            "@let",
        )],
    ),
    (
        "<svg>@if (a) {@if (b) {</a>}}</svg>",
        &[(
            "Unexpected closing tag \":svg:a\". It may happen when the tag has already been closed by another tag. For more info see https://www.w3.org/TR/html5/syntax.html#closing-elements-that-have-implied-end-tags",
            "</a>",
        )],
    ),
    (
        "<math>@for (x of y; track x) {<mi></b>}</math>",
        &[
            (
                "Unexpected closing tag \":math:b\". It may happen when the tag has already been closed by another tag. For more info see https://www.w3.org/TR/html5/syntax.html#closing-elements-that-have-implied-end-tags",
                "</b>",
            ),
            (
                "Unexpected closing block. The block may have been closed earlier. Did you forget to close the <:math:mi> element? If you meant to write the `}` character, you should use the \"&#125;\" HTML entity instead.",
                "}",
            ),
        ],
    ),
];

/// An entity error in an attribute value stops the tag, as Angular's
/// `_consumeTagOpen` does: the "Opening tag not terminated" and "Unexpected closing
/// tag" errors are what `ngc` reports. The entity error before them is ours only
/// (Angular swallows it); it is kept.
const ATTRIBUTE_ENTITY_CASES: &[(&str, &[(&str, &str)])] = &[
    (
        "<div title=\"&foo;\"></div>",
        &[
            ("Unknown entity \"foo\" - use the \"&#<decimal>;\" or  \"&#x<hex>;\" syntax", "&foo;"),
            ("Opening tag \"div\" not terminated.", "<div title=\"&foo;"),
            (
                "Unexpected closing tag \"div\". It may happen when the tag has already been closed by another tag. For more info see https://www.w3.org/TR/html5/syntax.html#closing-elements-that-have-implied-end-tags",
                "</div>",
            ),
        ],
    ),
    (
        "<div title=&#12></div>",
        &[
            (
                "Unable to parse entity \"&#12>\" - decimal character reference entities must end with \";\"",
                "<",
            ),
            ("Opening tag \"div\" not terminated.", "<div title=&#12>"),
            (
                "Unexpected closing tag \"div\". It may happen when the tag has already been closed by another tag. For more info see https://www.w3.org/TR/html5/syntax.html#closing-elements-that-have-implied-end-tags",
                "</div>",
            ),
        ],
    ),
    (
        "<svg><g title=\"&foo;\"></g></svg>",
        &[
            ("Unknown entity \"foo\" - use the \"&#<decimal>;\" or  \"&#x<hex>;\" syntax", "&foo;"),
            ("Opening tag \":svg:g\" not terminated.", "<g title=\"&foo;"),
            (
                "Unexpected closing tag \":svg:g\". It may happen when the tag has already been closed by another tag. For more info see https://www.w3.org/TR/html5/syntax.html#closing-elements-that-have-implied-end-tags",
                "</g>",
            ),
        ],
    ),
    (
        "<img src=\"&foo;\">",
        &[
            ("Unknown entity \"foo\" - use the \"&#<decimal>;\" or  \"&#x<hex>;\" syntax", "&foo;"),
            ("Opening tag \"img\" not terminated.", "<img src=\"&foo;"),
        ],
    ),
];

/// A quote ends a tag name, an attribute name and an unquoted value, as Angular's
/// `isNameEnd`: the tag is then incomplete, and "not terminated" up to the quote.
const QUOTE_AFTER_NAME_CASES: &[(&str, &[(&str, &str)])] = &[
    (
        "<a\"b>c</a>",
        &[
            ("Opening tag \"a\" not terminated.", "<a"),
            (
                "Unexpected closing tag \"a\". It may happen when the tag has already been closed by another tag. For more info see https://www.w3.org/TR/html5/syntax.html#closing-elements-that-have-implied-end-tags",
                "</a>",
            ),
        ],
    ),
    (
        "<div a\"b=c></div>",
        &[
            ("Opening tag \"div\" not terminated.", "<div a"),
            (
                "Unexpected closing tag \"div\". It may happen when the tag has already been closed by another tag. For more info see https://www.w3.org/TR/html5/syntax.html#closing-elements-that-have-implied-end-tags",
                "</div>",
            ),
        ],
    ),
    (
        "<div class=a\"b></div>",
        &[
            ("Opening tag \"div\" not terminated.", "<div class=a"),
            (
                "Unexpected closing tag \"div\". It may happen when the tag has already been closed by another tag. For more info see https://www.w3.org/TR/html5/syntax.html#closing-elements-that-have-implied-end-tags",
                "</div>",
            ),
        ],
    ),
    ("<img class=a\"b>", &[("Opening tag \"img\" not terminated.", "<img class=a")]),
];

/// A namespace prefix needs a name after it, as in Angular's `_consumePrefixAndName`:
/// `b:` stops the tag, and `</p:>` is an error at the `>`.
const PREFIX_WITHOUT_NAME_CASES: &[(&str, &[(&str, &str)])] = &[
    (
        "<a b:=c>x</a>",
        &[
            ("Opening tag \"a\" not terminated.", "<a b:"),
            (
                "Unexpected closing tag \"a\". It may happen when the tag has already been closed by another tag. For more info see https://www.w3.org/TR/html5/syntax.html#closing-elements-that-have-implied-end-tags",
                "</a>",
            ),
        ],
    ),
    ("<p>a</p:>", &[("Unexpected character \">\"", ">")]),
];

fn check(cases: &[(&str, &[(&str, &str)])]) {
    let mut mismatches = Vec::new();
    for (template, expected) in cases {
        let expected: Vec<(String, String)> =
            expected.iter().map(|(m, text)| (m.to_string(), text.to_string())).collect();
        let actual = errors(template);
        if actual != expected {
            mismatches
                .push(format!("{template:?}\n  expected {expected:?}\n  actual   {actual:?}"));
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

#[test]
fn html_errors_are_reported_like_angular() {
    check(CASES);
}

#[test]
fn attribute_entity_errors_stop_the_tag_like_angular() {
    check(ATTRIBUTE_ENTITY_CASES);
}

#[test]
fn a_quote_after_a_name_stops_the_tag_like_angular() {
    check(QUOTE_AFTER_NAME_CASES);
}

#[test]
fn a_prefix_without_a_name_is_an_error_like_angular() {
    check(PREFIX_WITHOUT_NAME_CASES);
}

/// Entities in an unquoted attribute value are decoded, as Angular's
/// `_consumeWithInterpolation` does: `ngc` emits `"title", "a&b"` and `"aAb"`.
#[test]
fn unquoted_attribute_values_decode_entities() {
    let source = inline_source("<div title=a&amp;b></div><p title=a&#65;b></p>");
    let allocator = Allocator::default();
    let options = TransformOptions::default();
    let js = transform_angular_file(&allocator, "/x/cut.ts", &source, Some(&options), None).code;
    let compact: String = js.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(compact.contains("consts:[[\"title\",\"a&b\"],[\"title\",\"aAb\"]]"), "{js}");
}

fn compile(template: &str) -> String {
    let allocator = Allocator::default();
    compile_template_to_js(&allocator, template, "Cut", "/x/cut.html")
        .unwrap_or_else(|d| panic!("{template:?} should compile: {d:?}"))
}

/// The body of the generated template function `name`.
fn function_body<'s>(js: &'s str, name: &str) -> &'s str {
    let start = js.find(&format!("function {name}(")).unwrap_or_else(|| panic!("no {name}: {js}"));
    let rest = &js[start..];
    &rest[..rest.find("\n}").unwrap_or(rest.len())]
}

/// A `}` closes the block and every element still open inside it, as Angular's tree
/// builder does: the `<span>` is a sibling of the `@if`, not a child of the `<p>`.
#[test]
fn block_close_closes_the_elements_left_open_inside_it() {
    let js = compile("@if (a) {<p>}<span>x</span>");
    let conditional = function_body(&js, "Cut_Conditional_0_Template");
    assert!(conditional.contains("\"p\""), "{js}");
    assert!(!conditional.contains("span"), "{js}");
    assert!(function_body(&js, "Cut_Template").contains("\"span\""), "{js}");
}

/// `<?b?>` is a processing instruction: it splits the text and is not emitted.
#[test]
fn processing_instruction_splits_the_text() {
    let js = compile("<p>a<?b?>c</p>");
    let template = function_body(&js, "Cut_Template");
    assert!(template.contains("ɵɵtext(1,\"a\")"), "{js}");
    assert!(template.contains("ɵɵtext(2,\"c\")"), "{js}");
    assert!(!js.contains("?b?"), "{js}");
}

/// Block parameters keep their trailing whitespace, so `@if (a )` and `@if (a)` are
/// different i18n placeholders, as Angular names them.
#[test]
fn block_parameters_keep_trailing_whitespace_in_i18n_placeholders() {
    let source = inline_source("<div i18n>@if (a ) {x} @if (a) {y}</div>");
    let allocator = Allocator::default();
    let options = TransformOptions::default();
    let js = transform_angular_file(&allocator, "/x/cut.ts", &source, Some(&options), None).code;
    assert!(
        js.contains("{$startBlockIf}x{$closeBlockIf}{$startBlockIf_1}y{$closeBlockIf}"),
        "{js}"
    );
}
