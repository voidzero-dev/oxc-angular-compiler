//! Reads the record of a declaration file.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`, `src/ngtsc/metadata/src/dts.ts` and the
//! readers of types in `metadata/src/util.ts`.
//!
//! [`read_names`] reads the names, exports and constants of the file, and
//! [`read_type_check_members`] the members that type checking looks at. This module reads the types
//! of the static members `ɵcmp`, `ɵdir`, `ɵpipe` and `ɵmod`.
//!
//! The classes that these types list are values like those of an expression: `typeof X` is a
//! reference. The registry finds the classes, see [`crate::registry::lists`].

use oxc_allocator::Allocator;
use oxc_angular_binder::changes::{Change, Changes};
use oxc_ast::ast::{
    Class, Expression as Node, PropertyKey, TSLiteral, TSSignature, TSTupleElement, TSType,
};
use oxc_span::GetSpan;

use crate::options::Options;
use crate::parsed::ParsedFile;
use crate::record::{
    BaseClass, ClassRecord, ComponentRecord, DirectiveRecord, Expression, FileRecord, InputRecord,
    Local, Name, NgContentSelectors, NgModuleRecord, OutputRecord, PipeRecord, Text, Value,
};
use crate::sources::ambient::ambient_block;
use crate::sources::declarations::read_names;
use crate::sources::members::read_type_check_members;
use crate::sources::names::{Bound, Meaning, Names, ScopeId, StaticNode, static_members};
use crate::sources::values::Interpreter;

/// Reads a declaration file.
pub fn read_typings(
    path: &str,
    text: &str,
    options: &Options,
    allocator: &Allocator,
) -> FileRecord {
    let Some(file) = ParsedFile::parse(path, text, allocator) else {
        return FileRecord { is_declaration_file: true, ..FileRecord::default() };
    };
    read(&Names::new(&file, true), options)
}

/// Reads a `declare module 'name'` or `declare global` of a file, by its place among them. `None` if
/// there are not so many.
pub fn read_block(
    path: &str,
    text: &str,
    place: u32,
    options: &Options,
    allocator: &Allocator,
) -> Option<FileRecord> {
    let file = ParsedFile::parse(path, text, allocator)?;
    let block = ambient_block(file.program, place)?;
    let record = read(&Names::of_block(&file, &block), options);
    Some(FileRecord { is_shorthand: block.body.is_none(), ..record })
}

fn read(names: &Names<'_, '_>, options: &Options) -> FileRecord {
    let values = Interpreter::new(names, options.angular_version);
    let reader = Definitions { file: names.file, names, values: &values, changes: options.changes };
    read_names(&values, |class, record| reader.read(class, record))
}

/// Reads the metadata of the classes of a file from their static members
/// (`DtsMetadataReader`).
struct Definitions<'n, 'f, 'a> {
    file: &'n ParsedFile<'a>,
    names: &'n Names<'f, 'a>,
    values: &'n Interpreter<'n, 'f, 'a>,
    changes: Changes,
}

impl<'a> Definitions<'_, '_, 'a> {
    fn read(&self, class: &'a Class<'a>, record: &mut ClassRecord) {
        if let Some(heritage) = &class.heritage
            && !self.changes.has(Change::BaseClassesInVariables)
            && let Node::Identifier(id) = &heritage.expression
            && let Meaning::Bound(_, Bound::Variable { .. }) =
                self.names.value(self.scope(class), &id.name)
        {
            record.base = BaseClass::Extends(Value::Dynamic(self.file.place(id.span)));
        }
        let members = static_members(class);
        let find = |names: &[&str]| members.iter().find(|(name, _)| names.contains(name));
        // `hasInjectableFields`
        record.is_injectable = find(&["ɵprov", "ɵfac"]).is_some();
        if let Some((name, member)) = find(&["ɵcmp", "ɵdir"])
            && let Some(arguments) = type_arguments(member)
            && arguments.len() >= 2
        {
            let scope = self.scope(class);
            let directive = self.directive(class, arguments, *name == "ɵcmp", scope);
            record.directive = Some(Box::new(directive));
        }
        if let Some((_, member)) = find(&["ɵpipe"])
            && let Some(arguments) = type_arguments(member)
        {
            record.pipe = pipe(arguments).map(Box::new);
        }
        if let Some((_, member)) = find(&["ɵmod"])
            && let Some([_, declarations, imports, exports]) = type_arguments(member)
        {
            let scope = self.scope(class);
            let list = |ty: &'a TSType<'a>| {
                Some(match ty {
                    TSType::TSNeverKeyword(never) => Expression {
                        value: Value::Array(Box::default()),
                        place: self.file.place(never.span),
                    },
                    TSType::TSTupleType(_) => self.values.evaluate_type(ty, scope),
                    ty if self.changes.has(Change::NamedListsOfModules) => {
                        self.values.evaluate_type(ty, scope)
                    }
                    ty => Expression {
                        value: Value::Array(Box::default()),
                        place: self.file.place(ty.span()),
                    },
                })
            };
            record.ng_module = Some(Box::new(NgModuleRecord {
                declarations: list(declarations),
                imports: list(imports),
                exports: list(exports),
                ..NgModuleRecord::default()
            }));
        }
    }

    /// The scope that a class is declared in.
    fn scope(&self, class: &Class<'a>) -> ScopeId {
        let place = self.names.class(class);
        place.map_or(ScopeId::FILE, |place| self.names.classes[place as usize].scope)
    }

    /// `getDirectiveMetadata`
    fn directive(
        &self,
        class: &'a Class<'a>,
        arguments: &'a [TSType<'a>],
        is_component: bool,
        scope: ScopeId,
    ) -> DirectiveRecord {
        let argument = |place: usize| arguments.get(place);
        let flag = |place: usize| argument(place).and_then(boolean).unwrap_or(false);
        let mut directive = DirectiveRecord {
            selector: argument(1).and_then(string).map(Name::from),
            export_as: Some(argument(2).map(strings).unwrap_or_default()),
            is_standalone: flag(7),
            is_signal: flag(9),
            queries: argument(5).map(strings).unwrap_or_default(),
            host_directives: argument(8).and_then(|ty| self.host_directives(ty, scope)),
            ng_content_selectors: argument(6)
                .map(|selectors| NgContentSelectors::Known(strings(selectors))),
            // There is no more in a declaration file.
            component: is_component.then(|| {
                Box::new(ComponentRecord {
                    template: Local(None),
                    imports: None,
                    deferred_imports: None,
                    kept_deferred_imports: Local::default(),
                    core_enum: Local::default(),
                    foreign_imports: None,
                    view_providers: None,
                    schemas: None,
                    animation_trigger_names: None,
                    preserve_whitespaces: false,
                    interpolation: Local::default(),
                    is_selectorless: false,
                    local_referenced_symbols: None,
                })
            }),
            ..DirectiveRecord::default()
        };
        directive.members.inputs = argument(3).map(inputs).unwrap_or_default();
        directive.members.outputs = argument(4).map(outputs).unwrap_or_default();
        read_type_check_members(self.file, class, &mut directive);
        directive
    }

    /// `readHostDirectivesType`: an array of objects like those of a decorator, but with an object
    /// for the bindings. `None` without an element, so that those of a base class are inherited.
    fn host_directives(&self, ty: &'a TSType<'a>, scope: ScopeId) -> Option<Expression> {
        let TSType::TSTupleType(tuple) = ty else { return None };
        let elements = tuple.element_types.iter().filter_map(TSTupleElement::as_ts_type);
        let elements = elements.filter_map(|element| {
            let is_there = |(key, _): &(&str, _)| *key == "directive";
            properties(element).find(is_there)?;
            let entries = properties(element).map(|(key, ty)| {
                let value = match key {
                    "directive" => self.values.evaluate_type(ty, scope).value,
                    _ => bindings(ty),
                };
                (Name::from(key), value)
            });
            Some(Value::Object(entries.collect()))
        });
        let elements: Box<[Value]> = elements.collect();
        let place = self.file.place(tuple.span);
        (!elements.is_empty()).then(|| Expression { value: Value::Array(elements), place })
    }
}

/// The type arguments of the type of a static member, if it is a reference to a type.
fn type_arguments<'a>(member: &StaticNode<'a>) -> Option<&'a [TSType<'a>]> {
    let StaticNode::Declared(Some(TSType::TSTypeReference(reference))) = member else {
        return None;
    };
    Some(&reference.type_arguments.as_deref()?.params)
}

/// `getPipeMetadata`
fn pipe(arguments: &[TSType<'_>]) -> Option<PipeRecord> {
    let name = match arguments.get(1)? {
        TSType::TSNullKeyword(_) => None,
        ty => Some(Name::from(string(ty)?)),
    };
    Some(PipeRecord {
        name,
        is_standalone: arguments.get(2).and_then(boolean).unwrap_or(false),
        name_place: None,
        // A declaration file does not say it.
        is_pure: None,
        decorator: None,
    })
}

/// `readInputsType`
fn inputs(ty: &TSType<'_>) -> Box<[InputRecord]> {
    let mut inputs: Vec<InputRecord> = Vec::new();
    for (class_property_name, ty) in properties(ty) {
        let mut input = InputRecord {
            class_property_name: Name::from(class_property_name),
            binding_property_name: Name::from(""),
            // Before Angular 16 an input was the name alone.
            required: false,
            is_signal: false,
            // It is in an `ngAcceptInputType_*` member or in the type of the signal.
            transform: None,
        };
        if let Some(name) = string(ty) {
            input.binding_property_name = Name::from(name);
        } else {
            for (key, value) in properties(ty) {
                match key {
                    "alias" => {
                        input.binding_property_name = Name::from(string(value).unwrap_or_default());
                    }
                    "required" => input.required = boolean(value).unwrap_or(false),
                    "isSignal" => input.is_signal = boolean(value).unwrap_or(false),
                    _ => {}
                }
            }
        }
        match inputs.iter_mut().find(|known| known.class_property_name == class_property_name) {
            Some(known) => *known = input,
            None => inputs.push(input),
        }
    }
    inputs.into()
}

fn outputs(ty: &TSType<'_>) -> Box<[OutputRecord]> {
    let mut outputs: Vec<OutputRecord> = Vec::new();
    for (class_property_name, ty) in properties(ty) {
        let Some(name) = string(ty) else { continue };
        let binding_property_name = Name::from(name);
        match outputs.iter_mut().find(|known| known.class_property_name == class_property_name) {
            Some(known) => known.binding_property_name = binding_property_name,
            None => outputs.push(OutputRecord {
                class_property_name: Name::from(class_property_name),
                binding_property_name,
            }),
        }
    }
    outputs.into()
}

/// The bindings of a host directive, by their name outside.
fn bindings(ty: &TSType<'_>) -> Value {
    let bindings = properties(ty).filter_map(|(name, ty)| {
        let alias = string(ty)?;
        Some((Name::from(name), Value::String(Text::from(alias))))
    });
    Value::Object(bindings.collect())
}

/// The properties of an object type (`readMapType`). There are none in another type.
fn properties<'a>(ty: &'a TSType<'a>) -> impl Iterator<Item = (&'a str, &'a TSType<'a>)> {
    let members = match ty {
        TSType::TSTypeLiteral(literal) => literal.members.as_slice(),
        _ => &[],
    };
    members.iter().filter_map(|member| {
        let TSSignature::TSPropertySignature(property) = member else { return None };
        let name = match &property.key {
            PropertyKey::StaticIdentifier(id) => id.name.as_str(),
            PropertyKey::StaticStringLiteral(text) => text.value.as_str()?,
            _ => return None,
        };
        Some((name, &property.type_annotation.as_deref()?.type_annotation))
    })
}

/// `readBooleanType`
fn boolean(ty: &TSType<'_>) -> Option<bool> {
    match ty {
        TSType::TSLiteralType(literal) => match &literal.literal {
            TSLiteral::BooleanLiteral(literal) => Some(literal.value),
            _ => None,
        },
        _ => None,
    }
}

/// `readStringType`
fn string<'a>(ty: &TSType<'a>) -> Option<&'a str> {
    match ty {
        TSType::TSLiteralType(literal) => match &literal.literal {
            TSLiteral::StringLiteral(text) => text.value.as_str(),
            _ => None,
        },
        _ => None,
    }
}

/// `readStringArrayType`
fn strings(ty: &TSType<'_>) -> Box<[Name]> {
    let elements = match ty {
        TSType::TSTupleType(tuple) => tuple.element_types.as_slice(),
        _ => &[],
    };
    let types = elements.iter().filter_map(TSTupleElement::as_ts_type);
    types.filter_map(string).map(Name::from).collect()
}
