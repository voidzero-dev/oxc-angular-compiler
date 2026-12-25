//! What the fields of a decorator are evaluated to.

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
