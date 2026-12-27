//! Oxc's code generator, but with the text of tagged templates as written.

use std::path::PathBuf;

use memchr::memmem;
use oxc_allocator::Allocator;
use oxc_ast::ast::{Program, Str, TaggedTemplateExpression};
use oxc_ast_visit::{VisitMut, walk_mut};
use oxc_codegen::{Codegen, CodegenOptions, CodegenReturn};

/// Prints `program`, whose text was `source`, with a source map for the file `map_path`.
/// `has_tags`: whether it can have a tagged template.
///
/// The code generator writes `<\/script` for `</script`, so that the code can stand in an HTML
/// page. That is another text for the tag of a template (`String.raw`), and `tsc` doesn't do it.
/// There is no option for this, so another character stands for the `/` while it prints: one that
/// it doesn't print for anything else, whatever way that is written in the source (`'\uE000'`).
pub(crate) fn print_program<'a>(
    allocator: &'a Allocator,
    program: &mut Program<'a>,
    source: &'a str,
    map_path: Option<PathBuf>,
    has_tags: bool,
) -> CodegenReturn<'a> {
    let print = |program: &Program<'a>, map_path| {
        let options = CodegenOptions { source_map_path: map_path, ..CodegenOptions::default() };
        Codegen::new().with_options(options).with_source_text(source).build(program)
    };
    let mut tags = TaggedTemplates { allocator, slash: None, have_script_end: false };
    if has_tags && script_ends(source).next().is_some() {
        tags.visit_program(program);
    }
    if !tags.have_script_end {
        return print(program, map_path);
    }
    let printed = print(program, None).code;
    let Some(slash) = ('\u{E000}'..='\u{F8FF}').find(|slash| !printed.contains(*slash)) else {
        return print(program, map_path);
    };
    tags.slash = Some(slash);
    tags.visit_program(program);
    let mut printed = print(program, map_path);
    // Both are one UTF-16 code unit: the columns of the source map stay right.
    printed.code = printed.code.replace(slash, "/");
    printed
}

/// Looks for a `</script` in the tagged templates, and writes `slash` for the `/` of each.
struct TaggedTemplates<'a> {
    allocator: &'a Allocator,
    slash: Option<char>,
    have_script_end: bool,
}

impl<'a> VisitMut<'a> for TaggedTemplates<'a> {
    fn visit_tagged_template_expression(&mut self, template: &mut TaggedTemplateExpression<'a>) {
        for quasi in &mut template.quasi.quasis {
            let raw = quasi.value.raw.as_str();
            let mut ends = script_ends(raw).peekable();
            if ends.peek().is_none() {
                continue;
            }
            self.have_script_end = true;
            let Some(slash) = self.slash else { continue };
            let mut hidden = String::new();
            let mut rest = 0;
            for start in ends {
                hidden.push_str(&raw[rest..=start]);
                hidden.push(slash);
                rest = start + 2;
            }
            hidden.push_str(&raw[rest..]);
            quasi.value.raw = Str::from(self.allocator.alloc_str(&hidden));
        }
        walk_mut::walk_tagged_template_expression(self, template);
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
        let map_path = Some(PathBuf::from("a.js"));
        let printed = print_program(&allocator, &mut program, source, map_path, true);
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
        // A character that is there already isn't the one that stands for the slash, also when it
        // is written as an escape.
        let text = "tag`<\u{E000}script></script>`;";
        assert_eq!(print(text).0, format!("{text}\n"));
        for escape in ["\\uE000", "\\ue000", "\\u{e000}", "\\u{0E000}"] {
            let text = format!("tag`</script>`;\na = '<{escape}script';");
            let expected = "tag`</script>`;\na = \"<\u{E000}script\";\n";
            assert_eq!(print(&text).0, expected, "{text}");
        }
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
