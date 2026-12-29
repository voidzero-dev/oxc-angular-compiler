//! Classes and constants that are computed with values of other files.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`, `src/ngtsc/partial_evaluator/src/interpreter.ts`,
//! where one evaluator goes through all files. Here the decorators of the class are read again, and
//! the [`Evaluator`] gives the values of the other files. Few classes need that: the lists of
//! classes, which most values of other files are in, are evaluated by who asks for them.
//!
//! What is looked up is always a record that is made from one file. A class is never completed for
//! another one, so two files can depend on each other.

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;

use oxc_allocator::Allocator;
use oxc_angular_binder::offsets::SourceRange;
use oxc_angular_compiler::component::metadata_reader::{
    ForeignKind, ForeignRef, OtherFiles, StaticValue, TransformFunction, core_enum_member,
};

use super::again::in_file;
use super::decorators::{MetadataReader, Others};
use super::explain::VALUE_HAS_WRONG_TYPE;
use super::injection::missing_token;
use super::names::{CORE, unknown_qualifier, unknown_root};
use super::transforms::{has_wrong_transform, transform_function, transform_functions};
use super::values::{ForwardRefs, Interpreter};
use crate::evaluator::{
    ANONYMOUS, DeclarationReference, EnumMember, Evaluator, FunctionValue, Resolved,
};
use crate::ids::{ClassId, FileId};
use crate::operators::Entries;
use crate::project::{Project, SymbolKind};
use crate::record::{
    ClassError, ClassRecord, Declaration, DeclarationKind, DirectiveRecord, EnumValue, Expression,
    Foreign, ForeignFile, FunctionExpression, InputTransform, Local, Name, Place, Referenced, Root,
    SymbolRef, TemplateRecord, Text, TransformParameter, Value, WrongValue,
};
use crate::reference::{Owner, Reference};

/// Reads a class again whose metadata is computed with values of other files.
///
/// `None` if that is what its file has.
pub fn complete_class(project: &Project, class: ClassId) -> Option<ClassRecord> {
    let incomplete = project.incomplete_class(class);
    let directive = incomplete.directive.as_deref();
    // The reader finds the error, and what comes before it.
    let has_errors = || {
        directive.is_some_and(|directive| {
            has_wrong_transform(project, class.file, directive)
                || has_wrong_predicate(project, class.file, directive)
        })
    };
    let needs_values = incomplete.is_pending || has_errors();
    let mut record = needs_values.then(|| read_again(project, class));
    if let Some(directive) = &record.as_ref().unwrap_or(incomplete).directive {
        let functions = transform_functions(project, class.file, directive);
        if !functions.is_empty() {
            let record = record.get_or_insert_with(|| incomplete.clone());
            let inputs = record.directive.as_mut().map(|directive| &mut directive.members.inputs);
            let inputs = inputs.into_iter().flatten().filter_map(|it| it.transform.as_deref_mut());
            for (transform, function) in inputs.zip(functions) {
                if let (InputTransform::Function(transform), Some(symbol)) = (transform, function) {
                    transform.symbol = symbol;
                }
            }
        }
    }
    let known = record.as_ref().unwrap_or(incomplete);
    // What a directive injects comes after its other metadata, and what only a component has last.
    let missing = missing_token(project, class, &known.name, &known.injected);
    let Some(error) = missing else {
        let Some(error) = missing_core_enum(project, class.file, known) else { return record };
        let mut record = record.unwrap_or_else(|| incomplete.clone());
        record.is_injectable = record.injectable.as_ref().is_some_and(|it| it.is_registered);
        record.directive = None;
        record.errors = Local(Box::new([error]));
        return Some(record);
    };
    let mut record = record.unwrap_or_else(|| incomplete.clone());
    // The handler that stops at it forgets what it has found before.
    let stops = record.stops_at_missing_token();
    let is_strict = project.options().strict_injection_parameters;
    if let Some(injectable) = &mut record.injectable
        && injectable.needs_constructor
        && is_strict
    {
        injectable.is_registered = false;
        injectable.needs_constructor = false;
        injectable.errors = Local(Box::new([error.clone()]));
        record.is_injectable = record.directive.is_some() && !stops;
    } else if stops {
        record.is_injectable = record.injectable.as_ref().is_some_and(|it| it.is_registered);
    }
    record.has_invalid_constructor = is_strict && (record.is_injectable || record.is_compiled);
    if stops {
        record.directive = None;
        record.pipe = None;
        record.ng_module = None;
        record.errors = Local(Box::new([error]));
    }
    Some(record)
}

/// Whether a query looks for a value of another file that it can't look for
/// (`extractDecoratorQueryMetadata`).
fn has_wrong_predicate(project: &Project, file: FileId, directive: &DirectiveRecord) -> bool {
    directive.open_predicates.0.iter().any(|predicate| {
        match Evaluator::strict(project).evaluate(file, predicate, Owner::None) {
            Resolved::String(_)
            | Resolved::Class(_)
            | Resolved::Declaration(_)
            | Resolved::Function(_)
            | Resolved::Dynamic(_) => false,
            Resolved::List(selectors) => {
                !selectors.iter().all(|selector| matches!(selector, Resolved::String(_)))
            }
            _ => true,
        }
    })
}

/// Whether a file imports `@angular/core`, and that is not there. Then nothing of it has a value.
pub fn lacks_core(project: &Project, file: FileId) -> bool {
    let modules = project.record(file).map_or(&[][..], |record| &record.modules);
    let core = (0..).zip(modules).find(|(_, module)| *module == CORE);
    core.is_some_and(|(core, _)| project.module(file, core).is_none())
}

/// The error of a component with an enum of `@angular/core`, if that is not there
/// (`resolveEnumValue`).
fn missing_core_enum(project: &Project, file: FileId, record: &ClassRecord) -> Option<ClassError> {
    let component = record.directive.as_ref()?.component.as_ref()?;
    let (name, place) = component.core_enum.0?;
    if !lacks_core(project, file) {
        return None;
    }
    let of = if name == "encapsulation" { "ViewEncapsulation" } else { "ChangeDetectionStrategy" };
    let message = format!(
        "{name} must be a member of {of} enum from @angular/core\n  Value could not be determined \
         statically."
    );
    Some(ClassError {
        code: VALUE_HAS_WRONG_TYPE,
        is_warning: false,
        file: None,
        place,
        message: message.into(),
        related: Box::default(),
        value: Some(Box::new(WrongValue {
            expression: place,
            path: Box::default(),
            is_at_value: false,
        })),
    })
}

/// Reads a class with the values of the other files.
fn read_again(project: &Project, class: ClassId) -> ClassRecord {
    let incomplete = project.incomplete_class(class);
    let mut record = ClassRecord {
        directive: None,
        pipe: None,
        ng_module: None,
        is_pending: false,
        errors: Local::default(),
        ..incomplete.clone()
    };
    in_file(project, class.file, |names| {
        // The host can have a newer text than the record.
        let node = names.classes.get(class.index as usize);
        if node.is_none_or(|node| node.class.id.as_ref().is_none_or(|id| id.name != *record.name)) {
            return;
        }
        let close = |expression: &Expression| {
            let value =
                Evaluator::strict(project).evaluate(class.file, &expression.value, Owner::None);
            to_value(project, class.file, expression.place, value)
        };
        let files = Rc::new(ProjectFiles {
            project,
            file: class.file,
            owners: RefCell::default(),
            nested: RefCell::default(),
        });
        let template = |url: &str| read_template_of(project, class.file, url);
        let specifier = |owner| match project.owner(Some(owner)) {
            Owner::Module { specifier, .. } => Some(Name::from(specifier)),
            _ => None,
        };
        let others = Others { close: &close, specifier: &specifier, files, template: &template };
        let values = Interpreter::new(names, project.options().angular_version);
        MetadataReader::new(&values, project.options(), &Allocator::default(), Some(others))
            .read(class.index, &mut record);
    });
    record
}

/// The template in a file of its own.
fn read_template_of(project: &Project, file: FileId, url: &str) -> Option<TemplateRecord> {
    project.template(project.file(&project.resource(file, url))).cloned()
}

/// A value of the project as one that a file has. What has no place in the expression gets that of
/// the whole.
fn to_value(project: &Project, file: FileId, expression: Place, value: Resolved<'_>) -> Value {
    let part = |value| to_value(project, file, expression, value);
    let reference = |symbol, place: Option<(FileId, _)>, is_forward| {
        let place = place.filter(|(known, _)| *known == file);
        let place = place.map_or(expression, |(_, place)| Local(place));
        Value::Reference(Box::new(Referenced { symbol, place, named_by: None, is_forward }))
    };
    match value {
        Resolved::Null => Value::Null,
        Resolved::Undefined => Value::Undefined,
        Resolved::Boolean(value) => Value::Boolean(value),
        Resolved::Number(value) => Value::Number(value),
        Resolved::String(value) => Value::String(Text::from(value)),
        Resolved::List(values) => Value::Array(values.into_iter().map(part).collect()),
        Resolved::Object(entries) => {
            Value::Object(entries.into_iter().map(|(name, value)| (name, part(value))).collect())
        }
        Resolved::EnumMember(member) => {
            let EnumMember { of, name, value, .. } = *member;
            Value::EnumMember(Box::new(EnumValue { of, name, value: part(value) }))
        }
        Resolved::Class(class) => {
            let ClassId { file: declaring, index } = class.class;
            let root = if declaring == file {
                Root::Class(index)
            } else {
                let name = project.incomplete_class(class.class).name.clone();
                Root::Foreign(Box::new(Foreign {
                    origin: foreign_file(project, declaring, class.owner),
                    declaration: Declaration { name, kind: DeclarationKind::Class(index) },
                    is_named: class
                        .identifiers
                        .iter()
                        .chain(&class.members)
                        .any(|(known, _)| *known == file),
                }))
            };
            reference(SymbolRef::new(root), class.place, class.is_synthetic)
        }
        Resolved::Declaration(found) => {
            reference(symbol_of(project, file, &found), found.place, found.is_synthetic)
        }
        Resolved::Function(function) => {
            let mut expression = function.expression;
            if expression.origin.is_none() && function.file != file {
                expression.origin = Some(foreign_file(project, function.file, function.owner));
            }
            Value::Function(Box::new(expression))
        }
        Resolved::Circular => Value::Circular,
        // No field has a use for them.
        Resolved::Module { .. }
        | Resolved::KnownFunction(..)
        | Resolved::ModuleWithProviders(..)
        | Resolved::Dynamic(_) => Value::Dynamic(expression),
    }
}

/// What a file calls something with a declaration.
pub(super) fn symbol_of(
    project: &Project,
    file: FileId,
    found: &DeclarationReference<'_>,
) -> SymbolRef {
    let name = found.name.clone();
    if found.is_global {
        return SymbolRef::new(Root::Global(name));
    }
    if found.file == file {
        return match found.class {
            Some(class) => SymbolRef { root: Root::Class(class), path: [name].into() },
            None => SymbolRef::new(Root::Declaration(name)),
        };
    }
    let origin = foreign_file(project, found.file, found.owner);
    let is_named = found.named_in.contains(&file);
    let foreign = match found.function {
        Some(function) => Foreign::function(origin, name, function.transform.clone(), is_named),
        None => {
            let declaration = Declaration { name, kind: DeclarationKind::Type };
            Foreign { origin, declaration, is_named }
        }
    };
    SymbolRef::new(Root::Foreign(Box::new(foreign)))
}

fn foreign_file(project: &Project, file: FileId, owner: Owner<'_>) -> ForeignFile {
    ForeignFile { file, owner: project.owning_module(owner) }
}

/// What the [path](ForeignRef::path) of something in a namespace starts with, which is no name.
const NESTED: &str = "";

/// The other files for the readers of the compiler.
struct ProjectFiles<'p> {
    project: &'p Project,
    /// The file that is read.
    file: FileId,
    /// The modules by which the compiler was told that something is known. It only knows their
    /// specifiers.
    owners: RefCell<Vec<Owner<'p>>>,
    /// The classes and functions of namespaces that the compiler was told of. Their file has none by
    /// their names.
    nested: RefCell<Vec<Resolved<'p>>>,
}

impl OtherFiles for ProjectFiles<'_> {
    fn export(&self, module: &str, name: &str) -> Option<StaticValue> {
        let (file, owner) = self.target(module)?;
        let value = self.evaluator().evaluate_export(file, name, owner)?;
        Some(self.to_static(&value))
    }

    fn import(&self, module: &str, name: &str) -> Option<StaticValue> {
        let (file, owner) = self.target(module)?;
        if !self.project.is_all_of(file, name) {
            return self.export(module, name);
        }
        let value = self.evaluator().evaluate_module(file, owner)?;
        Some(self.to_static(&value))
    }

    fn own_file(&self) -> &str {
        self.project.key(self.file)
    }

    fn lacks(&self, module: &str, name: &str) -> bool {
        self.target(module).is_some_and(|(file, _)| {
            self.project.record(file).is_some() && self.project.export(file, name).is_none()
        })
    }

    fn exports(&self, module: &ForeignRef) -> Option<Vec<(String, Option<StaticValue>)>> {
        let Some(Resolved::Module { file, owner }) = self.resolve(module) else { return None };
        self.project.record(file)?;
        let exports = self.evaluator().evaluate_exports(file, owner).into_iter();
        let exports = exports.map(|(name, value)| match self.to_static(&value) {
            StaticValue::Dynamic => (name.to_string(), None),
            value => (name.to_string(), Some(value)),
        });
        Some(exports.collect())
    }

    fn namespace(&self, module: &str) -> Option<StaticValue> {
        let Some((file, owner)) = self.target(module) else { return Some(StaticValue::Dynamic) };
        match self.evaluator().evaluate_module(file, owner) {
            Some(Resolved::Module { .. }) => None,
            Some(value) => Some(self.to_static(&value)),
            None => Some(StaticValue::Dynamic),
        }
    }

    fn entity(&self, name: &str, path: &[&str]) -> Option<StaticValue> {
        let mut imports = self.project.record(self.file)?.imports.iter();
        let root = match imports.position(|it| it.local == name) {
            Some(import) => Root::Import(import.try_into().ok()?),
            None => unknown_qualifier(name),
        };
        let path = path.iter().map(|&name| Name::from(name)).collect();
        let symbol = SymbolRef::new(Root::Alias(Box::new(SymbolRef { root, path })));
        let value = self.evaluator().evaluate_symbol(self.file, &symbol);
        Some(self.to_static(&value))
    }

    fn global(&self, name: &str) -> Option<StaticValue> {
        let symbol = SymbolRef::new(unknown_root(name));
        Some(self.to_static(&self.evaluator().evaluate_symbol(self.file, &symbol)))
    }

    fn module(&self, module: &str) -> Option<ForeignRef> {
        let (file, owner) = self.target(module)?;
        Some(self.foreign(file, Vec::new(), owner))
    }

    fn member(&self, target: &ForeignRef, name: &str) -> Option<StaticValue> {
        let object = self.resolve(target)?;
        let value = self.evaluator().evaluate_member(self.file, object, name);
        Some(self.to_static(&value))
    }

    fn call(&self, function: &ForeignRef, arguments: &[StaticValue]) -> Option<StaticValue> {
        let Some(Resolved::Declaration(function)) = self.resolve(function) else {
            return Some(StaticValue::Dynamic);
        };
        let arguments = arguments.iter().map(|argument| self.from_static(argument));
        let arguments = arguments.collect::<Vec<_>>();
        let value = self.evaluator().evaluate_call(self.file, &function, &arguments);
        Some(self.to_static(&value))
    }

    fn transform(&self, target: &ForeignRef) -> TransformFunction {
        match self.resolve(target) {
            Some(Resolved::Declaration(found)) if let Some(function) = found.function => {
                transform_function(self.project, self.file, found.file, &function.transform)
            }
            _ => TransformFunction::No,
        }
    }

    fn is_namespace(&self, name: &str) -> bool {
        self.project.imports_namespace(self.file, name)
    }

    fn is_exported(&self, module: &str, name: &str, for_namespace: bool) -> bool {
        self.project.is_known_in_module(self.file, module, name, for_namespace)
    }

    fn kind(&self, target: &ForeignRef) -> Option<ForeignKind> {
        Some(match self.resolve(target)? {
            Resolved::Class(_) => ForeignKind::Class,
            Resolved::Declaration(found) if found.is_variable => ForeignKind::Variable,
            _ => ForeignKind::Other,
        })
    }
}

impl<'p> ProjectFiles<'p> {
    /// An evaluator for the compiler, which knows itself where a `forwardRef` has a value.
    fn evaluator(&self) -> Evaluator<'p> {
        let mut evaluator = Evaluator::new(self.project);
        evaluator.forward_refs = ForwardRefs::Kept;
        evaluator
    }

    /// The file that a specifier of the file leads to, and how it is known then.
    fn target(&self, module: &str) -> Option<(FileId, Owner<'p>)> {
        let modules = &self.project.record(self.file)?.modules;
        let (index, specifier) = (0..).zip(modules).find(|(_, known)| *known == module)?;
        let owner = if module.starts_with('.') {
            Owner::None
        } else {
            Owner::Module { specifier, from: self.file }
        };
        Some((self.project.module(self.file, index)?, owner))
    }

    fn foreign(&self, file: FileId, path: Vec<String>, owner: Owner<'p>) -> ForeignRef {
        let specifier = match owner {
            Owner::Module { specifier, .. } => {
                let mut owners = self.owners.borrow_mut();
                if !owners.contains(&owner) {
                    owners.push(owner);
                }
                Some(specifier.to_owned())
            }
            _ => None,
        };
        let is_named = file == self.file;
        let file = self.project.key(file).to_owned();
        ForeignRef { file, path, owner: specifier, is_named, argument: None }
    }

    /// What a reference of the compiler is to.
    fn resolve(&self, reference: &ForeignRef) -> Option<Resolved<'p>> {
        let file = self.project.file(&reference.file);
        let owners = self.owners.borrow();
        let mut owners = owners.iter().copied();
        let owner = owners.find(|owner| {
            matches!(owner, Owner::Module { specifier, .. }
                if reference.owner.as_deref() == Some(*specifier))
        });
        let owner = owner.unwrap_or(Owner::None);
        let mut evaluator = self.evaluator();
        let (value, path) = match &reference.path[..] {
            [] => return Some(Resolved::Module { file, owner }),
            [name] if name == ANONYMOUS => return evaluator.evaluate_module(file, owner),
            [start, index, _, path @ ..] if start == NESTED => {
                (self.nested.borrow().get(index.parse::<usize>().ok()?)?.clone(), path)
            }
            [name, path @ ..] => (evaluator.evaluate_declaration(file, name, owner)?, path),
        };
        let value = path
            .iter()
            .fold(value, |value, name| evaluator.evaluate_member(self.file, value, name));
        Some(value)
    }

    /// The path of a class for the compiler.
    fn class_path(&self, class: ClassId, value: &Resolved<'p>) -> Vec<String> {
        let record = self.project.incomplete_class(class);
        let name = record.name.to_string();
        if record.is_top_level { vec![name] } else { self.nested_path(value, name) }
    }

    /// Whether something is a function that its file does not have at the top level.
    fn is_nested(&self, found: &DeclarationReference<'p>) -> bool {
        found.function.is_some_and(|function| {
            let declared = self.project.declared(found.file, &found.name);
            !matches!(declared, Some(SymbolKind::Declaration(Declaration {
                kind: DeclarationKind::Function(known),
                ..
            })) if std::ptr::eq(&raw const **known, function))
        })
    }

    /// The path of something in a namespace: its place in the list, and its name for errors.
    fn nested_path(&self, value: &Resolved<'p>, name: String) -> Vec<String> {
        let is_same = |known: &Resolved<'p>| match (known, value) {
            (Resolved::Class(known), Resolved::Class(class)) => {
                known.class == class.class && known.owner == class.owner
            }
            (Resolved::Declaration(known), Resolved::Declaration(found)) => {
                known.owner == found.owner
                    && known.function.map(std::ptr::from_ref)
                        == found.function.map(std::ptr::from_ref)
            }
            _ => false,
        };
        let mut nested = self.nested.borrow_mut();
        let index = nested.iter().position(is_same).unwrap_or_else(|| {
            nested.push(value.clone());
            nested.len() - 1
        });
        vec![NESTED.to_owned(), index.to_string(), name]
    }

    /// A value as the compiler has it.
    fn to_static(&self, value: &Resolved<'p>) -> StaticValue {
        let reference = |file, path, owner, is_forward, named_in: &[FileId]| {
            let mut reference = self.foreign(file, path, owner);
            reference.is_named |= named_in.contains(&self.file);
            if is_forward {
                StaticValue::Forward(Arc::new(reference))
            } else {
                StaticValue::Reference(Arc::new(reference))
            }
        };
        match value {
            Resolved::Null => StaticValue::Null,
            Resolved::Undefined => StaticValue::Undefined,
            Resolved::Boolean(value) => StaticValue::Bool(*value),
            Resolved::Number(value) => StaticValue::Number(*value),
            Resolved::String(value) => StaticValue::String(value.to_string()),
            Resolved::List(values) => {
                StaticValue::Array(values.iter().map(|value| self.to_static(value)).collect())
            }
            Resolved::Object(entries) => {
                let entries = entries.iter();
                let entries =
                    entries.map(|(name, value)| (name.to_string(), self.to_static(value)));
                StaticValue::Object(entries.collect())
            }
            Resolved::EnumMember(member) => {
                let is_core = matches!(member.owner, Owner::Module { specifier: CORE, .. });
                StaticValue::Enum {
                    name: member.of.to_string(),
                    value: Box::new(self.to_static(&member.value)),
                    core_member: is_core
                        .then(|| core_enum_member(&member.of, &member.name))
                        .flatten(),
                }
            }
            Resolved::Module { file, owner } => reference(*file, Vec::new(), *owner, false, &[]),
            Resolved::Class(class) => {
                let path = self.class_path(class.class, value);
                reference(class.class.file, path, class.owner, class.is_synthetic, &[])
            }
            Resolved::Declaration(found) if found.is_global => {
                StaticValue::Global(found.name.to_string())
            }
            Resolved::Declaration(found) => {
                let name = found.name.to_string();
                let path = if let Some(index) = found.class {
                    let class = ClassId { file: found.file, index };
                    let of_class = Resolved::Class(Reference::to(class));
                    self.class_path(class, &of_class).into_iter().chain([name]).collect()
                } else if self.is_nested(found) {
                    self.nested_path(value, name)
                } else {
                    vec![name]
                };
                reference(found.file, path, found.owner, found.is_synthetic, &found.named_in)
            }
            Resolved::Function(function) => {
                let FunctionValue { expression, file, .. } = &**function;
                let file = expression.origin.map_or(*file, |origin| origin.file);
                let parameter = &expression.transform;
                let function = transform_function(self.project, self.file, file, parameter);
                StaticValue::Function(Some(function))
            }
            Resolved::KnownFunction(..)
            | Resolved::ModuleWithProviders(..)
            | Resolved::Dynamic(_) => StaticValue::Dynamic,
            Resolved::Circular => StaticValue::Circular,
        }
    }

    /// A value that the compiler has evaluated in the file, for a function of another one.
    fn from_static(&self, value: &StaticValue) -> Resolved<'p> {
        match value {
            StaticValue::Null => Resolved::Null,
            StaticValue::Undefined => Resolved::Undefined,
            StaticValue::Bool(value) => Resolved::Boolean(*value),
            StaticValue::Number(value) => Resolved::Number(*value),
            StaticValue::String(value) => Resolved::String(Name::from(value.as_str())),
            StaticValue::Array(values) => {
                Resolved::List(values.iter().map(|value| self.from_static(value)).collect())
            }
            StaticValue::Object(entries) => {
                let mut known = Entries::default();
                for (name, value) in entries {
                    known.set(Name::from(name.as_str()), self.from_static(value));
                }
                Resolved::Object(known.finish())
            }
            StaticValue::Enum { name, value, core_member } => {
                Resolved::EnumMember(Box::new(EnumMember {
                    of: Name::from(name.as_str()),
                    owner: core_member.map_or(Owner::None, |_| self.core()),
                    name: Name::from(core_member.unwrap_or_default()),
                    value: self.from_static(value),
                }))
            }
            StaticValue::Reference(reference) => self.named(reference),
            StaticValue::Forward(reference) => {
                let mut value = self.named(reference);
                match &mut value {
                    Resolved::Class(Reference { is_synthetic, .. }) => *is_synthetic = true,
                    Resolved::Declaration(found) => found.is_synthetic = true,
                    _ => {}
                }
                value
            }
            StaticValue::Global(name) => self.evaluator().evaluate_symbol(
                self.file,
                &SymbolRef::new(Root::Global(Name::from(name.as_str()))),
            ),
            StaticValue::Function(function) => Resolved::Function(Box::new(FunctionValue {
                expression: FunctionExpression {
                    place: Local(SourceRange { start: 0, end: 0 }),
                    // It is one of the file itself, whose types are no error for the file.
                    transform: match function {
                        Some(TransformFunction::Generic) => TransformParameter::Generic,
                        Some(TransformFunction::Overloaded) => TransformParameter::Overloaded,
                        Some(TransformFunction::UntypedParameter) => TransformParameter::Untyped,
                        Some(TransformFunction::SpreadParameter) => TransformParameter::Rest,
                        _ => TransformParameter::None,
                    },
                    origin: None,
                },
                file: self.file,
                owner: Owner::None,
            })),
            // The compiler gives none that needs itself.
            StaticValue::Dynamic
            | StaticValue::Unknown { .. }
            | StaticValue::TypedModule(_)
            | StaticValue::Circular => Resolved::Dynamic(None),
        }
    }

    /// What a reference is to that the file gives to a function of another one.
    fn named(&self, reference: &ForeignRef) -> Resolved<'p> {
        let mut value = self.resolve(reference).unwrap_or(Resolved::Dynamic(None));
        if let Resolved::Declaration(found) = &mut value
            && reference.is_named
        {
            found.named_in.push(self.file);
        }
        value
    }

    /// The module of an enum that the compiler knows by itself.
    fn core(&self) -> Owner<'p> {
        let owners = self.owners.borrow();
        let is_core = |owner: &&Owner<'p>| matches!(owner, Owner::Module { specifier: CORE, .. });
        owners
            .iter()
            .find(is_core)
            .copied()
            .unwrap_or(Owner::Module { specifier: CORE, from: self.file })
    }
}
