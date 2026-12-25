//! What the fields of a decorator are evaluated to.

use std::fmt::Write as _;

use crate::errors::errors;

/// `{ ...namespace }` has all exports of the file, whichever file imports the namespace.
#[test]
fn a_namespace_can_be_spread() {
    let error = "Directive D does not have an input with a public name of x.";
    for (import, value, other) in [
        ("import * as ns from './c';", "ns", ""),
        ("import {ns} from './b';", "ns", "export * as ns from './c';\n"),
        ("import {o} from './b';", "o", "import * as ns from './c';\nexport const o = {...ns};\n"),
    ] {
        let text = format!(
            "{import}\n@Directive({{}}) export class D {{}}\n\
             @Directive({{hostDirectives: [{{directive: D, ...{value}}}]}}) export class A {{}}\n"
        );
        let files = [("a.ts", &*text), ("b.ts", other), ("c.ts", "export const inputs = ['x'];\n")];
        assert_eq!(errors(&files), [format!("a.ts: 2017 `D` {error}")], "{text}");
    }
}

/// The metadata that a file decides alone reads them too.
#[test]
fn a_field_can_be_an_export_of_a_spread_namespace() {
    let mut wrong = String::new();
    for (class, expected) in [
        ("@Component({selector: O.text, template: ''}) export class A {}", None),
        ("@Component({selector: {...n}.text, template: ''}) export class A {}", None),
        ("@Component({selector: O.inner.text, template: ''}) export class A {}", None),
        ("@Component({selector: {...n.inner}.text, template: ''}) export class A {}", None),
        ("@Component({styles: O.list, template: ''}) export class A {}", None),
        ("@Component({host: {...n.inner}, template: ''}) export class A {}", None),
        ("@Directive({standalone: O.yes}) export class A {}", None),
        ("@Directive({inputs: [{name: 'p', ...n.input}]}) export class A { p = 1; }", None),
        ("@Directive({}) export class A { @Input({...n.input}) p = 1; }", None),
        (
            "@Component({selector: O.one, template: ''}) export class A {}",
            Some("1010 `O.one` selector must be a string"),
        ),
        (
            "@Component({selector: O.none, template: ''}) export class A {}",
            Some("1010 `O.none` selector must be a string"),
        ),
        (
            "@Pipe({name: O.one}) export class A {}",
            Some("1010 `O.one` @Pipe.name must be a string"),
        ),
        (
            "@Directive({inputs: [{...n}]}) export class A { p = 1; }",
            Some(
                "1010 `[{...n}]` Value at position 0 of @Directive.inputs array must have a \
                 \"name\" property",
            ),
        ),
        (
            "@Component({host: {...n}, template: ''}) export class A {}",
            Some(
                "1010 `{...n}` Decorator host metadata must be a string -> string object, but \
                 found unparseable value",
            ),
        ),
    ] {
        let text = format!("import * as n from './b';\nconst O: any = {{...n}};\n{class}\n");
        let files = [
            ("a.ts", &*text),
            (
                "b.ts",
                "export const text = 't-t', one = 1, yes = true, list = ['x'];\n\
                 export * as inner from './c';\nexport * as input from './d';\n",
            ),
            ("c.ts", "export const text = 'c-c';\n"),
            ("d.ts", "export const alias = 'a', required = true;\n"),
        ];
        let expected: Vec<_> = expected.iter().map(|error| format!("a.ts: {error}")).collect();
        let found = errors(&files);
        if found != expected {
            writeln!(wrong, "{class}\n    found    {found:?}\n    expected {expected:?}").unwrap();
        }
    }
    assert!(wrong.is_empty(), "{wrong}");
}

/// A list that has another one twice, and so on, is not known if it gets too large: the memory is
/// not enough for it. ngc takes all that it can get.
#[test]
fn the_size_of_a_value_has_a_bound() {
    let mut files = vec![("l0.ts".to_owned(), "export const l0 = [];\n".to_owned())];
    for level in 1..=30 {
        let before = level - 1;
        let text = format!(
            "import {{l{before}}} from './l{before}';\n\
             export const l{level}: any[] = [l{before}, l{before}];\n"
        );
        files.push((format!("l{level}.ts"), text));
    }
    for (level, is_known) in [(12, true), (30, false)] {
        let text = format!(
            "import {{l{level}}} from './l{level}';\n\
             @Component({{template: '', imports: l{level}}}) export class A {{}}\n"
        );
        let mut files = files.clone();
        files.push(("a.ts".to_owned(), text));
        let files: Vec<_> = files.iter().map(|(name, text)| (&**name, &**text)).collect();
        let found = errors(&files);
        assert_eq!(found.is_empty(), is_known, "{level}: {found:?}");
    }
}
