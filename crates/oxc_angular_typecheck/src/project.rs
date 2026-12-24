//! The type-check files of a project, with what ngtsc finds while it makes them.
//!
//! `oxc_angular_project` knows the classes of a project, and `oxc_angular_tcb` writes their blocks.
//! This turns what they return into the data of this crate, and runs the checks of
//! [`crate::extended`] and [`crate::template_semantics`] on each template while its nodes are there.

use std::sync::{Arc, OnceLock};

use oxc_angular_compiler::AngularVersion;
use oxc_angular_project::diagnostics::Diagnostic as ProjectDiagnostic;
use oxc_angular_project::ids::{ClassId, FileId};
use oxc_angular_project::options::Options;
use oxc_angular_project::project::Project;
use oxc_angular_project::registry::Registry;
use oxc_angular_project::scope::TypeCheckScopes;
use oxc_angular_tcb::api::DiagnosticSeverity;
use oxc_angular_tcb::ngtsc::check_file as tcb;
use oxc_angular_tcb::ngtsc::diagnostics as tcb_diagnostics;
use oxc_angular_tcb::ngtsc::project::{BoundClass, CheckFiles, CheckOptions, CheckedFile};
use rayon::prelude::*;
use rustc_hash::FxHashMap;

use crate::check_file::{
    CheckFile, CheckedClass, FindingPlace, ParseError, RelatedMessage, TemplateFinding,
    TemplateMapping,
};
use crate::compile::{Compilation, unknown_error};
use crate::config::Config;
use crate::diagnostic::{Category, Diagnostic, Location, RelatedInformation, ng_error_code};
use crate::extended::{CheckedTemplate, ExtendedTemplateChecker};
use crate::probe::Candidate;
use crate::session::on_workers;
use crate::source_text::SourceText;
use crate::template_semantics;
use crate::validation::{self, UnusedImports};

impl Config {
    /// The options of the project of this tsconfig. `angular_version` is that of `@angular/core`;
    /// `None` is the newest.
    pub fn project_options(&self, angular_version: Option<AngularVersion>) -> Options {
        Options {
            angular_version,
            preserve_whitespaces: self.angular.preserve_whitespaces == Some(true),
            enable_selectorless: self.angular.enable_selectorless == Some(true),
            root_dirs: self.compiler_options().root_dirs.clone().unwrap_or_default(),
        }
    }
}

/// The texts of source files that something is reported in. Each is read when it is needed.
struct Texts<'p> {
    project: &'p Project,
    /// The files that are checked.
    known: FxHashMap<FileId, OnceLock<Arc<SourceText>>>,
}

impl<'p> Texts<'p> {
    fn new(project: &'p Project, files: &[FileId]) -> Self {
        Self { project, known: files.iter().map(|&file| (file, OnceLock::new())).collect() }
    }

    fn get(&self, file: FileId) -> Arc<SourceText> {
        let read = || {
            let path = self.project.path(file);
            let text = self.project.host().read(path).unwrap_or_default();
            Arc::new(SourceText::new(path, &*text))
        };
        self.known.get(&file).map_or_else(read, |text| Arc::clone(text.get_or_init(read)))
    }
}

/// What the checks of templates find in a class.
#[derive(Default)]
struct Checked {
    unused_imports: Option<UnusedImports>,
    semantics: Vec<Candidate>,
    extended: Vec<Candidate>,
}

/// Makes the type-check files of some source files in parallel, [on the workers](on_workers), and
/// adds them and all errors on the way to a compilation.
///
/// The files have to be in the order of the program ([`Session::source_files`]), as ngtsc reports
/// what is in them in this order. `options` has to say
/// [`CopySourceToTcb`](oxc_angular_tcb::ngtsc::context::InliningMode::CopySourceToTcb).
///
/// [`Session::source_files`]: crate::Session::source_files
pub fn check_sources<'r>(
    registry: &'r Registry<'r>,
    scopes: &TypeCheckScopes<'r>,
    options: CheckOptions<'_>,
    extended: &ExtendedTemplateChecker,
    files: &[FileId],
    compilation: &mut Compilation,
) {
    on_workers(|| {
        let project = registry.project();
        let texts = Texts::new(project, files);
        let unused_imports = match options.config.unused_standalone_imports {
            DiagnosticSeverity::Error => Some(Category::Error),
            DiagnosticSeverity::Warning => Some(Category::Warning),
            DiagnosticSeverity::Suppress => None,
        };
        let mut made = CheckFiles::new(registry, scopes, options).all(files, |class| Checked {
            unused_imports: validation::check_unused_imports(
                registry,
                class.class,
                class.bound,
                &texts.get(class.class.file),
                unused_imports.filter(|_| class.nodes.is_some()),
            ),
            ..check_templates(class, &texts, project, extended)
        });
        let angular_version = project.options().angular_version;
        compilation.validation.par_extend(made.par_iter_mut().filter_map(|made| {
            let unused = made.found.iter_mut().filter_map(|class| class.unused_imports.take());
            let file = texts.get(made.source);
            let found =
                validation::get_diagnostics_for_file(&file, unused.collect(), angular_version);
            (!found.is_empty()).then(|| (file.name.clone(), found))
        }));
        for made in made {
            let CheckedFile { source, check_file, sources, found, import_errors, bind_errors } =
                made;
            add_class_diagnostics(registry, source, import_errors, &texts, compilation);
            if let Some((_, error)) = bind_errors.first() {
                set_fatal_error(compilation, || unknown_error(format!("Error: {error}")));
            }
            let Some(file) = check_file else { continue };
            let source = texts.get(source);
            if let Some((_, error)) = &file.error {
                set_fatal_error(compilation, || {
                    let location = Location::new(&source, first_token(&source), source.utf16_len());
                    Diagnostic {
                        location: Some(location),
                        ..Diagnostic::global(
                            ng_error_code(error.code as u32),
                            Category::Error,
                            error.message.as_str(),
                        )
                    }
                });
            }
            compilation.check_files.push(convert(file, sources, found, source, &texts, registry));
        }
    });
}

/// ngtsc stops at the first one.
fn set_fatal_error(compilation: &mut Compilation, error: impl FnOnce() -> Diagnostic) {
    compilation.fatal_error.get_or_insert_with(error);
}

/// `getStart()` of a source file, in UTF-16 units.
fn first_token(source: &SourceText) -> u32 {
    source.utf16(tsrs_scanner::skip_trivia(&source.text, 0))
}

/// The errors in the decorators of the classes of a file.
fn add_class_diagnostics(
    registry: &Registry<'_>,
    file: FileId,
    import_errors: Vec<(ClassId, ProjectDiagnostic)>,
    texts: &Texts<'_>,
    compilation: &mut Compilation,
) {
    let mut import_errors: FxHashMap<_, _> = import_errors.into_iter().collect();
    for class in registry.project().classes(file) {
        let import_error = import_errors.remove(&class);
        let diagnostics = registry.class_diagnostics(class, import_error);
        compilation
            .non_template_diagnostics
            .extend(diagnostics.into_iter().map(|error| class_diagnostic(error, texts)));
    }
}

/// `makeDiagnostic`: an error in a class.
fn class_diagnostic(error: ProjectDiagnostic, texts: &Texts<'_>) -> Diagnostic {
    let location = |file, range: oxc_angular_binder::offsets::SourceRange| {
        Some(Location::new(&texts.get(file), range.start, range.end))
    };
    let related = error.related.into_iter().map(|related| RelatedInformation {
        code: 0,
        category: Category::Message,
        location: location(related.file, related.range),
        message: related.message.as_str().into(),
    });
    Diagnostic {
        location: location(error.file, error.range),
        related: related.collect(),
        ..Diagnostic::global(ng_error_code(error.code), Category::Error, error.message.as_str())
    }
}

/// Runs the checks that look at the nodes of a template.
fn check_templates(
    class: BoundClass<'_, '_>,
    texts: &Texts<'_>,
    project: &Project,
    extended: &ExtendedTemplateChecker,
) -> Checked {
    let (Some(nodes), Some(mapping)) = (class.nodes, &class.source.template) else {
        return Checked::default();
    };
    let source = texts.get(class.class.file);
    let template_text = match mapping {
        tcb::TemplateMapping::Direct => None,
        // Only the text is asked for here.
        tcb::TemplateMapping::Indirect { text, .. } => Some(SourceText::new("", Arc::clone(text))),
        tcb::TemplateMapping::External { file, text, .. } => {
            Some(SourceText::new(project.path(*file), Arc::clone(text)))
        }
    };
    let template = CheckedTemplate {
        id: class.id,
        is_standalone: class.is_standalone,
        nodes,
        bound: class.bound,
        text: class.text,
        offsets: class.offsets,
        file: template_text.as_ref().unwrap_or(&source),
    };
    Checked {
        unused_imports: None,
        semantics: template_semantics::get_diagnostics_for_component(&template, &source),
        extended: extended.get_diagnostics_for_component(&template),
    }
}

fn convert(
    file: tcb::CheckFile,
    sources: Vec<tcb::BlockSource>,
    found: Vec<Checked>,
    source: Arc<SourceText>,
    texts: &Texts<'_>,
    registry: &Registry<'_>,
) -> CheckFile {
    let classes: Vec<CheckedClass> = file
        .blocks
        .iter()
        .zip(sources)
        .map(|(block, from)| {
            let name = &registry.class(block.class).name;
            let parse_errors = from.parse_errors.into_iter();
            CheckedClass {
                id: block.id.clone(),
                name: name.to_string(),
                template: from.template.map(|mapping| match mapping {
                    tcb::TemplateMapping::Direct => TemplateMapping::Direct,
                    tcb::TemplateMapping::Indirect { text, node } => {
                        TemplateMapping::indirect(&source, name, text, node)
                    }
                    tcb::TemplateMapping::External { file, text, node } => {
                        TemplateMapping::external(texts.project.path(file), text, node)
                    }
                }),
                has_host_bindings: from.has_host_bindings,
                parse_errors: parse_errors
                    .map(|error| ParseError { span: error.span, message: error.message })
                    .collect(),
            }
        })
        .collect();
    let genesis = file.genesis.into_iter().filter_map(|finding| {
        let class = classes.get(finding.block as usize)?;
        Some(template_finding(finding, class, &source, texts))
    });
    let genesis = genesis.collect();
    let (mut semantics, mut extended) = (Vec::new(), Vec::new());
    for checked in found {
        semantics.extend(checked.semantics);
        extended.extend(checked.extended);
    }
    CheckFile {
        source,
        path: file.path,
        text: file.text,
        inline_source: None,
        copied_source: file.has_copied_source,
        classes,
        genesis,
        semantics,
        extended,
    }
}

fn template_finding(
    finding: tcb_diagnostics::Diagnostic,
    class: &CheckedClass,
    source: &Arc<SourceText>,
    texts: &Texts<'_>,
) -> TemplateFinding {
    use tcb_diagnostics::{RelatedFile, Source};
    TemplateFinding {
        id: class.id.clone(),
        place: match finding.source {
            Source::Template => FindingPlace::Template,
            Source::HostBindings => FindingPlace::HostBindings,
            Source::Class => FindingPlace::Class,
        },
        span: finding.span,
        category: match finding.category {
            tcb_diagnostics::Category::Warning => Category::Warning,
            tcb_diagnostics::Category::Error => Category::Error,
            tcb_diagnostics::Category::Suggestion => Category::Suggestion,
        },
        code: finding.code as u32,
        message: finding.message,
        related: finding
            .related
            .into_iter()
            .map(|related| RelatedMessage {
                text: related.text,
                span: related.span,
                file: related.file.map(|file| match file {
                    RelatedFile::Source => Arc::clone(source),
                    RelatedFile::File(file) => texts.get(file),
                }),
            })
            .collect(),
    }
}
