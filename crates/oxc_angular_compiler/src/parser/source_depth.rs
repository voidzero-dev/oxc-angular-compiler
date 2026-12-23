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
const OPERATOR: u32 = 1;

/// Whether `source` nests at most `limit` levels deep.
///
/// This is an estimate: type arguments and comparisons look alike, and chains of keywords
/// (`typeof typeof a`) don't count. It errs on the deep side, by about 2 times for functions
/// inside calls (`f(() => f(() => ...))`), but not for text: strings, comments and regular
/// expressions don't count.
pub(super) fn nests_at_most(source: &str, limit: usize) -> bool {
    quick_depth(source.as_bytes()) <= limit || depth(source.as_bytes()) <= limit
}

/// [`depth`] or more, for a hundredth of what a compilation takes (`depth` takes 10 times as
/// long): it only counts some bytes of each block.
///
/// It takes brackets in text for brackets, and a `;` for the end of the chains around it. So
/// it is less than `depth` for a chain whose parts have statements inside
/// (`a ? () => { b; } : c ? ...`), and for a source that nests around hundreds of `)` in text.
fn quick_depth(source: &[u8]) -> usize {
    // In units, like `max`
    let (mut brackets, mut chains, mut max) = (0, 0, 0);
    // A block is short enough for its counts to fit in a byte: that compiles to vector code.
    let mut read = |block: &[u8]| {
        let (mut open, mut close, mut levels, mut operators, mut ends) = (0u8, 0u8, 0u8, 0u8, 0u8);
        for &byte in block {
            // `[` and `{` differ in this bit only, and so do `]` and `}`, and `^` and `~`
            let folded = byte | 0x20;
            open += u8::from(byte == b'(') + u8::from(folded == b'{');
            close += u8::from(byte == b')') + u8::from(folded == b'}');
            // `<`, `=`, `>` and `?`
            levels += u8::from(byte & !3 == b'<');
            // `!` to `/` and the ones after the letters
            operators += u8::from(byte.wrapping_sub(b'!') <= b'/' - b'!')
                + u8::from(folded == b'~')
                + u8::from(byte == b'|');
            ends |= u8::from(byte == b';');
        }
        let units = u32::from(levels) * LEVEL + u32::from(operators) * OPERATOR;
        let opened = brackets + u32::from(open) * LEVEL;
        max = max.max(opened + chains + units);
        brackets = opened.saturating_sub(u32::from(close) * LEVEL);
        chains = if ends > 0 { units } else { chains + units };
    };
    let (blocks, rest) = source.as_chunks::<64>();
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

/// What is open at a place in the source.
#[derive(Clone, Copy, Default)]
struct Scope {
    /// The type arguments (or comparisons) of the current statement.
    angles: u32,
    /// The conditionals, `else`s, arrows and operators of the current expression or statement.
    chain: u32,
    /// The `chain` of the last statement that ended, which an `else` goes on with.
    before: u32,
    /// Whether it is a `${}` of a template literal, whose text goes on after it.
    in_template: bool,
}

fn depth(source: &[u8]) -> usize {
    let mut scopes: Vec<Scope> = Vec::new();
    let mut scope = Scope::default();
    // The units of `scopes`
    let mut outer = 0;
    let mut max = 0;
    // The last byte that is no space and not in a comment
    let mut last = b';';
    // Whether a line end after it ended the statement
    let mut line_ended = false;
    let mut at = 0;
    while let Some(&byte) = source.get(at) {
        let start = at;
        at += 1;
        let next = source.get(at).copied().unwrap_or_default();
        match byte {
            b'(' | b'[' | b'{' => open(&mut scopes, &mut scope, &mut outer, false),
            b')' | b']' | b'}' => {
                if let Some(around) = scopes.pop() {
                    let in_template = scope.in_template;
                    scope = around;
                    outer -= LEVEL + scope.angles + scope.chain;
                    if in_template {
                        at = template_text(source, at, &mut scopes, &mut scope, &mut outer);
                    }
                }
            }
            b'`' => at = template_text(source, at, &mut scopes, &mut scope, &mut outer),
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
            b'<' => scope.angles += LEVEL,
            b'>' if last == b'=' && source[start - 1] == b'=' => scope.chain += LEVEL,
            b'>' => scope.angles = scope.angles.saturating_sub(LEVEL),
            b'?' if next == b'.' || next == b'?' || last == b'?' => scope.chain += OPERATOR,
            b'?' => scope.chain += LEVEL,
            b'=' if next == b'>' => {}
            b'=' => scope.chain += ASSIGNMENT,
            b',' => scope.chain = 0,
            b';' => scope.end_statement(),
            b'\n' | b'\r' => {
                if !line_ended && ends_statement(last, source, at) {
                    scope.end_statement();
                    line_ended = true;
                }
                continue;
            }
            b'e' if source[at..].starts_with(b"lse")
                && !source[..start].last().copied().is_some_and(is_word)
                && !source.get(at + 3).copied().is_some_and(is_word) =>
            {
                if line_ended || last == b';' {
                    scope.chain = scope.before;
                }
                scope.chain += LEVEL;
                max = max.max(outer + scope.chain);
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
        max = max.max(outer + scope.angles + scope.chain);
    }
    (max / LEVEL) as usize
}

impl Scope {
    fn end_statement(&mut self) {
        self.before = self.chain;
        (self.angles, self.chain) = (0, 0);
    }
}

fn open(scopes: &mut Vec<Scope>, scope: &mut Scope, outer: &mut u32, in_template: bool) {
    *outer += LEVEL + scope.angles + scope.chain;
    scopes.push(std::mem::replace(scope, Scope { in_template, ..Scope::default() }));
}

/// Goes over the text of a template literal, from `at` to its end or into its next `${}`.
fn template_text(
    source: &[u8],
    mut at: usize,
    scopes: &mut Vec<Scope>,
    scope: &mut Scope,
    outer: &mut u32,
) -> usize {
    while let Some(i) = memchr::memchr3(b'`', b'\\', b'$', source.get(at..).unwrap_or_default()) {
        at += i + 1;
        match source[at - 1] {
            b'`' => return at,
            b'\\' => at += 1,
            _ if source.get(at) == Some(&b'{') => {
                open(scopes, scope, outer, true);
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
        b')' | b']' | b'}' | b'\'' | b'"' | b'`' => false,
        _ if is_word(last) => {
            let before = before.trim_ascii_end();
            let word = before.iter().rposition(|&byte| !is_word(byte)).map_or(0, |i| i + 1);
            matches!(&before[word..], b"return" | b"typeof" | b"case" | b"in" | b"of" | b"void")
        }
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
            ("if (/[/)]/.test(a)) b(\")\", ')'); /* } */ else // }\n", "", 1),
        ] {
            let source = format!("x = {}a{}\ny = 1\n", open.repeat(100), close.repeat(100));
            let depth = depth(&source);
            assert!((100 * levels..=100 * levels + 2).contains(&depth), "{depth}: {open}");
        }
        // 16 operators or 4 assignments are a level
        for (chain, count) in
            [("a + ", 1600), ("a.", 1600), ("a?.", 800), ("!", 1600), ("a = ", 400)]
        {
            let depth = depth(&chain.repeat(count));
            assert!((100..=101).contains(&depth), "{depth}: {chain}");
        }
        assert_eq!(depth(&"a() && ".repeat(100)), 13);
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
        assert!((3..30).contains(&depth), "{depth}");
    }
}
