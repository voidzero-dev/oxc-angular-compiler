//! Ported from `@angular/compiler`, `src/property_mapping.ts`.

/// What a [`ClassPropertyMapping`] needs to know of an input or output.
pub trait InputOrOutput {
    /// The name of the JavaScript property on the class for this input or output.
    fn class_property_name(&self) -> &str;
    /// The property name used to bind this input or output in a template.
    fn binding_property_name(&self) -> &str;
    /// Whether the input or output is signal based.
    fn is_signal(&self) -> bool;
}

/// An input or output of a directive that has both a named class property, as well as a template
/// property name used for binding.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct Binding<'m> {
    /// The name of the JavaScript property on the class for this input or output.
    pub class_property_name: &'m str,
    /// The property name used to bind this input or output in a template.
    pub binding_property_name: &'m str,
    /// Whether the input or output is signal based.
    pub is_signal: bool,
}

impl InputOrOutput for Binding<'_> {
    fn class_property_name(&self) -> &str {
        self.class_property_name
    }

    fn binding_property_name(&self) -> &str {
        self.binding_property_name
    }

    fn is_signal(&self) -> bool {
        self.is_signal
    }
}

/// A mapping of component property and template binding property names, for example containing the
/// inputs of a particular directive or component.
///
/// A single component property has exactly one input/output annotation (and therefore one binding
/// property name) associated with it, but the same binding property name may be shared across many
/// component property names.
///
/// All iteration is in the order of upstream's `Map`s: a property that is set again keeps its
/// place and has the new value. A lookup is a scan, not a hash map: directives have few inputs and
/// outputs, and most names are compared by their length alone.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ClassPropertyMapping<T> {
    /// The bindings in the order of their class properties.
    bindings: Vec<T>,
    /// The index of the first binding of each binding property name.
    property_names: Vec<u32>,
}

impl<T> Default for ClassPropertyMapping<T> {
    fn default() -> Self {
        Self { bindings: Vec::new(), property_names: Vec::new() }
    }
}

impl<T: InputOrOutput> ClassPropertyMapping<T> {
    /// Construct a `ClassPropertyMapping` from inputs or outputs in the order of the class.
    pub fn new(bindings: impl IntoIterator<Item = T>) -> Self {
        let mut mapping = Self::default();
        for binding in bindings {
            let name = binding.class_property_name();
            match mapping.bindings.iter_mut().find(|known| known.class_property_name() == name) {
                Some(known) => *known = binding,
                None => mapping.bindings.push(binding),
            }
        }
        for (index, binding) in (0..).zip(&mapping.bindings) {
            let name = binding.binding_property_name();
            if !mapping.property_names().any(|known| known == name) {
                mapping.property_names.push(index);
            }
        }
        mapping
    }

    /// Merge two mappings into one, with class properties from `b` taking precedence over class
    /// properties from `a`.
    #[must_use]
    pub fn merge(a: &Self, b: &Self) -> Self
    where
        T: Clone,
    {
        Self::new(a.iter().chain(b).cloned())
    }

    /// The bindings in the order of their class properties.
    pub fn iter(&self) -> std::slice::Iter<'_, T> {
        self.bindings.iter()
    }

    /// Whether the mapping has no entries.
    pub fn is_empty(&self) -> bool {
        self.bindings.is_empty()
    }

    /// All class property names mapped in this mapping.
    pub fn class_property_names(&self) -> impl Iterator<Item = &str> {
        self.bindings.iter().map(T::class_property_name)
    }

    /// All binding property names mapped in this mapping, each once.
    pub fn property_names(&self) -> impl Iterator<Item = &str> {
        self.property_names
            .iter()
            .map(|&index| self.bindings[index as usize].binding_property_name())
    }

    /// Check whether a mapping for the given property name exists.
    pub fn has_binding_property_name(&self, property_name: &str) -> bool {
        self.property_names().any(|known| known == property_name)
    }

    /// Lookup all inputs or outputs that use this `property_name`. Where upstream returns `null`
    /// this returns none.
    pub fn get_by_binding_property_name(&self, property_name: &str) -> impl Iterator<Item = &T> {
        self.bindings.iter().filter(move |known| known.binding_property_name() == property_name)
    }

    /// Lookup the input or output associated with a `class_property_name`.
    pub fn get_by_class_property_name(&self, class_property_name: &str) -> Option<&T> {
        self.bindings.iter().find(|known| known.class_property_name() == class_property_name)
    }
}

impl<'a, T> IntoIterator for &'a ClassPropertyMapping<T> {
    type Item = &'a T;
    type IntoIter = std::slice::Iter<'a, T>;

    fn into_iter(self) -> Self::IntoIter {
        self.bindings.iter()
    }
}
