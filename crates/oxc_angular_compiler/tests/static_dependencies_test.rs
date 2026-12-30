//! `TransformOptions::static_dependencies`: a definition lists what the template uses, as ngtsc's
//! full compilation writes it and as a linked partial declaration has it. An NgModule sets the
//! scope of the components of other files, and its own scope is only for JIT. What can't be read
//! is found at run time, with what the linker leaves out.

#![cfg(feature = "cross_file_elision")]

use std::path::Path;

use oxc_allocator::Allocator;
use oxc_angular_compiler::linker::{LinkOptions, link, link_with_options};
use oxc_angular_compiler::{
    CompilationMode, TransformOptions, TransformResult, transform_angular_file,
};
use tempfile::TempDir;

fn full() -> TransformOptions {
    TransformOptions {
        resolve_imported_values: true,
        static_dependencies: true,
        ..Default::default()
    }
}

fn write(dir: &TempDir, name: &str, content: &str) -> std::path::PathBuf {
    let path = dir.path().join(name);
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(&path, content).unwrap();
    path
}

fn transform(
    dir: &TempDir,
    name: &str,
    source: &str,
    options: &TransformOptions,
) -> TransformResult {
    let path = write(dir, name, source);
    let allocator = Allocator::default();
    transform_angular_file(&allocator, path.to_str().unwrap(), source, Some(options), None)
}

/// The code without whitespace, and the warnings.
fn compile(dir: &TempDir, name: &str, source: &str) -> (String, Vec<String>) {
    let result = transform(dir, name, source, &full());
    assert!(!result.has_errors(), "Should not have errors: {:?}", result.diagnostics);
    let warnings = result.diagnostics.iter().map(ToString::to_string).collect();
    (compact(&result.code), warnings)
}

fn compact(code: &str) -> String {
    code.chars().filter(|c| !c.is_whitespace()).collect()
}

/// The `field` in the definition of `component`, or nothing.
fn field<'c>(code: &'c str, component: &str, field: &str) -> &'c str {
    let definition = code
        .split("defineComponent({")
        .find(|definition| definition.starts_with(&format!("type:{component},")))
        .unwrap_or_else(|| panic!("no definition of {component} in {code}"));
    let Some(start) = definition.find(&format!(",{field}:")) else { return "" };
    let value = &definition[start + field.len() + 2..];
    let mut depth = 0;
    let end = value.find(|c| {
        depth += match c {
            '[' | '(' | '{' => 1,
            ']' | ')' | '}' => -1,
            _ => 0,
        };
        depth < 0 || depth == 0 && c == ','
    });
    &value[..end.unwrap()]
}

const CORE: &str =
    "import { Component, Directive, NgModule, Pipe, forwardRef } from '@angular/core';\n";

/// `node_modules/@lib/ui`: a package with a module that exports another one.
fn ui_package(dir: &TempDir) {
    let manifest = r#"{ "name": "@lib/ui", "types": "./ui.d.ts", "module": "./ui.mjs" }"#;
    write(dir, "node_modules/@lib/ui/package.json", manifest);
    write(
        dir,
        "node_modules/@lib/ui/ui.d.ts",
        r#"
import * as i0 from '@angular/core';
export declare class UiDir {
    static ɵdir: i0.ɵɵDirectiveDeclaration<UiDir, "[ui]", never, {}, {}, never, never, false, never>;
}
export declare class UiPipe {
    static ɵpipe: i0.ɵɵPipeDeclaration<UiPipe, "ui", false>;
}
export declare class InnerDir {
    static ɵdir: i0.ɵɵDirectiveDeclaration<InnerDir, "[inner]", never, {}, {}, never, never, true, never>;
}
export declare class InnerModule {
    static ɵmod: i0.ɵɵNgModuleDeclaration<InnerModule, never, [typeof InnerDir], [typeof InnerDir]>;
}
export declare class UiModule {
    static ɵmod: i0.ɵɵNgModuleDeclaration<UiModule, [typeof UiDir, typeof UiPipe], never, [typeof UiDir, typeof UiPipe, typeof InnerModule]>;
}
export declare class UnreadModule {
    static ɵmod: i0.ɵɵNgModuleDeclaration<UnreadModule, never, never, [typeof Missing]>;
}
"#,
    );
}

/// `src/shared.ts`: an NgModule of the application.
fn shared_module(dir: &TempDir) {
    write(
        dir,
        "src/shared.ts",
        &format!(
            "{CORE}import {{ UiModule }} from '@lib/ui';
@Directive({{ selector: '[own]', standalone: false }}) export class Own {{}}
@NgModule({{ declarations: [Own], exports: [Own, UiModule] }}) export class SharedModule {{}}
"
        ),
    );
}

#[test]
fn lists_what_a_linked_partial_declaration_has() {
    let source = format!(
        "{CORE}import {{ UiModule, InnerDir }} from '@lib/ui';
import * as lib from '@lib/ui';
import {{ SharedModule }} from './shared';
@Directive({{ selector: '[d1]' }}) export class D1 {{}}
@Directive({{ selector: '[d2]' }}) export class D2 {{}}
@Component({{ selector: 'c-1', template: '' }}) export class C1 {{}}
@Pipe({{ name: 'p1' }}) export class P1 {{ transform(v) {{ return v; }} }}
@Pipe({{ name: 'p1' }}) export class P1b {{ transform(v) {{ return v; }} }}
const LIST = [C1, [D1, P1]];
@Component({{ selector: 'a-1', template: '<i d1></i>', imports: [D1, D2] }}) export class A1 {{}}
@Component({{ selector: 'a-2', template: '<i d1>{{{{ 1 | p1 }}}}</i>', imports: [LIST, P1b] }}) export class A2 {{}}
@Component({{ selector: 'a-3', template: '<i ui>{{{{ 1 | ui }}}}</i>', imports: [UiModule] }}) export class A3 {{}}
@Component({{ selector: 'a-4', template: '<i inner></i>', imports: [UiModule, InnerDir] }}) export class A4 {{}}
@Component({{ selector: 'a-5', template: '<i inner own></i>', imports: [SharedModule, D1] }}) export class A5 {{}}
@Component({{ selector: 'a-6', template: '<i ui></i>', imports: [lib.UiModule] }}) export class A6 {{}}
@Component({{ selector: 'a-7', template: '<i></i>', imports: [UiModule, D1] }}) export class A7 {{}}
@Component({{ selector: 'a-8', template: '<a-8/><c-1/>', imports: [C1, D2] }}) export class A8 {{}}
@Component({{ selector: 'b-1', template: '<l-l/>', imports: [forwardRef(() => Late), D1] }}) export class B1 {{}}
@Component({{ selector: 'b-2', template: '@defer {{ <i d1></i><b-2/> }} <i d2></i>', imports: [D1, D2] }}) export class B2 {{}}
@Component({{ selector: 'b-3', template: '@defer {{ <i inner></i> }}', imports: [InnerDir, UiModule] }}) export class B3 {{}}
@Component({{ selector: 'b-4', template: '<i ui d1></i>', standalone: false }}) export class B4 {{}}
@NgModule({{ declarations: [B4], imports: [UiModule, D1] }}) export class M {{}}
@Component({{ selector: 'l-l', template: '' }}) export class Late {{}}
"
    );
    let dir = TempDir::new().unwrap();
    ui_package(&dir);
    shared_module(&dir);
    let (code, warnings) = compile(&dir, "src/app.ts", &source);
    assert_eq!(warnings, Vec::<String>::new());
    let options = TransformOptions {
        compilation_mode: CompilationMode::Partial,
        static_dependencies: false,
        ..full()
    };
    let partial = transform(&dir, "src/app.ts", &source, &options).code;
    let linked = compact(&link(&Allocator::default(), &partial, "app.mjs").code);
    let of = |code: &str, component: &str| {
        let dependencies = field(code, component, "dependencies");
        // The linker has another form of a function.
        dependencies.replace("function(){return[Late];}", "()=>[Late]")
    };
    let components =
        ["A1", "A2", "A3", "A4", "A5", "A6", "A7", "A8", "B1", "B2", "B3", "B4", "Late"];
    for component in components {
        assert_eq!(of(&code, component), of(&linked, component), "{component}");
    }
    let expected = [
        ("A1", "[D1]"),
        ("A2", "[D1,P1b]"),
        ("A8", "[A8,C1]"),
        ("B1", "()=>[Late]"),
        ("B2", "[D2]"),
        ("Late", ""),
    ];
    for (component, dependencies) in expected {
        assert_eq!(of(&code, component), dependencies, "{component}");
    }
    assert!(!code.contains("getComponentDepsFactory"), "{code}");
    assert!(
        code.contains(
            r#"(function(){(((typeofngJitMode==="undefined")||ngJitMode)&&i0.ɵɵsetNgModuleScope(M,"#
        ),
        "{code}"
    );
}

/// `hasDirectiveDependencies`: no element of the template can have a directive.
#[test]
fn a_template_without_directives_has_only_dom_instructions() {
    let source = format!(
        "{CORE}import {{ UiModule }} from '@lib/ui';
@Component({{ selector: 'a-1', template: '<i [title]=\"1 | ui\"></i>', imports: [UiModule] }}) export class A1 {{}}
@Component({{ selector: 'a-2', template: '<i ui [title]=\"1\"></i>', imports: [UiModule] }}) export class A2 {{}}
@Component({{ selector: 'a-3', template: '<i [title]=\"1\"></i>@defer {{ <i ui></i> }}', imports: [UiModule] }}) export class A3 {{}}
@Component({{ selector: 'a-4', template: '<i [title]=\"1\"></i>', standalone: false }}) export class A4 {{}}
@NgModule({{ declarations: [A4] }}) export class M {{}}
"
    );
    let dir = TempDir::new().unwrap();
    ui_package(&dir);
    let (code, _) = compile(&dir, "src/app.ts", &source);
    let is_dom_only = |component| {
        code.contains(&format!("type:{component},")) && {
            let definition = code
                .split("defineComponent({")
                .find(|it| it.starts_with(&format!("type:{component},")))
                .unwrap();
            definition.contains("ɵɵdomProperty(")
        }
    };
    assert_eq!(["A1", "A2", "A3", "A4"].map(is_dom_only), [true, false, false, false], "{code}");
}

#[test]
fn a_module_sets_the_scope_of_components_of_other_files() {
    let dir = TempDir::new().unwrap();
    ui_package(&dir);
    let component = format!(
        "{CORE}@Component({{ selector: 'app', template: '<i ui></i>', standalone: false }}) export class App {{}}\n"
    );
    let (code, warnings) = compile(&dir, "src/app.component.ts", &component);
    assert_eq!(warnings, Vec::<String>::new());
    assert_eq!(field(&code, "App", "dependencies"), "i0.ɵɵgetComponentDepsFactory(App)");
    let module = format!(
        "{CORE}import {{ UiModule }} from '@lib/ui';
import {{ App }} from './app.component';
@NgModule({{ declarations: [App], imports: [UiModule], bootstrap: [App] }}) export class AppModule {{}}
"
    );
    let (code, warnings) = compile(&dir, "src/app.module.ts", &module);
    assert_eq!(warnings, Vec::<String>::new());
    assert!(code.contains("i0.ɵɵsetComponentScope(i1.App,()=>[i2.UiDir],()=>[]);"), "{code}");
    assert!(code.contains("ngJitMode)&&i0.ɵɵsetNgModuleScope(AppModule,{"), "{code}");
}

/// Of the scope, a component gets what its template uses. All of it when the template can't be read.
#[test]
fn a_module_reads_the_templates_of_its_components() {
    let dir = TempDir::new().unwrap();
    ui_package(&dir);
    let all = "i1.Cmp,()=>[i2.UiDir,i2.InnerDir,i1.Cmp],()=>[i2.UiPipe]";
    let components = [
        (
            "inline",
            "template: '<i inner>{{ 1 | ui }}</i>'",
            "i1.Cmp,()=>[i2.InnerDir],()=>[i2.UiPipe]",
        ),
        ("deferred", "template: '@defer { <i ui></i> }'", "i1.Cmp,()=>[i2.UiDir],()=>[]"),
        ("recursive", "templateUrl: './recursive.html'", "i1.Cmp,()=>[i1.Cmp],()=>[]"),
        ("slash", "templateUrl: '/recursive.html'", "i1.Cmp,()=>[i1.Cmp],()=>[]"),
        ("constant", "template: `<i ${ATTR}></i>`", "i1.Cmp,()=>[i2.UiDir],()=>[]"),
        // It uses none.
        ("none", "template: '<i other></i>'", ""),
        ("no-html", "templateUrl: './template.pug'", all),
        ("missing", "templateUrl: './missing.html'", all),
        ("unread", "template: UNREAD", all),
        ("broken", "template: '<i ui></b>'", all),
        ("marks", "template: '<i ui>[[ 1 ]]</i>', interpolation: ['[[', ']]']", all),
    ];
    write(&dir, "src/recursive.html", "\u{FEFF}<c-1></c-1>");
    write(&dir, "src/template.pug", "i(ui)");
    write(&dir, "src/attr.ts", "export const ATTR = 'ui';");
    for (name, template, expected) in components {
        let component = format!(
            "{CORE}import {{ ATTR }} from './attr';
import {{ UNREAD }} from 'missing-lib';
@Component({{ selector: 'c-1', {template}, standalone: false }}) export class Cmp {{}}
"
        );
        write(&dir, &format!("src/{name}.ts"), &component);
        let module = format!(
            "{CORE}import {{ UiModule }} from '@lib/ui';
import {{ Cmp }} from './{name}';
@NgModule({{ declarations: [Cmp], imports: [UiModule] }}) export class CmpModule {{}}
"
        );
        let (code, warnings) = compile(&dir, "src/module.ts", &module);
        assert!(warnings.is_empty(), "{name}: {warnings:?}");
        let statement = code.split("ɵɵsetComponentScope(").nth(1);
        let statement = statement.map(|it| it.split_once(");").unwrap().0).unwrap_or_default();
        assert_eq!(statement, expected, "{name}");
        // A change of one of these files changes the code.
        if name == "recursive" {
            let files = transform(&dir, "src/module.ts", &module, &full()).dependencies;
            for file in ["src/recursive.ts", "src/recursive.html"] {
                assert!(files.iter().any(|it| Path::new(it).ends_with(file)), "{files:?}");
            }
        }
    }
}

/// The class of a component may not exist yet when the file of its module runs. So the runtime gets a
/// module with what such components use, which it reads later.
#[test]
fn a_component_whose_file_loads_its_module_is_read_later() {
    let dir = TempDir::new().unwrap();
    ui_package(&dir);
    for (name, template) in [("A", "<i ui></i>"), ("B", "<i ui>{{ 1 | ui }}</i>")] {
        let source = format!(
            "{CORE}import {{ AppModule }} from './app.module';
@Component({{ selector: 'c-{name}', template: '{template}', standalone: false }}) export class {name} {{ module = AppModule; }}
"
        );
        write(&dir, &format!("src/{name}.ts"), &source);
    }
    let module = format!(
        "{CORE}import {{ UiModule }} from '@lib/ui';
import {{ A }} from './A';
import {{ B }} from './B';
@NgModule({{ declarations: [A, B], imports: [UiModule] }}) export class AppModule {{}}
"
    );
    let (code, warnings) = compile(&dir, "src/app.module.ts", &module);
    assert_eq!(warnings, Vec::<String>::new());
    assert!(!code.contains("setComponentScope"), "{code}");
    assert!(
        code.contains(
            "i0.ɵɵsetNgModuleScope({ɵmod:i0.ɵɵdefineNgModule({type:AppModule})},\
             {declarations:()=>[i1.A,i2.B],\
             imports:()=>[{ɵmod:i0.ɵɵdefineNgModule({type:AppModule,exports:()=>[i3.UiDir,i3.UiPipe]})}]});"
        ),
        "{code}"
    );
    assert!(code.contains("ngJitMode)&&i0.ɵɵsetNgModuleScope(AppModule,{"), "{code}");
}

/// The runtime then reads what the modules export, which the linker has left out.
#[test]
fn an_unread_scope_is_found_at_run_time() {
    let dir = TempDir::new().unwrap();
    ui_package(&dir);
    shared_module(&dir);
    let source = format!(
        "{CORE}import {{ UiModule, UnreadModule }} from '@lib/ui';
import {{ SharedModule }} from './shared';
import {{ more }} from 'missing-lib';
@Component({{ selector: 'a-1', template: '<i ui></i>', imports: [UiModule, SharedModule, more] }}) export class A1 {{}}
@Component({{ selector: 'a-2', template: '<i ui></i>', imports: [UiModule, UnreadModule] }}) export class A2 {{}}
@Component({{ selector: 'a-3', template: '<i ui></i>', imports: [UiModule] }}) export class A3 {{}}
"
    );
    let (code, warnings) = compile(&dir, "src/app.ts", &source);
    assert_eq!(
        warnings,
        [
            "Could not read what 'more' in '@Component.imports' of 'A1' is.",
            "Could not read what 'UnreadModule' in '@Component.imports' of 'A2' exports.",
        ]
    );
    assert_eq!(
        field(&code, "A1", "dependencies"),
        "i0.ɵɵgetComponentDepsFactory(A1,[UiModule,SharedModule,more])"
    );
    assert_eq!(field(&code, "A3", "dependencies"), "[UiModule,i1.UiDir]");
    assert!(
        code.contains("i1.UiModule.ɵmod.exports=()=>[i1.UiDir,i1.UiPipe,i1.InnerDir];"),
        "{code}"
    );
    assert_eq!(code.matches("UiModule.ɵmod.exports=").count(), 1, "{code}");
    assert!(
        code.contains("i2.SharedModule.ɵmod.exports=()=>[i2.Own,i1.UiDir,i1.InnerDir,i1.UiPipe];"),
        "{code}"
    );
}

#[test]
fn a_module_with_an_unread_scope_keeps_it() {
    let dir = TempDir::new().unwrap();
    ui_package(&dir);
    let source = format!(
        "{CORE}import {{ UiModule, UnreadModule }} from '@lib/ui';
@Component({{ selector: 'a-1', template: '<i ui></i>', standalone: false }}) export class A1 {{}}
@NgModule({{ declarations: [A1], imports: [UiModule, UnreadModule] }}) export class M1 {{}}
@NgModule({{ exports: [UnreadModule] }}) export class M2 {{}}
@NgModule({{ exports: [UiModule] }}) export class M3 {{}}
"
    );
    let (code, warnings) = compile(&dir, "src/app.ts", &source);
    assert_eq!(
        warnings,
        [
            "Could not read what 'UnreadModule' in '@NgModule.imports' of 'M1' exports.",
            "Could not read what 'UnreadModule' in '@NgModule.imports' of 'M2' exports.",
        ]
    );
    assert_eq!(field(&code, "A1", "dependencies"), "i0.ɵɵgetComponentDepsFactory(A1)");
    for module in ["M1", "M2"] {
        assert!(code.contains(&format!("{{i0.ɵɵsetNgModuleScope({module},")), "{code}");
    }
    assert!(code.contains("ngJitMode)&&i0.ɵɵsetNgModuleScope(M3,{"), "{code}");
    assert!(code.contains("i1.UiModule.ɵmod.exports=()=>["), "{code}");
}

/// ngtsc has the module of the component set the scope then. A function reads it late enough.
#[test]
fn a_class_whose_file_loads_the_component_is_read_later() {
    let dir = TempDir::new().unwrap();
    let source = |imports: &str| {
        format!(
            "{CORE}import {{ B }} from './b';
@Component({{ selector: 'a-1', template: '<b-1/>', {imports} }}) export class A {{}}
@NgModule({{ declarations: [], imports: [B] }}) export class M {{}}
"
        )
    };
    write(
        &dir,
        "src/b.ts",
        &format!(
            "{CORE}import {{ A }} from './a';
@Component({{ selector: 'b-1', template: '<a-1/>', imports: [forwardRef(() => A)] }}) export class B {{}}
"
        ),
    );
    let (code, _) = compile(&dir, "src/a.ts", &source("imports: [forwardRef(() => B)]"));
    assert_eq!(field(&code, "A", "dependencies"), "function(){return[B];}");
}

#[test]
fn only_a_full_compilation_without_hmr_and_jit_is_static() {
    let source = format!(
        "{CORE}@Directive({{ selector: '[d]' }}) export class D {{}}
@Component({{ selector: 'a-1', template: '<i d></i>', imports: [D] }}) export class A {{}}
"
    );
    let dir = TempDir::new().unwrap();
    let dependencies = |options: TransformOptions| {
        let result = transform(&dir, "src/app.ts", &source, &options);
        field(&compact(&result.code), "A", "dependencies").to_string()
    };
    assert_eq!(dependencies(full()), "[D]");
    let at_run_time = "i0.ɵɵgetComponentDepsFactory(A,[D])";
    assert_eq!(dependencies(TransformOptions { hmr: true, ..full() }), at_run_time);
    let without = TransformOptions { static_dependencies: false, ..full() };
    assert_eq!(dependencies(without), at_run_time);
    let without = TransformOptions { resolve_imported_values: false, ..full() };
    assert_eq!(dependencies(without), at_run_time);
}

/// `ɵɵngDeclareNgModule` as Angular's linker writes it, and a library in full mode.
#[test]
fn the_linker_leaves_the_scope_out() {
    let code = r#"import * as i0 from '@angular/core';
class D {}
class M {}
M.ɵmod = i0.ɵɵngDeclareNgModule({ minVersion: "14.0.0", version: "22.0.0", ngImport: i0, type: M, bootstrap: [D], declarations: [D], imports: [D], exports: [D], id: "m" });
class N {}
N.ɵmod = i0.ɵɵdefineNgModule({ type: N });
(function () { (typeof ngJitMode === "undefined" || ngJitMode) && i0.ɵɵsetNgModuleScope(N, { exports: [D] }); })();
"#;
    let link = |options: LinkOptions| {
        compact(&link_with_options(&Allocator::default(), code, "lib.mjs", &options).code)
    };
    let linked = link(LinkOptions { omit_ng_module_scope: true, ..Default::default() });
    assert!(linked.contains(r#"i0.ɵɵdefineNgModule({type:M,bootstrap:[D],id:"m"})"#), "{linked}");
    assert!(linked.contains("i0.ɵɵdefineNgModule({type:N})"), "{linked}");
    assert!(linked.contains("||ngJitMode)&&i0.ɵɵsetNgModuleScope(N"), "{linked}");
    let linked = link(LinkOptions::default());
    assert!(linked.contains("exports:()=>[D]"), "{linked}");
    let linked = link(LinkOptions {
        omit_ng_module_scope: true,
        linker_jit_mode: true,
        ..Default::default()
    });
    assert!(linked.contains("exports:[D]"), "{linked}");
}
