//! The operators of the evaluator.
//!
//! Owner: sources. Ported from `@angular/compiler-cli`, `src/ngtsc/partial_evaluator/src/interpreter.ts`
//! (`BINARY_OPERATORS`, `UNARY_OPERATORS`, `literal`). What they make of primitive values is that of
//! `oxc_angular_compiler`.
//!
//! An expression is evaluated in two steps: with what its file knows when the record of that is
//! made ([`Value`]), and through the other files when somebody needs it ([`Resolved`]). Both ask
//! this module, so an operator means the same for a constant of the file and an imported one.
//!
//! [`Value`]: crate::record::Value
//! [`Resolved`]: crate::evaluator::Resolved

use oxc_angular_compiler::component::metadata_reader::{
    Primitive, evaluate_binary, evaluate_unary,
};
use oxc_ast::ast::{BinaryOperator, UnaryOperator};
use rustc_hash::FxHashMap;

use crate::record::Name;

/// What an operator needs to know of a value.
pub enum Operand<'v, V> {
    /// `null`.
    Null,
    /// `undefined`.
    Undefined,
    /// A boolean.
    Boolean(bool),
    /// A number.
    Number(f64),
    /// A string.
    String(&'v str),
    /// An array.
    List(&'v [V]),
    /// A member of an enum, with its value.
    EnumMember(&'v V),
    /// Another object: a map, a module, or something with a declaration.
    Object,
    /// Another file decides what it is.
    Open,
    /// It cannot be evaluated.
    Dynamic,
}

/// A value of the evaluator.
pub trait Evaluated: Sized {
    /// The value for an operator.
    fn operand(&self) -> Operand<'_, Self>;
}

/// What an operator gives.
#[derive(Clone, Debug, PartialEq)]
pub enum Outcome<T> {
    /// A value.
    Known(T),
    /// Another file decides it.
    Open,
    /// It cannot be evaluated.
    Dynamic,
}

impl<T> Outcome<T> {
    fn map<U>(self, map: impl FnOnce(T) -> U) -> Outcome<U> {
        match self {
            Self::Known(value) => Outcome::Known(map(value)),
            Self::Open => Outcome::Open,
            Self::Dynamic => Outcome::Dynamic,
        }
    }
}

impl<T> From<Option<T>> for Outcome<T> {
    fn from(value: Option<T>) -> Self {
        value.map_or(Self::Dynamic, Self::Known)
    }
}

/// Whether a value is true in a condition. A member of an enum is an object, whatever its value is.
pub fn truth(value: &impl Evaluated) -> Outcome<bool> {
    Outcome::Known(match value.operand() {
        Operand::Null | Operand::Undefined => false,
        Operand::Boolean(value) => value,
        Operand::Number(value) => value != 0.0 && !value.is_nan(),
        Operand::String(value) => !value.is_empty(),
        Operand::List(_) | Operand::EnumMember(_) | Operand::Object => true,
        Operand::Open => return Outcome::Open,
        Operand::Dynamic => return Outcome::Dynamic,
    })
}

/// The primitive value of an operand (`literal`).
pub fn literal(value: &impl Evaluated) -> Outcome<Primitive> {
    match value.operand() {
        Operand::EnumMember(value) => primitive(value),
        _ => primitive(value),
    }
}

fn primitive(value: &impl Evaluated) -> Outcome<Primitive> {
    Outcome::Known(match value.operand() {
        Operand::Null => Primitive::Null,
        Operand::Undefined => Primitive::Undefined,
        Operand::Boolean(value) => Primitive::Bool(value),
        Operand::Number(value) => Primitive::Number(value),
        Operand::String(value) => Primitive::String(value.to_string()),
        Operand::Open => return Outcome::Open,
        Operand::List(_) | Operand::EnumMember(_) | Operand::Object | Operand::Dynamic => {
            return Outcome::Dynamic;
        }
    })
}

/// Whether upstream has an operator (`UNARY_OPERATORS`). It does not look at the operand of another
/// one.
pub fn has_unary(operator: UnaryOperator) -> bool {
    use UnaryOperator::{BitwiseNot, LogicalNot, UnaryNegation, UnaryPlus};
    matches!(operator, BitwiseNot | LogicalNot | UnaryNegation | UnaryPlus)
}

/// The same for an operator with two operands (`BINARY_OPERATORS`).
pub fn has_binary(operator: BinaryOperator) -> bool {
    !matches!(operator, BinaryOperator::In | BinaryOperator::Instanceof)
}

/// `-value` and the like. The operand is the value itself: `!Enum.Member` is always false, and
/// `+[5]` is 5.
pub fn unary(operator: UnaryOperator, value: &impl Evaluated) -> Outcome<Primitive> {
    if operator == UnaryOperator::LogicalNot {
        return truth(value).map(|value| Primitive::Bool(!value));
    }
    let value = match value.operand() {
        Operand::List(values) => list_text(values).map(Primitive::String),
        // `Number({})`
        Operand::Object | Operand::EnumMember(_) => Outcome::Known(Primitive::Undefined),
        _ => primitive(value),
    };
    match value {
        Outcome::Known(value) => evaluate_unary(operator, &value).into(),
        value => value,
    }
}

/// `String([..])`
fn list_text<V: Evaluated>(values: &[V]) -> Outcome<String> {
    let mut text = String::new();
    for (index, value) in values.iter().enumerate() {
        if index > 0 {
            text.push(',');
        }
        match value.operand() {
            Operand::Null | Operand::Undefined => {}
            Operand::List(values) => match list_text(values) {
                Outcome::Known(value) => text.push_str(&value),
                value => return value,
            },
            Operand::Object | Operand::EnumMember(_) | Operand::Dynamic => {
                text.push_str("[object Object]");
            }
            _ => match primitive(value) {
                Outcome::Known(value) => text.push_str(&value.to_js_string()),
                _ => return Outcome::Open,
            },
        }
    }
    Outcome::Known(text)
}

/// `left + right` and the like.
pub fn binary<V: Evaluated>(operator: BinaryOperator, left: &V, right: &V) -> Outcome<Primitive> {
    match (literal(left), literal(right)) {
        (Outcome::Dynamic, _) | (_, Outcome::Dynamic) => Outcome::Dynamic,
        (Outcome::Known(left), Outcome::Known(right)) => {
            evaluate_binary(operator, &left, &right).into()
        }
        _ => Outcome::Open,
    }
}

/// `left && right` or `left || right`: whether the value is the one on the right. Upstream evaluates
/// both, and one that is dynamic makes it all so.
pub fn takes_right<V: Evaluated>(is_and: bool, left: &V, right: &V) -> Outcome<bool> {
    let is_dynamic = |value: &V| matches!(value.operand(), Operand::Dynamic);
    if is_dynamic(left) || is_dynamic(right) {
        return Outcome::Dynamic;
    }
    if matches!(right.operand(), Operand::Open) {
        return Outcome::Open;
    }
    truth(left).map(|is_true| is_true == is_and)
}

/// The text of a value in a template string, or in the arguments of `''.concat`.
pub fn text(value: &impl Evaluated) -> Outcome<String> {
    literal(value).map(|value| value.to_js_string())
}

/// The entries of an object literal (`Map`): one that is set again keeps its place.
pub struct Entries<V> {
    entries: Vec<(Name, V)>,
    /// The places of the entries, once there are many.
    places: FxHashMap<Name, usize>,
}

impl<V> Default for Entries<V> {
    fn default() -> Self {
        Self { entries: Vec::new(), places: FxHashMap::default() }
    }
}

impl<V> Entries<V> {
    /// Sets the value of a name.
    pub fn set(&mut self, name: Name, value: V) {
        const MANY: usize = 16;
        let count = self.entries.len();
        let known = if count < MANY {
            self.entries.iter().position(|(known, _)| *known == name)
        } else {
            if self.places.is_empty() {
                let names = self.entries.iter().map(|(name, _)| name.clone());
                self.places = names.zip(0..).collect();
            }
            self.places.get(&name).copied()
        };
        if let Some(known) = known {
            self.entries[known].1 = value;
            return;
        }
        if count >= MANY {
            self.places.insert(name.clone(), count);
        }
        self.entries.push((name, value));
    }

    /// The entries in their order.
    pub fn finish(self) -> Vec<(Name, V)> {
        self.entries
    }
}
