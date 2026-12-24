//! Types that are written into check files.

use oxc_span::Span;

use super::{Name, SymbolRef, Value};

/// A type, printed as TypeScript prints it, with the places that differ in another file.
///
/// Upstream keeps the node and prints it when a check file needs it (`TypeEmitter`,
/// `TypeParameterEmitter`, `tempPrint`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct TypeText {
    /// The type with the names and literals of the source. Members of an object type have a line
    /// each and an indentation of four spaces, whatever the source has.
    pub text: Box<str>,
    /// The places in `text`, sorted. They do not overlap.
    pub holes: Box<[TypeHole]>,
    /// Whether it has a type that is never written into another file: an `import('...')`
    /// (upstream's `INELIGIBLE`).
    pub is_ineligible: bool,
}

/// A place in a type.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TypeHole {
    /// The name of a type reference: `Entity`, or `models.Entity`. Type arguments follow it.
    Name {
        /// The bytes of the name in the text.
        at: Span,
        /// What it names.
        symbol: SymbolRef,
    },
    /// A literal, which is written with double quotes once it is not in its own file.
    Literal {
        /// The bytes of the literal in the text.
        at: Span,
        /// The other form.
        text: Name,
    },
}

impl TypeHole {
    /// The bytes of the place in the text.
    pub fn at(&self) -> Span {
        match self {
            Self::Name { at, .. } | Self::Literal { at, .. } => *at,
        }
    }
}

impl TypeText {
    /// Writes the type into another file (`TypeEmitter.emitType`). `emit` writes a name.
    ///
    /// `None` if it cannot be there: `emit` returned `None`, or the type is ineligible.
    pub fn emit(&self, mut emit: impl FnMut(&SymbolRef) -> Option<String>) -> Option<String> {
        if self.is_ineligible {
            return None;
        }
        let mut output = String::with_capacity(self.text.len());
        let mut end = 0;
        for hole in &self.holes {
            let at = hole.at();
            output.push_str(&self.text[end..at.start as usize]);
            match hole {
                TypeHole::Name { symbol, .. } => output.push_str(&emit(symbol)?),
                TypeHole::Literal { text, .. } => output.push_str(text),
            }
            end = at.end as usize;
        }
        output.push_str(&self.text[end..]);
        Some(output)
    }

    /// The names in the type.
    pub fn names(&self) -> impl Iterator<Item = (&str, &SymbolRef)> {
        self.holes.iter().filter_map(|hole| match hole {
            TypeHole::Name { at, symbol } => {
                Some((&self.text[at.start as usize..at.end as usize], symbol))
            }
            TypeHole::Literal { .. } => None,
        })
    }
}

/// A type parameter of a class.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TypeParameter {
    /// Its name.
    pub name: Name,
    /// What comes before the name, with a space: `const `.
    pub modifiers: Name,
    /// The type after `extends`.
    pub constraint: Option<TypeText>,
    /// The type after `=`.
    pub default: Option<TypeText>,
}

impl TypeParameter {
    /// The declaration, with the types as `write` writes them.
    pub fn print(&self, mut write: impl FnMut(&TypeText) -> Option<String>) -> Option<String> {
        let mut output = format!("{}{}", self.modifiers, self.name);
        for (keyword, text) in [(" extends ", &self.constraint), (" = ", &self.default)] {
            if let Some(text) = text {
                output.push_str(keyword);
                output.push_str(&write(text)?);
            }
        }
        Some(output)
    }
}

/// What metadata can use a function or static method for.
#[derive(Clone, Debug, PartialEq)]
pub struct FunctionRecord {
    /// What a call returns: the NgModule of a `ModuleWithProviders`, or the value of a body that
    /// is one `return` and does not depend on the arguments.
    pub returns: Value,
    /// The function as the `transform` of an input.
    pub transform: TransformParameter,
}

/// The first parameter of a function that is the `transform` of an input
/// (`parseDecoratorInputTransformFunction`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum TransformParameter {
    /// There is no parameter, or `this` is the only one: the type is `unknown`.
    None,
    /// Its type.
    Typed(TypeText),
    /// It has no type, which is an error.
    Untyped,
    /// It is a rest parameter, which is an error.
    Rest,
    /// The function has type parameters, which is an error.
    Generic,
    /// The function has more than one signature, which is an error.
    Overloaded,
}
