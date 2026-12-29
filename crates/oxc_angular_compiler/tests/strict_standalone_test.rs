//! The `strictStandalone` compiler option, with the cases of `strictStandalone flag` in
//! Angular's `ngtsc/standalone_spec.ts`.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{AngularVersion, TransformOptions, transform_angular_file};

/// The code, message and labelled text of each error.
fn errors(source: &str, strict_standalone: bool) -> Vec<(String, String, String)> {
    errors_of(source, TransformOptions { strict_standalone, ..TransformOptions::default() })
}

fn errors_of(source: &str, options: TransformOptions) -> Vec<(String, String, String)> {
    let allocator = Allocator::default();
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

/// Before 22.1.4 the error is thrown (angular/angular@74b294cd5): it is the only one of the class, and
/// the class has no metadata for an NgModule. Expected values from the published ngtsc.
#[test]
fn is_thrown_before_22_1_4() {
    let source = "import {Component, Directive, NgModule, Pipe} from '@angular/core';\n\
                  @Component({standalone: false, template: '', styles: 1 as any}) export class A {}\n\
                  @Directive({selector: 'b', standalone: false}) export class B {}\n\
                  @Pipe({name: 'p', standalone: false}) export class P {}\n\
                  @NgModule({declarations: [A, B, P], exports: [B]}) export class M {}";
    let codes = |major, minor, patch| {
        let angular_version = Some(AngularVersion::new(major, minor, patch));
        let options = TransformOptions {
            strict_standalone: true,
            angular_version,
            ..TransformOptions::default()
        };
        let errors = errors_of(source, options);
        errors.into_iter().map(|(code, _, label)| format!("{code} {label}")).collect::<Vec<_>>()
    };
    assert_eq!(
        codes(22, 0, 8),
        [
            "NG2023 false",
            "NG2023 false",
            "NG2023 false",
            "NG6001 A",
            "NG6001 B",
            "NG6001 P",
            "NG6003 B"
        ]
    );
    assert_eq!(codes(22, 2, 2), ["NG1010 1 as any", "NG2023 false", "NG2023 false", "NG6001 A"]);
}
