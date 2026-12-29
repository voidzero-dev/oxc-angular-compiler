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

#[test]
fn a_syntax_error_in_host_is_where_its_angular_version_has_it() {
    let host = "{ '[title]': 'a b', '(click)': 'go()' }";
    let source = format!(
        "import {{ Directive }} from '@angular/core';\n\
         @Directive({{ selector: '[a]', host: {host} }}) export class A {{}}\n"
    );
    for (version, place) in [
        (AngularVersion::new(19, 0, 0), host),
        (AngularVersion::new(19, 0, 1), "'a b'"),
        (AngularVersion::new(22, 3, 4), "'a b'"),
    ] {
        let allocator = Allocator::default();
        let options = TransformOptions { angular_version: Some(version), ..Default::default() };
        let result = transform_angular_file(&allocator, "app.ts", &source, Some(&options), None);
        let labels = result.diagnostics.iter().flat_map(|error| error.labels.iter());
        let places: Vec<_> = labels
            .map(|label| &source[label.offset() as usize..][..label.len() as usize])
            .collect();
        assert_eq!(places, [place], "{version:?}");
    }
}

/// Each error of `body`, compiled after `HEADER`: its code, message (without the
/// link to a guide) and what each label covers.
fn errors_of(body: &str) -> Vec<(String, String, Vec<(String, Option<String>)>)> {
    const HEADER: &str = "import { Component, ContentChild, Directive, Host, HostBinding, \
         HostListener, Inject, Injectable, Input, Output, Service, ViewChild, input, model, \
         output, viewChild } from '@angular/core';\n";
    let source = format!("{HEADER}{body}");
    let allocator = Allocator::default();
    let resources = oxc_angular_compiler::ResolvedResources::default();
    let options = TransformOptions::default();
    let result =
        transform_angular_file(&allocator, "app.ts", &source, Some(&options), Some(&resources));
    result
        .diagnostics
        .iter()
        .map(|diagnostic| {
            let message = diagnostic.message.to_string();
            let message = message.split(". Find more at").next().unwrap().to_string();
            let labels = diagnostic
                .labels
                .iter()
                .map(|label| {
                    let (start, len) = (label.offset() as usize, label.len() as usize);
                    let covers = source[start..start + len].to_string();
                    (covers, label.label().map(ToString::to_string))
                })
                .collect();
            (diagnostic.code.to_string(), message, labels)
        })
        .collect()
}

/// `body` has one error, with ngtsc's code, message, position and related
/// information (as `@angular/compiler-cli` 22.3.3 gives them; its message has
/// the description of a value on a line of its own).
#[track_caller]
fn assert_error(body: &str, code: &str, message: &str, at: &str, related: &[(&str, &str)]) {
    let errors = errors_of(body);
    assert_eq!(errors.len(), 1, "{errors:#?}");
    let mut labels = vec![(at.to_string(), None)];
    labels.extend(related.iter().map(|(at, text)| (at.to_string(), Some(text.to_string()))));
    assert_eq!(errors[0], (code.to_string(), message.to_string(), labels));
}

#[test]
fn a_value_of_the_wrong_type_is_ng1010() {
    assert_error(
        "@Directive({ selector: '[d]', inputs: 1 as any }) export class D {}",
        "NG1010",
        "Failed to resolve @Directive.inputs to an array Value is of type 'number'.",
        "1 as any",
        &[],
    );
    // A reference to what the file declares comes with its declaration.
    assert_error(
        "export class Other {}\n@Directive({ selector: Other as any }) export class D {}",
        "NG1010",
        "selector must be a string Value is a reference to 'Other'.",
        "Other as any",
        &[("Other", "Reference is declared here.")],
    );
    assert_error(
        "export function f<T>(v: T): T { return v; }\n\
         @Directive({ selector: '[d]' }) export class D { @Input({ transform: f }) a: any; }",
        "NG1010",
        "Input transform function cannot be generic Value is a reference to 'f'.",
        "export function f<T>(v: T): T { return v; }",
        &[("f", "Reference is declared here.")],
    );
    assert_error(
        "@Directive({ selector: '[d]' }) export class D { q = viewChild(); }",
        "NG1010",
        "No locator specified.",
        "viewChild()",
        &[],
    );
}

#[test]
fn decorator_errors_have_their_codes() {
    assert_error(
        "@Directive({ selector: '[d]' }) export class D { @ViewChild() q: any; }",
        "NG1002",
        "@ViewChild must have arguments",
        "@ViewChild() q: any;",
        &[],
    );
    assert_error(
        "const o = {};\n@Directive({ selector: '[d]' }) export class D { @ViewChild('a', o) q: any; }",
        "NG1001",
        "@ViewChild options must be an object literal",
        "o",
        &[],
    );
    assert_error(
        "@Directive({ selector: '[d]' }) export class D { @ViewChild('a') @ContentChild('b') q: any; }",
        "NG1006",
        "Cannot combine multiple query decorators.",
        "@ViewChild('a') @ContentChild('b') q: any;",
        &[],
    );
    assert_error(
        "@Directive({ selector: '[d]' }) export class D { constructor(@Inject() a: string) {} }",
        "NG1002",
        "Unexpected number of arguments to @Inject().",
        "@Inject()",
        &[],
    );
    assert_error(
        "@Service() @Injectable() export class S {}",
        "NG1006",
        "Cannot apply more than one Angular decorator on an @Service class.",
        "@Injectable()",
        &[],
    );
    assert_error(
        "@Service() export class S { constructor(a: Object) {} }",
        "NG2028",
        "@Service class cannot use constructor dependency injection. Use the `inject` function \
         instead.",
        "S",
        &[],
    );
}

#[test]
fn initializer_api_errors_have_their_codes() {
    assert_error(
        "@Directive({ selector: '[d]' }) export class D { @Input() a = input(1); }",
        "NG1050",
        "Using @Input with a signal input is not allowed.",
        "@Input()",
        &[],
    );
    assert_error(
        "@Directive({ selector: '[d]', inputs: ['a'] }) export class D { a = input(1); }",
        "NG1051",
        "Input \"a\" is also declared as non-signal in @Directive.",
        "a = input(1);",
        &[],
    );
    assert_error(
        "@Directive({ selector: '[d]' }) export class D { a = output.required(); }",
        "NG1052",
        "Output does not support \".required()\".",
        "output.required()",
        &[],
    );
    assert_error(
        "@Directive({ selector: '[d]' }) export class D { private a = output(); }",
        "NG1053",
        "Cannot use \"output\" on a class member that is declared as private.\n\
         Update the class field to be either: public, public readonly, protected",
        "output()",
        &[],
    );
}

#[test]
fn directive_errors_have_their_codes() {
    assert_error(
        "@Directive({ selector: '' }) export class D {}",
        "NG2004",
        "Directive D has no selector, please add it!",
        "''",
        &[],
    );
    assert_error(
        "@Directive({ selector: '[d]' }) export class D { @Input('x') a = 1; @Input('x') b = 2; }",
        "NG1054",
        "Input 'x' is bound to both 'a' and 'b'.",
        "@Input('x') b = 2;",
        &[("@Input('x') a = 1;", "The first binding is declared here.")],
    );
    assert_error(
        "@Directive({ selector: '[d]' }) export class D { static ngAcceptInputType_a: any; \
         @Input({ transform: (v: string) => v }) a: any; }",
        "NG2020",
        "Class cannot have both a transform function on Input a and a static member called \
         ngAcceptInputType_a",
        "(v: string) => v",
        &[],
    );
    assert_error(
        "interface T {}\n@Directive({ selector: '[d]' }) export class D { \
         @Input({ transform: (v: T) => 1 }) a: any; }",
        "NG3001",
        "Symbol must be exported in order to be used as the type of an Input transform function",
        "T",
        &[("interface T {}", "The symbol is declared here.")],
    );
    assert_error(
        "@Directive({ selector: '[d]', host: { '[]': 'b' } }) export class D {}",
        "NG5001",
        "Property name is missing in binding",
        "{ '[]': 'b' }",
        &[],
    );
    assert_error(
        "@Directive({ selector: '[d]' }) export class D { @HostBinding('') x: any; }",
        "NG5001",
        "Property name is missing in binding",
        "@HostBinding('')",
        &[],
    );
}

#[test]
fn component_errors_have_their_codes() {
    // ngtsc reports every missing file, not only the first.
    let errors = errors_of(
        "@Component({ selector: 'a-a', templateUrl: './a.html', styleUrl: './a.css' }) export class C {}",
    );
    let errors: Vec<_> =
        errors.iter().map(|(code, message, _)| (code.as_str(), message.as_str())).collect();
    assert_eq!(
        errors,
        [
            ("NG2008", "Could not find template file './a.html'."),
            ("NG2008", "Could not find stylesheet file './a.css'."),
        ]
    );
    assert_error(
        "@Component({ selector: 'a-a', template: '', styleUrls: ['./a.css'] }) export class C {}",
        "NG2008",
        "Could not find stylesheet file './a.css'.",
        "'./a.css'",
        &[],
    );
    assert_error(
        "@Component({ selector: 'a-a', template: '<link rel=\"stylesheet\" href=\"./a.css\">' }) export class C {}",
        "NG2008",
        "Could not find stylesheet file './a.css' linked from the template.",
        "'<link rel=\"stylesheet\" href=\"./a.css\">'",
        &[],
    );
    assert_error(
        "@Component({ selector: 'a-a', template: '@defer {}', deferredImports: {} }) export class C {}",
        "NG11100",
        "@defer block must specify a 'name' parameter (e.g. '@defer (name blockName)') when \
         'deferredImports' is defined.",
        "{}",
        &[],
    );
    assert_error(
        "@Component({ selector: 'a-a', template: '@defer (name x) {}', deferredImports: {} }) export class C {}",
        "NG11101",
        "The 'name' parameter references block 'x' which is missing from \
         '@Component.deferredImports'.",
        "{}",
        &[],
    );
    assert_error(
        "@Component({ selector: 'a-a', template: '@defer (name x) {}' }) export class C {}",
        "NG11102",
        "The 'name' parameter can only be used when '@Component.deferredImports' is defined.",
        "@Component({ selector: 'a-a', template: '@defer (name x) {}' }) export class C {}",
        &[],
    );
}
