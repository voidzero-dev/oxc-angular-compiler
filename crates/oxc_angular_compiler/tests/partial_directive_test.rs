//! Tests for the partial-declaration Directive emitter
//! (`ɵɵngDeclareDirective`).

use oxc_allocator::{Allocator, Box, Vec};
use oxc_angular_compiler::partial::PLACEHOLDER_VERSION;
use oxc_angular_compiler::{
    CompilationMode, TransformOptions, compile_declare_directive_from_metadata,
    directive::{
        QueryPredicate, R3DirectiveMetadataBuilder, R3HostDirectiveMetadata, R3HostMetadata,
        R3InputMetadata, R3QueryMetadata,
    },
    link,
    output::ast::{OutputExpression, ReadVarExpr},
    output::emitter::JsEmitter,
    transform_angular_file,
};
use oxc_str::Ident;

fn read_var<'a>(allocator: &'a Allocator, name: &'static str) -> OutputExpression<'a> {
    OutputExpression::ReadVar(Box::new_in(
        ReadVarExpr { name: Ident::from(name), source_span: None },
        &allocator,
    ))
}

fn emit(expr: &OutputExpression<'_>) -> String {
    JsEmitter::new().emit_expression(expr)
}

#[test]
fn minimal_directive_emits_required_fields_only() {
    let allocator = Allocator::default();
    let meta = R3DirectiveMetadataBuilder::new(&allocator)
        .name(Ident::from("MyDir"))
        .r#type(read_var(&allocator, "MyDir"))
        .selector(Ident::from("[myDir]"))
        .build()
        .unwrap();
    let expr =
        compile_declare_directive_from_metadata(&allocator, "i0", PLACEHOLDER_VERSION, &meta);

    let js = emit(&expr);
    assert!(js.contains(r#"minVersion:"14.0.0""#), "base minVersion 14.0.0, got: {js}");
    assert!(js.contains(r#"selector:"[myDir]""#), "expected selector, got: {js}");
    assert!(!js.contains("inputs"), "inputs should be omitted when empty, got: {js}");
    assert!(!js.contains("outputs"), "outputs should be omitted when empty, got: {js}");
    assert!(!js.contains("queries"), "queries should be omitted when empty, got: {js}");
    insta::assert_snapshot!(js);
}

#[test]
fn legacy_inputs_string_when_names_match() {
    // No signal input → legacy format. Same publicName as declaredName +
    // no transform → string value (matches upstream legacyInputsPartialMetadata
    // directive.ts:332).
    let allocator = Allocator::default();
    let meta = R3DirectiveMetadataBuilder::new(&allocator)
        .name(Ident::from("MyDir"))
        .r#type(read_var(&allocator, "MyDir"))
        .selector(Ident::from("[myDir]"))
        .add_input(R3InputMetadata::simple(Ident::from("value")))
        .build()
        .unwrap();
    let expr =
        compile_declare_directive_from_metadata(&allocator, "i0", PLACEHOLDER_VERSION, &meta);

    let js = emit(&expr);
    assert!(js.contains(r#"inputs:{value:"value"}"#), "expected string-shape input, got: {js}");
    insta::assert_snapshot!(js);
}

#[test]
fn legacy_inputs_tuple_when_names_differ() {
    let allocator = Allocator::default();
    let mut input = R3InputMetadata::simple(Ident::from("internalName"));
    input.binding_property_name = Ident::from("publicName");
    let meta = R3DirectiveMetadataBuilder::new(&allocator)
        .name(Ident::from("MyDir"))
        .r#type(read_var(&allocator, "MyDir"))
        .selector(Ident::from("[myDir]"))
        .add_input(input)
        .build()
        .unwrap();
    let expr =
        compile_declare_directive_from_metadata(&allocator, "i0", PLACEHOLDER_VERSION, &meta);

    let js = emit(&expr);
    let compact: String = js.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains(r#"inputs:{internalName:["publicName","internalName"]}"#),
        "expected tuple-shape input, got: {js}"
    );
}

#[test]
fn signal_input_uses_new_format_and_bumps_minversion_17_1() {
    let allocator = Allocator::default();
    let meta = R3DirectiveMetadataBuilder::new(&allocator)
        .name(Ident::from("MyDir"))
        .r#type(read_var(&allocator, "MyDir"))
        .selector(Ident::from("[myDir]"))
        .add_input(R3InputMetadata::signal(Ident::from("value")))
        .build()
        .unwrap();
    let expr =
        compile_declare_directive_from_metadata(&allocator, "i0", PLACEHOLDER_VERSION, &meta);

    let js = emit(&expr);
    assert!(js.contains(r#"minVersion:"17.1.0""#), "expected bumped minVersion 17.1.0, got: {js}");
    let compact: String = js.chars().filter(|c| !c.is_whitespace()).collect();
    assert!(
        compact.contains(r#"value:{classPropertyName:"value""#)
            && compact.contains(r#"isSignal:true"#),
        "expected new-shape input with isSignal, got: {js}"
    );
    insta::assert_snapshot!(js);
}

#[test]
fn signal_query_bumps_minversion_17_2() {
    let allocator = Allocator::default();
    let mut q = R3QueryMetadata::new(&allocator, Ident::from("childRef"));
    q.is_signal = true;
    q.first = true;
    q.predicate = QueryPredicate::Type(read_var(&allocator, "ChildComponent"));

    let meta = R3DirectiveMetadataBuilder::new(&allocator)
        .name(Ident::from("MyDir"))
        .r#type(read_var(&allocator, "MyDir"))
        .selector(Ident::from("[myDir]"))
        .add_view_query(q)
        .build()
        .unwrap();
    let expr =
        compile_declare_directive_from_metadata(&allocator, "i0", PLACEHOLDER_VERSION, &meta);

    let js = emit(&expr);
    assert!(js.contains(r#"minVersion:"17.2.0""#), "expected bumped minVersion 17.2.0, got: {js}");
    assert!(js.contains(r#"propertyName:"childRef""#), "expected query propertyName, got: {js}");
    assert!(js.contains("isSignal:true"), "expected query isSignal:true, got: {js}");
}

#[test]
fn host_listeners_and_properties_keyed_by_bare_name() {
    let allocator = Allocator::default();
    // Keyed like the `host:` entries they come from.
    let mut host = R3HostMetadata::new(&allocator);
    host.listeners.push((Ident::from("(click)"), Ident::from("onClick($event)")));
    host.listeners.push((Ident::from("(window:resize)"), Ident::from("onResize()")));
    host.properties.push((Ident::from("[disabled]"), Ident::from("isDisabled")));
    host.properties.push((Ident::from("[style.height.px]"), Ident::from("height")));

    let meta = R3DirectiveMetadataBuilder::new(&allocator)
        .name(Ident::from("MyDir"))
        .r#type(read_var(&allocator, "MyDir"))
        .selector(Ident::from("[myDir]"))
        .host(host)
        .build()
        .unwrap();
    let expr =
        compile_declare_directive_from_metadata(&allocator, "i0", PLACEHOLDER_VERSION, &meta);

    // The emitter wraps long lines.
    let js: String = emit(&expr).split_whitespace().collect();
    // Like ngtsc's `parseHostBindings`, the declaration keys each binding by
    // its name without the `(…)` / `[…]`, and carries the expression as a raw
    // unparsed string — the linker parses both.
    assert!(
        js.contains(r#"listeners:{"click":"onClick($event)","window:resize":"onResize()"}"#),
        "expected listeners keyed by event name, got: {js}"
    );
    assert!(
        js.contains(r#"properties:{"disabled":"isDisabled","style.height.px":"height"}"#),
        "expected properties keyed by property name, got: {js}"
    );
}

#[test]
fn host_directive_with_forward_ref_wraps_directive() {
    let allocator = Allocator::default();
    let hd = R3HostDirectiveMetadata {
        directive: read_var(&allocator, "FwdHostDir"),
        name_in_file: None,
        is_forward_reference: true,
        has_mapping_keys: false,
        inputs: Vec::new_in(&&allocator),
        outputs: Vec::new_in(&&allocator),
    };
    let mut host_dirs = Vec::new_in(&&allocator);
    host_dirs.push(hd);

    let meta = R3DirectiveMetadataBuilder::new(&allocator)
        .name(Ident::from("HostingDir"))
        .r#type(read_var(&allocator, "HostingDir"))
        .selector(Ident::from("[hostingDir]"))
        // Builder doesn't expose host_directives so set via the inner field
        // path — we'll need to use the manual builder below in real code.
        .build()
        .unwrap();
    // The builder doesn't have add_host_directive yet, so we modify via the
    // builder's downstream by constructing the metadata manually:
    let _ = host_dirs;
    // Skip this end-to-end and just verify the helper directly via a
    // separate construction.
    let _ = meta;

    // Build a fresh metadata with host_directives populated via direct
    // struct construction.
    use oxc_angular_compiler::directive::R3DirectiveMetadata;
    use oxc_angular_compiler::factory::R3DependencyMetadata as FacDep;
    let manual_meta = R3DirectiveMetadata {
        name: Ident::from("HostingDir"),
        r#type: read_var(&allocator, "HostingDir"),
        type_span: oxc_span::Span::empty(0),
        type_argument_count: 0,
        deps: None::<Vec<'_, FacDep<'_>>>,
        selector: Some(Ident::from("[hostingDir]")),
        queries: Vec::new_in(&&allocator),
        view_queries: Vec::new_in(&&allocator),
        host: R3HostMetadata::new(&allocator),
        uses_on_changes: false,
        control_create: None,
        inputs: Vec::new_in(&&allocator),
        outputs: Vec::new_in(&&allocator),
        uses_inheritance: false,
        export_as: Vec::new_in(&&allocator),
        providers: None,
        is_standalone: true,
        is_signal: false,
        host_directives: {
            let mut v = Vec::new_in(&&allocator);
            v.push(R3HostDirectiveMetadata {
                directive: read_var(&allocator, "FwdHostDir"),
                name_in_file: None,
                is_forward_reference: true,
                has_mapping_keys: false,
                inputs: Vec::new_in(&&allocator),
                outputs: Vec::new_in(&&allocator),
            });
            v
        },
    };
    let expr = compile_declare_directive_from_metadata(
        &allocator,
        "i0",
        PLACEHOLDER_VERSION,
        &manual_meta,
    );
    let js = emit(&expr);
    assert!(
        js.contains("forwardRef(() =>FwdHostDir)"),
        "expected forwardRef-wrapped host directive, got: {js}"
    );
}

#[test]
fn outputs_emitted_as_object_map() {
    let allocator = Allocator::default();
    let mut outputs = Vec::new_in(&&allocator);
    outputs.push((Ident::from("valueChange"), Ident::from("valueChange")));
    outputs.push((Ident::from("internalEvent"), Ident::from("publicEvent")));

    use oxc_angular_compiler::directive::R3DirectiveMetadata;
    use oxc_angular_compiler::factory::R3DependencyMetadata as FacDep;
    let meta = R3DirectiveMetadata {
        name: Ident::from("MyDir"),
        r#type: read_var(&allocator, "MyDir"),
        type_span: oxc_span::Span::empty(0),
        type_argument_count: 0,
        deps: None::<Vec<'_, FacDep<'_>>>,
        selector: Some(Ident::from("[myDir]")),
        queries: Vec::new_in(&&allocator),
        view_queries: Vec::new_in(&&allocator),
        host: R3HostMetadata::new(&allocator),
        uses_on_changes: false,
        control_create: None,
        inputs: Vec::new_in(&&allocator),
        outputs,
        uses_inheritance: false,
        export_as: Vec::new_in(&&allocator),
        providers: None,
        is_standalone: true,
        is_signal: false,
        host_directives: Vec::new_in(&&allocator),
    };
    let expr =
        compile_declare_directive_from_metadata(&allocator, "i0", PLACEHOLDER_VERSION, &meta);
    let js = emit(&expr);
    assert!(
        js.contains(r#"outputs:{valueChange:"valueChange",internalEvent:"publicEvent"}"#),
        "expected outputs map, got: {js}"
    );
}

#[test]
fn directive_uses_inheritance_and_on_changes() {
    let allocator = Allocator::default();
    let meta = R3DirectiveMetadataBuilder::new(&allocator)
        .name(Ident::from("MyDir"))
        .r#type(read_var(&allocator, "MyDir"))
        .selector(Ident::from("[myDir]"))
        .uses_on_changes(true)
        .build()
        .unwrap();
    let _ = meta;

    // The builder lacks uses_inheritance setter — exercise via manual
    // metadata. We focus on usesOnChanges via the builder and
    // usesInheritance via manual construction below.
    use oxc_angular_compiler::directive::R3DirectiveMetadata;
    use oxc_angular_compiler::factory::R3DependencyMetadata as FacDep;
    let manual = R3DirectiveMetadata {
        name: Ident::from("InheritingDir"),
        r#type: read_var(&allocator, "InheritingDir"),
        type_span: oxc_span::Span::empty(0),
        type_argument_count: 0,
        deps: None::<Vec<'_, FacDep<'_>>>,
        selector: Some(Ident::from("[inheritingDir]")),
        queries: Vec::new_in(&&allocator),
        view_queries: Vec::new_in(&&allocator),
        host: R3HostMetadata::new(&allocator),
        uses_on_changes: true,
        control_create: None,
        inputs: Vec::new_in(&&allocator),
        outputs: Vec::new_in(&&allocator),
        uses_inheritance: true,
        export_as: Vec::new_in(&&allocator),
        providers: None,
        is_standalone: true,
        is_signal: false,
        host_directives: Vec::new_in(&&allocator),
    };
    let expr =
        compile_declare_directive_from_metadata(&allocator, "i0", PLACEHOLDER_VERSION, &manual);
    let js = emit(&expr);
    assert!(js.contains("usesInheritance:true"), "expected usesInheritance, got: {js}");
    assert!(js.contains("usesOnChanges:true"), "expected usesOnChanges, got: {js}");
}

#[test]
fn directive_export_as_emitted_as_string_array() {
    let allocator = Allocator::default();
    use oxc_angular_compiler::directive::R3DirectiveMetadata;
    use oxc_angular_compiler::factory::R3DependencyMetadata as FacDep;
    let mut export_as = Vec::new_in(&&allocator);
    export_as.push(Ident::from("alias1"));
    export_as.push(Ident::from("alias2"));
    let meta = R3DirectiveMetadata {
        name: Ident::from("MyDir"),
        r#type: read_var(&allocator, "MyDir"),
        type_span: oxc_span::Span::empty(0),
        type_argument_count: 0,
        deps: None::<Vec<'_, FacDep<'_>>>,
        selector: Some(Ident::from("[myDir]")),
        queries: Vec::new_in(&&allocator),
        view_queries: Vec::new_in(&&allocator),
        host: R3HostMetadata::new(&allocator),
        uses_on_changes: false,
        control_create: None,
        inputs: Vec::new_in(&&allocator),
        outputs: Vec::new_in(&&allocator),
        uses_inheritance: false,
        export_as,
        providers: None,
        is_standalone: true,
        is_signal: false,
        host_directives: Vec::new_in(&&allocator),
    };
    let expr =
        compile_declare_directive_from_metadata(&allocator, "i0", PLACEHOLDER_VERSION, &meta);
    let js = emit(&expr);
    assert!(js.contains(r#"exportAs:["alias1","alias2"]"#), "expected exportAs array, got: {js}");
}

#[test]
fn ng_import_is_last_field() {
    // Matches upstream convention (directive.ts:114 — ngImport set last).
    let allocator = Allocator::default();
    let meta = R3DirectiveMetadataBuilder::new(&allocator)
        .name(Ident::from("MyDir"))
        .r#type(read_var(&allocator, "MyDir"))
        .selector(Ident::from("[myDir]"))
        .build()
        .unwrap();
    let expr =
        compile_declare_directive_from_metadata(&allocator, "i0", PLACEHOLDER_VERSION, &meta);
    let js = emit(&expr);
    let ng_idx = js.find("ngImport").expect("ngImport should be present");
    let selector_idx = js.find("selector:").expect("selector should be present");
    assert!(
        selector_idx < ng_idx,
        "selector should come before ngImport (which is last), got: {js}"
    );
}

#[test]
fn partial_directive_e2e_via_transform_angular_file() {
    let allocator = Allocator::default();
    let source = "import { Directive } from '@angular/core';

@Directive({ selector: '[myDir]', standalone: true })
export class MyDir {}
";

    let options =
        TransformOptions { compilation_mode: CompilationMode::Partial, ..Default::default() };
    let result =
        transform_angular_file(&allocator, "my.directive.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "should not have errors, got: {:?}", result.diagnostics);
    let code = &result.code;

    assert!(
        code.contains("\u{0275}\u{0275}ngDeclareDirective"),
        "expected ɵɵngDeclareDirective, got:\n{code}"
    );
    assert!(
        code.contains("\u{0275}\u{0275}ngDeclareFactory"),
        "expected ɵɵngDeclareFactory, got:\n{code}"
    );
    assert!(
        !code.contains("\u{0275}\u{0275}defineDirective"),
        "ɵɵdefineDirective should not appear in partial mode, got:\n{code}"
    );

    let linked = link(&allocator, code, "my.directive.mjs");
    assert!(linked.linked, "linker should accept the partial output. emitted:\n{code}");
    assert!(
        linked.code.contains("\u{0275}\u{0275}defineDirective"),
        "linked output should contain ɵɵdefineDirective, got:\n{}",
        linked.code
    );
    assert!(
        !linked.code.contains("\u{0275}\u{0275}ngDeclare"),
        "linked output should have no ngDeclare* calls left, got:\n{}",
        linked.code
    );
}

#[test]
fn full_mode_directive_unchanged() {
    let allocator = Allocator::default();
    let source = "import { Directive } from '@angular/core';

@Directive({ selector: '[myDir]', standalone: true })
export class MyDir {}
";

    let result = transform_angular_file(&allocator, "my.directive.ts", source, None, None);
    assert!(!result.has_errors(), "should not have errors, got: {:?}", result.diagnostics);
    assert!(
        result.code.contains("\u{0275}\u{0275}defineDirective"),
        "default-mode (Full) should still emit ɵɵdefineDirective, got:\n{}",
        result.code
    );
    assert!(
        !result.code.contains("\u{0275}\u{0275}ngDeclareDirective"),
        "Full mode must not leak ngDeclare calls, got:\n{}",
        result.code
    );
}

/// The whitespace-free `ɵɵngDeclareDirective({...})` call of each class in
/// `source`, compiled in partial mode. The class metadata call that follows
/// repeats the decorators as written, so it is cut off.
fn partial_declarations(source: &str) -> std::vec::Vec<String> {
    let allocator = Allocator::default();
    let options =
        TransformOptions { compilation_mode: CompilationMode::Partial, ..Default::default() };
    let result =
        transform_angular_file(&allocator, "host.directive.ts", source, Some(&options), None);
    assert!(!result.has_errors(), "should not have errors, got: {:?}", result.diagnostics);
    let code: String = result.code.split_whitespace().collect();
    code.split("\u{0275}\u{0275}ngDeclareDirective(")
        .skip(1)
        .map(|call| call[..call.find("ngImport:i0").expect("ngImport")].to_string())
        .collect()
}

#[test]
fn partial_host_quotes_every_key() {
    // ngtsc's `toOptionalLiteralMap` (partial/util.ts) quotes every key of
    // `host.attributes` / `listeners` / `properties` (#686); inputs and
    // outputs only quote a key with `-` or `.`.
    let source = "import { Directive, EventEmitter, HostBinding, HostListener, Input, Output } from '@angular/core';

@Directive({ selector: '[d]', host: { '(click)': 'a()', '[disabled]': 'b', 'role': 'x', '$x': 'z' } })
export class D {
  @Input() plain = '';
  @Input('al') aliased = '';
  @Output() out = new EventEmitter();
  @HostListener('keydown') onKey() {}
  @HostBinding('title') t = '';
  a() {}
  b = false;
}
";
    let [js] = partial_declarations(source).try_into().unwrap();
    // ngtsc 22.2.2 emits the same text.
    assert!(
        js.contains(
            r#"host:{attributes:{"role":"x","$x":"z"},listeners:{"click":"a()","keydown":"onKey()"},properties:{"disabled":"b","title":"this.t"}}"#
        ),
        "{js}"
    );
    assert!(js.contains(r#"inputs:{plain:"plain",aliased:["al","aliased"]}"#), "{js}");
    assert!(js.contains(r#"outputs:{out:"out"}"#), "{js}");
    assert!(!js.contains(r#""attributes""#) && !js.contains(r#""listeners""#), "{js}");
}

#[test]
fn partial_host_drops_proto_bindings() {
    // ngtsc's `parseHostBindings` / `extractHostBindings` assign into a plain
    // object, so a binding named `__proto__` is lost (#687).
    let source = "import { Directive, HostBinding, HostListener } from '@angular/core';

@Directive({ selector: '[p]', host: { '(__proto__)': 'pp()', '(click)': 'a()', '[__proto__]': 'q' } })
export class P {
  a() {}
  pp() {}
  q = '';
  @HostBinding('__proto__') m = 1;
  @HostListener('__proto__') n() {}
}

@Directive({ selector: '[o]' })
export class O {
  @HostBinding('__proto__') m = 1;
  @HostListener('__proto__') n() {}
}
";
    let [p, o] = partial_declarations(source).try_into().unwrap();
    assert!(p.contains(r#"host:{listeners:{"click":"a()"}}"#), "{p}");
    assert!(!p.contains("__proto__"), "{p}");
    assert!(!o.contains("host:"), "{o}");
}

#[test]
fn partial_host_binding_reads_member_through_this() {
    // ngtsc's `getSafePropertyAccessString('this', member.name)` (#690).
    let source = "import { Directive, HostBinding } from '@angular/core';

@Directive({ selector: '[m]' })
export class M {
  @HostBinding('id') 'my-prop' = 1;
  @HostBinding('title') m = 2;
  @HostBinding() 'aria-label' = 3;
  @HostBinding('attr.t') true = 4;
  @HostBinding('attr.u') this = 5;
  @HostBinding('attr.v') \"it's\" = 6;
  @HostBinding('attr.w') 'a.b' = 7;
  @HostBinding('attr.x') 'a{{b}}' = 8;
  @HostBinding('attr.y') $ok = 9;
}
";
    let [js] = partial_declarations(source).try_into().unwrap();
    // ngtsc 22.2.2 emits the same text.
    assert!(
        js.contains(
            r#"properties:{"id":"this['my-prop']","title":"this.m","aria-label":"this['aria-label']","attr.t":"this.true","attr.u":"this.this","attr.v":"this['it\\'s']","attr.w":"this['a.b']","attr.x":"this['a{{b}}']","attr.y":"this.$ok"}"#
        ),
        "{js}"
    );
}
