//! The type-check files of a project, with what ngtsc finds while it makes them.
//!
//! `oxc_angular_project` knows the classes of a project, and `oxc_angular_tcb` writes their blocks.
//! This turns what they return into the data of this crate, and runs the checks of
//! [`crate::extended`] and [`crate::template_semantics`] on each template while its nodes are there.

use std::sync::{Arc, OnceLock};

use oxc_angular_binder::changes::Changes;
use oxc_angular_project::diagnostics::{self, Diagnostic as ProjectDiagnostic};
use oxc_angular_project::ids::{ClassId, FileId};
use oxc_angular_project::options::Options;
use oxc_angular_project::project::Project;
use oxc_angular_project::registry::{
    NeededImport, Registry, TemplateErrors, check_file_in_place_of,
};
use oxc_angular_project::scope::TypeCheckScopes;
use oxc_angular_tcb::api::DiagnosticSeverity;
use oxc_angular_tcb::ngtsc::check_file as tcb;
use oxc_angular_tcb::ngtsc::diagnostics as tcb_diagnostics;
use oxc_angular_tcb::ngtsc::project::{
    BoundClass, CheckFiles, CheckOptions, CheckedFile, added_type_ctors,
};
use oxc_angular_tcb::ngtsc::shim::shim_for;
use rayon::prelude::*;
use rustc_hash::{FxHashMap, FxHashSet};
use tsrs_core::ModuleResolutionKind;

use crate::check_file::{
    CheckFile, CheckedClass, FindingPlace, ParseError, RelatedMessage, TemplateFinding,
    TemplateMapping,
};
use crate::compile::{Compilation, thrown_error};
use crate::config::Config;
use crate::diagnostic::{
    Category, Diagnostic, Location, MessageChain, RelatedInformation, ng_error_code,
};
use crate::errors::UNKNOWN_ERROR_CODE;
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
            let root_dir = self.root_dir();
            let is_set = !root_dir.is_empty();
            vec![if is_set { root_dir } else { &self.current_directory }.to_string()]
        });
        Options {
            angular_version,
            changes: self.angular.changes,
            preserve_whitespaces: self.angular.preserve_whitespaces == Some(true),
            strict_injection_parameters: self.angular.strict_injection_parameters == Some(true),
            strict_standalone: self.angular.strict_standalone == Some(true),
            is_partial: self.angular.compilation_mode.as_deref() == Some("partial"),
            is_local: self.angular.is_local(),
            skips_non_exported_classes: self.angular.compile_non_exported_classes == Some(false),
            generates_deep_reexports: self.angular.generate_deep_reexports == Some(true)
                && !self.angular.has_flat_module(),
            enable_selectorless: self.angular.enable_selectorless == Some(true)
                && angular_version.is_some_and(|version| version.supports_selectorless()),
            checks_host_bindings: self.angular.checks_host_bindings(),
            only_explicit_defers: self.angular.only_explicit_defer_dependency_imports == Some(true),
            root_dirs: root_dirs.unwrap_or_default(),
            needs_extensions: matches!(
                options.get_module_resolution_kind(),
                ModuleResolutionKind::NODE16 | ModuleResolutionKind::NODE_NEXT
            ),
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

/// What is known of a source file besides its type-check file.
#[derive(Default)]
struct Made {
    /// What its templates have shown of their components.
    template_errors: Vec<(ClassId, TemplateErrors)>,
    /// What [`crate::foreign_component`] finds.
    foreign: FxHashMap<ClassId, Vec<Diagnostic>>,
    /// The error that ends the compilation.
    fatal: Option<Diagnostic>,
    /// The other files that an error in a template points to.
    places: FxHashSet<FileId>,
    /// The directives that its type-check file needs a type constructor of ([`Additions`]).
    ///
    /// [`Additions`]: crate::additions::Additions
    added_type_ctors: Vec<ClassId>,
    /// The errors in the decorators of its classes, if they are known.
    classes: Option<ClassDiagnostics>,
}

#[derive(Default)]
struct ClassDiagnostics {
    all: Vec<Diagnostic>,
    /// The other files that they point to.
    places: FxHashSet<FileId>,
}

/// What is made of a source file.
struct NewFile {
    source: FileId,
    made: Made,
    check_file: Option<CheckFile>,
    validation: Vec<Diagnostic>,
}

/// The type-check files of a project and all that is found on the way to them.
///
/// They are kept for as long as nothing changes that they are made from, which the project knows
/// ([`Update::affected`]), or the text of a file that something in them points to. What is wrong in
/// the classes is also kept for as long as no file says something else to others, as any file can
/// decide it.
///
/// [`Update::affected`]: oxc_angular_project::project::Update::affected
#[derive(Default)]
pub struct Checks {
    made: FxHashMap<FileId, Made>,
    /// The source of each of [`Compilation::check_files`].
    sources: Vec<FileId>,
    /// The components of a library that need imports, see [`Registry::import_cycles`].
    needed_imports: FxHashMap<FileId, Vec<(ClassId, Vec<NeededImport>)>>,
    /// Those that cannot be compiled because of that, with the error. They are not checked.
    cyclic: FxHashMap<ClassId, ProjectDiagnostic>,
}

/// What [`Checks::update`] has to make again.
#[derive(Clone, Copy, Debug)]
pub struct Affected<'c> {
    /// Every source file that is new, or whose type-check file can be another one
    /// ([`Update::affected`]).
    ///
    /// [`Update::affected`]: oxc_angular_project::project::Update::affected
    pub sources: &'c [FileId],
    /// The files with a new text.
    pub changed: &'c FxHashSet<FileId>,
    /// Whether the errors in all classes can be other ones.
    pub all_classes: bool,
}

/// What is different in the type-check files after [`Checks::update`].
#[derive(Clone, Debug, Default)]
pub struct CheckFileChanges {
    /// The places in [`Compilation::check_files`] of those that are new or other ones.
    pub changed: Vec<usize>,
    /// The paths of those that there are no longer.
    pub removed: Vec<String>,
    /// All that is added to the texts of source files, by path.
    pub additions: Vec<(String, String)>,
}

impl Checks {
    /// Whether something in the type-check file of a source file points to one of `files`.
    pub fn points_to(&self, source: FileId, files: &FxHashSet<FileId>) -> bool {
        self.made.get(&source).is_some_and(|made| !made.places.is_disjoint(files))
    }

    /// Makes the type-check files of some source files in parallel, [on the workers](on_workers),
    /// and puts them and all errors on the way into a compilation. That has to be the one of the
    /// call before, if there was one.
    ///
    /// The [sources of the project](Project::sources) have to be in the order of the program
    /// ([`Session::source_files`]), as ngtsc reports what is in them in this order. `options` has to
    /// say [`CopySourceToTcb`](oxc_angular_tcb::ngtsc::context::InliningMode::CopySourceToTcb).
    ///
    /// [`Session::source_files`]: crate::Session::source_files
    pub fn update<'r>(
        &mut self,
        registry: &'r Registry<'r>,
        scopes: &TypeCheckScopes<'r>,
        options: CheckOptions<'_>,
        extended: &ExtendedTemplateChecker,
        affected: Affected<'_>,
        compilation: &mut Compilation,
    ) -> CheckFileChanges {
        on_workers(|| {
            let project = registry.project();
            let texts = Texts::new(project, options.config.changes, project.sources());
            let mut check_files: FxHashMap<FileId, CheckFile> =
                self.sources.drain(..).zip(compilation.check_files.drain(..)).collect();
            let mut changes = CheckFileChanges::default();
            let mut changed = FxHashSet::default();
            let mut made = make(registry, scopes, options, extended, affected.sources, &texts);
            if project.options().is_partial {
                let (files, failed) = self.find_cycles(registry, &made);
                made.retain(|new| !files.contains(&new.source));
                let options = CheckOptions { failed: Some(&failed), ..options };
                made.extend(make(registry, scopes, options, extended, &files, &texts));
            }
            for new in made {
                let NewFile { source, made, check_file, validation } = new;
                self.made.insert(source, made);
                let path = project.path(source);
                if validation.is_empty() {
                    compilation.validation.remove(path);
                } else {
                    compilation.validation.insert(path.to_string(), validation);
                }
                match check_file {
                    // One that is made again is often the same.
                    Some(new) if check_files.get(&source) != Some(&new) => {
                        changed.insert(source);
                        check_files.insert(source, new);
                    }
                    Some(_) => {}
                    None => {
                        let old = check_files.remove(&source);
                        changes.removed.extend(old.map(|file| file.path));
                    }
                }
            }

            for &source in project.sources() {
                let Some(file) = check_files.remove(&source) else { continue };
                if changed.contains(&source) {
                    changes.changed.push(self.sources.len());
                }
                self.sources.push(source);
                compilation.check_files.push(file);
            }
            changes.removed.extend(check_files.into_values().map(|file| file.path));
            if self.made.len() > project.sources().len() {
                let sources: FxHashSet<FileId> = project.sources().iter().copied().collect();
                self.made.retain(|source, _| sources.contains(source));
                let paths: FxHashSet<&str> =
                    sources.iter().map(|&source| project.path(source)).collect();
                compilation.validation.retain(|path, _| paths.contains(path.as_str()));
            }
            let wanted = self.made.values().flat_map(|made| &made.added_type_ctors);
            let mut wanted: Vec<ClassId> = wanted.copied().collect();
            wanted.sort_unstable();
            wanted.dedup();
            changes.additions.extend(wanted.chunk_by(|a, b| a.file == b.file).map(|classes| {
                let path = project.path(classes[0].file).to_string();
                (path, added_type_ctors(registry, classes.iter().copied()))
            }));
            // ngtsc stops at the first one.
            let mut made = project.sources().iter().filter_map(|source| self.made.get(source));
            compilation.fatal_error = made.find_map(|made| made.fatal.clone());
            self.find_class_diagnostics(registry, affected, &texts);
            let made = project.sources().iter().filter_map(|source| self.made.get(source));
            let found = made.filter_map(|made| made.classes.as_ref());
            compilation.non_template_diagnostics =
                found.flat_map(|classes| &classes.all).cloned().collect();
            changes
        })
    }

    /// Finds the components that would make a cycle of imports. These are not checked, so some files
    /// have to be made again: those of `made` that have such a component, and those where another
    /// component is one than before.
    fn find_cycles(
        &mut self,
        registry: &Registry<'_>,
        made: &[NewFile],
    ) -> (Vec<FileId>, FxHashSet<ClassId>) {
        let project = registry.project();
        for new in made {
            let components = new.made.template_errors.iter();
            let components = components.filter(|(_, found)| !found.needed_imports.is_empty());
            let components =
                components.map(|(class, found)| (*class, found.needed_imports.clone())).collect();
            self.needed_imports.insert(new.source, components);
        }
        let components = project.sources().iter().filter_map(|file| self.needed_imports.get(file));
        let components = components.flatten().map(|(class, needed)| (*class, needed.as_slice()));
        let cyclic: FxHashMap<_, _> = registry.import_cycles(components).into_iter().collect();
        let of = |cyclic: &FxHashMap<ClassId, ProjectDiagnostic>, file: FileId| -> Vec<ClassId> {
            project.classes(file).filter(|class| cyclic.contains_key(class)).collect()
        };
        let is_new: FxHashSet<FileId> = made.iter().map(|new| new.source).collect();
        let files = project.sources().iter().copied().filter(|&file| {
            let now = of(&cyclic, file);
            if is_new.contains(&file) { !now.is_empty() } else { now != of(&self.cyclic, file) }
        });
        let files = files.collect();
        let failed = cyclic.keys().copied().collect();
        self.cyclic = cyclic;
        (files, failed)
    }

    /// Finds the errors in the decorators of the classes of each file for which they are not known.
    fn find_class_diagnostics(
        &mut self,
        registry: &Registry<'_>,
        affected: Affected<'_>,
        texts: &Texts<'_>,
    ) {
        let project = registry.project();
        // Any file can be the one that ends a cycle.
        let cyclic = &self.cyclic;
        let has_cyclic: FxHashSet<FileId> = cyclic.keys().map(|class| class.file).collect();
        let is_known = |file: FileId, made: &Made| {
            let known = made.classes.as_ref().filter(|_| !affected.all_classes);
            known.is_some_and(|classes| classes.places.is_disjoint(affected.changed))
                && !has_cyclic.contains(&file)
        };
        let find = |file: FileId, made: &mut Made| {
            let mut classes = ClassDiagnostics::default();
            let fatal_error = registry.fatal_error(file);
            classes.all.extend(fatal_error.map(|error| class_diagnostic(error, texts)));
            for class in project.classes(file) {
                let mut templates = made.template_errors.iter();
                let found = templates.find(|(owner, _)| *owner == class);
                let mut found = found.map_or_default(|(_, found)| found.clone());
                if let Some(error) = cyclic.get(&class) {
                    found.import = Some(error.clone());
                }
                for error in registry.class_diagnostics(class, found) {
                    let related = error.related.iter().map(|related| related.file);
                    classes.places.extend(related.chain([error.file]).filter(|&it| it != file));
                    classes.all.push(class_diagnostic(error, texts));
                }
                classes.all.extend(made.foreign.get(&class).into_iter().flatten().cloned());
            }
            made.classes = Some(classes);
        };
        let mut unknown: Vec<(FileId, &mut Made)> = Vec::new();
        for (&file, made) in &mut self.made {
            if !is_known(file, made) {
                unknown.push((file, made));
            }
        }
        unknown.into_par_iter().with_min_len(16).for_each(|(file, made)| {
            project.keep_files(|| find(file, made));
        });
    }
}

/// Makes the type-check files of some source files, in any order.
fn make<'r>(
    registry: &'r Registry<'r>,
    scopes: &TypeCheckScopes<'r>,
    options: CheckOptions<'_>,
    extended: &ExtendedTemplateChecker,
    files: &[FileId],
    texts: &Texts<'_>,
) -> Vec<NewFile> {
    let unused_imports = match options.config.unused_standalone_imports {
        DiagnosticSeverity::Error => Some(Category::Error),
        DiagnosticSeverity::Warning => Some(Category::Warning),
        DiagnosticSeverity::Suppress => None,
    };
    let checked = CheckFiles::new(registry, scopes, options).all(files, |class| {
        let mut checked = check_templates(class, texts, registry, extended);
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
    let angular_version = registry.project().options().angular_version;
    let new_file = |checked: CheckedFile<Checked>| {
        let CheckedFile { source, check_file, sources, mut found, template_errors, bind_errors } =
            checked;
        let text = texts.get(source);
        let unused = found.iter_mut().filter_map(|class| class.unused_imports.take()).collect();
        let validation = validation::get_diagnostics_for_file(&text, unused, angular_version);
        let errors = template_errors.iter();
        let errors = errors.flat_map(|(_, found)| found.import.iter().chain(&found.defer_blocks));
        let places = errors.flat_map(|error| error.related.iter().map(|related| related.file));
        let places = places.filter(|&file| file != source).collect();
        let mut made = Made { template_errors, places, ..Made::default() };
        let check_file = check_file.map(|mut file| {
            made.added_type_ctors = std::mem::take(&mut file.added_type_ctors);
            if let Some((_, error)) = &file.error {
                let location = if error.is_in_check_file {
                    // The file is empty at that time.
                    let check_file = SourceText::new(shim_for(&text.name), String::new());
                    Location::new(&Arc::new(check_file), 0, 0)
                } else {
                    Location::new(&text, first_token(&text), text.utf16_len())
                };
                let related = error.declaration.map(|class| RelatedInformation {
                    code: 0,
                    category: Category::Message,
                    location: {
                        let range = registry.class(class).place.0.class;
                        Some(Location::new(&texts.get(class.file), range.start, range.end))
                    },
                    message: format!("The {} is declared here.", error.kind).into(),
                });
                made.places.extend(error.declaration.map(|class| class.file));
                made.fatal = Some(Diagnostic {
                    location: Some(location),
                    related: related.into_iter().collect(),
                    ..Diagnostic::global(
                        ng_error_code(error.code as u32),
                        Category::Error,
                        MessageChain::from_flattened(error.message.as_str()),
                    )
                });
            }
            convert(file, sources, found, text, texts, registry, &mut made)
        });
        if let Some((_, error)) = bind_errors.first() {
            made.fatal = Some(thrown_error(format!("Error: {error}")));
        }
        NewFile { source, made, check_file, validation }
    };
    checked.into_par_iter().map(new_file).collect()
}

/// `getStart()` of a source file, in UTF-16 units.
fn first_token(source: &SourceText) -> u32 {
    source.utf16(tsrs_scanner::skip_trivia(&source.text, 0))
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
    let code = match error.code {
        diagnostics::UNKNOWN_ERROR_CODE => UNKNOWN_ERROR_CODE,
        code => ng_error_code(code),
    };
    Diagnostic {
        location: location(error.file, error.range),
        related: related.collect(),
        ..Diagnostic::global(code, category, message)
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
        declared: class.declared,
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
/// `made`.
fn convert(
    file: tcb::CheckFile,
    sources: Vec<tcb::BlockSource>,
    found: Vec<Checked>,
    source: Arc<SourceText>,
    texts: &Texts<'_>,
    registry: &Registry<'_>,
    made: &mut Made,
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
                is_silent: block.is_silent,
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
        is_reported.then(|| template_finding(finding, class, &source, texts, &mut made.places))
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
            made.foreign.insert(block.class, foreign.collect());
            failed.insert(class.id.clone());
        }
        semantics.extend(checked.semantics);
        extended.extend(checked.extended);
    }
    classes.retain(|class| !failed.contains(&class.id));
    let path = check_file_in_place_of(&source.name).unwrap_or(file.path);
    CheckFile {
        source,
        path,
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
    places: &mut FxHashSet<FileId>,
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
                    RelatedFile::File(file) => {
                        places.insert(file);
                        texts.get(file)
                    }
                }),
            })
            .collect(),
    }
}
