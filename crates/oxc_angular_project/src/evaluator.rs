//! What the values of a file are once those of the other files are known.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`, `src/ngtsc/partial_evaluator/src/interpreter.ts`
//! and `builtin.ts`: what they do when an expression leads into another file. The part inside of a
//! file is done when its record is made, see [`Value`]; the operators are shared.
//!
//! Upstream evaluates an expression with a context: the module by which the file is known that has
//! it (`absoluteModuleName`). An import by an absolute specifier replaces it, any other keeps it.
//! Here that is the [`Owner`] that goes along. The body of a function and the value of a static
//! property have that of the expression that asks for them.
//!
//! This is the one evaluator through files: the registry asks it for lists of classes, and
//! [`complete_class`](crate::sources::complete_class) for everything else. Only for an error the
//! expression is evaluated again, to say why it has no value.

use oxc_angular_binder::offsets::SourceRange;

use crate::ids::{ClassId, FileId};
use crate::operators::{self, Entries, Evaluated, Operand, Outcome};
use crate::project::{Found, Project, Symbol, SymbolKind};
use crate::record::{
    DeclarationKind, FunctionExpression, FunctionRecord, ImportBinding, Name, Open, Property,
    Referenced, Root, StaticMember, SymbolRef, Value,
};
use crate::reference::{Owner, Reference};
use crate::sources::values::{ForwardRefs, array_index, from_primitive, has_open};

/// How many constants, static members and functions are followed, each from the one before. What
/// needs more is taken for something that needs itself. Upstream has the stack for about 1,000.
const MAX_ENTERED: u32 = 500;

/// How deep the operands of operations and the elements of arrays are followed. What is deeper only
/// as it is written has no value.
const MAX_DEPTH: u32 = 2000;

/// How many values one evaluation looks at. Lists that have another one twice, and so on, would
/// become too large for the memory.
const MAX_STEPS: u32 = 1 << 18;

/// What ngtsc calls a declaration without a name. It is a `declare module` as a whole.
pub(crate) const ANONYMOUS: &str = "(anonymous)";

/// A place in a file.
type FilePlace = (FileId, SourceRange);

/// A value without anything that another file decides (`ResolvedValue`).
#[derive(Clone, Debug)]
pub enum Resolved<'p> {
    /// `null`.
    Null,
    /// `undefined`.
    Undefined,
    /// A boolean.
    Boolean(bool),
    /// A number.
    Number(f64),
    /// A string.
    String(Name),
    /// An array.
    List(Vec<Self>),
    /// An object (`Map`).
    Object(Vec<(Name, Self)>),
    /// A member of an enum.
    EnumMember(Box<EnumMember<'p>>),
    /// All exports of a file (`ResolvedModule`).
    Module {
        /// The file.
        file: FileId,
        /// The module by which it is known.
        owner: Owner<'p>,
    },
    /// `array.slice`, `array.concat` or `string.concat` (`KnownFn`).
    KnownFunction(Box<Self>, Name),
    /// A class.
    Class(Reference<'p>),
    /// Something else with a declaration: a function, or a variable whose type is no value.
    Declaration(Box<DeclarationReference<'p>>),
    /// What a function of the type `ModuleWithProviders<T>` returns: the NgModule, with the call.
    ModuleWithProviders(Box<Self>, Option<FilePlace>),
    /// A function expression, which has no value but can be the `transform` of an input.
    Function(Box<FunctionValue<'p>>),
    /// An expression that cannot be evaluated (`DynamicValue`), with where it is.
    Dynamic(Option<FilePlace>),
    /// An expression that needs itself, see [`Value::Circular`]. It is never a part of another
    /// value.
    Circular,
}

/// A member of an enum (`EnumValue`).
#[derive(Clone, Debug)]
pub struct EnumMember<'p> {
    /// The name of the enum.
    pub of: Name,
    /// The module by which the enum is known.
    pub owner: Owner<'p>,
    /// The name of the member.
    pub name: Name,
    /// Its value.
    pub value: Resolved<'p>,
}

/// Something with a declaration that is no class (`Reference`).
#[derive(Clone, Debug)]
pub struct DeclarationReference<'p> {
    /// The file that declares it. For a [global](Self::is_global) one that uses it.
    pub file: FileId,
    /// The class that it is a static member of.
    pub class: Option<u32>,
    /// Its name.
    pub name: Name,
    /// Whether no file of the project declares it.
    pub is_global: bool,
    /// Whether it is a variable. It has no value then.
    pub is_variable: bool,
    /// What it returns, if it is a function.
    pub function: Option<&'p FunctionRecord>,
    /// The module it is known by.
    pub owner: Owner<'p>,
    /// The files that have a name for it (`Reference.getExpressionIn`), but for its own.
    pub named_in: Vec<FileId>,
    /// Whether it was in a `forwardRef`.
    pub is_synthetic: bool,
    /// The expression that names it, for errors.
    pub place: Option<FilePlace>,
}

impl<'p> DeclarationReference<'p> {
    fn to(file: FileId, name: Name, owner: Owner<'p>) -> Self {
        Self {
            file,
            class: None,
            name,
            is_global: false,
            is_variable: false,
            function: None,
            owner,
            named_in: Vec::new(),
            is_synthetic: false,
            place: None,
        }
    }
}

/// An arrow function or function expression.
#[derive(Clone, Debug)]
pub struct FunctionValue<'p> {
    /// The function.
    pub expression: FunctionExpression,
    /// The file that has it.
    pub file: FileId,
    /// The module by which the file is known.
    pub owner: Owner<'p>,
}

/// What a call of a function of the type `ModuleWithProviders<T>` is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ModulesWithProviders {
    /// Nothing that is known.
    Unknown,
    /// [`Resolved::ModuleWithProviders`]: in `imports` and `exports`, for which upstream has a
    /// `ForeignFunctionResolver`.
    Known,
    /// The NgModule: in the type of an NgModule of a declaration file, where it is
    /// `ReturnType<typeof forRoot>` (`ForeignTypeResolver`).
    Type,
}

/// Evaluates values of files. It keeps the files that it looks into.
pub struct Evaluator<'p> {
    project: &'p Project,
    /// What the calls in a list are.
    pub modules_with_providers: ModulesWithProviders,
    /// What a `forwardRef` is.
    pub forward_refs: ForwardRefs,
    /// The files whose records were used.
    files: Vec<FileId>,
    /// The values of declarations that are being evaluated, by their address.
    path: Vec<*const Value>,
    /// How many of these there are, with the functions that are being applied.
    entered: u32,
    /// Whether what is being evaluated needs itself.
    is_circular: bool,
    steps: u32,
    depth: u32,
}

/// Where a value is evaluated (`Context`).
#[derive(Clone, Copy)]
struct Context<'c, 'p> {
    /// The file that has it.
    file: FileId,
    /// The module by which the file is known.
    owner: Owner<'p>,
    /// The arguments, if it is what a function returns.
    parameters: &'c [Resolved<'p>],
}

impl<'p> Evaluator<'p> {
    /// An evaluator for one list or class.
    pub fn new(project: &'p Project) -> Self {
        Self {
            project,
            modules_with_providers: ModulesWithProviders::Unknown,
            forward_refs: ForwardRefs::Resolved,
            files: Vec::new(),
            path: Vec::new(),
            entered: 0,
            is_circular: false,
            steps: 0,
            depth: 0,
        }
    }

    /// An evaluator for an expression that lists no classes.
    pub fn strict(project: &'p Project) -> Self {
        Self { forward_refs: ForwardRefs::Dynamic, ..Self::new(project) }
    }

    /// The files whose records were used, with that of the list, sorted.
    pub fn into_files(mut self, file: FileId) -> Vec<FileId> {
        self.files.push(file);
        self.files.sort_unstable();
        self.files.dedup();
        self.files
    }

    /// Evaluates something from the start. What is too large has no value.
    fn begin(&mut self, evaluate: impl FnOnce(&mut Self) -> Resolved<'p>) -> Resolved<'p> {
        (self.steps, self.is_circular) = (0, false);
        let value = evaluate(self);
        if self.is_circular {
            Resolved::Circular
        } else if self.steps > MAX_STEPS {
            Resolved::Dynamic(None)
        } else {
            value
        }
    }

    /// The same for something that may not be there.
    fn found(
        &mut self,
        evaluate: impl FnOnce(&mut Self) -> Option<Resolved<'p>>,
    ) -> Option<Resolved<'p>> {
        let mut is_there = true;
        let value = self.begin(|evaluator| {
            let value = evaluate(evaluator);
            is_there = value.is_some();
            value.unwrap_or(Resolved::Undefined)
        });
        (is_there || matches!(value, Resolved::Circular)).then_some(value)
    }

    /// Evaluates a value of a file. `owner` is the module by which the file is known.
    pub fn evaluate(&mut self, file: FileId, value: &Value, owner: Owner<'p>) -> Resolved<'p> {
        self.begin(|it| it.value(value, Context { file, owner, parameters: &[] }))
    }

    /// What a name in a file is.
    pub fn evaluate_symbol(&mut self, file: FileId, symbol: &SymbolRef) -> Resolved<'p> {
        let context = Context { file, owner: Owner::None, parameters: &[] };
        self.begin(|it| it.follow(symbol, context).unwrap_or(Resolved::Dynamic(None)))
    }

    /// Something that a file declares at its top level.
    pub fn evaluate_declaration(
        &mut self,
        file: FileId,
        name: &str,
        owner: Owner<'p>,
    ) -> Option<Resolved<'p>> {
        let kind = self.project.declared(file, name)?;
        Some(self.begin(|it| it.declaration(file, kind, owner, &mut &[][..])))
    }

    /// An export of a file. `None` if there is none with the name.
    pub fn evaluate_export(
        &mut self,
        file: FileId,
        name: &str,
        owner: Owner<'p>,
    ) -> Option<Resolved<'p>> {
        self.found(|it| it.export(file, name, owner, &mut &[][..]))
    }

    /// What `import * as ns` of a file is. `None` if that is no module.
    pub fn evaluate_module(&mut self, file: FileId, owner: Owner<'p>) -> Option<Resolved<'p>> {
        self.found(|it| it.whole(file, owner))
    }

    /// All exports of a file with their names, each evaluated by itself.
    pub fn evaluate_exports(
        &mut self,
        file: FileId,
        owner: Owner<'p>,
    ) -> Vec<(Name, Resolved<'p>)> {
        let names = self.project.exports(file).ordered_names();
        let exports = names.map(|name| {
            let value = self.evaluate_export(file, name, owner);
            (name.clone(), value.unwrap_or(Resolved::Undefined))
        });
        exports.collect()
    }

    /// A member of a value that a file has evaluated.
    pub fn evaluate_member(
        &mut self,
        file: FileId,
        object: Resolved<'p>,
        name: &str,
    ) -> Resolved<'p> {
        let context = Context { file, owner: Owner::None, parameters: &[] };
        self.begin(|it| it.member(object, name, context))
    }

    /// What a function returns that a file calls.
    pub fn evaluate_call(
        &mut self,
        file: FileId,
        function: &DeclarationReference<'p>,
        arguments: &[Resolved<'p>],
    ) -> Resolved<'p> {
        let context = Context { file, owner: Owner::None, parameters: &[] };
        self.begin(|it| it.apply(function, arguments, None, context))
    }

    /// All exports of a file with their names (`ResolvedModule.getExports`).
    fn exports(&mut self, file: FileId, owner: Owner<'p>) -> Vec<(Name, Resolved<'p>)> {
        self.files.push(file);
        let names = self.project.exports(file).ordered_names();
        let exports = names.map(|name| {
            let value = self.export(file, name, owner, &mut &[][..]);
            (name.clone(), value.unwrap_or(Resolved::Undefined))
        });
        exports.collect()
    }

    /// The value of what needs itself. Nothing more is evaluated then: each part of it can need
    /// itself several times.
    #[cold]
    fn never_ends(&mut self) -> Resolved<'p> {
        self.is_circular = true;
        Resolved::Dynamic(None)
    }

    /// Evaluates something that is written elsewhere: a constant, or what a function returns.
    fn enter(&mut self, evaluate: impl FnOnce(&mut Self) -> Resolved<'p>) -> Resolved<'p> {
        if self.entered == MAX_ENTERED {
            return self.never_ends();
        }
        self.entered += 1;
        let value = evaluate(self);
        self.entered -= 1;
        value
    }

    fn value(&mut self, value: &Value, context: Context<'_, 'p>) -> Resolved<'p> {
        self.steps = self.steps.saturating_add(1);
        if self.depth > MAX_DEPTH && self.entered > 1 {
            return self.never_ends();
        }
        if self.is_circular || self.steps > MAX_STEPS || self.depth > MAX_DEPTH {
            return Resolved::Dynamic(None);
        }
        self.depth += 1;
        let value = self.visit(value, context);
        self.depth -= 1;
        value
    }

    fn visit(&mut self, value: &Value, context: Context<'_, 'p>) -> Resolved<'p> {
        match value {
            Value::Null => Resolved::Null,
            Value::Undefined => Resolved::Undefined,
            Value::Boolean(value) => Resolved::Boolean(*value),
            Value::Number(value) => Resolved::Number(*value),
            Value::String(value) => Resolved::String(value.to_name()),
            Value::EnumMember(member) => Resolved::EnumMember(Box::new(EnumMember {
                of: member.of.clone(),
                owner: context.owner,
                name: member.name.clone(),
                value: self.value(&member.value, context),
            })),
            Value::Array(values) => Resolved::List(self.list(values, context)),
            Value::Object(entries) => {
                let entries = entries.iter();
                let entries = entries.map(|(name, it)| (name.clone(), self.value(it, context)));
                Resolved::Object(entries.collect())
            }
            Value::Reference(referenced) => self.reference(referenced, context),
            Value::ModuleWithProviders(ng_module) => {
                let place = Some((context.file, ng_module.place.0));
                self.module_with_providers(ng_module, place, context)
            }
            Value::Open(operation) => self.operation(operation, context),
            Value::Function(function) => Resolved::Function(Box::new(FunctionValue {
                expression: (**function).clone(),
                file: context.file,
                owner: context.owner,
            })),
            Value::Spread(_) => Resolved::Dynamic(None),
            Value::Circular => self.never_ends(),
            Value::Dynamic(place) => Resolved::Dynamic(Some((context.file, place.0))),
        }
    }

    /// The elements of an array, or the arguments of a call.
    fn list(&mut self, values: &[Value], context: Context<'_, 'p>) -> Vec<Resolved<'p>> {
        let mut list = Vec::with_capacity(values.len());
        for value in values {
            let Value::Spread(spread) = value else {
                list.push(self.value(value, context));
                continue;
            };
            match self.value(&spread.value, context) {
                Resolved::List(values) => {
                    self.count(&values);
                    list.extend(values);
                }
                _ => list.push(Resolved::Dynamic(Some((context.file, spread.place.0)))),
            }
        }
        list
    }

    /// Counts values that were copied.
    fn count<T>(&mut self, values: &[T]) {
        let count = u32::try_from(values.len()).unwrap_or(u32::MAX);
        self.steps = self.steps.saturating_add(count);
    }

    fn operation(&mut self, operation: &Open, context: Context<'_, 'p>) -> Resolved<'p> {
        const DYNAMIC: Resolved<'_> = Resolved::Dynamic(None);
        match operation {
            Open::Parameter { index, name } => {
                let value = context.parameters.get(*index as usize);
                let mut value = value.cloned().unwrap_or(Resolved::Undefined);
                match (&mut value, name) {
                    (_, None) => {}
                    // `DynamicValue.fromDynamicInput`
                    (Resolved::Function(_), _) => return DYNAMIC,
                    // `Reference.addIdentifier`
                    (Resolved::Class(class), Some(name)) if !class.is_synthetic => {
                        class.identifiers.push((context.file, self.project.keep(name)));
                    }
                    (Resolved::Declaration(found), _) if !found.is_synthetic => {
                        found.named_in.push(context.file);
                    }
                    _ => {}
                }
                value
            }
            Open::Named { value, name, place } => {
                let mut value = self.value(value, context);
                self.name(&mut value, name, (context.file, place.0));
                value
            }
            Open::Member { object, name } => {
                let object = self.value(object, context);
                self.member(object, name, context)
            }
            Open::Element { object, key } => {
                let object = self.value(object, context);
                if matches!(object, Resolved::Dynamic(_)) {
                    return DYNAMIC;
                }
                match self.value(key, context) {
                    Resolved::String(name) => self.member(object, &name, context),
                    Resolved::Number(index) => self.indexed(object, index, context),
                    _ => DYNAMIC,
                }
            }
            Open::Call { function, arguments, place } => {
                let place = Some((context.file, place.0));
                match self.value(function, context) {
                    // Upstream only evaluates the arguments for a function that it can look into.
                    Resolved::Declaration(function) => {
                        let has_body = function.function.is_some_and(|it| it.returns.is_known());
                        let arguments =
                            if has_body { self.list(arguments, context) } else { Vec::new() };
                        self.apply(&function, &arguments, place, context)
                    }
                    Resolved::KnownFunction(object, name) => {
                        let arguments = self.list(arguments, context);
                        self.count(&arguments);
                        call_of_known_function(*object, &name, arguments)
                    }
                    _ => Resolved::Dynamic(place),
                }
            }
            Open::Conditional { test, yes, no } => {
                match operators::truth(&self.value(test, context)) {
                    Outcome::Known(true) => self.nested(yes, context),
                    Outcome::Known(false) => self.nested(no, context),
                    _ => DYNAMIC,
                }
            }
            Open::Unary { operator, value } => {
                known(operators::unary(*operator, &self.value(value, context)))
            }
            Open::Binary { first, operations } => {
                let mut value = self.value(first, context);
                for (operator, right) in operations {
                    let right = self.value(right, context);
                    value = known(operators::binary(*operator, &value, &right));
                }
                value
            }
            Open::Logical { is_and, left, right } => {
                let (left, right) = (self.nested(left, context), self.nested(right, context));
                match operators::takes_right(*is_and, &left, &right) {
                    Outcome::Known(true) => right,
                    Outcome::Known(false) => left,
                    _ => DYNAMIC,
                }
            }
            Open::Template { parts, end } => {
                let mut text = String::new();
                for (before, value) in parts {
                    text.push_str(before);
                    match operators::text(&self.value(value, context)) {
                        Outcome::Known(value) => text.push_str(&value),
                        _ => return DYNAMIC,
                    }
                }
                text.push_str(end);
                Resolved::String(Name::from(text))
            }
            Open::Object(properties) => {
                self.object(properties, context).map_or(DYNAMIC, Resolved::Object)
            }
            Open::ForwardRef(value) => self.forward_ref(value, context),
            Open::Argument { value, default } => match self.value(value, context) {
                Resolved::Undefined => self.value(default, context),
                value => value,
            },
            Open::Returned { value, ng_module } => match self.nested(value, context) {
                Resolved::Dynamic(_) => {
                    let place = Some((context.file, ng_module.place.0));
                    self.module_with_providers(ng_module, place, context)
                }
                value => value,
            },
            Open::ReturnType(function) => self.return_type(function, context),
            Open::ClassType(class) => match self.reference(class, context) {
                class @ Resolved::Class(_) => class,
                _ => DYNAMIC,
            },
            Open::Intersection(values) => {
                let mut values = values.iter().map(|value| self.value(value, context));
                let value = values.find(|value| match value {
                    Resolved::Dynamic(_) => false,
                    Resolved::Declaration(declaration) => !declaration.is_variable,
                    _ => true,
                });
                value.unwrap_or(DYNAMIC)
            }
        }
    }

    /// `forwardRef(() => value)`
    fn forward_ref(&mut self, value: &Value, context: Context<'_, 'p>) -> Resolved<'p> {
        if self.forward_refs == ForwardRefs::Dynamic {
            return Resolved::Dynamic(None);
        }
        let is_circular = self.is_circular;
        let mut value = self.nested(value, context);
        match &mut value {
            Resolved::Class(class) => class.is_synthetic = true,
            Resolved::Declaration(declaration) => declaration.is_synthetic = true,
            _ if self.forward_refs == ForwardRefs::Resolved => {}
            // Who asks can only keep in mind that it is a `forwardRef` if it is one of the above.
            _ => {
                self.is_circular = is_circular;
                return Resolved::Dynamic(None);
            }
        }
        value
    }

    /// The value of an expression that is a part of another one, where a function has no use.
    fn nested(&mut self, value: &Value, context: Context<'_, 'p>) -> Resolved<'p> {
        match self.value(value, context) {
            Resolved::Function(_) => Resolved::Dynamic(None),
            value => value,
        }
    }

    /// An object literal. `None` if one of its keys is not known.
    fn object(
        &mut self,
        properties: &[Property],
        context: Context<'_, 'p>,
    ) -> Option<Vec<(Name, Resolved<'p>)>> {
        let mut entries = Entries::default();
        for property in properties {
            match property {
                Property::Entry { key, value } => {
                    let Resolved::String(name) = self.value(key, context) else { return None };
                    entries.set(name, self.value(value, context));
                }
                Property::Spread(value) => {
                    let spread = match self.value(value, context) {
                        Resolved::Object(spread) => spread,
                        Resolved::Module { file, owner } => self.exports(file, owner),
                        _ => return None,
                    };
                    self.count(&spread);
                    for (name, value) in spread {
                        entries.set(name, value);
                    }
                }
            }
        }
        Some(entries.finish())
    }

    /// Names a value that its file already evaluated (`visitIdentifier`).
    fn name(&self, value: &mut Resolved<'p>, name: &Name, place: FilePlace) {
        let (file, range) = place;
        // The first identifier of an expression counts, and that is the narrowest.
        let is_first = |old: Option<FilePlace>| {
            old.is_none_or(|(of, old)| {
                of != file || (range.start >= old.start && range.end <= old.end)
            })
        };
        match value {
            Resolved::Class(class) if !class.is_synthetic => {
                class.identifiers.push((file, self.project.keep(name)));
                if is_first(class.place) {
                    class.place = Some(place);
                }
            }
            Resolved::Declaration(declaration) if !declaration.is_synthetic => {
                declaration.named_in.push(file);
                if is_first(declaration.place) {
                    declaration.place = Some(place);
                }
            }
            // `DynamicValue.fromDynamicInput`
            Resolved::Dynamic(_) | Resolved::Function(_) => {
                *value = Resolved::Dynamic(Some(place));
            }
            _ => {}
        }
    }

    /// Evaluates a name (`visitIdentifier`, `visitPropertyAccessExpression`, `visitTypeQuery`).
    fn reference(&mut self, referenced: &Referenced, context: Context<'_, 'p>) -> Resolved<'p> {
        let file = context.file;
        let place = (file, referenced.place.0);
        let mut value = self.follow(&referenced.symbol, context).unwrap_or(Resolved::Dynamic(None));
        match &mut value {
            Resolved::Class(class) => {
                if !class.is_synthetic {
                    if let Some(name) = self.identifier(file, referenced) {
                        class.place = Some(place);
                        class.identifiers.push((file, name));
                    } else if let Some(name) = self.member_of_namespace(file, &referenced.symbol) {
                        class.members.push((file, name));
                    }
                }
                class.is_synthetic |= referenced.is_forward;
            }
            Resolved::Declaration(declaration) => {
                if !declaration.is_synthetic && !declaration.is_global {
                    if self.identifier(file, referenced).is_some() {
                        declaration.place = Some(place);
                        declaration.named_in.push(file);
                    } else if self.member_of_namespace(file, &referenced.symbol).is_some() {
                        declaration.named_in.push(file);
                    }
                }
                declaration.is_synthetic |= referenced.is_forward;
            }
            // `DynamicValue.fromDynamicInput`
            Resolved::Dynamic(_) | Resolved::Function(_) => {
                return Resolved::Dynamic(Some(place));
            }
            _ => {}
        }
        value
    }

    /// What a name leads to. `None` if that is nothing: a module or an export that is not there.
    fn follow(&mut self, symbol: &SymbolRef, context: Context<'_, 'p>) -> Option<Resolved<'p>> {
        let Context { file, owner, .. } = context;
        let mut path = &*symbol.path;
        let mut value = match &symbol.root {
            Root::Class(index) => {
                let class = ClassId { file, index: *index };
                Resolved::Class(Reference { owner, ..Reference::to(class) })
            }
            Root::Declaration(name) => {
                let kind = self.project.declared(file, name)?;
                self.declaration(file, kind, owner, &mut path)
            }
            Root::Global(name) => global(file, name),
            Root::Ambient(name) => {
                let files = &mut self.files;
                match self.project.ambient(file, name, &mut |file| files.push(file)) {
                    Found::Symbol(symbol) => {
                        self.declaration(symbol.file, symbol.kind, owner, &mut path)
                    }
                    Found::Library | Found::Unknown => global(file, name),
                    Found::Nowhere => return None,
                }
            }
            Root::Alias(symbol) => {
                let files = &mut self.files;
                let visit = &mut |file| files.push(file);
                let symbol = self.project.aliased(file, symbol, visit)?;
                self.declaration(symbol.file, symbol.kind, owner, &mut path)
            }
            Root::TypeParameter(_) => return None,
            Root::Foreign(foreign) => {
                let origin = foreign.origin;
                self.files.push(origin.file);
                let name = &foreign.declaration.name;
                let kind = if name == ANONYMOUS {
                    SymbolKind::Module
                } else {
                    self.project.declared(origin.file, name)?
                };
                let owner = match self.project.owner(origin.owner) {
                    Owner::None => owner,
                    known => known,
                };
                self.declaration(origin.file, kind, owner, &mut path)
            }
            Root::Import(index) => {
                let record = self.project.record(file)?;
                let binding = record.imports.get(*index as usize)?;
                let files = &mut self.files;
                let visit = &mut |file| files.push(file);
                match self.project.instead_of_import(file, binding, visit) {
                    Some(own) => self.declaration(own.file, own.kind, owner, &mut path),
                    None => self.import(file, binding, owner, &mut path)?,
                }
            }
        };
        while let Some((name, rest)) = path.split_first() {
            path = rest;
            value = match value {
                Resolved::Module { file, owner } => {
                    self.export(file, name, owner, &mut path).unwrap_or(Resolved::Undefined)
                }
                value => self.member(value, name, context),
            };
        }
        Some(value)
    }

    /// What an import of a file binds, with as many of the members in `path` as are read from it at
    /// once.
    fn import(
        &mut self,
        file: FileId,
        binding: &'p ImportBinding,
        owner: Owner<'p>,
        path: &mut &[Name],
    ) -> Option<Resolved<'p>> {
        let target = self.project.module(file, binding.module)?;
        self.files.push(target);
        // `joinModuleContext`
        let specifier = self.project.record(file)?.modules[binding.module as usize].as_str();
        let is_known =
            matches!(owner, Owner::Module { specifier: known, .. } if known == specifier);
        let owner = if specifier.starts_with('.') || is_known {
            owner
        } else {
            Owner::Module { specifier, from: file }
        };
        let imported = binding.imported.as_ref();
        match imported.filter(|name| !self.project.is_all_of(target, name)) {
            Some(name) => self.export(target, name, owner, path),
            None => self.whole(target, owner),
        }
    }

    /// What `import * as ns` of a file is. `None` if that is no module.
    fn whole(&mut self, file: FileId, owner: Owner<'p>) -> Option<Resolved<'p>> {
        let symbol = self.project.whole(file, owner)?;
        self.files.push(symbol.file);
        Some(self.declaration(symbol.file, symbol.kind, owner, &mut &[][..]))
    }

    /// An export of a file, with as many of the members in `path` as are read from it at once.
    fn export(
        &mut self,
        file: FileId,
        name: &str,
        owner: Owner<'p>,
        path: &mut &[Name],
    ) -> Option<Resolved<'p>> {
        let module = Symbol { file, kind: SymbolKind::Module, owner };
        let files = &mut self.files;
        let symbol = self.project.exported(module, name, &mut |file| files.push(file))?;
        Some(self.declaration(symbol.file, symbol.kind, owner, path))
    }

    /// The value of a declaration (`visitDeclaration`). Of an object that its file knows, only the
    /// member is looked at that the path asks for.
    fn declaration(
        &mut self,
        file: FileId,
        kind: SymbolKind<'p>,
        owner: Owner<'p>,
        path: &mut &[Name],
    ) -> Resolved<'p> {
        let context = Context { file, owner, parameters: &[] };
        let declaration = match kind {
            SymbolKind::Class(class) => {
                return Resolved::Class(Reference { owner, ..Reference::to(class) });
            }
            SymbolKind::Module => {
                let is_json = self.project.record(file).is_some_and(|it| it.json.is_some());
                return if is_json {
                    Resolved::Dynamic(None)
                } else if self.project.is_block(file) {
                    let name = Name::from(ANONYMOUS);
                    Resolved::Declaration(Box::new(DeclarationReference::to(file, name, owner)))
                } else {
                    Resolved::Module { file, owner }
                };
            }
            SymbolKind::Declaration(declaration) => declaration,
            SymbolKind::Global(name) => return global(file, name),
            SymbolKind::Member(..) => return Resolved::Dynamic(None),
        };
        let reference = |function| {
            Resolved::Declaration(Box::new(DeclarationReference {
                is_variable: matches!(declaration.kind, DeclarationKind::Variable(_)),
                function,
                ..DeclarationReference::to(file, declaration.name.clone(), owner)
            }))
        };
        match &declaration.kind {
            DeclarationKind::Variable(value) => {
                let is_itself = matches!(value, Value::Reference(referenced)
                    if referenced.symbol.path.is_empty()
                        && matches!(&referenced.symbol.root, Root::Declaration(name)
                            if *name == declaration.name));
                if is_itself {
                    return reference(None);
                }
                let mut value = value;
                while let Value::Object(entries) = value
                    && let Some((name, rest)) = path.split_first()
                    && !has_open(value)
                {
                    *path = rest;
                    match entries.iter().find(|(known, _)| known == name) {
                        Some((_, member)) => value = member,
                        None => return Resolved::Undefined,
                    }
                }
                match self.variable(value, context) {
                    // A constant with a type that is no value is a reference to itself.
                    Resolved::Dynamic(_) if self.is_declaration_file(file) => reference(None),
                    value => value,
                }
            }
            DeclarationKind::Enum(members) => {
                // Upstream has all members or none, and one of them can need another one.
                let needs_all = members.iter().any(|(_, value)| has_open(value));
                if let Some((name, rest)) = path.split_first()
                    && !needs_all
                {
                    *path = rest;
                    let member = members.iter().find(|(known, _)| known == name);
                    return member
                        .map_or(Resolved::Undefined, |(_, value)| self.value(value, context));
                }
                self.unless_in(members.as_ptr().cast(), |it| {
                    let members = members.iter();
                    let members =
                        members.map(|(name, value)| (name.clone(), it.value(value, context)));
                    Resolved::Object(members.collect())
                })
            }
            DeclarationKind::Function(function) => reference(Some(&**function)),
            DeclarationKind::Entity(entity) => {
                let files = &mut self.files;
                let found = entity.symbol.as_ref().and_then(|symbol| {
                    self.project.aliased(file, symbol, &mut |file| files.push(file))
                });
                let is_it = |name: &Name| *name == entity.name;
                let class = match found {
                    Some(Symbol { kind: SymbolKind::Member(class, _), .. }) => {
                        Reference { owner, ..Reference::to(class) }
                    }
                    Some(found) => return self.declaration(found.file, found.kind, owner, path),
                    None => match self.value(&entity.object, context) {
                        Resolved::Class(class) => class,
                        Resolved::Object(entries)
                            if entries.iter().any(|(name, _)| is_it(name)) =>
                        {
                            return reference(None);
                        }
                        _ => return Resolved::Dynamic(None),
                    },
                };
                let statics = &self.project.incomplete_class(class.class).statics;
                match statics.iter().find(|(name, _)| is_it(name)) {
                    Some((_, StaticMember::Method(_))) => {
                        self.static_member(&class, &entity.name, context)
                    }
                    Some(_) => {
                        self.files.push(class.class.file);
                        reference(None)
                    }
                    None => Resolved::Dynamic(None),
                }
            }
            DeclarationKind::Class(_)
            | DeclarationKind::Type
            | DeclarationKind::Namespace(_)
            | DeclarationKind::Property(_) => reference(None),
        }
    }

    /// Evaluates the value of a variable or static property.
    fn variable(&mut self, value: &'p Value, context: Context<'_, 'p>) -> Resolved<'p> {
        self.unless_in(std::ptr::from_ref(value), |it| it.value(value, context))
    }

    /// Evaluates a declaration, unless that is being evaluated.
    fn unless_in(
        &mut self,
        address: *const Value,
        evaluate: impl FnOnce(&mut Self) -> Resolved<'p>,
    ) -> Resolved<'p> {
        if self.path.contains(&address) {
            return self.never_ends();
        }
        self.path.push(address);
        let value = self.enter(evaluate);
        self.path.pop();
        value
    }

    /// A member of a value (`accessHelper`).
    fn member(
        &mut self,
        object: Resolved<'p>,
        name: &str,
        context: Context<'_, 'p>,
    ) -> Resolved<'p> {
        match object {
            Resolved::Object(entries) => {
                let entry = entries.into_iter().find(|(key, _)| key == name);
                entry.map_or(Resolved::Undefined, |(_, value)| value)
            }
            Resolved::Module { file, owner } => {
                self.export(file, name, owner, &mut &[][..]).unwrap_or(Resolved::Undefined)
            }
            #[expect(clippy::cast_precision_loss, reason = "no array is that long")]
            Resolved::List(values) if name == "length" => Resolved::Number(values.len() as f64),
            Resolved::List(_) if matches!(name, "slice" | "concat") => {
                Resolved::KnownFunction(Box::new(object), Name::from(name))
            }
            Resolved::String(_) if name == "concat" => {
                Resolved::KnownFunction(Box::new(object), Name::from(name))
            }
            Resolved::Class(class) => self.static_member(&class, name, context),
            Resolved::Circular => self.never_ends(),
            _ => Resolved::Dynamic(None),
        }
    }

    fn static_member(
        &mut self,
        class: &Reference<'p>,
        name: &str,
        context: Context<'_, 'p>,
    ) -> Resolved<'p> {
        let ClassId { file, index } = class.class;
        self.files.push(file);
        let statics = &self.project.incomplete_class(class.class).statics;
        let Some((_, member)) = statics.iter().find(|(known, _)| known == name) else {
            return Resolved::Undefined;
        };
        let function = match member {
            // It is evaluated in the context of the access.
            StaticMember::Property(value) => {
                return self.variable(value, Context { file, parameters: &[], ..context });
            }
            StaticMember::Method(function) => Some(&**function),
            StaticMember::Declared => None,
        };
        let owner = if class.owner == Owner::None { context.owner } else { class.owner };
        Resolved::Declaration(Box::new(DeclarationReference {
            class: Some(index),
            function,
            ..DeclarationReference::to(file, Name::from(name), owner)
        }))
    }

    /// `object[index]`
    fn indexed(
        &mut self,
        object: Resolved<'p>,
        index: f64,
        context: Context<'_, 'p>,
    ) -> Resolved<'p> {
        match object {
            Resolved::List(values) if index.fract() == 0.0 => {
                let value = array_index(index).and_then(|place| values.into_iter().nth(place));
                value.unwrap_or(Resolved::Undefined)
            }
            Resolved::List(_) => Resolved::Dynamic(None),
            object => {
                let name =
                    oxc_angular_compiler::component::metadata_reader::number_to_string(index);
                self.member(object, &name, context)
            }
        }
    }

    /// What a function returns (`visitFunctionBody`).
    fn apply(
        &mut self,
        function: &DeclarationReference<'p>,
        arguments: &[Resolved<'p>],
        place: Option<FilePlace>,
        context: Context<'_, 'p>,
    ) -> Resolved<'p> {
        let Some(record) = function.function else { return Resolved::Dynamic(place) };
        let returned = &record.returns;
        let file = function.file;
        let mut parameters: Vec<Resolved<'p>> = Vec::with_capacity(returned.parameters.len());
        for (index, parameter) in returned.parameters.iter().enumerate() {
            let value = if parameter.is_rest {
                Resolved::List(arguments.get(index..).unwrap_or_default().to_vec())
            } else {
                match (arguments.get(index), &parameter.default) {
                    (None | Some(Resolved::Undefined), Some(default)) => {
                        self.value(default, Context { file, parameters: &parameters, ..context })
                    }
                    (value, _) => value.cloned().unwrap_or(Resolved::Undefined),
                }
            };
            parameters.push(value);
        }
        let body = Context { file, parameters: &parameters, ..context };
        let value = self.enter(|it| it.nested(&returned.value, body));
        match (value, &returned.ng_module) {
            (Resolved::Dynamic(_), Some(ng_module)) => {
                // Only what a function without a body returns is known by the module of the function.
                let is_foreign = self.modules_with_providers == ModulesWithProviders::Known
                    && self.is_declaration_file(file);
                let has_owner = is_foreign && function.owner != Owner::None;
                let owner = if has_owner { function.owner } else { context.owner };
                let context = Context { file, owner, parameters: &[] };
                self.module_with_providers(ng_module, place, context)
            }
            (Resolved::Dynamic(_), None) => Resolved::Dynamic(place),
            (value, _) => value,
        }
    }

    /// The NgModule of a `ModuleWithProviders` (`createModuleWithProvidersResolver`).
    fn module_with_providers(
        &mut self,
        ng_module: &Referenced,
        place: Option<FilePlace>,
        context: Context<'_, 'p>,
    ) -> Resolved<'p> {
        match self.modules_with_providers {
            ModulesWithProviders::Unknown => Resolved::Dynamic(place),
            ModulesWithProviders::Type => self.reference(ng_module, context),
            // Only a type of a declaration file can be `import("module").X` (`typeNodeToValueExpr`).
            ModulesWithProviders::Known if self.is_type_import(context.file, &ng_module.symbol) => {
                Resolved::Dynamic(place)
            }
            ModulesWithProviders::Known => {
                let mut value = self.reference(ng_module, context);
                if let Resolved::Class(class) = &mut value {
                    class.is_synthetic = true;
                }
                Resolved::ModuleWithProviders(Box::new(value), place)
            }
        }
    }

    /// `ReturnType<typeof function>` (`visitTypeReference`).
    fn return_type(&mut self, function: &Referenced, context: Context<'_, 'p>) -> Resolved<'p> {
        if self.modules_with_providers == ModulesWithProviders::Type
            && let Resolved::Declaration(function) = self.reference(function, context)
            && let Some(record) = function.function
            && let Some(ng_module) = &record.returns.ng_module
        {
            let context = Context { file: function.file, parameters: &[], ..context };
            return self.reference(ng_module, context);
        }
        Resolved::Dynamic(Some((context.file, function.place.0)))
    }

    /// The name that a file has for what an expression in it names.
    fn identifier(&self, file: FileId, referenced: &Referenced) -> Option<&'p str> {
        let record = self.project.record(file)?;
        if let Some(name) = &referenced.named_by {
            let declaration = record.declaration(name);
            // It can be a parameter too.
            let parameter = || self.project.keep(name);
            return Some(declaration.map_or_else(parameter, |it| it.name.as_str()));
        }
        if !referenced.symbol.path.is_empty() {
            return None;
        }
        match &referenced.symbol.root {
            Root::Class(index) => record.classes.get(*index as usize).map(|class| &*class.name),
            Root::Declaration(name) => record.declaration(name).map(|it| it.name.as_str()),
            Root::Import(index) => {
                let import = record.imports.get(*index as usize)?;
                Some(&*import.local).filter(|name| !name.is_empty())
            }
            Root::Ambient(name) => Some(self.project.keep(name)),
            Root::Global(_) | Root::Alias(_) | Root::TypeParameter(_) | Root::Foreign(_) => None,
        }
    }

    /// `ns.name`, for an `import * as ns`, if it can be written somewhere else in the file
    /// (`Reference.addExpression`).
    fn member_of_namespace(&self, file: FileId, symbol: &SymbolRef) -> Option<&'p str> {
        let version = self.project.options().angular_version;
        let (Root::Import(import), [name]) = (&symbol.root, &*symbol.path) else { return None };
        if version.is_some_and(|version| !version.names_namespace_members()) {
            return None;
        }
        let record = self.project.record(file).filter(|file| !file.is_declaration_file)?;
        let import = record.imports.get(*import as usize)?;
        let is_namespace = import.imported.is_none();
        is_namespace.then(|| self.project.keep(&format!("{}.{name}", import.local)))
    }

    fn is_type_import(&self, file: FileId, symbol: &SymbolRef) -> bool {
        let Root::Import(import) = symbol.root else { return false };
        let import = self.project.record(file).and_then(|file| file.imports.get(import as usize));
        import.is_some_and(|import| import.local.is_empty())
    }

    fn is_declaration_file(&self, file: FileId) -> bool {
        self.project.record(file).is_some_and(|file| file.is_declaration_file)
    }
}

/// Something that a library of TypeScript declares, or that nobody knows.
fn global<'p>(file: FileId, name: &str) -> Resolved<'p> {
    Resolved::Declaration(Box::new(DeclarationReference {
        is_global: true,
        is_variable: true,
        ..DeclarationReference::to(file, Name::from(name), Owner::Ambient)
    }))
}

fn known<'p>(
    value: Outcome<oxc_angular_compiler::component::metadata_reader::Primitive>,
) -> Resolved<'p> {
    match value {
        Outcome::Known(value) => match from_primitive(value) {
            Value::Null => Resolved::Null,
            Value::Undefined => Resolved::Undefined,
            Value::Boolean(value) => Resolved::Boolean(value),
            Value::Number(value) => Resolved::Number(value),
            Value::String(value) => Resolved::String(value.to_name()),
            _ => Resolved::Dynamic(None),
        },
        Outcome::Open | Outcome::Dynamic => Resolved::Dynamic(None),
    }
}

/// `array.slice()`, `array.concat(...)` and `string.concat(...)`.
fn call_of_known_function<'p>(
    object: Resolved<'p>,
    name: &str,
    arguments: Vec<Resolved<'p>>,
) -> Resolved<'p> {
    match object {
        Resolved::List(values) if name == "slice" && arguments.is_empty() => Resolved::List(values),
        Resolved::List(mut values) if name == "concat" => {
            for argument in arguments {
                match argument {
                    Resolved::List(more) => values.extend(more),
                    Resolved::Function(_) => values.push(Resolved::Dynamic(None)),
                    argument => values.push(argument),
                }
            }
            Resolved::List(values)
        }
        Resolved::String(text) => {
            let mut text = text.to_string();
            for argument in &arguments {
                match operators::text(argument) {
                    Outcome::Known(argument) => text.push_str(&argument),
                    _ => return Resolved::Dynamic(None),
                }
            }
            Resolved::String(Name::from(text))
        }
        _ => Resolved::Dynamic(None),
    }
}

impl Evaluated for Resolved<'_> {
    fn operand(&self) -> Operand<'_, Self> {
        match self {
            Self::Null => Operand::Null,
            Self::Undefined => Operand::Undefined,
            Self::Boolean(value) => Operand::Boolean(*value),
            Self::Number(value) => Operand::Number(*value),
            Self::String(value) => Operand::String(value),
            Self::List(values) => Operand::List(values),
            Self::EnumMember(member) => Operand::EnumMember(&member.value),
            Self::Object(_)
            | Self::Module { .. }
            | Self::KnownFunction(..)
            | Self::Class(_)
            | Self::Declaration(_)
            | Self::ModuleWithProviders(..) => Operand::Object,
            Self::Function(_) | Self::Dynamic(_) | Self::Circular => Operand::Dynamic,
        }
    }
}

impl Resolved<'_> {
    /// The type of the value for an error (`describeResolvedType`). Of the values in it `depth`
    /// levels are described.
    pub fn describe(&self, project: &Project, depth: u32) -> String {
        match self {
            Self::Null => "null".to_owned(),
            Self::Undefined => "undefined".to_owned(),
            Self::Boolean(_) => "boolean".to_owned(),
            Self::Number(_) => "number".to_owned(),
            Self::String(_) => "string".to_owned(),
            Self::EnumMember(member) => member.of.to_string(),
            Self::Class(class) => project.incomplete_class(class.class).name.to_string(),
            Self::Declaration(declaration) => declaration.name.to_string(),
            Self::Module { .. } => "(module)".to_owned(),
            Self::KnownFunction(..) => "Function".to_owned(),
            Self::List(_) if depth == 0 => "Array".to_owned(),
            Self::List(values) => {
                let values = values.iter().map(|value| value.describe(project, depth - 1));
                format!("[{}]", values.collect::<Vec<_>>().join(", "))
            }
            Self::Object(_) if depth == 0 => "object".to_owned(),
            Self::Object(entries) if entries.is_empty() => "{}".to_owned(),
            Self::Object(entries) => {
                let entries = entries.iter().map(|(name, value)| {
                    let is_plain = |c: char| c.is_ascii_alphanumeric() || c == '_';
                    let value = value.describe(project, depth - 1);
                    if !name.is_empty() && name.chars().all(is_plain) {
                        format!("{name}: {value}")
                    } else {
                        format!("'{}': {value}", name.replace('\'', "\\'"))
                    }
                });
                format!("{{ {} }}", entries.collect::<Vec<_>>().join("; "))
            }
            Self::ModuleWithProviders(..) => "unknown".to_owned(),
            Self::Function(_) | Self::Dynamic(_) | Self::Circular => {
                "(not statically analyzable)".to_owned()
            }
        }
    }
}
