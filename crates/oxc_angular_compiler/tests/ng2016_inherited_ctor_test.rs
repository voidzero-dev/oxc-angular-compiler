//! `strictInjectionParameters`: NG2016 for an inherited constructor.
//!
//! With the option on, ngtsc's `checkInheritanceOfInjectable`
//! (annotations/common/src/diagnostics.ts) reports a concrete class with no
//! constructor of its own whose decorated base has a constructor parameter
//! with no DI token. The component, directive and injectable handlers check;
//! the pipe and NgModule handlers do not. Off (ngtsc's default), nothing.
//!
//! Every expectation was checked against @angular/compiler-cli 22.3.0
//! (`NgtscProgram` with `strictInjectionParameters: true`, structural and
//! semantic diagnostics, full and partial mode). The same check is in 19.2.15,
//! 20.3.15 and 21.2.27.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{CompilationMode, TransformOptions, transform_angular_file};

const PRELUDE: &str = "\
import {Component, Directive, Pipe, NgModule, Injectable, Inject, Service} from '@angular/core';
";

const ABS_BASE: &str =
    "@Injectable() export abstract class AbsBase { constructor(x: string) {} }\n";

/// `(kind, class, base)` of each NG2016, in order, with ` (NG2006)` after the
/// kind for a base without a decorator, and the other messages.
fn ng2016(body: &str, options: &TransformOptions) -> (Vec<(String, String, String)>, Vec<String>) {
    let source = format!("{PRELUDE}{body}");
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "test.ts", &source, Some(options), None);
    let mut found = Vec::new();
    let mut other = Vec::new();
    for d in &result.diagnostics {
        let message = d.message.to_string();
        let Some(rest) = message.strip_prefix("The ") else {
            other.push(message);
            continue;
        };
        let Some((head, tail)) = rest.split_once(" inherits its constructor from ") else {
            other.push(message);
            continue;
        };
        let (kind, class) = head.split_once(' ').unwrap();
        let base = tail.split_once(',').unwrap().0;
        // The label is the class name.
        let label = &d.labels.as_slice()[0];
        let start = label.offset() as usize;
        assert_eq!(&source[start..start + label.len() as usize], class);
        let note = if d.code.to_string() == "NG2006" { " (NG2006)" } else { "" };
        found.push((format!("{kind}{note}"), class.to_string(), base.to_string()));
    }
    (found, other)
}

fn strict() -> TransformOptions {
    TransformOptions { strict_injection_parameters: true, ..Default::default() }
}

fn triples(list: &[(&str, &str, &str)]) -> Vec<(String, String, String)> {
    list.iter().map(|(k, c, b)| (k.to_string(), c.to_string(), b.to_string())).collect()
}

/// The shapes from the review: an abstract `@Injectable` base, a
/// `useFactory` base and a selectorless `@Directive` base. Not a pipe or an
/// abstract class (22.3.0, full and partial).
const REVIEW: &str = "\
@Injectable({providedIn: 'root', useFactory: () => new FBase('a')})
export class FBase { constructor(x: string) {} }
@Injectable() export class I1 extends AbsBase {}
@Injectable({providedIn: 'root'}) export class I2 extends FBase {}
@Directive() export class DirBase { constructor(x: string) {} }
@Component({selector: 'c1', template: ''}) export class C1 extends DirBase {}
@Directive({selector: '[d1]'}) export class D1 extends AbsBase {}
@Pipe({name: 'p1'}) export class P1 extends AbsBase { transform() {} }
@Injectable() export abstract class I3 extends AbsBase {}
";

#[test]
fn review_shapes() {
    let body = format!("{ABS_BASE}{REVIEW}");
    let expected = triples(&[
        ("injectable", "I1", "AbsBase"),
        ("injectable", "I2", "FBase"),
        ("component", "C1", "DirBase"),
        ("directive", "D1", "AbsBase"),
    ]);
    let (found, other) = ng2016(&body, &strict());
    assert_eq!(found, expected);
    assert!(other.is_empty(), "{other:?}");
    let partial = TransformOptions { compilation_mode: CompilationMode::Partial, ..strict() };
    assert_eq!(ng2016(&body, &partial).0, expected);
}

/// The whole message, as ngtsc words it (22.3.0).
#[test]
fn message() {
    let source = format!("{PRELUDE}{ABS_BASE}@Injectable() export class I1 extends AbsBase {{}}\n");
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "test.ts", &source, Some(&strict()), None);
    let messages: Vec<_> = result.diagnostics.iter().map(|d| d.message.to_string()).collect();
    assert_eq!(
        messages,
        ["The injectable I1 inherits its constructor from AbsBase, but the latter has a \
          constructor parameter that is not compatible with dependency injection. Either add \
          an explicit constructor to I1 or change AbsBase's constructor to use parameters that \
          are valid for DI."]
    );
}

/// Off by default, and JIT never checks.
#[test]
fn off_and_jit() {
    let body = format!("{ABS_BASE}{REVIEW}");
    let (found, other) = ng2016(&body, &TransformOptions::default());
    assert!(found.is_empty(), "{found:?}");
    assert!(other.is_empty(), "{other:?}");
    let jit = TransformOptions { jit: true, ..strict() };
    assert!(ng2016(&body, &jit).0.is_empty());
}

/// How the base is found (22.3.0): through a base or an undecorated class
/// with no constructor, `(...)`, a `const` alias, a base declared later, and
/// from a class in a function or namespace. A base with a valid or empty
/// constructor, or a class with its own constructor, stops the walk.
#[test]
fn base_lookup() {
    let body = format!(
        "{ABS_BASE}\
@Injectable() export abstract class Mid extends AbsBase {{}}
@Injectable() export class I5 extends Mid {{}}
export class Mid2 extends AbsBase {{}}
@Injectable() export class I6 extends Mid2 {{}}
@Injectable() export class I7 extends AbsBase {{ constructor() {{ super('a'); }} }}
@Injectable() export abstract class OkBase {{ constructor(@Inject('x') x: string) {{}} }}
@Injectable() export class I10 extends OkBase {{}}
@Injectable() export class I11 extends (AbsBase) {{}}
const Alias = AbsBase;
@Injectable() export class I12 extends Alias {{}}
@Injectable() export class I14 extends LateBase {{}}
@Injectable() export abstract class LateBase {{ constructor(x: string) {{}} }}
@Injectable() export abstract class Zero extends AbsBase {{ constructor() {{ super('a'); }} }}
@Injectable() export class I15 extends Zero {{}}
export class Plain {{}}
@Injectable() export class I18 extends Plain {{}}
@Injectable() export class I34 extends (class {{}} as any) {{}}
export function f() {{
  @Injectable() class Inner extends AbsBase {{}}
  return Inner;
}}
export namespace NS {{
  @Injectable() export class I41 extends AbsBase {{}}
}}
"
    );
    let (found, other) = ng2016(&body, &strict());
    assert_eq!(
        found,
        triples(&[
            ("injectable", "I5", "AbsBase"),
            ("injectable", "I6", "AbsBase"),
            ("injectable", "I11", "AbsBase"),
            ("injectable", "I12", "AbsBase"),
            ("injectable", "I14", "LateBase"),
            ("injectable", "Inner", "AbsBase"),
            ("injectable", "I41", "AbsBase"),
        ])
    );
    assert!(other.is_empty(), "{other:?}");
}

/// Which derived classes are checked (22.3.0): `@Injectable` with or without
/// `providedIn`, a selectorless `@Directive`, both errors for a component
/// that is also an `@Injectable`. Not a `useX` injectable, an NgModule, a
/// `jit: true` component or directive, or an abstract component.
#[test]
fn derived_kinds() {
    let body = format!(
        "{ABS_BASE}\
@Injectable({{providedIn: 'root', useFactory: () => 1}}) export class I8 extends AbsBase {{}}
@Injectable({{providedIn: 'root', useValue: 1}}) export class I9 extends AbsBase {{}}
@Injectable({{providedIn: 'root', useClass: AbsBase}}) export class I20 extends AbsBase {{}}
@Injectable({{providedIn: 'root', useExisting: AbsBase}}) export class I21 extends AbsBase {{}}
@Injectable({{providedIn: 'any'}}) export class I16 extends AbsBase {{}}
@Injectable({{}}) export class I17 extends AbsBase {{}}
@Directive() export class D2 extends AbsBase {{}}
@NgModule({{}}) export class M1 extends AbsBase {{}}
@Component({{selector: 'c2', template: '', jit: true}}) export class C2 extends AbsBase {{}}
@Directive({{selector: '[d3]', jit: true}}) export class D3 extends AbsBase {{}}
@Injectable() @Component({{selector: 'c3', template: ''}}) export class C3 extends AbsBase {{}}
@Component({{selector: 'c4', template: ''}}) export abstract class C4 extends AbsBase {{}}
"
    );
    let (found, other) = ng2016(&body, &strict());
    assert_eq!(
        found,
        triples(&[
            ("injectable", "I16", "AbsBase"),
            ("injectable", "I17", "AbsBase"),
            ("directive", "D2", "AbsBase"),
            ("component", "C3", "AbsBase"),
            ("injectable", "C3", "AbsBase"),
        ])
    );
    assert!(other.is_empty(), "{other:?}");
}

/// Which bases count (22.3.0): one ngtsc registers with invalid deps. That
/// is an abstract or `useX` `@Injectable`, a selectorless `@Directive` (also
/// when its `@Component` or concrete `@Injectable` fails with NG2003), or a
/// class with a static `ɵprov`. A base whose only handler fails (a concrete
/// `@Injectable`, a `@Pipe`) or a `jit: true` base gets NG2006 instead.
#[test]
fn base_kinds() {
    let body = "\
@Injectable() export class CB { constructor(x: string) {} }
@Injectable() export class I4 extends CB {}
@Injectable() @Component({selector: 'cb', template: ''}) export abstract class CB2 { constructor(x: string) {} }
@Injectable() export class I30 extends CB2 {}
@Directive({jit: true}) export class JB { constructor(x: string) {} }
@Injectable() export class I31 extends JB {}
export class HB { constructor(x: string) {} static ɵprov = null as any; }
@Injectable() export class I32 extends HB {}
@Injectable({providedIn: 'root', useValue: 1}) export class UV { constructor(x: string) {} }
@Directive({selector: '[d5]'}) export class D5 extends UV {}
@Directive() export class SD { constructor(x) {} }
@Component({selector: 'c5', template: ''}) export class C5 extends SD {}
@Directive() @Injectable() export class DI { constructor(x: string) {} }
@Injectable() export class I33 extends DI {}
@Pipe({name: 'pb'}) export class PB { constructor(x: string) {} transform() {} }
@Injectable() export class I19 extends PB {}
@Directive() export abstract class AbsDir { constructor(x: string) {} }
@Injectable() export class I13 extends AbsDir {}
";
    let (found, other) = ng2016(body, &strict());
    assert_eq!(
        found,
        triples(&[
            ("injectable (NG2006)", "I4", "CB"),
            ("injectable", "I30", "CB2"),
            ("injectable (NG2006)", "I31", "JB"),
            ("injectable", "I32", "HB"),
            ("directive", "D5", "UV"),
            ("component", "C5", "SD"),
            ("injectable", "I33", "DI"),
            ("injectable (NG2006)", "I19", "PB"),
            ("injectable", "I13", "AbsDir"),
        ])
    );
    // NG2003 for CB, CB2, DI and PB.
    assert_eq!(other.len(), 4, "{other:?}");
    assert!(other.iter().all(|m| m.starts_with("No suitable injection token")), "{other:?}");
}

/// A class that is also an `@Service` still gets NG2016 from its component
/// and injectable handlers (22.3.0). A nested class oxc keeps as is is
/// checked for its `@Injectable` only.
#[test]
fn service_conflict_and_kept_classes() {
    let body = format!(
        "{ABS_BASE}\
@Service() @Component({{selector: 'c6', template: ''}}) export class C6 extends AbsBase {{}}
@Service() @Injectable() export class I40 extends AbsBase {{}}
export function make(v: string) {{
  @Component({{selector: 'c7', template: v}}) class C7 extends AbsBase {{}}
  @Directive({{selector: '[d7]', jit: true}}) @Injectable() class D7 extends AbsBase {{}}
  return [C7, D7];
}}
"
    );
    let (found, _) = ng2016(&body, &strict());
    assert_eq!(
        found,
        triples(&[
            ("component", "C6", "AbsBase"),
            ("injectable", "I40", "AbsBase"),
            ("injectable", "D7", "AbsBase"),
        ])
    );
}

/// ngtsc resolves no component or directive whose metadata has an error, so
/// only its `@Injectable` is checked (22.3.3). A template error comes later.
#[test]
fn failed_metadata_is_not_resolved() {
    let body = format!(
        "{ABS_BASE}\
declare const v: string;
@Component({{selector: 'c1', template: v}}) export class C1 extends AbsBase {{}}
@Component({{selector: 'c2', template: ''}}) export class C2 extends AbsBase {{}}
@Directive({{selector: v}}) export class C3 extends AbsBase {{}}
@Component({{selector: v, template: ''}}) @Injectable() export class C4 extends AbsBase {{}}
@Component({{selector: 'c5', template: '', styles: [v]}}) export class C5 extends AbsBase {{}}
@Component({{selector: 'c6', template: '<b></c>'}}) export class C6 extends AbsBase {{}}
"
    );
    let (found, _) = ng2016(&body, &strict());
    assert_eq!(
        found,
        triples(&[
            ("component", "C2", "AbsBase"),
            ("injectable", "C4", "AbsBase"),
            ("component", "C6", "AbsBase"),
        ])
    );
}

/// The `extends` name is resolved where it is written (22.3.0): a function
/// parameter or a local class named like a top-level base is not that base
/// (A, C, K), a base declared in the same function or namespace is found (H,
/// N1), and a nested class naming a top-level base reaches it (P). A base
/// whose parameter type is a global with no value (`Partial`) counts (LI),
/// unless a local class of that name gives it one (Q). ngtsc also follows a
/// local `const` alias (M); oxc does not (no error rather than a wrong one).
#[test]
fn base_lookup_is_scoped() {
    let body = "\
@Injectable() export abstract class Base { constructor(x: Foo) {} }
type Foo = {a: 1};
export function f(Base: any) { @Injectable() class A extends Base {} return A; }
export function g() { class Base { constructor() {} } @Component({selector:'c',template:''}) class C extends Base {} return C; }
export function h() {
  @Injectable() abstract class B { constructor(x: string) {} }
  @Injectable() class H extends B {}
  return H;
}
export namespace NS {
  @Injectable() export abstract class NB { constructor(x: string) {} }
  @Injectable() export class N1 extends NB {}
}
export function k() {
  class Base {}
  @Injectable() class K extends Base {}
  return K;
}
export function m() {
  const Local = Base;
  @Injectable() class M extends Local {}
  return M;
}
export function p() {
  @Injectable() class P extends Base {}
  return P;
}
@Injectable() export abstract class LB { constructor(x: Partial<{a: 1}>) {} }
@Injectable() export class LI extends LB {}
export function q() {
  class Partial {}
  @Injectable() abstract class QB { constructor(x: Partial) {} }
  @Injectable() class Q extends QB {}
  return Q;
}
";
    let (found, other) = ng2016(body, &strict());
    assert_eq!(
        found,
        triples(&[
            ("injectable", "H", "B"),
            ("injectable", "N1", "NB"),
            ("injectable", "P", "Base"),
            ("injectable", "LI", "LB"),
        ])
    );
    assert!(other.is_empty(), "{other:?}");
}

/// A nested base's constructor parameter types are resolved where they are
/// written too (22.3.0): a local class named like a top-level type alias is
/// a value (A, no NG2016). In a namespace declared in two blocks, TypeScript
/// reads the other block's exports, so `extends NB` there is `NS.NB`, with
/// no constructor (N2, no NG2016); oxc follows nothing from such a block. A
/// base in a top-level block is found (BL). ngtsc also reports H (a function
/// type parameter has no value); oxc does not resolve it (no error rather
/// than a wrong one).
#[test]
fn nested_names_are_scoped() {
    let body = "\
type Foo = {a: 1};
export function f() {
  class Foo {}
  @Injectable() abstract class B { constructor(x: Foo) {} }
  @Injectable() class A extends B {}
  return A;
}
@Injectable() export abstract class NB { constructor(x: string) {} }
export namespace NS { export class NB {} }
export namespace NS { @Injectable() export class N2 extends NB {} }
{
  @Injectable() abstract class BB { constructor(x: string) {} }
  @Injectable() class BL extends BB {}
}
export function h<T>() {
  @Injectable() abstract class HB { constructor(x: T) {} }
  @Injectable() class H extends HB {}
  return H;
}
";
    let (found, other) = ng2016(body, &strict());
    assert_eq!(found, triples(&[("injectable", "BL", "BB")]));
    assert!(other.is_empty(), "{other:?}");
    let (off, other_off) = ng2016(body, &TransformOptions::default());
    assert!(off.is_empty(), "{off:?}");
    assert!(other_off.is_empty(), "{other_off:?}");
}

/// Each handler reads only its first decorator, as ngtsc's
/// `findAngularDecorator` does (22.3.0): two `@Directive`s or `@Component`s
/// give one NG2016 (D1, C1), and a first `jit: true` copy skips the check
/// (D2) while a later one does not (D3). For the base, a first
/// `@Directive` with a selector or a first concrete `@Injectable()` fails
/// the base's analysis (NG2006 for I1 and I3), while a first selectorless
/// `@Directive` or `useValue` `@Injectable` registers it (I2, I4).
#[test]
fn first_decorator_of_each_kind() {
    let body = format!(
        "{ABS_BASE}\
@Directive({{selector: '[a]'}}) @Directive({{selector: '[b]'}}) export class D1 extends AbsBase {{}}
@Directive({{selector: '[a]', jit: true}}) @Directive({{selector: '[b]'}}) export class D2 extends AbsBase {{}}
@Directive({{selector: '[a]'}}) @Directive({{selector: '[b]', jit: true}}) export class D3 extends AbsBase {{}}
@Directive({{selector: '[s]'}}) @Directive() export class SB {{ constructor(x: string) {{}} }}
@Injectable() export class I1 extends SB {{}}
@Directive() @Directive({{selector: '[s2]'}}) export class SB2 {{ constructor(x: string) {{}} }}
@Injectable() export class I2 extends SB2 {{}}
@Injectable() @Injectable({{providedIn: 'root', useValue: 1}}) export class IB {{ constructor(x: string) {{}} }}
@Injectable() export class I3 extends IB {{}}
@Injectable({{providedIn: 'root', useValue: 1}}) @Injectable() export class IB2 {{ constructor(x: string) {{}} }}
@Injectable() export class I4 extends IB2 {{}}
@Component({{selector: 'x', template: ''}}) @Component({{selector: 'y', template: ''}}) export class C1 extends AbsBase {{}}
"
    );
    let (found, _) = ng2016(&body, &strict());
    assert_eq!(
        found,
        triples(&[
            ("directive", "D1", "AbsBase"),
            ("directive", "D3", "AbsBase"),
            ("injectable (NG2006)", "I1", "SB"),
            ("injectable", "I2", "SB2"),
            ("injectable (NG2006)", "I3", "IB"),
            ("injectable", "I4", "IB2"),
            ("component", "C1", "AbsBase"),
        ])
    );
}
