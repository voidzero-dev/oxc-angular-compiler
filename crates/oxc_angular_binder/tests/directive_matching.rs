//! Tests of the matcher: random selectors and templates that `tools/golden.cjs` recorded from
//! Angular's `SelectorMatcher`, and its spec.

use std::fmt::Write;

use oxc_allocator::Allocator;
use oxc_angular_binder::changes::Changes;
use oxc_angular_binder::directive_matching::{
    NodeSelector, SelectorMatcher, SelectorlessMatcher, create_css_selector_from_node,
};
use oxc_angular_binder::t2_api::ElementOrTemplate;
use oxc_angular_compiler::ast::r3::R3Node;
use oxc_angular_compiler::pipeline::selector::CssSelector;
use serde::Deserialize;

use crate::support::golden::{self, ParseOptions, Template};
use crate::upstream;

#[derive(Deserialize)]
struct Golden {
    matchers: Vec<Matcher>,
}

#[derive(Deserialize)]
struct Matcher {
    selectors: Vec<String>,
    templates: Vec<Matches>,
}

#[derive(Deserialize)]
struct Matches {
    text: String,
    /// What `match` returns for each element and template, and the selectors it calls back with, as
    /// `<index in Matcher::selectors>.<index in the list>`.
    matches: Vec<String>,
}

fn visit<'t>(nodes: &'t [R3Node<'_>], f: &mut impl FnMut(ElementOrTemplate<'t, '_>)) {
    for node in nodes {
        match node {
            R3Node::Element(node) => {
                f(ElementOrTemplate::Element(node));
                visit(&node.children, f);
            }
            R3Node::Template(node) => {
                f(ElementOrTemplate::Template(node));
                visit(&node.children, f);
            }
            _ => {}
        }
    }
}

#[test]
fn matches_like_upstream() {
    let golden: Golden = golden::read(&upstream("directive_matching"));
    let mut allocator = Allocator::default();
    let mut count = 0;
    for expected in &golden.matchers {
        let mut matcher = SelectorMatcher::new();
        for (index, selector) in expected.selectors.iter().enumerate() {
            matcher.add_selectables(CssSelector::parse(selector), index);
        }
        // Which selector of the list was matched cannot be seen in the callback, but its text can.
        let names = |index: usize, matched: &CssSelector| {
            let selectors = CssSelector::parse(&expected.selectors[index]);
            let text = format!("{matched:?}");
            selectors.iter().position(|selector| format!("{selector:?}") == text).unwrap()
        };
        for Matches { text, matches } in &expected.templates {
            allocator.reset();
            let template = Template {
                text: text.clone(),
                start: 0,
                literal: false,
                options: ParseOptions::default(),
            };
            let (nodes, _) = template.parse(&allocator);
            let mut actual = Vec::new();
            visit(nodes, &mut |node| {
                let mut ids = String::new();
                let is_match = matcher.match_selector(
                    &create_css_selector_from_node(node, Changes::NEWEST),
                    |selector, &index| {
                        write!(ids, " {index}.{}", names(index, selector)).unwrap();
                    },
                );
                actual.push(format!("{is_match}{ids}"));
            });
            assert_eq!(actual, *matches, "{text}\n{:#?}", expected.selectors);
            count += actual.len();
        }
    }
    assert!(count > 1000, "{count}");
}

// Ported from `SelectorMatcher` in `packages/compiler/test/selector/selector_spec.ts`.

/// A matcher of selectors with the ids 1, 2, ...
fn matcher(selectors: &[&str]) -> SelectorMatcher<usize> {
    let mut matcher = SelectorMatcher::new();
    for (index, selector) in selectors.iter().enumerate() {
        matcher.add_selectables(CssSelector::parse(selector), index + 1);
    }
    matcher
}

/// `getSelectorFor`
fn selector_for(tag: &str, classes: &str, attrs: &[(&str, &str)]) -> CssSelector {
    let mut selector = CssSelector::new();
    selector.set_element(tag);
    for (name, value) in attrs {
        selector.add_attribute(name, Some(value));
    }
    for name in classes.split_whitespace() {
        selector.add_class_name(name);
    }
    selector
}

/// The ids that match a node.
fn matched(matcher: &SelectorMatcher<usize>, node: &CssSelector) -> Vec<usize> {
    let mut ids = Vec::new();
    let is_match = matcher.match_selector(&NodeSelector::from(node), |_, &id| ids.push(id));
    assert_eq!(is_match, !ids.is_empty());
    ids
}

const NONE: [usize; 0] = [];

#[test]
fn should_select_by_element_name_case_sensitive() {
    let matcher = matcher(&["someTag"]);
    assert_eq!(matched(&matcher, &selector_for("SOMEOTHERTAG", "", &[])), NONE);
    assert_eq!(matched(&matcher, &selector_for("SOMETAG", "", &[])), NONE);
    assert_eq!(matched(&matcher, &selector_for("someTag", "", &[])), [1]);
}

#[test]
fn should_select_by_class_name_case_insensitive() {
    let matcher = matcher(&[".someClass", ".someClass.class2"]);
    assert_eq!(matched(&matcher, &selector_for("", "SOMEOTHERCLASS", &[])), NONE);
    assert_eq!(matched(&matcher, &selector_for("", "SOMECLASS", &[])), [1]);
    assert_eq!(matched(&matcher, &selector_for("", "someClass class2", &[])), [1, 2]);
}

#[test]
fn should_select_by_attr_name_case_sensitive_independent_of_the_value() {
    let matcher = matcher(&["[someAttr]", "[someAttr][someAttr2]"]);
    let matched = |attrs| matched(&matcher, &selector_for("", "", attrs));
    assert_eq!(matched(&[("SOMEOTHERATTR", "")]), NONE);
    assert_eq!(matched(&[("SOMEATTR", "")]), NONE);
    assert_eq!(matched(&[("SOMEATTR", "someValue")]), NONE);
    assert_eq!(matched(&[("someAttr", ""), ("someAttr2", "")]), [1, 2]);
    assert_eq!(matched(&[("someAttr", "someValue"), ("someAttr2", "")]), [1, 2]);
    assert_eq!(matched(&[("someAttr2", ""), ("someAttr", "someValue")]), [1, 2]);
    assert_eq!(matched(&[("someAttr2", "someValue"), ("someAttr", "")]), [1, 2]);
}

#[test]
fn should_support_special_characters_in_attribute_names() {
    let matched = |selectors: &[&str], attrs: &[(&str, &str)]| {
        matched(&matcher(selectors), &selector_for("", "", attrs))
    };
    assert_eq!(matched(&["[foo.bar]"], &[("barfoo", "")]), NONE);
    assert_eq!(matched(&["[foo.bar]"], &[("foo.bar", "")]), [1]);
    assert_eq!(matched(&["[someAttr\\$]"], &[("someAttr", "")]), NONE);
    assert_eq!(matched(&["[someAttr\\$]"], &[("someAttr$", "")]), [1]);
    assert_eq!(matched(&["[some\\$attr]"], &[("someattr", "")]), NONE);
    assert_eq!(matched(&["[some\\$attr]"], &[("some$attr", "")]), [1]);
    assert_eq!(matched(&["[\\$someAttr]"], &[("someAttr", "")]), NONE);
    assert_eq!(matched(&["[\\$someAttr]"], &[("$someAttr", "")]), [1]);
    let selectors = ["[some-\\$Attr]", "[some-\\$Attr][some-\\$-attr]"];
    assert_eq!(matched(&selectors, &[("some\\$Attr", "")]), NONE);
    assert_eq!(matched(&selectors, &[("some-$-attr", "someValue"), ("some-$Attr", "")]), [1, 2]);
    assert_eq!(matched(&selectors, &[("someattr$", "")]), NONE);
    assert_eq!(matched(&selectors, &[("some-simple-attr", "")]), NONE);
}

#[test]
fn should_select_by_attr_name_only_once_if_the_value_is_from_the_dom() {
    assert_eq!(
        matched(&matcher(&["[some-decor]"]), &selector_for("", "", &[("some-decor", "")])),
        [1]
    );
}

#[test]
fn should_select_by_attr_name_case_sensitive_and_value_case_insensitive() {
    let matcher = matcher(&["[someAttr=someValue]"]);
    let matched = |attrs| matched(&matcher, &selector_for("", "", attrs));
    assert_eq!(matched(&[("SOMEATTR", "SOMEOTHERATTR")]), NONE);
    assert_eq!(matched(&[("SOMEATTR", "SOMEVALUE")]), NONE);
    assert_eq!(matched(&[("someAttr", "SOMEVALUE")]), [1]);
}

#[test]
fn should_select_by_element_name_class_name_and_attribute_name_with_value() {
    let matcher = matcher(&["someTag.someClass[someAttr=someValue]"]);
    let matched = |tag, classes, attr| matched(&matcher, &selector_for(tag, classes, &[attr]));
    assert_eq!(matched("someOtherTag", "someOtherClass", ("someOtherAttr", "")), NONE);
    assert_eq!(matched("someTag", "someOtherClass", ("someOtherAttr", "")), NONE);
    assert_eq!(matched("someTag", "someClass", ("someOtherAttr", "")), NONE);
    assert_eq!(matched("someTag", "someClass", ("someAttr", "")), NONE);
    assert_eq!(matched("someTag", "someClass", ("someAttr", "someValue")), [1]);
}

#[test]
fn should_select_by_many_attributes_and_independent_of_the_value() {
    let node = selector_for("input", "", &[("type", "text"), ("control", "one")]);
    assert_eq!(matched(&matcher(&["input[type=text][control]"]), &node), [1]);
}

#[test]
fn should_select_independent_of_the_order_in_the_css_selector() {
    let matcher = matcher(&[
        "[someAttr].someClass",
        ".someClass[someAttr]",
        ".class1.class2",
        ".class2.class1",
    ]);
    let matched = |node| matched(&matcher, &CssSelector::parse(node)[0]);
    assert_eq!(matched("[someAttr].someClass"), [1, 2]);
    assert_eq!(matched(".someClass[someAttr]"), [1, 2]);
    assert_eq!(matched(".class1.class2"), [3, 4]);
    assert_eq!(matched(".class2.class1"), [4, 3]);
}

#[test]
fn should_not_select_with_a_matching_not_selector() {
    let matcher = matcher(&[
        "p:not(.someClass)",
        "p:not([someAttr])",
        ":not(.someClass)",
        ":not(p)",
        ":not(p[someAttr])",
    ]);
    assert_eq!(matched(&matcher, &selector_for("p", "someClass", &[("someAttr", "")])), NONE);
}

#[test]
fn should_select_with_a_non_matching_not_selector() {
    let matcher = matcher(&[
        "p:not(.someClass)",
        "p:not(.someOtherClass[someAttr])",
        ":not(.someClass)",
        ":not(.someOtherClass[someAttr])",
    ]);
    let node = selector_for("p", "someOtherClass", &[("someOtherAttr", "")]);
    assert_eq!(matched(&matcher, &node), [1, 2, 3, 4]);
}

#[test]
fn should_match_star_with_not_selector() {
    assert_eq!(matched(&matcher(&[":not([a])"]), &selector_for("div", "", &[])), [1]);
}

#[test]
fn should_match_with_multiple_not_selectors() {
    let matcher = matcher(&["div:not([a]):not([b])"]);
    assert_eq!(matched(&matcher, &selector_for("div", "", &[("a", "")])), NONE);
    assert_eq!(matched(&matcher, &selector_for("div", "", &[("b", "")])), NONE);
    assert_eq!(matched(&matcher, &selector_for("div", "", &[("c", "")])), [1]);
}

#[test]
fn should_select_with_one_match_in_a_list() {
    let matcher = matcher(&["input[type=text], textbox"]);
    assert_eq!(matched(&matcher, &selector_for("textbox", "", &[])), [1]);
    assert_eq!(matched(&matcher, &selector_for("input", "", &[("type", "text")])), [1]);
}

#[test]
fn should_not_select_twice_with_two_matches_in_a_list() {
    let node = selector_for("input", "someclass", &[]);
    assert_eq!(matched(&matcher(&["input, .someClass"]), &node), [1]);
}

#[test]
fn finds_selectorless_directives_by_name() {
    let matcher = SelectorlessMatcher::new([("Dir".to_string(), vec![1_usize, 2])]);
    assert_eq!(matcher.match_name("Dir"), [1, 2]);
    assert_eq!(matcher.match_name("dir"), NONE);
}
