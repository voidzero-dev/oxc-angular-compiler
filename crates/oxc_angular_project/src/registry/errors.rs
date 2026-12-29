//! The errors in what classes list.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`, `src/ngtsc/scope/src/util.ts`,
//! `scope/src/local.ts` (its last functions), `annotations/common/src/diagnostics.ts` and
//! `annotations/component/src/handler.ts` (`validateStandaloneImports`, `getNonLocalDiagnostics`).
//!
//! An error that only the text of one file decides, such as `imports` of a component that is not
//! standalone (NG2010), is of the one who reads the decorator.

use oxc_angular_binder::changes::Change;
use oxc_angular_binder::offsets::SourceRange;
use oxc_angular_binder::property_mapping::{ClassPropertyMapping, InputOrOutput};
use oxc_angular_compiler::component::metadata_reader::KEPT_DEFERRED_IMPORT;
use oxc_angular_compiler::parser::MAX_CALL_STACK_ERROR;
use rustc_hash::{FxHashMap, FxHashSet};

use super::explained;
use super::{
    ComponentScope, Dependency, DependencyKind, EmitInto, HostDirective, ImportFlags, NeededImport,
    NgModuleScope, Registry, ResolvedBase, host_directives,
};
use crate::diagnostics::{Diagnostic, RelatedInformation, UNKNOWN_ERROR_CODE};
use crate::evaluator::Resolved;
use crate::ids::{ClassId, FileId};
use crate::inheritance::FlatDirective;
use crate::project::Project;
use crate::record::{
    ClassError, ClassRecord, ComponentRecord, Constructor, DeferredImports, Expression, KeptImport,
    Place,
};
use crate::reference::{Owner, Reference};
use crate::sources::resources::{is_template_missing, missing_resources};

// The codes of upstream's `ErrorCode`.
pub(super) const VALUE_HAS_WRONG_TYPE: u32 = 1010;
const DIRECTIVE_INHERITS_UNDECORATED_CTOR: u32 = 2006;
const INJECTABLE_INHERITS_INVALID_CONSTRUCTOR: u32 = 2016;
const SERVICE_CONSTRUCTOR_DI: u32 = 2028;
const DIRECTIVE_MISSING_SELECTOR: u32 = 2004;
const UNDECORATED_PROVIDER: u32 = 2005;
const COMPONENT_INVALID_SHADOW_DOM_SELECTOR: u32 = 2009;
const COMPONENT_IMPORT_NOT_STANDALONE: u32 = 2011;
pub(super) const COMPONENT_UNKNOWN_IMPORT: u32 = 2012;
const HOST_DIRECTIVE_INVALID: u32 = 2013;
const HOST_DIRECTIVE_NOT_STANDALONE: u32 = 2014;
const HOST_DIRECTIVE_COMPONENT: u32 = 2015;
const HOST_DIRECTIVE_UNDEFINED_BINDING: u32 = 2017;
const HOST_DIRECTIVE_CONFLICTING_ALIAS: u32 = 2018;
const HOST_DIRECTIVE_MISSING_REQUIRED_BINDING: u32 = 2019;
const COMPONENT_UNKNOWN_DEFERRED_IMPORT: u32 = 2022;
const NON_STANDALONE_NOT_ALLOWED: u32 = 2023;
pub(super) const NGMODULE_INVALID_DECLARATION: u32 = 6001;
const IMPORT_GENERATION_FAILURE: u32 = 3004;
const NGMODULE_INVALID_IMPORT: u32 = 6002;
const NGMODULE_INVALID_EXPORT: u32 = 6003;
const NGMODULE_INVALID_REEXPORT: u32 = 6004;
const NGMODULE_REEXPORT_NAME_COLLISION: u32 = 6006;
const NGMODULE_DECLARATION_NOT_UNIQUE: u32 = 6007;
const NGMODULE_DECLARATION_IS_STANDALONE: u32 = 6008;
const NGMODULE_BOOTSTRAP_IS_STANDALONE: u32 = 6009;
const DEFERRED_DEPENDENCY_IMPORTED_EAGERLY: u32 = 8014;
const DEFER_BLOCK_MISSING_NAME_PARAMETER: u32 = 11100;
const DEFER_BLOCK_UNKNOWN_NAME_PARAMETER: u32 = 11101;
const DEFER_BLOCK_INVALID_NAME_PARAMETER: u32 = 11102;

/// The errors in a component that only its bound template shows.
#[derive(Clone, Debug, Default)]
pub struct TemplateErrors {
    /// Its file cannot import a class that the template uses ([`Registry::import_error`]). ngtsc
    /// then resolves no more of the component.
    pub import: Option<Diagnostic>,
    /// The names of the `@defer` blocks do not fit ([`Registry::defer_block_errors`]).
    pub defer_blocks: Vec<Diagnostic>,
    /// The names in the `imports` of earlier components that these only need in `@defer` blocks, if
    /// it depends on them whether the component has an error ([`Registry::entries_to_defer`]).
    pub deferred_entries: Vec<SourceRange>,
    /// No error yet: the imports that can be in a cycle ([`Registry::import_cycles`]).
    pub needed_imports: Vec<NeededImport>,
}

/// The declarations that a component wants to defer and that have to stay
/// (`getNonRemovableDeferredImports`).
fn kept_imports<'c>(
    component: &'c ComponentRecord,
    found: &'c TemplateErrors,
) -> impl Iterator<Item = &'c KeptImport> {
    component.kept_deferred_imports.0.iter().filter(|import| {
        let is_deferred = |entry: &Place| found.deferred_entries.contains(&entry.0);
        import.entries.is_empty() || !import.entries.iter().all(is_deferred)
    })
}

/// An expression of a decorator, while its value becomes a list.
#[derive(Clone, Copy)]
pub(super) struct Origin<'p> {
    pub project: &'p Project,
    pub file: FileId,
    pub place: Place,
}

impl Origin<'_> {
    /// Where to report something about a value of the expression that is at `place`
    /// (`getOriginForDiagnostics`): there, if it is a part of the expression.
    pub fn of(&self, place: Option<(FileId, SourceRange)>) -> SourceRange {
        self.part(place).unwrap_or(self.place.0)
    }

    /// The place, if it is a part of the expression (`getIdentityInExpression`). One that is all of
    /// it stands for a name somewhere else: a list is no name of a class.
    pub fn part(&self, place: Option<(FileId, SourceRange)>) -> Option<SourceRange> {
        let expression = self.place.0;
        let (file, place) = place?;
        let is_inside = place.start >= expression.start && place.end <= expression.end;
        (file == self.file && is_inside && place != expression).then_some(place)
    }

    pub fn error(&self, code: u32, range: SourceRange, message: String) -> Diagnostic {
        Diagnostic { code, is_warning: false, file: self.file, range, message, related: Vec::new() }
    }

    /// `createValueHasWrongTypeError`. Upstream also says why a value is not known, for which the
    /// record has no reasons; see [`explained`](super::explained).
    pub fn wrong_type(
        &self,
        range: SourceRange,
        value: &Resolved<'_>,
        message: &str,
    ) -> Diagnostic {
        let mut related = Vec::new();
        let reason = match value {
            Resolved::Circular => {
                let message = MAX_CALL_STACK_ERROR.to_owned();
                return self.error(UNKNOWN_ERROR_CODE, self.place.0, message);
            }
            Resolved::Dynamic(_) | Resolved::Function(_) => {
                "Value could not be determined statically.".to_owned()
            }
            Resolved::Class(class) => {
                let record = self.project.incomplete_class(class.class);
                let message = "Reference is declared here.".to_owned();
                let range = record.place.0.name;
                related.push(RelatedInformation { file: class.class.file, range, message });
                format!("Value is a reference to '{}'.", record.name)
            }
            Resolved::Declaration(declaration) => {
                format!("Value is a reference to '{}'.", declaration.name)
            }
            value => format!("Value is of type '{}'.", value.describe(self.project, 1)),
        };
        let message = format!("{message}\n  {reason}");
        Diagnostic { related, ..self.error(VALUE_HAS_WRONG_TYPE, range, message) }
    }
}

/// The kind of a list of an NgModule, for which an error is.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ListKind {
    Import,
    Export,
}

impl ListKind {
    fn code(self) -> u32 {
        match self {
            Self::Import => NGMODULE_INVALID_IMPORT,
            Self::Export => NGMODULE_INVALID_EXPORT,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Self::Import => "import",
            Self::Export => "export",
        }
    }
}

/// The NgModule that declares something.
#[derive(Clone, Copy, Debug)]
pub(super) struct DeclaredBy {
    /// The NgModule.
    pub ng_module: ClassId,
    /// Whether it also exports it.
    pub is_exported: bool,
}

/// What a class is, for an error.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum ClassKind {
    Component,
    Directive,
    Pipe,
}

impl ClassKind {
    /// `None` if the class is neither.
    pub fn of(registry: &Registry<'_>, class: ClassId) -> Option<Self> {
        if let Some(directive) = registry.own_directive(class) {
            let is_component = directive.component.is_some();
            return Some(if is_component { Self::Component } else { Self::Directive });
        }
        registry.pipe(class).map(|_| Self::Pipe)
    }

    /// In a sentence that starts with it.
    fn title(self) -> &'static str {
        match self {
            Self::Component => "Component",
            Self::Directive => "Directive",
            Self::Pipe => "Pipe",
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Self::Component => "component",
            Self::Directive => "directive",
            Self::Pipe => "pipe",
        }
    }
}

/// The handler that finds that a class inherits a constructor.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum InheritedBy {
    Component,
    Directive,
    Injectable,
}

impl InheritedBy {
    fn name(self) -> &'static str {
        match self {
            Self::Component => "component",
            Self::Directive => "directive",
            Self::Injectable => "injectable",
        }
    }

    /// The decorator that the base class needs.
    fn base_decorator(self) -> &'static str {
        match self {
            Self::Component | Self::Directive => "Directive",
            Self::Injectable => "Injectable",
        }
    }
}

impl<'p> Registry<'p> {
    fn name_place(&self, class: ClassId, message: String) -> RelatedInformation {
        RelatedInformation { file: class.file, range: self.class(class).place.0.name, message }
    }

    /// The errors in the decorators of the classes of a source file, as far as no template is needed
    /// to find them. ngtsc shows each in the file that it is in, which is another one if an NgModule
    /// finds that it is in a cycle with one of that file.
    pub fn diagnostics(&self, file: FileId) -> Vec<Diagnostic> {
        let of_class = |class| self.class_diagnostics(class, TemplateErrors::default());
        let project = self.project();
        let of_classes = || project.classes(file).flat_map(of_class);
        project.keep_files(|| self.fatal_error(file).into_iter().chain(of_classes()).collect())
    }

    /// The error of a source file that the parser cannot read. It has no classes here.
    pub fn fatal_error(&self, file: FileId) -> Option<Diagnostic> {
        let error = self.project().record(file)?.fatal_error.as_deref()?;
        Some(Diagnostic {
            code: error.code,
            is_warning: error.is_warning,
            file,
            range: error.place.0,
            message: error.message.to_string(),
            related: Vec::new(),
        })
    }

    /// The errors of one class in the order of ngtsc. Each decorator is read by itself: first what
    /// its file alone decides, such as `imports` of a component that is not standalone, then what is
    /// wrong in what it lists: `imports` that are not standalone, declarations in two NgModules,
    /// host directives that are none.
    ///
    /// `found` is what its template has shown.
    pub fn class_diagnostics(&self, class: ClassId, found: TemplateErrors) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();
        let options = self.project().options();
        if options.skips_non_exported_classes
            && !options.changes.has(Change::StandaloneClassesAreExported)
            && !self.is_statically_exported(class)
        {
            return diagnostics;
        }
        self.add_analysis_diagnostics(class, &mut diagnostics);
        self.add_resolve_diagnostics(class, found, &mut diagnostics);
        self.add_injectable_diagnostics(class, &mut diagnostics);
        self.add_ng_module_diagnostics(class, &mut diagnostics);
        // Upstream has nothing but that error.
        if let Some(index) = diagnostics.iter().position(|it| it.code == UNKNOWN_ERROR_CODE) {
            return vec![diagnostics.swap_remove(index)];
        }
        diagnostics
    }

    /// Whether ngtsc checks the template and the host bindings of a class if its scope has no
    /// error: it is a component or directive, and nothing that was found so far is wrong with it.
    /// A component with [`TemplateErrors`] is not checked either. `found` is what is known of them.
    pub fn is_checked(&self, class: ClassId, found: TemplateErrors) -> bool {
        if self.own_directive(class).is_none() {
            return false;
        }
        // Only for the errors of the parser.
        if self.project().options().is_local {
            return true;
        }
        if self.is_poisoned(class) {
            return false;
        }
        // `TraitCompiler.typeCheck` needs the resolution, which there is none of with an error.
        let mut diagnostics = Vec::new();
        self.add_resolve_diagnostics(class, found, &mut diagnostics);
        diagnostics.is_empty()
    }

    /// Whether ngtsc binds the template of a component to find what it uses. It does so whatever
    /// else is wrong with the class, unless its analysis has failed, or a declaration that it wants
    /// to defer has to stay.
    pub fn is_bound(&self, class: ClassId, found: &TemplateErrors) -> bool {
        let component = self.own_directive(class).and_then(|own| own.component.as_deref());
        component.is_some_and(|component| kept_imports(component, found).next().is_none())
            && !self.is_poisoned(class)
            && self.component_scope(class).is_some()
    }

    /// The names in the `imports` of earlier components of its file that a component is waiting
    /// for: if these need all of the classes only in `@defer` blocks, the declarations with its
    /// `deferredImports` can go. Hardly any component has some.
    pub fn entries_to_defer(&self, class: ClassId) -> Vec<SourceRange> {
        let options = self.project().options();
        let component = self.own_directive(class).and_then(|own| own.component.as_deref());
        let Some(component) = component else { return Vec::new() };
        if options.is_local || options.only_explicit_defers {
            return Vec::new();
        }
        let entries = component.kept_deferred_imports.0.iter().flat_map(|kept| &kept.entries);
        entries.map(|entry| entry.0).collect()
    }

    /// Those of `entries` that are names in the `imports` of a component for which only its
    /// `@defer` blocks need the class (`registerDeferrableCandidate`), as `is_deferred` says.
    pub fn deferred_entries(
        &self,
        component: ClassId,
        entries: &[SourceRange],
        is_deferred: &dyn Fn(ClassId) -> bool,
    ) -> Vec<SourceRange> {
        let Some(imports) = &self.directive_lists(component).imports else { return Vec::new() };
        let references = imports.references.iter().filter_map(|reference| {
            let (file, place) = reference.place?;
            let is_deferred = file == component.file
                && entries.contains(&place)
                && self.is_standalone(reference.class) == Some(true)
                && is_deferred(reference.class);
            is_deferred.then_some(place)
        });
        references.collect()
    }

    /// The error if the compiled file of a component cannot import a class that its template uses
    /// (`componentDependenciesToDeclarations`). `is_used` says which directives and pipes of its
    /// scope it uses.
    pub fn import_error(
        &self,
        component: ClassId,
        is_used: &dyn Fn(ClassId) -> bool,
    ) -> Option<Diagnostic> {
        let into = EmitInto::SourceFile(component.file);
        self.used_dependencies(component, is_used).find_map(|dependency| {
            let class = dependency.reference.class;
            let is_ng_module = dependency.kind == DependencyKind::NgModule;
            let error = self.emit_class(&dependency.reference, into, ImportFlags::default());
            let reason = error.err()?;
            let kind = if is_ng_module { "NgModule" } else { ClassKind::of(self, class)?.name() };
            let range = self.class(component).place.0.name;
            Some(self.unable_to_import(class, kind, (component.file, range), &reason))
        })
    }

    /// What the compiled file of a component has to refer to, in the order in which upstream does
    /// it. All NgModules of the scope are part of it.
    pub(super) fn used_dependencies(
        &self,
        component: ClassId,
        is_used: &dyn Fn(ClassId) -> bool,
    ) -> impl Iterator<Item = &Dependency<'p>> {
        let scope = self.scope_dependencies(component).unwrap_or_default();
        let version = self.project.options().angular_version;
        let are_pipes_last = version.is_none_or(|version| version.imports_pipes_last());
        let is_pipe = |dependency: &&Dependency<'p>| {
            are_pipes_last && dependency.kind == DependencyKind::Pipe
        };
        let (pipes, others): (Vec<_>, Vec<_>) = scope.into_iter().partition(is_pipe);
        others.into_iter().chain(pipes).filter(move |dependency| {
            let class = dependency.reference.class;
            let is_ng_module = dependency.kind == DependencyKind::NgModule;
            class != component && (is_ng_module || is_used(class))
        })
    }

    /// What a component has in its scope.
    fn scope_dependencies(&self, component: ClassId) -> Option<Vec<&Dependency<'p>>> {
        Some(match self.component_scope(component)? {
            ComponentScope::NgModule(ng_module) => {
                let scope = self.ng_module_scope(*ng_module)?.compilation.as_ref()?;
                scope.dependencies.iter().collect()
            }
            ComponentScope::Standalone(scope) => {
                scope.deferred_dependencies.iter().chain(&scope.dependencies).collect()
            }
            ComponentScope::Selectorless(scope) => {
                scope.dependencies.iter().map(|(_, dependency)| dependency).collect()
            }
        })
    }

    /// `assertSuccessfulReferenceEmit`
    fn unable_to_import(
        &self,
        class: ClassId,
        kind: &str,
        (file, range): (FileId, SourceRange),
        reason: &str,
    ) -> Diagnostic {
        let ClassRecord { name, place, .. } = self.class(class);
        Diagnostic {
            code: IMPORT_GENERATION_FAILURE,
            is_warning: false,
            file,
            range,
            message: format!("Unable to import {kind} {name}.\n  {reason}"),
            related: vec![RelatedInformation {
                file: class.file,
                range: place.0.class,
                message: format!("The {kind} is declared here."),
            }],
        }
    }

    /// The error if the metadata of a class cannot refer to one that it lists (`toR3Reference`): by
    /// a name that its file has, and by one that a declaration file can have. The error is at
    /// `origin`.
    pub(super) fn reference_error(
        &self,
        class: ClassId,
        reference: &Reference<'p>,
        origin: (FileId, SourceRange),
    ) -> Option<Diagnostic> {
        let into = EmitInto::SourceFile(class.file);
        let in_declaration = ImportFlags {
            force_new_import: true,
            allow_type_imports: true,
            ..ImportFlags::default()
        };
        let mut flags = [ImportFlags::default(), in_declaration].into_iter();
        let reason = flags.find_map(|flags| self.emit_class(reference, into, flags).err())?;
        Some(self.unable_to_import(reference.class, "class", origin, &reason))
    }

    /// The errors in the names of the `@defer` blocks of a component (`resolveDeferBlocks`).
    pub fn defer_block_errors<'n>(
        &self,
        class: ClassId,
        names: impl Iterator<Item = Option<&'n str>>,
    ) -> Vec<Diagnostic> {
        let record = self.class(class);
        let component = record.directive.as_deref().and_then(|own| own.component.as_deref());
        let field = component.and_then(|component| component.deferred_imports.as_ref());
        let range = field.map_or(record.place.0.class, |field| field.place().0);
        let by_block = self.directive_lists(class).deferred_imports_by_block.as_ref();
        let errors = names.filter_map(|name| {
            let (code, message) = match (by_block, name) {
                (Some(_), None) => (
                    DEFER_BLOCK_MISSING_NAME_PARAMETER,
                    "@defer block must specify a 'name' parameter (e.g. '@defer (name blockName)') \
                     when 'deferredImports' is defined."
                        .to_owned(),
                ),
                (Some(blocks), Some(name)) if !blocks.iter().any(|(block, _)| *block == name) => (
                    DEFER_BLOCK_UNKNOWN_NAME_PARAMETER,
                    format!(
                        "The 'name' parameter references block '{name}' which is missing from \
                         '@Component.deferredImports'."
                    ),
                ),
                (None, Some(_)) => (
                    DEFER_BLOCK_INVALID_NAME_PARAMETER,
                    "The 'name' parameter can only be used when '@Component.deferredImports' is \
                     defined."
                        .to_owned(),
                ),
                _ => return None,
            };
            Some(Diagnostic {
                code,
                is_warning: false,
                file: class.file,
                range,
                message,
                related: Vec::new(),
            })
        });
        errors.collect()
    }

    /// Those that the file of a class decides.
    fn add_errors<'e>(
        &self,
        class: ClassId,
        errors: impl IntoIterator<Item = &'e ClassError>,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        diagnostics.extend(errors.into_iter().map(|error| {
            if let Some(value) = &error.value
                && let Some(error) = explained::wrong_value(self.project(), class, error, value)
            {
                return error;
            }
            Diagnostic {
                code: error.code,
                is_warning: error.is_warning,
                file: error.file.unwrap_or(class.file),
                range: error.place.0,
                message: error.message.to_string(),
                related: error
                    .related
                    .iter()
                    .map(|related| RelatedInformation {
                        file: related.file.unwrap_or(class.file),
                        range: related.place.0,
                        message: related.message.to_string(),
                    })
                    .collect(),
            }
        }));
    }

    /// What the handlers of `@Service` and `@Injectable` find.
    fn add_injectable_diagnostics(&self, class: ClassId, diagnostics: &mut Vec<Diagnostic>) {
        let Some(injectable) = self.class(class).injectable.as_deref() else { return };
        self.add_errors(class, &injectable.errors.0, diagnostics);
        if self.project().options().is_local || self.is_left_out(class, false) {
            return;
        }
        if injectable.is_service {
            match self.has_constructor_parameters(class) {
                Ok(true) => {
                    let message = "@Service class cannot use constructor dependency injection. \
                                   Use the `inject` function instead.";
                    let message = message.to_owned();
                    diagnostics.push(self.at_name(class, SERVICE_CONSTRUCTOR_DI, message));
                }
                Ok(false) => {}
                Err(error) => diagnostics.push(error),
            }
        }
        if injectable.needs_constructor {
            diagnostics.extend(self.inherited_constructor(class, InheritedBy::Injectable));
        }
    }

    /// Whether the constructor of a class or the one that it inherits has parameters. The error is
    /// that a base class needs itself.
    fn has_constructor_parameters(&self, class: ClassId) -> Result<bool, Diagnostic> {
        let mut chain = vec![class];
        while let Some(&class) = chain.last() {
            match self.class(class).constructor {
                Constructor::WithParameters => return Ok(true),
                Constructor::Empty => return Ok(false),
                Constructor::Inherited => {}
            }
            match self.base_class(class) {
                ResolvedBase::Class(base) if !chain.contains(&base.class) => chain.push(base.class),
                ResolvedBase::Circular(error) => return Err((**error).clone()),
                _ => return Ok(false),
            }
        }
        Ok(false)
    }

    /// An error at the name of a class.
    fn at_name(&self, class: ClassId, code: u32, message: String) -> Diagnostic {
        Diagnostic {
            code,
            is_warning: false,
            file: class.file,
            range: self.class(class).place.0.name,
            message,
            related: Vec::new(),
        }
    }

    /// What the handler of NgModules finds.
    fn add_ng_module_diagnostics(&self, class: ClassId, diagnostics: &mut Vec<Diagnostic>) {
        let record = self.class(class);
        if record.ng_module.is_none() {
            return;
        }
        // It stops at the first list with an error, which has all foreign declarations, before
        // Angular 20 at wrong `schemas`, and at a class that cannot be imported. Then it does not
        // say what else it has found.
        let lists = self.ng_module_lists(class);
        if let Some(list) = lists.all().into_iter().find(|list| list.has_errors) {
            diagnostics.extend_from_slice(&list.errors);
            return;
        }
        if let Some(error) = self.schemas_error(class) {
            self.add_errors(class, [error], diagnostics);
            return;
        }
        if let Some(error) = &lists.reference_error {
            diagnostics.push(error.clone());
            return;
        }
        let ng_module = self.ng_module(class);
        if self.project().options().is_local {
            self.add_errors(class, &record.errors.0, diagnostics);
            return;
        }
        if let Some(bootstrap) = ng_module.and_then(|ng_module| ng_module.bootstrap.as_ref()) {
            self.validate_bootstrap(class, bootstrap, diagnostics);
        }
        self.add_errors(class, &record.errors.0, diagnostics);
        let Some(ng_module) = ng_module else { return };
        let Some(scope) = self.ng_module_scope(class) else { return };
        if let Some(error) = self.missing_selector(class, scope) {
            diagnostics.push(error);
            return;
        }
        diagnostics.extend(scope.diagnostics.iter().cloned());
        let providers = ng_module.providers.as_ref();
        self.validate_providers(class, providers, &lists.providers, diagnostics);
    }

    /// The error if an NgModule declares a directive without a selector. Upstream throws it.
    fn missing_selector(&self, class: ClassId, scope: &NgModuleScope<'p>) -> Option<Diagnostic> {
        if scope.compilation.as_ref()?.is_poisoned {
            return None;
        }
        let declared = &self.ng_module_lists(class).declarations.references;
        let mut declared = declared.iter().map(|reference| reference.class);
        let directive = declared.find(|&declared| {
            self.own_directive(declared).is_some_and(|own| own.selector.is_none())
        })?;
        let kind = ClassKind::of(self, directive)?.title();
        let ClassRecord { name, place, .. } = self.class(directive);
        Some(Diagnostic {
            code: DIRECTIVE_MISSING_SELECTOR,
            is_warning: false,
            file: directive.file,
            range: place.0.class,
            message: format!("{kind} {name} has no selector, please add it!"),
            related: Vec::new(),
        })
    }

    /// The errors for the classes in `providers` that nobody can create
    /// (`getProviderDiagnostics`).
    fn validate_providers(
        &self,
        class: ClassId,
        providers: Option<&Expression>,
        classes: &[Reference<'p>],
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let Some(providers) = providers else { return };
        let origin = Origin { project: self.project(), file: class.file, place: providers.place };
        for provided in classes {
            if self.is_injectable(provided.class) {
                continue;
            }
            let ClassRecord { name, place, .. } = self.class(provided.class);
            let message = format!(
                "The class '{name}' cannot be created via dependency injection, as it does not \
                 have an Angular decorator. This will result in an error at runtime.\n\n\
                 Either add the @Injectable() decorator to '{name}', or configure a different \
                 provider (such as a provider with 'useFactory').\n"
            );
            let related = RelatedInformation {
                file: provided.class.file,
                range: place.0.class,
                message: format!("'{name}' is declared here."),
            };
            diagnostics.push(Diagnostic {
                related: vec![related],
                ..origin.error(UNDECORATED_PROVIDER, origin.of(provided.place), message)
            });
        }
    }

    /// `validateNoImportOverlap`: the first class that a component has in `deferredImports` and
    /// gets from `imports`.
    fn import_overlap(&self, class: ClassId, field: &DeferredImports) -> Option<Diagnostic> {
        let Some(ComponentScope::Standalone(scope)) = self.component_scope(class) else {
            return None;
        };
        if scope.deferred_dependencies.is_empty() {
            return None;
        }
        let eager = scope.dependencies.iter().map(|dependency| dependency.reference.class);
        let eager = eager.collect::<FxHashSet<_>>();
        let mut deferred = scope.deferred_dependencies.iter();
        let deferred = deferred.find(|it| eager.contains(&it.reference.class))?;
        let origin = Origin { project: self.project(), file: class.file, place: field.place() };
        let message = format!(
            "`The `{}`` is imported via both `@Component.imports` and \
             `@Component.deferredImports`. To fix this, make sure that dependencies are imported \
             only once.",
            self.class(deferred.reference.class).name
        );
        let range = origin.of(deferred.reference.place);
        Some(origin.error(DEFERRED_DEPENDENCY_IMPORTED_EAGERLY, range, message))
    }

    /// Those that `analyze` of the handlers of directives, components and pipes finds. Of a class
    /// that is none of these it is what makes it so.
    fn add_analysis_diagnostics(&self, class: ClassId, diagnostics: &mut Vec<Diagnostic>) {
        let record = self.class(class);
        let errors = &record.errors.0;
        let Some(directive) = record.directive.as_deref() else {
            if record.ng_module.is_none() {
                self.add_errors(class, errors, diagnostics);
            }
            return;
        };
        let lists = self.directive_lists(class);
        let is_local = self.project().options().is_local;
        // It stops at an unreadable host directive, and stopped at a missing template. Then it
        // does not say what else it has found.
        let error = lists.host_directive_error.as_ref().or(lists.circular_error.as_ref());
        if let Some(error) = error.filter(|_| !is_local) {
            diagnostics.push(error.clone());
            return;
        }
        if directive.stops_at_component {
            self.add_errors(class, errors, diagnostics);
            return;
        }
        let is_fatal = !self.project().options().changes.has(Change::ComponentsWithoutTemplate)
            && is_template_missing(self.project(), class);
        if is_fatal {
            diagnostics.extend(missing_resources(self.project(), class).into_iter().next());
            return;
        }
        // Whether the class is standalone comes before what it imports, and the selector of a
        // shadow root after its styles.
        let is_first = |error: &&ClassError| error.code == NON_STANDALONE_NOT_ALLOWED;
        let is_last = |error: &&ClassError| error.code == COMPONENT_INVALID_SHADOW_DOM_SELECTOR;
        self.add_errors(class, errors.iter().filter(is_first), diagnostics);
        let imports = [&lists.imports, &lists.deferred_imports].into_iter().flatten();
        for list in imports.filter(|_| !is_local) {
            diagnostics.extend_from_slice(&list.errors);
        }
        let others = errors.iter().filter(|error| !is_first(error) && !is_last(error));
        self.add_errors(class, others, diagnostics);
        diagnostics.extend(missing_resources(self.project(), class));
        self.add_errors(class, errors.iter().filter(is_last), diagnostics);
    }

    /// Those that `resolve` of the handlers of directives, components and pipes finds. A class
    /// without metadata has none.
    fn add_resolve_diagnostics(
        &self,
        class: ClassId,
        found: TemplateErrors,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let is_local = self.project().options().is_local;
        if let Some(directive) = self.own_directive(class) {
            let lists = self.directive_lists(class);
            if let Some(component) = directive.component.as_deref() {
                let before = diagnostics.len();
                diagnostics.extend(kept_imports(component, &found).map(|import| Diagnostic {
                    code: DEFERRED_DEPENDENCY_IMPORTED_EAGERLY,
                    is_warning: false,
                    file: class.file,
                    range: import.place.0,
                    message: KEPT_DEFERRED_IMPORT.to_owned(),
                    related: Vec::new(),
                }));
                if diagnostics.len() > before {
                    return;
                }
                // Only the handler of components stops at an error of the analysis.
                if self.is_poisoned(class) {
                    return;
                }
                if is_local {
                    diagnostics.extend(found.defer_blocks);
                    return;
                }
                if let Some(error) = found.import {
                    diagnostics.push(error);
                    return;
                }
                let deferred = component.deferred_imports.as_ref();
                diagnostics.extend(deferred.and_then(|field| self.import_overlap(class, field)));
                diagnostics.extend(found.defer_blocks);
                if let (Some(list), Some(imports)) = (&lists.imports, &component.imports) {
                    let place = imports.place;
                    self.validate_imports(class, place, &list.references, false, diagnostics);
                }
                if let (Some(list), Some(imports)) = (&lists.deferred_imports, deferred) {
                    let place = imports.place();
                    self.validate_imports(class, place, &list.references, true, diagnostics);
                }
            }
            if is_local {
                return;
            }
            let providers = directive.providers.as_ref();
            self.validate_providers(class, providers, &lists.providers, diagnostics);
            let component = directive.component.as_deref();
            let providers = component.and_then(|component| component.view_providers.as_ref());
            self.validate_providers(class, providers, &lists.view_providers, diagnostics);
            diagnostics.extend(self.duplicate_declaration(class));
            let kind = match directive.component {
                Some(_) => InheritedBy::Component,
                None => InheritedBy::Directive,
            };
            diagnostics.extend(self.inherited_constructor(class, kind));
            if let (Some(hosts), Some(origin)) =
                (&lists.host_directives, &directive.host_directives)
            {
                self.validate_host_directives(class, origin, hosts, diagnostics);
            }
            if diagnostics.is_empty() {
                diagnostics.extend(self.circular_host_directive(class));
            }
        }
        if !is_local && self.pipe(class).is_some() {
            diagnostics.extend(self.duplicate_declaration(class));
        }
    }

    /// The error if the type check of a class meets a directive that is its own host directive:
    /// `HostDirectivesResolver` does not end. A component meets those that its template can use.
    fn circular_host_directive(&self, class: ClassId) -> Option<Diagnostic> {
        let is_circular = |class| host_directives::is_circular(self, class, &mut Vec::new());
        let directive = self.class(class).directive.as_deref()?;
        let checks_all = self.project().options().checks_host_bindings;
        if (checks_all || directive.component.is_some()) && is_circular(class) {
            let place = directive.host_directives.as_ref().map(|expression| expression.place.0);
            let place = place.unwrap_or(self.class(class).place.0.name);
            let error = self.at_name(class, UNKNOWN_ERROR_CODE, MAX_CALL_STACK_ERROR.to_owned());
            return Some(Diagnostic { range: place, ..error });
        }
        // Otherwise the directive has the error.
        if checks_all || directive.component.is_none() {
            return None;
        }
        let mut dependencies = self.scope_dependencies(class)?.into_iter();
        dependencies
            .any(|dependency| {
                dependency.kind == DependencyKind::Directive
                    && is_circular(dependency.reference.class)
            })
            .then(|| self.at_name(class, UNKNOWN_ERROR_CODE, MAX_CALL_STACK_ERROR.to_owned()))
    }

    /// The error for a class that inherits a constructor with parameters that nobody can inject
    /// (`checkInheritanceOfInjectable`).
    fn inherited_constructor(&self, class: ClassId, kind: InheritedBy) -> Option<Diagnostic> {
        let record = self.class(class);
        if record.constructor != Constructor::Inherited {
            return None;
        }
        let mut chain = vec![class];
        // `findInheritedCtor`
        let base = loop {
            let base = match self.base_class(*chain.last()?) {
                ResolvedBase::Class(base) => base.class,
                ResolvedBase::Circular(error) => return Some((**error).clone()),
                ResolvedBase::None | ResolvedBase::Dynamic => return None,
            };
            if chain.contains(&base) {
                return None;
            }
            chain.push(base);
            let is_injectable = self.is_injectable(base);
            let has_base = !matches!(self.base_class(base), ResolvedBase::None);
            let constructor = self.class(base).constructor;
            match constructor {
                Constructor::Inherited if !is_injectable || has_base => {}
                Constructor::WithParameters => break base,
                _ => return None,
            }
        };
        let kind_name = kind.name();
        let (name, base_name) = (&record.name, &self.class(base).name);
        if self.is_injectable(base) {
            let is_reported = self.class(base).has_invalid_constructor
                && !record.is_abstract
                && !self.is_in_declaration_file(base);
            return is_reported.then(|| {
                let message = format!(
                    "The {kind_name} {name} inherits its constructor from {base_name}, but the \
                     latter has a constructor parameter that is not compatible with dependency \
                     injection. Either add an explicit constructor to {name} or change \
                     {base_name}'s constructor to use parameters that are valid for DI."
                );
                self.at_name(class, INJECTABLE_INHERITS_INVALID_CONSTRUCTOR, message)
            });
        }
        let decorator = kind.base_decorator();
        let message = format!(
            "The {kind_name} {name} inherits its constructor from {base_name}, but the latter does \
             not have an Angular decorator of its own. Dependency injection will not be able to \
             resolve the parameters of {base_name}'s constructor. Either add a @{decorator} \
             decorator to {base_name}, or add an explicit constructor to {name}."
        );
        Some(self.at_name(class, DIRECTIVE_INHERITS_UNDECORATED_CTOR, message))
    }

    /// Whether a class can be injected (`InjectableClassRegistry.getInjectableMeta`). An error in a
    /// list takes that away with the metadata, but not from an `@Injectable` or a compiled class.
    fn is_injectable(&self, class: ClassId) -> bool {
        let record = self.class(class);
        if record.is_compiled {
            return true;
        }
        let is_read = || {
            (record.directive.is_none() || self.own_directive(class).is_some())
                && (record.ng_module.is_none() || self.ng_module(class).is_some())
        };
        if self.is_left_out(class, false) {
            // What is left is a standalone class.
            return record.is_injectable && self.is_standalone(class).is_some();
        }
        let injectable = record.injectable.as_deref();
        record.is_injectable && (injectable.is_some_and(|it| it.is_registered) || is_read())
    }

    /// `validateStandaloneImports`
    fn validate_imports(
        &self,
        class: ClassId,
        place: Place,
        references: &[Reference<'p>],
        is_deferred: bool,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let origin = Origin { project: self.project(), file: class.file, place };
        for reference in references {
            if let Some(is_standalone) = self.is_standalone(reference.class) {
                if !is_standalone {
                    let scope = match self.component_scope(reference.class) {
                        Some(&ComponentScope::NgModule(ng_module)) => {
                            let scope = self.ng_module_scope(ng_module);
                            scope.map(|scope| DeclaredBy {
                                ng_module,
                                is_exported: scope.exported.has(reference.class),
                            })
                        }
                        _ => None,
                    };
                    diagnostics.push(self.not_standalone(&origin, reference, scope));
                }
                continue;
            }
            if !is_deferred && self.ng_module(reference.class).is_some() {
                continue;
            }
            let (code, message) = if is_deferred {
                (
                    COMPONENT_UNKNOWN_DEFERRED_IMPORT,
                    "Component deferred imports must be standalone components, directives or pipes.",
                )
            } else {
                (
                    COMPONENT_UNKNOWN_IMPORT,
                    "Component imports must be standalone components, directives, pipes, or must \
                     be NgModules.",
                )
            };
            diagnostics.push(origin.error(code, origin.of(reference.place), message.to_owned()));
        }
    }

    /// `makeNotStandaloneDiagnostic`: something that `imports` lists is not standalone. `scope` is
    /// that of the NgModule that declares it, if there is one.
    fn not_standalone(
        &self,
        origin: &Origin<'_>,
        reference: &Reference<'p>,
        scope: Option<DeclaredBy>,
    ) -> Diagnostic {
        let class = reference.class;
        let kind = ClassKind::of(self, class).map_or("class", ClassKind::name);
        let mut message = format!(
            "The {kind} '{}' appears in 'imports', but is not standalone and cannot be imported \
             directly.",
            self.class(class).name
        );
        let mut related = Vec::new();
        if let Some(DeclaredBy { ng_module, is_exported }) = scope {
            let name = &self.class(ng_module).name;
            let message = if is_exported {
                format!("It can be imported using its '{name}' NgModule instead.")
            } else {
                format!(
                    "It's declared in the '{name}' NgModule, but is not exported. Consider \
                     exporting it and importing the NgModule instead."
                )
            };
            related.push(self.name_place(ng_module, message));
        } else {
            message += " It must be imported via an NgModule.";
        }
        let range = origin.of(reference.place);
        Diagnostic { related, ..origin.error(COMPONENT_IMPORT_NOT_STANDALONE, range, message) }
    }

    /// `makeDuplicateDeclarationError`
    fn duplicate_declaration(&self, class: ClassId) -> Option<Diagnostic> {
        let ng_modules = self.declaring_ng_modules(class);
        if ng_modules.len() < 2 {
            return None;
        }
        let kind = ClassKind::of(self, class)?.title();
        let name = &self.class(class).name;
        let related = ng_modules.iter().filter_map(|&ng_module| {
            let record = self.class(ng_module);
            let declarations = record.ng_module.as_deref()?.declarations.as_ref()?;
            let list = &self.ng_module_lists(ng_module).declarations.references;
            // Of a class that is there twice, upstream remembers the last one.
            let reference = list.iter().rfind(|reference| reference.class == class)?;
            let place = declarations.place;
            let origin = Origin { project: self.project(), file: ng_module.file, place };
            let range = match origin.part(reference.place) {
                Some(range) => range,
                None => record.place.0.name,
            };
            let message = format!(
                "'{name}' is listed in the declarations of the NgModule '{}'.",
                record.name
            );
            Some(RelatedInformation { file: ng_module.file, range, message })
        });
        Some(Diagnostic {
            code: NGMODULE_DECLARATION_NOT_UNIQUE,
            is_warning: false,
            file: class.file,
            range: self.class(class).place.0.name,
            message: format!("The {kind} '{name}' is declared by more than one NgModule."),
            related: related.collect(),
        })
    }

    /// `makeStandaloneBootstrapDiagnostic`
    fn validate_bootstrap(
        &self,
        class: ClassId,
        bootstrap: &Expression,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let origin = Origin { project: self.project(), file: class.file, place: bootstrap.place };
        for reference in &self.ng_module_lists(class).bootstrap.references {
            if !self.own_directive(reference.class).is_some_and(|own| own.is_standalone)
                || !self.is_read_before(reference.class, class)
            {
                continue;
            }
            let message = format!(
                "The `{}` class is a standalone component, which can not be used in the \
                 `@NgModule.bootstrap` array. Use the `bootstrapApplication` function for \
                 bootstrap instead.",
                self.class(reference.class).name
            );
            let related = RelatedInformation {
                file: class.file,
                range: self.class(class).place.0.class,
                message: "The 'bootstrap' array is present on this NgModule.".to_owned(),
            };
            let range = origin.of(reference.place);
            diagnostics.push(Diagnostic {
                related: vec![related],
                ..origin.error(NGMODULE_BOOTSTRAP_IS_STANDALONE, range, message)
            });
        }
    }

    /// Whether upstream knows the metadata of a class when it reads another one: it reads them one
    /// after the other, and takes those of declaration files when it needs them.
    fn is_read_before(&self, class: ClassId, other: ClassId) -> bool {
        let place = |class: ClassId| (self.project().source_place(class.file), class.index);
        self.is_in_declaration_file(class) || place(class) < place(other)
    }

    /// `validateHostDirectives`
    fn validate_host_directives(
        &self,
        class: ClassId,
        expression: &Expression,
        host_directives: &[HostDirective<'p>],
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let place = expression.place;
        let origin = Origin { project: self.project(), file: class.file, place };
        for host_directive in host_directives {
            let host = host_directive.directive.class;
            let name = &self.class(host).name;
            let range = origin.of(host_directive.directive.place);
            let mut report =
                |code, message: String| diagnostics.push(origin.error(code, range, message));
            let Some(meta) = self.directive(host) else {
                let message =
                    format!("{name} must be a standalone directive to be used as a host directive");
                report(HOST_DIRECTIVE_INVALID, message);
                continue;
            };
            if !meta.own.is_standalone {
                let message = format!("Host directive {name} must be standalone");
                report(HOST_DIRECTIVE_NOT_STANDALONE, message);
            }
            if meta.own.component.is_some() {
                let message = format!("Host directive {name} cannot be a component");
                report(HOST_DIRECTIVE_COMPONENT, message);
            }
            let inputs = host_directive.inputs.as_deref().unwrap_or_default();
            validate_mappings("input", name, inputs, &meta.inputs, &mut report);
            validate_required_inputs(name, inputs, meta, &mut report);
            let outputs = host_directive.outputs.as_deref().unwrap_or_default();
            validate_mappings("output", name, outputs, &meta.outputs, &mut report);
        }
    }
}

/// The names of the bindings that a host directive exposes, and what they are called
/// (`validateHostDirectiveMappings`).
fn validate_mappings<T: InputOrOutput>(
    kind: &str,
    name: &str,
    mappings: &[(&str, &str)],
    bindings: &ClassPropertyMapping<T>,
    report: &mut dyn FnMut(u32, String),
) {
    for (public_name, alias) in mappings {
        if !bindings.has_binding_property_name(public_name) {
            let message = format!(
                "Directive {name} does not have an {kind} with a public name of {public_name}."
            );
            report(HOST_DIRECTIVE_UNDEFINED_BINDING, message);
        }
        for binding in bindings.get_by_binding_property_name(alias) {
            if binding.binding_property_name() != *public_name {
                let message = format!(
                    "Cannot alias {kind} {public_name} of host directive {name} to {alias}, \
                     because it already has a different {kind} with the same public name."
                );
                report(HOST_DIRECTIVE_CONFLICTING_ALIAS, message);
            }
        }
    }
}

/// The required inputs of a host directive have to be exposed.
fn validate_required_inputs(
    name: &str,
    mappings: &[(&str, &str)],
    meta: &FlatDirective<'_>,
    report: &mut dyn FnMut(u32, String),
) {
    let is_exposed = |input: &str| mappings.iter().any(|(public_name, _)| *public_name == input);
    let missing: Vec<_> = meta
        .inputs
        .iter()
        .filter(|input| input.record.required && !is_exposed(input.binding_property_name))
        .map(|input| format!("'{}'", input.binding_property_name))
        .collect();
    if !missing.is_empty() {
        let plural = if missing.len() == 1 { "" } else { "s" };
        let missing = missing.join(", ");
        let message =
            format!("Required input{plural} {missing} from host directive {name} must be exposed.");
        report(HOST_DIRECTIVE_MISSING_REQUIRED_BINDING, message);
    }
}

/// The errors of the scope of an NgModule of a source file.
pub(super) struct ScopeErrors<'r, 'p> {
    pub registry: &'r Registry<'p>,
    /// The NgModule.
    pub class: ClassId,
    pub diagnostics: Vec<Diagnostic>,
}

impl<'p> ScopeErrors<'_, 'p> {
    /// Where to report something about an entry of a list (`getDiagnosticNode`).
    fn origin(&self, list: Option<&Expression>) -> Origin<'p> {
        let place = list.map_or(Place::new(0, 0), |list| list.place);
        Origin { project: self.registry.project(), file: self.class.file, place }
    }

    /// The list needs the scope that is being made. This is reported at the class.
    pub fn cycle(&mut self, kind: ListKind, reference: &Reference<'p>) {
        self.diagnostics.push(Diagnostic {
            code: kind.code(),
            is_warning: false,
            file: reference.class.file,
            range: self.registry.class(reference.class).place.0.name,
            message: format!("NgModule \"{}\" field contains a cycle", kind.name()),
            related: Vec::new(),
        });
    }

    /// `getReexports`, for the errors: the file of the NgModule gets an export for each class that
    /// it does not export already, with a name that is made of those of the NgModule and the class.
    pub fn colliding_reexports(&mut self, exported: &[Dependency<'p>]) {
        let project = self.registry.project();
        let mut known: FxHashMap<&str, ClassId> = FxHashMap::default();
        for Dependency { reference, .. } in exported {
            let class = reference.class;
            let name = self.registry.class(class).name.as_str();
            // What an absolute specifier leads to can be imported with that.
            if class.file == self.class.file
                || reference.owner != Owner::None
                || project.exports(self.class.file).name_of(class.file, name).is_some()
            {
                continue;
            }
            let other = *known.entry(name).or_insert(class);
            if other == class {
                continue;
            }
            let ng_module = &self.registry.class(self.class).name;
            let message = format!(
                "This directive/pipe is part of the exports of '{ng_module}' and shares the same name as another exported directive/pipe."
            );
            self.diagnostics.push(Diagnostic {
                code: NGMODULE_REEXPORT_NAME_COLLISION,
                is_warning: false,
                file: self.class.file,
                range: self.registry.class(self.class).place.0.name,
                message: format!(
                    "There was a name collision between two classes named '{name}', which are both part of the exports of '{ng_module}'.

    Angular generates re-exports of an NgModule's exported directives/pipes from the module's source file in certain cases, using the declared name of the class. If two classes of the same name are exported, this automatic naming does not work.

    To fix this problem please re-export one or both classes directly from this file."
                ),
                related: [other, class]
                    .map(|class| self.registry.name_place(class, message.clone()))
                    .into(),
            });
        }
    }

    /// `invalidTransitiveNgModuleRef`
    pub fn transitive(
        &mut self,
        kind: ListKind,
        reference: &Reference<'p>,
        list: Option<&Expression>,
    ) {
        let origin = self.origin(list);
        let message = format!(
            "This {} contains errors, which may affect components that depend on this NgModule.",
            kind.name()
        );
        self.diagnostics.push(origin.error(kind.code(), origin.of(reference.place), message));
    }

    /// `makeNotStandaloneDiagnostic`
    pub fn not_standalone(
        &mut self,
        reference: &Reference<'p>,
        list: Option<&Expression>,
        scope: Option<DeclaredBy>,
    ) {
        let diagnostic = self.registry.not_standalone(&self.origin(list), reference, scope);
        self.diagnostics.push(diagnostic);
    }

    /// `invalidRef`
    pub fn unknown(
        &mut self,
        kind: ListKind,
        reference: &Reference<'p>,
        list: Option<&Expression>,
    ) {
        let class = reference.class;
        let name = &self.registry.class(class).name;
        let (target, annotation) = match kind {
            ListKind::Import => ("NgModule", "@NgModule"),
            ListKind::Export => ("NgModule, Component, Directive, or Pipe", "Angular"),
        };
        let message = format!("'{name}' does not appear to be an {target} class.");
        let library = match reference.owner {
            Owner::Module { specifier, .. } => format!(" ({specifier})"),
            _ => String::new(),
        };
        let reason = if !self.registry.is_in_declaration_file(class) {
            format!("Is it missing an {annotation} annotation?")
        } else if self.registry.project().path(class.file).contains("node_modules") {
            format!(
                "This likely means that the library{library} which declares {name} is not \
                 compatible with Angular Ivy. Check if a newer version of the library is \
                 available, and update if so. Also consider checking with the library's authors to \
                 see if the library is expected to be compatible with Ivy."
            )
        } else {
            format!(
                "This likely means that the dependency{library} which declares {name} is not \
                 compatible with Angular Ivy."
            )
        };
        let origin = self.origin(list);
        self.diagnostics.push(Diagnostic {
            related: vec![self.registry.name_place(class, reason)],
            ..origin.error(kind.code(), origin.of(reference.place), message)
        });
    }

    /// A declaration is standalone.
    pub fn standalone_declaration(&mut self, reference: &Reference<'p>, list: Option<&Expression>) {
        let kind = ClassKind::of(self.registry, reference.class).map_or("Class", ClassKind::title);
        let message = format!(
            "{kind} {} is standalone, and cannot be declared in an NgModule. Did you mean to \
             import it instead?",
            self.registry.class(reference.class).name
        );
        let origin = self.origin(list);
        let range = origin.of(reference.place);
        self.diagnostics.push(origin.error(NGMODULE_DECLARATION_IS_STANDALONE, range, message));
    }

    /// A declaration is no directive, component or pipe.
    pub fn unknown_declaration(&mut self, reference: &Reference<'p>, list: Option<&Expression>) {
        let name = &self.registry.class(reference.class).name;
        let message = format!(
            "The class '{name}' is listed in the declarations of the NgModule '{}', but is not a \
             directive, a component, or a pipe. Either remove it from the NgModule's declarations, \
             or add an appropriate Angular decorator.",
            self.registry.class(self.class).name
        );
        let related =
            self.registry.name_place(reference.class, format!("'{name}' is declared here."));
        let origin = self.origin(list);
        let range = origin.of(reference.place);
        self.diagnostics.push(Diagnostic {
            related: vec![related],
            ..origin.error(NGMODULE_INVALID_DECLARATION, range, message)
        });
    }

    /// `invalidReexport`
    pub fn unknown_reexport(
        &mut self,
        reference: &Reference<'p>,
        list: Option<&Expression>,
        is_standalone: bool,
    ) {
        let reason = if is_standalone {
            "it must be imported first"
        } else if self.registry.is_in_declaration_file(reference.class) {
            "it must be imported via its NgModule first"
        } else {
            "it must be either declared by this NgModule, or imported here via its NgModule first"
        };
        let message = format!("Can't be exported from this NgModule, as {reason}");
        let origin = self.origin(list);
        let range = origin.of(reference.place);
        self.diagnostics.push(origin.error(NGMODULE_INVALID_REEXPORT, range, message));
    }
}
