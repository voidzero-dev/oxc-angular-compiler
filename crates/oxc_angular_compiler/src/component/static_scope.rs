//! The scope of a component whose definition or partial declaration (`ɵɵngDeclareComponent`) lists
//! its `dependencies`: what its template uses of the classes that `imports`, or the NgModule that
//! declares it, give it (`StandaloneComponentScopeReader`, `LocalModuleScopeRegistry` and the
//! `resolve` of ngtsc's component `handler.ts`).
//!
//! Cross-file analysis reads it ([`ComponentScopes`]). Without, only the classes of the file are
//! known, and any other entry of `imports` is listed as it is written.
//!
//! A definition only does with [`TransformOptions::static_dependencies`], and if all of the scope
//! is known. Else the component finds its directives and pipes at run time.
//!
//! [`TransformOptions::static_dependencies`]: super::transform::TransformOptions

use oxc_allocator::{Allocator, Vec as OxcVec};
use oxc_diagnostics::{OxcDiagnostic, Severity};
use oxc_span::Span;
use oxc_str::Ident;

#[cfg(feature = "cross_file_elision")]
use super::defer_resolver::Candidate;
use super::defer_resolver::{CandidateUse, ClassUse, template_uses};
use super::host_directive_errors::FileInfo;
#[cfg(feature = "cross_file_elision")]
use super::metadata::ScopeEntry;
use super::metadata::{
    AngularVersion, ComponentMetadata, ComponentScope, ComponentScopes, DeclarationListEmitMode,
    DirectiveSelector, ImportRef, ImportedName, ScopeClass, ScopeKind, ScopedComponent,
    TemplateDependency, TemplateDependencyKind, WrittenName,
};
use super::namespace_registry::NamespaceRegistry;
use super::transform::{ImportMap, ImportedClass, imported_export, local_dependency};
use crate::ast::r3::R3Node;
use crate::diagnostics::{ErrorCode, FatalError, ng_error};
use crate::pipeline::selector::CssSelector;

/// See the [module docs](self).
pub(super) struct StaticScope<'a> {
    classes: std::vec::Vec<Listed<'a>>,
    /// Whether an entry of `imports` is a `forwardRef`: the list is a function then.
    has_forward_ref: bool,
    /// What `imports` names that could not be read.
    unread: std::vec::Vec<String>,
    /// The NgModules of `imports` whose exports could not be read.
    unread_exports: std::vec::Vec<String>,
}

struct Listed<'a> {
    /// The name `@defer` knows it by: the import that names it, else its place in the scope,
    /// which no identifier is.
    key: Ident<'a>,
    class: ScopeClass,
    /// What a class of the file declares, with its span, when the class is not at the top level,
    /// or without cross-file analysis.
    local: Option<(TemplateDependency<'a>, Span)>,
}

impl Listed<'_> {
    fn pipe_name(&self) -> Option<&str> {
        match &self.class.kind {
            Some(ScopeKind::Pipe { name }) => name.as_deref(),
            _ => None,
        }
    }

    /// What of a template uses it. `None` when it is listed whatever the template is: an NgModule,
    /// or when that is not known.
    fn class_use(&self) -> Option<CandidateUse> {
        class_use(self.class.kind.as_ref()?)
    }
}

/// What of a template uses a class of this `kind`. `None` when any template may.
fn class_use(kind: &ScopeKind) -> Option<CandidateUse> {
    match kind {
        ScopeKind::Directive { selector: DirectiveSelector::Is(selector), .. } => {
            Some(CandidateUse::Selectors(CssSelector::parse(selector)))
        }
        // No template uses it.
        ScopeKind::Directive { selector: DirectiveSelector::Missing, .. } => {
            Some(CandidateUse::Selectors(std::vec::Vec::new()))
        }
        ScopeKind::Pipe { name: Some(name) } => Some(CandidateUse::Pipe(name.clone())),
        _ => None,
    }
}

/// The scope that an NgModule gives the components it declares, to find what the template of each
/// uses.
#[cfg(feature = "cross_file_elision")]
pub(super) struct ModuleScope<'s> {
    entries: &'s [ScopeEntry],
    /// Of the entries that not any template may use, with their places.
    places: std::vec::Vec<usize>,
    candidates: std::vec::Vec<Candidate<'s>>,
}

#[cfg(feature = "cross_file_elision")]
impl<'s> ModuleScope<'s> {
    pub(super) fn new(entries: &'s [ScopeEntry]) -> Self {
        let uses = entries.iter().enumerate().filter_map(|(place, entry)| {
            // The name is not read.
            Some((place, (Ident::from(""), class_use(&entry.kind)?)))
        });
        let (places, candidates) = uses.unzip();
        Self { entries, places, candidates }
    }

    /// The entries that the template `nodes` use, or may use.
    pub(super) fn used(&self, nodes: &[R3Node<'_>]) -> std::vec::Vec<&'s ScopeEntry> {
        let mut is_used = vec![true; self.entries.len()];
        for (place, uses) in self.places.iter().zip(template_uses(nodes, &self.candidates)) {
            is_used[*place] = uses.eager || uses.deferred || uses.selectorless;
        }
        let mut used: std::vec::Vec<_> =
            self.entries.iter().zip(is_used).filter_map(|(it, used)| used.then_some(it)).collect();
        // A template gets the last pipe of a name.
        let mut names = std::vec::Vec::new();
        used.reverse();
        used.retain(|entry| match &entry.kind {
            ScopeKind::Pipe { name: Some(name) } => {
                let is_last = !names.contains(&name);
                names.push(name);
                is_last
            }
            _ => true,
        });
        used.reverse();
        used
    }
}

impl<'a> StaticScope<'a> {
    /// The scope of the component `metadata`, without the component itself.
    pub(super) fn read(
        allocator: &'a Allocator,
        metadata: &ComponentMetadata<'a>,
        scopes: Option<&dyn ComponentScopes>,
        import_map: &ImportMap<'a>,
        file: Option<FileInfo<'_, 'a>>,
        version: Option<AngularVersion>,
    ) -> Self {
        if metadata.standalone && metadata.raw_imports.is_none() {
            return Self::of(allocator, ComponentScope::default());
        }
        let component = ScopedComponent::of(metadata);
        let scope = match scopes {
            Some(scopes) => scopes.scope(component).unwrap_or_default(),
            None if metadata.standalone => written_scope(component, import_map),
            None => ComponentScope::default(),
        };
        let mut scope = Self::of(allocator, scope);
        for listed in &mut scope.classes {
            if let (None, Some(WrittenName { namespace: None, name, .. })) =
                (&listed.class.kind, &listed.class.written)
                && let Some(file) = file
            {
                let name = Ident::from(allocator.alloc_str(name));
                listed.local = local_dependency(name, import_map, file);
                listed.class.kind = listed.local.as_ref().map(|(class, _)| kind_of(class));
            }
        }
        scope.keep_last_pipes(version);
        scope
    }

    /// [`Self::read`] for the definition of a component. An error when a part of the scope is not
    /// known, or a class that the template `nodes` use has no name in the file: the warnings about
    /// what the component will not find at run time.
    pub(super) fn read_whole(
        allocator: &'a Allocator,
        metadata: &ComponentMetadata<'a>,
        nodes: &[R3Node<'a>],
        import_map: &ImportMap<'a>,
        file: Option<FileInfo<'_, 'a>>,
        namer: &mut Namer<'_, 'a>,
    ) -> Result<Self, std::vec::Vec<OxcDiagnostic>> {
        let is_declared = |scopes: &dyn ComponentScopes| {
            metadata.standalone || scopes.scope(ScopedComponent::of(metadata)).is_some()
        };
        let Some(scopes) = namer.scopes.filter(|scopes| is_declared(*scopes)) else {
            return Err(std::vec::Vec::new());
        };
        let scope = Self::read(allocator, metadata, Some(scopes), import_map, file, namer.version);
        let is_known = |listed: &Listed<'_>| {
            !matches!(&listed.class.kind, None | Some(ScopeKind::Pipe { name: None }))
        };
        let is_whole = scope.unread.is_empty()
            && scope.unread_exports.is_empty()
            && scope.classes.iter().all(is_known);
        if !is_whole {
            return Err(scope.warnings(metadata, false).collect());
        }
        let used = scope.used(nodes);
        for listed in scope.classes.iter().zip(used).filter_map(|(it, used)| used.then_some(it)) {
            namer.name(allocator, listed);
        }
        // An error of ngtsc's is one here too.
        let is_named = namer.unnamed.iter().all(|it| it.severity == Severity::Error);
        if is_named { Ok(scope) } else { Err(std::mem::take(&mut namer.unnamed)) }
    }

    /// Of each class, whether the template `nodes` use it, or that is not known.
    fn used(&self, nodes: &[R3Node<'a>]) -> std::vec::Vec<bool> {
        let uses = self.classes.iter().map(Listed::class_use);
        let candidates: std::vec::Vec<_> = self
            .classes
            .iter()
            .zip(uses.clone())
            .filter_map(|(listed, class_use)| Some((listed.key, class_use?)))
            .collect();
        let mut found = template_uses(nodes, &candidates).into_iter();
        uses.map(|class_use| {
            class_use.is_none()
                || found.next().is_some_and(|it| it.eager || it.deferred || it.selectorless)
        })
        .collect()
    }

    /// Whether the template `nodes` use a directive of the scope (`hasDirectiveDependencies`).
    pub(super) fn uses_directives(&self, nodes: &[R3Node<'a>]) -> bool {
        let is_directive =
            |listed: &Listed<'_>| matches!(listed.class.kind, Some(ScopeKind::Directive { .. }));
        self.classes.iter().zip(self.used(nodes)).any(|(it, used)| used && is_directive(it))
    }

    fn of(allocator: &'a Allocator, scope: ComponentScope) -> Self {
        let listed = |(index, class): (usize, ScopeClass)| {
            let key = class.import.clone().unwrap_or_else(|| index.to_string());
            Listed { key: Ident::from(allocator.alloc_str(&key)), class, local: None }
        };
        Self {
            classes: scope.classes.into_iter().enumerate().map(listed).collect(),
            has_forward_ref: scope.has_forward_ref,
            unread: scope.unread,
            unread_exports: scope.unread_exports,
        }
    }

    /// Of the pipes of one name a template gets the last one, so ngtsc lists only that: in the
    /// place of the first since its lists have the pipes last.
    fn keep_last_pipes(&mut self, version: Option<AngularVersion>) {
        let in_first_place = version.is_none_or(|v| v.lists_pipes_after_directives());
        let mut index = 0;
        while index < self.classes.len() {
            let name = self.classes[index].pipe_name();
            let is_same = |other: &Listed<'_>| name.is_some() && other.pipe_name() == name;
            let last = self.classes.iter().rposition(is_same).filter(|last| *last != index);
            match last {
                Some(last) if in_first_place => {
                    self.classes.swap(index, last);
                    self.classes.remove(last);
                }
                Some(_) => {
                    self.classes.remove(index);
                }
                None => index += 1,
            }
        }
    }

    /// A reference to each class, for `ComponentMetadata::import_refs`, by its key.
    pub(super) fn refs(&self, allocator: &'a Allocator) -> OxcVec<'a, ImportRef<'a>> {
        let refs = self.classes.iter().map(|listed| reference(listed.key));
        OxcVec::from_iter_in(refs, &allocator)
    }

    /// What `@defer` reads of the class that a reference of [`Self::refs`] is.
    pub(super) fn imported_class(&self, import: &ImportRef<'_>) -> Option<ImportedClass> {
        let class = &self.listed(import.key.as_str())?.class;
        let class_use = match class.kind.as_ref()? {
            ScopeKind::Directive { selector: DirectiveSelector::Is(selector), .. } => {
                ClassUse::Selector(selector.clone())
            }
            ScopeKind::Pipe { name: Some(name) } => ClassUse::Pipe(name.clone()),
            _ => return None,
        };
        Some(ImportedClass {
            class_use,
            is_imported: class.import.is_some(),
            // One class is one entry.
            declaration: (import.key.to_string(), String::new()),
        })
    }

    fn listed(&self, key: &str) -> Option<&Listed<'a>> {
        self.classes.iter().find(|listed| listed.key == key)
    }

    /// The `dependencies` of the declaration but the component itself: what the template `nodes`
    /// use of `metadata.import_refs`, those of [`Self::refs`] that no `@defer` block loads, and
    /// the NgModules. When one may not exist yet as the class is defined, all of them are read
    /// through a function (`handleDependencyCycles`).
    pub(super) fn dependencies(
        &self,
        allocator: &'a Allocator,
        metadata: &mut ComponentMetadata<'a>,
        nodes: &[R3Node<'a>],
        namer: &mut Namer<'_, 'a>,
    ) -> std::vec::Vec<TemplateDependency<'a>> {
        let kept = metadata.import_refs.iter();
        let kept: std::vec::Vec<_> =
            kept.filter_map(|import| self.listed(import.key.as_str())).collect();
        let candidates: std::vec::Vec<_> =
            kept.iter().filter_map(|listed| Some((listed.key, listed.class_use()?))).collect();
        // What only `@defer` blocks use and is still in `import_refs` is in none of their functions.
        let uses = template_uses(nodes, &candidates);
        let uses: std::vec::Vec<_> = candidates.iter().map(|(key, _)| *key).zip(uses).collect();
        let is_unused = |listed: &&Listed<'a>| {
            uses.iter().any(|(key, uses)| {
                *key == listed.key && !uses.eager && !uses.deferred && !uses.selectorless
            })
        };
        let is_eager =
            |listed: &Listed<'a>| uses.iter().any(|(key, uses)| *key == listed.key && uses.eager);
        // The user has written the imports of a standalone component.
        let mut cycle = None;
        let mut is_forward = self.has_forward_ref;
        // Whether the list has the kind of every class.
        let mut is_known = true;
        let mut dependencies = std::vec::Vec::new();
        for listed in kept.into_iter().filter(|listed| !is_unused(listed)) {
            let Some(Named { dependency, is_later }) = namer.name(allocator, listed) else {
                continue;
            };
            is_forward |= namer.reads_later && dependency.is_forward_reference;
            if cycle.is_none()
                && !metadata.standalone
                && dependency.type_namespace.is_some()
                && is_eager(listed)
                && namer.scopes.is_some_and(|scopes| scopes.creates_cycle(&listed.class))
            {
                cycle = Some(listed);
            }
            is_forward |= is_later;
            is_known &= !matches!(&listed.class.kind, None | Some(ScopeKind::Pipe { name: None }));
            dependencies.push(dependency);
        }
        // An entry that may be a pipe keeps its place: the runtime takes the last one of a name.
        if is_known && namer.version.is_none_or(|v| v.lists_pipes_after_directives()) {
            dependencies.sort_by_key(|entry| matches!(entry.kind, TemplateDependencyKind::Pipe));
        }
        if let Some(listed) = cycle {
            if namer.reads_later {
                is_forward = true;
            } else {
                namer.unnamed.push(cycle_error(listed, metadata.class_span));
            }
        }
        metadata.declaration_list_emit_mode = if is_forward {
            DeclarationListEmitMode::Closure
        } else {
            DeclarationListEmitMode::Direct
        };
        dependencies
    }

    /// References to the classes that the functions of the `@defer` blocks read eagerly, of the
    /// `keys` they list.
    pub(super) fn block_refs(
        &self,
        allocator: &'a Allocator,
        keys: impl Iterator<Item = Ident<'a>>,
        namer: &mut Namer<'_, 'a>,
    ) -> std::vec::Vec<ImportRef<'a>> {
        let mut refs: std::vec::Vec<ImportRef<'a>> = std::vec::Vec::new();
        for key in keys {
            if refs.iter().any(|import| import.key == key) {
                continue;
            }
            let named = self.listed(key.as_str()).and_then(|listed| namer.name(allocator, listed));
            if let Some(Named { dependency, .. }) = named {
                refs.push(ImportRef {
                    namespace: dependency.type_namespace,
                    name: dependency.type_name,
                    ..reference(key)
                });
            }
        }
        refs
    }

    /// A warning for each entry of `imports` that could not be read, or whose exports could not
    /// be. In a partial declaration, the linker takes the `dependencies` for classes, and the
    /// runtime skips an array or what an NgModule exports. In a definition, the runtime reads an
    /// array, but the linker has left out what the NgModules of libraries export.
    pub(super) fn warnings<'s>(
        &'s self,
        metadata: &'s ComponentMetadata<'a>,
        is_partial: bool,
    ) -> impl Iterator<Item = OxcDiagnostic> + 's {
        let warning = |name: &str, what: &str, help: &'static str| {
            OxcDiagnostic::warn(format!(
                "Could not read what '{name}' in '@Component.imports' of '{}' {what}.",
                metadata.class_name
            ))
            .with_help(help)
            .with_label(metadata.class_span)
        };
        let entries = self.unread.iter().map(move |name| {
            let help = if is_partial {
                "The partial declaration lists it as one directive. If it is an array or an \
                 NgModule, the component will not find the directives and pipes in it."
            } else {
                "If it has an NgModule of a library, the component will not find the directives \
                 and pipes that this exports."
            };
            warning(name, "is", help)
        });
        let modules = self.unread_exports.iter().map(move |name| {
            let help = "The component will not find the directives and pipes that its template \
                        uses of it.";
            warning(name, "exports", help)
        });
        entries.chain(modules)
    }
}

/// NG3003 for a component of an NgModule whose template uses the class `listed`: the file would
/// have to import it from a file that loads this one. `span` is that of the component.
#[cold]
fn cycle_error(listed: &Listed<'_>, span: Span) -> OxcDiagnostic {
    let kind = listed.class.kind_name();
    let name = &listed.class.declaration.1;
    ng_error(
        ErrorCode::ImportCycleDetected,
        "One or more import cycles would need to be created to compile this component, which is \
         not supported by the current compiler configuration.",
    )
    .with_help(format!(
        "The {kind} '{name}' is used in the template but importing it would create a cycle."
    ))
    .with_label(span)
}

/// How the file names the classes of the scope of a component.
pub(super) struct Namer<'n, 'a> {
    /// The classes that it can't, as an error of ngtsc's or a warning, at `span`.
    pub(super) unnamed: std::vec::Vec<OxcDiagnostic>,
    pub(super) span: Span,
    pub(super) scopes: Option<&'n dyn ComponentScopes>,
    pub(super) registry: &'n mut NamespaceRegistry<'a>,
    pub(super) version: Option<AngularVersion>,
    /// Where the class of the component ends.
    pub(super) class_end: u32,
    /// Whether a function is enough for a class whose file loads this one: a definition reads it
    /// when the component is first created. ngtsc has the file of the NgModule set the scope then
    /// (`setComponentRemoteScope`).
    pub(super) reads_later: bool,
}

struct Named<'a> {
    dependency: TemplateDependency<'a>,
    /// Whether the name is one that the file declares or writes after the component.
    is_later: bool,
}

impl<'a> Namer<'_, 'a> {
    /// The entry of `listed` in `dependencies`. `None` when the file has no way to import it.
    fn name(&mut self, allocator: &'a Allocator, listed: &Listed<'a>) -> Option<Named<'a>> {
        let ident = |name: &str| Ident::from(allocator.alloc_str(name));
        if let Some((dependency, span)) = &listed.local {
            let copy = |names: &OxcVec<'a, Ident<'a>>| {
                OxcVec::from_iter_in(names.iter().copied(), &allocator)
            };
            let dependency = TemplateDependency {
                inputs: copy(&dependency.inputs),
                outputs: copy(&dependency.outputs),
                export_as: copy(&dependency.export_as),
                ..*dependency
            };
            return Some(Named { dependency, is_later: span.start >= self.class_end });
        }
        let class = &listed.class;
        let found = match self.scopes {
            Some(scopes) if !class.declaration.0.is_empty() => {
                scopes.class_use(class, self.class_end)
            }
            _ => Default::default(),
        };
        // Before `ns.X` was written as it is, only an identifier was.
        let written = class.written.as_ref().filter(|written| {
            written.namespace.is_none()
                || class.kind.is_none()
                || self.version.is_none_or(|v| v.names_namespace_members())
        });
        let (namespace, name, is_later) = match (found.name, written) {
            (Some(ImportedName::Local(name)), _) => (None, ident(&name), found.is_declared_later),
            (_, Some(written)) => (
                written.namespace.as_deref().map(ident),
                ident(&written.name),
                written.pos >= self.class_end,
            ),
            (Some(ImportedName::Module { specifier, name }), None) => {
                (Some(self.registry.get_or_assign(&ident(&specifier))), ident(&name), false)
            }
            (None, None) => {
                self.unnamed.push(self.unnamed_error(class, found.unnamed));
                return None;
            }
        };
        let mut dependency = match &class.kind {
            Some(ScopeKind::Pipe { name: Some(pipe) }) => {
                TemplateDependency::pipe(allocator, name, ident(pipe))
            }
            // The linker only requires a selector to be a string.
            Some(ScopeKind::Pipe { name: None }) | None => {
                TemplateDependency::directive(allocator, name, Ident::from("*"), false)
            }
            Some(ScopeKind::NgModule) => TemplateDependency {
                kind: TemplateDependencyKind::NgModule,
                selector: None,
                ..TemplateDependency::directive(allocator, name, name, false)
            },
            Some(ScopeKind::Directive { selector, is_component }) => TemplateDependency {
                selector: match selector {
                    DirectiveSelector::Is(selector) => Some(ident(selector)),
                    DirectiveSelector::Missing => None,
                    DirectiveSelector::Unknown => Some(Ident::from("*")),
                },
                ..TemplateDependency::directive(allocator, name, name, *is_component)
            },
        };
        dependency.type_namespace = namespace;
        dependency.is_forward_reference = found.loads_back && namespace.is_some();
        dependency.inputs.extend(found.bindings.inputs.iter().map(|name| ident(name)));
        dependency.outputs.extend(found.bindings.outputs.iter().map(|name| ident(name)));
        dependency.export_as.extend(found.bindings.export_as.iter().map(|name| ident(name)));
        Some(Named { dependency, is_later })
    }
}

impl Namer<'_, '_> {
    /// A class of the scope that the file can't import, for the `reason` that ngtsc gives when it
    /// can't either.
    #[cold]
    fn unnamed_error(&self, class: &ScopeClass, reason: Option<String>) -> OxcDiagnostic {
        let kind = class.kind_name();
        let name = &class.declaration.1;
        match reason {
            Some(reason) => FatalError::import_failure(kind, name, &reason, self.span).into(),
            None => OxcDiagnostic::warn(format!("Unable to import {kind} {name}."))
                .with_help(format!(
                    "It is declared in {}, which a relative path would name.",
                    class.declaration.0
                ))
                .with_label(self.span),
        }
    }
}

/// The scope that `imports` writes, without cross-file analysis: each class once, which two names
/// are when they read one export of one module.
fn written_scope(component: ScopedComponent<'_, '_>, import_map: &ImportMap<'_>) -> ComponentScope {
    let mut scope = ComponentScope::default();
    let mut exports = std::vec::Vec::new();
    for import in component.imports {
        scope.has_forward_ref |= import.is_forward_reference;
        let export = imported_export(import_map, import);
        let written = WrittenName {
            namespace: import.namespace.map(|namespace| namespace.to_string()),
            name: import.name.to_string(),
            pos: import.span.start,
        };
        let is_listed =
            export.is_some() && exports.contains(&export)
                || scope.classes.iter().filter_map(|class| class.written.as_ref()).any(|listed| {
                    listed.namespace == written.namespace && listed.name == written.name
                })
                || written.namespace.is_none() && written.name == component.name;
        if !is_listed {
            exports.push(export);
            scope.classes.push(ScopeClass { written: Some(written), ..ScopeClass::default() });
        }
    }
    scope
}

/// What the class `dependency` is made of is.
fn kind_of(dependency: &TemplateDependency<'_>) -> ScopeKind {
    match dependency.kind {
        TemplateDependencyKind::Directive => ScopeKind::Directive {
            selector: dependency.selector.map_or(DirectiveSelector::Missing, |selector| {
                DirectiveSelector::Is(selector.to_string())
            }),
            is_component: dependency.is_component,
        },
        TemplateDependencyKind::Pipe => {
            ScopeKind::Pipe { name: dependency.pipe_name.map(|name| name.to_string()) }
        }
        TemplateDependencyKind::NgModule => ScopeKind::NgModule,
    }
}

fn reference(key: Ident<'_>) -> ImportRef<'_> {
    ImportRef {
        key,
        namespace: None,
        name: key,
        span: Span::default(),
        is_forward_reference: false,
    }
}
