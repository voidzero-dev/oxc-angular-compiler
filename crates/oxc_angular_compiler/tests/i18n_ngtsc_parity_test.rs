//! i18n messages and their placeholders, compared with ngtsc.
//!
//! Every expected output, message and offset is what `@angular/compiler-cli` of the named
//! version (22.3.3 for [`LATEST`]) gives for the same inline template. The output is compared
//! without whitespace, and with the quotes of our printer.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    AngularVersion, TransformOptions, TransformResult, transform_angular_file,
};

const LATEST: &str = "22.3.3";

const PREFIX: &str = "import { Component } from '@angular/core';\n\
     @Component({ selector: 'x', template: `";

fn transform(version: &str, template: &str) -> TransformResult {
    let source = format!("{PREFIX}{template}` }})\nexport class X {{ [k: string]: any }}\n");
    let allocator = Allocator::default();
    let options = TransformOptions {
        angular_version: AngularVersion::parse(version),
        emit_class_metadata: false,
        ..Default::default()
    };
    transform_angular_file(&allocator, "x.ts", &source, Some(&options), None)
}

/// Checks that the output has each of `expected`, written without whitespace.
#[track_caller]
fn check(version: &str, template: &str, expected: &[&str]) {
    let result = transform(version, template);
    assert!(result.diagnostics.is_empty(), "`{template}`: {:?}", result.diagnostics);
    let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    for part in expected {
        assert!(code.contains(part), "`{template}`: missing `{part}` in:\n{code}");
    }
}

/// Checks the messages of the errors.
#[track_caller]
fn check_errors(version: &str, template: &str, expected: &[&str]) {
    let diagnostics = transform(version, template).diagnostics;
    let messages: Vec<&str> = diagnostics.iter().map(|d| d.message.as_ref()).collect();
    assert_eq!(messages, expected, "`{template}`");
}

#[test]
fn interpolations_have_the_names_of_the_message() {
    // Named by the raw text of the expression, so the two are not the same placeholder.
    check(
        LATEST,
        "<div i18n>Hi {{ name }}, dear {{name}}</div>",
        &[
            r#"$localize`Hi${"\uFFFD0\uFFFD"}:INTERPOLATION:,dear${"\uFFFD1\uFFFD"}:INTERPOLATION_1:`"#,
        ],
    );
    // The expressions of an ICU are named before those of the text after it.
    check(
        LATEST,
        "<div i18n>{n, plural, =1 {{{a}} x} other {{{b}}}} {{b}} {{a}}</div>",
        &[
            r#"$localize`${i18n_0}:ICU@@3215748403175940681:${"\uFFFD3\uFFFD"}:INTERPOLATION_1:${"\uFFFD4\uFFFD"}:INTERPOLATION:`"#,
        ],
    );
    // The message has the content of `@empty` after that of `@for`, the view order is another one.
    check(
        LATEST,
        "<div i18n>@for (x of items; track x) {{{x}}} @empty {{{y}}}</div>",
        &[
            r#"${"\uFFFD0:1\uFFFD"}:INTERPOLATION:${"\uFFFD/*3:1\uFFFD"}:CLOSE_BLOCK_FOR:"#,
            r#"${"\uFFFD0:2\uFFFD"}:INTERPOLATION_1:${"\uFFFD/*4:2\uFFFD"}:CLOSE_BLOCK_EMPTY:"#,
        ],
    );
    check(
        LATEST,
        "<div i18n>{{ '}}' }} {{x}}</div>",
        &[
            r#"$localize`${"\uFFFD0\uFFFD"}:INTERPOLATION:${"\uFFFD1\uFFFD"}:INTERPOLATION_1:`"#,
            r#"ɵɵi18nExp("}}")(ctx.x);"#,
        ],
    );
}

#[test]
fn an_interpolation_in_raw_text_is_no_placeholder() {
    check_errors(
        LATEST,
        "<div i18n>a <textarea>{{x}}</textarea></div>",
        &["Unhandled i18n metadata type for text interpolation: Text"],
    );
}

#[test]
fn icu_placeholders_are_those_of_the_message() {
    check(
        LATEST,
        "<div i18n>{x, select, a {{{ '}}' }} t} other {o}}</div>",
        &[
            r#"{"INTERPOLATION":"\uFFFD1\uFFFD","VAR_SELECT":"\uFFFD0\uFFFD"}"#,
            r#"ɵɵi18nExp(ctx.x)("}}");"#,
        ],
    );
    // In the order of the message: an element's content, its start tag, what follows it.
    check(
        LATEST,
        r#"<div i18n>{x, select, a {<i title="{{a}}">{{c}}</i>{{b}}} other {{{y}}}}</div>"#,
        &["ɵɵi18nExp(ctx.x)(ctx.c)(ctx.a)(ctx.b)(ctx.y);"],
    );
}

#[test]
fn icu_cases_and_placeholders_have_the_key_order_of_javascript() {
    // The ids are of `1 {one} 2 {two} b {B} other {o}`.
    check(
        LATEST,
        "<div i18n>{x, select, b {B} 2 {two} 1 {one} other {o}}</div>",
        &["MSG_EXTERNAL_9192447411558370309$$", "{VAR_SELECT,select,1{one}2{two}b{B}other{o}}"],
    );
    check(
        LATEST,
        "<div i18n>hello {x, plural, other {o} =1 {one} 10 {ten} 2 {two}} bye</div>",
        &["MSG_EXTERNAL_4930170621687269094$$", ":ICU@@3931617612944751416:"],
    );
    check(
        LATEST,
        r#"<div i18n>{x, select, a {{{ a // i18n(ph="foo bar") }}} other {{{ b // i18n(ph='1') }}}}</div>"#,
        &["ɵɵi18nExp(ctx.b)(ctx.x)(ctx.a);"],
    );
}

#[test]
fn a_script_is_dropped_in_every_namespace() {
    for (version, template, expected) in [
        (LATEST, "<foo:div><script>a</script><b></b></foo:div>", ""),
        (LATEST, "<foo:div ngNonBindable><script>a</script><b></b></foo:div>", ""),
        (LATEST, "<math><script>a</script><mi/></math>", ""),
        ("21.2.28", "<math><script>a</script><mi/></math>", "script"),
    ] {
        let result = transform(version, template);
        assert!(result.diagnostics.is_empty(), "`{template}`: {:?}", result.diagnostics);
        let script = if result.code.contains(r#""script""#) { "script" } else { "" };
        assert_eq!(script, expected, "`{template}`: {}", result.code);
    }
}

#[test]
fn a_link_in_svg_is_an_element() {
    check(
        LATEST,
        r#"<svg><link rel="stylesheet" href="a.css"/></svg>"#,
        &[
            r#"consts:[["rel","stylesheet","href",i0.ɵɵtrustConstantResourceUrl`a.css`]]"#,
            r#"i0.ɵɵnamespaceSVG();i0.ɵɵdomElementStart(0,"svg");i0.ɵɵdomElement(1,"link",0);"#,
        ],
    );
}

#[test]
fn a_colon_after_the_path_of_a_stylesheet_url_ends_no_scheme() {
    // Angular loads the stylesheet of the first two, and keeps the other element.
    for (url, loaded) in [("a.css?v=1:2", true), ("x/a:b.css", true), ("a:b.css", false)] {
        let template = format!(r#"<link rel="stylesheet" href="{url}"><p></p>"#);
        let result = transform(LATEST, &template);
        assert_eq!(!result.code.contains(r#""link""#), loaded, "{url}: {}", result.code);
    }
}

#[test]
fn a_style_in_ng_non_bindable_is_dropped() {
    let result = transform(LATEST, "<div ngNonBindable><style>.a{color:red}</style>x</div>");
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(!result.code.contains("color"), "{}", result.code);
}

#[test]
fn the_last_of_a_repeated_class_or_style_attribute_is_kept() {
    check(LATEST, r#"<b class="q" title="t" class="r"></b>"#, &[r#"consts:[["title","t",1,"r"]]"#]);
    check(
        LATEST,
        r#"<b style="color:red" style="width:1px"></b>"#,
        &[r#"consts:[[2,"width","1px"]]"#],
    );
    // Also in the copy of the attributes on the template of a control flow block.
    check(
        LATEST,
        r#"@if (x) {<b class="a" class="b"></b>}"#,
        &[r#"consts:[[1,"b"]]"#, r#"0,X_Conditional_0_Template,1,0,"b",0);"#],
    );
    // The other attributes are all there.
    check(LATEST, r#"<b foo="a" foo="b"></b>"#, &[r#"consts:[["foo","a","foo","b"]]"#]);
}

#[test]
fn empty_bindings_take_part_in_directive_matching_only() {
    check(LATEST, "<b [class.d]></b>", &[r#"decls:1,vars:0,consts:[[3,"d"]]"#]);
    check(LATEST, r#"<b [style.e.px]=""></b>"#, &[r#"decls:1,vars:0,consts:[[3,"e"]]"#]);
    // An attribute binding does not, so it has no value to render.
    check(
        LATEST,
        r#"<b [attr.f]="" [attr.g]="1"></b>"#,
        &["decls:1,vars:1,template:", r#"ɵɵdomElement(0,"b");"#, r#"ɵɵattribute("g",1);"#],
    );
}

#[test]
fn deferred_times_are_not_rounded() {
    check(
        LATEST,
        "@defer { a } @placeholder (minimum 1.5ms) { b } @loading (minimum 0.5s; after 10.25ms) { c }",
        &["consts:[[500,10.25],[1.5]]"],
    );
    check(
        LATEST,
        "@defer { a } @placeholder (minimum 5000000000ms) { b }",
        &["consts:[[5000000000]]"],
    );
    check_errors(
        LATEST,
        "@defer { a } @placeholder (minimum .5s) { b }",
        &["Could not parse time value of parameter \"minimum\""],
    );
}

#[test]
fn an_empty_let_of_a_for_block_is_a_let_parameter() {
    check_errors(
        LATEST,
        "@for (x of items; track x; let ) { a }",
        &[
            r#"Invalid @for loop "let" parameter. Parameter should match the pattern "<name> = <variable name>""#,
        ],
    );
}

#[test]
fn an_operator_on_a_constant_is_constant_in_a_literal() {
    check(
        LATEST,
        r#"<b [title]="f([a, void 1, (1), typeof 'x', (undefined), {k: (2)}])"></b>"#,
        &[
            r#"const_c0=()=>({k:2});const_c1=(a0,a1)=>[a0,void1,1,typeof"x",undefined,a1];"#,
            r#"ɵɵdomProperty("title",ctx.f(i0.ɵɵpureFunction2(2,_c1,ctx.a,i0.ɵɵpureFunction0(1,_c0))));"#,
        ],
    );
}

#[test]
fn the_fallback_of_ng_content_comes_before_the_projection() {
    // The number in `$index_2` is the id of the view of the `@for`.
    check(
        LATEST,
        "<ng-content>@for (x of items; track x) {@if (x) {{{ $odd }}}}</ng-content>",
        &["constɵ$index_2_r1=i0.ɵɵnextContext().$index;"],
    );
}

#[test]
fn an_attribute_binding_on_ng_container_is_an_error_since_20_3_3() {
    let template = r#"<ng-container [attr.x]="y"></ng-container>"#;
    let error =
        "Attribute bindings are not supported on ng-container. Use property bindings instead.";
    for version in ["20.3.3", "21.0.0", LATEST] {
        check_errors(version, template, &[error]);
    }
    for version in ["19.2.25", "20.3.2", "21.0.0-next.5"] {
        check_errors(version, template, &[]);
    }
    check_errors(LATEST, r#"<svg><ng-container [attr.x]="y"><g/></ng-container></svg>"#, &[]);
}

#[test]
fn an_event_attribute_cannot_be_translated() {
    let error = "Translating attribute 'onclick' is disallowed for security reasons.";
    let template = r#"<div i18n-onclick onclick="foo">a</div>"#;
    for version in ["20.3.27", "21.2.19", "22.0.2", LATEST] {
        check_errors(version, template, &[error]);
    }
    // Read in the published packages: these do not check it yet.
    for version in ["19.2.25", "20.3.26", "21.2.18", "22.0.1", "22.1.0-next.0"] {
        check_errors(version, template, &[]);
    }
    check_errors(
        LATEST,
        "<div i18n-ONfoo>a</div>",
        &["Translating attribute 'ONfoo' is disallowed for security reasons."],
    );
    check_errors(LATEST, r#"<div i18n-only only="a" i18n-on on="b">a</div>"#, &[]);
}

#[test]
fn a_message_without_content_is_ignored() {
    check(
        LATEST,
        r#"<ng-template i18n="m|d"></ng-template>"#,
        &["functionX_ng_template_0_Template(rf,ctx){}", "decls:1,vars:0,template:"],
    );
    let result = transform(LATEST, "<div i18n>@let q = a;</div>");
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(!result.code.contains("i18n"), "{}", result.code);
    check(
        LATEST,
        "<ng-template i18n><!-- c --></ng-template><p i18n>a</p>",
        &["i18n_0=$localize`a`", "decls:3,vars:0,consts:", "return[i18n_0];"],
    );
}

#[test]
fn a_message_inside_of_another_one_is_an_error() {
    const ERROR: &str = "Cannot mark an element as translatable inside of a translatable section. Please remove the nested i18n marker.";
    for version in ["19.2.14", LATEST] {
        check_errors(version, "<div i18n>a <span i18n>b</span></div>", &[ERROR]);
        check_errors(version, "<div i18n>@if (x) {<b i18n>c</b>}</div>", &[ERROR]);
        // The error comes before that of the attributes of the element.
        check_errors(
            version,
            "<div i18n>a <b i18n #r #r>b</b></div>",
            &[ERROR, r##"Reference "#r" is defined more than once"##],
        );
        // An element that is left out never closes its message.
        check_errors(version, "<script i18n>x</script><div i18n>a</div><p i18n>b</p>", &[ERROR]);
        check_errors(version, "<style i18n>x</style><div i18n>a</div>", &[ERROR]);
    }
    // Only the content of an element is a section.
    check_errors(LATEST, r#"<div i18n>a <span i18n-title title="t">b</span></div>"#, &[]);
}

#[test]
fn the_translated_attributes_of_a_dropped_element_are_checked() {
    check_errors(
        LATEST,
        r#"<style i18n-innerHTML innerHTML="x"></style>"#,
        &["Translating attribute 'innerHTML' is disallowed for security reasons."],
    );
    check_errors(
        LATEST,
        r#"<script i18n-onload onload="x"></script>"#,
        &["Translating attribute 'onload' is disallowed for security reasons."],
    );
}

#[test]
fn a_template_on_which_angular_throws_while_emitting_is_an_error() {
    const EMPTY: &str = "AssertionError: Unsupported reification of ir.Expression kind: EmptyExpr";
    const TARGET: &str = "All attributes should have an element-like target.";
    const PROJECT_AS: &str = "ngProjectAs must have a string literal value";
    for (template, error) in [
        ("@defer (when ) { a }", EMPTY),
        ("@defer (hydrate when ) { a }", EMPTY),
        ("<b>{, plural, =1 {a}}</b>", EMPTY),
        (r#"<b [animate.enter]=""></b>"#, EMPTY),
        (r#"<b animate.enter="{{x}}"></b>"#, "Unhandled expression kind: Interpolation"),
        (r#"<b class.b="{{x}}"></b>"#, "Unexpected interpolation in ClassName binding"),
        (r#"<b ngProjectAs="{{x}}"></b>"#, PROJECT_AS),
        (r#"<b [ngProjectAs]="'q'"></b>"#, PROJECT_AS),
        (r#"<b (ngProjectAs)="x"></b>"#, PROJECT_AS),
        (r#"<b ngProjectAs="q" i18n-ngProjectAs></b>"#, PROJECT_AS),
        (r#"<ng-content animate.enter="a" />"#, TARGET),
        ("<ng-content ngNonBindable />", TARGET),
        ("<ng-content i18n>a</ng-content>", "Unhandled i18n metadata type for element: Message"),
    ] {
        check_errors(LATEST, template, &[error]);
    }
}

#[test]
fn an_empty_ng_project_as_has_an_undefined_selector() {
    check(LATEST, "<b ngProjectAs></b>", &[r#"consts:[["ngProjectAs","",5,undefined]]"#]);
    check(LATEST, "<ng-content ngProjectAs />", &[r#"=["ngProjectAs","",5,undefined];"#]);
}

#[test]
fn a_pipe_of_an_animation_has_variables_but_no_slot() {
    check(
        LATEST,
        r#"<b [animate.enter]="x | p"></b>"#,
        &["decls:1,vars:2,", "returni0.ɵɵpipeBind1(null,0,ctx.x);"],
    );
}

#[test]
fn the_attributes_of_ng_content_are_pooled_since_21_2_16() {
    let template = r#"<ng-content title="x" />"#;
    // Read in the published packages: 21.2.15 and 22.0.0-rc.2 do not pool them.
    for version in ["21.2.16", "22.0.0-rc.3", LATEST] {
        check(version, template, &[r#"const_c1=["title","x"];"#, "i0.ɵɵprojection(0,0,_c1);"]);
    }
    for version in ["19.2.14", "20.3.7", "21.2.15", "22.0.0-rc.2"] {
        check(version, template, &[r#"i0.ɵɵprojection(0,0,["title","x"]);"#]);
    }
}

#[test]
fn the_namespace_of_an_attribute_binding_ends_at_the_first_colon() {
    check(
        LATEST,
        r#"<b [attr.foo:bar]="x" [attr.xlink:href]="x"></b>"#,
        &[r#"i0.ɵɵattribute("bar",ctx.x,null,"foo")("href",ctx.x,null,"xlink");"#],
    );
    // 22.3 reports a name that starts with a colon.
    for version in ["19.2.14", "22.2.4"] {
        check(
            version,
            r#"<b [attr.:foo]="x" [attr.:xlink:href]="x"></b>"#,
            &[r#"i0.ɵɵattribute("foo",ctx.x)("xlink:href",ctx.x);"#],
        );
    }
}

#[test]
fn an_attribute_binding_of_a_host_has_no_namespace() {
    let source = "import { Directive } from '@angular/core';\n@Directive({ selector: 'x', host: { '[attr.xlink:href]': 'x' } })\nexport class X { x: any; }\n";
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "x.ts", source, None, None);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    assert!(
        result.code.contains(r#"i0.ɵɵattribute("xlink:href",ctx.x,i0.ɵɵsanitizeUrlOrResourceUrl)"#),
        "{}",
        result.code
    );
}

#[test]
fn a_leading_colon_of_a_static_attribute_is_dropped_before_22_3() {
    let template = r#"<b :xml:lang="q" :title="{{x}}" :class="c"></b>"#;
    for version in ["19.2.14", "21.2.10", "22.2.4"] {
        check(version, template, &[r#"consts:[["xml:lang","q",1,"c",3,"title"]]"#]);
    }
    check_errors(
        LATEST,
        r#"<b :xml:lang="q"></b>"#,
        &["Invalid attribute name ':xml:lang'. Attribute names cannot start with a colon."],
    );
}

#[test]
fn a_closure_message_names_the_source_of_its_placeholders() {
    check(
        LATEST,
        r#"<div i18n>Hi {{ name }} <b class="x">{{name}}</b> {n, plural, =1 {one {{x}}} other {<i title="q">y</i>}}</div>"#,
        &[
            r#"{original_code:{"closeBoldText":"</b>","icu":"{n,plural,=1{one{{x}}}other{<ititle=\"q\">y</i>}}","interpolation":"{{name}}","interpolation_1":"{{name}}","startBoldText":"<bclass=\"x\">"}});"#,
        ],
    );
    check(
        LATEST,
        r#"<b title="{{ y | p }}" i18n-title></b>"#,
        &[r#"{original_code:{"interpolation":"{{y|p}}"}});"#],
    );
    // A message without placeholders has neither object.
    check(LATEST, "<div i18n>text only</div>", &[r#"goog.getMsg("textonly");"#]);
}

#[test]
fn a_closure_message_quotes_the_source_as_written() {
    let strip = |s: &str| s.chars().filter(|c| !c.is_whitespace()).collect::<String>();
    let code = |source: &str| {
        let allocator = Allocator::default();
        let result = transform_angular_file(&allocator, "x.ts", source, None, None);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        result.code
    };
    let string = code(
        r#"import { Component } from '@angular/core';
@Component({ selector: 'x', template: '<b i18n>it\'s {{ "\u00e9" + x }}\n <i title=\'a\'>{{ f(\'q\') }}</i></b>' })
export class X { x = 1; f(a: any) {} }
"#,
    );
    let expected = r#"original_code: {"closeItalicText":"</i>","interpolation":"{{ \"\\u00e9\" + x }}","interpolation_1":"{{ f(\\'q\\') }}","startItalicText":"<i title=\\'a\\'>"}"#;
    assert!(strip(&string).contains(&strip(expected)), "{string}");
    let template_literal = code(
        "import { Component } from '@angular/core';\r\n@Component({ selector: 'x', template: `<b i18n>\r\n{n, plural,\r\n=1 {a}}\r\n b {{\r\nx }}</b>` })\r\nexport class X {}\r\n",
    );
    let expected =
        r#"original_code: {"icu":"{n, plural,\r\n=1 {a}}","interpolation":"{{\r\nx }}"}"#;
    assert!(strip(&template_literal).contains(&strip(expected)), "{template_literal}");
}

#[test]
fn the_name_of_a_closure_message_has_the_shortest_path_relative_to_a_root() {
    let name = |root_dirs: &[&str]| {
        let source = "import { Component } from '@angular/core';\n@Component({ selector: 'x', template: `<b i18n>a</b>` })\nexport class X {}\n";
        let allocator = Allocator::default();
        let options = TransformOptions {
            root_dirs: Some(root_dirs.iter().map(|dir| (*dir).to_string()).collect()),
            ..Default::default()
        };
        let result =
            transform_angular_file(&allocator, "/p/src/app/x.ts", source, Some(&options), None);
        let start = result.code.find("$$").expect("a message");
        let end = result.code[start..].find(" =").expect("an assignment");
        result.code[start + 2..start + end].to_string()
    };
    assert_eq!(name(&["/p"]), "SRC_APP_X_TS_0");
    assert_eq!(name(&["/p", "/p/src/app", "/p/src"]), "X_TS_0");
    // Unlike `ɵsetClassDebugInfo`, which leaves out a file outside of the roots.
    assert_eq!(name(&["/p/src/lib"]), "___APP_X_TS_0");
    assert_eq!(name(&[]), "_P_SRC_APP_X_TS_0");
}

/// The ids of the messages with `i18nPreserveWhitespaceForLegacyExtraction: false`: the names
/// of the `goog.getMsg` variables, and the legacy ids of the `$localize` messages.
fn trimmed_ids(version: &str, template: &str, preserve_whitespaces: bool) -> Vec<String> {
    let source = format!("{PREFIX}{template}` }})\nexport class X {{ [k: string]: any }}\n");
    let allocator = Allocator::default();
    let options = TransformOptions {
        angular_version: AngularVersion::parse(version),
        enable_i18n_legacy_message_id_format: true,
        i18n_preserve_whitespace_for_legacy_extraction: false,
        preserve_whitespaces: Some(preserve_whitespaces),
        ..Default::default()
    };
    let result = transform_angular_file(&allocator, "x.ts", &source, Some(&options), None);
    assert!(result.diagnostics.is_empty(), "`{template}`: {:?}", result.diagnostics);
    let names = result.code.split("const MSG_EXTERNAL_").skip(1).map(|s| s.split("$$").next());
    let legacy = result.code.split("$localize `:").skip(1).map(|s| s.split(':').next());
    names.zip(legacy).map(|(name, ids)| format!("{} {}", name.unwrap(), ids.unwrap())).collect()
}

#[test]
fn message_ids_without_insignificant_whitespace() {
    let check = |template: &str, expected: &[&str]| {
        assert_eq!(trimmed_ids(LATEST, template, false), expected, "`{template}`");
    };
    // Those of `<div i18n>hello {{a}} <b>x</b></div>`.
    let id = "6091719173405964279 ␟22bccba2bebd44936838e4dcf95369147e6e739b␟6091719173405964279";
    check("<div i18n>\n  hello   {{ a }}\n  <b> x </b>\n</div>", &[id]);
    // The text of an attribute is not trimmed, but its expressions are normalized.
    check(
        r#"<b title="  a  {{ x+1 }}  b " i18n-title></b>"#,
        &["614109761691073782 ␟ebd244318e3ca3100fa45cb4d434650d4fb14bdb␟614109761691073782"],
    );
    // An ICU has the id of its element.
    check(
        "<div i18n>{n, plural, =1 { one  {{ x }} } other { <b>  y  </b> }}</div>",
        &["4333612809999824382 ␟e2fdd8a3e55a9b3907c391c6c5ef42f8455b12dd␟4333612809999824382"],
    );
    // The second pass of `I18nMetaVisitor` computes the id of an ICU inside of a message again,
    // but takes the legacy ids of the first one.
    check(
        "<div i18n>\n {n, plural, =1 { one  {{ x }} } other { <b>  y  </b> }}\n</div>",
        &[
            "581801643918728622 ␟a06d6dbb2dc8dfab0d9b5c2e1ea6b61cd44cbdad␟1912318877295318091",
            "1552402458618347599 ␟2ee83c09cc42c496b82959cf7f039a167afd9c14␟1552402458618347599",
        ],
    );
}

#[test]
fn a_message_with_preserved_whitespace_is_trimmed_for_its_id_and_text() {
    // Angular keeps the message of its only pass.
    let template = "<div i18n>\n  hello   {{ a }}\n  <b> x </b>\n</div>";
    let id = "6091719173405964279 ␟22bccba2bebd44936838e4dcf95369147e6e739b␟6091719173405964279";
    assert_eq!(trimmed_ids(LATEST, template, true), [id]);
}

#[test]
fn an_expression_in_a_message_id_is_normalized_as_the_version_does() {
    let id = |version, template| {
        let ids = trimmed_ids(version, template, false);
        ids[0].split(' ').next().unwrap().to_string()
    };
    let parenthesized = "<div i18n>{{ (a + b) * c }}</div>";
    assert_eq!(id("19.2.14", parenthesized), "3663680327876521");
    assert_eq!(id("20.3.7", parenthesized), "2947988653771573039");
    assert_eq!(id(LATEST, parenthesized), "2947988653771573039");
    let negated = "<div i18n>{{ - -a }}</div>";
    assert_eq!(id("22.2.4", negated), "6745377633027201042");
    assert_eq!(id(LATEST, negated), "515645197342707484");
}
