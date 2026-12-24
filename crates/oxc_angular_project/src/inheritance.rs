//! The metadata of a directive together with that of its base classes.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`, `src/ngtsc/metadata/src/inheritance.ts`.

use oxc_angular_binder::property_mapping::{Binding, ClassPropertyMapping, InputOrOutput};

use crate::ids::{ClassId, FileId};
use crate::record::{ClassRecord, DirectiveRecord, InputRecord};
use crate::registry::{HostDirective, Registry};

/// A directive with what it inherits (`flattenInheritedDirectiveMetadata`).
///
/// All names are borrowed from the records of the class and its base classes. A set of names is a
/// list without duplicates, in the order in which upstream adds them: the base classes first.
#[derive(Clone, Debug)]
pub struct FlatDirective<'p> {
    /// The class.
    pub class: ClassId,
    /// The class itself, for its type parameters.
    pub record: &'p ClassRecord,
    /// The metadata of the class itself, for what is not inherited.
    pub own: &'p DirectiveRecord,
    /// Whether some base class has no metadata or is not known (`baseClass: 'dynamic'`). The inputs
    /// may not be all of them.
    pub is_dynamic: bool,
    /// The inputs. A property of the class has the place of the first class that declares it.
    pub inputs: ClassPropertyMapping<FlatInput<'p>>,
    /// The outputs.
    pub outputs: ClassPropertyMapping<Binding<'p>>,
    /// Whether it or a base class injects a `TemplateRef`.
    pub is_structural: bool,
    /// See [`InheritedMembers`](crate::record::InheritedMembers) for this and what follows.
    pub coerced_input_fields: Vec<&'p str>,
    /// The inputs that are private, protected or readonly.
    pub restricted_input_fields: Vec<&'p str>,
    /// The inputs whose name is written as a string.
    pub string_literal_input_fields: Vec<&'p str>,
    /// The inputs that the class has no member for.
    pub undeclared_input_fields: Vec<&'p str>,
    /// The names of the public methods.
    pub public_methods: Vec<&'p str>,
    /// The host directives; `None` if neither it nor a base class has any. Those of a base class are
    /// [known through](crate::reference::Reference::known_through) the reference to it.
    pub host_directives: Option<Vec<HostDirective<'p>>>,
    /// The files that this was made from, sorted.
    pub files: Vec<FileId>,
}

/// An input, with the file that declares it.
#[derive(Clone, Copy, Debug)]
pub struct FlatInput<'p> {
    /// The input.
    pub record: &'p InputRecord,
    /// The name in templates. A host directive can have another one than its class.
    pub binding_property_name: &'p str,
    /// The file. The names in the type of the transform are names of it.
    pub file: FileId,
}

impl<'p> FlatInput<'p> {
    /// The names, as the binder has them.
    pub fn binding(&self) -> Binding<'p> {
        Binding {
            class_property_name: &self.record.class_property_name,
            binding_property_name: self.binding_property_name,
            is_signal: self.record.is_signal,
        }
    }
}

impl InputOrOutput for FlatInput<'_> {
    fn class_property_name(&self) -> &str {
        &self.record.class_property_name
    }

    fn binding_property_name(&self) -> &str {
        self.binding_property_name
    }

    fn is_signal(&self) -> bool {
        self.record.is_signal
    }
}

/// Merges the metadata of a directive with that of its base classes. `None` if the class is no
/// directive. The base class of each is [`Registry::base_class`].
///
/// Ask [`Registry::directive`] for it: that keeps the result.
///
/// Not ported yet: there is none.
pub fn flatten<'p>(_registry: &Registry<'p>, _class: ClassId) -> Option<FlatDirective<'p>> {
    None
}
