//! The `strictStandalone` compiler option, with the cases of `strictStandalone flag` in
//! Angular's `ngtsc/standalone_spec.ts`.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, transform_angular_file};

/// The code, message and labelled text of each error.
fn errors(source: &str, strict_standalone: bool) -> Vec<(String, String, String)> {
    let allocator = Allocator::default();
    let options = TransformOptions { strict_standalone, ..TransformOptions::default() };
    let result = transform_angular_file(&allocator, "/app.ts", source, Some(&options), None);
    let mut errors = Vec::new();
    for diagnostic in &result.diagnostics {
        let label = &diagnostic.labels[0];
        let start = label.offset() as usize;
        errors.push((
            diagnostic.code.number.as_ref().map_or(String::new(), ToString::to_string),
            diagnostic.message.to_string(),
            source[start..start + label.len() as usize].to_string(),
        ));
    }
    errors
}

const DIRECTIVES: &str =
    "Only standalone components/directives are allowed when 'strictStandalone' is enabled.";
const PIPES: &str = "Only standalone pipes are allowed when 'strictStandalone' is enabled.";

#[test]
fn reports_non_standalone_declarations() {
    let error =
        |message: &str, label: &str| ("NG2023".to_string(), message.to_string(), label.to_string());
    for (decorator, expected) in [
        ("@Component({standalone: false, template: ''})", vec![error(DIRECTIVES, "false")]),
        ("@Directive({standalone: false})", vec![error(DIRECTIVES, "false")]),
        ("@Directive({standalone: OFF})", vec![error(DIRECTIVES, "OFF")]),
        ("@Pipe({name: 'test', standalone: false})", vec![error(PIPES, "false")]),
        ("@Component({standalone: true, template: ''})", vec![]),
        ("@Component({template: ''})", vec![]),
        ("@Directive()", vec![]),
        ("@Pipe({name: 'test'})", vec![]),
    ] {
        let source = format!(
            "import {{Component, Directive, Pipe}} from '@angular/core';\n\
             const OFF = false;\n{decorator}\nexport class Test {{}}\n"
        );
        assert_eq!(errors(&source, true), expected, "{decorator}");
        assert_eq!(errors(&source, false), [], "{decorator}");
    }
}

/// ngtsc throws the error of `styleUrl`, so it never returns the other one.
#[test]
fn other_errors_come_first() {
    let source = "import {Component} from '@angular/core';\n\
                  @Component({standalone: false, template: '', styleUrl: 1}) export class Test {}";
    let errors = errors(source, true);
    assert_eq!(errors.len(), 1, "{errors:?}");
    assert_eq!(errors[0].0, "NG1010");
}
