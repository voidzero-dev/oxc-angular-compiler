//! Ported from `@angular/compiler-cli`, `src/ngtsc/typecheck/src/reference_emit_environment.ts`.

use std::borrow::Cow;

use oxc_allocator::Allocator;
use oxc_angular_binder::changes::Change;
use oxc_angular_project::ids::{ClassId, FileId};
use oxc_angular_project::record::{TypeHole, TypeText};
use oxc_angular_project::reference::{Owner, Reference};
use oxc_angular_project::registry::{EmitInto, Emitted};

use super::diagnostics::ErrorCode;
use super::import_manager::ImportManager;
use super::reference_emitter::{EmitFlags, ReferenceEmitter};
use super::source_file::SourceFile;
use crate::api::{TcbReferenceMetadata, TypeCheckingConfig};
use crate::ops::codegen::TcbExpr;

/// What does not change while the check files of a project are made.
#[derive(Clone, Copy)]
pub struct Services<'t, 'r> {
    /// The type-checking options.
    pub config: &'t TypeCheckingConfig,
    /// The project (`refEmitter` and `reflector`).
    pub emitter: &'t dyn ReferenceEmitter<'r>,
    /// Where Angular's documentation is, for the messages with a link (`DOC_PAGE_BASE_URL`). It is
    /// `https://v22.angular.dev` in version 22 of ngtsc.
    pub doc_page_base_url: &'t str,
    /// Keeps the texts that are made.
    pub allocator: &'t Allocator,
}

/// The file that code is written into (`contextFile`).
#[derive(Clone, Copy)]
pub struct ContextFile<'t> {
    /// The file, for who refers to a class from it.
    pub into: EmitInto,
    /// Its text. `None` for a check file that does not have a copy of the source.
    pub source: Option<&'t SourceFile<'t>>,
}

/// Something that ngtsc stops for (`FatalDiagnosticError`): it reports this in place of all that it
/// finds in templates.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct FatalError {
    /// The code.
    pub code: ErrorCode,
    /// The message. The messages of a chain are on lines of their own, each two spaces further in.
    pub message: String,
    /// What cannot be imported.
    pub kind: &'static str,
    /// The [key](TcbReferenceMetadata::key) of the class that cannot be imported.
    pub symbol: Option<String>,
    /// That class, if the version of Angular says where it is.
    pub declaration: Option<ClassId>,
    /// Whether it is in the check file, not in the source file.
    pub is_in_check_file: bool,
}

impl FatalError {
    /// The error of `assertSuccessfulReferenceEmit`. `kind` is what `name` is.
    fn import_generation_failure(
        kind: &'static str,
        name: &str,
        reason: &str,
        symbol: Option<&str>,
    ) -> Self {
        Self {
            code: ErrorCode::ImportGenerationFailure,
            message: format!("Unable to import {kind} {name}.\n  {reason}"),
            kind,
            symbol: symbol.map(str::to_owned),
            declaration: None,
            is_in_check_file: false,
        }
    }
}

/// An environment for a given source file that can be used to emit references.
///
/// This can be used by the type-checking block, or constructor logic to generate
/// references to directives or other symbols or types.
pub struct ReferenceEmitEnvironment<'e, 't, 'r> {
    /// What does not change.
    pub services: Services<'t, 'r>,
    /// The imports of the file.
    pub import_manager: &'e mut ImportManager<'t>,
    /// The file.
    pub context_file: ContextFile<'t>,
    /// The first error. The code around it is not used then.
    pub error: Option<FatalError>,
}

/// Whether a class can be named as a type in a file (`canReferenceType`).
pub fn can_reference_type<'r>(
    emitter: &dyn ReferenceEmitter<'r>,
    reference: &Reference<'r>,
    into: EmitInto,
) -> bool {
    emitter.emit_class(reference, into, EmitFlags::Type).is_ok()
}

impl<'t, 'r: 't> ReferenceEmitEnvironment<'_, 't, 'r> {
    /// Writes a reference to a class as a value.
    pub fn reference_tcb_value(&mut self, reference: &TcbReferenceMetadata<'t>) -> TcbExpr {
        self.reference_kind("symbol", reference)
    }

    /// Writes a reference to a class for one of its members (`reference`).
    pub fn reference_class(&mut self, reference: &TcbReferenceMetadata<'t>) -> TcbExpr {
        let is_symbol = self.services.config.changes.has(Change::NoPlacesOfUnexportedClasses);
        self.reference_kind(if is_symbol { "symbol" } else { "class" }, reference)
    }

    fn reference_kind(
        &mut self,
        kind: &'static str,
        reference: &TcbReferenceMetadata<'t>,
    ) -> TcbExpr {
        if let Some(reason) = reference.unexported_diagnostic {
            self.fail(kind, reference.name, reason, Some(reference.key));
        }
        match reference.module_name {
            Some(module) if !reference.is_local && reference.unexported_diagnostic.is_none() => {
                self.reference_external_symbol(module, reference.name)
            }
            _ => TcbExpr::new(reference.name),
        }
    }

    /// Writes a reference to an export of a module.
    pub fn reference_external_symbol(&mut self, module_name: &str, name: &str) -> TcbExpr {
        let mut text = String::new();
        self.push_import(module_name, name, &mut text);
        TcbExpr::new(text)
    }

    fn push_import(&mut self, module_name: &str, name: &str, out: &mut String) {
        let source = self.context_file.source;
        self.import_manager.add_import(source, module_name, name).push_to(out);
    }

    /// Writes a type of `file` into the context file (`TypeEmitter.emitType`). See
    /// [`ReferenceEmitter::emit_type`] for `owner`.
    pub fn emit_type(
        &mut self,
        ty: &'r TypeText,
        file: FileId,
        owner: Owner<'r>,
        flags: EmitFlags,
        out: &mut String,
    ) {
        let mut end = 0;
        for hole in &ty.holes {
            let at = hole.at();
            out.push_str(&ty.text[end..at.start as usize]);
            end = at.end as usize;
            match hole {
                TypeHole::Literal { text, .. } => out.push_str(text),
                TypeHole::Name { symbol, .. } => {
                    let (emitter, into) = (self.services.emitter, self.context_file.into);
                    match emitter.emit_type(file, symbol, owner, into, flags) {
                        Ok(Emitted::Local(name)) => out.push_str(name),
                        Ok(Emitted::Imported { module, name }) => {
                            self.push_import(&module, name, out);
                        }
                        Err(reason) => {
                            let kind =
                                if flags == EmitFlags::Transform { "type" } else { "symbol" };
                            self.fail(kind, &ty.text[at.start as usize..end], &reason, None);
                        }
                    }
                }
            }
        }
        out.push_str(&ty.text[end..]);
    }

    fn fail(&mut self, kind: &'static str, name: &str, reason: &str, symbol: Option<&str>) {
        self.error.get_or_insert_with(|| {
            FatalError::import_generation_failure(kind, name, reason, symbol)
        });
    }
}

impl<'t, 'r: 't> Services<'t, 'r> {
    /// The path of a class and where its name starts, which no other class has.
    pub fn class_key(&self, class: ClassId) -> &'t str {
        let start = self.emitter.class(class).place.0.name.start;
        self.allocator.alloc_str(&format!("{}#{start}", self.emitter.path(class.file)))
    }

    /// Keeps a text.
    pub fn text(&self, text: Cow<'r, str>) -> &'t str {
        match text {
            Cow::Borrowed(text) => text,
            Cow::Owned(text) => self.allocator.alloc_str(&text),
        }
    }
}
