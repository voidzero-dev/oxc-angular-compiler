//! Inline styles a build tool preprocesses. ngtsc hands each of them to
//! `ResourceHost.transformResource`, those of the template's `<style>`
//! elements too (`preanalyze` in annotations/component/src/handler.ts).

use std::collections::HashMap;

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    ComponentHmrUpdateInput, InlineStyle, ProcessedStyle, ResolvedResources, TransformOptions,
    compile_component_hmr_update, transform_angular_file,
};

const SOURCE: &str = "import { Component } from '@angular/core';
const SHARED = '$c: red; .shared { color: $c }';
@Component({ selector: 'a', template: '<style>.t { .u { a: b } }</style>', styles: [SHARED, '', '.own { .x { a: b } }'] })
export class A {}
@Component({ selector: 'b', templateUrl: './b.html', styleUrl: './b.css', styles: '.b { .x { a: b } }' })
export class B {}
";

fn style(source: &str, template_url: Option<&str>) -> InlineStyle {
    InlineStyle { source: source.to_string(), template_url: template_url.map(str::to_string) }
}

fn resources() -> ResolvedResources {
    ResolvedResources {
        templates: HashMap::from([(
            "./b.html".to_string(),
            "<style>.t { .u { a: b } }</style>".to_string(),
        )]),
        styles: HashMap::from([("./b.css".to_string(), vec![".file { a: b }".to_string()])]),
    }
}

fn styles() -> Vec<InlineStyle> {
    vec![
        style("$c: red; .shared { color: $c }", None),
        style(".own { .x { a: b } }", None),
        style(".t { .u { a: b } }", None),
        style(".b { .x { a: b } }", None),
        style(".t { .u { a: b } }", Some("./b.html")),
    ]
}

fn options(processed: Option<Vec<ProcessedStyle>>) -> TransformOptions {
    TransformOptions { processed_styles: processed, ..TransformOptions::default() }
}

fn processed() -> Vec<ProcessedStyle> {
    let css = |style: InlineStyle, css: &str| ProcessedStyle { style, css: css.to_string() };
    vec![
        css(style("$c: red; .shared { color: $c }", None), ".shared { color: red }"),
        css(style(".own { .x { a: b } }", None), ".own .x { a: b }"),
        css(style(".b { .x { a: b } }", None), ".b .x { a: b }"),
        css(style(".t { .u { a: b } }", None), ".t .inline { a: b }"),
        css(style(".t { .u { a: b } }", Some("./b.html")), ""),
    ]
}

#[test]
fn lists_and_replaces_inline_styles() {
    let allocator = Allocator::default();
    let transform = |options: &TransformOptions| {
        let result = transform_angular_file(
            &allocator,
            "/app/a.ts",
            SOURCE,
            Some(options),
            Some(&resources()),
        );
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        result
    };

    // not asked for
    assert_eq!(transform(&options(None)).unprocessed_styles, []);

    let result = transform(&options(Some(vec![])));
    assert_eq!(result.unprocessed_styles, styles());
    assert_eq!(result.code, transform(&options(None)).code);

    let result = transform(&options(Some(processed())));
    assert_eq!(result.unprocessed_styles, []);
    let code: String = result.code.split_whitespace().collect();
    for css in [
        r#"styles: [".shared[_ngcontent-%COMP%] { color: red }", ".own[_ngcontent-%COMP%]   .x[_ngcontent-%COMP%] { a: b }", ".t[_ngcontent-%COMP%]   .inline[_ngcontent-%COMP%] { a: b }"]"#,
        r#"styles: [".b[_ngcontent-%COMP%]   .x[_ngcontent-%COMP%] { a: b }", ".file[_ngcontent-%COMP%] { a: b }"]"#,
    ] {
        let css: String = css.split_whitespace().collect();
        assert!(code.contains(&css), "{css}\n{}", result.code);
    }
    // ngtsc's setClassMetadata has the processed styles, too.
    let (_, metadata) = result.code.split_once("setClassMetadata(").unwrap();
    assert!(!metadata.contains("SHARED") && !metadata.contains("{ .x"), "{metadata}");
}

#[test]
fn hmr_update_lists_and_replaces_inline_styles() {
    let allocator = Allocator::default();
    let update = |options: &TransformOptions| {
        compile_component_hmr_update(
            &allocator,
            "/app/a.ts",
            SOURCE,
            &ComponentHmrUpdateInput {
                class_name: "B",
                source_fingerprint: None,
                compiled_class_names: None,
            },
            Some(options),
            Some(&resources()),
        )
    };
    assert_eq!(update(&options(None)).unprocessed_styles, []);
    assert_eq!(update(&options(Some(vec![]))).unprocessed_styles, styles()[3..]);
    let update = update(&options(Some(processed())));
    assert_eq!(update.unprocessed_styles, []);
    assert_eq!(
        update.styles.unwrap(),
        [
            ".b[_ngcontent-%COMP%]   .x[_ngcontent-%COMP%] { a: b }",
            ".file[_ngcontent-%COMP%] { a: b }"
        ]
    );
}
