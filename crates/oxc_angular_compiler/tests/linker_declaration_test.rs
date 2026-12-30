//! How the linker reads a partial declaration.
//!
//! Angular's linker reads declarations through `AstObject` / `AstValue`
//! (`compiler-cli/linker/src/ast/ast_value.ts`) and throws a `FatalLinkerError` for what doesn't
//! have the expected shape. The expected output and messages are those of
//! `createEs2015LinkerPlugin` of `@angular/compiler-cli` 22.3.4.

use oxc_allocator::Allocator;
use oxc_angular_compiler::AngularVersion;
use oxc_angular_compiler::linker::{
    LinkOptions, LinkResult, UnknownDeclarationVersionHandling, link_with_options,
};

const LATEST: LinkOptions = LinkOptions {
    angular_version: Some(AngularVersion::new(22, 3, 4)),
    sourcemap: false,
    linker_jit_mode: false,
    omit_ng_module_scope: false,
    unknown_declaration_version_handling: UnknownDeclarationVersionHandling::Error,
};

const HEADER: &str = r#"minVersion: "14.0.0", version: "22.0.0", ngImport: i0, type: C"#;

fn link_file(body: &str, options: &LinkOptions) -> LinkResult {
    let code = format!("import * as i0 from \"@angular/core\";\nclass C {{}}\n{body}\n");
    link_with_options(&Allocator::default(), &code, "lib.mjs", options)
}

/// The linked code of `body`, which has no errors, without the white space.
#[track_caller]
fn linked(body: &str) -> String {
    let result = link_file(body, &LATEST);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert!(result.linked, "{}", result.code);
    result.code.split_whitespace().collect()
}

/// The message of the only error of `body`, which stays as it is.
#[track_caller]
fn error(body: &str) -> String {
    let result = link_file(body, &LATEST);
    assert_eq!(result.errors.len(), 1, "{:?}\n{}", result.errors, result.code);
    assert!(!result.linked, "{}", result.code);
    assert!(result.code.contains(body), "{}", result.code);
    result.errors[0].message.to_string()
}

fn component(fields: &str) -> String {
    format!("C.ɵcmp = i0.ɵɵngDeclareComponent({{ {HEADER}, selector: \"c\", {fields} }});")
}

fn directive(fields: &str) -> String {
    format!("C.ɵdir = i0.ɵɵngDeclareDirective({{ {HEADER}, {fields} }});")
}

fn factory(fields: &str) -> String {
    format!("C.ɵfac = i0.ɵɵngDeclareFactory({{ {HEADER}, {fields} }});")
}

fn injectable(fields: &str) -> String {
    format!("C.ɵprov = i0.ɵɵngDeclareInjectable({{ {HEADER}, {fields} }});")
}

#[test]
fn quoted_keys_parentheses_and_repeated_keys_are_read() {
    let plain = linked(&component(
        r#"template: "<b>{{x}}</b>", inputs: { x: "x" }, styles: ["b{color:red}"], dependencies: []"#,
    ));
    assert!(plain.contains(r#"inputs:{x:"x"}"#), "{plain}");
    assert!(plain.contains(r#"styles:["b[_ngcontent-%COMP%]{color:red}"]"#), "{plain}");
    for fields in [
        r#""template": "<b>{{x}}</b>", "inputs": { "x": "x" }, "styles": ["b{color:red}"], "dependencies": []"#,
        r#"template: ("<b>{{x}}</b>"), inputs: ({ x: ("x") }), styles: (["b{color:red}"]), dependencies: ([])"#,
        r#"template: "a", template: "<b>{{x}}</b>", inputs: {}, inputs: { x: "y", x: "x" }, styles: ["b{color:red}"]"#,
    ] {
        assert_eq!(linked(&component(fields)), plain, "{fields}");
    }
}

#[test]
fn quoted_header_and_callee_are_read() {
    let expected =
        "C.ɵfac=functionC_Factory(__ngFactoryType__){returnnew(__ngFactoryType__||C)();}";
    for call in [
        r#"i0.ɵɵngDeclareFactory({ "minVersion": "12.0.0", "version": "20.0.0", "ngImport": i0, "type": C, "deps": [], "target": i0.ɵɵFactoryTarget.Injectable })"#,
        r#"i0["ɵɵngDeclareFactory"]({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: C, deps: [], target: i0.ɵɵFactoryTarget.Injectable })"#,
        r#"i0.ɵɵngDeclareFactory(({ minVersion: "12.0.0", version: "20.0.0", ngImport: i0, type: (C), deps: ([]), target: i0.ɵɵFactoryTarget.Injectable }))"#,
    ] {
        let code = linked(&format!("C.ɵfac = {call};"));
        assert!(code.contains(expected), "{call}:\n{code}");
    }
}

/// An optional call is another node for Babel, and a spread argument no expression.
#[test]
fn other_calls_stay() {
    let meta = format!("{{ {HEADER}, deps: [], target: i0.ɵɵFactoryTarget.Injectable }}");
    for call in [
        format!("i0?.ɵɵngDeclareFactory({meta})"),
        format!("i0.ɵɵngDeclareFactory?.({meta})"),
        format!("i0.ɵɵngDeclareFactory(...[{meta}])"),
    ] {
        let body = format!("C.ɵfac = {call};");
        let result = link_file(&body, &LATEST);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        assert!(!result.linked && result.code.contains(&body), "{}", result.code);
    }
}

/// Generated names come from the last name of `type`, and `ngImport` may be any expression.
#[test]
fn type_and_ng_import_may_be_members() {
    let code = linked(
        r#"const ns = { C };
ns.C.ɵfac = i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "22.0.0", ngImport: i0, type: ns.C, deps: null, target: i0.ɵɵFactoryTarget.Injectable });
ns.C.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "17.0.0", version: "22.0.0", ngImport: i0, type: ns.C, selector: "c", template: "@if (x) {<b (click)='y()'></b>}" });"#,
    );
    for expected in [
        "letɵC_BaseFactory;",
        "functionC_Factory(__ngFactoryType__)",
        "(ɵC_BaseFactory=i0.ɵɵgetInheritedFactory(ns.C))",
        "__ngFactoryType__||ns.C)",
        "functionC_Conditional_0_Template(rf,ctx)",
        "i0.ɵɵdefineComponent({type:ns.C,",
    ] {
        assert!(code.contains(expected), "missing {expected} in\n{code}");
    }

    let code = r#"import * as core from "@angular/core";
class C {}
C.ɵfac = core.ng.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "20.0.0", ngImport: core.ng, type: C, deps: [{ token: A }], target: core.ng.ɵɵFactoryTarget.Injectable });
C.ɵcmp = core.ng.ɵɵngDeclareComponent({ minVersion: "12.0.0", version: "22.0.0", ngImport: core.ng, type: C, selector: "c", template: "<b>{{x}}</b>" });
"#;
    let result = link_with_options(&Allocator::default(), code, "lib.mjs", &LATEST);
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    assert!(result.code.contains("(core.ng.ɵɵinject(A))"), "{}", result.code);
    assert!(result.code.contains("core.ng.ɵɵdomElementStart(0,"), "{}", result.code);
    assert!(!result.code.contains("i0."), "{}", result.code);
}

#[test]
fn async_metadata_takes_any_function() {
    let call = |resolve_metadata: &str| {
        format!(
            "i0.ɵɵngDeclareClassMetadataAsync({{ {HEADER}, resolveDeferredDeps: () => [import(\"./a\").then(m => m.A)], resolveMetadata: {resolve_metadata} }});"
        )
    };
    let metadata =
        "{ decorators: [{ type: Component }], ctorParameters: null, propDecorators: null }";
    for resolve_metadata in [
        format!("A => ({metadata})"),
        format!("A => {{ return {metadata}; }}"),
        format!("function (A) {{ return {metadata}; }}"),
    ] {
        let code = linked(&call(&resolve_metadata));
        assert!(
            code.contains("(A)=>{i0.ɵsetClassMetadata(C,[{type:Component}],null,null);}"),
            "{resolve_metadata}:\n{code}"
        );
    }
    for (resolve_metadata, expected) in [
        ("foo", "Unsupported `resolveMetadata` value. Expected a function."),
        (
            "A => { foo(); return {}; }",
            "Unsupported syntax, expected a function body with a single return statement.",
        ),
        ("A => ({})", "Expected property 'decorators' to be present."),
        ("({ A }) => ({ decorators: [] })", "Unsupported syntax, expected an identifier."),
    ] {
        assert_eq!(error(&call(resolve_metadata)), expected, "{resolve_metadata}");
    }
}

#[test]
fn inputs_are_as_short_as_angular_writes_them() {
    let input = |name: &str, public: &str, signal: bool, transform: &str| {
        format!(
            r#"{{ classPropertyName: "{name}", publicName: "{public}", isSignal: {signal}, isRequired: false, transformFunction: {transform} }}"#
        )
    };
    for (declared, expected) in [
        (input("a", "a", true, "null"), r#"a:[1,"a"]"#),
        (input("a", "b", true, "null"), r#"a:[1,"b","a"]"#),
        (input("a", "a", false, "null"), r#"a:"a""#),
        (input("a", "a", false, "t"), r#"a:[2,"a","a",t]"#),
        (r#""b""#.to_string(), r#"a:[0,"b","a"]"#),
        (r#"["a", "a"]"#.to_string(), r#"a:"a""#),
        (r#"["b", "a", t]"#.to_string(), r#"a:[2,"b","a",t]"#),
    ] {
        let code = linked(&directive(&format!("inputs: {{ a: {declared} }}")));
        assert!(code.contains(&format!("inputs:{{{expected}}}")), "{declared}:\n{code}");
    }
}

#[test]
fn empty_lists_are_left_out() {
    let module = linked(&format!(
        "C.ɵmod = i0.ɵɵngDeclareNgModule({{ {HEADER}, bootstrap: [], imports: [], schemas: [] }});"
    ));
    assert!(module.contains("i0.ɵɵdefineNgModule({type:C});"), "{module}");
    let injector = linked(&format!(
        "C.ɵinj = i0.ɵɵngDeclareInjector({{ {HEADER}, providers: [], imports: [] }});"
    ));
    assert!(injector.contains("i0.ɵɵdefineInjector({providers:[]});"), "{injector}");
    let directive = linked(&directive(r#"selector: "", inputs: {}, outputs: {}"#));
    assert!(directive.contains("i0.ɵɵdefineDirective({type:C});"), "{directive}");
}

#[test]
fn factories_read_their_deps_and_target() {
    let deps =
        |deps: &str, target: &str| linked(&factory(&format!("deps: {deps}, target: {target}")));
    // Any string means an invalid constructor, and anything but a list an inherited one
    let invalid = deps("'nope'", "i0.ɵɵFactoryTarget.Directive");
    assert!(invalid.contains("{i0.ɵɵinvalidFactory();}"), "{invalid}");
    let inherited = deps("foo", "i0.ɵɵFactoryTarget.Directive");
    assert!(inherited.contains("i0.ɵɵgetInheritedFactory(C)"), "{inherited}");
    // The member of the enum counts, not what its object is called
    let target = deps("[{ token: A }]", "PipeEnum.Injectable");
    assert!(target.contains("(i0.ɵɵinject(A))"), "{target}");
}

#[test]
fn injectables_read_what_they_use() {
    // `useClass` counts first, then `useFactory`, `useValue` and `useExisting`
    let code = linked(&injectable("useExisting: E, useValue: 1, providedIn: null"));
    assert!(code.contains("__ngConditionalFactory__=1;"), "{code}");
    assert!(code.contains(",providedIn:null}"), "{code}");
}

#[test]
fn static_host_attributes() {
    let code = linked(&directive(
        r#"selector: "[c]", host: { attributes: { "a": foo, "class": "x y", 2: "two" }, classAttribute: "z", styleAttribute: "" }"#,
    ));
    assert!(code.contains(r#"hostAttrs:["2","two","a",foo,1,"z"]"#), "{code}");
}

#[test]
fn old_and_new_dependencies() {
    let code = linked(&component(
        r#"template: "", directives: [{ type: D, selector: "d" }], components: [{ type: E, selector: "e" }], pipes: { "p": P }, dependencies: [{ kind: "future", type: F }, { kind: "pipe", type: Q, name: "q" }]"#,
    ));
    assert!(code.contains("dependencies:[E,D,P,Q]"), "{code}");
}

#[test]
fn encapsulation_and_change_detection_are_enum_members() {
    let code = linked(&component(
        r#"template: "", encapsulation: i0.ViewEncapsulation.ExperimentalIsolatedShadowDom, changeDetection: NoneOnPush.Eager"#,
    ));
    assert!(code.contains("encapsulation:4,changeDetection:1"), "{code}");
}

#[test]
fn malformed_declarations_are_errors() {
    let query = |query: &str| directive(&format!("queries: [{query}]"));
    let metadata = |rest: &str| format!("i0.ɵɵngDeclareClassMetadata({{ {HEADER}{rest} }});");
    for (body, expected) in [
        (
            "i0.ɵɵngDeclareFactory();".to_string(),
            "Invalid function call: It should have only a single object literal argument, but contained 0.",
        ),
        (
            "i0.ɵɵngDeclareFactory({}, 1);".to_string(),
            "Invalid function call: It should have only a single object literal argument, but contained 2.",
        ),
        (
            "i0.ɵɵngDeclareFactory(foo);".to_string(),
            "Unsupported syntax, expected an object literal.",
        ),
        ("i0.ɵɵngDeclareFactory({});".to_string(), "Expected property 'ngImport' to be present."),
        (
            "i0.ɵɵngDeclareFactory({ ngImport: i0 });".to_string(),
            "Expected property 'minVersion' to be present.",
        ),
        (
            "i0.ɵɵngDeclareFactory({ ngImport: i0, minVersion: \"12.0.0\" });".to_string(),
            "Expected property 'version' to be present.",
        ),
        (factory("...x"), "Unsupported syntax, expected a property assignment."),
        (factory("[`a`]: 1"), "Unsupported syntax, expected a property name."),
        (
            factory("type: foo(), target: i0.ɵɵFactoryTarget.Pipe"),
            "Unsupported type, its name could not be determined",
        ),
        (factory("deps: []"), "Expected property 'target' to be present."),
        (factory("target: 0"), "Expected value to have a symbol name"),
        (factory("target: i0.ɵɵFactoryTarget.Nope"), "Unsupported enum value for [object Object]"),
        (
            factory("deps: [Foo], target: i0.ɵɵFactoryTarget.Pipe"),
            "Unsupported syntax, expected an object literal.",
        ),
        (
            factory("deps: [{ optional: true }], target: i0.ɵɵFactoryTarget.Pipe"),
            "Expected property 'token' to be present.",
        ),
        (injectable("useFactory: f, deps: d"), "Unsupported syntax, expected an array literal."),
        (
            injectable("useExisting: forwardRef()"),
            "Unsupported `forwardRef(fn)` call, expected a single argument",
        ),
        (
            injectable("useExisting: forwardRef(foo)"),
            "Unsupported `forwardRef(fn)` call, expected its argument to be a function",
        ),
        (
            injectable("useExisting: forwardRef(() => { return; })"),
            "Unsupported syntax, expected function to return a value.",
        ),
        (metadata(""), "Expected property 'decorators' to be present."),
        (
            format!("C.ɵpipe = i0.ɵɵngDeclarePipe({{ {HEADER} }});"),
            "Expected property 'name' to be present.",
        ),
        (
            format!("C.ɵpipe = i0.ɵɵngDeclarePipe({{ {HEADER}, name: \"p\", pure: foo }});"),
            "Unsupported syntax, expected a boolean literal.",
        ),
        (
            directive("inputs: { a: [\"a\"] }"),
            "Unsupported input, expected a string or an array containing two strings and an optional function",
        ),
        (
            directive("inputs: { a: { classPropertyName: \"a\", publicName: \"a\" } }"),
            "Expected property 'transformFunction' to be present.",
        ),
        (directive("outputs: { a: foo }"), "Unsupported syntax, expected a string literal."),
        (directive("exportAs: \"a\""), "Unsupported syntax, expected an array literal."),
        (
            query("{ propertyName: \"a\", predicate: foo() }"),
            "Unsupported expression, expected a `forwardRef()` call or a type reference",
        ),
        (query("...x"), "Unsupported syntax, expected element in array not to use spread syntax."),
        (query(", "), "Unsupported syntax, expected element in array not to be empty."),
        (directive("host: foo"), "Unsupported syntax, expected an object literal."),
        (
            component("template: foo"),
            "Expected the template string to be wrapped in quotes but got: foo",
        ),
        (
            component("template: \"\", dependencies: [{ kind: \"directive\", type: B }]"),
            "Expected property 'selector' to be present.",
        ),
        (
            component("template: \"\", encapsulation: 2"),
            "Expected encapsulation to have a symbol name",
        ),
        (
            component("template: \"\", encapsulation: i0.ViewEncapsulation.Native"),
            "Unsupported encapsulation",
        ),
        (
            component("template: \"\", changeDetection: 0"),
            "Expected change detection strategy to have a symbol name",
        ),
        (
            component("template: \"\", changeDetection: i0.ChangeDetectionStrategy.Nope"),
            "Unsupported change detection strategy",
        ),
        (
            component("template: \"\", styles: \"b{}\""),
            "Unsupported syntax, expected an array literal.",
        ),
    ] {
        assert_eq!(error(&body), expected, "{body}");
    }
}

/// A declaration that fails to link doesn't keep the others from it.
#[test]
fn an_error_leaves_the_other_declarations() {
    let good = factory("deps: [], target: i0.ɵɵFactoryTarget.Injectable");
    let bad = directive("inputs: foo");
    let result = link_file(&format!("{bad}\n{good}"), &LATEST);
    assert_eq!(result.errors.len(), 1);
    assert_eq!(result.errors[0].help.as_deref(), Some("lib.mjs:3:108"));
    assert!(result.linked);
    assert!(result.code.contains("function C_Factory("), "{}", result.code);
    assert!(result.code.contains(&bad), "{}", result.code);
}

/// Before 17 `@` was text in a template, and before 18.1 `@let` was
/// (`partial_component_linker_1.ts`: `enableBlockSyntax`, `enableLetSyntax`).
#[test]
fn template_syntax_follows_the_declaration_version() {
    let link = |version: &str, template: &str| {
        linked(&format!(
            "C.ɵcmp = i0.ɵɵngDeclareComponent({{ minVersion: \"14.0.0\", version: \"{version}\", ngImport: i0, type: C, selector: \"c\", template: \"{template}\" }});"
        ))
    };
    for version in ["14.0.0", "16.2.0"] {
        let code = link(version, "a@if (x)");
        assert!(code.contains(r#"i0.ɵɵtext(0,"a@if(x)");"#), "{version}:\n{code}");
    }
    for version in ["17.0.0", "17.0.0-next.0", "22.0.0", "0.0.0-PLACEHOLDER"] {
        let code = link(version, "a@if (x) {b}");
        assert!(code.contains("i0.ɵɵconditional((ctx.x?1:-1));"), "{version}:\n{code}");
    }
    let let_declaration = "@let a = 1;{{a}}";
    for version in ["17.3.0", "18.0.7"] {
        let code = link(version, let_declaration);
        assert!(code.contains(r#"i0.ɵɵtextInterpolate1("@leta=1;",ctx.a);"#), "{version}:\n{code}");
    }
    for version in ["18.1.0-next.0", "18.1.0", "22.0.0"] {
        let code = link(version, let_declaration);
        assert!(!code.contains("@let") && !code.contains("ctx.a"), "{version}:\n{code}");
    }
}

/// `getDefaultStandaloneValue` takes a prerelease for its release's major.
#[test]
fn standalone_default_follows_the_declaration_version() {
    let link = |version: &str| {
        linked(&format!(
            "C.ɵpipe = i0.ɵɵngDeclarePipe({{ minVersion: \"14.0.0\", version: \"{version}\", ngImport: i0, type: C, name: \"c\" }});"
        ))
    };
    for version in ["18.2.13", "14.0.0", "19.0.0-next.0", "19.0.0-rc.1"] {
        assert!(link(version).contains("standalone:false"), "{version}");
    }
    for version in ["19.0.0", "19.0.1", "20.0.0-next.1", "22.0.0", "0.0.0-PLACEHOLDER"] {
        assert!(!link(version).contains("standalone"), "{version}");
    }
}

/// `linkerSelectors` have a range up to the linker's own version, and `getUnknownDeclarationHandler`
/// is what `unknownDeclarationVersionHandling` says.
#[test]
fn a_declaration_for_a_newer_angular_is_an_error() {
    let link = |min_version: &str, app: &str, handling| {
        link_file(
            &format!(
                "C.ɵpipe = i0.ɵɵngDeclarePipe({{ minVersion: \"{min_version}\", version: \"23.1.0\", ngImport: i0, type: C, name: \"c\" }});"
            ),
            &LinkOptions {
                angular_version: AngularVersion::parse(app),
                unknown_declaration_version_handling: handling,
                ..LinkOptions::default()
            },
        )
    };
    let default = LinkOptions::default().unknown_declaration_version_handling;
    let message = "This application depends upon a library published using Angular version 23.1.0, which requires Angular version 23.0.0 or newer to work correctly.\nConsider upgrading your application to use a more recent version of Angular.";

    let result = link("23.0.0", "22.3.4", default);
    assert_eq!(result.errors.len(), 1);
    assert_eq!(result.errors[0].message, message);
    assert!(!result.linked && result.warnings.is_empty());

    let result = link("23.0.0", "22.3.4", UnknownDeclarationVersionHandling::Warn);
    assert!(result.linked && result.errors.is_empty());
    assert_eq!(result.warnings.len(), 1);
    assert_eq!(
        result.warnings[0].message,
        format!("{message}\nAttempting to continue using this version of Angular.")
    );

    let result = link("23.0.0", "22.3.4", UnknownDeclarationVersionHandling::Ignore);
    assert!(result.linked && result.errors.is_empty() && result.warnings.is_empty());

    for (min_version, app) in [
        ("22.3.4", "22.3.4"),
        ("22.0.0-next.1", "22.0.0"),
        ("0.0.0-PLACEHOLDER", "19.0.0"),
        ("23.0.0", "0.0.0"),
    ] {
        let result = link(min_version, app, default);
        assert!(
            result.linked && result.errors.is_empty(),
            "{min_version} {app}: {:?}",
            result.errors
        );
    }
    // Without the application's version nothing is known to be newer
    let body = "C.ɵpipe = i0.ɵɵngDeclarePipe({ minVersion: \"99.0.0\", version: \"99.0.0\", ngImport: i0, type: C, name: \"c\" });";
    assert!(link_file(body, &LinkOptions::default()).linked);
}

/// Up to 19.1.6 the runtime runs input transforms only through a feature, and before 21.2 it has no
/// `ɵɵControlFeature`.
#[test]
fn features_follow_the_application_version() {
    let link = |body: &str, app: &str| {
        let options =
            LinkOptions { angular_version: AngularVersion::parse(app), ..LinkOptions::default() };
        let result = link_file(body, &options);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        result.code
    };
    let transform = directive(
        "inputs: { a: [\"a\", \"a\", t] }, hostDirectives: [{ directive: H }], providers: []",
    )
    .replace("22.0.0", "18.0.0");
    for (app, has_feature) in
        [("19.0.0", true), ("19.1.6", true), ("19.1.7", false), ("22.3.4", false)]
    {
        let code = link(&transform, app);
        assert_eq!(
            code.contains("features: [i0.ɵɵProvidersFeature([]), i0.ɵɵInputTransformsFeature, i0.ɵɵHostDirectivesFeature([H])]"),
            has_feature,
            "{app}:\n{code}"
        );
        assert_eq!(code.contains("InputTransformsFeature"), has_feature, "{app}:\n{code}");
    }
    let signal = r#"C.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: "17.1.0", version: "18.0.0", ngImport: i0, type: C, selector: "c", template: "", inputs: { a: { classPropertyName: "a", publicName: "a", isSignal: true, isRequired: false, transformFunction: null } } });"#;
    assert!(!link(signal, "19.0.0").contains("features"));

    let control = directive("controlCreate: { passThroughInput: null }");
    for (app, has_feature) in [("21.1.0", false), ("21.2.0", true), ("22.3.4", true)] {
        let code = link(&control, app);
        assert_eq!(
            code.contains("features: [i0.ɵɵControlFeature(null)]"),
            has_feature,
            "{app}:\n{code}"
        );
    }
}

/// The code of a template maps to the template in the declaration, and each line from nowhere to
/// what is before it, or else to the declaration, also those hoisted out of it. As in the source
/// map of Angular's linker (22.3.4), but its first line of each declaration maps to the end of the
/// code before it.
#[test]
fn the_source_map_covers_the_linked_code() {
    let code = "import * as i0 from \"@angular/core\";
class C {}
C.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: \"17.0.0\", version: \"22.0.0\", ngImport: i0, type: C, selector: \"c\", template: \"@if (a) {<b (click)='go()'>{{b}}</b>}\" });
class D {}
/* 🙂 */ D.ɵcmp = i0.ɵɵngDeclareComponent({ minVersion: \"17.0.0\", version: \"22.0.0\", ngImport: i0, type: D, selector: \"d\",
  template: \"@for (x of xs; track x) {{{x}}}\" }), after();
";
    let result = link_with_options(
        &Allocator::default(),
        code,
        "lib.mjs",
        &LinkOptions { sourcemap: true, ..LATEST },
    );
    assert!(result.errors.is_empty(), "{:?}", result.errors);
    let map = result.map.unwrap();
    let map = oxc_sourcemap::SourceMap::from_json_string(&map).unwrap();
    let table = map.generate_lookup_table();
    // What the source has where `text` of the output maps to
    let source_of = |text: &str| {
        assert_eq!(result.code.matches(text).count(), 1, "{text}:\n{}", result.code);
        let before = &result.code[..result.code.find(text).unwrap()];
        let line = before.matches('\n').count() as u32;
        let column = before.rsplit('\n').next().unwrap().encode_utf16().count() as u32;
        let token = map.lookup_token(&table, line, column).unwrap();
        assert_eq!(token.get_dst_line(), line, "{text}: from another line");
        let source_line = code.lines().nth(token.get_src_line() as usize).unwrap();
        let units: Vec<u16> =
            source_line.encode_utf16().skip(token.get_src_col() as usize).collect();
        (token.get_src_line() + 1, String::from_utf16(&units).unwrap())
    };
    let declaration = "i0.ɵɵngDeclareComponent";
    for (text, line, expected) in [
        ("function C_Conditional_0_Template(", 3, declaration),
        ("i0.ɵɵdomListener(", 3, "(click)='go()'>{{b}}"),
        ("ctx_r1.go()", 3, "go()'>{{b}}"),
        ("i0.ɵɵtextInterpolate(ctx_r1.b)", 3, "{{b}}</b>}"),
        ("i0.ɵɵdefineComponent({ type: C", 3, declaration),
        ("i0.ɵɵconditional(", 3, "@if (a) {"),
        ("function D_For_1_Template(", 5, declaration),
        ("i0.ɵɵtextInterpolate(x_r", 6, "{{x}}}"),
        ("i0.ɵɵdefineComponent({ type: D", 5, declaration),
        ("i0.ɵɵrepeater(", 6, "@for (x of xs"),
        // A line without a source, after `{{x}}` and in a listener
        ("const x_r", 6, "}\" }), after();"),
        ("i0.ɵɵrestoreView(", 3, "(click)='go()'>{{b}}"),
    ] {
        let (source_line, source) = source_of(text);
        assert_eq!(source_line, line, "{text}");
        assert!(source.starts_with(expected), "{text}: {source}");
    }
    // The code around keeps its own
    assert!(source_of("class C {}").1.starts_with("class C {}"));
    assert!(source_of("class D {}").1.starts_with("class D {}"));
    assert_eq!(source_of("after()"), (6, "after();".to_string()));
}

/// `linkerJitMode` lists what the runtime compiler reads, as arrays where Angular's linker writes
/// them so. Without it they are functions, which Angular's linker leaves out.
#[test]
fn jit_mode_writes_ng_module_lists_as_arrays() {
    let jit = LinkOptions { linker_jit_mode: true, ..LATEST };
    let lists = "bootstrap: [C], declarations: [C, D], imports: [M], exports: [C, M]";
    let forward = "bootstrap: [C], declarations: function () { return [C, D]; }, imports: [M], exports: [C, M]";
    let functions = "declarations: () => [C, D], imports: () => [M], exports: () => [C, M]";
    for (options, lists, expected) in [
        (&jit, lists, lists.to_string()),
        (&jit, forward, format!("bootstrap: () => [C], {functions}")),
        (&LATEST, lists, format!("bootstrap: [C], {functions}")),
        (&LATEST, forward, format!("bootstrap: () => [C], {functions}")),
        (&jit, "schemas: [S]", "schemas: [S]".to_string()),
    ] {
        let result = link_file(
            &format!("C.ɵmod = i0.ɵɵngDeclareNgModule({{ {HEADER}, {lists} }});"),
            options,
        );
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        let expected =
            format!("C.ɵmod = /*@__PURE__*/ i0.ɵɵdefineNgModule({{ type: C, {expected} }});");
        assert!(result.code.contains(&expected), "expected {expected} in\n{}", result.code);
    }
}
