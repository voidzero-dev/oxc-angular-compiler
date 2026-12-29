//! Compares the schema with Angular's `DomElementSchemaRegistry`, for all elements and all names
//! that any of them has. `tools/golden.cjs` wrote the golden file.

use oxc_angular_binder::changes::Changes;
use oxc_angular_binder::dom_element_schema::{DomElementSchemaRegistry, SchemaMetadata};
use oxc_angular_compiler::AngularVersion;
use serde::Deserialize;

use crate::support::golden;
use crate::upstream;

const CUSTOM_ELEMENTS: &[SchemaMetadata] = &[SchemaMetadata::CustomElements];
const NO_ERRORS: &[SchemaMetadata] = &[SchemaMetadata::NoErrors];

#[derive(Deserialize)]
struct Golden {
    /// `allKnownElementNames()`
    elements: Vec<String>,
    names: Vec<Name>,
    /// The names of the schemas that `Answer::has_element` and `Answer::has_property` are for.
    schemas: Vec<Vec<String>>,
    /// Lists of names, as indices into `names`.
    lists: Vec<Vec<usize>>,
    answers: Vec<Answer>,
}

/// The name of a property, an attribute or an event.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Name {
    #[serde(rename = "name")]
    text: String,
    /// `getMappedPropName(name)`, if it is another name.
    mapped: Option<String>,
    #[serde(default)]
    is_event: bool,
    /// The message of `validateProperty(name)`.
    property: Option<String>,
    /// The message of `validateAttribute(name)`.
    attribute: Option<String>,
}

/// What the registry answers for some tags. The numbers are positions in `Golden::lists`.
#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Answer {
    has_element: Vec<bool>,
    /// The names that `hasProperty` is true for.
    has_property: Vec<usize>,
    attributes: usize,
    events: usize,
    tags: Vec<String>,
}

/// The schema of the version that the golden file is from.
fn registry() -> DomElementSchemaRegistry {
    DomElementSchemaRegistry::new(Changes::of(AngularVersion::parse("22.3.0-next.4")))
}

fn read() -> Golden {
    golden::read(&upstream("dom_element_schema"))
}

#[test]
fn answers_like_upstream_for_every_element() {
    let golden = read();
    assert_eq!(registry().all_known_element_names(), golden.elements);

    let list = |index: usize| -> Vec<&str> {
        golden.lists[index].iter().map(|&name| golden.names[name].text.as_str()).collect()
    };
    let schemas = golden.schemas.iter().map(|names| {
        let schema = |name: &String| {
            let known = CUSTOM_ELEMENTS.iter().chain(NO_ERRORS);
            *known.into_iter().find(|schema| schema.name() == name).unwrap()
        };
        names.iter().map(schema).collect::<Vec<_>>()
    });
    let schemas: Vec<_> = schemas.collect();
    assert_eq!(schemas.len(), 4);

    let mut tags = 0;
    for answer in &golden.answers {
        let properties: Vec<_> = answer.has_property.iter().map(|&index| list(index)).collect();
        for tag in &answer.tags {
            tags += 1;
            for ((schemas, has_element), properties) in
                schemas.iter().zip(&answer.has_element).zip(&properties)
            {
                assert_eq!(registry().has_element(tag, schemas), *has_element, "{tag} {schemas:?}");
                let names = golden.names.iter().map(|name| name.text.as_str());
                let actual: Vec<_> =
                    names.filter(|name| registry().has_property(tag, name, schemas)).collect();
                assert_eq!(actual, *properties, "properties of {tag} with {schemas:?}");
            }
            let attributes = registry().all_known_attributes_of_element(tag);
            assert_eq!(attributes, list(answer.attributes), "attributes of {tag}");
            assert_eq!(registry().all_known_events_of_element(tag), list(answer.events), "{tag}");
        }
    }
    for element in &golden.elements {
        assert!(golden.answers.iter().any(|answer| answer.tags.contains(element)), "{element}");
    }
    assert!(tags > 5 * golden.elements.len());
}

#[test]
fn answers_like_upstream_for_every_name() {
    for expected in &read().names {
        let name = expected.text.as_str();
        let mapped = expected.mapped.as_deref().unwrap_or(name);
        assert_eq!(registry().get_mapped_prop_name(name), mapped);
        assert_eq!(registry().is_known_event_of_any_element(name), expected.is_event, "{name}");
        assert_eq!(registry().validate_property(name), expected.property);
        assert_eq!(registry().validate_attribute(name), expected.attribute);
    }
}

// Ported from `packages/compiler/test/schema/dom_element_schema_registry_spec.ts`.

#[test]
fn should_detect_elements() {
    // The second line is https://github.com/angular/angular/issues/11219
    for element in ["div", "b", "ng-container", "ng-content", "data", "menuitem", "summary", "time"]
    {
        assert!(registry().has_element(element, &[]), "{element}");
    }
    for element in ["my-cmp", "abc"] {
        assert!(!registry().has_element(element, &[]), "{element}");
    }
}

#[test]
fn should_detect_properties() {
    for (element, properties) in [
        ("div", &["id", "title", "inert", "popover"][..]),
        ("button", &["popoverTargetAction", "popoverTargetElement"]),
        ("input", &["popoverTargetAction", "popoverTargetElement", "disabled"]),
        ("h1", &["align"]),
        ("h2", &["align"]),
        ("h3", &["align"]),
        ("h4", &["align"]),
        ("h5", &["align"]),
        ("h6", &["align"]),
        ("textarea", &["disabled"]),
        // Elements missing from Chrome.
        ("data", &["value"]),
        ("menuitem", &["type", "default"]),
        ("time", &["dateTime"]),
        // Different kinds of types; video => media => [HTMLElement] => [Element]
        ("video", &["className", "id", "scrollLeft", "height", "autoplay", "classList"]),
        // Custom elements are unknown elements by default.
        ("custom-like", &["className", "style", "id"]),
        // A namespaced element, by the name that the parser gives it.
        (":svg:style", &["type"]),
        // Custom XML namespaces.
        (":xhtml:a", &["href"]),
        (":foo:div", &["id"]),
    ] {
        for property in properties {
            assert!(registry().has_property(element, property, &[]), "{element} {property}");
        }
    }
    for (element, property) in [
        ("h7", "align"),
        ("div", "unknown"),
        // from *; but events are not properties
        ("video", "click"),
        ("custom-like", "unknown"),
        ("ng-container", "id"),
        ("ng-content", "id"),
        ("ng-content", "select"),
    ] {
        assert!(!registry().has_property(element, property, &[]), "{element} {property}");
    }
}

#[test]
fn should_return_true_for_custom_like_elements_if_the_custom_elements_schema_was_used() {
    assert!(registry().has_property("custom-like", "unknown", CUSTOM_ELEMENTS));
    assert!(registry().has_element("custom-like", CUSTOM_ELEMENTS));
}

#[test]
fn should_return_true_for_all_elements_if_the_no_errors_schema_was_used() {
    assert!(registry().has_property("custom-like", "unknown", NO_ERRORS));
    assert!(registry().has_property("a", "unknown", NO_ERRORS));
    assert!(registry().has_element("custom-like", NO_ERRORS));
    assert!(registry().has_element("unknown", NO_ERRORS));
}

#[test]
fn should_re_map_property_names_that_are_specified_in_dom_facade() {
    assert_eq!(registry().get_mapped_prop_name("readonly"), "readOnly");
    assert_eq!(registry().get_mapped_prop_name("title"), "title");
    assert_eq!(registry().get_mapped_prop_name("exotic-unknown"), "exotic-unknown");
}

#[test]
fn should_return_an_error_message_when_asserting_event_properties_and_attributes() {
    assert_eq!(
        registry().validate_property("onClick").as_deref(),
        Some(
            "Binding to event property 'onClick' is disallowed for security reasons, please use \
             (Click)=...\nIf 'onClick' is a directive input, make sure the directive is imported \
             by the current module."
        )
    );
    assert_eq!(
        registry().validate_attribute("onAnything").as_deref(),
        Some(
            "Binding to event attribute 'onAnything' is disallowed for security reasons, please \
             use (Anything)=..."
        )
    );
    assert_eq!(registry().validate_property("title"), None);
    assert_eq!(registry().validate_property("exotic-unknown"), None);
}

#[test]
fn should_support_aria_property_if_attribute_is_also_supported() {
    let properties = registry().all_known_attributes_of_element("[Element]");
    let mut count = 0;
    for name in read().names {
        if let Some(property) = name.mapped.filter(|property| property.starts_with("aria")) {
            assert!(properties.contains(&property.as_str()), "{property}");
            count += 1;
        }
    }
    assert_eq!(count, 48);
}

/// What upstream answers for tags that are no names of the schema: `hasElement(tag, [])`, the same
/// with the custom elements schema, `hasProperty(tag, 'value', [])` and `hasProperty(tag, 'id', [])`.
#[test]
fn answers_like_upstream_for_odd_tag_names() {
    for (tag, element, custom_element, value, id) in [
        ("DIV", true, true, false, true),
        (":svg:SVG", true, true, false, true),
        (":SVG:circle", true, true, false, true),
        (":Foo:DIV", true, true, false, true),
        (":xhtml:input", true, true, true, true),
        (":math:MATH", true, true, false, true),
        (":foo:my-el", false, true, false, true),
        ("\u{130}NPUT", false, false, false, true),
        (":x:", false, false, false, true),
        (":", false, false, false, true),
        ("ng-Container", true, true, false, false),
        (":svg:ng-content", true, true, false, false),
        (":foo:ng-content", true, true, false, false),
        ("", false, false, false, true),
        ("-", false, true, false, true),
        ("a-B", false, true, false, true),
    ] {
        assert_eq!(registry().has_element(tag, &[]), element, "{tag}");
        assert_eq!(registry().has_element(tag, CUSTOM_ELEMENTS), custom_element, "{tag}");
        assert_eq!(registry().has_property(tag, "value", &[]), value, "{tag}");
        assert_eq!(registry().has_property(tag, "id", &[]), id, "{tag}");
        assert_eq!(registry().has_property(tag, "id", CUSTOM_ELEMENTS), id, "{tag}");
    }
}
