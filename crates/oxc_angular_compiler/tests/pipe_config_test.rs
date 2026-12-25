//! The `@Pipe({...})` config, read like ngtsc's `PipeDecoratorHandler`
//! (`annotations/src/pipe.ts`): `name`, `pure` and `standalone` are evaluated, the
//! last field of a name counts, a computed key is none, and parentheses and casts
//! around the config are looked through. Every expected value is ngtsc 22.3.3's.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{AngularVersion, TransformOptions, transform_angular_file};

const PRELUDE: &str = "import {Pipe} from '@angular/core'; import * as core from '@angular/core';
const N = 'local'; const PF = false; const O = {n: 'on', p: false};
class St { static readonly RN = 'rn'; }
const name = 'short', pure = false, standalone = false;
";

/// The compiled code of `decorator class A` after [`PRELUDE`], and the `.d.ts` members.
fn compile(decorator: &str, angular_version: Option<AngularVersion>) -> (String, String) {
    let allocator = Allocator::default();
    let source = format!("{PRELUDE}{decorator} export class A {{}}\n");
    let options =
        TransformOptions { angular_version, emit_class_metadata: false, ..Default::default() };
    let result = transform_angular_file(&allocator, "a.ts", &source, Some(&options), None);
    assert!(!result.has_errors(), "{decorator}: {:?}", result.diagnostics);
    let dts = result.dts_declarations.iter().map(|d| d.members.as_str()).collect();
    (result.code, dts)
}

fn check(decorator: &str, definition: &str, declaration: &str) {
    let (code, dts) = compile(decorator, None);
    let definition = format!("i0.ɵɵdefinePipe({{{definition}}})");
    assert!(code.contains(&definition), "{decorator}: expected {definition} in\n{code}");
    let stays = code.contains("@Pipe(") || code.contains("@core.Pipe(");
    assert!(!stays, "{decorator}: it stays in\n{code}");
    let declaration = format!("i0.ɵɵPipeDeclaration<A, {declaration}>");
    assert!(dts.contains(&declaration), "{decorator}: expected {declaration} in\n{dts}");
}

#[test]
fn the_fields_are_evaluated() {
    for (config, definition, declaration) in [
        ("{name: N}", r#"name:"local",type:A,pure:true"#, r#""local", true"#),
        ("{name: `t${N}`}", r#"name:"tlocal",type:A,pure:true"#, r#""tlocal", true"#),
        ("{name: 'a' + 'b'}", r#"name:"ab",type:A,pure:true"#, r#""ab", true"#),
        ("{name: PF ? 'x' : 'y'}", r#"name:"y",type:A,pure:true"#, r#""y", true"#),
        ("{name: St.RN}", r#"name:"rn",type:A,pure:true"#, r#""rn", true"#),
        ("{name: O.n, pure: O.p}", r#"name:"on",type:A,pure:false"#, r#""on", true"#),
        ("{name: 'h', pure: PF}", r#"name:"h",type:A,pure:false"#, r#""h", true"#),
        ("{name: 'j', pure: !true}", r#"name:"j",type:A,pure:false"#, r#""j", true"#),
        (
            "{name: 'k', standalone: PF}",
            r#"name:"k",type:A,pure:true,standalone:false"#,
            r#""k", false"#,
        ),
        (
            "{name, pure, standalone}",
            r#"name:"short",type:A,pure:false,standalone:false"#,
            r#""short", false"#,
        ),
        (
            "{name: 'm' as const, pure: false as boolean}",
            r#"name:"m",type:A,pure:false"#,
            r#""m", true"#,
        ),
        (
            "{name: ('n'), pure: (false), standalone: (false)}",
            r#"name:"n",type:A,pure:false,standalone:false"#,
            r#""n", false"#,
        ),
    ] {
        check(&format!("@Pipe({config})"), definition, declaration);
    }
}

#[test]
fn a_computed_key_is_no_field_and_the_last_duplicate_counts() {
    check("@Pipe({['name']: 's', name: 's2'})", r#"name:"s2",type:A,pure:true"#, r#""s2", true"#);
    check("@Pipe({name: 's2', ['name']: 's'})", r#"name:"s2",type:A,pure:true"#, r#""s2", true"#);
    check("@Pipe({name: 'u1', name: 'u2'})", r#"name:"u2",type:A,pure:true"#, r#""u2", true"#);
}

#[test]
fn the_config_is_read_through_parentheses_and_casts() {
    check("@Pipe(({name: 'v'}))", r#"name:"v",type:A,pure:true"#, r#""v", true"#);
    check("@Pipe({name: 'w'} as any)", r#"name:"w",type:A,pure:true"#, r#""w", true"#);
    check("@core.Pipe({name: 'z'})", r#"name:"z",type:A,pure:true"#, r#""z", true"#);
}

#[test]
fn a_pipe_without_metadata_compiles_from_20_1() {
    // Named after the class, with a `null` name in the `.d.ts`.
    for decorator in ["@Pipe()", "@Pipe(null!)"] {
        check(decorator, r#"name:"A",type:A,pure:true"#, "null, true");
        let (code, _) = compile(decorator, Some(AngularVersion::new(20, 1, 0)));
        assert!(code.contains("ɵɵdefinePipe"), "{decorator}:\n{code}");
    }
}

/// Checked with @angular/compiler-cli@19.0.0.
#[test]
fn a_pipe_needs_one_literal_argument_before_20_1() {
    let errors = |decorator: &str, version: &str| -> Vec<String> {
        let allocator = Allocator::default();
        let source = format!("{PRELUDE}{decorator} export class A {{}}\n");
        let options = TransformOptions {
            angular_version: AngularVersion::parse(version),
            ..Default::default()
        };
        let result = transform_angular_file(&allocator, "a.ts", &source, Some(&options), None);
        let errors = result.diagnostics.iter().map(|error| {
            let label = &error.labels[0];
            let at = &source[label.offset() as usize..][..label.len() as usize];
            format!("{} {at}", error.message)
        });
        errors.collect()
    };
    for version in ["19.0.0", "20.0.7"] {
        for decorator in ["@Pipe()", "@Pipe({name: 'x'}, 1)"] {
            let expected = format!("@Pipe must have exactly one argument {decorator}");
            assert_eq!(errors(decorator, version), [expected], "{version}");
        }
        assert_eq!(
            errors("@Pipe(null!)", version),
            [
                "@Pipe must have a literal argument. Find more at https://angular.dev/errors/NG1001 null!"
            ],
            "{version}"
        );
    }
    assert!(errors("@Pipe({name: 'x'}, 1)", "20.1.0-next.0").is_empty());
}
