//! Errors about which files a program has, as they are for a program of ngtsc.
//!
//! In ngtsc each source file refers to its type-check file at its start
//! (`ngtsc/shims/src/reference_tagger.ts`), and those of root files are root files too
//! (`ngtsc/shims/src/adapter.ts`). Here only sources with something to check have such a file, and
//! all of them are root files. That is not the same to an error that explains why a file is there.

use std::cell::LazyCell;
use std::fmt::Display;

use rustc_hash::{FxHashMap, FxHashSet};
use tsrs_ast::{Diagnostic as TsDiagnostic, new_compiler_diagnostic};
use tsrs_core::P;
use tsrs_core::tspath::{self, Path};
use tsrs_diagnostics::{self as messages, Message};

use oxc_angular_tcb::ngtsc::shim::{replaces_source, shim_for};

use crate::config::BUNDLER_FOR_OTHER_MODULES;
use crate::diagnostic::{
    Category, Diagnostic, Location, MessageChain, SourceTexts, from_tsrs, message_of,
};
use crate::kept::files_without_packages;
use crate::session::Session;

/// The errors that say that a file should not be there. The first argument is its name.
static WRONG_PLACES: [&Message; 2] = [
    &messages::FILE_0_IS_NOT_UNDER_ROOT_DIR_1_ROOT_DIR_IS_EXPECTED_TO_CONTAIN_ALL_SOURCE_FILES,
    &messages::FILE_0_IS_NOT_LISTED_WITHIN_THE_FILE_LIST_OF_PROJECT_1_PROJECTS_MUST_LIST_ALL_FILES_OR_USE_AN_INCLUDE_PATTERN,
];

/// The file that should not be there.
fn misplaced_file(diagnostic: &TsDiagnostic) -> Option<&str> {
    WRONG_PLACES.iter().find(|message| message.code() == diagnostic.code())?;
    diagnostic.message_args().first().map(String::as_str)
}

fn explanation(message: &'static Message, arguments: &[&dyn Display]) -> MessageChain {
    message_of(&new_compiler_diagnostic(message, arguments))
}

impl Session {
    /// `ts.Program.getOptionsDiagnostics`.
    pub(crate) fn global_diagnostics(&self) -> Vec<Diagnostic> {
        let diagnostics = self.program.get_options_diagnostics();
        let packages = self.files_of_packages();
        // See `misplaced_check_files`.
        let is_kept = |it: &&P<TsDiagnostic>| {
            it.code() != BUNDLER_FOR_OTHER_MODULES
                && !self.is_about_a_guess(it)
                && misplaced_file(it).is_none_or(|name| {
                    !self.has_check_file(name) && !packages.contains(&self.path(name))
                })
        };
        let diagnostics = diagnostics.iter().filter(is_kept).map(|it| self.without_check_files(it));
        let misplaced = self.misplaced_root_files(&packages);
        diagnostics.chain(misplaced).chain(self.unreadable_root_files()).collect()
    }

    /// The errors about root files at a wrong place that no source imports. For tsrs, they are errors
    /// in the type-check files, which do. Without these, they are at no place.
    fn misplaced_root_files(&self, packages: &FxHashSet<Path>) -> Vec<Diagnostic> {
        let files = self.program.get_source_files().iter().copied();
        let found = files
            .filter(|&file| self.is_check_file(file))
            .flat_map(|file| self.program.get_include_processor_diagnostics(file));
        let is_root_file = |diagnostic: &P<TsDiagnostic>| {
            misplaced_file(diagnostic).is_some_and(|name| {
                !self.is_about_a_guess(diagnostic)
                    && !self.has_check_file(name)
                    && !packages.contains(&self.path(name))
            })
        };
        let found = found.filter(is_root_file).map(|diagnostic| {
            let code = diagnostic.code();
            let category = diagnostic.category().into();
            Diagnostic::global(code, category, self.without_check_files(&diagnostic).message)
        });
        found.collect()
    }

    /// The errors about root files that are there, but could not be read. tsrs leaves them out.
    fn unreadable_root_files(&self) -> impl Iterator<Item = Diagnostic> {
        let program = self.program;
        let is_unreadable = |name: &&String| {
            let fs = program.host().fs();
            program.is_missing_path(&self.path(name))
                && fs.file_exists(name)
                // Not one with another extension.
                && fs.read_file(name).is_none()
        };
        self.root_files().iter().filter(is_unreadable).map(|name| {
            let mut message = explanation(&messages::FILE_0_NOT_FOUND, &[name]);
            let mut why = explanation(&messages::THE_FILE_IS_IN_THE_PROGRAM_BECAUSE_COLON, &[]);
            why.next.push(explanation(&messages::ROOT_FILE_SPECIFIED_FOR_COMPILATION, &[]));
            message.next.push(why);
            Diagnostic::global(messages::FILE_0_NOT_FOUND.code(), Category::Error, message)
        })
    }

    /// Whether an error says that a file is outside of a `rootDir` that nobody has set.
    fn is_about_a_guess(&self, diagnostic: &TsDiagnostic) -> bool {
        let [not_under_root, _] = WRONG_PLACES;
        self.guesses_root_dir() && diagnostic.code() == not_under_root.code()
    }

    /// The files that are of packages for ngtsc. It looks for errors about places before there is
    /// something in the type-check files, which lead to the directives of others by relative paths. So
    /// tsrs does not take a source for one of a package that `node_modules` has a link to, once a
    /// template there is checked.
    fn files_of_packages(&self) -> LazyCell<FxHashSet<Path>, impl FnOnce() -> FxHashSet<Path>> {
        LazyCell::new(|| {
            let files = self.program.get_source_files().iter().copied();
            let check_files = files.filter(|&file| self.is_check_file(file)).collect();
            let sources = self.root_files().iter().filter_map(|name| self.file(name)).collect();
            let sources = files_without_packages(self.program, sources);
            let mut packages = files_without_packages(self.program, check_files);
            packages.retain(|path| !sources.contains(path));
            packages
        })
    }

    /// By the name of a file, the errors in it that say why another one is in the program.
    pub(crate) fn inclusion_diagnostics(&self) -> FxHashMap<String, Vec<Diagnostic>> {
        let packages = self.files_of_packages();
        let mut result = FxHashMap::default();
        for &file in self.program.get_source_files() {
            let mut found = self.program.get_include_processor_diagnostics(file);
            found.retain(|diagnostic| {
                let name = misplaced_file(diagnostic);
                !self.is_about_a_guess(diagnostic)
                    && name.is_none_or(|name| !packages.contains(&self.path(name)))
            });
            if !found.is_empty() && !self.is_check_file(file) {
                let found = found.iter().map(|diagnostic| self.without_check_files(diagnostic));
                result.insert(file.file_name().to_string(), found.collect());
            }
        }
        result
    }

    /// For each source file that should not be in the program, the same about its type-check file.
    /// TypeScript finds that at the start of the source, where the reference is, unless the source
    /// has no errors at all, such as one with `@ts-nocheck`.
    pub(crate) fn misplaced_check_files(&self) -> FxHashMap<String, Vec<Diagnostic>> {
        let mut result: FxHashMap<String, Vec<Diagnostic>> = FxHashMap::default();
        let program = self.program;
        let sources = program.get_source_files().iter().filter(|&&file| !self.is_check_file(file));
        let mut diagnostics = program.get_options_diagnostics();
        diagnostics
            .extend(sources.flat_map(|&file| program.get_include_processor_diagnostics(file)));
        // Those of sources that only declaration files import are not reported if these are not checked.
        diagnostics.extend(self.unreported_misplaced_files());
        let packages = self.files_of_packages();
        let mut roots: Option<FxHashSet<&String>> = None;
        for diagnostic in diagnostics {
            let Some(name) = misplaced_file(&diagnostic) else { continue };
            if self.is_about_a_guess(&diagnostic) || packages.contains(&self.path(name)) {
                continue;
            }
            let check_file = shim_for(name);
            // Only TypeScript files have one, but for those of which it takes the place.
            if check_file == name || replaces_source(name) || self.has_check_file(name) {
                continue;
            }
            let Some(file) = self.file(name) else { continue };
            let known = result.entry(name.to_string()).or_default();
            if known.iter().any(|known| known.code == diagnostic.code()) {
                continue;
            }
            let mut message = self.misplaced_message(&diagnostic, &check_file);
            let roots = roots.get_or_insert_with(|| self.root_files().iter().collect());
            if roots.contains(&name.to_string()) {
                // Two reasons.
                message.next.push(MessageChain {
                    next: vec![
                        explanation(&messages::REFERENCED_VIA_0_FROM_FILE_1, &[&"", &name]),
                        explanation(&messages::ROOT_FILE_SPECIFIED_FOR_COMPILATION, &[]),
                    ],
                    ..explanation(&messages::THE_FILE_IS_IN_THE_PROGRAM_BECAUSE_COLON, &[])
                });
            }
            known.push(Diagnostic {
                location: Some(Location::new(&self.source_text(file), 0, 0)),
                ..Diagnostic::global(diagnostic.code(), diagnostic.category().into(), message)
            });
        }
        result
    }

    /// An error for each source file that should not be in the program, if there can be some that
    /// tsrs does not report.
    fn unreported_misplaced_files(&self) -> Vec<P<TsDiagnostic>> {
        let (program, options) = (self.program, self.options());
        if !options.skip_lib_check.is_true() {
            return Vec::new();
        }
        // `getCommonSourceDirectory`, which `verifyCompilerOptions` needs for these options.
        let root = match (options.root_dir.as_str(), options.config_file_path.as_str()) {
            ("", project) => tspath::get_directory_path(project),
            (root, _) => root.to_string(),
        };
        let places = [&options.out_dir, &options.root_dir, &options.source_root, &options.map_root];
        let has_place = places.iter().any(|place| !place.is_empty())
            || options.get_emit_declarations() && !options.declaration_dir.is_empty();
        let has_root = has_place && !root.is_empty() && !self.guesses_root_dir();
        let root = Some(root.as_str()).filter(|_| has_root);
        let compare = tspath::ComparePathsOptions {
            use_case_sensitive_file_names: program.use_case_sensitive_file_names(),
            current_directory: program.get_current_directory().to_string(),
        };
        let listed: Option<FxHashSet<&String>> =
            options.composite.is_true().then(|| self.root_files().iter().collect());
        let mut found = Vec::new();
        for file in program.get_source_files() {
            let name = file.file_name().to_string();
            let outside = root.filter(|root| !tspath::contains_path(root, &name, &compare));
            let is_unlisted = listed.as_ref().is_some_and(|listed| !listed.contains(&name));
            if outside.is_none() && !is_unlisted
                || self.is_check_file(*file)
                || !program.source_file_may_be_emitted(*file, false)
            {
                continue;
            }
            let [not_under_root, not_listed] = WRONG_PLACES;
            if let Some(root) = outside {
                found.push(new_compiler_diagnostic(not_under_root, &[&name, &root]));
            }
            if is_unlisted {
                let project = &options.config_file_path;
                found.push(new_compiler_diagnostic(not_listed, &[&name, project]));
            }
        }
        found
    }

    /// Says of `name` what a diagnostic says of another file. tsrs does not have the name of the
    /// tsconfig, since the options are read as `ngc` does it.
    fn misplaced_message(&self, diagnostic: &TsDiagnostic, name: &str) -> MessageChain {
        let options = self.options();
        let project = match diagnostic.message_args().get(1).map_or("", String::as_str) {
            "" => &options.config_file_path,
            directory if directory == options.root_dir => self.given_root_dir(),
            directory => directory,
        };
        diagnostic.message().map_or_else(
            || message_of(diagnostic),
            |message| explanation(message, &[&name, &project]),
        )
    }

    /// Copies a diagnostic. Type-check files are no reason for a file to be in the program.
    pub(crate) fn without_check_files(&self, diagnostic: &TsDiagnostic) -> Diagnostic {
        let mut result = from_tsrs(diagnostic, self);
        if let Some(name) = misplaced_file(diagnostic) {
            result.message.text = self.misplaced_message(diagnostic, name).text;
        }
        let is_explanation = |chain: &P<TsDiagnostic>| {
            chain.code() == messages::THE_FILE_IS_IN_THE_PROGRAM_BECAUSE_COLON.code()
        };
        let chain = diagnostic.message_chain();
        let Some(index) = chain.iter().position(is_explanation) else { return result };
        let is_kept = |reason: &TsDiagnostic| {
            !reason.message_args().iter().any(|argument| self.has_check_file(argument))
        };
        let reasons = &mut result.message.next[index].next;
        let mut from = chain[index].message_chain().iter();
        let before = reasons.len();
        reasons.retain(|_| from.next().is_none_or(|reason| is_kept(reason)));
        if reasons.len() == before {
            return result;
        }
        // One reason is not repeated if the diagnostic is where it is.
        let is_there =
            result.location.as_ref().is_some_and(|it| !self.has_check_file(&it.file.name));
        if reasons.len() == 1 && is_there {
            result.message.next.remove(index);
        }
        let mut from = diagnostic.related_information().iter();
        result.related.retain(|_| {
            let file = from.next().and_then(|related| related.file());
            file.is_none_or(|file| !self.is_check_file(file))
        });
        result
    }
}
