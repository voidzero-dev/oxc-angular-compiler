//! The metadata of a directive together with that of its base classes.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`, `src/ngtsc/metadata/src/inheritance.ts`.

use oxc_angular_binder::property_mapping::{Binding, ClassPropertyMapping, InputOrOutput};

use rustc_hash::FxHashSet;

use crate::ids::{ClassId, FileId};
use crate::record::{ClassRecord, DirectiveRecord, InheritedMembers, InputRecord, Name};
use crate::reference::Owner;
use crate::registry::{HostDirective, Registry, ResolvedBase};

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
pub fn flatten<'p>(registry: &Registry<'p>, class: ClassId) -> Option<FlatDirective<'p>> {
    let own = registry.own_directive(class)?;
    // The class and its base classes, with the reference that leads to each.
    let mut chain = vec![(class, own, Owner::None)];
    let mut files = vec![class.file];
    files.extend_from_slice(&registry.directive_lists(class).host_directive_files);
    let mut is_dynamic = false;
    loop {
        let (class, ..) = chain[chain.len() - 1];
        files.extend_from_slice(registry.base_class_files(class));
        let base = match registry.base_class(class) {
            ResolvedBase::None => break,
            // A class that extends itself is an error of TypeScript; upstream does not end.
            ResolvedBase::Class(base) if chain.iter().all(|(known, ..)| *known != base.class) => {
                // One whose host directives cannot be read is no directive.
                files.extend_from_slice(&registry.directive_lists(base.class).host_directive_files);
                registry.own_directive(base.class).map(|own| (base.class, own, base.owner))
            }
            ResolvedBase::Class(_) | ResolvedBase::Dynamic => None,
        };
        match base {
            Some(base) => chain.push(base),
            // Missing metadata for the base class means it's effectively dynamic.
            None => {
                is_dynamic = true;
                break;
            }
        }
    }
    files.sort_unstable();
    files.dedup();

    let has_base = !matches!(registry.base_class(class), ResolvedBase::None);
    let mut host_directives: Option<Vec<HostDirective<'p>>> = None;
    for &(class, _, owner) in chain.iter().rev() {
        let Some(own) = &registry.directive_lists(class).host_directives else { continue };
        if has_base && own.is_empty() {
            continue;
        }
        let own = own.iter().map(|host| HostDirective {
            directive: host.directive.known_through(if chain[0].0 == class {
                Owner::Parent
            } else {
                owner
            }),
            ..host.clone()
        });
        host_directives.get_or_insert_default().extend(own);
    }

    // The base classes first.
    let all = || chain.iter().rev().map(|(class, own, _)| (class.file, &own.members));
    let inputs = all().flat_map(|(file, members)| {
        members.inputs.iter().map(move |record| FlatInput {
            record,
            binding_property_name: &record.binding_property_name,
            file,
        })
    });
    let outputs = all().flat_map(|(_, members)| {
        members.outputs.iter().map(|output| Binding {
            class_property_name: &output.class_property_name,
            binding_property_name: &output.binding_property_name,
            is_signal: false,
        })
    });
    let union = |names: fn(&InheritedMembers) -> &[Name]| {
        let mut known = FxHashSet::default();
        let names = all().flat_map(|(_, members)| names(members)).map(Name::as_str);
        names.filter(|name| known.insert(*name)).collect()
    };
    Some(FlatDirective {
        class,
        record: registry.class(class),
        own,
        is_dynamic,
        inputs: ClassPropertyMapping::new(inputs),
        outputs: ClassPropertyMapping::new(outputs),
        is_structural: all().any(|(_, members)| members.is_structural),
        coerced_input_fields: union(|members| &members.coerced_input_fields),
        restricted_input_fields: union(|members| &members.restricted_input_fields),
        string_literal_input_fields: union(|members| &members.string_literal_input_fields),
        undeclared_input_fields: union(|members| &members.undeclared_input_fields),
        public_methods: union(|members| &members.public_methods),
        host_directives,
        files,
    })
}
