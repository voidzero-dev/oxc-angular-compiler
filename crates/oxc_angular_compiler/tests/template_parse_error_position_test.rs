//! A template that fails to parse, or whose blocks are malformed (a `@for` with no
//! `track`, say), is reported from `transform_angular_file` with Angular's message and
//! with a position: a label when the template text is part of the file being
//! transformed, and `file:line:column` in the help text for inline templates and
//! `templateUrl` files alike.

use std::collections::HashMap;

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    ResolvedResources, TransformOptions, compile_component_template, compile_template_for_hmr,
    compile_template_to_js, transform_angular_file,
};
use oxc_diagnostics::OxcDiagnostic;

const INCOMPLETE_IF: &str = "Incomplete block \"if\". If you meant to write the @ character, \
                             you should use the \"&#64;\" HTML entity instead.";

fn transform(source: &str, resources: Option<&ResolvedResources>) -> Vec<OxcDiagnostic> {
    let allocator = Allocator::default();
    let options = TransformOptions::default();
    transform_angular_file(&allocator, "/x/cut.ts", source, Some(&options), resources).diagnostics
}

/// The text each label covers in `source`.
fn labelled<'s>(diagnostic: &OxcDiagnostic, source: &'s str) -> Vec<&'s str> {
    diagnostic
        .labels
        .iter()
        .map(|label| {
            let start = label.offset() as usize;
            &source[start..start + label.len() as usize]
        })
        .collect()
}

/// The reported template: the `@if` parameters never close.
#[test]
fn incomplete_block_in_an_inline_template() {
    let source = "import { Component } from '@angular/core';

@Component({
  selector: 'x-cut',
  template: `
    <text>before</text>
    @if (on() {
      <text>inside</text>
    }
    <text>after</text>
  `,
})
export class Cut {
  on() { return true; }
}
";
    let diagnostics = transform(source, None);
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one diagnostic, got {diagnostics:?}");
    };
    assert_eq!(diagnostic.message, INCOMPLETE_IF);
    // Angular's span runs from the `@if` to the end of what the unclosed `(` swallowed.
    assert_eq!(
        labelled(diagnostic, source),
        ["@if (on() {\n      <text>inside</text>\n    }\n    <text>after</text>\n  "]
    );
    assert_eq!(diagnostic.help.as_deref(), Some("/x/cut.ts:7:5"));
}

#[test]
fn incomplete_block_in_a_single_quoted_inline_template() {
    let source = "import { Component } from '@angular/core';
@Component({ selector: 'x-cut', template: '<p>a</p>@if (cond) text' })
export class Cut {}
";
    let diagnostics = transform(source, None);
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one diagnostic, got {diagnostics:?}");
    };
    assert_eq!(diagnostic.message, INCOMPLETE_IF);
    assert_eq!(labelled(diagnostic, source), ["@if (cond) "]);
    assert_eq!(diagnostic.help.as_deref(), Some("/x/cut.ts:2:52"));
}

/// An escape makes the template text differ from the source text, so offsets in one do
/// not map to the other: no label, and a position within the template instead.
#[test]
fn incomplete_block_in_an_inline_template_written_with_escapes() {
    let source = "import { Component } from '@angular/core';
@Component({ selector: 'x-cut', template: '<p>a</p>\\n@if (cond) text' })
export class Cut {}
";
    let diagnostics = transform(source, None);
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one diagnostic, got {diagnostics:?}");
    };
    assert_eq!(diagnostic.message, INCOMPLETE_IF);
    assert!(labelled(diagnostic, source).is_empty());
    assert_eq!(diagnostic.help.as_deref(), Some("line 2, column 1 of the template"));
}

#[test]
fn incomplete_block_in_a_template_url_file() {
    let source = "import { Component } from '@angular/core';
@Component({ selector: 'x-cut', templateUrl: './cut.html' })
export class Cut {}
";
    let mut templates = HashMap::new();
    templates.insert(
        "./cut.html".to_string(),
        "<text>before</text>\n  @if (on() {\n<text>after</text>\n".to_string(),
    );
    let resources = ResolvedResources { templates, styles: HashMap::new() };
    let diagnostics = transform(source, Some(&resources));
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one diagnostic, got {diagnostics:?}");
    };
    assert_eq!(diagnostic.message, INCOMPLETE_IF);
    // The offsets belong to the HTML file, so there is no label on the component file.
    assert!(labelled(diagnostic, source).is_empty());
    assert_eq!(diagnostic.help.as_deref(), Some("./cut.html:2:3"));
}

/// `templateUrl` wins even when the inline `template` holds identical text:
/// the error belongs to the external file, not the inline literal.
#[test]
fn template_url_wins_when_inline_template_matches() {
    let template = "<p>a</p>@if (cond) text";
    let source = "import { Component } from '@angular/core';
@Component({
  selector: 'x-cut',
  template: '<p>a</p>@if (cond) text',
  templateUrl: './cut.html',
})
export class Cut {}
";
    let mut templates = HashMap::new();
    templates.insert("./cut.html".to_string(), template.to_string());
    let resources = ResolvedResources { templates, styles: HashMap::new() };
    let diagnostics = transform(source, Some(&resources));
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one diagnostic, got {diagnostics:?}");
    };
    assert_eq!(diagnostic.message, INCOMPLETE_IF);
    assert!(labelled(diagnostic, source).is_empty());
    assert_eq!(diagnostic.help.as_deref(), Some("./cut.html:1:9"));
}

/// The template-only entry point renders diagnostics against the template itself.
#[test]
fn incomplete_block_through_compile_template_to_js() {
    let template = "<p>a</p>\n@for (item of items; track item {";
    let allocator = Allocator::default();
    let diagnostics = compile_template_to_js(&allocator, template, "Cut", "/x/cut.html")
        .err()
        .expect("the template should not compile");
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one diagnostic, got {diagnostics:?}");
    };
    assert_eq!(
        diagnostic.message,
        "Incomplete block \"for\". If you meant to write the @ character, \
         you should use the \"&#64;\" HTML entity instead."
    );
    assert_eq!(labelled(diagnostic, template), ["@for (item of items; track item {"]);
    assert_eq!(diagnostic.help.as_deref(), Some("/x/cut.html:2:1"));
}

/// A lexer error is reported at the byte offset of the offending character, so
/// the label lands on it and the help text has the real `line:column`. The
/// location used to read the `(line, column)` pair as the byte offset, which
/// pointed the label at the start of the file.
#[test]
fn lexer_error_in_an_inline_template_points_at_the_character() {
    let source = "import { Component } from '@angular/core';

@Component({
  selector: 'x-cut',
  template: `
    <p>before</p>
    <!x
    <p>after</p>
  `,
})
export class Cut {}
";
    let diagnostics = transform(source, None);
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one diagnostic, got {diagnostics:?}");
    };
    assert_eq!(diagnostic.message, "Unexpected character \"x\"");
    // Zero-length label at the `x`.
    let [label] = diagnostic.labels.as_slice() else {
        panic!("expected one label, got {diagnostic:?}");
    };
    assert_eq!(label.offset() as usize, source.find("<!x").unwrap() + 2);
    assert_eq!(label.len(), 0);
    assert_eq!(diagnostic.help.as_deref(), Some("/x/cut.ts:7:7"));
}

/// The template from issue #742: the `@for` block on line 3 has no `track`
/// expression. `ngc` reports `broken.component.html:3:3`.
#[test]
fn missing_track_in_a_template_url_file() {
    let source = "import { Component } from '@angular/core';
@Component({ selector: 'x-cut', templateUrl: './broken.component.html' })
export class Cut {}
";
    let mut templates = HashMap::new();
    templates.insert(
        "./broken.component.html".to_string(),
        "<section>\n  <h2>Items</h2>\n  @for (item of [1, 2]) {\n    <p>{{ item }}</p>\n  }\n</section>\n"
            .to_string(),
    );
    let resources = ResolvedResources { templates, styles: HashMap::new() };
    let diagnostics = transform(source, Some(&resources));
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one diagnostic, got {diagnostics:?}");
    };
    assert_eq!(diagnostic.message, "@for loop must have a \"track\" expression");
    assert!(labelled(diagnostic, source).is_empty());
    assert_eq!(diagnostic.help.as_deref(), Some("./broken.component.html:3:3"));
}

#[test]
fn missing_track_in_an_inline_template() {
    let source = "import { Component } from '@angular/core';
@Component({
  selector: 'x-cut',
  template: `
    @for (item of items) {
      <p>{{ item }}</p>
    }
  `,
})
export class Cut { items = [1, 2]; }
";
    let diagnostics = transform(source, None);
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one diagnostic, got {diagnostics:?}");
    };
    assert_eq!(diagnostic.message, "@for loop must have a \"track\" expression");
    assert_eq!(labelled(diagnostic, source), ["@for (item of items) {"]);
    assert_eq!(diagnostic.help.as_deref(), Some("/x/cut.ts:5:5"));
}

/// The HMR entry point gets the template text without its file, so the position is
/// within the template.
#[test]
fn missing_track_through_compile_template_for_hmr() {
    let template = "<p>a</p>\n@for (item of items) { {{ item }} }";
    let allocator = Allocator::default();
    let diagnostics = compile_template_for_hmr(
        &allocator,
        template,
        "Cut",
        "/x/cut.ts",
        &TransformOptions::default(),
    )
    .err()
    .expect("the template should not compile");
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one diagnostic, got {diagnostics:?}");
    };
    assert_eq!(diagnostic.message, "@for loop must have a \"track\" expression");
    assert_eq!(diagnostic.help.as_deref(), Some("line 2, column 1 of the template"));
}

/// The template-only entry point without a source file reports a position within the
/// template. `ngc` reports `2:1`.
#[test]
fn missing_track_through_compile_component_template() {
    let template = "<p>a</p>\n@for (item of items) { x }";
    let allocator = Allocator::default();
    let diagnostics = compile_component_template(&allocator, template, "Cut", "/x/cut.ts")
        .expect_err("the template should not compile");
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one diagnostic, got {diagnostics:?}");
    };
    assert_eq!(diagnostic.message, "@for loop must have a \"track\" expression");
    assert!(diagnostic.labels.is_empty());
    assert_eq!(diagnostic.help.as_deref(), Some("line 2, column 1 of the template"));
}

/// An expression parser error has no position, so none is made up for it.
#[test]
fn expression_error_has_no_position() {
    let source = "import { Component } from '@angular/core';
@Component({ selector: 'x-cut', template: `<p>
{{ a + }}</p>` })
export class Cut {}
";
    let diagnostics = transform(source, None);
    // The error is reported twice for now; each copy has no position.
    assert_ne!(diagnostics.len(), 0);
    for diagnostic in &diagnostics {
        assert!(diagnostic.message.contains("[ a + ]"), "{diagnostic:?}");
        assert!(diagnostic.labels.is_empty(), "{diagnostic:?}");
        assert_eq!(diagnostic.help, None, "{diagnostic:?}");
    }
}

/// The one error `template` gives through `compile_template_to_js`, which treats the
/// template as the source.
fn template_error(template: &str) -> OxcDiagnostic {
    let allocator = Allocator::default();
    let diagnostics = compile_template_to_js(&allocator, template, "Cut", "/x/cut.html")
        .expect_err("the template should not compile");
    let [diagnostic] = <[OxcDiagnostic; 1]>::try_from(diagnostics)
        .unwrap_or_else(|d| panic!("expected one diagnostic, got {d:?}"));
    diagnostic
}

// The block parameter errors below are reported where Angular reports them: the
// expected `line:column` and labelled text are what `parseTemplate` from
// `@angular/compiler` 22.3.0 gives for the same template.

#[test]
fn for_let_parameter_error_points_at_the_parameter() {
    let template = "<p>a</p>\n@for (item of items; track item; let i = $foo) { {{ item }} }";
    let diagnostic = template_error(template);
    assert!(diagnostic.message.starts_with("Unknown \"let\" parameter variable \"$foo\""));
    assert_eq!(labelled(&diagnostic, template), ["let i = $foo"]);
    assert_eq!(diagnostic.help.as_deref(), Some("/x/cut.html:2:34"));
}

#[test]
fn for_parameter_error_in_a_multi_line_header() {
    let template = "<div>\n  @for (item of items;\n        track item;\n        foo bar) {\n    x\n  }\n</div>";
    let diagnostic = template_error(template);
    assert_eq!(diagnostic.message, "Unrecognized @for loop parameter \"foo bar\"");
    assert_eq!(labelled(&diagnostic, template), ["foo bar"]);
    assert_eq!(diagnostic.help.as_deref(), Some("/x/cut.html:4:9"));
}

#[test]
fn if_parameter_error_points_at_the_parameter() {
    let template = "<p>a</p>\n@if (cond; as a; as b) { x }";
    let diagnostic = template_error(template);
    assert_eq!(diagnostic.message, "Conditional can only have one \"as\" expression");
    assert_eq!(labelled(&diagnostic, template), ["as b"]);
    assert_eq!(diagnostic.help.as_deref(), Some("/x/cut.html:2:18"));
}

#[test]
fn else_if_parameter_error_points_at_the_parameter() {
    let template = "@if (a) {\n  x\n} @else if (b; as c; as d) {\n  y\n}";
    let diagnostic = template_error(template);
    assert_eq!(diagnostic.message, "Conditional can only have one \"as\" expression");
    assert_eq!(labelled(&diagnostic, template), ["as d"]);
    assert_eq!(diagnostic.help.as_deref(), Some("/x/cut.html:3:22"));
}

/// Angular reports a bad `@placeholder` or `@loading` parameter at the block start.
#[test]
fn placeholder_parameter_error_points_at_the_block_start() {
    let template = "@defer {\n  a\n} @placeholder (minimum abc) {\n  b\n}";
    let diagnostic = template_error(template);
    assert_eq!(diagnostic.message, "Could not parse time value of parameter \"minimum\"");
    assert_eq!(labelled(&diagnostic, template), ["@placeholder (minimum abc) {"]);
    assert_eq!(diagnostic.help.as_deref(), Some("/x/cut.html:3:3"));
}

#[test]
fn loading_parameter_error_points_at_the_block_start() {
    let template = "@defer { a } @loading (foo; after 1s) { b }";
    let diagnostic = template_error(template);
    assert_eq!(diagnostic.message, "Unrecognized parameter in @loading block: \"foo\"");
    assert_eq!(labelled(&diagnostic, template), ["@loading (foo; after 1s) {"]);
    assert_eq!(diagnostic.help.as_deref(), Some("/x/cut.html:1:14"));
}

/// The same `@for` header error in a `templateUrl` file: `ngc` reports `cut.html:4:9`.
#[test]
fn for_parameter_error_in_a_template_url_file() {
    let source = "import { Component } from '@angular/core';
@Component({ selector: 'x-cut', templateUrl: './cut.html' })
export class Cut { items = [1]; }
";
    let mut templates = HashMap::new();
    templates.insert(
        "./cut.html".to_string(),
        "<div>\n  @for (item of items;\n        track item;\n        foo bar) {\n    x\n  }\n</div>"
            .to_string(),
    );
    let resources = ResolvedResources { templates, styles: HashMap::new() };
    let diagnostics = transform(source, Some(&resources));
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one diagnostic, got {diagnostics:?}");
    };
    assert_eq!(diagnostic.message, "Unrecognized @for loop parameter \"foo bar\"");
    assert!(labelled(diagnostic, source).is_empty());
    assert_eq!(diagnostic.help.as_deref(), Some("./cut.html:4:9"));
}

#[test]
fn literal_at_sign_and_well_formed_blocks_still_compile() {
    let source = "import { Component } from '@angular/core';
@Component({
  selector: 'x-ok',
  template: `<p>user@example.com</p>@if (on()) { <i>a</i> } @else { <b>b</b> }`,
})
export class Ok { on() { return true; } }
";
    assert!(transform(source, None).is_empty());
}
