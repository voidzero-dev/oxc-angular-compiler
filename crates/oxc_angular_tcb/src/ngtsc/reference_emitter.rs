//! What the check files ask the project.
//!
//! Stands for the parts of upstream's `ReferenceEmitter` (`src/ngtsc/imports`) and `ReflectionHost`
//! (`src/ngtsc/reflection`) that `src/ngtsc/typecheck` uses.

use std::borrow::Cow;

use oxc_angular_project::ids::{ClassId, FileId};
use oxc_angular_project::inheritance::FlatInput;
use oxc_angular_project::record::{ClassRecord, SymbolRef, TypeText};
use oxc_angular_project::reference::{Owner, Reference};
use oxc_angular_project::registry::{EmitInto, Emitted};

/// What a reference is for, which decides what it can be (`ImportFlags`).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum EmitFlags {
    /// The class is a value in the block: `NoAliasing`.
    Value,
    /// It is a type of the block, or in the bounds of a type parameter: `NoAliasing`,
    /// `AllowTypeImports` and `AllowRelativeDtsImports`.
    Type,
    /// Like [`Self::Type`], but a global is its own name, unless the source file of the check file
    /// has something else by that name. Upstream has no such flag: a type constructor with a global
    /// in its bounds is one that it writes into the source file.
    TypeOrGlobal,
    /// It is in the type of the transform of an input: `NoAliasing`, `AllowTypeImports` and
    /// `AllowAmbientReferences`. A global is its own name then.
    Transform,
}

/// The type of the parameter of an input's `transform`.
#[derive(Clone, Copy, Debug)]
pub enum TransformType<'r> {
    /// The function has no parameter.
    Unknown,
    /// A type that some file has.
    Type {
        /// The type.
        text: &'r TypeText,
        /// The file with the function. The names in the type are names of it.
        file: FileId,
        /// The module that the function is known by. It is that of a name in the type too, unless
        /// the file imports the name from a module itself.
        owner: Owner<'r>,
    },
}

/// Answers for the classes and types of a project.
///
/// The answers do not change while a check file is made, and other files can be made at the same
/// time.
pub trait ReferenceEmitter<'r> {
    /// A class.
    fn class(&self, class: ClassId) -> &'r ClassRecord;

    /// The path of a file as ngtsc has it.
    fn path(&self, file: FileId) -> &'r str;

    /// The text of a source file, for a check file with a copy of it or a file that gets blocks.
    /// `None` if it is no longer there.
    fn source_text(&self, file: FileId) -> Option<Cow<'r, str>>;

    /// Whether a file is a declaration file.
    fn is_declaration_file(&self, file: FileId) -> bool;

    /// The type of the transform of an input. `None` if it has no transform.
    fn transform_type(&self, input: &FlatInput<'r>) -> Option<TransformType<'r>>;

    /// Where a check file can import a type constructor from that is added to the end of the file of
    /// a class: the specifier of the file, and the name. `None` if there can be none.
    fn added_type_ctor(&self, _class: ClassId, _into: EmitInto) -> Option<(String, String)> {
        None
    }

    /// Refers to a class (`ReferenceEmitter.emit`).
    ///
    /// # Errors
    /// Why there is no way, in upstream's words.
    fn emit_class(
        &self,
        reference: &Reference<'r>,
        into: EmitInto,
        flags: EmitFlags,
    ) -> Result<Emitted<'r>, String>;

    /// Refers to a name in a type of a file, known by `owner` unless it is known by another module.
    /// A type parameter is the name itself.
    ///
    /// # Errors
    /// Why there is no way, in upstream's words. That includes a name that nothing declares.
    fn emit_type(
        &self,
        file: FileId,
        name: &'r SymbolRef,
        owner: Owner<'r>,
        into: EmitInto,
        flags: EmitFlags,
    ) -> Result<Emitted<'r>, String>;
}
