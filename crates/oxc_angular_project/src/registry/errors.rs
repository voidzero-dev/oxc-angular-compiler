//! The errors in what classes list.
//!
//! Owner: graph. Ported from `@angular/compiler-cli`, `src/ngtsc/scope/src/util.ts`,
//! `scope/src/local.ts` (its last functions), `annotations/common/src/diagnostics.ts` and
//! `annotations/component/src/handler.ts` (`validateStandaloneImports`, `getNonLocalDiagnostics`).
//!
//! An error that only the text of one file decides, such as `imports` of a component that is not
//! standalone (NG2010), is of the one who reads the decorator.

use oxc_angular_binder::offsets::SourceRange;
use oxc_angular_binder::property_mapping::{ClassPropertyMapping, InputOrOutput};

use super::values::Resolved;
use super::{
    ComponentScope, Dependency, DependencyKind, EmitInto, HostDirective, ImportFlags, Registry,
    ResolvedBase,
};
use crate::diagnostics::{Diagnostic, RelatedInformation};
use crate::ids::{ClassId, FileId};
use crate::inheritance::FlatDirective;
use crate::project::Project;
use crate::record::{ClassError, ClassRecord, Constructor, DeferredImports, Expression, Place};
use crate::reference::{Owner, Reference};
use crate::sources::resources::missing_resources;

// The codes of upstream's `ErrorCode`.
const VALUE_HAS_WRONG_TYPE: u32 = 1010;
const DIRECTIVE_INHERITS_UNDECORATED_CTOR: u32 = 2006;
const INJECTABLE_INHERITS_INVALID_CONSTRUCTOR: u32 = 2016;
const SERVICE_CONSTRUCTOR_DI: u32 = 2028;
const COMPONENT_IMPORT_NOT_STANDALONE: u32 = 2011;
pub(super) const COMPONENT_UNKNOWN_IMPORT: u32 = 2012;
const HOST_DIRECTIVE_INVALID: u32 = 2013;
const HOST_DIRECTIVE_NOT_STANDALONE: u32 = 2014;
const HOST_DIRECTIVE_COMPONENT: u32 = 2015;
const HOST_DIRECTIVE_UNDEFINED_BINDING: u32 = 2017;
const HOST_DIRECTIVE_CONFLICTING_ALIAS: u32 = 2018;
const HOST_DIRECTIVE_MISSING_REQUIRED_BINDING: u32 = 2019;
const COMPONENT_UNKNOWN_DEFERRED_IMPORT: u32 = 2022;
pub(super) const NGMODULE_INVALID_DECLARATION: u32 = 6001;
const IMPORT_GENERATION_FAILURE: u32 = 3004;
const NGMODULE_INVALID_IMPORT: u32 = 6002;
const NGMODULE_INVALID_EXPORT: u32 = 6003;
const NGMODULE_INVALID_REEXPORT: u32 = 6004;
const NGMODULE_DECLARATION_NOT_UNIQUE: u32 = 6007;
const NGMODULE_DECLARATION_IS_STANDALONE: u32 = 6008;
const NGMODULE_BOOTSTRAP_IS_STANDALONE: u32 = 6009;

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

    /// The place, if it is a part of the expression.
    fn part(&self, place: Option<(FileId, SourceRange)>) -> Option<SourceRange> {
        let expression = self.place.0;
        let (file, place) = place?;
        let is_part =
            file == self.file && place.start >= expression.start && place.end <= expression.end;
        is_part.then_some(place)
    }

    pub fn error(&self, code: u32, range: SourceRange, message: String) -> Diagnostic {
        Diagnostic {
            code,
            is_warning: false,
            file: self.file,
            range,
            message,
            related: Vec::new(),
        }
    }

    /// `createValueHasWrongTypeError`. Upstream also says why a value is not known, for which the
    /// record has no reasons.
    pub fn wrong_type(
        &self,
        range: SourceRange,
        value: &Resolved<'_>,
        message: &str,
    ) -> Diagnostic {
        let mut related = Vec::new();
        let reason = match value {
            Resolved::Dynamic(_) => "Value could not be determined statically.".to_owned(),
            Resolved::Class(class) => {
                let record = self.project.incomplete_class(class.class);
                let message = "Reference is declared here.".to_owned();
                let range = record.place.0.name;
                related.push(RelatedInformation { file: class.class.file, range, message });
                format!("Value is a reference to '{}'.", record.name)
            }
            Resolved::Declaration { name } => format!("Value is a reference to '{name}'."),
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
    fn of(registry: &Registry<'_>, class: ClassId) -> Option<Self> {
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

    fn name(self) -> &'static str {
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
        let classes = self.project().classes(file);
        classes.flat_map(|class| self.class_diagnostics(class, None)).collect()
    }

    /// The errors of one class in the order of ngtsc. Each decorator is read by itself: first what
    /// its file alone decides, such as `imports` of a component that is not standalone, then what is
    /// wrong in what it lists: `imports` that are not standalone, declarations in two NgModules,
    /// host directives that are none.
    ///
    /// Upstream stops at the first class that a component uses and cannot import, which is only
    /// known once its template is bound. `import_error` is this error ([`Self::import_error`]), and
    /// is there instead of the second kind.
    pub fn class_diagnostics(
        &self,
        class: ClassId,
        import_error: Option<Diagnostic>,
    ) -> Vec<Diagnostic> {
        let mut diagnostics = Vec::new();
        self.add_analysis_diagnostics(class, &mut diagnostics);
        match import_error {
            Some(error) => diagnostics.push(error),
            None => self.add_resolve_diagnostics(class, &mut diagnostics),
        }
        self.add_injectable_diagnostics(class, &mut diagnostics);
        self.add_ng_module_diagnostics(class, &mut diagnostics);
        diagnostics
    }

    /// Whether ngtsc checks the template and the host bindings of a class if its scope has no
    /// error: it is a component or directive, and nothing that was found so far is wrong with it.
    /// A component with an [`Self::import_error`] is not checked either.
    pub fn is_checked(&self, class: ClassId) -> bool {
        if self.own_directive(class).is_none() || self.is_poisoned(class) {
            return false;
        }
        // `TraitCompiler.typeCheck` needs the resolution, which there is none of with an error.
        let mut diagnostics = Vec::new();
        self.add_resolve_diagnostics(class, &mut diagnostics);
        diagnostics.is_empty()
    }

    /// The error if the compiled file of a component cannot import a directive or pipe that its
    /// template uses (`assertSuccessfulReferenceEmission`). `is_used` says which of its scope it
    /// uses.
    pub fn import_error(
        &self,
        component: ClassId,
        is_used: &dyn Fn(ClassId) -> bool,
    ) -> Option<Diagnostic> {
        let into = EmitInto::SourceFile(component.file);
        let scope: Vec<&Dependency<'p>> = match self.component_scope(component)? {
            ComponentScope::NgModule(ng_module) => {
                let scope = self.ng_module_scope(*ng_module)?.compilation.as_ref()?;
                scope.dependencies.iter().collect()
            }
            ComponentScope::Standalone(scope) => {
                scope.dependencies.iter().chain(&scope.deferred_dependencies).collect()
            }
            ComponentScope::Selectorless(scope) => {
                scope.dependencies.iter().map(|(_, dependency)| dependency).collect()
            }
        };
        scope.into_iter().find_map(|dependency| {
            let class = dependency.reference.class;
            if class == component || dependency.kind == DependencyKind::NgModule || !is_used(class)
            {
                return None;
            }
            let error = self.emit_class(&dependency.reference, into, ImportFlags::default());
            let reason = error.err()?;
            let kind = ClassKind::of(self, class)?.name();
            let ClassRecord { name, place, .. } = self.class(class);
            Some(Diagnostic {
                code: IMPORT_GENERATION_FAILURE,
                is_warning: false,
                file: component.file,
                range: self.class(component).place.0.name,
                message: format!("Unable to import {kind} {name}.\n  {reason}"),
                related: vec![RelatedInformation {
                    file: class.file,
                    range: place.0.class,
                    message: format!("The {kind} is declared here."),
                }],
            })
        })
    }

    /// Those that the file of a class decides.
    fn add_errors(&self, class: ClassId, errors: &[ClassError], diagnostics: &mut Vec<Diagnostic>) {
        diagnostics.extend(errors.iter().map(|error| {
            Diagnostic {
                code: error.code,
                is_warning: error.is_warning,
                file: class.file,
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
        if injectable.is_service && self.has_constructor_parameters(class) {
            let message = "@Service class cannot use constructor dependency injection. Use the \
                           `inject` function instead.";
            diagnostics.push(self.at_name(class, SERVICE_CONSTRUCTOR_DI, message.to_owned()));
        }
        if injectable.needs_constructor {
            diagnostics.extend(self.inherited_constructor(class, InheritedBy::Injectable));
        }
    }

    /// Whether the constructor of a class or the one that it inherits has parameters.
    fn has_constructor_parameters(&self, class: ClassId) -> bool {
        let mut chain = vec![class];
        while let Some(&class) = chain.last() {
            match self.class(class).constructor {
                Constructor::WithParameters => return true,
                Constructor::Empty => return false,
                Constructor::Inherited => {}
            }
            match self.base_class(class) {
                ResolvedBase::Class(base) if !chain.contains(&base.class) => chain.push(base.class),
                _ => return false,
            }
        }
        false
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
        self.add_errors(class, &record.errors.0, diagnostics);
        // It stops at the first list with an error, which has all foreign declarations.
        let lists = self.ng_module_lists(class);
        let list = lists.all().into_iter().find(|list| list.has_errors);
        diagnostics.extend(list.into_iter().flat_map(|list| &list.errors).cloned());
        let Some(ng_module) = self.ng_module(class) else { return };
        if let Some(bootstrap) = &ng_module.bootstrap {
            self.validate_bootstrap(class, bootstrap, diagnostics);
        }
        if let Some(scope) = self.ng_module_scope(class) {
            diagnostics.extend(scope.diagnostics.iter().cloned());
        }
    }

    /// Those that `analyze` of the handlers of directives, components and pipes finds. Of a class
    /// that is none of these it is what makes it so.
    fn add_analysis_diagnostics(&self, class: ClassId, diagnostics: &mut Vec<Diagnostic>) {
        let record = self.class(class);
        if record.ng_module.is_none() {
            self.add_errors(class, &record.errors.0, diagnostics);
        }
        if record.directive.is_some() {
            let lists = self.directive_lists(class);
            // It stops at an unreadable host directive.
            if let Some(error) = &lists.host_directive_error {
                diagnostics.push(error.clone());
                return;
            }
            let all = [&lists.imports, &lists.deferred_imports];
            let errors = all.into_iter().flatten().flat_map(|list| &list.errors);
            diagnostics.extend(errors.cloned());
            diagnostics.extend(missing_resources(self.project(), class));
        }
    }

    /// Those that `resolve` of the handlers of directives, components and pipes finds. A class
    /// without metadata has none.
    fn add_resolve_diagnostics(&self, class: ClassId, diagnostics: &mut Vec<Diagnostic>) {
        if let Some(directive) = self.own_directive(class) {
            // Only the handler of components stops at an error of the analysis.
            if directive.component.is_some() && self.is_poisoned(class) {
                return;
            }
            let lists = self.directive_lists(class);
            if let Some(component) = directive.component.as_deref() {
                if let (Some(list), Some(imports)) = (&lists.imports, &component.imports) {
                    self.validate_imports(class, imports, &list.references, false, diagnostics);
                }
                let expression = match &component.deferred_imports {
                    Some(DeferredImports::List(expression)) => Some(expression),
                    Some(DeferredImports::ByBlock(blocks)) => {
                        blocks.first().map(|(_, first)| first)
                    }
                    None => None,
                };
                if let (Some(list), Some(imports)) = (&lists.deferred_imports, expression) {
                    self.validate_imports(class, imports, &list.references, true, diagnostics);
                }
            }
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
        }
        if self.pipe(class).is_some() {
            diagnostics.extend(self.duplicate_declaration(class));
        }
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
            let ResolvedBase::Class(base) = self.base_class(*chain.last()?) else { return None };
            let base = base.class;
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

    /// Whether a class can be injected. An error in a list takes that away with the metadata, but
    /// not from an `@Injectable`.
    fn is_injectable(&self, class: ClassId) -> bool {
        let record = self.class(class);
        let is_read = || {
            (record.directive.is_none() || self.own_directive(class).is_some())
                && (record.ng_module.is_none() || self.ng_module(class).is_some())
        };
        let injectable = record.injectable.as_deref();
        record.is_injectable && (injectable.is_some_and(|it| it.is_registered) || is_read())
    }

    /// `validateStandaloneImports`
    fn validate_imports(
        &self,
        class: ClassId,
        imports: &Expression,
        references: &[Reference<'p>],
        is_deferred: bool,
        diagnostics: &mut Vec<Diagnostic>,
    ) {
        let origin = Origin { project: self.project(), file: class.file, place: imports.place };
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
            let reference = list.iter().find(|reference| reference.class == class)?;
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
