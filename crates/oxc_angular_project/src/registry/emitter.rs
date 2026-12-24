//! How a check file refers to a class or type.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`, `src/ngtsc/imports/src/emitter.ts`, and what
//! asks it: `typecheck/src/type_constructor.ts` (`requiresInlineTypeCtor`) and
//! `typecheck/src/tcb_util.ts` (`checkIfGenericTypeBoundsCanBeEmitted`).

use std::borrow::Cow;

use super::Registry;
use crate::ids::{ClassId, FileId};
use crate::record::SymbolRef;
use crate::reference::Reference;

/// The file that the code is written into.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EmitInto {
    /// The check file of a source file: a file of its own next to it.
    CheckFile(FileId),
    /// The source file itself, for an inline block or type constructor.
    SourceFile(FileId),
}

/// What a reference may be (`ImportFlags`).
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct ImportFlags {
    /// Do not use an identifier of the file (`ForceNewImport`).
    pub force_new_import: bool,
    /// Name an export by its own name (`NoAliasing`).
    pub no_aliasing: bool,
    /// The reference is a type (`AllowTypeImports`).
    pub allow_type_imports: bool,
    /// Import a declaration file of the project by its path (`AllowRelativeDtsImports`).
    pub allow_relative_dts_imports: bool,
}

impl ImportFlags {
    /// For a class that a block uses as a value (`extractReferenceMetadata`).
    pub const VALUE: Self = Self {
        force_new_import: false,
        no_aliasing: true,
        allow_type_imports: false,
        allow_relative_dts_imports: false,
    };
    /// For a type in a type parameter or transform.
    pub const TYPE: Self =
        Self { allow_type_imports: true, allow_relative_dts_imports: true, ..Self::VALUE };
}

/// A reference in a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Emitted<'p> {
    /// A name of the file.
    Local(&'p str),
    /// An export of a module. The writer of the file imports the module: `i1.name`.
    Imported {
        /// The specifier.
        module: Cow<'p, str>,
        /// The name of the export.
        name: &'p str,
    },
}

impl<'p> Registry<'p> {
    /// Refers to a class. Upstream tries `LocalIdentifierStrategy`, `AbsoluteModuleStrategy`, and
    /// `RelativePathStrategy` or, with `rootDirs`, `LogicalProjectStrategy`.
    ///
    /// # Errors
    /// Why there is no way, in upstream's words: `The symbol is not exported from ...`.
    ///
    /// Not ported yet: there never is one.
    pub fn emit_class(
        &self,
        _reference: &Reference<'p>,
        _into: EmitInto,
        _flags: ImportFlags,
    ) -> Result<Emitted<'p>, String> {
        Err(String::new())
    }

    /// Refers to a name in a type that `file` has. Use it to write a
    /// [`TypeText`](crate::record::TypeText) into another file.
    ///
    /// A type parameter is the name itself, as [`Emitted::Local`].
    ///
    /// # Errors
    /// Like [`Self::emit_class`]. Upstream then does not write the type at all.
    ///
    /// Not ported yet: there never is a way.
    pub fn emit_type(
        &self,
        _file: FileId,
        _name: &'p SymbolRef,
        _into: EmitInto,
    ) -> Result<Emitted<'p>, String> {
        Err(String::new())
    }

    /// Whether the bounds of the type parameters of a class can be written into a file
    /// (`TypeParameterEmitter.canEmit`). Without type parameters, they can.
    pub fn can_emit_type_parameters(&self, class: ClassId, into: EmitInto) -> bool {
        self.class(class).type_parameters.iter().all(|parameter| {
            let mut bounds = parameter.constraint.iter().chain(&parameter.default);
            bounds.all(|bound| {
                !bound.is_ineligible
                    && bound.names().all(|(_, name)| self.emit_type(class.file, name, into).is_ok())
            })
        })
    }
}
