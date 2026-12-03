//! ngc reads `templateUrl` and `styleUrl(s)` files with TypeScript's `readFile`, which
//! drops one leading BOM (U+FEFF). The resolved resources are file text as read from
//! disk, so the transform drops it too. The expected output is what `ngc` 22.3.0 emits
//! for the same files.

#![allow(clippy::literal_string_with_formatting_args)]

use std::collections::HashMap;

use oxc_allocator::Allocator;
use oxc_angular_compiler::{ResolvedResources, TransformOptions, transform_angular_file};

/// The code of `source` transformed with `templates` and `styles` as resources.
fn compile(source: &str, templates: &[(&str, &str)], styles: &[(&str, &str)]) -> String {
    let resources = ResolvedResources {
        templates: templates
            .iter()
            .map(|(url, text)| (url.to_string(), text.to_string()))
            .collect(),
        styles: styles
            .iter()
            .map(|(url, text)| (url.to_string(), vec![text.to_string()]))
            .collect::<HashMap<_, _>>(),
    };
    let allocator = Allocator::default();
    let options = TransformOptions::default();
    let result =
        transform_angular_file(&allocator, "/x/cut.ts", source, Some(&options), Some(&resources));
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    result.code
}

fn component(meta: &str) -> String {
    format!(
        "import {{ Component, ViewEncapsulation }} from '@angular/core';\n@Component({{ selector: 'x-cut', {meta} }})\nexport class Cut {{}}\n"
    )
}

#[test]
fn bom_of_a_template_url_file_is_not_template_text() {
    let code =
        compile(&component("templateUrl: './cut.html'"), &[("./cut.html", "\u{FEFF}Hello")], &[]);
    assert!(code.contains("i0.\u{275}\u{275}text(0,\"Hello\")"), "{code}");
    assert!(code.contains("template:\"Hello\""), "{code}");
    assert!(!code.contains("uFEFF") && !code.contains('\u{FEFF}'), "{code}");
}

/// A BOM written in an inline `template` is text, as ngc keeps it.
#[test]
fn bom_in_an_inline_template_is_text() {
    let code = compile(&component("template: '\u{FEFF}Hello'"), &[], &[]);
    assert!(code.contains("i0.\u{275}\u{275}text(0,\"\\uFEFFHello\")"), "{code}");
}

#[test]
fn bom_of_a_style_url_file_is_not_style_text() {
    let code = compile(
        &component("template: 'x', styleUrl: './a.css'"),
        &[],
        &[("./a.css", "\u{FEFF}a{color:red}")],
    );
    assert!(code.contains("styles:[\"a[_ngcontent-%COMP%]{color:red}\"]"), "{code}");
    assert!(code.contains("styles:[\"a{color:red}\"]"), "{code}");

    // Only one is dropped.
    let code = compile(
        &component("template: 'x', styleUrls: ['./a.css', './b.css']"),
        &[],
        &[("./a.css", "\u{FEFF}a{color:red}"), ("./b.css", "\u{FEFF}\u{FEFF}b{color:blue}")],
    );
    assert!(code.contains("styles:[\"a{color:red}\",\"\\uFEFFb{color:blue}\"]"), "{code}");
}

/// Without encapsulation the style text is emitted as is, so a BOM would show in
/// `ɵcmp`'s `styles`, for `styleUrl` and for a `<link rel="stylesheet">` alike.
#[test]
fn bom_of_a_style_file_without_encapsulation() {
    for meta in [
        "encapsulation: ViewEncapsulation.None, template: 'x', styleUrl: './a.css'",
        "encapsulation: ViewEncapsulation.None, template: '<link rel=\"stylesheet\" href=\"./a.css\">x'",
    ] {
        let code = compile(&component(meta), &[], &[("./a.css", "\u{FEFF}a{color:red}")]);
        assert!(code.contains("styles:[\"a{color:red}\"],encapsulation:2"), "{meta}: {code}");
        assert!(!code.contains("uFEFF") && !code.contains('\u{FEFF}'), "{meta}: {code}");
    }
}
