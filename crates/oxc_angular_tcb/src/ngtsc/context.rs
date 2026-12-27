//! Ported from `@angular/compiler-cli`, `src/ngtsc/typecheck/src/context.ts`.
//!
//! The errors of the template's parser, which upstream keeps with the block, stay with who parses.

use oxc_angular_binder::changes::Change;
use oxc_angular_project::ids::{ClassId, FileId};
use oxc_angular_project::registry::{EmitInto, check_file_in_place_of};
use rustc_hash::{FxHashMap, FxHashSet};

use super::check_file::{Block, CheckFile};
use super::diagnostics::{Category, Diagnostic, ErrorCode, Source};
use super::dom::RegistryDomSchemaChecker;
use super::environment::{Environment, EnvironmentState, TypeCtorMember};
use super::import_manager::{ImportChanges, ImportManager};
use super::oob::OutOfBandDiagnosticRecorderImpl;
use super::reference_emit_environment::{
    ContextFile, FatalError, ReferenceEmitEnvironment, Services,
};
use super::reference_emitter::EmitFlags;
use super::shim::shim_for;
use super::source_file::{SourceFile, has_no_check};
use super::tcb_adapter::{CheckedClass, generate_adapted_type_check_block};
use super::tcb_util::{
    TCB_FUNCTION_PREFIX, TcbInliningRequirement, ensure_type_check_file_preparation_imports,
    generate_tcb_type_parameters, requires_inline_type_check_block,
};
use super::type_check_file::TypeCheckFile;
use super::type_constructor::{generate_inline_type_ctor, requires_inline_type_ctor};
use crate::api::{TcbInputMapping, TypeCtorMetadata};
use crate::ops::context::TcbGenericContextBehavior;

/// How a type-checking context should handle operations which would require inlining.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum InliningMode {
    /// Use inlining operations when required: write the block into the source file. The default of
    /// ngtsc.
    InlineOps,
    /// Produce diagnostics if an operation would require inlining.
    Error,
    /// Copy the entire source file into the check file, and make the operations there. What the
    /// source declares for others is not in the copy ([`SourceFile::declarations_for_others`]).
    ///
    /// ngtsc needs [`TypeCheckingConfig::use_inline_type_constructors`] for the first mode and also
    /// sets it for this one, although nothing writes the constructors then: a block with a directive
    /// whose bounds cannot be named uses a method that the directive does not have. Without the
    /// option the check file declares the constructor if the bounds only have globals and what can
    /// be imported ([`EmitFlags::TypeOrGlobal`]). If they have a type that the file of the
    /// directive does not export, there is an [`AddedTypeCtor`].
    ///
    /// [`AddedTypeCtor`]: crate::api::AddedTypeCtor
    ///
    /// [`TypeCheckingConfig::use_inline_type_constructors`]:
    /// crate::api::TypeCheckingConfig::use_inline_type_constructors
    CopySourceToTcb,
}

/// Data for the check file of a source file that is still being made (`PendingShimData`).
struct PendingFile<'t, 'r> {
    source: FileId,
    /// Whether any inline operations have been made for this input file.
    has_inlines: bool,
    /// Any new diagnostics related to the inlining of the blocks.
    shim_diagnostics: Vec<Diagnostic>,
    dom_diagnostics: Vec<Diagnostic>,
    oob_diagnostics: Vec<Diagnostic>,
    file: TypeCheckFile<'t, 'r>,
    blocks: Vec<Block>,
    error: Option<(ClassId, FatalError)>,
}

/// A code generation operation that's to be performed on a source file, or on the copy of it in the
/// check file.
///
/// An `Op` has a position in the source, and is capable of executing against a `SourceFile` and
/// producing code to insert there.
enum Op<'t, 'a, 'r> {
    /// A type check block which should be inserted after its class.
    Tcb {
        class: &'t CheckedClass<'t, 'a, 'r>,
        /// The place of the class in the blocks of its file.
        block: u32,
    },
    /// A type constructor which should be inserted into a class.
    TypeCtor { class: ClassId, inputs: Inputs<'t>, coerced_input_fields: Vec<&'t str> },
}

type Inputs<'t> = oxc_angular_binder::property_mapping::ClassPropertyMapping<TcbInputMapping<'t>>;

/// Allows registering components/directives for typechecking, and generating type-checking code for
/// them.
///
/// ngtsc has one for a whole program. Only [`InliningMode::InlineOps`] needs that, because a
/// template can want a constructor in the file of a directive. In the other modes, one for each file
/// gives the same result, and all of them can work at the same time.
pub struct TypeCheckContext<'t, 'a, 'r> {
    services: Services<'t, 'r>,
    inlining: InliningMode,
    files: Vec<PendingFile<'t, 'r>>,
    file_map: FxHashMap<FileId, usize>,
    /// The operations on the sources, in the order of the first operation of each.
    op_map: Vec<(FileId, Vec<Op<'t, 'a, 'r>>)>,
    /// Tracks when an a particular class has a pending type constructor patching operation already
    /// queued.
    type_ctor_pending: FxHashSet<ClassId>,
    /// The sources that code is written into.
    sources: FxHashMap<FileId, &'t SourceFile<'t>>,
}

/// What a context has made.
#[derive(Clone, Debug, Default)]
pub struct Output {
    /// The new texts of source files, for [`InliningMode::InlineOps`].
    pub sources: Vec<(FileId, String)>,
    /// The check files, in the order of their first class.
    pub files: Vec<CheckFile>,
}

/// A change of a text: `text` is inserted at `pos`, and what is there up to `delete_pos` goes away.
struct Update {
    pos: usize,
    delete_pos: usize,
    text: String,
}

impl<'t, 'a, 'r: 't> TypeCheckContext<'t, 'a, 'r> {
    /// A context without classes.
    pub fn new(services: Services<'t, 'r>, inlining: InliningMode) -> Self {
        Self {
            services,
            inlining,
            files: Vec::new(),
            file_map: FxHashMap::default(),
            op_map: Vec::new(),
            type_ctor_pending: FxHashSet::default(),
            sources: FxHashMap::default(),
        }
    }

    /// Register a template and host element to potentially be type-checked.
    pub fn add_directive(&mut self, class: &'t CheckedClass<'t, 'a, 'r>) {
        let emitter = self.services.emitter;
        let node = class.reference.class;
        let source = node.file;
        let pending = self.pending_file(source);
        let into = EmitInto::CheckFile(source);
        let block = to_u32(self.files[pending].blocks.len());
        self.files[pending].blocks.push(Block {
            class: node,
            id: class.id.0.to_string(),
            is_checked: true,
            is_silent: false,
        });

        let used_directives = class.bound_target.get_used_directives();
        if self.inlining == InliningMode::InlineOps {
            // Get all of the directives used in the template and record inline type constructors
            // when required.
            for &id in used_directives {
                let base = class.bound_target.base_directive(id);
                let directive = class.scope.directives[base.index()].directive;
                if !directive.record.type_parameters.is_empty()
                    && requires_inline_type_ctor(emitter, directive.class, into, EmitFlags::Type)
                {
                    // Add an inline type constructor operation for the directive.
                    let inputs = class.bound_target.directive(id).inputs.iter();
                    let inputs = inputs.map(|&binding| TcbInputMapping {
                        binding,
                        required: false,
                        transform_type: None,
                    });
                    let inputs = Inputs::new(inputs);
                    let coerced = directive.coerced_input_fields.clone();
                    self.add_inline_type_ctor(source, directive.class, inputs, coerced);
                }
            }
        }

        let changes = self.services.config.changes;
        let references = used_directives.iter().map(|&id| {
            let base = class.bound_target.base_directive(id);
            &class.scope.directives[base.index()].reference
        });
        let has_inlines = changes.has(Change::InlinesForUnexportedDirectives);
        let inlined = references.clone().filter(|_| has_inlines);
        let used_pipes = class.bound_target.get_used_pipes().iter();
        let used_pipes = used_pipes.filter(|_| class.bound_target.target.template.is_some());
        let used_pipes = used_pipes.filter_map(|name| {
            let place = *class.scope.pipes_by_name.get(name)?;
            Some(class.scope.pipes[place as usize].reference)
        });
        let requirement = requires_inline_type_check_block(
            emitter,
            class.reference,
            into,
            inlined.chain(used_pipes),
        );

        // If inlining is not supported, but is required for either the TCB or one of its directive
        // dependencies, then exit here with an error.
        if self.inlining == InliningMode::Error && requirement == TcbInliningRequirement::MustInline
        {
            // This template cannot be supported because the underlying strategy does not support
            // inlining and inlining would be required.
            let pending = &mut self.files[pending];
            pending.blocks[block as usize].is_checked = false;
            // Record diagnostics to indicate the issues with this template.
            pending.shim_diagnostics.push(Diagnostic {
                block,
                code: ErrorCode::InlineTcbRequired,
                category: Category::Error,
                message: "This component requires inline template type-checking, which is not \
                          supported by the current environment."
                    .to_string(),
                source: Source::Class,
                span: emitter.class(node).place.0.name,
                related: Vec::new(),
            });
            // Checking this template would be unsupported, so don't try.
            return;
        }

        if requirement != TcbInliningRequirement::None && self.inlining != InliningMode::Error {
            // Queue operations for both inline and copy strategy!
            // The decision on where to apply them will be made in finalize().
            self.ops_of(source).push(Op::Tcb { class, block });
            self.files[pending].has_inlines = true;
            if self.inlining == InliningMode::CopySourceToTcb {
                // Still set the original file path to force local references for symbols from this
                // file.
                let text = self.source(source);
                self.files[pending].file.set_copied_source_origin(source, text);
            }
            return;
        }

        // It can be suggested that this TCB should be generated inline due to the class' generic
        // bounds, but inlining is not supported by the current environment. Use a non-inline type
        // check block then, but fall back to `any` generic parameters since the generic bounds
        // can't be referenced in that context. This will infer a less useful type for the class,
        // but allow for type-checking it in an environment where that would not be possible
        // otherwise.
        let behavior = match requirement {
            TcbInliningRequirement::ShouldInlineForGenericBounds => {
                TcbGenericContextBehavior::FallbackToAny
            }
            _ => TcbGenericContextBehavior::UseEmitter,
        };
        let pending = &mut self.files[pending];
        let mut dom =
            RegistryDomSchemaChecker { diagnostics: &mut pending.dom_diagnostics, block, changes };
        let url = self.services.doc_page_base_url;
        let oob = &mut pending.oob_diagnostics;
        let mut oob = OutOfBandDiagnosticRecorderImpl::new(oob, block, class, url, changes);
        let result = pending.file.add_type_check_block(class, &mut dom, &mut oob, behavior);
        if let Err(mut error) = result {
            error.is_in_check_file = true;
            if !changes.has(Change::NoPlacesOfUnexportedClasses) {
                let mut classes = references.map(|reference| reference.class);
                error.declaration = error
                    .symbol
                    .as_ref()
                    .and_then(|key| classes.find(|&it| self.services.class_key(it) == key));
            }
            pending.fail(block, node, error);
        }
    }

    /// Record a type constructor for the given class. `requested_by` is the file with the template
    /// that needs it. Upstream only makes one for each class, with the inputs that the first
    /// template to ask for it has.
    pub fn add_inline_type_ctor(
        &mut self,
        requested_by: FileId,
        class: ClassId,
        inputs: Inputs<'t>,
        coerced_input_fields: Vec<&'t str>,
    ) {
        if !self.type_ctor_pending.insert(class) {
            return;
        }
        // Push the operation into the operation queue for the source file.
        self.ops_of(class.file).push(Op::TypeCtor { class, inputs, coerced_input_fields });
        if let Some(&pending) = self.file_map.get(&requested_by) {
            self.files[pending].has_inlines = true;
        }
    }

    /// Transform the source files, and make the check files.
    pub fn finalize(mut self) -> Output {
        let mut output = Output::default();
        let op_map = std::mem::take(&mut self.op_map);
        // First, build the map of updates to source files.
        if self.inlining == InliningMode::InlineOps {
            for (file, ops) in &op_map {
                // Imports may need to be added to the file to support type-checking of directives
                // used in the template within it.
                let mut import_manager = ImportManager::new(self.services.allocator);
                let source = self.source(*file);
                let context_file =
                    ContextFile { into: EmitInto::SourceFile(*file), source: Some(source) };
                let text = self.execute_operations(context_file, ops, &mut import_manager);
                output.sources.push((*file, text));
            }
        }

        // Then go through each input file that has pending code generation operations.
        if self.inlining == InliningMode::CopySourceToTcb {
            for (file, ops) in &op_map {
                let Some(&pending) = self.file_map.get(file) else { continue };
                // Set the source content on the shim file before rendering!
                let context_file = self.files[pending].file.context_file;
                let imports = ImportManager::new(self.services.allocator);
                let mut import_manager =
                    std::mem::replace(&mut self.files[pending].file.import_manager, imports);
                let mut text = self.execute_operations(context_file, ops, &mut import_manager);
                if self.sources.get(file).is_some_and(|source| has_no_check(source.text())) {
                    self.silence_blocks(*file, ops);
                    // Only the comments before the first token count.
                    text.insert(0, ';');
                }
                // ngtsc replaces the source with these operations by the check file.
                if check_file_in_place_of(self.services.emitter.path(*file)).is_none() {
                    self.files[pending].file.set_source_content(text);
                }
            }
        }
        let emitter = self.services.emitter;
        output.files.extend(self.files.into_iter().map(|mut pending| {
            let added = pending.file.added_type_ctors.take();
            let mut genesis = pending.shim_diagnostics;
            genesis.extend(pending.dom_diagnostics);
            genesis.extend(pending.oob_diagnostics);
            CheckFile {
                source: pending.source,
                path: shim_for(emitter.path(pending.source)),
                has_copied_source: pending.file.copied_source_origin().is_some(),
                added_type_ctors: added.unwrap_or_default().exports,
                text: pending.file.render(),
                has_inlines: pending.has_inlines,
                blocks: pending.blocks,
                genesis,
                error: pending.error,
            }
        }));
        output
    }

    /// Marks the blocks that ngtsc would write into a source with `@ts-nocheck`. The blocks of the
    /// other classes in the file are in its check file, where the comment is not.
    fn silence_blocks(&mut self, file: FileId, ops: &[Op<'t, 'a, 'r>]) {
        // It is not at the start of the source any more if ngtsc has to add an import.
        let mut inline = TypeCheckContext::new(self.services, InliningMode::InlineOps);
        let blocks = ops.iter().filter_map(|op| match op {
            Op::Tcb { class, block } => Some((*class, *block)),
            Op::TypeCtor { .. } => None,
        });
        blocks.clone().for_each(|(class, _)| inline.add_directive(class));
        let sources = inline.finalize().sources;
        if sources.iter().any(|(source, text)| *source == file && has_no_check(text)) {
            let pending = self.file_map[&file];
            for (_, block) in blocks {
                self.files[pending].blocks[block as usize].is_silent = true;
            }
        }
    }

    /// Writes the results of the operations on a source into its text, which is that of
    /// `context_file`.
    fn execute_operations(
        &mut self,
        context_file: ContextFile<'t>,
        ops: &[Op<'t, 'a, 'r>],
        import_manager: &mut ImportManager<'t>,
    ) -> String {
        let services = self.services;
        let Some(source) = context_file.source else { return String::new() };

        // Execute ops.
        // Each Op has a splitPoint index into the text where it needs to be inserted.
        let mut updates: Vec<_> = ops
            .iter()
            .map(|op| {
                let class = match op {
                    Op::Tcb { class, .. } => class.reference.class,
                    Op::TypeCtor { class, .. } => *class,
                };
                let end = services.emitter.class(class).place.0.class.end;
                let (pos, text) = match op {
                    Op::Tcb { class, block } => {
                        let mut text =
                            self.execute_tcb(class, *block, context_file, import_manager);
                        let changes = services.config.changes;
                        let rest = &source.text()[source.byte(end)..];
                        let is_found = changes.has(Change::LinesOfInlineBlocks)
                            || rest.is_empty()
                            || rest.starts_with(['\n', '\r']);
                        if !is_found {
                            text.clear();
                        }
                        let pos = if changes.has(Change::InlineBlocksRightAfterClasses) {
                            end
                        } else if rest.is_empty() {
                            // `MagicString` puts what comes behind the text in front of it.
                            0
                        } else {
                            end + 1
                        };
                        (pos, text)
                    }
                    Op::TypeCtor { inputs, coerced_input_fields, .. } => {
                        let mut env = ReferenceEmitEnvironment {
                            services,
                            import_manager,
                            context_file,
                            error: None,
                        };
                        let text = type_ctor(&mut env, class, inputs, coerced_input_fields);
                        (end - 1, text)
                    }
                };
                let pos = source.byte(pos);
                Update { pos, delete_pos: pos, text }
            })
            .collect();

        if let EmitInto::CheckFile(file) = context_file.into {
            // ngtsc has the errors of the sources from a program without the copies.
            updates.extend(source.declarations_for_others().iter().map(|span| Update {
                pos: span.start as usize,
                delete_pos: span.end as usize,
                text: String::new(),
            }));
            // The copies of the directives that the blocks need a type constructor for.
            let pending = &mut self.files[self.file_map[&file]].file;
            let members = pending.added_type_ctors.as_mut();
            let members = members.map(|added| std::mem::take(&mut added.members));
            updates.extend(members.into_iter().flatten().map(|member| {
                let TypeCtorMember { class, inputs, coerced_input_fields } = member;
                let mut env = ReferenceEmitEnvironment {
                    services,
                    import_manager,
                    context_file,
                    error: None,
                };
                let text = type_ctor(&mut env, class, &inputs, &coerced_input_fields);
                let pos = source.byte(services.emitter.class(class).place.0.class.end - 1);
                Update { pos, delete_pos: pos, text }
            }));
            ensure_type_check_file_preparation_imports(&mut ReferenceEmitEnvironment {
                services,
                import_manager,
                context_file,
                error: None,
            });
        }

        let ImportChanges { new_imports, updated_imports } = import_manager.finalize(Some(source));
        // Capture new imports
        updates.extend(new_imports.into_iter().map(|mut text| {
            text.push('\n');
            Update { pos: 0, delete_pos: 0, text }
        }));
        // Capture updated imports
        updates.extend(updated_imports.into_iter().map(|(span, text)| Update {
            pos: span.start as usize,
            delete_pos: span.end as usize,
            text,
        }));
        apply(source.text(), updates)
    }

    fn execute_tcb(
        &mut self,
        class: &'t CheckedClass<'t, 'a, 'r>,
        block: u32,
        context_file: ContextFile<'t>,
        import_manager: &mut ImportManager<'t>,
    ) -> String {
        let node = class.reference.class;
        let is_copy = matches!(context_file.into, EmitInto::CheckFile(_));
        let pending = &mut self.files[self.file_map[&node.file]];
        let env = Environment {
            base: ReferenceEmitEnvironment {
                services: self.services,
                import_manager,
                context_file,
                error: None,
            },
            state: &mut EnvironmentState::default(),
            added_type_ctors: pending.file.added_type_ctors.as_mut(),
            copied_source_origin: is_copy.then_some(node.file),
            is_type_check_file: false,
        };
        let full_start = self.services.emitter.class(node).place.0.full_start;
        let fn_name = format!("{TCB_FUNCTION_PREFIX}_{full_start}");
        // A leading newline is required so that the generated TCB isn't accidentally
        // appended as part of a trailing single-line comment (e.g. `// comment`).
        let mut text = String::from("\n");

        let mut dom = RegistryDomSchemaChecker {
            diagnostics: &mut pending.dom_diagnostics,
            block,
            changes: self.services.config.changes,
        };
        let url = self.services.doc_page_base_url;
        let changes = self.services.config.changes;
        let oob = &mut pending.oob_diagnostics;
        let mut oob = OutOfBandDiagnosticRecorderImpl::new(oob, block, class, url, changes);
        // Inline TCBs should copy any generic type parameter nodes directly, as the TCB code is
        // inlined into the class in a context where that will always be legal.
        let behavior = TcbGenericContextBehavior::CopyClassNodes;
        let result = generate_adapted_type_check_block(
            env, class, &fn_name, behavior, &mut dom, &mut oob, &mut text,
        );
        if let Err(error) = result {
            pending.fail(block, node, error);
            text.clear();
        }
        text
    }

    fn ops_of(&mut self, file: FileId) -> &mut Vec<Op<'t, 'a, 'r>> {
        let known = self.op_map.iter().position(|(known, _)| *known == file);
        let place = known.unwrap_or_else(|| {
            self.op_map.push((file, Vec::new()));
            self.op_map.len() - 1
        });
        &mut self.op_map[place].1
    }

    fn source(&mut self, file: FileId) -> &'t SourceFile<'t> {
        let Services { emitter, allocator, .. } = self.services;
        self.sources.entry(file).or_insert_with(|| {
            let text = emitter.source_text(file).unwrap_or_default();
            let path = allocator.alloc_str(emitter.path(file));
            allocator.alloc(SourceFile::new(path, allocator.alloc_str(&text), allocator))
        })
    }

    fn pending_file(&mut self, source: FileId) -> usize {
        // Without inline type constructors nobody writes one, unless it is done in another way.
        let adds_type_ctors = self.inlining == InliningMode::CopySourceToTcb
            && !self.services.config.use_inline_type_constructors;
        *self.file_map.entry(source).or_insert_with(|| {
            self.files.push(PendingFile {
                source,
                has_inlines: false,
                shim_diagnostics: Vec::new(),
                dom_diagnostics: Vec::new(),
                oob_diagnostics: Vec::new(),
                file: TypeCheckFile::new(self.services, source, adds_type_ctors),
                blocks: Vec::new(),
                error: None,
            });
            self.files.len() - 1
        })
    }
}

impl PendingFile<'_, '_> {
    fn fail(&mut self, block: u32, class: ClassId, error: FatalError) {
        self.blocks[block as usize].is_checked = false;
        self.error.get_or_insert((class, error));
    }
}

fn type_ctor<'t, 'r: 't>(
    env: &mut ReferenceEmitEnvironment<'_, 't, 'r>,
    class: ClassId,
    inputs: &Inputs<'t>,
    coerced_input_fields: &[&'t str],
) -> String {
    let services = env.services;
    let meta = TypeCtorMetadata {
        fn_name: "ngTypeCtor",
        // The constructor should have a body if the directive comes from a .ts file, but not if
        // it comes from a .d.ts file. .d.ts declarations don't have bodies.
        body: !services.emitter.is_declaration_file(class.file),
        inputs,
        coerced_input_fields,
    };
    let type_params = generate_tcb_type_parameters(&services, class, &env.context_file);
    generate_inline_type_ctor(env, &services.emitter.class(class).name, &meta, &type_params)
}

/// Makes the changes to a text. Of several at one place, the first one comes first, but what is only
/// inserted there comes before what goes away.
fn apply(source: &str, mut updates: Vec<Update>) -> String {
    updates.sort_by_key(|update| (update.pos, update.delete_pos));
    let added: usize = updates.iter().map(|update| update.text.len()).sum();
    let mut result = String::with_capacity(source.len() + added);
    let mut end = 0;
    for update in updates {
        result.push_str(&source[end..update.pos]);
        result.push_str(&update.text);
        end = update.delete_pos;
    }
    result.push_str(&source[end..]);
    result
}

fn to_u32(length: usize) -> u32 {
    u32::try_from(length).unwrap_or(u32::MAX)
}
