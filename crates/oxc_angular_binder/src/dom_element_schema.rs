//! Ported from `@angular/compiler`, `src/schema/dom_element_schema_registry.ts` and
//! `SchemaMetadata` of `src/core.ts`.
//!
//! Not part of the port: `securityContext`, which `oxc_angular_compiler::schema` has.
//! `normalizeAnimationStyleProperty` and `normalizeAnimationStyleValue`, which nothing calls.

/// A schema of `@Component.schemas` or `@NgModule.schemas`. There are only these two.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum SchemaMetadata {
    /// `CUSTOM_ELEMENTS_SCHEMA`: any element with a `-` in its name may have any property.
    CustomElements,
    /// `NO_ERRORS_SCHEMA`: anything goes.
    NoErrors,
}

impl SchemaMetadata {
    /// The name in upstream's object.
    pub fn name(self) -> &'static str {
        match self {
            Self::CustomElements => "custom-elements",
            Self::NoErrors => "no-errors-schema",
        }
    }
}

/// The elements, properties and events of the DOM.
///
/// All methods take the names as the template has them and do upstream's normalization. The table
/// should be a `static` that is built once, or at compile time: it is the same for every program,
/// so there is no instance to pass around.
#[derive(Clone, Copy, Debug, Default)]
pub struct DomElementSchemaRegistry;

#[expect(clippy::todo, unused_variables, reason = "not ported yet")]
impl DomElementSchemaRegistry {
    /// Whether an element of a tag name has a property.
    pub fn has_property(self, tag_name: &str, prop_name: &str, schemas: &[SchemaMetadata]) -> bool {
        todo!("port hasProperty")
    }

    /// Whether there is an element of a tag name.
    pub fn has_element(self, tag_name: &str, schemas: &[SchemaMetadata]) -> bool {
        todo!("port hasElement")
    }

    /// The property that an attribute name such as `class` or `for` stands for. A name without one
    /// is returned as it is.
    pub fn get_mapped_prop_name(self, prop_name: &str) -> &str {
        todo!("port getMappedPropName")
    }

    /// Why a property may not be bound: the message for `on*` properties.
    pub fn validate_property(self, name: &str) -> Option<String> {
        todo!("port validateProperty")
    }

    /// Why an attribute may not be bound: the message for `on*` attributes.
    pub fn validate_attribute(self, name: &str) -> Option<String> {
        todo!("port validateAttribute")
    }

    /// The names of all elements, in the order of the schema.
    pub fn all_known_element_names(self) -> Vec<&'static str> {
        todo!("port allKnownElementNames")
    }

    /// The attributes of an element, in the order of the schema.
    pub fn all_known_attributes_of_element(self, tag_name: &str) -> Vec<&'static str> {
        todo!("port allKnownAttributesOfElement")
    }

    /// The events of an element, in the order of the schema.
    pub fn all_known_events_of_element(self, tag_name: &str) -> Vec<&'static str> {
        todo!("port allKnownEventsOfElement")
    }

    /// Whether any element has an event of the name, ignoring case.
    pub fn is_known_event_of_any_element(self, event_name: &str) -> bool {
        todo!("port isKnownEventOfAnyElement")
    }
}
