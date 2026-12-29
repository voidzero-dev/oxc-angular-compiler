//! Values of metadata, as far as the file that has them decides.

use std::ops::Deref;
use std::sync::Arc;

use oxc_angular_binder::offsets::SourceRange;
use oxc_ast::ast::{BinaryOperator, UnaryOperator};

use super::{Declaration, DeclarationKind, FunctionRecord, Name, Place, TransformParameter};
use crate::ids::FileId;

/// What an expression is, evaluated with what its file knows (upstream's `ResolvedValue`).
///
/// Upstream evaluates an expression through all files. A record is made from one, so what other
/// files decide is left open: a [`Value::Reference`] to an import or to a name that the file does not
/// have, or a [`Value::Open`] operation on one. Nothing is lost: the [evaluator](crate::evaluator)
/// goes on from there with the records of the other files, and never needs the text again. Two values
/// are equal if this gives the same for them, whatever the other files have.
#[derive(Clone, Debug, PartialEq)]
pub enum Value {
    /// `null`.
    Null,
    /// `undefined`.
    Undefined,
    /// A boolean.
    Boolean(bool),
    /// A number.
    Number(f64),
    /// A string.
    String(Text),
    /// An array, or a tuple type.
    Array(Box<[Value]>),
    /// `...value` in an array or in the arguments of a call, with an array of another file.
    Spread(Box<Expression>),
    /// An object literal, in the order of its keys.
    Object(Box<[(Name, Value)]>),
    /// A member of an enum of this file.
    EnumMember(Box<EnumValue>),
    /// A class or something of another file, that an expression names.
    Reference(Box<Referenced>),
    /// The NgModule of a `ModuleWithProviders<T>`: what a function of this type returns. Upstream's
    /// reference to it is synthetic, because no expression names the class.
    ModuleWithProviders(Box<Referenced>),
    /// An operation on something that another file, or the caller of a function, decides.
    Open(Box<Open>),
    /// An arrow function or function expression: a `DynamicValue`, but one whose node can be the
    /// `transform` of an input. Only where nothing is between it and the object or argument that
    /// has it: a name of it is only dynamic.
    Function(Box<FunctionExpression>),
    /// An expression that cannot be evaluated (`DynamicValue`).
    Dynamic(Place),
    /// An expression that needs its own value, as in `const LIST = [...LIST]`. Upstream overflows
    /// its stack there. It is all of the value, or something in an [`Open`] operation that upstream
    /// may not evaluate, such as `no` in `imported ? yes : no`.
    Circular,
}

/// The string that a [`Value`] is. The values of a file have those of its constants in them, so a
/// long string can be in many of them. It is there once.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Text(TextStorage);

/// The length alone decides which one it is.
#[derive(Clone, Debug, PartialEq, Eq)]
enum TextStorage {
    Short(Name),
    Shared(Arc<str>),
}

impl Text {
    /// From how many bytes on it is shared.
    const SHARED: usize = 128;

    /// The string.
    pub fn as_str(&self) -> &str {
        self
    }

    /// The string as a name.
    pub fn to_name(&self) -> Name {
        match &self.0 {
            TextStorage::Short(text) => text.clone(),
            TextStorage::Shared(text) => Name::from(&**text),
        }
    }

    /// The string if it is shared with all copies of this value.
    pub(crate) fn shared(&self) -> Option<&Arc<str>> {
        match &self.0 {
            TextStorage::Short(_) => None,
            TextStorage::Shared(text) => Some(text),
        }
    }
}

impl From<Arc<str>> for Text {
    fn from(text: Arc<str>) -> Self {
        if text.len() < Self::SHARED { Self::from(&*text) } else { Self(TextStorage::Shared(text)) }
    }
}

impl From<&str> for Text {
    fn from(text: &str) -> Self {
        Self(if text.len() < Self::SHARED {
            TextStorage::Short(Name::from(text))
        } else {
            TextStorage::Shared(Arc::from(text))
        })
    }
}

impl From<String> for Text {
    fn from(text: String) -> Self {
        Self::from(text.as_str())
    }
}

impl From<Name> for Text {
    fn from(text: Name) -> Self {
        if text.len() < Self::SHARED {
            Self(TextStorage::Short(text))
        } else {
            Self::from(text.as_str())
        }
    }
}

impl Deref for Text {
    type Target = str;

    fn deref(&self) -> &str {
        match &self.0 {
            TextStorage::Short(text) => text,
            TextStorage::Shared(text) => text,
        }
    }
}

/// A member of an enum (`EnumValue`).
#[derive(Clone, Debug, PartialEq)]
pub struct EnumValue {
    /// The enum.
    pub of: Name,
    /// The member.
    pub name: Name,
    /// Its value.
    pub value: Value,
}

/// An operation that waits for a value. Its operands are evaluated as far as the file goes.
#[derive(Clone, Debug, PartialEq)]
pub enum Open {
    /// A parameter of the function whose [`Returned`] this is in.
    Parameter {
        /// Its place among the parameters.
        index: u32,
        /// The name that reads it, which the file then has for its value. `None` for `{ name }`,
        /// which also keeps a [`Value::Function`].
        name: Option<Name>,
    },
    /// A variable or parameter of this file with an open value, which the file then has a name for
    /// (`Reference.addIdentifier`). Only for a value that can be a class or a function.
    Named {
        /// The value.
        value: Value,
        /// The first name that it has here.
        name: Name,
        /// The identifier.
        place: Place,
    },
    /// `object.name`. If the object is an import, it is a [`Value::Reference`] with a path. Also
    /// `[..].concat` and `''.concat` (`KnownFn`).
    Member {
        /// The object.
        object: Value,
        /// The member.
        name: Name,
    },
    /// `object[key]`
    Element {
        /// The object.
        object: Value,
        /// The key.
        key: Value,
    },
    /// `function(...arguments)`
    Call {
        /// The function.
        function: Value,
        /// The arguments, with a [`Value::Spread`] for one whose number is not known.
        arguments: Box<[Value]>,
        /// The call.
        place: Place,
    },
    /// `test ? yes : no`
    Conditional {
        /// The condition.
        test: Value,
        /// The value if it is true.
        yes: Value,
        /// The value if it is not.
        no: Value,
    },
    /// `-value` and the like.
    Unary {
        /// The operator.
        operator: UnaryOperator,
        /// The operand.
        value: Value,
    },
    /// `first + second` and the like, with all operations whose left operand is one before: a sum can
    /// have thousands of operands.
    Binary {
        /// The first operand.
        first: Value,
        /// The operators, each with its right operand.
        operations: Box<[(BinaryOperator, Value)]>,
    },
    /// `left && right` or `left || right`
    Logical {
        /// Whether it is `&&`.
        is_and: bool,
        /// The first operand.
        left: Value,
        /// The second operand.
        right: Value,
    },
    /// `text${value}text${value}end`
    Template {
        /// The values, each with the text before it.
        parts: Box<[(Name, Value)]>,
        /// The text after the last one.
        end: Name,
    },
    /// An object literal whose keys are not all known.
    Object(Box<[Property]>),
    /// `forwardRef(() => value)`
    ForwardRef(Value),
    /// The value of an argument or, if that is `undefined`, the default of the parameter.
    Argument {
        /// The argument.
        value: Value,
        /// The default.
        default: Value,
    },
    /// What a function returns that has the type `ModuleWithProviders<T>`: a
    /// [`Value::ModuleWithProviders`] if the value of its body is dynamic.
    Returned {
        /// The value of the body.
        value: Value,
        /// The NgModule.
        ng_module: Referenced,
    },
    /// `ReturnType<typeof function>`: the NgModule, if the type of the function has one.
    ReturnType(Referenced),
    /// A name in a type: the class, if it is one.
    ClassType(Referenced),
    /// `A & B`: the first one with a value.
    Intersection(Box<[Value]>),
}

/// A part of an object literal.
#[derive(Clone, Debug, PartialEq)]
pub enum Property {
    /// `[key]: value`
    Entry {
        /// The name, or an expression.
        key: Value,
        /// The value.
        value: Value,
    },
    /// `...value`
    Spread(Value),
}

/// An arrow function or function expression.
#[derive(Clone, Debug, PartialEq)]
pub struct FunctionExpression {
    /// Where it is.
    pub place: Place,
    /// Its parameter as the `transform` of an input.
    pub transform: TransformParameter,
    /// The file that has it, if that is not the one of the value. Only in a class that was
    /// completed with the values of other files.
    pub origin: Option<ForeignFile>,
}

/// What another file declares, and how it is known.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ForeignFile {
    /// The file.
    pub file: FileId,
    /// The specifier it was reached by, if upstream would know it by one (`bestGuessOwningModule`).
    pub owner: Option<OwningModule>,
}

/// An absolute specifier of a file (`OwningModule`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct OwningModule {
    /// The file (`resolutionContext`).
    pub from: FileId,
    /// The specifier, as its place in [`FileRecord::modules`](super::FileRecord::modules).
    pub module: u32,
}

/// What the call of a function gives (`FunctionDefinition`, as far as `visitFunctionBody` needs it).
#[derive(Clone, Debug, PartialEq)]
pub struct Returned {
    /// The value of a body that is one `return`. The parameters in it are [`Open::Parameter`]s.
    pub value: Value,
    /// The parameters, if the value depends on them. A `this` parameter is one of them, as for
    /// TypeScript.
    pub parameters: Box<[Parameter]>,
    /// The NgModule, if the function has the type `ModuleWithProviders<T>`.
    pub ng_module: Option<Box<Referenced>>,
}

/// A parameter of a function.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Parameter {
    /// The value if there is no argument.
    pub default: Option<Value>,
    /// Whether it has all the other arguments.
    pub is_rest: bool,
}

/// The value of a property of a decorator, with the expression that upstream reports errors at.
#[derive(Clone, Debug, PartialEq)]
pub struct Expression {
    /// The value.
    pub value: Value,
    /// The expression.
    pub place: Place,
}

/// A name in an expression.
#[derive(Clone, Debug, PartialEq)]
pub struct Referenced {
    /// What it names.
    pub symbol: SymbolRef,
    /// The identifier or property access.
    pub place: Place,
    /// The variable or parameter of this file that is its first name here, for a member of an
    /// import: `X` for `const X = ns.X`. Anything else has a name of its own, but for `ns.X` itself
    /// (`Reference.getIdentityIn`).
    pub named_by: Option<Name>,
    /// Whether it is in a `forwardRef`. Upstream's reference to it is synthetic.
    pub is_forward: bool,
}

/// Something that a file refers to: a class, constant, function or type.
#[derive(Clone, Debug, PartialEq)]
pub struct SymbolRef {
    /// What the first name is.
    pub root: Root,
    /// The members that are read from it: `X` in `ns.X`, `forRoot` in `LibModule.forRoot`. A
    /// constant of this file that stands for it is followed already.
    pub path: Box<[Name]>,
}

/// What a name in a file is.
#[derive(Clone, Debug, PartialEq)]
pub enum Root {
    /// A class of this file, as its place in [`FileRecord::classes`](super::FileRecord::classes).
    Class(u32),
    /// Something else that this file declares at its top level.
    Declaration(Name),
    /// What an import binds, as its place in [`FileRecord::imports`](super::FileRecord::imports).
    Import(u32),
    /// A name of TypeScript's library, or of something that is declared in a function. In a type also
    /// any other name that the file neither declares nor imports.
    Global(Name),
    /// A name that the file neither declares nor imports. What it is the files say that declare
    /// something for all, see [`Host::global_declaration`](crate::host::Host::global_declaration).
    Ambient(Name),
    /// What `import A = ns.B` names, which starts with an import or an [`Ambient`](Self::Ambient)
    /// name: a declaration, and not the member of a value.
    Alias(Box<SymbolRef>),
    /// A type parameter of the class. Only in a type.
    TypeParameter(Name),
    /// Something that another file declares. Not in the record that is made from a file: only in a
    /// class that was completed with the values of other files.
    Foreign(Box<Foreign>),
}

/// What another file declares, for a file that need not import it itself.
#[derive(Clone, Debug, PartialEq)]
pub struct Foreign {
    /// The file, and how it is known.
    pub origin: ForeignFile,
    /// What it is there. Of a function it has what decides whether it can transform an input.
    pub declaration: Declaration,
    /// Whether the file has a name for it (`Reference.getExpressionIn`).
    pub is_named: bool,
}

impl Foreign {
    /// A function as the `transform` of an input.
    pub fn function(
        origin: ForeignFile,
        name: Name,
        transform: TransformParameter,
        is_named: bool,
    ) -> Self {
        let function = FunctionRecord { returns: Returned::unknown(), transform };
        let kind = DeclarationKind::Function(Box::new(function));
        Self { origin, declaration: Declaration { name, kind }, is_named }
    }
}

impl Root {
    /// Whether other files decide what it is.
    pub fn is_open(&self) -> bool {
        matches!(self, Self::Import(_) | Self::Ambient(_) | Self::Alias(_))
    }
}

impl SymbolRef {
    /// A name without members.
    pub fn new(root: Root) -> Self {
        Self { root, path: Box::default() }
    }
}

impl Returned {
    /// What a function returns of which nothing is known.
    pub fn unknown() -> Self {
        Self { value: Value::UNKNOWN, parameters: Box::default(), ng_module: None }
    }

    /// Whether the body is one `return`. Upstream does not look into another function.
    pub fn is_known(&self) -> bool {
        self.value != Value::UNKNOWN
    }
}

impl Value {
    /// A dynamic value without a place of its own. The expression around it gives it one.
    pub const UNKNOWN: Self = Self::Dynamic(super::Local(SourceRange { start: 0, end: 0 }));

    /// Whether it cannot be evaluated.
    pub fn is_dynamic(&self) -> bool {
        matches!(self, Self::Dynamic(_) | Self::Function(_))
    }

    /// A reference to a name.
    pub fn reference(root: Root, place: SourceRange) -> Self {
        let symbol = SymbolRef::new(root);
        Self::Reference(Box::new(Referenced {
            symbol,
            place: super::Local(place),
            named_by: None,
            is_forward: false,
        }))
    }
}
