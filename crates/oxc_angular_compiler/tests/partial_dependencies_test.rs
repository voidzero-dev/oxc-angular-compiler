//! The `dependencies` of a partial declaration (`ɵɵngDeclareComponent`): what the
//! template uses of the component's scope. The decorator and members of a class
//! give its kind, selector, inputs and outputs, and so does a declaration file.
//! Every expected list is what ngtsc writes, 22.3.4 without a version.

use oxc_allocator::Allocator;
#[cfg(feature = "cross_file_elision")]
use oxc_angular_compiler::{AngularVersion, TransformResult};
use oxc_angular_compiler::{
    CompilationMode, TransformOptions, linker::link, transform_angular_file,
};
#[cfg(feature = "cross_file_elision")]
use tempfile::TempDir;

fn partial() -> TransformOptions {
    TransformOptions {
        compilation_mode: CompilationMode::Partial,
        #[cfg(feature = "cross_file_elision")]
        resolve_imported_values: true,
        ..Default::default()
    }
}

fn compile(file: &str, source: &str) -> String {
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, file, source, Some(&partial()), None);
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

// `ALIAS` is known to be `C1` with this feature only.
#[cfg(feature = "cross_file_elision")]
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

#[cfg(feature = "cross_file_elision")]
/// `src/lib.ts`, `src/barrel.ts` and the package `ui`, with lists of classes.
fn library() -> TempDir {
    let dir = TempDir::new().unwrap();
    let files = [
        (
            "src/lib.ts",
            r#"
import { Component, Directive, EventEmitter, Input, NgModule, Output, Pipe, forwardRef, input, model } from '@angular/core';
@Directive({ selector: '[base]' }) export class Base { @Input() base: any; }
const SELECTOR = '[hint]';
@Directive({ selector: SELECTOR, exportAs: 'hint, h', inputs: ['a: aa', { name: 'b', alias: 'bb' }], outputs: ['o: oo'] })
export class Hint extends Base { a: any; b: any; @Input('cc') c: any; d = input(1); e = model(2); o = new EventEmitter(); @Output() p = new EventEmitter(); }
@Directive({ selector: '[other]' }) export class Other {}
@Directive({}) export class NoSelector {}
@Component({ selector: 'l-c', template: '' }) export class LibCmp {}
@Pipe({ name: 'lp' }) export class LibPipe { transform(v: any) { return v; } }
@Pipe({ name: 'lp' }) export class LibPipe2 { transform(v: any) { return v; } }
@Directive({ selector: '[inner]', standalone: false }) export class Inner {}
@Pipe({ name: 'ip', standalone: false }) export class InnerPipe { transform(v: any) { return v; } }
@NgModule({ declarations: [Inner, InnerPipe], imports: [Hint], exports: [InnerPipe, Inner, Hint] }) export class LibModule {}
export const LIST = [Hint, Other] as const;
export const PIPES = [LibPipe, LibPipe2, Hint];
export const NESTED = [[LibCmp, [LibPipe]], ...LIST, NoSelector];
export const MODULES = [LibModule, Other];
export const LATER = [forwardRef(() => Hint)];
export const ALIAS = Hint;
export const OBJECT = { list: [Hint, LibCmp] };
"#,
        ),
        (
            "src/barrel.ts",
            r#"export * from './lib';
export { LIST as RENAMED } from './lib';
"#,
        ),
        (
            "node_modules/ui/package.json",
            r#"{ "name": "ui", "exports": { ".": { "types": "./index.d.ts", "default": "./index.mjs" } } }"#,
        ),
        (
            "node_modules/ui/index.d.ts",
            r#"
import * as i0 from '@angular/core';
export declare class D1 { static ɵdir: i0.ɵɵDirectiveDeclaration<D1, "[d1]", ["d1", "dd"], { "a": "aa"; "b": { "alias": "bb"; "required": true; "isSignal": true; }; "c": { "required": false; "alias": "cc"; }; }, { "o": "oo"; "p": "p"; }, never, never, true, never>; }
export declare class D2 { static ɵdir: i0.ɵɵDirectiveDeclaration<D2, never, never, {}, {}, never, never, true, never>; }
export declare class DP { static ɵpipe: i0.ɵɵPipeDeclaration<DP, "dp", true>; }
export declare class DM { static ɵmod: i0.ɵɵNgModuleDeclaration<DM, never, [typeof D1, typeof DP], [typeof DP, typeof D1]>; static ɵinj: i0.ɵɵInjectorDeclaration<DM>; }
export declare const UI: readonly [typeof D1, typeof D2, typeof DP];
export declare const UI_MODULES: readonly [typeof DM];
export declare const UI_ALIAS: typeof D1;
"#,
        ),
        ("node_modules/ui/index.mjs", r#""#),
    ];
    for (name, text) in files {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir
}

/// `source` as `src/app.ts` in `dir`.
#[cfg(feature = "cross_file_elision")]
fn transform_in(dir: &TempDir, source: &str, version: Option<AngularVersion>) -> TransformResult {
    let path = dir.path().join("src/app.ts");
    std::fs::write(&path, source).unwrap();
    let options = TransformOptions { angular_version: version, ..partial() };
    let allocator = Allocator::default();
    transform_angular_file(&allocator, path.to_str().unwrap(), source, Some(&options), None)
}

/// The code of `source`, with `<./lib>.X` for the export `X` of a module it imports as `i1`.
#[cfg(feature = "cross_file_elision")]
fn compile_in(dir: &TempDir, source: &str, version: Option<AngularVersion>) -> String {
    let result = transform_in(dir, source, version);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    let mut code = result.code;
    for number in 1..10 {
        let Some((_, module)) = code.split_once(&format!("import * as i{number} from '")) else {
            break;
        };
        let module = module.split('\'').next().unwrap();
        code = code.replace(&format!("i{number}."), &format!("<{module}>."));
    }
    code
}

#[cfg(feature = "cross_file_elision")]
#[test]
fn lists_what_the_lists_of_other_files_hold() {
    // ngtsc flattens `imports` (`resolveImportedValues`): the constant is no class.
    let dir = library();
    let code = compile_in(
        &dir,
        r#"
import { Component, Directive } from '@angular/core';
import { ALIAS, Hint, LATER, LIST, MODULES, NESTED, OBJECT, PIPES } from './lib';
import * as lib from './lib';
import { LIST as BARREL, RENAMED } from './barrel';
import { UI, UI_ALIAS, UI_MODULES } from 'ui';
@Directive({ selector: '[own]' }) export class Own {}
const LOCAL = [Own, LIST];
@Component({ selector: 'c-a1', template: '<i base hint other inner d1></i><l-c/>{{ 1 | lp }}{{ 1 | ip }}{{ 1 | dp }}', imports: [LIST] }) export class A1 {}
@Component({ selector: 'c-a2', template: '<i other></i>', imports: [LIST] }) export class A2 {}
@Component({ selector: 'c-a3', template: '<i base hint other inner d1></i><l-c/>{{ 1 | lp }}{{ 1 | ip }}{{ 1 | dp }}', imports: LIST }) export class A3 {}
@Component({ selector: 'c-a4', template: '<i base hint other inner d1></i><l-c/>{{ 1 | lp }}{{ 1 | ip }}{{ 1 | dp }}', imports: [...LIST] }) export class A4 {}
@Component({ selector: 'c-a5', template: '<i base hint other inner d1></i><l-c/>{{ 1 | lp }}{{ 1 | ip }}{{ 1 | dp }}', imports: [lib.LIST] }) export class A5 {}
@Component({ selector: 'c-a6', template: '<i base hint other inner d1></i><l-c/>{{ 1 | lp }}{{ 1 | ip }}{{ 1 | dp }}', imports: [BARREL] }) export class A6 {}
@Component({ selector: 'c-a7', template: '<i base hint other inner d1></i><l-c/>{{ 1 | lp }}{{ 1 | ip }}{{ 1 | dp }}', imports: [RENAMED] }) export class A7 {}
@Component({ selector: 'c-a8', template: '<i own hint></i>', imports: [LOCAL] }) export class A8 {}
@Component({ selector: 'c-b1', template: '<i base hint other inner d1></i><l-c/>{{ 1 | lp }}{{ 1 | ip }}{{ 1 | dp }}', imports: [NESTED] }) export class B1 {}
@Component({ selector: 'c-b2', template: '<i base hint other inner d1></i><l-c/>{{ 1 | lp }}{{ 1 | ip }}{{ 1 | dp }}', imports: [PIPES, LIST] }) export class B2 {}
@Component({ selector: 'c-b3', template: '<i base hint other inner d1></i><l-c/>{{ 1 | lp }}{{ 1 | ip }}{{ 1 | dp }}', imports: [MODULES] }) export class B3 {}
@Component({ selector: 'c-b4', template: '<i base hint other inner d1></i><l-c/>{{ 1 | lp }}{{ 1 | ip }}{{ 1 | dp }}', imports: [LATER, LIST] }) export class B4 {}
@Component({ selector: 'c-b5', template: '<i base hint other inner d1></i><l-c/>{{ 1 | lp }}{{ 1 | ip }}{{ 1 | dp }}', imports: [ALIAS] }) export class B5 {}
@Component({ selector: 'c-b6', template: '<i base hint other inner d1></i><l-c/>{{ 1 | lp }}{{ 1 | ip }}{{ 1 | dp }}', imports: [OBJECT.list] }) export class B6 {}
@Component({ selector: 'c-b7', template: '<i own hint></i>', imports: [LIST.concat([Own as any])] }) export class B7 {}
@Component({ selector: 'c-b8', template: '<i base hint other inner d1></i><l-c/>{{ 1 | lp }}{{ 1 | ip }}{{ 1 | dp }}', imports: [LIST, Hint] }) export class B8 {}
@Component({ selector: 'c-b9', template: '<i base hint other inner d1></i><l-c/>{{ 1 | lp }}{{ 1 | ip }}{{ 1 | dp }}', imports: [Hint, LIST] }) export class B9 {}
@Component({ selector: 'c-c1', template: '<i base hint other inner d1></i><l-c/>{{ 1 | lp }}{{ 1 | ip }}{{ 1 | dp }}', imports: [UI] }) export class C1 {}
@Component({ selector: 'c-c2', template: '<i base hint other inner d1></i><l-c/>{{ 1 | lp }}{{ 1 | ip }}{{ 1 | dp }}', imports: [...UI] }) export class C2 {}
@Component({ selector: 'c-c3', template: '<i base hint other inner d1></i><l-c/>{{ 1 | lp }}{{ 1 | ip }}{{ 1 | dp }}', imports: [UI_MODULES] }) export class C3 {}
@Component({ selector: 'c-c4', template: '<i base hint other inner d1></i><l-c/>{{ 1 | lp }}{{ 1 | ip }}{{ 1 | dp }}', imports: [UI_ALIAS] }) export class C4 {}
@Component({ selector: 'c-c5', template: '@defer { <i hint></i><l-c/> } <i hint></i>', imports: [LIST, NESTED] }) export class C5 {}
@Component({ selector: 'c-c6', template: '<i base hint other inner d1></i><l-c/>{{ 1 | lp }}{{ 1 | ip }}{{ 1 | dp }}', imports: AFTER }) export class C6 {}
const AFTER = [Hint, LIST];
"#,
        None,
    );
    let expected = [
        (
            "A1",
            r#"[{kind:"directive",type:<./lib>.Hint,selector:"[hint]",inputs:["aa","bb","cc","d","e"],outputs:["oo","eChange","p"],exportAs:["hint","h"]},{kind:"directive",type:<./lib>.Other,selector:"[other]"}]"#,
            r#""#,
        ),
        ("A2", r#"[{kind:"directive",type:<./lib>.Other,selector:"[other]"}]"#, r#""#),
        (
            "A3",
            r#"[{kind:"directive",type:<./lib>.Hint,selector:"[hint]",inputs:["aa","bb","cc","d","e"],outputs:["oo","eChange","p"],exportAs:["hint","h"]},{kind:"directive",type:<./lib>.Other,selector:"[other]"}]"#,
            r#""#,
        ),
        (
            "A4",
            r#"[{kind:"directive",type:<./lib>.Hint,selector:"[hint]",inputs:["aa","bb","cc","d","e"],outputs:["oo","eChange","p"],exportAs:["hint","h"]},{kind:"directive",type:<./lib>.Other,selector:"[other]"}]"#,
            r#""#,
        ),
        (
            "A5",
            r#"[{kind:"directive",type:<./lib>.Hint,selector:"[hint]",inputs:["aa","bb","cc","d","e"],outputs:["oo","eChange","p"],exportAs:["hint","h"]},{kind:"directive",type:<./lib>.Other,selector:"[other]"}]"#,
            r#""#,
        ),
        (
            "A6",
            r#"[{kind:"directive",type:<./lib>.Hint,selector:"[hint]",inputs:["aa","bb","cc","d","e"],outputs:["oo","eChange","p"],exportAs:["hint","h"]},{kind:"directive",type:<./lib>.Other,selector:"[other]"}]"#,
            r#""#,
        ),
        (
            "A7",
            r#"[{kind:"directive",type:<./lib>.Hint,selector:"[hint]",inputs:["aa","bb","cc","d","e"],outputs:["oo","eChange","p"],exportAs:["hint","h"]},{kind:"directive",type:<./lib>.Other,selector:"[other]"}]"#,
            r#""#,
        ),
        (
            "A8",
            r#"[{kind:"directive",type:Own,selector:"[own]"},{kind:"directive",type:<./lib>.Hint,selector:"[hint]",inputs:["aa","bb","cc","d","e"],outputs:["oo","eChange","p"],exportAs:["hint","h"]}]"#,
            r#""#,
        ),
        (
            "B1",
            r#"[{kind:"component",type:<./lib>.LibCmp,selector:"l-c"},{kind:"directive",type:<./lib>.Hint,selector:"[hint]",inputs:["aa","bb","cc","d","e"],outputs:["oo","eChange","p"],exportAs:["hint","h"]},{kind:"directive",type:<./lib>.Other,selector:"[other]"},{kind:"pipe",type:<./lib>.LibPipe,name:"lp"}]"#,
            r#""#,
        ),
        (
            "B2",
            r#"[{kind:"directive",type:<./lib>.Hint,selector:"[hint]",inputs:["aa","bb","cc","d","e"],outputs:["oo","eChange","p"],exportAs:["hint","h"]},{kind:"directive",type:<./lib>.Other,selector:"[other]"},{kind:"pipe",type:<./lib>.LibPipe2,name:"lp"}]"#,
            r#""#,
        ),
        (
            "B3",
            r#"[{kind:"ngmodule",type:<./lib>.LibModule},{kind:"directive",type:<./lib>.Inner,selector:"[inner]"},{kind:"directive",type:<./lib>.Hint,selector:"[hint]",inputs:["aa","bb","cc","d","e"],outputs:["oo","eChange","p"],exportAs:["hint","h"]},{kind:"directive",type:<./lib>.Other,selector:"[other]"},{kind:"pipe",type:<./lib>.InnerPipe,name:"ip"}]"#,
            r#""#,
        ),
        (
            "B4",
            r#"[{kind:"directive",type:i0.forwardRef(()=><./lib>.Hint),selector:"[hint]",inputs:["aa","bb","cc","d","e"],outputs:["oo","eChange","p"],exportAs:["hint","h"]},{kind:"directive",type:i0.forwardRef(()=><./lib>.Other),selector:"[other]"}]"#,
            r#""#,
        ),
        (
            "B5",
            r#"[{kind:"directive",type:ALIAS,selector:"[hint]",inputs:["aa","bb","cc","d","e"],outputs:["oo","eChange","p"],exportAs:["hint","h"]}]"#,
            r#""#,
        ),
        (
            "B6",
            r#"[{kind:"directive",type:<./lib>.Hint,selector:"[hint]",inputs:["aa","bb","cc","d","e"],outputs:["oo","eChange","p"],exportAs:["hint","h"]},{kind:"component",type:<./lib>.LibCmp,selector:"l-c"}]"#,
            r#""#,
        ),
        (
            "B7",
            r#"[{kind:"directive",type:<./lib>.Hint,selector:"[hint]",inputs:["aa","bb","cc","d","e"],outputs:["oo","eChange","p"],exportAs:["hint","h"]},{kind:"directive",type:Own,selector:"[own]"}]"#,
            r#""#,
        ),
        (
            "B8",
            r#"[{kind:"directive",type:<./lib>.Hint,selector:"[hint]",inputs:["aa","bb","cc","d","e"],outputs:["oo","eChange","p"],exportAs:["hint","h"]},{kind:"directive",type:<./lib>.Other,selector:"[other]"}]"#,
            r#""#,
        ),
        (
            "B9",
            r#"[{kind:"directive",type:Hint,selector:"[hint]",inputs:["aa","bb","cc","d","e"],outputs:["oo","eChange","p"],exportAs:["hint","h"]},{kind:"directive",type:<./lib>.Other,selector:"[other]"}]"#,
            r#""#,
        ),
        (
            "C1",
            r#"[{kind:"directive",type:<ui>.D1,selector:"[d1]",inputs:["aa","bb","cc"],outputs:["oo","p"],exportAs:["d1","dd"]},{kind:"pipe",type:<ui>.DP,name:"dp"}]"#,
            r#""#,
        ),
        (
            "C2",
            r#"[{kind:"directive",type:<ui>.D1,selector:"[d1]",inputs:["aa","bb","cc"],outputs:["oo","p"],exportAs:["d1","dd"]},{kind:"pipe",type:<ui>.DP,name:"dp"}]"#,
            r#""#,
        ),
        (
            "C3",
            r#"[{kind:"ngmodule",type:<ui>.DM},{kind:"directive",type:<ui>.D1,selector:"[d1]",inputs:["aa","bb","cc"],outputs:["oo","p"],exportAs:["d1","dd"]},{kind:"pipe",type:<ui>.DP,name:"dp"}]"#,
            r#""#,
        ),
        (
            "C4",
            r#"[{kind:"directive",type:UI_ALIAS,selector:"[d1]",inputs:["aa","bb","cc"],outputs:["oo","p"],exportAs:["d1","dd"]}]"#,
            r#""#,
        ),
        (
            "C5",
            r#"[{kind:"directive",type:<./lib>.Hint,selector:"[hint]",inputs:["aa","bb","cc","d","e"],outputs:["oo","eChange","p"],exportAs:["hint","h"]}]"#,
            r#"[()=>[<./lib>.Hint,<./lib>.LibCmp]]"#,
        ),
        (
            "C6",
            r#"[{kind:"directive",type:i0.forwardRef(()=>Hint),selector:"[hint]",inputs:["aa","bb","cc","d","e"],outputs:["oo","eChange","p"],exportAs:["hint","h"]},{kind:"directive",type:i0.forwardRef(()=><./lib>.Other),selector:"[other]"}]"#,
            r#""#,
        ),
    ];
    check(&code, &expected);
}

#[cfg(feature = "cross_file_elision")]
#[test]
fn lists_the_scope_of_the_module_of_the_file() {
    // The scope of the NgModule that declares the component (`LocalModuleScopeRegistry`).
    let dir = library();
    let code = compile_in(
        &dir,
        r#"
import { Component, Directive, NgModule, Pipe, forwardRef } from '@angular/core';
import { Hint, LibCmp, LibModule, MODULES, Other as Renamed } from './lib';
import { D1, DM } from 'ui';
@Directive({ selector: '[e]', standalone: false }) export class Early {}
@Component({ selector: 'a-1', template: '<i e hint inner></i><a-2/>{{ 1 | ip }}{{ 1 | own }}', standalone: false }) export class A1 {}
@Component({ selector: 'a-2', template: '<i e></i><a-2/>', standalone: false }) export class A2 {}
@Component({ selector: 'a-3', template: 'text', standalone: false }) export class A3 {}
@Component({ selector: 'a-4', template: '@defer { <i e inner></i><a-4/> } <i inner></i>', standalone: false }) export class A4 {}
@Pipe({ name: 'own', standalone: false }) export class OwnPipe { transform(v: any) { return v; } }
const CMPS = [A1, [A2, forwardRef(() => A3)]];
@NgModule({ declarations: [...CMPS, A4, OwnPipe, Early], imports: [LibModule], exports: [A1, Early] }) export class AModule {}
@Component({ selector: 'b-1', template: '<i e hint other></i><a-1/><l-c/>', standalone: false }) export class B1 {}
@NgModule({ declarations: [B1], imports: [AModule, MODULES, LibCmp, Renamed] }) export class BModule {}
@Component({ selector: 'c-1', template: '<i d1></i>{{ 1 | dp }}', standalone: false }) export class C1 {}
@NgModule({ declarations: [C1], imports: [DM] }) export class CModule {}
@Component({ selector: 'd-1', template: '<i d1></i>', standalone: false }) export class D1Cmp {}
@NgModule({ declarations: [D1Cmp], imports: [D1] }) export class DModule {}
@Component({ selector: 's-1', template: '<i e hint></i>', imports: [EModule] }) export class S1 {}
@NgModule({ imports: [AModule, Hint], exports: [AModule, Hint] }) export class EModule {}
@Component({ selector: 'n-1', template: '<i e></i>', standalone: false }) export class NoModule {}
"#,
        None,
    );
    let expected = [
        (
            "A1",
            r#"[{kind:"directive",type:i0.forwardRef(()=><./lib>.Inner),selector:"[inner]"},{kind:"directive",type:i0.forwardRef(()=><./lib>.Hint),selector:"[hint]",inputs:["aa","bb","cc","d","e"],outputs:["oo","eChange","p"],exportAs:["hint","h"]},{kind:"component",type:i0.forwardRef(()=>A2),selector:"a-2"},{kind:"directive",type:i0.forwardRef(()=>Early),selector:"[e]"},{kind:"pipe",type:i0.forwardRef(()=><./lib>.InnerPipe),name:"ip"},{kind:"pipe",type:i0.forwardRef(()=>OwnPipe),name:"own"}]"#,
            r#""#,
        ),
        (
            "A2",
            r#"[{kind:"component",type:A2,selector:"a-2"},{kind:"directive",type:Early,selector:"[e]"}]"#,
            r#""#,
        ),
        ("A3", r#""#, r#""#),
        (
            "A4",
            r#"[{kind:"directive",type:<./lib>.Inner,selector:"[inner]"}]"#,
            r#"[()=>[<./lib>.Inner,A4,Early]]"#,
        ),
        (
            "B1",
            r#"[{kind:"component",type:A1,selector:"a-1"},{kind:"directive",type:Early,selector:"[e]"},{kind:"directive",type:<./lib>.Hint,selector:"[hint]",inputs:["aa","bb","cc","d","e"],outputs:["oo","eChange","p"],exportAs:["hint","h"]},{kind:"directive",type:<./lib>.Other,selector:"[other]"},{kind:"component",type:<./lib>.LibCmp,selector:"l-c"}]"#,
            r#""#,
        ),
        (
            "C1",
            r#"[{kind:"directive",type:<ui>.D1,selector:"[d1]",inputs:["aa","bb","cc"],outputs:["oo","p"],exportAs:["d1","dd"]},{kind:"pipe",type:<ui>.DP,name:"dp"}]"#,
            r#""#,
        ),
        (
            "D1Cmp",
            r#"[{kind:"directive",type:i0.forwardRef(()=>D1),selector:"[d1]",inputs:["aa","bb","cc"],outputs:["oo","p"],exportAs:["d1","dd"]}]"#,
            r#""#,
        ),
        (
            "S1",
            r#"[{kind:"ngmodule",type:i0.forwardRef(()=>EModule)},{kind:"directive",type:i0.forwardRef(()=>Early),selector:"[e]"},{kind:"directive",type:i0.forwardRef(()=><./lib>.Hint),selector:"[hint]",inputs:["aa","bb","cc","d","e"],outputs:["oo","eChange","p"],exportAs:["hint","h"]}]"#,
            r#""#,
        ),
        ("NoModule", r#""#, r#""#),
    ];
    check(&code, &expected);
}

#[cfg(feature = "cross_file_elision")]
#[test]
fn the_pipes_come_after_the_directives_since_20_1() {
    let dir = library();
    let source = r"
import { Component } from '@angular/core';
import { LIST, PIPES } from './lib';
@Component({ selector: 'c-c', template: '<i other></i>{{ 1 | lp }}', imports: [PIPES, LIST] }) export class C {}
";
    let other = r#"{kind:"directive",type:<./lib>.Other,selector:"[other]"}"#;
    let pipe = r#"{kind:"pipe",type:<./lib>.LibPipe2,name:"lp"}"#;
    for (version, list) in [
        (AngularVersion::new(19, 2, 17), format!("[{pipe},{other}]")),
        (AngularVersion::new(20, 0, 7), format!("[{pipe},{other}]")),
        (AngularVersion::new(20, 3, 0), format!("[{other},{pipe}]")),
    ] {
        check(&compile_in(&dir, source, Some(version)), &[("C", &list, "")]);
    }
}

#[cfg(feature = "cross_file_elision")]
#[test]
fn a_class_no_module_exports_is_an_error() {
    let dir = library();
    std::fs::write(
        dir.path().join("src/private.ts"),
        "import { Directive, NgModule } from '@angular/core';
@Directive({ selector: '[p]', standalone: false }) class Private {}
@NgModule({ declarations: [Private], exports: [Private] }) export class PrivateModule {}
",
    )
    .unwrap();
    let source = |template: &str| {
        format!(
            "import {{ Component }} from '@angular/core';
import {{ PrivateModule }} from './private';
@Component({{ selector: 'c-c', template: '{template}', imports: [PrivateModule] }}) export class C {{}}
"
        )
    };
    let result = transform_in(&dir, &source("<i p></i>"), None);
    let messages: Vec<_> = result.diagnostics.iter().map(ToString::to_string).collect();
    assert_eq!(messages.len(), 1, "{messages:?}");
    let (text, file) = messages[0].split_once(" from ").unwrap();
    assert_eq!(text, "Unable to import directive Private.\n  The symbol is not exported");
    assert!(file.ends_with("private.ts."), "{file}");
    // Only what the template uses is imported.
    let code = compile_in(&dir, &source("<i q></i>"), None);
    check(&code, &[("C", r#"[{kind:"ngmodule",type:PrivateModule}]"#, "")]);
}

#[cfg(feature = "cross_file_elision")]
#[test]
fn a_class_is_imported_by_the_name_of_an_alias() {
    let dir = library();
    let package = dir.path().join("node_modules/aliased");
    std::fs::create_dir_all(&package).unwrap();
    std::fs::write(package.join("package.json"), r#"{"name": "aliased", "types": "index.d.ts"}"#)
        .unwrap();
    let index = "import * as ui from '../ui/index';
import Own = ui.DP;
export import D1 = ui.D1;
export import AliasDM = ui.DM;
export { Own as AliasDP };
";
    std::fs::write(package.join("index.d.ts"), index).unwrap();
    let module = "import { NgModule } from '@angular/core';
import { AliasDP, D1 } from 'aliased';
@NgModule({ imports: [AliasDP, D1], exports: [AliasDP, D1] }) export class AliasModule {}
";
    std::fs::write(dir.path().join("src/module.ts"), module).unwrap();
    let code = compile_in(
        &dir,
        "import { Component } from '@angular/core';
import { AliasDM, AliasDP, D1 } from 'aliased';
import { AliasModule } from './module';
@Component({ selector: 'a-1', template: '<i d1></i>{{ 1 | dp }}', imports: [AliasModule] }) export class A1 {}
@Component({ selector: 'a-2', template: '<i d1></i>{{ 1 | dp }}', imports: [AliasDM] }) export class A2 {}
@Component({ selector: 'a-3', template: '<i d1></i>{{ 1 | dp }}', imports: [AliasDP, D1] }) export class A3 {}
",
        None,
    );
    let types = [
        ("A1", r#"{kind:"ngmodule",type:AliasModule},"#, ["<aliased>.D1", "<aliased>.AliasDP"]),
        ("A2", r#"{kind:"ngmodule",type:AliasDM},"#, ["<aliased>.D1", "<aliased>.AliasDP"]),
        ("A3", "", ["D1", "AliasDP"]),
    ];
    let lists = types.map(|(_, module, [directive, pipe])| {
        format!(
            r#"[{module}{{kind:"directive",type:{directive},selector:"[d1]",inputs:["aa","bb","cc"],outputs:["oo","p"],exportAs:["d1","dd"]}},{{kind:"pipe",type:{pipe},name:"dp"}}]"#
        )
    });
    check(&code, &[0, 1, 2].map(|at| (types[at].0, lists[at].as_str(), "")));
}

#[cfg(feature = "cross_file_elision")]
#[test]
fn what_cannot_be_read_is_listed_as_one_directive_with_a_warning() {
    let dir = library();
    let source = "import { Component } from '@angular/core';
import { LIST } from './lib';
import { MISSING } from './missing';
@Component({ selector: 'c-c', template: '<i other></i>', imports: [LIST, MISSING] }) export class C {}
";
    let result = transform_in(&dir, source, None);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    let messages: Vec<_> = result.diagnostics.iter().map(ToString::to_string).collect();
    assert_eq!(messages, ["Could not read what 'MISSING' in '@Component.imports' of 'C' is."]);
    let list = r#"[{kind:"directive",type:i1.Other,selector:"[other]"},{kind:"directive",type:MISSING,selector:"*"}]"#;
    check(&result.code, &[("C", list, "")]);
}

/// The messages for a component of `src/app.ts` and its NgModule, which imports the one of
/// `src/b.ts` through `src/bm.ts`; `imports` is what `src/b.ts` and `src/c.ts` begin with.
#[cfg(feature = "cross_file_elision")]
fn cycle_errors(template: &str, imports: [&str; 2]) -> Vec<String> {
    let dir = TempDir::new().unwrap();
    std::fs::create_dir(dir.path().join("src")).unwrap();
    let write = |name: &str, text: String| {
        std::fs::write(dir.path().join("src").join(name), text).unwrap();
    };
    write(
        "b.ts",
        format!(
            "{}
import {{ Component, Pipe }} from '@angular/core';
@Component({{ selector: 'b-b', template: '', standalone: false }}) export class B {{}}
@Pipe({{ name: 'p', standalone: false }}) export class P {{ transform(v: any) {{ return v; }} }}
",
            imports[0]
        ),
    );
    write("c.ts", format!("{}\nexport const c = 1;\n", imports[1]));
    // It loads nothing, and ngtsc's graph has no declaration files.
    write("d.d.ts", "export * from './app';\nexport declare const d: 1;\n".to_string());
    write(
        "bm.ts",
        "import { NgModule } from '@angular/core';
import { B, P } from './b';
@NgModule({ declarations: [B, P], exports: [B, P] }) export class BM {}
"
        .to_string(),
    );
    let source = format!(
        "import {{ Component, NgModule }} from '@angular/core';
import {{ BM }} from './bm';
@Component({{ selector: 'a-a', template: '{template}', standalone: false }}) export class A {{}}
@NgModule({{ declarations: [A], imports: [BM] }}) export class AM {{}}
"
    );
    let result = transform_in(&dir, &source, None);
    result.diagnostics.iter().map(ToString::to_string).collect()
}

/// NG3003 of a build that can't set the scope of a component from its NgModule.
#[cfg(feature = "cross_file_elision")]
#[test]
fn an_import_that_would_close_a_cycle_is_an_error() {
    let message = "One or more import cycles would need to be created to compile this component, \
                   which is not supported by the current compiler configuration.";
    let cycles = [
        ("<b-b/>", ["import { A } from './app';", ""]),
        ("{{ 1 | p }}", ["import './app';", ""]),
        ("<b-b/>", ["import './c';", "export * from './app';"]),
        // ngtsc's graph has these, though they load nothing.
        ("<b-b/>", ["export type { A } from './app';", ""]),
        ("<b-b/>", ["export type * from './c';", "export { type A } from './app';"]),
        ("@defer { <b-b/> } @placeholder { <b-b/> }", ["import './app';", ""]),
    ];
    for (template, imports) in cycles {
        let errors = cycle_errors(template, imports);
        let [error] = &errors[..] else { panic!("{template} {imports:?}: {errors:?}") };
        assert!(error.starts_with(message), "{error}");
    }
    let none = [
        ("<b-b/>", ["import type { A } from './app';", ""]),
        ("<b-b/>", ["import { type A } from './app';", ""]),
        ("<b-b/>", ["import {} from './app';", ""]),
        ("<b-b/>", ["import './c';", ""]),
        ("<b-b/>", ["import { d } from './d';", ""]),
        ("<b-b/>", ["export * from './d';", ""]),
        ("<b-b/>", ["import './c';", "import { d } from './d';"]),
        // Nothing is imported.
        ("<i></i>", ["import './app';", ""]),
        ("@defer { <b-b/> }", ["import './app';", ""]),
    ];
    for (template, imports) in none {
        assert!(cycle_errors(template, imports).is_empty(), "{template} {imports:?}");
    }
}
