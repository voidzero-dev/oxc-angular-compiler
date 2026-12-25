//! References to classes.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`, `src/ngtsc/imports/src/references.ts`.

use oxc_angular_binder::offsets::SourceRange;

use crate::ids::{ClassId, FileId};

/// The module by which a class is known, if it comes from outside of the program's sources
/// (`bestGuessOwningModule`).
///
/// Upstream also keeps it for a source file that was imported by an absolute specifier, such as one
/// of the `paths` of the tsconfig.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Owner<'p> {
    /// It is not: the class is known by its file.
    None,
    /// The module that the class which lists it is known by. Only in the lists of a class of a
    /// declaration file, and in what is made of them; see [`Reference::known_through`].
    Parent,
    /// An absolute module specifier.
    Module {
        /// The specifier.
        specifier: &'p str,
        /// The file that has the specifier (`resolutionContext`).
        from: FileId,
    },
    /// A global (`AmbientImport`).
    Ambient,
}

/// A class, with how an expression reached it (`Reference`).
///
/// Two references are to the same class if their [`class`](Self::class) is.
#[derive(Clone, Debug)]
pub struct Reference<'p> {
    /// The class.
    pub class: ClassId,
    /// The module it is known by.
    pub owner: Owner<'p>,
    /// The identifiers that name it, with their files, in the order in which the evaluator found
    /// them: that of the class, then those of the constants that led to it. The code that is
    /// written into a file can use the first one of the file (`getIdentityIn`). In the file that
    /// declares the class that is its own name, which is not among them.
    pub identifiers: Vec<(FileId, &'p str)>,
    /// The members of an `import * as ns` that name it (`ns.X`), with their files. A file without
    /// an identifier for it can use the first one of them, from Angular 22.3.2
    /// (`getExpressionIn`). None before that.
    pub members: Vec<(FileId, &'p str)>,
    /// Whether the expression does not have the class at the time when it is evaluated: it is the
    /// NgModule of a `ModuleWithProviders`, or was in a `forwardRef`.
    pub is_synthetic: bool,
    /// The expression in the list that has the reference, for errors.
    pub place: Option<(FileId, SourceRange)>,
}

impl<'p> Reference<'p> {
    /// The reference as someone has it who found it in what the class of a `parent` reference lists.
    ///
    /// The `typeof X` in a declaration file does not say by which module `X` is known, if the file
    /// declares it or imports it from a file next to it. Upstream then takes the module that the
    /// NgModule or directive with the list is known by, so the metadata of a class depends on how it
    /// was reached. Here it does not: the metadata has [`Owner::Parent`], and who follows a
    /// reference into it replaces that with the owner of the reference.
    #[must_use]
    pub fn known_through(&self, parent: Owner<'p>) -> Self {
        Self { owner: self.known_by(parent), ..self.clone() }
    }

    /// The owner that it has then.
    pub(crate) fn known_by(&self, parent: Owner<'p>) -> Owner<'p> {
        if self.owner == Owner::Parent { parent } else { self.owner }
    }

    /// A reference to a class by itself, as its own file has it.
    pub fn to(class: ClassId) -> Self {
        Self {
            class,
            owner: Owner::None,
            identifiers: Vec::new(),
            members: Vec::new(),
            is_synthetic: false,
            place: None,
        }
    }
}
