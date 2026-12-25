//! The `compileNonExportedClasses` compiler option. Upstream's cases are in `non-exported classes` of
//! `ngtsc/ngtsc_spec.ts`; what is kept and compiled here was compared with ngtsc 22.3.3.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{TransformOptions, transform_angular_file};

/// The code and the error messages for `compileNonExportedClasses: false`.
fn compile(source: &str) -> (String, Vec<String>) {
    let allocator = Allocator::default();
    let options =
        TransformOptions { compile_non_exported_classes: false, ..TransformOptions::default() };
    let result = transform_angular_file(&allocator, "/app.ts", source, Some(&options), None);
    let errors = result.diagnostics.iter().map(|error| error.message.to_string()).collect();
    (result.code, errors)
}

const CLASSES: &[(&str, &str)] = &[
    ("Component({selector: 'x', template: '', standalone: false})", "defineComponent("),
    ("Directive({selector: '[x]', standalone: false})", "defineDirective("),
    ("Pipe({name: 'x', standalone: false})", "definePipe("),
    ("NgModule({imports: [Other]})", "defineNgModule("),
    ("Injectable()", "defineInjectable("),
    ("Service()", "defineService("),
];

fn source(decorator: &str, class: &str) -> String {
    let name = decorator.split('(').next().unwrap();
    format!(
        "import {{ {name}, Optional }} from '@angular/core';\nimport {{ Other }} from './other';\n\
         @{decorator}\n{class}"
    )
}

#[test]
fn leaves_a_class_that_is_not_exported_as_written() {
    for (decorator, define) in CLASSES {
        for class in [
            "class X { constructor(@Optional() o: Other) {} }",
            "class X {}\nconst Y = X; export { Y };",
        ] {
            // A service takes no constructor parameters.
            let class = if decorator.starts_with("Service") { "class X {}" } else { class };
            let source = source(decorator, class);
            let (code, errors) = compile(&source);
            assert_eq!(errors, Vec::<String>::new(), "{source}");
            assert!(code.contains(&format!("@{decorator}\n{class}")), "{code}");
            assert!(!code.contains(define) && !code.contains("setClassMetadata"), "{code}");
            let name = decorator.split('(').next().unwrap();
            assert!(code.contains(&format!("import {{ {name}")), "{code}");
            assert_eq!(code.contains("import { Other }"), decorator.contains("Other"), "{code}");
        }
    }
}

#[test]
fn compiles_an_exported_class() {
    for (decorator, define) in CLASSES {
        for (class, is_exported) in [
            ("export class X {}", true),
            ("export default class X {}", true),
            ("class X {}\nexport { X };", true),
            ("class X {}\nexport { X as Y };", true),
            ("class X {}\nexport { type X };", true),
            ("class X {}\nexport default X;", true),
            ("class X {}\nexport { X } from './x';", false),
        ] {
            let source = if class.starts_with("export") {
                let name = decorator.split('(').next().unwrap();
                format!(
                    "import {{ {name} }} from '@angular/core';\nimport {{ Other }} from './other';\
                     \n@{decorator}\n{class}"
                )
            } else {
                source(decorator, class)
            };
            let (code, errors) = compile(&source);
            assert_eq!(errors, Vec::<String>::new(), "{source}");
            assert_eq!(code.contains(define), is_exported, "{code}");
        }
    }
    for (namespace, is_exported) in [
        ("export namespace A { @Injectable() export class X {} }", true),
        ("namespace A { @Injectable() export class X {} }", true),
        ("export namespace A { @Injectable() class X {} }", false),
        ("export function f() { @Injectable() class X {} return X; }", false),
        // The exported class has the same name.
        ("export function f() { @Injectable() class X {} return X; } export class X {}", false),
    ] {
        let (code, errors) =
            compile(&format!("import {{ Injectable }} from '@angular/core';\n{namespace}"));
        assert_eq!(errors, Vec::<String>::new(), "{namespace}");
        assert_eq!(code.contains("defineInjectable("), is_exported, "{code}");
        assert_eq!(code.contains("@Injectable() "), !is_exported, "{code}");
    }
}

/// ngtsc's handler of `@Injectable` doesn't know that the class is standalone.
#[test]
fn compiles_a_standalone_class_without_its_injectable() {
    for (decorator, define) in [
        ("@Component({selector: 'x', template: ''})", "defineComponent("),
        ("@Directive({selector: '[x]'})", "defineDirective("),
        ("@Pipe({name: 'x'})", "definePipe("),
    ] {
        let (code, errors) = compile(&format!(
            "import {{ Component, Directive, Injectable, Pipe }} from '@angular/core';\n\
             @Injectable()\n{decorator}\nclass X {{}}"
        ));
        assert_eq!(errors, Vec::<String>::new());
        assert!(code.contains(define), "{code}");
        assert!(code.contains("@Injectable()") && !code.contains("defineInjectable("), "{code}");
        assert!(!code.contains(decorator), "{code}");
        assert!(code.lines().next().unwrap().contains("Injectable"), "{code}");
    }
}

/// The class is analyzed all the same. What ngtsc only checks once every class is analyzed (here a
/// provider that is not `@Injectable`) isn't reported.
#[test]
fn reports_what_ngtsc_finds_in_the_analysis() {
    for (decorator, expected) in [
        ("@NgModule({declarations: [1]})", 1),
        ("@NgModule({providers: [Plain]})", 0),
        ("@Directive({standalone: false, providers: [Plain]})", 0),
        ("@Directive({standalone: false, selector: 1})", 1),
        ("@Injectable(1)", 1),
    ] {
        for (export, more) in [("", 0), ("export ", i32::from(decorator.contains("Plain")))] {
            let (_, errors) = compile(&format!(
                "import {{ Directive, Injectable, NgModule }} from '@angular/core';\n\
                 class Plain {{ constructor(a: string) {{}} }}\n{decorator}\n{export}class X {{}}"
            ));
            assert_eq!(errors.len() as i32, expected + more, "{decorator}: {errors:?}");
        }
    }
}
