//! `compile_component_hmr_update` compiles a component's HMR update with the
//! options of the full transform, so the template fields it installs are the
//! ones `transform_angular_file` puts in the ɵcmp.

use oxc_allocator::Allocator;
use oxc_angular_compiler::{
    AngularVersion, ComponentHmrUpdate, ComponentHmrUpdateInput, HmrForm, HmrUpdateModuleOptions,
    ResolvedResources, TransformOptions, compile_component_hmr_update, compile_template_for_hmr,
    component_hmr_fingerprint, generate_hmr_update_module, transform_angular_file,
};

const PATH: &str = "/app/src/x.component.ts";

fn component(metadata: &str, template: &str) -> String {
    format!(
        "import {{ Component }} from '@angular/core';\n\
         @Component({{ selector: 'x-cmp', {metadata} template: {template:?} }})\n\
         export class X {{ name = 'x'; }}\n"
    )
}

fn transform(
    source: &str,
    options: &TransformOptions,
    resources: Option<&ResolvedResources>,
) -> String {
    let allocator = Allocator::default();
    let result = transform_angular_file(&allocator, PATH, source, Some(options), resources);
    assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
    result.code
}

fn update(
    source: &str,
    options: &TransformOptions,
    resources: Option<&ResolvedResources>,
) -> ComponentHmrUpdate {
    let allocator = Allocator::default();
    let input = ComponentHmrUpdateInput { class_name: "X", ..Default::default() };
    let update =
        compile_component_hmr_update(&allocator, PATH, source, &input, Some(options), resources);
    assert!(update.diagnostics.is_empty(), "{:?}", update.diagnostics);
    update
}

/// `options` with HMR on, as the dev server compiles.
fn hmr(options: TransformOptions) -> TransformOptions {
    TransformOptions { hmr: true, ..options }
}

/// `code` with the whitespace the emitter's line wrapping puts in left out.
/// String literals keep theirs escaped, so nothing a template decides is lost.
fn squash(code: &str) -> String {
    code.chars().filter(|c| !c.is_whitespace()).collect()
}

/// The update's template function is the one the full transform emits, but for the name of
/// `@angular/core`.
fn assert_template_matches_transform(update: &ComponentHmrUpdate, code: &str) {
    assert!(update.module.is_some());
    assert_ne!(update.template_js, "");
    assert!(
        squash(code).contains(&squash(&update.template_js.replace("ɵhmr0.", "i0."))),
        "template\n{}\nis not in the transform output\n{code}",
        update.template_js
    );
}

#[test]
fn keeps_whitespace_the_decorator_preserves() {
    let source =
        component("preserveWhitespaces: true,", "<div>\n  <span> {{ name }} </span>\n</div>");
    let options = hmr(TransformOptions::default());
    let update = update(&source, &options, None);
    assert_template_matches_transform(&update, &transform(&source, &options, None));
    assert!(update.template_js.contains(r#"ɵɵtext(1,"\n  ")"#), "{}", update.template_js);
}

#[test]
fn keeps_whitespace_the_project_option_preserves() {
    let source = component("", "<div>\n  <span> {{ name }} </span>\n</div>");
    let options = hmr(TransformOptions { preserve_whitespaces: Some(true), ..Default::default() });
    let update = update(&source, &options, None);
    assert_template_matches_transform(&update, &transform(&source, &options, None));
    assert!(update.template_js.contains(r#"ɵɵtext(1,"\n  ")"#), "{}", update.template_js);
}

/// A template literal over several lines in a child view.
#[test]
fn keeps_the_text_of_a_template_literal() {
    let source = component("", "@if (a) { {{ f(`a\n${name}\n`) }} }");
    let options = hmr(TransformOptions::default());
    let update = update(&source, &options, None);
    let literal = "f(`a\n${ctx_r0.name}\n`)";
    assert!(transform(&source, &options, None).contains(literal));
    let module = update.module.unwrap();
    assert!(module.contains(literal), "{module}");
}

#[test]
fn names_i18n_messages_after_the_file() {
    let source = component("", "<p i18n>Hello {{ name }}</p>");
    let options = hmr(TransformOptions { i18n_use_external_ids: false, ..Default::default() });
    let update = update(&source, &options, None);
    let code = transform(&source, &options, None);
    assert_template_matches_transform(&update, &code);
    let consts = update.consts_js();
    assert!(squash(&code).contains(&squash(consts)), "consts\n{consts}\nare not in\n{code}");
    assert!(consts.contains("MSG_"), "{consts}");

    // The template-only compile has no file to name them after.
    let allocator = Allocator::default();
    let old =
        compile_template_for_hmr(&allocator, "<p i18n>Hello {{ name }}</p>", "X", PATH, &options)
            .unwrap();
    assert_ne!(old.consts_js.as_deref(), Some(consts));
}

/// Help text of the error diagnostics, which say where a template error is.
fn error_locations(diagnostics: &[oxc_diagnostics::OxcDiagnostic]) -> Vec<String> {
    diagnostics
        .iter()
        .filter(|d| d.severity == oxc_diagnostics::Severity::Error)
        .map(|d| d.help.as_deref().unwrap_or_default().to_string())
        .collect()
}

#[test]
fn locates_template_errors_in_the_file_like_the_transform() {
    let options = hmr(TransformOptions::default());
    let input = ComponentHmrUpdateInput { class_name: "X", ..Default::default() };

    // An inline template is part of the source: `file:line:column` in it.
    let source = "import { Component } from '@angular/core';\n\
                  @Component({ selector: 'x-cmp', template: `<div>\n  <span>\n</div>` })\n\
                  export class X {}\n";
    let allocator = Allocator::default();
    let update =
        compile_component_hmr_update(&allocator, PATH, source, &input, Some(&options), None);
    let transformed = transform_angular_file(&allocator, PATH, source, Some(&options), None);
    assert!(update.module.is_none());
    let locations = error_locations(&update.diagnostics);
    assert_ne!(locations.len(), 0);
    assert!(locations.iter().all(|l| l == &format!("{PATH}:4:1")), "{locations:?}");
    assert_eq!(locations, error_locations(&transformed.diagnostics));

    // An external one: `templateUrl:line:column`.
    let source = "import { Component } from '@angular/core';\n\
                  @Component({ selector: 'x-cmp', templateUrl: './x.html' })\n\
                  export class X {}\n";
    let resources = ResolvedResources {
        templates: [("./x.html".into(), "<b>\n</i>".into())].into(),
        styles: std::collections::HashMap::default(),
    };
    let update = compile_component_hmr_update(
        &allocator,
        PATH,
        source,
        &input,
        Some(&options),
        Some(&resources),
    );
    let transformed =
        transform_angular_file(&allocator, PATH, source, Some(&options), Some(&resources));
    let locations = error_locations(&update.diagnostics);
    assert_eq!(locations, ["./x.html:2:1"]);
    assert_eq!(locations, error_locations(&transformed.diagnostics));

    // The template-only compile knows neither.
    let old = compile_template_for_hmr(&allocator, "<b>\n</i>", "X", PATH, &options).unwrap_err();
    assert_eq!(error_locations(&old), ["line 2, column 1 of the template"]);
}

#[test]
fn takes_template_and_styles_from_the_resources() {
    let source = "import { Component } from '@angular/core';\n\
                  @Component({ selector: 'x-cmp', templateUrl: './x.html', styleUrl: './x.css', styles: ['b { color: blue }'] })\n\
                  export class X {}\n";
    let resources = || ResolvedResources {
        templates: [(
            "./x.html".into(),
            "<link rel=\"stylesheet\" href=\"./link.css\"><b>x</b>".into(),
        )]
        .into(),
        styles: [
            ("./x.css".into(), vec!["b { color: red }".into()]),
            ("./link.css".into(), vec!["b { color: green }".into()]),
        ]
        .into(),
    };
    let options = hmr(TransformOptions::default());
    let resources = resources();
    let update = update(source, &options, Some(&resources));
    let code = transform(source, &options, Some(&resources));
    assert_template_matches_transform(&update, &code);
    assert_eq!(update.template_url.as_deref(), Some("./x.html"));
    assert_eq!(update.style_urls, ["./x.css"]);
    assert_eq!(update.template_style_urls, ["./link.css"]);
    assert_eq!(update.missing_style_urls, Vec::<String>::new());
    let styles = update.styles.as_deref().unwrap();
    assert_eq!(styles.len(), 3);
    for style in styles {
        assert!(
            squash(&code).contains(&squash(&format!("{style:?}"))),
            "{style}\nis not in\n{code}"
        );
    }
    // ngtsc's order: `styleUrl`, the template's links, then `styles`.
    assert!(styles[0].contains("red") && styles[1].contains("green") && styles[2].contains("blue"));
}

#[test]
fn reports_resources_it_was_not_given() {
    let source = "import { Component } from '@angular/core';\n\
                  @Component({ selector: 'x-cmp', templateUrl: './x.html', styleUrls: ['./x.css'] })\n\
                  export class X {}\n";
    let options = hmr(TransformOptions::default());
    let update = update(source, &options, None);
    assert!(update.module.is_none());
    assert_eq!(update.missing_template_url.as_deref(), Some("./x.html"));
    assert_eq!(update.missing_style_urls, ["./x.css"]);

    // With the template but not the stylesheet, nothing is known about the
    // styles, so the update keeps the live ones.
    let resources = ResolvedResources {
        templates: [("./x.html".into(), "<link rel=\"stylesheet\" href=\"l.css\"><b>x</b>".into())]
            .into(),
        styles: std::collections::HashMap::default(),
    };
    let update = self::update(source, &options, Some(&resources));
    assert_eq!(update.missing_style_urls, ["./x.css", "l.css"]);
    assert_eq!(update.styles, None);
    assert!(!update.module.as_deref().unwrap().contains("styles:"));
}

#[test]
fn clears_styles_only_for_the_source_the_component_was_compiled_from() {
    let source = component("", "<b>x</b>");
    let options = hmr(TransformOptions::default());
    let allocator = Allocator::default();
    let compiled = component_hmr_fingerprint(&allocator, PATH, &source, &["X"]).fingerprint;

    let run = |fingerprint: &str| {
        let allocator = Allocator::default();
        let input = ComponentHmrUpdateInput {
            class_name: "X",
            source_fingerprint: Some(fingerprint),
            compiled_class_names: Some(&["X"]),
        };
        compile_component_hmr_update(&allocator, PATH, &source, &input, Some(&options), None)
    };
    let update = run(&compiled);
    assert_eq!(update.fingerprint.as_deref(), Some(compiled.as_str()));
    assert_eq!(update.styles, Some(vec![]));
    let module = squash(update.module.as_deref().unwrap());
    assert!(module.contains("X.ɵcmp=/*@__PURE__*/ɵhmr0.ɵɵdefineComponent({"), "{module}");
    assert!(!module.contains("styles"), "{module}");

    let update = run("another source");
    assert_eq!(update.styles, None);
    assert!(!update.module.as_deref().unwrap().contains("styles:"));
}

/// The `encapsulation` of ngtsc's `ɵɵdefineComponent` follows the styles: a component
/// without any gets `None`. The live definition may have the other one, so a module that copies it
/// writes it too.
#[test]
fn emulated_encapsulation_follows_the_styles() {
    let options = hmr(TransformOptions::default());
    let module = |metadata: &str, template: &str| {
        let source = format!(
            "import {{ ViewEncapsulation }} from '@angular/core';\n{}",
            component(metadata, template)
        );
        squash(&update(&source, &options, None).module.unwrap())
    };
    let shimmed = r#"styles:["b[_ngcontent-%COMP%]{color:red}"]})"#;
    assert!(module("styles: 'b{color:red}',", "<b>x</b>").contains(shimmed));
    assert!(module("", "<style>b{color:red}</style><b>x</b>").contains(shimmed));
    assert!(module("styles: '',", "<b>x</b>").contains(",encapsulation:2})"));
    for (mode, value) in [("None", 2), ("ShadowDom", 3)] {
        let metadata =
            format!("encapsulation: ViewEncapsulation.{mode}, styles: 'b{{color:red}}',");
        let expected = format!(r#"styles:["b{{color:red}}"],encapsulation:{value}}})"#);
        assert!(module(&metadata, "<b>x</b>").contains(&expected), "{mode}");
    }

    let copy = |metadata: &str| {
        let allocator = Allocator::default();
        let input = ComponentHmrUpdateInput {
            class_name: "X",
            source_fingerprint: Some("another source"),
            ..Default::default()
        };
        let source = format!(
            "import {{ ViewEncapsulation }} from '@angular/core';\n{}",
            component(metadata, "<b>x</b>")
        );
        let update =
            compile_component_hmr_update(&allocator, PATH, &source, &input, Some(&options), None);
        squash(&update.module.unwrap())
    };
    let shimmed = r#"styles:["b[_ngcontent-%COMP%]{color:red}",],encapsulation:0,"#;
    assert!(copy("styles: 'b{color:red}',").contains(shimmed));
    assert!(!copy("").contains("encapsulation"));
    // Another mode does not depend on the styles, and an edit of it reloads the page.
    assert!(
        !copy("encapsulation: ViewEncapsulation.None, styles: 'b{color:red}',")
            .contains("encapsulation")
    );
}

#[test]
fn sends_nothing_for_an_empty_template_file_or_another_class() {
    let options = hmr(TransformOptions::default());
    let resources = ResolvedResources {
        templates: [("./x.html".to_string(), String::new())].into_iter().collect(),
        ..Default::default()
    };
    let external = component("templateUrl: './x.html',", "").replace(" template: \"\"", "");
    assert!(update(&external, &options, Some(&resources)).module.is_none());
    // One written in the class is.
    assert!(update(&component("", ""), &options, None).module.is_some());

    let allocator = Allocator::default();
    let input = ComponentHmrUpdateInput { class_name: "Y", ..Default::default() };
    let source = component("", "<b>x</b>");
    let update =
        compile_component_hmr_update(&allocator, PATH, &source, &input, Some(&options), None);
    assert!(update.module.is_none());
    assert_eq!(update.diagnostics.len(), 0, "{:?}", update.diagnostics);
}

/// What ngtsc passes is what its definition, factory and class metadata read, in that order
/// (`hmr_spec.ts` in compiler-cli).
#[test]
fn passes_the_modules_and_names_the_definition_reads() {
    let source = "import { Component, InjectionToken, Optional } from '@angular/core';\n\
                  import { Dep } from './dep';\n\
                  import type { Unread } from './unread';\n\
                  import * as tokens from './tokens';\n\
                  const token = new InjectionToken<number>('TEST');\n\
                  const value = 5, unread = 6;\n\
                  function condition() { return true; }\n\
                  @Component({ template: '{{ unread }}', providers: [\n\
                    { provide: token, useFactory: (param: Unread) => { const local = value; return local + param; } },\n\
                    { provide: tokens.A, useValue: condition() ? { value } : null },\n\
                  ] })\n\
                  export class X {\n\
                    unread = unread;\n\
                    constructor(@Optional() dep: Dep) {}\n\
                  }\n";
    let options = hmr(TransformOptions::default());
    let code = squash(&transform(source, &options, None));
    let locals = "token,value,tokens,condition,Component,Optional";
    assert!(code.contains("import*asi1from'./dep';"), "{code}");
    assert!(
        code.contains(&format!(
            "i0.ɵɵreplaceMetadata(X,m.default,[i0,i1],[{locals}],import.meta,id)"
        )),
        "{code}"
    );
    let module = squash(update(source, &options, None).module.as_deref().unwrap());
    assert!(
        module.contains(&format!(
            "exportdefaultfunctionX_UpdateMetadata(X,ɵɵnamespaces,{locals}){{\
             constɵhmr0=ɵɵnamespaces[0];constɵhmr1=ɵɵnamespaces[1];"
        )),
        "{module}"
    );
    assert!(module.contains("ɵhmr0.ɵɵdirectiveInject(ɵhmr1.Dep,8)"), "{module}");
    assert!(module.contains("ɵhmr0.ɵsetClassMetadata(X,"), "{module}");
    assert!(module.contains("ɵhmr0.ɵsetClassDebugInfo(X,"), "{module}");
    assert!(!module.contains("i0."), "{module}");
}

fn at(version: &str) -> TransformOptions {
    hmr(TransformOptions {
        angular_version: Some(AngularVersion::parse(version).unwrap()),
        ..TransformOptions::default()
    })
}

const HMR_SOURCE: &str = "import { Component } from '@angular/core';\n\
                          import { Dep } from './dep';\n\
                          const k = 1;\n\
                          @Component({ template: 'x', providers: [{ provide: 'k', useValue: k }] })\n\
                          export class X { constructor(dep: Dep) {} }\n";

/// The two sides of each change of the form, compared with the ngtsc of the version. Each form was
/// also run on the `@angular/core` of its versions.
#[test]
fn hmr_code_has_the_form_of_the_version() {
    let id = "%2Fapp%2Fsrc%2Fx.component.ts%40X";
    let url = |path| format!("(\"{path}?c={id}&t=\"+encodeURIComponent(t))");
    let absolute = url("/@ng/component");
    let resolved = format!("newURL({absolute},import.meta.url).href");
    let relative = format!("newURL({},import.meta.url).href", url("./@ng/component"));
    let by_id = "newURL((((\"./@ng/component?c=\"+id)+\"&t=\")+encodeURIComponent(t)),import.meta.url).href";
    let function = "i0.ɵɵgetReplaceMetadataURL(id,t,import.meta.url)";
    for (versions, url, has_modules, has_id) in [
        (&["19.0.1", "19.1.0-next.0"][..], &*absolute, false, false),
        (&["19.0.2", "19.0.7", "19.1.0-next.1", "19.1.0-rc.0"], &absolute, true, false),
        (&["19.1.0", "19.1.1"], &resolved, true, false),
        (&["19.1.2", "19.1.5", "19.2.0-next.0", "19.2.0-next.2"], &relative, true, false),
        (
            &["19.1.6", "19.1.8", "19.2.0-next.3", "19.2.11", "20.0.0-next.0", "20.0.0-rc.1"],
            by_id,
            true,
            true,
        ),
        (&["19.2.12", "19.2.17", "20.0.0-rc.2", "20.0.0", "22.3.4"], function, true, true),
    ] {
        for version in versions {
            let options = at(version);
            let code = squash(&transform(HMR_SOURCE, &options, None));
            let start =
                code.find("(()=>{functionX_HmrLoad").or(code.find("(()=>{constid=")).unwrap();
            let arguments = match (has_modules, has_id) {
                (false, _) => "i0,[k,Component,i1]",
                (true, false) => "[i0,i1],[k,Component]",
                (true, true) => "[i0,i1],[k,Component],import.meta,id",
            };
            let (declaration, id) = if has_id {
                (format!("constid=\"{id}\";"), "id".to_string())
            } else {
                (String::new(), format!("\"{id}\""))
            };
            let dev = "((typeofngDevMode===\"undefined\")||ngDevMode)&&";
            let mut expected = format!(
                "(()=>{{{declaration}functionX_HmrLoad(t){{import(/*@vite-ignore*/{url})\
                 .then((m)=>(m.default&&i0.ɵɵreplaceMetadata(X,m.default,{arguments})));}}\
                 ({dev}X_HmrLoad(Date.now()));\
                 ({dev}(import.meta.hot&&import.meta.hot.accept(()=>{{}})));\
                 ({dev}(import.meta.hot&&import.meta.hot.on(\"angular:component-update\",\
                 (d)=>((d.id==={id})&&X_HmrLoad(d.timestamp)))));"
            );
            if has_id {
                expected.push_str(&format!(
                    "({dev}(import.meta.hot&&import.meta.hot.on(\"angular:invalidate\",\
                     (d)=>((d.id==={id})&&location.reload()))));"
                ));
            }
            expected.push_str("})();");
            assert_eq!(&code[start..], expected, "{version}");

            let module = squash(update(HMR_SOURCE, &options, None).module.as_deref().unwrap());
            let (header, core) = if has_modules {
                (
                    "(X,ɵɵnamespaces,k,Component){\
                     constɵhmr0=ɵɵnamespaces[0];constɵhmr1=ɵɵnamespaces[1];",
                    "ɵhmr0",
                )
            } else {
                // ngtsc doesn't pass `i1`, and reads it in the factory all the same.
                ("(X,__ngCore__,k,Component,ɵhmr1){", "__ngCore__")
            };
            assert!(module.contains(&format!("X_UpdateMetadata{header}")), "{version}: {module}");
            for read in ["ɵɵdirectiveInject(ɵhmr1.Dep)", "ɵɵdefineComponent(", "ɵɵtext(0,"] {
                assert!(module.contains(&format!("{core}.{read}")), "{version}: {module}");
            }
            assert!(!module.contains("i0.") && !module.contains("i1."), "{version}: {module}");
        }
    }
}

/// `ɵɵreplaceMetadata` of 19.0.0 calls a method that doesn't exist, and that of 19.0.1 to 19.1.1
/// attaches a second shadow root. Without the code, the development server reloads the page.
#[test]
fn a_component_that_the_version_cannot_update_has_no_hmr_code() {
    let shadow = |name| {
        format!(
            "import {{ Component, ViewEncapsulation }} from '@angular/core';\n\
             @Component({{ template: 'x', encapsulation: ViewEncapsulation.{name} }})\n\
             export class X {{}}\n"
        )
    };
    for (source, version, has_code) in [
        (HMR_SOURCE, "19.0.0", false),
        (HMR_SOURCE, "19.0.0-rc.3", false),
        (HMR_SOURCE, "19.0.1", true),
        (&shadow("ShadowDom"), "19.0.1", false),
        (&shadow("ShadowDom"), "19.1.1", false),
        (&shadow("ShadowDom"), "19.1.2", true),
        (&shadow("ShadowDom"), "20.0.0", true),
        (&shadow("None"), "19.1.1", true),
        (&shadow("Emulated"), "19.1.1", true),
    ] {
        let options = at(version);
        let allocator = Allocator::default();
        let result = transform_angular_file(&allocator, PATH, source, Some(&options), None);
        assert!(result.diagnostics.is_empty(), "{:?}", result.diagnostics);
        assert_eq!(result.code.contains("HmrLoad"), has_code, "{version}: {}", result.code);
        assert_eq!(result.template_updates.is_empty(), !has_code, "{version}");
        if !has_code {
            let off = TransformOptions { hmr: false, ..options.clone() };
            assert_eq!(result.code, transform(source, &off, None), "{version}");
        }
        assert_eq!(update(source, &options, None).module.is_some(), has_code, "{version}");
    }
}

/// The module of a template alone reads only `@angular/core`.
#[test]
fn a_template_update_has_the_form_of_the_version() {
    for (version, start) in [
        ("19.0.1", "X_UpdateMetadata(X, i0) {\n  X.ɵcmp = {"),
        (
            "19.0.2",
            "X_UpdateMetadata(X, ɵɵnamespaces) {\n  const i0 = ɵɵnamespaces[0];\n  X.ɵcmp = {",
        ),
    ] {
        let module = generate_hmr_update_module(&HmrUpdateModuleOptions {
            component_id: "x.ts@X",
            class_name: "X",
            template: None,
            styles: Some(&[]),
            emulated_encapsulation: true,
            declarations_js: None,
            form: HmrForm::of(AngularVersion::parse(version)).unwrap(),
        });
        assert!(module.contains(start), "{version}: {module}");
    }
}

/// The component runs an older source, whose initializer may pass something else.
#[test]
fn reads_no_names_of_another_source() {
    let source = "import { Component, InjectionToken } from '@angular/core';\n\
                  import { Child } from './child';\n\
                  const token = new InjectionToken<number>('TEST');\n\
                  @Component({ template: '@defer { <child-cmp /> }', imports: [Child], \
                  providers: [{ provide: token, useValue: 1 }] })\n\
                  export class X {}\n";
    let options = hmr(TransformOptions::default());
    let allocator = Allocator::default();
    let input = ComponentHmrUpdateInput {
        class_name: "X",
        source_fingerprint: Some("another source"),
        ..Default::default()
    };
    let update =
        compile_component_hmr_update(&allocator, PATH, source, &input, Some(&options), None);
    let module = squash(update.module.as_deref().unwrap());
    assert!(
        module.contains(
            "X_UpdateMetadata(X,ɵɵnamespaces){constɵhmr0=ɵɵnamespaces[0];\
             functionX_Defer_0_Template"
        ),
        "{module}"
    );
    assert!(module.contains("X.ɵcmp={...X.ɵcmp,decls:3,"), "{module}");
    assert!(module.contains("ɵhmr0.ɵɵdefer(1,0);"), "{module}");
}

/// A class of ngtsc's `hmr_spec.ts` that only a `@defer` block uses.
#[test]
fn passes_what_only_a_defer_block_reads() {
    let source = "import { Component } from '@angular/core';\n\
                  import { Child } from './child';\n\
                  @Component({ template: '@defer { <child-cmp /> }', imports: [Child] })\n\
                  export class X {}\n";
    let options =
        TransformOptions { emit_class_metadata: false, ..hmr(TransformOptions::default()) };
    let code = squash(&transform(source, &options, None));
    assert!(code.contains("m.default,[i0],[Child],"), "{code}");
    let module = squash(update(source, &options, None).module.as_deref().unwrap());
    assert!(module.contains("X_UpdateMetadata(X,ɵɵnamespaces,Child){"), "{module}");
    assert!(module.contains("ɵhmr0.ɵɵgetComponentDepsFactory(X,[Child])"), "{module}");
}

/// ngtsc's `extractHmrMetatadata`: the path relative to the first root that has the file, else
/// the file as `getCanonicalFileName` gives it.
#[test]
fn has_the_path_from_the_root_in_its_id() {
    let source = component("", "<b>x</b>");
    for (roots, case_sensitive, id) in [
        (None, true, "/app/src/x.component.ts@X"),
        (Some(vec!["/other", "/app"]), true, "src/x.component.ts@X"),
        (Some(vec!["/other"]), true, "/app/src/x.component.ts@X"),
        (Some(vec!["/App/SRC"]), true, "/app/src/x.component.ts@X"),
        (Some(vec!["/App/SRC"]), false, "x.component.ts@X"),
    ] {
        let options = hmr(TransformOptions {
            root_dirs: roots.map(|roots| roots.iter().map(ToString::to_string).collect()),
            use_case_sensitive_file_names: case_sensitive,
            ..Default::default()
        });
        let update = update(&source, &options, None);
        assert_eq!(update.component_id, id);
        let first_line = format!("// HMR update for: {id}\n");
        assert!(update.module.unwrap().starts_with(&first_line));
        let allocator = Allocator::default();
        let file = transform_angular_file(&allocator, PATH, &source, Some(&options), None);
        assert_eq!(file.template_updates.keys().collect::<Vec<_>>(), [id]);
        let encoded = id.replace('/', "%2F").replace('@', "%40");
        assert!(squash(&file.code).contains(&format!("constid=\"{encoded}\"")), "{}", file.code);
    }
}

trait ConstsJs {
    fn consts_js(&self) -> &str;
}

impl ConstsJs for ComponentHmrUpdate {
    /// The `consts` the update module writes.
    fn consts_js(&self) -> &str {
        let module = self.module.as_deref().unwrap();
        let start = module.find("consts:").unwrap() + "consts:".len();
        let end = module[start..].find(",template:").unwrap();
        &module[start..start + end]
    }
}

#[test]
fn numbers_constants_like_the_transform_after_selector_attrs_and_queries() {
    let source = "import { Component, ViewChild } from '@angular/core';\n\
                  @Component({ selector: 'button[x-cmp]', host: { '[class.on]': 'on' }, \
                  template: '<input #field [attr.a]=\"[1, name]\"><ng-content select=\"b\"></ng-content>' })\n\
                  export class X { name = 'x'; on = true; @ViewChild('field') field: unknown; }\n";
    let options = hmr(TransformOptions::default());
    let update = update(source, &options, None);
    let code = transform(source, &options, None);
    assert_template_matches_transform(&update, &code);
    let module = update.module.as_deref().unwrap();
    assert!(squash(&code).contains(&squash(update.consts_js())), "{module}");
    assert!(squash(module).contains("ngContentSelectors:_c"), "{module}");
}

/// ngtsc loads nothing lazily with HMR (`canDeferDeps`): the running component passes the class.
#[test]
fn imports_deferred_dependencies_eagerly() {
    let source = "import { Component } from '@angular/core';\n\
                  import { Child } from './child';\n\
                  @Component({ selector: 'x-cmp', deferredImports: { blk: [Child] }, \
                  template: '@defer (name blk) { <child-cmp /> }' })\n\
                  export class X {}\n";
    let options = hmr(TransformOptions::default());
    let update = update(source, &options, None);
    let code = squash(&transform(source, &options, None));
    assert!(!code.contains("import(\"./child\")"), "{code}");
    assert!(code.contains("constX_Defer_1_DepsFn=()=>[Child];"), "{code}");
    assert!(code.contains("m.default,[i0],[Component,Child],"), "{code}");
    let module = squash(update.module.as_deref().unwrap());
    assert!(module.contains("X_UpdateMetadata(X,ɵɵnamespaces,Component,Child){"), "{module}");
    assert!(module.contains("constX_Defer_1_DepsFn=()=>[Child];"), "{module}");
    assert!(module.contains("ɵɵdefer(1,0,X_Defer_1_DepsFn"), "{module}");
}

/// #701: on 20.2.0 to 20.3.0 an `animate.leave` template needs
/// `ɵɵAnimationsFeature()`. A module that defines the component again has it there; one that
/// copies the live definition runs it on the new one.
#[test]
fn runs_the_animations_feature_for_animate_leave() {
    use oxc_angular_compiler::AngularVersion;

    let source = component("", r#"<p animate.leave="out"></p>"#);
    let call = "ɵhmr0.ɵɵAnimationsFeature()(X.ɵcmp);\n}";
    let cases = [
        (Some(AngularVersion::new(20, 2, 0)), true),
        (Some(AngularVersion::new(20, 3, 0)), true),
        (Some(AngularVersion::new(20, 1, 8)), false),
        (Some(AngularVersion::new(20, 3, 1)), false),
        (None, false),
    ];
    for (version, feature) in cases {
        let options = hmr(TransformOptions { angular_version: version, ..Default::default() });
        let module = update(&source, &options, None).module.unwrap();
        let defined = "features:[ɵhmr0.ɵɵAnimationsFeature()]";
        assert_eq!(squash(&module).contains(defined), feature, "{version:?}\n{module}");
        let allocator = Allocator::default();
        let input = ComponentHmrUpdateInput {
            class_name: "X",
            source_fingerprint: Some("another source"),
            ..Default::default()
        };
        let module =
            compile_component_hmr_update(&allocator, PATH, &source, &input, Some(&options), None)
                .module
                .unwrap();
        assert_eq!(module.contains(call), feature, "{version:?}\n{module}");
        assert_eq!(
            transform(&source, &options, None).contains("ɵɵAnimationsFeature()"),
            feature,
            "{version:?}"
        );

        let allocator = Allocator::default();
        let old = compile_template_for_hmr(
            &allocator,
            r#"<p animate.leave="out"></p>"#,
            "X",
            PATH,
            &options,
        )
        .unwrap();
        assert_eq!(old.animations_feature, feature, "{version:?}");
    }

    // `animate.enter` alone needs no feature.
    let source = component("", r#"<p animate.enter="in"></p>"#);
    let options = hmr(TransformOptions {
        angular_version: Some(AngularVersion::new(20, 2, 0)),
        ..Default::default()
    });
    let module = update(&source, &options, None).module.unwrap();
    assert!(!module.contains("AnimationsFeature"), "{module}");
}

/// Another file's `const enum` is no value at runtime. An update looks for
/// reads of one only in what its definitions print of the class.
#[test]
#[cfg(feature = "cross_file_elision")]
fn inlines_the_const_enum_reads_that_the_definitions_print() {
    let source = "import { Component, Inject, ViewChild, viewChild } from '@angular/core';\n\
                  import { E } from './e';\n\
                  import * as all from './e';\n\
                  const unread = E.B;\n\
                  class Other { v = E.B; }\n\
                  @Component({ selector: 'x-cmp', template: '', providers: [\n\
                    { provide: 'a', useFactory: () => { return E.A; } },\n\
                    { provide: 'b', useValue: all.E.B },\n\
                  ] })\n\
                  export class X {\n\
                    signal = viewChild('c', { read: E.A as any });\n\
                    @ViewChild('c', { read: all.E.B }) field = E.B;\n\
                    constructor(@Inject(E.A) a: any) {}\n\
                    method() { return E.B; }\n\
                  }\n";
    let dir = tempfile::TempDir::new().unwrap();
    std::fs::write(dir.path().join("e.ts"), "export const enum E { A = 11, B = 22 }\n").unwrap();
    let path = dir.path().join("x.component.ts");
    let path = path.to_str().unwrap();
    let options = hmr(TransformOptions {
        resolve_imported_values: true,
        emit_class_metadata: true,
        ..Default::default()
    });
    let allocator = Allocator::default();
    let transformed = transform_angular_file(&allocator, path, source, Some(&options), None);
    let code = squash(&transformed.code);
    let input = ComponentHmrUpdateInput { class_name: "X", ..Default::default() };
    let update =
        compile_component_hmr_update(&allocator, path, source, &input, Some(&options), None);
    let module = squash(&update.module.unwrap()).replace("ɵhmr0.", "i0.");

    let part = |start: &str, end: &str| {
        let (_, rest) = module.split_once(start).unwrap_or_else(|| panic!("{start}: {module}"));
        rest.split_once(end).unwrap_or_else(|| panic!("{end}: {module}")).0
    };
    for (part, read) in [
        (part("X.ɵfac=", ";X.ɵcmp="), "ɵɵdirectiveInject(11)"),
        (part("X.ɵcmp=", ",encapsulation:"), "useFactory:()=>{return11;}"),
        (part("X.ɵcmp=", ",encapsulation:"), "ɵɵviewQuery(_c0,5,22"),
        (part("X.ɵcmp=", ",encapsulation:"), "ɵɵviewQuerySignal(ctx.signal,_c0,5,11"),
        (part("i0.ɵsetClassMetadata(X", "));})();"), "useValue:22"),
    ] {
        assert!(part.contains(read), "{read}: {part}");
        assert!(code.contains(part), "{part}\nis not in\n{code}");
    }
}
