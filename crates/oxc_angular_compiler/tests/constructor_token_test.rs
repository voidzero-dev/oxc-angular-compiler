//! The token of a constructor parameter, read like ngtsc's
//! `getConstructorDependencies` (`annotations/common/src/di.ts`) for every kind of
//! class: the argument of the last `@Inject(token)` or `@Attribute(name)` as
//! written, else the parameter's type. Every expected value is ngtsc 22.3.3's.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{CompilationMode, TransformOptions, transform_angular_file};

fn options(mode: CompilationMode) -> TransformOptions {
    TransformOptions { compilation_mode: mode, emit_class_metadata: false, ..Default::default() }
}

fn squeeze(code: &str) -> String {
    code.chars().filter(|c| !c.is_whitespace()).map(|c| if c == '\'' { '"' } else { c }).collect()
}

/// Every kind of class, with the function that injects its dependencies.
const KINDS: [(&str, &str); 5] = [
    ("@Component({selector: 'c', template: ''})", "i0.ɵɵdirectiveInject"),
    ("@Directive({selector: 'c'})", "i0.ɵɵdirectiveInject"),
    ("@Injectable()", "i0.ɵɵinject"),
    ("@Pipe({name: 'c'})", "i0.ɵɵdirectiveInject"),
    ("@NgModule({})", "i0.ɵɵinject"),
];

fn source(kind: &str, parameters: &str) -> String {
    format!(
        "import {{Attribute, Component, Directive, Inject, Injectable, NgModule, Optional, Pipe, forwardRef}} from '@angular/core';
import {{IMPORTED}} from './tokens';
const NM = 'nm';
const NS = {{a: 'x'}};
@Injectable() export class Svc {{}}
const enum Local {{ A = 1 }}
{kind} export class C {{ constructor({parameters}) {{}} }}
"
    )
}

/// The factory of class `C` in full mode, the `deps` of its partial declaration and
/// the constructor type in its `.d.ts`.
fn factory(kind: &str, parameters: &str) -> (String, String, String) {
    let source = source(kind, parameters);
    let allocator = Allocator::default();
    let between = |code: &str, start: &str, end: &str| {
        let code = squeeze(code);
        let from = code.find(start).unwrap_or_else(|| panic!("no `{start}` in:\n{code}"));
        let from = from + start.len();
        let to = code[from..].find(end).unwrap_or_else(|| panic!("no `{end}` in:\n{code}"));
        code[from..from + to].to_string()
    };
    let compile = |mode| {
        let result =
            transform_angular_file(&allocator, "c.ts", &source, Some(&options(mode)), None);
        assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
        result
    };
    let full = compile(CompilationMode::Full);
    let partial = compile(CompilationMode::Partial);
    let dts = partial.dts_declarations.iter().find(|d| d.class_name == "C").expect("a .d.ts");
    (
        between(&full.code, "functionC_Factory(__ngFactoryType__){", "}"),
        between(&partial.code, "type:C,deps:", ",target:"),
        between(&dts.members, "FactoryDeclaration<C,", ">;"),
    )
}

#[test]
fn an_attribute_name_can_be_any_expression() {
    for (kind, _) in KINDS {
        let (full, partial, dts) = factory(
            kind,
            "@Attribute(NM) a: string, @Attribute(`t`) b: string, @Attribute('l') c: string, \
             @Attribute('a' + 'b') d: string, @Attribute(NS.a) e: string, @Attribute(IMPORTED) f: string",
        );
        assert_eq!(
            full,
            "/*@ts-ignore*/returnnew(__ngFactoryType__||C)(i0.ɵɵinjectAttribute(NM),i0.ɵɵinjectAttribute(`t`),\
             i0.ɵɵinjectAttribute(\"l\"),i0.ɵɵinjectAttribute((\"a\"+\"b\")),\
             i0.ɵɵinjectAttribute(NS.a),i0.ɵɵinjectAttribute(IMPORTED));",
            "{kind}"
        );
        assert_eq!(
            partial,
            "[{token:NM,attribute:true},{token:`t`,attribute:true},{token:\"l\",attribute:true},\
             {token:(\"a\"+\"b\"),attribute:true},{token:NS.a,attribute:true},\
             {token:IMPORTED,attribute:true}]",
            "{kind}"
        );
        assert_eq!(
            dts,
            "[{attribute:unknown;},{attribute:\"t\";},{attribute:\"l\";},{attribute:unknown;},\
             {attribute:unknown;},{attribute:unknown;}]",
            "{kind}"
        );
    }
}

/// The last of the two names the token, and `@Attribute` keeps the parameter one.
#[test]
fn an_attribute_with_an_inject_is_an_attribute() {
    for (kind, _) in KINDS {
        let (full, partial, dts) = factory(
            kind,
            "@Attribute('x') @Inject(Svc) a: any, @Inject(Svc) @Attribute('x') b: any",
        );
        assert_eq!(
            full,
            "/*@ts-ignore*/returnnew(__ngFactoryType__||C)(i0.ɵɵinjectAttribute(Svc),i0.ɵɵinjectAttribute(\"x\"));",
            "{kind}"
        );
        assert_eq!(partial, "[{token:Svc,attribute:true},{token:\"x\",attribute:true}]", "{kind}");
        assert_eq!(dts, "[{attribute:\"x\";},{attribute:\"x\";}]", "{kind}");
    }
}

#[test]
fn an_optional_attribute_keeps_its_flag() {
    for (kind, _) in KINDS {
        let (full, partial, dts) = factory(kind, "@Optional() @Attribute('y') a: any");
        assert_eq!(
            full, "/*@ts-ignore*/returnnew(__ngFactoryType__||C)(i0.ɵɵinjectAttribute(\"y\"));",
            "{kind}"
        );
        assert_eq!(partial, "[{token:\"y\",attribute:true,optional:true}]", "{kind}");
        assert_eq!(dts, "[{attribute:\"y\";optional:true;}]", "{kind}");
    }
}

#[test]
fn an_injected_token_can_be_any_expression() {
    for (written, expected) in [
        ("forwardRef(() => Svc)", "forwardRef(()=>Svc)"),
        ("[Svc][0]", "[Svc][0]"),
        ("String('x')", "String(\"x\")"),
        ("5", "5"),
        ("'str'", "\"str\""),
        ("'str' as any", "\"str\""),
        ("Svc!", "Svc"),
        ("IMPORTED", "IMPORTED"),
        ("NS.a", "NS.a"),
        ("\"é\"", "\"é\""),
    ] {
        for (kind, inject) in KINDS {
            // The type is a class too: it must not be taken for the token.
            let (full, partial, _) = factory(kind, &format!("@Inject({written}) a: Svc"));
            let flags = if kind.starts_with("@Pipe") { ",16" } else { "" };
            assert_eq!(
                full,
                format!(
                    "/*@ts-ignore*/returnnew(__ngFactoryType__||C)({inject}({expected}{flags}));"
                ),
                "{kind}"
            );
            assert_eq!(partial, format!("[{{token:{expected}}}]"), "{kind}");
        }
    }
}

/// `typeToValue` takes a type reference only: one in parentheses is unsupported,
/// also as the non-null member of a union, and `(null)` is not dropped from it.
#[test]
fn a_type_in_parentheses_is_no_token() {
    for written in ["(Svc)", "(Svc | null)", "(Svc) | null", "Svc | (null)"] {
        let (full, partial, _) = factory("@Injectable()", &format!("a: {written}"));
        assert_eq!(full, "i0.ɵɵinvalidFactory();", "{written}");
        assert_eq!(partial, "\"invalid\"", "{written}");
    }
    let (full, partial, _) = factory("@Injectable()", "a: Svc | null");
    assert_eq!(full, "/*@ts-ignore*/returnnew(__ngFactoryType__||C)(i0.ɵɵinject(Svc));");
    assert_eq!(partial, "[{token:Svc}]");
}

/// A `const enum` has no value at runtime.
#[test]
fn a_const_enum_type_is_no_token() {
    let (full, partial, _) = factory("@Injectable()", "a: Local");
    assert_eq!(full, "i0.ɵɵinvalidFactory();");
    assert_eq!(partial, "\"invalid\"");
}
