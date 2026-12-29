//! HTML Lexer tests.
//!
//! Ported from Angular's `test/ml_parser/lexer_spec.ts`.

use oxc_angular_compiler::parser::html::{HtmlLexer, HtmlTokenType, HtmlTokenizeResult, ICU_HINT};

// ============================================================================
// Helper Functions
// ============================================================================

/// Tokenizes HTML and returns the result.
fn tokenize(input: &str) -> HtmlTokenizeResult {
    HtmlLexer::new(input).tokenize()
}

/// Tokenizes HTML with selectorless mode enabled.
fn tokenize_selectorless(input: &str) -> HtmlTokenizeResult {
    HtmlLexer::new(input).with_selectorless(true).tokenize()
}

/// Tokenizes HTML with expansion forms enabled.
fn tokenize_expansion_forms(input: &str) -> HtmlTokenizeResult {
    HtmlLexer::new(input).with_expansion_forms(true).tokenize()
}

/// Tokenizes and returns humanized parts.
fn tokenize_and_humanize_parts(input: &str) -> Vec<(HtmlTokenType, Vec<String>)> {
    let result = tokenize(input);
    result.tokens.into_iter().map(|t| (t.token_type, t.parts)).collect()
}

/// Tokenizes with expansion forms and returns humanized parts.
fn tokenize_expansion_and_humanize_parts(input: &str) -> Vec<(HtmlTokenType, Vec<String>)> {
    let result = tokenize_expansion_forms(input);
    result.tokens.into_iter().map(|t| (t.token_type, t.parts)).collect()
}

/// Tokenizes with selectorless mode and returns humanized parts.
fn tokenize_selectorless_and_humanize_parts(input: &str) -> Vec<(HtmlTokenType, Vec<String>)> {
    let result = tokenize_selectorless(input);
    result.tokens.into_iter().map(|t| (t.token_type, t.parts)).collect()
}

/// A token type with its parts and span.
type Token = (HtmlTokenType, Vec<String>, u32, u32);
/// Tokens with their spans, and errors with their offsets.
type Lexed = (Vec<Token>, Vec<(String, u32)>);

/// Tokens with their spans, and errors with their offsets.
fn lex(input: &str, escaped: bool) -> Lexed {
    let result = HtmlLexer::new(input).with_escaped_string(escaped).tokenize();
    let tokens =
        result.tokens.into_iter().map(|t| (t.token_type, t.parts, t.start, t.end)).collect();
    (tokens, result.errors.into_iter().map(|e| (e.msg, e.offset)).collect())
}

/// Tokens with their spans, and errors with their offsets, of an escaped string.
fn lex_escaped(input: &str) -> Lexed {
    lex(input, true)
}

/// Tokens with their spans, and errors with their offsets, of an escaped string with expansion forms.
fn lex_icu(input: &str) -> Lexed {
    let result =
        HtmlLexer::new(input).with_escaped_string(true).with_expansion_forms(true).tokenize();
    let tokens =
        result.tokens.into_iter().map(|t| (t.token_type, t.parts, t.start, t.end)).collect();
    (tokens, result.errors.into_iter().map(|e| (e.msg, e.offset)).collect())
}

/// A token of `token_type` with `parts` from byte `start` to `end`.
fn token(token_type: HtmlTokenType, parts: &[&str], start: u32, end: u32) -> Token {
    (token_type, parts.iter().map(ToString::to_string).collect(), start, end)
}

fn text(value: &str, start: u32, end: u32) -> Token {
    (HtmlTokenType::Text, vec![value.to_string()], start, end)
}

fn eof(offset: u32) -> Token {
    (HtmlTokenType::Eof, vec![], offset, offset)
}

fn eof_error(offset: u32) -> (String, u32) {
    ("Unexpected character \"EOF\"".to_string(), offset)
}

// ============================================================================
// Basic Tag Tests
// ============================================================================

mod basic_tags {
    use super::*;

    #[test]
    fn should_parse_open_tags_without_prefix() {
        // TS: it("should parse open tags without prefix", ...)
        let result = tokenize_and_humanize_parts("<test>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "test".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_open_tags_with_prefix() {
        // TS: it("should parse namespace prefix", ...)
        let result = tokenize_and_humanize_parts("<ns1:test>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec!["ns1".to_string(), "test".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_close_tags_without_prefix() {
        // TS: it("should parse close tags without prefix", ...)
        let result = tokenize_and_humanize_parts("</test>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagClose, vec![String::new(), "test".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_close_tags_with_prefix() {
        // TS: it("should parse close tags with prefix", ...)
        let result = tokenize_and_humanize_parts("</ns1:test>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagClose, vec!["ns1".to_string(), "test".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_allow_whitespace_in_close_tags() {
        // TS: it("should allow whitespace", ...)
        let result = tokenize_and_humanize_parts("</ test >");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagClose, vec![String::new(), "test".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_report_missing_name_after_close_tag_start() {
        let result = tokenize("</");
        assert!(!result.errors.is_empty(), "Should report error for missing name after </");
    }

    #[test]
    fn should_report_missing_close_tag_end() {
        let result = tokenize("</test");
        assert!(!result.errors.is_empty(), "Should report error for missing >");
    }

    #[test]
    fn should_parse_void_tags() {
        // TS: it("should parse void tags", ...)
        let result = tokenize_and_humanize_parts("<test/>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "test".to_string()]),
                (HtmlTokenType::TagOpenEndVoid, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_tokenize_simple_open_tag() {
        let result = tokenize("<div>");
        let types: Vec<_> = result.tokens.iter().map(|t| t.token_type).collect();

        assert!(types.contains(&HtmlTokenType::TagOpenStart));
        assert!(types.contains(&HtmlTokenType::TagOpenEnd));
        assert!(types.contains(&HtmlTokenType::Eof));
    }

    #[test]
    fn should_tokenize_open_and_close_tags() {
        let result = tokenize("<div></div>");
        let types: Vec<_> = result.tokens.iter().map(|t| t.token_type).collect();

        // Should have tag open start, tag open end, tag close, and EOF
        assert!(types.contains(&HtmlTokenType::TagOpenStart));
        assert!(types.contains(&HtmlTokenType::TagOpenEnd));
        assert!(types.contains(&HtmlTokenType::TagClose));
        assert!(types.contains(&HtmlTokenType::Eof));
    }

    #[test]
    fn should_tokenize_self_closing_tag() {
        let result = tokenize("<br/>");
        let types: Vec<_> = result.tokens.iter().map(|t| t.token_type).collect();

        assert!(types.contains(&HtmlTokenType::TagOpenStart));
        assert!(
            types.contains(&HtmlTokenType::TagOpenEndVoid)
                || types.contains(&HtmlTokenType::TagClose)
        );
        assert!(types.contains(&HtmlTokenType::Eof));
    }

    #[test]
    fn should_tokenize_void_element() {
        let result = tokenize("<input>");
        assert!(result.errors.is_empty(), "Should not have errors");

        let types: Vec<_> = result.tokens.iter().map(|t| t.token_type).collect();
        assert!(types.contains(&HtmlTokenType::TagOpenStart));
        assert!(types.contains(&HtmlTokenType::Eof));
    }

    #[test]
    fn should_tokenize_element_with_text() {
        let result = tokenize("<div>hello</div>");
        let types: Vec<_> = result.tokens.iter().map(|t| t.token_type).collect();

        assert!(types.contains(&HtmlTokenType::TagOpenStart));
        assert!(types.contains(&HtmlTokenType::Text));
        assert!(types.contains(&HtmlTokenType::Eof));

        // Check text content
        let text_token = result.tokens.iter().find(|t| t.token_type == HtmlTokenType::Text);
        assert!(text_token.is_some());
        assert_eq!(text_token.unwrap().value(), "hello");
    }

    #[test]
    fn should_tokenize_nested_elements() {
        let result = tokenize("<div><span>inner</span></div>");

        let tag_opens: Vec<_> =
            result.tokens.iter().filter(|t| t.token_type == HtmlTokenType::TagOpenStart).collect();

        // Should have both div and span open tags
        assert!(tag_opens.len() >= 2);
    }

    #[test]
    fn should_preserve_tag_name_case() {
        let result = tokenize("<DiV></DiV>");

        // In Angular's lexer, TagOpenStart has parts [prefix, name]
        let tag_open =
            result.tokens.iter().find(|t| t.token_type == HtmlTokenType::TagOpenStart).unwrap();

        assert_eq!(
            tag_open.name(),
            "DiV",
            "Tag name should preserve case, got: {:?}",
            tag_open.parts
        );
    }

    #[test]
    fn should_read_a_tag_prefix_of_letters_and_digits_only() {
        // As Angular's `_consumePrefixAndName` (`isPrefixEnd`): a `:` after any other character is part of the name.
        // Expected values are from Angular 22.3.0.
        use HtmlTokenType::*;
        assert_eq!(
            lex("<a-b:c>", false),
            (
                vec![
                    token(TagOpenStart, &["", "a-b:c"], 0, 6),
                    token(TagOpenEnd, &[], 6, 7),
                    eof(7)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex("</a-b:c>", false),
            (vec![token(TagClose, &["", "a-b:c"], 0, 8), eof(8)], vec![])
        );
        // An escaped `:` too.
        assert_eq!(
            lex_escaped(r"<a;\x3ab>"),
            (
                vec![
                    token(TagOpenStart, &["", "a;:b"], 0, 8),
                    token(TagOpenEnd, &[], 8, 9),
                    eof(9)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex_escaped(r"</a;\x3ab>"),
            (vec![token(TagClose, &["", "a;:b"], 0, 10), eof(10)], vec![])
        );
    }
}

// ============================================================================
// Attribute Tests
// ============================================================================

mod attributes {
    use super::*;

    #[test]
    fn should_tokenize_attribute_without_value() {
        let result = tokenize("<div disabled></div>");

        let attr_names: Vec<_> = result
            .tokens
            .iter()
            .filter(|t| t.token_type == HtmlTokenType::AttrName)
            .map(oxc_angular_compiler::parser::html::HtmlToken::name)
            .collect();

        assert!(
            attr_names.contains(&"disabled"),
            "Should have 'disabled' attribute, got: {attr_names:?}"
        );
    }

    #[test]
    fn should_tokenize_attribute_with_unquoted_value() {
        let result = tokenize("<div foo=bar></div>");

        let has_attr_name = result
            .tokens
            .iter()
            .any(|t| t.token_type == HtmlTokenType::AttrName && t.name() == "foo");
        let has_attr_value = result
            .tokens
            .iter()
            .any(|t| t.token_type == HtmlTokenType::AttrValueText && t.value() == "bar");

        assert!(has_attr_name, "Should have attribute name 'foo'");
        assert!(has_attr_value, "Should have attribute value 'bar'");
    }

    #[test]
    fn should_tokenize_attribute_with_single_quoted_value() {
        let result = tokenize("<div foo='bar'></div>");

        let has_attr_value = result
            .tokens
            .iter()
            .any(|t| t.token_type == HtmlTokenType::AttrValueText && t.value() == "bar");

        assert!(has_attr_value, "Should have attribute value 'bar'");
    }

    #[test]
    fn should_tokenize_attribute_with_double_quoted_value() {
        let result = tokenize(r#"<div foo="bar"></div>"#);

        let has_attr_value = result
            .tokens
            .iter()
            .any(|t| t.token_type == HtmlTokenType::AttrValueText && t.value() == "bar");

        assert!(has_attr_value, "Should have attribute value 'bar'");
    }

    #[test]
    fn should_tokenize_multiple_attributes() {
        let result = tokenize(r#"<div a="1" b="2" c="3"></div>"#);

        let attr_names: Vec<_> = result
            .tokens
            .iter()
            .filter(|t| t.token_type == HtmlTokenType::AttrName)
            .map(oxc_angular_compiler::parser::html::HtmlToken::name)
            .collect();

        // Should have "a", "b", "c" among the attributes
        assert!(attr_names.contains(&"a"), "Missing 'a', got: {attr_names:?}");
        assert!(attr_names.contains(&"b"), "Missing 'b', got: {attr_names:?}");
        assert!(attr_names.contains(&"c"), "Missing 'c', got: {attr_names:?}");
    }

    #[test]
    fn should_tokenize_angular_property_binding() {
        let result = tokenize(r#"<div [prop]="expr"></div>"#);

        let has_attr_name = result
            .tokens
            .iter()
            .any(|t| t.token_type == HtmlTokenType::AttrName && t.name() == "[prop]");

        assert!(has_attr_name, "Should have attribute name '[prop]'");
    }

    #[test]
    fn should_tokenize_angular_event_binding() {
        let result = tokenize(r#"<div (click)="handler()"></div>"#);

        let has_attr_name = result
            .tokens
            .iter()
            .any(|t| t.token_type == HtmlTokenType::AttrName && t.name() == "(click)");

        assert!(has_attr_name, "Should have attribute name '(click)'");
    }

    #[test]
    fn should_tokenize_angular_two_way_binding() {
        let result = tokenize(r#"<input [(ngModel)]="value">"#);

        let has_attr_name = result
            .tokens
            .iter()
            .any(|t| t.token_type == HtmlTokenType::AttrName && t.name() == "[(ngModel)]");

        assert!(has_attr_name, "Should have attribute name '[(ngModel)]'");
    }

    #[test]
    fn should_tokenize_template_reference() {
        let result = tokenize("<div #myRef></div>");

        let has_attr_name = result
            .tokens
            .iter()
            .any(|t| t.token_type == HtmlTokenType::AttrName && t.name() == "#myRef");

        assert!(has_attr_name, "Should have attribute name '#myRef'");
    }

    #[test]
    fn should_tokenize_structural_directive() {
        let result = tokenize(r#"<div *ngIf="condition"></div>"#);

        let has_attr_name = result
            .tokens
            .iter()
            .any(|t| t.token_type == HtmlTokenType::AttrName && t.name() == "*ngIf");

        assert!(has_attr_name, "Should have attribute name '*ngIf'");
    }

    // Additional attribute tests ported from Angular's lexer_spec.ts

    #[test]
    fn should_parse_attributes_without_prefix() {
        // TS: it("should parse attributes without prefix", ...)
        let result = tokenize_and_humanize_parts("<t a>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "t".to_string()]),
                (HtmlTokenType::AttrName, vec![String::new(), "a".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_attributes_with_prefix() {
        // TS: it("should parse attributes with prefix", ...)
        let result = tokenize_and_humanize_parts("<t ns1:a>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "t".to_string()]),
                (HtmlTokenType::AttrName, vec!["ns1".to_string(), "a".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_attributes_whose_prefix_is_not_valid() {
        let result = tokenize_and_humanize_parts("<t (ns1:a)>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "t".to_string()]),
                (HtmlTokenType::AttrName, vec![String::new(), "(ns1:a)".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_attributes_with_single_quote_value() {
        // TS: it("should parse attributes with single quote value", ...)
        let result = tokenize_and_humanize_parts("<t a='b'>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "t".to_string()]),
                (HtmlTokenType::AttrName, vec![String::new(), "a".to_string()]),
                (HtmlTokenType::AttrQuote, vec!["'".to_string()]),
                (HtmlTokenType::AttrValueText, vec!["b".to_string()]),
                (HtmlTokenType::AttrQuote, vec!["'".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_attributes_with_double_quote_value() {
        // TS: it("should parse attributes with double quote value", ...)
        let result = tokenize_and_humanize_parts(r#"<t a="b">"#);
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "t".to_string()]),
                (HtmlTokenType::AttrName, vec![String::new(), "a".to_string()]),
                (HtmlTokenType::AttrQuote, vec!["\"".to_string()]),
                (HtmlTokenType::AttrValueText, vec!["b".to_string()]),
                (HtmlTokenType::AttrQuote, vec!["\"".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_attributes_with_unquoted_value() {
        // TS: it("should parse attributes with unquoted value", ...)
        let result = tokenize_and_humanize_parts("<t a=b>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "t".to_string()]),
                (HtmlTokenType::AttrName, vec![String::new(), "a".to_string()]),
                (HtmlTokenType::AttrValueText, vec!["b".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_attributes_with_empty_quoted_value() {
        let result = tokenize_and_humanize_parts(r#"<t a="">"#);
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "t".to_string()]),
                (HtmlTokenType::AttrName, vec![String::new(), "a".to_string()]),
                (HtmlTokenType::AttrQuote, vec!["\"".to_string()]),
                (HtmlTokenType::AttrValueText, vec![String::new()]),
                (HtmlTokenType::AttrQuote, vec!["\"".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_allow_whitespace_in_attributes() {
        // TS: it("should allow whitespace", ...)
        let result = tokenize_and_humanize_parts("<t a = b >");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "t".to_string()]),
                (HtmlTokenType::AttrName, vec![String::new(), "a".to_string()]),
                (HtmlTokenType::AttrValueText, vec!["b".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_values_with_cr_and_lf() {
        // TS: it("should parse values with CR and LF", ...)
        let result = tokenize_and_humanize_parts("<t a='t\ne\rs\r\nt'>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "t".to_string()]),
                (HtmlTokenType::AttrName, vec![String::new(), "a".to_string()]),
                (HtmlTokenType::AttrQuote, vec!["'".to_string()]),
                (HtmlTokenType::AttrValueText, vec!["t\ne\ns\nt".to_string()]),
                (HtmlTokenType::AttrQuote, vec!["'".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_report_missing_closing_single_quote() {
        let result = tokenize("<t a='b>");
        assert!(!result.errors.is_empty(), "Should report error for missing closing quote");
    }

    #[test]
    fn should_report_missing_closing_double_quote() {
        let result = tokenize(r#"<t a="b>"#);
        assert!(!result.errors.is_empty(), "Should report error for missing closing quote");
    }

    #[test]
    fn should_drop_the_text_an_unterminated_value_ends_in() {
        // Angular's cursor throws at the end of the input before it ends the text token it is in. Expected values
        // are from Angular 22.3.0.
        use HtmlTokenType::*;
        let start = || {
            vec![
                token(TagOpenStart, &["", "a"], 0, 2),
                token(AttrName, &["", "b"], 3, 4),
                token(AttrQuote, &["\""], 5, 6),
            ]
        };
        let mut tokens = start();
        tokens.push(eof(9));
        assert_eq!(lex(r#"<a b="abc"#, false), (tokens, vec![eof_error(9)]));
        let mut tokens = start();
        tokens.push(token(AttrValueText, &[""], 6, 6));
        tokens.push(token(AttrValueInterpolation, &["{{", "x", "}}"], 6, 11));
        tokens.push(eof(14));
        assert_eq!(lex(r#"<a b="{{x}}abc"#, false), (tokens.clone(), vec![eof_error(14)]));
        tokens.pop();
        tokens.push(eof(11));
        assert_eq!(lex(r#"<a b="{{x}}"#, false), (tokens, vec![eof_error(11)]));
        assert_eq!(
            lex(r#"<a b="x&amp;"#, false).0[3..],
            [
                token(AttrValueText, &["x"], 6, 7),
                token(EncodedEntity, &["&", "&amp;"], 7, 12),
                eof(12),
            ]
        );
        // An escaped NUL ends an interpolation, not the value.
        let mut tokens = start();
        tokens.push(token(AttrValueText, &[""], 6, 6));
        tokens.push(token(AttrValueInterpolation, &["{{", ""], 6, 8));
        tokens.push(eof(15));
        assert_eq!(lex_escaped(r#"<a b="{{\x00abc"#), (tokens, vec![eof_error(15)]));
        // The bad escapes in it are still reported.
        let invalid = ("Invalid hexadecimal escape sequence".to_string(), 8);
        assert_eq!(lex_escaped(r#"<a b="\xz"#).1, [invalid, eof_error(9)]);
    }

    #[test]
    fn should_keep_the_text_up_to_an_ampersand_in_an_unterminated_value() {
        // Angular emits an `&` that starts no entity as a text token of its own, so only the text after it is lost.
        // Expected values are from Angular 22.3.0.
        use HtmlTokenType::*;
        // The tokens after the open tag start, the attribute name and the quote.
        let lex_value = |input: &str, escaped: bool| {
            let (tokens, errors) = lex(input, escaped);
            (tokens[3..].to_vec(), errors)
        };
        let value = |text: &str, start, end| token(AttrValueText, &[text], start, end);
        for escaped in [false, true] {
            assert_eq!(
                lex_value(r#"<a b="x&"#, escaped),
                (vec![value("x&", 6, 8), eof(8)], vec![eof_error(8)])
            );
            assert_eq!(
                lex_value(r#"<a b="&"#, escaped),
                (vec![value("&", 6, 7), eof(7)], vec![eof_error(7)])
            );
            let interpolation = token(AttrValueInterpolation, &["{{", "x", "}}"], 6, 11);
            assert_eq!(
                lex_value(r#"<a b="{{x}}&"#, escaped),
                (
                    vec![value("", 6, 6), interpolation, value("&", 11, 12), eof(12)],
                    vec![eof_error(12)]
                )
            );
            assert_eq!(
                lex_value(r#"<a b="x&y&z"#, escaped),
                (vec![value("x&y&", 6, 10), eof(11)], vec![eof_error(11)])
            );
            assert_eq!(
                lex_value(r#"<a b="&amp"#, escaped),
                (vec![value("&", 6, 7), eof(10)], vec![eof_error(10)])
            );
        }
        assert_eq!(
            lex_value(r#"<a b="\x26"#, true),
            (vec![value("&", 6, 10), eof(10)], vec![eof_error(10)])
        );
    }

    #[test]
    fn should_keep_an_empty_unquoted_value_before_a_nul() {
        // Angular's value text ends at the NUL, which its cursor peeks as EOF. Expected values are from Angular 22.3.0.
        use HtmlTokenType::*;
        let tokens = |value_at| {
            vec![
                token(IncompleteTagOpen, &["", "a"], 0, 2),
                token(AttrName, &["", "x"], 3, 4),
                token(AttrValueText, &[""], value_at, value_at),
                eof(value_at),
            ]
        };
        assert_eq!(lex_escaped(r"<a x=\x00"), (tokens(5), vec![]));
        assert_eq!(lex_escaped(r"<a x= \0b"), (tokens(6), vec![]));
        assert_eq!(lex("<a x=\0", false), (tokens(5), vec![]));
    }
}

// ============================================================================
// Comment Tests
// ============================================================================

mod comments {
    use super::*;

    #[test]
    fn should_parse_comments() {
        // TS: it("should parse comments", ...)
        // Note: Line endings are normalized per HTML5 spec
        let result = tokenize_and_humanize_parts("<!--t\ne\rs\r\nt-->");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::CommentStart, vec![]),
                (HtmlTokenType::RawText, vec!["t\ne\ns\nt".to_string()]),
                (HtmlTokenType::CommentEnd, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_tokenize_comment() {
        let result = tokenize("<!-- comment -->");

        // Angular produces CommentStart + RawText + CommentEnd
        let has_comment_start =
            result.tokens.iter().any(|t| t.token_type == HtmlTokenType::CommentStart);
        let raw_text = result.tokens.iter().find(|t| t.token_type == HtmlTokenType::RawText);

        assert!(has_comment_start, "Should have CommentStart token");
        assert!(raw_text.is_some(), "Should have RawText token");
        assert!(raw_text.unwrap().value().contains("comment"), "Comment should contain 'comment'");
    }

    #[test]
    fn should_tokenize_empty_comment() {
        let result = tokenize("<!---->");

        let has_comment_start =
            result.tokens.iter().any(|t| t.token_type == HtmlTokenType::CommentStart);

        assert!(has_comment_start, "Should have CommentStart token");
    }

    #[test]
    fn should_tokenize_comment_with_dashes() {
        let result = tokenize("<!-- test -- -->");

        let has_comment_start =
            result.tokens.iter().any(|t| t.token_type == HtmlTokenType::CommentStart);

        assert!(has_comment_start, "Should have CommentStart token");
    }

    #[test]
    fn should_tokenize_multiline_comment() {
        let result = tokenize("<!-- line1\nline2\nline3 -->");

        let raw_text = result.tokens.iter().find(|t| t.token_type == HtmlTokenType::RawText);

        assert!(raw_text.is_some(), "Should have RawText token");
        let value = raw_text.unwrap().value();
        assert!(value.contains("line1") && value.contains("line2") && value.contains("line3"));
    }

    #[test]
    fn should_accept_comments_finishing_by_too_many_dashes_even() {
        // TS: it("should accept comments finishing by too many dashes (even number)", ...)
        let result = tokenize_and_humanize_parts("<!-- test ---->");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::CommentStart, vec![]),
                (HtmlTokenType::RawText, vec![" test --".to_string()]),
                (HtmlTokenType::CommentEnd, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_accept_comments_finishing_by_too_many_dashes_odd() {
        // TS: it("should accept comments finishing by too many dashes (odd number)", ...)
        let result = tokenize_and_humanize_parts("<!-- test --->");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::CommentStart, vec![]),
                (HtmlTokenType::RawText, vec![" test -".to_string()]),
                (HtmlTokenType::CommentEnd, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_report_missing_end_comment() {
        // TS: it("should report missing end comment", ...)
        let result = tokenize("<!--");
        assert!(!result.errors.is_empty(), "Should report an error for missing end comment");
    }
}

// ============================================================================
// Text Tests
// ============================================================================

mod text {
    use super::*;

    #[test]
    fn should_tokenize_plain_text() {
        let result = tokenize("hello world");

        let text = result.tokens.iter().find(|t| t.token_type == HtmlTokenType::Text);

        assert!(text.is_some());
        assert_eq!(text.unwrap().value(), "hello world");
    }

    #[test]
    fn should_tokenize_text_with_entities() {
        // Entities are now tokenized as EncodedEntity tokens with empty TEXT tokens around them
        let result = tokenize_and_humanize_parts("&amp; &lt; &gt;");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::Text, vec![String::new()]),
                (HtmlTokenType::EncodedEntity, vec!["&".to_string(), "&amp;".to_string()]),
                (HtmlTokenType::Text, vec![" ".to_string()]),
                (HtmlTokenType::EncodedEntity, vec!["<".to_string(), "&lt;".to_string()]),
                (HtmlTokenType::Text, vec![" ".to_string()]),
                (HtmlTokenType::EncodedEntity, vec![">".to_string(), "&gt;".to_string()]),
                (HtmlTokenType::Text, vec![String::new()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_tokenize_text_before_element() {
        let result = tokenize("before<div></div>");

        let text = result.tokens.iter().find(|t| t.token_type == HtmlTokenType::Text);

        assert!(text.is_some());
        assert_eq!(text.unwrap().value(), "before");
    }

    #[test]
    fn should_tokenize_text_after_element() {
        let result = tokenize("<div></div>after");

        let texts: Vec<_> =
            result.tokens.iter().filter(|t| t.token_type == HtmlTokenType::Text).collect();

        assert!(!texts.is_empty());
        assert!(texts.iter().any(|t| t.value() == "after"));
    }

    #[test]
    fn should_normalize_crlf_in_text() {
        let result = tokenize("line1\r\nline2");

        let text = result.tokens.iter().find(|t| t.token_type == HtmlTokenType::Text);

        assert!(text.is_some());
        // CRLF should be normalized to LF
        assert!(!text.unwrap().value().contains('\r'), "Should normalize CRLF to LF");
    }

    // Additional text tests ported from Angular's lexer_spec.ts

    #[test]
    fn should_parse_text() {
        // TS: it("should parse text", ...)
        let result = tokenize_and_humanize_parts("a");
        assert_eq!(
            result,
            vec![(HtmlTokenType::Text, vec!["a".to_string()]), (HtmlTokenType::Eof, vec![]),]
        );
    }

    #[test]
    fn should_handle_cr_and_lf_in_text() {
        // TS: it("should handle CR & LF in text", ...)
        let result = tokenize_and_humanize_parts("t\ne\rs\r\nt");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::Text, vec!["t\ne\ns\nt".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_text_starting_with_ampersand() {
        // TS: it('should parse text starting with "&"', ...)
        let result = tokenize_and_humanize_parts("a && b &");
        assert_eq!(
            result,
            vec![(HtmlTokenType::Text, vec!["a && b &".to_string()]), (HtmlTokenType::Eof, vec![]),]
        );
    }

    #[test]
    fn should_allow_less_than_in_text_nodes() {
        // TS: it('should allow "<" in text nodes', ...)
        // Angular: "< a>" is text because there's a space after <
        let result = tokenize_and_humanize_parts("< a>");
        assert_eq!(
            result,
            vec![(HtmlTokenType::Text, vec!["< a>".to_string()]), (HtmlTokenType::Eof, vec![]),]
        );
    }
}

// ============================================================================
// Interpolation Tests
// ============================================================================

mod interpolation {
    use super::*;

    #[test]
    fn should_tokenize_interpolation() {
        let result = tokenize("{{expr}}");

        let types: Vec<_> = result.tokens.iter().map(|t| t.token_type).collect();

        // Angular uses a single Interpolation token with parts [startMarker, expr, endMarker]
        assert!(
            types.contains(&HtmlTokenType::Interpolation) || types.contains(&HtmlTokenType::Text)
        );
    }

    #[test]
    fn should_tokenize_interpolation_in_text() {
        let result = tokenize("before {{expr}} after");

        // Should have text parts and interpolation
        let has_interpolation =
            result.tokens.iter().any(|t| t.token_type == HtmlTokenType::Interpolation);
        assert!(has_interpolation, "Should have interpolation token");
    }

    #[test]
    fn should_tokenize_interpolation_in_attribute() {
        let result = tokenize(r#"<div foo="{{expr}}"></div>"#);

        // Interpolation in attribute value produces AttrValueInterpolation
        let has_interp =
            result.tokens.iter().any(|t| t.token_type == HtmlTokenType::AttrValueInterpolation);

        assert!(has_interp, "Should have AttrValueInterpolation token");
    }

    #[test]
    fn should_tokenize_multiple_interpolations() {
        let result = tokenize("{{a}} and {{b}}");

        let interp_count =
            result.tokens.iter().filter(|t| t.token_type == HtmlTokenType::Interpolation).count();

        assert!(interp_count >= 2, "Should have at least 2 interpolation tokens");
    }

    // Additional interpolation tests ported from Angular's lexer_spec.ts

    #[test]
    fn should_parse_interpolation_with_comment() {
        // TS: it("should parse interpolation", ...) - part with comments
        let result = tokenize_and_humanize_parts("{{ c // comment }}");
        // Should have interpolation with comment inside
        let interp = result.iter().find(|(t, _)| *t == HtmlTokenType::Interpolation);
        assert!(interp.is_some(), "Should have interpolation token");
        if let Some((_, parts)) = interp {
            assert!(parts.len() >= 2, "Should have at least start and expression parts");
        }
    }

    #[test]
    fn should_parse_interpolation_with_quotes() {
        // TS: it("should parse interpolation", ...) - part with quotes
        let result = tokenize("{{ e \"}} ' \" f }}");
        let interp = result.tokens.iter().find(|t| t.token_type == HtmlTokenType::Interpolation);
        assert!(interp.is_some(), "Should have interpolation token");
    }

    #[test]
    fn should_handle_cr_and_lf_in_interpolation() {
        // TS: it("should handle CR & LF in interpolation", ...)
        // Angular normalizes CRLF to LF inside interpolations
        let result = tokenize_and_humanize_parts("{{t\ne\rs\r\nt}}");
        let interp = result.iter().find(|(t, _)| *t == HtmlTokenType::Interpolation);
        assert!(interp.is_some(), "Should have interpolation token");
        if let Some((_, parts)) = interp {
            // Expression should have normalized line endings
            assert!(parts.len() >= 2, "Should have parts");
            // The expression part (usually index 1) should have normalized LF
            if parts.len() > 1 {
                assert!(!parts[1].contains("\r\n"), "Should normalize CRLF to LF");
            }
        }
    }
}

// ============================================================================
// Block Tests (@if, @for, etc.)
// ============================================================================

mod blocks {
    use super::*;

    #[test]
    fn should_tokenize_if_block() {
        let result = tokenize("@if (condition) { content }");

        let types: Vec<_> = result.tokens.iter().map(|t| t.token_type).collect();

        assert!(types.contains(&HtmlTokenType::BlockOpenStart), "Should have BlockOpenStart");
        assert!(types.contains(&HtmlTokenType::BlockOpenEnd), "Should have BlockOpenEnd");
        assert!(types.contains(&HtmlTokenType::BlockClose), "Should have BlockClose");
    }

    #[test]
    fn should_tokenize_if_block_name() {
        let result = tokenize("@if (condition) { content }");

        let block_start =
            result.tokens.iter().find(|t| t.token_type == HtmlTokenType::BlockOpenStart);

        assert!(block_start.is_some());
        assert_eq!(block_start.unwrap().value(), "if");
    }

    #[test]
    fn should_tokenize_block_parameter() {
        let result = tokenize("@if (a === 1) { content }");

        let param = result.tokens.iter().find(|t| t.token_type == HtmlTokenType::BlockParameter);

        assert!(param.is_some(), "Should have block parameter");
        assert!(param.unwrap().value().contains('a'));
    }

    #[test]
    fn should_tokenize_for_block() {
        let result = tokenize("@for (item of items; track item.id) { content }");

        let block_start =
            result.tokens.iter().find(|t| t.token_type == HtmlTokenType::BlockOpenStart);

        assert!(block_start.is_some());
        assert_eq!(block_start.unwrap().value(), "for");
    }

    #[test]
    fn should_tokenize_for_block_parameters() {
        let result = tokenize("@for (item of items; track item.id) { content }");

        let params: Vec<_> = result
            .tokens
            .iter()
            .filter(|t| t.token_type == HtmlTokenType::BlockParameter)
            .collect();

        // Should have at least one parameter
        assert!(!params.is_empty(), "Should have block parameters");
    }

    #[test]
    fn should_tokenize_switch_block() {
        let result = tokenize("@switch (expr) { @case (1) { one } }");

        let block_starts: Vec<_> = result
            .tokens
            .iter()
            .filter(|t| t.token_type == HtmlTokenType::BlockOpenStart)
            .map(oxc_angular_compiler::parser::html::HtmlToken::value)
            .collect();

        assert!(block_starts.contains(&"switch"));
        assert!(block_starts.contains(&"case"));
    }

    #[test]
    fn should_tokenize_defer_block() {
        let result = tokenize("@defer { content }");

        let block_start =
            result.tokens.iter().find(|t| t.token_type == HtmlTokenType::BlockOpenStart);

        assert!(block_start.is_some());
        assert_eq!(block_start.unwrap().value(), "defer");
    }

    #[test]
    fn should_tokenize_defer_with_trigger() {
        let result = tokenize("@defer (on viewport) { content }");

        let param = result.tokens.iter().find(|t| t.token_type == HtmlTokenType::BlockParameter);

        assert!(param.is_some());
        assert!(param.unwrap().value().contains("viewport"));
    }

    #[test]
    fn should_tokenize_nested_blocks() {
        let result = tokenize("@if (a) { @if (b) { nested } }");

        let block_starts: Vec<_> = result
            .tokens
            .iter()
            .filter(|t| t.token_type == HtmlTokenType::BlockOpenStart)
            .collect();

        let block_closes: Vec<_> =
            result.tokens.iter().filter(|t| t.token_type == HtmlTokenType::BlockClose).collect();

        assert_eq!(block_starts.len(), 2, "Should have 2 block starts");
        assert_eq!(block_closes.len(), 2, "Should have 2 block closes");
    }

    #[test]
    fn should_tokenize_block_with_html_content() {
        let result = tokenize("@if (cond) { <div>content</div> }");

        let types: Vec<_> = result.tokens.iter().map(|t| t.token_type).collect();

        assert!(types.contains(&HtmlTokenType::BlockOpenStart));
        assert!(types.contains(&HtmlTokenType::TagOpenStart));
        assert!(types.contains(&HtmlTokenType::BlockClose));
    }

    #[test]
    fn should_tokenize_else_block() {
        let result = tokenize("@if (cond) { a } @else { b }");

        let block_starts: Vec<_> = result
            .tokens
            .iter()
            .filter(|t| t.token_type == HtmlTokenType::BlockOpenStart)
            .map(oxc_angular_compiler::parser::html::HtmlToken::value)
            .collect();

        assert!(block_starts.contains(&"if"));
        assert!(block_starts.contains(&"else"));
    }

    // Additional block tests ported from Angular's lexer_spec.ts

    #[test]
    fn should_parse_a_block_without_parameters() {
        // TS: it("should parse a block without parameters", ...)
        let result = tokenize_and_humanize_parts("@if {hello}");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::BlockOpenStart, vec!["if".to_string()]),
                (HtmlTokenType::BlockOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["hello".to_string()]),
                (HtmlTokenType::BlockClose, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_a_block_with_empty_parens() {
        // TS: it("should parse a block without parameters", ...) - variant with ()
        let result = tokenize_and_humanize_parts("@if () {hello}");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::BlockOpenStart, vec!["if".to_string()]),
                (HtmlTokenType::BlockOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["hello".to_string()]),
                (HtmlTokenType::BlockClose, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_a_block_with_parameters() {
        // TS: it("should parse a block with parameters", ...)
        let result = tokenize_and_humanize_parts("@for (item of items; track item.id) {hello}");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::BlockOpenStart, vec!["for".to_string()]),
                (HtmlTokenType::BlockParameter, vec!["item of items".to_string()]),
                (HtmlTokenType::BlockParameter, vec!["track item.id".to_string()]),
                (HtmlTokenType::BlockOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["hello".to_string()]),
                (HtmlTokenType::BlockClose, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_a_block_with_trailing_semicolon() {
        // TS: it("should parse a block with a trailing semicolon after the parameters", ...)
        let result = tokenize_and_humanize_parts("@for (item of items;) {hello}");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::BlockOpenStart, vec!["for".to_string()]),
                (HtmlTokenType::BlockParameter, vec!["item of items".to_string()]),
                (HtmlTokenType::BlockOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["hello".to_string()]),
                (HtmlTokenType::BlockClose, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_a_block_with_space_in_name() {
        let result = tokenize_and_humanize_parts("@else if {hello}");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::BlockOpenStart, vec!["else if".to_string()]),
                (HtmlTokenType::BlockOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["hello".to_string()]),
                (HtmlTokenType::BlockClose, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_else_if_block_with_params() {
        let result = tokenize_and_humanize_parts("@else if (foo !== 2) {hello}");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::BlockOpenStart, vec!["else if".to_string()]),
                (HtmlTokenType::BlockParameter, vec!["foo !== 2".to_string()]),
                (HtmlTokenType::BlockOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["hello".to_string()]),
                (HtmlTokenType::BlockClose, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_defer_block_with_trailing_whitespace() {
        // TS: it("should parse a block with trailing whitespace", ...)
        let result = tokenize_and_humanize_parts("@defer                        {hello}");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::BlockOpenStart, vec!["defer".to_string()]),
                (HtmlTokenType::BlockOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["hello".to_string()]),
                (HtmlTokenType::BlockClose, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_a_block_with_arbitrary_spaces_around_parentheses() {
        // TS: it("should parse a block with an arbitrary amount of spaces around the parentheses", ...)
        let expected = vec![
            (HtmlTokenType::BlockOpenStart, vec!["for".to_string()]),
            (HtmlTokenType::BlockParameter, vec!["a".to_string()]),
            (HtmlTokenType::BlockParameter, vec!["b".to_string()]),
            (HtmlTokenType::BlockParameter, vec!["c".to_string()]),
            (HtmlTokenType::BlockOpenEnd, vec![]),
            (HtmlTokenType::Text, vec!["hello".to_string()]),
            (HtmlTokenType::BlockClose, vec![]),
            (HtmlTokenType::Eof, vec![]),
        ];

        assert_eq!(tokenize_and_humanize_parts("@for(a; b; c){hello}"), expected);
        assert_eq!(tokenize_and_humanize_parts("@for      (a; b; c)      {hello}"), expected);
        assert_eq!(tokenize_and_humanize_parts("@for(a; b; c)      {hello}"), expected);
        assert_eq!(tokenize_and_humanize_parts("@for      (a; b; c){hello}"), expected);
    }

    #[test]
    fn should_parse_a_block_with_multiple_trailing_semicolons() {
        // TS: it("should parse a block with multiple trailing semicolons", ...)
        let result = tokenize_and_humanize_parts("@for (item of items;;;;;) {hello}");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::BlockOpenStart, vec!["for".to_string()]),
                (HtmlTokenType::BlockParameter, vec!["item of items".to_string()]),
                (HtmlTokenType::BlockOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["hello".to_string()]),
                (HtmlTokenType::BlockClose, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_a_block_with_no_trailing_semicolon() {
        // TS: it("should parse a block with no trailing semicolon", ...)
        let result = tokenize_and_humanize_parts("@for (item of items){hello}");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::BlockOpenStart, vec!["for".to_string()]),
                (HtmlTokenType::BlockParameter, vec!["item of items".to_string()]),
                (HtmlTokenType::BlockOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["hello".to_string()]),
                (HtmlTokenType::BlockClose, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_handle_semicolons_braces_and_parentheses_in_block_parameter() {
        // TS: it("should handle semicolons, braces and parentheses used in a block parameter", ...)
        let input = r#"@for (a === ";"; b === ')'; c === "("; d === '}'; e === "{") {hello}"#;
        let result = tokenize_and_humanize_parts(input);
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::BlockOpenStart, vec!["for".to_string()]),
                (HtmlTokenType::BlockParameter, vec![r#"a === ";""#.to_string()]),
                (HtmlTokenType::BlockParameter, vec![r"b === ')'".to_string()]),
                (HtmlTokenType::BlockParameter, vec![r#"c === "(""#.to_string()]),
                (HtmlTokenType::BlockParameter, vec![r"d === '}'".to_string()]),
                (HtmlTokenType::BlockParameter, vec![r#"e === "{""#.to_string()]),
                (HtmlTokenType::BlockOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["hello".to_string()]),
                (HtmlTokenType::BlockClose, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_handle_object_literals_and_function_calls_in_block_parameters() {
        // TS: it("should handle object literals and function calls in block parameters", ...)
        let result = tokenize_and_humanize_parts(
            "@defer (on a({a: 1, b: 2}, false, {c: 3}); when b({d: 4})) {hello}",
        );
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::BlockOpenStart, vec!["defer".to_string()]),
                (
                    HtmlTokenType::BlockParameter,
                    vec!["on a({a: 1, b: 2}, false, {c: 3})".to_string()]
                ),
                (HtmlTokenType::BlockParameter, vec!["when b({d: 4})".to_string()]),
                (HtmlTokenType::BlockOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["hello".to_string()]),
                (HtmlTokenType::BlockClose, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_block_with_unclosed_parameters() {
        // TS: it("should parse block with unclosed parameters", ...)
        let result = tokenize_and_humanize_parts("@if (a === b {hello}");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::IncompleteBlockOpen, vec!["if".to_string()]),
                (HtmlTokenType::BlockParameter, vec!["a === b {hello}".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_block_with_stray_parentheses_in_parameter_position() {
        // TS: it("should parse block with stray parentheses in the parameter position", ...)
        // Note: When blocks are enabled (default), `}` becomes BLOCK_CLOSE even for incomplete blocks
        let result = tokenize_and_humanize_parts("@if a === b) {hello}");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::IncompleteBlockOpen, vec!["if a".to_string()]),
                (HtmlTokenType::Text, vec!["=== b) {hello".to_string()]),
                (HtmlTokenType::BlockClose, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_report_unclosed_object_literal_inside_parameter() {
        // TS: it("should report unclosed object literal inside a parameter", ...)
        // Note: When blocks are enabled (default), `}` becomes BLOCK_CLOSE even for incomplete blocks
        let result = tokenize_and_humanize_parts("@if ({invalid: true) hello}");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::IncompleteBlockOpen, vec!["if".to_string()]),
                (HtmlTokenType::BlockParameter, vec!["{invalid: true".to_string()]),
                (HtmlTokenType::Text, vec!["hello".to_string()]),
                (HtmlTokenType::BlockClose, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_handle_semicolon_in_nested_string_inside_block_parameter() {
        // TS: it("should handle a semicolon used in a nested string inside a block parameter", ...)
        let result = tokenize_and_humanize_parts(r#"@if (condition === "';'") {hello}"#);
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::BlockOpenStart, vec!["if".to_string()]),
                (HtmlTokenType::BlockParameter, vec![r#"condition === "';'""#.to_string()]),
                (HtmlTokenType::BlockOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["hello".to_string()]),
                (HtmlTokenType::BlockClose, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_handle_semicolon_next_to_escaped_quote_in_block_parameter() {
        // TS: it("should handle a semicolon next to an escaped quote used in a block parameter", ...)
        // Angular expects: 'condition === "\\";"' which decodes to: condition === "\";"
        // The closing " is included in the parameter (it ends the string literal in the expression)
        let result = tokenize_and_humanize_parts(r#"@if (condition === "\";") {hello}"#);
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::BlockOpenStart, vec!["if".to_string()]),
                // The parameter includes the full string literal: "\";"
                // Using regular string: " + \ + " + ; + "
                (HtmlTokenType::BlockParameter, vec!["condition === \"\\\";\"".to_string()]),
                (HtmlTokenType::BlockOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["hello".to_string()]),
                (HtmlTokenType::BlockClose, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_mixed_text_and_html_content_in_block() {
        // TS: it("should parse mixed text and html content in a block", ...)
        let result = tokenize_and_humanize_parts("@if (a === 1) {foo <b>bar</b> baz}");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::BlockOpenStart, vec!["if".to_string()]),
                (HtmlTokenType::BlockParameter, vec!["a === 1".to_string()]),
                (HtmlTokenType::BlockOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["foo ".to_string()]),
                (HtmlTokenType::TagOpenStart, vec![String::new(), "b".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["bar".to_string()]),
                (HtmlTokenType::TagClose, vec![String::new(), "b".to_string()]),
                (HtmlTokenType::Text, vec![" baz".to_string()]),
                (HtmlTokenType::BlockClose, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_html_tags_with_attributes_containing_curly_braces_inside_blocks() {
        // TS: it("should parse HTML tags with attributes containing curly braces inside blocks", ...)
        let result = tokenize_and_humanize_parts(r#"@if (a === 1) {<div a="}" b="{"></div>}"#);
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::BlockOpenStart, vec!["if".to_string()]),
                (HtmlTokenType::BlockParameter, vec!["a === 1".to_string()]),
                (HtmlTokenType::BlockOpenEnd, vec![]),
                (HtmlTokenType::TagOpenStart, vec![String::new(), "div".to_string()]),
                (HtmlTokenType::AttrName, vec![String::new(), "a".to_string()]),
                (HtmlTokenType::AttrQuote, vec![r#"""#.to_string()]),
                (HtmlTokenType::AttrValueText, vec!["}".to_string()]),
                (HtmlTokenType::AttrQuote, vec![r#"""#.to_string()]),
                (HtmlTokenType::AttrName, vec![String::new(), "b".to_string()]),
                (HtmlTokenType::AttrQuote, vec![r#"""#.to_string()]),
                (HtmlTokenType::AttrValueText, vec!["{".to_string()]),
                (HtmlTokenType::AttrQuote, vec![r#"""#.to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::TagClose, vec![String::new(), "div".to_string()]),
                (HtmlTokenType::BlockClose, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_html_tags_with_attribute_containing_block_syntax() {
        // TS: it("should parse HTML tags with attribute containing block syntax", ...)
        let result = tokenize_and_humanize_parts(r#"<div a="@if (foo) {}"></div>"#);
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "div".to_string()]),
                (HtmlTokenType::AttrName, vec![String::new(), "a".to_string()]),
                (HtmlTokenType::AttrQuote, vec![r#"""#.to_string()]),
                (HtmlTokenType::AttrValueText, vec!["@if (foo) {}".to_string()]),
                (HtmlTokenType::AttrQuote, vec![r#"""#.to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::TagClose, vec![String::new(), "div".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_deeply_nested_blocks() {
        // TS: it("should parse nested blocks", ...)
        let input = "@if (a) {hello a@if {hello unnamed@if (b) {hello b@if (c) {hello c}}}}";
        let result = tokenize_and_humanize_parts(input);
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::BlockOpenStart, vec!["if".to_string()]),
                (HtmlTokenType::BlockParameter, vec!["a".to_string()]),
                (HtmlTokenType::BlockOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["hello a".to_string()]),
                (HtmlTokenType::BlockOpenStart, vec!["if".to_string()]),
                (HtmlTokenType::BlockOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["hello unnamed".to_string()]),
                (HtmlTokenType::BlockOpenStart, vec!["if".to_string()]),
                (HtmlTokenType::BlockParameter, vec!["b".to_string()]),
                (HtmlTokenType::BlockOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["hello b".to_string()]),
                (HtmlTokenType::BlockOpenStart, vec!["if".to_string()]),
                (HtmlTokenType::BlockParameter, vec!["c".to_string()]),
                (HtmlTokenType::BlockOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["hello c".to_string()]),
                (HtmlTokenType::BlockClose, vec![]),
                (HtmlTokenType::BlockClose, vec![]),
                (HtmlTokenType::BlockClose, vec![]),
                (HtmlTokenType::BlockClose, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_block_containing_interpolation() {
        // TS: it("should parse a block containing an interpolation", ...)
        let result = tokenize_and_humanize_parts("@defer {{{message}}}");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::BlockOpenStart, vec!["defer".to_string()]),
                (HtmlTokenType::BlockOpenEnd, vec![]),
                (HtmlTokenType::Text, vec![String::new()]),
                (
                    HtmlTokenType::Interpolation,
                    vec!["{{".to_string(), "message".to_string(), "}}".to_string()]
                ),
                (HtmlTokenType::Text, vec![String::new()]),
                (HtmlTokenType::BlockClose, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_incomplete_block_start_without_parameters_with_surrounding_text() {
        // TS: it("should parse an incomplete block start without parameters with surrounding text", ...)
        let result = tokenize_and_humanize_parts("My email frodo@for.com");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::Text, vec!["My email frodo".to_string()]),
                (HtmlTokenType::IncompleteBlockOpen, vec!["for".to_string()]),
                (HtmlTokenType::Text, vec![".com".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_incomplete_block_start_at_end_of_input() {
        // TS: it("should parse an incomplete block start at the end of the input", ...)
        let result = tokenize_and_humanize_parts("My favorite console is @switch");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::Text, vec!["My favorite console is ".to_string()]),
                (HtmlTokenType::IncompleteBlockOpen, vec!["switch".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_incomplete_block_start_with_parens_but_without_params() {
        // TS: it("should parse an incomplete block start with parentheses but without params", ...)
        let result = tokenize_and_humanize_parts("Use the @for() block");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::Text, vec!["Use the ".to_string()]),
                (HtmlTokenType::IncompleteBlockOpen, vec!["for".to_string()]),
                (HtmlTokenType::Text, vec!["block".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_incomplete_block_start_with_parens_and_params() {
        // TS: it("should parse an incomplete block start with parentheses and params", ...)
        let result = tokenize_and_humanize_parts(r#"This is the @if({alias: "foo"}) expression"#);
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::Text, vec!["This is the ".to_string()]),
                (HtmlTokenType::IncompleteBlockOpen, vec!["if".to_string()]),
                (HtmlTokenType::BlockParameter, vec![r#"{alias: "foo"}"#.to_string()]),
                (HtmlTokenType::Text, vec!["expression".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_at_as_text() {
        // TS: it("should parse @ as text", ...)
        let result = tokenize_and_humanize_parts("@");
        assert_eq!(
            result,
            vec![(HtmlTokenType::Text, vec!["@".to_string()]), (HtmlTokenType::Eof, vec![]),]
        );
    }

    #[test]
    fn should_parse_space_followed_by_at_as_text() {
        // TS: it("should parse space followed by @ as text", ...)
        let result = tokenize_and_humanize_parts(" @");
        assert_eq!(
            result,
            vec![(HtmlTokenType::Text, vec![" @".to_string()]), (HtmlTokenType::Eof, vec![]),]
        );
    }

    #[test]
    fn should_parse_at_followed_by_space_as_text() {
        // TS: it("should parse @ followed by space as text", ...)
        let result = tokenize_and_humanize_parts("@ ");
        assert_eq!(
            result,
            vec![(HtmlTokenType::Text, vec!["@ ".to_string()]), (HtmlTokenType::Eof, vec![]),]
        );
    }

    #[test]
    fn should_parse_at_followed_by_newline_and_text_as_text() {
        // TS: it("should parse @ followed by newline and text as text", ...)
        let result = tokenize_and_humanize_parts("@\nfoo");
        assert_eq!(
            result,
            vec![(HtmlTokenType::Text, vec!["@\nfoo".to_string()]), (HtmlTokenType::Eof, vec![]),]
        );
    }

    #[test]
    fn should_parse_at_in_middle_of_text_as_text() {
        // TS: it("should parse @ in the middle of text as text", ...)
        let result = tokenize_and_humanize_parts("foo bar @ baz clink");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::Text, vec!["foo bar @ baz clink".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_incomplete_block_with_space_then_name_as_text() {
        // TS: it("should parse incomplete block with space, then name as text", ...)
        let result = tokenize_and_humanize_parts("@ if");
        assert_eq!(
            result,
            vec![(HtmlTokenType::Text, vec!["@ if".to_string()]), (HtmlTokenType::Eof, vec![]),]
        );
    }
}

// ============================================================================
// @let Declaration Tests
// ============================================================================

mod let_declarations {
    use super::*;

    #[test]
    fn should_tokenize_let_declaration() {
        let result = tokenize("@let foo = 123;");

        let types: Vec<_> = result.tokens.iter().map(|t| t.token_type).collect();

        assert!(types.contains(&HtmlTokenType::LetStart), "Should have LetStart");
        // LetStart contains the name in its parts
        assert!(types.contains(&HtmlTokenType::LetValue), "Should have LetValue");
        assert!(types.contains(&HtmlTokenType::LetEnd), "Should have LetEnd");
    }

    #[test]
    fn should_tokenize_let_name() {
        let result = tokenize("@let myVar = 42;");

        let let_start = result.tokens.iter().find(|t| t.token_type == HtmlTokenType::LetStart);

        assert!(let_start.is_some());
        // In our implementation, LetStart contains the variable name
        assert_eq!(let_start.unwrap().value(), "myVar");
    }

    #[test]
    fn should_tokenize_let_value() {
        let result = tokenize("@let x = someExpression;");

        let value = result.tokens.iter().find(|t| t.token_type == HtmlTokenType::LetValue);

        assert!(value.is_some());
        assert!(value.unwrap().value().contains("someExpression"));
    }

    #[test]
    fn should_tokenize_let_with_complex_value() {
        let result = tokenize("@let result = obj.method(arg1, arg2);");

        let value = result.tokens.iter().find(|t| t.token_type == HtmlTokenType::LetValue);

        assert!(value.is_some());
        assert!(value.unwrap().value().contains("obj.method"));
    }

    #[test]
    fn should_tokenize_multiple_let_declarations() {
        let result = tokenize("@let a = 1; @let b = 2;");

        let let_starts: Vec<_> =
            result.tokens.iter().filter(|t| t.token_type == HtmlTokenType::LetStart).collect();

        assert_eq!(let_starts.len(), 2);
    }

    #[test]
    fn should_handle_incomplete_let_declaration() {
        let result = tokenize("@let foo = bar"); // Missing semicolon

        let types: Vec<_> = result.tokens.iter().map(|t| t.token_type).collect();

        // For incomplete declarations (missing semicolon), we emit INCOMPLETE_LET instead of LET_START
        assert!(types.contains(&HtmlTokenType::IncompleteLet));
        // Should also have LET_VALUE
        assert!(types.contains(&HtmlTokenType::LetValue));
    }

    #[test]
    fn should_tokenize_let_declaration_with_newline_before_name() {
        // Angular allows any whitespace - including newlines - between `@let` and the
        // declared name (it skips whitespace via `isNotWhitespace`). A newline there must
        // still produce a complete declaration, not an incomplete one.
        let result = tokenize("@let\nfoo = 123;");

        let types: Vec<_> = result.tokens.iter().map(|t| t.token_type).collect();

        assert!(types.contains(&HtmlTokenType::LetStart), "Should have LetStart, got {types:?}");
        assert!(types.contains(&HtmlTokenType::LetValue), "Should have LetValue, got {types:?}");
        assert!(types.contains(&HtmlTokenType::LetEnd), "Should have LetEnd, got {types:?}");
        assert!(
            !types.contains(&HtmlTokenType::IncompleteLet),
            "Should not be treated as incomplete, got {types:?}"
        );

        let let_start = result.tokens.iter().find(|t| t.token_type == HtmlTokenType::LetStart);
        assert_eq!(let_start.unwrap().value(), "foo");
    }

    #[test]
    fn should_parse_let_declaration_using_escaped_quotes_in_a_string() {
        // TS: it('should parse @let declaration using escaped quotes in a string', ...)
        let result = tokenize_and_humanize_parts(r#"@let foo = '\';\'' + "\",";"#);
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::LetStart, vec!["foo".to_string()]),
                (HtmlTokenType::LetValue, vec![r#"'\';\'' + "\",""#.to_string()]),
                (HtmlTokenType::LetEnd, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_let_declaration_using_function_calls_in_its_value() {
        // TS: it('should parse @let declaration using function calls in its value', ...)
        let result = tokenize_and_humanize_parts("@let foo = fn(a, b) + fn2(c, d, e);");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::LetStart, vec!["foo".to_string()]),
                (HtmlTokenType::LetValue, vec!["fn(a, b) + fn2(c, d, e)".to_string()]),
                (HtmlTokenType::LetEnd, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_a_let_declaration_containing_complex_expression() {
        // TS: it('should parse a @let declaration containing complex expression', ...)
        let result = tokenize_and_humanize_parts(
            r#"@let foo = fn({a: 1, b: [otherFn([{c: ";"}], 321, {d: [',']})]});"#,
        );
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::LetStart, vec!["foo".to_string()]),
                (
                    HtmlTokenType::LetValue,
                    vec![r#"fn({a: 1, b: [otherFn([{c: ";"}], 321, {d: [',']})]})"#.to_string()]
                ),
                (HtmlTokenType::LetEnd, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_let_declaration_with_less_than_in_its_value() {
        // Angular's `_consumeLetDeclarationValue` ends the value only at a `;`
        // outside quotes (or EOF): a `<` is a comparison, not a tag
        let result = tokenize_and_humanize_parts("@let small = count < 10;");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::LetStart, vec!["small".to_string()]),
                (HtmlTokenType::LetValue, vec!["count < 10".to_string()]),
                (HtmlTokenType::LetEnd, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_let_declaration_with_comparisons_followed_by_an_element() {
        let result = tokenize_and_humanize_parts("@let both = a < b && b < c;<span></span>");
        assert_eq!(
            result[..3],
            [
                (HtmlTokenType::LetStart, vec!["both".to_string()]),
                (HtmlTokenType::LetValue, vec!["a < b && b < c".to_string()]),
                (HtmlTokenType::LetEnd, vec![]),
            ]
        );
        assert_eq!(result[3].0, HtmlTokenType::TagOpenStart);
    }

    #[test]
    fn should_report_incomplete_let_without_equals_after_name() {
        // No upstream spec case; Angular's _consumeLetDeclaration marks the
        // start token INCOMPLETE_LET whenever the `=` is missing after a name.
        let result = tokenize_and_humanize_parts("@let foo bar = 123;");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::IncompleteLet, vec!["foo".to_string()]),
                (HtmlTokenType::Text, vec!["bar = 123;".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );

        let result = tokenize_and_humanize_parts("@let foo");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::IncompleteLet, vec!["foo".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_report_incomplete_let_when_not_followed_by_whitespace() {
        // No upstream spec case for EOF/punctuation after `@let`; Angular's
        // _consumeLetDeclaration emits INCOMPLETE_LET for any non-whitespace
        // following character, not just identifier characters.
        let result = tokenize_and_humanize_parts("@let");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::IncompleteLet, vec!["@let".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );

        let result = tokenize_and_humanize_parts("@let;");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::IncompleteLet, vec!["@let".to_string()]),
                (HtmlTokenType::Text, vec![";".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_read_the_character_after_an_escaped_let_through_the_cursor() {
        // Angular checks the character its cursor reads after `@let`. Expected values are from Angular 22.3.0.
        use HtmlTokenType::*;
        let declaration = |start, offset: u32| {
            vec![
                token(LetStart, &["x"], start, offset + 9),
                token(LetValue, &["y"], offset + 12, offset + 13),
                token(LetEnd, &[], offset + 13, offset + 14),
                eof(offset + 14),
            ]
        };
        assert_eq!(lex_escaped(r"\x40let x = y;"), (declaration(0, 0), vec![]));
        assert_eq!(lex_escaped(r"@let\x20x = y;"), (declaration(0, 0), vec![]));
        // `\\` after a line continuation is read as is: a `\`, then `\@`.
        let mut tokens = vec![text("\\", 2, 3)];
        tokens.extend(declaration(3, 1));
        assert_eq!(lex_escaped("\\\n\\\\@let x = y;"), (tokens, vec![]));
    }
}

// ============================================================================
// Processing Instruction Tests
// ============================================================================

mod processing_instructions {
    use super::*;

    fn pi(content: &str, start: u32, end: u32) -> Token {
        token(HtmlTokenType::ProcessingInstruction, &[content], start, end)
    }

    fn errors(input: &str) -> Vec<(String, u32)> {
        lex(input, false).1
    }

    #[test]
    fn should_parse_a_processing_instruction() {
        // TS: it("should parse a processing instruction", ...)
        let result = lex(r#"<?xml version="1.0" encoding="UTF-8"?>"#, false).0;
        assert_eq!(result, vec![pi(r#"xml version="1.0" encoding="UTF-8""#, 0, 38), eof(38)]);
    }

    #[test]
    fn should_parse_a_processing_instruction_ending_with_gt() {
        // TS: it("should parse a processing instruction ending with > instead of ?>", ...)
        let result = lex(r#"<?xml version="1.0" encoding="UTF-8">"#, false).0;
        assert_eq!(result, vec![pi(r#"xml version="1.0" encoding="UTF-8""#, 0, 37), eof(37)]);
    }

    #[test]
    fn should_parse_a_processing_instruction_surrounded_by_other_content() {
        // TS: it("should parse a processing instruction surrounded by other content", ...)
        let result =
            lex("<!DOCTYPE html>\n<?xml version=\"1.0\" encoding=\"UTF-8\"?> hello", false).0;
        assert_eq!(
            result,
            vec![
                token(HtmlTokenType::DocType, &["DOCTYPE html"], 0, 15),
                text("\n", 15, 16),
                pi(r#"xml version="1.0" encoding="UTF-8""#, 16, 54),
                text(" hello", 54, 60),
                eof(60),
            ]
        );
    }

    #[test]
    fn should_parse_a_processing_instruction_that_contains_question_marks_inside_quoted_content() {
        // TS: it("should parse a processing instruction that contains question marks inside quoted content", ...)
        let result = lex(r#"<?xml version="?" encoding="UTF?>-8"?>"#, false).0;
        assert_eq!(result, vec![pi(r#"xml version="?" encoding="UTF?>-8""#, 0, 38), eof(38)]);
    }

    #[test]
    fn should_store_the_location_of_a_processing_instruction() {
        // TS: it("should store the location of a processing instruction", ...)
        let input = r#"<?xml version="1.0" encoding="UTF-8"?>"#;
        let tokens = tokenize(input).tokens;
        let spans: Vec<_> = tokens
            .iter()
            .map(|t| (t.token_type, &input[t.start as usize..t.end as usize]))
            .collect();
        assert_eq!(
            spans,
            [(HtmlTokenType::ProcessingInstruction, input), (HtmlTokenType::Eof, "")]
        );
    }

    #[test]
    fn should_report_missing_end_of_a_processing_instruction() {
        // TS: it("should report missing end of a processing instruction", ...)
        assert_eq!(errors("<?"), [eof_error(2)]);
    }

    #[test]
    fn should_ignore_end_chars_inside_all_quote_kinds() {
        let result = lex(r#"<?pi 'a?>' `b>` "c\"?>"?>d"#, false).0;
        assert_eq!(result, vec![pi(r#"pi 'a?>' `b>` "c\"?>""#, 0, 25), text("d", 25, 26), eof(26)]);
    }

    #[test]
    fn should_report_an_unterminated_processing_instruction() {
        assert_eq!(errors("<?pi \"a?>"), [eof_error(9)]);
        assert_eq!(errors("<?pi?"), [eof_error(5)]);
        assert_eq!(lex("<?pi", false).0, vec![eof(4)]);
        assert_eq!(errors("<?pi ?x>y"), [("Unexpected character \"x\"".to_string(), 6)]);
    }

    #[test]
    fn should_end_text_and_interpolations_at_a_processing_instruction() {
        assert_eq!(
            lex("a<?pi?>b", false).0,
            vec![text("a", 0, 1), pi("pi", 1, 7), text("b", 7, 8), eof(8)]
        );
        assert_eq!(errors("{{ a <?b }}"), [eof_error(11)]);
    }

    // Expected values below are from Angular 22.3.0.

    #[test]
    fn should_end_at_a_nul_like_angular() {
        let ended = |pi_end| (vec![pi("x", 0, pi_end), text("y?>z", pi_end, 8), eof(8)], vec![]);
        assert_eq!(lex("<?x\0y?>z", false), ended(4));
        assert_eq!(lex("<?x\0y?>z", true), ended(4));
        // NUL at the end of the input: the instruction ends there, with no error.
        assert_eq!(lex("<?x\0", false), (vec![pi("x", 0, 4), eof(4)], vec![]));
        // A NUL inside quotes does not end it.
        assert_eq!(lex("<?\"\0\"?>z", false).0, [pi("\"\0\"", 0, 7), text("z", 7, 8), eof(8)]);
    }

    #[test]
    fn should_end_at_an_escaped_nul_like_angular() {
        for (nul, end) in [(r"\0", 5), (r"\000", 7), (r"\x00", 7), (r"\u0000", 9), (r"\u{0}", 8)] {
            let input = format!("<?x{nul}y?>z");
            let len = end + 4;
            let tokens = vec![pi("x", 0, end), text("y?>z", end, len), eof(len)];
            assert_eq!(lex(&input, true), (tokens, vec![]), "{input}");
        }
        // A backslash before a raw NUL.
        assert_eq!(lex("<?x\\\0y?>z", true).0[..2], [pi("x", 0, 5), text("y?>z", 5, 9)]);
        // A backslash that ends the input is no NUL: the instruction is unterminated.
        assert_eq!(lex(r"<?x\", true), (vec![eof(4)], vec![eof_error(4)]));
        assert_eq!(lex(r"<?\", true), (vec![eof(3)], vec![eof_error(3)]));
    }

    #[test]
    fn should_skip_a_line_continuation_like_angular() {
        // Angular's escaped cursor skips a backslash and one CR or LF (a CRLF leaves its LF), and reads the
        // character after it as is: a NUL there ends the instruction, an escape there is not decoded.
        let ended = |content: &str, pi_end, len| {
            vec![pi(content, 0, pi_end), text("y?>z", pi_end, len), eof(len)]
        };
        assert_eq!(lex("<?x\\\n\0y?>z", true), (ended("x", 6, 10), vec![]));
        assert_eq!(lex("<?x\\\r\n\0y?>z", true), (ended("x\n", 7, 11), vec![]));
        assert_eq!(
            lex("<?x\\\n\\0y?>z", true),
            (vec![pi("x\\0y", 0, 10), text("z", 10, 11), eof(11)], vec![])
        );
        // A quote after it starts a quoted part.
        assert_eq!(
            lex("<?a\\\n'?>'?>z", true),
            (vec![pi("a'?>'", 0, 11), text("z", 11, 12), eof(12)], vec![])
        );
        assert_eq!(lex("<?\\\n?>z", true), (vec![pi("", 0, 6), text("z", 6, 7), eof(7)], vec![]));
        assert_eq!(
            lex("<?\\\r\n?>z", true),
            (vec![pi("\n", 0, 7), text("z", 7, 8), eof(8)], vec![])
        );
        // One right after the instruction is part of its span.
        assert_eq!(lex("<?>\\\n{", true), (vec![pi("", 0, 5), text("{", 5, 6), eof(6)], vec![]));
        assert_eq!(lex("<?>\\\n", true), (vec![pi("", 0, 5), eof(5)], vec![]));
    }

    #[test]
    fn should_keep_an_escaped_nul_inside_quotes_like_angular() {
        // Angular moves past a NUL inside quotes: it stays in the content and lexing goes on.
        for (nul, len) in [(r"\0", 2), (r"\000", 4), (r"\x00", 4), (r"\u0000", 6), (r"\u{0}", 5)] {
            let input = format!("<?\"{nul}\"?>z");
            let end = len + 6;
            let tokens = vec![pi("\"\0\"", 0, end), text("z", end, end + 1), eof(end + 1)];
            assert_eq!(lex(&input, true), (tokens, vec![]), "{input}");
        }
        assert_eq!(
            lex(r#"<?x "a\0b"?>z"#, true),
            (vec![pi("x \"a\0b\"", 0, 12), text("z", 12, 13), eof(13)], vec![])
        );
        assert_eq!(lex(r#"<?"a\08"?>z"#, true).0[0], pi("\"a\u{0}8\"", 0, 10));
        assert_eq!(
            lex(r#"<?"a\0b"?>c<i></i>"#, true),
            (
                vec![
                    pi("\"a\0b\"", 0, 10),
                    text("c", 10, 11),
                    token(HtmlTokenType::TagOpenStart, &["", "i"], 11, 13),
                    token(HtmlTokenType::TagOpenEnd, &[], 13, 14),
                    token(HtmlTokenType::TagClose, &["", "i"], 14, 18),
                    eof(18),
                ],
                vec![]
            )
        );
        // After the quotes, a NUL ends the instruction again.
        assert_eq!(
            lex(r#"<?"a\0b"\0?>z"#, true),
            (vec![pi("\"a\0b\"", 0, 10), text("?>z", 10, 13), eof(13)], vec![])
        );
    }

    #[test]
    fn should_drop_the_instruction_at_a_bad_escape_after_it_like_angular() {
        // Angular's cursor decodes an escape as soon as it moves onto it, so moving past the end of the instruction
        // onto a bad escape throws before the token is emitted.
        let invalid = |offset| ("Invalid hexadecimal escape sequence".to_string(), offset);
        // Cut short by the end of the input: the input ends there.
        assert_eq!(lex(r"<?x\0\u{y", true), (vec![eof(9)], vec![eof_error(9)]));
        assert_eq!(lex(r"<?x?>\u{<?y?>", true), (vec![eof(13)], vec![eof_error(13)]));
        // Invalid digits: the cursor still peeks the backslash, read as text, then moves on from the escape's end.
        assert_eq!(lex(r"<?x\0\xZZ", true), (vec![text("\\", 5, 9), eof(9)], vec![invalid(7)]));
        assert_eq!(
            lex(r"<?x?>\xZZab<b>", true),
            (
                vec![
                    text("\\ab", 5, 11),
                    token(HtmlTokenType::TagOpenStart, &["", "b"], 11, 13),
                    token(HtmlTokenType::TagOpenEnd, &[], 13, 14),
                    eof(14),
                ],
                vec![invalid(7)]
            )
        );
        assert_eq!(
            lex(r"<?x>\u{zz}{{a}}", true),
            (
                vec![
                    text("\\", 4, 10),
                    token(HtmlTokenType::Interpolation, &["{{", "a", "}}"], 10, 15),
                    text("", 15, 15),
                    eof(15),
                ],
                vec![invalid(7)]
            )
        );
        // Moving past the `?` of `?>` too.
        assert_eq!(lex(r"<?x?\xZZ>", true), (vec![text("\\>", 4, 9), eof(9)], vec![invalid(6)]));
        // Invalid digits that end the input: the cursor then fails to move past them.
        assert_eq!(lex(r"<?x?>\uZZZ", true), (vec![eof(10)], vec![invalid(7), eof_error(10)]));
        // A good escape keeps the instruction.
        assert_eq!(
            lex(r"<?x?>\u{41}", true),
            (vec![pi("x", 0, 5), text("A", 5, 11), eof(11)], vec![])
        );
    }

    #[test]
    fn should_count_escape_digits_in_utf16_units_like_angular() {
        // `\x` takes 2 UTF-16 units and `\u` 4, so an emoji is both digits of `\x`. Offsets are in bytes.
        let invalid = |offset| ("Invalid hexadecimal escape sequence".to_string(), offset);
        assert_eq!(lex("<?x?>\\x😀", true), (vec![text("\\", 5, 11), eof(11)], vec![invalid(7)]));
        assert_eq!(lex("<?x?>\\x😀a", true), (vec![text("\\a", 5, 12), eof(12)], vec![invalid(7)]));
        assert_eq!(lex("<?x?>\\ué😀a", true), (vec![text("\\", 5, 14), eof(14)], vec![invalid(7)]));
    }

    #[test]
    fn should_keep_the_instruction_at_an_escape_after_a_line_continuation_like_angular() {
        // After a line continuation, Angular's cursor reads a backslash as is, so a bad escape there drops nothing.
        assert_eq!(lex("<?x?>\\\n\\xZZ", true).0, [pi("x", 0, 7), text("\\xZZ", 7, 11), eof(11)]);
        assert_eq!(lex("<?x>\\\n\\u{", true).0, [pi("x", 0, 6), text("\\u{", 6, 9), eof(9)]);
    }

    #[test]
    fn should_report_an_escaped_nul_after_a_question_mark_as_eof() {
        // Angular's cursor peeks an escaped NUL as EOF, and the loop stops there: the EOF token is at the NUL.
        for nul in [r"\0", r"\x00", r"\u0000", r"\u{0}"] {
            let input = format!("<?x?{nul}>z");
            assert_eq!(lex(&input, true), (vec![eof(4)], vec![eof_error(4)]), "{input}");
        }
        assert_eq!(lex("<?x?\0>z", false), (vec![eof(4)], vec![eof_error(4)]));
        assert_eq!(lex(r"<??\0", true), (vec![eof(3)], vec![eof_error(3)]));
    }
}

mod escaped_line_continuations {
    use super::*;

    #[test]
    fn should_read_the_character_after_it_as_is() {
        // A NUL after it ends the text and the input.
        assert_eq!(lex_escaped("a\\\n\0b<c>"), (vec![text("a", 0, 3), eof(3)], vec![]));
        // A backslash after it is a character, which starts no line continuation.
        assert_eq!(lex_escaped("a\\\n\\\nb"), (vec![text("a\\\nb", 0, 6), eof(6)], vec![]));
    }

    #[test]
    fn should_read_a_backslash_starting_a_token_after_it_as_is() {
        // The token starts after the line continuation, and its escape is not decoded.
        assert_eq!(lex_escaped("\\\n\\x41"), (vec![text("\\x41", 2, 6), eof(6)], vec![]));
        let block_close = (HtmlTokenType::BlockClose, vec![], 6, 7);
        assert_eq!(
            lex_escaped("\\\n\\u{0}"),
            (vec![text("\\u{0", 2, 6), block_close, eof(7)], vec![])
        );
        let parts = |parts: &[&str]| parts.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(
            lex_escaped("<a b=\"\\\n\\x41\">").0[3],
            (HtmlTokenType::AttrValueText, parts(&["\\x41"]), 8, 12)
        );
        assert_eq!(
            lex_escaped("<!--\\\n\\x41-->").0[1],
            (HtmlTokenType::RawText, parts(&["\\x41"]), 6, 10)
        );
        // After a start marker too.
        let interpolation = (HtmlTokenType::Interpolation, parts(&["{{", "\\u{", "}}"]), 0, 9);
        assert_eq!(
            lex_escaped("{{\\\n\\u{}}"),
            (vec![text("", 0, 0), interpolation, text("", 9, 9), eof(9)], vec![])
        );
        let pi = (HtmlTokenType::ProcessingInstruction, parts(&["\\x0--"]), 0, 10);
        assert_eq!(lex_escaped("<?\\\n\\x0-->"), (vec![pi, eof(10)], vec![]));
        // And after a processing instruction that ends in error.
        let unexpected = ("Unexpected character \"\\\"".to_string(), 6);
        assert_eq!(
            lex_escaped("<?x?\\\n\\xZZ>"),
            (vec![text("\\xZZ>", 6, 11), eof(11)], vec![unexpected])
        );
    }

    #[test]
    fn should_read_a_backslash_starting_a_name_after_it_as_is() {
        use HtmlTokenType::*;
        let tag = |ty, prefix: &str, name: &str, start, end| {
            (ty, vec![prefix.to_string(), name.to_string()], start, end)
        };
        // Where the cursor starts the name: after the `</` of a closing tag and the whitespace after it.
        assert_eq!(lex_escaped("</\\\n\\x41>").0[0], tag(TagClose, "", "\\x41", 0, 9));
        assert_eq!(lex_escaped("</ \\\n\\x41>").0[0], tag(TagClose, "", "\\x41", 0, 10));
        // Not after a prefix, nor at a tag starting there.
        assert_eq!(lex_escaped("<a \\\nx:\\x41>").0[1], tag(AttrName, "x", "A", 5, 11));
        assert_eq!(lex_escaped("\\\n<\\x41>").0[0], tag(TagOpenStart, "", "A", 2, 7));
        assert_eq!(lex_escaped("\\\n<a:\\x62>").0[0], tag(TagOpenStart, "a", "b", 2, 9));
        assert_eq!(lex_escaped("\\\n</\\x41>").0[0], tag(TagClose, "", "A", 2, 9));
    }

    #[test]
    fn should_skip_only_the_cr_of_a_crlf() {
        // The LF is read as is, and an escape after it is decoded.
        assert_eq!(lex_escaped("a\\\r\nb"), (vec![text("a\nb", 0, 5), eof(5)], vec![]));
        assert_eq!(lex_escaped("a\\\r\n\\x41"), (vec![text("a\nA", 0, 8), eof(8)], vec![]));
        // An escaped NUL there ends the input: the bad escape after it is not read.
        assert_eq!(lex_escaped("a\\\r\n\\x00\\xzz").1, []);
    }

    #[test]
    fn should_normalize_line_endings_after_decoding_escapes() {
        // Angular's `_processCarriageReturns` runs on the characters the cursor reads: a CR before a line
        // continuation and the LF after it are one line ending.
        assert_eq!(lex_escaped("a\r\\\r\nb"), (vec![text("a\nb", 0, 6), eof(6)], vec![]));
        assert_eq!(lex_escaped("a\\\n\\\r\nb"), (vec![text("a\\\nb", 0, 7), eof(7)], vec![]));
        let parts = |parts: &[&str]| parts.iter().map(ToString::to_string).collect::<Vec<_>>();
        let interpolation = (HtmlTokenType::Interpolation, parts(&["{{", "a"]), 4, 7);
        assert_eq!(
            lex_escaped("\\\r\\\r{{a"),
            (vec![text("\\\n", 2, 4), interpolation, text("", 7, 7), eof(7)], vec![])
        );
        let part = |input: &str, token: usize| lex_escaped(input).0[token].1[0].clone();
        assert_eq!(part("<a b=\"x\r\\\r\ny\">", 3), "x\ny");
        assert_eq!(part("<!--x\r\\\r\ny-->", 1), "x\ny");
        assert_eq!(part("<![CDATA[x\r\\\r\ny]]>", 1), "x\ny");
        assert_eq!(part("<script>x\r\\\r\ny</script>", 2), "x\ny");
        assert_eq!(part("<textarea>x\r\\\r\ny</textarea>", 2), "x\ny");
        assert_eq!(lex_escaped("{{x\r\\\r\ny}}").0[1].1[1], "x\ny");
        // An escaped CR is a CR too.
        assert_eq!(lex_escaped(r"a\r").0[0].1[0], "a\n");
        assert_eq!(lex_escaped("a\\r\nb"), (vec![text("a\nb", 0, 5), eof(5)], vec![]));
        // A doctype and a processing instruction keep their CRs.
        assert_eq!(part(r"<!DOCTYPE a\rb>", 0), "DOCTYPE a\rb");
        assert_eq!(part("<?x\r\\\r\n?>z", 0), "x\r\n");
        // So does an ICU's switch value.
        assert_eq!(lex_icu("{a\r\n\\r, select, c {d}}").0[1].1, ["a\r\n\r"]);
    }

    #[test]
    fn should_preserve_the_line_endings_of_an_escaped_string() {
        // ngtsc reads the template of a diagnostic with `escapedString` and `preserveLineEndings`. An ICU's switch
        // value keeps them even with `i18nNormalizeLineEndingsInICUs`. Expected values are from Angular 22.3.0.
        let input = "a\\r\\nb\r\nc {{ d\\r\\n+ e\r\n }}<i t=\"f\\r\\ng\"></i><textarea>h\\r\\ni\r\n</textarea>\
                     {j\\r\\nk, plural, =1 {l}}";
        let lines = |preserve: bool, normalize_icus: bool| {
            let lexer = HtmlLexer::new(input)
                .with_escaped_string(true)
                .with_expansion_forms(true)
                .with_preserved_line_endings(preserve)
                .with_normalized_icu_line_endings(normalize_icus);
            let parts = lexer.tokenize().tokens.into_iter().flat_map(|token| token.parts);
            parts.filter(|part| part.contains(['\r', '\n'])).collect::<Vec<_>>()
        };
        let preserved = ["a\r\nb\r\nc ", " d\r\n+ e\r\n ", "f\r\ng", "h\r\ni\r\n", "j\r\nk"];
        assert_eq!(lines(true, false), preserved);
        assert_eq!(lines(true, true), preserved);
        assert_eq!(lines(false, false), ["a\nb\nc ", " d\n+ e\n ", "f\ng", "h\ni\n", "j\r\nk"]);
        assert_eq!(lines(false, true), ["a\nb\nc ", " d\n+ e\n ", "f\ng", "h\ni\n", "j\nk"]);
    }

    #[test]
    fn should_report_nothing_after_an_escaped_nul_in_text() {
        // Angular's text ends at the NUL, which ends the input: the open tag after it is not read.
        assert_eq!(lex_escaped("a\\0<a b=\""), (vec![text("a", 0, 1), eof(1)], vec![]));
        assert_eq!(lex_escaped("\\0<a b=\""), (vec![eof(0)], vec![]));
        assert_eq!(lex_escaped("\\0\\\n<a b=\""), (vec![eof(0)], vec![]));
    }

    #[test]
    fn should_read_the_content_after_an_escaped_start_marker_and_a_line_continuation() {
        // The content starts where the cursor moves to past the marker, any character of which may be an escape.
        // Expected values are from Angular 22.3.0.
        use HtmlTokenType::*;
        let interpolation = |input: &str| {
            let tokens = vec![
                text("", 0, 0),
                token(Interpolation, &["{{", "\\xzz", "}}"], 0, 13),
                text("", 13, 13),
                eof(13),
            ];
            assert_eq!(lex_escaped(input), (tokens, vec![]), "{input}");
        };
        interpolation("{\\x7b\\\n\\xzz}}");
        interpolation("\\x7b{\\\n\\xzz}}");
        interpolation("{\\x7b\\\r\\xzz}}");
        assert_eq!(
            lex_escaped("<a b=\"{\\x7b\\\n\\xzz}}\">"),
            (
                vec![
                    token(TagOpenStart, &["", "a"], 0, 2),
                    token(AttrName, &["", "b"], 3, 4),
                    token(AttrQuote, &["\""], 5, 6),
                    token(AttrValueText, &[""], 6, 6),
                    token(AttrValueInterpolation, &["{{", "\\xzz", "}}"], 6, 19),
                    token(AttrValueText, &[""], 19, 19),
                    token(AttrQuote, &["\""], 19, 20),
                    token(TagOpenEnd, &[], 20, 21),
                    eof(21),
                ],
                vec![]
            )
        );
        assert_eq!(
            lex_escaped("\\x3c?\\\n\\xzz?>"),
            (vec![token(ProcessingInstruction, &["\\xzz"], 0, 13), eof(13)], vec![])
        );
    }
}

/// Code-point escapes (`\x`, `\u`, `\u{...}`) in the text of tokens, read as Angular's cursor reads them. Expected
/// values are from Angular 22.3.0.
mod escaped_code_points {
    use super::*;

    #[test]
    fn should_read_the_digits_like_parse_int() {
        // `parseInt("0\\", 16)` is 0: an escaped NUL, which ends the text.
        let (tokens, errors) = lex_escaped(r"a\x0\b");
        assert_eq!((&tokens[0].1, errors), (&vec!["a".to_string()], vec![]));
    }

    #[test]
    fn should_read_invalid_digits_as_a_backslash() {
        let invalid = ("Invalid hexadecimal escape sequence".to_string(), 2);
        assert_eq!(lex_escaped(r"\xzzb"), (vec![text("\\b", 0, 5), eof(5)], vec![invalid]));
    }

    #[test]
    fn should_drop_the_token_at_an_escape_cut_short_by_the_end_of_the_input() {
        // Angular's cursor throws inside the token: it is lost, and the error is the one at the end of the input.
        assert_eq!(lex_escaped(r"a\u{12"), (vec![eof(6)], vec![eof_error(6)]));
        assert_eq!(lex_escaped(r"{{a\u{"), (vec![text("", 0, 0), eof(6)], vec![eof_error(6)]));
        assert_eq!(lex_escaped(r#"<a b="\u{"#).1, [eof_error(9)]);
    }

    #[test]
    fn should_drop_the_token_its_cursor_is_in_at_a_bad_escape() {
        // Angular's cursor decodes an escape as soon as it moves onto it. When the digits are invalid it throws: the
        // token it is in is lost, and the backslash it still peeks starts a text. Here for a processing
        // instruction, an end tag and the text of a comment.
        let invalid = |offset| ("Invalid hexadecimal escape sequence".to_string(), offset);
        assert_eq!(lex_escaped("\\\n<?\\xzz"), (vec![text("\\", 4, 8), eof(8)], vec![invalid(6)]));
        assert_eq!(
            lex_escaped(r"<?ab\xzzcd?>e"),
            (vec![text("\\cd?>e", 4, 13), eof(13)], vec![invalid(6)])
        );
        assert_eq!(
            lex_escaped(r"<?'\xzz'?>e"),
            (vec![text("\\'?>e", 3, 11), eof(11)], vec![invalid(5)])
        );
        assert_eq!(lex_escaped(r"x</a>\xzz"), (vec![text("x\\", 0, 9), eof(9)], vec![invalid(7)]));
        let comment_start = (HtmlTokenType::CommentStart, vec![], 0, 4);
        assert_eq!(
            lex_escaped(r"<!--a\xzzb-->c"),
            (vec![comment_start, text("\\b-->c", 5, 14), eof(14)], vec![invalid(7)])
        );
    }

    #[test]
    fn should_drop_only_the_text_an_escape_cut_short_ends() {
        // The text before an instruction dropped at a bad escape is its own token, which Angular keeps; the text
        // after it begins at the backslash, and is lost with it. Offsets are in bytes.
        let invalid = ("Invalid hexadecimal escape sequence".to_string(), 6);
        assert_eq!(
            lex_escaped(r"é<?\xzz\u{"),
            (vec![text("é", 0, 2), eof(11)], vec![invalid, eof_error(11)])
        );
        // So is the text after an entity.
        let entity =
            (HtmlTokenType::EncodedEntity, vec!["&".to_string(), "&amp;".to_string()], 0, 5);
        assert_eq!(
            lex_escaped(r"&amp;x\u{"),
            (vec![text("", 0, 0), entity, eof(9)], vec![eof_error(9)])
        );
    }

    #[test]
    fn should_report_the_bad_escapes_in_input_order() {
        let invalid = |offset| ("Invalid hexadecimal escape sequence".to_string(), offset);
        assert_eq!(
            lex_escaped(r"\xzz<?x?>\xzz"),
            (vec![text("\\\\", 0, 13), eof(13)], vec![invalid(2), invalid(11)])
        );
    }

    #[test]
    fn should_report_eof_after_invalid_digits_that_end_the_input() {
        // The cursor fails to move past them: the token is lost, and the input ends.
        let invalid = |offset| ("Invalid hexadecimal escape sequence".to_string(), offset);
        assert_eq!(lex_escaped(r"\xz"), (vec![eof(3)], vec![invalid(2), eof_error(3)]));
        assert_eq!(lex_escaped(r"a\xz"), (vec![eof(4)], vec![invalid(3), eof_error(4)]));
        assert_eq!(lex_escaped(r"a\uZZZ"), (vec![eof(6)], vec![invalid(3), eof_error(6)]));
        assert_eq!(
            lex_escaped(r"{{a\xz"),
            (vec![text("", 0, 0), eof(6)], vec![invalid(5), eof_error(6)])
        );
    }

    #[test]
    fn should_read_nothing_after_an_escape_cut_short_by_the_end_of_the_input() {
        // Angular's cursor throws at the end of the input: the bad escape after it is never read.
        assert_eq!(lex_escaped(r"a\u{\xzz"), (vec![eof(8)], vec![eof_error(8)]));
        assert_eq!(lex_escaped(r"<!--\u{\xzz").1, [eof_error(11)]);
        assert_eq!(lex_escaped(r#"<a b="\u{\xzz"#).1, [eof_error(13)]);
    }

    #[test]
    fn should_split_a_name_at_the_colon_the_cursor_reads() {
        // The `:` in the digits of `\x4:` is no prefix end, an escaped `:` is. Expected values are from Angular 22.3.0.
        use HtmlTokenType::*;
        let name = |token_type, prefix: &str, name: &str, start, end| {
            (token_type, vec![prefix.to_string(), name.to_string()], start, end)
        };
        let open_end = |offset| (TagOpenEnd, vec![], offset, offset + 1);
        assert_eq!(
            lex_escaped(r"</a\x4:b>"),
            (vec![name(TagClose, "", "a\u{4}b", 0, 9), eof(9)], vec![])
        );
        assert_eq!(
            lex_escaped(r"<a\x4:b>"),
            (vec![name(TagOpenStart, "", "a\u{4}b", 0, 7), open_end(7), eof(8)], vec![])
        );
        assert_eq!(
            lex_escaped(r"<a\u41:b>"),
            (vec![name(TagOpenStart, "", "aA", 0, 8), open_end(8), eof(9)], vec![])
        );
        assert_eq!(
            lex_escaped(r"<a\x3ab>"),
            (vec![name(TagOpenStart, "a", "b", 0, 7), open_end(7), eof(8)], vec![])
        );
        assert_eq!(
            lex_escaped(r"<a b\x3ac>"),
            (
                vec![
                    name(TagOpenStart, "", "a", 0, 2),
                    name(AttrName, "b", "c", 3, 9),
                    open_end(9),
                    eof(10)
                ],
                vec![]
            )
        );
    }

    #[test]
    fn should_read_the_digits_of_an_escape_past_a_trimmed_case_value() {
        // Angular reads the case value through its cursor, then trims it. Expected values are from Angular 22.3.0.
        let case_value = |input: &str| {
            let (tokens, errors) = lex_icu(input);
            let token = tokens
                .into_iter()
                .find(|t| t.0 == HtmlTokenType::ExpansionCaseValue)
                .map(|(_, parts, start, end)| (parts, start, end));
            (token, errors.len())
        };
        let value = |text: &str, start, end| (Some((vec![text.to_string()], start, end)), 0);
        assert_eq!(case_value(r"{a, select, b\x4 {c}}"), value("b\u{4}", 12, 17));
        assert_eq!(case_value(r"{a, select, =\x4 {c}}"), value("=\u{4}", 12, 17));
        assert_eq!(case_value(r"{a, select, \x4 {c}}"), value("\u{4}", 12, 16));
        assert_eq!(case_value(r"{a, select, b\x20 {c}}"), value("b", 12, 18));
    }

    #[test]
    fn should_not_end_an_expansion_case_or_form_at_a_bad_escape_after_it() {
        // Angular's cursor throws when it moves past the `}` onto a bad escape, so the case or form is not ended.
        // Between the cases, the escape then starts a case value. Expected values are from Angular 22.3.0.
        use HtmlTokenType::*;
        let empty = |token_type, start, end| token(token_type, &[], start, end);
        let part = |token_type, part: &str, start, end| token(token_type, &[part], start, end);
        let invalid =
            |hint: &str, offset| (format!("Invalid hexadecimal escape sequence{hint}"), offset);
        let icu_eof_error = |offset| (format!("Unexpected character \"EOF\"{ICU_HINT}"), offset);
        let start = |case_start: (u32, u32)| {
            vec![
                empty(ExpansionFormStart, 0, 1),
                part(RawText, "a", 1, 2),
                part(RawText, "select", 4, 10),
                part(ExpansionCaseValue, "b", 12, 14),
                empty(ExpansionCaseExpStart, case_start.0, case_start.1),
            ]
        };
        let mut tokens = start((14, 15));
        tokens.extend([part(Text, "c", 15, 16), empty(ExpansionCaseExpEnd, 16, 17), eof(22)]);
        assert_eq!(
            lex_icu(r"{a, select, b {c}}\xzz"),
            (tokens, vec![invalid(ICU_HINT, 20), icu_eof_error(22)])
        );
        let mut tokens = start((14, 17));
        tokens.extend([empty(ExpansionCaseExpEnd, 17, 18), eof(23)]);
        assert_eq!(
            lex_icu("{a, select, b {\\\n}}\\xzz"),
            (tokens, vec![invalid(ICU_HINT, 21), icu_eof_error(23)])
        );
        let mut tokens = start((14, 15));
        tokens.extend([part(Text, "c\\", 15, 21), empty(ExpansionCaseExpEnd, 21, 22), eof(22)]);
        assert_eq!(lex_icu(r"{a, select, b {c}\xzz}"), (tokens, vec![invalid("", 19)]));
        let mut tokens = start((14, 15));
        tokens.extend([
            part(Text, "c", 15, 16),
            empty(ExpansionCaseExpEnd, 16, 17),
            part(ExpansionCaseValue, "\\", 18, 23),
            empty(ExpansionCaseExpStart, 23, 24),
            part(Text, "d", 24, 25),
            empty(ExpansionCaseExpEnd, 25, 26),
            empty(ExpansionFormEnd, 26, 27),
            eof(27),
        ]);
        assert_eq!(lex_icu(r"{a, select, b {c}}\xzz {d}}"), (tokens, vec![invalid(ICU_HINT, 20)]));
    }

    #[test]
    fn should_skip_only_javascript_whitespace_before_the_digits() {
        // `parseInt` skips the whitespace `String.prototype.trim` removes, which U+0085 is not. Expected values are
        // from Angular 22.3.0.
        let invalid = ("Invalid hexadecimal escape sequence".to_string(), 3);
        assert_eq!(lex_escaped("\\u{\u{85} 41}"), (vec![text("\\", 0, 9), eof(9)], vec![invalid]));
    }

    #[test]
    fn should_read_a_brace_before_a_bad_escape_as_text_with_expansion_forms() {
        // Angular's `isExpansionFormStart` tries `{{`, so its cursor moves onto the escape and throws, as in a text.
        // Expected values are from Angular 22.3.0.
        let invalid = |offset| ("Invalid hexadecimal escape sequence".to_string(), offset);
        assert_eq!(lex_icu(r"{\xz"), (vec![eof(4)], vec![invalid(3), eof_error(4)]));
        assert_eq!(
            lex_icu(r"\xzz{\xz"),
            (vec![eof(8)], vec![invalid(2), invalid(7), eof_error(8)])
        );
        assert_eq!(
            lex_icu(r"<?\xzz\{\xz"),
            (vec![eof(11)], vec![invalid(4), invalid(10), eof_error(11)])
        );
    }
}

/// An escaped NUL where a character is required, which Angular reports as EOF. Expected values are from
/// Angular 22.3.0.
mod escaped_nul_errors {
    use super::*;

    type Lexed = (Vec<(HtmlTokenType, u32, u32)>, Vec<(String, u32)>);

    /// `lex_escaped`, with the token types and spans only.
    fn lex(input: &str) -> Lexed {
        let (tokens, errors) = lex_escaped(input);
        (
            tokens
                .into_iter()
                .map(|(token_type, _, start, end)| (token_type, start, end))
                .collect(),
            errors,
        )
    }

    #[test]
    fn should_report_an_escaped_nul_in_a_closing_tag_as_eof() {
        assert_eq!(lex(r"</a \0>"), (vec![(HtmlTokenType::Eof, 4, 4)], vec![eof_error(4)]));
    }

    #[test]
    fn should_report_an_escaped_nul_after_an_incomplete_comment_or_cdata_start_as_eof() {
        assert_eq!(lex(r"<!-\0").1, [eof_error(3)]);
        assert_eq!(lex(r"<![\0").1, [eof_error(3)]);
    }

    #[test]
    fn should_stop_lexing_at_an_escaped_nul_where_angular_does() {
        use HtmlTokenType::*;
        // Angular's cursor peeks the NUL as EOF: a token that stops at EOF stops there, and so does the lexer, so
        // the bad escape after it is not read.
        assert_eq!(
            lex(r"{{\0}}<?x?>\xZZ"),
            (vec![(Text, 0, 0), (Interpolation, 0, 2), (Text, 2, 2), (Eof, 2, 2)], vec![])
        );
        assert_eq!(lex(r"{{\0}}<?x?>\u{").1, []);
        assert_eq!(
            lex(r"@if (\0) {}<?x?>\xZZ"),
            (vec![(IncompleteBlockOpen, 0, 4), (Eof, 5, 5)], vec![])
        );
        assert_eq!(
            lex(r"@let a = \0;<?x?>\xZZ"),
            (vec![(IncompleteLet, 0, 9), (LetValue, 9, 9), (Eof, 9, 9)], vec![])
        );
        assert_eq!(lex(r"<a \0><?x?>\xZZ"), (vec![(IncompleteTagOpen, 0, 2), (Eof, 3, 3)], vec![]));
        assert_eq!(lex(r"<a\0><?x?>\xZZ"), (vec![(IncompleteTagOpen, 0, 2), (Eof, 2, 2)], vec![]));
        // An attribute value reads the NUL as text and goes on, so the error is reported.
        let invalid = ("Invalid hexadecimal escape sequence".to_string(), 17);
        assert_eq!(lex(r#"<a b="\0"><?x?>\xZZ"#).1, [invalid]);
    }

    #[test]
    fn should_keep_an_escaped_nul_where_angular_moves_past_it() {
        use HtmlTokenType::*;
        // Scans that do not stop at EOF read the NUL as a character and go on: quoted attribute values, comments,
        // CDATA, raw text, doctypes and ICU raw text.
        let nul_text = |input: &str, token: usize| {
            let (tokens, errors) = lex_icu(input);
            assert_eq!(errors, [], "{input}");
            let (ty, parts, start, end) = tokens[token].clone();
            (ty, parts[0].clone(), start, end, tokens.last().map(|t| t.0))
        };
        let s = |v: &str| v.to_string();
        assert_eq!(
            nul_text(r#"<a b="x\0y">c</a>"#, 3),
            (AttrValueText, s("x\0y"), 6, 10, Some(Eof))
        );
        assert_eq!(nul_text(r#"<a b="x\x0gy">"#, 3), (AttrValueText, s("x\0y"), 6, 12, Some(Eof)));
        assert_eq!(nul_text(r"<!--x\0y-->z", 1), (RawText, s("x\0y"), 4, 8, Some(Eof)));
        assert_eq!(nul_text(r"<![CDATA[x\0y]]>z", 1), (RawText, s("x\0y"), 9, 13, Some(Eof)));
        assert_eq!(nul_text(r"<script>x\0y</script>z", 2), (RawText, s("x\0y"), 8, 12, Some(Eof)));
        assert_eq!(
            nul_text(r"<textarea>x\0y</textarea>z", 2),
            (EscapableRawText, s("x\0y"), 10, 14, Some(Eof))
        );
        assert_eq!(
            nul_text(r"<!DOCTYPE x\0y>z", 0),
            (DocType, s("DOCTYPE x\0y"), 0, 15, Some(Eof))
        );
        assert_eq!(nul_text(r"{a\0b, select, c\0 {d}}", 1), (RawText, s("a\0b"), 1, 5, Some(Eof)));
        assert_eq!(
            nul_text(r"{a\0b, select, c\0 {d}}", 3),
            (ExpansionCaseValue, s("c\0"), 15, 19, Some(Eof))
        );
        // The token after it is read too.
        assert_eq!(lex_icu(r"<!--x\0y-->z").0[3], (Text, vec![s("z")], 11, 12));
        assert_eq!(lex_icu(r"<!DOCTYPE x\0y>z").0[1], (Text, vec![s("z")], 15, 16));
    }

    #[test]
    fn should_peek_a_nul_escape_cut_short_by_the_end_of_the_input_as_eof() {
        use HtmlTokenType::*;
        // `parseInt("0", 16)` is 0 although `\x` wants 2 digits: the cursor peeks EOF there, but cannot move past.
        assert_eq!(lex(r"\x0"), (vec![(Eof, 0, 0)], vec![]));
        assert_eq!(lex(r"a\x0"), (vec![(Text, 0, 1), (Eof, 1, 1)], vec![]));
        assert_eq!(lex(r"<?x\x0"), (vec![(Eof, 6, 6)], vec![eof_error(6)]));
    }
}

// ============================================================================
// DOCTYPE and CDATA Tests
// ============================================================================

mod doctype_and_cdata {
    use super::*;

    #[test]
    fn should_parse_doctypes() {
        // TS: it("should parse doctypes", ...)
        let result = tokenize_and_humanize_parts("<!DOCTYPE html>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::DocType, vec!["DOCTYPE html".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_tokenize_doctype() {
        let result = tokenize("<!DOCTYPE html>");

        let doctype = result.tokens.iter().find(|t| t.token_type == HtmlTokenType::DocType);

        assert!(doctype.is_some(), "Should have DOCTYPE token");
    }

    #[test]
    fn should_report_missing_end_doctype() {
        // TS: it("should report missing end doctype", ...)
        let result = tokenize("<!DOCTYPE html");
        assert!(!result.errors.is_empty(), "Should report an error for missing end doctype");
    }

    #[test]
    fn should_parse_cdata() {
        // TS: it("should parse CDATA", ...)
        // Note: Line endings are normalized per HTML5 spec
        let result = tokenize_and_humanize_parts("<![CDATA[t\ne\rs\r\nt]]>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::CdataStart, vec![]),
                (HtmlTokenType::RawText, vec!["t\ne\ns\nt".to_string()]),
                (HtmlTokenType::CdataEnd, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_tokenize_cdata() {
        let result = tokenize("<![CDATA[some data]]>");

        // Angular produces CdataStart + RawText + CdataEnd
        let has_cdata_start =
            result.tokens.iter().any(|t| t.token_type == HtmlTokenType::CdataStart);
        let raw_text = result.tokens.iter().find(|t| t.token_type == HtmlTokenType::RawText);

        assert!(has_cdata_start, "Should have CdataStart token");
        assert!(raw_text.is_some(), "Should have RawText token");
        assert!(raw_text.unwrap().value().contains("some data"));
    }

    #[test]
    fn should_tokenize_cdata_with_special_chars() {
        let result = tokenize("<![CDATA[<>&\"']]>");

        let raw_text = result.tokens.iter().find(|t| t.token_type == HtmlTokenType::RawText);

        assert!(raw_text.is_some());
        let value = raw_text.unwrap().value();
        assert!(value.contains('<') && value.contains('>') && value.contains('&'));
    }

    #[test]
    fn should_report_missing_end_cdata() {
        // TS: it("should report missing end cdata", ...)
        let result = tokenize("<![CDATA[");
        assert!(!result.errors.is_empty(), "Should report an error for missing end CDATA");
    }
}

// ============================================================================
// Position/Span Tests
// ============================================================================

mod positions {
    use super::*;

    #[test]
    fn should_track_token_start_position() {
        let result = tokenize("<div>");

        let tag = result.tokens.iter().find(|t| t.token_type == HtmlTokenType::TagOpenStart);

        assert!(tag.is_some());
        assert_eq!(tag.unwrap().start, 0);
    }

    #[test]
    fn should_track_token_end_position() {
        let result = tokenize("<div>");

        // EOF should be at end of input
        let eof = result.tokens.iter().find(|t| t.token_type == HtmlTokenType::Eof);

        assert!(eof.is_some());
        assert_eq!(eof.unwrap().start, 5);
    }

    #[test]
    fn should_track_text_position() {
        let result = tokenize("<div>text</div>");

        let text = result.tokens.iter().find(|t| t.token_type == HtmlTokenType::Text);

        assert!(text.is_some());
        assert_eq!(text.unwrap().start, 5);
        assert_eq!(text.unwrap().end, 9);
    }

    #[test]
    fn should_track_attribute_position() {
        let result = tokenize(r#"<div id="foo">"#);

        let attr_names: Vec<_> =
            result.tokens.iter().filter(|t| t.token_type == HtmlTokenType::AttrName).collect();

        // Should have the "id" attribute
        assert!(!attr_names.is_empty());
        let id_attr = attr_names.iter().find(|t| t.name() == "id");
        assert!(id_attr.is_some());
    }
}

// ============================================================================
// Edge Cases and Error Handling
// ============================================================================

mod edge_cases {
    use super::*;

    /// Tokenizes and returns humanized parts, checking that there are no errors.
    fn humanize_parts_without_errors(input: &str, icu: bool) -> Vec<(HtmlTokenType, Vec<String>)> {
        let result = HtmlLexer::new(input).with_expansion_forms(icu).tokenize();
        assert!(result.errors.is_empty(), "{input:?}: {:?}", result.errors);
        result.tokens.into_iter().map(|t| (t.token_type, t.parts)).collect()
    }

    #[test]
    fn should_stop_at_a_nul_in_text_and_interpolation() {
        // Angular's cursor peeks a NUL as `$EOF`, which ends text and interpolations.
        assert_eq!(
            humanize_parts_without_errors("<b>a</b>\0<i>{{ b }}</i>", false),
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "b".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["a".to_string()]),
                (HtmlTokenType::TagClose, vec![String::new(), "b".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
        assert_eq!(
            humanize_parts_without_errors("{{ a\0 }}", false),
            vec![
                (HtmlTokenType::Text, vec![String::new()]),
                (HtmlTokenType::Interpolation, vec!["{{".to_string(), " a".to_string()]),
                (HtmlTokenType::Text, vec![String::new()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_read_a_nul_in_comments_and_cdata() {
        // These read to their closing marker, so a NUL is just text in them.
        assert_eq!(
            humanize_parts_without_errors("<!--a\0b-->c", false),
            vec![
                (HtmlTokenType::CommentStart, vec![]),
                (HtmlTokenType::RawText, vec!["a\0b".to_string()]),
                (HtmlTokenType::CommentEnd, vec![]),
                (HtmlTokenType::Text, vec!["c".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
        assert_eq!(
            humanize_parts_without_errors("<![CDATA[a\0b]]>c", false),
            vec![
                (HtmlTokenType::CdataStart, vec![]),
                (HtmlTokenType::RawText, vec!["a\0b".to_string()]),
                (HtmlTokenType::CdataEnd, vec![]),
                (HtmlTokenType::Text, vec!["c".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_read_a_nul_in_raw_text() {
        assert_eq!(
            humanize_parts_without_errors("<textarea>a\0b</textarea>c", false),
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "textarea".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::EscapableRawText, vec!["a\0b".to_string()]),
                (HtmlTokenType::TagClose, vec![String::new(), "textarea".to_string()]),
                (HtmlTokenType::Text, vec!["c".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_read_a_nul_in_a_quoted_attribute_value() {
        assert_eq!(
            humanize_parts_without_errors("<div a=\"x\0y\">z</div>", false),
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "div".to_string()]),
                (HtmlTokenType::AttrName, vec![String::new(), "a".to_string()]),
                (HtmlTokenType::AttrQuote, vec!["\"".to_string()]),
                (HtmlTokenType::AttrValueText, vec!["x\0y".to_string()]),
                (HtmlTokenType::AttrQuote, vec!["\"".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["z".to_string()]),
                (HtmlTokenType::TagClose, vec![String::new(), "div".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_stop_a_block_parameter_at_a_nul_outside_quotes() {
        assert_eq!(
            humanize_parts_without_errors("@if (a\0) {x}", false),
            vec![
                (HtmlTokenType::IncompleteBlockOpen, vec!["if".to_string()]),
                (HtmlTokenType::BlockParameter, vec!["a".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
        assert_eq!(
            humanize_parts_without_errors("@if (\"a\0b\") {x}", false),
            vec![
                (HtmlTokenType::BlockOpenStart, vec!["if".to_string()]),
                (HtmlTokenType::BlockParameter, vec!["\"a\0b\"".to_string()]),
                (HtmlTokenType::BlockOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["x".to_string()]),
                (HtmlTokenType::BlockClose, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_read_a_nul_in_an_expansion_form_value() {
        assert_eq!(
            humanize_parts_without_errors("{a\0, select, x {b}}", true),
            vec![
                (HtmlTokenType::ExpansionFormStart, vec![]),
                (HtmlTokenType::RawText, vec!["a\0".to_string()]),
                (HtmlTokenType::RawText, vec!["select".to_string()]),
                (HtmlTokenType::ExpansionCaseValue, vec!["x".to_string()]),
                (HtmlTokenType::ExpansionCaseExpStart, vec![]),
                (HtmlTokenType::Text, vec!["b".to_string()]),
                (HtmlTokenType::ExpansionCaseExpEnd, vec![]),
                (HtmlTokenType::ExpansionFormEnd, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_read_the_character_after_a_comment_start_in_an_interpolation() {
        // Angular reads one more character after `//` before it checks for `}}` or a NUL again.
        assert_eq!(
            humanize_parts_without_errors("{{ a //}}b", false),
            vec![
                (HtmlTokenType::Text, vec![String::new()]),
                (HtmlTokenType::Interpolation, vec!["{{".to_string(), " a //}}b".to_string()]),
                (HtmlTokenType::Text, vec![String::new()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
        assert_eq!(
            humanize_parts_without_errors("{{ a //\0 }}b", false),
            vec![
                (HtmlTokenType::Text, vec![String::new()]),
                (
                    HtmlTokenType::Interpolation,
                    vec!["{{".to_string(), " a //\0 ".to_string(), "}}".to_string()]
                ),
                (HtmlTokenType::Text, vec!["b".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_handle_empty_input() {
        let result = tokenize("");

        let types: Vec<_> = result.tokens.iter().map(|t| t.token_type).collect();

        assert_eq!(types, vec![HtmlTokenType::Eof]);
    }

    #[test]
    fn should_handle_only_whitespace() {
        let result = tokenize("   \n\t  ");

        // Should produce text and EOF
        let types: Vec<_> = result.tokens.iter().map(|t| t.token_type).collect();

        assert!(types.contains(&HtmlTokenType::Eof));
    }

    #[test]
    fn should_handle_unclosed_tag() {
        let result = tokenize("<div");

        // Should still produce some tokens and not panic
        assert!(!result.tokens.is_empty());
    }

    #[test]
    fn should_handle_unclosed_comment() {
        let result = tokenize("<!-- unclosed");

        // Should produce tokens and/or errors
        assert!(!result.tokens.is_empty());
    }

    #[test]
    fn should_handle_special_characters_in_text() {
        let result = tokenize("a < b && c > d");

        // Should handle the text with comparison-like chars
        assert!(!result.tokens.is_empty());
    }

    #[test]
    fn should_handle_adjacent_interpolations() {
        let result = tokenize("{{a}}{{b}}");

        // Should not produce errors
        assert!(result.errors.is_empty() || result.tokens.len() > 1);
    }

    #[test]
    fn should_handle_empty_attribute_value() {
        let result = tokenize(r#"<div foo=""></div>"#);

        // Empty attribute value - we have quotes but no text inside
        let quote_count =
            result.tokens.iter().filter(|t| t.token_type == HtmlTokenType::AttrQuote).count();

        // Should have 2 quotes for the empty value
        assert_eq!(quote_count, 2, "Should have 2 quote tokens for empty value");
    }

    #[test]
    fn should_handle_newlines_in_tags() {
        let result = tokenize("<div\n  foo='bar'\n></div>");

        let has_tag = result.tokens.iter().any(|t| t.token_type == HtmlTokenType::TagOpenStart);
        let has_attr = result.tokens.iter().any(|t| t.token_type == HtmlTokenType::AttrName);

        assert!(has_tag);
        assert!(has_attr);
    }

    #[test]
    fn should_handle_curly_braces_in_attributes() {
        let result = tokenize(r#"<div attr="{ foo: 1 }"></div>"#);

        let attr_value =
            result.tokens.iter().find(|t| t.token_type == HtmlTokenType::AttrValueText);

        assert!(attr_value.is_some());
        assert!(attr_value.unwrap().value().contains('{'));
    }
}

// ============================================================================
// Complex Templates
// ============================================================================

mod complex_templates {
    use super::*;

    #[test]
    fn should_tokenize_form_template() {
        let template = r#"<form (submit)="onSubmit()">
            <input type="text" [(ngModel)]="name">
            <button type="submit">Submit</button>
        </form>"#;

        let result = tokenize(template);

        // Should have form, input, button tags
        let tag_opens: Vec<_> =
            result.tokens.iter().filter(|t| t.token_type == HtmlTokenType::TagOpenStart).collect();

        assert!(tag_opens.len() >= 3);
    }

    #[test]
    fn should_tokenize_control_flow_template() {
        let template = r"@if (items.length > 0) {
            @for (item of items; track item.id) {
                <div>{{item.name}}</div>
            } @empty {
                <p>No items</p>
            }
        } @else {
            <p>Nothing to show</p>
        }";

        let result = tokenize(template);

        let block_starts: Vec<_> = result
            .tokens
            .iter()
            .filter(|t| t.token_type == HtmlTokenType::BlockOpenStart)
            .map(oxc_angular_compiler::parser::html::HtmlToken::value)
            .collect();

        assert!(block_starts.contains(&"if"));
        assert!(block_starts.contains(&"for"));
        assert!(block_starts.contains(&"else"));
        assert!(block_starts.contains(&"empty"));
    }

    #[test]
    fn should_tokenize_defer_template() {
        let template = r"@defer (on viewport; when isReady) {
            <heavy-component />
        } @loading (minimum 500ms) {
            <div>Loading...</div>
        } @error {
            <div>Error!</div>
        }";

        let result = tokenize(template);

        let block_starts: Vec<_> = result
            .tokens
            .iter()
            .filter(|t| t.token_type == HtmlTokenType::BlockOpenStart)
            .map(oxc_angular_compiler::parser::html::HtmlToken::value)
            .collect();

        assert!(block_starts.contains(&"defer"));
        assert!(block_starts.contains(&"loading"));
        assert!(block_starts.contains(&"error"));
    }

    #[test]
    fn should_tokenize_mixed_content() {
        let template = r#"<div class="container">
            @let greeting = 'Hello';
            <h1>{{greeting}} World</h1>
            <!-- A comment -->
            @if (showDetails) {
                <p [innerHTML]="details"></p>
            }
        </div>"#;

        let result = tokenize(template);

        // Verify we have all expected token types
        let types: Vec<_> = result.tokens.iter().map(|t| t.token_type).collect();

        assert!(types.contains(&HtmlTokenType::TagOpenStart));
        assert!(types.contains(&HtmlTokenType::LetStart));
        assert!(types.contains(&HtmlTokenType::CommentStart));
        assert!(types.contains(&HtmlTokenType::BlockOpenStart));
    }
}

// ============================================================================
// Line/Column Number Tests
// ============================================================================
//
// Ported from Angular's lexer_spec.ts describe("line/column numbers")

mod line_column_numbers {
    use super::*;

    /// Helper to tokenize and return line:column for each token
    fn tokenize_and_humanize_line_column(input: &str) -> Vec<(HtmlTokenType, String)> {
        let result = tokenize(input);
        let chars: Vec<char> = input.chars().collect();
        result
            .tokens
            .iter()
            .map(|t| {
                // Get line:column from source span
                // Note: This requires the token to track source position
                // For now, we'll use start offset and compute line:col
                let mut line = 0u32;
                let mut col = 0u32;
                let mut i = 0;
                while i < t.start as usize && i < chars.len() {
                    let ch = chars[i];
                    if ch == '\n' {
                        line += 1;
                        col = 0;
                        i += 1;
                    } else if ch == '\r' {
                        // Check if CRLF
                        if i + 1 < chars.len() && chars[i + 1] == '\n' {
                            // CRLF - treat as single newline, skip both
                            line += 1;
                            col = 0;
                            i += 2;
                        } else {
                            // Standalone CR - ignore for position tracking
                            // (Angular normalizes CR to LF but doesn't count it for column)
                            i += 1;
                        }
                    } else {
                        col += 1;
                        i += 1;
                    }
                }
                (t.token_type, format!("{line}:{col}"))
            })
            .collect()
    }

    #[test]
    fn should_work_without_newlines() {
        // TS: expect(tokenizeAndHumanizeLineColumn("<t>a</t>")).toEqual([...])
        let result = tokenize_and_humanize_line_column("<t>a</t>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, "0:0".to_string()),
                (HtmlTokenType::TagOpenEnd, "0:2".to_string()),
                (HtmlTokenType::Text, "0:3".to_string()),
                (HtmlTokenType::TagClose, "0:4".to_string()),
                (HtmlTokenType::Eof, "0:8".to_string()),
            ]
        );
    }

    #[test]
    fn should_work_with_one_newline() {
        // TS: expect(tokenizeAndHumanizeLineColumn("<t>\na</t>")).toEqual([...])
        let result = tokenize_and_humanize_line_column("<t>\na</t>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, "0:0".to_string()),
                (HtmlTokenType::TagOpenEnd, "0:2".to_string()),
                (HtmlTokenType::Text, "0:3".to_string()),
                (HtmlTokenType::TagClose, "1:1".to_string()),
                (HtmlTokenType::Eof, "1:5".to_string()),
            ]
        );
    }

    #[test]
    fn should_work_with_multiple_newlines() {
        // TS: expect(tokenizeAndHumanizeLineColumn("<t\n>\na</t>")).toEqual([...])
        let result = tokenize_and_humanize_line_column("<t\n>\na</t>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, "0:0".to_string()),
                (HtmlTokenType::TagOpenEnd, "1:0".to_string()),
                (HtmlTokenType::Text, "1:1".to_string()),
                (HtmlTokenType::TagClose, "2:1".to_string()),
                (HtmlTokenType::Eof, "2:5".to_string()),
            ]
        );
    }

    #[test]
    fn should_work_with_cr_and_lf() {
        // TS: expect(tokenizeAndHumanizeLineColumn("<t\n>\r\na\r</t>")).toEqual([...])
        let result = tokenize_and_humanize_line_column("<t\n>\r\na\r</t>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, "0:0".to_string()),
                (HtmlTokenType::TagOpenEnd, "1:0".to_string()),
                (HtmlTokenType::Text, "1:1".to_string()),
                (HtmlTokenType::TagClose, "2:1".to_string()),
                (HtmlTokenType::Eof, "2:5".to_string()),
            ]
        );
    }
}

// ============================================================================
// Component Tags Tests (Selectorless)
// ============================================================================
//
// Ported from Angular's lexer_spec.ts describe("component tags")
// NOTE: These tests require selectorlessEnabled option which may not be implemented yet.

mod component_tags {
    use super::*;

    #[test]
    fn should_parse_a_basic_component_tag() {
        // TS: tokenizeAndHumanizeParts("<MyComp>hello</MyComp>", {selectorlessEnabled: true})
        let result = tokenize_selectorless_and_humanize_parts("<MyComp>hello</MyComp>");
        assert_eq!(
            result,
            vec![
                (
                    HtmlTokenType::ComponentOpenStart,
                    vec!["MyComp".to_string(), String::new(), String::new()]
                ),
                (HtmlTokenType::ComponentOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["hello".to_string()]),
                (
                    HtmlTokenType::ComponentClose,
                    vec!["MyComp".to_string(), String::new(), String::new()]
                ),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_a_component_tag_with_a_tag_name() {
        // TS: tokenizeAndHumanizeParts("<MyComp:button>hello</MyComp:button>", options)
        let result =
            tokenize_selectorless_and_humanize_parts("<MyComp:button>hello</MyComp:button>");
        assert_eq!(
            result,
            vec![
                (
                    HtmlTokenType::ComponentOpenStart,
                    vec!["MyComp".to_string(), String::new(), "button".to_string()]
                ),
                (HtmlTokenType::ComponentOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["hello".to_string()]),
                (
                    HtmlTokenType::ComponentClose,
                    vec!["MyComp".to_string(), String::new(), "button".to_string()]
                ),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_a_component_tag_with_a_tag_name_and_namespace() {
        // TS: tokenizeAndHumanizeParts("<MyComp:svg:title>hello</MyComp:svg:title>", options)
        let result =
            tokenize_selectorless_and_humanize_parts("<MyComp:svg:title>hello</MyComp:svg:title>");
        assert_eq!(
            result,
            vec![
                (
                    HtmlTokenType::ComponentOpenStart,
                    vec!["MyComp".to_string(), "svg".to_string(), "title".to_string()]
                ),
                (HtmlTokenType::ComponentOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["hello".to_string()]),
                (
                    HtmlTokenType::ComponentClose,
                    vec!["MyComp".to_string(), "svg".to_string(), "title".to_string()]
                ),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_a_self_closing_component_tag() {
        // TS: tokenizeAndHumanizeParts("<MyComp/>", options)
        let result = tokenize_selectorless_and_humanize_parts("<MyComp/>");
        assert_eq!(
            result,
            vec![
                (
                    HtmlTokenType::ComponentOpenStart,
                    vec!["MyComp".to_string(), String::new(), String::new()]
                ),
                (HtmlTokenType::ComponentOpenEndVoid, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }
}

// ============================================================================
// Selectorless Directives Tests
// ============================================================================
//
// Ported from Angular's lexer_spec.ts describe("selectorless directives")
// NOTE: These tests require selectorlessEnabled option which may not be implemented yet.

mod selectorless_directives {
    use super::*;

    #[test]
    fn should_parse_a_basic_directive() {
        // TS: tokenizeAndHumanizeParts("<div @MyDir></div>", {selectorlessEnabled: true})
        let result = tokenize_selectorless_and_humanize_parts("<div @MyDir></div>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "div".to_string()]),
                (HtmlTokenType::DirectiveName, vec!["MyDir".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::TagClose, vec![String::new(), "div".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_a_directive_with_parentheses_but_no_attributes() {
        // TS: tokenizeAndHumanizeParts("<div @MyDir()></div>", options)
        let result = tokenize_selectorless_and_humanize_parts("<div @MyDir()></div>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "div".to_string()]),
                (HtmlTokenType::DirectiveName, vec!["MyDir".to_string()]),
                (HtmlTokenType::DirectiveOpen, vec![]),
                (HtmlTokenType::DirectiveClose, vec![]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::TagClose, vec![String::new(), "div".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_a_directive_with_a_single_attribute_without_a_value() {
        // TS: tokenizeAndHumanizeParts("<div @MyDir(foo)></div>", options)
        let result = tokenize_selectorless_and_humanize_parts("<div @MyDir(foo)></div>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "div".to_string()]),
                (HtmlTokenType::DirectiveName, vec!["MyDir".to_string()]),
                (HtmlTokenType::DirectiveOpen, vec![]),
                (HtmlTokenType::AttrName, vec![String::new(), "foo".to_string()]),
                (HtmlTokenType::DirectiveClose, vec![]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::TagClose, vec![String::new(), "div".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_not_pick_up_selectorless_like_text_inside_a_tag() {
        // TS: tokenizeAndHumanizeParts("<div>@MyDir()</div>", options)
        let result = tokenize_selectorless_and_humanize_parts("<div>@MyDir()</div>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "div".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["@MyDir()".to_string()]),
                (HtmlTokenType::TagClose, vec![String::new(), "div".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_not_pick_up_selectorless_like_text_inside_an_attribute() {
        // TS: tokenizeAndHumanizeParts('<div hello="@MyDir"></div>', options)
        let result = tokenize_selectorless_and_humanize_parts(r#"<div hello="@MyDir"></div>"#);
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "div".to_string()]),
                (HtmlTokenType::AttrName, vec![String::new(), "hello".to_string()]),
                (HtmlTokenType::AttrQuote, vec!["\"".to_string()]),
                (HtmlTokenType::AttrValueText, vec!["@MyDir".to_string()]),
                (HtmlTokenType::AttrQuote, vec!["\"".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::TagClose, vec![String::new(), "div".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }
}

// ============================================================================
// Expansion Forms Tests
// ============================================================================
//
// Ported from Angular's lexer_spec.ts describe("expansion forms")
// NOTE: These tests require tokenizeExpansionForms option which may not be implemented yet.

mod expansion_forms {
    use super::*;

    #[test]
    fn should_parse_an_expansion_form() {
        // TS: tokenizeAndHumanizeParts("{one.two, three, =4 {four} =5 {five} foo {bar} }",
        //                              {tokenizeExpansionForms: true})
        let result = tokenize_expansion_and_humanize_parts(
            "{one.two, three, =4 {four} =5 {five} foo {bar} }",
        );
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::ExpansionFormStart, vec![]),
                (HtmlTokenType::RawText, vec!["one.two".to_string()]),
                (HtmlTokenType::RawText, vec!["three".to_string()]),
                (HtmlTokenType::ExpansionCaseValue, vec!["=4".to_string()]),
                (HtmlTokenType::ExpansionCaseExpStart, vec![]),
                (HtmlTokenType::Text, vec!["four".to_string()]),
                (HtmlTokenType::ExpansionCaseExpEnd, vec![]),
                (HtmlTokenType::ExpansionCaseValue, vec!["=5".to_string()]),
                (HtmlTokenType::ExpansionCaseExpStart, vec![]),
                (HtmlTokenType::Text, vec!["five".to_string()]),
                (HtmlTokenType::ExpansionCaseExpEnd, vec![]),
                (HtmlTokenType::ExpansionCaseValue, vec!["foo".to_string()]),
                (HtmlTokenType::ExpansionCaseExpStart, vec![]),
                (HtmlTokenType::Text, vec!["bar".to_string()]),
                (HtmlTokenType::ExpansionCaseExpEnd, vec![]),
                (HtmlTokenType::ExpansionFormEnd, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_an_expansion_form_with_text_elements_surrounding_it() {
        // TS: tokenizeAndHumanizeParts("before{one.two, three, =4 {four}}after",
        //                              {tokenizeExpansionForms: true})
        let result =
            tokenize_expansion_and_humanize_parts("before{one.two, three, =4 {four}}after");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::Text, vec!["before".to_string()]),
                (HtmlTokenType::ExpansionFormStart, vec![]),
                (HtmlTokenType::RawText, vec!["one.two".to_string()]),
                (HtmlTokenType::RawText, vec!["three".to_string()]),
                (HtmlTokenType::ExpansionCaseValue, vec!["=4".to_string()]),
                (HtmlTokenType::ExpansionCaseExpStart, vec![]),
                (HtmlTokenType::Text, vec!["four".to_string()]),
                (HtmlTokenType::ExpansionCaseExpEnd, vec![]),
                (HtmlTokenType::ExpansionFormEnd, vec![]),
                (HtmlTokenType::Text, vec!["after".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_an_expansion_form_as_a_tag_single_child() {
        // TS: tokenizeAndHumanizeParts("<div><span>{a, b, =4 {c}}</span></div>",
        //                              {tokenizeExpansionForms: true})
        let result =
            tokenize_expansion_and_humanize_parts("<div><span>{a, b, =4 {c}}</span></div>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "div".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::TagOpenStart, vec![String::new(), "span".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::ExpansionFormStart, vec![]),
                (HtmlTokenType::RawText, vec!["a".to_string()]),
                (HtmlTokenType::RawText, vec!["b".to_string()]),
                (HtmlTokenType::ExpansionCaseValue, vec!["=4".to_string()]),
                (HtmlTokenType::ExpansionCaseExpStart, vec![]),
                (HtmlTokenType::Text, vec!["c".to_string()]),
                (HtmlTokenType::ExpansionCaseExpEnd, vec![]),
                (HtmlTokenType::ExpansionFormEnd, vec![]),
                (HtmlTokenType::TagClose, vec![String::new(), "span".to_string()]),
                (HtmlTokenType::TagClose, vec![String::new(), "div".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_an_expansion_forms_with_elements_in_it() {
        // TS: tokenizeAndHumanizeParts("{one.two, three, =4 {four <b>a</b>}}",
        //                              {tokenizeExpansionForms: true})
        let result = tokenize_expansion_and_humanize_parts("{one.two, three, =4 {four <b>a</b>}}");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::ExpansionFormStart, vec![]),
                (HtmlTokenType::RawText, vec!["one.two".to_string()]),
                (HtmlTokenType::RawText, vec!["three".to_string()]),
                (HtmlTokenType::ExpansionCaseValue, vec!["=4".to_string()]),
                (HtmlTokenType::ExpansionCaseExpStart, vec![]),
                (HtmlTokenType::Text, vec!["four ".to_string()]),
                (HtmlTokenType::TagOpenStart, vec![String::new(), "b".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["a".to_string()]),
                (HtmlTokenType::TagClose, vec![String::new(), "b".to_string()]),
                (HtmlTokenType::ExpansionCaseExpEnd, vec![]),
                (HtmlTokenType::ExpansionFormEnd, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_nested_expansion_forms() {
        // TS: tokenizeAndHumanizeParts("{one.two, three, =4 { {xx, yy, =x {one}} }}",
        //                              {tokenizeExpansionForms: true})
        let result =
            tokenize_expansion_and_humanize_parts("{one.two, three, =4 { {xx, yy, =x {one}} }}");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::ExpansionFormStart, vec![]),
                (HtmlTokenType::RawText, vec!["one.two".to_string()]),
                (HtmlTokenType::RawText, vec!["three".to_string()]),
                (HtmlTokenType::ExpansionCaseValue, vec!["=4".to_string()]),
                (HtmlTokenType::ExpansionCaseExpStart, vec![]),
                (HtmlTokenType::ExpansionFormStart, vec![]),
                (HtmlTokenType::RawText, vec!["xx".to_string()]),
                (HtmlTokenType::RawText, vec!["yy".to_string()]),
                (HtmlTokenType::ExpansionCaseValue, vec!["=x".to_string()]),
                (HtmlTokenType::ExpansionCaseExpStart, vec![]),
                (HtmlTokenType::Text, vec!["one".to_string()]),
                (HtmlTokenType::ExpansionCaseExpEnd, vec![]),
                (HtmlTokenType::ExpansionFormEnd, vec![]),
                (HtmlTokenType::Text, vec![" ".to_string()]),
                (HtmlTokenType::ExpansionCaseExpEnd, vec![]),
                (HtmlTokenType::ExpansionFormEnd, vec![]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_trim_a_case_value_like_javascript() {
        // `String.prototype.trim` keeps U+0085. Expected values are from Angular 22.3.0.
        let case_value = |input: &str, escaped| {
            let result = HtmlLexer::new(input)
                .with_escaped_string(escaped)
                .with_expansion_forms(true)
                .tokenize();
            result
                .tokens
                .into_iter()
                .find(|t| t.token_type == HtmlTokenType::ExpansionCaseValue)
                .map(|t| (t.parts, t.start, t.end))
        };
        assert_eq!(
            case_value("{a, select, b\u{85} {c}}", false),
            Some((vec!["b\u{85}".to_string()], 12, 16))
        );
        assert_eq!(
            case_value(r"{a, select, b\x85 {c}}", true),
            Some((vec!["b\u{85}".to_string()], 12, 18))
        );
    }
}

// ============================================================================
// Entities Tests (5+ digit codes)
// ============================================================================
//
// Ported from Angular's lexer_spec.ts additional entity tests

mod entities_extended {
    use super::*;

    #[test]
    fn should_drop_the_characters_of_a_bad_entity_in_text() {
        // Angular's `_consumeEntity` throws out of the text: the characters it read are lost, and lexing goes on
        // where its cursor stopped. Expected values are from Angular 22.3.0.
        let unparsable = |entity: &str, kind: &str, offset| {
            let msg = format!(
                "Unable to parse entity \"{entity}\" - {kind} character reference entities must end with \";\""
            );
            vec![(msg, offset)]
        };
        let unknown = |entity: &str, offset| {
            let msg = format!(
                "Unknown entity \"{entity}\" - use the \"&#<decimal>;\" or  \"&#x<hex>;\" syntax"
            );
            vec![(msg, offset)]
        };
        assert_eq!(
            lex("&#x4q;z", false),
            (vec![text(";z", 0, 7), eof(7)], unparsable("&#x4q", "hexadecimal", 5))
        );
        assert_eq!(
            lex("a&#65z", false),
            (vec![text("a", 0, 1), eof(6)], unparsable("&#65z", "decimal", 6))
        );
        assert_eq!(lex("a&#;b", false), (vec![text("ab", 0, 5), eof(5)], unknown("&#;", 4)));
        assert_eq!(lex("a&foo;b", false), (vec![text("ab", 0, 7), eof(7)], unknown("foo", 1)));
        let eof_error = vec![("Unexpected character \"EOF\"".to_string(), 5)];
        assert_eq!(lex("a&#65", false), (vec![text("a", 0, 1), eof(5)], eof_error));
        // In an escaped string, the cursor moves past a NUL before it throws, and the message has the characters it
        // read.
        assert_eq!(
            lex(r"&#x4\x00;z", true),
            (vec![text(";z", 0, 10), eof(10)], unparsable("&#x4\0", "hexadecimal", 8))
        );
        assert_eq!(
            lex("&#x4\\\n\\x41;z", true),
            (vec![text("x41;z", 0, 12), eof(12)], unparsable("&#x4\\", "hexadecimal", 7))
        );
    }

    #[test]
    fn should_stop_an_entity_at_a_bad_escape_in_it() {
        // Angular's cursor throws out of `_consumeEntity` when it moves onto a bad escape: the entity is lost, and its
        // tokenizer reads the escape as a `\` of text. Expected values are from Angular 22.3.0 (with UTF-8 offsets).
        use HtmlTokenType::*;
        let invalid = |offset| vec![("Invalid hexadecimal escape sequence".to_string(), offset)];
        assert_eq!(lex(r"&#\xz;", true), (vec![text("\\", 0, 6), eof(6)], invalid(4)));
        assert_eq!(lex(r"&#1\xz;", true), (vec![text("\\", 0, 7), eof(7)], invalid(5)));
        assert_eq!(lex(r"&#x\xé;", true), (vec![text("\\", 0, 8), eof(8)], invalid(5)));
        assert_eq!(lex(r"&#4\ué00;", true), (vec![text("\\", 0, 10), eof(10)], invalid(5)));
        assert_eq!(lex(r"a&#\xz;b", true), (vec![text("a\\b", 0, 8), eof(8)], invalid(5)));
        assert_eq!(lex(r"&\xzz;", true), (vec![text("\\;", 0, 6), eof(6)], invalid(3)));
        // In an attribute value, the tag is left as it is and lexing goes on as text.
        let parts = |parts: &[&str]| parts.iter().map(ToString::to_string).collect::<Vec<_>>();
        assert_eq!(
            lex(r#"<a b="&#\xz;">"#, true),
            (
                vec![
                    (TagOpenStart, parts(&["", "a"]), 0, 2),
                    (AttrName, parts(&["", "b"]), 3, 4),
                    (AttrQuote, parts(&["\""]), 5, 6),
                    (AttrValueText, parts(&[""]), 6, 6),
                    text("\\\">", 8, 14),
                    eof(14),
                ],
                invalid(10)
            )
        );
        // An escape the end of the input cuts short: the cursor cannot move past it.
        let eof_error = vec![("Unexpected character \"EOF\"".to_string(), 6)];
        assert_eq!(lex(r"&#1\x4", true), (vec![text("", 0, 0), eof(6)], eof_error));
    }

    #[test]
    fn should_parse_entities_with_more_than_4_hex_digits() {
        // TS: it("should parse entities with more than 4 hex digits", ...)
        // &#x1f600; is 😀 emoji (5 hex digits)
        // Note: Empty TEXT tokens are emitted around entities for Angular compatibility
        let result = tokenize_and_humanize_parts("&#x1f600;");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::Text, vec![String::new()]),
                (
                    HtmlTokenType::EncodedEntity,
                    vec!["\u{1f600}".to_string(), "&#x1f600;".to_string()]
                ),
                (HtmlTokenType::Text, vec![String::new()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_entities_with_more_than_4_decimal_digits() {
        // TS: it("should parse entities with more than 4 decimal digits", ...)
        // &#128512; is 😀 emoji (6 decimal digits)
        // Note: Empty TEXT tokens are emitted around entities for Angular compatibility
        let result = tokenize_and_humanize_parts("&#128512;");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::Text, vec![String::new()]),
                (
                    HtmlTokenType::EncodedEntity,
                    vec!["\u{1f600}".to_string(), "&#128512;".to_string()]
                ),
                (HtmlTokenType::Text, vec![String::new()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_end_the_text_of_a_bad_entity_at_an_interpolation_after_it() {
        // Angular starts a text after the entity error, which ends at once at the `{{` and is merged into the text
        // before the entity. Expected values are from Angular 22.3.0.
        use HtmlTokenType::*;
        let hex_error = |entity: &str, offset| {
            (
                format!(
                    "Unable to parse entity \"{entity}\" - hexadecimal character reference entities must end with \";\""
                ),
                offset,
            )
        };
        let after = |text_token, offset: u32| {
            vec![
                text_token,
                token(Interpolation, &["{{", "c", "}}"], offset, offset + 5),
                text("", offset + 5, offset + 5),
                eof(offset + 5),
            ]
        };
        assert_eq!(lex("&#x {{c}}", false), (after(text("", 0, 4), 4), vec![hex_error("&#x ", 4)]));
        assert_eq!(
            lex("a&#x {{c}}", false),
            (after(text("a", 0, 5), 5), vec![hex_error("&#x ", 5)])
        );
        let unknown = (
            "Unknown entity \"&#x;\" - use the \"&#<decimal>;\" or  \"&#x<hex>;\" syntax"
                .to_string(),
            4,
        );
        assert_eq!(lex_escaped("&#x;{{c}}"), (after(text("", 0, 4), 4), vec![unknown]));
    }

    #[test]
    fn should_move_one_utf16_unit_past_a_bad_numeric_entity() {
        // Angular's cursor moves past one UTF-16 unit there: the CR of a CRLF. Expected values are from Angular 22.3.0.
        let error = |entity: &str, kind: &str, offset| {
            (
                format!(
                    "Unable to parse entity \"{entity}\" - {kind} character reference entities must end with \";\""
                ),
                offset,
            )
        };
        for escaped in [false, true] {
            assert_eq!(
                lex("a&#x\r\nb", escaped),
                (vec![text("a\nb", 0, 7), eof(7)], vec![error("&#x\r", "hexadecimal", 5)])
            );
        }
        // Angular splits a character outside the BMP: its text holds the second half, its message the first, at
        // UTF-16 offset 3. No `str` holds half a character: the text keeps the whole one and the message reads the
        // first half as U+FFFD, at the character's start. The span of the text is Angular's.
        assert_eq!(
            lex("&#😀", false),
            (vec![text("😀", 0, 6), eof(6)], vec![error("&#\u{fffd}", "decimal", 2)])
        );
    }
}

// ============================================================================
// Unicode Characters Tests
// ============================================================================
//
// Ported from Angular's lexer_spec.ts "unicode characters" section

mod unicode_characters {
    use super::*;

    #[test]
    fn should_support_unicode_characters() {
        // TS: it("should support unicode characters", ...)
        // İ is a Turkish capital I with dot above (U+0130)
        let result = tokenize("<p>İ</p>");
        let text_token = result.tokens.iter().find(|t| t.token_type == HtmlTokenType::Text);
        assert!(text_token.is_some());
        assert_eq!(text_token.unwrap().value(), "İ");
    }

    #[test]
    fn should_support_emoji_in_text() {
        let result = tokenize("<p>Hello 👋 World</p>");
        let text_token = result.tokens.iter().find(|t| t.token_type == HtmlTokenType::Text);
        assert!(text_token.is_some());
        assert!(text_token.unwrap().value().contains("👋"));
    }

    #[test]
    fn should_support_chinese_characters() {
        let result = tokenize("<p>你好世界</p>");
        let text_token = result.tokens.iter().find(|t| t.token_type == HtmlTokenType::Text);
        assert!(text_token.is_some());
        assert_eq!(text_token.unwrap().value(), "你好世界");
    }

    #[test]
    fn should_support_arabic_characters() {
        let result = tokenize("<p>مرحبا</p>");
        let text_token = result.tokens.iter().find(|t| t.token_type == HtmlTokenType::Text);
        assert!(text_token.is_some());
        assert_eq!(text_token.unwrap().value(), "مرحبا");
    }
}

// ============================================================================
// Raw Text Tests
// ============================================================================
//
// Ported from Angular's lexer_spec.ts "raw text" section
// Raw text is content inside <script> and <style> tags where HTML entities
// are NOT decoded and other tags are ignored.

mod raw_text {
    use super::*;

    // IGNORED: Our lexer doesn't track tag context for raw text handling.
    // Angular's lexer outputs RawText tokens for <script>/<style> content,
    // but our lexer emits Text tokens. The HTML parser handles tag-specific
    // content type semantics at the parsing stage instead.
    #[test]
    fn should_parse_text_in_script() {
        // TS: it("should parse text", ...)
        // Note: \r\n -> \n normalization happens
        let result = tokenize_and_humanize_parts("<script>t\ne\rs\r\nt</script>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "script".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::RawText, vec!["t\ne\ns\nt".to_string()]),
                (HtmlTokenType::TagClose, vec![String::new(), "script".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_not_detect_entities_in_raw_text() {
        // TS: it("should not detect entities", ...)
        let result = tokenize_and_humanize_parts("<script>&amp;</script>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "script".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::RawText, vec!["&amp;".to_string()]),
                (HtmlTokenType::TagClose, vec![String::new(), "script".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_ignore_other_opening_tags_in_raw_text() {
        // TS: it("should ignore other opening tags", ...)
        let result = tokenize_and_humanize_parts("<script>a<div></script>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "script".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::RawText, vec!["a<div>".to_string()]),
                (HtmlTokenType::TagClose, vec![String::new(), "script".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_ignore_other_closing_tags_in_raw_text() {
        // TS: it("should ignore other closing tags", ...)
        let result = tokenize_and_humanize_parts("<script>a</test></script>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "script".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::RawText, vec!["a</test>".to_string()]),
                (HtmlTokenType::TagClose, vec![String::new(), "script".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_text_in_style() {
        // Similar test for style tag
        let result = tokenize_and_humanize_parts("<style>.foo { color: red; }</style>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "style".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::RawText, vec![".foo { color: red; }".to_string()]),
                (HtmlTokenType::TagClose, vec![String::new(), "style".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }
}

// ============================================================================
// Escapable Raw Text Tests
// ============================================================================
//
// Ported from Angular's lexer_spec.ts "escapable raw text" section
// Escapable raw text is content inside <title> and <textarea> tags where
// HTML entities ARE decoded but other tags are ignored.

mod escapable_raw_text {
    use super::*;

    // IGNORED: Our lexer doesn't track tag context for escapable raw text handling.
    // Angular's lexer outputs EscapableRawText tokens for <title>/<textarea> content,
    // but our lexer emits Text tokens. The HTML parser handles tag-specific
    // content type semantics at the parsing stage instead.
    #[test]
    fn should_parse_text_in_title() {
        // TS: it("should parse text", ...)
        let result = tokenize_and_humanize_parts("<title>t\ne\rs\r\nt</title>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "title".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::EscapableRawText, vec!["t\ne\ns\nt".to_string()]),
                (HtmlTokenType::TagClose, vec![String::new(), "title".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_detect_entities_in_escapable_raw_text() {
        // TS: it("should detect entities", ...)
        let result = tokenize_and_humanize_parts("<title>&amp;</title>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "title".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::EscapableRawText, vec![String::new()]),
                (HtmlTokenType::EncodedEntity, vec!["&".to_string(), "&amp;".to_string()]),
                (HtmlTokenType::EscapableRawText, vec![String::new()]),
                (HtmlTokenType::TagClose, vec![String::new(), "title".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_ignore_other_opening_tags_in_escapable_raw_text() {
        // TS: it("should ignore other opening tags", ...)
        let result = tokenize_and_humanize_parts("<title>a<div></title>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "title".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::EscapableRawText, vec!["a<div>".to_string()]),
                (HtmlTokenType::TagClose, vec![String::new(), "title".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_ignore_other_closing_tags_in_escapable_raw_text() {
        // TS: it("should ignore other closing tags", ...)
        let result = tokenize_and_humanize_parts("<title>a</test></title>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "title".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::EscapableRawText, vec!["a</test>".to_string()]),
                (HtmlTokenType::TagClose, vec![String::new(), "title".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_text_in_textarea() {
        // Similar test for textarea tag
        let result = tokenize_and_humanize_parts("<textarea>Some content</textarea>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "textarea".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::EscapableRawText, vec!["Some content".to_string()]),
                (HtmlTokenType::TagClose, vec![String::new(), "textarea".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }
}

// ============================================================================
// Parsable Data Tests
// ============================================================================
//
// Ported from Angular's lexer_spec.ts "parsable data" section
// SVG <title> tags are treated differently from HTML <title> - they contain
// parsable data (normal HTML content).

mod parsable_data {
    use super::*;

    #[test]
    fn should_parse_svg_title_as_parsable_data() {
        // TS: it("should parse an SVG <title> tag", ...)
        let result = tokenize_and_humanize_parts("<svg:title>test</svg:title>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec!["svg".to_string(), "title".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["test".to_string()]),
                (HtmlTokenType::TagClose, vec!["svg".to_string(), "title".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_svg_title_with_children() {
        // TS: it("should parse an SVG <title> tag with children", ...)
        let result = tokenize_and_humanize_parts("<svg:title><f>test</f></svg:title>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec!["svg".to_string(), "title".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::TagOpenStart, vec![String::new(), "f".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::Text, vec!["test".to_string()]),
                (HtmlTokenType::TagClose, vec![String::new(), "f".to_string()]),
                (HtmlTokenType::TagClose, vec!["svg".to_string(), "title".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }
}

// ============================================================================
// Closing Tags Tests
// ============================================================================
//
// Ported from Angular's lexer_spec.ts "closing tags" section

mod closing_tags {
    use super::*;

    #[test]
    fn should_parse_closing_tags_without_prefix() {
        // TS: it("should parse closing tags without prefix", ...)
        let result = tokenize_and_humanize_parts("</test>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagClose, vec![String::new(), "test".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_closing_tags_with_prefix() {
        // TS: it("should parse closing tags with prefix", ...)
        let result = tokenize_and_humanize_parts("</ns1:test>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagClose, vec!["ns1".to_string(), "test".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_allow_whitespace_in_closing_tags() {
        // TS: it("should allow whitespace", ...)
        let result = tokenize_and_humanize_parts("</ test >");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagClose, vec![String::new(), "test".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_report_missing_name_after_close_tag_start() {
        // TS: it("should report missing name after </", ...)
        let result = tokenize("</");
        assert!(!result.errors.is_empty());
    }

    #[test]
    fn should_report_missing_close_tag_end() {
        // TS: it("should report missing >", ...)
        let result = tokenize("</test");
        assert!(!result.errors.is_empty());
    }

    #[test]
    fn should_end_a_closing_tag_name_like_angular() {
        // As Angular's `isNameEnd`, a quote or `=` ends the name too: the missing `>` is an error there, and the rest
        // is text. Expected values are from Angular 22.3.0.
        let unexpected = |ch: &str, offset| (format!("Unexpected character \"{ch}\""), offset);
        assert_eq!(
            lex("</ab=x", false),
            (vec![text("=x", 4, 6), eof(6)], vec![unexpected("=", 4)])
        );
        assert_eq!(
            lex("</a'b>", false),
            (vec![text("'b>", 3, 6), eof(6)], vec![unexpected("'", 3)])
        );
        assert_eq!(
            lex_escaped("</a\\\nb=x"),
            (vec![text("=x", 6, 8), eof(8)], vec![unexpected("=", 6)])
        );
        assert_eq!(
            lex_escaped("</a\\\nb\"x"),
            (vec![text("\"x", 6, 8), eof(8)], vec![unexpected("\"", 6)])
        );
    }

    #[test]
    fn should_drop_a_closing_tag_at_a_bad_escape_in_it() {
        // Angular's cursor throws when it moves onto a bad escape anywhere in the tag. Expected values are from
        // Angular 22.3.0.
        assert_eq!(lex_escaped("</a\\\r\n\\ub>"), (vec![eof(10)], vec![eof_error(10)]));
        assert_eq!(lex_escaped(r"</a \ub>"), (vec![eof(8)], vec![eof_error(8)]));
        assert_eq!(lex_escaped(r"</a\u{b>"), (vec![eof(8)], vec![eof_error(8)]));
        let invalid = ("Invalid hexadecimal escape sequence".to_string(), 6);
        assert_eq!(lex_escaped(r"</a \xzz>b"), (vec![text("\\>b", 4, 10), eof(10)], vec![invalid]));
    }
}

// ============================================================================
// Regular Text Tests
// ============================================================================
//
// Ported from Angular's lexer_spec.ts "regular text" section

mod regular_text {
    use super::*;

    #[test]
    fn should_parse_text() {
        // TS: it("should parse text", ...)
        let result = tokenize_and_humanize_parts("a");
        assert_eq!(
            result,
            vec![(HtmlTokenType::Text, vec!["a".to_string()]), (HtmlTokenType::Eof, vec![]),]
        );
    }

    #[test]
    fn should_handle_cr_lf_in_text() {
        // TS: it("should handle CR & LF in text", ...)
        let result = tokenize_and_humanize_parts("t\ne\rs\r\nt");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::Text, vec!["t\ne\ns\nt".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_parse_text_starting_with_ampersand() {
        // TS: it('should parse text starting with "&"', ...)
        let result = tokenize_and_humanize_parts("a && b &");
        assert_eq!(
            result,
            vec![(HtmlTokenType::Text, vec!["a && b &".to_string()]), (HtmlTokenType::Eof, vec![]),]
        );
    }

    #[test]
    fn should_allow_less_than_in_text_nodes() {
        // TS: it('should allow "<" in text nodes', ...)
        let result = tokenize_and_humanize_parts("< a>");
        assert_eq!(
            result,
            vec![(HtmlTokenType::Text, vec!["< a>".to_string()]), (HtmlTokenType::Eof, vec![]),]
        );
    }

    // IGNORED: Angular's lexer emits empty Text tokens before/after interpolations,
    // but our lexer omits empty text tokens for efficiency. The semantic meaning is the same.
    #[test]
    fn should_be_able_to_escape_opening_brace() {
        // TS: it("should be able to escape {", ...)
        let result = tokenize_and_humanize_parts("{{ \"{\" }}");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::Text, vec![String::new()]),
                (
                    HtmlTokenType::Interpolation,
                    vec!["{{".to_string(), " \"{\" ".to_string(), "}}".to_string()]
                ),
                (HtmlTokenType::Text, vec![String::new()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn should_be_able_to_escape_double_opening_brace() {
        // TS: it("should be able to escape {{", ...)
        let result = tokenize_and_humanize_parts("{{ \"{{\" }}");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::Text, vec![String::new()]),
                (
                    HtmlTokenType::Interpolation,
                    vec!["{{".to_string(), " \"{{\" ".to_string(), "}}".to_string()]
                ),
                (HtmlTokenType::Text, vec![String::new()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    // IGNORED: Our lexer handles quote escaping differently. Angular's lexer captures
    // everything up to EOF on mismatched quotes, but our lexer stops at the first `}}`
    // it finds, regardless of quote context.
    #[test]
    fn should_capture_mismatched_quotes_in_interpolation() {
        // TS: it("should capture everything up to the end of file in the interpolation expression part if there are mismatched quotes", ...)
        let result = tokenize_and_humanize_parts("{{ \"{{a}}' }}");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::Text, vec![String::new()]),
                (HtmlTokenType::Interpolation, vec!["{{".to_string(), " \"{{a}}' }}".to_string()]),
                (HtmlTokenType::Text, vec![String::new()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }
}

// ============================================================================
// Raw-text Closing Tag Tests
// ============================================================================

mod raw_text_close {
    use super::*;

    /// Upstream `_consumeRawTextWithTagClose` matches the close with
    /// `_attemptStrCaseInsensitive(parts[1])`, the local name — `</script>`
    /// closes `<svg:script>`, and the close token keeps the opener's
    /// `[prefix, name]` parts (`_endToken(openToken.parts)`).
    #[test]
    fn raw_text_close_uses_opening_tag_parts() {
        let result = tokenize_and_humanize_parts("<svg:script>let x;</script>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec!["svg".to_string(), "script".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::RawText, vec!["let x;".to_string()]),
                (HtmlTokenType::TagClose, vec!["svg".to_string(), "script".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    #[test]
    fn raw_text_close_is_case_insensitive() {
        let result = tokenize_and_humanize_parts("<STYLE>a</style>");
        assert_eq!(
            result,
            vec![
                (HtmlTokenType::TagOpenStart, vec![String::new(), "STYLE".to_string()]),
                (HtmlTokenType::TagOpenEnd, vec![]),
                (HtmlTokenType::RawText, vec!["a".to_string()]),
                (HtmlTokenType::TagClose, vec![String::new(), "STYLE".to_string()]),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }

    /// The component raw-text close is matched case-insensitively too
    /// (`_consumeRawTextWithTagClose` is shared between elements and
    /// selectorless components).
    #[test]
    fn component_raw_text_close_is_case_insensitive() {
        let result = tokenize_selectorless_and_humanize_parts("<MyComp:style>a</MYCOMP:STYLE>");
        assert_eq!(
            result,
            vec![
                (
                    HtmlTokenType::ComponentOpenStart,
                    vec!["MyComp".to_string(), String::new(), "style".to_string()]
                ),
                (HtmlTokenType::ComponentOpenEnd, vec![]),
                (HtmlTokenType::RawText, vec!["a".to_string()]),
                (
                    HtmlTokenType::ComponentClose,
                    vec!["MyComp".to_string(), String::new(), "style".to_string()]
                ),
                (HtmlTokenType::Eof, vec![]),
            ]
        );
    }
}

// ============================================================================
// Name Ends (Angular's `isNameEnd`)
// ============================================================================

mod name_ends {
    use super::*;

    #[test]
    fn open_tag_names_end_at_a_quote_or_an_equals_sign() {
        // As Angular's `_consumeTagOpenStart` (`isNameEnd`): `=` ends the name, and the attribute after it has an empty
        // name; a quote ends it too, and makes the tag incomplete. Expected values are from Angular 22.3.0.
        use HtmlTokenType::*;
        assert_eq!(
            lex(r"<a=b>", false),
            (
                vec![
                    token(TagOpenStart, &["", "a"], 0, 2),
                    token(AttrName, &["", ""], 2, 2),
                    token(AttrValueText, &["b"], 3, 4),
                    token(TagOpenEnd, &[], 4, 5),
                    eof(5)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex(r#"<a"b>c</a>"#, false),
            (
                vec![
                    token(IncompleteTagOpen, &["", "a"], 0, 2),
                    text("\"b>c", 2, 6),
                    token(TagClose, &["", "a"], 6, 10),
                    eof(10)
                ],
                vec![]
            )
        );
    }

    #[test]
    fn an_attribute_name_may_be_empty_before_an_equals_sign() {
        // As Angular's `_consumeAttributeName`: an `=` where a name starts gives an attribute with an empty name, as in
        // `href=x?a=b`, whose unquoted value ends at the second `=`. Expected values are from Angular 22.3.0.
        use HtmlTokenType::*;
        assert_eq!(
            lex(r"<a href=x?a=b>l</a>", false),
            (
                vec![
                    token(TagOpenStart, &["", "a"], 0, 2),
                    token(AttrName, &["", "href"], 3, 7),
                    token(AttrValueText, &["x?a"], 8, 11),
                    token(AttrName, &["", ""], 11, 11),
                    token(AttrValueText, &["b"], 12, 13),
                    token(TagOpenEnd, &[], 13, 14),
                    text("l", 14, 15),
                    token(TagClose, &["", "a"], 15, 19),
                    eof(19)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex(r"<div a=b=c>", false),
            (
                vec![
                    token(TagOpenStart, &["", "div"], 0, 4),
                    token(AttrName, &["", "a"], 5, 6),
                    token(AttrValueText, &["b"], 7, 8),
                    token(AttrName, &["", ""], 8, 8),
                    token(AttrValueText, &["c"], 9, 10),
                    token(TagOpenEnd, &[], 10, 11),
                    eof(11)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex(r"<div [x]=y=z>", false),
            (
                vec![
                    token(TagOpenStart, &["", "div"], 0, 4),
                    token(AttrName, &["", "[x]"], 5, 8),
                    token(AttrValueText, &["y"], 9, 10),
                    token(AttrName, &["", ""], 10, 10),
                    token(AttrValueText, &["z"], 11, 12),
                    token(TagOpenEnd, &[], 12, 13),
                    eof(13)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex(r#"<div a"b=c>"#, false),
            (
                vec![
                    token(IncompleteTagOpen, &["", "div"], 0, 4),
                    token(AttrName, &["", "a"], 5, 6),
                    text("\"b=c>", 6, 11),
                    eof(11)
                ],
                vec![]
            )
        );
    }

    #[test]
    fn unquoted_values_end_where_angular_ends_them() {
        // As Angular's `_consumeAttributeValue` (`isNameEnd`): a quote, `<` or `=` ends an unquoted value too; an
        // interpolation may be anywhere in it, and stops at a name end too. Expected values are from Angular 22.3.0.
        use HtmlTokenType::*;
        assert_eq!(
            lex(r#"<div class=a"b>"#, false),
            (
                vec![
                    token(IncompleteTagOpen, &["", "div"], 0, 4),
                    token(AttrName, &["", "class"], 5, 10),
                    token(AttrValueText, &["a"], 11, 12),
                    text("\"b>", 12, 15),
                    eof(15)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex(r"<div a=b<c>", false),
            (
                vec![
                    token(IncompleteTagOpen, &["", "div"], 0, 4),
                    token(AttrName, &["", "a"], 5, 6),
                    token(AttrValueText, &["b"], 7, 8),
                    token(TagOpenStart, &["", "c"], 8, 10),
                    token(TagOpenEnd, &[], 10, 11),
                    eof(11)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex(r"<div a=x{{b}}c>", false),
            (
                vec![
                    token(TagOpenStart, &["", "div"], 0, 4),
                    token(AttrName, &["", "a"], 5, 6),
                    token(AttrValueText, &["x"], 7, 8),
                    token(AttrValueInterpolation, &["{{", "b", "}}"], 8, 13),
                    token(AttrValueText, &["c"], 13, 14),
                    token(TagOpenEnd, &[], 14, 15),
                    eof(15)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex(r"<div a={{b c}}>", false),
            (
                vec![
                    token(TagOpenStart, &["", "div"], 0, 4),
                    token(AttrName, &["", "a"], 5, 6),
                    token(AttrValueText, &[""], 7, 7),
                    token(AttrValueInterpolation, &["{{", "b"], 7, 10),
                    token(AttrValueText, &[""], 10, 10),
                    token(AttrName, &["", "c}}"], 11, 14),
                    token(TagOpenEnd, &[], 14, 15),
                    eof(15)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex(r"<div a={{`}}`}}>", false),
            (
                vec![
                    token(TagOpenStart, &["", "div"], 0, 4),
                    token(AttrName, &["", "a"], 5, 6),
                    token(AttrValueText, &[""], 7, 7),
                    token(AttrValueInterpolation, &["{{", "`}}`", "}}"], 7, 15),
                    token(AttrValueText, &[""], 15, 15),
                    token(TagOpenEnd, &[], 15, 16),
                    eof(16)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex(r"<div a={{b\ c}}d>", false),
            (
                vec![
                    token(TagOpenStart, &["", "div"], 0, 4),
                    token(AttrName, &["", "a"], 5, 6),
                    token(AttrValueText, &[""], 7, 7),
                    token(AttrValueInterpolation, &["{{", "b\\ c", "}}"], 7, 15),
                    token(AttrValueText, &["d"], 15, 16),
                    token(TagOpenEnd, &[], 16, 17),
                    eof(17)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex(r"<div a=&amp;x=y>", false),
            (
                vec![
                    token(TagOpenStart, &["", "div"], 0, 4),
                    token(AttrName, &["", "a"], 5, 6),
                    token(AttrValueText, &[""], 7, 7),
                    token(EncodedEntity, &["&", "&amp;"], 7, 12),
                    token(AttrValueText, &["x"], 12, 13),
                    token(AttrName, &["", ""], 13, 13),
                    token(AttrValueText, &["y"], 14, 15),
                    token(TagOpenEnd, &[], 15, 16),
                    eof(16)
                ],
                vec![]
            )
        );
    }

    #[test]
    fn an_empty_unquoted_value_has_its_text_token() {
        // Angular's `_consumeWithInterpolation` ends its text token even when it is empty. Expected values are from
        // Angular 22.3.0.
        use HtmlTokenType::*;
        assert_eq!(
            lex(r"<div a= =b>", false),
            (
                vec![
                    token(TagOpenStart, &["", "div"], 0, 4),
                    token(AttrName, &["", "a"], 5, 6),
                    token(AttrValueText, &[""], 8, 8),
                    token(AttrName, &["", ""], 8, 8),
                    token(AttrValueText, &["b"], 9, 10),
                    token(TagOpenEnd, &[], 10, 11),
                    eof(11)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex(r"<div a=>", false),
            (
                vec![
                    token(TagOpenStart, &["", "div"], 0, 4),
                    token(AttrName, &["", "a"], 5, 6),
                    token(AttrValueText, &[""], 7, 7),
                    token(TagOpenEnd, &[], 7, 8),
                    eof(8)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex(r"<div a=", false),
            (
                vec![
                    token(IncompleteTagOpen, &["", "div"], 0, 4),
                    token(AttrName, &["", "a"], 5, 6),
                    token(AttrValueText, &[""], 7, 7),
                    eof(7)
                ],
                vec![]
            )
        );
    }
}

// ============================================================================
// Namespace Prefixes Without a Name
// ============================================================================

mod prefix_without_name {
    use super::*;

    #[test]
    fn a_prefix_needs_a_name() {
        // Angular's `_consumePrefixAndName` requires a name after `prefix:`. In an open tag, `_consumeTagOpen` emits a
        // text `<` instead; in an end tag, it is an error and the tag is dropped; in an attribute, the tag is incomplete.
        // Expected values are from Angular 22.3.0.
        use HtmlTokenType::*;
        assert_eq!(lex(r"<a:>x", false), (vec![text("<>x", 0, 5), eof(5)], vec![]));
        assert_eq!(lex(r"<a: b>", false), (vec![text("< b>", 0, 6), eof(6)], vec![]));
        assert_eq!(
            lex(r"</a:>b>", false),
            (vec![text(">b>", 4, 7), eof(7)], vec![("Unexpected character \">\"".to_string(), 4)])
        );
        assert_eq!(
            lex(r"</a: >b>", false),
            (vec![text(" >b>", 4, 8), eof(8)], vec![("Unexpected character \" \"".to_string(), 4)])
        );
        assert_eq!(
            lex(r"<a b:=c>x", false),
            (vec![token(IncompleteTagOpen, &["", "a"], 0, 2), text("=c>x", 5, 9), eof(9)], vec![])
        );
        assert_eq!(
            lex(r"<a b:>x", false),
            (vec![token(IncompleteTagOpen, &["", "a"], 0, 2), text(">x", 5, 7), eof(7)], vec![])
        );
    }
}

// ============================================================================
// Entity Errors Inside a Tag
// ============================================================================

mod entity_errors_in_tags {
    use super::*;

    #[test]
    fn an_entity_error_in_an_attribute_value_is_not_reported() {
        // Angular's `_consumeTagOpen` catches the `ParseError` of an entity: the tag is incomplete, the error dropped, and
        // the text token before the entity kept, even when empty. At the end of the input it is a `CursorError`, which is
        // reported. Expected values are from Angular 22.3.0.
        use HtmlTokenType::*;
        assert_eq!(
            lex(r"<div a=&#t>", false),
            (
                vec![
                    token(IncompleteTagOpen, &["", "div"], 0, 4),
                    token(AttrName, &["", "a"], 5, 6),
                    token(AttrValueText, &[""], 7, 7),
                    text(">", 10, 11),
                    eof(11)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex(r#"<div a="&foo;">"#, false),
            (
                vec![
                    token(IncompleteTagOpen, &["", "div"], 0, 4),
                    token(AttrName, &["", "a"], 5, 6),
                    token(AttrQuote, &["\""], 7, 8),
                    token(AttrValueText, &[""], 8, 8),
                    text("\">", 13, 15),
                    eof(15)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex(r"<div a={{x}}&#t>", false),
            (
                vec![
                    token(IncompleteTagOpen, &["", "div"], 0, 4),
                    token(AttrName, &["", "a"], 5, 6),
                    token(AttrValueText, &[""], 7, 7),
                    token(AttrValueInterpolation, &["{{", "x", "}}"], 7, 12),
                    token(AttrValueText, &[""], 12, 12),
                    text(">", 15, 16),
                    eof(16)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex(r"<div a=&#", false),
            (
                vec![
                    token(TagOpenStart, &["", "div"], 0, 4),
                    token(AttrName, &["", "a"], 5, 6),
                    token(AttrValueText, &[""], 7, 7),
                    eof(9)
                ],
                vec![eof_error(9)]
            )
        );
    }

    #[test]
    fn an_entity_error_in_escapable_raw_text_ends_it() {
        // Angular reads raw text after the `try` of `_consumeTagOpen`: the entity error is reported, and the lexer goes on
        // as text from where the entity stopped. Expected values are from Angular 22.3.0.
        use HtmlTokenType::*;
        assert_eq!(
            lex(r"<title>&#]</title>", false),
            (
                vec![token(TagOpenStart, &["", "title"], 0, 6), token(TagOpenEnd, &[], 6, 7), token(EscapableRawText, &[""], 7, 7), token(TagClose, &["", "title"], 10, 18), eof(18)],
                vec![("Unable to parse entity \"&#]\" - decimal character reference entities must end with \";\"".to_string(), 10)]
            )
        );
        assert_eq!(
            lex(r"<title>a&#]]>", false),
            (
                vec![token(TagOpenStart, &["", "title"], 0, 6), token(TagOpenEnd, &[], 6, 7), token(EscapableRawText, &["a"], 7, 8), text("]>", 11, 13), eof(13)],
                vec![("Unable to parse entity \"&#]\" - decimal character reference entities must end with \";\"".to_string(), 11)]
            )
        );
    }
}

// ============================================================================
// Bad Escapes Inside a Tag
// ============================================================================

mod bad_escapes_in_tags {
    use super::*;

    #[test]
    fn a_bad_escape_in_a_tag_stops_it() {
        // Angular's cursor throws a `CursorError` when it moves onto a bad escape, which `_consumeTagOpen` does not catch:
        // the token it is reading is lost, the tag is left as it is, and the lexer goes on as text. Expected values are
        // from Angular 22.3.0.
        use HtmlTokenType::*;
        assert_eq!(
            lex_escaped(r#"<a b="x\xzy">t"#),
            (
                vec![
                    token(TagOpenStart, &["", "a"], 0, 2),
                    token(AttrName, &["", "b"], 3, 4),
                    token(AttrQuote, &["\""], 5, 6),
                    text("\\\">t", 7, 14),
                    eof(14)
                ],
                vec![("Invalid hexadecimal escape sequence".to_string(), 9)]
            )
        );
        assert_eq!(
            lex_escaped(r#"<a b="\xzy">t"#),
            (
                vec![
                    token(TagOpenStart, &["", "a"], 0, 2),
                    token(AttrName, &["", "b"], 3, 4),
                    text("\\\">t", 6, 13),
                    eof(13)
                ],
                vec![("Invalid hexadecimal escape sequence".to_string(), 8)]
            )
        );
        assert_eq!(
            lex_escaped(r"<a b=x&y\xzz>"),
            (
                vec![
                    token(TagOpenStart, &["", "a"], 0, 2),
                    token(AttrName, &["", "b"], 3, 4),
                    token(AttrValueText, &["x"], 5, 6),
                    text("\\>", 8, 13),
                    eof(13)
                ],
                vec![("Invalid hexadecimal escape sequence".to_string(), 10)]
            )
        );
        assert_eq!(
            lex_escaped(r#"<a b="{{x}}\xzz">"#),
            (
                vec![
                    token(TagOpenStart, &["", "a"], 0, 2),
                    token(AttrName, &["", "b"], 3, 4),
                    token(AttrQuote, &["\""], 5, 6),
                    token(AttrValueText, &[""], 6, 6),
                    text("\\\">", 11, 17),
                    eof(17)
                ],
                vec![("Invalid hexadecimal escape sequence".to_string(), 13)]
            )
        );
        assert_eq!(
            lex_escaped(r"<ab\xzzc>"),
            (
                vec![text("\\c>", 3, 9), eof(9)],
                vec![("Invalid hexadecimal escape sequence".to_string(), 5)]
            )
        );
        assert_eq!(
            lex_escaped(r"<a b\xzz=c>"),
            (
                vec![token(TagOpenStart, &["", "a"], 0, 2), text("\\=c>", 4, 11), eof(11)],
                vec![("Invalid hexadecimal escape sequence".to_string(), 6)]
            )
        );
        assert_eq!(
            lex_escaped(r"<a>\xzz"),
            (
                vec![token(TagOpenStart, &["", "a"], 0, 2), text("\\", 3, 7), eof(7)],
                vec![("Invalid hexadecimal escape sequence".to_string(), 5)]
            )
        );
        assert_eq!(
            lex_escaped(r"<a/>\xzz"),
            (
                vec![token(TagOpenStart, &["", "a"], 0, 2), text("\\", 4, 8), eof(8)],
                vec![("Invalid hexadecimal escape sequence".to_string(), 6)]
            )
        );
    }
}

// ============================================================================
// Void tag end (values from Angular 22.3.0's lexer)
// ============================================================================

mod void_tag_end {
    use super::*;

    /// As Angular's `_consumeTagOpenEnd`, the `TAG_OPEN_END_VOID` token starts after the `/`: it is only the `>`.
    #[test]
    fn should_span_only_the_closing_bracket() {
        use HtmlTokenType::*;
        assert_eq!(
            lex("<a a=x/>", false),
            (
                vec![
                    token(TagOpenStart, &["", "a"], 0, 2),
                    token(AttrName, &["", "a"], 3, 4),
                    token(AttrValueText, &["x"], 5, 6),
                    token(TagOpenEndVoid, &[], 7, 8),
                    eof(8)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex("<br/>", false),
            (
                vec![
                    token(TagOpenStart, &["", "br"], 0, 3),
                    token(TagOpenEndVoid, &[], 4, 5),
                    eof(5)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex("<a\n/>", false),
            (
                vec![
                    token(TagOpenStart, &["", "a"], 0, 2),
                    token(TagOpenEndVoid, &[], 4, 5),
                    eof(5)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex(r#"<a b="c"/>"#, false),
            (
                vec![
                    token(TagOpenStart, &["", "a"], 0, 2),
                    token(AttrName, &["", "b"], 3, 4),
                    token(AttrQuote, &["\""], 5, 6),
                    token(AttrValueText, &["c"], 6, 7),
                    token(AttrQuote, &["\""], 7, 8),
                    token(TagOpenEndVoid, &[], 9, 10),
                    eof(10)
                ],
                vec![]
            )
        );
    }

    /// Upstream's `_consumeComponentOpenEnd` reads the `/` before it starts the token too.
    #[test]
    fn should_span_only_the_closing_bracket_of_a_component() {
        use HtmlTokenType::*;
        let result = tokenize_selectorless("<MyComp />");
        let tokens: Vec<_> =
            result.tokens.into_iter().map(|t| (t.token_type, t.start, t.end)).collect();
        assert_eq!(
            tokens,
            vec![(ComponentOpenStart, 0, 7), (ComponentOpenEndVoid, 9, 10), (Eof, 10, 10)]
        );
    }

    /// Moving past the `/` onto a bad escape throws out of `_consumeTagOpen`: the tag is left as it is.
    #[test]
    fn should_keep_the_tag_at_a_bad_escape_after_the_slash() {
        use HtmlTokenType::*;
        assert_eq!(
            lex_escaped(r"<a /\xZZ>"),
            (
                vec![token(TagOpenStart, &["", "a"], 0, 2), text("\\>", 4, 9), eof(9)],
                vec![("Invalid hexadecimal escape sequence".to_string(), 6)]
            )
        );
    }
}

// ============================================================================
// Comments in start tags (values from Angular 22.3.0's lexer)
// ============================================================================

mod in_element_comments {
    use super::*;

    fn comment(content: &str, kind: &str, start: u32, end: u32) -> Token {
        token(HtmlTokenType::InElementComment, &[content, kind], start, end)
    }

    /// `_consumeSingleLineComment`: up to a newline or the end; the whitespace after it is skipped.
    #[test]
    fn should_lex_single_line_comments() {
        use HtmlTokenType::*;
        assert_eq!(
            lex("<a // b>c</a>", false),
            (
                vec![
                    token(IncompleteTagOpen, &["", "a"], 0, 2),
                    comment(" b>c</a>", "single", 3, 13),
                    eof(13)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex("<a // x\n b>", false),
            (
                vec![
                    token(TagOpenStart, &["", "a"], 0, 2),
                    comment(" x", "single", 3, 7),
                    token(AttrName, &["", "b"], 9, 10),
                    token(TagOpenEnd, &[], 10, 11),
                    eof(11)
                ],
                vec![]
            )
        );
        // Right after the tag name.
        assert_eq!(
            lex("<a//>", false),
            (
                vec![
                    token(IncompleteTagOpen, &["", "a"], 0, 2),
                    comment(">", "single", 2, 5),
                    eof(5)
                ],
                vec![]
            )
        );
        // After an empty unquoted value.
        assert_eq!(
            lex("<a a=//>", false),
            (
                vec![
                    token(IncompleteTagOpen, &["", "a"], 0, 2),
                    token(AttrName, &["", "a"], 3, 4),
                    token(AttrValueText, &[""], 5, 5),
                    comment(">", "single", 5, 8),
                    eof(8)
                ],
                vec![]
            )
        );
    }

    /// `_consumeMultiLineComment`: up to `*/` or the end; the span takes the `*/` in.
    #[test]
    fn should_lex_multi_line_comments() {
        use HtmlTokenType::*;
        assert_eq!(
            lex("<a /* b */ c>d</a>", false),
            (
                vec![
                    token(TagOpenStart, &["", "a"], 0, 2),
                    comment(" b ", "multi", 3, 10),
                    token(AttrName, &["", "c"], 11, 12),
                    token(TagOpenEnd, &[], 12, 13),
                    text("d", 13, 14),
                    token(TagClose, &["", "a"], 14, 18),
                    eof(18)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex("<a b=c/**/d>", false),
            (
                vec![
                    token(TagOpenStart, &["", "a"], 0, 2),
                    token(AttrName, &["", "b"], 3, 4),
                    token(AttrValueText, &["c"], 5, 6),
                    comment("", "multi", 6, 10),
                    token(AttrName, &["", "d"], 10, 11),
                    token(TagOpenEnd, &[], 11, 12),
                    eof(12)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex("<br /* x */>", false),
            (
                vec![
                    token(TagOpenStart, &["", "br"], 0, 3),
                    comment(" x ", "multi", 4, 11),
                    token(TagOpenEnd, &[], 11, 12),
                    eof(12)
                ],
                vec![]
            )
        );
        // Not closed: up to the end.
        assert_eq!(
            lex("<a /*/>", false),
            (
                vec![
                    token(IncompleteTagOpen, &["", "a"], 0, 2),
                    comment("/>", "multi", 3, 7),
                    eof(7)
                ],
                vec![]
            )
        );
        // The line endings are kept as they are.
        assert_eq!(
            lex("<a /* x\r\ny */>", false),
            (
                vec![
                    token(TagOpenStart, &["", "a"], 0, 2),
                    comment(" x\r\ny ", "multi", 3, 13),
                    token(TagOpenEnd, &[], 13, 14),
                    eof(14)
                ],
                vec![]
            )
        );
    }

    /// In an escaped string the comment holds the characters the cursor reads, and an escaped newline ends a `//`.
    #[test]
    fn should_lex_comments_in_escaped_strings() {
        use HtmlTokenType::*;
        assert_eq!(
            lex_escaped(r"<a // c\nd>"),
            (
                vec![
                    token(TagOpenStart, &["", "a"], 0, 2),
                    comment(" c", "single", 3, 7),
                    token(AttrName, &["", "d"], 9, 10),
                    token(TagOpenEnd, &[], 10, 11),
                    eof(11)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex_escaped(r"<a /* \x41 */>"),
            (
                vec![
                    token(TagOpenStart, &["", "a"], 0, 2),
                    comment(" A ", "multi", 3, 13),
                    token(TagOpenEnd, &[], 13, 14),
                    eof(14)
                ],
                vec![]
            )
        );
        assert_eq!(
            lex_escaped(r"<a /\x2f c>"),
            (
                vec![
                    token(IncompleteTagOpen, &["", "a"], 0, 2),
                    comment(" c>", "single", 3, 11),
                    eof(11)
                ],
                vec![]
            )
        );
    }

    /// Moving onto a bad escape throws out of `_consumeTagOpen` before the comment token is made.
    #[test]
    fn should_drop_the_comment_at_a_bad_escape() {
        use HtmlTokenType::*;
        let bad = |offset| vec![("Invalid hexadecimal escape sequence".to_string(), offset)];
        assert_eq!(
            lex_escaped(r"<a // c\xZZd>"),
            (vec![token(TagOpenStart, &["", "a"], 0, 2), text("\\d>", 7, 13), eof(13)], bad(9))
        );
        assert_eq!(
            lex_escaped(r"<a //\xZZ>"),
            (vec![token(TagOpenStart, &["", "a"], 0, 2), text("\\>", 5, 10), eof(10)], bad(7))
        );
        assert_eq!(
            lex_escaped(r"<a /*\xZZ */>"),
            (vec![token(TagOpenStart, &["", "a"], 0, 2), text("\\ */>", 5, 13), eof(13)], bad(7))
        );
        assert_eq!(
            lex_escaped(r"<a /**/\xZZ>"),
            (vec![token(TagOpenStart, &["", "a"], 0, 2), text("\\>", 7, 12), eof(12)], bad(9))
        );
    }
}

// ============================================================================
// `<!` (values from Angular 22.3.0's lexer)
// ============================================================================

mod bang_tags {
    use super::*;

    /// As Angular's `tokenize`, any `<!` that starts no comment or CDATA section is a DOCTYPE.
    #[test]
    fn should_lex_any_other_bang_tag_as_a_doc_type() {
        use HtmlTokenType::*;
        assert_eq!(
            lex("<!b>c", false),
            (vec![token(DocType, &["b"], 0, 4), text("c", 4, 5), eof(5)], vec![])
        );
        assert_eq!(lex("<!>", false), (vec![token(DocType, &[""], 0, 3), eof(3)], vec![]));
        assert_eq!(lex("<!b", false), (vec![eof(3)], vec![eof_error(3)]));
        assert_eq!(
            lex_escaped(r"<!b\xZZ>"),
            (
                vec![text("\\>", 3, 8), eof(8)],
                vec![("Invalid hexadecimal escape sequence".to_string(), 5)]
            )
        );
    }

    /// `_requireCharCode('-')` and `_requireStr('CDATA[')` throw at the character after `<!-` or `<![`: the text
    /// goes on from there.
    #[test]
    fn should_drop_a_bang_tag_that_starts_no_comment() {
        assert_eq!(
            lex("<!-x>", false),
            (vec![text("x>", 3, 5), eof(5)], vec![("Unexpected character \"x\"".to_string(), 3)])
        );
        assert_eq!(
            lex("<![CDAx>", false),
            (
                vec![text("CDAx>", 3, 8), eof(8)],
                vec![("Unexpected character \"C\"".to_string(), 3)]
            )
        );
        assert_eq!(lex("<!-", false), (vec![eof(3)], vec![eof_error(3)]));
    }

    /// `_consumeRawText` throws at the end of the input before its token is made.
    #[test]
    fn should_drop_the_text_of_an_unclosed_comment_or_cdata() {
        use HtmlTokenType::*;
        assert_eq!(
            lex("<!--x", false),
            (vec![token(CommentStart, &[], 0, 4), eof(5)], vec![eof_error(5)])
        );
        assert_eq!(
            lex("<![CDATA[x", false),
            (vec![token(CdataStart, &[], 0, 9), eof(10)], vec![eof_error(10)])
        );
    }
}
