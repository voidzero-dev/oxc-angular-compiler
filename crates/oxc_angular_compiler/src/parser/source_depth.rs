//! How deep a TypeScript or JavaScript source nests, before it is parsed.
//!
//! `oxc_parser` and the walks over its AST recurse without a limit of their own, so a source that
//! nests too deep would overflow the stack and abort the process. This estimates the depth from
//! the text. Chains count too: `a ? b : c ? d : e` nests as deep as it is long.

use memchr::memmem;

/// A level (a bracket, a branch of a conditional) in the units the depth is summed up in. The
/// part of `a.b.c` or `a + b + c` that one operator adds takes much less stack.
const LEVEL: u32 = 16;
const ASSIGNMENT: u32 = 4;
/// The body of an `if (a)`, if it is no block
const STATEMENT: u32 = 4;
const OPERATOR: u32 = 1;

/// Whether `source` nests at most `limit` levels deep.
///
/// This is an estimate. It errs on the deep side, by about 2 times for functions inside calls
/// (`f(() => f(() => ...))`), but not for text: strings, comments and regular expressions don't
/// count. Neither do chains of keywords (`typeof typeof a`, `class extends class extends a`) and
/// type arguments that never end, which are a syntax error.
///
/// Type arguments and comparisons look alike. As in the parser, a `<` starts type arguments if
/// a `>` can end them: `[a < 0, a < 1, a > 0, a > 1]` nests 2 levels deep there, too, and
/// `[a < 0, a < 1]` is flat.
pub(super) fn nests_at_most(source: &str, limit: usize) -> bool {
    // A level takes a byte at least, so most files need no look at their text.
    source.len() <= limit
        || quick_depth(source.as_bytes()) <= limit
        || depth(source.as_bytes()) <= limit
}

/// [`depth`] or more, for a hundredth of what a compilation takes (`depth` takes 10 times as
/// long): it only counts some bytes of each block.
///
/// It takes brackets in text for brackets, and a `;` for the end of the chains around it. So
/// it is less than `depth` for a chain whose parts have a `;` inside (`a ? () => { b; } : c ? ...`,
/// `for (;;) for (;;)`), and for a source that nests around hundreds of `)` in text.
fn quick_depth(source: &[u8]) -> usize {
    // In units, like `max`
    let (mut brackets, mut chains, mut max) = (0, 0, 0);
    // A block is short enough for its counts to fit in a byte: that compiles to vector code.
    let mut read = |block: &[u8]| {
        // `parens` are those that close
        let (mut open, mut close, mut parens) = (0u8, 0u8, 0u8);
        let (mut levels, mut operators, mut ends) = (0u8, 0u8, 0u8);
        for &byte in block {
            // `[` and `{` differ in this bit only, and so do `]` and `}`, and `^` and `~`
            let folded = byte | 0x20;
            open += u8::from(byte == b'(') + u8::from(folded == b'{');
            close += u8::from(folded == b'}');
            parens += u8::from(byte == b')');
            // `<`, `=`, `>` and `?`
            levels += u8::from(byte & !3 == b'<');
            // `!` to `/` and the ones after the letters
            operators += u8::from(byte.wrapping_sub(b'!') <= b'/' - b'!')
                + u8::from(folded == b'~')
                + u8::from(byte == b'|');
            ends |= u8::from(byte == b';');
        }
        // A `)` may end the head of an `if`.
        let units = u32::from(levels) * LEVEL
            + u32::from(operators) * OPERATOR
            + u32::from(parens) * STATEMENT;
        let opened = brackets + u32::from(open) * LEVEL;
        max = max.max(opened + chains + units);
        brackets = opened.saturating_sub((u32::from(close) + u32::from(parens)) * LEVEL);
        chains = if ends > 0 { units } else { chains + units };
    };
    let (blocks, rest) = source.as_chunks::<128>();
    blocks.iter().for_each(|block| read(block));
    read(rest);
    // An `else {` nests no deeper than its bracket, which ends before the next `else`.
    let elses = memmem::find_iter(source, b"else").filter(|at| {
        source[at + 4..].iter().find(|byte| !byte.is_ascii_whitespace()) != Some(&b'{')
    });
    (max / LEVEL) as usize + elses.count()
}

const fn is_operator(byte: u8) -> bool {
    matches!(byte, b'.' | b'+' | b'-' | b'!' | b'*' | b'&' | b'|' | b'~' | b'%' | b'^')
}

/// What starts a [`Scope`].
#[derive(Clone, Copy, Default, PartialEq, Eq)]
enum Start {
    #[default]
    Bracket,
    /// The `(` of an `if`, `for`, `while` or `with`: a statement follows its `)`.
    Head,
    /// The `${` of a template literal, whose text goes on after the `}`.
    Template,
    /// A `<`, of type arguments or a comparison.
    Angle,
}

/// What ends a `<`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum AngleEnd {
    /// Its `>`: it started type arguments.
    Close,
    /// An operator that type arguments don't have: it was a comparison.
    Operator,
    /// The end of the statement or of the brackets around it. Without a `,` in it, it may be a
    /// type that never ends, which the parser reads as deep as any other.
    Statement,
}

/// What is open at a place in the source.
#[derive(Clone, Copy, Default)]
struct Scope {
    start: Start,
    /// The conditionals, `else`s, arrows and operators of the current expression or statement.
    chain: u32,
    /// The `chain` of the last statement that ended, which an `else` goes on with.
    before: u32,
    /// The part of `chain` that is the body of the last `if`.
    body: u32,
    /// How deep it nests, in units, up to its first `,` and after it.
    depth: [u32; 2],
    /// Whether there was a `,`
    comma: bool,
}

impl Scope {
    /// Notes `units` more at the current place.
    fn nest(&mut self, units: u32) {
        let depth = &mut self.depth[usize::from(self.comma)];
        *depth = (*depth).max(self.chain + units);
    }

    fn deepest(&self) -> u32 {
        self.depth[0].max(self.depth[1])
    }

    fn end_statement(&mut self) {
        self.before = self.chain;
        self.chain = 0;
    }
}

/// The scopes around a place in the source.
#[derive(Default)]
struct Scopes {
    outer: Vec<Scope>,
    scope: Scope,
}

impl Scopes {
    fn open(&mut self, start: Start) {
        self.outer.push(std::mem::replace(&mut self.scope, Scope { start, ..Scope::default() }));
    }

    /// Ends the brackets around a place, if there are any, and says what started them.
    fn close(&mut self) -> Option<Start> {
        self.end_angles(AngleEnd::Statement);
        let ended = std::mem::replace(&mut self.scope, self.outer.pop()?);
        self.scope.nest(LEVEL + ended.deepest());
        Some(ended.start)
    }

    /// Ends every `<` of the current brackets.
    fn end_angles(&mut self, by: AngleEnd) {
        while self.scope.start == Start::Angle {
            self.end_angle(by);
        }
    }

    fn end_angle(&mut self, by: AngleEnd) {
        let Some(around) = self.outer.pop() else { return };
        let ended = std::mem::replace(&mut self.scope, around);
        if by == AngleEnd::Close {
            self.scope.nest(LEVEL + ended.deepest());
            return;
        }
        let level = if by == AngleEnd::Statement && !ended.comma { LEVEL } else { OPERATOR };
        self.scope.nest(level + ended.depth[0]);
        if ended.comma {
            // What comes after the `,` is next to the comparison.
            (self.scope.comma, self.scope.chain) = (true, 0);
            self.scope.nest(ended.depth[1]);
            self.scope.chain = ended.chain;
        } else {
            self.scope.chain += OPERATOR + ended.chain;
        }
    }
}

fn depth(source: &[u8]) -> usize {
    let mut scopes = Scopes::default();
    // The last byte that is no space and not in a comment
    let mut last = b';';
    // Whether a line end after it ended the statement
    let mut line_ended = false;
    let mut at = 0;
    while let Some(&byte) = source.get(at) {
        let start = at;
        at += 1;
        let next = source.get(at).copied().unwrap_or_default();
        if is_comparing_operator(byte, next) {
            scopes.end_angles(AngleEnd::Operator);
        }
        let scope = &mut scopes.scope;
        match byte {
            b'(' if is_word(last) && starts_head(&source[..start]) => scopes.open(Start::Head),
            b'(' | b'[' | b'{' => scopes.open(Start::Bracket),
            b')' | b']' | b'}' => match scopes.close() {
                Some(Start::Template) => at = template_text(source, at, &mut scopes),
                Some(Start::Head) => {
                    let block = source[at..].trim_ascii_start().first() == Some(&b'{');
                    scopes.scope.body = if block { 0 } else { STATEMENT };
                    scopes.scope.chain += scopes.scope.body;
                    // A statement follows, on the next line too
                    last = b'(';
                    line_ended = false;
                    continue;
                }
                _ => {}
            },
            b'`' => at = template_text(source, at, &mut scopes),
            b'\'' | b'"' => at = end_of_string(source, at, byte),
            b'/' if next == b'/' => {
                at = memchr::memchr2(b'\n', b'\r', &source[at..]).map_or(source.len(), |i| at + i);
                continue;
            }
            b'/' if next == b'*' => {
                let end = memmem::find(&source[at + 1..], b"*/");
                at = end.map_or(source.len(), |i| at + 1 + i + 2);
                continue;
            }
            b'/' if starts_regex(&source[..start], last) => at = end_of_regex(source, at),
            b'<' if next == b'<' || next == b'=' => {
                scope.chain += OPERATOR;
                at += 1;
            }
            b'<' => scopes.open(Start::Angle),
            b'>' if last == b'=' && source[start - 1] == b'=' => scope.chain += LEVEL,
            b'>' if scope.start == Start::Angle => scopes.end_angle(AngleEnd::Close),
            b'>' => scope.chain += OPERATOR,
            b'?' if next == b'.' || next == b'?' || last == b'?' => scope.chain += OPERATOR,
            b'?' => scope.chain += LEVEL,
            b'=' if next == b'>' => {}
            // `==`, `===`, `!=` and `>=`
            b'=' if next == b'=' || matches!(last, b'!' | b'>') => {
                scope.chain += OPERATOR;
                at += source[at..].iter().take_while(|&&byte| byte == b'=').count();
            }
            b'=' => scope.chain += ASSIGNMENT,
            b',' => {
                scope.chain = 0;
                scope.comma = true;
            }
            b';' => {
                scopes.end_angles(AngleEnd::Statement);
                scopes.scope.end_statement();
            }
            b'\n' | b'\r' => {
                if !line_ended && ends_statement(last, source, at) {
                    scopes.end_angles(AngleEnd::Statement);
                    scopes.scope.end_statement();
                    line_ended = true;
                }
                continue;
            }
            b'e' if source[at..].starts_with(b"lse")
                && !source[..start].last().copied().is_some_and(is_word)
                && !source.get(at + 3).copied().is_some_and(is_word) =>
            {
                if line_ended || last == b';' {
                    // It is next to the body of its `if`, and not in it.
                    scope.chain = scope.before.saturating_sub(scope.body);
                }
                scope.chain += LEVEL;
                scope.nest(0);
                at += 3;
                // A statement follows, on the next line too
                last = b'(';
                line_ended = false;
                continue;
            }
            b' ' | b'\t' => continue,
            _ if is_operator(byte) => scope.chain += OPERATOR,
            _ => {}
        }
        last = source.get(at - 1).copied().unwrap_or(byte);
        line_ended = false;
        scopes.scope.nest(0);
    }
    while scopes.close().is_some() {}
    (scopes.scope.deepest() / LEVEL) as usize
}

/// Whether `byte` starts an operator between two values, which type arguments don't have.
fn is_comparing_operator(byte: u8, next: u8) -> bool {
    match byte {
        b'+' | b'*' | b'%' | b'^' => true,
        b'&' | b'|' | b'=' => next == byte,
        _ => false,
    }
}

/// Whether a `(` after `before` starts the head of an `if`, `for`, `while` or `with`.
fn starts_head(before: &[u8]) -> bool {
    let (before, word) = last_word(before);
    match word {
        b"if" | b"for" | b"while" | b"with" => before.last() != Some(&b'.'),
        b"await" => last_word(before).1 == b"for",
        _ => false,
    }
}

/// The word that `source` ends with, and what comes before it. There may be spaces after both.
fn last_word(source: &[u8]) -> (&[u8], &[u8]) {
    let source = source.trim_ascii_end();
    let start = source.iter().rposition(|&byte| !is_word(byte)).map_or(0, |i| i + 1);
    let (before, word) = source.split_at(start);
    (before.trim_ascii_end(), word)
}

/// Goes over the text of a template literal, from `at` to its end or into its next `${}`.
fn template_text(source: &[u8], mut at: usize, scopes: &mut Scopes) -> usize {
    while let Some(i) = memchr::memchr3(b'`', b'\\', b'$', source.get(at..).unwrap_or_default()) {
        at += i + 1;
        match source[at - 1] {
            b'`' => return at,
            b'\\' => at += 1,
            _ if source.get(at) == Some(&b'{') => {
                scopes.open(Start::Template);
                return at + 1;
            }
            _ => {}
        }
    }
    source.len()
}

/// The end of a string that starts before `at`. It cannot go over the end of a line.
fn end_of_string(source: &[u8], mut at: usize, quote: u8) -> usize {
    while let Some(&byte) = source.get(at) {
        at += 1;
        match byte {
            b'\\' => at += 1,
            b'\n' | b'\r' => break,
            _ if byte == quote => break,
            _ => {}
        }
    }
    at
}

/// Whether a `/` after `before` starts a regular expression and does not divide. `last` is the
/// byte before it that is no space.
fn starts_regex(before: &[u8], last: u8) -> bool {
    match last {
        b')' | b']' | b'\'' | b'"' | b'`' => false,
        // It divides an object, or starts a statement after a block.
        b'}' => {
            let line = memchr::memrchr2(b'\n', b'\r', before).unwrap_or(0);
            before[line..].iter().all(u8::is_ascii_whitespace)
        }
        _ if is_word(last) => matches!(
            last_word(before).1,
            b"return" | b"typeof" | b"case" | b"in" | b"of" | b"void" | b"throw" | b"delete"
        ),
        _ => true,
    }
}

/// The end of a regular expression that starts before `at`, which is on the same line.
fn end_of_regex(source: &[u8], mut at: usize) -> usize {
    let mut in_class = false;
    while let Some(&byte) = source.get(at) {
        at += 1;
        match byte {
            b'\\' => at += 1,
            b'[' => in_class = true,
            b']' => in_class = false,
            b'/' if !in_class => break,
            b'\n' | b'\r' => break,
            _ => {}
        }
    }
    at
}

const fn is_word(byte: u8) -> bool {
    byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'$') || !byte.is_ascii()
}

/// Whether a line end before `at` ends the statement, as it does in a source without `;`:
/// neither the line before it nor the one after it breaks off at an operator.
fn ends_statement(last: u8, source: &[u8], at: usize) -> bool {
    let ends_line =
        is_word(last) || matches!(last, b')' | b']' | b'}' | b'\'' | b'"' | b'`' | b'/');
    let next = source[at..].iter().find(|byte| !byte.is_ascii_whitespace());
    let starts_line =
        next.is_none_or(|&byte| is_word(byte) || matches!(byte, b'@' | b'#' | b'\'' | b'"' | b'/'));
    ends_line && starts_line
}

#[cfg(test)]
mod tests {
    use super::*;

    fn depth(source: &str) -> usize {
        let depth = super::depth(source.as_bytes());
        assert!(depth <= quick_depth(source.as_bytes()), "{depth}: {source}");
        assert!(depth <= source.len(), "{depth}: {source}");
        depth
    }

    #[test]
    fn counts_the_levels_of_a_source() {
        // For each level: what opens it and what closes it, and the levels counted for it
        for (open, close, levels) in [
            ("[", "]", 1),
            ("{a: ", "}", 1),
            ("namespace N {\n", "\n}", 1),
            ("function f() {", "}", 1),
            ("A<", ">", 1),
            ("A < ", " >", 1),
            ("A<b, ", ">", 1),
            ("A<", "", 1),
            ("Array<\n  ", "\n>", 1),
            ("`a ${", "} b`", 1),
            ("() => ", "", 1),
            ("(a) =>\n  ", "", 1),
            ("forwardRef(() => ", ")", 2),
            ("a ? b : ", "", 1),
            ("a\n  ? b\n  : ", "", 1),
            ("if (a) {} else ", "", 1),
            ("if (a) {\n  b()\n}\nelse ", "", 1),
            ("if (a) b(); else ", "", 1),
            ("if (a)\n  b()\nelse ", "", 1),
            ("if (/[/)]/.test(a)) b(\")\", ')'); /* } */ else // }\n", "", 1),
        ] {
            let source = format!("x = {}a{}\ny = 1\n", open.repeat(100), close.repeat(100));
            let depth = depth(&source);
            assert!((100 * levels..=100 * levels + 2).contains(&depth), "{depth}: {open}");
        }
        // 16 operators, or 4 assignments or statements without a block, are a level
        for (chain, count) in
            [("a + ", 1600), ("a.", 1600), ("a?.", 800), ("!", 1600), ("a = ", 400), ("a > ", 1600)]
        {
            let depth = depth(&chain.repeat(count));
            assert!((100..=101).contains(&depth), "{depth}: {chain}");
        }
        assert_eq!(depth(&"a() && ".repeat(100)), 13);
    }

    #[test]
    fn counts_statements_that_are_no_blocks() {
        for (heads, count) in [
            ("if (a) ", 1),
            ("if (a)\n  ", 1),
            ("while (a) for (a of b) if (a) with (a)\n", 4),
            ("for await (a of b) ", 1),
        ] {
            let depth = depth(&format!("{}a();", heads.repeat(400)));
            assert!((100 * count..=101 * count).contains(&depth), "{depth}: {heads}");
        }
    }

    /// The parser reads `a < 0, a < 1, ..., a > 0` as type arguments first, as TypeScript does.
    #[test]
    fn comparisons_count_if_they_may_be_type_arguments() {
        let list = |n: usize, item: &str| format!("{item}, ").repeat(n);
        for (source, levels) in [
            (format!("[{}]", list(500, "a < 0")), 2),
            (format!("[{}]", list(500, "a<b.c")), 2),
            (format!("[{}]", list(500, "a ? b < c : d")), 3),
            (format!("[{}]", list(500, "(n) => n < 0")), 2),
            (format!("{{{}}}", list(500, "a: b < 0")), 2),
            (format!("[{} a > 0]", list(500, "a < 0")), 3),
            (format!("[{}{}]", list(500, "a < 0"), list(500, "a > 0")), 501),
            (list(500, "f(a < 0, b < 0)"), 2),
            ("a < b && ".repeat(500), 100),
            ("a<b||".repeat(500), 100),
            ("a < b === c < d && ".repeat(100), 60),
            // A `>` of its own ends nothing.
            ("a < b && c > d || ".repeat(100), 60),
            ("a === b || a != b || ".repeat(100), 60),
            (list(500, "1 << 1"), 1),
            (list(500, "a <= 1"), 1),
        ] {
            let depth = depth(&source);
            assert!(depth <= levels, "{depth}: {}", &source[..20]);
            assert!(levels != 501 || depth == 501, "{depth}");
        }
    }

    #[test]
    fn what_ended_does_not_count() {
        for statement in [
            "const a = b ? c : d;",
            "const a = b ? c : d\n",
            "if (a) {} else {}\n",
            "f(a => b, a => b, a => b)\n",
            "const a = 'b' + `c${d ? e : f}`\n",
            "a < b\n",
            "if (a < b) c = d\n",
            "@Input() a?: Map<string, number> = b\n",
            "import { a } from 'b'\n",
            // Text
            "a = '((((((((((((((((((((((((((((((';",
            "a = `<svg><path d=\"((((((((((((((((((((\"></svg>`;\n",
            "// ((((((((((((((((((((((((((((((\n",
            "/* (((((((((((((((((((((((((((((( */",
            "a = b.replace(/[(((/'\"`]((((\\/(((/g, '');\n",
            "a = b / c / (d) / e;\n",
            "if (a) /\\(\\(\\((/.test(b)\n",
            "if (a) {}\n/\\(\\(\\((/.test(b)\n",
            "while (a.if(b) / c) a = b;\n",
            "function f() {} class A {} if (a) {} ",
            "a.for(b)\nif (a)\n  b()\nif (a) {}\n",
            "it's (((((((((((((((((((((((((((\n))))))))))))))))))))))))))))",
        ] {
            let depth = depth(&statement.repeat(500));
            assert!(depth <= 5, "{depth}: {statement}");
        }
    }

    #[test]
    fn reads_any_text() {
        for text in [
            "",
            "\\",
            "'\\",
            "`\\",
            "`${",
            "`${}",
            "`$",
            "/",
            "/\\",
            "/[",
            "a /",
            "/*",
            "/*/",
            "}",
            "\u{feff}é",
            "é/",
        ] {
            depth(text);
            depth(&text.repeat(9));
        }
    }

    #[test]
    fn compares_with_the_limit() {
        for source in ["[".repeat(300), "a ? b : ".repeat(300), "a = ".repeat(1200)] {
            assert!(nests_at_most(&source, 301));
            assert!(!nests_at_most(&source, 299));
        }
        // More brackets than the limit, but not in each other
        assert!(nests_at_most(&"[]".repeat(300), 1));
    }

    #[test]
    fn a_long_source_is_quickly_seen_not_to_nest() {
        let source = "if (a) {\n  b = c(d => [d ? e.f : g]);\n} else {\n  h();\n}\n".repeat(5000);
        let depth = quick_depth(source.as_bytes());
        // Far from the limit, so that the slow count is not needed.
        assert!((3..crate::parser::MAX_SOURCE_DEPTH / 100).contains(&depth), "{depth}");
    }
}
