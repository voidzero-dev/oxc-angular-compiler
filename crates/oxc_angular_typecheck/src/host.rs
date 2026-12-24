//! The files and imports of a program, for `oxc_angular_project`.
//!
//! The project then reads a file as TypeScript does, and an import leads it to the same file.

use std::borrow::Cow;
use std::sync::{Arc, PoisonError, RwLock};

use oxc_angular_project::host::Host;
use tsrs_compiler::Program;
use tsrs_core::compileroptions::{RESOLUTION_MODE_COMMON_JS, RESOLUTION_MODE_ESM};
use tsrs_core::tspath;

use crate::overlay::Overlay;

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
}

impl Host for ProgramHost {
    fn read(&self, path: &str) -> Option<Cow<'_, str>> {
        self.overlay.read(path).map(Cow::Owned)
    }

    fn exists(&self, path: &str) -> bool {
        self.overlay.exists(path)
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
    }
}
