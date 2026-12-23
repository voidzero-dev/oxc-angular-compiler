//! The order of a component's styles, and the `styles` that `setClassMetadata`
//! shows. Each expectation is the output of `@angular/compiler-cli` 22.3.3.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{ResolvedResources, TransformOptions, transform_angular_file};

/// The component with `fields`, compiled without whitespace.
fn compile(fields: &str, template: &str) -> String {
    let source = format!(
        "import {{ Component, ViewEncapsulation }} from '@angular/core';
@Component({{ selector: 'a-a', encapsulation: ViewEncapsulation.None, {fields} }}) export class A {{}}"
    );
    let file = |name: &str, text: &str| (name.to_string(), vec![text.to_string()]);
    let resources = ResolvedResources {
        templates: [("./t.html".to_string(), template.to_string())].into_iter().collect(),
        styles: [file("./x.css", ".x{}"), file("./y.css", ".y{}"), file("./link.css", ".link{}")]
            .into_iter()
            .collect(),
    };
    let allocator = Allocator::default();
    let options = TransformOptions::default();
    let result =
        transform_angular_file(&allocator, "test.ts", &source, Some(&options), Some(&resources));
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    result.code.chars().filter(|c| !c.is_whitespace()).collect()
}

/// The `styles` of `ɵcmp`, then the ones of `setClassMetadata`.
fn styles(fields: &str, template: &str) -> [Option<String>; 2] {
    let code = compile(fields, template);
    let (definition, metadata) = code.split_once("ɵsetClassMetadata").unwrap();
    [definition, metadata].map(|code| {
        let (_, styles) = code.rsplit_once(",styles:[")?;
        Some(styles[..styles.find(']').unwrap()].replace("\"", ""))
    })
}

fn both(names: &str) -> [Option<String>; 2] {
    [Some(names.to_string()), Some(names.to_string())]
}

/// "External resources precede inline styles": `styleUrl(s)`, the template's
/// `<link>`s, `styles`, then the template's `<style>`s.
#[test]
fn external_styles_come_first() {
    let template = r#"<link rel="stylesheet" href="./link.css"><style>.i{}</style><b></b>"#;
    let inline = |rest: &str| format!("template: '{template}', {rest}");
    let own = inline("styles: ['.s{}'], styleUrls: ['./x.css', './y.css']");
    assert_eq!(styles(&own, ""), both(".x{},.y{},.link{},.s{},.i{}"));
    assert_eq!(styles(&inline("styles: '.s{}'"), ""), both(".link{},.s{},.i{}"));
    let url = "templateUrl: './t.html', styleUrl: './x.css'";
    assert_eq!(styles(url, template), both(".x{},.link{},.i{}"));
}

/// `setClassMetadata` only replaces `styles`, `styleUrl` and `styleUrls`: a
/// component without them has no styles there, even if its template does.
#[test]
fn metadata_has_no_styles_of_the_template_alone() {
    let template = r#"<link rel="stylesheet" href="./link.css"><style>.i{}</style><b></b>"#;
    let expected = |metadata: Option<&str>| {
        [Some(".link{},.i{}".to_string()), metadata.map(ToString::to_string)]
    };
    assert_eq!(styles("templateUrl: './t.html'", template), expected(None));
    assert_eq!(styles(&format!("template: '{template}'"), ""), expected(None));
    // Any of the three fields is enough, whatever its value.
    let empty = "templateUrl: './t.html', styles: []";
    assert_eq!(styles(empty, template), expected(Some(".link{},.i{}")));
}
