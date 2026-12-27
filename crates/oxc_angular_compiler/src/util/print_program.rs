//! Oxc's code generator, but with the text of tagged templates as written.

use std::path::PathBuf;

use memchr::memmem;
use oxc_allocator::Allocator;
use oxc_ast::ast::{Program, Str, TaggedTemplateExpression};
use oxc_ast_visit::{VisitMut, walk_mut};
use oxc_codegen::{Codegen, CodegenOptions, CodegenReturn};

/// Prints `program`, whose text was `source`, with a source map for the file `map_path`.
pub(crate) fn print_program<'a>(
    allocator: &'a Allocator,
    program: &mut Program<'a>,
    source: &'a str,
    map_path: Option<PathBuf>,
) -> CodegenReturn<'a> {
    let mut tags = TaggedTemplates::new(allocator, source);
    if script_ends(source).next().is_some() {
        tags.visit_program(program);
    }
    tags.print(program, map_path)
}

/// Prints a program, with the tagged templates that it was shown before.
///
/// The code generator writes `<\/script` for `</script`, so that the code can stand in an HTML
/// page. That is another text for the tag of a template (`String.raw`), and `tsc` doesn't do it.
/// There is no option for this, so another character stands for the `/` while it prints.
pub(crate) struct TaggedTemplates<'a> {
    allocator: &'a Allocator,
    source: &'a str,
    /// That character, once a template needed it.
    slash: Option<char>,
}

impl<'a> TaggedTemplates<'a> {
    pub(crate) fn new(allocator: &'a Allocator, source: &'a str) -> Self {
        Self { allocator, source, slash: None }
    }

    /// Keeps the text of `template`, though not that of the templates in it.
    pub(crate) fn keep(&mut self, template: &mut TaggedTemplateExpression<'a>) {
        for quasi in &mut template.quasi.quasis {
            let raw = quasi.value.raw.as_str();
            let mut hidden = String::new();
            let mut rest = 0;
            for start in script_ends(raw) {
                let mut unused = ('\u{E000}'..='\u{F8FF}').filter(|c| !self.source.contains(*c));
                let Some(slash) = self.slash.or_else(|| unused.next()) else { return };
                self.slash = Some(slash);
                hidden.push_str(&raw[rest..=start]);
                hidden.push(slash);
                rest = start + 2;
            }
            if rest > 0 {
                hidden.push_str(&raw[rest..]);
                quasi.value.raw = Str::from(self.allocator.alloc_str(&hidden));
            }
        }
    }

    /// Prints `program`, with a source map for the file `map_path`.
    pub(crate) fn print(
        self,
        program: &Program<'a>,
        map_path: Option<PathBuf>,
    ) -> CodegenReturn<'a> {
        let options = CodegenOptions { source_map_path: map_path, ..CodegenOptions::default() };
        let mut printed =
            Codegen::new().with_options(options).with_source_text(self.source).build(program);
        if let Some(slash) = self.slash {
            // Both are one UTF-16 code unit: the columns of the source map stay right.
            printed.code = printed.code.replace(&format!("<{slash}"), "</");
        }
        printed
    }
}

impl<'a> VisitMut<'a> for TaggedTemplates<'a> {
    fn visit_tagged_template_expression(&mut self, it: &mut TaggedTemplateExpression<'a>) {
        self.keep(it);
        walk_mut::walk_tagged_template_expression(self, it);
    }
}

/// Where the `</script` of `text` start, in any case of the letters.
fn script_ends(text: &str) -> impl Iterator<Item = usize> {
    memmem::find_iter(text.as_bytes(), "</").filter(|start| {
        let name = text.as_bytes().get(start + 2..start + 8);
        name.is_some_and(|name| name.eq_ignore_ascii_case(b"script"))
    })
}

#[cfg(test)]
mod tests {
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    use super::*;

    fn print(source: &str) -> (String, Vec<(u32, u32, u32)>) {
        let allocator = Allocator::default();
        let source = allocator.alloc_str(source);
        let mut program = Parser::new(&allocator, source, SourceType::mjs()).parse().program;
        let printed = print_program(&allocator, &mut program, source, Some(PathBuf::from("a.js")));
        let tokens = printed.map.unwrap();
        let tokens = tokens
            .get_tokens()
            .map(|token| (token.get_dst_line(), token.get_dst_col(), token.get_src_col()))
            .collect();
        (printed.code, tokens)
    }

    #[test]
    fn the_text_of_tagged_templates_is_kept() {
        let text = r"tag`</script><\/script></SCRIPT ${tag`</script>`} \u{61}</script`;";
        assert_eq!(print(text).0, format!("{text}\n"));
        // A character that is there already isn't the one that stands for the slash.
        let text = "tag`<\u{E000}script></script>`;";
        assert_eq!(print(text).0, format!("{text}\n"));
        // It makes no difference elsewhere.
        assert_eq!(print("a = `</script>`;").0, "a = `<\\/script>`;\n");
        assert_eq!(print("tag`</b>${`</script>`}`;").0, "tag`</b>${`<\\/script>`}`;\n");
    }

    #[test]
    fn the_columns_of_the_source_map_stay_right() {
        let (code, tokens) = print("tag`</script>${a}`;");
        let column = code.find("a}").unwrap() as u32;
        assert!(tokens.contains(&(0, column, 15)), "{column} {tokens:?}");
    }
}
