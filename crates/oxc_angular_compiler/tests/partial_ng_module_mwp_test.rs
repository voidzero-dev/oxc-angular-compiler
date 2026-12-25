//! The lists of a partial `ɵɵngDeclareNgModule` (#623). ngtsc lists what
//! each entry gives (`resolveTypeList`): `imports: [mwp, Holder.forRoot()]`
//! becomes `imports: [DepModule, DepModule]`, and spreads, nested arrays,
//! `const` lists and namespace members are flattened. The full-mode
//! `ɵɵsetNgModuleScope` lists the same when every entry of a list was read
//! (#703); the injector keeps the entries as written. In both modes the
//! lists are wrapped in `() => [...]` when one names a class this file
//! declares after the NgModule.
//!
//! Each expected list below was checked against ngtsc 22.2.3 on the same
//! input. An entry oxc can't settle keeps its old output.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{CompilationMode, TransformOptions, transform_angular_file};

fn compact(code: &str) -> String {
    code.chars().filter(|c| !c.is_whitespace()).collect()
}

fn compile_in(path: &str, source: &str, options: &TransformOptions) -> String {
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, path, source, Some(options), None);
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    compact(&result.code)
}

fn partial(source: &str) -> String {
    let options =
        TransformOptions { compilation_mode: CompilationMode::Partial, ..Default::default() };
    compile_in("app.ts", source, &options)
}

/// ngtsc partial: `imports: [DepModule, DepModule]`; the injector keeps
/// `[mwp, Holder.forRoot()]`.
const SAME_FILE: &str = r"
import { NgModule, ModuleWithProviders } from '@angular/core';
@NgModule({})
export class DepModule {}
export class Holder {
  static forRoot(): ModuleWithProviders<DepModule> { return { ngModule: DepModule, providers: [] }; }
}
const mwp = Holder.forRoot();
@NgModule({ imports: [mwp, Holder.forRoot()] })
export class AppModule {}
";

#[test]
fn same_file_method_and_constant_list_the_module() {
    let code = partial(SAME_FILE);
    assert!(
        code.contains("type:AppModule,imports:[DepModule,DepModule]}"),
        "ɵmod should list DepModule twice:\n{code}"
    );
    assert!(
        code.contains("type:AppModule,imports:[mwp,Holder.forRoot()]}"),
        "ɵinj should keep the entries as written:\n{code}"
    );
}

#[test]
fn full_mode_scope_lists_what_was_read() {
    // ngtsc 22.2.4 full: `ɵɵsetNgModuleScope(AppModule, { imports: [DepModule, DepModule] })`.
    let options = TransformOptions::default();
    let code = compile_in("app.ts", SAME_FILE, &options);
    assert!(
        code.contains("ɵɵsetNgModuleScope(AppModule,{imports:[DepModule,DepModule]})"),
        "full-mode scope should list the modules:\n{code}"
    );
    assert!(
        code.contains("ɵɵdefineInjector({imports:[mwp,Holder.forRoot()]})"),
        "ɵinj should keep the entries as written:\n{code}"
    );
}

#[test]
fn reads_the_method_in_ngtsc_order() {
    // ngtsc evaluates a body that is a single `return` first, so `both`
    // gives BModule; any other body falls back to the return type
    // (`multi` gives CModule); with no return type the body still counts
    // (`plain` gives AModule). Constants follow the same rules.
    let code = partial(
        r"
import { NgModule, ModuleWithProviders, InjectionToken } from '@angular/core';
export const TOK = new InjectionToken<string>('tok');
@NgModule({})
export class AModule {}
@NgModule({})
export class BModule {}
@NgModule({})
export class CModule {}
export class Holder {
  static both(): ModuleWithProviders<AModule> { return { ngModule: BModule, providers: [] }; }
  static multi(v: string): ModuleWithProviders<CModule> {
    const providers = [{ provide: TOK, useValue: v }];
    return { ngModule: CModule, providers };
  }
  static plain() { return { ngModule: AModule, providers: [] }; }
}
const lit: ModuleWithProviders<BModule> = { ngModule: BModule, providers: [] };
const viaCall = Holder.multi('x');
@NgModule({ imports: [Holder.both(), Holder.multi('y'), Holder.plain(), lit, viaCall, AModule] })
export class AppModule {}
",
    );
    assert!(
        code.contains("type:AppModule,imports:[BModule,CModule,AModule,BModule,CModule,AModule]}"),
        "{code}"
    );
}

#[test]
fn local_method_names_an_imported_module_as_written() {
    // The module comes from this file's own text, so ngtsc names it as
    // written, through the existing import.
    let code = partial(
        r"
import { NgModule, ModuleWithProviders } from '@angular/core';
import { DepModule } from './dep';
export class LocalHolder {
  static typed(): ModuleWithProviders<DepModule> { const p: any[] = []; return { ngModule: DepModule, providers: p }; }
  static body() { return { ngModule: DepModule, providers: [] }; }
}
@NgModule({ imports: [LocalHolder.typed(), LocalHolder.body()] })
export class AppModule {}
",
    );
    assert!(code.contains("type:AppModule,imports:[DepModule,DepModule]}"), "{code}");
    assert!(code.contains("import{DepModule}from'./dep';"), "{code}");
}

#[test]
fn unsure_entries_keep_their_old_output() {
    // - `later`: the module is declared after AppModule, so ngtsc lists it
    //   and wraps the lists in `() => [...]`.
    // - `typeOnly`: `DepModule` is only a type here, so its import is
    //   removed; ngtsc names it anyway and drops the import. Oxc keeps it
    //   as before.
    let code = partial(
        r"
import { NgModule, ModuleWithProviders } from '@angular/core';
import { DepModule } from './dep';
export class Holder {
  static later(): ModuleWithProviders<LaterModule> { const p: any[] = []; return { ngModule: LaterModule, providers: p }; }
  static typeOnly(): ModuleWithProviders<DepModule> { const p: any[] = []; return { ngModule: null as any, providers: p }; }
}
@NgModule({ imports: [Holder.later(), Holder.typeOnly()] })
export class AppModule {}
@NgModule({})
export class LaterModule {}
",
    );
    assert!(code.contains("type:AppModule,imports:()=>[LaterModule,Holder]}"), "{code}");
    assert!(!code.contains("'./dep'"), "the type-only import stays removed:\n{code}");
}

#[test]
fn a_parameter_is_read_from_the_call() {
    // The module comes from the call's argument: ngtsc 22.3.3 names `AModule`
    // for `of` and `member`. It rejects `generic`, whose module is a type
    // parameter (NG1010), and Oxc keeps the class of the call there.
    let code = partial(
        r"
import { NgModule, ModuleWithProviders, Type } from '@angular/core';
import * as m from './dep';
@NgModule({})
export class AModule {}
export class Holder {
  static of(ngModule: Type<any>) { return { ngModule, providers: [] }; }
  static generic<T>(): ModuleWithProviders<T> { const m: any = null; return m; }
  static member(m: { DepModule: Type<any> }) { return { ngModule: m.DepModule }; }
}
@NgModule({ imports: [Holder.of(AModule), Holder.generic<AModule>(), Holder.member({ DepModule: AModule })] })
export class AppModule {}
",
    );
    assert!(code.contains("type:AppModule,imports:[AModule,Holder,AModule]}"), "{code}");
}

#[test]
fn overloads_read_the_first_declaration() {
    // ngtsc partial: `imports: [AMod]`, whatever the arguments or body.
    let code = partial(
        r"
import { NgModule, ModuleWithProviders } from '@angular/core';
@NgModule({}) export class AMod {}
@NgModule({}) export class BMod {}
export class Holder {
  static forRoot(): ModuleWithProviders<AMod>;
  static forRoot(x: number): ModuleWithProviders<BMod>;
  static forRoot(x?: number): any { return { ngModule: BMod, providers: [] }; }
}
@NgModule({ imports: [Holder.forRoot(1)] })
export class M {}
",
    );
    assert!(code.contains("type:M,imports:[AMod]}"), "{code}");
}

/// Holders whose single `return` ngtsc reads through, follows, or gives up
/// on (then reading the `ModuleWithProviders<T>` return type).
const SHAPES: &str = r"
import { NgModule, ModuleWithProviders } from '@angular/core';
@NgModule({}) export class DepModule {}
@NgModule({}) export class EmptyModule {}
@NgModule({}) export class OtherModule {}
export class Inner { static forRoot(): ModuleWithProviders<OtherModule> { return { ngModule: OtherModule }; } }
export class NoType { static forRoot(): any { const p: any[] = []; return { ngModule: OtherModule, providers: p }; } }
export class H {
  static sat(): ModuleWithProviders<DepModule> { return { ngModule: EmptyModule } satisfies ModuleWithProviders<EmptyModule>; }
  static cast(): ModuleWithProviders<DepModule> { return <ModuleWithProviders<EmptyModule>>{ ngModule: EmptyModule }; }
  static getter(): ModuleWithProviders<DepModule> { return { ngModule: EmptyModule as any, get providers() { return []; } }; }
  static method(): ModuleWithProviders<DepModule> { return { ngModule: EmptyModule as any, foo() {} } as any; }
  static paren(): ModuleWithProviders<DepModule> { return ({ ngModule: EmptyModule } as any)!; }
  static wrapTyped(): ModuleWithProviders<DepModule> { return Inner.forRoot(); }
  static wrapUntyped() { return Inner.forRoot(); }
  static wrapDynamic(): ModuleWithProviders<DepModule> { return NoType.forRoot(); }
}
";

#[test]
fn a_returned_call_is_followed_and_an_unreadable_body_reads_the_type() {
    // ngtsc partial, entry by entry: `satisfies`, `<T>x`, a getter and a
    // method give up on the body (`DepModule`); `()`, `as` and `!` are read
    // through (`EmptyModule`); a returned call is evaluated, also over the
    // return type (`OtherModule`), and falls back to it when ngtsc can't
    // evaluate the call (`DepModule`).
    let code = partial(&format!(
        "{SHAPES}@NgModule({{ imports: [H.sat(), H.cast(), H.getter(), H.method(), H.paren(), H.wrapTyped(), H.wrapUntyped(), H.wrapDynamic()] }})\nexport class AppModule {{}}\n"
    ));
    assert!(
        code.contains(
            "type:AppModule,imports:[DepModule,DepModule,DepModule,DepModule,EmptyModule,OtherModule,OtherModule,DepModule]}"
        ),
        "{code}"
    );
}

#[test]
fn a_class_in_a_function_reads_the_file_s_names() {
    // ngtsc partial: `imports: [DepModule]`.
    let code = partial(
        r"
import { NgModule, ModuleWithProviders } from '@angular/core';
@NgModule({})
export class DepModule {}
export class Holder {
  static forRoot(): ModuleWithProviders<DepModule> { return { ngModule: DepModule, providers: [] }; }
}
export function make() {
  @NgModule({ imports: [Holder.forRoot()] })
  class AppModule {}
  return AppModule;
}
",
    );
    assert!(code.contains("type:AppModule,imports:[DepModule]}"), "{code}");
}

/// What a call is given doesn't matter for its module, as for ngtsc: it can be a parameter of the
/// function around the class.
#[test]
fn a_call_in_a_function_can_be_given_a_local() {
    let code = partial(
        r"
import { NgModule, ModuleWithProviders } from '@angular/core';
@NgModule({})
export class DepModule {}
export class Holder {
  static forRoot(r?: any): ModuleWithProviders<DepModule> {
    return { ngModule: DepModule, providers: [{ provide: 'r', useValue: r }] };
  }
}
export function mk(r: any): ModuleWithProviders<DepModule> {
  return { ngModule: DepModule, providers: r };
}
export function make(r: any) {
  const local = Holder;
  @NgModule({
    imports: [Holder.forRoot(r), Holder.forRoot({ a: [r] }), [mk(() => r), [mk(r)]]],
    exports: [local.forRoot(r)],
  })
  class AppModule {}
  return AppModule;
}
",
    );
    let lists = "imports:[DepModule,DepModule,DepModule,DepModule],exports:[local]}";
    assert!(code.contains(&format!("type:AppModule,{lists}")), "{code}");
}

#[test]
fn an_imported_holder_needs_cross_file_analysis() {
    // Without `resolve_imported_values`, oxc can't read another file.
    let code = partial(
        r"
import { NgModule } from '@angular/core';
import { OtherModuleHolder, mwp } from './dep';
@NgModule({ imports: [mwp, OtherModuleHolder.forRoot()] })
export class AppModule {}
",
    );
    assert!(code.contains("type:AppModule,imports:[mwp,OtherModuleHolder]}"), "{code}");
}

fn full(source: &str) -> String {
    compile_in("app.ts", source, &TransformOptions::default())
}

/// `Holder.forRoot()` gives `LaterModule`, declared after AppModule.
const LATER: &str = r"
import { NgModule, ModuleWithProviders, Component } from '@angular/core';
@Component({ selector: 'app-c', template: 'x', standalone: false })
export class AppCmp {}
export class Holder {
  static forRoot(): ModuleWithProviders<LaterModule> { return { ngModule: LaterModule, providers: [] }; }
}
@NgModule({})
export class EarlyModule {}
@NgModule({ declarations: [AppCmp], imports: [EarlyModule, Holder.forRoot()], exports: [AppCmp], bootstrap: [AppCmp] })
export class AppModule {}
@NgModule({})
export class LaterModule {}
";

#[test]
fn a_module_declared_later_wraps_every_list() {
    // ngtsc wraps all four lists once one names a class declared after the
    // NgModule, which isn't initialized yet when `ɵmod` is created.
    let code = partial(LATER);
    assert!(
        code.contains(
            "type:AppModule,bootstrap:()=>[AppCmp],declarations:()=>[AppCmp],imports:()=>[EarlyModule,LaterModule],exports:()=>[AppCmp]}"
        ),
        "{code}"
    );
    assert!(code.contains("type:AppModule,imports:[EarlyModule,Holder.forRoot()]}"), "{code}");
}

#[test]
fn a_return_type_naming_a_later_module_wraps_the_list() {
    let code = partial(
        r"
import { NgModule, ModuleWithProviders } from '@angular/core';
export class Holder {
  static typed(): ModuleWithProviders<LaterModule> { const p: any[] = []; return { ngModule: null as any, providers: p }; }
}
@NgModule({ imports: [Holder.typed()] })
export class AppModule {}
@NgModule({})
export class LaterModule {}
",
    );
    assert!(code.contains("type:AppModule,imports:()=>[LaterModule]}"), "{code}");
}

#[test]
fn full_mode_wraps_lists_like_ngtsc() {
    // ngtsc full: `bootstrap: () => [AppCmp]` and
    // `{ declarations: () => [AppCmp], imports: () => [EarlyModule, LaterModule], exports: () => [AppCmp] }`.
    let code = full(LATER);
    assert!(code.contains("ɵɵdefineNgModule({type:AppModule,bootstrap:()=>[AppCmp]})"), "{code}");
    assert!(
        code.contains(
            "ɵɵsetNgModuleScope(AppModule,{declarations:()=>[AppCmp],imports:()=>[EarlyModule,LaterModule],exports:()=>[AppCmp]})"
        ),
        "{code}"
    );
}

#[test]
fn full_mode_keeps_a_list_with_an_unread_entry_as_written() {
    // `imports` names an import Oxc can't read without cross-file
    // analysis, so it stays as written and unwrapped (the runtime only
    // flattens and unwraps a list that is an array, `convertToTypeArray`),
    // next to the lists that were read and wrapped.
    let code = full(
        r"
import { NgModule, Directive } from '@angular/core';
import { DepModule } from './dep';
@Directive({ selector: '[a]', standalone: false })
export class A {}
const MODS = [DepModule];
@NgModule({ declarations: [A, B], imports: [...MODS], exports: [...[A, B]] })
export class M {}
@Directive({ selector: '[b]', standalone: false })
export class B {}
",
    );
    assert!(
        code.contains(
            "ɵɵsetNgModuleScope(M,{declarations:()=>[A,B],imports:[...MODS],exports:()=>[A,B]})"
        ),
        "{code}"
    );
}

/// `forwardRef` to classes declared before the NgModule, and to an import.
const FORWARD_REFS: &str = r"
import { NgModule, Component, forwardRef } from '@angular/core';
import { DepModule } from './dep';
@NgModule({})
export class EarlyModule {}
@Component({ selector: 'b', template: '', standalone: false })
export class BCmp {}
@NgModule({ declarations: [BCmp], imports: [forwardRef(() => EarlyModule)], exports: [forwardRef(() => BCmp)] })
export class AllEarly {}
@NgModule({ imports: [forwardRef(() => DepModule)] })
export class ViaImport {}
";

#[test]
fn a_forward_ref_to_an_earlier_class_is_not_wrapped() {
    // ngtsc wraps by where the class is declared, not by `forwardRef`. An
    // import may be in a cycle with this file, so without cross-file
    // analysis its wrap stays (ngtsc: `imports: [DepModule]`).
    let code = partial(FORWARD_REFS);
    assert!(
        code.contains("type:AllEarly,declarations:[BCmp],imports:[EarlyModule],exports:[BCmp]}"),
        "{code}"
    );
    assert!(code.contains("type:ViaImport,imports:()=>[DepModule]}"), "{code}");
    let code = full(FORWARD_REFS);
    assert!(
        code.contains(
            "ɵɵsetNgModuleScope(AllEarly,{declarations:[BCmp],imports:[EarlyModule],exports:[BCmp]})"
        ),
        "{code}"
    );
    assert!(code.contains("ɵɵsetNgModuleScope(ViaImport,{imports:()=>[DepModule]})"), "{code}");
}

/// `CycCmp` comes from `cyc.ts`, which imports this file back.
const APP_EARLY_FORWARD_REF: &str = r"
import { NgModule, Component, forwardRef } from '@angular/core';
import { CycCmp } from './cyc';
@Component({ selector: 'e', template: '', standalone: false })
export class EarlyCmp {}
export const TITLE = 'x';
@NgModule({ declarations: [forwardRef(() => EarlyCmp), CycCmp] })
export class AppModule {}
";

#[cfg_attr(not(feature = "cross_file_elision"), expect(dead_code))]
const CYCLIC_CMP: &str = r"
import { Component } from '@angular/core';
import { TITLE } from './app';
@Component({ selector: 'c', template: '', standalone: false })
export class CycCmp { t = TITLE; }
";

#[test]
fn a_forward_ref_keeps_the_wrap_next_to_an_unread_import() {
    // A `forwardRef` wrapped every list before. Without cross-file analysis
    // oxc can't tell whether `./cyc` loads this file back, so the wrap
    // stays (ngtsc: `declarations: [EarlyCmp, CycCmp]`).
    let code = partial(APP_EARLY_FORWARD_REF);
    assert!(code.contains("type:AppModule,declarations:()=>[EarlyCmp,CycCmp]}"), "{code}");
    let code = full(APP_EARLY_FORWARD_REF);
    assert!(
        code.contains("ɵɵsetNgModuleScope(AppModule,{declarations:()=>[EarlyCmp,CycCmp]})"),
        "{code}"
    );
}

#[test]
fn spreads_nested_arrays_and_const_lists_are_flattened() {
    let code = partial(
        r"
import { NgModule, ModuleWithProviders } from '@angular/core';
@NgModule({})
export class AModule {
  static forRoot(): ModuleWithProviders<AModule> { return { ngModule: AModule, providers: [] }; }
}
@NgModule({})
export class BModule {}
export class Holder {
  static forRoot(): ModuleWithProviders<BModule> { return { ngModule: BModule, providers: [] }; }
}
const mwp = Holder.forRoot();
const MODS = [AModule.forRoot(), BModule, mwp];
const NESTED = [MODS, [Holder.forRoot()]];
@NgModule({ imports: [...MODS, AModule] })
export class SpreadModule {}
@NgModule({ imports: [[Holder.forRoot(), AModule], BModule] })
export class NestedModule {}
@NgModule({ imports: MODS })
export class BareModule {}
@NgModule({ imports: [NESTED, ...[mwp]] })
export class DeepModule {}
@NgModule({ imports: [AModule], exports: [...(MODS as any[])] })
export class ExportSpreadModule {}
",
    );
    assert!(
        code.contains("type:SpreadModule,imports:[AModule,BModule,BModule,AModule]}"),
        "{code}"
    );
    assert!(code.contains("type:NestedModule,imports:[BModule,AModule,BModule]}"), "{code}");
    assert!(code.contains("type:BareModule,imports:[AModule,BModule,BModule]}"), "{code}");
    assert!(
        code.contains("type:DeepModule,imports:[AModule,BModule,BModule,BModule,BModule]}"),
        "{code}"
    );
    assert!(
        code.contains(
            "type:ExportSpreadModule,imports:[AModule],exports:[AModule,BModule,BModule]}"
        ),
        "{code}"
    );
    // `ɵinj`, as ngtsc writes it: a list holding a `ModuleWithProviders` is
    // written as is, without its spread. In `exports` such a list is a type
    // error (here cast away): Oxc keeps it, with its providers, where ngtsc
    // writes `[AModule, AModule, BModule, BModule]`.
    let injectors: Vec<&str> = code
        .split("ɵɵngDeclareInjector(")
        .skip(1)
        .map(|rest| {
            let init = &rest[..rest.find(");").unwrap()];
            &init[init.find("type:").unwrap()..]
        })
        .collect();
    assert_eq!(
        injectors,
        [
            "type:AModule}",
            "type:BModule}",
            "type:SpreadModule,imports:[MODS,AModule]}",
            "type:NestedModule,imports:[[Holder.forRoot(),AModule],BModule]}",
            "type:BareModule,imports:[MODS]}",
            "type:DeepModule,imports:[NESTED,[mwp]]}",
            "type:ExportSpreadModule,imports:[AModule,...(MODS)]}",
        ],
        "{code}"
    );
}

#[test]
fn a_later_class_in_a_const_list_wraps_the_lists() {
    // ngtsc partial, for each module: `imports: () => [EarlyModule,
    // LaterModule]` (through a `ModuleWithProviders` and a `forwardRef` in a
    // list), `imports: [EarlyModule, EarlyModule]` (an alias), and
    // `declarations: () => [ACmp, LaterCmp], exports: () => [ACmp, LaterCmp]`.
    let code = partial(
        r"
import { NgModule, ModuleWithProviders, Component, forwardRef } from '@angular/core';
export class Holder {
  static forRoot(): ModuleWithProviders<LaterModule> { return { ngModule: LaterModule, providers: [] }; }
}
@NgModule({})
export class EarlyModule {}
@Component({ selector: 'a', template: '', standalone: false })
export class ACmp {}
const VIA_MWP = [EarlyModule, Holder.forRoot()];
const VIA_FORWARD_REF = [EarlyModule, forwardRef(() => LaterModule)];
const ALIAS = EarlyModule;
const DECLS = [ACmp, forwardRef(() => LaterCmp)];
@NgModule({ imports: [...VIA_MWP] })
export class MwpModule {}
@NgModule({ imports: [...VIA_FORWARD_REF] })
export class ForwardRefModule {}
@NgModule({ imports: [ALIAS, ...[ALIAS]] })
export class AliasModule {}
@NgModule({ declarations: [...DECLS], exports: [...DECLS] })
export class DeclModule {}
@NgModule({})
export class LaterModule {}
@Component({ selector: 'l', template: '', standalone: false })
export class LaterCmp {}
",
    );
    assert!(code.contains("type:MwpModule,imports:()=>[EarlyModule,LaterModule]}"), "{code}");
    assert!(
        code.contains("type:ForwardRefModule,imports:()=>[EarlyModule,LaterModule]}"),
        "{code}"
    );
    assert!(code.contains("type:AliasModule,imports:[EarlyModule,EarlyModule]}"), "{code}");
    assert!(
        code.contains(
            "type:DeclModule,declarations:()=>[ACmp,LaterCmp],exports:()=>[ACmp,LaterCmp]}"
        ),
        "{code}"
    );
}

#[test]
fn an_unread_entry_keeps_its_name_next_to_a_later_class() {
    // ngtsc partial: `imports: () => [Unknown, LaterModule, LaterModule]`.
    // Without cross-file analysis `Unknown` keeps its old output.
    let code = partial(
        r"
import { NgModule, ModuleWithProviders } from '@angular/core';
import { Unknown } from './dep';
export class Holder {
  static typed(): ModuleWithProviders<LaterModule> { const p: any[] = []; return { ngModule: null as any, providers: p }; }
}
const L = [Holder.typed()];
@NgModule({ imports: [Unknown, ...L, ...(L as any[])] })
export class AppModule {}
@NgModule({})
export class LaterModule {}
",
    );
    assert!(
        code.contains("type:AppModule,imports:()=>[Unknown,LaterModule,LaterModule]}"),
        "{code}"
    );
}

#[test]
fn lists_oxc_cant_read_keep_their_entries_as_written() {
    // `ɵɵsetNgModuleScope`, which the linker makes of the declaration, flattens
    // its lists and reads the module of a `ModuleWithProviders`, so an entry
    // Oxc can't name still counts:
    // an imported name inside a list, or a namespace member, without
    // cross-file analysis (ngtsc: `[DepModule, i1.DepModule]`).
    let code = partial(
        r"
import { NgModule, ModuleWithProviders } from '@angular/core';
import { DepModule } from './dep';
import * as ns from './dep';
@NgModule({})
export class AModule {
  static forRoot(): ModuleWithProviders<AModule> { return { ngModule: AModule, providers: [] }; }
}
const LOCAL = [DepModule];
function make() { return AModule; }
function cond() { return true; }
@NgModule({ imports: [...LOCAL, ns.DepModule] })
export class ImportedModule {}
@NgModule({ imports: [[make()], ...(cond() ? [AModule] : [])] })
export class EvaluatedModule {}
",
    );
    for (module, imports) in [
        ("ImportedModule", "LOCAL,ns.DepModule"),
        // ngtsc reads a function call and a condition too.
        ("EvaluatedModule", "AModule,AModule"),
    ] {
        let expected = format!("type:{module},imports:[{imports}]}})");
        assert!(code.contains(&expected), "expected {expected}:\n{code}");
    }
}

#[test]
fn let_and_var_lists_are_read() {
    // ngtsc reads the initializer of any variable. ngtsc 22.2.4: partial
    // `imports: [AModule, AModule], exports: [AModule]`, and the same full
    // scope.
    let source = r"
import { NgModule, forwardRef } from '@angular/core';
@NgModule({})
export class AModule {}
let LET_LIST = [AModule];
var VAR_LIST = [AModule];
const LOCAL = [AModule];
@NgModule({ imports: [...LET_LIST, forwardRef(function () { return LOCAL; })], exports: VAR_LIST })
export class LetModule {}
";
    let code = partial(source);
    assert!(code.contains("type:LetModule,imports:[AModule,AModule],exports:[AModule]}"), "{code}");
    let code = full(source);
    assert!(
        code.contains(
            "ɵɵsetNgModuleScope(LetModule,{imports:[AModule,AModule],exports:[AModule]})"
        ),
        "{code}"
    );
}

#[test]
fn a_spread_in_a_class_in_a_function_is_read_unless_it_is_local() {
    // ngtsc partial: `imports: [DepModule]` for each. A list of the function
    // stays as written, and so does a name the function shadows.
    let code = partial(
        r"
import { NgModule } from '@angular/core';
@NgModule({})
export class DepModule {}
const MODS = [DepModule];
const SHADOWED: any[] = [];
export function make() {
  const LOCAL = [DepModule];
  const SHADOWED = [DepModule];
  @NgModule({ imports: [...MODS] })
  class AppModule {}
  @NgModule({ imports: [...LOCAL] })
  class LocalModule {}
  @NgModule({ imports: SHADOWED })
  class ShadowModule {}
  return [AppModule, LocalModule, ShadowModule];
}
",
    );
    assert!(code.contains("type:AppModule,imports:[DepModule]}"), "{code}");
    assert!(code.contains("ngImport:i0,type:LocalModule,imports:[LOCAL]}"), "{code}");
    assert!(code.contains("ngImport:i0,type:ShadowModule,imports:[SHADOWED]}"), "{code}");
}

#[cfg(feature = "cross_file_elision")]
mod cross_file {
    use super::*;
    use tempfile::TempDir;

    fn write(dir: &TempDir, name: &str, content: &str) -> std::path::PathBuf {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(&path, content).unwrap();
        path
    }

    fn compile(dir: &TempDir, name: &str, source: &str, mode: CompilationMode) -> String {
        let path = write(dir, name, source);
        let options = TransformOptions {
            compilation_mode: mode,
            resolve_imported_values: true,
            ..Default::default()
        };
        compile_in(path.to_str().unwrap(), source, &options)
    }

    const DEP: &str = r"
import { NgModule, ModuleWithProviders, Component } from '@angular/core';
@Component({ selector: 'dep-c', template: 'd', standalone: false })
export class DepCmp {}
@NgModule({ declarations: [DepCmp], exports: [DepCmp] })
export class DepModule {
  static forRoot(): ModuleWithProviders<DepModule> {
    return { ngModule: DepModule, providers: [] };
  }
}
export class OtherModuleHolder {
  static forRoot(): ModuleWithProviders<DepModule> { return { ngModule: DepModule, providers: [] }; }
}
export const mwp = DepModule.forRoot();
";

    const APP: &str = r"
import { NgModule, Component } from '@angular/core';
import { OtherModuleHolder, mwp } from './dep';
@Component({ selector: 'app-c', template: '<dep-c/>', standalone: false })
export class AppCmp {}
@NgModule({ declarations: [AppCmp], imports: [mwp, OtherModuleHolder.forRoot()] })
export class AppModule {}
";

    #[test]
    fn a_module_declared_later_in_this_file_wraps_the_list() {
        // Another file's `ModuleWithProviders<Later>` names a class this file
        // declares after the NgModule. Like ngtsc, it is listed in
        // `() => [...]`, so it is read once it is initialized.
        let dir = TempDir::new().unwrap();
        write(
            &dir,
            "holder.ts",
            r"
import { ModuleWithProviders } from '@angular/core';
import type { Later } from './app';
export class Holder {
  static forRoot(): ModuleWithProviders<Later> {
    const providers: any[] = [];
    return { ngModule: null as any, providers };
  }
}
export const LATER_ROOT = Holder.forRoot();
",
        );
        let code = compile(
            &dir,
            "app.ts",
            r"
import { NgModule } from '@angular/core';
import { Holder, LATER_ROOT } from './holder';
@NgModule({ imports: [Holder.forRoot(), LATER_ROOT] })
export class M {}
@NgModule({})
export class Later {}
",
            CompilationMode::Partial,
        );
        assert!(code.contains("type:M,imports:()=>[Later,Later]}"), "{code}");
    }

    #[test]
    fn a_member_of_a_parameter_keeps_its_old_output() {
        // `modules.DepModule` reads the parameter, not the namespace import of
        // the same name.
        let dir = TempDir::new().unwrap();
        write(&dir, "dep.ts", DEP);
        write(
            &dir,
            "holder.ts",
            r"
import { Type } from '@angular/core';
import * as modules from './dep';
export class Holder {
  static forRoot(modules: { DepModule: Type<any> }) { return { ngModule: modules.DepModule }; }
}
",
        );
        let code = compile(
            &dir,
            "app.ts",
            r"
import { NgModule } from '@angular/core';
import { Holder } from './holder';
@NgModule({ imports: [Holder.forRoot({ DepModule: Holder })] })
export class M {}
",
            CompilationMode::Partial,
        );
        assert!(code.contains("type:M,imports:[Holder]}"), "{code}");
    }

    #[test]
    fn imported_overloads_read_the_first_declaration() {
        // ngtsc partial: `imports: [i1.AMod, i1.AMod]`, for a source file
        // and for a declaration file alike.
        let dir = TempDir::new().unwrap();
        write(
            &dir,
            "lib.ts",
            r"
import { NgModule, ModuleWithProviders } from '@angular/core';
@NgModule({}) export class AMod {}
@NgModule({}) export class BMod {}
@NgModule({}) export class CMod {}
export class Holder {
  static forRoot(): ModuleWithProviders<AMod>;
  static forRoot(x: number): ModuleWithProviders<BMod>;
  static forRoot(x?: number): any { return { ngModule: CMod, providers: [] }; }
}
",
        );
        write(
            &dir,
            "types.d.ts",
            r"
import * as i0 from '@angular/core';
export declare class AMod { static ɵmod: i0.ɵɵNgModuleDeclaration<AMod, never, never, never>; }
export declare class BMod { static ɵmod: i0.ɵɵNgModuleDeclaration<BMod, never, never, never>; }
export declare class Typed {
  static forRoot(): i0.ModuleWithProviders<AMod>;
  static forRoot(x: number): i0.ModuleWithProviders<BMod>;
}
",
        );
        let code = compile(
            &dir,
            "app.ts",
            r"
import { NgModule } from '@angular/core';
import { Holder } from './lib';
import { Typed } from './types';
@NgModule({ imports: [Holder.forRoot(1), Typed.forRoot(1)] })
export class M {}
",
            CompilationMode::Partial,
        );
        assert!(code.contains("type:M,imports:[i1.AMod,i2.AMod]}"), "{code}");
    }

    #[test]
    fn imported_returned_calls_and_unreadable_bodies() {
        // ngtsc partial gives the same list as in one file, through `i1`.
        let dir = TempDir::new().unwrap();
        write(&dir, "holder.ts", super::SHAPES);
        let code = compile(
            &dir,
            "app.ts",
            r"
import { NgModule } from '@angular/core';
import { H } from './holder';
@NgModule({ imports: [H.sat(), H.cast(), H.getter(), H.method(), H.paren(), H.wrapTyped(), H.wrapUntyped(), H.wrapDynamic()] })
export class M {}
",
            CompilationMode::Partial,
        );
        assert!(
            code.contains(
                "type:M,imports:[i1.DepModule,i1.DepModule,i1.DepModule,i1.DepModule,i1.EmptyModule,i1.OtherModule,i1.OtherModule,i1.DepModule]}"
            ),
            "{code}"
        );
    }

    #[test]
    fn imported_method_and_constant_name_the_module_through_an_import() {
        // ngtsc partial: `import * as i1 from "./dep"` and
        // `imports: [i1.DepModule, i1.DepModule]`.
        let dir = TempDir::new().unwrap();
        write(&dir, "dep.ts", DEP);
        let code = compile(&dir, "app.ts", APP, CompilationMode::Partial);
        assert!(code.contains("import*asi1from'./dep';"), "{code}");
        assert!(
            code.contains("declarations:[AppCmp],imports:[i1.DepModule,i1.DepModule]}"),
            "{code}"
        );
        assert!(
            code.contains("type:AppModule,imports:[mwp,OtherModuleHolder.forRoot()]}"),
            "ɵinj should keep the entries as written:\n{code}"
        );
    }

    #[test]
    fn full_mode_scope_lists_what_was_read_with_cross_file_analysis() {
        // ngtsc full: `import * as i1 from "./dep"` and
        // `ɵɵsetNgModuleScope(AppModule, { declarations: [AppCmp], imports: [i1.DepModule, i1.DepModule] })`.
        let dir = TempDir::new().unwrap();
        write(&dir, "dep.ts", DEP);
        let code = compile(&dir, "app.ts", APP, CompilationMode::Full);
        assert!(code.contains("import*asi1from'./dep';"), "{code}");
        assert!(
            code.contains(
                "ɵɵsetNgModuleScope(AppModule,{declarations:[AppCmp],imports:[i1.DepModule,i1.DepModule]})"
            ),
            "{code}"
        );
    }

    #[test]
    fn a_class_imported_by_name_is_kept_as_written() {
        // ngtsc partial: `[DepModule, i1.DepModule, i1.DepModule, i1.DepModule]`:
        // a plain entry stays as written, and an NgModule found in another
        // file is named through `i1` even when the file imports it by name.
        let dir = TempDir::new().unwrap();
        write(&dir, "dep.ts", DEP);
        let code = compile(
            &dir,
            "app.ts",
            r"
import { NgModule, Component } from '@angular/core';
import { DepModule, OtherModuleHolder, mwp } from './dep';
@Component({ selector: 'app-c', template: '<dep-c/>', standalone: false })
export class AppCmp {}
@NgModule({ declarations: [AppCmp], imports: [DepModule, mwp, OtherModuleHolder.forRoot(), DepModule.forRoot()] })
export class AppModule {}
",
            CompilationMode::Partial,
        );
        assert!(
            code.contains("imports:[DepModule,i1.DepModule,i1.DepModule,i1.DepModule]}"),
            "{code}"
        );
    }

    #[test]
    fn a_declaration_file_method_reads_its_return_type() {
        // ngtsc partial: `import * as i1 from "./lib"`, `imports: [i1.LibModule]`.
        let dir = TempDir::new().unwrap();
        write(
            &dir,
            "lib.d.ts",
            r"
import * as i0 from '@angular/core';
import { ModuleWithProviders } from '@angular/core';
export declare class LibModule {
  static forRoot(): ModuleWithProviders<LibModule>;
  static ɵfac: i0.ɵɵFactoryDeclaration<LibModule, never>;
  static ɵmod: i0.ɵɵNgModuleDeclaration<LibModule, never, never, never>;
  static ɵinj: i0.ɵɵInjectorDeclaration<LibModule>;
}
",
        );
        let code = compile(
            &dir,
            "app.ts",
            r"
import { NgModule } from '@angular/core';
import { LibModule } from './lib';
@NgModule({ imports: [LibModule.forRoot()] })
export class AppModule {}
",
            CompilationMode::Partial,
        );
        assert!(code.contains("import*asi1from'./lib';"), "{code}");
        assert!(code.contains("type:AppModule,imports:[i1.LibModule]}"), "{code}");
    }

    #[test]
    fn a_local_constant_of_an_imported_method() {
        let dir = TempDir::new().unwrap();
        write(&dir, "dep.ts", DEP);
        let code = compile(
            &dir,
            "app.ts",
            r"
import { NgModule } from '@angular/core';
import { OtherModuleHolder } from './dep';
const local = OtherModuleHolder.forRoot();
@NgModule({ imports: [local] })
export class AppModule {}
",
            CompilationMode::Partial,
        );
        assert!(code.contains("type:AppModule,imports:[i1.DepModule]}"), "{code}");
    }

    #[test]
    fn a_function_can_return_the_module_itself() {
        // ngtsc 22.3.3 partial: `imports: [i1.DepModule, i1.DepModule, i1.DepModule]`.
        let dir = TempDir::new().unwrap();
        write(
            &dir,
            "dep.ts",
            &format!(
                "{DEP}
export function first() {{ return DepModule; }}
export class Holder {{ static self() {{ return DepModule; }} }}
"
            ),
        );
        let code = compile(
            &dir,
            "app.ts",
            r"
import { NgModule } from '@angular/core';
import { first, Holder } from './dep';
import * as dep from './dep';
@NgModule({ imports: [first(), dep.first(), Holder.self()] })
export class AppModule {}
",
            CompilationMode::Partial,
        );
        assert!(
            code.contains("type:AppModule,imports:[i1.DepModule,i1.DepModule,i1.DepModule]}"),
            "{code}"
        );
    }

    /// A module, a holder, and lists of them, for imports by name and
    /// through a namespace.
    const DEP_LISTS: &str = r"
import { NgModule, ModuleWithProviders } from '@angular/core';
@NgModule({})
export class DepModule {
  static forRoot(): ModuleWithProviders<DepModule> { return { ngModule: DepModule, providers: [] }; }
}
@NgModule({})
export class OtherModule {}
export class Holder {
  static forRoot(): ModuleWithProviders<OtherModule> { return { ngModule: OtherModule, providers: [] }; }
}
export const mwpConst = DepModule.forRoot();
export const litConst: ModuleWithProviders<OtherModule> = { ngModule: OtherModule, providers: [] };
export const DEP_MODS = [DepModule.forRoot(), OtherModule];
export const NS_LIST = [OtherModule];
";

    #[test]
    fn namespace_members_name_the_module_through_an_import() {
        // ngtsc adds `import * as i1 from "./dep"` next to `ns`. The
        // injector keeps the entries as written.
        let dir = TempDir::new().unwrap();
        write(&dir, "dep.ts", DEP_LISTS);
        let source = r"
import { NgModule } from '@angular/core';
import * as ns from './dep';
const localViaNs = ns.Holder.forRoot();
@NgModule({ imports: [ns.DepModule.forRoot(), ns.Holder.forRoot(), ns.mwpConst, ns.litConst, localViaNs, ns.OtherModule] })
export class AppModule {}
";
        let code = compile(&dir, "app.ts", source, CompilationMode::Partial);
        assert!(code.contains("import*asi1from'./dep';"), "{code}");
        assert!(
            code.contains(
                "type:AppModule,imports:[i1.DepModule,i1.OtherModule,i1.DepModule,i1.OtherModule,i1.OtherModule,i1.OtherModule]}"
            ),
            "{code}"
        );
        assert!(
            code.contains(
                "type:AppModule,imports:[ns.DepModule.forRoot(),ns.Holder.forRoot(),ns.mwpConst,ns.litConst,localViaNs,ns.OtherModule]}"
            ),
            "ɵinj should keep the entries as written:\n{code}"
        );
        // Without cross-file analysis, the entries stay as written there too.
        let code = partial(source);
        assert_eq!(
            code.matches("type:AppModule,imports:[ns.DepModule.forRoot(),ns.Holder.forRoot(),ns.mwpConst,ns.litConst,localViaNs,ns.OtherModule]}").count(),
            2,
            "{code}"
        );
    }

    #[test]
    fn imported_lists_are_flattened() {
        // A name this file writes stays as written; a class read in
        // `dep.ts` or through `ns` gets `i1.`.
        let dir = TempDir::new().unwrap();
        write(&dir, "dep.ts", DEP_LISTS);
        let source = r"
import { NgModule, Component } from '@angular/core';
import { DepModule, OtherModule, DEP_MODS } from './dep';
import * as ns from './dep';
@Component({ selector: 'sa', template: '', standalone: true })
export class Standalone {}
const LOCAL = [DepModule, OtherModule, Standalone];
const WITH_NS = [ns.DepModule, ns.NS_LIST, DEP_MODS];
const LOCAL_MWP = [DepModule.forRoot()];
@NgModule({ imports: [...DEP_MODS, DepModule] })
export class SpreadModule {}
@NgModule({ imports: [...ns.DEP_MODS] })
export class NsModule {}
@NgModule({ imports: [[DepModule.forRoot()]] })
export class NestedImported {}
@NgModule({ imports: [...LOCAL, WITH_NS, ...LOCAL_MWP, ns.OtherModule] })
export class MixedModule {}
@NgModule({ imports: [ns.DEP_MODS, [ns.DepModule.forRoot()]], exports: [ns.OtherModule] })
export class NsOnly {}
";
        let code = compile(&dir, "app.ts", source, CompilationMode::Partial);
        assert!(
            code.contains("type:SpreadModule,imports:[i1.DepModule,i1.OtherModule,DepModule]}"),
            "{code}"
        );
        assert!(code.contains("type:NsModule,imports:[i1.DepModule,i1.OtherModule]}"), "{code}");
        assert!(code.contains("type:NestedImported,imports:[i1.DepModule]}"), "{code}");
        assert!(
            code.contains(
                "type:MixedModule,imports:[DepModule,OtherModule,Standalone,i1.DepModule,i1.OtherModule,i1.DepModule,i1.OtherModule,i1.DepModule,i1.OtherModule]}"
            ),
            "{code}"
        );
        assert!(
            code.contains(
                "type:NsOnly,imports:[i1.DepModule,i1.OtherModule,i1.DepModule],exports:[i1.OtherModule]}"
            ),
            "{code}"
        );
        // Without cross-file analysis an imported name inside a list is
        // unknown, so those entries stay as written.
        let code = partial(source);
        assert!(code.contains("type:SpreadModule,imports:[DEP_MODS,DepModule]}"), "{code}");
        assert!(
            code.contains("type:MixedModule,imports:[LOCAL,WITH_NS,LOCAL_MWP,ns.OtherModule]}"),
            "{code}"
        );
        assert!(
            code.contains(
                "type:NsOnly,imports:[ns.DEP_MODS,[ns.DepModule.forRoot()]],exports:[ns.OtherModule]}"
            ),
            "{code}"
        );
    }

    #[test]
    fn calls_and_conditions_are_evaluated() {
        // ngtsc 22.3.3 writes the same two lists.
        let dir = TempDir::new().unwrap();
        write(
            &dir,
            "dep.ts",
            r"
import { NgModule, ModuleWithProviders } from '@angular/core';
@NgModule({})
export class DepModule {}
@NgModule({})
export class OtherModule {}
export const LIT: ModuleWithProviders<OtherModule> = { ngModule: OtherModule, providers: [] };
export const LIT_LIST = [{ ngModule: OtherModule, providers: [] }];
",
        );
        let code = compile(
            &dir,
            "app.ts",
            r"
import { NgModule } from '@angular/core';
import { LIT, LIT_LIST, DepModule } from './dep';
@NgModule({})
export class AModule {}
@NgModule({ imports: [{ ngModule: AModule, providers: [] }, LIT, ...LIT_LIST, [forwardRefLess()]] })
export class AppModule {}
function forwardRefLess() { return AModule; }
@NgModule({ imports: [...(cond() ? [AModule] : [DepModule])] })
export class CondModule {}
function cond() { return true; }
",
            CompilationMode::Partial,
        );
        assert!(
            code.contains(
                "type:AppModule,imports:[AModule,i1.OtherModule,i1.OtherModule,AModule]}"
            ),
            "{code}"
        );
        assert!(code.contains("type:CondModule,imports:[AModule]}"), "{code}");
    }

    #[test]
    fn namespaces_are_numbered_in_list_order() {
        // ngtsc: `import * as i1 from "./dep2"; import * as i2 from "./dep"`.
        let dir = TempDir::new().unwrap();
        write(&dir, "dep.ts", DEP_LISTS);
        write(
            &dir,
            "dep2.ts",
            r"
import { NgModule } from '@angular/core';
@NgModule({})
export class TwoModule {}
export const L2 = [TwoModule];
",
        );
        let code = compile(
            &dir,
            "app.ts",
            r"
import { NgModule } from '@angular/core';
import * as ns1 from './dep';
import * as ns2 from './dep2';
@NgModule({ imports: [...ns2.L2, ...ns1.DEP_MODS] })
export class AppModule {}
",
            CompilationMode::Partial,
        );
        assert!(code.contains("import*asi1from'./dep2';import*asi2from'./dep';"), "{code}");
        assert!(
            code.contains("type:AppModule,imports:[i1.TwoModule,i2.DepModule,i2.OtherModule]}"),
            "{code}"
        );
    }

    #[test]
    fn a_class_is_named_by_its_export_from_its_own_file() {
        // ngtsc names `Inner` by its export `Public` of `./dep`, even
        // through a barrel. A class that isn't exported can't be named.
        let dir = TempDir::new().unwrap();
        write(
            &dir,
            "dep.ts",
            r"
import { NgModule } from '@angular/core';
@NgModule({})
class Inner {}
export { Inner as Public };
export const DEP_MODS = [Inner];
@NgModule({})
class Hidden {}
export const HIDDEN_MODS = [Hidden];
",
        );
        write(&dir, "barrel.ts", "export * from './dep';\n");
        let code = compile(
            &dir,
            "app.ts",
            r"
import { NgModule } from '@angular/core';
import { DEP_MODS } from './dep';
import * as b from './barrel';
@NgModule({ imports: [...DEP_MODS] })
export class AppModule {}
@NgModule({ imports: [b.Public, ...b.DEP_MODS] })
export class BarrelModule {}
",
            CompilationMode::Partial,
        );
        assert!(code.contains("import*asi1from'./dep';"), "{code}");
        assert!(!code.contains("import*asi2"), "{code}");
        assert!(code.contains("type:AppModule,imports:[i1.Public]}"), "{code}");
        assert!(code.contains("type:BarrelModule,imports:[i1.Public,i1.Public]}"), "{code}");

        let source = "import { NgModule } from '@angular/core';
import { HIDDEN_MODS } from './dep';
@NgModule({ imports: [...HIDDEN_MODS] })
export class HiddenModule {}
";
        let path = write(&dir, "hidden.ts", source);
        let options = TransformOptions {
            compilation_mode: CompilationMode::Partial,
            resolve_imported_values: true,
            ..Default::default()
        };
        let allocator = Allocator::default();
        let result = transform_angular_file(
            &allocator,
            path.to_str().unwrap(),
            source,
            Some(&options),
            None,
        );
        let [error] = &result.diagnostics[..] else { panic!("{:?}", result.diagnostics) };
        assert_eq!(error.code.number.as_deref(), Some("NG3004"));
        assert!(error.message.starts_with("Unable to import class Hidden."), "{error}");
    }

    #[test]
    fn an_aliased_import_in_a_list_stays_as_written() {
        // ngtsc partial: `imports: [D, i1.DepModule, D]`.
        let dir = TempDir::new().unwrap();
        write(&dir, "dep.ts", DEP_LISTS);
        let code = compile(
            &dir,
            "app.ts",
            r"
import { NgModule } from '@angular/core';
import { DepModule as D } from './dep';
const LOCAL = [D, D.forRoot()];
@NgModule({ imports: [...LOCAL, [D]] })
export class AppModule {}
",
            CompilationMode::Partial,
        );
        assert!(code.contains("type:AppModule,imports:[D,i1.DepModule,D]}"), "{code}");
    }

    #[test]
    fn an_import_specifier_is_kept_as_written() {
        // ngtsc writes `"./dep"`; oxc keeps the file's own `./dep.js`.
        let dir = TempDir::new().unwrap();
        write(&dir, "dep.ts", DEP_LISTS);
        let code = compile(
            &dir,
            "app.ts",
            r"
import { NgModule } from '@angular/core';
import * as ns from './dep.js';
@NgModule({ imports: [...ns.NS_LIST] })
export class AppModule {}
",
            CompilationMode::Partial,
        );
        assert!(code.contains("import*asi1from'./dep.js';"), "{code}");
        assert!(code.contains("type:AppModule,imports:[i1.OtherModule]}"), "{code}");
    }

    const APP_FORWARD_REFS: &str = r"
import { NgModule, forwardRef } from '@angular/core';
import { DepModule, DEP_MODS, PLAIN_MODS } from './dep';
@NgModule({ imports: [forwardRef(() => DepModule)] })
export class AppModule {}
@NgModule({ imports: [...DEP_MODS] })
export class ListModule {}
@NgModule({ imports: [...PLAIN_MODS] })
export class PlainListModule {}
";

    const DEP_FORWARD_REFS: &str = r"
import { NgModule, forwardRef } from '@angular/core';
@NgModule({})
export class DepModule {}
@NgModule({})
export class OtherModule {}
export const DEP_MODS = [forwardRef(() => OtherModule)];
export const PLAIN_MODS = [OtherModule];
";

    #[test]
    fn a_forward_ref_to_another_file_is_not_wrapped() {
        // ngtsc partial: `[DepModule]`, `[i1.OtherModule]`, `[i1.OtherModule]`.
        let dir = TempDir::new().unwrap();
        write(&dir, "dep.ts", DEP_FORWARD_REFS);
        let code = compile(&dir, "app.ts", APP_FORWARD_REFS, CompilationMode::Partial);
        assert!(code.contains("type:AppModule,imports:[DepModule]}"), "{code}");
        assert!(code.contains("type:ListModule,imports:[i1.OtherModule]}"), "{code}");
        assert!(code.contains("type:PlainListModule,imports:[i1.OtherModule]}"), "{code}");
        let code = compile(&dir, "app.ts", APP_FORWARD_REFS, CompilationMode::Full);
        assert!(code.contains("ɵɵsetNgModuleScope(AppModule,{imports:[DepModule]})"), "{code}");
    }

    #[test]
    fn a_forward_ref_to_a_file_that_loads_this_one_stays_wrapped() {
        // `dep.ts` imports this file back, so it may not have run when this
        // file defines its NgModules. ngtsc reads the classes in place
        // (`[DepModule]`, `[i1.OtherModule]`); oxc keeps them lazy where a
        // `forwardRef` asked for it. A list without one is read in place.
        let dir = TempDir::new().unwrap();
        write(
            &dir,
            "dep.ts",
            &format!(
                "{DEP_FORWARD_REFS}import {{ AppModule }} from './app';\nexport const USE = AppModule;\n"
            ),
        );
        let code = compile(&dir, "app.ts", APP_FORWARD_REFS, CompilationMode::Partial);
        assert!(code.contains("type:AppModule,imports:()=>[DepModule]}"), "{code}");
        assert!(code.contains("type:ListModule,imports:()=>[i1.OtherModule]}"), "{code}");
        assert!(code.contains("type:PlainListModule,imports:[i1.OtherModule]}"), "{code}");
        let code = compile(&dir, "app.ts", APP_FORWARD_REFS, CompilationMode::Full);
        assert!(code.contains("ɵɵsetNgModuleScope(AppModule,{imports:()=>[DepModule]})"), "{code}");
    }

    #[test]
    fn a_forward_ref_through_a_barrel_that_loads_this_one_stays_wrapped() {
        // The class is imported through `./index`, which loads this file
        // first, so it isn't defined yet when this file runs. ngtsc gives
        // `declarations: [FooCmp], exports: [FooCmp]`, which reads it too
        // early; oxc keeps the lists lazy.
        let dir = TempDir::new().unwrap();
        write(
            &dir,
            "index.ts",
            "export * from './feature.module';\nexport * from './foo.component';\n",
        );
        write(
            &dir,
            "foo.component.ts",
            "import { Component } from '@angular/core';\n@Component({ selector: 'foo', template: '', standalone: false })\nexport class FooCmp {}\n",
        );
        let source = r"
import { NgModule, forwardRef } from '@angular/core';
import { FooCmp } from './index';
@NgModule({ declarations: [forwardRef(() => FooCmp)], exports: [forwardRef(() => FooCmp)] })
export class FeatureModule {}
";
        let code = compile(&dir, "feature.module.ts", source, CompilationMode::Partial);
        assert!(
            code.contains("type:FeatureModule,declarations:()=>[FooCmp],exports:()=>[FooCmp]}"),
            "{code}"
        );
        let code = compile(&dir, "feature.module.ts", source, CompilationMode::Full);
        assert!(
            code.contains(
                "ɵɵsetNgModuleScope(FeatureModule,{declarations:()=>[FooCmp],exports:()=>[FooCmp]})"
            ),
            "{code}"
        );
    }

    #[test]
    fn a_plain_entry_from_a_file_that_loads_this_one_keeps_the_wrap() {
        // A `forwardRef` wrapped every list before. `cyc.ts` loads this file
        // back, so `CycCmp` may not be defined yet: the wrap stays (ngtsc:
        // `declarations: [EarlyCmp, CycCmp]`).
        let dir = TempDir::new().unwrap();
        write(&dir, "cyc.ts", CYCLIC_CMP);
        let code = compile(&dir, "app.ts", APP_EARLY_FORWARD_REF, CompilationMode::Partial);
        assert!(code.contains("type:AppModule,declarations:()=>[EarlyCmp,CycCmp]}"), "{code}");
        let code = compile(&dir, "app.ts", APP_EARLY_FORWARD_REF, CompilationMode::Full);
        assert!(
            code.contains("ɵɵsetNgModuleScope(AppModule,{declarations:()=>[EarlyCmp,CycCmp]})"),
            "{code}"
        );
        // When it doesn't, the lists are read in place like ngtsc's.
        write(
            &dir,
            "cyc.ts",
            &CYCLIC_CMP.replace("import { TITLE } from './app';", "const TITLE = 'x';"),
        );
        let code = compile(&dir, "app.ts", APP_EARLY_FORWARD_REF, CompilationMode::Partial);
        assert!(code.contains("type:AppModule,declarations:[EarlyCmp,CycCmp]}"), "{code}");
    }

    #[test]
    fn a_return_type_can_import_a_new_file() {
        // The holder's return type names a module this file never imports.
        // ngtsc imports it: `import * as i1 from "./dep"`, `[i1.DepModule]`.
        let dir = TempDir::new().unwrap();
        write(
            &dir,
            "holder.ts",
            r"
import { ModuleWithProviders } from '@angular/core';
import type { DepModule } from './dep';
export class Holder {
  static forRoot(): ModuleWithProviders<DepModule> { const p: any[] = []; return { ngModule: null as any, providers: p }; }
}
",
        );
        write(
            &dir,
            "dep.ts",
            "import { NgModule } from '@angular/core';\n@NgModule({})\nexport class DepModule {}\n",
        );
        let code = compile(
            &dir,
            "app.ts",
            r"
import { NgModule } from '@angular/core';
import { Holder } from './holder';
@NgModule({ imports: [Holder.forRoot()] })
export class AppModule {}
",
            CompilationMode::Partial,
        );
        assert!(code.contains("import*asi1from'./dep';"), "{code}");
        assert!(code.contains("type:AppModule,imports:[i1.DepModule]}"), "{code}");
    }

    #[test]
    fn a_list_from_a_file_that_loads_this_one_is_read_like_ngtsc() {
        // `cyc.ts` loads this file back, but the list's class is named
        // through `other.ts`, which doesn't: like ngtsc 22.2.4, full gives
        // `ɵɵsetNgModuleScope(AppModule, { declarations: [EarlyCmp, i1.OtherCmp] })`
        // and partial `declarations: [EarlyCmp, i1.OtherCmp]`, no wrap.
        let dir = TempDir::new().unwrap();
        write(
            &dir,
            "cyc.ts",
            "import { TITLE } from './app';\nimport { OtherCmp } from './other';\nexport const LIST = [OtherCmp];\nexport const T2 = TITLE;\n",
        );
        write(
            &dir,
            "other.ts",
            "import { Component } from '@angular/core';\n@Component({ selector: 'o', template: '', standalone: false })\nexport class OtherCmp {}\n",
        );
        let source = r"
import { NgModule, Component, forwardRef } from '@angular/core';
import { LIST } from './cyc';
@Component({ selector: 'e', template: '', standalone: false })
export class EarlyCmp {}
export const TITLE = 'x';
@NgModule({ declarations: [forwardRef(() => EarlyCmp), LIST] })
export class AppModule {}
";
        let code = compile(&dir, "app.ts", source, CompilationMode::Full);
        assert!(code.contains("import*asi1from'./other';"), "{code}");
        assert!(
            code.contains("ɵɵsetNgModuleScope(AppModule,{declarations:[EarlyCmp,i1.OtherCmp]})"),
            "{code}"
        );
        let code = compile(&dir, "app.ts", source, CompilationMode::Partial);
        assert!(code.contains("type:AppModule,declarations:[EarlyCmp,i1.OtherCmp]}"), "{code}");
    }

    #[test]
    fn a_forward_ref_to_a_class_whose_file_loads_this_one_keeps_the_wrap() {
        // `cyc.ts` declares `CycModule` and loads this file back. ngtsc
        // 22.2.4 writes `imports: [i1.CycModule]` (full and partial), which
        // throws when `cyc.ts` is loaded first: this file then runs before
        // `CycModule` is defined. Oxc runs the full-mode scope with no
        // `ngJitMode` guard, so it keeps the lists lazy instead.
        let dir = TempDir::new().unwrap();
        write(
            &dir,
            "cyc.ts",
            "import { NgModule } from '@angular/core';\nimport { M } from './app';\n@NgModule({}) export class CycModule { static m = () => M; }\n",
        );
        let source = r"
import { NgModule, forwardRef } from '@angular/core';
import * as c from './cyc';
@NgModule({ imports: [forwardRef(() => c.CycModule)] })
export class M {}
";
        let code = compile(&dir, "app.ts", source, CompilationMode::Full);
        assert!(code.contains("ɵɵsetNgModuleScope(M,{imports:()=>[i1.CycModule]})"), "{code}");
        let code = compile(&dir, "app.ts", source, CompilationMode::Partial);
        assert!(code.contains("type:M,imports:()=>[i1.CycModule]}"), "{code}");
    }

    #[test]
    fn a_declaration_file_list_is_read_by_its_type() {
        // ngtsc's evaluator reads a `declare const` by its tuple type, also
        // through a list of another file and a nested tuple. ngtsc 22.2.4
        // gives `import * as i1 from "fakelib"` and
        // `[i1.LibModule, i1.LibDir]`, never `LIB_ALL` as a class.
        let dir = TempDir::new().unwrap();
        write(
            &dir,
            "node_modules/fakelib/package.json",
            r#"{ "name": "fakelib", "types": "index.d.ts" }"#,
        );
        write(
            &dir,
            "node_modules/fakelib/index.d.ts",
            r#"import * as i0 from '@angular/core';
export declare class LibModule {
  static ɵmod: i0.ɵɵNgModuleDeclaration<LibModule, never, never, never>;
  static ɵinj: i0.ɵɵInjectorDeclaration<LibModule>;
}
export declare class LibDir {
  static ɵdir: i0.ɵɵDirectiveDeclaration<LibDir, "[lib]", never, {}, {}, never, never, true, never>;
}
export declare const LIB_ALL: [typeof LibModule, typeof LibDir];
export declare const LIB_NESTED: readonly [typeof LIB_ALL, typeof LibModule];
"#,
        );
        write(
            &dir,
            "lib.ts",
            "import { LIB_ALL } from 'fakelib';\nexport const WRAPPED = [...LIB_ALL];\n",
        );
        let source = r"
import { NgModule, forwardRef } from '@angular/core';
import { WRAPPED } from './lib';
import * as lib from 'fakelib';
@NgModule({ imports: [...WRAPPED] })
export class M2 {}
@NgModule({ imports: [forwardRef(() => lib.LIB_ALL)], exports: [...lib.LIB_NESTED] })
export class M3 {}
";
        for mode in [CompilationMode::Partial, CompilationMode::Full] {
            let code = compile(&dir, "app.ts", source, mode);
            assert!(code.contains("import*asi1from'fakelib';"), "{code}");
            assert!(!code.contains("i1.LIB_"), "{code}");
            if matches!(mode, CompilationMode::Partial) {
                assert!(code.contains("type:M2,imports:[i1.LibModule,i1.LibDir]}"), "{code}");
                assert!(
                    code.contains(
                        "type:M3,imports:[i1.LibModule,i1.LibDir],exports:[i1.LibModule,i1.LibDir,i1.LibModule]}"
                    ),
                    "{code}"
                );
            } else {
                assert!(
                    code.contains("ɵɵsetNgModuleScope(M2,{imports:[i1.LibModule,i1.LibDir]})"),
                    "{code}"
                );
                assert!(
                    code.contains(
                        "ɵɵsetNgModuleScope(M3,{imports:[i1.LibModule,i1.LibDir],exports:[i1.LibModule,i1.LibDir,i1.LibModule]})"
                    ),
                    "{code}"
                );
            }
        }
    }
}
