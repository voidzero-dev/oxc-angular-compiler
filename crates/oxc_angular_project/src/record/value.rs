//! Values of metadata, as far as the file that has them decides.

use oxc_angular_binder::offsets::SourceRange;

use super::{Name, Place};
use crate::ids::FileId;

/// What an expression is, evaluated with what its file knows (upstream's `ResolvedValue`).
///
/// What comes from another file is a [`Value::Reference`] or [`Value::Call`]: the registry
/// evaluates the rest from the record of that file. This is enough for all that names classes:
/// `imports`, `declarations`, `exports`, `hostDirectives`, `extends`, and constants that these
/// lists are made of. It is not enough for an expression that computes with an imported value, such as
/// `FLAG ? [A] : []`: it is [`Value::Pending`], and so is a string made with one.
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
    String(Name),
    /// An array, or a tuple type.
    Array(Box<[Value]>),
    /// `...value` in an array, with an array of another file.
    Spread(Box<Expression>),
    /// An object literal, in the order of its keys.
    Object(Box<[(Name, Value)]>),
    /// A member of an enum of this file (`EnumValue`).
    EnumMember {
        /// The enum.
        of: Name,
        /// The member.
        name: Name,
        /// Its value.
        value: Box<Value>,
    },
    /// A class or something of another file, that an expression names.
    Reference(Box<Referenced>),
    /// What a function or static method returns that is called without a value of this file:
    /// `LibModule.forRoot(config)`.
    Call(Box<Referenced>),
    /// The NgModule of a `ModuleWithProviders<T>`: what a function of this type returns. Upstream's
    /// reference to it is synthetic, because no expression names the class.
    ModuleWithProviders(Box<Referenced>),
    /// Something computed with a value of another file. The class that has it is read again when
    /// it is asked for; see [`ClassRecord::is_pending`](super::ClassRecord::is_pending).
    Pending,
    /// An expression that cannot be evaluated (`DynamicValue`).
    Dynamic(Place),
    /// An expression that needs its own value, as in `const LIST = [...LIST]`. Upstream overflows
    /// its stack there. It is never a part of another value.
    Circular,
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
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Referenced {
    /// What it names.
    pub symbol: SymbolRef,
    /// The identifier or property access.
    pub place: Place,
    /// Whether it is in a `forwardRef`.
    pub is_forward: bool,
}

/// Something that a file refers to: a class, constant, function or type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SymbolRef {
    /// What the first name is.
    pub root: Root,
    /// The members that are read from it: `X` in `ns.X`, `forRoot` in `LibModule.forRoot`. A
    /// constant of this file that stands for it is followed already.
    pub path: Box<[Name]>,
}

/// What a name in a file is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Root {
    /// A class of this file, as its place in [`FileRecord::classes`](super::FileRecord::classes).
    Class(u32),
    /// Something else that this file declares at its top level.
    Declaration(Name),
    /// What an import binds, as its place in [`FileRecord::imports`](super::FileRecord::imports).
    Import(u32),
    /// A name that the file neither declares nor imports.
    Global(Name),
    /// A type parameter of the class. Only in a type.
    TypeParameter(Name),
    /// Something that another file declares. Not in the record that is made from a file: only in
    /// a class that was completed with the values of other files.
    Foreign {
        /// The file.
        file: FileId,
        /// The name there.
        name: Name,
        /// The specifier it was reached by, if upstream would know it by one
        /// (`bestGuessOwningModule`).
        specifier: Option<Name>,
    },
}

impl SymbolRef {
    /// A name without members.
    pub fn new(root: Root) -> Self {
        Self { root, path: Box::default() }
    }
}

impl Value {
    /// A reference to a name.
    pub fn reference(root: Root, place: SourceRange) -> Self {
        let symbol = SymbolRef::new(root);
        Self::Reference(Box::new(Referenced {
            symbol,
            place: super::Local(place),
            is_forward: false,
        }))
    }
}
