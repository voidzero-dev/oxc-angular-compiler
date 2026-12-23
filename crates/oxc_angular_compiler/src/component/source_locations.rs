//! What ngtsc's `enableTemplateSourceLocations` and `rootDirs` options need:
//! the project-relative path of a file, and where a template's text sits in
//! the source its positions are counted in.

use oxc_allocator::Allocator;
use oxc_str::Ident;

use super::metadata::{AngularVersion, ComponentMetadata, Prerelease};
use super::transform::ResolvedResources;
use crate::pipeline::phases::attach_source_locations::{TemplateSource, utf16_len};

/// Whether the runtime has `ɵɵattachSourceLocations`: it first shipped in
/// `19.1.0-next.3` (angular/angular#58982). An unknown version is the latest.
pub(super) fn supports_attach_source_locations(version: Option<AngularVersion>) -> bool {
    version.is_none_or(|v| match (v.major, v.minor, v.patch) {
        (19, 1, 0) => v.prerelease.is_none_or(|p| p >= Prerelease::Next(3)),
        triple => triple > (19, 1, 0),
    })
}

/// `file` relative to the first of `root_dirs` that contains it, or `None`
/// when none does.
///
/// Mirrors ngtsc's `getProjectRelativePath` (compiler-cli `util/src/path.ts`),
/// with root dirs resolved against the working directory like `getRootDirs`.
/// When `case_sensitive` is `false`, both paths are compared and given in
/// lowercase, like ngtsc's `getCanonicalFileName` on a case-insensitive file
/// system (macOS, Windows).
pub(super) fn project_relative_path(
    file: &str,
    root_dirs: &[String],
    case_sensitive: bool,
) -> Option<String> {
    let cwd = || std::env::current_dir().ok().map(|cwd| cwd.to_string_lossy().into_owned());
    project_relative_path_in(file, root_dirs, case_sensitive, &cwd)
}

/// [`project_relative_path`] with the working directory from `cwd`.
fn project_relative_path_in(
    file: &str,
    root_dirs: &[String],
    case_sensitive: bool,
    cwd: &dyn Fn() -> Option<String>,
) -> Option<String> {
    // ngtsc lowercases after the path is made absolute, so the working
    // directory part is lowercased too.
    let canonical = |path: &str| {
        let segments = resolve(path, cwd);
        if case_sensitive {
            segments
        } else {
            segments.iter().map(|segment| to_file_name_lower_case(segment)).collect()
        }
    };
    let file = canonical(file);
    root_dirs.iter().find_map(|root| {
        let rel = relative(&canonical(root), &file);
        (!rel.starts_with("..")).then_some(rel)
    })
}

/// `file` relative to the root of `root_dirs` that gives the shortest path, which may be one
/// outside of the root (`../x.ts`). `None` without roots.
///
/// Mirrors the `relativeContextFilePath` of ngtsc's `ComponentDecoratorHandler.analyze`. On a
/// case-insensitive file system, ngtsc lowercases the roots but not the file, so its path there
/// climbs to the directory whose name has a capital; this one compares both as given.
pub(super) fn shortest_relative_path(file: &str, root_dirs: &[String]) -> Option<String> {
    let cwd = || std::env::current_dir().ok().map(|cwd| cwd.to_string_lossy().into_owned());
    let file = resolve(file, &cwd);
    root_dirs
        .iter()
        .map(|root| relative(&resolve(root, &cwd), &file))
        .min_by_key(|path| path.encode_utf16().count())
}

/// TypeScript's `toFileNameLowerCase`, the `getCanonicalFileName` of its
/// compiler host on a case-insensitive file system. Only runs of characters
/// other than `İ`, `ı`, `ß`, `a-z`, `0-9`, `\`, `/`, `:`, `-`, `_`, `.` and
/// space are lowercased, each on its own: `İ` stays, and `ΑΣa` gives `αςa`
/// (a final sigma), not `ασa`.
pub(super) fn to_file_name_lower_case(path: &str) -> String {
    let kept = |c: char| {
        matches!(c, '\u{130}' | '\u{131}' | 'ß' | 'a'..='z' | '0'..='9')
            || matches!(c, '\\' | '/' | ':' | '-' | '_' | '.' | ' ')
    };
    let mut out = String::with_capacity(path.len());
    let mut rest = path;
    while let Some(start) = rest.find(|c| !kept(c)) {
        out.push_str(&rest[..start]);
        let run = &rest[start..];
        let end = run.find(kept).unwrap_or(run.len());
        out.push_str(&run[..end].to_lowercase());
        rest = &run[end..];
    }
    out.push_str(rest);
    out
}

/// The path of the resource `url` (a `templateUrl`, a `styleUrl`) of the component in `file`: next
/// to `file`, or in the first of `root_dirs` for a rooted one, as ngtsc's
/// `AdapterResourceLoader.fallbackResolve` looks for it. Whether it exists is not known here. It is
/// relative if `file` is.
pub(super) fn resource_path(file: &str, url: &str, root_dirs: Option<&[String]>) -> String {
    let url = url.replace('\\', "/");
    if url.get(1..3) == Some(":/") {
        return url;
    }
    let base = if url.starts_with('/') {
        Some(root_dirs.and_then(<[String]>::first).map_or("", String::as_str).replace('\\', "/"))
    } else {
        let file = file.replace('\\', "/");
        file.rfind('/').map(|slash| file[..slash].to_string())
    };
    let mut segments: Vec<&str> = Vec::new();
    let parts = base.iter().chain([&url]).flat_map(|path| path.split('/'));
    for (index, segment) in parts.enumerate() {
        match segment {
            // An absolute path starts with a slash or a drive.
            "" if index == 0 => segments.push(""),
            "" | "." => {}
            ".." => match segments.as_slice() {
                // Above the root is the root; above a relative directory needs a `..`.
                [root] if root.is_empty() || root.ends_with(':') => {}
                [] | [.., ".."] => segments.push(".."),
                _ => {
                    segments.pop();
                }
            },
            segment => segments.push(segment),
        }
    }
    segments.join("/")
}

/// The path segments of `path` made absolute against the working directory
/// from `cwd`, with `.` and `..` resolved and `\` read as `/`.
fn resolve(path: &str, cwd: &dyn Fn() -> Option<String>) -> Vec<String> {
    let path = path.replace('\\', "/");
    let bytes = path.as_bytes();
    let is_absolute = path.starts_with('/')
        || (bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':');
    let full = if is_absolute {
        path
    } else {
        // Without a working directory (wasm), a relative path stays relative:
        // two such paths still compare against the same unknown base.
        match cwd() {
            Some(cwd) => format!("{}/{path}", cwd.replace('\\', "/")),
            None => path,
        }
    };
    let mut segments: Vec<String> = Vec::new();
    for segment in full.split('/') {
        match segment {
            "" | "." => {}
            ".." => {
                segments.pop();
            }
            _ => segments.push(segment.to_string()),
        }
    }
    segments
}

/// Node's `path.relative(from, to)` on resolved segments.
fn relative(from: &[String], to: &[String]) -> String {
    let common = from.iter().zip(to).take_while(|(a, b)| a == b).count();
    let mut parts: Vec<&str> = vec![".."; from.len() - common];
    parts.extend(to[common..].iter().map(String::as_str));
    parts.join("/")
}

/// The template path and source text for `ɵɵattachSourceLocations`, the way
/// ngtsc's `ComponentDecoratorHandler.analyze` and `extractTemplate` give them:
///
/// - a `templateUrl` template: the `.html` file, positions from its start;
/// - an inline string or no-substitution template literal: the `.ts` file,
///   positions in its raw text;
/// - any other inline template (a variable, a concatenation): the `.ts`
///   file, positions in the template value from 0.
///
/// `None` when there is nothing to emit: no root dirs (ngtsc's root is
/// `rootDir`, else the working directory; oxc gets no root here and emits
/// nothing, like ngtsc for a file outside its root), a file outside the root
/// dirs, a `templateUrl` that is not relative to the component file, or an
/// inline literal whose raw text oxc cannot map to its value.
pub(super) fn template_source<'a>(
    allocator: &'a Allocator,
    metadata: &ComponentMetadata<'_>,
    template: &'a str,
    file_path: &str,
    source: &str,
    root_dirs: Option<&[String]>,
    case_sensitive: bool,
    resolved_resources: Option<&ResolvedResources>,
) -> Option<(Ident<'a>, TemplateSource<'a>)> {
    let root_dirs = root_dirs?;
    let whole =
        |text| TemplateSource { text, start: 0, start_line: 0, start_column: 0, raw_offsets: None };

    // `templateResource.path` (the resolved `templateUrl`) when the template
    // is an external file, as `TemplateOrigin::of_component` decides it.
    if let Some(url) = &metadata.template_url
        && resolved_resources.is_some()
    {
        let url = url.as_str().replace('\\', "/");
        if url.starts_with('/') {
            // ngtsc looks a rooted URL up in each root dir; oxc cannot tell which.
            return None;
        }
        let file = file_path.replace('\\', "/");
        // A bare file name has no directory: the URL is relative to the
        // working directory, not to `/`.
        let template_file = match file.rfind('/') {
            Some(i) => format!("{}/{url}", &file[..i]),
            None => url,
        };
        let path = project_relative_path(&template_file, root_dirs, case_sensitive)?;
        return Some((Ident::from(allocator.alloc_str(&path)), whole(template)));
    }

    if metadata.template.as_ref().is_none_or(|inline| inline.as_str() != template) {
        return None;
    }
    let path = Ident::from(allocator.alloc_str(&project_relative_path(
        file_path,
        root_dirs,
        case_sensitive,
    )?));
    let Some(span) = metadata.template_span else {
        return Some((path, whole(template)));
    };
    let raw = source.get(span.start as usize..span.end as usize)?;
    // TypeScript drops a leading BOM when it reads the file, so ngtsc counts
    // offsets and columns without it.
    let bom: u32 = if source.starts_with('\u{FEFF}') { 3 } else { 0 };
    let text = &source[bom as usize..];
    let start = span.start.saturating_sub(bom);
    let raw_offsets = if raw == template {
        None
    } else {
        let is_template_literal =
            source.as_bytes().get((span.start as usize).wrapping_sub(1)) == Some(&b'`');
        let (cooked, offsets) = cook_literal(raw, start, is_template_literal)?;
        if cooked != template {
            return None;
        }
        Some(&*allocator.alloc_slice_copy(&offsets))
    };
    let (start_line, start_column) = typescript_line_and_character(text, start as usize);
    Some((
        path,
        TemplateSource {
            text: allocator.alloc_str(text),
            start,
            start_line,
            start_column,
            raw_offsets,
        },
    ))
}

/// The 0-based line and UTF-16 character of byte `offset`, as TypeScript's
/// `getLineAndCharacterOfPosition` gives them: `\r\n`, `\r`, `\n`, U+2028 and
/// U+2029 each end a line.
fn typescript_line_and_character(source: &str, offset: usize) -> (u32, u32) {
    let (mut line, mut character) = (0, 0);
    let mut chars = source[..offset.min(source.len())].chars().peekable();
    while let Some(c) = chars.next() {
        match c {
            '\r' | '\n' | '\u{2028}' | '\u{2029}' => {
                if c == '\r' && chars.peek() == Some(&'\n') {
                    chars.next();
                }
                line += 1;
                character = 0;
            }
            _ => character += utf16_len(c),
        }
    }
    (line, character)
}

/// The template text Angular parses from a string or template literal's raw
/// text (between the quotes), with the byte offset in the source of the
/// character each text byte comes from. This is what Angular's
/// `EscapedCharacterCursor` reads, and ngtsc parses the raw text with it: an
/// escaped character comes from its backslash. For valid JavaScript the text
/// is the literal's value, except where the cursor reads an escape another
/// way:
///
/// - an octal escape takes up to three octal digits (`\400` is U+0100, not
///   `\40` then `0`);
/// - a line continuation skips one character only, so `\` CR LF keeps the
///   LF, and `\` U+2028 or U+2029 keeps that character;
/// - after a `\` LF or `\` CR line continuation, the next character is read
///   as written, even a backslash (`\` LF `\n` is a backslash then `n`).
///
/// A lone surrogate (`\uD83D`) is stored as `util::lone_surrogate`
/// describes, like oxc's value of the literal. A template literal's value
/// reads a CR LF or CR line break as LF, and so does this text.
///
/// `None` for text that is not valid JavaScript: an escape with bad hex
/// digits, or a backslash at the end.
pub(crate) fn cook_literal(
    raw: &str,
    base: u32,
    is_template_literal: bool,
) -> Option<(String, Vec<u32>)> {
    let mut out = Cooked {
        text: String::with_capacity(raw.len()),
        offsets: Vec::with_capacity(raw.len()),
        base,
        high_surrogate: None,
    };
    let mut chars = raw.char_indices().peekable();
    // Whether the next character is read as written, after a line continuation.
    let mut as_written = false;
    while let Some((at, c)) = chars.next() {
        if std::mem::take(&mut as_written) || c != '\\' {
            if c == '\r' && is_template_literal {
                chars.next_if(|&(_, c)| c == '\n');
                out.push('\n', at);
            } else {
                out.push(c, at);
            }
            continue;
        }
        let (_, escape) = chars.next()?;
        match escape {
            'n' => out.push('\n', at),
            'r' => out.push('\r', at),
            't' => out.push('\t', at),
            'b' => out.push('\u{8}', at),
            'f' => out.push('\u{c}', at),
            'v' => out.push('\u{b}', at),
            'x' => out.push_code_point(hex_digits(&mut chars, 2)?, at)?,
            'u' => {
                let code_point = if chars.next_if(|&(_, c)| c == '{').is_some() {
                    let mut value: u32 = 0;
                    let mut digits = 0;
                    loop {
                        let (_, c) = chars.next()?;
                        if c == '}' {
                            break;
                        }
                        value = value.checked_mul(16)?.checked_add(c.to_digit(16)?)?;
                        digits += 1;
                    }
                    (digits > 0).then_some(value)?
                } else {
                    hex_digits(&mut chars, 4)?
                };
                out.push_code_point(code_point, at)?;
            }
            '0'..='7' => {
                let mut value = escape.to_digit(8)?;
                for _ in 0..2 {
                    let Some((_, digit)) = chars.next_if(|(_, c)| c.is_digit(8)) else { break };
                    value = value * 8 + digit.to_digit(8)?;
                }
                out.push_code_point(value, at)?;
            }
            // The line break is skipped and the next character, the LF of a CR
            // LF included, is read as written.
            '\r' | '\n' => as_written = true,
            other => out.push(other, at),
        }
    }
    out.flush_high_surrogate();
    Some((out.text, out.offsets))
}

/// The value of `count` hex digits.
fn hex_digits(
    chars: &mut std::iter::Peekable<std::str::CharIndices<'_>>,
    count: usize,
) -> Option<u32> {
    (0..count).try_fold(0, |value, _| Some(value * 16 + chars.next()?.1.to_digit(16)?))
}

/// The text [`cook_literal`] builds, with the source offset of each byte.
struct Cooked {
    text: String,
    offsets: Vec<u32>,
    base: u32,
    /// A high surrogate code unit not yet written, and the raw offset of its
    /// escape: a low surrogate right after it makes one character with it.
    high_surrogate: Option<(u32, usize)>,
}

impl Cooked {
    fn push(&mut self, c: char, at: usize) {
        self.flush_high_surrogate();
        self.push_str(c.encode_utf8(&mut [0; 4]), at);
    }

    fn push_str(&mut self, s: &str, at: usize) {
        self.text.push_str(s);
        let at = self.base.saturating_add(u32::try_from(at).unwrap_or(u32::MAX));
        self.offsets.extend(std::iter::repeat_n(at, s.len()));
    }

    /// Writes code point `value`, which may be one half of a surrogate pair.
    /// `None` past U+10FFFF.
    fn push_code_point(&mut self, value: u32, at: usize) -> Option<()> {
        match value {
            0xD800..=0xDBFF => {
                self.flush_high_surrogate();
                self.high_surrogate = Some((value, at));
            }
            0xDC00..=0xDFFF => match self.high_surrogate.take() {
                Some((high, high_at)) => {
                    let c = char::from_u32(0x10000 + ((high - 0xD800) << 10) + (value - 0xDC00))?;
                    self.push(c, high_at);
                }
                None => self.push_lone_surrogate(value, at),
            },
            _ => self.push(char::from_u32(value)?, at),
        }
        Some(())
    }

    fn flush_high_surrogate(&mut self) {
        if let Some((high, at)) = self.high_surrogate.take() {
            self.push_lone_surrogate(high, at);
        }
    }

    fn push_lone_surrogate(&mut self, unit: u32, at: usize) {
        let unit = u16::try_from(unit).unwrap_or(0xD800);
        self.push_str(&crate::util::lone_surrogate::stored(unit), at);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn resources_are_next_to_the_component() {
        let path = |url| resource_path("/w/src/a.ts", url, Some(&["/w".to_string()]));
        assert_eq!(path("./a.css"), "/w/src/a.css");
        assert_eq!(path("a.css"), "/w/src/a.css");
        assert_eq!(path("../b/./a.css"), "/w/b/a.css");
        assert_eq!(path("/styles/a.css"), "/w/styles/a.css");
        assert_eq!(resource_path("/w/a.ts", "/a.css", None), "/a.css");
        assert_eq!(resource_path("C:\\w\\a.ts", "..\\a.css", None), "C:/a.css");
        assert_eq!(resource_path("a.ts", "./a.css", None), "a.css");
        assert_eq!(resource_path("src/a.ts", "./a.css", None), "src/a.css");
    }

    #[test]
    fn relative_to_the_first_root_that_contains_the_file() {
        let roots = ["/w/lib".to_string(), "/w".to_string()];
        let rel = |file| project_relative_path(file, &roots, true);
        assert_eq!(rel("/w/src/a.ts").as_deref(), Some("src/a.ts"));
        assert_eq!(rel("/w/lib/b.ts").as_deref(), Some("b.ts"));
        assert_eq!(rel("/x/a.ts"), None);
        assert_eq!(rel("/w/./src/../a.ts").as_deref(), Some("a.ts"));
        assert_eq!(
            project_relative_path("C:\\w\\src\\a.ts", &["C:/w".to_string()], true).as_deref(),
            Some("src/a.ts")
        );
    }

    #[test]
    fn a_url_is_relative_to_the_directory_of_its_file() {
        for (file, url, expected) in [
            ("/w/src/a.ts", "./a.html", "/w/src/a.html"),
            ("/w/src/a.ts", "sub/a.html", "/w/src/sub/a.html"),
            ("/w/src/a.ts", "../a.html", "/w/a.html"),
            ("/a.ts", "../../a.html", "/a.html"),
            ("/w/a.ts", "/x/a.html", "/x/a.html"),
            ("a.ts", "./a.html", "a.html"),
            ("a.ts", "../a.html", "../a.html"),
            ("./src/a.ts", "../../a.html", "../a.html"),
            ("../src/a.ts", "../../a.html", "../../a.html"),
            ("C:\\w\\src\\a.ts", ".\\a.html", "C:/w/src/a.html"),
            ("C:/w/a.ts", "D:/x/a.html", "D:/x/a.html"),
            ("C:/a.ts", "../../a.html", "C:/a.html"),
            ("/w/src/../a.ts", "./a.html", "/w/a.html"),
        ] {
            assert_eq!(resource_path(file, url, None), expected, "{url} in {file}");
        }
    }

    /// `project_relative_path` on a case-insensitive file system, with the
    /// working directory `/W/Proj`.
    fn insensitive(file: &str, roots: &[&str]) -> Option<String> {
        let roots: Vec<String> = roots.iter().map(ToString::to_string).collect();
        project_relative_path_in(file, &roots, false, &|| Some("/W/Proj".to_string()))
    }

    #[test]
    fn lowercased_on_a_case_insensitive_file_system() {
        // As ngtsc 22.2.3 gives them on macOS.
        assert_eq!(insensitive("/W/Proj/Src/A.ts", &["/W/Proj"]).as_deref(), Some("src/a.ts"));
        assert_eq!(insensitive("/W/Proj/Src/A.ts", &["/w/proj"]).as_deref(), Some("src/a.ts"));
        assert_eq!(insensitive("/W/Proj/Src/A.ts", &["/W/Proj/"]).as_deref(), Some("src/a.ts"));
        assert_eq!(insensitive("/W/Proj/Src/A.ts", &["/W/Other"]), None);
        // A relative root resolves against the working directory, and the
        // whole path is lowercased after that.
        assert_eq!(insensitive("/W/Proj/Src/A.ts", &["Src"]).as_deref(), Some("a.ts"));
        assert_eq!(insensitive("/W/Proj/Src/A.ts", &["src"]).as_deref(), Some("a.ts"));
        assert_eq!(insensitive("/w/proj/src/A.ts", &["src"]).as_deref(), Some("a.ts"));
        // With the case kept, a root in another case holds nothing.
        let cwd = || Some("/W/Proj".to_string());
        assert_eq!(
            project_relative_path_in("/W/Proj/Src/A.ts", &["src".to_string()], true, &cwd),
            None
        );
    }

    #[test]
    fn lowercased_windows_paths() {
        // The drive letter is compared without case too.
        assert_eq!(insensitive("C:\\W\\Src\\A.ts", &["C:/W"]).as_deref(), Some("src/a.ts"));
        assert_eq!(insensitive("c:/w/src/a.ts", &["C:/W"]).as_deref(), Some("src/a.ts"));
        assert_eq!(insensitive("C:\\W\\Src\\A.ts", &["c:\\w"]).as_deref(), Some("src/a.ts"));
        // With the case kept, as before.
        assert_eq!(project_relative_path("C:\\W\\Src\\A.ts", &["c:/W".to_string()], true), None);
    }

    #[test]
    fn lowercased_like_typescript() {
        // ngtsc 22.2.3 output on macOS. TypeScript keeps `İ` and lowercases
        // each run between `a-z`, `0-9`, `.`, `/` and the like on its own.
        let rel = |file| insensitive(file, &["/w"]);
        assert_eq!(rel("/w/Ä/App.ts").as_deref(), Some("ä/app.ts"));
        assert_eq!(rel("/w/ΑΣ/X.ts").as_deref(), Some("ας/x.ts"));
        assert_eq!(rel("/w/ΑΣ.ts").as_deref(), Some("ας.ts"));
        assert_eq!(rel("/w/ΑΣa/Y.ts").as_deref(), Some("αςa/y.ts"));
        assert_eq!(rel("/w/İx/D.ts").as_deref(), Some("İx/d.ts"));
    }

    #[test]
    fn cooks_escapes_to_their_backslash() {
        let (cooked, offsets) = cook_literal(
            r"a\nb\x3Cc\u{41}\
d",
            10,
            false,
        )
        .unwrap();
        assert_eq!(cooked, "a\nb<cAd");
        assert_eq!(offsets, vec![10, 11, 13, 14, 18, 19, 27]);
        assert_eq!(cook_literal("a\r\nb", 0, true).unwrap().0, "a\nb");
        // A surrogate pair is one character, at the first backslash; a lone
        // surrogate is stored in 7 bytes, at its backslash.
        assert_eq!(
            cook_literal(r"\uD83D\uDE00b", 5, false).unwrap(),
            ("😀b".into(), vec![5, 5, 5, 5, 17])
        );
        let (lone, offsets) = cook_literal(r"\uD83Db", 0, false).unwrap();
        assert_eq!(lone.len(), 8);
        assert_eq!(offsets, vec![0, 0, 0, 0, 0, 0, 0, 6]);
        // An octal escape takes its digits, `\0` included.
        assert_eq!(
            cook_literal(r"\101\0b\08", 0, false).unwrap(),
            ("A\0b\08".into(), vec![0, 4, 6, 7, 9])
        );
        // Not JavaScript.
        for raw in [r"\x4", r"\xZZ", r"\u{}", r"\u{110000}", r"\u12", "a\\"] {
            assert_eq!(cook_literal(raw, 0, false), None, "{raw:?}");
        }
    }

    /// `literal` as oxc reads its value, in a script (where legacy octal
    /// escapes are allowed).
    fn oxc_value(literal: &str) -> String {
        use oxc_ast::ast::{Expression, Statement};
        let allocator = Allocator::default();
        let source = allocator.alloc_str(&format!("({literal});"));
        let ret = oxc_parser::Parser::new(&allocator, source, oxc_span::SourceType::cjs()).parse();
        let Some(Statement::ExpressionStatement(statement)) = ret.program.body.first() else {
            panic!("{literal:?} does not parse");
        };
        let Expression::ParenthesizedExpression(paren) = &statement.expression else {
            panic!("{literal:?} is not parenthesized");
        };
        let value = match &paren.expression {
            Expression::StringLiteral(lit) => lit.value,
            Expression::TemplateLiteral(lit) => lit.quasis[0].value.cooked.unwrap(),
            _ => panic!("{literal:?} is not a literal"),
        };
        crate::util::lone_surrogate::js_str_to_str(value).into_owned()
    }

    #[test]
    fn cooks_the_value_oxc_reads() {
        // Each raw text, and whether it is valid in a template literal too
        // (octal escapes, `\8` and `\9` are not).
        for (raw, in_template_literal) in [
            ("plain é😀", true),
            (r#"\n\r\t\b\f\v\'\"\\\`\$\a"#, true),
            (r"\x41\x3c\u0041\u00e9\u{1F600}\u{41}\u{0000041}", true),
            (r"\uD83D\uDE00 \uD83D \uDE00 \uDE00\uD83D \uD83D\u{DE00} \uD83D\uD83D", true),
            (r"\u{D83D}x\u{DE00}", true),
            (r"\0x\0", true),
            (r"\101\0\00\000\08\377\3777\47\1234\7", false),
            (r"\8\9\😀", false),
            ("\\😀", true),
            ("a\\\nb\\\rc", true),
            ("\u{2028}a\u{2029}", true),
        ] {
            for quote in ['\'', '`'] {
                if quote == '`' && !in_template_literal {
                    continue;
                }
                let literal = format!("{quote}{raw}{quote}");
                let (cooked, offsets) = cook_literal(raw, 0, quote == '`').unwrap();
                assert_eq!(cooked, oxc_value(&literal), "{literal:?}");
                assert_eq!(offsets.len(), cooked.len(), "{literal:?}");
            }
        }
        // Template literals read CR LF and CR as LF.
        assert_eq!(cook_literal("a\r\nb\rc", 0, true).unwrap().0, oxc_value("`a\r\nb\rc`"));
    }

    /// Where Angular's `EscapedCharacterCursor` reads an escape another way
    /// than JavaScript, the text is what ngtsc 22.3.0 compiles.
    #[test]
    fn cooks_escapes_like_angular_where_javascript_differs() {
        let cook = |raw| cook_literal(raw, 0, false).unwrap();
        // Three octal digits, past `\377`.
        assert_eq!(oxc_value(r"'\400'"), " 0");
        assert_eq!(cook(r"\400"), ("\u{100}".into(), vec![0, 0]));
        assert_eq!(cook(r"\777").0, "\u{1FF}");
        assert_eq!(cook(r"\4000").0, "\u{100}0");
        // A line continuation skips one character.
        assert_eq!(cook("a\\\r\nb"), ("a\nb".into(), vec![0, 3, 4]));
        assert_eq!(cook("a\\\u{2028}b"), ("a\u{2028}b".into(), vec![0, 1, 1, 1, 5]));
        assert_eq!(cook("a\\\u{2029}b").0, "a\u{2029}b");
        assert_eq!(cook_literal("a\\\r\nb", 0, true).unwrap().0, "a\nb");
        // After `\` LF and `\` CR, the next character is read as written.
        assert_eq!(cook("a\\\n\\nb"), ("a\\nb".into(), vec![0, 3, 4, 5]));
        assert_eq!(cook("a\\\r\\nb").0, "a\\nb");
        assert_eq!(cook("a\\\n\\\nb").0, "a\\\nb");
        // The escape after it is a lone low surrogate.
        assert_eq!(
            cook("a\\\n\\uD83D\\uDE00b").0,
            format!("a\\uD83D{}b", crate::util::lone_surrogate::stored(0xDE00))
        );
        // After `\` CR LF the LF is that character, and escapes go on.
        assert_eq!(cook("a\\\r\n\\nb").0, "a\n\nb");
        assert_eq!(cook("a\\\u{2028}\\nb").0, "a\u{2028}\nb");
    }

    #[test]
    fn version_gate() {
        assert!(supports_attach_source_locations(None));
        assert!(!supports_attach_source_locations(Some(AngularVersion::new(19, 0, 5))));
        assert!(supports_attach_source_locations(Some(AngularVersion::new(19, 1, 0))));
        let next = |n| Some(AngularVersion::new(19, 1, 0).with_prerelease(Prerelease::Next(n)));
        assert!(!supports_attach_source_locations(next(2)));
        assert!(supports_attach_source_locations(next(3)));
    }
}
