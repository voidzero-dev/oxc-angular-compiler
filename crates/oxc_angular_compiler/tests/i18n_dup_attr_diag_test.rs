//! Template diagnostics share one source file: the errors of a template point
//! at the same `Arc<ParseSourceFile>` instead of one copy of the template per
//! error endpoint.

use std::sync::Arc;

use oxc_allocator::Allocator;
use oxc_angular_compiler::parser::html::HtmlParser;
use oxc_angular_compiler::transform::html_to_r3::{
    HtmlToR3Transform, TransformOptions as R3Options,
};

// ---------------------------------------------------------------------------
// Diagnostics share one source file
// ---------------------------------------------------------------------------

/// Template errors from the R3 transform (expression errors, template binding
/// errors and warnings) all point at one shared source file, and their messages
/// and offsets do not change.
const UNIT: &str = r##"<div [a]="x)" *ngIf="let" (b)="#"></div>"##;

#[test]
fn template_errors_share_one_source_file() {
    let count = 2000;
    let mut template = String::new();
    for _ in 0..count {
        template.push_str(UNIT);
    }
    let allocator = Allocator::default();
    let parsed = HtmlParser::new(&allocator, &template, "test.html").parse();
    let transformer = HtmlToR3Transform::new(&allocator, &template, R3Options::default());
    let result = transformer.transform(&parsed.nodes);

    assert!(result.errors.len() >= count * 3, "{}", result.errors.len());
    let first = &result.errors[0].span.start.file;
    for error in &result.errors {
        assert!(Arc::ptr_eq(&error.span.start.file, first), "{}", error.msg);
        assert!(Arc::ptr_eq(&error.span.end.file, first), "{}", error.msg);
        assert!(Arc::ptr_eq(&error.span.full_start.file, first), "{}", error.msg);
    }
    assert_eq!(&*first.content, template.as_str());
    assert_eq!(&*first.url, "template");

    // Messages and offsets as before the change (the errors of the first two elements).
    let unit = u32::try_from(UNIT.len()).unwrap();
    let first_errors: Vec<(String, u32, u32)> = result
        .errors
        .iter()
        .filter(|e| e.span.start.offset < unit)
        .map(|e| (e.msg.clone(), e.span.start.offset, e.span.end.offset))
        .collect();
    let second_errors: Vec<(String, u32, u32)> = result
        .errors
        .iter()
        .filter(|e| (unit..2 * unit).contains(&e.span.start.offset))
        .map(|e| (e.msg.clone(), e.span.start.offset - unit, e.span.end.offset - unit))
        .collect();
    let lexer =
        "Lexer Error: Invalid character [#] at column 0 in expression [#] at column 1 in [#]";
    let expected = vec![
        ("Unexpected token ')' at column 2 in [x)]".to_string(), 10, 12),
        (format!("Unexpected token {lexer}"), 31, 32),
        (lexer.to_string(), 31, 32),
        ("Empty expressions are not allowed".to_string(), 31, 32),
        (
            "Unexpected end of input, expected identifier, keyword, or string at the end of the expression [let]"
                .to_string(),
            14,
            25,
        ),
    ];
    assert_eq!(first_errors, expected);
    assert_eq!(second_errors, expected);
}
