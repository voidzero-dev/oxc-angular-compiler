//! Template pipeline output for each Angular version, compared with ngtsc.
//!
//! Every expected output is what `@angular/compiler-cli` of the named version prints for
//! the same source, without whitespace (and with the quotes of our printer).

// The expected output has object literals like `{k:ctx.a}`.
#![expect(clippy::literal_string_with_formatting_args)]

use oxc_allocator::Allocator;
use oxc_angular_compiler::linker::{LinkOptions, link, link_with_options};
use oxc_angular_compiler::{AngularVersion, TransformOptions, transform_angular_file};

/// The newest minor version the expected outputs were taken from.
const LATEST: &str = "22.3.0";

/// The output without whitespace, or the messages of the errors.
fn compile_source(version: &str, source: &str) -> Result<String, Vec<String>> {
    let allocator = Allocator::default();
    let options = TransformOptions {
        angular_version: AngularVersion::parse(version),
        emit_class_metadata: false,
        ..Default::default()
    };
    let result = transform_angular_file(&allocator, "x.ts", source, Some(&options), None);
    if result.has_errors() {
        return Err(result.diagnostics.iter().map(|d| d.message.to_string()).collect());
    }
    Ok(result.code.chars().filter(|c| !c.is_whitespace()).collect())
}

/// Compiles a component with the given template and further metadata.
fn compile(version: &str, template: &str, metadata: &str) -> Result<String, Vec<String>> {
    compile_source(
        version,
        &format!(
            "import {{Component, Directive, Pipe}} from '@angular/core';
@Directive({{selector: '[d]'}}) export class D {{}}
@Pipe({{name: 'p'}}) export class P {{ transform(x: any) {{ return x; }} }}
@Component({{selector: 'app-x', template: {template:?}, {metadata}}})
export class X {{ [k: string]: any; }}
"
        ),
    )
}

#[track_caller]
fn assert_contains(result: Result<String, Vec<String>>, input: &str, expected: &[&str]) {
    let code = result.unwrap_or_else(|errors| panic!("`{input}` has errors: {errors:?}"));
    for part in expected {
        assert!(code.contains(part), "`{input}`: missing `{part}` in:\n{code}");
    }
}

/// Checks a template of a component without dependencies.
#[track_caller]
fn check(version: &str, template: &str, expected: &[&str]) {
    assert_contains(compile(version, template, ""), template, expected);
}

/// Checks a template that uses the directive `[d]` or the pipe `p`.
#[track_caller]
fn check_with_deps(version: &str, template: &str, expected: &[&str]) {
    assert_contains(compile(version, template, "imports: [D, P]"), template, expected);
}

/// Checks the `host` metadata of a component.
#[track_caller]
fn check_host(version: &str, host: &str, expected: &[&str]) {
    assert_contains(compile(version, "x", &format!("host: {host}")), host, expected);
}

#[test]
fn event_is_a_component_property_outside_of_a_listener() {
    check(
        LATEST,
        r#"{{ $event }}@if (a) {<b [title]="$event.x" (click)="f($event)"></b>}"#,
        &[
            "ɵɵtextInterpolate(ctx.$event)",
            r#"ɵɵdomProperty("title",ctx_r1.$event.x)"#,
            r#"_listener($event){i0.ɵɵrestoreView(_r1);constctx_r1=i0.ɵɵnextContext();returni0.ɵɵresetView(ctx_r1.f($event));}"#,
        ],
    );
    check_host(
        LATEST,
        "{'[title]': '$event', '(click)': 'f($event)'}",
        &[
            r#"ɵɵdomProperty("title",ctx.$event)"#,
            "X_click_HostBindingHandler($event){returnctx.f($event);}",
        ],
    );
}

#[test]
fn event_in_an_arrow_function_of_a_listener_is_the_event() {
    check(
        LATEST,
        r#"<b (click)="a = $event; b = () => $event"></b>"#,
        &["_listener($event){(ctx.a=$event);return(ctx.b=()=>$event);}"],
    );
}

#[test]
fn a_regular_expression_is_shared_wherever_it_is_used() {
    check(
        LATEST,
        r#"{{ /a/i.test(x) }}@if (y) {<b [title]="/a/i.test(z) || /b/.test(z)"></b>}"#,
        &[
            "const_c0=/a/i;const_c1=/b/;function",
            "ɵɵtextInterpolate(_c0.test(ctx.x))",
            r#"ɵɵdomProperty("title",(_c0.test(ctx_r0.z)||_c1.test(ctx_r0.z)))"#,
        ],
    );
    check(
        LATEST,
        r#"<b (click)="f(/a/.test(x))"></b>"#,
        &["const_c0=/a/;", "returnctx.f(_c0.test(ctx.x));"],
    );
    check_host(LATEST, "{'[title]': '/a/.test(x)'}", &["const_c0=/a/;", "_c0.test(ctx.x)"]);
}

#[test]
fn a_regular_expression_with_state_is_not_shared() {
    check(
        LATEST,
        "{{ /a/g.test(x) }}{{ /a/y.test(x) }}",
        &[r#"ɵɵtextInterpolate2("",/a/g.test(ctx.x),"",/a/y.test(ctx.x))"#],
    );
    // Inside of a pure function it is a part of the body, and a shared one is a parameter.
    check(
        LATEST,
        r#"<b [title]="[/a/g, /a/]" [id]="{a: /a/g, b: x}"></b>"#,
        &[
            "const_c0=/a/;const_c1=(a0)=>[/a/g,a0];const_c2=(a0)=>({a:/a/g,b:a0});",
            r#"("title",i0.ɵɵpureFunction1(2,_c1,_c0))("id",i0.ɵɵpureFunction1(4,_c2,ctx.x))"#,
        ],
    );
}

#[test]
fn a_regular_expression_in_a_switch_is_not_shared() {
    check(
        LATEST,
        "@switch (/a/.test(x)) {@case (true) {x}}",
        &["ɵɵconditional((((tmp_0_0=/a/.test(ctx.x))===true)?0:-1))"],
    );
    check(
        LATEST,
        "@switch (x) {@case (/a/) {x}}",
        &["const_c0=/a/;", "ɵɵconditional((((tmp_0_0=ctx.x)===_c0)?0:-1))"],
    );
}

#[test]
fn signal_form_controls_before_21_2() {
    const START: &str = r#"i0.ɵɵelementStart(0,"input",0);i0.ɵɵcontrolCreate();i0.ɵɵelementEnd();"#;
    const END: &str = r#"i0.ɵɵelement(0,"input",0);i0.ɵɵcontrolCreate();"#;
    const FIELD: &str = r#"i0.ɵɵproperty("title",ctx.b)("formField",ctx.a);i0.ɵɵcontrol(ctx.a);i0.ɵɵclassMap(ctx.d);i0.ɵɵproperty("id",ctx.c);"#;
    const BOTH: &str = r#"i0.ɵɵproperty("title",ctx.b);i0.ɵɵcontrol(ctx.a,"formField");i0.ɵɵcontrol(ctx.a,"field");i0.ɵɵclassMap(ctx.d);i0.ɵɵproperty("id",ctx.c);"#;
    const FORM_FIELD: &str = r#"i0.ɵɵclassMap(ctx.d);i0.ɵɵproperty("title",ctx.b)("field",ctx.a)("id",ctx.c);i0.ɵɵcontrol(ctx.a,"formField");"#;
    const PROPERTY: &str = r#"i0.ɵɵclassMap(ctx.d);i0.ɵɵproperty("title",ctx.b)("formField",ctx.a)("field",ctx.a)("id",ctx.c);i0.ɵɵcontrol();"#;
    let template = r#"<input [title]="b" [formField]="a" [field]="a" [id]="c" [class]="d">"#;
    // ngtsc's output for 21.0.2, 21.0.3, 21.0.7, 21.0.9, 21.1.6 and 21.2.0. The other versions have
    // the same code for controls in the published `@angular/compiler` as one of these.
    for (version, create, update) in [
        ("21.0.0-next.8", START, FIELD),
        ("21.0.2", START, FIELD),
        ("21.1.0-next.0", START, FIELD),
        ("21.0.3", END, FIELD),
        ("21.0.6", END, FIELD),
        ("21.1.0-next.4", END, FIELD),
        ("21.0.7", END, BOTH),
        ("21.0.8", END, BOTH),
        ("21.1.0-rc.0", END, BOTH),
        ("21.0.9", END, FORM_FIELD),
        ("21.1.6", END, FORM_FIELD),
        ("21.2.0-next.1", END, FORM_FIELD),
        ("21.2.0-next.2", END, PROPERTY),
        ("21.2.0", END, PROPERTY),
    ] {
        check_with_deps(version, template, &[create, update]);
    }
    for version in ["20.3.36", "21.0.0-next.6"] {
        let code = compile(version, template, "imports: [D, P]").unwrap();
        assert!(!code.contains("control"), "{version}: {code}");
    }
}

#[test]
fn signal_form_controls_of_other_nodes_before_21_2() {
    // A template has no `ɵɵcontrolCreate`, and the value takes two variables in any case.
    check_with_deps(
        "21.0.9",
        r#"<ng-template [formField]="a"></ng-template><b formField="{{a}}-{{c}}"></b>"#,
        &[
            r#"decls:2,vars:4,consts:[[3,"formField"]]"#,
            r#""ng-template",0);i0.ɵɵelement(1,"b",0);i0.ɵɵcontrolCreate();}"#,
            r#"i0.ɵɵcontrol(ctx.a,"formField");i0.ɵɵadvance();i0.ɵɵcontrol(i0.ɵɵinterpolate2("",ctx.a,"-",ctx.c),"formField");"#,
        ],
    );
}

#[test]
fn the_sticky_flag_was_shared_before_22_0_1() {
    let template = "{{ /a/y.test(x) }}{{ /a/g.test(x) }}";
    check(
        "21.2.0",
        template,
        &["const_c0=/a/y;", r#"ɵɵtextInterpolate2("",_c0.test(ctx.x),"",/a/g.test(ctx.x))"#],
    );
}

#[test]
fn more_than_eight_interpolations_are_passed_as_an_array() {
    let value = "a{{x0}}a{{x1}}a{{x2}}a{{x3}}a{{x4}}a{{x5}}a{{x6}}a{{x7}}a{{x8}}";
    let args = |last: &str| {
        let args: Vec<_> = (0..9).map(|i| format!(r#""a",ctx.x{i}"#)).collect();
        format!("[{}{last}]", args.join(","))
    };
    let (open, closed) = (args(""), args(r#","b""#));

    let old = [
        ("title", format!(r#"ɵɵpropertyInterpolateV("title",{closed})"#)),
        ("attr.x", format!(r#"ɵɵattributeInterpolateV("x",{closed})"#)),
        ("class", format!("ɵɵclassMapInterpolateV({closed})")),
        ("style", format!("ɵɵstyleMapInterpolateV({closed})")),
        ("style.width", format!(r#"ɵɵstylePropInterpolateV("width",{closed})"#)),
    ];
    let new = [
        ("title", format!(r#"ɵɵdomProperty("title",i0.ɵɵinterpolateV({closed}))"#)),
        ("attr.x", format!(r#"ɵɵattribute("x",i0.ɵɵinterpolateV({closed}))"#)),
        ("class", format!("ɵɵclassMap(i0.ɵɵinterpolateV({closed}))")),
        ("style", format!("ɵɵstyleMap(i0.ɵɵinterpolateV({closed}))")),
        ("style.width", format!(r#"ɵɵstyleProp("width",i0.ɵɵinterpolateV({closed}))"#)),
    ];
    for (version, bindings) in [("19.0.0", &old), ("20.3.0", &new), (LATEST, &new)] {
        for (name, expected) in bindings {
            check(version, &format!(r#"<b {name}="{value}b"></b>"#), &[expected]);
        }
    }

    check(LATEST, value, &[&format!("ɵɵtextInterpolateV({open})")]);
    check("19.0.0", value, &[&format!("ɵɵtextInterpolateV({})", args(r#","""#))]);
}

#[test]
fn only_the_last_class_map_and_style_map_is_kept() {
    let only = |instruction: &str| format!("if((rf&2)){{i0.ɵɵ{instruction};}}}}");
    check(
        LATEST,
        r#"<b class="a {{x}}" [class]="y"></b>"#,
        &["decls:1,vars:2,", &only("classMap(ctx.y)")],
    );
    check(
        LATEST,
        r#"<b [style]="y" style="{{x}}"></b>"#,
        &["decls:1,vars:2,", &only("styleMap(ctx.x)")],
    );
    check(
        LATEST,
        r#"<b [class.q]="q" class="a {{x}}" [class]="y" [title]="t"></b>"#,
        &[
            "decls:1,vars:5,",
            r#"if((rf&2)){i0.ɵɵclassMap(ctx.y);i0.ɵɵclassProp("q",ctx.q);i0.ɵɵdomProperty("title",ctx.t);}"#,
        ],
    );
}

/// The pipe itself has no slot in ngtsc's output, so it does not work there either.
#[test]
fn the_variables_of_an_animation_are_counted_twice_before_v21_2() {
    let template = r#"<b [animate.enter]="x | p:y"></b>{{ x | p }}"#;
    for (version, vars, enter, text) in
        [("20.3.0", 9, 4, 7), ("21.0.0", 9, 4, 7), ("21.2.10", 6, 1, 4), (LATEST, 6, 1, 4)]
    {
        let vars = format!("vars:{vars},");
        let enter = format!("ɵɵpipeBind2(null,{enter},ctx.x,ctx.y)");
        let text = format!("ɵɵpipeBind1(2,{text},ctx.x)");
        check_with_deps(version, template, &[&vars, &enter, &text]);
    }
}

#[test]
fn an_unused_let_declaration_is_removed() {
    check(
        LATEST,
        "@let x = a;y",
        &["decls:1,vars:0,", r#"if((rf&1)){i0.ɵɵtext(0,"y");}if((rf&2)){ctx.a;}"#],
    );
    check(
        LATEST,
        "@let q = x;{{q}}",
        &[
            "decls:1,vars:1,",
            "if((rf&1)){i0.ɵɵtext(0);}if((rf&2)){constq_r1=ctx.x;i0.ɵɵtextInterpolate(q_r1);}",
        ],
    );
    // A pipe reads the declaration's slot for its hooks.
    check_with_deps(
        LATEST,
        "@let l = a | p;",
        &[r#"i0.ɵɵdeclareLet(0);i0.ɵɵpipe(1,"p");}if((rf&2)){i0.ɵɵpipeBind1(1,0,ctx.a);}"#],
    );
}

#[test]
fn an_unused_let_declaration_keeps_its_slot_before_v20() {
    check(
        "19.0.0",
        "@let x = a;y",
        &["decls:2,vars:0,", r#"i0.ɵɵdeclareLet(0);i0.ɵɵtext(1,"y");}if((rf&2)){ctx.a;}"#],
    );
    check(
        "19.0.0",
        "@let q = x;{{q}}",
        &["decls:2,vars:1,", "constq_r1=ctx.x;i0.ɵɵadvance();i0.ɵɵtextInterpolate(q_r1);"],
    );
}

#[test]
fn a_let_declaration_read_in_a_callback_is_stored() {
    let stored = "if((rf&2)){i0.ɵɵstoreLet(ctx.a);";
    check(
        LATEST,
        r#"@let q = a;<b [animate.enter]="q" (animate.leave)="f(q)"></b>"#,
        &[
            "decls:2,vars:1,",
            "i0.ɵɵdeclareLet(0);",
            "X_Template_animateenter_cb(){i0.ɵɵrestoreView(_r1);constq_r2=i0.ɵɵreadContextLet(0);returni0.ɵɵresetView(q_r2);}",
            "constq_r2=i0.ɵɵreadContextLet(0);returni0.ɵɵresetView(ctx.f(q_r2));",
            stored,
        ],
    );
    check(
        LATEST,
        r#"@let q = a;@if (b) {<b [title]="g(() => q)"></b>}"#,
        &[
            "constarrowFn0=(ctx,view)=>()=>{i0.ɵɵrestoreView(view);i0.ɵɵnextContext();constq_r1=i0.ɵɵreadContextLet(0);returni0.ɵɵresetView(q_r1);};",
            "i0.ɵɵdeclareLet(0);",
            stored,
        ],
    );
}

#[test]
fn i18n_expressions_are_applied_before_the_next_slot_consumer() {
    check(
        LATEST,
        "<b i18n>Hi {{a}}</b>@let s = b;<i>{{s}}</i>@if (c) {{{s}}}",
        &[
            "i0.ɵɵadvance();i0.ɵɵi18nExp(ctx.a);i0.ɵɵi18nApply(1);i0.ɵɵadvance();consts_r2=i0.ɵɵstoreLet(ctx.b);i0.ɵɵadvance(2);",
        ],
    );
    check(
        LATEST,
        "<b i18n>Hi {{a}}</b>@defer (when b) {x}<i>{{c}}</i>",
        &[
            "i0.ɵɵadvance();i0.ɵɵi18nExp(ctx.a);i0.ɵɵi18nApply(1);i0.ɵɵadvance(2);i0.ɵɵdeferWhen(ctx.b);i0.ɵɵadvance(3);i0.ɵɵtextInterpolate(ctx.c);",
        ],
    );
}

#[test]
fn a_placeholder_trigger_targets_its_only_element() {
    let hover = "i0.ɵɵdeferOnHover(0,-1);";
    let children = [
        "@if (a) {<b></b>}",
        "<ng-template><i></i></ng-template>",
        "@for (i of a; track i) {<i></i>}",
        "<ng-container></ng-container>",
    ];
    for child in children {
        check(LATEST, &format!("@defer (on hover) {{x}} @placeholder {{{child}}}"), &[hover]);
    }
}

#[test]
fn a_trigger_reference_can_be_on_a_template() {
    check(
        LATEST,
        "@defer (on interaction(r)) {x}<ng-template #r></ng-template>",
        &["i0.ɵɵdeferOnInteraction(3);"],
    );
    check(
        LATEST,
        "@defer (on viewport(nope)) {x} @placeholder {<b></b>}",
        &["i0.ɵɵdeferOnViewport(null,null);"],
    );
}

#[test]
fn the_default_idle_trigger_follows_the_other_triggers() {
    check(
        LATEST,
        "@defer (prefetch on immediate; hydrate on idle) {x}",
        &["i0.ɵɵdeferHydrateOnIdle();i0.ɵɵdeferPrefetchOnImmediate();i0.ɵɵdeferOnIdle();"],
    );
    check(
        LATEST,
        "@defer (prefetch when y) {x}",
        &[
            "i0.ɵɵdefer(1,0);i0.ɵɵdeferOnIdle();}if((rf&2)){i0.ɵɵadvance();i0.ɵɵdeferPrefetchWhen(ctx.y);}",
        ],
    );
}

#[test]
fn parentheses_do_not_stop_a_safe_chain_before_v20() {
    let template = "{{ (a?.b)?.c }}{{ (a?.b()).c }}{{ (a?.[0])[1] }}{{ ((a)) }}";
    check(
        "19.0.0",
        template,
        &[
            r#""",((ctx.a==null)?null:((ctx.a.b==null)?null:ctx.a.b.c)),"",((ctx.a==null)?null:ctx.a.b().c),"",((ctx.a==null)?null:ctx.a[0][1]),"",ctx.a,"""#,
        ],
    );
    check(
        "20.3.0",
        template,
        &[
            r#"((((ctx.a==null)?null:ctx.a.b)==null)?null:((ctx.a==null)?null:ctx.a.b).c)"#,
            r#"((ctx.a==null)?null:ctx.a.b()).c,"",((ctx.a==null)?null:ctx.a[0])[1],"",ctx.a)"#,
        ],
    );
    check(LATEST, template, &[r#"("",ctx.a?.b?.c,"",ctx.a?.b().c,"",ctx.a?.[0][1],"",ctx.a)"#]);
    check_host("19.0.0", "{'[title]': '(a?.b).c'}", &["((ctx.a==null)?null:ctx.a.b.c)"]);
    check_host("20.3.0", "{'[title]': '(a?.b).c'}", &["((ctx.a==null)?null:ctx.a.b).c"]);
    check_host(LATEST, "{'[title]': '(a?.b).c'}", &["ctx.a?.b.c"]);
}

#[test]
fn a_property_behind_a_safe_read_is_assigned_before_v22() {
    // Before v20.1 the receiver is the safe chain, since then the whole target. ngtsc prints the
    // latter as `ctx.a == null ? null : ctx.a.b.c = 1`.
    for (statement, v19, v20) in [
        (
            "a?.b.c = 1",
            "return(((ctx.a==null)?null:ctx.a.b).c=1);",
            "return((ctx.a==null)?null:(ctx.a.b.c=1));",
        ),
        (
            "a?.b[0] = x",
            "return(((ctx.a==null)?null:ctx.a.b)[0]=ctx.x);",
            "return((ctx.a==null)?null:(ctx.a.b[0]=ctx.x));",
        ),
        (
            "a?.b?.c.d = 1",
            "return(((ctx.a==null)?null:((ctx.a.b==null)?null:ctx.a.b.c)).d=1);",
            "return((ctx.a==null)?null:((ctx.a.b==null)?null:(ctx.a.b.c.d=1)));",
        ),
        (
            "a.b(1)?.c.d = x",
            "return((((tmp_0_0=ctx.a.b(1))==null)?null:tmp_0_0.c).d=ctx.x);",
            "return(((tmp_0_0=ctx.a.b(1))==null)?null:(tmp_0_0.c.d=ctx.x));",
        ),
        // Parentheses end the chain since v20.
        (
            "(a?.b).c.d = 1",
            "return(((ctx.a==null)?null:ctx.a.b.c).d=1);",
            "return(((ctx.a==null)?null:ctx.a.b).c.d=1);",
        ),
        (
            "f(a?.b.c = 1)",
            "returnctx.f((((ctx.a==null)?null:ctx.a.b).c=1));",
            "returnctx.f(((ctx.a==null)?null:(ctx.a.b.c=1)));",
        ),
        (
            "x && (a?.b.c = 1)",
            "return(ctx.x&&(((ctx.a==null)?null:ctx.a.b).c=1));",
            "return(ctx.x&&((ctx.a==null)?null:(ctx.a.b.c=1)));",
        ),
    ] {
        let template = format!(r#"<b (click)="{statement}"></b>"#);
        check("19.2.14", &template, &[v19]);
        check("20.3.7", &template, &[v20]);
        check("21.2.10", &template, &[v20]);
    }
    check(
        "21.2.10",
        r#"<b (click)="a?.b.c += 1; a?.b[x?.y] ??= 1"></b>"#,
        &[
            "((ctx.a==null)?null:(ctx.a.b.c+=1));return((ctx.a==null)?null:(ctx.a.b[((ctx.x==null)?null:ctx.x.y)]??=1));",
        ],
    );
    check_host(
        "21.2.10",
        "{'(click)': 'a?.b.c = 1'}",
        &["return((ctx.a==null)?null:(ctx.a.b.c=1));"],
    );
    // As the target of a two-way binding it is an error since v20.1.4.
    check(
        "19.2.14",
        r#"<b [(x)]="a?.b.c"></b>"#,
        &[
            "(i0.ɵɵtwoWayBindingSet(((ctx.a==null)?null:ctx.a.b.c),$event)||(((ctx.a==null)?null:ctx.a.b).c=$event));",
        ],
    );
}

#[test]
fn a_two_way_binding_keeps_the_safe_reads_in_its_key() {
    for (target, expected) in [
        ("obj[a?.b]", "ctx.obj[ctx.a?.b]"),
        ("obj[a?.[b]]", "ctx.obj[ctx.a?.[ctx.b]]"),
        ("obj[a?.b?.c].d", "ctx.obj[ctx.a?.b?.c].d"),
        ("f(a?.b).c", "ctx.f(ctx.a?.b).c"),
    ] {
        check(
            LATEST,
            &format!(r#"<b [(x)]="{target}"></b>"#),
            &[&format!("(i0.ɵɵtwoWayBindingSet({expected},$event)||({expected}=$event));")],
        );
    }
}

#[test]
fn a_variadic_pipe_before_a_safe_read_runs_twice() {
    check_with_deps(
        "21.2.10",
        "{{ (a | p:1:2:3:4)?.b }}{{ (a | p:1:2:3)?.b }}",
        &[
            "((i0.ɵɵpipeBindV(1,2,i0.ɵɵpureFunction1(19,_c0,ctx.a))==null)?null:i0.ɵɵpipeBindV(1,8,i0.ɵɵpureFunction1(21,_c0,ctx.a)).b)",
            "(((tmp_0_0=i0.ɵɵpipeBind4(2,14,ctx.a,1,2,3))==null)?null:tmp_0_0.b)",
        ],
    );
}

#[test]
fn boundary_aliases_do_not_keep_a_context_apart() {
    check(
        LATEST,
        "@boundary {} @error (let e = $error) {@if (a) {@let l = e(); {{l}} @let m = a; {{m}}}}",
        &["constl_r1=i0.ɵɵnextContext().$error();", "constm_r2=i0.ɵɵnextContext().a;"],
    );
    check(
        LATEST,
        "@boundary {} @error (let e = $error) {@if (a) {@let l = [e, a]; {{l}}}}",
        &["constl_r1=i0.ɵɵpureFunction2(1,_c0,i0.ɵɵnextContext().$error,i0.ɵɵnextContext().a);"],
    );
    // The context of `e` comes first, so it is not read after the one of `a`.
    check(
        LATEST,
        "@boundary {} @error (let e = $error) {@if (a) {@let l = a + e(); {{l}}}}",
        &["constctx_r0=i0.ɵɵnextContext();constl_r2=(i0.ɵɵnextContext().a+ctx_r0.$error());"],
    );
}

#[test]
fn i18n_params_are_sorted_like_the_strings_of_their_entries() {
    for (a, b, expected) in [
        ("PH", "PH 2", r#"{"ph_2":"\uFFFD1\uFFFD","ph":"\uFFFD0\uFFFD"}"#),
        ("10", "2", r#"{"2":"\uFFFD1\uFFFD","10":"\uFFFD0\uFFFD"}"#),
        ("1a", "01", r#"{"01":"\uFFFD1\uFFFD","1a":"\uFFFD0\uFFFD"}"#),
    ] {
        let template =
            format!("<b i18n>{{{{a // i18n(ph=\"{a}\")\n}}}}{{{{b // i18n(ph=\"{b}\")\n}}}}</b>");
        check(LATEST, &template, &[expected]);
    }
}

#[test]
fn a_statement_keeps_the_parentheses_it_requires() {
    check(
        LATEST,
        r#"<b (click)="x = (a ?? b) || c; y()"></b><b (click)="(a ?? b) || c"></b>"#,
        &["{(ctx.x=((ctx.a??ctx.b)||ctx.c));returnctx.y();}", "{return((ctx.a??ctx.b)||ctx.c);}"],
    );
}

#[test]
fn a_track_expression_that_reads_a_template_variable_is_invalid() {
    check(
        LATEST,
        "<b #r></b>@for (i of items; track r) {}",
        &["const_forTrack0=($index,$item)=>i0.ɵɵinvalid();", "null,null,_forTrack0);"],
    );
    check(
        LATEST,
        "@for (o of outer; track o) {@for (i of items; track o.id) {}}",
        &["const_forTrack0=($index,$item)=>i0.ɵɵinvalid().id;"],
    );
    // Older versions read a property of the component.
    check(
        "21.2.0",
        "<b #r></b>@for (i of items; track r) {}",
        &["function_forTrack0($index,$item){returnthis.r;}", "null,null,_forTrack0,true);"],
    );
}

#[test]
fn a_let_declaration_read_before_its_position_is_invalid() {
    let template = "@let a = x; {{ b }} @let b = 2;";
    check(LATEST, template, &[r#"i0.ɵɵtextInterpolate1("",i0.ɵɵinvalid(),"");"#]);
    check("21.2.0", template, &[r#"i0.ɵɵtextInterpolate1("",undefined,"");"#]);
}

#[test]
fn dom_template_exists_since_20_1() {
    let template = "<ng-template><b></b></ng-template>";
    let old = r#"i0.ɵɵtemplate(0,X_ng_template_0_Template,1,0,"ng-template");"#;
    let new = r#"i0.ɵɵdomTemplate(0,X_ng_template_0_Template,1,0,"ng-template");"#;
    check("19.0.0", template, &[old]);
    check("20.0.0", template, &[old]);
    check("20.3.0", template, &[new]);
    check(LATEST, template, &[new]);
}

#[test]
fn a_global_listener_has_a_use_capture_argument_before_v20() {
    let template = r#"<b (window:resize)="f()" (document:click)="g()" (click)="h()"></b>"#;
    check(
        "19.0.0",
        template,
        &[
            "{returnctx.f();},false,i0.ɵɵresolveWindow)",
            "{returnctx.g();},false,i0.ɵɵresolveDocument)",
            "{returnctx.h();});",
        ],
    );
    check(
        "20.3.0",
        template,
        &["{returnctx.f();},i0.ɵɵresolveWindow)", "{returnctx.g();},i0.ɵɵresolveDocument)"],
    );

    let host = "{'(window:resize)': 'f()', '(click)': 'h()'}";
    let listeners = |target: &str| {
        format!(
            r#"i0.ɵɵlistener("resize",functionX_resize_HostBindingHandler(){{returnctx.f();}},{target})("click",functionX_click_HostBindingHandler(){{returnctx.h();}});"#
        )
    };
    check_host("19.0.0", host, &[&listeners("false,i0.ɵɵresolveWindow")]);
    check_host("20.3.0", host, &[&listeners("i0.ɵɵresolveWindow")]);
}

#[test]
fn a_listener_restores_the_view_only_when_it_needs_it_since_21_2() {
    let template = r#"<b #r (click)="f()"></b>"#;
    for version in ["19.0.0", "20.3.0", "21.0.0"] {
        check(
            version,
            template,
            &[
                "const_r1=i0.ɵɵgetCurrentView();",
                "{i0.ɵɵrestoreView(_r1);returni0.ɵɵresetView(ctx.f());}",
            ],
        );
    }
    for version in ["21.2.0", LATEST] {
        check(version, template, &["if((rf&1)){i0.ɵɵdomElementStart(0,", "{returnctx.f();}"]);
    }
}

#[test]
fn nullish_coalescing_is_expanded_before_v20() {
    check(
        "19.0.0",
        r#"{{x ?? y}}<b (click)="f(a ?? b)" [title]="(a ?? b) ?? c?.d"></b>"#,
        &[
            "{lettmp_0_0;returnctx.f(((((tmp_0_0=ctx.a)!==null)&&(tmp_0_0!==undefined))?tmp_0_0:ctx.b));}",
            "if((rf&2)){lettmp_0_0;lettmp_1_0;",
        ],
    );
    check_host("19.0.0", "{'[title]': 'a ?? b'}", &["if((rf&2)){lettmp_0_0;", ":ctx.b));"]);
    check("20.3.0", "{{x ?? y}}", &["ɵɵtextInterpolate((ctx.x??ctx.y))"]);
}

#[test]
fn a_safe_track_call_passes_the_method_since_v22() {
    let template = "@for (i of items; track fn?.($index, i)) {}";
    check(LATEST, template, &["null,null,ctx.fn,true);"]);
    check(
        "21.2.0",
        template,
        &["function_forTrack0($index,$item){return((this.fn==null)?null:this.fn($index,$item));}"],
    );
}

#[test]
fn a_track_method_in_an_embedded_view_is_read_from_the_component() {
    check(
        LATEST,
        "@if (a) {@for (i of items; track fn($index, i)) {}}",
        &["null,null,i0.ɵɵcomponentInstance().fn,true);"],
    );
}

#[test]
fn implicit_is_not_a_name_of_the_tracked_item() {
    check(
        LATEST,
        "@for (i of items; track $implicit) {}",
        &["function_forTrack0($index,$item){/*@ts-ignore*/returnthis.$implicit;}"],
    );
}

#[test]
fn an_error_of_the_pipeline_is_reported() {
    assert_eq!(
        compile(LATEST, "@defer (on hover) {x}", ""),
        Err(vec!["defer on trigger with no target name must have a placeholder block".to_string()])
    );
}

#[test]
fn builtin_functions_have_one_argument() {
    let any = "The $any builtin function expects exactly one argument.";
    let migration = "The $safeNavigationMigration builtin function expects exactly one argument.";
    for (template, message) in [
        ("{{ $any(a, b) }}", any),
        (r#"<b (click)="$any()"></b>"#, any),
        ("{{ $safeNavigationMigration() }}", migration),
        ("{{ $any?.(a, b) }}", any),
        ("{{ $safeNavigationMigration?.() }}", migration),
    ] {
        assert_eq!(compile(LATEST, template, ""), Err(vec![message.to_string()]), "{template}");
    }
    assert_eq!(compile(LATEST, "x", "host: {'[title]': '$any(a, b)'}"), Err(vec![any.to_string()]));
    // Before v22 the second one is a method of the component.
    check(
        "21.2.0",
        "{{ $safeNavigationMigration() }}",
        &["ɵɵtextInterpolate(ctx.$safeNavigationMigration())"],
    );
}

#[test]
fn an_optional_call_of_a_builtin_function_is_removed_since_v22() {
    check(
        LATEST,
        r#"<b (click)="$safeNavigationMigration?.(a?.b)"></b>{{ $any?.(a) }}{{ $any?.(a)?.b }}{{ $safeNavigationMigration?.(a?.b) }}"#,
        &[
            "return((ctx.a==null)?null:ctx.a.b);",
            r#"ɵɵtextInterpolate3("",ctx.a,"",ctx.a?.b,"",((ctx.a==null)?null:ctx.a.b))"#,
        ],
    );
    check_host(LATEST, "{'[title]': '$any?.(a)'}", &[r#"ɵɵdomProperty("title",ctx.a)"#]);
    // Before, only the plain call was the builtin.
    check(
        "21.2.0",
        "{{ $any?.(a) }}",
        &["ɵɵtextInterpolate(((ctx.$any==null)?null:ctx.$any(ctx.a)))"],
    );
}

#[test]
fn attribute_namespaces_are_an_argument_in_templates_only() {
    check(
        LATEST,
        r#"<b [attr.xlink:href]="a" [attr.x:y]="b" attr.x:z="c{{d}}"></b>"#,
        &[
            r#"i0.ɵɵattribute("z",i0.ɵɵinterpolate1("c",ctx.d),null,"x")("href",ctx.a,null,"xlink")("y",ctx.b,null,"x");"#,
        ],
    );
    check_host(
        LATEST,
        "{'[attr.xlink:href]': 'w', 'xlink:href': 'q', 'xml:lang': 'q'}",
        &[
            r#"hostAttrs:["xlink:href","q","xml:lang","q"]"#,
            r#"i0.ɵɵattribute("xlink:href",ctx.w,i0.ɵɵsanitizeUrlOrResourceUrl);"#,
        ],
    );
}

#[test]
fn i18n_attributes_of_a_structural_element_come_first() {
    let compile = |template: &str| {
        let code = compile(LATEST, template, "imports: [D]").expect(template);
        code[code.find("consts:").expect("consts")..].to_string()
    };
    let code = compile(r#"<p i18n>a</p><div *d="x" i18n-alt alt="hi {{x}}">x</div>"#);
    assert!(code.contains(r#"i18n_0=$localize`hi${"\uFFFD0\uFFFD"}:INTERPOLATION:`"#), "{code}");
    assert!(code.contains(r#"return[i18n_1,["alt",i18n_0],[3,"alt",4,"d"],[6,"alt"]];"#), "{code}");
    let code = compile(r#"<div i18n><c-c *d title="{{ b }}" i18n-title="d"></c-c></div>"#);
    assert!(
        code.contains(r#"return[i18n_1,["title",i18n_0],[3,"title",4,"d"],[6,"title"]];"#),
        "{code}"
    );
}

#[test]
fn icu_placeholders_keep_the_order_of_the_message() {
    check(
        LATEST,
        r#"<div i18n>{x, select, a {<i title="{{a}}">e</i>{{b}}} other {{{y}}}}</div>"#,
        &[
            r#""INTERPOLATION":"\uFFFD2\uFFFD","INTERPOLATION_1":"\uFFFD3\uFFFD","START_ITALIC_TEXT":"<ititle=\"\uFFFD1\uFFFD\">","VAR_SELECT":"\uFFFD0\uFFFD""#,
            "i0.ɵɵi18nExp(ctx.x)(ctx.a)(ctx.b)(ctx.y);",
        ],
    );
}

#[test]
fn equal_defer_timing_configs_share_a_constant() {
    check(
        LATEST,
        "@defer {x} @loading (minimum 1s) {w}
@defer {x} @loading (minimum 1s) {w}
@defer {x} @loading (minimum 2s) {w} @placeholder (minimum 1s) {p}",
        &[
            "consts:[[1000,null],[2000,null],[1000]]",
            "i0.ɵɵdefer(2,0,null,1,null,null,0,null,i0.ɵɵdeferEnableTimerScheduling);",
            "null,5,null,null,0,null,i0.ɵɵdeferEnableTimerScheduling);",
            "null,1,2,i0.ɵɵdeferEnableTimerScheduling);",
        ],
    );
}

#[test]
fn an_assigned_name_was_a_component_property_before_v20_1() {
    let template = r#"<div #r></div><b (click)="r = 1"></b>"#;
    check("20.0.7", template, &["i0.ɵɵresetView((ctx.r=1));"]);
    check("20.1.0", template, &["i0.ɵɵresetView((r_r2=1));"]);
    check(
        "19.2.14",
        r#"@if (x; as y) {<b (click)="y = r = 1; y.z = 2"></b>}"#,
        &["ctx_r2.y=(ctx_r2.r=1)", "i0.ɵɵresetView((y_r2.z=2));"],
    );
    check_host("19.2.14", "{'(click)': '$event = 1'}", &["(ctx.$event=1);"]);
}

const EMPTY_VALUE: &str =
    "AssertionError: Unsupported reification of ir.Expression kind: EmptyExpr";
const NO_ELEMENT: &str = "All attributes should have an element-like target.";

/// Angular removes such a binding from a template only.
#[test]
fn a_host_binding_without_a_value_is_an_error() {
    for (host, error) in [
        ("{'[title]': ''}", EMPTY_VALUE),
        ("{'[title]': ' '}", EMPTY_VALUE),
        ("{'[attr.x]': '// c'}", EMPTY_VALUE),
        ("{'[class]': ''}", EMPTY_VALUE),
        ("{'[style]': ''}", EMPTY_VALUE),
        ("{'[class.x]': ''}", NO_ELEMENT),
        ("{'[style.x.px]': ' '}", NO_ELEMENT),
        ("{'[title]': '', '[style.x]': ''}", NO_ELEMENT),
    ] {
        for version in ["19.2.14", LATEST] {
            for class in ["Component({template: '', ", "Directive({"] {
                let source = format!(
                    "import {{Component, Directive}} from '@angular/core';\n@{class}selector: '[x]', host: {host}}})\nexport class X {{}}\n"
                );
                assert_eq!(
                    compile_source(version, &source),
                    Err(vec![error.to_string()]),
                    "{version} {class} {host}"
                );
            }
        }
    }
    let animation = "{'[animate.enter]': ''}";
    assert_eq!(
        compile(LATEST, "", &format!("host: {animation}")),
        Err(vec![EMPTY_VALUE.to_string()])
    );
}

#[test]
fn the_linker_reports_a_host_binding_without_a_value() {
    for (properties, error) in
        [(r#"{ "title": "" }"#, EMPTY_VALUE), (r#"{ "class.x": "" }"#, NO_ELEMENT)]
    {
        for (kind, field, template) in
            [("Directive", "dir", ""), ("Component", "cmp", r#"template: "", "#)]
        {
            let code = format!(
                "import * as i0 from \"@angular/core\";\nclass X {{\n}}\nX.ɵ{field} = i0.ɵɵngDeclare{kind}({{ minVersion: \"14.0.0\", version: \"22.3.0\", type: X, isStandalone: true, selector: \"[x]\", {template}host: {{ properties: {properties} }}, ngImport: i0 }});\n"
            );
            let allocator = Allocator::default();
            let linked = link(&allocator, &code, "x.mjs");
            let messages: Vec<&str> = linked.errors.iter().map(|e| e.message.as_ref()).collect();
            assert_eq!(messages, [error], "{kind} {properties}");
        }
    }
}

#[test]
fn legacy_optional_chaining_applies_to_host_bindings() {
    for class in ["Component({template: '', ", "Directive({"] {
        let source = format!(
            "import {{Component, Directive}} from '@angular/core';\n@{class}selector: '[x]', host: {{'[id]': 'getData()?.id'}}}})\nexport class X {{ getData: any; }}\n"
        );
        for (legacy_optional_chaining, expected) in [
            (None, r#"ɵɵdomProperty("id",ctx.getData()?.id)"#),
            (Some(false), r#"ɵɵdomProperty("id",ctx.getData()?.id)"#),
            (
                Some(true),
                r#"ɵɵdomProperty("id",(((tmp_0_0=ctx.getData())==null)?null:tmp_0_0.id))"#,
            ),
        ] {
            let allocator = Allocator::default();
            let options = TransformOptions {
                angular_version: AngularVersion::parse(LATEST),
                legacy_optional_chaining,
                ..Default::default()
            };
            let result = transform_angular_file(&allocator, "x.ts", &source, Some(&options), None);
            let code: String = result.code.chars().filter(|c| !c.is_whitespace()).collect();
            assert!(code.contains(expected), "{class}: {code}");
        }
    }
}

/// Before 21.2.8 and 22.0.0-next.7 the brackets of a host key needed a name between them.
#[test]
fn a_host_key_without_a_name_was_an_attribute() {
    for version in ["19.2.14", "20.3.7"] {
        for (host, expected) in [
            ("{'[]': 'a'}", r#"hostAttrs:["[]","a"]"#),
            ("{'()': 'a()'}", r#"hostAttrs:["()","a()"]"#),
            ("{'(())': 'a()'}", r#"hostAttrs:["(())","a()"]"#),
            ("{'[title]x': 'a'}", r#"("title",ctx.a)"#),
            ("{'x(click)': 'a()'}", r#"ɵɵlistener("click","#),
        ] {
            check_host(version, host, &[expected]);
        }
    }
    check_host(LATEST, "{'[title]x': 'a'}", &[r#"hostAttrs:["[title]x","a"]"#]);
}

#[test]
fn a_legacy_animation_of_a_host_without_a_value_is_undefined() {
    let host = "{'[@a]': ''}";
    check_host("19.2.14", host, &[r#"ɵɵsyntheticHostProperty("@a",undefined)"#]);
    check_host(LATEST, host, &[r#"ɵɵsyntheticHostProperty("@a",undefined)"#]);
}

/// Before 21.1.0-rc.0 the `@default` block was the last case, wherever it is written.
#[test]
fn a_default_block_before_a_case() {
    for template in [
        "@switch (a) {@default {c} @case (1) {a} @case (2) {b}}",
        "@switch (a) {@case (1) {a} @default {c} @case (2) {b}}",
    ] {
        for version in ["19.2.14", "20.3.7", "21.0.0", "21.1.0-next.4"] {
            check(
                version,
                template,
                &[
                    r#"X_Case_0_Template(rf,ctx){if((rf&1)){i0.ɵɵtext(0,"a");}}"#,
                    r#"X_Case_2_Template(rf,ctx){if((rf&1)){i0.ɵɵtext(0,"c");}}"#,
                    "===1)?0:((tmp_0_0===2)?1:2))",
                ],
            );
        }
    }
    let template = "@switch (a) {@default {c} @case (1) {a} @case (2) {b}}";
    for version in ["21.1.0-rc.0", LATEST] {
        check(version, template, &["===1)?1:((tmp_0_0===2)?2:0))"]);
    }
}

#[test]
fn a_trigger_without_the_element_it_names_was_an_error() {
    for (template, kind) in [
        ("@defer (on viewport(nope)) {a}", 5),
        ("@defer (on interaction(nope)) {a} @placeholder {<i></i>}", 4),
        ("@defer (on hover(nope); prefetch on interaction(nope)) {a} @placeholder {<i></i>}", 3),
    ] {
        let error =
            format!("Slot or view steps not set in trigger reification for trigger kind {kind}");
        for version in ["19.2.14", "20.0.0"] {
            assert_eq!(compile(version, template, ""), Err(vec![error.clone()]), "{template}");
        }
        for version in ["20.0.1", LATEST] {
            check(version, template, &["(null,null);"]);
        }
    }
    check("19.2.14", "@defer (hydrate on hover) {a}", &["i0.ɵɵdeferHydrateOnHover();"]);
}

/// `ɵɵdefer` has no `flags` before 19.0.2 and 19.1.0-next.1.
#[test]
fn hydrated_defer_blocks_have_a_flag_since_19_0_2() {
    let template = "@defer (hydrate on hover) {a}";
    for version in ["19.0.0", "19.0.1", "19.1.0-next.0"] {
        check(version, template, &["i0.ɵɵdefer(1,0);i0.ɵɵdeferHydrateOnHover();"]);
    }
    for version in ["19.0.2", "19.1.0-next.1", LATEST] {
        check(version, template, &["i0.ɵɵdefer(1,0,null,null,null,null,null,null,null,1);"]);
    }
}

#[test]
fn void_in_a_literal_is_supported_since_22_2_6() {
    for expression in ["[a, void 1]", "{a: a, b: void 1}", "[void 1]", "[a, [void 1]]"] {
        let template = format!("{{{{ {expression} }}}}");
        let error = "PureFunctionConstant does not handle expressions of type VoidExpr";
        for version in ["20.3.7", "21.2.10", "22.1.8", "22.2.5", "22.3.0-next.4"] {
            assert_eq!(
                compile(version, &template, ""),
                Err(vec![error.to_string()]),
                "{version} {template}"
            );
        }
        for version in ["22.2.6", "22.2.7", "22.3.0-rc.0", LATEST] {
            check(version, &template, &["void1"]);
        }
        // A listener keeps the literal as it is.
        check("20.3.7", &format!(r#"<b (x)="f({expression})"></b>"#), &["void1"]);
    }
    check(LATEST, "{{ [void 1] }}{{ [void 2] }}", &["=>[void1]", "=>[void2]"]);
}

#[test]
fn a_property_name_of_one_leading_colon_is_an_error() {
    for (template, name) in [
        (r#"<b [:foo]="x"></b>"#, ":foo"),
        (r#"<b [(:foo)]="x"></b>"#, ":foo"),
        (r#"<b bind-:foo="x"></b>"#, ":foo"),
        (r#"<b *:foo="x"></b>"#, ":foo"),
        (r#"<ng-template [:foo]="x"></ng-template>"#, ":foo"),
        (r#"<b [:onclick]="x"></b>"#, ":onclick"),
        (r#"<b [attr.::foo]="x"></b>"#, ":foo"),
        (r#"<b attr.::foo="{{x}}"></b>"#, ":foo"),
    ] {
        let error = format!(r#"Unsupported format "{name}" expecting ":namespace:name""#);
        for version in ["19.2.14", "20.3.7", "21.2.10", "22.2.4"] {
            assert_eq!(
                compile(version, template, ""),
                Err(vec![error.clone()]),
                "{version} {template}"
            );
        }
    }
    for template in [
        r#"<b [:a:foo]="x"></b>"#,
        r#"<b [::foo]="x"></b>"#,
        r#"<b [attr.:foo]="x"></b>"#,
        r#"<b [attr.:::foo]="x"></b>"#,
        r#"<b [class.:foo]="x"></b>"#,
        r#"<b (:foo)="x"></b>"#,
        r#"<ng-content [:foo]="x" />"#,
    ] {
        check("22.2.4", template, &[]);
    }
}

#[test]
fn a_message_without_a_description_suppresses_the_warning_about_it() {
    for (i18n, comment) in [
        ("", "@suppress{msgDescriptions}"),
        ("=\"@@id\"", "@suppress{msgDescriptions}"),
        ("=\"m|\"", "@suppress{msgDescriptions}@meaningm"),
        ("=\"d\"", "@descd"),
        ("=\"m|d\"", "@descd@meaningm"),
    ] {
        for version in ["19.2.14", LATEST] {
            check(
                version,
                &format!("<p i18n{i18n}>a</p>"),
                &[&format!("ngI18nClosureMode)){{/**{comment}*/constMSG_")],
            );
        }
    }
}

const TYPE_ERRORS: &str = "import {Component, Inject, Injectable} from '@angular/core';
@Component({selector: 'x', template: '<p i18n>a</p>'})
export class X { constructor(@Inject('a') a: any) {} }
@Component({selector: 'y', template: ''})
export class Y { constructor() {} }
@Injectable({providedIn: 'root', useFactory: (b: any) => 1, deps: ['b']})
export class S { constructor(@Inject('a') a: any) {} }
@Injectable({providedIn: 'root', useFactory: (b: any) => 1, deps: ['b']})
export class T { constructor(a: string) {} }
";

#[test]
fn a_dynamic_import_ignores_type_errors_since_v22() {
    let source = "import {Component} from '@angular/core';
import {L} from './l';
@Component({selector: 'x', template: '@defer {<l/>}', deferredImports: [L]})
export class X {}
";
    for (version, comment) in
        [("21.2.0", ""), ("22.0.0-next.3", ""), ("22.0.0-next.4", "/*@ts-ignore*/")]
    {
        let expected = format!("ɵɵdefer(1,0,()=>[{comment}import(\"./l\").then((m)=>m.L)]);");
        assert_contains(compile_source(version, source), version, &[&expected]);
    }
}

/// The code Angular prints may be type-checked, where these may have errors.
#[test]
fn what_may_have_type_errors_ignores_them_since_v22() {
    let expected = [
        "_TS_0=/*@ts-ignore*/goog.getMsg(\"a\");",
        "else{/*@ts-ignore*/(i18n_0=$localize`a`);}",
        "X_Factory(__ngFactoryType__){/*@ts-ignore*/returnnew(__ngFactoryType__||X)(",
        "Y_Factory(__ngFactoryType__){returnnew(__ngFactoryType__||Y)();}",
        "S_Factory(__ngFactoryType__){/*@ts-ignore*/returnnew(__ngFactoryType__||S)(",
        "if(__ngFactoryType__){(__ngConditionalFactory__=new__ngFactoryType__());}\
         else{/*@ts-ignore*/(__ngConditionalFactory__=((b)=>1)(i0.ɵɵinject(\"b\")));}",
        "T_Factory(__ngFactoryType__){i0.ɵɵinvalidFactory();}",
    ];
    for version in [LATEST, "22.0.0", "22.0.0-next.4"] {
        assert_contains(compile_source(version, TYPE_ERRORS), version, &expected);
    }
    for version in ["19.2.14", "21.2.0", "22.0.0-next.3"] {
        let code = compile_source(version, TYPE_ERRORS).unwrap();
        assert!(!code.contains("@ts-ignore"), "{version}: {code}");
        let expected = expected.map(|part| part.replace("/*@ts-ignore*/", ""));
        assert_contains(Ok(code), version, &expected.each_ref().map(String::as_str));
    }
}

/// The type of `this` in a track function is not declared.
#[test]
fn a_track_function_ignores_type_errors_since_v22() {
    for (version, comment) in [
        ("21.2.0", ""),
        ("22.0.0-next.3", ""),
        ("22.0.0-next.4", "/*@ts-ignore*/"),
        (LATEST, "/*@ts-ignore*/"),
    ] {
        let expected =
            format!("function_forTrack0($index,$item){{{comment}returnthis.f($item,1);}}");
        check(version, "@for (i of items; track f(i, 1)) {}", &[&expected]);
        let twice = "@for (i of items; track f(i, 1)) {} @for (i of more; track f(i, 1)) {}";
        assert!(!compile(version, twice, "").unwrap().contains("_forTrack1"), "{version}");
        let arrow = "const_forTrack0=($index,$item)=>($item.a+1);";
        check(version, "@for (i of items; track i.a + 1) {}", &[arrow]);
    }
}

#[test]
fn the_linker_ignores_type_errors_of_factories_since_v22() {
    let source = r#"import * as i0 from "@angular/core";
export class S {}
S.ɵfac = i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "22.3.0", ngImport: i0, type: S, deps: [{ token: "a", attribute: true }], target: i0.ɵɵFactoryTarget.Injectable });
S.ɵprov = i0.ɵɵngDeclareInjectable({ minVersion: "12.0.0", version: "22.3.0", ngImport: i0, type: S, useFactory: () => 1, deps: [{ token: "b" }] });
export class T {}
T.ɵfac = i0.ɵɵngDeclareFactory({ minVersion: "12.0.0", version: "22.3.0", ngImport: i0, type: T, deps: [], target: i0.ɵɵFactoryTarget.Injectable });
"#;
    let linked = |version: &str| -> String {
        let allocator = Allocator::default();
        let options = LinkOptions {
            angular_version: AngularVersion::parse(version),
            ..LinkOptions::default()
        };
        let result = link_with_options(&allocator, source, "x.mjs", &options);
        assert!(result.errors.is_empty(), "{:?}", result.errors);
        result.code.chars().filter(|c| !c.is_whitespace()).collect()
    };
    let expected = [
        "S_Factory(__ngFactoryType__){/*@ts-ignore*/returnnew(__ngFactoryType__||S)(",
        "else{/*@ts-ignore*/__ngConditionalFactory__=",
        "T_Factory(__ngFactoryType__){returnnew(__ngFactoryType__||T)();}",
    ];
    assert_contains(Ok(linked(LATEST)), LATEST, &expected);
    let code = linked("21.2.0");
    assert!(!code.contains("@ts-ignore"), "{code}");
    let expected = expected.map(|part| part.replace("/*@ts-ignore*/", ""));
    assert_contains(Ok(code), "21.2.0", &expected.each_ref().map(String::as_str));
}

/// TypeScript's control flow analysis does not get through very many `if`s in one function.
#[test]
fn the_messages_after_the_first_250_have_functions() {
    let paragraphs =
        |count: usize| -> String { (0..count).map(|i| format!("<p i18n>m{i}</p>")).collect() };
    let template = format!(
        "{}<p i18n-title=\"d\" title=\"t {{{{a}}}}\" i18n>{{a, plural, =1 {{<b>x</b>}}}} y</p>",
        paragraphs(249)
    );
    let expected = [
        "functioni18n_251(){letmsg;if(((typeofngI18nClosureMode!==\"undefined\")&&ngI18nClosureMode)){\
         /**@suppress{msgDescriptions}*/const",
        "=/*@ts-ignore*/goog.getMsg(\"{$icu}y\",{\"icu\":i18n_250()},{original_code:",
        "}else{/*@ts-ignore*/(msg=$localize`${i18n_250()}:ICU@@4390972007136397182:y`);}returnmsg;}",
        "(msg=i0.ɵɵi18nPostprocess(msg,{",
        "/**@descd*/const",
        "return[i18n_1,i18n_2,",
        "i18n_248,i18n_249,i18n_251(),[\"title\",i18n_0],[6,\"title\"]];}",
    ];
    for version in [LATEST, "22.2.0", "22.1.8"] {
        check(version, &template, &expected);
        let code = compile(version, &paragraphs(250), "").unwrap();
        assert!(!code.contains("functioni18n_"), "{version}");
    }
    for version in ["19.2.14", "22.0.0", "22.1.7", "22.2.0-rc.0"] {
        let code = compile(version, &template, "").unwrap();
        assert!(!code.contains("functioni18n_"), "{version}");
    }
}

#[test]
fn a_host_may_bind_to_an_event_property_before_20_3_20() {
    let host = "{'[onclick]': 'a', '[attr.onload]': 'b'}";
    for version in ["19.2.14", "20.3.19", "21.2.12", "22.0.0-next.11"] {
        assert!(compile(version, "x", &format!("host: {host}")).is_ok(), "{version}");
    }
    for version in ["20.3.20", "21.2.13", "22.0.0-next.12", LATEST] {
        let errors = compile(version, "x", &format!("host: {host}")).unwrap_err();
        assert!(errors[0].starts_with("Binding to event property 'onclick' is"), "{version}");
    }
}
