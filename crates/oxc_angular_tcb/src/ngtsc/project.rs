//! Makes the check files of a project.
//!
//! Ported from `@angular/compiler-cli`: `typeCheck` of the handlers of components and directives in
//! `src/ngtsc/annotations`, and the way in which `src/ngtsc/typecheck/src/checker.ts` asks for all
//! files.

use std::borrow::Cow;
use std::cell::OnceCell;
use std::hash::{Hash, Hasher};
use std::rc::Rc;
use std::sync::Arc;

use oxc_allocator::Allocator;
use oxc_angular_binder::changes::{Change, Changes};
use oxc_angular_binder::offsets::{OffsetMap, SourceRange};
use oxc_angular_binder::property_mapping::ClassPropertyMapping;
use oxc_angular_binder::t2_api::{DirectiveId, HostTarget, MatchSource, Target};
use oxc_angular_binder::t2_binder::{BindError, R3BoundTarget, R3TargetBinder};
use oxc_angular_compiler::ast::r3::{R3HostElement, R3Node};
use oxc_angular_compiler::parser::html::{HtmlParser, remove_whitespaces};
use oxc_angular_compiler::parser::{InterpolationMarkers, ParseTemplateOptions, TemplateSyntax};
use oxc_angular_compiler::transform::HtmlToR3Transform;
use oxc_angular_compiler::transform::html_to_r3::{RawLiteral, TransformOptions};
use oxc_angular_project::ids::{ClassId, FileId};
use oxc_angular_project::inheritance::FlatInput;
use oxc_angular_project::options::Options;
use oxc_angular_project::project::{Dependencies, Project, Symbol, SymbolKind};
use oxc_angular_project::record::{
    ClassRecord, ComponentRecord, DeclarationKind, DirectiveRecord, HostBindings, HostNode,
    HostNodeKind, InputTransform, Root, SymbolRef, TemplateSource, TransformParameter,
};
use oxc_angular_project::reference::{Owner, Reference};
use oxc_angular_project::registry::{EmitInto, Emitted, ImportFlags, Registry, TemplateErrors};
use oxc_angular_project::scope::{TypeCheckScope, TypeCheckScopes};
use oxc_span::Span;
use rayon::prelude::*;
use rustc_hash::{FxHashSet, FxHasher};

use super::check_file::{BlockSource, CheckFile, TemplateMapping, TemplateParseError};
use super::context::{InliningMode, Output, TypeCheckContext};
use super::reference_emit_environment::{ContextFile, Services};
use super::reference_emitter::{EmitFlags, ReferenceEmitter, TransformType};
use super::shim::{replaces_source, shim_for};
use super::tcb_adapter::{CheckedClass, Conversions};
use super::tcb_util::generate_tcb_type_parameters;
use super::type_constructor::generate_added_type_ctor;
use crate::api::{TcbInputMapping, TypeCheckId, TypeCheckingConfig, TypeCtorMetadata};
use crate::host_bindings::{
    HostBindingDecorator, HostClassKind, HostListenerDecorator, HostObjectLiteralBinding,
    SourceNode, StaticSourceKind, StaticSourceNode, create_host_element,
};
use crate::type_check_block::DeclaredDirectives;

/// What decides how the check files are made, besides the project.
#[derive(Clone, Copy, Debug)]
pub struct CheckOptions<'o> {
    /// The type-checking options.
    pub config: &'o TypeCheckingConfig,
    /// What happens to a block that has to be in its source file.
    pub inlining: InliningMode,
    /// `typeCheckHostBindings`, which is on unless the tsconfig turns it off.
    pub type_check_host_bindings: bool,
    /// See [`Services::doc_page_base_url`].
    pub doc_page_base_url: &'o str,
    /// Classes that get no block, because they have an error that is not in the lists of classes
    /// that the [`Registry`] checks.
    ///
    /// ngtsc does not check a class if `resolve` of its handler finds an error. Only the compiler
    /// finds these: 8014 for an import that `deferredImports` needs and that the file also uses in
    /// another way, 2005 for a provider without a factory, and 3003 for a cycle of imports.
    pub failed: Option<&'o FxHashSet<ClassId>>,
}

/// Makes the check files of a project. All threads can use it at the same time.
#[derive(Clone, Copy)]
pub struct CheckFiles<'o, 'r> {
    registry: &'r Registry<'r>,
    scopes: &'o TypeCheckScopes<'r>,
    options: CheckOptions<'o>,
}

/// What is made for a source file. `T` is what is wanted of each [`BoundClass`].
#[derive(Clone, Debug)]
pub struct CheckedFile<T = ()> {
    /// The source file.
    pub source: FileId,
    /// The check file; `None` if the source has no class to check.
    pub check_file: Option<CheckFile>,
    /// Where each block of the check file is from.
    pub sources: Vec<BlockSource>,
    /// What was wanted of each block of the check file.
    pub found: Vec<T>,
    /// Errors that are found on the way, because they need the bound template
    /// ([`Registry::class_diagnostics`] takes them). Such a component has no block.
    pub template_errors: Vec<(ClassId, TemplateErrors)>,
    /// The classes without a block because of an error that ngtsc stops with.
    pub bind_errors: Vec<(ClassId, BindError)>,
}

/// What [`CheckFiles::inline_all`] makes.
#[derive(Clone, Debug, Default)]
pub struct InlineOutput {
    /// The new texts of source files.
    pub sources: Vec<(FileId, String)>,
    /// What is made for each source file.
    pub files: Vec<CheckedFile>,
}

/// A class with its template, for who has to look at the nodes. `'a` is the time that these live.
#[derive(Clone, Copy)]
pub struct BoundClass<'c, 'a> {
    /// The class.
    pub class: ClassId,
    /// The id of its block.
    pub id: &'c str,
    /// Whether it is standalone.
    pub is_standalone: bool,
    /// The template. `None` if only the host bindings are checked.
    pub nodes: Option<&'c [R3Node<'a>]>,
    /// What the names in it mean.
    pub bound: &'c R3BoundTarget<'c, 'a>,
    /// The directives that its block has a variable for. Empty if no check asks for them.
    pub declared: &'c DeclaredDirectives,
    /// The text that the spans of the nodes count in.
    pub text: &'c str,
    /// Where the nodes are in the source file, or in the text of [`BlockSource::template`].
    pub offsets: &'c OffsetMap,
    /// Where it is from.
    pub source: &'c BlockSource,
}

/// A source file whose classes are checked.
struct Source<'t> {
    text: &'t str,
    offsets: OnceCell<Rc<OffsetMap>>,
}

/// A class that gets a block, before the context has it.
struct Pending<'t, 'r> {
    reference: Reference<'r>,
    /// Whether it gets a block. Else only its template is of interest.
    is_checked: bool,
    is_standalone: bool,
    preserve_whitespaces: bool,
    scope: Arc<TypeCheckScope<'r>>,
    template: Option<ParsedTemplate<'t>>,
    source: BlockSource,
    host: Option<R3HostElement<'t>>,
    host_offsets: Option<Rc<OffsetMap>>,
    /// See [`Registry::entries_to_defer`].
    entries_to_defer: Vec<(FileId, SourceRange)>,
}

impl<'o, 'r> CheckFiles<'o, 'r> {
    /// The check files for what a registry knows.
    pub fn new(
        registry: &'r Registry<'r>,
        scopes: &'o TypeCheckScopes<'r>,
        options: CheckOptions<'o>,
    ) -> Self {
        Self { registry, scopes, options }
    }

    /// Makes the check files of some source files in parallel, on the current pool. The result has
    /// an entry for each source, in their order.
    ///
    /// `visit` is called for each class with a block before the next file is made. The nodes are
    /// gone after it. Not for [`InliningMode::InlineOps`], where a check file depends on all others:
    /// see [`Self::inline_all`].
    pub fn all<T: Send>(
        &self,
        files: &[FileId],
        visit: impl Fn(BoundClass<'_, '_>) -> T + Sync,
    ) -> Vec<CheckedFile<T>> {
        let files = files.par_iter().map_init(Allocator::default, |allocator, &file| {
            allocator.reset();
            self.of(file, allocator, &visit)
        });
        files.collect()
    }

    /// Makes the check file of a source file, and tells the project what it depends on. As with
    /// [`Self::all`], not for [`InliningMode::InlineOps`].
    pub fn of<T>(
        &self,
        file: FileId,
        allocator: &Allocator,
        visit: impl Fn(BoundClass<'_, '_>) -> T,
    ) -> CheckedFile<T> {
        let (_, mut files) = self.make(&[file], allocator, visit);
        files.pop().unwrap_or_else(|| CheckedFile::new(file))
    }

    /// Makes all check files, and writes the blocks and constructors that need it into the sources,
    /// as ngtsc does without other options.
    pub fn inline_all(&self, files: &[FileId]) -> InlineOutput {
        let (sources, files) = self.make(files, &Allocator::default(), |_| ());
        InlineOutput { sources, files }
    }

    /// Makes the check files of some source files with one context.
    fn make<T>(
        &self,
        files: &[FileId],
        allocator: &Allocator,
        visit: impl Fn(BoundClass<'_, '_>) -> T,
    ) -> (Vec<(FileId, String)>, Vec<CheckedFile<T>>) {
        let mut made: Vec<_> = files.iter().map(|&file| CheckedFile::new(file)).collect();
        // What a class is checked with has to be there before the context is.
        let classes: Vec<_> = (0..)
            .zip(files)
            .flat_map(|(at, &file)| {
                let project = self.registry.project();
                let classes = project.keep_files(|| self.classes_of(file, allocator));
                classes.into_iter().map(move |it| (at, it))
            })
            .collect();
        let no_offsets = OffsetMap::default();
        let mut bound = Vec::with_capacity(classes.len());
        // Few files have a component that waits for others.
        let awaited: Vec<_> = classes.iter().flat_map(|(_, it)| &it.entries_to_defer).collect();
        let mut deferred_entries = Vec::new();
        for (at, class) in &classes {
            let made: &mut CheckedFile<T> = &mut made[*at];
            if !class.entries_to_defer.iter().all(|entry| deferred_entries.contains(entry)) {
                continue;
            }
            let target = match class.bind(self.options.config.changes) {
                Ok(target) => target,
                Err(error) => {
                    made.bind_errors.push((class.reference.class, error));
                    continue;
                }
            };
            if class.template.is_some() {
                let mut found = self.template_errors(class, &target);
                let has_failed = found.import.is_some() || !found.defer_blocks.is_empty();
                if !awaited.is_empty() && !has_failed {
                    deferred_entries.extend(self.deferred_entries(class, &target, &awaited));
                }
                let entries = class.entries_to_defer.iter().map(|(_, entry)| *entry);
                found.deferred_entries = entries.collect();
                if has_failed
                    || !found.needed_imports.is_empty()
                    || !found.deferred_entries.is_empty()
                {
                    made.template_errors.push((class.reference.class, found));
                }
                if has_failed {
                    continue;
                }
            }
            if !class.is_checked {
                continue;
            }
            // Only a class with a block has an identifier.
            let id: &str = allocator.alloc_str(&format!("tcb{}", made.sources.len() + 1));
            made.sources.push(class.source.clone());
            bound.push((*at, class, id, Conversions::of(&target), target));
        }
        let checked: Vec<_> = bound
            .iter()
            .map(|(_, class, id, conversions, bound_target)| {
                let template = class.template.as_ref();
                CheckedClass {
                    reference: &class.reference,
                    id: TypeCheckId(id),
                    scope: &class.scope,
                    bound_target,
                    conversions,
                    is_standalone: class.is_standalone,
                    preserve_whitespaces: class.preserve_whitespaces,
                    template_text: template.map_or("", |template| template.text),
                    template_offsets: template.map_or(&no_offsets, |template| &template.offsets),
                    host_offsets: class.host_offsets.as_deref().unwrap_or(&no_offsets),
                }
            })
            .collect();

        let emitter = &ProjectEmitter {
            registry: self.registry,
            type_check_host_bindings: self.options.type_check_host_bindings,
        };
        let CheckOptions { config, inlining, doc_page_base_url, .. } = self.options;
        let services = Services { config, emitter, doc_page_base_url, allocator };
        let mut context = TypeCheckContext::new(services, inlining);
        for class in &checked {
            context.add_directive(class);
        }
        let Output { sources, files } = context.finalize();
        let none = DeclaredDirectives::default();
        for (at, class, id, conversions, target) in &bound {
            let template = class.template.as_ref();
            made[*at].found.push(visit(BoundClass {
                class: class.reference.class,
                id,
                is_standalone: class.is_standalone,
                nodes: template.map(|template| template.nodes),
                bound: target,
                declared: conversions.declared().unwrap_or(&none),
                text: template.map_or("", |template| template.text),
                offsets: template.map_or(&no_offsets, |template| &template.offsets),
                source: &class.source,
            }));
        }

        // They are in the order in which their first class was added.
        let mut files = files.into_iter().peekable();
        for made in &mut made {
            made.check_file = files.next_if(|file| file.source == made.source);
        }
        (sources, made)
    }

    /// The errors that upstream finds when it compiles a component: its file cannot import a class
    /// that the template uses, or the names of the `@defer` blocks are wrong.
    fn template_errors(
        &self,
        class: &Pending<'_, 'r>,
        bound: &R3BoundTarget<'_, '_>,
    ) -> TemplateErrors {
        if self.registry.component_scope(class.reference.class).is_none() {
            return TemplateErrors::default();
        }
        let used = class.classes(bound, bound.get_used_directives(), bound.get_used_pipes());
        let pending = class;
        let class = class.reference.class;
        let import = self.registry.import_error(class, &|class| used.contains(&class));
        let mut needed_imports = Vec::new();
        if self.registry.project().options().is_partial && import.is_none() {
            let (directives, pipes) =
                (bound.get_eagerly_used_directives(), bound.get_eagerly_used_pipes());
            let used = pending.classes(bound, directives, pipes);
            needed_imports = self.registry.needed_imports(class, &|class| used.contains(&class));
        }
        let blocks = bound.get_defer_blocks();
        let names = blocks.iter().map(|block| block.defined_name.as_deref());
        TemplateErrors {
            import,
            defer_blocks: self.registry.defer_block_errors(class, names),
            needed_imports,
            deferred_entries: Vec::new(),
        }
    }

    /// Those of the names in the `imports` of a component that `awaited` has and that only its
    /// `@defer` blocks need.
    fn deferred_entries(
        &self,
        class: &Pending<'_, 'r>,
        bound: &R3BoundTarget<'_, '_>,
        awaited: &[&(FileId, SourceRange)],
    ) -> Vec<(FileId, SourceRange)> {
        let component = class.reference.class;
        let awaited = awaited.iter().filter(|(file, _)| *file == component.file);
        let awaited: Vec<_> = awaited.map(|(_, entry)| *entry).collect();
        let used = class.classes(bound, bound.get_used_directives(), bound.get_used_pipes());
        let (directives, pipes) =
            (bound.get_eagerly_used_directives(), bound.get_eagerly_used_pipes());
        let eager = class.classes(bound, directives, pipes);
        let is_deferred = |class| used.contains(&class) && !eager.contains(&class);
        let entries = self.registry.deferred_entries(component, &awaited, &is_deferred);
        entries.into_iter().map(|entry| (component.file, entry)).collect()
    }

    /// The classes of a file that are checked (`typeCheck`). Tells the project what decides it.
    fn classes_of<'t>(&self, file: FileId, allocator: &'t Allocator) -> Vec<Pending<'t, 'r>> {
        let project = self.registry.project();
        let mut pending = Vec::new();
        let mut source = None;
        let (mut templates, mut records) = (Vec::new(), vec![file]);
        for class in project.classes(file) {
            let record = self.registry.class(class);
            if record.directive.is_none() {
                continue;
            }
            let lists = self.registry.directive_lists(class);
            // An error in these leaves no directive to make a scope for.
            records.extend_from_slice(&lists.host_directive_files);
            let Some(own) = self.registry.own_directive(class) else { continue };
            // Currently type checking in directives is only supported for host bindings.
            if own.component.is_none() && !self.options.type_check_host_bindings {
                continue;
            }
            let scope = self.scopes.of(class);
            records.extend_from_slice(&scope.files);
            templates
                .extend(own.component.is_some().then(|| project.template_file(class)).flatten());
            records.extend_from_slice(&lists.provider_files);
            // Components that had errors in their scopes are not type-checked, and neither are those
            // that `resolve` has not returned anything for. That binds the template nevertheless.
            let has_failed = self.options.failed.is_some_and(|failed| failed.contains(&class));
            // As if earlier components of the file have them only in `@defer` blocks.
            let deferred_entries = self.registry.entries_to_defer(class);
            let entries = deferred_entries.iter().map(|&entry| (file, entry));
            let entries_to_defer = entries.collect();
            let found = TemplateErrors { deferred_entries, ..TemplateErrors::default() };
            let is_bound = !has_failed && self.registry.is_bound(class, &found);
            // There are no scopes in the local compilation mode, only errors of the parser.
            let has_scope = project.options().is_local || !scope.is_poisoned;
            let is_checked = !has_failed && has_scope && self.registry.is_checked(class, found);
            if !is_checked && !is_bound {
                continue;
            }
            let source = &*source.get_or_insert_with(|| Source::read(project, file, allocator));
            let host = self.options.type_check_host_bindings && scope.directives_on_host.is_some();
            let host = host.then(|| {
                let changes = self.options.config.changes;
                source.host_element(record, own, changes, allocator)
            });
            let host = host.flatten();
            let component = own.component.as_deref();
            if component.is_none() && host.is_none() {
                continue;
            }
            let template =
                component.map(|component| source.template(project, class, component, allocator));
            let (template, mapping) = template.unzip();
            pending.push(Pending {
                reference: Reference::to(class),
                is_checked,
                is_standalone: own.is_standalone,
                preserve_whitespaces: component.is_some_and(|it| it.preserve_whitespaces),
                scope,
                source: BlockSource {
                    template: mapping,
                    has_host_bindings: host.is_some(),
                    parse_errors: template.as_ref().map(|it| it.errors.clone()).unwrap_or_default(),
                },
                template,
                host_offsets: host.is_some().then(|| source.offsets()),
                host,
                entries_to_defer,
            });
        }
        for files in [&mut templates, &mut records] {
            files.sort_unstable();
            files.dedup();
        }
        let dependencies = Dependencies { templates: templates.into(), records: records.into() };
        project.set_dependencies(file, dependencies);
        pending
    }
}

/// The type constructors of some directives of a file, for the end of its text
/// ([`CheckFile::added_type_ctors`]). They are the same for all check files.
pub fn added_type_ctors<'r>(
    registry: &'r Registry<'r>,
    classes: impl Iterator<Item = ClassId>,
) -> String {
    let allocator = Allocator::default();
    let emitter = &ProjectEmitter { registry, type_check_host_bindings: false };
    let config = &TypeCheckingConfig::default();
    let services = Services { config, emitter, doc_page_base_url: "", allocator: &allocator };
    let mut text = String::new();
    for class in classes {
        let Some(directive) = registry.directive(class) else { continue };
        let into = EmitInto::SourceFile(class.file);
        let type_params =
            generate_tcb_type_parameters(&services, class, &ContextFile { into, source: None });
        let inputs = directive.inputs.iter().map(|input| TcbInputMapping {
            binding: input.binding(),
            required: false,
            transform_type: None,
        });
        let meta = TypeCtorMetadata {
            fn_name: &added_type_ctor_name(registry, class),
            body: false,
            inputs: &ClassPropertyMapping::new(inputs),
            coerced_input_fields: &directive.coerced_input_fields,
        };
        let name = &directive.record.name;
        text.extend(["\n", &generate_added_type_ctor(name, &meta, &type_params)]);
    }
    text
}

/// No other file may export this name: a third one can have an `export *` of both.
fn added_type_ctor_name(registry: &Registry<'_>, class: ClassId) -> String {
    let mut hasher = FxHasher::default();
    registry.project().path(class.file).hash(&mut hasher);
    format!("_ngTypeCtor_{}_{:x}", registry.class(class).name, hasher.finish())
}

impl<T> CheckedFile<T> {
    fn new(source: FileId) -> Self {
        Self {
            source,
            check_file: None,
            sources: Vec::new(),
            found: Vec::new(),
            template_errors: Vec::new(),
            bind_errors: Vec::new(),
        }
    }
}

impl<'t> Pending<'t, '_> {
    /// The classes of directives and pipes that its template uses, as `bound` has them. A
    /// selectorless one names its directives.
    fn classes(
        &self,
        bound: &R3BoundTarget<'_, '_>,
        directives: &[DirectiveId],
        pipes: &[&str],
    ) -> FxHashSet<ClassId> {
        let scope = &*self.scope;
        let directives = directives.iter().filter_map(|&id| {
            let directive = &scope.directives[bound.base_directive(id).index()];
            let is_selected = directive.match_source == MatchSource::Selector;
            is_selected.then_some(directive.reference.class)
        });
        let pipes = pipes.iter().filter_map(|name| {
            let place = *scope.pipes_by_name.get(&**name)?;
            Some(scope.pipes[place as usize].reference.class)
        });
        directives.chain(pipes).collect()
    }

    fn bind(&self, changes: Changes) -> Result<R3BoundTarget<'_, 't>, BindError> {
        let binder = R3TargetBinder {
            directives: &self.scope.metas,
            directive_matcher: self.scope.matcher.as_ref(),
            // Upstream leaves it out for a directive. That has no template with a component.
            foreign_component_matcher: self.scope.foreign_matcher.as_ref(),
            changes,
        };
        let template = self.template.as_ref().map(|template| template.nodes);
        let host = self.host.as_ref().map(|node| HostTarget {
            node,
            directives: self.scope.directives_on_host.clone().unwrap_or_default(),
        });
        binder.bind(Target { template, host })
    }
}

impl<'t> Source<'t> {
    fn read(project: &Project, file: FileId, allocator: &'t Allocator) -> Self {
        let text = project.host().read(project.path(file)).unwrap_or_default();
        Self { text: allocator.alloc_str(&text), offsets: OnceCell::new() }
    }

    fn slice(&self, span: Span) -> &'t str {
        self.text.get(span.start as usize..span.end as usize).unwrap_or_default()
    }

    /// The offsets of the whole file, which the spans of host bindings are for.
    fn offsets(&self) -> Rc<OffsetMap> {
        Rc::clone(self.offsets.get_or_init(|| Rc::new(OffsetMap::new(self.text, 0))))
    }

    /// The element for the host bindings of a class. `None` if it has none.
    fn host_element(
        &self,
        class: &ClassRecord,
        own: &DirectiveRecord,
        changes: Changes,
        allocator: &'t Allocator,
    ) -> Option<R3HostElement<'t>> {
        let HostBindings { literal, bindings, listeners } = own.host.0.as_deref()?;
        let literals: Vec<_> = literal
            .iter()
            .map(|binding| HostObjectLiteralBinding {
                key: self.node(&binding.key),
                value: self.node(&binding.value),
                source_span: binding.span,
            })
            .collect();
        let bindings: Vec<_> = bindings
            .iter()
            .map(|binding| HostBindingDecorator {
                member_name: self.member_name(&binding.member_name),
                member_span: binding.member_span,
                arguments: binding.arguments.iter().map(|node| self.node(node)).collect(),
                decorator_span: binding.decorator_span,
            })
            .collect();
        let listeners: Vec<_> = listeners
            .iter()
            .map(|listener| HostListenerDecorator {
                event_name: listener.event_name.as_ref().map(|name| self.node(name)),
                member_name: self.member_name(&listener.member_name),
                member_span: listener.member_span,
                arguments: listener.arguments.iter().map(|node| self.node(node)).collect(),
                decorator_span: listener.decorator_span,
            })
            .collect();
        let kind = match own.component {
            Some(_) => HostClassKind::Component,
            None => HostClassKind::Directive,
        };
        let selector = own.selector.as_deref();
        let name_span = self.bytes(class.place.0.name);
        create_host_element(
            allocator, kind, selector, name_span, &literals, &bindings, &listeners, changes,
        )
    }

    fn node<'n>(&'n self, node: &'n HostNode) -> SourceNode<'n> {
        match node.kind {
            HostNodeKind::Other => SourceNode::Unspecified { source_span: node.span },
            _ => SourceNode::Static(self.member_name(node)),
        }
    }

    fn member_name<'n>(&'n self, node: &'n HostNode) -> StaticSourceNode<'n> {
        let source = self.slice(node.span);
        let mut source_span = node.span;
        let (kind, text) = match &node.kind {
            HostNodeKind::String(text) => {
                // Offset by one on both sides to skip over the quotes.
                source_span = Span::new(node.span.start + 1, node.span.end - 1);
                (StaticSourceKind::String, text.as_str())
            }
            HostNodeKind::Identifier(text) => (StaticSourceKind::Identifier, text.as_str()),
            HostNodeKind::Other => (StaticSourceKind::Identifier, source),
        };
        StaticSourceNode { kind, source, text, source_span }
    }

    /// The bytes of a range in UTF-16 units.
    fn bytes(&self, range: SourceRange) -> Span {
        let SourceRange { start, end } = range;
        if self.text.is_ascii() {
            return Span::new(start, end);
        }
        let mut units = 0;
        let mut span = Span::new(u32::MAX, u32::MAX);
        for (byte, c) in self.text.char_indices() {
            let byte = u32::try_from(byte).unwrap_or(u32::MAX);
            if units == start {
                span.start = byte;
            }
            if units == end {
                span.end = byte;
            }
            units += if c.len_utf16() == 1 { 1 } else { 2 };
        }
        span
    }

    /// Reads and parses the template of a component. One that is missing is empty.
    fn template(
        &self,
        project: &Project,
        class: ClassId,
        component: &ComponentRecord,
        allocator: &'t Allocator,
    ) -> (ParsedTemplate<'t>, TemplateMapping) {
        let preserve_whitespaces = component.preserve_whitespaces;
        let interpolation = component.interpolation.0.as_deref().map(|it| it.markers(allocator));
        let options = project.options();
        let parse = |text, mapping| {
            let mut template =
                parse_template(text, preserve_whitespaces, interpolation, options, allocator);
            let errors = &mut template.errors;
            match &mapping {
                TemplateMapping::Direct => {
                    end_messages(errors, project.path(class.file), self.text);
                }
                // It can be of parts of many files, and is mapped to none.
                TemplateMapping::Indirect { text, .. } => end_messages(errors, "", text),
                TemplateMapping::External { file, text, .. } => {
                    end_messages(errors, project.path(*file), text);
                }
            }
            (template, mapping)
        };
        match component.template.0.as_ref() {
            Some(&TemplateSource::Inline { text, start }) => parse(
                TemplateText::Literal { raw: self.slice(text), start },
                TemplateMapping::Direct,
            ),
            Some(TemplateSource::Indirect { text, place }) => {
                let mapping = TemplateMapping::Indirect { text: (&**text).into(), node: place.0 };
                parse(TemplateText::Whole(allocator.alloc_str(text)), mapping)
            }
            Some(TemplateSource::External { place, .. }) => match project.template_file(class) {
                Some(file) => {
                    let text = project.host().read(project.path(file)).unwrap_or_default();
                    let template = TemplateText::Whole(allocator.alloc_str(&text));
                    let node = place.0;
                    parse(template, TemplateMapping::External { file, text: text.into(), node })
                }
                None => parse(TemplateText::Whole(""), TemplateMapping::Direct),
            },
            None => parse(TemplateText::Whole(""), TemplateMapping::Direct),
        }
    }
}

/// The text of a template before it is parsed.
#[derive(Clone, Copy, Debug)]
pub enum TemplateText<'t> {
    /// Between the quotes of a string of a source file.
    Literal {
        /// The text as it is in the file, with its escapes.
        raw: &'t str,
        /// Where it starts in the file, in UTF-16 units.
        start: u32,
    },
    /// A file, or the value of an expression.
    Whole(&'t str),
}

/// A template, parsed in the way that keeps all positions.
pub struct ParsedTemplate<'t> {
    /// The nodes. None if the parser of HTML has found an error.
    pub nodes: &'t [R3Node<'t>],
    /// The text that their spans count in.
    pub text: &'t str,
    /// Where they are in the file or the value.
    pub offsets: OffsetMap,
    /// The errors. The message of one in an expression lacks its end, which only [`CheckFiles`] has
    /// the file for: ` in <file>@<line>:<column>`.
    pub errors: Vec<TemplateParseError>,
}

/// Ends the messages of errors in expressions with the place, as `getParseError` of the parser of
/// expressions does. `text` is what the spans count in, and `url` where it is from.
fn end_messages(errors: &mut [TemplateParseError], url: &str, text: &str) {
    let mut errors = errors.iter_mut().filter(|error| error.message.starts_with("Parser Error: "));
    let Some(first) = errors.next() else { return };
    // The lexer does not count a carriage return as a column.
    let (mut lines, mut returns) = (vec![0], Vec::new());
    let mut at = 0;
    for c in text.chars() {
        at += if c.len_utf16() == 1 { 1 } else { 2 };
        match c {
            '\n' => lines.push(at),
            '\r' => returns.push(at),
            _ => {}
        }
    }
    for error in std::iter::once(first).chain(errors) {
        let start = error.span.start;
        let line = lines.partition_point(|line| *line <= start) - 1;
        let before = |at: u32| returns.partition_point(|end| *end <= at);
        let column = (start - lines[line]) as usize - (before(start) - before(lines[line]));
        let end = format!(" in {url}@{line}:{column}");
        error.message.push_str(&end);
    }
}

/// The error of [`Change::RejectsPipesInTrack`].
const PIPES_IN_TRACK: &str = "Cannot use pipes in track expressions";

/// Parses a template for type checking (`parseExtractedTemplate` of
/// `annotations/component/src/resources.ts`). `preserve_whitespaces` and `interpolation` are those of
/// the component.
pub fn parse_template<'t>(
    text: TemplateText<'t>,
    preserve_whitespaces: bool,
    interpolation: Option<InterpolationMarkers<'t>>,
    options: &Options,
    allocator: &'t Allocator,
) -> ParsedTemplate<'t> {
    let literal = match text {
        TemplateText::Literal { raw, start } => OffsetMap::of_literal(raw, start),
        TemplateText::Whole(_) => None,
    };
    let is_literal = literal.is_some();
    let (raw, (text, mut offsets)) = match (text, literal) {
        (TemplateText::Literal { raw, .. }, Some((text, offsets))) => {
            let text: &str = allocator.alloc_str(&text);
            (raw, (text, offsets))
        }
        // One with an escape that is an error of the source file.
        (TemplateText::Literal { raw, start }, None) => (raw, (raw, OffsetMap::new(raw, start))),
        (TemplateText::Whole(text), _) => (text, (text, OffsetMap::new(text, 0))),
    };
    let parse = |parse_options: &ParseTemplateOptions| {
        let html = HtmlParser::with_options(allocator, text, "", parse_options).parse();
        let untrimmed = &*allocator.alloc(html.nodes);
        if !html.errors.is_empty() {
            return (untrimmed, &[] as &[R3Node<'_>], html.errors);
        }
        let nodes = if parse_options.preserve_whitespaces {
            untrimmed
        } else {
            allocator.alloc(remove_whitespaces(allocator, untrimmed, true))
        };
        let literal = RawLiteral { text: raw, is_template_literal: false };
        let transform_options = TransformOptions {
            angular_version: options.angular_version,
            ..TransformOptions::default()
        };
        let r3 = HtmlToR3Transform::new(allocator, text, transform_options)
            .with_untrimmed_nodes(untrimmed)
            .with_interpolation(interpolation)
            .with_raw_literal((is_literal && raw.contains('\\')).then_some(literal))
            .with_selectorless(options.enable_selectorless)
            .transform(nodes);
        (untrimmed, &*allocator.alloc(r3.nodes), r3.errors)
    };
    let supports = |major, minor| {
        let version = options.angular_version;
        version.is_none_or(|version| (version.major, version.minor) >= (major, minor))
    };
    // In order to guarantee the correctness of diagnostics, templates are parsed a second time with
    // these set to preserve source mappings.
    let parse_options = ParseTemplateOptions {
        preserve_whitespaces: true,
        preserve_line_endings: true,
        preserve_significant_whitespace: true,
        enable_block_syntax: supports(17, 0),
        enable_let_syntax: supports(18, 1),
        enable_selectorless: options.enable_selectorless,
        tokenize_expansion_forms: true,
        i18n_normalize_line_endings_in_icus: is_literal,
        syntax: TemplateSyntax::of(options.angular_version),
        leading_trivia_chars: None,
        interpolation: interpolation.map(InterpolationMarkers::to_owned),
        ..ParseTemplateOptions::default()
    };
    let (html, nodes, mut errors) = parse(&parse_options);
    offsets.add_expressions(html);
    if !errors.is_empty() {
        // The errors are those of the first parse. It differs in the white space of texts, which their
        // messages quote, but which decides no error.
        let first = ParseTemplateOptions {
            preserve_whitespaces,
            preserve_line_endings: false,
            ..parse_options
        };
        (_, _, errors) = parse(&first);
    }
    if !options.changes.has(Change::RejectsPipesInTrack) {
        errors.retain(|error| error.msg != PIPES_IN_TRACK);
    }
    if !options.changes.has(Change::SpellingOfLoopParameters) {
        for error in &mut errors {
            if let Some(rest) = error.msg.strip_prefix("Unrecognized @for loop parameter") {
                error.msg = format!("Unrecognized @for loop paramater{rest}");
            }
        }
    }
    let errors = errors.into_iter().map(|error| TemplateParseError {
        span: offsets.span(Span::new(error.span.start.offset, error.span.end.offset)),
        message: error.msg,
    });
    ParsedTemplate { nodes, text, errors: errors.collect(), offsets }
}

/// Answers with the registry of the project.
struct ProjectEmitter<'r> {
    registry: &'r Registry<'r>,
    type_check_host_bindings: bool,
}

impl<'r> ProjectEmitter<'r> {
    /// Leads to the check file of a source file that ngtsc has it in place of. The check file does
    /// not export the name, so nothing is known of it, and nothing wrong with a use of it is found.
    fn behind_check_file(&self, file: FileId, emitted: Emitted<'r>) -> Emitted<'r> {
        let Emitted::Imported { module, name } = &emitted else { return emitted };
        // The specifiers of other files have no extension, or that of the output (`.mjs`).
        if !replaces_source(module) || !self.has_check_file(file) {
            return emitted;
        }
        Emitted::Imported { module: shim_for(module).into(), name }
    }

    /// Whether a source file has a class that is checked, unless there is an error in it.
    fn has_check_file(&self, file: FileId) -> bool {
        let record = self.registry.project().record(file);
        record.is_some_and(|record| {
            record.classes.iter().any(|class| {
                class.directive.as_ref().is_some_and(|directive| {
                    !record.is_declaration_file
                        && (directive.component.is_some()
                            || self.type_check_host_bindings && directive.host.0.is_some())
                })
            })
        })
    }
}

fn import_flags(flags: EmitFlags) -> ImportFlags {
    match flags {
        EmitFlags::Value => ImportFlags::VALUE,
        EmitFlags::Type | EmitFlags::TypeOrGlobal => ImportFlags::TYPE,
        EmitFlags::Transform => {
            ImportFlags { allow_relative_dts_imports: false, ..ImportFlags::TYPE }
        }
    }
}

impl<'r> ReferenceEmitter<'r> for ProjectEmitter<'r> {
    fn class(&self, class: ClassId) -> &'r ClassRecord {
        self.registry.class(class)
    }

    fn path(&self, file: FileId) -> &'r str {
        self.registry.project().path(file)
    }

    fn source_text(&self, file: FileId) -> Option<Cow<'r, str>> {
        let project = self.registry.project();
        project.host().read(project.path(file))
    }

    fn is_declaration_file(&self, file: FileId) -> bool {
        self.registry.project().record(file).is_some_and(|record| record.is_declaration_file)
    }

    fn added_type_ctor(&self, class: ClassId, into: EmitInto) -> Option<(String, String)> {
        let project = self.registry.project();
        let file = project.record(class.file)?;
        let is_hidden =
            replaces_source(project.path(class.file)) && self.has_check_file(class.file);
        // Next to an `export =` there can be no other export. Nobody can import the class then.
        let can_have_exports = file.is_module && file.exports.iter().all(|it| it.name != "export=");
        if is_hidden || !can_have_exports || !self.registry.class(class).is_top_level {
            return None;
        }
        let module = self.registry.specifier_of_output(into.file(), class.file);
        Some((module, added_type_ctor_name(self.registry, class)))
    }

    fn transform_type(&self, input: &FlatInput<'r>) -> Option<TransformType<'r>> {
        let function = match input.record.transform.as_deref()? {
            InputTransform::Unknown => return Some(TransformType::Unknown),
            InputTransform::Type(text) => {
                return Some(TransformType::Type { text, file: input.file, owner: Owner::None });
            }
            InputTransform::Function(function) => &function.symbol,
        };
        let symbol = self.registry.project().resolve(input.file, function)?;
        let SymbolKind::Declaration(declaration) = symbol.kind else { return None };
        let DeclarationKind::Function(function) = &declaration.kind else { return None };
        match &function.transform {
            TransformParameter::None => Some(TransformType::Unknown),
            TransformParameter::Typed(text) => {
                Some(TransformType::Type { text, file: symbol.file, owner: symbol.owner })
            }
            // These are errors, and the class has no metadata then.
            _ => None,
        }
    }

    fn emit_class(
        &self,
        reference: &Reference<'r>,
        into: EmitInto,
        flags: EmitFlags,
    ) -> Result<Emitted<'r>, String> {
        let emitted = self.registry.emit_class(reference, into, import_flags(flags))?;
        Ok(self.behind_check_file(reference.class.file, emitted))
    }

    fn emit_type(
        &self,
        file: FileId,
        name: &'r SymbolRef,
        owner: Owner<'r>,
        into: EmitInto,
        flags: EmitFlags,
    ) -> Result<Emitted<'r>, String> {
        if flags == EmitFlags::Transform && !matches!(name.root, Root::TypeParameter(_)) {
            match self.registry.project().resolve(file, name) {
                Some(Symbol { kind: SymbolKind::Global(name), .. }) => {
                    return Ok(Emitted::Local(name));
                }
                Some(Symbol { kind: SymbolKind::Class(class), owner: own, .. }) => {
                    let owner = if own == Owner::None { owner } else { own };
                    let reference = Reference { owner, ..Reference::to(class) };
                    return self.emit_class(&reference, into, flags);
                }
                _ => {}
            }
        }
        if flags == EmitFlags::TypeOrGlobal
            && let Some(Symbol { kind: SymbolKind::Global(name), .. }) =
                self.registry.project().resolve(file, name)
            && !self.registry.project().record(into.file()).is_some_and(|record| record.binds(name))
        {
            return Ok(Emitted::Local(name));
        }
        let flags = import_flags(flags);
        let emitted = self.registry.emit_type_from(file, name, owner, into, flags)?;
        Ok(match self.registry.project().resolve(file, name) {
            Some(symbol) => self.behind_check_file(symbol.file, emitted),
            None => emitted,
        })
    }
}
