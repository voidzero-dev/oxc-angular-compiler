//! HTML template lexer.
//!
//! Tokenizes Angular HTML templates including control flow blocks.
//!
//! Ported from Angular's `ml_parser/lexer.ts`.

use super::entities::{decode_entity, get_named_entities};
use super::tags::{TagContentType, get_html_tag_definition};
use crate::util::chars;

/// Supported block keywords for Angular control flow.
/// Matches Angular's SUPPORTED_BLOCKS array from lexer.ts.
const SUPPORTED_BLOCKS: &[&str] = &[
    "if",
    "else", // Covers `@else if` as well
    "for",
    "switch",
    "case",
    "default",
    "empty",
    "defer",
    "placeholder",
    "loading",
    "boundary",
    "error",
    // Lexed as Angular does; the parser has no `@content` block yet, so it is an
    // unknown block ("Unrecognized block @content.").
    "content",
];

/// An entity error, with the cursor position (index, line, column) Angular's
/// cursor has after it.
#[derive(Debug, Clone, Copy)]
enum EntityError {
    /// `Unknown entity` / `Unable to parse entity`, a `ParseError`.
    At(u32, u32, u32),
    /// The input ended inside the entity, a `CursorError`.
    Eof(u32, u32, u32),
    /// The cursor moved onto a bad escape inside the entity, which it throws for (see `recover_at_bad_escape`).
    BadEscape(u32, u32, u32),
}

/// What Angular's `EscapedCharacterCursor` throws when it moves onto a bad escape (see `cursor_escape_error`).
#[derive(Debug, Clone, Copy)]
enum EscapeError {
    /// The escape runs into the end of the input: `Unexpected character "EOF"`.
    Eof,
    /// `Invalid hexadecimal escape sequence` for the digits at byte `digits`. The escape ends at byte `end`; none
    /// when the input ends on its last character, which the cursor then fails to move past.
    InvalidHex { digits: u32, end: Option<u32> },
}

/// The error Angular reports when its cursor moves past the end of the input.
const EOF_ERROR: &str = "Unexpected character \"EOF\"";

/// What Angular's `_createError` adds to an error between the cases of an expansion form.
pub const ICU_HINT: &str =
    " (Do you have an unescaped \"{\" in your template? Use \"{{ '{' }}\") to escape it.)";

/// How far Angular's `EscapedCharacterCursor` gets through a code-point escape.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EscapeEnd {
    /// The cursor can move past the escape.
    Complete,
    /// The text ends on the escape's last digit: the cursor reads it, but cannot move past it.
    CutShort,
    /// The cursor runs into the end of the text before it reads the digits, and throws EOF.
    Eof,
}

/// A code-point escape as Angular's `EscapedCharacterCursor` reads it (see `code_point_escape`).
#[derive(Debug, Clone, Copy)]
struct CodePointEscape {
    /// Byte offset of the digits, from the backslash.
    digits: usize,
    /// Length in bytes, up to the end of the text when the escape is cut short.
    len: usize,
    /// The code point `parseInt` reads from the digits; none when it is NaN or the escape ends in `Eof`.
    value: Option<u32>,
    /// How far the cursor gets through it.
    end: EscapeEnd,
}

/// The code-point escape at the start of `text` (a backslash), as Angular's `EscapedCharacterCursor` reads it:
/// `\u{...}` up to the next `}`, `\u` plus 4 UTF-16 units, `\x` plus 2, or up to three octal digits. None for any
/// other escape.
///
/// The cursor moves onto the last digit of `\u` and `\x`, so the text may end one unit short: then the escape still
/// has a value, but is cut short. The value is not checked: it can be 0, a surrogate, or out of range.
fn code_point_escape(text: &str) -> Option<CodePointEscape> {
    let rest = text.strip_prefix('\\')?;
    let escape = |digits: usize, len: usize, value: Option<u32>, end: EscapeEnd| {
        Some(CodePointEscape { digits, len, value: value.filter(|_| end != EscapeEnd::Eof), end })
    };
    if let Some(braced) = rest.strip_prefix("u{") {
        return match braced.find('}') {
            Some(end) => {
                escape(3, 4 + end, parse_int_prefix(&braced[..end], 16), EscapeEnd::Complete)
            }
            None => escape(3, text.len(), None, EscapeEnd::Eof),
        };
    }
    if let Some((fixed, width)) =
        rest.strip_prefix('u').map(|s| (s, 4)).or_else(|| rest.strip_prefix('x').map(|s| (s, 2)))
    {
        // The first `width` UTF-16 units, as JavaScript's `slice` takes them (a split character is kept whole).
        let mut units = 0;
        let end = fixed
            .char_indices()
            .find(|&(_, ch)| {
                let done = units >= width;
                units += ch.len_utf16();
                done
            })
            .map_or(fixed.len(), |(i, _)| i);
        let units = fixed[..end].encode_utf16().count();
        let value = parse_int_prefix(&fixed[..end], 16);
        let escape_end = if units >= width {
            EscapeEnd::Complete
        } else if units + 1 == width {
            EscapeEnd::CutShort
        } else {
            EscapeEnd::Eof
        };
        return escape(2, 2 + end, value, escape_end);
    }
    let octal = rest.bytes().take(3).take_while(|b| (b'0'..=b'7').contains(b)).count();
    (octal > 0)
        .then(|| escape(1, 1 + octal, parse_int_prefix(&rest[..octal], 8), EscapeEnd::Complete))?
}

/// Token types for HTML templates.
/// Matches Angular's `TokenType` enum from `ml_parser/tokens.ts`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum HtmlTokenType {
    /// Tag open start: `<tag` - parts: [prefix, name]
    TagOpenStart,
    /// Tag open end: `>`
    TagOpenEnd,
    /// Tag open end void (self-closing): `/>`
    TagOpenEndVoid,
    /// Tag close: `</tag>` - parts: [prefix, name]
    TagClose,
    /// Incomplete tag open (terminated early)
    IncompleteTagOpen,
    /// Text content
    Text,
    /// Escapable raw text (inside script/style)
    EscapableRawText,
    /// Raw text
    RawText,
    /// Interpolation: `{{expr}}` - parts: [startMarker, expr, endMarker]
    Interpolation,
    /// Encoded entity: `&amp;` - parts: [decoded, encoded]
    EncodedEntity,
    /// Comment start: `<!--`
    CommentStart,
    /// Comment end: `-->`
    CommentEnd,
    /// A `// ...` or `/* ... */` comment between the attributes of a start tag - parts: [content, "single" | "multi"]
    InElementComment,
    /// CDATA start: `<![CDATA[`
    CdataStart,
    /// CDATA end: `]]>`
    CdataEnd,
    /// Attribute name: parts: [prefix, name]
    AttrName,
    /// Attribute quote: parts: [quote char]
    AttrQuote,
    /// Attribute value text: parts: [value]
    AttrValueText,
    /// Attribute value interpolation
    AttrValueInterpolation,
    /// DOCTYPE
    DocType,
    /// A processing instruction (`<?xml ...?>`), which the parser skips.
    ProcessingInstruction,
    /// Expansion form start: `{`
    ExpansionFormStart,
    /// Expansion case value
    ExpansionCaseValue,
    /// Expansion case expression start: `{`
    ExpansionCaseExpStart,
    /// Expansion case expression end: `}`
    ExpansionCaseExpEnd,
    /// Expansion form end: `}`
    ExpansionFormEnd,
    /// Block open start: `@if` - parts: [name]
    BlockOpenStart,
    /// Block open end: `{`
    BlockOpenEnd,
    /// Block close: `}`
    BlockClose,
    /// Block parameter: parts: [expression]
    BlockParameter,
    /// Incomplete block open
    IncompleteBlockOpen,
    /// Let start: `@let` - parts: [name]
    LetStart,
    /// Let value: parts: [value]
    LetValue,
    /// Let end: `;`
    LetEnd,
    /// Incomplete let
    IncompleteLet,
    /// Component open start (selectorless)
    ComponentOpenStart,
    /// Component open end
    ComponentOpenEnd,
    /// Component open end void
    ComponentOpenEndVoid,
    /// Component close
    ComponentClose,
    /// Incomplete component open
    IncompleteComponentOpen,
    /// Directive name
    DirectiveName,
    /// Directive open
    DirectiveOpen,
    /// Directive close
    DirectiveClose,
    /// End of file
    Eof,
}

/// A token in an HTML template.
#[derive(Debug, Clone)]
pub struct HtmlToken {
    /// The token type.
    pub token_type: HtmlTokenType,
    /// The token parts (for composite tokens).
    pub parts: Vec<String>,
    /// The start offset (after leading trivia).
    pub start: u32,
    /// The end offset.
    pub end: u32,
    /// The full start offset (before leading trivia, for source maps).
    /// If None, same as start (no trivia skipped).
    pub full_start: Option<u32>,
}

impl HtmlToken {
    /// Creates a new token with multiple parts.
    pub fn new(token_type: HtmlTokenType, parts: Vec<String>, start: u32, end: u32) -> Self {
        Self { token_type, parts, start, end, full_start: None }
    }

    /// Creates a new token with full_start tracking.
    pub fn new_with_full_start(
        token_type: HtmlTokenType,
        parts: Vec<String>,
        start: u32,
        end: u32,
        full_start: Option<u32>,
    ) -> Self {
        Self { token_type, parts, start, end, full_start }
    }

    /// Creates a token with no parts.
    pub fn empty(token_type: HtmlTokenType, start: u32, end: u32) -> Self {
        Self { token_type, parts: vec![], start, end, full_start: None }
    }

    /// Creates a token with no parts and full_start tracking.
    pub fn empty_with_full_start(
        token_type: HtmlTokenType,
        start: u32,
        end: u32,
        full_start: Option<u32>,
    ) -> Self {
        Self { token_type, parts: vec![], start, end, full_start }
    }

    /// Creates a token with one part.
    pub fn with_part(token_type: HtmlTokenType, part: &str, start: u32, end: u32) -> Self {
        Self { token_type, parts: vec![part.to_string()], start, end, full_start: None }
    }

    /// Creates a token with two parts (prefix, name).
    pub fn with_prefix_name(
        token_type: HtmlTokenType,
        prefix: &str,
        name: &str,
        start: u32,
        end: u32,
    ) -> Self {
        Self {
            token_type,
            parts: vec![prefix.to_string(), name.to_string()],
            start,
            end,
            full_start: None,
        }
    }

    /// Returns the first part (main value).
    pub fn value(&self) -> &str {
        self.parts.first().map(|s| s.as_str()).unwrap_or("")
    }

    /// Returns the name part for tag tokens (second part, or first if no prefix).
    pub fn name(&self) -> &str {
        if self.parts.len() >= 2 { &self.parts[1] } else { self.value() }
    }

    /// Returns the prefix part for tag tokens (first part).
    pub fn prefix(&self) -> &str {
        if self.parts.len() >= 2 { &self.parts[0] } else { "" }
    }

    /// Returns the effective full_start (or start if not set).
    pub fn effective_full_start(&self) -> u32 {
        self.full_start.unwrap_or(self.start)
    }
}

/// Normalizes line endings in text content.
/// Per HTML5 spec, CRLF and standalone CR are converted to LF.
fn normalize_line_endings(text: &str) -> String {
    if text.contains('\r') {
        text.replace("\r\n", "\n").replace('\r', "\n")
    } else {
        text.to_string()
    }
}

/// Converts byte offsets to line:column positions, in one pass over the input.
/// Each position is what a walk from byte 0 gives: the line and column of the first character starting at or after
/// the offset, where every `\n` and every `\r` starts a new line (so CRLF counts twice) and columns count characters.
/// The offsets may come in any order; the positions come back in the same order as the offsets.
fn offsets_to_positions(input: &str, offsets: &[u32]) -> Vec<(u32, u32)> {
    let mut order: Vec<usize> = (0..offsets.len()).collect();
    order.sort_by_key(|&i| offsets[i]);
    let mut positions = vec![(0, 0); offsets.len()];
    let mut chars = input.char_indices().peekable();
    let (mut line, mut col) = (0u32, 0u32);
    for i in order {
        while let Some(&(byte_pos, ch)) = chars.peek() {
            if byte_pos >= offsets[i] as usize {
                break;
            }
            if ch == '\n' || ch == '\r' {
                line += 1;
                col = 0;
            } else {
                col += 1;
            }
            chars.next();
        }
        positions[i] = (line, col);
    }
    positions
}

/// Whether JavaScript's `String.prototype.trim` and `parseInt` skip `ch` as whitespace: Rust's whitespace but
/// U+0085, which JavaScript does not count, and U+FEFF, which it does.
fn is_js_whitespace(ch: char) -> bool {
    (ch.is_whitespace() && ch != '\u{85}') || ch == '\u{feff}'
}

/// `text` without the whitespace JavaScript's `String.prototype.trim` removes at its ends.
fn js_trim(text: &str) -> &str {
    text.trim_matches(is_js_whitespace)
}

/// The value JavaScript's `parseInt(digits, radix)` gives, for the values a character can have: leading whitespace
/// is skipped, a `0x` prefix is allowed in base 16, and the longest run of digits counts. None when it is NaN.
/// A sign is skipped too, so a negative value reads as its absolute value: right for `-0`, which the cursor reads as
/// NUL too, while for `\x-5` Angular's `String.fromCodePoint` throws a `RangeError` and this reads U+0005.
fn parse_int_prefix(digits: &str, radix: u32) -> Option<u32> {
    let digits = digits.trim_start_matches(is_js_whitespace);
    let digits = digits.strip_prefix(['+', '-']).unwrap_or(digits);
    let digits = if radix == 16 {
        digits.strip_prefix("0x").or_else(|| digits.strip_prefix("0X")).unwrap_or(digits)
    } else {
        digits
    };
    let end = digits.find(|c: char| !c.is_digit(radix)).unwrap_or(digits.len());
    u32::from_str_radix(digits.get(..end).filter(|d| !d.is_empty())?, radix).ok()
}

/// Processes escape sequences in text when in "escaped strings" mode.
/// Returns (processed_text, errors), with error offsets in bytes into `text`.
/// An escaped NUL decodes to `\0`: the lexer already ended the token where Angular's cursor peeks one as EOF, so any
/// NUL left in a token is one Angular's cursor moved past.
/// Only the first `len` bytes of `text` are decoded, but an escape starting there reads its digits from the rest of
/// `text`, as Angular's cursor reads them from the input: `text` runs to the end of the input when the token text is
/// a slice of it. Code-point escapes are read as Angular's cursor reads them (see `code_point_escape`): one cut short
/// by the end of `text` is an EOF error there, unless it is NUL.
/// With `first_raw`, the first character is read as is, as Angular's cursor reads one after a line continuation.
fn process_escape_sequences(
    text: &str,
    len: usize,
    first_raw: bool,
) -> (String, Vec<(String, usize)>) {
    let mut result = String::with_capacity(len);
    let mut errors = Vec::new();
    let mut i = 0;
    if first_raw && let Some(ch) = text[..len].chars().next() {
        result.push(ch);
        i = ch.len_utf8();
    }
    while let Some(ch) = text.get(i..len).and_then(|rest| rest.chars().next()) {
        let next = text[i..].strip_prefix('\\').and_then(|rest| rest.chars().next());
        let Some(next) = next else {
            result.push(ch);
            i += ch.len_utf8();
            continue;
        };
        if let Some(escape) = code_point_escape(&text[i..]) {
            if escape.value == Some(0) {
                result.push('\0');
                i += escape.len;
                continue;
            }
            match escape.value {
                Some(value) if escape.end == EscapeEnd::Complete => {
                    result.extend(char::from_u32(value));
                }
                // Invalid digits: Angular reads the escape as a `\` of text
                None if escape.end != EscapeEnd::Eof => {
                    errors.push((
                        "Invalid hexadecimal escape sequence".to_string(),
                        i + escape.digits,
                    ));
                    // Digits that end the input: the cursor then fails to move past them.
                    if escape.end == EscapeEnd::CutShort {
                        errors.push((EOF_ERROR.to_string(), text.len()));
                        return (result, errors);
                    }
                    result.push('\\');
                }
                // The text ends inside the escape: Angular's cursor throws there, at the end of the input, and
                // reads nothing more.
                _ => {
                    errors.push((EOF_ERROR.to_string(), text.len()));
                    return (result, errors);
                }
            }
            i += escape.len;
            continue;
        }
        i += 1 + next.len_utf8();
        match next {
            'n' => result.push('\n'),
            'r' => result.push('\r'),
            'v' => result.push('\x0B'),
            't' => result.push('\t'),
            'b' => result.push('\x08'),
            'f' => result.push('\x0C'),
            '\n' | '\r' => {
                // A line continuation: as Angular's cursor, skip the backslash and one CR or LF (so a CRLF
                // leaves its LF), and read the character after it as is.
                if let Some(ch) = text.get(i..len).and_then(|rest| rest.chars().next()) {
                    result.push(ch);
                    i += ch.len_utf8();
                }
            }
            // Any other escaped character, quotes and backslashes too, is itself
            _ => result.push(next),
        }
    }

    (result, errors)
}

/// Merges adjacent text tokens and adjacent attribute value text tokens.
/// This matches Angular's `mergeTextTokens()` function.
fn merge_text_tokens(src_tokens: Vec<HtmlToken>) -> Vec<HtmlToken> {
    let mut dst_tokens: Vec<HtmlToken> = Vec::new();

    for token in src_tokens {
        let should_merge = match dst_tokens.last() {
            Some(last) => {
                (last.token_type == HtmlTokenType::Text && token.token_type == HtmlTokenType::Text)
                    || (last.token_type == HtmlTokenType::AttrValueText
                        && token.token_type == HtmlTokenType::AttrValueText)
            }
            None => false,
        };

        if should_merge {
            // Merge with the last token
            // Safety: should_merge is only true if dst_tokens.last() returned Some
            if let Some(last) = dst_tokens.last_mut() {
                if let Some(last_part) = last.parts.first_mut() {
                    if let Some(token_part) = token.parts.first() {
                        last_part.push_str(token_part);
                    }
                }
                last.end = token.end;
            }
        } else {
            dst_tokens.push(token);
        }
    }

    dst_tokens
}

/// Result of tokenizing HTML.
pub struct HtmlTokenizeResult {
    /// The tokens.
    pub tokens: Vec<HtmlToken>,
    /// Any errors.
    pub errors: Vec<HtmlTokenError>,
}

/// A tokenization error.
#[derive(Debug, Clone)]
pub struct HtmlTokenError {
    /// The error message.
    pub msg: String,
    /// The position (line, column) where the error occurred.
    pub position: (u32, u32),
    /// The byte offset where the error occurred. `position` is a `(line, column)`
    /// pair, which the parser must not read as a source span.
    pub offset: u32,
    /// The byte offset where the error's span ends (`offset` for an empty span).
    pub end: u32,
}

/// HTML template lexer.
pub struct HtmlLexer<'a> {
    /// The source text.
    input: &'a str,
    /// The input length (in bytes).
    length: u32,
    /// The current position.
    index: u32,
    /// Current line number (0-based).
    line: u32,
    /// Current column number (0-based).
    column: u32,
    /// The generated tokens.
    tokens: Vec<HtmlToken>,
    /// Errors.
    errors: Vec<HtmlTokenError>,
    /// Interpolation config.
    interpolation_start: &'a str,
    /// Interpolation config.
    interpolation_end: &'a str,
    /// Block nesting depth.
    block_depth: u32,
    /// Enable selectorless components/directives.
    selectorless_enabled: bool,
    /// Enable ICU/expansion form tokenization (for i18n plural/select).
    tokenize_icu: bool,
    /// Stack to track expansion form/case nesting.
    /// Values are HtmlTokenType::ExpansionFormStart or HtmlTokenType::ExpansionCaseExpStart.
    expansion_case_stack: Vec<HtmlTokenType>,
    /// Set when reading a start tag stopped partway, as when something throws out of Angular's
    /// `_consumeTagOpen`: the caller then ends the tag without looking for its `>`. The tag is left as
    /// it is when a quoted attribute value runs to the end of the input or the cursor moves onto a bad
    /// escape, and it is marked incomplete when an entity in an attribute value has an error or a
    /// namespace prefix has no name after it.
    tag_stopped: bool,
    /// The error of the last `scan_entity` call, if any.
    entity_error: Option<EntityError>,
    /// Enable escape sequence processing (for inline template strings).
    escaped_string: bool,
    /// Enable block tokenization (default: true).
    /// When enabled, standalone `}` characters become BLOCK_CLOSE tokens.
    tokenize_blocks: bool,
    /// Enable @let tokenization (default: true).
    /// When disabled, @let is treated as text or incomplete block.
    tokenize_let: bool,
    /// Characters to consider as leading trivia (for source map optimization).
    leading_trivia_chars: Option<Vec<char>>,
    /// Range start position (for processing a sub-range of input).
    range_start_pos: u32,
    /// Range end position.
    range_end_pos: u32,
    /// In an escaped string, the byte offsets right after each line continuation the cursor skips, in order.
    /// Angular's cursor reads the character there as is: an escape starting there is not decoded.
    continuation_ends: Vec<usize>,
    /// Where the texts `recover_at_bad_escape` emitted start.
    recovered_texts: Vec<u32>,
    /// Line offset for range mode.
    range_line_offset: u32,
    /// Column offset for range mode.
    range_col_offset: u32,
}

impl<'a> HtmlLexer<'a> {
    /// Creates a new HTML lexer.
    pub fn new(input: &'a str) -> Self {
        let length = input.len() as u32;
        Self {
            input,
            length,
            index: 0,
            line: 0,
            column: 0,
            tokens: Vec::new(),
            errors: Vec::new(),
            interpolation_start: "{{",
            interpolation_end: "}}",
            block_depth: 0,
            selectorless_enabled: false,
            tokenize_icu: false,
            expansion_case_stack: Vec::new(),
            tag_stopped: false,
            entity_error: None,
            escaped_string: false,
            tokenize_blocks: true, // default to true like Angular
            tokenize_let: true,    // default to true like Angular
            leading_trivia_chars: None,
            range_start_pos: 0,
            range_end_pos: length,
            continuation_ends: Vec::new(),
            recovered_texts: Vec::new(),
            range_line_offset: 0,
            range_col_offset: 0,
        }
    }

    /// Sets the interpolation delimiters.
    pub fn with_interpolation(mut self, start: &'a str, end: &'a str) -> Self {
        self.interpolation_start = start;
        self.interpolation_end = end;
        self
    }

    /// Enables selectorless components/directives.
    pub fn with_selectorless(mut self, enabled: bool) -> Self {
        self.selectorless_enabled = enabled;
        self
    }

    /// Enables ICU/expansion form tokenization (for i18n plural/select).
    pub fn with_expansion_forms(mut self, enabled: bool) -> Self {
        self.tokenize_icu = enabled;
        self
    }

    /// Enables escape sequence processing (for inline template strings).
    pub fn with_escaped_string(mut self, enabled: bool) -> Self {
        self.escaped_string = enabled;
        self
    }

    /// Enables or disables block tokenization.
    pub fn with_blocks(mut self, enabled: bool) -> Self {
        self.tokenize_blocks = enabled;
        self
    }

    /// Enables or disables @let tokenization.
    pub fn with_let(mut self, enabled: bool) -> Self {
        self.tokenize_let = enabled;
        self
    }

    /// Sets the leading trivia characters for source map optimization.
    pub fn with_leading_trivia_chars(mut self, chars: Vec<char>) -> Self {
        self.leading_trivia_chars = Some(chars);
        self
    }

    /// Sets the range of input to process.
    /// This allows tokenizing a sub-range of the input with correct line/column tracking.
    pub fn with_range(
        mut self,
        start_pos: u32,
        end_pos: u32,
        start_line: u32,
        start_col: u32,
    ) -> Self {
        self.range_start_pos = start_pos;
        self.range_end_pos = end_pos.min(self.length);
        self.range_line_offset = start_line;
        self.range_col_offset = start_col;
        // Set initial position to start of range
        self.index = start_pos;
        self.line = start_line;
        self.column = start_col;
        // Update length to range end
        self.length = self.range_end_pos;
        self
    }

    /// Calculates the start position after skipping leading trivia characters.
    /// Returns (adjusted_start, full_start) where:
    /// - adjusted_start: position after skipping trivia (used for actual token start)
    /// - full_start: original position before trivia (for source maps), None if same as adjusted
    fn calculate_start_with_trivia(&self, original_start: u32, end: u32) -> (u32, Option<u32>) {
        if let Some(ref trivia_chars) = self.leading_trivia_chars {
            let mut adjusted_start = original_start;
            // Advance past trivia characters from the token start
            for ch in self.input[original_start as usize..end as usize].chars() {
                if trivia_chars.contains(&ch) {
                    adjusted_start += ch.len_utf8() as u32;
                } else {
                    break;
                }
            }
            if adjusted_start != original_start {
                return (adjusted_start, Some(original_start));
            }
        }
        (original_start, None)
    }

    /// Checks if a character can start a selectorless name (uppercase letter or underscore).
    fn is_selectorless_name_start(ch: char) -> bool {
        ch == '_' || ch.is_ascii_uppercase()
    }

    /// Checks if a character can be part of a selectorless name.
    fn is_selectorless_name_char(ch: char) -> bool {
        ch.is_ascii_alphanumeric() || ch == '_'
    }

    /// Tokenizes the input.
    pub fn tokenize(mut self) -> HtmlTokenizeResult {
        self.find_line_continuations();
        self.skip_line_continuation();
        // Like Angular's loop, stop at a NUL, raw or escaped: its cursor peeks one as `$EOF`.
        while self.index < self.length && self.peek() != chars::EOF {
            self.scan_token();
        }

        self.tokens.push(HtmlToken::empty(HtmlTokenType::Eof, self.index, self.index));

        let mut tokens = std::mem::take(&mut self.tokens);

        // Process escape sequences if enabled
        if self.escaped_string {
            // (message, offset): positions are worked out once all are known, in one pass.
            let mut errors_to_add: Vec<(String, u32)> = Vec::new();
            // The errors the lexer already reported, without the expansion form hint: the escape pass finds some of
            // them again.
            let reported: std::collections::HashSet<(u32, &str)> = self
                .errors
                .iter()
                .map(|e| (e.offset, e.msg.strip_suffix(ICU_HINT).unwrap_or(&e.msg)))
                .collect();
            let mut cut_short_token = None;
            // Angular's `_processCarriageReturns` runs on the decoded text of text, attribute values, raw text and
            // interpolation expressions; not on an ICU's switch value and type, which are raw text too.
            let processes_crs: Vec<bool> = tokens
                .iter()
                .enumerate()
                .map(|(i, token)| {
                    let before = |n: usize| i.checked_sub(n).map(|j| tokens[j].token_type);
                    match token.token_type {
                        HtmlTokenType::Text
                        | HtmlTokenType::AttrValueText
                        | HtmlTokenType::EscapableRawText
                        | HtmlTokenType::Interpolation
                        | HtmlTokenType::AttrValueInterpolation => true,
                        HtmlTokenType::RawText => {
                            let icu_switch = before(1) == Some(HtmlTokenType::ExpansionFormStart);
                            let icu_type = before(1) == Some(HtmlTokenType::RawText)
                                && before(2) == Some(HtmlTokenType::ExpansionFormStart);
                            !icu_switch && !icu_type
                        }
                        _ => false,
                    }
                })
                .collect();

            'tokens: for (token_idx, token) in tokens.iter_mut().enumerate() {
                // Where each part starts: at the token start, but the content of an interpolation, a processing
                // instruction or a doctype after its start marker and a line continuation there, where the cursor
                // moves to past the marker's characters (any of them may be an escape). Angular's cursor reads the
                // character after a line continuation as is.
                let start = token.effective_full_start() as usize;
                let (content_idx, marker_chars) = match token.token_type {
                    HtmlTokenType::Interpolation | HtmlTokenType::AttrValueInterpolation => {
                        (1, token.parts.first().map_or(0, String::len))
                    }
                    HtmlTokenType::ProcessingInstruction
                    | HtmlTokenType::DocType
                    | HtmlTokenType::InElementComment => (0, 2),
                    _ => (0, 0),
                };
                let mut content_start = start;
                for _ in 0..marker_chars {
                    if content_start < self.length as usize {
                        content_start = self.next_cursor_pos(content_start);
                    }
                }
                // The prefix of a tag or attribute name starts where the cursor starts the name: at the start of an
                // attribute name, after the `<` of an open tag, after the `</` of a closing tag and the whitespace
                // after it. The name starts there too, or where the cursor moves to past the prefix and its `:`.
                let name_start = match token.token_type {
                    HtmlTokenType::AttrName => Some(start),
                    HtmlTokenType::TagOpenStart | HtmlTokenType::IncompleteTagOpen
                        if start < self.length as usize =>
                    {
                        Some(self.next_cursor_pos(start))
                    }
                    HtmlTokenType::TagClose => Some(self.tag_close_name_start(start)),
                    _ => None,
                };
                let prefix_len = token.parts.first().map_or(0, String::len);
                // Process escape sequences in token parts
                for (part_idx, part) in token.parts.iter_mut().enumerate() {
                    let part_start = match name_start {
                        Some(at)
                            if part_idx == 1
                                && prefix_len > 0
                                && at + prefix_len < self.length as usize =>
                        {
                            self.next_cursor_pos(at + prefix_len)
                        }
                        Some(at) => at,
                        None if part_idx == content_idx => content_start,
                        None => start,
                    };
                    // The input from the part on, when the part is a slice of it. (The closing tag of raw text has the
                    // name of its open tag, which may not be there.)
                    let rest = self
                        .input
                        .get(part_start..self.length as usize)
                        .filter(|rest| rest.starts_with(part.as_str()));
                    let first_raw =
                        part.starts_with('\\') && self.reads_raw_at(part_start) && rest.is_some();
                    let (processed, errs) =
                        process_escape_sequences(rest.unwrap_or(part), part.len(), first_raw);
                    *part = if processes_crs[token_idx] && part_idx == content_idx {
                        normalize_line_endings(&processed)
                    } else if token.token_type == HtmlTokenType::ExpansionCaseValue {
                        // Angular trims the characters its cursor read, with JavaScript's `trim`.
                        js_trim(&processed).to_string()
                    } else {
                        processed
                    };
                    // An escape cut short by the end of the input throws an EOF error there in Angular, which may be
                    // the one the lexer reports: the token is lost, and the input ends.
                    let mut cut_short = false;
                    for (msg, offset) in errs {
                        let offset = if msg == EOF_ERROR {
                            cut_short = true;
                            token.end
                        } else {
                            u32::try_from(part_start + offset).unwrap_or(token.end)
                        };
                        if !reported.contains(&(offset, msg.as_str())) {
                            errors_to_add.push((msg, offset));
                        }
                    }
                    if cut_short {
                        cut_short_token = Some((token_idx, token.end));
                        break 'tokens;
                    }
                }
            }

            if let Some((idx, end)) = cut_short_token {
                let cut = &tokens[idx];
                let (cut_text, cut_start) = (cut.token_type == HtmlTokenType::Text, cut.start);
                tokens.truncate(idx);
                // The text Angular lost began earlier: after an entity or interpolation, or at the backslash its cursor
                // peeked after an earlier bad escape.
                if cut_text
                    && tokens.last().is_some_and(|t| {
                        t.token_type == HtmlTokenType::Text
                            && t.end == cut_start
                            && (t.start == t.end || self.recovered_texts.contains(&t.start))
                    })
                {
                    tokens.pop();
                }
                tokens.push(HtmlToken::empty(HtmlTokenType::Eof, end, end));
            }
            let offsets: Vec<u32> = errors_to_add.iter().map(|&(_, offset)| offset).collect();
            let positions = offsets_to_positions(self.input, &offsets);
            self.errors.extend(errors_to_add.into_iter().zip(positions).map(
                |((msg, offset), position)| HtmlTokenError { msg, position, offset, end: offset },
            ));
            // In the order Angular's cursor meets them.
            self.errors.sort_by_key(|error| error.offset);
        }

        // The raw text of a comment or CDATA section the input ends in, which Angular's `_consumeRawText` never makes.
        // Dropped here, not in `scan_comment` / `scan_cdata`, so the escape pass above still reports its errors.
        if let [.., before, raw, eof] = tokens.as_slice()
            && matches!(before.token_type, HtmlTokenType::CommentStart | HtmlTokenType::CdataStart)
            && raw.token_type == HtmlTokenType::RawText
            && eof.token_type == HtmlTokenType::Eof
        {
            tokens.remove(tokens.len() - 2);
        }

        // Merge adjacent text tokens (Angular does this to combine empty text tokens with adjacent text)
        HtmlTokenizeResult { tokens: merge_text_tokens(tokens), errors: self.errors }
    }

    /// The character at byte `pos` when it is ASCII and no backslash, which starts an escape. Most characters of a
    /// template are, and the cursor reads such a character as it is.
    #[inline]
    fn plain_char_at(&self, pos: usize) -> Option<char> {
        if pos >= self.length as usize {
            return None;
        }
        self.input
            .as_bytes()
            .get(pos)
            .filter(|&&byte| byte.is_ascii() && byte != b'\\')
            .map(|&byte| byte.into())
    }

    /// Peeks at the raw current character (no escape processing).
    fn raw_peek(&self) -> char {
        if let Some(ch) = self.plain_char_at(self.index as usize) {
            return ch;
        }
        if self.index >= self.length {
            chars::EOF
        } else {
            self.input[self.index as usize..].chars().next().unwrap_or(chars::EOF)
        }
    }

    /// Peeks at the current character (handles escape sequences when escaped_string is true).
    #[inline]
    fn peek(&self) -> char {
        self.cursor_char_at(self.index as usize)
    }

    /// The character the cursor reads at byte `pos`: an escape is decoded, unless it starts right after a line
    /// continuation.
    #[inline]
    fn cursor_char_at(&self, pos: usize) -> char {
        self.plain_char_at(pos).unwrap_or_else(|| self.decoded_char_at(pos))
    }

    /// [`Self::cursor_char_at`] for any character.
    fn decoded_char_at(&self, pos: usize) -> char {
        let ch = self.input.get(pos..self.length as usize).and_then(|s| s.chars().next());
        let Some(ch) = ch else { return chars::EOF };
        if !self.escaped_string || ch != '\\' || self.reads_raw_at(pos) {
            return ch;
        }
        if let Some((ch, _)) = self.code_point_escape_at(pos) {
            return ch;
        }
        // Look ahead to see what character is being escaped
        let next = self.input[(pos + 1)..].chars().next().unwrap_or(chars::EOF);
        Self::unescape_char(next)
    }

    /// Whether a line continuation (a backslash and a CR or LF) starts at byte `pos` of an escaped string.
    fn is_line_continuation_at(&self, pos: usize) -> bool {
        self.escaped_string
            && pos + 1 < self.length as usize
            && self.input.as_bytes()[pos] == b'\\'
            && matches!(self.input.as_bytes()[pos + 1], b'\n' | b'\r')
    }

    /// Normalizes the line endings of token text, but only outside an escaped string: there, the escape pass does it
    /// once the escapes are decoded, as Angular's `_processCarriageReturns` runs on the characters its cursor reads.
    fn normalize_plain_line_endings(&self, text: &str) -> String {
        if self.escaped_string { text.to_string() } else { normalize_line_endings(text) }
    }

    /// Pushes the attribute value text from `start` to `end`, with its line endings normalized.
    fn push_attr_value_text(&mut self, start: u32, end: u32) {
        let text = &self.input[start as usize..end as usize];
        let normalized = self.normalize_plain_line_endings(text);
        self.tokens.push(HtmlToken::new(
            HtmlTokenType::AttrValueText,
            vec![normalized],
            start,
            end,
        ));
    }

    /// Marks the last open tag or component start token as incomplete.
    fn mark_tag_incomplete(&mut self) {
        for token in self.tokens.iter_mut().rev() {
            if token.token_type == HtmlTokenType::TagOpenStart {
                token.token_type = HtmlTokenType::IncompleteTagOpen;
                break;
            }
            if token.token_type == HtmlTokenType::ComponentOpenStart {
                token.token_type = HtmlTokenType::IncompleteComponentOpen;
                break;
            }
        }
    }

    /// Where the cursor starts the name of the closing tag at byte `start`: past the `</` and the whitespace after it.
    fn tag_close_name_start(&self, start: usize) -> usize {
        let mut pos = start;
        for _ in 0..2 {
            if pos < self.length as usize {
                pos = self.next_cursor_pos(pos);
            }
        }
        while pos < self.length as usize && chars::is_whitespace(self.cursor_char_at(pos)) {
            pos = self.next_cursor_pos(pos);
        }
        pos
    }

    /// The characters the cursor reads from byte `start` to `end`, as Angular's `getChars`. A bad escape or one cut
    /// short reads as U+FFFD: the entity scan, its only user, stops before either.
    fn cursor_text(&self, start: u32, end: u32) -> String {
        if !self.escaped_string {
            return self.input[start as usize..end as usize].to_string();
        }
        let mut text = String::new();
        let mut pos = start as usize;
        while pos < end as usize {
            text.push(self.cursor_char_at(pos));
            pos = self.next_cursor_pos(pos);
        }
        text
    }

    /// Whether the cursor reads the character at byte `pos` as is: it comes right after a line continuation.
    fn reads_raw_at(&self, pos: usize) -> bool {
        self.continuation_ends.binary_search(&pos).is_ok()
    }

    /// The byte after the cursor character at `pos`: a whole escape, unless it is read as is.
    fn cursor_char_end(&self, pos: usize) -> usize {
        if self.plain_char_at(pos).is_some() {
            return pos + 1;
        }
        let ch = self.input[pos..].chars().next().unwrap_or(chars::EOF);
        if !self.escaped_string || ch != '\\' || self.reads_raw_at(pos) {
            return pos + ch.len_utf8();
        }
        if let Some((_, len)) = self.code_point_escape_at(pos) {
            return pos + len;
        }
        let escaped = self.input.get(pos + 1..self.length as usize).and_then(|s| s.chars().next());
        pos + 1 + escaped.map_or(0, char::len_utf8)
    }

    /// The byte the cursor moves to from `pos`, past a line continuation it lands on, as Angular's
    /// `EscapedCharacterCursor` skips one (a backslash and one CR or LF).
    fn next_cursor_pos(&self, pos: usize) -> usize {
        let next = self.cursor_char_end(pos);
        if self.is_line_continuation_at(next) { next + 2 } else { next }
    }

    /// Records where the line continuations the cursor skips end, walking the input as the cursor does.
    fn find_line_continuations(&mut self) {
        if !self.escaped_string {
            return;
        }
        let mut pos = self.index as usize;
        loop {
            if self.is_line_continuation_at(pos) {
                pos += 2;
                self.continuation_ends.push(pos);
            }
            if pos >= self.length as usize {
                break;
            }
            pos = self.cursor_char_end(pos);
        }
    }

    /// Skips a line continuation at the cursor, as Angular's cursor does when it lands on one.
    fn skip_line_continuation(&mut self) {
        let pos = self.index as usize;
        if self.is_line_continuation_at(pos) {
            self.index += 2;
            // As Angular's cursor: the backslash is a column, an LF a new line, a CR neither
            if self.input.as_bytes()[pos + 1] == b'\n' {
                self.line += 1;
                self.column = 0;
            } else {
                self.column += 1;
            }
        }
    }

    /// Returns the unescaped character for an escape sequence.
    fn unescape_char(ch: char) -> char {
        match ch {
            'n' => '\n',
            'r' => '\r',
            't' => '\t',
            'v' => '\x0B', // vertical tab
            'b' => '\x08', // backspace
            'f' => '\x0C', // form feed
            // For quotes and backslash, just return the character itself
            '"' | '\'' | '\\' => ch,
            // For any other escaped character, return it as-is
            _ => ch,
        }
    }

    /// A code-point escape at byte `pos` (a backslash), read as one character by `code_point_escape_value_at`.
    /// Returns the character and the escape's length in bytes; none for any other escape.
    ///
    /// NUL reads as `chars::EOF`, as Angular's cursor peeks it, so a scan stops there where Angular's does, even when
    /// the end of the input cuts it short. An escape with no digits, any other one cut short, or a surrogate reads as
    /// U+FFFD, which is no structural character: the escape stays inside its token, whose text
    /// `process_escape_sequences` decodes, reporting the invalid ones.
    fn code_point_escape_at(&self, pos: usize) -> Option<(char, usize)> {
        let (value, len) = self.code_point_escape_value_at(pos)?;
        let ch = value.and_then(char::from_u32);
        Some((ch.unwrap_or(char::REPLACEMENT_CHARACTER), len))
    }

    /// A code-point escape at byte `pos` (a backslash), with the length Angular's `EscapedCharacterCursor` gives it
    /// (see `code_point_escape`). Returns the code point (none when the digits are NaN or the escape is cut short by
    /// the end of the input, but NUL, which Angular's cursor peeks there too) and the escape's length in bytes; none
    /// for any other escape.
    ///
    /// The digits are read like JavaScript's `parseInt`, so `\u{41zz}` is `A`.
    fn code_point_escape_value_at(&self, pos: usize) -> Option<(Option<u32>, usize)> {
        let escape = code_point_escape(self.input.get(pos..)?)?;
        Some((escape.value.filter(|&v| escape.end == EscapeEnd::Complete || v == 0), escape.len))
    }

    /// Whether the cursor is at a raw or escaped NUL, which Angular's cursor peeks as EOF but can move past.
    /// False at the end of the input, and at a backslash that ends an escaped string: Angular peeks EOF there too,
    /// but moving past it is the end of the input.
    fn at_nul(&self) -> bool {
        let trailing_backslash = self.escaped_string
            && self.index + 1 == self.length
            && self.raw_peek() == '\\'
            && !self.reads_raw_at(self.index as usize);
        self.index < self.length && self.peek() == chars::EOF && !trailing_backslash
    }

    /// The error Angular's `EscapedCharacterCursor` throws when it moves onto the escape at the cursor, if any. It
    /// decodes the escape at once: `\u{` with no `}` after it, `\u` with fewer than 3 UTF-16 units after it and `\x`
    /// with none run into the end of the input, and digits `parseInt` reads as NaN are invalid.
    fn cursor_escape_error(&self) -> Option<EscapeError> {
        self.escape_error_at(self.index as usize)
    }

    /// The error Angular's `EscapedCharacterCursor` throws when it moves onto the escape at byte `pos`, if any (see
    /// `cursor_escape_error`).
    fn escape_error_at(&self, pos: usize) -> Option<EscapeError> {
        if !self.escaped_string {
            return None;
        }
        // Right after a line continuation, the cursor reads a backslash as is: no escape starts there.
        if self.reads_raw_at(pos) {
            return None;
        }
        let escape = code_point_escape(self.input.get(pos..)?)?;
        if escape.end == EscapeEnd::Eof {
            return Some(EscapeError::Eof);
        }
        if escape.value.is_some() {
            return None;
        }
        let at = |offset: usize| u32::try_from(pos + offset).ok();
        Some(EscapeError::InvalidHex {
            digits: at(escape.digits)?,
            end: if escape.end == EscapeEnd::Complete { at(escape.len) } else { None },
        })
    }

    /// Whether the cursor is at a code-point escape that the end of the input cuts short, which it cannot move past.
    fn at_escape_cut_short(&self) -> bool {
        self.escaped_string
            && !self.reads_raw_at(self.index as usize)
            && self
                .input
                .get(self.index as usize..)
                .and_then(code_point_escape)
                .is_some_and(|escape| escape.end != EscapeEnd::Complete)
    }

    /// Moves the cursor to byte `target`, counting lines and columns over the raw characters.
    fn move_raw_to(&mut self, target: u32) {
        let start = self.index as usize;
        let mut chars = self.input[start..].char_indices().peekable();
        while let Some((_, ch)) = chars.next().filter(|&(i, _)| start + i < target as usize) {
            if ch == '\n' || (ch == '\r' && chars.peek().is_none_or(|&(_, next)| next != '\n')) {
                self.line += 1;
                self.column = 0;
            } else if ch != '\r' {
                self.column += 1;
            }
        }
        self.index = target;
    }

    /// Angular's cursor decodes an escape as soon as it moves onto it, so a bad escape right after the last character
    /// of a token throws before the token is emitted. Returns whether the cursor is at one, after recovering like
    /// Angular's `tokenize`: it reports the error and, for invalid digits, reads the escape as a `\` (the cursor still
    /// peeks the backslash, then moves on from the escape's end): as text, or between the cases of an expansion form
    /// as the start of a case value, which the cursor then reads from the backslash. Otherwise, the input ends.
    fn recover_at_bad_escape(&mut self) -> bool {
        let Some(error) = self.cursor_escape_error() else { return false };
        let start = self.index;
        if let EscapeError::InvalidHex { digits, end } = error {
            let (line, column) = (self.line, self.column);
            self.move_raw_to(digits);
            self.error("Invalid hexadecimal escape sequence");
            if end.is_some() && self.tokenize_icu && self.is_in_expansion_form() {
                // The escape pass decodes the case value, reading the escape as a `\` again.
                self.index = start;
                self.line = line;
                self.column = column;
                return true;
            }
            if let Some(end) = end {
                self.move_raw_to(end);
                // An escaped backslash, which the escape pass after tokenizing reads as `\`.
                self.tokens.push(HtmlToken::with_part(HtmlTokenType::Text, "\\\\", start, end));
                self.recovered_texts.push(start);
                return true;
            }
        }
        self.move_raw_to(self.length);
        self.error("Unexpected character \"EOF\"");
        true
    }

    /// Peeks at a character at offset from current position.
    /// Note: offset is in characters, not bytes.
    /// When escaped_string is true, this accounts for escape sequences.
    fn peek_at(&self, offset: u32) -> char {
        if self.index >= self.length {
            return chars::EOF;
        }
        if self.escaped_string {
            let mut pos = self.index as usize;
            for _ in 0..offset {
                if pos >= self.length as usize {
                    break;
                }
                pos = self.next_cursor_pos(pos);
            }
            self.cursor_char_at(pos)
        } else {
            self.input[self.index as usize..].chars().nth(offset as usize).unwrap_or(chars::EOF)
        }
    }

    /// Advances the index and returns the current character, then skips a line continuation the cursor lands on.
    fn advance(&mut self) -> char {
        if let Some(ch) = self.plain_char_at(self.index as usize)
            && !matches!(ch, '\n' | '\r')
        {
            self.index += 1;
            self.column += 1;
            self.skip_line_continuation();
            return ch;
        }
        if self.index >= self.length {
            return chars::EOF;
        }

        let raw_ch = self.raw_peek();
        let pos = self.index as usize;

        // Handle escape sequences when escaped_string is true (not right after a line continuation)
        let ch = if self.escaped_string && raw_ch == '\\' && !self.reads_raw_at(pos) {
            if pos + 1 >= self.length as usize {
                // Backslash at end of input - just advance past it
                self.index += 1;
                self.column += 1;
                '\\'
            } else if let Some((ch, len)) = self.code_point_escape_at(pos) {
                // A code-point escape is one character, as in Angular's cursor
                let len = u32::try_from(len).unwrap_or(self.length);
                self.index += len;
                self.column += len;
                ch
            } else {
                // Otherwise skip the backslash and the escaped character
                let next = self.input[pos + 1..].chars().next().unwrap_or(chars::EOF);
                self.index = u32::try_from(pos + 1 + next.len_utf8()).unwrap_or(self.length);
                self.column += 2;
                Self::unescape_char(next)
            }
        } else if raw_ch == '\n' {
            self.index += 1;
            self.line += 1;
            self.column = 0;
            raw_ch
        } else if raw_ch == '\r' {
            // CR can be standalone or part of CRLF; either is one newline
            let crlf =
                self.input.get(pos + 1..self.length as usize).is_some_and(|s| s.starts_with('\n'));
            self.index += if crlf { 2 } else { 1 };
            self.line += 1;
            self.column = 0;
            if crlf { '\n' } else { '\r' }
        } else {
            self.index = u32::try_from(pos + raw_ch.len_utf8()).unwrap_or(self.length);
            self.column += 1;
            raw_ch
        };
        self.skip_line_continuation();
        ch
    }

    /// Checks if the input starts with the given string at current position.
    fn starts_with(&self, s: &str) -> bool {
        if self.escaped_string {
            // Through the cursor, so an escaped `<` or `{` counts, as in Angular's `_attemptStr`
            let mut pos = self.index as usize;
            return s.chars().all(|ch| {
                let matches = self.cursor_char_at(pos) == ch;
                if matches && pos < self.length as usize {
                    pos = self.next_cursor_pos(pos);
                }
                matches
            });
        }
        self.input[self.index as usize..].starts_with(s)
    }

    /// Angular's `_unexpectedCharacterErrorMsg` for the character at the cursor. A NUL, raw or escaped, is `EOF`,
    /// as Angular's cursor peeks it.
    fn unexpected_character_message(&self) -> String {
        if self.index >= self.length || self.peek() == chars::EOF {
            "Unexpected character \"EOF\"".to_string()
        } else {
            format!("Unexpected character \"{}\"", self.peek())
        }
    }

    /// Reports an error at the current position.
    fn error(&mut self, msg: &str) {
        self.push_error(msg.to_string(), (self.line, self.column), self.index, self.index);
    }

    /// Reports an error. As Angular's `_createError`, an error inside an expansion
    /// form (between its cases) tells how to escape a `{`.
    fn push_error(&mut self, mut msg: String, position: (u32, u32), offset: u32, end: u32) {
        if self.is_in_expansion_form() {
            msg.push_str(ICU_HINT);
        }
        self.errors.push(HtmlTokenError { msg, position, offset, end });
    }

    /// Checks if the current position is the start of a supported block.
    /// A block starts with `@` followed by a supported block keyword.
    fn is_block_start(&self) -> bool {
        // A plain prefix match, as Angular's `_isBlockStart` (`_peekStr`): `@iffy`
        // starts a block named `iffy`, which the parser reports as incomplete.
        self.peek() == '@'
            && SUPPORTED_BLOCKS
                .iter()
                .any(|name| name.chars().zip(1..).all(|(ch, i)| self.peek_at(i) == ch))
    }

    /// Scans a single token.
    fn scan_token(&mut self) {
        let start = self.index;

        // Check for block close (`}`) when tokenizing blocks (but not in expansion form)
        // Angular behavior: standalone `}` becomes BLOCK_CLOSE when:
        // - tokenize_blocks is true (default), AND
        // - We're not inside an expansion case or expansion form
        // (In escaped_string mode the cursor reads a `\u{...}` escape as one character, so a `}` here is a `}`.)
        if self.peek() == '}'
            && self.tokenize_blocks
            && !self.is_in_expansion_case()
            && !self.is_in_expansion_form()
        {
            self.advance();
            self.tokens.push(HtmlToken::empty(HtmlTokenType::BlockClose, start, self.index));
            if self.block_depth > 0 {
                self.block_depth -= 1;
            }
            return;
        }

        // Check for @let declarations (only if tokenize_let is enabled)
        if self.tokenize_let && self.peek() == '@' && self.starts_with("@let") {
            // Angular requires at least one whitespace after `@let`. Any other
            // following character (including EOF) produces INCOMPLETE_LET. It is the one the cursor reads after
            // `@let`, any of which may be an escape.
            if chars::is_whitespace(self.peek_at(4)) {
                self.scan_let_start(start);
            } else {
                // Consume "@let"
                for _ in 0..4 {
                    self.advance();
                }
                self.tokens.push(HtmlToken::with_part(
                    HtmlTokenType::IncompleteLet,
                    "@let",
                    start,
                    self.index,
                ));
            }
            return;
        }

        // Check for block start (@if, @for, etc.)
        // Only match supported block keywords - `@` followed by non-keyword is text
        if self.tokenize_blocks && self.is_block_start() {
            self.scan_block(start);
            return;
        }

        // Check for interpolation
        if self.starts_with(self.interpolation_start) {
            // Emit empty Text token before interpolation, as Angular's `_consumeWithInterpolation` starts one
            // This ensures interpolations are always surrounded by Text tokens for proper parsing
            // (Angular's lexer behavior - empty tokens get filtered at parser level)
            // After a text it is merged into it, which then ends here: past a bad entity that ended the text.
            let needs_text_before = !self.tokens.last().is_some_and(|t| {
                matches!(t.token_type, HtmlTokenType::RawText | HtmlTokenType::EscapableRawText)
            });
            if needs_text_before {
                self.tokens.push(HtmlToken::with_part(HtmlTokenType::Text, "", start, start));
            }
            self.scan_interpolation(start);
            // Emit empty Text token after interpolation
            let after_interp = self.index;
            self.tokens.push(HtmlToken::with_part(
                HtmlTokenType::Text,
                "",
                after_interp,
                after_interp,
            ));
            return;
        }

        // Check for tag - but only if followed by valid tag start character
        // A `<` followed by whitespace or other non-tag characters is just text
        if self.peek() == '<' {
            let next = self.peek_at(1);
            // Valid tag start: `/` (close tag), `!` (comment/doctype/cdata), or a letter.
            // An underscore starts a name only for a selectorless component.
            if next == '/'
                || next == '!'
                || next == '?'
                || next.is_ascii_alphabetic()
                || (next == '_' && self.selectorless_enabled)
            {
                self.scan_tag(start);
                return;
            }
            // Otherwise, treat `<` as start of text
        }

        // Try to tokenize expansion forms (ICU messages) if enabled
        if self.tokenize_icu && self.scan_expansion_form() {
            return;
        }

        // Otherwise, scan text
        self.scan_text(start);
    }

    /// Gets the block name from current position.
    /// This allows capturing names like `@else if`, but not `@ if`.
    /// Matches Angular's `_getBlockName()`.
    fn get_block_name(&mut self) -> String {
        let name_start = self.index;
        let mut spaces_in_name_allowed = false;

        while self.index < self.length {
            let ch = self.peek();
            if chars::is_whitespace(ch) {
                if !spaces_in_name_allowed {
                    break;
                }
                // Whitespace allowed in name - continue
                self.advance();
            } else if chars::is_identifier_part(ch) {
                spaces_in_name_allowed = true;
                self.advance();
            } else {
                // Not whitespace and not identifier char - stop
                break;
            }
        }

        // Normalize whitespace: collapse multiple spaces/tabs into single space.
        // Upstream `_getBlockName` only `.trim()`s, so a name like `else  if`
        // keeps its double space in the "Incomplete block" message, `else\nif`
        // fails its `/^else[^\S\r\n]+if/` else-if pattern (no newline allowed),
        // and `default  never` fails the strict `=== 'default never'` check
        // that accepts `@default never;`. Here they normalize to
        // `else if`/`default never` and are accepted.
        let raw = self.input[name_start as usize..self.index as usize].trim();
        let mut result = String::with_capacity(raw.len());
        let mut prev_was_whitespace = false;
        for ch in raw.chars() {
            if ch.is_whitespace() {
                if !prev_was_whitespace {
                    result.push(' ');
                    prev_was_whitespace = true;
                }
            } else {
                result.push(ch);
                prev_was_whitespace = false;
            }
        }
        result
    }

    /// Scans a block (@if, @for, etc.).
    fn scan_block(&mut self, start: u32) {
        self.advance(); // consume @

        // Read block/keyword name (can include spaces like "else if")
        let name = self.get_block_name();

        // Track the token index so we can modify it to IncompleteBlockOpen if needed
        let token_index = self.tokens.len();
        self.tokens.push(HtmlToken::with_part(
            HtmlTokenType::BlockOpenStart,
            &name,
            start,
            self.index,
        ));

        // Skip whitespace
        self.skip_whitespace();

        // Check for parameters
        let mut params_unclosed = false;
        if self.peek() == '(' {
            self.advance(); // consume (
            if !self.scan_block_parameters() {
                // As Angular, the block start stays a block start without parameters.
                return;
            }
            // Skip whitespace after parameters
            self.skip_whitespace();
            // Expect )
            if self.peek() == ')' {
                self.advance();
            } else {
                // Parameters were not properly closed
                params_unclosed = true;
            }
        }

        // Skip whitespace before {
        self.skip_whitespace();

        // v22: `@default never;` (optionally `@default never(expr);`) is a switch
        // exhaustive check terminated by `;` rather than a `{ ... }` body. Emit
        // BlockOpenEnd + BlockClose so it parses as an empty, self-closed block.
        if !params_unclosed && name == "default never" && self.peek() == ';' {
            let semi = self.index;
            self.advance(); // consume ;
            self.tokens.push(HtmlToken::empty(HtmlTokenType::BlockOpenEnd, semi, self.index));
            self.tokens.push(HtmlToken::empty(HtmlTokenType::BlockClose, self.index, self.index));
            return;
        }

        // Expect { to end the block header
        if !params_unclosed && self.peek() == '{' {
            let brace_start = self.index;
            self.advance();
            self.tokens.push(HtmlToken::empty(
                HtmlTokenType::BlockOpenEnd,
                brace_start,
                self.index,
            ));
            self.block_depth += 1;
        } else if !params_unclosed && self.is_block_start() && (name == "case" || name == "default")
        {
            // Special handling for consecutive @case/@default blocks without braces.
            // Angular allows `@case ('foo') @case ('bar') { ... }` where the first
            // case has no body. We emit BLOCK_OPEN_END and BLOCK_CLOSE to close it.
            let pos = self.index;
            self.tokens.push(HtmlToken::empty(HtmlTokenType::BlockOpenEnd, pos, pos));
            self.tokens.push(HtmlToken::empty(HtmlTokenType::BlockClose, pos, pos));
        } else {
            // Block is incomplete - change token type to IncompleteBlockOpen
            if let Some(token) = self.tokens.get_mut(token_index) {
                token.token_type = HtmlTokenType::IncompleteBlockOpen;
            }
        }
    }

    /// Scans a @let declaration: `@let name = value;`
    fn scan_let_start(&mut self, start: u32) {
        // Consume "@let"
        for _ in 0..4 {
            self.advance();
        }
        // Skip whitespace after `@let`, including newlines. Angular consumes all
        // whitespace between `@let` and the declared name, so `@let\nfoo = ...;` is a
        // valid declaration. Stopping at a newline here misclassified it as incomplete,
        // leaving the value (and any object-literal braces in it) to be re-lexed as
        // block content, which corrupted block nesting.
        while chars::is_whitespace(self.peek()) {
            self.advance();
        }

        // Check if we have valid identifier start
        let first_char = self.peek();
        let is_valid_name_start =
            first_char.is_ascii_alphabetic() || first_char == '_' || first_char == '$';

        // Invalid name start (digit, #, etc.) - emit INCOMPLETE_LET with empty name
        if !is_valid_name_start {
            // Emit INCOMPLETE_LET with empty name
            self.tokens.push(HtmlToken::with_part(
                HtmlTokenType::IncompleteLet,
                "",
                start,
                self.index,
            ));
            return;
        }

        // Read variable name
        let var_name_start = self.index;
        while chars::is_identifier_part(self.peek()) {
            self.advance();
        }
        let var_name = self.input[var_name_start as usize..self.index as usize].to_string();

        // Check for invalid characters after name (backslash, #, newline without =)
        let next = self.peek();
        if next == '\\' || next == '#' {
            // Invalid character after name - emit INCOMPLETE_LET
            self.tokens.push(HtmlToken::with_part(
                HtmlTokenType::IncompleteLet,
                &var_name,
                start,
                self.index,
            ));
            return;
        }

        // Check for newline without = (skip whitespace first to see if there's an =)
        if next == '\n' || next == '\r' {
            let saved_index = self.index;

            // Skip the newline
            self.advance();
            self.skip_whitespace();
            if self.peek() != '=' {
                // No = after whitespace - incomplete
                self.tokens.push(HtmlToken::with_part(
                    HtmlTokenType::IncompleteLet,
                    &var_name,
                    start,
                    saved_index,
                ));
                return;
            }
            // Continue - we found = after newline
        }

        // Save start position for the name token
        let name_end = self.index;

        // Skip whitespace
        self.skip_whitespace();

        // Expect =
        if self.peek() == '=' {
            self.advance();
        } else {
            // No equals sign - emit INCOMPLETE_LET covering "@let <name>",
            // like Angular (upstream marks the same start token incomplete,
            // so its span ends at the name, not at the skipped whitespace).
            self.tokens.push(HtmlToken::with_part(
                HtmlTokenType::IncompleteLet,
                &var_name,
                start,
                name_end,
            ));
            return;
        }

        // Skip whitespace after =
        self.skip_whitespace();

        // Read value expression until `;` - need to handle quotes
        let value_start = self.index;
        let mut in_quote: Option<char> = None;
        let mut found_semicolon = false;

        while self.index < self.length {
            let ch = self.peek();

            // Handle escape sequences in quotes
            if in_quote.is_some() && ch == '\\' {
                self.advance(); // skip backslash
                if self.index < self.length {
                    self.advance(); // skip escaped char
                }
                continue;
            }

            // Track quote state
            if let Some(quote_char) = in_quote {
                if ch == quote_char {
                    in_quote = None;
                }
                self.advance();
                continue;
            }

            // Check for quote start
            if ch == '"' || ch == '\'' || ch == '`' {
                in_quote = Some(ch);
                self.advance();
                continue;
            }

            // Semicolon ALWAYS ends the value (even if brackets are unbalanced)
            // But only if we're not inside a string
            if ch == ';' && in_quote.is_none() {
                found_semicolon = true;
                break;
            }

            // EOF ends the value. A `<` does not (`@let a = b < c;`): like Angular's
            // `_consumeLetDeclarationValue`, only a semicolon outside quotes ends it.
            if ch == chars::EOF {
                break;
            }

            self.advance();
        }

        // An unclosed quote: Angular's cursor throws at the end of the input, which
        // drops the value and leaves the start token as it is.
        if in_quote.is_some() {
            self.error("Unexpected character \"EOF\"");
            self.tokens.push(HtmlToken::with_part(
                HtmlTokenType::LetStart,
                &var_name,
                start,
                name_end,
            ));
            return;
        }

        let value_end = self.index;
        // Preserve whitespace in value (don't trim)
        let value = self.input[value_start as usize..value_end as usize].to_string();

        // Emit tokens based on whether we found a semicolon
        if found_semicolon {
            // Complete declaration: LET_START, LET_VALUE, LET_END
            self.tokens.push(HtmlToken::with_part(
                HtmlTokenType::LetStart,
                &var_name,
                start,
                name_end,
            ));
            self.tokens.push(HtmlToken::with_part(
                HtmlTokenType::LetValue,
                &value,
                value_start,
                value_end,
            ));
            let semi_start = self.index;
            self.advance();
            self.tokens.push(HtmlToken::empty(HtmlTokenType::LetEnd, semi_start, self.index));
        } else {
            // Incomplete declaration: INCOMPLETE_LET, LET_VALUE. Like Angular, the
            // INCOMPLETE_LET span runs to the end of the consumed value.
            self.tokens.push(HtmlToken::with_part(
                HtmlTokenType::IncompleteLet,
                &var_name,
                start,
                value_end,
            ));
            self.tokens.push(HtmlToken::with_part(
                HtmlTokenType::LetValue,
                &value,
                value_start,
                value_end,
            ));
        }
    }

    /// Scans block parameters inside `(...)`, as Angular's `_consumeBlockParameters`.
    ///
    /// A parameter runs up to a `;` outside quotes (even inside parentheses) or up to
    /// an unbalanced `)`, and keeps its text as written, trailing whitespace included.
    /// Whitespace and `;` between parameters are skipped. Returns `false` when the end
    /// of the input is reached inside a quote or right after a `\\`: Angular's cursor
    /// throws there, so the parameter is dropped and the block start is left as it is.
    fn scan_block_parameters(&mut self) -> bool {
        self.skip_block_parameter_separators();

        while self.index < self.length && self.peek() != ')' && self.peek() != chars::EOF {
            let param_start = self.index;
            let mut in_quote: Option<char> = None;
            let mut open_parens = 0u32;

            loop {
                if self.index >= self.length {
                    if in_quote.is_none() {
                        break;
                    }
                    self.error("Unexpected character \"EOF\"");
                    return false;
                }
                let ch = self.peek();
                // A NUL ends the parameter, but not inside a quote, as in Angular.
                if in_quote.is_none() && (ch == ';' || ch == chars::EOF) {
                    break;
                }
                if ch == '\\' {
                    self.advance();
                    if self.index >= self.length {
                        self.error("Unexpected character \"EOF\"");
                        return false;
                    }
                } else if Some(ch) == in_quote {
                    in_quote = None;
                } else if in_quote.is_none() && (ch == '"' || ch == '\'' || ch == '`') {
                    // `chars.isQuote` includes the backtick.
                    in_quote = Some(ch);
                } else if in_quote.is_none() && ch == '(' {
                    open_parens += 1;
                } else if in_quote.is_none() && ch == ')' {
                    if open_parens == 0 {
                        break;
                    }
                    open_parens -= 1;
                }
                self.advance();
            }

            let param_text = &self.input[param_start as usize..self.index as usize];
            self.tokens.push(HtmlToken::with_part(
                HtmlTokenType::BlockParameter,
                param_text,
                param_start,
                self.index,
            ));

            self.skip_block_parameter_separators();
        }
        true
    }

    /// Skips whitespace and `;` (Angular's `isBlockParameterChar` stops at anything else).
    fn skip_block_parameter_separators(&mut self) {
        while self.index < self.length && (self.peek() == ';' || chars::is_whitespace(self.peek()))
        {
            self.advance();
        }
    }

    /// Advances while `pred` holds for the character the cursor peeks (never past a NUL or the end of the input).
    /// Returns whether the cursor stopped at a bad escape instead, which Angular's cursor throws for: the token being
    /// read is dropped, and the lexer recovers as Angular's `tokenize` does (see `recover_at_bad_escape`).
    fn advance_while_no_bad_escape(&mut self, pred: impl Fn(char) -> bool) -> bool {
        loop {
            if self.recover_at_bad_escape() {
                return true;
            }
            let ch = self.peek();
            if ch == chars::EOF || !pred(ch) {
                return false;
            }
            self.advance();
        }
    }

    /// Skips whitespace characters.
    fn skip_whitespace(&mut self) {
        while chars::is_whitespace(self.peek()) {
            self.advance();
        }
    }

    /// Checks if the current position is the start of a tag
    /// (opening/closing/comments/cdata/etc).
    fn is_tag_start(&self) -> bool {
        if self.peek() == '<' {
            let next = self.peek_at(1);
            // If the next character is alphabetic, !, / or ? then it is a tag start
            next.is_ascii_alphabetic() || next == '/' || next == '!' || next == '?'
        } else {
            false
        }
    }

    /// Scans an interpolation.
    fn scan_interpolation(&mut self, start: u32) {
        // Skip start delimiter
        for _ in 0..self.interpolation_start.len() {
            self.advance();
        }

        // Find end delimiter, handling quoted strings and comments
        // Angular behavior:
        // - `}}` ends the interpolation unless we're inside a quoted string
        // - `//` starts a comment that lasts until `}}` (quotes in comments are ignored)
        // - Mismatched quotes will capture everything up to EOF
        let expr_start = self.index;
        let mut in_quote: Option<char> = None;
        let mut in_comment = false;

        // A NUL ends the interpolation, even inside a quote, as in Angular.
        while self.index < self.length && self.peek() != chars::EOF {
            let ch = self.peek();

            // Check for tag start - break out of interpolation
            // (This is for backward compatibility with Angular's behavior)
            if self.is_tag_start() {
                // End interpolation token without the closing marker
                let expr = &self.input[expr_start as usize..self.index as usize];
                let normalized_expr = self.normalize_plain_line_endings(expr);
                let parts = vec![self.interpolation_start.to_string(), normalized_expr];
                self.tokens.push(HtmlToken::new(
                    HtmlTokenType::Interpolation,
                    parts,
                    start,
                    self.index,
                ));
                return;
            }

            // When not in a quote, check for end delimiter first
            // (comments don't prevent }} from ending the interpolation)
            if in_quote.is_none() && self.starts_with(self.interpolation_end) {
                break;
            }

            // Handle escape sequences - skip the escaped char
            if ch == '\\' {
                self.advance(); // skip backslash
                if self.index < self.length {
                    self.advance(); // skip escaped char
                }
                continue;
            }

            // If we're in a quote, check for quote end
            if let Some(quote_char) = in_quote {
                if ch == quote_char {
                    in_quote = None;
                }
                self.advance();
                continue;
            }

            // Not in a quote - check for // comment start
            // (once in comment, quotes are ignored until we hit }})
            if !in_comment && self.starts_with("//") {
                in_comment = true;
                self.advance();
                self.advance();
                // Like Angular, also take the character after `//` before checking again.
                if self.peek() == '\\' {
                    self.advance();
                }
                self.advance();
                continue;
            }

            // Check for quote start (only when not in a comment)
            if !in_comment && (ch == '"' || ch == '\'' || ch == '`') {
                in_quote = Some(ch);
                self.advance();
                continue;
            }

            self.advance();
        }

        let expr = &self.input[expr_start as usize..self.index as usize];

        // Skip end delimiter if present
        let has_end = self.starts_with(self.interpolation_end);
        if has_end {
            for _ in 0..self.interpolation_end.len() {
                self.advance();
            }
        }

        // Create interpolation token with parts: [startMarker, expression, endMarker]
        // Normalize line endings in the expression (CRLF -> LF, CR -> LF)
        let normalized_expr = self.normalize_plain_line_endings(expr);
        let parts = if has_end {
            vec![
                self.interpolation_start.to_string(),
                normalized_expr,
                self.interpolation_end.to_string(),
            ]
        } else {
            vec![self.interpolation_start.to_string(), normalized_expr]
        };

        self.tokens.push(HtmlToken::new(HtmlTokenType::Interpolation, parts, start, self.index));
    }

    /// Scans a tag.
    fn scan_tag(&mut self, start: u32) {
        self.advance(); // consume <

        // Check for closing tag
        if self.peek() == '/' {
            self.advance();
            self.scan_close_tag(start);
            return;
        }

        // Check for a processing instruction
        if self.peek() == '?' {
            self.advance();
            self.scan_processing_instruction(start);
            return;
        }

        // As Angular's `tokenize`: after `<!`, a `[` starts a CDATA section, a `-` a comment, and anything else a
        // DOCTYPE.
        if self.peek() == '!' {
            match self.peek_at(1) {
                '-' if self.starts_with("!--") => self.scan_comment(start),
                '[' if self.starts_with("![CDATA[") => self.scan_cdata(start),
                '-' | '[' => {
                    // Angular's `_requireCharCode('-')` or `_requireStr('CDATA[')` throws at the character after the
                    // `<!-` or `<![`, and the text goes on from there: the `<!-` or `<![` is lost.
                    self.advance();
                    self.advance();
                    self.error(&self.unexpected_character_message());
                }
                _ => self.scan_doctype(start),
            }
            return;
        }

        // Regular opening tag
        self.scan_open_tag(start);
    }

    /// Scans an opening tag: `<tagname attrs>`
    fn scan_open_tag(&mut self, start: u32) {
        // Check for selectorless component tag
        if self.selectorless_enabled && Self::is_selectorless_name_start(self.peek()) {
            self.scan_component_open(start);
            return;
        }

        // Scan tag name
        let Some((prefix, name)) = self.scan_tag_name() else { return };

        if name.is_empty() && !prefix.is_empty() {
            // `<a:` with no name: Angular's `_consumePrefixAndName` throws before the open tag token is made, and
            // `_consumeTagOpen` emits a text `<` up to where it stopped instead.
            self.tokens.push(HtmlToken::with_part(HtmlTokenType::Text, "<", start, self.index));
            return;
        }

        if name.is_empty() {
            // Incomplete tag
            self.tokens.push(HtmlToken::with_prefix_name(
                HtmlTokenType::IncompleteTagOpen,
                &prefix,
                &name,
                start,
                self.index,
            ));
            return;
        }

        // TAG_OPEN_START token spans from < to end of tag name
        self.tokens.push(HtmlToken::with_prefix_name(
            HtmlTokenType::TagOpenStart,
            &prefix,
            &name,
            start,
            self.index,
        ));

        // Scan attributes (with directive support if selectorless is enabled)
        self.scan_attributes();
        if std::mem::take(&mut self.tag_stopped) {
            return;
        }

        // Check for tag close
        self.skip_whitespace();

        let is_void = self.peek() == '/' && self.peek_at(1) == '>';
        if is_void {
            // As Angular's `_consumeTagOpenEnd`, the token starts after the `/`: it is only the `>`.
            self.advance();
            let close_start = self.index;
            self.advance();
            if self.recover_at_bad_escape() {
                return;
            }
            self.tokens.push(HtmlToken::empty(
                HtmlTokenType::TagOpenEndVoid,
                close_start,
                self.index,
            ));
        } else if self.peek() == '>' {
            let close_start = self.index;
            self.advance();
            // Moving past the `>` onto a bad escape throws before the end token is made, out of `_consumeTagOpen`:
            // what follows is read as text, raw text tags too.
            if self.recover_at_bad_escape() {
                return;
            }
            self.tokens.push(HtmlToken::empty(HtmlTokenType::TagOpenEnd, close_start, self.index));

            // Check if this tag has raw or escapable raw text content
            // Use get_html_tag_definition().get_content_type(prefix) to handle
            // namespace-aware content types (e.g., svg:title is parsable, html:title is escapable raw)
            let lower_name = name.to_lowercase();
            let ns_prefix = if prefix.is_empty() { None } else { Some(prefix.as_str()) };
            let content_type = get_html_tag_definition(&lower_name).get_content_type(ns_prefix);
            match content_type {
                TagContentType::RawText => {
                    self.scan_raw_text_with_tag_close(&prefix, &name, false);
                }
                TagContentType::EscapableRawText => {
                    self.scan_raw_text_with_tag_close(&prefix, &name, true);
                }
                TagContentType::Parsable => {
                    // Normal parsable content, no special handling needed
                }
            }
        } else if self.peek() == '/' {
            // `/` without `>` following - Angular consumes the `/` and fails on `>`
            // which marks the tag as incomplete
            self.advance(); // consume the `/`
            // Moving onto a bad escape throws out of `_consumeTagOpen`, the tag left as it is.
            if self.recover_at_bad_escape() {
                return;
            }
            // Mark tag as incomplete
            self.mark_tag_incomplete();
        } else if self.peek() == '<' || self.peek() == chars::EOF {
            // Incomplete tag - find the most recent TAG_OPEN_START token and modify it
            // We need to search backwards because there may be attribute tokens after it
            for token in self.tokens.iter_mut().rev() {
                if token.token_type == HtmlTokenType::TagOpenStart {
                    token.token_type = HtmlTokenType::IncompleteTagOpen;
                    break;
                }
            }
        }
    }

    /// Scans raw text content until the closing tag.
    /// For RAW_TEXT (script/style): entities are NOT decoded.
    /// For ESCAPABLE_RAW_TEXT (title/textarea): entities ARE decoded.
    ///
    /// `tag_name` is the opening tag's local name as written. The closing tag is
    /// matched against it ignoring case — upstream uses `closingTagName =
    /// parts[1]` for ordinary elements — and the close token is emitted with the
    /// opening tag's `[prefix, name]` parts, so `</script>` closes the element
    /// named `:svg:script`.
    fn scan_raw_text_with_tag_close(
        &mut self,
        prefix: &str,
        tag_name: &str,
        consume_entities: bool,
    ) {
        let token_type =
            if consume_entities { HtmlTokenType::EscapableRawText } else { HtmlTokenType::RawText };

        let content_start = self.index;
        let mut text_start = self.index;

        loop {
            // Check if we're at the closing tag
            if self.peek() == '<' && self.peek_at(1) == '/' {
                // Check if the closing tag matches our tag name (case-insensitive)
                let saved_index = self.index;
                let saved_line = self.line;
                let saved_column = self.column;

                self.advance(); // <
                self.advance(); // /
                self.skip_whitespace();

                let close_tag_start = self.index;
                while !chars::is_whitespace(self.peek())
                    && self.peek() != '>'
                    && self.peek() != chars::EOF
                {
                    self.advance();
                }
                let close_tag_name = &self.input[close_tag_start as usize..self.index as usize];
                let closes_tag = close_tag_name.eq_ignore_ascii_case(tag_name);

                self.skip_whitespace();

                if closes_tag && self.peek() == '>' {
                    // Found the closing tag - emit any accumulated content
                    if consume_entities {
                        // For escapable raw text, Angular ALWAYS emits a text token, even if empty.
                        // This ensures entities are surrounded by text tokens.
                        let text = &self.input[text_start as usize..saved_index as usize];
                        let normalized = self.normalize_plain_line_endings(text);
                        self.tokens.push(HtmlToken::with_part(
                            token_type,
                            &normalized,
                            text_start,
                            saved_index,
                        ));
                    } else {
                        // For raw text, only emit if there is actual content
                        if content_start < saved_index {
                            let content = &self.input[content_start as usize..saved_index as usize];
                            let normalized = self.normalize_plain_line_endings(content);
                            self.tokens.push(HtmlToken::with_part(
                                token_type,
                                &normalized,
                                content_start,
                                saved_index,
                            ));
                        }
                    }

                    // Emit the closing tag with the opening tag's parts, like
                    // upstream's `_endToken(openToken.parts)`.
                    self.advance(); // consume >
                    self.tokens.push(HtmlToken::with_prefix_name(
                        HtmlTokenType::TagClose,
                        prefix,
                        tag_name,
                        saved_index,
                        self.index,
                    ));
                    return;
                } else {
                    // Not the matching closing tag - revert and include in content
                    self.index = saved_index;
                    self.line = saved_line;
                    self.column = saved_column;
                }
            }

            // Raw text reads through a NUL, as Angular's `_consumeRawText` does.
            if self.index >= self.length {
                // Angular's cursor throws at the end of the input before the end tag.
                self.error("Unexpected character \"EOF\"");
                // End of input - emit what we have (if non-empty)
                if consume_entities {
                    if text_start < self.index {
                        let text = &self.input[text_start as usize..self.index as usize];
                        let normalized = self.normalize_plain_line_endings(text);
                        self.tokens.push(HtmlToken::with_part(
                            token_type,
                            &normalized,
                            text_start,
                            self.index,
                        ));
                    }
                } else if content_start < self.index {
                    let content = &self.input[content_start as usize..self.index as usize];
                    let normalized = self.normalize_plain_line_endings(content);
                    self.tokens.push(HtmlToken::with_part(
                        token_type,
                        &normalized,
                        content_start,
                        self.index,
                    ));
                }
                return;
            }

            // Handle entities for escapable raw text
            if consume_entities && self.peek() == '&' {
                // Angular's lexer ALWAYS emits a text token before a valid entity, even if empty.
                // This ensures entities are surrounded by text tokens (like interpolations).
                // We emit the text token first, then try to scan the entity.
                // If entity scanning fails, we pop the text token and treat & as regular text.
                let text = &self.input[text_start as usize..self.index as usize];
                let normalized = self.normalize_plain_line_endings(text);
                self.tokens.push(HtmlToken::with_part(
                    token_type,
                    &normalized,
                    text_start,
                    self.index,
                ));

                // Try to scan entity
                if self.scan_entity() {
                    // Entity was emitted, start new token position after entity
                    text_start = self.index;
                } else if let Some(error) = self.entity_error.take() {
                    // Angular reads the raw text after the `try` of `_consumeTagOpen`: the error reaches `tokenize`,
                    // which reports it (`scan_entity` did) and goes on from where the entity stopped, outside the raw
                    // text. The text before the entity is kept.
                    let (EntityError::At(index, line, column)
                    | EntityError::Eof(index, line, column)
                    | EntityError::BadEscape(index, line, column)) = error;
                    self.index = index;
                    self.line = line;
                    self.column = column;
                    if matches!(error, EntityError::BadEscape(..)) {
                        self.recover_at_bad_escape();
                    }
                    return;
                } else {
                    // Not a valid entity - pop the text token we just emitted and
                    // treat & as regular text. scan_entity() has reverted index to &.
                    self.tokens.pop();
                    // Just advance past & and continue accumulating text
                    self.advance();
                }
            } else {
                self.advance();
            }
        }
    }

    /// Scans a selectorless component opening tag: `<MyComp attrs>`
    fn scan_component_open(&mut self, start: u32) {
        // Scan component name (starts with uppercase or underscore)
        let (component_name, prefix, tag_name) = self.scan_component_name();

        if component_name.is_empty() {
            // Incomplete component
            self.tokens.push(HtmlToken::new(
                HtmlTokenType::IncompleteComponentOpen,
                vec![component_name, prefix, tag_name],
                start,
                self.index,
            ));
            return;
        }

        // COMPONENT_OPEN_START token
        self.tokens.push(HtmlToken::new(
            HtmlTokenType::ComponentOpenStart,
            vec![component_name.clone(), prefix.clone(), tag_name.clone()],
            start,
            self.index,
        ));

        // Scan attributes (with directive support)
        self.scan_attributes();
        if std::mem::take(&mut self.tag_stopped) {
            return;
        }

        // Check for component close
        self.skip_whitespace();

        if self.peek() == '/' && self.peek_at(1) == '>' {
            // The token is only the `>`, as for an element.
            self.advance();
            let close_start = self.index;
            self.advance();
            self.tokens.push(HtmlToken::empty(
                HtmlTokenType::ComponentOpenEndVoid,
                close_start,
                self.index,
            ));
        } else if self.peek() == '>' {
            let close_start = self.index;
            self.advance();
            self.tokens.push(HtmlToken::empty(
                HtmlTokenType::ComponentOpenEnd,
                close_start,
                self.index,
            ));

            // Check if the tag suffix indicates raw or escapable raw text
            // For component tags like <MyComp:script> or <MyComp:title>
            // But NOT when there's a namespace prefix like svg: or math:
            // Use get_html_tag_definition().get_content_type(prefix) to handle
            // namespace-aware content types (e.g., svg:title is parsable, html:title is escapable raw)
            let lower_tag = tag_name.to_lowercase();
            let ns_prefix = if prefix.is_empty() { None } else { Some(prefix.as_str()) };
            let content_type = get_html_tag_definition(&lower_tag).get_content_type(ns_prefix);
            match content_type {
                TagContentType::RawText => {
                    self.scan_component_raw_text(&component_name, &prefix, &tag_name, false);
                }
                TagContentType::EscapableRawText => {
                    self.scan_component_raw_text(&component_name, &prefix, &tag_name, true);
                }
                TagContentType::Parsable => {
                    // Normal parsable content, no special handling needed
                }
            }
        } else if self.peek() == '<' || self.peek() == chars::EOF {
            // Incomplete component - find the most recent COMPONENT_OPEN_START token
            for token in self.tokens.iter_mut().rev() {
                if token.token_type == HtmlTokenType::ComponentOpenStart {
                    token.token_type = HtmlTokenType::IncompleteComponentOpen;
                    break;
                }
            }
        }
    }

    /// Scans raw text content for a component until its closing tag.
    fn scan_component_raw_text(
        &mut self,
        component_name: &str,
        prefix: &str,
        tag_name: &str,
        consume_entities: bool,
    ) {
        let token_type =
            if consume_entities { HtmlTokenType::EscapableRawText } else { HtmlTokenType::RawText };

        let content_start = self.index;

        loop {
            // Check if we're at the closing tag
            if self.peek() == '<' && self.peek_at(1) == '/' {
                let saved_index = self.index;

                self.advance(); // <
                self.advance(); // /
                self.skip_whitespace();

                // Check if closing tag matches: </ComponentName:prefix:tag> or </ComponentName:tag>
                let close_name_start = self.index;
                while !chars::is_whitespace(self.peek())
                    && self.peek() != '>'
                    && self.peek() != chars::EOF
                {
                    self.advance();
                }
                let close_name = &self.input[close_name_start as usize..self.index as usize];

                // Build the expected closing tag name
                let expected_close = if prefix.is_empty() {
                    format!("{}:{}", component_name, tag_name)
                } else {
                    format!("{}:{}:{}", component_name, prefix, tag_name)
                };

                self.skip_whitespace();

                // Upstream `_consumeRawTextWithTagClose` matches the close with
                // `_attemptStrCaseInsensitive` for components too.
                if close_name.eq_ignore_ascii_case(&expected_close) && self.peek() == '>' {
                    // Found the closing tag - emit content
                    let content = &self.input[content_start as usize..saved_index as usize];
                    let normalized = self.normalize_plain_line_endings(content);
                    self.tokens.push(HtmlToken::with_part(
                        token_type,
                        &normalized,
                        content_start,
                        saved_index,
                    ));

                    // Emit the closing component tag
                    self.advance(); // consume >
                    self.tokens.push(HtmlToken::new(
                        HtmlTokenType::ComponentClose,
                        vec![component_name.to_string(), prefix.to_string(), tag_name.to_string()],
                        saved_index,
                        self.index,
                    ));
                    return;
                }

                // Not our closing tag - continue scanning
            }

            if self.index >= self.length {
                // EOF reached - emit whatever content we have
                let content = &self.input[content_start as usize..self.index as usize];
                let normalized = self.normalize_plain_line_endings(content);
                self.tokens.push(HtmlToken::with_part(
                    token_type,
                    &normalized,
                    content_start,
                    self.index,
                ));
                return;
            }

            self.advance();
        }
    }

    /// Scans a component name with optional namespace and tag name.
    /// Returns (component_name, prefix, tag_name).
    /// Format: ComponentName[:prefix:tagname] or ComponentName[:tagname]
    fn scan_component_name(&mut self) -> (String, String, String) {
        self.skip_whitespace();

        // Scan component name (uppercase/underscore start, alphanumeric/_)
        let name_start = self.index;
        while Self::is_selectorless_name_char(self.peek()) {
            self.advance();
        }
        let component_name = self.input[name_start as usize..self.index as usize].to_string();

        // Check for colon (indicates prefix:tagname or tagname)
        if self.peek() == ':' {
            self.advance(); // consume first ':'

            // Scan next part
            let part1_start = self.index;
            while !chars::is_whitespace(self.peek())
                && self.peek() != '>'
                && self.peek() != '/'
                && self.peek() != '<'
                && self.peek() != ':'
                && self.peek() != chars::EOF
            {
                self.advance();
            }
            let part1 = self.input[part1_start as usize..self.index as usize].to_string();

            // Check for another colon (prefix:tagname)
            if self.peek() == ':' {
                self.advance(); // consume second ':'

                let part2_start = self.index;
                while !chars::is_whitespace(self.peek())
                    && self.peek() != '>'
                    && self.peek() != '/'
                    && self.peek() != '<'
                    && self.peek() != chars::EOF
                {
                    self.advance();
                }
                let part2 = self.input[part2_start as usize..self.index as usize].to_string();

                (component_name, part1, part2)
            } else {
                // Just tagname, no prefix
                (component_name, String::new(), part1)
            }
        } else {
            (component_name, String::new(), String::new())
        }
    }

    /// Scans a closing tag: `</tagname>`
    fn scan_close_tag(&mut self, start: u32) {
        // Check for selectorless component close
        if self.selectorless_enabled && Self::is_selectorless_name_start(self.peek()) {
            let (component_name, prefix, tag_name) = self.scan_component_name();

            // Skip whitespace
            self.skip_whitespace();

            // Check for missing >
            if self.peek() != '>' {
                self.push_error(
                    "Unexpected character \"EOF\"".to_string(),
                    (self.line, self.column),
                    self.index,
                    self.index,
                );
            } else {
                self.advance();
            }

            self.tokens.push(HtmlToken::new(
                HtmlTokenType::ComponentClose,
                vec![component_name, prefix, tag_name],
                start,
                self.index,
            ));
            return;
        }

        // As Angular's `_consumeTagClose`: whitespace, the name up to `isNameEnd` (so `=` and quotes end it too) and
        // whitespace. Its cursor throws when it moves onto a bad escape anywhere in the end tag, which drops it.
        if self.advance_while_no_bad_escape(chars::is_whitespace) {
            return;
        }
        let name_start = self.index;
        if self.advance_while_no_bad_escape(|ch| !Self::is_name_end(ch)) {
            return;
        }
        let (prefix, name) = self.split_prefix(name_start, self.index);
        let (prefix, name) = (prefix.to_string(), name.to_string());

        // An empty name is allowed (`</>`), as in Angular's `_consumeTagClose`, but not after a prefix: `</a:>` is
        // an error at the character after the `:`, and the end tag is dropped.
        if !prefix.is_empty() && name.is_empty() {
            self.error(&self.unexpected_character_message());
            return;
        }
        if self.advance_while_no_bad_escape(chars::is_whitespace) {
            return;
        }

        // A missing `>` is an error at the character found instead, and the end tag
        // is dropped, as Angular's `_requireCharCode` throws out of `_consumeTagClose`.
        if self.peek() != '>' {
            self.error(&self.unexpected_character_message());
            return;
        }
        self.advance();
        // Angular drops the end tag when its cursor moves past the `>` onto a bad escape.
        if self.recover_at_bad_escape() {
            return;
        }

        self.tokens.push(HtmlToken::with_prefix_name(
            HtmlTokenType::TagClose,
            &prefix,
            &name,
            start,
            self.index,
        ));
    }

    /// Splits the tag or attribute name from byte `start` to `end` into its namespace prefix and name, as Angular's
    /// `_consumePrefixAndName` (with `isPrefixEnd`) reads it: the prefix is the run of ASCII letters and digits the
    /// cursor reads at the start, and only counts when a `:` follows it. So `xlink:href` has the prefix `xlink`, while
    /// `a-b:c`, `(window:click)`, `on-window:click` and `[attr.x:y]` have none. An escaped `:` or letter counts, a `:`
    /// inside an escape (the digits of `\x4:`) does not. Both are slices of the input, the name starting where the
    /// cursor moves to past the `:`.
    fn split_prefix(&self, start: u32, end: u32) -> (&'a str, &'a str) {
        let (start, end) = (start as usize, end as usize);
        let mut pos = start;
        while pos < end {
            let ch = self.cursor_char_at(pos);
            if ch == ':' && pos > start {
                return (
                    &self.input[start..pos],
                    &self.input[self.next_cursor_pos(pos).min(end)..end],
                );
            }
            if !ch.is_ascii_alphanumeric() {
                break;
            }
            pos = self.next_cursor_pos(pos);
        }
        ("", &self.input[start..end])
    }

    /// Whether `ch` ends a tag or attribute name, as Angular's `isNameEnd`.
    fn is_name_end(ch: char) -> bool {
        chars::is_whitespace(ch) || matches!(ch, '>' | '<' | '/' | '\'' | '"' | '=' | chars::EOF)
    }

    /// Scans the name (with optional namespace prefix) of an open tag. As Angular's `_consumeTagOpenStart`, it ends
    /// where `isNameEnd` does: a quote or `=` ends it too. None when the cursor moved onto a bad escape in it, which
    /// it throws for out of `_consumeTagOpen`: the tag is lost (see `recover_at_bad_escape`).
    fn scan_tag_name(&mut self) -> Option<(String, String)> {
        self.skip_whitespace();

        let name_start = self.index;
        if self.advance_while_no_bad_escape(|ch| !Self::is_name_end(ch)) {
            return None;
        }

        // Split off the namespace prefix
        let (prefix, name) = self.split_prefix(name_start, self.index);
        Some((prefix.to_string(), name.to_string()))
    }

    /// Scans a selectorless directive: @DirectiveName or @DirectiveName(attrs)
    fn scan_directive(&mut self) {
        let start = self.index;
        self.advance(); // consume '@'

        // Scan directive name
        let name_start = self.index;
        while Self::is_selectorless_name_char(self.peek()) {
            self.advance();
        }
        let directive_name = self.input[name_start as usize..self.index as usize].to_string();

        // Emit DirectiveName token
        self.tokens.push(HtmlToken::with_part(
            HtmlTokenType::DirectiveName,
            &directive_name,
            start,
            self.index,
        ));

        // Check for directive attributes in parentheses
        if self.peek() == '(' {
            let open_start = self.index;
            self.advance(); // consume '('
            self.tokens.push(HtmlToken::empty(
                HtmlTokenType::DirectiveOpen,
                open_start,
                self.index,
            ));

            // Scan attributes within directive (until closing paren)
            self.scan_directive_attributes();

            // Check for closing paren
            if self.peek() == ')' {
                let close_start = self.index;
                self.advance();
                self.tokens.push(HtmlToken::empty(
                    HtmlTokenType::DirectiveClose,
                    close_start,
                    self.index,
                ));
            }
        }
    }

    /// Scans attributes within a directive (inside parentheses).
    /// This handles Angular binding syntax like `[prop]="value"` and `(event)="handler"`.
    fn scan_directive_attributes(&mut self) {
        loop {
            self.skip_whitespace();

            // Check for end of directive - only stop at a closing paren at depth 0
            if self.peek() == ')' || self.peek() == chars::EOF {
                break;
            }

            // Skip comma separators
            if self.peek() == ',' {
                self.advance();
                continue;
            }

            // Scan attribute name - handle nested brackets for Angular bindings
            let attr_start = self.index;
            let mut bracket_depth = 0;
            let mut paren_depth = 0;
            while self.peek() != chars::EOF {
                let ch = self.peek();

                // Track bracket and parenthesis depth for nested content
                if ch == '[' {
                    bracket_depth += 1;
                } else if ch == ']' {
                    if bracket_depth > 0 {
                        bracket_depth -= 1;
                    } else {
                        // Unmatched ], stop
                        break;
                    }
                } else if ch == '(' {
                    paren_depth += 1;
                } else if ch == ')' {
                    if paren_depth > 0 {
                        paren_depth -= 1;
                    } else {
                        // Unmatched ) at depth 0 means end of directive
                        break;
                    }
                }

                // Only stop at delimiters when not inside brackets/parens
                if bracket_depth == 0 && paren_depth == 0 {
                    if chars::is_whitespace(ch) || ch == '=' || ch == ',' {
                        break;
                    }
                }

                self.advance();
            }

            let attr_name = &self.input[attr_start as usize..self.index as usize];
            if attr_name.is_empty() {
                break;
            }

            let (prefix, name) = self.split_prefix(attr_start, self.index);

            self.tokens.push(HtmlToken::with_prefix_name(
                HtmlTokenType::AttrName,
                prefix,
                name,
                attr_start,
                self.index,
            ));

            self.skip_whitespace();

            // Check for value
            if self.peek() == '=' {
                self.advance();
                self.skip_whitespace();
                self.scan_attribute_value();
                if self.tag_stopped {
                    break;
                }
            }
        }
    }

    /// Scans attributes.
    fn scan_attributes(&mut self) {
        loop {
            self.skip_whitespace();

            // As Angular's `_consumeTagOpen`, a `//` or `/*` here starts a comment, before any attribute ends the tag.
            if self.peek() == '/' && matches!(self.peek_at(1), '/' | '*') {
                self.scan_in_element_comment();
                if self.tag_stopped {
                    return;
                }
                continue;
            }

            // Check for end of tag
            if self.peek() == '>'
                || (self.peek() == '/' && self.peek_at(1) == '>')
                || self.peek() == '<'
                || self.peek() == chars::EOF
            {
                break;
            }

            // Check for quote character in place of attribute name
            // This marks the tag as incomplete and we stop attribute scanning
            if self.peek() == '"' || self.peek() == '\'' {
                // Mark the tag as incomplete by modifying the most recent TAG_OPEN_START
                self.mark_tag_incomplete();
                break;
            }

            // Check for selectorless directive attribute: @DirectiveName
            if self.selectorless_enabled
                && self.peek() == '@'
                && Self::is_selectorless_name_start(self.peek_at(1))
            {
                self.scan_directive();
                if self.tag_stopped {
                    break;
                }
                continue;
            }

            // Scan attribute name - Angular's permissive bracket parsing for Tailwind-style classes
            let attr_start = self.index;
            let starts_with_bracket = self.peek() == '[';
            let mut open_brackets: i32 = 0;

            while self.index < self.length {
                // Moving onto a bad escape throws out of `_consumeTagOpen`: the name is lost, the tag left as it is.
                if self.recover_at_bad_escape() {
                    self.tag_stopped = true;
                    return;
                }
                let ch = self.peek();

                // Track bracket depth (can go negative for mismatched brackets)
                if ch == '[' {
                    open_brackets += 1;
                } else if ch == ']' {
                    open_brackets -= 1;
                }

                // Check stopping conditions based on bracket state
                if starts_with_bracket {
                    // Angular's permissive mode for square-bracketed attributes:
                    // - When brackets are balanced or mismatched (open_brackets <= 0):
                    //   stop at name-end characters (whitespace, =, >, <, /, ', ", EOF)
                    // - When brackets are unbalanced with more opens (open_brackets > 0):
                    //   only stop on newline (interrupts matching), so a NUL is read
                    if open_brackets <= 0 {
                        if Self::is_name_end(ch) {
                            break;
                        }
                    } else {
                        // Inside unbalanced brackets, only newline interrupts
                        if ch == '\n' || ch == '\r' {
                            break;
                        }
                    }
                } else {
                    // Normal attribute name - stop at standard name-end characters
                    if Self::is_name_end(ch) {
                        break;
                    }
                }

                self.advance();
            }

            let attr_full_name = &self.input[attr_start as usize..self.index as usize];
            // Angular's `_consumeAttributeName` lets a name be empty: before an `=`, the attribute has an empty name,
            // as in `<a=b>` or `<div a=b=c>`. The only other name end left here is a `/` not followed by `>`: it ends
            // the attributes, and the caller handles it where it looks for the tag end.
            if attr_full_name.is_empty() && self.peek() != '=' {
                break;
            }

            // If we started with `[` but have unbalanced brackets (open_brackets > 0),
            // the tag is incomplete because a newline interrupted the attribute name
            if starts_with_bracket && open_brackets > 0 {
                // Mark the tag as incomplete
                self.mark_tag_incomplete();
            }

            let (prefix, name) = self.split_prefix(attr_start, self.index);

            // A prefix with no name after it (`b:`) throws in Angular's `_consumePrefixAndName`, which
            // `_consumeTagOpen` catches: the tag is incomplete, and the text goes on after the `:`.
            if !prefix.is_empty() && name.is_empty() {
                self.mark_tag_incomplete();
                self.tag_stopped = true;
                return;
            }

            self.tokens.push(HtmlToken::with_prefix_name(
                HtmlTokenType::AttrName,
                prefix,
                name,
                attr_start,
                self.index,
            ));

            self.skip_whitespace();

            // Check for value
            if self.peek() == '=' {
                self.advance();
                self.skip_whitespace();
                self.scan_attribute_value();
                if self.tag_stopped {
                    break;
                }
            }
        }
    }

    /// Scans a comment in a start tag, as Angular's `_consumeSingleLineComment` (`// ...` up to a newline or the end)
    /// and `_consumeMultiLineComment` (`/* ... */`, or up to the end), then the whitespace after it. The token spans
    /// from the `/` to the end of the content, past the `*/` when there is one. Moving onto a bad escape throws out of
    /// `_consumeTagOpen` before the token is made, the tag left as it is (see `recover_at_bad_escape`).
    fn scan_in_element_comment(&mut self) {
        let start = self.index;
        let multi = self.peek_at(1) == '*';
        for _ in 0..2 {
            self.advance();
            if self.recover_at_bad_escape() {
                self.tag_stopped = true;
                return;
            }
        }
        let content_start = self.index;
        // A NUL, raw or escaped, ends it too: Angular's cursor peeks one as `$EOF`.
        while self.index < self.length && self.peek() != chars::EOF {
            let ch = self.peek();
            if if multi { ch == '*' && self.peek_at(1) == '/' } else { matches!(ch, '\n' | '\r') } {
                break;
            }
            self.advance();
            if self.recover_at_bad_escape() {
                self.tag_stopped = true;
                return;
            }
        }
        let content_end = self.index;
        let content = self.input[content_start as usize..content_end as usize].to_string();
        // As Angular's `_consumeSingleLineComment` makes its token before the whitespace after it is skipped, and
        // `_consumeMultiLineComment` after.
        if !multi {
            self.push_in_element_comment(content, false, start, content_end);
            self.skip_whitespace_in_tag();
            return;
        }
        let mut end = content_end;
        if self.index < self.length && self.peek() == '*' {
            // The whitespace after the `*/` is skipped before the token is made.
            for _ in 0..2 {
                self.advance();
                if self.recover_at_bad_escape() {
                    self.tag_stopped = true;
                    return;
                }
            }
            end = self.index;
            self.skip_whitespace_in_tag();
            if self.tag_stopped {
                return;
            }
        }
        self.push_in_element_comment(content, true, start, end);
    }

    /// Pushes an in-element comment token: its text, then its kind (`multi` or `single`).
    fn push_in_element_comment(&mut self, content: String, multi: bool, start: u32, end: u32) {
        let kind = if multi { "multi" } else { "single" };
        self.tokens.push(HtmlToken::new(
            HtmlTokenType::InElementComment,
            vec![content, kind.to_string()],
            start,
            end,
        ));
    }

    /// Skips whitespace in a start tag. Moving onto a bad escape stops the tag, as in `scan_in_element_comment`.
    fn skip_whitespace_in_tag(&mut self) {
        while chars::is_whitespace(self.peek()) {
            self.advance();
            if self.recover_at_bad_escape() {
                self.tag_stopped = true;
                return;
            }
        }
    }

    /// Scans an attribute value.
    fn scan_attribute_value(&mut self) {
        if self.peek() == '"' || self.peek() == '\'' {
            let quote = self.peek();
            let quote_start = self.index;
            self.advance();
            if self.stop_attr_value_at_bad_escape(self.index, self.index) {
                return;
            }

            // Emit quote token
            self.tokens.push(HtmlToken::with_part(
                HtmlTokenType::AttrQuote,
                if quote == '"' { "\"" } else { "'" },
                quote_start,
                self.index,
            ));

            // Scan value with interpolation support
            self.scan_attribute_value_text(quote);
            if self.tag_stopped {
                return;
            }

            // Closing quote
            if self.peek() == quote {
                let close_quote_start = self.index;
                self.advance();
                if self.stop_attr_value_at_bad_escape(self.index, self.index) {
                    return;
                }
                self.tokens.push(HtmlToken::with_part(
                    HtmlTokenType::AttrQuote,
                    if quote == '"' { "\"" } else { "'" },
                    close_quote_start,
                    self.index,
                ));
            } else {
                // Missing closing quote - report error
                self.error("Unexpected character \"EOF\"");
                self.tag_stopped = true;
            }
        } else {
            // Unquoted value. As Angular's `_consumeWithInterpolation` with `isNameEnd` as the end, it ends at
            // whitespace, `>`, `<`, `/`, a quote, `=` or EOF; an interpolation and an entity may be anywhere in it.
            let mut text_start = self.index;
            // Where the text Angular has ended a token for stops: after an `&` that starts no entity.
            let mut kept_end = text_start;
            while !Self::is_name_end(self.peek()) {
                if self.stop_attr_value_at_bad_escape(text_start, kept_end) {
                    return;
                }
                if self.starts_with(self.interpolation_start) {
                    self.push_attr_value_text(text_start, self.index);
                    if !self.scan_unquoted_value_interpolation() {
                        return;
                    }
                    text_start = self.index;
                    kept_end = text_start;
                    continue;
                }
                if self.peek() != '&' {
                    self.advance();
                    continue;
                }
                let entity_start = self.index;
                if self.scan_entity() {
                    if let Some(entity_token) = self.tokens.pop() {
                        self.push_attr_value_text(text_start, entity_start);
                        self.tokens.push(entity_token);
                        text_start = self.index;
                        kept_end = text_start;
                    }
                } else if self.abort_tag_on_entity_error(text_start, entity_start) {
                    return;
                } else {
                    self.advance();
                    kept_end = self.index;
                }
            }
            // Angular ends the text token it is in, so an empty value has one too.
            self.push_attr_value_text(text_start, self.index);
        }
    }

    /// Scans an interpolation in an unquoted attribute value, as Angular's `_consumeInterpolation` with `isNameEnd`
    /// as the premature end: it stops at the interpolation end, or before a character that ends the value. A
    /// backslash makes it skip the next character, and in a backtick string the interpolation end does not count.
    /// Returns false when it stopped at a bad escape, with the interpolation lost.
    fn scan_unquoted_value_interpolation(&mut self) -> bool {
        let interp_start = self.index;
        for _ in 0..self.interpolation_start.chars().count() {
            self.advance();
        }
        let expr_start = self.index;
        let mut in_quote = false;
        let mut has_end = false;
        let mut expr_end = self.index;
        while !Self::is_name_end(self.peek()) {
            if self.stop_attr_value_at_bad_escape(expr_start, expr_start) {
                return false;
            }
            if !in_quote && self.starts_with(self.interpolation_end) {
                expr_end = self.index;
                for _ in 0..self.interpolation_end.chars().count() {
                    self.advance();
                }
                // Moving past the end onto a bad escape throws before the interpolation token is made.
                if self.stop_attr_value_at_bad_escape(self.index, self.index) {
                    return false;
                }
                has_end = true;
                break;
            }
            let ch = self.advance();
            if ch == '\\' {
                if self.index < self.length {
                    self.advance();
                }
            } else if ch == '`' {
                in_quote = !in_quote;
            }
        }
        if !has_end {
            expr_end = self.index;
        }
        let expr = &self.input[expr_start as usize..expr_end as usize];
        let mut parts =
            vec![self.interpolation_start.to_string(), self.normalize_plain_line_endings(expr)];
        if has_end {
            parts.push(self.interpolation_end.to_string());
        }
        self.tokens.push(HtmlToken::new(
            HtmlTokenType::AttrValueInterpolation,
            parts,
            interp_start,
            self.index,
        ));
        true
    }

    /// In a tag, Angular's cursor throws a `CursorError` when it moves onto a bad escape, which `_consumeTagOpen`
    /// does not catch: the token it is reading is lost, the tag is left as it is, and `tokenize` recovers (see
    /// `recover_at_bad_escape`). Keeps the attribute value text Angular had already ended, from `text_start` to
    /// `kept_end`. Returns whether the cursor was at one.
    fn stop_attr_value_at_bad_escape(&mut self, text_start: u32, kept_end: u32) -> bool {
        if self.cursor_escape_error().is_none() {
            return false;
        }
        if kept_end > text_start {
            let text = &self.input[text_start as usize..kept_end as usize];
            self.tokens.push(HtmlToken::with_part(
                HtmlTokenType::AttrValueText,
                text,
                text_start,
                kept_end,
            ));
        } else if self.tokens.last().is_some_and(|t| {
            t.token_type == HtmlTokenType::AttrValueText
                && t.start == text_start
                && t.end == text_start
        }) {
            // The empty text a quoted value emits after an interpolation or entity, which Angular had not ended.
            self.tokens.pop();
        }
        self.recover_at_bad_escape();
        self.tag_stopped = true;
        true
    }

    /// After a `scan_entity` in an attribute value: when the entity had an error,
    /// Angular's `_consumeTagOpen` catches it, marks the tag incomplete and goes on
    /// after the entity, without reporting it. A `CursorError` (EOF, a bad escape) is
    /// not caught there: it is reported, the tag is left as it is, and lexing goes on
    /// as text from a bad escape. The text before the entity is kept, an empty one too,
    /// as Angular ends that token before it reads the entity. Returns whether the tag
    /// was stopped.
    fn abort_tag_on_entity_error(&mut self, text_start: u32, entity_start: u32) -> bool {
        let Some(error) = self.entity_error.take() else { return false };
        let (EntityError::At(index, line, column)
        | EntityError::Eof(index, line, column)
        | EntityError::BadEscape(index, line, column)) = error;
        let bad_escape = matches!(error, EntityError::BadEscape(..));
        if matches!(error, EntityError::At(..)) {
            // The `ParseError` `scan_entity` reported, which `_consumeTagOpen` drops.
            self.errors.pop();
        }
        self.push_attr_value_text(text_start, entity_start);
        self.index = index;
        self.line = line;
        self.column = column;
        if bad_escape {
            self.recover_at_bad_escape();
        } else if matches!(error, EntityError::At(..)) {
            self.mark_tag_incomplete();
        }
        self.tag_stopped = true;
        true
    }

    /// Scans attribute value text (with interpolation and entity support).
    fn scan_attribute_value_text(&mut self, quote: char) {
        // Check for empty value (immediately at closing quote)
        if self.peek() == quote {
            // Emit empty AttrValueText token for empty attribute values
            self.tokens.push(HtmlToken::with_part(
                HtmlTokenType::AttrValueText,
                "",
                self.index,
                self.index,
            ));
            return;
        }

        let mut text_start = self.index;
        // Where the text Angular has ended a token for stops: after an `&` that starts no entity, which it emits as
        // a text token of its own.
        let mut kept_end = text_start;

        // Only the quote ends the value: like Angular, read a NUL as text (an interpolation still stops there).
        while self.peek() != quote && self.index < self.length {
            if self.stop_attr_value_at_bad_escape(text_start, kept_end) {
                return;
            }
            if self.starts_with(self.interpolation_start) {
                // Emit any accumulated text first (or empty text token if at start of interpolation)
                self.push_attr_value_text(text_start, self.index);

                // Handle interpolation inside attribute value
                let interp_start = self.index;
                for _ in 0..self.interpolation_start.len() {
                    self.advance();
                }

                // Track quote state inside interpolation (Angular's _consumeInterpolation logic)
                let mut in_interp_quote: Option<char> = None;
                let expr_start = self.index;

                // Angular's loop structure:
                // - prematureEndPredicate (attribute quote check) is in the while condition
                // - interpolation end `}}` is only checked when NOT in a quote
                while self.peek() != chars::EOF && self.peek() != quote {
                    if self.stop_attr_value_at_bad_escape(expr_start, expr_start) {
                        return;
                    }
                    // Check for interpolation end ONLY when not in a quote
                    if in_interp_quote.is_none() && self.starts_with(self.interpolation_end) {
                        break;
                    }

                    // Read character and advance (matches Angular's flow)
                    let ch = self.advance();

                    // Handle backslash escapes - ALWAYS skip next char after backslash
                    // This matches Angular's behavior at lines 1222-1224 of lexer.ts
                    if ch == '\\' {
                        if self.index < self.length {
                            self.advance(); // skip escaped char
                        }
                        continue;
                    }

                    // Track quote state
                    if let Some(q) = in_interp_quote {
                        if ch == q {
                            in_interp_quote = None;
                        }
                    } else if ch == '"' || ch == '\'' || ch == '`' {
                        // Entering a new quoted string
                        in_interp_quote = Some(ch);
                    }
                }
                let expr = &self.input[expr_start as usize..self.index as usize];

                let has_end = self.starts_with(self.interpolation_end);
                if has_end {
                    for _ in 0..self.interpolation_end.len() {
                        self.advance();
                    }
                    // Moving past the end onto a bad escape throws before the interpolation token is made.
                    if self.stop_attr_value_at_bad_escape(self.index, self.index) {
                        return;
                    }
                }

                // For interpolations that are cut off by the quote but have the closing marker,
                // include the closing marker in parts
                let parts = if has_end {
                    vec![
                        self.interpolation_start.to_string(),
                        expr.to_string(),
                        self.interpolation_end.to_string(),
                    ]
                } else {
                    vec![self.interpolation_start.to_string(), expr.to_string()]
                };

                self.tokens.push(HtmlToken::new(
                    HtmlTokenType::AttrValueInterpolation,
                    parts,
                    interp_start,
                    self.index,
                ));

                // Emit empty text token after interpolation
                text_start = self.index;
                kept_end = text_start;
                self.tokens.push(HtmlToken::with_part(
                    HtmlTokenType::AttrValueText,
                    "",
                    text_start,
                    text_start,
                ));
            } else if self.peek() == '&' {
                // Try to scan the entity first (without emitting text)
                let entity_start = self.index;
                if self.scan_entity() {
                    // Entity was matched - emit any text before it (may be empty)
                    let text = &self.input[text_start as usize..entity_start as usize];
                    let normalized = self.normalize_plain_line_endings(text);
                    // Insert before the entity token we just added
                    // Safety: scan_entity() pushes a token when returning true
                    if let Some(entity_token) = self.tokens.pop() {
                        self.tokens.push(HtmlToken::with_part(
                            HtmlTokenType::AttrValueText,
                            &normalized,
                            text_start,
                            entity_start,
                        ));
                        self.tokens.push(entity_token);
                        // Emit empty text token after entity
                        text_start = self.index;
                        kept_end = text_start;
                        self.tokens.push(HtmlToken::with_part(
                            HtmlTokenType::AttrValueText,
                            "",
                            text_start,
                            text_start,
                        ));
                    }
                } else if self.abort_tag_on_entity_error(text_start, entity_start) {
                    return;
                } else {
                    // scan_entity reverted, so & is just regular text - advance past it
                    self.advance();
                    kept_end = self.index;
                }
            } else {
                self.advance();
            }
        }

        if self.index >= self.length {
            // No closing quote: Angular's cursor throws at the end of the input before it ends the text token it is
            // in, so the text after the last interpolation, entity or `&` is lost, with the empty token emitted after
            // an interpolation or entity. The bad escapes its cursor read in it are still reported.
            if self.escaped_string {
                let text = &self.input[kept_end as usize..self.index as usize];
                let first_raw = self.reads_raw_at(kept_end as usize);
                let errors: Vec<(String, u32)> =
                    process_escape_sequences(text, text.len(), first_raw)
                        .1
                        .into_iter()
                        .filter(|(msg, _)| msg != EOF_ERROR)
                        .filter_map(|(msg, offset)| {
                            Some((msg, kept_end + u32::try_from(offset).ok()?))
                        })
                        .collect();
                let offsets: Vec<u32> = errors.iter().map(|&(_, offset)| offset).collect();
                let positions = offsets_to_positions(self.input, &offsets);
                for ((msg, offset), position) in errors.into_iter().zip(positions) {
                    self.push_error(msg, position, offset, offset);
                }
            }
            if kept_end > text_start {
                let text = &self.input[text_start as usize..kept_end as usize];
                let normalized = self.normalize_plain_line_endings(text);
                self.tokens.push(HtmlToken::with_part(
                    HtmlTokenType::AttrValueText,
                    &normalized,
                    text_start,
                    kept_end,
                ));
            } else if self.tokens.last().is_some_and(|t| {
                t.token_type == HtmlTokenType::AttrValueText
                    && t.start == text_start
                    && t.end == text_start
            }) {
                self.tokens.pop();
            }
            return;
        }

        // Emit remaining text (only if there's actual content since we already emit empty tokens after interp/entity)
        if self.index > text_start {
            self.push_attr_value_text(text_start, self.index);
        }
    }

    /// Scans a comment.
    fn scan_comment(&mut self, start: u32) {
        // Skip !--
        self.advance();
        self.advance();
        self.advance();

        // Emit COMMENT_START
        self.tokens.push(HtmlToken::empty(HtmlTokenType::CommentStart, start, self.index));

        let content_start = self.index;
        // Angular drops the comment's text when its cursor moves onto a bad escape inside it.
        while !self.starts_with("-->") && self.index < self.length {
            if self.recover_at_bad_escape() {
                return;
            }
            self.advance();
        }
        let content = &self.input[content_start as usize..self.index as usize];
        let normalized_content = self.normalize_plain_line_endings(content);

        // Emit content as RAW_TEXT
        self.tokens.push(HtmlToken::with_part(
            HtmlTokenType::RawText,
            &normalized_content,
            content_start,
            self.index,
        ));

        // Angular's `_readChar` throws at the end of the input before the raw text token is made: it is lost once
        // the escapes in it are read (see `tokenize`).
        if !self.starts_with("-->") {
            self.error("Unexpected character \"EOF\"");
            return;
        }

        // Skip --> and emit COMMENT_END
        let end_start = self.index;
        self.advance();
        self.advance();
        self.advance();
        self.tokens.push(HtmlToken::empty(HtmlTokenType::CommentEnd, end_start, self.index));
    }

    /// Scans a DOCTYPE after `<`, as Angular's `_consumeDocType`: any `<!` that starts no comment or CDATA section,
    /// up to a `>`. Angular drops it when its cursor moves onto a bad escape in it.
    fn scan_doctype(&mut self, start: u32) {
        self.advance(); // Skip '!'
        if self.recover_at_bad_escape() {
            return;
        }

        // Now scan the content until '>'
        let content_start = self.index;
        while self.peek() != '>' && self.index < self.length {
            self.advance();
            if self.recover_at_bad_escape() {
                return;
            }
        }
        let content = &self.input[content_start as usize..self.index as usize];

        if self.peek() != '>' {
            // As Angular's cursor at the end of the input; the DOCTYPE is dropped.
            self.error("Unexpected character \"EOF\"");
            return;
        }
        self.advance();
        if self.recover_at_bad_escape() {
            return;
        }

        self.tokens.push(HtmlToken::with_part(HtmlTokenType::DocType, content, start, self.index));
    }

    /// Scans a processing instruction after `<?`, as Angular's
    /// `_consumeProcessingInstruction`: up to a `?` or `>` outside quotes, then `>`.
    fn scan_processing_instruction(&mut self, start: u32) {
        let content_start = self.index;
        // Angular drops the instruction when its cursor moves onto a bad escape inside it.
        loop {
            if self.recover_at_bad_escape() {
                return;
            }
            if self.index >= self.length || matches!(self.peek(), '?' | '>') || self.at_nul() {
                break;
            }
            let ch = self.peek();
            self.advance();
            if ch == '"' || ch == '\'' || ch == '`' {
                loop {
                    if self.recover_at_bad_escape() {
                        return;
                    }
                    if self.index >= self.length || self.peek() == ch {
                        break;
                    }
                    if self.peek() == '\\' {
                        self.advance();
                        if self.recover_at_bad_escape() {
                            return;
                        }
                    }
                    if self.index < self.length {
                        self.advance();
                    }
                }
                if self.index < self.length {
                    self.advance(); // closing quote
                }
            }
        }
        if self.index >= self.length {
            self.error("Unexpected character \"EOF\"");
            return;
        }
        // At a NUL escape cut short by the end of the input (`\x0`), the cursor cannot move past the end.
        if self.at_escape_cut_short() {
            self.move_raw_to(self.length);
            self.error(EOF_ERROR);
            return;
        }
        let content = self.input[content_start as usize..self.index as usize].to_string();
        // Angular drops the instruction when the cursor moves past its end onto a bad escape.
        let end_char = self.advance();
        if self.recover_at_bad_escape() {
            return;
        }
        if end_char == '?' {
            if self.peek() != '>' {
                self.error(&self.unexpected_character_message());
                return;
            }
            self.advance();
            if self.recover_at_bad_escape() {
                return;
            }
        }
        self.tokens.push(HtmlToken::with_part(
            HtmlTokenType::ProcessingInstruction,
            &content,
            start,
            self.index,
        ));
    }

    /// Scans a CDATA section.
    fn scan_cdata(&mut self, start: u32) {
        // Skip ![CDATA[
        for _ in 0..8 {
            self.advance();
        }

        // Emit CDATA_START
        self.tokens.push(HtmlToken::empty(HtmlTokenType::CdataStart, start, self.index));

        let content_start = self.index;
        while !self.starts_with("]]>") && self.index < self.length {
            self.advance();
        }
        let content = &self.input[content_start as usize..self.index as usize];
        let normalized = self.normalize_plain_line_endings(content);

        // Emit content as RAW_TEXT
        self.tokens.push(HtmlToken::with_part(
            HtmlTokenType::RawText,
            &normalized,
            content_start,
            self.index,
        ));

        // Angular's `_readChar` throws at the end of the input before the raw text token is made: it is lost once
        // the escapes in it are read (see `tokenize`).
        if !self.starts_with("]]>") {
            self.error("Unexpected character \"EOF\"");
            return;
        }

        // Skip ]]> and emit CDATA_END
        let end_start = self.index;
        self.advance();
        self.advance();
        self.advance();
        self.tokens.push(HtmlToken::empty(HtmlTokenType::CdataEnd, end_start, self.index));
    }

    // ========================================================================
    // Expansion Forms (ICU Messages)
    // ========================================================================

    /// Checks if we're currently inside an expansion case (between { and }).
    fn is_in_expansion_case(&self) -> bool {
        !self.expansion_case_stack.is_empty()
            && self
                .expansion_case_stack
                .last()
                .is_some_and(|t| *t == HtmlTokenType::ExpansionCaseExpStart)
    }

    /// Checks if we're currently inside an expansion form.
    fn is_in_expansion_form(&self) -> bool {
        !self.expansion_case_stack.is_empty()
            && self
                .expansion_case_stack
                .last()
                .is_some_and(|t| *t == HtmlTokenType::ExpansionFormStart)
    }

    /// Checks if the current position is the start of an expansion form.
    /// An expansion form starts with `{` but NOT `{{` (interpolation).
    fn is_expansion_form_start(&self) -> bool {
        if self.peek() != '{' {
            return false;
        }
        // Angular's `isExpansionFormStart` tries the interpolation start with `_attemptStr`, which moves the cursor
        // past the `{`: at a bad escape after it, the cursor throws, as it does when a text moves past a `{` there.
        // So outside an expansion form, the `{` is read as text, which ends the same way.
        if self.interpolation_start.len() > 1
            && self.interpolation_start.starts_with('{')
            && !self.is_in_expansion_form()
            && self.escape_error_at(self.next_cursor_pos(self.index as usize)).is_some()
        {
            return false;
        }
        // Check it's not an interpolation start
        !self.starts_with(self.interpolation_start)
    }

    /// Checks if the current character can start an expansion case value.
    fn is_expansion_case_start(&self) -> bool {
        self.peek() != '}'
    }

    /// Attempts to tokenize an expansion form.
    /// Returns true if tokens were emitted.
    fn scan_expansion_form(&mut self) -> bool {
        if self.is_expansion_form_start() {
            self.scan_expansion_form_start();
            return true;
        }

        if self.is_expansion_case_start() && self.is_in_expansion_form() {
            self.scan_expansion_case_start();
            return true;
        }

        if self.peek() == '}' {
            if self.is_in_expansion_case() {
                self.scan_expansion_case_end();
                return true;
            }

            if self.is_in_expansion_form() {
                self.scan_expansion_form_end();
                return true;
            }
        }

        false
    }

    /// Scans the start of an expansion form: `{value, type,`
    fn scan_expansion_form_start(&mut self) {
        let start = self.index;
        self.advance(); // consume '{'
        self.tokens.push(HtmlToken::empty(HtmlTokenType::ExpansionFormStart, start, self.index));

        self.expansion_case_stack.push(HtmlTokenType::ExpansionFormStart);

        // Read the switch value (until comma). As Angular's `_readUntil`, reaching
        // the end is an error, and the token being read is dropped.
        let value_start = self.index;
        let condition = self.read_until(',');
        if self.index >= self.length {
            self.error("Unexpected character \"EOF\"");
            return;
        }
        self.tokens.push(HtmlToken::with_part(
            HtmlTokenType::RawText,
            &condition,
            value_start,
            self.index,
        ));

        self.advance(); // consume ','
        self.skip_whitespace();

        // Read the type (until comma)
        let type_start = self.index;
        let icu_type = self.read_until(',');
        if self.index >= self.length {
            self.error("Unexpected character \"EOF\"");
            return;
        }
        self.tokens.push(HtmlToken::with_part(
            HtmlTokenType::RawText,
            &icu_type,
            type_start,
            self.index,
        ));

        self.advance(); // consume ','
        self.skip_whitespace();
    }

    /// Scans the start of an expansion case: `=value {`
    fn scan_expansion_case_start(&mut self) {
        // Read case value (until '{')
        let value_start = self.index;
        let value = js_trim(&self.read_until('{')).to_string();
        if self.index >= self.length {
            // As Angular's `_readUntil`: the case value token is dropped.
            self.error("Unexpected character \"EOF\"");
            return;
        }
        self.tokens.push(HtmlToken::with_part(
            HtmlTokenType::ExpansionCaseValue,
            &value,
            value_start,
            self.index,
        ));
        self.skip_whitespace();

        // Consume '{'
        let brace_start = self.index;
        if self.peek() == '{' {
            self.advance();
        }
        self.tokens.push(HtmlToken::empty(
            HtmlTokenType::ExpansionCaseExpStart,
            brace_start,
            self.index,
        ));
        self.skip_whitespace();

        self.expansion_case_stack.push(HtmlTokenType::ExpansionCaseExpStart);
    }

    /// Scans the end of an expansion case: `}`
    fn scan_expansion_case_end(&mut self) {
        let start = self.index;
        self.advance(); // consume '}'
        // Angular's cursor throws when it moves past the `}` onto a bad escape: the case is not ended.
        if self.recover_at_bad_escape() {
            return;
        }
        self.tokens.push(HtmlToken::empty(HtmlTokenType::ExpansionCaseExpEnd, start, self.index));
        self.skip_whitespace();

        self.expansion_case_stack.pop();
    }

    /// Scans the end of an expansion form: `}`
    fn scan_expansion_form_end(&mut self) {
        let start = self.index;
        self.advance(); // consume '}'
        // Angular's cursor throws when it moves past the `}` onto a bad escape: the form is not ended.
        if self.recover_at_bad_escape() {
            return;
        }
        self.tokens.push(HtmlToken::empty(HtmlTokenType::ExpansionFormEnd, start, self.index));

        self.expansion_case_stack.pop();
    }

    /// Reads characters until the given terminator (does not consume the terminator).
    /// Like Angular's `_readUntil`, a NUL is read as text.
    fn read_until(&mut self, terminator: char) -> String {
        let start = self.index;
        while self.peek() != terminator && self.index < self.length {
            self.advance();
        }
        self.input[start as usize..self.index as usize].to_string()
    }

    /// Scans text content, handling HTML entities as separate tokens.
    /// Emits empty TEXT tokens around entities for Angular compatibility.
    fn scan_text(&mut self, start: u32) {
        let mut text_start = start;
        let mut had_entity = false;

        loop {
            let ch = self.peek();

            // Stop at EOF
            if ch == chars::EOF {
                break;
            }

            // Stop at `}`:
            // - When blocks are enabled (it becomes BLOCK_CLOSE) - unless we're in expansion
            // - When we're in an expansion case (it ends the case)
            if ch == '}' {
                if self.tokenize_blocks
                    && !self.is_in_expansion_case()
                    && !self.is_in_expansion_form()
                {
                    // `}` becomes BLOCK_CLOSE
                    break;
                }
                if self.tokenize_icu && self.is_in_expansion_case() {
                    // `}` ends the expansion case
                    break;
                }
            }

            // Stop at interpolation start
            if self.starts_with(self.interpolation_start) {
                break;
            }

            // Stop at expansion form start when ICU tokenization is enabled
            if self.tokenize_icu && self.is_expansion_form_start() {
                break;
            }

            // Stop at `@let` (which `scan_token` reads as a declaration or an
            // incomplete one, `a@letter` too) or a block start. As Angular's
            // `_isTextEnd`, only outside expansions: `me@forum.com` in an ICU case
            // is text.
            if ch == '@'
                && self.tokenize_blocks
                && !self.is_in_expansion_case()
                && !self.is_in_expansion_form()
                && ((self.tokenize_let && self.starts_with("@let")) || self.is_block_start())
            {
                break;
            }

            // Handle `<` - only stop if it's a valid tag start
            if ch == '<' {
                let next = self.peek_at(1);
                // Valid tag start: `/` (close tag), `!` (comment/doctype/cdata), `?`
                // (processing instruction), or a letter.
                // Upstream `_isTagStart` has no `_` case, so mid-text `<_C` stays
                // text even in selectorless mode; a component only tokenizes at a
                // token boundary (the dispatch check in `scan_next_token`).
                if next == '/' || next == '!' || next == '?' || next.is_ascii_alphabetic() {
                    break;
                }
                // Otherwise, `<` is just text, continue
            }

            // Handle HTML entities
            if ch == '&' {
                // Try to scan the entity first (without emitting text)
                let entity_start = self.index;
                if self.scan_entity() {
                    // Entity was matched
                    // Safety: scan_entity() pushes a token when returning true
                    if let Some(entity_token) = self.tokens.pop() {
                        if !had_entity {
                            // First entity - emit empty TEXT token at start
                            self.tokens.push(HtmlToken::with_part(
                                HtmlTokenType::Text,
                                "",
                                text_start,
                                text_start,
                            ));
                        }

                        // Emit any text before entity
                        if entity_start > text_start {
                            let text = &self.input[text_start as usize..entity_start as usize];
                            let normalized = self.normalize_plain_line_endings(text);
                            self.tokens.push(HtmlToken::with_part(
                                HtmlTokenType::Text,
                                &normalized,
                                text_start,
                                entity_start,
                            ));
                        }

                        // Emit entity token
                        self.tokens.push(entity_token);

                        // Emit empty TEXT token after entity
                        self.tokens.push(HtmlToken::with_part(
                            HtmlTokenType::Text,
                            "",
                            self.index,
                            self.index,
                        ));

                        text_start = self.index;
                        had_entity = true;
                        continue;
                    }
                }
                if let Some(error) = self.entity_error.take() {
                    // Angular's `_consumeEntity` throws out of the text: the text before the entity is a token (maybe
                    // empty), the characters the entity read are lost, and lexing goes on where its cursor stopped.
                    self.push_text(text_start, entity_start);
                    let (EntityError::At(index, line, column)
                    | EntityError::Eof(index, line, column)
                    | EntityError::BadEscape(index, line, column)) = error;
                    self.index = index;
                    self.line = line;
                    self.column = column;
                    if matches!(error, EntityError::BadEscape(..)) {
                        self.recover_at_bad_escape();
                    }
                    return;
                }
                // If entity parsing failed, scan_entity reverted the index
                // so just advance past the & and treat it as regular text
            }

            self.advance();
        }

        // Emit remaining text
        if self.index > text_start {
            self.push_text(text_start, self.index);
        }
    }

    /// Emits the text from byte `start` to `end` as a text token.
    fn push_text(&mut self, start: u32, end: u32) {
        let text = &self.input[start as usize..end as usize];
        let normalized = self.normalize_plain_line_endings(text);
        // Apply leading trivia calculation for source map accuracy
        let (adjusted_start, full_start) = self.calculate_start_with_trivia(start, end);
        self.tokens.push(HtmlToken::new_with_full_start(
            HtmlTokenType::Text,
            vec![normalized],
            adjusted_start,
            end,
            full_start,
        ));
    }

    /// Scans an HTML entity (numeric or named).
    /// Returns true if an entity was successfully parsed and a token was emitted.
    /// Returns false if no valid entity was found (caller should treat `&` as regular text).
    fn scan_entity(&mut self) -> bool {
        self.entity_error = None;
        let start = self.index;
        let start_line = self.line;
        let start_col = self.column;
        // Moves past a character, but stops at a bad escape: Angular's cursor throws out of `_consumeEntity` there.
        macro_rules! advance {
            () => {
                match self.advance_in_entity() {
                    Some(ch) => ch,
                    None => {
                        self.index = start;
                        self.line = start_line;
                        self.column = start_col;
                        return false;
                    }
                }
            };
        }
        advance!(); // consume '&'

        if self.peek() == '#' {
            // Numeric entity: &#123; or &#x7B;
            advance!(); // consume '#'
            let is_hex = self.peek() == 'x' || self.peek() == 'X';
            let hex_marker = if is_hex { Some(advance!()) } else { None }; // consume 'x' or 'X'

            // Consume digits (the characters the cursor reads, so escaped ones count)
            let mut num_str = String::new();
            while self.index < self.length {
                let ch = self.peek();
                if is_hex {
                    if !ch.is_ascii_hexdigit() {
                        break;
                    }
                } else if !ch.is_ascii_digit() {
                    break;
                }
                num_str.push(advance!());
            }

            if self.peek() == ';' {
                let num_str = num_str.as_str();
                advance!(); // consume ';'

                // Parse and decode
                let code_point =
                    if is_hex { u32::from_str_radix(num_str, 16) } else { num_str.parse::<u32>() }
                        .ok();
                // Angular's `String.fromCodePoint` throws for no digits or a value past
                // U+10FFFF: an unknown entity, reported after the `;`.
                if code_point.is_none_or(|code_point| code_point > 0x0010_FFFF) {
                    let entity_str = self.cursor_text(start, self.index);
                    let msg = format!(
                        "Unknown entity \"{entity_str}\" - use the \"&#<decimal>;\" or  \"&#x<hex>;\" syntax"
                    );
                    self.push_error(msg, (self.line, self.column), self.index, self.index);
                    self.entity_error = Some(EntityError::At(self.index, self.line, self.column));
                    self.index = start;
                    self.line = start_line;
                    self.column = start_col;
                    return false;
                }
                if let Some(ch) = code_point.and_then(char::from_u32) {
                    let decoded = ch.to_string();
                    let marker = hex_marker.map(String::from).unwrap_or_default();
                    let original = format!("&#{marker}{num_str};");
                    self.tokens.push(HtmlToken::new(
                        HtmlTokenType::EncodedEntity,
                        vec![decoded, original],
                        start,
                        self.index,
                    ));
                    return true;
                }
                // Invalid code point - revert
                self.index = start;
                self.line = start_line;
                self.column = start_col;
                return false;
            }

            // Numeric entity doesn't end with semicolon - this is an error
            // Advance cursor to include the peeked character in the error message
            // (unless we're at the end; a NUL is read like Angular's cursor does)
            if self.index >= self.length || self.at_escape_cut_short() {
                // EOF, or an escape the cursor cannot move past - report "Unexpected character EOF" at the end
                self.move_raw_to(self.length);
                self.push_error(
                    "Unexpected character \"EOF\"".to_string(),
                    (self.line, self.column),
                    self.index,
                    self.index,
                );
                self.entity_error = Some(EntityError::Eof(self.index, self.line, self.column));
            } else {
                // Angular's cursor moves one UTF-16 unit here. That is the CR of a CRLF, which `advance` would move
                // past with its LF. In a character outside the BMP, it is the first half, which Angular's message
                // holds (it reads as U+FFFD): the lexer goes on at the whole character, as no `str` starts at its
                // second half.
                let raw = self.raw_peek();
                let mut split_char = "";
                if raw.len_utf16() == 2 {
                    split_char = "\u{fffd}";
                } else if raw == '\r' && self.input[self.index as usize..].starts_with("\r\n") {
                    self.move_raw_to(self.index + 1);
                } else {
                    advance!();
                }
                let entity_str = self.cursor_text(start, self.index) + split_char;
                let entity_type = if is_hex { "hexadecimal" } else { "decimal" };
                self.push_error(format!(
                        "Unable to parse entity \"{entity_str}\" - {entity_type} character reference entities must end with \";\""
                    ), (self.line, self.column), self.index, self.index);
                self.entity_error = Some(EntityError::At(self.index, self.line, self.column));
            }
            // Revert and treat as text
            self.index = start;
            self.line = start_line;
            self.column = start_col;
            return false;
        }

        // Named entity: &amp; (the name is what the cursor reads, so escaped characters count)
        let mut name = String::new();
        while self.index < self.length {
            let ch = self.peek();
            if !ch.is_ascii_alphanumeric() {
                break;
            }
            name.push(advance!());
        }

        // Check for semicolon (an empty name is an unknown entity, as in Angular)
        if self.peek() == ';' {
            advance!(); // consume ';'

            if get_named_entities().contains_key(name.as_str()) {
                // As Angular's `getChars`, both parts hold the characters the cursor read
                let original = format!("&{name};");
                if let Some(decoded) = decode_entity(&original) {
                    self.tokens.push(HtmlToken::new(
                        HtmlTokenType::EncodedEntity,
                        vec![decoded, original],
                        start,
                        self.index,
                    ));
                    return true;
                }
            }

            // Named entity with semicolon but unknown name - this is an error
            self.push_error(
                format!(
                    "Unknown entity \"{name}\" - use the \"&#<decimal>;\" or  \"&#x<hex>;\" syntax"
                ),
                (start_line, start_col),
                start,
                self.index,
            );
            self.entity_error = Some(EntityError::At(self.index, self.line, self.column));
            // Revert and treat as text
            self.index = start;
            self.line = start_line;
            self.column = start_col;
            return false;
        }

        // Named entity without semicolon - just revert, no error
        self.index = start;
        self.line = start_line;
        self.column = start_col;
        false
    }

    /// Moves past the cursor character inside an entity. When it lands on a bad escape, Angular's cursor throws out of
    /// `_consumeEntity`: records where in `entity_error` and returns none.
    fn advance_in_entity(&mut self) -> Option<char> {
        let ch = self.advance();
        if self.cursor_escape_error().is_some() {
            self.entity_error = Some(EntityError::BadEscape(self.index, self.line, self.column));
            return None;
        }
        Some(ch)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn tokenize(input: &str) -> Vec<HtmlToken> {
        HtmlLexer::new(input).tokenize().tokens
    }

    #[test]
    fn test_simple_element() {
        let tokens = tokenize("<div></div>");
        assert!(tokens.iter().any(|t| t.token_type == HtmlTokenType::TagOpenStart));
        assert!(tokens.iter().any(|t| t.token_type == HtmlTokenType::TagClose));
    }

    #[test]
    fn test_tag_open_start_parts() {
        let tokens = tokenize("<test>");
        let tag = tokens.iter().find(|t| t.token_type == HtmlTokenType::TagOpenStart).unwrap();
        assert_eq!(tag.prefix(), "");
        assert_eq!(tag.name(), "test");
    }

    #[test]
    fn test_namespace_prefix() {
        let tokens = tokenize("<ns1:test>");
        let tag = tokens.iter().find(|t| t.token_type == HtmlTokenType::TagOpenStart).unwrap();
        assert_eq!(tag.prefix(), "ns1");
        assert_eq!(tag.name(), "test");
    }

    #[test]
    fn test_self_closing() {
        let tokens = tokenize("<input />");
        assert!(tokens.iter().any(|t| t.token_type == HtmlTokenType::TagOpenEndVoid));
    }

    #[test]
    fn test_interpolation() {
        let tokens = tokenize("{{ value }}");
        let interp = tokens.iter().find(|t| t.token_type == HtmlTokenType::Interpolation).unwrap();
        assert_eq!(interp.parts.len(), 3);
        assert_eq!(interp.parts[0], "{{");
        assert_eq!(interp.parts[1], " value ");
        assert_eq!(interp.parts[2], "}}");
    }

    #[test]
    fn test_block() {
        let tokens = tokenize("@if (cond) {}");
        assert!(
            tokens
                .iter()
                .any(|t| t.token_type == HtmlTokenType::BlockOpenStart && t.value() == "if")
        );
    }

    #[test]
    fn test_block_close_in_escaped_string() {
        // An inline template, lexed as its string literal's raw text: `}` still closes the block. So does an escaped
        // one (`\u{7d}`), as in Angular: the cursor reads it as the `}` the string's value holds.
        for (input, closes) in [
            ("@if (a) {<b></b>}", 1),
            ("<div>@if (a) {\n<b></b>\n}</div>", 1),
            ("@if (a) {\\u{7d}}", 2),
        ] {
            let tokens = HtmlLexer::new(input).with_escaped_string(true).tokenize().tokens;
            let found = tokens.iter().filter(|t| t.token_type == HtmlTokenType::BlockClose).count();
            assert_eq!(found, closes, "{input}");
        }
    }

    #[test]
    fn test_escape_extent_in_escaped_string() {
        use HtmlTokenType::*;
        // Each escape is read to the end Angular's cursor gives it, decoded or not, so a `}` inside it never closes a
        // block, and escaped characters open the same constructs as raw ones.
        for (input, types, errors) in [
            // NUL ends the input, as Angular's cursor reads it as EOF.
            (
                "@if (a) {x\\u{0}}",
                &[BlockOpenStart, BlockParameter, BlockOpenEnd, Text, Eof][..],
                0,
            ),
            ("\\u{zz}", &[Text, Eof][..], 1),
            // `parseInt("7}", 16)` is 7.
            ("\\x7}", &[Text, Eof][..], 0),
            ("\\u{7b}{a}}", &[Text, Interpolation, Text, Eof][..], 0),
            ("{{ \\u{7d}}", &[Text, Interpolation, Text, Eof][..], 0),
            ("&amp\\x3b", &[Text, EncodedEntity, Text, Eof][..], 0),
            ("\\x26amp;", &[Text, EncodedEntity, Text, Eof][..], 0),
            ("\\x3c\\x21-- x -->", &[CommentStart, RawText, CommentEnd, Eof][..], 0),
            ("a \\x3c\\ud83d\\ude00 b", &[Text, Eof][..], 0),
            // Cut short by the end of the input, as Angular's cursor reports it: the text is lost.
            ("a\\u{7d", &[Eof][..], 1),
        ] {
            let result = HtmlLexer::new(input).with_escaped_string(true).tokenize();
            let found: Vec<_> = result.tokens.iter().map(|t| t.token_type).collect();
            assert_eq!(found, types, "{input}");
            assert_eq!(result.errors.len(), errors, "{input}: {:?}", result.errors);
        }
    }

    /// The walk from byte 0 that each escape error used to make, kept as the reference for the one-pass version.
    fn naive_offset_to_position(input: &str, offset: u32) -> (u32, u32) {
        let (mut line, mut col, mut byte_pos) = (0u32, 0u32, 0u32);
        for ch in input.chars() {
            if byte_pos >= offset {
                break;
            }
            if ch == '\n' || ch == '\r' {
                line += 1;
                col = 0;
            } else {
                col += 1;
            }
            byte_pos += ch.len_utf8() as u32;
        }
        (line, col)
    }

    #[test]
    fn test_offsets_to_positions_matches_walk_from_start() {
        let input = "ab\ncd\r\nef\r\u{e9}g\u{1f600}h\n";
        let len = input.len() as u32;
        // Unsorted, repeated, inside a multi-byte character, and past the end.
        let offsets: Vec<u32> = [len + 5, 3, 0, 14, 7, 3, 1, 15, 8, 12, len, 13, 2, 6].to_vec();
        let found = offsets_to_positions(input, &offsets);
        let expected: Vec<_> =
            offsets.iter().map(|&offset| naive_offset_to_position(input, offset)).collect();
        assert_eq!(found, expected);
        assert!(offsets_to_positions(input, &[]).is_empty());
    }

    #[test]
    fn test_many_escape_errors_in_escaped_string() {
        // Bad escapes on several lines, in text and in attribute values, after a multi-byte character and a CRLF:
        // each error keeps its message, its order and the position a walk from the start of the input gives.
        let input = "<div title=\"\\xz \\u{zz}\">\\x1\n\u{e9} \\u{zz}\r\n\\xq \\u12</div>\n\\u{\n";
        let result = HtmlLexer::new(input).with_escaped_string(true).tokenize();
        let found: Vec<_> =
            result.errors.iter().map(|e| (e.msg.as_str(), e.position, e.offset)).collect();
        let expected: Vec<_> = result
            .errors
            .iter()
            .map(|e| (e.msg.as_str(), naive_offset_to_position(input, e.offset), e.offset))
            .collect();
        assert_eq!(found, expected);
        assert_eq!(
            found,
            [
                ("Invalid hexadecimal escape sequence", (0, 14), 14),
                ("Invalid hexadecimal escape sequence", (0, 19), 19),
                ("Invalid hexadecimal escape sequence", (1, 5), 34),
                // Angular's UTF-16 offset 40: the CR of the CRLF before it counts.
                ("Invalid hexadecimal escape sequence", (3, 2), 41),
                ("Unexpected character \"EOF\"", (5, 0), 58),
            ]
        );
    }

    #[test]
    fn test_comment() {
        let tokens = tokenize("<!-- comment -->");
        assert!(tokens.iter().any(|t| t.token_type == HtmlTokenType::CommentStart));
        assert!(tokens.iter().any(|t| t.token_type == HtmlTokenType::RawText));
        assert!(tokens.iter().any(|t| t.token_type == HtmlTokenType::CommentEnd));
    }

    #[test]
    fn test_attributes() {
        let tokens = tokenize(r#"<div class="foo">"#);
        let attr_name = tokens.iter().find(|t| t.token_type == HtmlTokenType::AttrName).unwrap();
        assert_eq!(attr_name.name(), "class");

        let attr_value =
            tokens.iter().find(|t| t.token_type == HtmlTokenType::AttrValueText).unwrap();
        assert_eq!(attr_value.value(), "foo");

        let quotes: Vec<_> =
            tokens.iter().filter(|t| t.token_type == HtmlTokenType::AttrQuote).collect();
        assert_eq!(quotes.len(), 2);
    }
}
