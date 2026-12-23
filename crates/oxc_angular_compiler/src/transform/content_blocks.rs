//! `@content` block parsing.
//!
//! Ported from Angular's `render3/r3_content_blocks.ts`.

use oxc_allocator::{Allocator, FromIn, Vec};
use oxc_span::Span;
use oxc_str::Ident;

use super::boundaries::{is_identifier, match_let};
use crate::ast::html::HtmlBlock;
use crate::ast::r3::R3Variable;
use crate::util::chars::js_trim;

/// The errors of a block, with where they are reported.
type Errors = std::vec::Vec<(String, Span)>;

/// The name and the variables of a `@content` block, unless it has to be left out.
pub fn parse_content_block_parameters<'a>(
    allocator: &'a Allocator,
    block: &HtmlBlock<'a>,
    errors: &mut Errors,
) -> Option<(Ident<'a>, Vec<'a, R3Variable<'a>>)> {
    let (name_param, variables_param) = match block.parameters.as_slice() {
        [name] => (name, None),
        [name, variables] => (name, Some(variables)),
        _ => {
            let msg = "@content block must have one or two parameters, e.g. \
                       \"@content(header)\" or \"@content(items; let item, index)\"";
            errors.push((msg.to_string(), block.start_span));
            return None;
        }
    };

    let name = js_trim(&name_param.expression);
    if name.contains(',') {
        let msg = "@content block must have exactly one name parameter".to_string();
        errors.push((msg, block.start_span));
        return None;
    }
    if !is_identifier(name) {
        let msg = "@content name must be a valid JavaScript identifier".to_string();
        errors.push((msg, name_param.span));
        return None;
    }

    let mut variables = Vec::new_in(&allocator);
    if let Some(param) = variables_param {
        let expression = param.expression.as_str();
        let Some((_, names)) = match_let(js_trim(expression)) else {
            let msg = "@content block variables must start with \"let\", e.g. \"let item, index\"";
            errors.push((msg.to_string(), param.span));
            return None;
        };
        let start = param.span.start + expression.find(names).unwrap_or(0) as u32;
        parse_variables(allocator, names, start, param.span, &mut variables, errors);
    }
    Some((Ident::from_in(name, &allocator), variables))
}

/// Parses `item, index`, the text at `start` of the parameter at `param_span`.
fn parse_variables<'a>(
    allocator: &'a Allocator,
    names: &str,
    start: u32,
    param_span: Span,
    variables: &mut Vec<'a, R3Variable<'a>>,
    errors: &mut Errors,
) {
    let mut part_start = start;
    for part in names.split(',') {
        let text = js_trim(part);
        let text_start = part_start + part.find(text).unwrap_or(0) as u32;
        part_start += part.len() as u32 + 1;
        if text.is_empty() {
            errors.push(("Invalid variable name in @content block".to_string(), param_span));
            continue;
        }

        // The render function of the block gets them by position.
        let name = text.split_once('=').map_or(text, |(name, _)| js_trim(name));
        if name.len() < text.len() {
            let msg = "@content block variables cannot be assigned a value".to_string();
            errors.push((msg, Span::sized(text_start, text.len() as u32)));
        }
        let span = Span::sized(text_start, name.len() as u32);
        if !is_identifier(name) {
            let msg = format!("Variable name \"{name}\" must be a valid JavaScript identifier");
            errors.push((msg, span));
        } else if variables.iter().any(|variable| variable.name == name) {
            let msg = format!("Duplicate variable name \"{name}\" in @content block");
            errors.push((msg, span));
        } else {
            variables.push(R3Variable {
                name: Ident::from_in(name, &allocator),
                value: Ident::from(""),
                source_span: span,
                key_span: span,
                value_span: None,
            });
        }
    }
}
