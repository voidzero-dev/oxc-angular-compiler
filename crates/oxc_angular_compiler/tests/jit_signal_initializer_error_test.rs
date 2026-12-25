//! What ngtsc's JIT transform (`initializer_api_transforms/`) does with the
//! arguments of `input()`, `output()`, ... Every expectation is what
//! compiler-cli 22.3.4's `angularJitApplicationTransform` does.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{AngularVersion, TransformOptions, transform_angular_file};

/// The output without white space, and `code: message @ source` of each diagnostic.
fn jit(source: &str, version: Option<AngularVersion>) -> (String, Vec<String>) {
    let allocator = Allocator::default();
    let options = TransformOptions { jit: true, angular_version: version, ..Default::default() };
    let result = transform_angular_file(&allocator, "a.ts", source, Some(&options), None);
    let errors = result
        .diagnostics
        .iter()
        .map(|d| {
            let label = d.labels.first().map_or("", |label| {
                let start = label.offset() as usize;
                &source[start..start + label.len() as usize]
            });
            format!("{}: {} @ {label}", d.code, d.message)
        })
        .collect();
    let code = result.code.chars().filter(|c| !c.is_whitespace()).collect();
    (code, errors)
}

fn directive(body: &str) -> String {
    format!(
        "import {{ Directive, Input, contentChildren, input, model, output, viewChild }} from '@angular/core';\n\
         const K = 'k', O = {{}};\n\
         @Directive({{ selector: '[a]' }}) export class A {{ {body} }}\n"
    )
}

/// A string literal and a template literal without expressions are read, the
/// last `alias` counts, and a computed key is no `alias`.
#[test]
fn reads_the_alias_like_ngtsc() {
    let (code, errors) = jit(
        &directive(
            "a = input(1, { alias: `x` }); b = output({ 'alias': `y` }); \
             c = model(1, { alias: 'o', alias: `z` }); d = input(1, { ['alias']: 'x' });",
        ),
        None,
    );
    assert_eq!(errors, Vec::<String>::new());
    for expected in [
        r#"a:[{type:i0.Input,args:[{isSignal:true,alias:"x",required:false}]}]"#,
        r#"b:[{type:i0.Output,args:["y"]}]"#,
        r#"c:[{type:i0.Input,args:[{isSignal:true,alias:"z",required:false}]},{type:i0.Output,args:["zChange"]}]"#,
        r#"d:[{type:i0.Input,args:[{isSignal:true,alias:"d",required:false}]}]"#,
    ] {
        assert!(code.contains(expected), "missing {expected}:\n{code}");
    }
}

/// Before v22.3.0-next.3 the decorator of an `input()` also has
/// `transform: undefined`, that of a `model()` never.
#[test]
fn writes_the_transform_of_older_versions() {
    let source = directive("a = input(1); b = model(1);");
    let (code, _) = jit(&source, Some(AngularVersion::new(22, 2, 0)));
    assert!(code.contains(r#"alias:"a",required:false,transform:undefined}"#), "{code}");
    assert!(code.contains(r#"alias:"b",required:false}"#), "{code}");
    let (code, _) = jit(&source, Some(AngularVersion::new(22, 3, 0)));
    assert!(code.contains(r#"alias:"a",required:false}"#), "{code}");
}

/// ngtsc looks through `as` and parentheses, not through `satisfies` or `!`.
/// NG8110 comes from its type check, which a JIT build doesn't run.
#[test]
fn leaves_other_initializers_alone_without_an_error() {
    let source = directive("a = input(1) satisfies any; b = input(1)!; c = (input(1) as any);")
        + "const outside = input(1);\n";
    let (code, errors) = jit(&source, None);
    assert_eq!(errors, Vec::<String>::new());
    assert!(code.contains("staticpropDecorators={c:["), "{code}");
}

/// Only named directives and components have inputs, outputs and queries.
#[test]
fn lowers_only_named_directives_and_components() {
    let source = "import { Directive, Injectable, NgModule, Pipe, input } from '@angular/core';
@Injectable() export class A { a = input(1); }
@Pipe({ name: 'p' }) export class P { a = input(1); }
@NgModule({}) export class M { a = input(1); }
@Directive({ selector: '[a]' }) export default class { a = input(1); }
";
    let (code, errors) = jit(source, None);
    assert_eq!(errors, Vec::<String>::new());
    assert!(!code.contains("propDecorators"), "{code}");
}

/// The transform throws for these.
#[test]
fn reports_the_errors_of_the_transform() {
    for (body, error) in [
        (
            "private a = input(1);",
            "NG1053: Cannot use \"input\" on a class member that is declared as private.\n\
             Update the class field to be either: public, public readonly, protected @ input(1)",
        ),
        (
            "#a = viewChild('x');",
            "NG1053: Cannot use \"viewChild\" on a class member that is declared as ES private.\n\
             Update the class field to be either: public, public readonly, protected, private \
             @ viewChild('x')",
        ),
        (
            "a = input(1, { alias: K });",
            "NG1010: Alias needs to be a string that is statically analyzable. @ K",
        ),
        (
            "a = model(1, O);",
            "NG1010: Argument needs to be an object literal that is statically analyzable. @ O",
        ),
        ("a = viewChild();", "NG1010: No locator specified. @ viewChild()"),
        ("a = viewChild('x', O);", "NG1010: Argument needs to be an object literal. @ O"),
        (
            "a = viewChild('x', { read: a.b.c });",
            "NG1011: Query \"read\" option expected a literal class reference. @ a.b.c",
        ),
        (
            "a = contentChildren('x', { descendants: K });",
            "NG1010: Expected \"descendants\" option to be a boolean literal. @ K",
        ),
        (
            "a = output.required();",
            "NG1052: Output does not support \".required()\". @ output.required()",
        ),
        // These are fine: a private query, `ns.X` to read, and a field that has
        // its own decorator.
        ("private a = viewChild('x', { read: (O.K as any), descendants: true });", ""),
        ("@Input() private a = input(1, O);", ""),
    ] {
        let (_, errors) = jit(&directive(body), None);
        assert_eq!(errors.join("\n"), error, "{body}");
        // `jit: true` in the decorator, in an AOT build.
        let allocator = Allocator::default();
        let source = directive(body).replace("'[a]'", "'[a]', jit: true");
        let result = transform_angular_file(&allocator, "a.ts", &source, None, None);
        assert_eq!(result.has_errors(), !error.is_empty(), "{body}: {:?}", result.diagnostics);
    }
}
