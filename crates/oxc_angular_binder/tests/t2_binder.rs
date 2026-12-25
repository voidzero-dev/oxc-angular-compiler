//! What the golden files of the binder cannot show: the errors, and the copies of attributes that
//! the template of a structural directive has.

use oxc_allocator::Allocator;
use oxc_angular_binder::changes::Changes;
use oxc_angular_binder::directive_matching::{SelectorMatcher, SelectorlessMatcher};
use oxc_angular_binder::t2_api::{
    BindingConsumer, DirectiveId, DirectiveMeta, ForeignComponentMeta, Target, TemplateEntity,
};
use oxc_angular_binder::t2_binder::{BindError, DirectiveMatcher, R3BoundTarget, R3TargetBinder};
use oxc_angular_compiler::ast::r3::R3Node;
use oxc_angular_compiler::pipeline::selector::CssSelector;

use crate::support::golden::{Directive, InputOrOutput, ParseOptions, Template};

/// Binds `text` with the directive `[dir]`, which has the input `x` and the output `y`, `[ngFor]`
/// with the input `x`, and the foreign component `comp`.
fn with_bound<R>(
    text: &str,
    f: impl FnOnce(&[R3Node<'_>], Result<&R3BoundTarget<'_, '_>, &BindError>) -> R,
) -> R {
    let property = |name: &str| InputOrOutput(name.to_string(), name.to_string(), false);
    let directives = [
        Directive { inputs: vec![property("x")], ..Directive::default() },
        Directive {
            inputs: vec![property("x")],
            outputs: vec![property("y")],
            ..Directive::default()
        },
        Directive::default(),
    ];
    let directives: Vec<DirectiveMeta<'_>> = directives.iter().map(Directive::meta).collect();
    let mut matcher = SelectorMatcher::new();
    for (id, selector) in (0..).zip(["[ngFor]", "[dir]", "both"]) {
        matcher.add_selectables(CssSelector::parse(selector), vec![DirectiveId(id)]);
    }
    let foreign = ["comp", "both"]
        .map(|name| (name.to_string(), vec![ForeignComponentMeta { name }]))
        .into_iter();
    let binder = R3TargetBinder {
        directives: &directives,
        directive_matcher: Some(&DirectiveMatcher::Selector(matcher)),
        foreign_component_matcher: Some(&SelectorlessMatcher::new(foreign)),
        changes: Changes::NEWEST,
    };
    let allocator = Allocator::default();
    let template = Template {
        text: text.to_string(),
        start: 0,
        literal: false,
        options: ParseOptions::default(),
    };
    let (nodes, _) = template.parse(&allocator);
    f(nodes, binder.bind(Target { template: Some(nodes), host: None }).as_ref())
}

fn error_of(text: &str) -> Option<String> {
    with_bound(text, |_, bound| bound.err().map(ToString::to_string))
}

#[test]
fn an_element_is_not_both_a_directive_and_a_foreign_component() {
    assert_eq!(error_of("<comp />"), None);
    assert_eq!(
        error_of("<both />").as_deref(),
        Some("Conflict: Element 'both' matches both an Angular directive and a foreign component.")
    );
}

#[test]
fn a_name_has_two_colons_or_none_at_the_start() {
    for text in ["<p [:foo]='a'></p>", "<p><b bind-:foo='a'></b></p>"] {
        let message = "Unsupported format \":foo\" expecting \":namespace:name\"";
        assert_eq!(error_of(text).as_deref(), Some(message), "{text}");
    }
    assert_eq!(error_of("<p [:foo:bar]='a' (:foo)='b()' xlink:href='c'></p>"), None);
}

#[test]
fn a_target_is_not_empty() {
    let binder = R3TargetBinder {
        directives: &[],
        directive_matcher: None,
        foreign_component_matcher: None,
        changes: Changes::NEWEST,
    };
    let error = binder.bind(Target { template: None, host: None }).unwrap_err();
    assert_eq!(error.to_string(), "Empty bound targets are not supported");
}

/// The attributes of the template are the same objects as those of the element in upstream, so
/// what holds for the attributes of the element holds for them.
#[test]
fn copies_of_attributes_have_the_answers_of_the_originals() {
    let text =
        "<p *ngFor='let item of items' dir id='a' [x]='item' [z]='item' (y)='item' (w)='item'></p>";
    with_bound(text, |nodes, bound| {
        let bound = bound.unwrap();
        let [R3Node::Template(template)] = nodes else { panic!("no template") };
        let [R3Node::Element(element)] = &template.children[..] else { panic!("no element") };
        assert_eq!((template.attributes.len(), template.inputs.len()), (2, 2));
        assert_eq!(template.outputs.len(), 2);

        let is_dir = |consumer| consumer == Some(BindingConsumer::Directive(DirectiveId(1)));
        let is_element = |consumer| consumer == Some(BindingConsumer::Node((&**element).into()));
        for (attributes, inputs, outputs) in [
            (&template.attributes, &template.inputs, &template.outputs),
            (&element.attributes, &element.inputs, &element.outputs),
        ] {
            assert!(is_element(bound.get_consumer_of_binding((&attributes[0]).into())));
            assert!(is_element(bound.get_consumer_of_binding((&attributes[1]).into())));
            assert!(is_dir(bound.get_consumer_of_binding((&inputs[0]).into())));
            assert!(is_element(bound.get_consumer_of_binding((&inputs[1]).into())));
            assert!(is_dir(bound.get_consumer_of_binding((&outputs[0]).into())));
            assert!(is_element(bound.get_consumer_of_binding((&outputs[1]).into())));

            let item = TemplateEntity::Variable(&template.variables[0]);
            for input in inputs {
                assert_eq!(bound.get_expression_target(&input.value), Some(item));
            }
        }
    });
}
