//! Classes and constants that are computed with values of other files.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`, `src/ngtsc/partial_evaluator/src/interpreter.ts`,
//! where one evaluator goes through all files. Here the file is read again, with an evaluator that
//! looks imported names up in the project: few classes need that.
//!
//! What is looked up is always a record that is made from one file. A class is never completed for
//! another one, so two files can depend on each other.

use std::cell::Cell;
use std::rc::Rc;

use oxc_allocator::Allocator;
use oxc_angular_compiler::component::metadata_reader::{ForeignRef, OtherFiles, StaticValue};

use super::decorators::{MetadataReader, Others};
use super::injection::missing_token;
use super::names::{Names, ScopeId};
use super::values::{Interpreter, OtherValues, is_dynamic, is_open, is_pending};
use crate::ids::{ClassId, FileId};
use crate::parsed::ParsedFile;
use crate::project::{Project, SymbolKind};
use crate::record::{
    ClassRecord, DeclarationKind, Local, Name, Place, Referenced, Root, StaticMember, SymbolRef,
    TemplateRecord, Value,
};
use crate::reference::Owner;

/// How many values are looked up for one, and how deep. Two constants can need each other.
const MAX_STEPS: u32 = 1 << 16;
const MAX_DEPTH: u32 = 32;

/// Reads a class again whose metadata is computed with values of other files.
///
/// `None` if that is what its file has.
pub fn complete_class(project: &Project, class: ClassId) -> Option<ClassRecord> {
    let incomplete = project.incomplete_class(class);
    let record = incomplete.is_pending.then(|| read_again(project, class));
    let ClassRecord { name, injected, .. } = record.as_ref().unwrap_or(incomplete);
    let Some(error) = missing_token(project, class, name, injected) else { return record };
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
    let path = project.host().resolve_resource(url, project.path(file))?;
    project.template(project.file(&path)).cloned()
}

/// The values of the project as a file sees them.
struct ProjectValues<'p> {
    project: &'p Project,
    file: FileId,
    steps: Cell<u32>,
    depth: Cell<u32>,
}

impl OtherValues for ProjectValues<'_> {
    fn value(&self, symbol: &SymbolRef) -> Option<Value> {
        self.steps.set(0);
        self.value_in(self.file, symbol)
    }

    fn call(&self, symbol: &SymbolRef, arguments: &[Value]) -> Option<Value> {
        self.steps.set(0);
        self.call_in(self.file, symbol, arguments)
    }
}

impl<'p> ProjectValues<'p> {
    fn new(project: &'p Project, file: FileId) -> Self {
        Self { project, file, steps: Cell::new(0), depth: Cell::new(0) }
    }

    /// Calls a function one level deeper, unless that is too deep.
    fn deeper<T>(&self, compute: impl FnOnce() -> Option<T>) -> Option<T> {
        let (steps, depth) = (self.steps.get() + 1, self.depth.get() + 1);
        if steps > MAX_STEPS || depth > MAX_DEPTH {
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
                    DeclarationKind::Enum(members) => Value::Object(members.clone()),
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
                SymbolKind::Module => return None,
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
        if !is_pending(value) {
            return self.translate(file, value);
        }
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
        self.values.value_in(self.file, symbol)
    }

    fn call(&self, symbol: &SymbolRef, arguments: &[Value]) -> Option<Value> {
        self.values.call_in(self.file, symbol, arguments)
    }
}

fn dynamic() -> Value {
    Value::Dynamic(Place::new(0, 0))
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
        let mut symbol = self.symbol(class)?;
        symbol.path = symbol.path.iter().cloned().chain([Name::from(name)]).collect();
        Some(self.to_static(self.value(&symbol)?))
    }

    fn call(&self, function: &ForeignRef) -> Option<StaticValue> {
        let value = OtherValues::call(self, &self.symbol(function)?, &[])?;
        Some(self.to_static(value))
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
                    let reference = Rc::new(ForeignRef {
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
            value if is_open(&value) => StaticValue::Unknown,
            _ => StaticValue::Dynamic,
        }
    }
}
