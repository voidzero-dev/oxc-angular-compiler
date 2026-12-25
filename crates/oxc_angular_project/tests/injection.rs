//! What a constructor cannot inject by.

use crate::errors::errors;

/// Upstream has the declaration of an enum of another file, but no value for a `const enum`.
#[test]
fn a_const_enum_of_another_file_is_no_token() {
    let error = "a.ts: 2003 `b` No suitable injection token for parameter 'b' of class 'A'.";
    for (declared, expected) in [
        ("export enum X { A }", None),
        ("export const enum X { A }", Some(error)),
        ("enum Y { A }\nexport {Y as X};", None),
        ("const enum Y { A }\nexport {Y as X};", Some(error)),
        ("export type {X} from './c';", Some(error)),
    ] {
        let files = [
            (
                "a.ts",
                "import {X} from './b';\n@Directive({selector: 'a'}) export class A { constructor(b: X) {} }\n",
            ),
            ("b.ts", declared),
            ("c.ts", "export const enum X { A }\n"),
        ];
        assert_eq!(errors(&files), Vec::from_iter(expected), "{declared}");
    }
}
