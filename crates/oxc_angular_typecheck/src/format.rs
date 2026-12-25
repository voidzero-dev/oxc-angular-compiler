//! Prints diagnostics as ngc does.
//!
//! Ports the formatting functions of TypeScript's `program.ts` and `watch.ts`, and
//! `formatDiagnostics` and `exitCodeFromResult` of `compiler-cli/src/perform_compile.ts`.

use std::fmt::Write as _;

use rustc_hash::{FxHashMap, FxHashSet};

use oxc_angular_binder::changes::{Change, Changes};

use crate::config::Config;
use crate::diagnostic::{Category, Diagnostic, Location, Source, code_text};
use crate::errors::UNKNOWN_ERROR_CODE;
use crate::source_text::SourceText;

const GREY: &str = "\x1b[90m";
const RED: &str = "\x1b[91m";
const YELLOW: &str = "\x1b[93m";
const BLUE: &str = "\x1b[94m";
const CYAN: &str = "\x1b[96m";
const GUTTER_STYLE: &str = "\x1b[7m";
const RESET: &str = "\x1b[0m";
const ELLIPSIS: &str = "...";
const HALF_INDENT: &str = "  ";
const INDENT: &str = "    ";

/// `ts.FormatDiagnosticsHost`: what the text of a diagnostic depends on.
#[derive(Clone, Debug)]
pub struct FormatHost {
    /// File names are printed relative to this directory.
    pub current_directory: String,
    /// What ends a line.
    pub new_line: &'static str,
    /// What the version of Angular changed.
    pub changes: Changes,
}

impl FormatHost {
    /// `getFormatDiagnosticsHost`: file names are relative to the directory of the tsconfig.
    pub fn new(config: &Config) -> Self {
        use tsrs_core::compileroptions::NewLineKind;
        let new_line = match config.compiler_options().new_line {
            NewLineKind::None => SYSTEM_NEW_LINE,
            NewLineKind::LF => "\n",
            NewLineKind::CRLF => "\r\n",
        };
        Self { current_directory: config.base_path(), new_line, changes: config.angular.changes }
    }

    /// The host for errors of the configuration, which has no options then.
    pub fn without_options(current_directory: impl Into<String>) -> Self {
        Self {
            current_directory: current_directory.into(),
            new_line: SYSTEM_NEW_LINE,
            changes: Changes::NEWEST,
        }
    }

    /// `convertToRelativePath`.
    fn relative_path(&self, name: &str) -> String {
        if !is_rooted(name) {
            return name.to_string();
        }
        let from = path_components(&self.current_directory);
        let to = path_components(name);
        let common = from
            .iter()
            .zip(&to)
            .enumerate()
            .take_while(|(index, (a, b))| a == b || *index == 0 && a.eq_ignore_ascii_case(b))
            .count();
        if common == 0 {
            // On another drive.
            return format!("{}{}", to[0], to[1..].join("/"));
        }
        let up = std::iter::repeat_n("..", from.len() - common);
        up.chain(to[common..].iter().map(String::as_str)).collect::<Vec<_>>().join("/")
    }
}

/// `ts.sys.newLine`.
const SYSTEM_NEW_LINE: &str = if cfg!(windows) { "\r\n" } else { "\n" };

/// `isRootedDiskPath`.
fn is_rooted(path: &str) -> bool {
    let bytes = path.as_bytes();
    matches!(bytes, [b'/' | b'\\', ..])
        || matches!(bytes, [drive, b':', b'/' | b'\\', ..] if drive.is_ascii_alphabetic())
}

/// `reducePathComponents(getPathComponents(path))` for an absolute path: the root comes first.
fn path_components(path: &str) -> Vec<String> {
    let path = path.replace('\\', "/");
    let root = path.find('/').map_or(path.len(), |slash| slash + 1);
    let (root, rest) = path.split_at(root);
    let mut components = vec![root.to_string()];
    for component in rest.split('/') {
        match component {
            "" | "." => {}
            ".." => {
                // Not the root.
                if components.len() > 1 {
                    components.pop();
                }
            }
            _ => components.push(component.to_string()),
        }
    }
    components
}

/// `formatDiagnostics` of ngc, which always has colors.
pub fn format_diagnostics_with_color_and_context(
    diagnostics: &[Diagnostic],
    host: &FormatHost,
) -> String {
    let mut output = String::new();
    for diagnostic in diagnostics {
        with_color_and_context(&mut output, diagnostic, host);
    }
    output
}

fn with_color_and_context(output: &mut String, diagnostic: &Diagnostic, host: &FormatHost) {
    let new_line = host.new_line;
    if let Some(location) = &diagnostic.location {
        format_location(output, location, host);
        output.push_str(" - ");
    }
    let color = category_format(diagnostic.category);
    let name = diagnostic.category.name();
    let _ = write!(output, "{color}{name}{RESET}{GREY} {}: {RESET}", code_text(diagnostic.code));
    output.push_str(&diagnostic.message.flatten(new_line));
    // `File_appears_to_be_binary`
    if let Some(location) = diagnostic.location.as_ref().filter(|_| diagnostic.code != 1490) {
        output.push_str(new_line);
        format_code_span(output, location, "", color, new_line);
    }
    // TypeScript ends the line also before an empty list, which all diagnostics of templates have.
    let has_list =
        diagnostic.type_check_id.is_some() && host.changes.has(Change::ListsOfRelatedInformation);
    if has_list || !diagnostic.related.is_empty() {
        output.push_str(new_line);
        for related in &diagnostic.related {
            if let Some(location) = &related.location {
                output.push_str(new_line);
                output.push_str(HALF_INDENT);
                format_location(output, location, host);
                format_code_span(output, location, INDENT, CYAN, new_line);
            }
            output.push_str(new_line);
            output.push_str(INDENT);
            output.push_str(&related.message.flatten(new_line));
        }
    }
    output.push_str(new_line);
}

/// `ts.formatDiagnostics`: a line for each message, without colors.
pub fn format_diagnostics(diagnostics: &[Diagnostic], host: &FormatHost) -> String {
    let mut output = String::new();
    for diagnostic in diagnostics {
        if let Some(Location { file, start, .. }) = &diagnostic.location {
            let (line, character) = file.line_and_character(*start);
            let name = host.relative_path(&file.name);
            let _ = write!(output, "{name}({},{}): ", line + 1, character + 1);
        }
        let category = diagnostic.category.name();
        let message = diagnostic.message.flatten(host.new_line);
        let code = code_text(diagnostic.code);
        let _ = write!(output, "{category} {code}: {message}{}", host.new_line);
    }
    output
}

fn category_format(category: Category) -> &'static str {
    match category {
        Category::Error => RED,
        Category::Warning => YELLOW,
        // TypeScript gives up on a suggestion here.
        Category::Suggestion | Category::Message => BLUE,
    }
}

fn format_location(output: &mut String, location: &Location, host: &FormatHost) {
    let (line, character) = location.file.line_and_character(location.start);
    let name = host.relative_path(&location.file.name);
    let _ = write!(
        output,
        "{CYAN}{name}{RESET}:{YELLOW}{}{RESET}:{YELLOW}{}{RESET}",
        line + 1,
        character + 1
    );
}

fn format_code_span(
    output: &mut String,
    location: &Location,
    indent: &str,
    squiggle_color: &str,
    new_line: &str,
) {
    let file: &SourceText = &location.file;
    let (first_line, first_line_char) = file.line_and_character(location.start);
    let (last_line, last_line_char) = file.line_and_character(location.start + location.length);
    let starts = file.line_starts();

    let has_more_than_five_lines = last_line - first_line >= 4;
    let mut gutter_width = (last_line + 1).to_string().len();
    if has_more_than_five_lines {
        gutter_width = gutter_width.max(ELLIPSIS.len());
    }

    let mut line = first_line;
    while line <= last_line {
        output.push_str(new_line);
        // If the error spans over 5 lines, we'll only show the first 2 and last 2 lines,
        // so we'll skip ahead to the second-to-last line.
        if has_more_than_five_lines && first_line + 1 < line && line < last_line - 1 {
            let _ =
                write!(output, "{indent}{GUTTER_STYLE}{ELLIPSIS:>gutter_width$}{RESET} {new_line}");
            line = last_line - 1;
        }

        let start = starts.get(line as usize).copied().unwrap_or_default();
        let end = starts.get(line as usize + 1).copied().unwrap_or_else(|| file.utf16_len());
        // trim from end, and convert tabs to single spaces
        let content = file.slice(start, end).trim_end_matches(is_js_white_space).replace('\t', " ");

        // Output the gutter and the actual contents of the line.
        let _ = write!(
            output,
            "{indent}{GUTTER_STYLE}{:>gutter_width$}{RESET} {content}{new_line}",
            line + 1
        );
        // Output the gutter and the error span for the line using tildes.
        let _ =
            write!(output, "{indent}{GUTTER_STYLE}{:>gutter_width$}{RESET} {squiggle_color}", "");
        // If we're on the last line, then limit it to the last character of the last line.
        let first = if line == first_line { first_line_char } else { 0 };
        let last = if line == last_line { last_line_char } else { u32::MAX };
        squiggles(output, &content, first, last);
        output.push_str(RESET);
        line += 1;
    }
}

/// Writes a tilde below each UTF-16 unit of a line between two others, and a space below those
/// before.
fn squiggles(output: &mut String, line: &str, start: u32, end: u32) {
    let mut position = 0;
    for character in line.chars() {
        for _ in 0..character.len_utf16() {
            if position < start {
                output.push(if is_js_white_space(character) { character } else { ' ' });
            } else if position < end {
                output.push('~');
            }
            position += 1;
        }
    }
}

/// `\s` of a JavaScript regular expression.
fn is_js_white_space(character: char) -> bool {
    character == '\u{feff}' || character.is_whitespace() && character != '\u{85}'
}

/// `getErrorSummaryText`: `Found 2 errors in 1 file.` and so on, as `tsc` ends with. ngc prints
/// no such thing.
pub fn error_summary_text(diagnostics: &[Diagnostic], host: &FormatHost) -> String {
    let new_line = host.new_line;
    // `getFilesInErrorForSummary`: the line of a file is that of its first diagnostic.
    let mut lines: FxHashMap<&str, u32> = FxHashMap::default();
    for location in diagnostics.iter().filter_map(|diagnostic| diagnostic.location.as_ref()) {
        lines
            .entry(&location.file.name)
            .or_insert_with(|| location.file.line_and_character(location.start).0 + 1);
    }
    let errors = || diagnostics.iter().filter(|diagnostic| diagnostic.is_error());
    let error_count = errors().count();
    let Some(first) = errors().next() else { return String::new() };
    // The files with errors, in the order of their first one, with their numbers of errors.
    let mut counts: FxHashMap<&str, usize> = FxHashMap::default();
    let mut seen = FxHashSet::default();
    let mut files = Vec::new();
    for location in errors().filter_map(|diagnostic| diagnostic.location.as_ref()) {
        let name = location.file.name.as_str();
        *counts.entry(name).or_default() += 1;
        if seen.insert(name) {
            files.push(name);
        }
    }
    let pretty_path = |name: &str| {
        let line = lines.get(name).copied().unwrap_or_default();
        format!("{}{GREY}:{line}{RESET}", host.relative_path(name))
    };

    let message = match (error_count, &files[..]) {
        (1, _) => match &first.location {
            Some(location) => format!("Found 1 error in {}", pretty_path(&location.file.name)),
            None => "Found 1 error.".to_string(),
        },
        (_, []) => format!("Found {error_count} errors."),
        (_, [file]) => {
            format!(
                "Found {error_count} errors in the same file, starting at: {}",
                pretty_path(file)
            )
        }
        (_, files) => format!("Found {error_count} errors in {} files.", files.len()),
    };
    let mut output = format!("{new_line}{message}{new_line}{new_line}");
    if files.len() > 1 {
        // `createTabularErrorsDisplay`
        const HEADER: &str = "Errors  Files";
        const COLUMN: usize = "Errors".len();
        let digits = |count: usize| count.to_string().len();
        let most = counts.values().copied().max().unwrap_or_default();
        let width = COLUMN.max(digits(most));
        let _ = writeln!(output, "{:padding$}{HEADER}", "", padding = width - COLUMN);
        for file in files {
            let _ = writeln!(output, "{:>width$}  {}", counts[file], pretty_path(file));
        }
    }
    output
}

/// `exitCodeFromResult`.
pub fn exit_code(diagnostics: &[Diagnostic]) -> i32 {
    if !diagnostics.iter().any(Diagnostic::is_error) {
        // If we have a result and didn't get any errors, we succeeded.
        return 0;
    }
    // Return 2 if any of the errors were unknown.
    let is_unknown = |diagnostic: &Diagnostic| {
        diagnostic.source == Source::Angular && diagnostic.code == UNKNOWN_ERROR_CODE
    };
    if diagnostics.iter().any(is_unknown) { 2 } else { 1 }
}
