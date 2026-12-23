//! The `dependencies` of a partial declaration (`ɵɵngDeclareComponent`): what the
//! template uses of the component's scope. Of a class of the same file, its
//! decorator and members give the kind, the selector and the inputs and outputs.
//! Every expected list is what ngtsc 22.3.3 writes.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    CompilationMode, TransformOptions, linker::link, transform_angular_file,
};

fn compile(file: &str, source: &str) -> String {
    let allocator = Allocator::default();
    let options = TransformOptions {
        compilation_mode: CompilationMode::Partial,
        #[cfg(feature = "cross_file_elision")]
        resolve_imported_values: true,
        ..Default::default()
    };
    let result = transform_angular_file(&allocator, file, source, Some(&options), None);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    result.code
}

/// The array `field` has in `declaration`, or nothing.
fn array<'c>(declaration: &'c str, field: &str) -> &'c str {
    let Some(start) = declaration.find(&format!(",{field}:[")) else { return "" };
    let list = &declaration[start + field.len() + 2..];
    let mut depth = 0;
    let end = list.find(|c| {
        depth += match c {
            '[' => 1,
            ']' => -1,
            _ => 0,
        };
        depth == 0
    });
    &list[..=end.unwrap()]
}

/// Checks `dependencies` and `deferBlockDependencies` of each component.
fn check(code: &str, expected: &[(&str, &str, &str)]) {
    let code: String = code.chars().filter(|c| !c.is_whitespace()).collect();
    let declarations: Vec<_> = code
        .split("i0.ɵɵngDeclareComponent({")
        .skip(1)
        .map(|rest| rest.split("i0.ɵɵngDeclareClassMetadata(").next().unwrap())
        .collect();
    let mut actual = String::new();
    let mut wanted = String::new();
    for (component, dependencies, blocks) in expected {
        let declaration = declarations
            .iter()
            .find(|declaration| declaration.contains(&format!(",type:{component},")))
            .unwrap_or_else(|| panic!("no declaration of {component}"));
        let listed = array(declaration, "dependencies");
        let deferred = array(declaration, "deferBlockDependencies");
        actual.push_str(&format!("{component}\n  {listed}\n  {deferred}\n"));
        wanted.push_str(&format!("{component}\n  {dependencies}\n  {blocks}\n"));
    }
    assert_eq!(actual, wanted);
}

#[test]
fn lists_the_classes_of_the_file_a_template_uses() {
    let code = compile(
        "app.ts",
        r##"import { Component, Directive, EventEmitter, Input, Output, Pipe, forwardRef, input, model, output } from '@angular/core';
@Directive() export class Base { @Input() base: any; }
@Directive({ selector: '[d1],[d1b]', exportAs: 'd1,dd', inputs: ['m1', 'm2: alias'], outputs: ['o1: O'] })
export class D1 extends Base { @Input('own') x: any; m1: any; m2: any; o1 = new EventEmitter(); s = input(1); t = input(1, { alias: 'tt' }); u = model(2); v = output(); }
@Directive({ selector: '[d2]' }) export class D2 {}
@Directive({ selector: 'ng-template[d3]' }) export class D3 {}
@Directive({}) export class NoSelector {}
@Component({ template: '' }) export class NoSelectorCmp {}
@Component({ selector: 'c-1:not(.x)', template: '', inputs: ['a'] }) export class C1 { a: any; }
@Component({ selector: 'button[c-2], .c2', template: '' }) export class C2 {}
@Pipe({ name: 'p1' }) export class P1 { transform(v: any) { return v; } }
@Pipe({ name: 'p2' }) export class P2 { transform(v: any) { return v; } }
@Pipe({ name: 'p2' }) export class P2b { transform(v: any) { return v; } }
const ALIAS = C1;
const LIST = [C1, [D1, P1]];
@Component({ selector: 'a-1', template: '<div d1 #r="dd"></div>', imports: [D1, D2, NoSelector, NoSelectorCmp] }) export class A1 {}
@Component({ selector: 'a-2', template: '<ng-template d3/>{{ 1 | p1 }}<i d2 (d1b)="0"></i>', imports: [P1, D3, P2, D2, D1] }) export class A2 {}
@Component({ selector: 'a-3', template: '<c-1 class="y"/><button c-2></button>', imports: [LIST, C2] }) export class A3 {}
@Component({ selector: 'a-4', template: '<b class="x c2"></b>', imports: [...LIST, C2] }) export class A4 {}
@Component({ selector: 'a-5', template: '@if (1 | p1) { {{ [1 | p2] }} } @else { <i d1></i> } @for (a of b; track a) { <c-1/> } @empty { <i d2></i> }', imports: [P2, P2b, P1, D1, C1, D2] }) export class A5 { b: any; }
@Component({ selector: 'a-6', template: '<ng-content><i d2></i></ng-content><i [attr.d1]="1" [class.d2]="2" [style.x]="1 | p1"></i>', imports: [D1, P1, P2, D2] }) export class A6 {}
@Component({ selector: 'a-7', template: '<c-1/>', imports: [ALIAS, C1] }) export class A7 {}
@Component({ selector: 'a-8', template: '<a-8/><c-1/>', imports: [A8, C1] }) export class A8 {}
@Component({ selector: 'a-9', template: '<c-1/>', imports: [C1 as any, (D1), D2!] }) export class A9 {}
// One entry in a function puts all in functions, also when no template uses it.
@Component({ selector: 'b-1', template: '<l-l/>{{ 1 | p1 }}', imports: [forwardRef(() => Late), P1, D1] }) export class B1 {}
@Component({ selector: 'b-2', template: '{{ 1 | p1 }}', imports: [forwardRef(() => Late), P1, D1] }) export class B2 {}
@Component({ selector: 'b-3', template: '<c-1/>', imports: LATER }) export class B3 {}
// What only a `@defer` block uses is in the function of the block.
@Component({ selector: 'c-3', template: '@defer (when (1 | p1)) { <i d1></i>{{ 1 | p2 }} } @placeholder { <i d2></i> }', imports: [P1, D1, P2, D2, C2] }) export class C3 {}
@Component({ selector: 'c-4', template: '@defer { <i d1></i> } <i d1></i>', imports: [P1, D1] }) export class C4 {}
@Component({ selector: 'c-5', template: '@defer (name a) { <i d1 d2></i><c-5/> }', imports: [D2], deferredImports: { a: [D1] } } as any) export class C5 {}
@Component({ selector: 'c-6', template: '@defer (name a) { <i d1 d2></i><c-6/> }', deferredImports: { a: [D1] } } as any) export class C6 {}
@Component({ selector: 'l-l', template: '' }) export class Late {}
const LATER = [C1];
"##,
    );
    let expected = [
        (
            "A1",
            r#"[{kind:"directive",type:D1,selector:"[d1],[d1b]",inputs:["m1","alias","own","s","tt","u"],outputs:["O","uChange","v"],exportAs:["d1","dd"]}]"#,
            r#""#,
        ),
        (
            "A2",
            r#"[{kind:"directive",type:D3,selector:"ng-template[d3]"},{kind:"directive",type:D2,selector:"[d2]"},{kind:"directive",type:D1,selector:"[d1],[d1b]",inputs:["m1","alias","own","s","tt","u"],outputs:["O","uChange","v"],exportAs:["d1","dd"]},{kind:"pipe",type:P1,name:"p1"}]"#,
            r#""#,
        ),
        (
            "A3",
            r#"[{kind:"component",type:C1,selector:"c-1:not(.x)",inputs:["a"]},{kind:"component",type:C2,selector:"button[c-2],.c2"}]"#,
            r#""#,
        ),
        ("A4", r#"[{kind:"component",type:C2,selector:"button[c-2],.c2"}]"#, r#""#),
        (
            "A5",
            r#"[{kind:"directive",type:D1,selector:"[d1],[d1b]",inputs:["m1","alias","own","s","tt","u"],outputs:["O","uChange","v"],exportAs:["d1","dd"]},{kind:"component",type:C1,selector:"c-1:not(.x)",inputs:["a"]},{kind:"directive",type:D2,selector:"[d2]"},{kind:"pipe",type:P2b,name:"p2"},{kind:"pipe",type:P1,name:"p1"}]"#,
            r#""#,
        ),
        (
            "A6",
            r#"[{kind:"directive",type:D2,selector:"[d2]"},{kind:"pipe",type:P1,name:"p1"}]"#,
            r#""#,
        ),
        ("A7", r#"[{kind:"component",type:C1,selector:"c-1:not(.x)",inputs:["a"]}]"#, r#""#),
        (
            "A8",
            r#"[{kind:"component",type:A8,selector:"a-8"},{kind:"component",type:C1,selector:"c-1:not(.x)",inputs:["a"]}]"#,
            r#""#,
        ),
        ("A9", r#"[{kind:"component",type:C1,selector:"c-1:not(.x)",inputs:["a"]}]"#, r#""#),
        (
            "B1",
            r#"[{kind:"component",type:i0.forwardRef(()=>Late),selector:"l-l"},{kind:"pipe",type:i0.forwardRef(()=>P1),name:"p1"}]"#,
            r#""#,
        ),
        ("B2", r#"[{kind:"pipe",type:i0.forwardRef(()=>P1),name:"p1"}]"#, r#""#),
        ("B3", r#"[{kind:"component",type:C1,selector:"c-1:not(.x)",inputs:["a"]}]"#, r#""#),
        (
            "C3",
            r#"[{kind:"directive",type:D2,selector:"[d2]"},{kind:"pipe",type:P1,name:"p1"}]"#,
            r#"[()=>[D1,P2]]"#,
        ),
        (
            "C4",
            r#"[{kind:"directive",type:D1,selector:"[d1],[d1b]",inputs:["m1","alias","own","s","tt","u"],outputs:["O","uChange","v"],exportAs:["d1","dd"]}]"#,
            r#"[()=>[D1]]"#,
        ),
        (
            "C5",
            r#"[{kind:"component",type:C5,selector:"c-5"},{kind:"directive",type:D2,selector:"[d2]"}]"#,
            r#"[()=>[D1]]"#,
        ),
        ("C6", r#"[{kind:"component",type:C6,selector:"c-6"}]"#, r#"[()=>[D1]]"#),
    ];
    check(&code, &expected);
}

/// What an NgModule exports takes the analysis that resolves imported values.
#[cfg(feature = "cross_file_elision")]
#[test]
fn lists_the_classes_a_module_of_the_file_exports() {
    let code = compile(
        "app.ts",
        r##"import { Component, Directive, Input, NgModule, Pipe } from '@angular/core';
@Directive({ selector: '[d1]' }) export class D1 {}
@Directive({ selector: '[d2]' }) export class D2 {}
@Directive({ selector: '[m1]', standalone: false }) export class M1 { @Input() m1: any; }
@Component({ selector: 'm-2', template: '', standalone: false }) export class M2 {}
@Pipe({ name: 'p1' }) export class P1 { transform(v: any) { return v; } }
@Pipe({ name: 'p2', standalone: false }) export class P2 { transform(v: any) { return v; } }
@NgModule({ declarations: [M1, M2, P2], imports: [D1], exports: [P2, M1, M2, D1] }) export class A {}
@NgModule({ imports: [A, D2, P1], exports: [A, D2, P1] }) export class B {}
@Component({ selector: 'x-1', template: '<i d1 m1></i>', imports: [B, D2] }) export class X1 {}
@Component({ selector: 'x-2', template: '<i d1 d2></i><m-2/>{{ 1 | p2 }}', imports: [A, P1, D2, B] }) export class X2 {}
@Component({ selector: 'x-3', template: '', imports: [B] }) export class X3 {}
"##,
    );
    let expected = [
        (
            "X1",
            r#"[{kind:"ngmodule",type:B},{kind:"directive",type:M1,selector:"[m1]",inputs:["m1"]},{kind:"directive",type:D1,selector:"[d1]"}]"#,
            r#""#,
        ),
        (
            "X2",
            r#"[{kind:"ngmodule",type:A},{kind:"component",type:M2,selector:"m-2"},{kind:"directive",type:D1,selector:"[d1]"},{kind:"directive",type:D2,selector:"[d2]"},{kind:"ngmodule",type:B},{kind:"pipe",type:P2,name:"p2"}]"#,
            r#""#,
        ),
        ("X3", r#"[{kind:"ngmodule",type:B}]"#, r#""#),
    ];
    check(&code, &expected);
}

#[test]
fn resolves_names_where_the_component_is_declared() {
    let code = compile(
        "app.ts",
        r##"import { Component, Directive, Input } from '@angular/core';
@Directive({ selector: '[d1]' }) export class D1 { @Input() own: any; }
@Directive({ selector: '[d2]' }) export class D2 { }
export function make() {
  @Directive({ selector: '[inner]' }) class D1 { @Input() inner: any; }
  @Directive({ selector: '[d3]' }) class D3 { @Input() inner: any; }
  @Directive({ selector: '[d4]' }) class D4 { @Input() inner: any; }
  const L = [D4];
  @Component({ selector: 'n-2', template: '<i d1 d2></i><i inner d3 d4></i>', imports: [D1, D2, D3, L] }) class N2 {}
  return N2;
}
export namespace ns { @Directive({ selector: '[d5]' }) export class D5 { } @Component({ selector: 'n-4', template: '<i d1 d5></i>', imports: [D5, D1, D2] }) export class N4 {} }
export namespace ns2 { @Directive({ selector: '[d5]' }) class D5 { } @Component({ selector: 'n-8', template: '<i d1 d5></i>', imports: [D5, D1, D2] }) export class N8 {} }
export namespace ns { @Component({ selector: 'n-9', template: '<i d1 d5></i>', imports: [D5, D1, D2] }) export class N9 {} }
"##,
    );
    let expected = [
        (
            "N2",
            r#"[{kind:"directive",type:D1,selector:"[inner]",inputs:["inner"]},{kind:"directive",type:D2,selector:"[d2]"},{kind:"directive",type:D3,selector:"[d3]",inputs:["inner"]},{kind:"directive",type:D4,selector:"[d4]",inputs:["inner"]}]"#,
            r#""#,
        ),
        (
            "N4",
            r#"[{kind:"directive",type:D5,selector:"[d5]"},{kind:"directive",type:D1,selector:"[d1]",inputs:["own"]}]"#,
            r#""#,
        ),
        (
            "N8",
            r#"[{kind:"directive",type:D5,selector:"[d5]"},{kind:"directive",type:D1,selector:"[d1]",inputs:["own"]}]"#,
            r#""#,
        ),
        (
            "N9",
            r#"[{kind:"directive",type:D5,selector:"[d5]"},{kind:"directive",type:D1,selector:"[d1]",inputs:["own"]}]"#,
            r#""#,
        ),
    ];
    check(&code, &expected);
}

#[test]
fn the_linker_reads_the_list() {
    let code = compile(
        "app.ts",
        "import { Component, Directive, Pipe, forwardRef } from '@angular/core';
@Directive({ selector: '[d]' }) export class D {}
@Directive({ selector: '[e]' }) export class E {}
@Pipe({ name: 'p' }) export class P { transform(v: any) { return v; } }
@Component({ selector: 'a-a', template: '<i d></i>{{ 1 | p }}', imports: [P, E, D] }) export class A {}
@Component({ selector: 'b-b', template: '<c-c/>', imports: [P, E, forwardRef(() => C)] }) export class B {}
@Component({ selector: 'c-c', template: '' }) export class C {}
",
    );
    let allocator = Allocator::default();
    let linked = link(&allocator, &code, "app.ts");
    assert!(linked.linked, "{code}");
    let linked: String = linked.code.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(linked.contains("dependencies:[D,P]"), "{linked}");
    assert!(linked.contains("dependencies:()=>[C]"), "{linked}");
}
