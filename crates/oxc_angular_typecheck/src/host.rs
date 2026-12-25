//! The files and imports of a program, for `oxc_angular_project`.
//!
//! The project then reads a file as TypeScript does, and an import leads it to the same file.

use std::borrow::Cow;
use std::sync::{Arc, PoisonError, RwLock};

use oxc_angular_binder::offsets::SourceRange;
use oxc_angular_project::host::{GlobalValue, Host};
use tsrs_ast::{Node, get_name_of_declaration};
use tsrs_compiler::Program;
use tsrs_core::compileroptions::{RESOLUTION_MODE_COMMON_JS, RESOLUTION_MODE_ESM};
use tsrs_core::{P, tspath};
use tsrs_scanner::skip_trivia;

use crate::additions::Additions;
use crate::overlay::Overlay;
use crate::session::with_large_stack;
use crate::source_text::SourceText;

/// The program of a [`Session`](crate::Session), which has another one after each change.
#[derive(Default)]
pub(crate) struct CurrentProgram(RwLock<Option<&'static Program>>);

impl CurrentProgram {
    /// Has to be called before the old program is freed. Waits for those who read that one.
    pub fn set(&self, program: Option<&'static Program>) {
        *self.0.write().unwrap_or_else(PoisonError::into_inner) = program;
    }
}

/// The files and imports of the program that a [`Session`](crate::Session) has at the time.
///
/// It knows the imports of files that are in the program, which is why the session has to see
/// a change before the project does.
#[derive(Clone)]
pub struct ProgramHost {
    pub(crate) overlay: Arc<Overlay>,
    pub(crate) program: Arc<CurrentProgram>,
    pub(crate) current_directory: String,
    pub(crate) additions: Arc<Additions>,
}

impl ProgramHost {
    fn read_file(&self, path: &str) -> Option<String> {
        // The text that the type checker sees, though there may be a newer one by now. The libraries
        // of TypeScript are on no disk.
        let guard = self.program.0.read().unwrap_or_else(PoisonError::into_inner);
        match guard.and_then(|program| program.get_source_file(path)) {
            Some(file) => Some(self.additions.own_text(file).to_owned()),
            None => self.overlay.read(path),
        }
    }
}

impl Host for ProgramHost {
    fn read(&self, path: &str) -> Option<Cow<'_, str>> {
        self.read_file(path).map(Cow::Owned)
    }

    fn exists(&self, path: &str) -> bool {
        self.overlay.is_readable(path)
    }

    fn resolve_module(&self, specifier: &str, from: &str) -> Option<String> {
        let guard = self.program.0.read().unwrap_or_else(PoisonError::into_inner);
        let program = (*guard)?;
        let case_sensitive = self.overlay.is_case_sensitive();
        let path = tspath::to_path(from, &self.current_directory, case_sensitive);
        let file = program.get_source_file_by_path(&path)?;
        // An import can have another mode than its file, if it is a `require` or says so.
        let own = program.get_default_resolution_mode_for_file(file);
        [own, RESOLUTION_MODE_ESM, RESOLUTION_MODE_COMMON_JS]
            .into_iter()
            .find_map(|mode| program.get_resolved_module(file, specifier, mode))
            .filter(|resolved| resolved.is_resolved())
            .map(|resolved| resolved.resolved_file_name.to_string())
            // JavaScript without types can be found, but be no file of the program.
            .filter(|name| program.get_source_file(name).is_some())
    }

    fn global(&self, name: &str) -> Option<GlobalValue> {
        let guard = self.program.0.read().unwrap_or_else(PoisonError::into_inner);
        let program = (*guard)?;
        with_large_stack(|| {
            program.bind_source_files();
            let files = program.get_source_files();
            let mut scripts =
                files.iter().filter(|file| file.external_module_indicator().is_none());
            scripts.find_map(|file| {
                let declaration = file.locals()?.lookup(name)?.value_declaration()?;
                let id = get_name_of_declaration(declaration)?;
                let path = file.file_name().to_owned();
                let source = SourceText::new(path.as_str(), file.text());
                let range = |node: P<Node>| {
                    let start = skip_trivia(&source.text, node.pos().source_offset()?);
                    let end = source.utf16(node.end().source_offset()?);
                    Some(SourceRange { start: source.utf16(start), end })
                };
                Some(GlobalValue { declaration: range(declaration)?, name: range(id)?, path })
            })
        })
    }
}
