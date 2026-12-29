//! The selectors Angular's `CssSelector.parse` throws for. ngtsc doesn't catch
//! the error (`@angular/compiler-cli` 22.3.3 ends with a stack trace), so it has
//! no code or position to compare: only the messages are Angular's.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, transform_angular_file};

/// Each error: its message and what it covers.
fn errors(source: &str) -> Vec<(String, String)> {
    let allocator = Allocator::default();
    let options = TransformOptions::default();
    let result = transform_angular_file(&allocator, "test.ts", source, Some(&options), None);
    let errors = result.diagnostics.iter().map(|d| {
        let label = &d.labels[0];
        let start = label.offset() as usize;
        (d.message.to_string(), source[start..start + label.len() as usize].to_string())
    });
    errors.collect()
}

const REJECTED: [(&str, &str); 6] = [
    ("a:not(x,y)", "Multiple selectors in :not are not supported"),
    ("b, a:not([x] , y)", "Multiple selectors in :not are not supported"),
    ("a:not(b:not(c))", "Nesting :not in a selector is not allowed"),
    (":not(:not(c), d)", "Nesting :not in a selector is not allowed"),
    (
        "[a$b]",
        "Error in attribute selector \"a$b\". Unescaped \"$\" is not supported. Please escape \
         with \"\\$\".",
    ),
    (
        "[$][a$b]",
        "Error in attribute selector \"$\". Unescaped \"$\" is not supported. Please escape with \
         \"\\$\".",
    ),
];

#[test]
fn rejects_the_selector_of_a_directive() {
    for (selector, message) in REJECTED {
        let expected = [(message.to_string(), format!("'{selector}'"))];
        let source = format!(
            "import {{ Directive }} from '@angular/core';
@Directive({{ selector: '{selector}' }}) export class A {{}}"
        );
        assert_eq!(errors(&source), expected);
        let source = format!(
            "import {{ Component }} from '@angular/core';
@Component({{ template: '', selector: '{selector}' }}) export class A {{}}"
        );
        assert_eq!(errors(&source), expected);
    }
}

#[test]
fn rejects_the_select_of_a_projection() {
    for (selector, message) in REJECTED {
        let source = format!(
            "import {{ Component }} from '@angular/core';
@Component({{ selector: 'a', template: '<ng-content select=\"{selector}\" />' }}) export class A {{}}"
        );
        assert_eq!(errors(&source), [(message.to_string(), format!("select=\"{selector}\""))]);
    }
}

/// `selectors` as ngtsc emits them.
#[test]
fn accepts_the_selectors_angular_reads() {
    for (selector, expected) in [
        ("a:not(b):not(c), d:not([e])", r#"[["a",5,"b",5,"c"],["d",3,"e",""]]"#),
        (r"[f\\$g], [h\\\\i]", r#"[["","f$g",""],["","hi",""]]"#),
        ("a$b, :not(z", r#"[["b"],["",5,"z"]]"#),
        ("a:not()", r#"[["a"]]"#),
    ] {
        let source = format!(
            "import {{ Directive }} from '@angular/core';
@Directive({{ selector: '{selector}' }}) export class A {{}}"
        );
        assert_eq!(errors(&source), []);
        let allocator = Allocator::default();
        let result = transform_angular_file(&allocator, "test.ts", &source, None, None);
        let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
        assert!(code.contains(&format!("selectors:{expected}")), "{selector}: {code}");
    }
}
