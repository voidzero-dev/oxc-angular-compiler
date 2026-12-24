//! The type-check files of a project, with what ngtsc finds while it makes them.
//!
//! `oxc_angular_project` knows the classes of a project, and `oxc_angular_tcb` writes their blocks.
//! This turns what they return into the data of this crate, and runs the checks of
//! [`crate::extended`] and [`crate::template_semantics`] on each template while its nodes are there.

use std::sync::{Arc, OnceLock};

use oxc_angular_binder::changes::Changes;
use oxc_angular_project::diagnostics::Diagnostic as ProjectDiagnostic;
use oxc_angular_project::ids::{ClassId, FileId};
use oxc_angular_project::options::Options;
use oxc_angular_project::project::Project;
use oxc_angular_project::registry::{Registry, TemplateErrors};
use oxc_angular_project::scope::TypeCheckScopes;
use oxc_angular_tcb::api::DiagnosticSeverity;
use oxc_angular_tcb::ngtsc::check_file as tcb;
use oxc_angular_tcb::ngtsc::diagnostics as tcb_diagnostics;
use oxc_angular_tcb::ngtsc::project::{BoundClass, CheckFiles, CheckOptions, CheckedFile};
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};

use crate::check_file::{
    CheckFile, CheckedClass, FindingPlace, ParseError, RelatedMessage, TemplateFinding,
    TemplateMapping,
};
use crate::compile::{Compilation, unknown_error};
use crate::config::Config;
use crate::diagnostic::{
    Category, Diagnostic, Location, MessageChain, RelatedInformation, ng_error_code,
};
use crate::extended::{CheckedTemplate, ExtendedTemplateChecker};
use crate::foreign_component::analyze_foreign_component_features;
use crate::probe::Candidate;
use crate::session::on_workers;
use crate::source_text::SourceText;
use crate::template_diagnostic::make_template_diagnostic;
use crate::template_semantics;
use crate::validation::{self, UnusedImports};

impl Config {
    /// The options of the project of this tsconfig.
    pub fn project_options(&self) -> Options {
        let angular_version = self.angular.version;
        let options = self.compiler_options();
        let root_dirs = options.root_dirs.clone();
        // `getRootDirs`
        let resource_dirs = root_dirs.clone().unwrap_or_else(|| {
            let is_set = !options.root_dir.is_empty();
            vec![if is_set { &options.root_dir } else { &self.current_directory }.clone()]
        });
        Options {
            angular_version,
            changes: self.angular.changes,
            preserve_whitespaces: self.angular.preserve_whitespaces == Some(true),
            strict_injection_parameters: self.angular.strict_injection_parameters == Some(true),
            strict_standalone: self.angular.strict_standalone == Some(true),
            enable_selectorless: self.angular.enable_selectorless == Some(true)
                && angular_version.is_some_and(|version| version.supports_selectorless()),
            root_dirs: root_dirs.unwrap_or_default(),
            resource_dirs,
        }
    }
}

/// The texts of source files that something is reported in. Each is read when it is needed.
struct Texts<'p> {
    project: &'p Project,
    /// What the version of Angular changed.
    changes: Changes,
    /// The files that are checked.
    known: FxHashMap<FileId, OnceLock<Arc<SourceText>>>,
}

impl<'p> Texts<'p> {
    fn new(project: &'p Project, changes: Changes, files: &[FileId]) -> Self {
        let known = files.iter().map(|&file| (file, OnceLock::new())).collect();
        Self { project, changes, known }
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
    foreign: Vec<TemplateFinding>,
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
        let texts = Texts::new(project, options.config.changes, files);
        let unused_imports = match options.config.unused_standalone_imports {
            DiagnosticSeverity::Error => Some(Category::Error),
            DiagnosticSeverity::Warning => Some(Category::Warning),
            DiagnosticSeverity::Suppress => None,
        };
        let mut made = CheckFiles::new(registry, scopes, options).all(files, |class| {
            let mut checked = check_templates(class, &texts, registry, extended);
            if class.nodes.is_some() && checked.foreign.is_empty() {
                checked.unused_imports = validation::check_unused_imports(
                    registry,
                    class.class,
                    class.bound,
                    &texts.get(class.class.file),
                    unused_imports,
                );
            }
            checked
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
            let CheckedFile { source, check_file, sources, found, template_errors, bind_errors } =
                made;
            let mut errors = ClassErrors::default();
            errors.templates.extend(template_errors);
            if let Some(file) = check_file {
                let text = texts.get(source);
                if let Some((_, error)) = &file.error {
                    let location = Location::new(&text, first_token(&text), text.utf16_len());
                    errors.fatal = Some(Diagnostic {
                        location: Some(location),
                        ..Diagnostic::global(
                            ng_error_code(error.code as u32),
                            Category::Error,
                            MessageChain::from_flattened(error.message.as_str()),
                        )
                    });
                }
                let file = convert(file, sources, found, text, &texts, registry, &mut errors);
                compilation.check_files.push(file);
            }
            if let Some((_, error)) = bind_errors.first() {
                errors.fatal = Some(unknown_error(format!("Error: {error}")));
            }
            add_class_diagnostics(registry, source, errors, &texts, compilation);
        }
    });
}

/// What is wrong in the classes of a file besides what the registry knows.
#[derive(Default)]
struct ClassErrors {
    /// What the templates have shown of their components.
    templates: FxHashMap<ClassId, TemplateErrors>,
    /// What [`crate::foreign_component`] finds.
    foreign: FxHashMap<ClassId, Vec<Diagnostic>>,
    /// The error that ends the compilation.
    fatal: Option<Diagnostic>,
}

/// `getStart()` of a source file, in UTF-16 units.
fn first_token(source: &SourceText) -> u32 {
    source.utf16(tsrs_scanner::skip_trivia(&source.text, 0))
}

/// The errors in the decorators of the classes of a file.
fn add_class_diagnostics(
    registry: &Registry<'_>,
    file: FileId,
    mut errors: ClassErrors,
    texts: &Texts<'_>,
    compilation: &mut Compilation,
) {
    for class in registry.project().classes(file) {
        let found = errors.templates.remove(&class).unwrap_or_default();
        let diagnostics = registry.class_diagnostics(class, found);
        let all = &mut compilation.non_template_diagnostics;
        all.extend(diagnostics.into_iter().map(|error| class_diagnostic(error, texts)));
        all.extend(errors.foreign.remove(&class).into_iter().flatten());
    }
    // ngtsc stops at the first one.
    if compilation.fatal_error.is_none() {
        compilation.fatal_error = errors.fatal;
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
    let message = MessageChain::from_flattened(error.message.as_str());
    let category = if error.is_warning { Category::Warning } else { Category::Error };
    Diagnostic {
        location: location(error.file, error.range),
        related: related.collect(),
        ..Diagnostic::global(ng_error_code(error.code), category, message)
    }
}

/// Runs the checks that look at the nodes of a template.
fn check_templates(
    class: BoundClass<'_, '_>,
    texts: &Texts<'_>,
    registry: &Registry<'_>,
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
            Some(SourceText::new(texts.project.path(*file), Arc::clone(text)))
        }
    };
    let template = CheckedTemplate {
        id: class.id,
        is_standalone: class.is_standalone,
        changes: extended.changes(),
        nodes,
        bound: class.bound,
        text: class.text,
        offsets: class.offsets,
        file: template_text.as_ref().unwrap_or(&source),
    };
    let component = registry.own_directive(class.class).and_then(|it| it.component.as_ref());
    let foreign = analyze_foreign_component_features(
        &template,
        component.is_some_and(|component| component.preserve_whitespaces),
    );
    if !foreign.is_empty() {
        return Checked { foreign, ..Checked::default() };
    }
    Checked {
        foreign,
        unused_imports: None,
        semantics: template_semantics::get_diagnostics_for_component(&template, &source),
        extended: extended.get_diagnostics_for_component(&template),
    }
}

/// The type-check file without the classes that ngtsc makes no block for. The errors of these go to
/// `errors`.
fn convert(
    file: tcb::CheckFile,
    sources: Vec<tcb::BlockSource>,
    found: Vec<Checked>,
    source: Arc<SourceText>,
    texts: &Texts<'_>,
    registry: &Registry<'_>,
    errors: &mut ClassErrors,
) -> CheckFile {
    let mut classes: Vec<CheckedClass> = file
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
                        TemplateMapping::indirect(&source, name, text, node, texts.changes)
                    }
                    tcb::TemplateMapping::External { file, text, node } => {
                        TemplateMapping::external(
                            texts.project.path(file),
                            text,
                            node,
                            texts.changes,
                        )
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
        let block = finding.block as usize;
        let class = classes.get(block)?;
        let is_reported = found.get(block).is_none_or(|checked| checked.foreign.is_empty());
        is_reported.then(|| template_finding(finding, class, &source, texts))
    });
    let genesis = genesis.collect();
    let (mut semantics, mut extended) = (Vec::new(), Vec::new());
    let mut failed = FxHashSet::default();
    for ((checked, block), class) in found.into_iter().zip(&file.blocks).zip(&classes) {
        if let (false, Some(mapping)) = (checked.foreign.is_empty(), &class.template) {
            let foreign = checked.foreign.into_iter().map(|finding| Diagnostic {
                type_check_id: Some(finding.id),
                ..make_template_diagnostic(
                    &source,
                    class,
                    mapping,
                    finding.span,
                    finding.category,
                    ng_error_code(finding.code),
                    finding.message.into(),
                    &finding.related,
                    Vec::new(),
                )
            });
            errors.foreign.insert(block.class, foreign.collect());
            failed.insert(class.id.clone());
        }
        semantics.extend(checked.semantics);
        extended.extend(checked.extended);
    }
    classes.retain(|class| !failed.contains(&class.id));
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
