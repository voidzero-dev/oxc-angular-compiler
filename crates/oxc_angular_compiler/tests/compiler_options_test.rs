//! `angularCompilerOptions` of ngtsc that change the output of a component. The expected code is
//! `@angular/compiler-cli` 22.3.0-next.4's.

use std::collections::HashMap;

use oxc_allocator::Allocator;
use oxc_angular_compiler::{ResolvedResources, TransformOptions, transform_angular_file};

/// The code of `source`, `/w/src/x.ts`, without whitespace.
fn compile(source: &str, options: &TransformOptions, templates: &[(&str, &str)]) -> String {
    let allocator = Allocator::default();
    let resources = ResolvedResources {
        templates: templates
            .iter()
            .map(|(url, text)| (url.to_string(), text.to_string()))
            .collect(),
        styles: HashMap::new(),
    };
    let result =
        transform_angular_file(&allocator, "/w/src/x.ts", source, Some(options), Some(&resources));
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    result.code.chars().filter(|c| !c.is_whitespace()).collect()
}

/// The switch value of an ICU is part of the id of a message, in legacy ids too.
#[test]
fn normalize_line_endings_in_icus() {
    let icu = "<p i18n>{\r\n  a,\r\n  select,\r\n  x {y}\r\n}</p>";
    let legacy = TransformOptions {
        enable_i18n_legacy_message_id_format: true,
        i18n_use_external_ids: false,
        ..TransformOptions::default()
    };
    let normalize =
        TransformOptions { i18n_normalize_line_endings_in_icus: true, ..legacy.clone() };
    let source = "import {Component} from '@angular/core';
@Component({selector: 'x', templateUrl: './x.html'}) export class X { a: any; }";
    let external = |options: &TransformOptions| compile(source, options, &[("./x.html", icu)]);
    let lf = compile(source, &legacy, &[("./x.html", &icu.replace('\r', ""))]);
    let ids =
        |code: &str| code.split("$localize`").nth(1).unwrap().split(':').nth(1).map(str::to_string);
    assert_eq!(ids(&external(&normalize)), ids(&lf));
    assert_ne!(ids(&external(&legacy)), ids(&lf));

    // An inline template has them normalized without the option.
    let inline = format!(
        "import {{Component}} from '@angular/core';
@Component({{selector: 'x', template: '{}'}}) export class X {{ a: any; }}",
        icu.replace('\r', "\\r").replace('\n', "\\n")
    );
    assert_eq!(ids(&compile(&inline, &legacy, &[])), ids(&lf));
}

#[test]
fn external_runtime_styles() {
    let options = TransformOptions { external_runtime_styles: true, ..TransformOptions::default() };
    let source = "import {Component} from '@angular/core';
@Component({selector: 'x', styleUrls: ['./a.css', '../b.css'], template: '<link rel=\"stylesheet\" href=\"c.css\">'})
export class X {}";
    let code = compile(source, &options, &[]);
    assert!(
        code.contains(
            r#"features:[i0.ɵɵExternalStylesFeature(["/w/src/a.css","/w/b.css","/w/src/c.css"])]"#
        ),
        "{code}"
    );
    // They count as styles: `Emulated` stays.
    assert!(!code.contains("encapsulation"), "{code}");
    assert!(!code.contains("styleUrls"), "{code}");

    // Inline styles stay in the component.
    let source = source.replace("template:", "styles: ['a {b: c}'], template:");
    let code = compile(&source, &options, &[]);
    assert!(code.contains(r#"styles:["a[_ngcontent-%COMP%]{b:c}"]"#), "{code}");
    assert!(code.contains("ExternalStylesFeature"), "{code}");
}
