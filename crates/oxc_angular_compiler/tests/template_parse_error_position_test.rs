//! A template that fails to parse, or whose blocks are malformed (a `@for` with no
//! `track`, say), is reported from `transform_angular_file` with Angular's message and
//! with a position: a label when the template text is part of the file being
//! transformed, and `file:line:column` in the help text for inline templates and
//! `templateUrl` files alike.

#[path = "utils/parser_error.rs"]
mod parser_error;

use std::collections::HashMap;

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    ResolvedResources, TransformOptions, compile_component_template, compile_template_for_hmr,
    compile_template_to_js, transform_angular_file,
};
use oxc_diagnostics::OxcDiagnostic;
use parser_error::without_parser_position;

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

/// An escape is one character of the template but several of the source: like Angular's
/// `EscapedCharacterCursor`, the position is in the source as written (ngc: 2:54, length
/// 11).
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
    assert_eq!(labelled(diagnostic, source), ["@if (cond) "]);
    assert_eq!(diagnostic.help.as_deref(), Some("/x/cut.ts:2:54"));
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
/// pointed the label at the start of the file. (`<!-x` is not a comment: Angular reports the `x`.)
#[test]
fn lexer_error_in_an_inline_template_points_at_the_character() {
    let source = "import { Component } from '@angular/core';

@Component({
  selector: 'x-cut',
  template: `
    <p>before</p>
    <!-x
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
    // An empty span widened to the `x`, as ngc widens one.
    let [label] = diagnostic.labels.as_slice() else {
        panic!("expected one label, got {diagnostic:?}");
    };
    assert_eq!(label.offset() as usize, source.find("<!-x").unwrap() + 3);
    assert_eq!(label.len(), 1);
    assert_eq!(diagnostic.help.as_deref(), Some("/x/cut.ts:7:8"));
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

/// An expression error in an interpolation is reported at the interpolation's `{{ }}`,
/// once, as Angular does (the error used to come twice, with no position).
#[test]
fn expression_error_in_an_interpolation_points_at_the_braces() {
    let source = "import { Component } from '@angular/core';
@Component({ selector: 'x-cut', template: `<p>
{{ a + }}</p>` })
export class Cut {}
";
    let diagnostics = transform(source, None);
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one diagnostic, got {diagnostics:?}");
    };
    assert_eq!(
        without_parser_position(&diagnostic.message),
        "Unexpected end of expression:  a +  at the end of the expression [ a + ]"
    );
    assert_eq!(labelled(diagnostic, source), ["{{ a + }}"]);
    assert_eq!(diagnostic.help.as_deref(), Some("/x/cut.ts:3:1"));
}

/// An expected error: its message, and its `line:column` with the template inline and
/// in a `templateUrl` file.
type Expected = (&'static str, &'static str, &'static str);

/// Templates with an expression error, and each error `ngc` (Angular 22.3.0) reports
/// for them: its message (without the `Parser Error: ` prefix and the ` in
/// file@line:col` suffix Angular adds), and its `line:column` in the component file
/// (template inline, see `inline_source`) and in a `templateUrl` file.
///
/// Before, expression errors had no position, `a +` was reported twice (and four
/// times in `*ngIf`, `[(ngModel)]`), and the control flow block expressions (`@if`,
/// `@for`, `@switch`, `@case`, `@default never(...)`, `@error (when ...)`) were not
/// reported at all.
const EXPRESSION_ERRORS: &[(&str, &[Expected])] = &[
    // Interpolation in text: at the `{{ }}`, also after whitespace is collapsed.
    (
        "<p>\n  {{ a + }}\n</p>",
        &[(
            "Unexpected end of expression:  a +  at the end of the expression [ a + ]",
            "6:3",
            "2:3",
        )],
    ),
    (
        "<p>x {{ a }} y {{ b + }}</p>",
        &[(
            "Unexpected end of expression:  b +  at the end of the expression [ b + ]",
            "5:29",
            "1:16",
        )],
    ),
    // Angular reports at token `2 * i + 1`, here the entity before the `{{ }}`.
    (
        "<p>&amp; {{ a + }}</p>",
        &[(
            "Unexpected end of expression:  a +  at the end of the expression [ a + ]",
            "5:17",
            "1:4",
        )],
    ),
    // Interpolation in an attribute.
    (
        "<p\n  title=\"{{ a + }}\"></p>",
        &[(
            "Unexpected end of expression:  a +  at the end of the expression [ a + ]",
            "6:10",
            "2:10",
        )],
    ),
    // Bindings: at the value.
    (
        "<p\n  [title]=\"a +\"></p>",
        &[("Unexpected end of expression: a + at the end of the expression [a +]", "6:12", "2:12")],
    ),
    (
        "<p [attr.x]=\"a +\"></p>",
        &[("Unexpected end of expression: a + at the end of the expression [a +]", "5:27", "1:14")],
    ),
    (
        "<p [class.x]=\"a +\"></p>",
        &[("Unexpected end of expression: a + at the end of the expression [a +]", "5:28", "1:15")],
    ),
    (
        "<p [style.width]=\"a +\"></p>",
        &[("Unexpected end of expression: a + at the end of the expression [a +]", "5:32", "1:19")],
    ),
    (
        "<button\n  (click)=\"a +\"></button>",
        &[("Unexpected end of expression: a + at the end of the expression [a +]", "6:12", "2:12")],
    ),
    // A value that starts with spaces, tabs or line breaks: after them, at the
    // expression, as Angular's lexer starts the value there.
    (
        "<p [x]=\"\n  a +\"></p>",
        &[(
            "Unexpected end of expression: \n  a + at the end of the expression [\n  a +]",
            "6:3",
            "2:3",
        )],
    ),
    (
        "<button (click)=\"  a +\"></button>",
        &[(
            "Unexpected end of expression:   a + at the end of the expression [  a +]",
            "5:33",
            "1:20",
        )],
    ),
    (
        "<p>\n  {{ }}</p>",
        &[(
            "Blank expressions are not allowed in interpolated strings at column 1 in [ {{ }}]",
            "6:3",
            "2:3",
        )],
    ),
    (
        "<p>  x  {{ }}</p>",
        &[(
            "Blank expressions are not allowed in interpolated strings at column 3 in [ x {{ }}]",
            "5:19",
            "1:6",
        )],
    ),
    // A two-way binding is parsed as a property and as an event: Angular reports both.
    (
        "<input [(ngModel)]=\"a +\">",
        &[
            (
                "Unexpected end of expression: a + at the end of the expression [a +]",
                "5:34",
                "1:21",
            ),
            (
                "Unexpected end of expression: a + at the end of the expression [a +]",
                "5:34",
                "1:21",
            ),
        ],
    ),
    // A structural directive: at the whole attribute.
    (
        "<p *ngIf=\"a +\"></p>",
        &[("Unexpected end of expression: a + at the end of the expression [a +]", "5:17", "1:4")],
    ),
    // A pipe argument missing in a structural directive. Only the microsyntax parse
    // reports it, as Angular does.
    (
        "<p *ngIf=\"a | json:\"></p>",
        &[(
            "Unexpected end of expression: a | json: at the end of the expression [a | json:]",
            "5:17",
            "1:4",
        )],
    ),
    (
        "<p *ngIf=\"a | json: ; let b = c\"></p>",
        &[("Unexpected token ; at column 11 in [a | json: ; let b = c]", "5:17", "1:4")],
    ),
    (
        "<p *ngFor=\"let x of items | json: , let i = index\"></p>",
        &[(
            "Unexpected token , at column 24 in [let x of items | json: , let i = index]",
            "5:17",
            "1:4",
        )],
    ),
    // A pipe with no left operand, or a bad pipe name, in a structural directive.
    (
        "<p *ngIf=\"| async\"></p>",
        &[("Unexpected token | at column 1 in [| async]", "5:17", "1:4")],
    ),
    (
        "<p *ngFor=\"let x of items; trackBy: | a\"></p>",
        &[("Unexpected token | at column 26 in [let x of items; trackBy: | a]", "5:17", "1:4")],
    ),
    (
        "<p *ngIf=\"a | | b\"></p>",
        &[(
            "Unexpected token |, expected identifier or keyword at column 5 in [a | | b]",
            "5:17",
            "1:4",
        )],
    ),
    // A keyword is a valid pipe name.
    ("<p *ngIf=\"a | typeof\"></p>", &[]),
    (
        "<ng-template [ngIf]=\"a +\"></ng-template>",
        &[("Unexpected end of expression: a + at the end of the expression [a +]", "5:35", "1:22")],
    ),
    // `@let`: at the value.
    (
        "@let v = a +;\n{{ v }}",
        &[("Unexpected end of expression: a + at the end of the expression [a +]", "5:23", "1:10")],
    ),
    // Blocks: at the parameter.
    (
        "<div>\n  @if (a +) { x }\n</div>",
        &[("Unexpected end of expression: a + at the end of the expression [a +]", "6:8", "2:8")],
    ),
    (
        "@if (a) { x } @else if (b +) { y }",
        &[("Unexpected end of expression: b + at the end of the expression [b +]", "5:38", "1:25")],
    ),
    (
        "@for (item of a +; track item) { x }",
        &[("Unexpected end of expression: a + at the end of the expression [a +]", "5:20", "1:7")],
    ),
    (
        "@for (item of items; track a +) { x }",
        &[("Unexpected end of expression: a + at the end of the expression [a +]", "5:35", "1:22")],
    ),
    (
        "@switch (a +) { @case (1) { x } }",
        &[("Unexpected end of expression: a + at the end of the expression [a +]", "5:23", "1:10")],
    ),
    (
        "@switch (a) { @case (1 +) { x } }",
        &[("Unexpected end of expression: 1 + at the end of the expression [1 +]", "5:35", "1:22")],
    ),
    (
        "@switch (a) { @case (1) {x} @default never(a +); }",
        &[("Unexpected end of expression: a + at the end of the expression [a +]", "5:57", "1:44")],
    ),
    (
        "@defer (when a +) { x }",
        &[("Unexpected end of expression: a + at the end of the expression [a +]", "5:22", "1:9")],
    ),
    (
        "@boundary { x } @error (when a +) { y }",
        &[("Unexpected end of expression: a + at the end of the expression [a +]", "5:38", "1:25")],
    ),
];

/// A component with `template` inline; its first line is line 5 of the file.
fn inline_source(template: &str) -> String {
    format!(
        "import {{ Component }} from '@angular/core';\n\n@Component({{\n  selector: 'x-cut',\n  \
         template: `{template}`,\n}})\nexport class Cut {{ a: any; b: any; items: any[] = []; }}\n"
    )
}

/// Each diagnostic's message and `line:column` (from `file:line:column`).
fn messages_and_positions(diagnostics: &[OxcDiagnostic], file: &str) -> Vec<(String, String)> {
    diagnostics
        .iter()
        .map(|diagnostic| {
            let help = diagnostic.help.as_deref().unwrap_or_default();
            let position = help.strip_prefix(file).and_then(|rest| rest.strip_prefix(':'));
            (without_parser_position(&diagnostic.message), position.unwrap_or(help).to_string())
        })
        .collect()
}

#[test]
fn expression_errors_are_reported_where_angular_reports_them() {
    let mut mismatches = Vec::new();
    for (template, expected) in EXPRESSION_ERRORS {
        let inline = transform(&inline_source(template), None);
        let expected_inline: Vec<(String, String)> =
            expected.iter().map(|(m, at, _)| (m.to_string(), at.to_string())).collect();
        let actual_inline = messages_and_positions(&inline, "/x/cut.ts");
        if actual_inline != expected_inline {
            mismatches.push(format!("{template:?} inline: {actual_inline:?}"));
        }

        let source = "import { Component } from '@angular/core';
@Component({ selector: 'x-cut', templateUrl: './cut.html' })
export class Cut { a: any; b: any; items: any[] = []; }
";
        let mut templates = HashMap::new();
        templates.insert("./cut.html".to_string(), (*template).to_string());
        let resources = ResolvedResources { templates, styles: HashMap::new() };
        let external = transform(source, Some(&resources));
        let expected_external: Vec<(String, String)> =
            expected.iter().map(|(m, _, at)| (m.to_string(), at.to_string())).collect();
        let actual_external = messages_and_positions(&external, "./cut.html");
        if actual_external != expected_external {
            mismatches.push(format!("{template:?} templateUrl: {actual_external:?}"));
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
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

/// A component of its own file, as the `ngc` runs below compiled it.
fn component(meta: &str) -> String {
    format!(
        "import {{ Component }} from '@angular/core';\n@Component({{ selector: 'x-cut', {meta} }})\nexport class Cut {{ items = [1]; cond = true; }}\n"
    )
}

/// The help text of the one error transforming `source` reports, with `cut_html` as
/// the text of `./cut.html` when given.
fn error_help(source: &str, cut_html: Option<&str>) -> String {
    let resources = cut_html.map(|html| ResolvedResources {
        templates: HashMap::from([("./cut.html".to_string(), html.to_string())]),
        styles: HashMap::new(),
    });
    let diagnostics = transform(source, resources.as_ref());
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one diagnostic, got {diagnostics:?}");
    };
    diagnostic.help.as_deref().unwrap_or_default().to_string()
}

// The positions below are what `ngc` from `@angular/compiler-cli` 22.3.0 reports for
// the same files. They are TypeScript positions: a column counts UTF-16 code units,
// so a character outside the BMP (`😀`) takes two, and a line ends at LF, CR, CRLF,
// U+2028 or U+2029.

#[test]
fn emoji_before_an_error_in_an_inline_template() {
    for (meta, expected) in [
        ("template: '<p>\u{1F600}</p>@if (cond) text'", "/x/cut.ts:2:53"),
        ("template: '<p>\u{1F600}\u{1F600}</p>@if (cond) text'", "/x/cut.ts:2:55"),
        ("template: '<p>\u{1F600}</p>@for (item of items) { x }'", "/x/cut.ts:2:53"),
        // A character in the BMP takes one column, as before.
        ("template: '<p>\u{e9}</p>@if (cond) text'", "/x/cut.ts:2:52"),
    ] {
        assert_eq!(error_help(&component(meta), None), expected, "{meta}");
    }
}

/// The label is still the byte span of the error in the source.
#[test]
fn emoji_before_an_error_keeps_the_label() {
    let source = component("template: '<p>\u{1F600}</p>@if (cond) text'");
    let diagnostics = transform(&source, None);
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one diagnostic, got {diagnostics:?}");
    };
    assert_eq!(labelled(diagnostic, &source), ["@if (cond) "]);
}

#[test]
fn emoji_before_an_error_in_a_template_url_file() {
    let source = component("templateUrl: './cut.html'");
    for (html, expected) in [
        ("<p>\u{1F600}\u{1F600}</p>@if (cond) text", "./cut.html:1:12"),
        ("<p>a</p>\n<p>\u{1F600}</p>@for (item of items) { x }", "./cut.html:2:10"),
    ] {
        assert_eq!(error_help(&source, Some(html)), expected, "{html:?}");
    }
}

/// The position is in the source as written, escape and `😀` (two columns) included.
#[test]
fn emoji_before_an_error_in_an_inline_template_written_with_escapes() {
    let source = component("template: '<p>\\n\u{1F600}</p>@if (cond) text'");
    assert_eq!(error_help(&source, None), "/x/cut.ts:2:55");
}

#[test]
fn line_separators_before_an_error_in_an_inline_template() {
    for (meta, expected) in [
        ("template: '<p>a</p>\u{2028}@if (cond) text'", "/x/cut.ts:3:1"),
        ("template: '<p>a</p>\u{2029}@if (cond) text'", "/x/cut.ts:3:1"),
    ] {
        assert_eq!(error_help(&component(meta), None), expected, "{meta:?}");
    }
}

#[test]
fn line_breaks_of_the_component_file() {
    let source = component("template: '<p>a</p>@if (cond) text'");
    for (newline, expected) in [("\r", "/x/cut.ts:2:52"), ("\r\n", "/x/cut.ts:2:52")] {
        let source = source.replace('\n', newline);
        assert_eq!(error_help(&source, None), expected, "{newline:?}");
    }
}

#[test]
fn line_breaks_before_an_error_in_a_template_url_file() {
    let source = component("templateUrl: './cut.html'");
    for (html, expected) in [
        ("<p>a</p>\r@if (cond) text", "./cut.html:2:1"),
        ("<p>a</p>\r\n  @if (cond) text", "./cut.html:2:3"),
        ("<p>a</p>\u{2028}  @if (cond) text", "./cut.html:2:3"),
        ("<p>a</p>\u{2029}  @if (cond) text", "./cut.html:2:3"),
        ("<p>a</p>\r  @for (item of items) { x }", "./cut.html:2:3"),
        ("<p>a</p>\u{2028}  @for (item of items) { x }", "./cut.html:2:3"),
    ] {
        assert_eq!(error_help(&source, Some(html)), expected, "{html:?}");
    }
}

/// A component whose `template` is `literal` (quotes included) on line 4, with the
/// file's lines ended by `newline`.
fn literal_source(literal: &str, newline: &str) -> String {
    format!(
        "import {{ Component }} from '@angular/core';\n@Component({{\n  selector: 'x-cut',\n  \
         template: {literal},\n}})\nexport class Cut {{ a = 1; b = 2; value = 1; cond = true }}\n"
    )
    .replace('\n', newline)
}

/// The help text and the labelled text of the one error transforming `source` reports.
fn help_and_label(source: &str) -> (String, Vec<&str>) {
    let diagnostics = transform(source, None);
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one diagnostic, got {diagnostics:?}");
    };
    (diagnostic.help.as_deref().unwrap_or_default().to_string(), labelled(diagnostic, source))
}

// A template literal reads CRLF and CR as LF, and an escape is one character of the
// template but several of the file. ngc parses the file text as written, so its
// positions are in the file, and so are ours. The expected `line:column` and labelled
// text are what `ngc` 22.3.0 reports for the same files (the label length is its
// `length`). An unexpected closing tag's label covers the tag, as ngc's does.
const LITERAL_ERRORS: &[(&str, &str, &str, Option<&str>)] = &[
    // Multi-line template literals in CRLF and CR files.
    ("`<div>\n  <span>{{ value }}</div>\n`", "\r\n", "/x/cut.ts:5:20", Some("</div>")),
    ("`<div>\n  ok\n  </span>\n</div>`", "\r\n", "/x/cut.ts:6:3", Some("</span>")),
    ("`<div>\n  <span>{{ value }}</div>\n`", "\r", "/x/cut.ts:5:20", Some("</div>")),
    ("`<div>\n  {{ a + }}\n</div>`", "\r\n", "/x/cut.ts:5:3", Some("{{ a + }}")),
    (
        "`<div>\n  <input [(ngModel)]=\"a + 1\">\n</div>`",
        "\r\n",
        "/x/cut.ts:5:10",
        Some("[(ngModel)]=\"a + 1\""),
    ),
    // Non-ASCII text before the error: the map is per byte, columns are UTF-16.
    ("`<p>\u{e9}\n  \u{fc} {{ a + }}</p>`", "\r\n", "/x/cut.ts:5:5", Some("{{ a + }}")),
    // A line continuation in a quoted string of a CRLF file adds nothing to the template.
    ("'<div>\\\n  <span>{{ value }}</div>'", "\r\n", "/x/cut.ts:5:20", Some("</div>")),
    // Escapes in an LF file.
    ("'<p>x</p>\\x3c/i>'", "\n", "/x/cut.ts:4:22", Some("\\x3c/i>")),
    ("`<div>\\r\\n  <span>{{ value }}</div>`", "\n", "/x/cut.ts:4:42", Some("</div>")),
    ("`<div>\\n  <span>{{ value }}</div>`", "\n", "/x/cut.ts:4:40", Some("</div>")),
    ("`<div>\\u{41}\n  <span>{{ value }}</div>`", "\n", "/x/cut.ts:5:20", Some("</div>")),
    ("`<div>\\`\n  <span>{{ value }}</div>`", "\n", "/x/cut.ts:5:20", Some("</div>")),
    // Escapes Angular's `EscapedCharacterCursor` maps like any other: surrogates (a pair,
    // lone ones), legacy octal (three digits for `\400`), `\8`, and line continuations
    // (after `\` LF the next character is read as written).
    ("'<p>\\uD83D\\uDE00</p>\\n</i>'", "\n", "/x/cut.ts:4:35", Some("</i>")),
    ("'<p>\\101</p>\\n</i>'", "\n", "/x/cut.ts:4:27", Some("</i>")),
    ("'<p>\\uD83D\\uDE00</p>{{ a + }}'", "\n", "/x/cut.ts:4:33", Some("{{ a + }}")),
    ("'<p>\\uD83D</p>{{ a + }}'", "\n", "/x/cut.ts:4:27", Some("{{ a + }}")),
    ("'<p>\\uDE00\\uD83D</p>{{ a + }}'", "\n", "/x/cut.ts:4:33", Some("{{ a + }}")),
    ("'<p>\\u{D83D}</p>{{ a + }}'", "\n", "/x/cut.ts:4:29", Some("{{ a + }}")),
    ("'<p>\\101</p>{{ a + }}'", "\n", "/x/cut.ts:4:25", Some("{{ a + }}")),
    ("'<p>\\400</p>{{ a + }}'", "\n", "/x/cut.ts:4:25", Some("{{ a + }}")),
    ("'<p>\\8</p>{{ a + }}'", "\n", "/x/cut.ts:4:23", Some("{{ a + }}")),
    ("'<p>\\\n\\n</p>{{ a + }}'", "\n", "/x/cut.ts:5:7", Some("{{ a + }}")),
    ("'<p>\\\u{2028}</p>{{ a + }}'", "\n", "/x/cut.ts:5:5", Some("{{ a + }}")),
];

#[test]
fn errors_in_templates_written_with_escapes_or_cr_line_breaks() {
    let mut mismatches = Vec::new();
    for &(literal, newline, help, label) in LITERAL_ERRORS {
        let source = literal_source(literal, newline);
        let (actual_help, actual_label) = help_and_label(&source);
        let expected_label: Vec<&str> = label.into_iter().collect();
        if (actual_help.as_str(), &actual_label) != (help, &expected_label) {
            mismatches.push(format!("{literal:?} {newline:?}: {actual_help} {actual_label:?}"));
        }
    }
    assert!(mismatches.is_empty(), "{}", mismatches.join("\n"));
}

/// The label starts at an escape's backslash, and one that runs to the end of the
/// template ends at the closing quote (ngc: 2:52 length 14, 2:53 length 12 and 16).
#[test]
fn labels_of_errors_in_templates_written_with_escapes() {
    for (meta, help, label) in [
        ("template: '<p>a</p>\\x40if (cond) text'", "/x/cut.ts:2:52", "\\x40if (cond) "),
        ("template: '<p>\\n</p>@if (on() {x'", "/x/cut.ts:2:53", "@if (on() {x"),
        ("template: '<p>\\n</p>@if (on() {x\\x41'", "/x/cut.ts:2:53", "@if (on() {x\\x41"),
    ] {
        let source = component(meta);
        assert_eq!(help_and_label(&source), (help.to_string(), vec![label]), "{meta}");
    }
}

// TypeScript's `readFile` drops a leading BOM (U+FEFF) from the files ngc reads: the
// component file and its `templateUrl`. The positions are what `ngc` 22.3.0 reports.

#[test]
fn bom_of_a_template_url_file() {
    let source = component("templateUrl: './cut.html'");
    for (html, expected) in [
        ("\u{FEFF}<div>{{ a + }}</div>", "./cut.html:1:6"),
        // Only one is dropped.
        ("\u{FEFF}\u{FEFF}<div>{{ a + }}</div>", "./cut.html:1:7"),
    ] {
        assert_eq!(error_help(&source, Some(html)), expected, "{html:?}");
    }
}

/// The label is still the byte span in the file, BOM included.
#[test]
fn bom_of_the_component_file() {
    let line_1 = "\u{FEFF}import { Component } from '@angular/core'; @Component({ selector: \
                  'x-cut', template: '<div>{{ a + }}</div>' }) export class Cut { a = 1 }\n";
    let diagnostics = transform(line_1, None);
    let [diagnostic] = diagnostics.as_slice() else {
        panic!("expected one diagnostic, got {diagnostics:?}");
    };
    assert_eq!(diagnostic.help.as_deref(), Some("/x/cut.ts:1:92"));
    let label = diagnostic.labels.first().expect("a label");
    assert_eq!((label.offset(), label.offset() + label.len()), (94, 103));
    assert_eq!(labelled(diagnostic, line_1), ["{{ a + }}"]);

    // A BOM takes no column on line 1 only.
    let line_2 = "\u{FEFF}import { Component } from '@angular/core';\n@Component({ selector: \
                  'x-cut', template: '<div>{{ a + }}</div>' })\nexport class Cut { a = 1 }\n";
    assert_eq!(help_and_label(line_2), ("/x/cut.ts:2:49".to_string(), vec!["{{ a + }}"]));
}

/// A BOM written in an inline `template` string is part of the template: ngc counts it.
#[test]
fn bom_in_an_inline_template_string() {
    let source = component("template: '\\ufeff<div>{{ a + }}</div>'");
    assert_eq!(help_and_label(&source), ("/x/cut.ts:2:55".to_string(), vec!["{{ a + }}"]));
}
