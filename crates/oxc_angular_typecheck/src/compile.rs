//! Puts the diagnostics of a compilation together as ngc does.
//!
//! Ports `defaultGatherDiagnostics` (`compiler-cli/src/perform_compile.ts`), the methods of
//! `NgtscProgram` that it calls (`ngtsc/program.ts`), and `getDiagnostics` and
//! `runAdditionalChecks` of `ngtsc/core/src/compiler.ts`.

use rustc_hash::FxHashMap;

use crate::check_file::CheckFile;
use crate::checker::TemplateDiagnostics;
use crate::config::{Config, NgCompilerOptions, verify_options};
use crate::diagnostic::{Category, Diagnostic, Source};
use crate::entry_point::{ReferenceGraph, check_for_private_exports, find_flat_index_entry_point};
use crate::errors::{UNKNOWN_ERROR_CODE, add_message_text_details, doc_page_base_url};
use crate::session::Session;
use crate::template_diagnostic::get_template_diagnostics;

/// What ngtsc knows about a project that is not in this crate, or cannot be asked of a program.
#[derive(Clone, Debug)]
pub struct Compilation {
    /// What is wrong with the options of ngtsc: that of [`verify_options`], and
    /// `constructionDiagnostics` of others.
    pub construction_diagnostics: Vec<Diagnostic>,
    /// `getNonTemplateDiagnostics`: the errors in decorators and scopes.
    pub non_template_diagnostics: Vec<Diagnostic>,
    /// The entry point of a library, and what its classes make visible (`exportReferenceGraph`),
    /// which is empty at first.
    /// Only a program says what the entry point exports.
    pub entry_point: Option<(String, ReferenceGraph)>,
    /// The type-check files.
    pub check_files: Vec<CheckFile>,
    /// What the rules of `ngtsc/validation` found, by the path of the source file; see
    /// [`crate::validation`].
    pub validation: FxHashMap<String, Vec<Diagnostic>>,
    /// The error that ended the generation of the type-check files, if one did.
    pub fatal_error: Option<Diagnostic>,
    /// The documentation that messages link to.
    pub doc_page_base_url: String,
}

impl Compilation {
    /// A compilation that nothing is known of but its configuration.
    pub fn new(config: &Config) -> Self {
        let entry_point = config.angular.has_flat_module();
        let entry_point =
            entry_point.then(|| find_flat_index_entry_point(config.file_names())).flatten();
        Self {
            construction_diagnostics: verify_options(config),
            non_template_diagnostics: Vec::new(),
            entry_point: entry_point.map(|file| (file.to_string(), ReferenceGraph::default())),
            check_files: Vec::new(),
            validation: FxHashMap::default(),
            fatal_error: None,
            doc_page_base_url: doc_page_base_url(config.angular.changes).to_string(),
        }
    }
}

/// A stage of ngc, which reports what it finds before the next one begins.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Stage {
    /// What is wrong with the options.
    Options,
    /// The syntax of the sources.
    Syntactic,
    /// The types of the sources.
    Semantic,
    /// The classes of Angular and their templates.
    Angular,
}

impl Stage {
    /// All stages in their order.
    pub const ALL: [Self; 4] = [Self::Options, Self::Syntactic, Self::Semantic, Self::Angular];
}

/// ngtsc adds a type-check file to the root files for each of them, also for one that is missing.
fn missing_shim(error: &Diagnostic) -> Option<Diagnostic> {
    const ROOT: &str = "Root file specified for compilation";
    let chain = &error.message;
    let is_root = chain.next.iter().flat_map(|why| &why.next).any(|why| why.text == ROOT);
    if error.code != 6053 || !is_root {
        return None;
    }
    let path = chain.text.split('\'').nth(1)?;
    let stem = path.strip_suffix(".ts").filter(|_| path.strip_suffix(".d.ts").is_none())?;
    let mut error = error.clone();
    error.message.text = chain.text.replace(path, &format!("{stem}.ngtypecheck.ts"));
    Some(error)
}

/// The diagnostics of each stage of ngc, whether or not a stage before it has errors.
///
/// Each stage is a function here, since a later one costs time.
pub struct Stages<'s> {
    session: &'s Session,
    angular: &'s NgCompilerOptions,
    removed_options: &'s [Diagnostic],
    compilation: &'s Compilation,
}

impl<'s> Stages<'s> {
    /// The stages of a compilation. The [type-check files](Compilation::check_files) have to be in
    /// the program of the session.
    pub fn new(
        session: &'s Session,
        angular: &'s NgCompilerOptions,
        removed_options: &'s [Diagnostic],
        compilation: &'s Compilation,
    ) -> Self {
        Self { session, angular, removed_options, compilation }
    }

    /// What a stage finds.
    pub fn run(&self, stage: Stage) -> Vec<Diagnostic> {
        match stage {
            Stage::Options => self.options(),
            Stage::Syntactic => self.syntactic(),
            Stage::Semantic => self.semantic(),
            Stage::Angular => self.angular(),
        }
    }

    /// `getTsOptionDiagnostics` and `getNgOptionDiagnostics`.
    pub fn options(&self) -> Vec<Diagnostic> {
        let mut diagnostics = self.session.options_diagnostics();
        if !self.session.is_jit() {
            let shims: Vec<_> = diagnostics.iter().filter_map(missing_shim).collect();
            diagnostics.extend(shims);
        }
        diagnostics.extend_from_slice(self.removed_options);
        crate::diagnostic::sort_and_deduplicate(&mut diagnostics);
        diagnostics.extend_from_slice(&self.compilation.construction_diagnostics);
        diagnostics
    }

    /// `getTsSyntacticDiagnostics`.
    pub fn syntactic(&self) -> Vec<Diagnostic> {
        self.session.syntactic_diagnostics()
    }

    /// `getTsSemanticDiagnostics`, and `getNgStructuralDiagnostics`, which has none.
    pub fn semantic(&self) -> Vec<Diagnostic> {
        // No TS semantic check should be done in local compilation mode, as it is always full of
        // errors due to cross file imports.
        if self.angular.is_local() {
            return Vec::new();
        }
        self.session.semantic_diagnostics().into_iter().flatten().collect()
    }

    /// `getNgSemanticDiagnostics`: `NgCompiler.getDiagnostics`.
    pub fn angular(&self) -> Vec<Diagnostic> {
        let compilation = self.compilation;
        let mut diagnostics = compilation.non_template_diagnostics.clone();
        if let Some((entry_point, graph)) = &compilation.entry_point {
            diagnostics.extend(check_for_private_exports(self.session, entry_point, graph));
        }
        let fatal_error = compilation.fatal_error.as_ref();
        // If a fatal diagnostic is raised, do not repeat the same diagnostics by running the
        // extended template checking code.
        if let Some(error) = fatal_error.filter(|_| !self.angular.is_local()) {
            diagnostics.push(error.clone());
        } else {
            self.templates(&mut diagnostics);
        }
        for diagnostic in &mut diagnostics {
            add_message_text_details(
                diagnostic,
                self.angular.changes,
                &compilation.doc_page_base_url,
            );
        }
        diagnostics
    }

    /// `getTemplateDiagnostics` and `runAdditionalChecks`.
    fn templates(&self, diagnostics: &mut Vec<Diagnostic>) {
        let compilation = self.compilation;
        if self.angular.is_local() {
            // The analysis has those of the parser already then.
            for file in compilation.check_files.iter() {
                let errors = file.classes.iter();
                diagnostics.extend(errors.flat_map(|it| get_template_diagnostics(file, it)));
            }
            return;
        }
        let mut templates = self.session.known_template_diagnostics(&compilation.check_files);
        let check_files: FxHashMap<&str, usize> = compilation
            .check_files
            .iter()
            .enumerate()
            .map(|(index, file)| (file.source.name.as_str(), index))
            .collect();
        let files: Vec<&str> = self.session.source_files().collect();
        for index in files.iter().filter_map(|file| check_files.get(file)) {
            diagnostics.append(&mut templates[*index].type_checks);
        }

        let has_checks = compilation.construction_diagnostics.is_empty();
        let has_extended_checks = has_checks && self.angular.is_strict_templates();
        for file in files {
            if has_checks && let Some(validation) = compilation.validation.get(file) {
                diagnostics.extend_from_slice(validation);
            }
            if let Some(&index) = check_files.get(file) {
                let TemplateDiagnostics { semantics, extended, .. } = &mut templates[index];
                if has_checks {
                    diagnostics.append(semantics);
                }
                if has_extended_checks {
                    diagnostics.append(extended);
                }
            }
        }
    }

    /// `defaultGatherDiagnostics` on all stages.
    pub fn gather(&self) -> Vec<Diagnostic> {
        gather_diagnostics(Stage::ALL.into_iter().map(|stage| self.run(stage)))
    }
}

/// `defaultGatherDiagnostics`: a stage only runs if those before it found no error.
pub fn gather_diagnostics(stages: impl IntoIterator<Item = Vec<Diagnostic>>) -> Vec<Diagnostic> {
    let mut all = Vec::new();
    for diagnostics in stages {
        let has_errors = diagnostics.iter().any(Diagnostic::is_error);
        all.extend(diagnostics);
        if has_errors {
            break;
        }
    }
    all
}

/// The diagnostic for what throws in a compilation of ngtsc (`performCompilation`). It ends with
/// the exit code of an error in the project.
pub fn thrown_error(message: impl Into<String>) -> Diagnostic {
    Diagnostic::global(UNKNOWN_ERROR_CODE, Category::Error, message.into())
}

/// The diagnostic for an error of the compiler itself before a compilation, which ends it with exit
/// code 2 (`UNKNOWN_ERROR_CODE`).
pub fn unknown_error(message: impl Into<String>) -> Diagnostic {
    Diagnostic {
        source: Source::Angular,
        ..Diagnostic::global(UNKNOWN_ERROR_CODE, Category::Error, message.into())
    }
}
