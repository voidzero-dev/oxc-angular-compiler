//! The `NGxxxx` codes on diagnostics, and the links to their guides.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    AngularVersion, Prerelease, TransformOptions,
    diagnostics::{ErrorCode, add_guide_links, ng_error},
    transform_angular_file,
};

fn with_link(code: ErrorCode, message: &'static str, version: Option<AngularVersion>) -> String {
    let mut diagnostics = [ng_error(code, message)];
    add_guide_links(&mut diagnostics, version);
    diagnostics[0].message.to_string()
}

#[test]
fn links_an_error_that_has_a_guide() {
    let v22 = Some(AngularVersion::new(22, 3, 0));
    assert_eq!(
        with_link(ErrorCode::ParamMissingToken, "No token", v22),
        "No token. Find more at https://v22.angular.dev/errors/NG2003"
    );
    // `appendMessageText` keeps the message's own punctuation.
    assert_eq!(
        with_link(ErrorCode::ParamMissingToken, "No token.", v22),
        "No token. Find more at https://v22.angular.dev/errors/NG2003"
    );
    assert_eq!(
        with_link(ErrorCode::ParamMissingToken, "", v22),
        "Find more at https://v22.angular.dev/errors/NG2003"
    );
    // PIPE_MISSING_NAME is a positive number upstream: it has no guide.
    assert_eq!(with_link(ErrorCode::PipeMissingName, "No name", v22), "No name");
}

#[test]
fn links_to_the_documentation_of_the_target_version() {
    let link = |version| with_link(ErrorCode::ImportCycleDetected, "Cycle", version);
    let next = AngularVersion::new(22, 4, 0).with_prerelease(Prerelease::Next(1));
    assert_eq!(link(Some(next)), "Cycle. Find more at https://next.angular.dev/errors/NG3003");
    // Versions before 21 link to angular.dev itself.
    let v20 = Some(AngularVersion::new(20, 3, 0));
    assert_eq!(link(v20), "Cycle. Find more at https://angular.dev/errors/NG3003");
    assert_eq!(link(None), "Cycle. Find more at https://angular.dev/errors/NG3003");
}

#[test]
fn a_template_parse_error_has_its_code() {
    let source = r#"
import { Component } from '@angular/core';
@Component({ selector: 'app-root', template: '<div>{{ a b }}</div>' })
export class App { a = 1; b = 2; }
"#;
    let allocator = Allocator::default();
    let options = TransformOptions::default();
    let result = transform_angular_file(&allocator, "app.ts", source, Some(&options), None);
    let codes: Vec<_> = result.diagnostics.iter().map(|d| d.code.to_string()).collect();
    assert_eq!(codes, ["NG5002"]);
}
