//! Angular expression lexer.
//!
//! Tokenizes Angular binding expressions including pipes and safe navigation.
//!
//! Ported from Angular's `expression_parser/lexer.ts`.

use oxc_allocator::{Allocator, FromIn};
use oxc_str::Ident;

use crate::parser::TemplateSyntax;
use crate::util::chars;

/// Token types for Angular expressions.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenType {
    // Literals
    /// A character literal.
    Character,
    /// An identifier.
    Identifier,
    /// A private identifier (#name).
    PrivateIdentifier,
    /// A keyword (true, false, null, undefined, etc.).
    Keyword,
    /// A string literal.
    String,
    /// A number literal.
    Number,
    /// A regular expression body (the pattern between /.../).
    RegExpBody,
    /// Regular expression flags (after the closing /).
    RegExpFlags,

    // Template literal parts
    /// A template literal with no substitutions: `simple string`
    NoSubstitutionTemplate,
    /// The first part of a template literal before ${: `hello ${
    TemplateHead,
    /// A middle part of a template literal between } and ${: } world ${
    TemplateMiddle,
    /// The last part of a template literal after }: } end`
    TemplateTail,

    // Operators
    /// An operator (+, -, *, /, etc.).
    Operator,

    // Structural
    /// An error token.
    Error,
}

/// String token kinds for distinguishing different string types.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StringTokenKind {
    /// A plain string literal.
    Plain,
    /// A template literal part (before/between interpolations).
    TemplateLiteralPart,
    /// The end of a template literal (after last interpolation or no substitution).
    TemplateLiteralEnd,
}

/// A token in an Angular expression.
#[derive(Debug, Clone)]
pub struct Token<'a> {
    /// The token type.
    pub token_type: TokenType,
    /// The token index in the source.
    pub index: u32,
    /// The end index in the source.
    pub end: u32,
    /// The numeric value (for Number tokens).
    pub num_value: f64,
    /// The string value (for String/Identifier tokens).
    pub str_value: Ident<'a>,
    /// The string token kind (for String/Template tokens).
    pub str_kind: StringTokenKind,
}

impl<'a> Token<'a> {
    /// Creates a new token.
    fn new(
        token_type: TokenType,
        index: u32,
        end: u32,
        num_value: f64,
        str_value: Ident<'a>,
        str_kind: StringTokenKind,
    ) -> Self {
        Self { token_type, index, end, num_value, str_value, str_kind }
    }

    /// Creates a character token.
    fn new_character(index: u32, end: u32, code: char, allocator: &'a Allocator) -> Self {
        Self::new(
            TokenType::Character,
            index,
            end,
            code as u32 as f64,
            Ident::from_in(String::from(code), &allocator),
            StringTokenKind::Plain,
        )
    }

    /// Creates an identifier token.
    fn new_identifier(index: u32, end: u32, text: &str, allocator: &'a Allocator) -> Self {
        Self::new(
            TokenType::Identifier,
            index,
            end,
            0.0,
            Ident::from_in(text, &allocator),
            StringTokenKind::Plain,
        )
    }

    /// Creates a private identifier token.
    fn new_private_identifier(index: u32, end: u32, text: &str, allocator: &'a Allocator) -> Self {
        Self::new(
            TokenType::PrivateIdentifier,
            index,
            end,
            0.0,
            Ident::from_in(text, &allocator),
            StringTokenKind::Plain,
        )
    }

    /// Creates a keyword token.
    fn new_keyword(index: u32, end: u32, text: &str, allocator: &'a Allocator) -> Self {
        Self::new(
            TokenType::Keyword,
            index,
            end,
            0.0,
            Ident::from_in(text, &allocator),
            StringTokenKind::Plain,
        )
    }

    /// Creates an operator token.
    fn new_operator(index: u32, end: u32, text: &str, allocator: &'a Allocator) -> Self {
        Self::new(
            TokenType::Operator,
            index,
            end,
            0.0,
            Ident::from_in(text, &allocator),
            StringTokenKind::Plain,
        )
    }

    /// Creates a string token.
    fn new_string(index: u32, end: u32, text: &str, allocator: &'a Allocator) -> Self {
        Self::new(
            TokenType::String,
            index,
            end,
            0.0,
            Ident::from_in(text, &allocator),
            StringTokenKind::Plain,
        )
    }

    /// Creates a number token.
    fn new_number(index: u32, end: u32, value: f64, allocator: &'a Allocator) -> Self {
        Self::new(
            TokenType::Number,
            index,
            end,
            value,
            Ident::from_in("", &allocator),
            StringTokenKind::Plain,
        )
    }

    /// Creates an error token.
    fn new_error(index: u32, end: u32, message: &str, allocator: &'a Allocator) -> Self {
        Self::new(
            TokenType::Error,
            index,
            end,
            0.0,
            Ident::from_in(message, &allocator),
            StringTokenKind::Plain,
        )
    }

    /// Creates a template token with no substitutions.
    fn new_no_substitution_template(
        index: u32,
        end: u32,
        text: &str,
        allocator: &'a Allocator,
    ) -> Self {
        Self::new(
            TokenType::NoSubstitutionTemplate,
            index,
            end,
            0.0,
            Ident::from_in(text, &allocator),
            StringTokenKind::TemplateLiteralEnd,
        )
    }

    /// Creates a template head token (first part before ${).
    fn new_template_head(index: u32, end: u32, text: &str, allocator: &'a Allocator) -> Self {
        Self::new(
            TokenType::TemplateHead,
            index,
            end,
            0.0,
            Ident::from_in(text, &allocator),
            StringTokenKind::TemplateLiteralPart,
        )
    }

    /// Creates a template middle token (part between } and ${).
    fn new_template_middle(index: u32, end: u32, text: &str, allocator: &'a Allocator) -> Self {
        Self::new(
            TokenType::TemplateMiddle,
            index,
            end,
            0.0,
            Ident::from_in(text, &allocator),
            StringTokenKind::TemplateLiteralPart,
        )
    }

    /// Creates a template tail token (last part after }).
    fn new_template_tail(index: u32, end: u32, text: &str, allocator: &'a Allocator) -> Self {
        Self::new(
            TokenType::TemplateTail,
            index,
            end,
            0.0,
            Ident::from_in(text, &allocator),
            StringTokenKind::TemplateLiteralEnd,
        )
    }

    /// Creates a regexp body token.
    fn new_regexp_body(index: u32, end: u32, text: &str, allocator: &'a Allocator) -> Self {
        Self::new(
            TokenType::RegExpBody,
            index,
            end,
            0.0,
            Ident::from_in(text, &allocator),
            StringTokenKind::Plain,
        )
    }

    /// Creates a regexp flags token.
    fn new_regexp_flags(index: u32, end: u32, text: &str, allocator: &'a Allocator) -> Self {
        Self::new(
            TokenType::RegExpFlags,
            index,
            end,
            0.0,
            Ident::from_in(text, &allocator),
            StringTokenKind::Plain,
        )
    }

    /// Returns true if this is a character token with the given character.
    pub fn is_character(&self, code: char) -> bool {
        self.token_type == TokenType::Character && self.num_value == code as u32 as f64
    }

    /// Returns true if this is an operator token with the given operator.
    pub fn is_operator(&self, op: &str) -> bool {
        self.token_type == TokenType::Operator && self.str_value.as_str() == op
    }

    /// Returns true if this is an identifier.
    pub fn is_identifier(&self) -> bool {
        self.token_type == TokenType::Identifier
    }

    /// Returns true if this is a private identifier.
    pub fn is_private_identifier(&self) -> bool {
        self.token_type == TokenType::PrivateIdentifier
    }

    /// Returns true if this is a keyword.
    pub fn is_keyword(&self) -> bool {
        self.token_type == TokenType::Keyword
    }

    /// Returns true if this is a keyword with the given value.
    pub fn is_keyword_value(&self, value: &str) -> bool {
        self.token_type == TokenType::Keyword && self.str_value.as_str() == value
    }

    /// Returns true if this is a string literal.
    pub fn is_string(&self) -> bool {
        self.token_type == TokenType::String
    }

    /// Returns true if this is a number literal.
    pub fn is_number(&self) -> bool {
        self.token_type == TokenType::Number
    }

    /// The text Angular's `Token.toString()` gives for the token in a message: a
    /// number's JavaScript value (`1.50` -> `1.5`), else the token's string value.
    /// A lone surrogate (`'\uD83D'`) is shown as U+FFFD, as ngc's UTF-8 output
    /// prints the lone code unit Angular's message holds.
    pub fn message_text(&self) -> String {
        if self.is_number() {
            return crate::output::emitter::format_number_like_js(self.num_value);
        }
        let text = self.str_value.as_str();
        if !crate::util::lone_surrogate::has_lone_surrogate(text) {
            return text.to_string();
        }
        crate::util::lone_surrogate::pieces(text)
            .map(|piece| match piece {
                crate::util::lone_surrogate::Piece::Char(c) => c,
                crate::util::lone_surrogate::Piece::Lone(_) => char::REPLACEMENT_CHARACTER,
            })
            .collect()
    }

    /// Returns true if this is an error token.
    pub fn is_error(&self) -> bool {
        self.token_type == TokenType::Error
    }

    /// For an error token: Angular's index of the token, the UTF-16 column of the error,
    /// which the lexer keeps in `num_value`.
    #[expect(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    pub fn error_column(&self) -> usize {
        self.num_value as usize
    }

    /// Returns true if this is a template literal token (any type).
    pub fn is_template(&self) -> bool {
        matches!(
            self.token_type,
            TokenType::NoSubstitutionTemplate
                | TokenType::TemplateHead
                | TokenType::TemplateMiddle
                | TokenType::TemplateTail
        )
    }

    /// Returns true if this is a template head token.
    pub fn is_template_head(&self) -> bool {
        self.token_type == TokenType::TemplateHead
    }

    /// Returns true if this is a template middle token.
    pub fn is_template_middle(&self) -> bool {
        self.token_type == TokenType::TemplateMiddle
    }

    /// Returns true if this is a template tail token.
    pub fn is_template_tail(&self) -> bool {
        self.token_type == TokenType::TemplateTail
    }

    /// Check if a template literal ends with this part (Angular's `isTemplateLiteralEnd`): a whole
    /// literal without `${`, or the part after the last `}`. After an error the parser can start
    /// at the latter, and reads it like the former.
    pub fn is_template_end(&self) -> bool {
        self.is_no_substitution_template() || self.is_template_tail()
    }

    /// Check if a `${` follows this part of a template literal (Angular's
    /// `isTemplateLiteralPart`).
    pub fn is_template_part(&self) -> bool {
        self.is_template_head() || self.is_template_middle()
    }

    /// Returns true if this is a no-substitution template.
    pub fn is_no_substitution_template(&self) -> bool {
        self.token_type == TokenType::NoSubstitutionTemplate
    }

    /// Returns true if this is a regex literal (body or flags).
    pub fn is_regex(&self) -> bool {
        self.is_regexp_body() || self.is_regexp_flags()
    }

    /// Returns true if this is a regexp body token.
    pub fn is_regexp_body(&self) -> bool {
        self.token_type == TokenType::RegExpBody
    }

    /// Returns true if this is a regexp flags token.
    pub fn is_regexp_flags(&self) -> bool {
        self.token_type == TokenType::RegExpFlags
    }

    /// Converts the token to a string representation.
    #[expect(clippy::inherent_to_string)]
    pub fn to_string(&self) -> String {
        match self.token_type {
            TokenType::Character => format!("Character {}", self.str_value),
            TokenType::Identifier => format!("Identifier {}", self.str_value),
            TokenType::PrivateIdentifier => format!("PrivateIdentifier {}", self.str_value),
            TokenType::Keyword => format!("Keyword {}", self.str_value),
            TokenType::Operator => format!("Operator {}", self.str_value),
            TokenType::String => format!("String {}", self.str_value),
            TokenType::Number => format!("Number {}", self.num_value),
            TokenType::NoSubstitutionTemplate => {
                format!("NoSubstitutionTemplate {}", self.str_value)
            }
            TokenType::TemplateHead => format!("TemplateHead {}", self.str_value),
            TokenType::TemplateMiddle => format!("TemplateMiddle {}", self.str_value),
            TokenType::TemplateTail => format!("TemplateTail {}", self.str_value),
            TokenType::RegExpBody => format!("RegExpBody {}", self.str_value),
            TokenType::RegExpFlags => format!("RegExpFlags {}", self.str_value),
            TokenType::Error => format!("Error {}", self.str_value),
        }
    }
}

/// Whether `text` is a keyword of the Angular expression parser.
pub(crate) fn is_keyword(text: &str, syntax: TemplateSyntax) -> bool {
    match text {
        "var" | "let" | "as" | "null" | "undefined" | "true" | "false" | "if" | "else" | "this"
        | "typeof" => true,
        "void" => syntax.exponentiation_and_void,
        "in" => syntax.in_operator,
        "instanceof" => syntax.arrow_functions_and_instanceof,
        _ => false,
    }
}

/// What a `{` on the lexer's brace stack opened: a plain brace (an object literal), or the
/// `${` of a template literal, whose `}` resumes the template literal.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Brace {
    Expression,
    Interpolation,
}

/// The cooked text of a string or template literal part, built as Angular's `buffer`. An
/// escape can give a surrogate code unit (`'\uD83D'`): a high one followed at once by a low
/// one makes their character, as in JavaScript, and a lone one is stored as
/// `util::lone_surrogate` describes.
#[derive(Default)]
struct CookedText {
    text: String,
    high_surrogate: Option<u16>,
}

impl CookedText {
    fn flush_high_surrogate(&mut self) {
        if let Some(unit) = self.high_surrogate.take() {
            crate::util::lone_surrogate::push_lone_surrogate(&mut self.text, unit);
        }
    }

    fn push_str(&mut self, s: &str) {
        if !s.is_empty() {
            self.flush_high_surrogate();
            self.text.push_str(s);
        }
    }

    fn push_char(&mut self, ch: char) {
        self.flush_high_surrogate();
        self.text.push(ch);
    }

    fn push_code_unit(&mut self, unit: u16) {
        match unit {
            0xD800..=0xDBFF => {
                self.flush_high_surrogate();
                self.high_surrogate = Some(unit);
            }
            0xDC00..=0xDFFF => {
                if let Some(high) = self.high_surrogate.take() {
                    let code =
                        0x10000 + ((u32::from(high) - 0xD800) << 10) + (u32::from(unit) - 0xDC00);
                    self.text.push(char::from_u32(code).unwrap_or(char::REPLACEMENT_CHARACTER));
                } else {
                    crate::util::lone_surrogate::push_lone_surrogate(&mut self.text, unit);
                }
            }
            _ => self
                .push_char(char::from_u32(u32::from(unit)).unwrap_or(char::REPLACEMENT_CHARACTER)),
        }
    }

    /// The text, followed by `last`.
    fn finish(mut self, last: &str) -> String {
        self.push_str(last);
        self.flush_high_surrogate();
        self.text
    }
}

/// Angular's `unescape`: the character a backslash before `ch` stands for in a string.
/// Only `\n`, `\f`, `\r`, `\t` and `\v` are escapes; any other character stands for itself
/// (`'\x41'` is `x41`, `'\0'` is `0`).
fn unescape(ch: char) -> char {
    match ch {
        'n' => '\n',
        'f' => '\u{000C}',
        'r' => '\r',
        't' => '\t',
        'v' => '\u{000B}',
        _ => ch,
    }
}

/// JavaScript's `parseFloat` on the text of a number token (digits, `.`, an exponent): the
/// value of its longest prefix that is a decimal literal (`1.2.3` reads as `1.2`, `1e5e5` as
/// `1e5`), rounded as JavaScript does (`100000000000000000000000` is `1e+23`).
fn parse_float_prefix(text: &str) -> f64 {
    let bytes = text.as_bytes();
    let digits_from = |mut i: usize| {
        while i < bytes.len() && bytes[i].is_ascii_digit() {
            i += 1;
        }
        i
    };
    let mut end = digits_from(0);
    if bytes.get(end) == Some(&b'.') {
        end = digits_from(end + 1);
    }
    if matches!(bytes.get(end), Some(b'e' | b'E')) {
        let mut exponent = end + 1;
        if matches!(bytes.get(exponent), Some(b'+' | b'-')) {
            exponent += 1;
        }
        let exponent_end = digits_from(exponent);
        if exponent_end > exponent {
            end = exponent_end;
        }
    }
    text[..end].parse::<f64>().unwrap_or(f64::NAN)
}

/// Angular expression lexer: a port of Angular's `_Scanner`.
///
/// Angular scans UTF-16 code units. The tokens here keep byte offsets into the input, and the
/// lexer counts UTF-16 units alongside for the columns of its error messages. An error is an
/// [`TokenType::Error`] token, whose `num_value` is that UTF-16 column; the parser reports it
/// when it reaches it, as Angular's does.
pub struct Lexer<'a> {
    /// The allocator.
    allocator: &'a Allocator,
    /// The source text.
    input: &'a str,
    /// The input length (in bytes).
    length: u32,
    /// The current byte position.
    index: u32,
    /// Angular's `index`: the UTF-16 index of `index`. Like Angular's, it moves on when the
    /// lexer advances at the end of the input.
    utf16: u32,
    /// The generated tokens.
    tokens: std::vec::Vec<Token<'a>>,
    /// The braces open at the current position.
    brace_stack: std::vec::Vec<Brace>,
    /// The syntax to read.
    syntax: TemplateSyntax,
}

impl<'a> Lexer<'a> {
    /// Creates a new lexer, for the syntax of the latest Angular version.
    pub fn new(allocator: &'a Allocator, input: &'a str) -> Self {
        Self::with_syntax(allocator, input, TemplateSyntax::LATEST)
    }

    /// Creates a new lexer for the given syntax.
    pub fn with_syntax(allocator: &'a Allocator, input: &'a str, syntax: TemplateSyntax) -> Self {
        Self {
            allocator,
            input,
            length: u32::try_from(input.len()).unwrap_or(u32::MAX),
            index: 0,
            utf16: 0,
            tokens: std::vec::Vec::new(),
            brace_stack: std::vec::Vec::new(),
            syntax,
        }
    }

    /// Tokenizes the input and returns the tokens.
    pub fn tokenize(mut self) -> std::vec::Vec<Token<'a>> {
        while let Some(token) = self.scan_token() {
            self.tokens.push(token);
        }
        self.tokens
    }

    /// The character at the current position, or `EOF` at the end of the input. As
    /// Angular's `peek`, a NUL in the input reads as `EOF` too.
    fn peek(&self) -> char {
        self.input
            .get(self.index as usize..)
            .and_then(|rest| rest.chars().next())
            .unwrap_or(chars::EOF)
    }

    /// The byte at `index`, or 0 outside the input.
    fn byte_at(&self, index: u32) -> u8 {
        self.input.as_bytes().get(index as usize).copied().unwrap_or(0)
    }

    /// Moves past the current character. At the end of the input only the UTF-16 index moves
    /// on, as Angular's `index` does.
    fn advance(&mut self) {
        let mut rest = self.input.get(self.index as usize..).unwrap_or("").chars();
        match rest.next() {
            Some(ch) => {
                // A stored lone surrogate (`util::lone_surrogate`, two characters) is the
                // one UTF-16 unit it stands for.
                if let Some(second) = rest.next()
                    && crate::util::lone_surrogate::is_stored(ch, second)
                {
                    self.index +=
                        u32::try_from(ch.len_utf8() + second.len_utf8()).unwrap_or_default();
                    self.utf16 += 1;
                    return;
                }
                self.index += u32::try_from(ch.len_utf8()).unwrap_or_default();
                self.utf16 += u32::try_from(ch.len_utf16()).unwrap_or_default();
            }
            None => self.utf16 += 1,
        }
    }

    /// Whether the next two characters are a stored lone surrogate.
    fn at_stored_lone_surrogate(&self) -> bool {
        let mut rest = self.input.get(self.index as usize..).unwrap_or("").chars();
        matches!((rest.next(), rest.next()), (Some(a), Some(b)) if crate::util::lone_surrogate::is_stored(a, b))
    }

    /// Returns true if at end of input.
    fn is_eof(&self) -> bool {
        self.index >= self.length
    }

    /// Angular's `scanToken`.
    fn scan_token(&mut self) -> Option<Token<'a>> {
        // Angular skips every character up to the space (NUL and the other control
        // characters too), and whitespace after an NBSP.
        while !self.is_eof() && (self.peek() <= chars::SPACE || self.peek() == chars::NBSP) {
            self.advance();
        }
        if self.is_eof() {
            return None;
        }

        let start = self.index;
        let ch = self.peek();
        if chars::is_identifier_start(ch) {
            return Some(self.scan_identifier());
        }
        if chars::is_digit(ch) {
            return Some(self.scan_number(start));
        }

        let token = match ch {
            chars::PERIOD => {
                self.advance();
                if chars::is_digit(self.peek()) {
                    return Some(self.scan_number(start));
                }
                if self.peek() != chars::PERIOD || !self.syntax.spread {
                    return Some(Token::new_character(start, self.index, ch, self.allocator));
                }
                self.advance();
                if self.peek() == chars::PERIOD {
                    self.advance();
                    return Some(Token::new_operator(start, self.index, "...", self.allocator));
                }
                self.error("Unexpected character [.]", 0)
            }
            '(' | ')' | '[' | ']' | ',' | ':' | ';' => self.scan_character(start, ch),
            chars::LBRACE => {
                self.brace_stack.push(Brace::Expression);
                self.scan_character(start, ch)
            }
            chars::RBRACE => self.scan_close_brace(start),
            chars::SQ | chars::DQ => self.scan_string(),
            chars::BT if self.syntax.template_literals => {
                self.advance();
                self.scan_template_literal_part(start, true)
            }
            chars::HASH => self.scan_private_identifier(),
            chars::PLUS | chars::MINUS => self.scan_plus_or_minus(start, ch),
            chars::SLASH => {
                if self.syntax.regular_expressions && self.is_start_of_regex() {
                    self.scan_regex(start)
                } else {
                    self.scan_arithmetic_operator(start, ch)
                }
            }
            chars::PERCENT => self.scan_arithmetic_operator(start, ch),
            chars::LT | chars::GT => self.scan_complex_operator(start, ch, chars::EQ, None),
            chars::CARET => {
                self.advance();
                Token::new_operator(start, self.index, "^", self.allocator)
            }
            chars::STAR => self.scan_star(start),
            chars::QUESTION => self.scan_question(start),
            chars::BANG => self.scan_complex_operator(start, ch, chars::EQ, Some(chars::EQ)),
            chars::EQ => self.scan_equals(start),
            chars::AMPERSAND | chars::BAR => {
                let assignment = self.syntax.compound_assignment.then_some(chars::EQ);
                self.scan_complex_operator(start, ch, ch, assignment)
            }
            // A stored lone surrogate is one character, which a message shows as U+FFFD.
            _ if self.at_stored_lone_surrogate() => {
                self.advance();
                self.error(&format!("Unexpected character [{}]", char::REPLACEMENT_CHARACTER), 0)
            }
            _ => {
                self.advance();
                if ch.len_utf16() == 2 {
                    // Angular reads the two halves of a surrogate pair one at a time, and
                    // each is an unexpected character (printed as U+FFFD).
                    let message = self.error_message(
                        &format!("Unexpected character [{}]", char::REPLACEMENT_CHARACTER),
                        self.utf16 - 1,
                    );
                    let first = self.error_token(start, start, self.utf16 - 1, &message);
                    self.tokens.push(first);
                    self.error(
                        &format!("Unexpected character [{}]", char::REPLACEMENT_CHARACTER),
                        0,
                    )
                } else {
                    self.error(&format!("Unexpected character [{ch}]"), 0)
                }
            }
        };
        Some(token)
    }

    /// Scans a character token.
    fn scan_character(&mut self, start: u32, ch: char) -> Token<'a> {
        self.advance();
        Token::new_character(start, self.index, ch, self.allocator)
    }

    /// Angular's `scanCloseBrace`: a `}` that closes a template literal's `${` gives its
    /// character token, and the lexer goes on with the template literal.
    fn scan_close_brace(&mut self, start: u32) -> Token<'a> {
        self.advance();
        // An older lexer counted the two kinds of brace apart, and took every `}` for a plain
        // one while any was open.
        let plain = (!self.syntax.nested_template_literals)
            .then(|| self.brace_stack.iter().rposition(|brace| *brace == Brace::Expression))
            .flatten();
        let closed = match plain {
            Some(index) => Some(self.brace_stack.remove(index)),
            None => self.brace_stack.pop(),
        };
        if closed == Some(Brace::Interpolation) {
            self.tokens.push(if self.syntax.recovers_at_template_braces {
                Token::new_character(start, self.index, chars::RBRACE, self.allocator)
            } else {
                Token::new_operator(start, self.index, "}", self.allocator)
            });
            return self.scan_template_literal_part(self.index, false);
        }
        Token::new_character(start, self.index, chars::RBRACE, self.allocator)
    }

    /// Angular's `scanComplexOperator`: `one`, then `two` if it follows, then `three` if it
    /// follows (`!`, `!=`, `!==`; `&`, `&&`, `&=`, `&&=`).
    fn scan_complex_operator(
        &mut self,
        start: u32,
        one: char,
        two: char,
        three: Option<char>,
    ) -> Token<'a> {
        self.advance();
        let mut op = String::from(one);
        if self.peek() == two {
            self.advance();
            op.push(two);
        }
        if let Some(three) = three
            && self.peek() == three
        {
            self.advance();
            op.push(three);
        }
        Token::new_operator(start, self.index, &op, self.allocator)
    }

    /// Scans `/` or `%`, or `/=` or `%=`.
    fn scan_arithmetic_operator(&mut self, start: u32, ch: char) -> Token<'a> {
        if self.syntax.compound_assignment {
            return self.scan_complex_operator(start, ch, chars::EQ, None);
        }
        self.advance();
        Token::new_operator(start, self.index, ch.encode_utf8(&mut [0; 4]), self.allocator)
    }

    /// Angular's `scanEquals`: `=`, `==`, `===` or `=>`.
    fn scan_equals(&mut self, start: u32) -> Token<'a> {
        self.advance();
        let op = if self.peek() == chars::EQ {
            self.advance();
            if self.peek() == chars::EQ {
                self.advance();
                "==="
            } else {
                "=="
            }
        } else if self.peek() == chars::GT && self.syntax.arrow_functions_and_instanceof {
            self.advance();
            "=>"
        } else {
            "="
        };
        Token::new_operator(start, self.index, op, self.allocator)
    }

    /// Angular's `scanQuestion`: `?`, `??`, `??=` or `?.`. A lone `?` is a character token
    /// here (an operator in Angular).
    fn scan_question(&mut self, start: u32) -> Token<'a> {
        self.advance();
        let op = if self.peek() == chars::QUESTION {
            self.advance();
            if self.peek() == chars::EQ && self.syntax.compound_assignment {
                self.advance();
                "??="
            } else {
                "??"
            }
        } else if self.peek() == chars::PERIOD {
            self.advance();
            "?."
        } else {
            return Token::new_character(start, self.index, chars::QUESTION, self.allocator);
        };
        Token::new_operator(start, self.index, op, self.allocator)
    }

    /// Angular's `scanStar`: `*`, `**`, `**=` or `*=`.
    fn scan_star(&mut self, start: u32) -> Token<'a> {
        self.advance();
        let op = if self.peek() == chars::STAR && self.syntax.exponentiation_and_void {
            self.advance();
            if self.peek() == chars::EQ && self.syntax.compound_assignment {
                self.advance();
                "**="
            } else {
                "**"
            }
        } else if self.peek() == chars::EQ && self.syntax.compound_assignment {
            self.advance();
            "*="
        } else {
            "*"
        };
        Token::new_operator(start, self.index, op, self.allocator)
    }

    /// Scans `+`, `-`, `++`, `--`, `+=` or `-=`.
    fn scan_plus_or_minus(&mut self, start: u32, ch: char) -> Token<'a> {
        self.advance();
        let op = if self.peek() == ch && self.syntax.increment_and_decrement {
            self.advance();
            if ch == chars::PLUS { "++" } else { "--" }
        } else if self.peek() == chars::EQ && self.syntax.compound_assignment {
            self.advance();
            if ch == chars::PLUS { "+=" } else { "-=" }
        } else if ch == chars::PLUS {
            "+"
        } else {
            "-"
        };
        Token::new_operator(start, self.index, op, self.allocator)
    }

    /// Scans an identifier or keyword.
    fn scan_identifier(&mut self) -> Token<'a> {
        let start = self.index;
        self.advance();
        while chars::is_identifier_part(self.peek()) {
            self.advance();
        }
        let text = &self.input[start as usize..self.index as usize];
        if is_keyword(text, self.syntax) {
            Token::new_keyword(start, self.index, text, self.allocator)
        } else {
            Token::new_identifier(start, self.index, text, self.allocator)
        }
    }

    /// Angular's `scanPrivateIdentifier`: `#` and an identifier, which keeps the `#`.
    fn scan_private_identifier(&mut self) -> Token<'a> {
        let start = self.index;
        self.advance();
        if !chars::is_identifier_start(self.peek()) {
            return self.error("Invalid character [#]", -1);
        }
        while chars::is_identifier_part(self.peek()) {
            self.advance();
        }
        let text = &self.input[start as usize..self.index as usize];
        Token::new_private_identifier(start, self.index, text, self.allocator)
    }

    /// Angular's `scanNumber`: digits with `.`s, exponents and numeric separators (`_`
    /// between two digits), read by JavaScript's `parseInt` or `parseFloat`. There are no
    /// hexadecimal, octal or binary numbers (`0x10` is `0` and then `x10`).
    fn scan_number(&mut self, start: u32) -> Token<'a> {
        let mut has_separators = false;
        self.advance();
        loop {
            let ch = self.peek();
            if chars::is_digit(ch) {
                // A digit.
            } else if ch == chars::UNDERSCORE {
                if !self.byte_at(self.index.wrapping_sub(1)).is_ascii_digit()
                    || !self.byte_at(self.index + 1).is_ascii_digit()
                {
                    return self.error("Invalid numeric separator", 0);
                }
                has_separators = true;
            } else if ch == chars::PERIOD {
                // Part of the number, as many times as it comes.
            } else if ch == 'e' || ch == 'E' {
                self.advance();
                if self.peek() == chars::PLUS || self.peek() == chars::MINUS {
                    self.advance();
                }
                if !chars::is_digit(self.peek()) {
                    return self.error("Invalid exponent", -1);
                }
            } else {
                break;
            }
            self.advance();
        }
        let text = &self.input[start as usize..self.index as usize];
        // `parseInt` and `parseFloat` agree on digits alone.
        let value = if has_separators {
            parse_float_prefix(&text.replace('_', ""))
        } else {
            parse_float_prefix(text)
        };
        Token::new_number(start, self.index, value, self.allocator)
    }

    /// Angular's `scanString`.
    fn scan_string(&mut self) -> Token<'a> {
        let start = self.index;
        let quote = self.peek();
        self.advance();
        let mut buffer = CookedText::default();
        let mut marker = self.index;
        while self.peek() != quote {
            if self.peek() == chars::BACKSLASH {
                if let Err(error) = self.scan_string_backslash(&mut buffer, marker) {
                    return error;
                }
                marker = self.index;
            } else if self.peek() == chars::EOF {
                return self.error("Unterminated quote", 0);
            } else {
                self.advance();
            }
        }
        let text = buffer.finish(&self.input[marker as usize..self.index as usize]);
        self.advance();
        Token::new_string(start, self.index, &text, self.allocator)
    }

    /// Angular's `scanTemplateLiteralPart`: the text of a template literal from the current
    /// position up to a `${` (a head or middle part, followed by the `${` token, which is
    /// returned) or to the closing backtick (a whole template or its tail). `first` is
    /// whether the part starts the template literal.
    fn scan_template_literal_part(&mut self, start: u32, first: bool) -> Token<'a> {
        let mut buffer = CookedText::default();
        let mut marker = self.index;
        while self.peek() != chars::BT {
            if self.peek() == chars::BACKSLASH {
                if let Err(error) = self.scan_string_backslash(&mut buffer, marker) {
                    return error;
                }
                marker = self.index;
            } else if self.peek() == chars::DOLLAR {
                let dollar = self.index;
                self.advance();
                if self.peek() == chars::LBRACE {
                    self.brace_stack.push(Brace::Interpolation);
                    let text = buffer.finish(&self.input[marker as usize..dollar as usize]);
                    let part = if first {
                        Token::new_template_head(start, dollar, &text, self.allocator)
                    } else {
                        Token::new_template_middle(start, dollar, &text, self.allocator)
                    };
                    self.tokens.push(part);
                    self.advance();
                    return Token::new_operator(dollar, self.index, "${", self.allocator);
                }
            } else if self.peek() == chars::EOF {
                return self.error("Unterminated template literal", 0);
            } else {
                self.advance();
            }
        }
        let text = buffer.finish(&self.input[marker as usize..self.index as usize]);
        self.advance();
        if first {
            Token::new_no_substitution_template(start, self.index, &text, self.allocator)
        } else {
            Token::new_template_tail(start, self.index, &text, self.allocator)
        }
    }

    /// Angular's `scanStringBackslash`: adds the text since `marker` and the escape at the
    /// current position to `buffer`. `\u` takes the four code units after it, which must be
    /// hexadecimal digits (fewer at the end of the input); else it is an error.
    fn scan_string_backslash(
        &mut self,
        buffer: &mut CookedText,
        marker: u32,
    ) -> Result<(), Token<'a>> {
        buffer.push_str(&self.input[marker as usize..self.index as usize]);
        self.advance();
        if self.peek() != 'u' {
            let ch = self.peek();
            self.advance();
            buffer.push_char(unescape(ch));
            return Ok(());
        }

        // Angular's `input.substring(index + 1, index + 5)`: four UTF-16 code units (half
        // of a surrogate pair shows as U+FFFD).
        let rest = self.input.get(self.index as usize + 1..).unwrap_or_default();
        let mut hex = String::new();
        let mut units = 0;
        let mut all_hex = true;
        for ch in rest.chars() {
            if units >= 4 {
                break;
            }
            units += ch.len_utf16();
            all_hex &= ch.is_ascii_hexdigit();
            hex.push(if units > 4 { char::REPLACEMENT_CHARACTER } else { ch });
        }
        if hex.is_empty() || !all_hex {
            return Err(self.error(&format!("Invalid unicode escape [\\u{hex}]"), 0));
        }
        let unit = u16::from_str_radix(&hex, 16).unwrap_or(0);
        for _ in 0..5 {
            self.advance();
        }
        buffer.push_code_unit(unit);
        Ok(())
    }

    /// Angular's `error`: an error token at `offset` from the current position, with
    /// Angular's message.
    fn error(&self, message: &str, offset: i32) -> Token<'a> {
        let utf16 = self.utf16.saturating_add_signed(offset);
        // An escape at the end of the input (`'\`) moves Angular's index past it.
        let length = crate::util::lone_surrogate::utf16_len(self.input);
        let past_end = self.utf16.saturating_sub(u32::try_from(length).unwrap_or(u32::MAX));
        let end = self.index + past_end;
        let message = self.error_message(message, utf16);
        self.error_token(end.saturating_add_signed(offset), end, utf16, &message)
    }

    /// Angular's lexer error message for an error at UTF-16 index `column`.
    fn error_message(&self, message: &str, column: u32) -> String {
        format!("Lexer Error: {message} at column {column} in expression [{}]", self.input)
    }

    /// An error token, whose `num_value` is its UTF-16 index (Angular's token index).
    fn error_token(&self, index: u32, end: u32, utf16: u32, message: &str) -> Token<'a> {
        let mut token = Token::new_error(index, end, message, self.allocator);
        token.num_value = f64::from(utf16);
        token
    }

    /// Angular's `isStartOfRegex`: whether a `/` here starts a regular expression rather
    /// than a division, from the token before it.
    fn is_start_of_regex(&self) -> bool {
        let Some(prev) = self.tokens.last() else {
            return true;
        };
        if prev.is_operator("!") {
            // A `!` after a value is a non-null assertion; else it is a negation.
            let before = self.tokens.len().checked_sub(2).map(|i| &self.tokens[i]);
            return before.is_none_or(|before| {
                before.token_type != TokenType::Identifier
                    && !before.is_character(')')
                    && !before.is_character(']')
            });
        }
        // A lone `?` is an operator in Angular.
        prev.token_type == TokenType::Operator
            || prev.is_character('?')
            || prev.is_character('(')
            || prev.is_character('[')
            || prev.is_character(',')
            || prev.is_character(':')
    }

    /// Angular's `scanRegex`: the body of a regular expression, and its flags (any ASCII
    /// letters, which the parser checks) as a second token.
    fn scan_regex(&mut self, token_start: u32) -> Token<'a> {
        self.advance();
        let text_start = self.index;
        let mut in_escape = false;
        let mut in_character_class = false;
        loop {
            let ch = self.peek();
            // As Angular, a line break is read as any character, although the regular
            // expression is then no valid JavaScript.
            if ch == chars::EOF {
                return self.error("Unterminated regular expression", 0);
            }
            if in_escape {
                in_escape = false;
            } else if ch == chars::BACKSLASH {
                in_escape = true;
            } else if ch == '[' {
                in_character_class = true;
            } else if ch == ']' {
                in_character_class = false;
            } else if ch == chars::SLASH && !in_character_class {
                break;
            }
            self.advance();
        }
        let body = &self.input[text_start as usize..self.index as usize];
        self.advance();
        let body = Token::new_regexp_body(token_start, self.index, body, self.allocator);
        if !self.peek().is_ascii_alphabetic() {
            return body;
        }
        self.tokens.push(body);
        let flags_start = self.index;
        while self.peek().is_ascii_alphabetic() {
            self.advance();
        }
        let flags = &self.input[flags_start as usize..self.index as usize];
        Token::new_regexp_flags(flags_start, self.index, flags, self.allocator)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_identifier() {
        let allocator = Allocator::default();
        let lexer = Lexer::new(&allocator, "foo");
        let tokens = lexer.tokenize();
        assert_eq!(tokens.len(), 1);
        assert!(tokens[0].is_identifier());
        assert_eq!(tokens[0].str_value.as_str(), "foo");
    }

    #[test]
    fn test_keywords() {
        let allocator = Allocator::default();
        let lexer = Lexer::new(&allocator, "true false null undefined");
        let tokens = lexer.tokenize();
        assert_eq!(tokens.len(), 4);
        assert!(tokens[0].is_keyword_value("true"));
        assert!(tokens[1].is_keyword_value("false"));
        assert!(tokens[2].is_keyword_value("null"));
        assert!(tokens[3].is_keyword_value("undefined"));
    }

    #[test]
    fn test_numbers() {
        let allocator = Allocator::default();
        let lexer = Lexer::new(&allocator, "42 3.14 1e3");
        let tokens = lexer.tokenize();
        assert_eq!(tokens.len(), 3);
        assert!(tokens[0].is_number());
        assert_eq!(tokens[0].num_value, 42.0);
        assert!(tokens[1].is_number());
        assert_eq!(tokens[1].num_value, 3.14);
        assert!(tokens[2].is_number());
        assert_eq!(tokens[2].num_value, 1000.0);
    }

    #[test]
    fn test_strings() {
        let allocator = Allocator::default();
        let lexer = Lexer::new(&allocator, "'hello' \"world\"");
        let tokens = lexer.tokenize();
        assert_eq!(tokens.len(), 2);
        assert!(tokens[0].is_string());
        assert_eq!(tokens[0].str_value.as_str(), "hello");
        assert!(tokens[1].is_string());
        assert_eq!(tokens[1].str_value.as_str(), "world");
    }

    #[test]
    fn test_operators() {
        let allocator = Allocator::default();
        // Use % instead of / to avoid triggering regex context after *
        let lexer = Lexer::new(&allocator, "+ - * % === !== && || ??");
        let tokens = lexer.tokenize();
        assert_eq!(tokens.len(), 9);
        assert!(tokens[0].is_operator("+"));
        assert!(tokens[1].is_operator("-"));
        assert!(tokens[2].is_operator("*"));
        assert!(tokens[3].is_operator("%"));
        assert!(tokens[4].is_operator("==="));
        assert!(tokens[5].is_operator("!=="));
        assert!(tokens[6].is_operator("&&"));
        assert!(tokens[7].is_operator("||"));
        assert!(tokens[8].is_operator("??"));
    }

    #[test]
    fn test_safe_navigation() {
        let allocator = Allocator::default();
        let lexer = Lexer::new(&allocator, "a?.b");
        let tokens = lexer.tokenize();
        assert_eq!(tokens.len(), 3);
        assert!(tokens[0].is_identifier());
        assert!(tokens[1].is_operator("?."));
        assert!(tokens[2].is_identifier());
    }

    #[test]
    fn test_regex_simple() {
        let allocator = Allocator::default();
        let lexer = Lexer::new(&allocator, "/pattern/");
        let tokens = lexer.tokenize();
        assert_eq!(tokens.len(), 1);
        assert!(tokens[0].is_regexp_body());
        assert_eq!(tokens[0].str_value.as_str(), "pattern");
    }

    #[test]
    fn test_regex_with_flags() {
        let allocator = Allocator::default();
        let lexer = Lexer::new(&allocator, "/pattern/gim");
        let tokens = lexer.tokenize();
        assert_eq!(tokens.len(), 2);
        assert!(tokens[0].is_regexp_body());
        assert_eq!(tokens[0].str_value.as_str(), "pattern");
        assert!(tokens[1].is_regexp_flags());
        assert_eq!(tokens[1].str_value.as_str(), "gim");
    }

    #[test]
    fn test_regex_with_escape() {
        let allocator = Allocator::default();
        let lexer = Lexer::new(&allocator, r"/\d+/");
        let tokens = lexer.tokenize();
        assert_eq!(tokens.len(), 1);
        assert!(tokens[0].is_regexp_body());
        assert_eq!(tokens[0].str_value.as_str(), r"\d+");
    }

    #[test]
    fn test_regex_with_character_class() {
        let allocator = Allocator::default();
        let lexer = Lexer::new(&allocator, "/[a-z]/");
        let tokens = lexer.tokenize();
        assert_eq!(tokens.len(), 1);
        assert!(tokens[0].is_regexp_body());
        assert_eq!(tokens[0].str_value.as_str(), "[a-z]");
    }

    #[test]
    fn test_regex_with_slash_in_class() {
        // A slash inside a character class should not end the regex
        let allocator = Allocator::default();
        let lexer = Lexer::new(&allocator, "/[/]/");
        let tokens = lexer.tokenize();
        assert_eq!(tokens.len(), 1);
        assert!(tokens[0].is_regexp_body());
        assert_eq!(tokens[0].str_value.as_str(), "[/]");
    }

    #[test]
    fn test_division_after_identifier() {
        // After an identifier, / should be division, not regex
        let allocator = Allocator::default();
        let lexer = Lexer::new(&allocator, "a / b");
        let tokens = lexer.tokenize();
        assert_eq!(tokens.len(), 3);
        assert!(tokens[0].is_identifier());
        assert!(tokens[1].is_operator("/"));
        assert!(tokens[2].is_identifier());
    }

    #[test]
    fn test_regex_after_operator() {
        // After an operator, / should be regex
        let allocator = Allocator::default();
        let lexer = Lexer::new(&allocator, "a = /pattern/g");
        let tokens = lexer.tokenize();
        assert_eq!(tokens.len(), 4);
        assert!(tokens[0].is_identifier());
        assert!(tokens[1].is_operator("="));
        assert!(tokens[2].is_regexp_body());
        assert_eq!(tokens[2].str_value.as_str(), "pattern");
        assert!(tokens[3].is_regexp_flags());
        assert_eq!(tokens[3].str_value.as_str(), "g");
    }

    #[test]
    fn test_regex_after_parenthesis() {
        // After (, / should be regex
        let allocator = Allocator::default();
        let lexer = Lexer::new(&allocator, "(/abc/)");
        let tokens = lexer.tokenize();
        assert_eq!(tokens.len(), 3);
        assert!(tokens[0].is_character('('));
        assert!(tokens[1].is_regexp_body());
        assert_eq!(tokens[1].str_value.as_str(), "abc");
        assert!(tokens[2].is_character(')'));
    }

    #[test]
    fn test_template_literal_with_pipe() {
        let allocator = Allocator::default();
        let lexer = Lexer::new(&allocator, "`hello ${name | capitalize}!!!`");
        let tokens = lexer.tokenize();
        // Expected tokens: TemplateHead, ${, Identifier, |, Identifier, }, TemplateTail
        assert_eq!(tokens.len(), 7);
        assert!(tokens[0].is_template_head());
        assert!(tokens[1].is_operator("${"));
        assert!(tokens[2].is_identifier());
        assert!(tokens[3].is_operator("|"));
        assert!(tokens[4].is_identifier());
        assert!(tokens[5].is_character('}'));
        assert!(tokens[6].is_template_tail());
    }

    #[test]
    fn test_simple_pipe() {
        let allocator = Allocator::default();
        let lexer = Lexer::new(&allocator, "a | b");
        let tokens = lexer.tokenize();
        // Debug: print all tokens
        for (i, token) in tokens.iter().enumerate() {
            eprintln!("{}: {:?} '{}'", i, token.token_type, token.str_value);
        }
        assert_eq!(tokens.len(), 3);
        assert!(tokens[0].is_identifier());
        assert!(
            tokens[1].is_operator("|"),
            "Expected '|' operator, got {:?}",
            tokens[1].token_type
        );
        assert!(tokens[2].is_identifier());
    }

    #[test]
    fn test_nested_template_in_object() {
        let allocator = Allocator::default();
        // Corrected input: the interpolation contains an object literal {"b": `hello`}
        let input = r#"{"a": `hello ${{"b": `hello`}}`}"#;
        let lexer = Lexer::new(&allocator, input);
        let tokens = lexer.tokenize();
        // Debug: print all tokens
        for (i, token) in tokens.iter().enumerate() {
            eprintln!("{}: {:?} '{}'", i, token.token_type, token.str_value);
        }
        // Expected: {, "a", :, TemplateHead, ${, {, "b", :, NoSubstitutionTemplate, }, }, TemplateTail, }
        assert_eq!(tokens.len(), 13);
        assert!(tokens[0].is_character('{'));
        assert!(tokens[1].is_string());
        assert!(tokens[2].is_character(':'));
        assert!(tokens[3].is_template_head());
        assert!(tokens[4].is_operator("${"));
        assert!(tokens[5].is_character('{'));
        assert!(tokens[6].is_string());
        assert!(tokens[7].is_character(':'));
        assert!(tokens[8].is_no_substitution_template());
        assert!(tokens[9].is_character('}'));
        assert!(tokens[10].is_character('}'));
        assert!(tokens[11].is_template_tail());
        assert!(tokens[12].is_character('}'));
    }
}
