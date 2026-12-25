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
