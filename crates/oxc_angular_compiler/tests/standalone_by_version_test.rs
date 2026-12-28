//! The `standalone` of a definition depends on the version of Angular: from 19 on, the runtime
//! takes a definition without it as standalone, and before as not. ngtsc writes only the other one.

use oxc_allocator::Allocator;
use oxc_angular_compiler::linker::{LinkOptions, link_with_options};
use oxc_angular_compiler::{AngularVersion, TransformOptions, transform_angular_file};

const V17: Option<AngularVersion> = Some(AngularVersion::new(17, 3, 12));
const V18: Option<AngularVersion> = Some(AngularVersion::new(18, 2, 14));
const V19: Option<AngularVersion> = Some(AngularVersion::new(19, 0, 0));

/// The `standalone` in the definition of each kind, in `code`.
#[track_caller]
fn flags(code: &str) -> [Option<&str>; 3] {
    ["defineComponent(", "defineDirective(", "definePipe("].map(|define| {
        let (_, definition) = code.split_once(define).unwrap_or_else(|| panic!("{code}"));
        let definition = &definition[..definition.find("})").expect("the end of the definition")];
        let (_, value) = definition.split_once("standalone:")?;
        value.split(',').next().map(str::trim)
    })
}

#[test]
fn full_compilation() {
    for (version, metadata, expected) in [
        (V17, "standalone: true,", Some("true")),
        (V18, "standalone: true,", Some("true")),
        (V18, "standalone: false,", None),
        (V18, "", None),
        (V19, "standalone: true,", None),
        (V19, "standalone: false,", Some("false")),
        (V19, "", None),
        (None, "standalone: true,", None),
        (None, "standalone: false,", Some("false")),
    ] {
        let source = format!(
            "import {{ Component, Directive, Pipe }} from '@angular/core';
@Component({{ {metadata} selector: 'c', template: '' }}) export class C {{}}
@Directive({{ {metadata} selector: '[d]' }}) export class D {{}}
@Pipe({{ {metadata} name: 'p' }}) export class P {{}}"
        );
        let options = TransformOptions { angular_version: version, ..TransformOptions::default() };
        let result =
            transform_angular_file(&Allocator::default(), "c.ts", &source, Some(&options), None);
        assert!(!result.has_errors(), "{:?}", result.diagnostics);
        assert_eq!(flags(&result.code), [expected; 3], "{version:?} {metadata}\n{}", result.code);
    }
}

/// A declaration without `isStandalone` is what the version it was compiled with takes it for.
#[test]
fn linker() {
    for (version, declared, metadata, expected) in [
        (V17, "17.0.0", "isStandalone: true,", Some("true")),
        (V18, "18.0.0", "isStandalone: true,", Some("true")),
        (V18, "18.0.0", "isStandalone: false,", None),
        (V18, "18.0.0", "", None),
        (V19, "18.0.0", "isStandalone: true,", None),
        (V19, "18.0.0", "", Some("false")),
        (V19, "19.0.0", "", None),
        (None, "19.0.0", "isStandalone: false,", Some("false")),
    ] {
        let declaration = |kind: &str, fields: &str| {
            format!(
                "i0.ɵɵngDeclare{kind}({{ minVersion: '14.0.0', version: '{declared}', ngImport: i0, type: X, {metadata} {fields} }});"
            )
        };
        let code = [
            "import * as i0 from '@angular/core';\nclass X {}".to_string(),
            declaration("Component", "selector: 'c', template: ''"),
            declaration("Directive", "selector: '[d]'"),
            declaration("Pipe", "name: 'p'"),
        ]
        .join("\n");
        let options = LinkOptions { angular_version: version, ..LinkOptions::default() };
        let result = link_with_options(&Allocator::default(), &code, "lib.mjs", &options);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert_eq!(flags(&result.code), [expected; 3], "{version:?} {metadata}\n{}", result.code);
    }
}
