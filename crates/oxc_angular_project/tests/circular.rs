//! Values that need themselves. The evaluator of upstream runs out of stack for them, and says
//! nothing else about the project. Here the class has that error, and the others are checked.
//!
//! What upstream does with each case was looked up with ngc 22.3.4, and `// @ts-nocheck` at the
//! start of each file: TypeScript finds most of these circles itself.

use std::fmt::Write as _;

use oxc_angular_project::options::Options;

use crate::errors::{errors, errors_with};

/// The errors of a file.
fn errors_of(text: &str) -> Vec<String> {
    errors(&[("a.ts", text)])
}

/// The error for a value that needs itself, where `text` is.
fn circle(file: &str, text: &str) -> String {
    format!("{file}: 500 `{text}` RangeError: Maximum call stack size exceeded")
}

/// Fails with all that was found and not expected.
#[derive(Default)]
struct Wrong(String);

impl Wrong {
    fn compare(&mut self, what: &str, found: &[String], expected: &[String]) {
        if found != expected {
            writeln!(self.0, "{what}\n    found    {found:?}\n    expected {expected:?}").unwrap();
        }
    }
}

impl Drop for Wrong {
    fn drop(&mut self) {
        assert!(self.0.is_empty(), "{}", self.0);
    }
}

/// What needs itself is `V`, and the error is at what is in guillemets.
const DECORATORS: [&str; 44] = [
    "Component({selector: «V», template: ''})",
    "Component({exportAs: «V», template: ''})",
    "Component({template: «V»})",
    "Component({templateUrl: «V»})",
    "Component({template: '', styles: «V»})",
    "Component({template: '', styleUrl: «V»})",
    "Component({template: '', styleUrls: «V»})",
    "Component({template: '', preserveWhitespaces: «V»})",
    "Component({template: '', imports: «V»})",
    "Component({template: '', imports: «[V]»})",
    "Component({template: '', deferredImports: «V»})",
    "Component({template: '', schemas: «V»})",
    "Component({template: '', providers: «V»})",
    "Component({template: '', viewProviders: «V»})",
    "Component({template: '', changeDetection: «V»})",
    "Component({template: '', encapsulation: «V»})",
    "Component({template: '', animations: «V»})",
    "Component({template: '', interpolation: «V»})",
    "Directive({selector: «V»})",
    "Directive({standalone: «V»})",
    "Directive({inputs: «V»})",
    "Directive({inputs: «[V]»})",
    "Directive({outputs: «V»})",
    "Directive({host: «V»})",
    "Directive({host: «{a: V}»})",
    "Directive({hostDirectives: «V»})",
    "Directive({hostDirectives: [«{directive: V}»]})",
    "Directive({hostDirectives: [«{directive: B, inputs: V}»]})",
    "Directive({providers: «V»})",
    "Directive({exportAs: «V»})",
    "Pipe({name: «V»})",
    "Pipe({name: 'p', pure: «V»})",
    "Pipe({name: 'p', standalone: «V»})",
    "NgModule({declarations: «V»})",
    "NgModule({declarations: «[V]»})",
    "NgModule({imports: «V»})",
    "NgModule({imports: «[V]»})",
    "NgModule({exports: «V»})",
    "NgModule({exports: «[V]»})",
    "NgModule({bootstrap: «V»})",
    "NgModule({bootstrap: «[V]»})",
    "NgModule({providers: «V»})",
    "NgModule({providers: «[V]»})",
    "NgModule({schemas: «V»})",
];

/// Decorators that upstream has another error for, or none, as it does not evaluate the value.
const NOT_EVALUATED: [(&str, Option<&str>); 9] = [
    ("Component({template: '', signals: V})", None),
    ("Component({template: '', jit: V})", None),
    ("Component({template: '', moduleId: V})", None),
    ("NgModule({id: V})", None),
    ("Injectable({providedIn: V})", None),
    ("Component(«V»)", Some("1001: @Component argument must be an object literal")),
    (
        "Directive({queries: «V»})",
        Some("1010: Decorator queries metadata must be an object literal"),
    ),
    (
        "Directive({queries: «{a: V}»})",
        Some("1010: Decorator query metadata must be an instance of a query type"),
    ),
    (
        "Injectable({providedIn: 'root', useFactory: () => 1, deps: «V»})",
        Some("1011: @Injectable deps metadata must be an inline array"),
    ),
];

const MEMBERS: [&str; 11] = [
    "@Input(«V») a: any;",
    "@Input(«{alias: V}») a: any;",
    "@Input(«{required: V}») a: any;",
    "@Input(«{transform: V}») a: any;",
    "@Output(«V») a: any;",
    "@ViewChild(«V») a: any;",
    "@ViewChild('a', {static: «V»}) a: any;",
    "@HostBinding(«V») a: any;",
    "@HostListener(«V») a() {}",
    "@HostListener('a', «V») a() {}",
    "@HostListener('a', «[V]») a() {}",
];

const MEMBERS_NOT_EVALUATED: [(&str, Option<&str>); 10] = [
    ("@ViewChild('a', {read: V}) a: any;", None),
    ("a = viewChild(V);", None),
    ("a = viewChild('a', {read: V});", None),
    ("constructor(@Inject(V) a: any) {}", None),
    ("constructor(@Attribute(V) a: any) {}", None),
    ("a = input(1, «V»);", Some(NO_OPTIONS)),
    ("a = output(«V»);", Some(NO_OPTIONS)),
    ("a = input(1, {alias: «V»});", Some(NO_ALIAS)),
    ("a = input.required({alias: «V»});", Some(NO_ALIAS)),
    ("a = model(1, {alias: «V»});", Some(NO_ALIAS)),
];
const NO_OPTIONS: &str =
    "1010: Argument needs to be an object literal that is statically analyzable.";
const NO_ALIAS: &str = "1010: Alias needs to be a string that is statically analyzable.";

/// A text without the guillemets, and what is between them.
fn marked(text: &str) -> (String, &str) {
    let place = text.split(['«', '»']).nth(1).unwrap_or_default();
    (text.replace(['«', '»'], ""), place)
}

/// The errors of a case that is not evaluated.
fn not_evaluated(place: &str, error: Option<&str>) -> Vec<String> {
    let error = error.map(|error| error.split_once(": ").expect("it has a code"));
    error.map(|(code, message)| format!("a.ts: {code} `{place}` {message}")).into_iter().collect()
}

#[test]
fn a_field_that_needs_itself_is_the_only_error_of_its_class() {
    let mut wrong = Wrong::default();
    // It has an error of its own.
    let other = "@Pipe({name: 'b', pure: 1}) export class B {}";
    let other_error = "a.ts: 1010 `1` @Pipe.pure must be a boolean".to_owned();
    let cases = DECORATORS.iter().map(|text| (text, None));
    for (text, error) in cases.chain(NOT_EVALUATED.iter().map(|(text, error)| (text, Some(error))))
    {
        let (decorator, place) = marked(text);
        let class = format!("const V: any = [...V];\n@{decorator} export class A {{}}\n{other}\n");
        let mut expected = match error {
            None => vec![circle("a.ts", place)],
            Some(error) => not_evaluated(place, *error),
        };
        expected.push(other_error.clone());
        wrong.compare(text, &errors_of(&class), &expected);
    }
}

#[test]
fn a_member_that_needs_itself_is_the_only_error_of_its_class() {
    let mut wrong = Wrong::default();
    let cases = MEMBERS.iter().map(|text| (text, None));
    let others = MEMBERS_NOT_EVALUATED.iter().map(|(text, error)| (text, Some(error)));
    for (text, error) in cases.chain(others) {
        let (member, place) = marked(text);
        let class = format!(
            "const V: any = [...V];\n@Directive({{selector: 'a'}}) export class A {{\n  {member}\n}}\n"
        );
        let expected = match error {
            None => vec![circle("a.ts", place)],
            Some(error) => not_evaluated(place, *error),
        };
        wrong.compare(text, &errors_of(&class), &expected);
    }
}

const FIELDS: [&str; 3] = ["imports: «[V]»", "selector: «V»", "providers: «[V]»"];

/// The texts of a component for each of [`FIELDS`], and where the error is.
fn components<'t>(value: &'t str) -> impl Iterator<Item = (String, String)> + 't {
    FIELDS.iter().map(move |field| {
        let (field, place) = marked(field);
        let class = format!("@Component({{{field}, template: ''}}) export class A {{}}\n");
        (class.replace('V', value), place.replace('V', value))
    })
}

#[test]
fn a_value_can_need_itself_in_many_ways() {
    let mut wrong = Wrong::default();
    for (declarations, value) in [
        ("const V: any = V;", "V"),
        ("const V: any = [D, ...V];", "V"),
        ("const V: any = [V];", "V"),
        ("const V: any = V || [D];", "V"),
        ("const V: any = true ? V : [D];", "V"),
        ("const V: any = V + W;\nconst W: any = 1;", "V"),
        ("const V: any = `${V}`;", "V"),
        ("const V: any = !V;", "V"),
        ("const V: any = V[0];", "V"),
        ("const V: any = V.a.b;", "V"),
        ("const V: any = {a: V.a};", "V.a"),
        ("const V: any = {...V};", "V.a"),
        ("const V: any = {[V]: 1};", "V.a"),
        ("const V: any = V.concat([D]);", "V"),
        ("const V: any = [...W];\nconst W: any = [...V];", "V"),
        ("const {a: V}: any = {a: V};", "V"),
        ("const [V]: any = [V];", "V"),
        ("function f(): any { return f(); }", "f()"),
        ("function f(a: any): any { return f([a]); }", "f(1)"),
        ("function f(): any { return [...g()]; }\nfunction g(): any { return f(); }", "f()"),
        ("class K { static a: any = K.a; }", "K.a"),
        ("class K { static a: any = [...L.b]; }\nclass L { static b: any = K.a; }", "K.a"),
        ("class K { static a(): any { return K.a(); } }", "K.a()"),
        ("enum E { A = E.A as any }", "E.A"),
        ("enum E { A = F.A as any }\nenum F { A = E.A as any }", "E.A"),
        ("enum E { A = V }\nconst V: any = E.A;", "V"),
        ("declare const V: typeof V;", "V"),
        ("declare const V: [typeof V];", "V"),
    ] {
        for (class, place) in components(value) {
            let file = format!("@Directive() export class D {{}}\n{declarations}\n{class}");
            wrong.compare(&file, &errors_of(&file), &[circle("a.ts", &place)]);
        }
    }
}

/// What upstream has no value for needs nothing, and `forwardRef` is only known in lists of classes.
#[test]
fn an_unknown_value_does_not_need_itself() {
    let mut wrong = Wrong::default();
    let selector = "selector must be a string";
    let imports = "'imports' must be an array of components, directives, pipes, or NgModules.";
    for (declarations, value, is_circle) in [
        ("const f = (): any => f();", "f()", false),
        ("namespace N { export const a: any = N.a; }", "N.a", false),
        ("type T = T;\ndeclare const V: T;", "V", false),
        ("const V: any = V ?? 1;", "V", false),
        ("const V: any = forwardRef(() => V);", "V", true),
        ("const V: any = [forwardRef(() => V)];", "V", true),
    ] {
        let expected = [
            Some(if is_circle {
                circle("a.ts", &format!("[{value}]"))
            } else {
                format!("a.ts: 1010 `{value}` {imports}")
            }),
            Some(format!("a.ts: 1010 `{value}` {selector}")),
            None,
        ];
        for ((class, _), expected) in components(value).zip(expected) {
            let file = format!("{declarations}\n{class}");
            wrong.compare(&file, &errors_of(&file), expected.as_slice());
        }
    }
}

#[test]
fn a_value_can_need_itself_through_other_files() {
    let mut wrong = Wrong::default();
    // The first file has the component.
    let cases: [(&str, &str, &[(&str, &str)]); 19] = [
        (
            "import {V} from './b';\nexport const W: any = [...V];",
            "V",
            &[("b.ts", "import {W} from './a';\nexport const V: any = [...W];")],
        ),
        (
            "import {V} from './b';",
            "V",
            &[("b.ts", "import {V as W} from './b';\nexport const V: any = [...W];")],
        ),
        (
            "import {V} from './b';",
            "V",
            &[
                ("b.ts", "import {W} from './c';\nexport const V: any = W;"),
                ("c.ts", "import {V} from './b';\nexport const W: any = V;"),
            ],
        ),
        (
            "import {K} from './b';",
            "K.a",
            &[
                ("b.ts", "import {L} from './c';\nexport class K { static a: any = [...L.b]; }"),
                ("c.ts", "import {K} from './b';\nexport class L { static b: any = K.a; }"),
            ],
        ),
        (
            "import {f} from './b';",
            "f()",
            &[
                ("b.ts", "import {g} from './c';\nexport function f(): any { return g(); }"),
                ("c.ts", "import {f} from './b';\nexport function g(): any { return [...f()]; }"),
            ],
        ),
        ("import {f} from './b';", "f()", &[("b.ts", "export function f(): any { return f(); }")]),
        // The values in each other are more than the calls.
        (
            "import {f} from './b';",
            "f(1)",
            &[
                (
                    "b.ts",
                    "import {g} from './c';\n\
                     export function f(n: any): any { return n ? {a: [[[g([n])]]]} : 1; }",
                ),
                (
                    "c.ts",
                    "import {f} from './b';\n\
                     export function g(n: any): any { return n ? {a: [[[f([n])]]]} : 1; }",
                ),
            ],
        ),
        // All of an object is evaluated.
        (
            "import {C} from './b';",
            "C.b",
            &[
                ("b.ts", "import {D} from './c';\nexport const C: any = {a: D.x, b: []};"),
                ("c.ts", "import {C} from './b';\nexport const D: any = {x: C.b};"),
            ],
        ),
        ("import V from './b';", "V", &[("b.ts", "import V from './b';\nexport default [...V];")]),
        (
            "import * as n from './b';",
            "n.V",
            &[("b.ts", "import * as n from './b';\nexport const V: any = [...n.V];")],
        ),
        (
            "import {V} from './b';",
            "V",
            &[("b.ts", "import * as n from './b';\nexport const V: any = {...n};")],
        ),
        (
            "import {E} from './b';",
            "E.A",
            &[
                ("b.ts", "import {G} from './c';\nexport enum E { A = G.A as any }"),
                ("c.ts", "import {E} from './b';\nexport enum G { A = E.A as any }"),
            ],
        ),
        (
            "import {V} from './b';",
            "V",
            &[
                ("b.ts", "export {V} from './c';"),
                ("c.ts", "import {V as W} from './b';\nexport const V: any = [...W];"),
            ],
        ),
        (
            "import {V} from './b';",
            "V",
            &[("b.d.ts", "export declare const V: typeof import('./b').V;")],
        ),
        (
            "import {V as W} from './b';\nexport const V: any = [1, ...W];",
            "V",
            &[("b.ts", "import {V as W} from './a';\nexport const V: any = [...W, 1];")],
        ),
        (
            "import {V} from './b';",
            "{useValue: V + 1}",
            &[("b.ts", "import {V as W} from './b';\nexport const V: any = [...W];")],
        ),
        (
            "import * as n from './b';",
            "{...n}",
            &[("b.ts", "import * as n from './b';\nexport const V: any = {...n};")],
        ),
        (
            "import {V as W} from './b';\nexport const V: any = [...W, 1];",
            "V",
            &[
                ("b.ts", "import {V as W} from './c';\nexport const V: any = [...W, 1];"),
                ("c.ts", "import {V as W} from './a';\nexport const V: any = [...W, 1];"),
            ],
        ),
        // Both have no value until the other one is known.
        (
            "import {V} from './b';",
            "V",
            &[
                ("b.ts", "import {W} from './c';\nexport const V: any = W ? [W] : 1;"),
                ("c.ts", "import {V} from './b';\nexport const W: any = !V;"),
            ],
        ),
    ];
    for (declarations, value, others) in cases {
        for (class, place) in components(value) {
            let first = format!("{declarations}\n{class}");
            let files: Vec<_> =
                [("a.ts", first.as_str())].into_iter().chain(others.iter().copied()).collect();
            wrong.compare(&format!("{files:#?}"), &errors(&files), &[circle("a.ts", &place)]);
        }
    }
}

/// Only what upstream reads of a base class is evaluated: that of a directive, and what a class
/// inherits its constructor from.
#[test]
fn a_base_class_can_need_itself() {
    let mut wrong = Wrong::default();
    let with_constructor = "constructor() { super(); }";
    for (classes, place) in [
        ("@Directive({}) export class «A» extends V {}", "A"),
        ("@Directive({}) export class «A» extends V { CONSTRUCTOR }", "A"),
        ("@Directive({}) export class «A» extends V(1) {}", "A"),
        ("@Directive({}) export class «A» extends [V][0](1) {}", "A"),
        ("@Directive({}) export class «A» extends [1, ...V](1) {}", "A"),
        ("@Injectable() export class «A» extends V {}", "A"),
        ("@Injectable() export class A extends V { CONSTRUCTOR }", ""),
        ("@Injectable({providedIn: 'root', useValue: 1}) export class A extends V {}", ""),
        ("@Service() export class «A» extends V {}", "A"),
        ("@Service() export class A extends V { CONSTRUCTOR }", ""),
        ("@Pipe({name: 'a'}) export class A extends V {}", ""),
        ("@NgModule() export class A extends V {}", ""),
        ("export class A extends V {}", ""),
        ("export class «B» extends V {}\n@Directive({}) export class A extends B {}", "B"),
        ("export class «B» extends V {}\n@Injectable() export class A extends B {}", "B"),
        (
            "export class B extends V { CONSTRUCTOR }\n@Directive({}) export class A extends B {}",
            "",
        ),
        (
            "export class B extends V {}\n@Directive({}) export class A extends B { CONSTRUCTOR }",
            "",
        ),
    ] {
        let (classes, _) = marked(classes);
        let classes = classes.replace("CONSTRUCTOR", with_constructor);
        let expected = (!place.is_empty()).then(|| circle("a.ts", place));
        let file = format!("const V: any = [...V];\n{classes}\n");
        wrong.compare(&file, &errors_of(&file), expected.as_slice());
        // Or it is the value of another file.
        let first = format!("import {{V}} from './b';\n{classes}\n");
        let other = "import {V as W} from './b';\nexport const V: any = [...W];\n";
        let found = errors(&[("a.ts", &first), ("b.ts", other)]);
        wrong.compare(&first, &found, expected.as_slice());
    }
}

/// Upstream's evaluator does not run out of stack for them, apart from the sum.
#[test]
fn a_deep_value_does_not_need_itself() {
    let mut wrong = Wrong::default();
    let nested = |open: &str, inner: &str, close: &str| {
        format!("const V: any = {}{inner}{};\n", open.repeat(180), close.repeat(180))
    };
    // Each has the value of the next one.
    let chain = |link: &str, last: &str, value: &str| {
        let links = (0..80).map(|index: u32| {
            let next = (index + 1).to_string();
            link.replace("THIS", &index.to_string()).replace("NEXT", &next) + "\n"
        });
        let links: String = links.collect();
        format!("{links}{}\nconst V = {value};\n", last.replace("THIS", "80"))
    };
    let imports = "@Component({imports: V, template: ''}) export class A {}\n";
    let selector = "@Component({selector: V, template: ''}) export class A {}\n";
    for file in [
        nested("[", "D", "]") + imports,
        nested("(", "[D]", ")") + imports,
        nested("true ? ", "'a'", " : 1") + selector,
        chain("const LTHIS: any = [...LNEXT];", "const LTHIS: any = [D];", "L0") + imports,
        chain(
            "function fTHIS(): any { return [...fNEXT()]; }",
            "function fTHIS(): any { return [D]; }",
            "f0()",
        ) + imports,
        chain(
            "class KTHIS { static a: any = [...KNEXT.a]; }",
            "class KTHIS { static a: any = [D]; }",
            "K0.a",
        ) + imports,
        format!("const V = {}'a';\n{selector}", "'' + ".repeat(3000)),
    ] {
        let found = errors_of(&format!("@Directive() export class D {{}}\n{file}"));
        wrong.compare(&file[..60], &found, &[]);
    }
}

/// `HostDirectivesResolver` does not end for a directive that is its own host directive. The type
/// check of a component asks for those that its template can use; with `typeCheckHostBindings`,
/// which is on since version 21, that of each directive asks for its own.
#[test]
fn a_directive_can_be_its_own_host_directive() {
    let mut wrong = Wrong::default();
    let own =
        "@Directive({selector: '[a]', hostDirectives: [forwardRef(() => A)]}) export class A {}";
    let text = "[forwardRef(() => A)]";
    let is_component = "a.ts: 2015 `C` Host directive C cannot be a component";
    for (classes, of_directives, of_components) in [
        (own.to_owned(), vec![text], vec![]),
        (
            format!("{own}\n@Component({{template: '', imports: [A]}}) export class C {{}}"),
            vec![text],
            vec!["C"],
        ),
        (
            format!(
                "{own}\n@NgModule({{imports: [A], exports: [A]}}) export class M {{}}\n\
                     @Component({{template: '', imports: [M]}}) export class C {{}}"
            ),
            vec![text],
            vec!["C"],
        ),
        (
            "@Directive({hostDirectives: [forwardRef(() => B)]}) export class A {}\n\
             @Directive({hostDirectives: [A]}) export class B {}"
                .into(),
            vec!["[forwardRef(() => B)]", "[A]"],
            vec![],
        ),
        // It inherits them.
        (
            "@Directive({hostDirectives: [forwardRef(() => B)]}) export class A {}\n\
             @Directive({}) export class B extends A {}"
                .into(),
            vec!["[forwardRef(() => B)]", "B"],
            vec![],
        ),
        (
            format!("{own}\n@Component({{template: '', hostDirectives: [A]}}) export class C {{}}"),
            vec![text, "[A]"],
            vec!["[A]"],
        ),
        // Twice is not in itself.
        (
            "@Directive({}) export class A {}\n\
             @Directive({hostDirectives: [A]}) export class B {}\n\
             @Directive({hostDirectives: [A, B]}) export class C {}"
                .into(),
            vec![],
            vec![],
        ),
    ] {
        for (checks_host_bindings, places) in [(true, of_directives), (false, of_components)] {
            let options = Options { checks_host_bindings, ..Options::default() };
            let found = errors_with(&options, &[("a.ts", &classes)]);
            let expected: Vec<_> = places.iter().map(|place| circle("a.ts", place)).collect();
            wrong.compare(&classes, &found, &expected);
        }
    }
    let class =
        "@Component({template: '', hostDirectives: [forwardRef(() => C)]}) export class C {}";
    wrong.compare(class, &errors_of(class), &[is_component.to_owned()]);
}
