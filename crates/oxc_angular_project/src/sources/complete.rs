//! Classes and constants that are computed with values of other files.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`, `src/ngtsc/partial_evaluator/src/interpreter.ts`,
//! where one evaluator goes through all files. Here the file is read again, with an evaluator that
//! looks imported names up in the project: few classes need that.
//!
//! What is looked up is always a record that is made from one file. A class is never completed for
//! another one, so two files can depend on each other.

use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::sync::Arc;

use oxc_allocator::Allocator;
use oxc_angular_compiler::component::metadata_reader::{ForeignRef, OtherFiles, StaticValue};

use super::decorators::{MetadataReader, Others};
use super::explain::{
    Explained, Node, Resolver, VALUE_HAS_WRONG_TYPE, explain, place_in_parameter, place_of_type,
};
use super::injection::missing_token;
use super::names::{CORE, Names, ScopeId};
use super::values::{Interpreter, OtherValues, has_open, is_dynamic, is_open, is_pending};
use crate::diagnostics::Diagnostic;
use crate::ids::{ClassId, FileId};
use crate::parsed::ParsedFile;
use crate::project::{ExportedSymbol, Project, SymbolKind};
use crate::record::{
    ClassError, ClassRecord, DeclarationKind, InputTransform, Local, Name, Place, Referenced,
    RelatedError, Root, StaticMember, SymbolRef, TemplateRecord, TransformParameter, TypeText,
    Value,
};
use crate::reference::Owner;

/// How many values are looked up for one, and how deep. Two constants can need each other.
const MAX_STEPS: u32 = 1 << 16;
const MAX_DEPTH: u32 = 32;

// A code of upstream's `ErrorCode`.
const IMPORT_GENERATION_FAILURE: u32 = 3004;

/// Reads a class again whose metadata is computed with values of other files.
///
/// `None` if that is what its file has.
pub fn complete_class(project: &Project, class: ClassId) -> Option<ClassRecord> {
    let incomplete = project.incomplete_class(class);
    let record = incomplete.is_pending.then(|| read_again(project, class));
    let known = record.as_ref().unwrap_or(incomplete);
    // The metadata of a directive comes first, then what it injects, then what only a component has.
    let transform_error = transform_error(project, class, known);
    let missing_token = || missing_token(project, class, &known.name, &known.injected);
    let missing = if transform_error.is_none() { missing_token() } else { None };
    let Some(error) = missing else {
        let error = transform_error.or_else(|| missing_core_enum(project, class.file, known));
        let Some(error) = error else { return record };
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
    record.has_invalid_constructor = is_strict && record.is_injectable;
    if stops {
        record.directive = None;
        record.pipe = None;
        record.ng_module = None;
        record.errors = Local(Box::new([error]));
    }
    Some(record)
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
    })
}

const UNREFERENCED_TRANSFORM: &str = "Input transform function could not be referenced";

/// Whether an error is that of a function of another file for which a file has no name. What the
/// reader of the file cannot know is where that function is.
pub(super) fn is_unreferenced_transform(error: &ClassError) -> bool {
    error.code == VALUE_HAS_WRONG_TYPE && error.message.starts_with(UNREFERENCED_TRANSFORM)
}

/// The value of a transform, or the error if that needs itself. Its place can be that of the
/// argument of the `@Input`, or of the `inputs` of the class.
fn transform_value(
    project: &Project,
    class: ClassId,
    place: Place,
    position: Option<u32>,
) -> Option<Result<Explained, ClassError>> {
    let mut value = match explain(project, class, place, Resolver::None)?.value {
        Ok(value) => value,
        Err(error) => return Some(Err(class_error(error))),
    };
    if let Explained::Array(inputs) = &value {
        value = inputs.get(position? as usize)?.clone();
    }
    if let Explained::Object(entries) = &value {
        value = entries.iter().find(|(name, _)| name == "transform")?.1.clone();
    }
    Some(Ok(value))
}

/// The error of an input with a transform of another file
/// (`parseDecoratorInputTransformFunction`). For a function of the same file the reader has found it.
fn transform_error(project: &Project, class: ClassId, record: &ClassRecord) -> Option<ClassError> {
    let Some(directive) = record.directive.as_deref() else {
        let mut errors = record.errors.0.iter();
        let place = errors.find(|error| is_unreferenced_transform(error))?.place;
        let value = match transform_value(project, class, place, None)? {
            Ok(value) => value,
            Err(error) => return Some(error),
        };
        let Explained::Reference(reference) = &value else { return None };
        let message = if reference.is_function() {
            UNREFERENCED_TRANSFORM
        } else {
            "Input transform must be a function"
        };
        return Some(class_error(value.wrong_type(reference.node, message)));
    };
    directive.members.inputs.iter().find_map(|input| {
        let InputTransform::Function(function) = input.transform.as_deref()? else { return None };
        let mut is_function = false;
        let mut message = "Input transform must be a function";
        if let Some(found) = project.resolve(class.file, &function.symbol)
            && let SymbolKind::Declaration(declaration) = found.kind
            && let DeclarationKind::Function(declared) = &declaration.kind
        {
            let version = project.options().angular_version;
            let is_named = function.symbol.path.is_empty()
                || version.is_none_or(|version| version.names_namespace_members());
            is_function = true;
            message = match &declared.transform {
                TransformParameter::Generic => "Input transform function cannot be generic",
                TransformParameter::Overloaded => {
                    "Input transform function cannot have multiple signatures"
                }
                // It is a member of an `import * as namespace`.
                _ if !is_named => UNREFERENCED_TRANSFORM,
                TransformParameter::None => return None,
                TransformParameter::Typed(ty) => {
                    let function = (found.file, declaration.name.as_str());
                    return hidden_type(project, class.file, function, ty);
                }
                TransformParameter::Untyped => {
                    "Input transform function first parameter must have a type"
                }
                TransformParameter::Rest => {
                    "Input transform function first parameter cannot be a spread parameter"
                }
            };
        }
        let value = match transform_value(project, class, function.place, function.position)? {
            Ok(value) => value,
            Err(error) => return Some(error),
        };
        let node = match &value {
            Explained::Dynamic(value) => value.node,
            Explained::Reference(reference) if is_function || !reference.is_function() => {
                reference.node
            }
            // A constant can be another name for a function.
            Explained::Reference(reference) => {
                if reference.is_named_in(class.file) {
                    return None;
                }
                message = UNREFERENCED_TRANSFORM;
                reference.node
            }
            _ => {
                let node = Node { file: class.file, range: function.container.0 };
                return Some(class_error(match function.position {
                    None => value.wrong_type(node, message),
                    Some(position) => {
                        let message = format!(
                            "Transform of value at position {position} of @Directive.inputs array \
                             must be a function"
                        );
                        value.wrong_type(node, &message)
                    }
                }));
            }
        };
        Some(class_error(value.wrong_type(node, message)))
    })
}

/// The error of a class for something that was evaluated again.
fn class_error(error: Diagnostic) -> ClassError {
    let related = error.related.into_iter().map(|related| RelatedError {
        file: Some(related.file),
        place: Local(related.range),
        message: related.message.into(),
    });
    ClassError {
        code: error.code,
        is_warning: false,
        file: Some(error.file),
        place: Local(error.range),
        message: error.message.into(),
        related: related.collect(),
    }
}

/// The error if a function of another file takes a type which only that file has
/// (`assertEmittableInputType`).
fn hidden_type(
    project: &Project,
    file: FileId,
    (function_file, function): (FileId, &str),
    ty: &TypeText,
) -> Option<ClassError> {
    ty.names().find_map(|(name, symbol)| {
        // Upstream looks at no `ns.X`.
        if !symbol.path.is_empty() || matches!(symbol.root, Root::TypeParameter(_)) {
            return None;
        }
        let hidden = project.resolve(function_file, symbol)?;
        let (declared, place) = match hidden.kind {
            SymbolKind::Class(class) => {
                let class = project.incomplete_class(class);
                (&class.name, Some(Local(class.place.0.class)))
            }
            SymbolKind::Declaration(declaration) => (&declaration.name, None),
            _ => return None,
        };
        if hidden.file == file
            || hidden.owner != Owner::None
            || project.exports(hidden.file).name_of(hidden.file, declared).is_some()
        {
            return None;
        }
        let place = place.or_else(|| place_of_type(project, hidden.file, declared))?;
        let message = format!(
            "Unable to import type {declared}.\n  The symbol is not exported from {}.",
            project.path(hidden.file)
        );
        Some(ClassError {
            code: IMPORT_GENERATION_FAILURE,
            is_warning: false,
            file: Some(function_file),
            place: place_in_parameter(project, function_file, function, name)?,
            message: message.into(),
            related: Box::new([RelatedError {
                file: Some(hidden.file),
                place,
                message: "The type is declared here.".into(),
            }]),
        })
    })
}

/// Whether what a name of a file stands for needs itself. Of a constant that is computed with values
/// of other files its record does not say that.
pub(crate) fn needs_itself(project: &Project, file: FileId, symbol: &SymbolRef) -> bool {
    matches!(ProjectValues::new(project, file).value(symbol), Some(Value::Circular))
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
    let path = project.path(class.file);
    let Some(text) = project.host().read(path) else { return record };
    let allocator = Allocator::default();
    let Some(file) = ParsedFile::parse(path, &text, &allocator) else { return record };
    let names = Names::new(&file, false);
    // The host can have a newer text than the record.
    let node = names.classes.get(class.index as usize);
    if node.is_none_or(|node| node.class.id.as_ref().is_none_or(|id| id.name != *record.name)) {
        return record;
    }
    let values = ProjectValues::new(project, class.file);
    let files = Rc::new(ProjectValues::new(project, class.file));
    let template = |url: &str| read_template_of(project, class.file, url);
    let others = Others { values: &values, files, template: &template };
    let reader = MetadataReader::new(&names, project.options(), &allocator, Some(others));
    reader.read(class.index, &mut record);
    reader.read_base(class.index, &mut record);
    record
}

/// The template in a file of its own.
fn read_template_of(project: &Project, file: FileId, url: &str) -> Option<TemplateRecord> {
    project.template(project.file(&project.resource(file, url))).cloned()
}

/// The values of the project as a file sees them.
struct ProjectValues<'p> {
    project: &'p Project,
    file: FileId,
    steps: Cell<u32>,
    depth: Cell<u32>,
    /// How many of the calls that lead from file to file are being evaluated.
    calls: Cell<u32>,
    /// The values of records that are being evaluated, by their address.
    path: RefCell<Vec<*const Value>>,
    /// Whether what is being evaluated needs itself, see [`Value::Circular`].
    is_circular: Cell<bool>,
}

impl OtherValues for ProjectValues<'_> {
    fn value(&self, symbol: &SymbolRef) -> Option<Value> {
        self.start();
        self.end(self.value_in(self.file, symbol))
    }

    fn call(&self, symbol: &SymbolRef, arguments: &[Value]) -> Option<Value> {
        self.start();
        self.end(self.call_in(self.file, symbol, arguments))
    }
}

impl<'p> ProjectValues<'p> {
    fn new(project: &'p Project, file: FileId) -> Self {
        Self {
            project,
            file,
            steps: Cell::new(0),
            depth: Cell::new(0),
            calls: Cell::new(0),
            path: RefCell::default(),
            is_circular: Cell::new(false),
        }
    }

    fn start(&self) {
        self.steps.set(0);
        self.is_circular.set(false);
    }

    /// What is given to the one who asks.
    fn end(&self, value: Option<Value>) -> Option<Value> {
        if self.is_circular.get() { Some(Value::Circular) } else { value }
    }

    /// The value of what needs itself. Nothing more is evaluated then.
    #[cold]
    fn never_ends(&self) -> Value {
        self.is_circular.set(true);
        self.steps.set(MAX_STEPS);
        dynamic()
    }

    /// Calls a function one level deeper, unless that is too deep.
    fn deeper<T>(&self, compute: impl FnOnce() -> Option<T>) -> Option<T> {
        let (steps, depth) = (self.steps.get().saturating_add(1), self.depth.get() + 1);
        if steps > MAX_STEPS {
            return None;
        }
        if depth > MAX_DEPTH {
            // Constants that need themselves were found before.
            if self.calls.get() > 1 {
                self.never_ends();
            }
            return None;
        }
        self.steps.set(steps);
        self.depth.set(depth);
        let value = compute();
        self.depth.set(depth - 1);
        value
    }

    /// What a name of a file stands for (`visitDeclaration`). It has no names of that file in it.
    fn value_in(&self, file: FileId, symbol: &SymbolRef) -> Option<Value> {
        self.deeper(|| {
            let (found, rest) = self.project.resolve_with(file, symbol, &mut |_| {})?;
            let specifier = match found.owner {
                Owner::Module { specifier, .. } => Some(Name::from(specifier)),
                _ => None,
            };
            let foreign = |name: &str, path: &[Name]| {
                let root = Root::Foreign {
                    file: found.file,
                    name: Name::from(name),
                    specifier: specifier.clone(),
                };
                reference(SymbolRef { root, path: path.into() })
            };
            let mut value = match found.kind {
                SymbolKind::Class(class) => {
                    foreign(&self.project.incomplete_class(class).name, &[])
                }
                SymbolKind::Declaration(declaration) => match &declaration.kind {
                    DeclarationKind::Variable(value) => {
                        let name = declaration.name.as_str();
                        let value = self.known(found.file, value, None, name);
                        let is_declared =
                            self.project.record(found.file).is_some_and(|f| f.is_declaration_file);
                        match value {
                            // A constant with a type that is no value is a reference to itself.
                            Value::Dynamic(_) if is_declared => foreign(name, &[]),
                            value => value,
                        }
                    }
                    DeclarationKind::Enum(members) => {
                        self.enumeration(found.file, members, &declaration.name)
                    }
                    DeclarationKind::Function(_) => foreign(&declaration.name, &[]),
                    DeclarationKind::Class(_)
                    | DeclarationKind::Type
                    | DeclarationKind::Namespace(_) => return None,
                },
                SymbolKind::Member(class, StaticMember::Property(value)) => {
                    let name = symbol.path.last()?;
                    self.known(class.file, value, Some(class.index), name)
                }
                SymbolKind::Member(class, StaticMember::Method(_)) => {
                    let name = symbol.path.last()?;
                    foreign(&self.project.incomplete_class(class).name, std::slice::from_ref(name))
                }
                SymbolKind::Module => {
                    // `{ ...namespace }`, also of one that another file exports.
                    let exports = self.project.exports(found.file);
                    let values = exports.ordered_names().map(|name| {
                        let symbol = exported(&exports.by_name[name], specifier.as_ref());
                        let value = symbol.and_then(|symbol| self.value_in(self.file, &symbol));
                        (name.clone(), value.unwrap_or_else(dynamic))
                    });
                    Value::Object(values.collect())
                }
                SymbolKind::Global(name) => {
                    reference(SymbolRef::new(Root::Global(Name::from(name))))
                }
            };
            for name in rest {
                value = match value {
                    Value::Object(entries) => {
                        let entry = entries.into_iter().find(|(known, _)| known == name);
                        entry.map_or(Value::Undefined, |(_, value)| value)
                    }
                    Value::Reference(object) => {
                        let mut symbol = object.symbol;
                        symbol.path = symbol.path.iter().cloned().chain([name.clone()]).collect();
                        self.value_in(self.file, &symbol)?
                    }
                    _ => return None,
                };
            }
            Some(value)
        })
    }

    /// The value of a constant of a file, or of a static property of a class. If that is computed
    /// with values of other files, it is evaluated again in its file.
    fn known(&self, file: FileId, value: &Value, class: Option<u32>, name: &str) -> Value {
        self.unless_in(std::ptr::from_ref(value), || {
            if is_pending(value) {
                self.evaluate_again(file, class, name)
            } else {
                self.translate(file, value)
            }
        })
    }

    /// The value of an enum of a file.
    fn enumeration(&self, file: FileId, members: &[(Name, Value)], name: &str) -> Value {
        let entries = || members.iter().cloned().collect();
        let [(_, first), ..] = members else { return Value::Object(entries()) };
        if is_circular(members) {
            return self.never_ends();
        }
        if !needs_others(members) {
            return Value::Object(entries());
        }
        self.unless_in(std::ptr::from_ref(first), || {
            if members.iter().any(|(_, member)| is_pending(member)) {
                self.evaluate_again(file, None, name)
            } else {
                self.translate(file, &Value::Object(entries()))
            }
        })
    }

    /// Evaluates a value of a record, unless that is being evaluated.
    fn unless_in(&self, value: *const Value, evaluate: impl FnOnce() -> Value) -> Value {
        if self.path.borrow().contains(&value) {
            return self.never_ends();
        }
        self.path.borrow_mut().push(value);
        let value = evaluate();
        self.path.borrow_mut().pop();
        value
    }

    /// Evaluates something in its file with the values of the project.
    fn evaluate_again(&self, file: FileId, class: Option<u32>, name: &str) -> Value {
        let value = self.read(file, |interpreter, allocator| match class {
            Some(class) => interpreter.static_value(class, name),
            None => Some(interpreter.evaluate_name(allocator.alloc_str(name), ScopeId::FILE)),
        });
        value.map_or_else(dynamic, |value| self.translate(file, &value))
    }

    /// Reads a file again, to evaluate something in it with the values of the project.
    fn read(
        &self,
        file: FileId,
        evaluate: impl for<'a> FnOnce(&Interpreter<'_, '_, 'a>, &'a Allocator) -> Option<Value>,
    ) -> Option<Value> {
        let path = self.project.path(file);
        let text = self.project.host().read(path)?;
        let allocator = Allocator::default();
        let parsed = ParsedFile::parse(path, &text, &allocator)?;
        let names = Names::new(&parsed, path.ends_with(".d.ts"));
        let others = Nested { values: self, file };
        evaluate(&Interpreter::new(&names, Some(&others)), &allocator)
    }

    /// Follows the names in a value of a file, so that it has none of them.
    fn translate(&self, file: FileId, value: &Value) -> Value {
        let translate_all = |values: &[Value]| {
            let mut all = Vec::with_capacity(values.len());
            for value in values {
                let Value::Spread(spread) = value else {
                    all.push(self.translate(file, value));
                    continue;
                };
                match self.translate(file, &spread.value) {
                    Value::Array(values) => all.extend(values),
                    _ => all.push(dynamic()),
                }
            }
            all.into_boxed_slice()
        };
        match value {
            Value::Array(values) => Value::Array(translate_all(values)),
            Value::Object(entries) => {
                let entries = entries.iter();
                let entries =
                    entries.map(|(name, value)| (name.clone(), self.translate(file, value)));
                Value::Object(entries.collect())
            }
            Value::EnumMember { of, name, value } => Value::EnumMember {
                of: of.clone(),
                name: name.clone(),
                value: Box::new(self.translate(file, value)),
            },
            Value::Reference(referenced) => {
                let value = self.value_in(file, &referenced.symbol).unwrap_or_else(dynamic);
                match value {
                    Value::Reference(mut value) => {
                        value.is_forward |= referenced.is_forward;
                        Value::Reference(value)
                    }
                    value => value,
                }
            }
            Value::Call(called) => self.call_in(file, &called.symbol, &[]).unwrap_or_else(dynamic),
            Value::ModuleWithProviders(ng_module) => match self.value_in(file, &ng_module.symbol) {
                Some(Value::Reference(ng_module)) => Value::ModuleWithProviders(ng_module),
                _ => dynamic(),
            },
            Value::Circular => self.never_ends(),
            Value::Dynamic(_) | Value::Pending | Value::Spread(_) => dynamic(),
            Value::Null
            | Value::Undefined
            | Value::Boolean(_)
            | Value::Number(_)
            | Value::String(_) => value.clone(),
        }
    }

    /// What a function returns that a file calls. The arguments are values of that file.
    fn call_in(&self, file: FileId, symbol: &SymbolRef, arguments: &[Value]) -> Option<Value> {
        self.deeper(|| {
            let (found, rest) = self.project.resolve_with(file, symbol, &mut |_| {})?;
            if !rest.is_empty() {
                return None;
            }
            let (returned, function) = match found.kind {
                SymbolKind::Declaration(declaration) => match &declaration.kind {
                    DeclarationKind::Function(function) => {
                        let symbol = SymbolRef::new(Root::Declaration(declaration.name.clone()));
                        (&function.returns, symbol)
                    }
                    _ => return None,
                },
                SymbolKind::Member(class, StaticMember::Method(returned)) => {
                    let path = [symbol.path.last()?.clone()].into();
                    (returned, SymbolRef { root: Root::Class(class.index), path })
                }
                _ => return None,
            };
            self.calls.update(|calls| calls + 1);
            let mut value = self.translate(found.file, returned);
            // The record has what it returns for any argument.
            if is_dynamic(returned) && !arguments.is_empty() {
                let arguments = arguments.iter().map(|argument| self.translate(file, argument));
                let arguments = arguments.collect::<Vec<_>>();
                let applied = self.read(found.file, |interpreter, _| {
                    interpreter.returns_for(&function, &arguments)
                });
                if let Some(applied) = applied {
                    value = self.translate(found.file, &applied);
                }
            }
            self.calls.update(|calls| calls - 1);
            if let Value::ModuleWithProviders(ng_module) = &mut value
                && let Owner::Module { specifier, .. } = found.owner
                && let Root::Foreign { specifier: known, .. } = &mut ng_module.symbol.root
                && known.is_none()
            {
                *known = Some(Name::from(specifier));
            }
            Some(value)
        })
    }
}

/// The values as another file than that of the class sees them.
struct Nested<'v, 'p> {
    values: &'v ProjectValues<'p>,
    file: FileId,
}

impl OtherValues for Nested<'_, '_> {
    fn value(&self, symbol: &SymbolRef) -> Option<Value> {
        self.values.end(self.values.value_in(self.file, symbol))
    }

    fn call(&self, symbol: &SymbolRef, arguments: &[Value]) -> Option<Value> {
        self.values.end(self.values.call_in(self.file, symbol, arguments))
    }
}

/// An export of a file, by the declaration that it is.
fn exported(export: &ExportedSymbol, specifier: Option<&Name>) -> Option<SymbolRef> {
    let ExportedSymbol::Declaration { file, name } = export else { return None };
    let specifier = specifier.cloned();
    Some(SymbolRef::new(Root::Foreign { file: *file, name: name.clone(), specifier }))
}

fn dynamic() -> Value {
    Value::Dynamic(Place::new(0, 0))
}

/// Whether the members of an enum need themselves.
pub(crate) fn is_circular(members: &[(Name, Value)]) -> bool {
    members.first().is_some_and(|(_, value)| *value == Value::Circular)
}

/// Whether other files decide a member of an enum.
pub(crate) fn needs_others(members: &[(Name, Value)]) -> bool {
    members.iter().any(|(_, member)| has_open(member))
}

/// A reference. Its place is in another file, so errors are reported at the expression.
fn reference(symbol: SymbolRef) -> Value {
    Value::Reference(Box::new(Referenced { symbol, place: Place::new(0, 0), is_forward: false }))
}

impl OtherFiles for ProjectValues<'_> {
    fn export(&self, module: &str, name: &str) -> Option<StaticValue> {
        // The compiler asks by what an import of the file has.
        let record = self.project.record(self.file)?;
        let mut imports = (0..).zip(&record.imports);
        let symbol = imports.find_map(|(index, import)| {
            if record.modules[import.module as usize] != module {
                return None;
            }
            let path = match import.imported.as_deref() {
                Some(imported) if imported == name => Box::default(),
                Some(_) => return None,
                None => [Name::from(name)].into(),
            };
            Some(SymbolRef { root: Root::Import(index), path })
        })?;
        Some(self.to_static(self.value(&symbol)?))
    }

    fn member(&self, class: &ForeignRef, name: &str) -> Option<StaticValue> {
        if class.path.is_empty() {
            let exports = self.project.exports(self.project.file(&class.file));
            return self.exported(exports.by_name.get(name)?, class.owner.as_deref());
        }
        let mut symbol = self.symbol(class)?;
        symbol.path = symbol.path.iter().cloned().chain([Name::from(name)]).collect();
        Some(self.to_static(self.value(&symbol)?))
    }

    fn call(&self, function: &ForeignRef) -> Option<StaticValue> {
        let value = OtherValues::call(self, &self.symbol(function)?, &[])?;
        Some(self.to_static(value))
    }

    fn module(&self, module: &str) -> Option<ForeignRef> {
        let mut modules = (0..).zip(&self.project.record(self.file)?.modules);
        let index = modules.find_map(|(index, known)| (known == module).then_some(index))?;
        let file = self.project.path(self.project.module(self.file, index)?).to_string();
        let owner = (!module.starts_with('.')).then(|| module.to_string());
        Some(ForeignRef { file, path: Vec::new(), owner })
    }

    fn exports(&self, module: &ForeignRef) -> Option<Vec<(String, Option<StaticValue>)>> {
        let file = self.project.file(&module.file);
        self.project.record(file)?;
        let exports = self.project.exports(file);
        let values = exports.ordered_names().map(|name| {
            let value = self.exported(&exports.by_name[name], module.owner.as_deref());
            (name.to_string(), value.filter(|value| !matches!(value, StaticValue::Dynamic)))
        });
        Some(values.collect())
    }
}

impl ProjectValues<'_> {
    fn symbol(&self, reference: &ForeignRef) -> Option<SymbolRef> {
        let (name, path) = reference.path.split_first()?;
        let root = Root::Foreign {
            file: self.project.file(&reference.file),
            name: Name::from(name.as_str()),
            specifier: reference.owner.as_deref().map(Name::from),
        };
        let path = path.iter().map(|name| Name::from(name.as_str())).collect();
        Some(SymbolRef { root, path })
    }

    /// The value of an export of a module that has an owner, as the compiler has it.
    fn exported(&self, export: &ExportedSymbol, owner: Option<&str>) -> Option<StaticValue> {
        if let ExportedSymbol::Namespace(file) = export {
            let (file, owner) = (self.project.path(*file).to_owned(), owner.map(str::to_owned));
            let module = ForeignRef { file, path: Vec::new(), owner };
            return Some(StaticValue::Reference(Arc::new(module)));
        }
        let symbol = exported(export, owner.map(Name::from).as_ref())?;
        Some(self.to_static(self.value(&symbol)?))
    }

    /// A value as the compiler has it.
    fn to_static(&self, value: Value) -> StaticValue {
        match value {
            Value::Null => StaticValue::Null,
            Value::Undefined => StaticValue::Undefined,
            Value::Boolean(value) => StaticValue::Bool(value),
            Value::Number(value) => StaticValue::Number(value),
            Value::String(value) => StaticValue::String(value.to_string()),
            Value::Array(values) => {
                StaticValue::Array(values.into_iter().map(|value| self.to_static(value)).collect())
            }
            Value::Object(entries) => {
                let entries = entries.into_iter();
                let entries =
                    entries.map(|(name, value)| (name.to_string(), self.to_static(value)));
                StaticValue::Object(entries.collect())
            }
            Value::EnumMember { of, value, .. } => StaticValue::Enum {
                name: of.to_string(),
                value: Box::new(self.to_static(*value)),
                core_member: None,
            },
            Value::Reference(referenced) => match &referenced.symbol.root {
                Root::Foreign { file, name, specifier } => {
                    let names = std::iter::once(name).chain(&referenced.symbol.path);
                    let reference = Arc::new(ForeignRef {
                        file: self.project.path(*file).to_owned(),
                        path: names.map(ToString::to_string).collect(),
                        owner: specifier.as_deref().map(str::to_owned),
                    });
                    if referenced.is_forward {
                        StaticValue::Forward(reference)
                    } else {
                        StaticValue::Reference(reference)
                    }
                }
                Root::Global(name) => StaticValue::Global(name.to_string()),
                _ => StaticValue::Unknown,
            },
            Value::Circular => StaticValue::Circular,
            value if is_open(&value) => StaticValue::Unknown,
            _ => StaticValue::Dynamic,
        }
    }
}
