//! Where generated code comes from, for the source map.
//!
//! ngtsc gives the TypeScript nodes it generates a source map range, and TypeScript's emitter maps
//! the start and the end of each such node. The [`JsEmitter`](super::emitter::JsEmitter) prints
//! text instead of nodes, so it records the same two [`Mark`]s in the text ([`EmittedCode`]). The
//! marks move along with the text until it is put into the file, whose map [`MarkTokens`] then
//! writes as TypeScript does.

use std::rc::Rc;

use oxc_sourcemap::SourceMapBuilder;
use oxc_span::Span;
use rustc_hash::FxHashMap;

use crate::util::{LineIndex, is_line_break};

/// Set in the offsets of an Output AST span that points into the file of the class. The other
/// spans point into the component's template.
const IN_FILE: u32 = 1 << 31;

/// Set, next to [`IN_FILE`], in those of what a host binding compiles to.
const HOST_BINDING: u32 = 1 << 30;

/// The Output AST span of a node of the class's file. ngtsc emits such a node as it is, so all of
/// it is mapped (see [`is_file_node`]).
pub fn file_span(span: Span) -> Span {
    Span::new(span.start | IN_FILE, span.end | IN_FILE)
}

/// Whether an Output AST span is a [`file_span`].
pub fn is_file_node(span: Span) -> bool {
    span.start & (IN_FILE | HOST_BINDING) == IN_FILE
}

/// The Output AST span of the host bindings of the class whose name is at `class_name`. ngtsc
/// parses each of them as if it were written there. Its code is generated, as a template's is.
pub fn host_bindings_span(class_name: Span) -> Span {
    let Span { start, end, .. } = file_span(class_name);
    Span::new(start | HOST_BINDING, end | HOST_BINDING)
}

/// The text from `offset` on, up to the next mark, comes from `position`.
///
/// The emitter's positions are the offsets of Output AST spans (see [`file_span`]). Those of an
/// [`Edit`](crate::optimizer::Edit) are offsets in the edited file or in one of the [`MapFiles`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Mark {
    /// Byte offset in the generated text.
    pub offset: u32,
    /// Where the text comes from.
    pub position: u32,
}

/// Generated code, with its marks when there will be a source map.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EmittedCode {
    /// The text.
    pub code: String,
    /// In ascending order of the offsets. Several marks at one offset are in the order in which
    /// TypeScript's emitter would map them.
    pub marks: Vec<Mark>,
}

impl EmittedCode {
    /// Appends text without a source.
    pub fn push_str(&mut self, text: &str) {
        self.code.push_str(text);
    }

    /// Appends generated code.
    pub fn push_code(&mut self, code: &EmittedCode) {
        let start = offset_of(self.code.len());
        self.marks
            .extend(code.marks.iter().map(|mark| Mark { offset: start + mark.offset, ..*mark }));
        self.code.push_str(&code.code);
    }

    /// Appends a line, after a line break if there is code already.
    pub fn push_line(&mut self, line: &EmittedCode) {
        if !self.is_empty() {
            self.push_str("\n");
        }
        self.push_code(line);
    }

    /// This code between `before` and `after`, which have no source.
    pub fn between(&self, before: &str, after: &str) -> Self {
        let mut code = Self {
            code: String::with_capacity(before.len() + self.code.len() + after.len()),
            marks: Vec::with_capacity(self.marks.len()),
        };
        code.push_str(before);
        code.push_code(self);
        code.push_str(after);
        code
    }

    /// Appends `static {name} = {value};` as a line.
    pub fn push_static_field(&mut self, name: &str, value: &EmittedCode) {
        self.code.reserve(name.len() + value.code.len() + "\nstatic  = ;".len());
        if !self.is_empty() {
            self.push_str("\n");
        }
        self.push_str("static ");
        self.push_str(name);
        self.push_str(" = ");
        self.push_code(value);
        self.push_str(";");
    }

    /// Appends `, {name}: {value}`, a property of an object literal.
    pub fn push_property(&mut self, name: &str, value: &str) {
        self.push_str(", ");
        self.push_str(name);
        self.push_str(": ");
        self.push_str(value);
    }

    /// Maps the start of each line that has no mark there to the position of the last mark before
    /// it, and to `position` before the first mark.
    pub fn mark_lines(&mut self, mut position: u32) {
        let marks = std::mem::take(&mut self.marks);
        let mut rest = marks.into_iter().peekable();
        let mut line_start = Some(0);
        let mut chars = self.code.char_indices().peekable();
        while let Some(offset) = line_start.take() {
            while let Some(mark) = rest.next_if(|mark| mark.offset < offset) {
                position = mark.position;
                self.marks.push(mark);
            }
            if rest.peek().is_none_or(|mark| mark.offset != offset) {
                self.marks.push(Mark { offset, position });
            }
            while let Some((_, c)) = chars.next() {
                if is_line_break(c, chars.peek().map(|&(_, next)| next)) {
                    line_start = chars.peek().map(|&(next, _)| offset_of(next));
                    break;
                }
            }
        }
        self.marks.extend(rest);
    }

    /// Replaces the first occurrence of `old`, if any.
    pub fn replace_first(&mut self, old: &EmittedCode, new: &EmittedCode) {
        let Some(start) = self.code.find(&old.code) else { return };
        let tail = self.code.split_off(start + old.code.len());
        self.code.truncate(start);
        let (start, end) = (offset_of(start), offset_of(start + old.code.len()));
        let mut marks = std::mem::take(&mut self.marks);
        let mut tail_marks = marks.split_off(marks.partition_point(|mark| mark.offset <= end));
        for mark in &mut tail_marks {
            mark.offset -= end;
        }
        marks.truncate(marks.partition_point(|mark| mark.offset < start));
        self.marks = marks;
        self.push_code(new);
        self.push_code(&EmittedCode { code: tail, marks: tail_marks });
    }

    /// Replaces every occurrence of `old`, which is not empty, and the marks in it. What comes after
    /// it stays mapped as it was.
    pub fn replace_all(&mut self, old: &str, new: &EmittedCode) {
        let Self { code, marks } = std::mem::take(self);
        let mut marks = marks.into_iter().peekable();
        let mut position = None;
        let mut copied = 0;
        let starts = code.match_indices(old).map(|(start, _)| start);
        for end in starts.chain([code.len()]) {
            let is_last = end == code.len();
            let (from, to) = (offset_of(copied), offset_of(self.code.len()));
            while let Some(mark) = marks.next_if(|mark| is_last || mark.offset < offset_of(end)) {
                position = Some(mark.position);
                self.marks.push(Mark { offset: mark.offset - from + to, ..mark });
            }
            self.push_str(&code[copied..end]);
            if !is_last {
                self.push_code(new);
                copied = end + old.len();
                while let Some(mark) = marks.next_if(|mark| mark.offset < offset_of(copied)) {
                    position = Some(mark.position);
                }
                if let Some(position) = position
                    && !new.marks.is_empty()
                {
                    self.marks.push(Mark { offset: offset_of(self.code.len()), position });
                }
            }
        }
    }

    /// Whether there is no text.
    pub fn is_empty(&self) -> bool {
        self.code.is_empty()
    }

    /// Replaces the emitter's positions by those of the source map: the offset in the file for a
    /// span that points there, and what `in_template` gives for one in the template, if anything.
    pub fn resolve_positions(&mut self, in_template: impl Fn(u32) -> Option<u32>) {
        self.marks.retain_mut(|mark| {
            let position = match mark.position {
                position if position >= IN_FILE => Some(position - IN_FILE),
                position => in_template(position),
            };
            mark.position = position.unwrap_or_default();
            position.is_some()
        });
    }

    /// The code with its own source map, whose only source is `source`, the text that the
    /// positions are offsets in. `None` when nothing is mapped.
    pub fn into_code_and_map(
        self,
        source_name: &str,
        source: &str,
        file: Option<&str>,
    ) -> (String, Option<oxc_sourcemap::OwnedSourceMap>) {
        if self.marks.is_empty() {
            return (self.code, None);
        }
        let mut builder = SourceMapBuilder::default();
        if let Some(file) = file {
            builder.set_file(file);
        }
        let source_id = builder.set_source_and_content(source_name, source);
        let (generated, source) = (LineIndex::of_text(&self.code), LineIndex::of_text(source));
        let mut tokens = MarkTokens::default();
        for mark in &self.marks {
            let to = (source_id, line_and_column(&source, mark.position));
            tokens.add(&mut builder, line_and_column(&generated, mark.offset), to);
        }
        tokens.finish(&mut builder);
        let map = builder.into_owned_sourcemap();
        (self.code, Some(map))
    }
}

impl From<String> for EmittedCode {
    fn from(code: String) -> Self {
        Self { code, marks: Vec::new() }
    }
}

/// An offset in a text, which is under 4 GiB like every source `Span` can point into.
#[expect(clippy::cast_possible_truncation)]
fn offset_of(len: usize) -> u32 {
    len as u32
}

/// The files a source map has next to the one that was edited: the templates of `templateUrl`s.
/// The positions in them come after those in the edited file.
#[derive(Debug, Default)]
pub struct MapFiles {
    files: Vec<MapFile>,
    /// Where the edited file declares its classes.
    pub class_names: Option<Rc<ClassNames>>,
}

/// The [`file_span`] of the name of each class that a file declares. ngtsc writes a class of the
/// file as the node of that name, so it is what a mention of the class is mapped to.
pub type ClassNames = FxHashMap<String, Span>;

/// A file of [`MapFiles`].
#[derive(Debug)]
struct MapFile {
    /// The position of its first character.
    start: u32,
    name: String,
    content: String,
}

impl MapFiles {
    /// Adds a file, unless it is there, and returns the position of its first character. `None`
    /// when the files are too long together. `edited_len` is the length of the edited file.
    pub fn add(&mut self, edited_len: usize, name: &str, content: &str) -> Option<u32> {
        if let Some(file) = self.files.iter().find(|file| file.name == name) {
            return Some(file.start);
        }
        // A position can be the end of a file, so the next one starts after it.
        let start = match self.files.last() {
            Some(last) => last.start as usize + last.content.len() + 1,
            None => edited_len + 1,
        };
        if start + content.len() > HOST_BINDING as usize {
            return None;
        }
        let start = offset_of(start);
        self.files.push(MapFile { start, name: name.to_string(), content: content.to_string() });
        Some(start)
    }

    /// Adds the files to a map whose source 0 is the edited file, and returns what finds the
    /// source, line and column of a position.
    pub(crate) fn register<'s>(
        &'s self,
        builder: &mut SourceMapBuilder<'s>,
        edited: &'s str,
    ) -> SourcePositions<'s> {
        let mut positions = SourcePositions::of(edited);
        for file in &self.files {
            let id = builder.set_source_and_content(&file.name, &file.content);
            positions.sources.push((file.start, id, LineIndex::of_text(&file.content)));
        }
        positions
    }
}

/// Finds the source, line and column of a position (see [`MapFiles`]).
pub(crate) struct SourcePositions<'s> {
    /// The first position, source id and lines of each file, in ascending order.
    sources: Vec<(u32, u32, LineIndex<'s>)>,
    /// The length of the edited file.
    edited_end: u32,
}

impl<'s> SourcePositions<'s> {
    /// The positions of the edited file only, source 0 of its map.
    pub(crate) fn of(edited: &'s str) -> Self {
        Self {
            sources: vec![(0, 0, LineIndex::of_text(edited))],
            edited_end: offset_of(edited.len()),
        }
    }

    /// The source id, and the line and column in it.
    pub(crate) fn find(&self, mut position: u32) -> (u32, (u32, u32)) {
        if position & HOST_BINDING != 0 {
            // It is not there but in the decorator, which can be longer than the rest of the file.
            position = (position & !HOST_BINDING).min(self.edited_end);
        }
        let index = self.sources.partition_point(|(start, ..)| *start <= position) - 1;
        let (start, id, lines) = &self.sources[index];
        (*id, line_and_column(lines, position - start))
    }
}

/// The 0-based line and column of an offset in a text: in UTF-16 code units and with TypeScript's
/// line breaks, as source maps count.
fn line_and_column(lines: &LineIndex<'_>, offset: u32) -> LineAndColumn {
    let (line, column) = lines.line_and_column(offset);
    (offset_of(line - 1), offset_of(column - 1))
}

/// A line and a column.
type LineAndColumn = (u32, u32);

/// Writes marks as the segments of a source map, one for each generated position.
///
/// Of the mappings of one position the last counts, as in TypeScript's `createSourceMapGenerator`
/// (`addMapping`). TypeScript also writes the one before it when the last goes back in the source,
/// as for the first of two chained calls. Browsers and esbuild skip that one, but Rolldown and the
/// library with which Vite combines maps can take it for the position.
#[derive(Debug, Default)]
pub(crate) struct MarkTokens {
    /// The generated and the source position of a mapping that is not written yet.
    pending: Option<(LineAndColumn, (u32, LineAndColumn))>,
}

impl MarkTokens {
    /// Maps the text from `generated` on to `source`, a source id and a position in it.
    pub(crate) fn add(
        &mut self,
        builder: &mut SourceMapBuilder<'_>,
        generated: LineAndColumn,
        source: (u32, LineAndColumn),
    ) {
        self.finish_before(builder, generated);
        self.pending = Some((generated, source));
    }

    /// Writes the pending mapping, unless there will be one for the same `generated` position.
    pub(crate) fn finish_before(
        &mut self,
        builder: &mut SourceMapBuilder<'_>,
        generated: LineAndColumn,
    ) {
        if self.pending.is_some_and(|(pending, _)| pending == generated) {
            self.pending = None;
        }
        self.finish(builder);
    }

    /// Writes the pending mapping.
    pub(crate) fn finish(&mut self, builder: &mut SourceMapBuilder<'_>) {
        let Some(((line, column), (source_id, (source_line, source_column)))) = self.pending.take()
        else {
            return;
        };
        builder.add_token(line, column, source_line, source_column, Some(source_id), None);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The template of the class comes next in the map.
    #[test]
    fn a_host_binding_can_be_longer_than_the_rest_of_the_file() {
        let mut files = MapFiles::default();
        assert_eq!(files.add(5, "a.html", "x\ny"), Some(6));
        let mut builder = SourceMapBuilder::default();
        let file = builder.set_source_and_content("a.ts", "ab\ncd");
        let positions = files.register(&mut builder, "ab\ncd");

        let start = host_bindings_span(Span::new(3, 4)).start;
        let marks =
            vec![Mark { offset: 0, position: start }, Mark { offset: 1, position: start + 9 }];
        let mut code = EmittedCode { code: "ab".to_string(), marks };
        code.resolve_positions(|_| None);
        let found: Vec<_> = code.marks.iter().map(|mark| positions.find(mark.position)).collect();
        assert_eq!(found, [(file, (1, 0)), (file, (1, 2))]);
    }

    #[test]
    fn moves_marks_with_the_code() {
        let mark = |offset, position| Mark { offset, position };
        let part = EmittedCode { code: "ab".to_string(), marks: vec![mark(0, 5), mark(2, 7)] };
        let mut code = EmittedCode::from("x = ".to_string());
        code.push_code(&part);
        code.push_str(", ");
        code.push_code(&part);
        assert_eq!(code.code, "x = ab, ab");
        assert_eq!(code.marks, [mark(4, 5), mark(6, 7), mark(8, 5), mark(10, 7)]);
    }

    #[test]
    fn replaces_code_with_its_marks() {
        let mark = |offset, position| Mark { offset, position };
        let old = EmittedCode { code: "ab".to_string(), marks: vec![mark(0, 5), mark(2, 7)] };
        let new = EmittedCode { code: "c".to_string(), marks: vec![mark(0, 8)] };
        let last = EmittedCode { code: "d".to_string(), marks: vec![mark(0, 9)] };
        let mut code = EmittedCode::default();
        code.push_static_field("a", &last);
        code.push_static_field("b", &old);
        code.push_static_field("c", &last);
        code.replace_first(&old, &new);
        assert_eq!(code.code, "static a = d;\nstatic b = c;\nstatic c = d;");
        assert_eq!(code.marks, [mark(11, 9), mark(25, 8), mark(39, 9)]);
    }

    #[test]
    fn replaces_text_with_code() {
        let mark = |offset, position| Mark { offset, position };
        let marks = vec![mark(0, 1), mark(3, 2), mark(4, 3), mark(5, 4), mark(8, 5), mark(9, 6)];
        let mut code = EmittedCode { code: "ab(xy)(xy".to_string(), marks };
        let new = EmittedCode { code: "123".to_string(), marks: vec![mark(1, 7)] };
        code.replace_all("xy", &new);
        assert_eq!(code.code, "ab(123)(123");
        assert_eq!(
            code.marks,
            [mark(0, 1), mark(4, 7), mark(6, 3), mark(6, 4), mark(9, 7), mark(11, 5), mark(11, 6)]
        );

        let same = code.clone();
        code.replace_all("xy", &new);
        assert_eq!(code, same);
    }

    #[test]
    fn maps_every_line() {
        let mark = |offset, position| Mark { offset, position };
        let marks = vec![mark(4, 7), mark(6, 8), mark(12, 9)];
        let mut code = EmittedCode { code: "a\r\nbc\nde\nfg\nhi\n".to_string(), marks };
        code.mark_lines(5);
        let lines = [mark(0, 5), mark(3, 5), mark(6, 8), mark(9, 8), mark(12, 9)];
        assert_eq!(code.marks, [lines[0], lines[1], mark(4, 7), lines[2], lines[3], lines[4]]);

        let mut empty = EmittedCode::default();
        empty.mark_lines(5);
        assert_eq!(empty.marks, [mark(0, 5)]);
    }

    #[test]
    fn resolves_positions() {
        let span = file_span(Span::new(3, 9));
        assert!(is_file_node(span) && !is_file_node(Span::new(3, 9)));
        assert!(!is_file_node(host_bindings_span(Span::new(3, 9))));
        let marks = [span.start, 4, 100].map(|position| Mark { offset: 0, position });
        let mut code = EmittedCode { code: String::new(), marks: marks.to_vec() };
        code.resolve_positions(|offset| (offset < 50).then_some(offset + 1000));
        assert_eq!(code.marks.iter().map(|mark| mark.position).collect::<Vec<_>>(), [3, 1004]);
    }

    #[test]
    fn writes_the_last_mapping_of_a_position() {
        let mut builder = SourceMapBuilder::default();
        builder.set_source_and_content("a", "");
        builder.set_source_and_content("b", "");
        let mut tokens = MarkTokens::default();
        for (column, source) in [
            (0, (0, (0, 5))),
            // Back in the source.
            (0, (0, (0, 2))),
            (3, (0, (0, 2))),
            // Another source.
            (3, (1, (0, 1))),
            (4, (1, (0, 9))),
        ] {
            tokens.add(&mut builder, (0, column), source);
        }
        tokens.finish_before(&mut builder, (0, 4));
        tokens.finish(&mut builder);
        let map = builder.into_sourcemap();
        let segments: Vec<_> = map
            .get_tokens()
            .map(|t| (t.get_dst_col(), t.get_source_id().unwrap(), t.get_src_col()))
            .collect();
        assert_eq!(segments, [(0, 0, 2), (3, 1, 1)]);
    }

    #[test]
    fn keeps_each_map_file_once() {
        let mut files = MapFiles::default();
        assert_eq!(files.add(10, "a.html", "<a/>"), Some(11));
        assert_eq!(files.add(10, "b.html", "<b/>"), Some(16));
        assert_eq!(files.add(10, "a.html", "<a/>"), Some(11));
        assert_eq!(files.add(10, "c.html", ""), Some(21));
        assert_eq!(MapFiles::default().add(1 << 30, "d.html", ""), None, "too long");

        let mut builder = SourceMapBuilder::default();
        builder.set_source_and_content("a.ts", "0123456789");
        let positions = files.register(&mut builder, "0123456789");
        assert_eq!(positions.find(10), (0, (0, 10)));
        assert_eq!(positions.find(11), (1, (0, 0)));
        assert_eq!(positions.find(15), (1, (0, 4)));
        assert_eq!(positions.find(18), (2, (0, 2)));
        assert_eq!(positions.find(21), (3, (0, 0)));
    }
}
