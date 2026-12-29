//! Checks the methods of the mapping that the binder does not use itself.

use oxc_angular_binder::property_mapping::{Binding, ClassPropertyMapping, InputOrOutput};

fn mapping<'m>(bindings: &[(&'m str, &'m str)]) -> ClassPropertyMapping<Binding<'m>> {
    ClassPropertyMapping::new(bindings.iter().map(
        |&(class_property_name, binding_property_name)| Binding {
            class_property_name,
            binding_property_name,
            is_signal: false,
        },
    ))
}

#[test]
fn merges_like_upstream() {
    let merged = ClassPropertyMapping::merge(
        &mapping(&[("a", "x"), ("b", "y"), ("c", "x")]),
        &mapping(&[("d", "y"), ("a", "z")]),
    );
    assert_eq!(merged, mapping(&[("a", "z"), ("b", "y"), ("c", "x"), ("d", "y")]));
    assert_eq!(merged.class_property_names().collect::<Vec<_>>(), ["a", "b", "c", "d"]);
    assert_eq!(merged.property_names().collect::<Vec<_>>(), ["z", "y", "x"]);

    let of_y = merged.get_by_binding_property_name("y").map(Binding::class_property_name);
    assert_eq!(of_y.collect::<Vec<_>>(), ["b", "d"]);
    assert_eq!(merged.get_by_binding_property_name("q").count(), 0);
    let a = merged.get_by_class_property_name("a").unwrap();
    assert_eq!((a.binding_property_name(), a.is_signal()), ("z", false));
    assert!(merged.get_by_class_property_name("x").is_none());
    assert!(!merged.is_empty() && mapping(&[]).is_empty());
}
