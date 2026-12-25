//! ngtsc compiles a decorated class declared in a function body, block or
//! callback like a top-level one: its definitions go on the class and its
//! metadata calls right after it, in the same scope, while the constants and
//! child template functions its compile declares go to the file top level,
//! in the file's one constant pool.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    CompilationMode, ComponentHmrUpdateInput, DtsInjectDeclaration, ResolvedResources,
    TransformOptions, TransformResult, compile_component_hmr_update,
    extract_component_resource_urls, inject_dts_declarations, transform_angular_file,
};

fn transform_with(source: &str, options: &TransformOptions) -> TransformResult {
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "test.ts", source, Some(options), None);
    assert!(!result.has_errors(), "{:?}", result.diagnostics);
    result
}

fn transform(source: &str) -> String {
    transform_with(source, &TransformOptions::default()).code
}

/// `code` without whitespace, so the emitter's line wrapping doesn't matter.
fn squash(code: &str) -> String {
    code.chars().filter(|c| !c.is_whitespace()).collect()
}

/// The names of the top-level `const`s of `code`, in order.
fn constants(code: &str) -> Vec<&str> {
    code.lines()
        .filter_map(|line| line.strip_prefix("const "))
        .filter_map(|rest| rest.split([' ', '=']).next())
        .collect()
}

/// The byte offset of `needle` in `code`.
fn offset(code: &str, needle: &str) -> usize {
    code.find(needle).unwrap_or_else(|| panic!("no {needle:?} in\n{code}"))
}

const IIFE: &str = r"
import { Component } from '@angular/core';
export const X = (() => {
  @Component({ selector: '[a]', template: '<ng-content></ng-content>', standalone: true })
  class Inner {}
  return Inner;
})();
@Component({ selector: '[a]', template: '<ng-content></ng-content>', standalone: true })
export class Outer {}
";

#[test]
fn compiles_a_component_declared_in_an_iife() {
    // ngtsc: `_c0` is declared once, after the imports, and both classes use
    // it; Inner's metadata calls stay in the arrow, before `return Inner`.
    let code = transform(IIFE);
    let squashed = squash(&code);
    assert!(!code.contains("@Component("), "{code}");
    assert_eq!(constants(&code), ["_c0"], "{code}");
    assert!(offset(&code, "const _c0") < offset(&code, "export const X"), "{code}");
    assert!(
        squashed.contains("classInner{staticɵfac=functionInner_Factory("),
        "Inner gets its definitions:\n{code}"
    );
    assert!(squashed.contains("type:Inner,selectors:[[\"\",\"a\",\"\"]],ngContentSelectors:_c0"));
    assert!(squashed.contains("type:Outer,selectors:[[\"\",\"a\",\"\"]],ngContentSelectors:_c0"));
    let metadata = offset(&code, "ɵsetClassMetadata(Inner");
    assert!(metadata < offset(&code, "return Inner;"), "{code}");
    assert!(offset(&code, "ɵsetClassDebugInfo(Inner") < offset(&code, "return Inner;"), "{code}");
}

#[test]
fn compiles_each_kind_of_decorated_class_in_a_function_block_or_callback() {
    let code = transform(
        r"
import { Component, Directive, Pipe, Injectable, NgModule } from '@angular/core';
declare const describe: any;
export function make() {
  @Directive({ selector: '[fd]', standalone: true })
  class FnDir {}
  @Pipe({ name: 'fp', standalone: true })
  class FnPipe { transform(v: any) { return v; } }
  @Injectable()
  class FnSvc {}
  @NgModule({})
  class FnMod {}
  return [FnDir, FnPipe, FnSvc, FnMod];
}
{
  @Component({ selector: 'blk', template: '<p>hi</p>', standalone: true })
  class BlockCmp {}
}
describe('x', () => {
  @Component({ selector: 'cb', template: '<p>cb</p>', standalone: true })
  class CallbackCmp {}
});
",
    );
    for decorator in ["@Component(", "@Directive(", "@Pipe(", "@Injectable(", "@NgModule("] {
        assert!(!code.contains(decorator), "{code}");
    }
    let squashed = squash(&code);
    for definition in [
        "staticɵdir=/*@__PURE__*/i0.ɵɵdefineDirective({type:FnDir",
        "staticɵpipe=/*@__PURE__*/i0.ɵɵdefinePipe({name:\"fp\",type:FnPipe",
        "staticɵprov=/*@__PURE__*/i0.ɵɵdefineInjectable({token:FnSvc",
        "staticɵmod=/*@__PURE__*/i0.ɵɵdefineNgModule({type:FnMod",
        "staticɵcmp=/*@__PURE__*/i0.ɵɵdefineComponent({type:BlockCmp",
        "staticɵcmp=/*@__PURE__*/i0.ɵɵdefineComponent({type:CallbackCmp",
    ] {
        assert!(squashed.contains(definition), "no {definition} in\n{code}");
    }
}

#[test]
fn classes_of_one_name_in_two_functions_keep_their_own_definitions() {
    // ngtsc names the second class's template functions `Tp_Template1` and
    // `Tp_Conditional_0_Template1`, all declared at the file top level.
    let code = transform(
        r"
import { Component } from '@angular/core';
export function mk() {
  @Component({ selector: 'tp', template: '@if (a) {<i>{{a}}</i>}', standalone: true })
  class Tp { a = 1; }
  return Tp;
}
export function mk2() {
  @Component({ selector: 'tp2', template: '@if (a) {<b>{{a}}</b>}', standalone: true })
  class Tp { a = 1; }
  return Tp;
}
",
    );
    let squashed = squash(&code);
    assert_eq!(squashed.matches("selectors:[[\"tp\"]]").count(), 1, "{code}");
    assert_eq!(squashed.matches("selectors:[[\"tp2\"]]").count(), 1, "{code}");
    assert!(code.contains("\nfunction Tp_Conditional_0_Template(rf,ctx)"), "{code}");
    assert!(code.contains("\nfunction Tp_Conditional_0_Template1(rf,ctx)"), "{code}");
    assert!(
        squashed.contains("selectors:[[\"tp2\"]],decls:1,vars:1,template:functionTp_Template1("),
        "{code}"
    );
    assert!(offset(&code, "Tp_Conditional_0_Template1(rf") < offset(&code, "function mk2"));
}

#[test]
fn compiles_a_class_in_a_member_before_the_class_and_declares_its_constants_first() {
    // ngtsc compiles M before O: M pools `_c0` and `_c1`, O `_c2`. All go
    // before `export class O`, past the decorator compilation removes.
    let code = transform(
        r"
import { Component } from '@angular/core';
@Component({ selector: 'o', template: '<ng-content></ng-content>', standalone: true })
export class O {
  make() {
    @Component({ selector: 'm', template: '<ng-content select=b></ng-content>', standalone: true })
    class M {}
    return M;
  }
}
",
    );
    assert_eq!(constants(&code), ["_c0", "_c1", "_c2"], "{code}");
    assert!(offset(&code, "const _c2") < offset(&code, "export class O"), "{code}");
    assert!(!code.contains("@Component("), "{code}");
    let squashed = squash(&code);
    assert!(squashed.contains("type:M,selectors:[[\"m\"]],ngContentSelectors:_c1"), "{code}");
    assert!(squashed.contains("i0.ɵɵprojectionDef(_c0)"), "{code}");
    assert!(squashed.contains("type:O,selectors:[[\"o\"]],ngContentSelectors:_c2"), "{code}");
}

/// Checks that every string of `expected` is in `code`, both without
/// whitespace.
fn assert_contains_all(code: &str, expected: &[&str]) {
    let squashed = squash(code);
    for expected in expected {
        assert!(squashed.contains(&squash(expected)), "{expected} in\n{code}");
    }
}

#[test]
fn folds_the_enclosing_bindings_a_nested_class_reads() {
    // ngtsc's checker resolves each name from where it's written: `sel` is
    // the function's, `viaTop` still reads the file's.
    let code = transform(
        r"
import { Component, Directive, HostBinding, Input, ViewChild } from '@angular/core';
const sel = 'top';
const viaTop = sel + '-x';
export function f() {
  const sel = 'local';
  @Component({ selector: sel, template: '' })
  class Shadowed {}
  const tpl = '<b>x</b>';
  @Component({ selector: viaTop, template: tpl, styles: [`.a{color:${sel}}`] })
  class LocalTemplate {}
  {
    const inner = { alias: 'al', transform: (v: any) => v };
    const q = 'qq', hb = 'id';
    @Directive({ selector: `[${sel}]`, inputs: [{ name: 'a', ...inner }] })
    class D { a: any; @ViewChild(q) x: any; @HostBinding(hb) y: any; @Input({ alias: sel }) z: any; }
  }
  return [Shadowed, LocalTemplate];
}
",
    );
    assert!(!code.contains("@Component(") && !code.contains("@Directive("), "{code}");
    assert_contains_all(
        &code,
        &[
            "type:Shadowed,selectors:[[\"local\"]]",
            "type:LocalTemplate,selectors:[[\"top-x\"]],decls:2",
            "styles:[\".a[_ngcontent-%COMP%]{color:local}\"]",
            "const _c0 = [\"qq\"];",
            "type:D,selectors:[[\"\",\"local\",\"\"]]",
            "i0.ɵɵdomProperty(\"id\",ctx.y)",
            "inputs:{a:[2,\"al\",\"a\",(v)=>v],z:[0,\"local\",\"z\"]}",
        ],
    );
}

#[test]
fn finds_the_bindings_of_every_kind_of_scope() {
    let code = transform(
        r"
import { Component } from '@angular/core';
export function f() {
  @Component({ selector: s1, template: '' }) class A {}
  if (1) { var s1 = 'hoisted'; }
  switch (1 as number) { case 1: const s3 = 's3'; break; case 2: @Component({ selector: s3, template: '' }) class C {} }
  const { s4, a: [s5] } = { s4: 'four', a: ['five'] };
  @Component({ selector: s4, template: s5 }) class D {}
  function g() { return 'x'; }
  @Component({ selector: g(), template: '' }) class E {}
  class Holder {
    static tpl = 'hold';
    m() { const s6 = 'six'; @Component({ selector: s6, template: Holder.tpl }) class G {} }
    static { const s7 = 'seven'; @Component({ selector: s7, template: '' }) class H {} }
  }
  const cb = (s8 = 'eight') => { const s9 = 'nine'; @Component({ selector: s9, template: Holder.tpl }) class J {} };
}
",
    );
    assert!(!code.contains("@Component("), "{code}");
    assert_contains_all(
        &code,
        &[
            "type:A,selectors:[[\"hoisted\"]]",
            "type:C,selectors:[[\"s3\"]]",
            "type:D,selectors:[[\"four\"]],decls:1",
            "i0.ɵɵtext(0,\"five\")",
            "type:E,selectors:[[\"x\"]]",
            "type:G,selectors:[[\"six\"]],decls:1",
            "type:H,selectors:[[\"seven\"]]",
            "type:J,selectors:[[\"nine\"]],decls:1",
            "i0.ɵɵtext(0,\"hold\")",
        ],
    );
}

#[test]
fn reports_what_a_nested_class_cannot_fold() {
    let source = r"
import { Component, Directive } from '@angular/core';
export function f<T>(param: string) {
  interface Loc {}
  const enum CE { A }
  let x;
  @Component({ selector: param, template: '' }) class A {}
  @Component({ selector: 'b', template: param }) class B {}
  @Component({ selector: 'c', template: '' }) class C { constructor(a: Loc) {} }
  @Component({ selector: 'd', template: '' }) class D { constructor(a: T) {} }
  @Component({ selector: 'e', template: '' }) class E { constructor(a: CE) {} }
  @Component({ selector: 'g', template: x as any }) class G {}
  @Directive({ selector: 'h', inputs: param as any }) class H {}
  for (const s of ['a']) { @Component({ selector: 'i', template: s }) class I {} }
  try {} catch (e) { @Directive({ selector: 'j', exportAs: e as any }) class J {} }
}
";
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, "test.ts", source, None, None);
    let errors: Vec<_> = result
        .diagnostics
        .iter()
        .map(|d| {
            let labels = d.labels.iter().skip(1).map(|label| {
                let start = label.offset() as usize;
                let span = start..start + label.len() as usize;
                (&source[span], label.label().unwrap_or_default())
            });
            (d.message.lines().collect::<Vec<_>>().join("|"), labels.collect::<Vec<_>>())
        })
        .collect();
    let declared = vec![("param", "Reference is declared here.")];
    let no_value = |name, declaration| {
        vec![
            (name, "This type does not have a value, so it cannot be used as injection token."),
            (declaration, "The type is declared here."),
        ]
    };
    let no_token = |class| {
        format!(
            "No suitable injection token for parameter 'a' of class '{class}'. \
             Find more at https://angular.dev/errors/NG2003"
        )
    };
    let undefined = |name| format!("{name} must be a string Value is of type 'undefined'.");
    let expected = [
        (
            "selector must be a string Value is a reference to 'param'.".to_string(),
            declared.clone(),
        ),
        (
            "template must be a string Value is a reference to 'param'.".to_string(),
            declared.clone(),
        ),
        (no_token("C"), no_value("Loc", "interface Loc {}")),
        (no_token("D"), no_value("T", "T")),
        (no_token("E"), no_value("CE", "const enum CE { A }")),
        (undefined("template"), vec![]),
        (
            "Failed to resolve @Directive.inputs to an array Value is a reference to 'param'."
                .to_string(),
            declared,
        ),
        (undefined("template"), vec![]),
        (undefined("exportAs"), vec![]),
    ];
    assert_eq!(errors, expected);
}

#[test]
fn injects_a_local_class_that_shadows_an_import() {
    // ngtsc injects the local LSvc, not the imported one.
    let source = r"
import { Component, Injectable } from '@angular/core';
import { LSvc } from './svc';
export const G = LSvc;
export function f() {
  @Injectable() class LSvc {}
  @Injectable() class Own {}
  @Component({ selector: 'x', template: '', standalone: true, providers: [Own] })
  class A { constructor(s: LSvc, o: Own) {} }
  return A;
}
";
    for compilation_mode in [CompilationMode::Full, CompilationMode::Partial] {
        let code =
            transform_with(source, &TransformOptions { compilation_mode, ..Default::default() })
                .code;
        assert!(!code.contains("i1.LSvc"), "{code}");
        assert!(!code.contains("@Component(") && !code.contains("@Injectable()"), "{code}");
        let deps = match compilation_mode {
            CompilationMode::Full => {
                "(__ngFactoryType__||A)(i0.ɵɵdirectiveInject(LSvc),i0.ɵɵdirectiveInject(Own))"
            }
            CompilationMode::Partial => "deps:[{token:LSvc},{token:Own}]",
        };
        assert_contains_all(&code, &[deps, "()=>[{type:LSvc},{type:Own}]"]);
    }
}

/// ngtsc 22.3.4 names the class itself, and finds no error.
#[test]
fn a_nested_class_that_names_itself_is_not_the_files_binding_of_that_name() {
    let source = r"
import { Component, Optional, Pipe, SkipSelf, forwardRef } from '@angular/core';
import { Tree } from './dep';
export const used = Tree;
@Pipe({ name: 'p', standalone: false }) export class Node {}
export function make() {
  @Component({ selector: 't-t', template: '' })
  class Tree { constructor(@Optional() @SkipSelf() parent: Tree) {} }
  @Component({ selector: 'n-n', template: '', imports: [forwardRef(() => Node)] })
  class Node {}
  @Component({ selector: 's-s', template: Own.tpl })
  class Own { static tpl = '<b></b>'; }
  return [Tree, Node, Own];
}
";
    for compilation_mode in [CompilationMode::Full, CompilationMode::Partial] {
        let code =
            transform_with(source, &TransformOptions { compilation_mode, ..Default::default() })
                .code;
        assert!(!code.contains("i1."), "{code}");
        assert_contains_all(
            &code,
            match compilation_mode {
                CompilationMode::Full => &[
                    "(__ngFactoryType__||Tree)(i0.ɵɵdirectiveInject(Tree,12))",
                    "()=>[{type:Tree,decorators:",
                    "i0.ɵɵdomElement(0,\"b\")",
                ],
                CompilationMode::Partial => &[
                    "deps:[{token:Tree,optional:true,skipSelf:true}]",
                    "()=>[{type:Tree,decorators:",
                    "template:\"<b></b>\"",
                ],
            },
        );
    }
}

#[test]
fn names_of_one_function_are_not_seen_in_another() {
    // Both classes have a scope of their own. What `one` declares hides the
    // file's `PREFIX` and `Service` in it, and in what is nested in it, only.
    let code = transform(
        r"
import { Component } from '@angular/core';
import { Service } from './service';
const PREFIX = 'file';
export function one() {
  const PREFIX = 'one';
  class Service {}
  const nested = () => {
    const name = 'inner';
    @Component({ selector: `${PREFIX}-${name}`, template: '' })
    class Inner { constructor(service: Service) {} }
    return Inner;
  };
  return nested;
}
export function two() {
  const name = 'two';
  @Component({ selector: `${PREFIX}-${name}`, template: '' })
  class Other { constructor(service: Service) {} }
  return Other;
}
",
    );
    assert_contains_all(
        &code,
        &[
            "type: Inner,selectors: [[\"one-inner\"]]",
            "new (__ngFactoryType__ || Inner)(i0.ɵɵdirectiveInject(Service))",
            "type: Other,selectors: [[\"file-two\"]]",
            "new (__ngFactoryType__ || Other)(i0.ɵɵdirectiveInject(i1.Service))",
        ],
    );
}

#[test]
fn compiles_a_nested_class_with_lists_of_the_function() {
    let code = transform(
        r"
import { Component, Directive, InjectionToken, Input, NgModule, model, viewChild } from '@angular/core';
export function f() {
  const TOK = new InjectionToken<string>('t');
  const PROVS = [{ provide: TOK, useValue: 'x' }];
  @Directive({ selector: '[hd]' }) class HD {}
  const NAME = 'nm';
  @Component({ selector: 'a-a', template: '', providers: PROVS, viewProviders: [PROVS], hostDirectives: [HD], host: { [NAME]: 'q' } })
  class A { v = viewChild(NAME); m = model(1, { alias: 'al' }); }
  @NgModule({ providers: PROVS }) class M {}
  function tr(v: number) { return v; }
  @Directive({ selector: '[b]', inputs: [{ name: 'x', transform: tr }] })
  class B { x: any; }
  return [A, M, B];
}
",
    );
    assert_contains_all(
        &code,
        &[
            "type:A,selectors:[[\"a-a\"]]",
            "hostAttrs:[\"nm\",\"q\"]",
            "features:[i0.ɵɵProvidersFeature(PROVS,[PROVS]),i0.ɵɵHostDirectivesFeature([HD])]",
            "i0.ɵɵdefineInjector({providers:PROVS})",
            "type:B,selectors:[[\"\",\"b\",\"\"]],inputs:{x:[2,\"x\",\"x\",tr]}",
        ],
    );
}

#[test]
fn compiles_the_classes_of_a_namespace_with_its_bindings() {
    // The second body of `NS` sees what the first one exports.
    let source = r"
import { Component, Directive } from '@angular/core';
const sel = 'top';
export namespace NS {
  const sel = 'nsel';
  export const tpl = '<i></i>';
  export class Svc {}
  @Component({ selector: sel, template: tpl }) export class A { constructor(a: Svc) {} }
  @Directive({ selector: '[x]', providers: [Svc], exportAs: sel }) export class B {}
}
export namespace NS {
  @Component({ selector: 'c-c', template: tpl }) export class C {}
}
";
    let result = transform_with(source, &TransformOptions::default());
    assert_contains_all(
        &result.code,
        &[
            "(__ngFactoryType__||A)(i0.ɵɵdirectiveInject(Svc))",
            "type:A,selectors:[[\"nsel\"]],decls:1",
            "type:B,selectors:[[\"\",\"x\",\"\"]],exportAs:[\"nsel\"],features:[i0.ɵɵProvidersFeature([Svc])]",
            "type:C,selectors:[[\"c-c\"]],decls:1",
        ],
    );
    let members: Vec<_> = result
        .dts_declarations
        .iter()
        .map(|d| (d.class_name.as_str(), d.members.as_str()))
        .collect();
    assert!(members[0].1.contains("i0.ɵɵComponentDeclaration<A, \"nsel\", never"), "{members:?}");
    assert!(
        members[1].1.contains("i0.ɵɵDirectiveDeclaration<B, \"[x]\", [\"nsel\"]"),
        "{members:?}"
    );
}

#[test]
fn declares_the_constants_of_a_nested_class_after_the_imports() {
    // `make` runs before its statement: ngtsc declares `_c0` after the
    // imports, so `M`'s `ngContentSelectors` doesn't read it in its TDZ.
    let code = transform(
        r"
import { Component } from '@angular/core';
export const Made = make();
function make() {
  @Component({ selector: 'm', template: '<ng-content></ng-content>', standalone: true })
  class M {}
  return M;
}
",
    );
    assert_eq!(constants(&code), ["_c0"], "{code}");
    assert!(offset(&code, "import * as i0") < offset(&code, "const _c0"), "{code}");
    assert!(offset(&code, "const _c0") < offset(&code, "export const Made"), "{code}");
}

#[test]
fn declares_a_constant_a_nested_class_shares_with_an_earlier_class_after_the_imports() {
    // `B` reuses the `_c0` that `A` pooled first; `make` runs before `A`'s
    // statement, so `_c0` goes after the imports, as in ngtsc.
    let code = transform(
        r"
import { Component } from '@angular/core';
export const Made = make();
@Component({ selector: 'a-a', template: '<ng-content></ng-content>' })
export class A {}
function make() {
  @Component({ selector: 'b-b', template: '<ng-content></ng-content>' })
  class B {}
  return B;
}
",
    );
    assert_eq!(constants(&code), ["_c0"], "{code}");
    assert!(offset(&code, "import * as i0") < offset(&code, "const _c0"), "{code}");
    assert!(offset(&code, "const _c0") < offset(&code, "export const Made"), "{code}");
    assert_eq!(squash(&code).matches("ngContentSelectors:_c0").count(), 2, "{code}");
}

#[test]
fn compiles_a_nested_class_referencing_its_own_or_local_classes() {
    let code = transform(
        r"
import { Component, forwardRef, InjectionToken } from '@angular/core';
const T = new InjectionToken('t');
export function f() {
  @Component({ selector: 'h', template: '', standalone: true })
  class Helper {}
  @Component({
    selector: 'sf',
    template: '<h></h>',
    standalone: true,
    imports: [Helper],
    providers: [{ provide: T, useExisting: forwardRef(() => Sf) }, { provide: 'x', useFactory: (a: any) => a, deps: [T] }],
  })
  class Sf {}
  return Sf;
}
",
    );
    assert!(!code.contains("@Component("), "{code}");
    let squashed = squash(&code);
    assert!(squashed.contains("useExisting:forwardRef(()=>Sf)"), "{code}");
    assert!(squashed.contains("i0.ɵɵgetComponentDepsFactory(Sf,[Helper])"), "{code}");
}

#[test]
fn compiles_a_nested_class_in_partial_mode() {
    let options =
        TransformOptions { compilation_mode: CompilationMode::Partial, ..Default::default() };
    let code = transform_with(IIFE, &options).code;
    let squashed = squash(&code);
    assert!(!code.contains("@Component("), "{code}");
    assert!(squashed.contains("classInner{staticɵfac=i0.ɵɵngDeclareFactory("), "{code}");
    assert!(squashed.contains("staticɵcmp=i0.ɵɵngDeclareComponent({"), "{code}");
    assert!(offset(&code, "ɵɵngDeclareClassMetadata(") < offset(&code, "return Inner;"), "{code}");
}

#[test]
fn keeps_the_default_import_a_nested_factory_injects() {
    // ngtsc: `i0.ɵɵdirectiveInject(Svc)` names the default import as written.
    let code = transform(
        r"
import { Component } from '@angular/core';
import Svc from './svc';
export function mk() {
  @Component({ selector: 'ct', template: '', standalone: true })
  class Ct { constructor(s: Svc) {} }
  return Ct;
}
",
    );
    assert!(code.contains("import Svc from './svc';"), "{code}");
    assert!(code.contains("i0.ɵɵdirectiveInject(Svc)"), "{code}");
}

#[test]
fn leaves_a_nested_class_out_of_the_dts() {
    let result = transform_with(IIFE, &TransformOptions::default());
    let classes: Vec<_> = result.dts_declarations.iter().map(|d| d.class_name.as_str()).collect();
    assert_eq!(classes, ["Outer"]);
}

#[test]
fn reads_and_updates_the_template_of_a_nested_class() {
    let source = r"
import { Component } from '@angular/core';
export function f() {
  @Component({ selector: 'n', templateUrl: './n.html', standalone: true })
  class N {}
  return N;
}
";
    let allocator = Allocator::default();
    let urls = extract_component_resource_urls(&allocator, "/app/n.ts", source, None);
    assert_eq!(urls.template_urls, ["./n.html"]);

    let resources = ResolvedResources {
        templates: std::iter::once(("./n.html".to_owned(), "<i>new</i>".to_owned())).collect(),
        styles: std::collections::HashMap::default(),
    };
    let input = ComponentHmrUpdateInput { class_name: "N", ..Default::default() };
    let update = compile_component_hmr_update(
        &allocator,
        "/app/n.ts",
        source,
        &input,
        None,
        Some(&resources),
    );
    assert!(update.diagnostics.is_empty(), "{:?}", update.diagnostics);
    assert!(update.module.is_some());
    assert!(update.template_js.contains("\"i\""), "{}", update.template_js);
}

#[test]
fn compiles_two_nested_classes_of_one_name_without_hmr() {
    // HMR finds a component by `{path}@{name}`, which names neither `Tp`: an
    // update for one would replace the other's template too.
    let source = r"
import { Component } from '@angular/core';
export function a() {
  @Component({ selector: 'a', template: '<i>a</i>', standalone: true })
  class Tp {}
  return Tp;
}
export function b() {
  @Component({ selector: 'b', template: '<b>b</b>', standalone: true })
  class Tp {}
  return Tp;
}
@Component({ selector: 'c', template: '<u>c</u>', standalone: true })
export class Other {}
";
    let result = transform_with(source, &TransformOptions { hmr: true, ..Default::default() });
    let code = &result.code;
    assert_eq!(code.matches("ɵɵdefineComponent({type:Tp,").count(), 2, "{code}");
    assert!(!code.contains("Tp_HmrLoad"), "{code}");
    assert!(code.contains("Other_HmrLoad"), "{code}");
    assert!(!result.template_updates.keys().any(|id| id.ends_with("@Tp")), "{code}");

    let allocator = Allocator::default();
    let input = ComponentHmrUpdateInput { class_name: "Tp", ..Default::default() };
    let update = compile_component_hmr_update(&allocator, "test.ts", source, &input, None, None);
    assert!(update.module.is_none());
}

#[test]
fn finds_no_signal_input_behind_a_shadowing_function() {
    // `make`'s `input` shadows the imported one: ngtsc sees no signal input on
    // `C` (only on `D`).
    let code = transform(
        r"
import { Component, input } from '@angular/core';
export function make(input: (n: number) => number) {
  @Component({ selector: 'c-c', template: '' })
  class C { value = input(0); other = input.required(); }
  return C;
}
@Component({ selector: 'd-d', template: '' })
export class D { v = input(1); }
",
    );
    assert!(!code.contains("@Component("), "{code}");
    assert_contains_all(
        &code,
        &[
            "type:C,selectors:[[\"c-c\"]],decls:0",
            "type:D,selectors:[[\"d-d\"]],inputs:{v:[1,\"v\"]}",
        ],
    );
}

#[test]
fn compiles_a_nested_class_reading_enclosing_bindings_without_hmr() {
    // An update of `A`, `C` or `D` could not read `sel`, `L` or `S`.
    let source = r"
import { Component, Directive, Injectable } from '@angular/core';
export function f() {
  const sel = 'local';
  @Directive({ selector: '[l]' }) class L {}
  @Injectable() class S {}
  @Component({ selector: sel, template: '' }) class A {}
  @Component({ selector: 'b-b', template: '' }) class B {}
  @Component({ selector: 'c-c', template: '<b l></b>', imports: [L] }) class C {}
  @Component({ selector: 'd-d', template: '' }) class D { constructor(s: S) {} }
  return [A, B, C, D];
}
";
    let result = transform_with(source, &TransformOptions { hmr: true, ..Default::default() });
    let code = &result.code;
    assert!(squash(code).contains("type:A,selectors:[[\"local\"]]"), "{code}");
    for name in ["A", "C", "D"] {
        assert!(!code.contains(&format!("{name}_HmrLoad")), "{code}");
        let allocator = Allocator::default();
        let input = ComponentHmrUpdateInput { class_name: name, ..Default::default() };
        let update =
            compile_component_hmr_update(&allocator, "test.ts", source, &input, None, None);
        assert!(update.module.is_none(), "{:?}", update.module);
    }
    assert!(code.contains("B_HmrLoad"), "{code}");
}

const NAMESPACES: &str = r"
import { Component, Injectable, NgModule } from '@angular/core';
export namespace NS {
  @Component({ selector: 'n-n', template: '<ng-content select=x></ng-content>' })
  export class N {}
  @Component({ selector: 'm-m', template: '<i></i>' })
  class M {}
  export const used = M;
}
namespace Inner.Deep {
  @Injectable()
  export class S {}
  @NgModule({ imports: [] })
  export class Mod {}
}
namespace WithFn {
  export function make() {
    @Component({ selector: 'q-q', template: '<q></q>' })
    class Q {}
    return Q;
  }
}
declare namespace Ambient {
  @Component({ selector: 'z-z', template: '' })
  class Z {}
}
";

#[test]
fn compiles_a_namespace_member_without_statements_after_it() {
    // ngtsc compiles a `namespace` member and hoists its constants, but only
    // adds statements after a class in a block or the file: no metadata or
    // debug info for `N`, `M`, `S` and `Mod`, while `Q`, in a function, gets
    // them. An ambient namespace is left alone.
    let result = transform_with(NAMESPACES, &TransformOptions::default());
    let code = &result.code;
    let squashed = squash(code);
    assert_eq!(constants(code), ["_c0", "_c1"], "{code}");
    assert!(offset(code, "const _c0") < offset(code, "export namespace NS"), "{code}");
    for name in ["N", "M", "S", "Mod", "Q"] {
        assert!(squashed.contains(&format!("{name}_Factory")), "{name}: {code}");
    }
    assert!(squashed.contains("ɵɵdefineNgModule({type:Mod"), "{code}");
    assert!(code.contains("@Component({ selector: 'z-z'"), "{code}");
    assert_eq!(code.matches("ɵsetClassMetadata(").count(), 1, "{code}");
    assert!(code.contains("ɵsetClassMetadata(Q,"), "{code}");
    assert_eq!(code.matches("ɵsetClassDebugInfo(").count(), 1, "{code}");
    assert!(!code.contains("ɵɵsetNgModuleScope"), "{code}");
    // A namespace member is in the `.d.ts`, under its dotted name; a class in
    // a function is not.
    let dts: Vec<_> = result.dts_declarations.iter().map(|d| d.class_name.as_str()).collect();
    assert_eq!(dts, ["NS.N", "NS.M", "Inner.Deep.S", "Inner.Deep.Mod"]);

    let partial = TransformOptions {
        compilation_mode: CompilationMode::Partial,
        ..TransformOptions::default()
    };
    let code = transform_with(NAMESPACES, &partial).code;
    assert_eq!(code.matches("ɵɵngDeclareClassMetadata(").count(), 1, "{code}");
    assert!(squash(&code).contains("ɵɵngDeclareClassMetadata({minVersion"), "{code}");
}

/// A `var` in a block belongs to the namespace body or file around it, not to
/// a function between them.
#[test]
fn finds_the_vars_in_the_blocks_of_a_namespace_or_file() {
    let code = transform(
        r"
import { Component } from '@angular/core';
import { sel } from './sel';
if (globalThis.x) { var top = 'top-block'; } else { var top = 'second'; }
for (var i = 0, name = 'loop'; i < 1; i++) { let name = 'inner'; }
@Component({ selector: top, template: '' }) export class A {}
@Component({ selector: name, template: '' }) export class B {}
export namespace N {
  { var sel = 'nested'; }
  try { for (var { a: [obj] } = { a: ['destructured'] }; ; ) { break; } } catch {}
  function f() { var top = 'of-the-function'; }
  @Component({ selector: sel, template: '' }) export class C {}
  @Component({ selector: obj, template: '' }) export class D {}
  @Component({ selector: top, template: '' }) export class E {}
}
",
    );
    assert_contains_all(
        &code,
        &[
            "type:A,selectors:[[\"top-block\"]]",
            "type:B,selectors:[[\"loop\"]]",
            "type:C,selectors:[[\"nested\"]]",
            "type:D,selectors:[[\"destructured\"]]",
            "type:E,selectors:[[\"top-block\"]]",
        ],
    );
}

/// ngtsc adds no statement in a `namespace` or `case` clause, the scope of an
/// NgModule included: its components list what they use. Here a component
/// looks its scope up when it runs, so that statement is needed.
#[test]
fn an_ng_module_in_a_namespace_or_case_clause_has_its_scope() {
    let source = r"
import { Component, NgModule } from '@angular/core';
import { ModA } from './a';
export namespace NS {
  @Component({ selector: 'c-c', template: '<a-a />', standalone: false })
  export class C {}
  @NgModule({ id: 'm', declarations: [C, Late], exports: [ModA] })
  export class M {}
  @Component({ selector: 'l-l', template: '', standalone: false })
  export class Late {}
  @NgModule({ id: 'n' })
  export class Empty {}
}
export function make(n: number) {
  switch (n) {
    default:
      @NgModule({ exports: [ModA] })
      class S {}
      return S;
  }
}
";
    let code = transform(source);
    let squashed = squash(&code);
    assert!(
        squashed.contains(
            "imports:[ModA]});}(function(){i0.ɵɵsetNgModuleScope(M,{\
             declarations:()=>[C,Late],exports:()=>[ModA]});})();exportclassLate{"
        ),
        "{code}"
    );
    assert!(
        squashed.contains(
            "imports:[ModA]});}(function(){i0.ɵɵsetNgModuleScope(S,{exports:[ModA]});})();returnS;"
        ),
        "{code}"
    );
    assert_eq!(code.matches("ɵɵsetNgModuleScope").count(), 2, "{code}");
    assert!(!code.contains("ɵsetClassMetadata"), "{code}");
    assert!(!code.contains("ɵɵregisterNgModuleType"), "{code}");
}

/// `ModA` is `NS.ModA` in the body of `NS` that doesn't declare it. ngtsc 22.3.0
/// writes a bare `ModA` in `ɵmod`, which throws when the file runs.
#[test]
fn an_ng_module_lists_what_another_body_of_its_namespace_exports() {
    let source = r"
import { Component, NgModule, forwardRef } from '@angular/core';
export namespace NS {
  @NgModule({}) export class ModA {}
  @Component({ selector: 'c-c', template: '', standalone: false }) export class C {}
  export const LIST = [ModA];
}
export namespace NS {
  @NgModule({}) export class ModB {}
  @NgModule({
    declarations: [C],
    imports: [ModA, ModB],
    exports: [LIST, ModB, forwardRef(() => ModA)],
    bootstrap: [C],
  })
  export class M {}
}
";
    let code = transform(source);
    assert_contains_all(
        &code,
        &[
            "ɵmod=/*@__PURE__*/i0.ɵɵdefineNgModule({type:M,bootstrap:()=>[NS.C]})",
            "ɵɵsetNgModuleScope(M,{declarations:()=>[NS.C],imports:()=>[NS.ModA,ModB],exports:()=>[NS.LIST,ModB,NS.ModA]})",
        ],
    );
    let partial =
        TransformOptions { compilation_mode: CompilationMode::Partial, ..Default::default() };
    assert_contains_all(
        &transform_with(source, &partial).code,
        &["type:M,bootstrap:()=>[NS.C],declarations:()=>[NS.C],imports:()=>[NS.ModA,ModB],\
           exports:()=>[NS.LIST,ModB,NS.ModA]})"],
    );
}

/// ngtsc 22.3.4 reads `M` and `S` as `NS.M` and `NS.S`, not as the classes of
/// the file, and finds no error. `NS.M` is declared after `Mod`, so the list is
/// in a function, as ngtsc has it (`() => [M]`, which has no `M` to read).
#[test]
fn what_another_body_of_a_namespace_exports_hides_the_files_binding() {
    let source = r"
import { Component, Injectable, NgModule } from '@angular/core';
@Component({ selector: 'm-m', template: '', standalone: false }) export class M {}
@Injectable() export class S {}
export namespace NS {
  @Component({ selector: 'c-c', template: '', imports: [M] }) export class C { constructor(s: S) {} }
  @NgModule({ imports: [M] }) export class Mod {}
  export function f() { @Component({ selector: 'd-d', template: '', imports: [M] }) class D {} }
}
export namespace NS {
  @NgModule({}) export class M {}
  export class S {}
}
";
    let code = transform(source);
    assert_contains_all(
        &code,
        &[
            "(__ngFactoryType__||C)(i0.ɵɵdirectiveInject(NS.S))",
            "i0.ɵɵsetNgModuleScope(Mod,{imports:()=>[NS.M]})",
        ],
    );
    let partial =
        TransformOptions { compilation_mode: CompilationMode::Partial, ..Default::default() };
    assert_contains_all(
        &transform_with(source, &partial).code,
        &["deps:[{token:NS.S}]", "type:Mod,imports:()=>[NS.M]})"],
    );
}

/// ngtsc 22.3.4 leaves the directives, pipes and declared components out of
/// `ɵinj`, wherever they are declared: written there, `Late` and `D` would be
/// read before they exist.
#[test]
fn the_injector_of_a_nested_ng_module_has_no_directives() {
    let source = r"
import { Component, Directive, NgModule, Pipe, forwardRef } from '@angular/core';
@NgModule({ providers: [] }) export class Top {}
export namespace NS {
  @NgModule({}) export class Same {}
  @NgModule({ declarations: [D, C], imports: [Top, Late, Same], exports: [D, C, Same] })
  export class M {}
  @Directive({ selector: '[s]' }) export class Late {}
}
export namespace NS {
  @Directive({ selector: '[d]', standalone: false }) export class D {}
  @Component({ selector: 'c-c', template: '', standalone: false }) export class C {}
}
export function f() {
  const LIST = [forwardRef(() => P), forwardRef(() => S)];
  @NgModule({ imports: [LIST, Top], exports: LIST }) class Mod {}
  @Pipe({ name: 'p' }) class P {}
  @Component({ selector: 's-s', template: '' }) class S {}
  return Mod;
}
";
    let partial =
        TransformOptions { compilation_mode: CompilationMode::Partial, ..Default::default() };
    for (options, call) in [
        (TransformOptions::default(), "i0.ɵɵdefineInjector({"),
        (partial, "i0.ɵɵngDeclareInjector({"),
    ] {
        let code = squash(&transform_with(source, &options).code);
        let imports: Vec<&str> = code
            .split(call)
            .skip(1)
            .map(|rest| rest.split("})").next().unwrap())
            .map(|injector| injector.split_once("imports:").map_or("", |(_, imports)| imports))
            .collect();
        assert_eq!(imports, ["", "", "[Top,Same,Same]", "[Top]"], "{code}");
    }
}

/// ngtsc 22.3.0, partial: `ɵmod` lists `nsA.ModA`, and the `.d.ts` has
/// `[typeof i1.ModA]`.
#[cfg(feature = "cross_file_elision")]
#[test]
fn an_ng_module_in_a_namespace_reads_the_imports_of_the_file() {
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(
        dir.path().join("a.ts"),
        "import { NgModule } from '@angular/core';\n@NgModule({}) export class ModA {}\n\
         export const LIST = [ModA];",
    )
    .unwrap();
    let path = dir.path().join("main.ts");
    let source = r"
import { NgModule } from '@angular/core';
import * as nsA from './a';
import { LIST, ModA } from './a';
export const used = ModA;
export namespace NS {
  @NgModule({ exports: [nsA.ModA] }) export class M1 {}
  @NgModule({ exports: [...LIST] }) export class M2 {}
}
export namespace Other {
  @NgModule({}) export class ModA {}
  @NgModule({ exports: [ModA] }) export class M3 {}
}
";
    std::fs::write(&path, source).unwrap();
    let compile = |compilation_mode| {
        let options = TransformOptions {
            compilation_mode,
            resolve_imported_values: true,
            base_dir: Some(dir.path().to_path_buf()),
            ..Default::default()
        };
        let allocator = Allocator::default();
        let path = path.to_str().unwrap();
        let result = transform_angular_file(&allocator, path, source, Some(&options), None);
        assert!(!result.has_errors(), "{:?}", result.diagnostics);
        result
    };
    let partial = compile(CompilationMode::Partial);
    let code = squash(&partial.code);
    assert!(code.contains("ngImport:i0,type:M1,exports:[i1.ModA]}"), "{}", partial.code);
    assert!(code.contains("ngImport:i0,type:M2,exports:[i1.ModA]}"), "{}", partial.code);
    assert!(code.contains("ngImport:i0,type:M3,exports:[ModA]}"), "{}", partial.code);
    let members: Vec<_> = partial.dts_declarations.iter().map(|d| d.members.as_str()).collect();
    for (name, members) in ["M1", "M2"].iter().zip(&members) {
        let expected = format!("ɵɵNgModuleDeclaration<{name}, never, never, [typeof i1.ModA]>");
        assert!(members.contains(&expected), "{members}");
    }
    let full = compile(CompilationMode::Full);
    let code = squash(&full.code);
    assert!(code.contains("ɵɵsetNgModuleScope(M1,{exports:[i1.ModA]})"), "{}", full.code);
    assert!(code.contains("ɵɵsetNgModuleScope(M3,{exports:[ModA]})"), "{}", full.code);
}

#[test]
fn compiles_a_namespace_member_without_hmr() {
    // Its HMR initializer would go after the class, where ngtsc adds nothing.
    let result = transform_with(NAMESPACES, &TransformOptions { hmr: true, ..Default::default() });
    let code = &result.code;
    assert!(!code.contains("N_HmrLoad") && !code.contains("M_HmrLoad"), "{code}");
    assert!(code.contains("Q_HmrLoad"), "{code}");
    assert_eq!(result.template_updates.keys().collect::<Vec<_>>(), ["test.ts@Q"]);

    let allocator = Allocator::default();
    let input = ComponentHmrUpdateInput { class_name: "N", ..Default::default() };
    let update =
        compile_component_hmr_update(&allocator, "test.ts", NAMESPACES, &input, None, None);
    assert!(update.module.is_none());
}

const NAMESPACE_SHADOWS: &str = r"
import { Component, Pipe } from '@angular/core';
export namespace NS {
  @Pipe({ name: 'p' })
  export class App { transform(v: any) { return v; } }
}
@Component({ selector: 'app', template: 'top' })
export class App {}
export namespace A {
  @Component({ selector: 'a-x', template: 'a' })
  export class X {}
}
export namespace B.C {
  @Component({ selector: 'c-x', template: 'c' })
  export class X {}
}
";

#[test]
fn injects_a_namespace_member_into_its_own_dts_class() {
    // ngtsc's `.d.ts` gives each class its own members, though `App` and `X`
    // name two classes each.
    let partial =
        TransformOptions { compilation_mode: CompilationMode::Partial, ..Default::default() };
    let result = transform_with(NAMESPACE_SHADOWS, &partial);
    let dts = "export declare namespace NS {
    class App {
        transform(v: any): any;
    }
}
export declare class App {
}
export declare namespace A {
    class X {
    }
}
export declare namespace B.C {
    class X {
    }
}
";
    let declarations: Vec<_> = result
        .dts_declarations
        .into_iter()
        .map(|d| DtsInjectDeclaration {
            class_name: d.class_name,
            members: d.members,
            namespace_imports: d.namespace_imports.into_iter().collect(),
            source_file: None,
        })
        .collect();
    let out = inject_dts_declarations(dts, &declarations);
    // Each top-level declaration of `out`, by its head.
    let section = |head: &str| {
        let section = out.split("export declare ").find(|s| s.starts_with(head));
        squash(section.unwrap_or_else(|| panic!("no {head:?} in\n{out}")))
    };
    assert_eq!(out.matches("static ɵfac").count(), 4, "{out}");
    let ns = section("namespace NS");
    assert!(ns.contains("ɵpipe") && !ns.contains("ɵcmp"), "{out}");
    let app = section("class App");
    assert!(app.contains("\"app\"") && !app.contains("ɵpipe"), "{out}");
    assert!(section("namespace A ").contains("\"a-x\""), "{out}");
    assert!(section("namespace B.C").contains("\"c-x\""), "{out}");
}

#[test]
fn injects_a_member_of_a_dotted_namespace_and_of_its_head_apart() {
    // `A.C` is not the `C` of `namespace A.B`.
    let source = r"
import { Component } from '@angular/core';
export namespace A.B {
  @Component({ selector: 'ab-c', template: 'ab' })
  export class C {}
}
export namespace A {
  @Component({ selector: 'a-e', template: 'e' })
  export class C {}
}
";
    let partial =
        TransformOptions { compilation_mode: CompilationMode::Partial, ..Default::default() };
    let result = transform_with(source, &partial);
    let dts = "export declare namespace A.B {
    class C {
    }
}
export declare namespace A {
    class C {
    }
}
";
    let declarations: Vec<_> = result
        .dts_declarations
        .into_iter()
        .map(|d| DtsInjectDeclaration {
            class_name: d.class_name,
            members: d.members,
            namespace_imports: d.namespace_imports.into_iter().collect(),
            source_file: None,
        })
        .collect();
    let out = inject_dts_declarations(dts, &declarations);
    let section = |head: &str| {
        let section = out.split("export declare ").find(|s| s.starts_with(head));
        squash(section.unwrap_or_else(|| panic!("no {head:?} in\n{out}")))
    };
    assert_eq!(out.matches("static ɵfac").count(), 2, "{out}");
    let ab = section("namespace A.B");
    assert!(ab.contains("\"ab-c\"") && !ab.contains("\"a-e\""), "{out}");
    assert!(section("namespace A {").contains("\"a-e\""), "{out}");
}

#[test]
fn keeps_hmr_for_a_component_a_namespace_member_shadows() {
    // A namespace member gets no HMR code, so a top-level class of its name
    // does, as in ngtsc.
    let result =
        transform_with(NAMESPACE_SHADOWS, &TransformOptions { hmr: true, ..Default::default() });
    assert!(result.code.contains("App_HmrLoad"), "{}", result.code);
    assert_eq!(result.template_updates.keys().collect::<Vec<_>>(), ["test.ts@App"]);
}

const MERGED_NAMESPACES: &str = r"
import { Directive, Inject, Injectable, InjectionToken, viewChild } from '@angular/core';
@Injectable() export class Svc {}
export namespace A {
  export namespace NS {
    @Injectable() export class Svc {}
    export const TOK = new InjectionToken('x');
    export enum En { V }
    class Hidden {}
  }
}
export namespace A.NS {
  @Directive({
    selector: 'x',
    providers: [Svc, { provide: En.V, useValue: { Svc } }, { provide: 1, useFactory: (Svc: any) => Svc }],
  })
  export class C {
    constructor(@Inject(TOK) t: any, s: Svc) {}
    q = viewChild(Svc);
  }
  @Directive({ selector: 'y' }) export class Sub extends C {}
  export function f() {
    @Injectable() class In { constructor(s: Svc, c: C) {} }
    return new Svc();
  }
}
export namespace B {
  @Injectable() export class E { constructor(s: Svc) {} }
}
";

#[test]
fn reads_what_another_body_of_a_namespace_exports_through_it() {
    // Each body is a function of its own, so ngtsc prints `NS.Svc` in the
    // definitions as in the rest of the code. `C`, of the same body, keeps
    // its name, and so does the file's `Svc` in `B`.
    let code = transform(MERGED_NAMESPACES);
    assert_contains_all(
        &code,
        &[
            "(__ngFactoryType__||C)(i0.ɵɵdirectiveInject(NS.TOK),i0.ɵɵdirectiveInject(NS.Svc))",
            "i0.ɵɵviewQuerySignal(ctx.q,NS.Svc,5)",
            "i0.ɵɵProvidersFeature([NS.Svc,{provide:NS.En.V,useValue:{Svc:NS.Svc}},{provide:1,useFactory:(Svc)=>Svc}])",
            "q=viewChild(NS.Svc",
            "classSubextendsC{",
            "(__ngFactoryType__||In)(i0.ɵɵinject(NS.Svc),i0.ɵɵinject(C))",
            "()=>[{type:NS.Svc},{type:C}]",
            "returnnewNS.Svc()",
            "(__ngFactoryType__||E)(i0.ɵɵinject(Svc))",
        ],
    );
}

#[test]
fn reads_what_another_body_of_a_namespace_exports_through_it_in_jit() {
    // oxc's lowering of the namespaces leaves these names unbound.
    let code =
        transform_with(MERGED_NAMESPACES, &TransformOptions { jit: true, ..Default::default() })
            .code;
    assert_contains_all(
        &code,
        &[
            "decorators:[{type:Inject,args:[NS.TOK]}]},{type:NS.Svc}]",
            "providers:[NS.Svc,{provide:NS.En.V,useValue:{Svc:NS.Svc}},{provide:1,useFactory:(Svc)=>Svc}]",
            "[{type:NS.Svc},{type:C}]",
            "returnnewNS.Svc()",
            "[{type:Svc}]",
        ],
    );
}

#[test]
fn compiles_a_class_of_a_case_clause_without_statements_after_it() {
    // ngtsc adds statements to a block or the file only. The class in the
    // braces is in a block.
    let source = r"
import { Component, Injectable } from '@angular/core';
export function f(x: number) {
  switch (x) {
    case 1:
      @Component({ selector: 'a', template: '<b></b>' }) class C {}
      return C;
    case 2: {
      @Injectable() class InBlock {}
      return InBlock;
    }
    default:
      @Injectable() class S {}
      return S;
  }
}
";
    let options = TransformOptions { hmr: true, ..TransformOptions::default() };
    for options in [&TransformOptions::default(), &options] {
        let code = transform_with(source, options).code;
        assert_contains_all(&code, &["C_Factory", "InBlock_Factory", "S_Factory", "type:C,"]);
        assert_eq!(code.matches("ɵsetClassMetadata(").count(), 1, "{code}");
        assert!(code.contains("ɵsetClassMetadata(InBlock,"), "{code}");
        assert!(!code.contains("ɵsetClassDebugInfo(") && !code.contains("HmrLoad"), "{code}");
    }
}

/// The expected errors are those of ngtsc 22.3.4, in its order.
#[test]
fn classes_in_a_function_are_checked_against_each_other() {
    const IMPORTS: &str = "import { Component, NgModule, Directive, forwardRef, Injectable } from '@angular/core';\nclass Outer {}\n";
    let errors_of = |source: &str| {
        let allocator = Allocator::default();
        let source = format!("{IMPORTS}{source}");
        let result = transform_angular_file(&allocator, "test.ts", &source, None, None);
        let errors = result.diagnostics.iter().map(|error| {
            let label = &error.labels[0];
            let text = &source[label.offset() as usize..(label.offset() + label.len()) as usize];
            (error.code.to_string(), text.to_string())
        });
        errors.collect::<Vec<_>>()
    };
    let valid = r"
it('valid', () => {
  @Directive({ selector: '[d]' }) class D {}
  @Component({ selector: 'a-a', template: '<i d></i><late-c/>', imports: [D, forwardRef(() => Late)], hostDirectives: [D] })
  class A {}
  @Component({ selector: 'late-c', template: '' }) class Late {}
  @Component({ selector: 'n-c', template: '<x-c/>', standalone: false }) class NonStandalone {}
  @Component({ selector: 'x-c', template: '', standalone: false }) class X {}
  @NgModule({ declarations: [NonStandalone, X], imports: [A], exports: [X, A], bootstrap: [NonStandalone] }) class M {}
  @NgModule({ imports: [M], exports: [M] }) class M2 {}
  const list = [M2, D];
  @Component({ selector: 'u-c', template: '<x-c/><a-a/>', imports: [list] }) class U {}
  class Plain { constructor(a: Outer) {} }
  @Injectable({ providedIn: M }) class S {}
  @Component({ selector: 'p-c', template: '', providers: [S] }) class P1 { constructor(s: S) {} }
});
";
    assert_eq!(errors_of(valid), []);
    let errors = r"
it('errors', () => {
  class Plain { constructor(a: Outer) {} }
  @Component({ selector: 'n-c', template: '', standalone: false }) class NS {}
  @NgModule({ declarations: [NS], exports: [NS] }) class Has {}
  @Component({ selector: 'u-c', template: '', imports: [NS], providers: [Plain] }) class U {}
  @Component({ selector: 'v-c', template: '', imports: [Plain] }) class V {}
  @NgModule({ imports: [Plain, NS], exports: [U], declarations: [Has] }) class M {}
  @NgModule({ imports: [C2] }) class C1 {}
  @NgModule({ imports: [C1] }) class C2 {}
  @Directive({ selector: '[d]', hostDirectives: [Plain, NS] }) class D {}
  @Directive() class NoSel {}
  @NgModule({ declarations: [NoSel] }) class M3 {}
  @Component({ selector: 'w-c', template: '', standalone: false }) class Twice {}
  it('1', () => { @NgModule({ declarations: [Twice] }) class M {} });
  it('2', () => { @NgModule({ declarations: [Twice] }) class M {} });
});
";
    let expected = [
        ("NG2011", "NS"),
        ("NG2005", "Plain"),
        ("NG2012", "Plain"),
        ("NG6002", "Plain"),
        ("NG2011", "NS"),
        ("NG6001", "Has"),
        ("NG6004", "U"),
        ("NG6002", "C2"),
        ("NG6002", "C1"),
        ("NG2013", "Plain"),
        ("NG2014", "NS"),
        ("NG2015", "NS"),
        ("NG6008", "NoSel"),
        ("NG6007", "Twice"),
    ];
    assert_eq!(
        errors_of(errors),
        expected.map(|(code, text)| (code.to_string(), text.to_string()))
    );
    // Not the component of that name, which it could import.
    let itself = r"
@Component({ selector: 'm-m', template: '' }) class M {}
function f() { @NgModule({ imports: [forwardRef(() => M)] }) class M {} }
";
    assert_eq!(errors_of(itself), [("NG6002".to_string(), "M".to_string())]);
    // A module of a name the file has once.
    let itself = r"
function f() {
  @NgModule({ imports: [A] }) class A {}
  @NgModule({ imports: [forwardRef(() => B)] }) class B {}
  @NgModule({ exports: [C] }) class C {}
}
namespace NS { @NgModule({ imports: [forwardRef(() => D)] }) export class D {} }
";
    let expected = [("NG6002", "A"), ("NG6002", "B"), ("NG6003", "C"), ("NG6002", "D")];
    assert_eq!(
        errors_of(itself),
        expected.map(|(code, text)| (code.to_string(), text.to_string()))
    );
}
