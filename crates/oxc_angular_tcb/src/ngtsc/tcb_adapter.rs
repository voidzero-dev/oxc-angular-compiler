//! Ported from `@angular/compiler-cli`, `src/ngtsc/typecheck/src/tcb_adapter.ts`.
//!
//! Upstream wraps the bound target so that each query converts the directives in its answer. Here
//! the block generator asks for the conversion itself, with
//! [`TcbEnvironment::directive`]: at the same time, so that the imports have the same order.

use std::cell::OnceCell;

use oxc_angular_binder::changes::Change;
use oxc_angular_binder::offsets::OffsetMap;
use oxc_angular_binder::property_mapping::ClassPropertyMapping;
use oxc_angular_binder::t2_api::DirectiveId;
use oxc_angular_binder::t2_binder::R3BoundTarget;
use oxc_angular_project::ids::ClassId;
use oxc_angular_project::record::GuardKind;
use oxc_angular_project::reference::Reference;
use oxc_angular_project::registry::{Deferral, EmitInto, Emitted};
use oxc_angular_project::scope::TypeCheckScope;
use rustc_hash::FxHashMap;

use super::environment::{Environment, TypeCtorMember};
use super::reference_emit_environment::{FatalError, ReferenceEmitEnvironment, can_reference_type};
use super::reference_emitter::{EmitFlags, TransformType};
use super::tcb_util::{finish_type_parameter, generate_tcb_type_parameters};
use super::type_constructor::requires_inline_type_ctor;
use super::type_parameter_emitter::{can_emit_type_parameters, emit_type_parameter};
use crate::api::{
    AddedTypeCtor, TcbComponentMetadata, TcbDirectiveMetadata, TcbEnvironment, TcbInputMapping,
    TcbPipeMetadata, TcbReferenceMetadata, TcbTypeCheckBlockMetadata, TcbTypeParameter,
    TemplateGuardMeta, TemplateGuardType, TypeCheckId, TypeCheckingConfig,
};
use crate::oob::OutOfBandDiagnosticRecorder;
use crate::ops::codegen::TcbExpr;
use crate::ops::context::TcbGenericContextBehavior;
use crate::schema::DomSchemaChecker;
use crate::type_check_block::{DeclaredDirectives, generate_type_check_block};

/// A class whose template or host bindings are checked (`TypeCheckBlockMetadata`).
#[derive(Clone, Copy)]
pub struct CheckedClass<'t, 'a, 'r> {
    /// The class, as its own file has it.
    pub reference: &'t Reference<'r>,
    /// The unique identifier of the class in its file: `tcb1`.
    pub id: TypeCheckId<'t>,
    /// The directives, pipes and schemas.
    pub scope: &'t TypeCheckScope<'r>,
    /// The template and the host element, bound with the directives of the scope.
    pub bound_target: &'t R3BoundTarget<'t, 'a>,
    /// What gets the converted metadata of the directives of `bound_target`.
    pub conversions: &'t Conversions<'t>,
    /// Whether it is standalone.
    pub is_standalone: bool,
    /// Whether the template preserves whitespaces.
    pub preserve_whitespaces: bool,
    /// The text of the template, which its spans are for. Empty without a template.
    pub template_text: &'t str,
    /// Maps the spans of the template.
    pub template_offsets: &'t OffsetMap,
    /// Maps the spans of the host element.
    pub host_offsets: &'t OffsetMap,
}

/// The metadata that is converted for a block. It is empty at first.
pub struct Conversions<'t> {
    directives: Vec<OnceCell<TcbDirectiveMetadata<'t>>>,
    pipes: OnceCell<FxHashMap<&'t str, TcbPipeMetadata<'t>>>,
    /// What [`generate_type_check_block`] returned.
    declared: OnceCell<DeclaredDirectives>,
}

impl Conversions<'_> {
    /// For the directives of a bound target.
    pub fn of(bound_target: &R3BoundTarget<'_, '_>) -> Self {
        let directives = bound_target.directive_ids().map(|_| OnceCell::new()).collect();
        Self { directives, pipes: OnceCell::new(), declared: OnceCell::new() }
    }

    /// What the block has a variable for. There is none before the block is made.
    pub fn declared(&self) -> Option<&DeclaredDirectives> {
        self.declared.get()
    }
}

/// The environment of one block.
struct BlockEnvironment<'e, 't, 'a, 'r> {
    env: Environment<'e, 't, 'r>,
    class: &'t CheckedClass<'t, 'a, 'r>,
    generic_context_behavior: TcbGenericContextBehavior,
}

/// Converts the metadata of a class (`adaptTypeCheckBlockMetadata`), and appends its block to `out`.
///
/// # Errors
/// If something in it cannot be named in the file. `out` has a part of the block then.
pub fn generate_adapted_type_check_block<'t, 'r: 't>(
    env: Environment<'_, 't, 'r>,
    class: &'t CheckedClass<'t, '_, 'r>,
    fn_name: &str,
    generic_context_behavior: TcbGenericContextBehavior,
    dom_schema_checker: &mut dyn DomSchemaChecker,
    oob_recorder: &mut dyn OutOfBandDiagnosticRecorder,
    out: &mut String,
) -> Result<(), FatalError> {
    let generic_context_behavior = if env.base.services.config.use_context_generic_type {
        generic_context_behavior
    } else {
        TcbGenericContextBehavior::FallbackToAny
    };
    let mut env = BlockEnvironment { env, class, generic_context_behavior };
    if let Some(host) = &class.bound_target.target.host {
        for &id in &host.directives {
            env.directive(id);
        }
    }
    let pipes = env.pipes();
    let pipes = class.conversions.pipes.get_or_init(|| pipes);
    let type_parameters =
        env.adapt_generics(class.reference.class, generic_context_behavior, EmitFlags::Type);
    let component = TcbComponentMetadata {
        reference: env.extract_reference_metadata(class.reference),
        type_arguments: type_parameters.as_ref().map(|(_, arguments)| arguments.clone()),
        type_parameters: type_parameters.map(|(parameters, _)| parameters),
    };
    let meta = TcbTypeCheckBlockMetadata {
        id: class.id,
        bound_target: class.bound_target,
        pipes: Some(pipes),
        schemas: class.scope.schemas,
        is_standalone: class.is_standalone,
        preserve_whitespaces: class.preserve_whitespaces,
        template_offsets: class.template_offsets,
        host_offsets: class.host_offsets,
    };
    let declared = generate_type_check_block(
        &mut env,
        &component,
        fn_name,
        &meta,
        dom_schema_checker,
        oob_recorder,
        out,
    );
    class.conversions.declared.get_or_init(|| declared);
    env.env.base.error.map_or(Ok(()), Err)
}

/// The type parameters of a class, and its arguments for them.
type Generics<'t> = (Vec<TcbTypeParameter<'t>>, Vec<&'t str>);

impl<'t, 'r: 't> BlockEnvironment<'_, 't, '_, 'r> {
    /// The pipes that the template uses, by the name that it has for them.
    fn pipes(&self) -> FxHashMap<&'t str, TcbPipeMetadata<'t>> {
        let scope = self.class.scope;
        let mut pipes = FxHashMap::default();
        if self.class.bound_target.target.template.is_none() {
            return pipes;
        }
        for &name in self.class.bound_target.get_used_pipes() {
            let Some(&index) = scope.pipes_by_name.get(name) else { continue };
            if pipes.contains_key(name) {
                continue;
            }
            let pipe = &scope.pipes[index as usize];
            let (is_explicitly_deferred, deferred_blocks) = deferral(pipe.deferral);
            let metadata = TcbPipeMetadata {
                name: pipe.name,
                reference: self.extract_reference_metadata(pipe.reference),
                is_explicitly_deferred,
                deferred_blocks,
            };
            pipes.insert(name, metadata);
        }
        pipes
    }

    /// Converts a directive of the bound target (`convertDir`).
    fn convert_directive(&mut self, id: DirectiveId) -> TcbDirectiveMetadata<'t> {
        let CheckedClass { bound_target, scope, reference: component, .. } = *self.class;
        // A directive that several others have as a host directive has the inputs and outputs of all
        // of them, and else the metadata of one.
        let meta = bound_target.directive(id);
        let scoped = &scope.directives[bound_target.base_directive(id).index()];
        let (flat, own) = (scoped.directive, scoped.directive.own);
        let class = flat.class;

        let inputs: Vec<_> = meta
            .inputs
            .iter()
            .map(|&binding| {
                let input = flat.inputs.get_by_class_property_name(binding.class_property_name);
                TcbInputMapping {
                    binding,
                    required: input.is_some_and(|input| input.record.required),
                    transform_type: input
                        .and_then(|input| self.env.base.services.emitter.transform_type(input))
                        .map(|ty| self.print_transform_type(ty)),
                }
            })
            .collect();
        let reference = self.extract_reference_metadata(&scoped.reference);
        let (services, into) = (self.env.base.services, self.env.base.context_file.into);
        let config = services.config;
        let generic_context_behavior = if !config.changes.has(Change::CopiesTypeParameters) {
            TcbGenericContextBehavior::UseEmitter
        } else if !config.use_context_generic_type {
            TcbGenericContextBehavior::FallbackToAny
        } else if class == component.class {
            // The directive that we're processing is its own dependency
            // so we should the same generic context behavior.
            self.generic_context_behavior
        } else {
            TcbGenericContextBehavior::UseEmitter
        };
        // Without inline type constructors, more can be declared in the check file than upstream does.
        let bounds = if config.use_inline_type_constructors {
            EmitFlags::Type
        } else {
            EmitFlags::TypeOrGlobal
        };
        let type_parameters = self.adapt_generics(class, generic_context_behavior, bounds);
        let inputs = ClassPropertyMapping::new(inputs);
        let requires_inline_type_ctor =
            requires_inline_type_ctor(services.emitter, class, into, bounds);
        let added_type_ctor = requires_inline_type_ctor
            .then(|| self.add_type_ctor(class, &inputs, &flat.coerced_input_fields))
            .flatten();
        let guards = own.ng_template_guards.iter().map(|guard| TemplateGuardMeta {
            input_name: &guard.input_name,
            guard_type: match guard.kind {
                GuardKind::Invocation => TemplateGuardType::Invocation,
                GuardKind::Binding => TemplateGuardType::Binding,
            },
        });
        let (is_explicitly_deferred, deferred_blocks) = deferral(scoped.deferral);
        TcbDirectiveMetadata {
            id,
            reference,
            name: meta.name,
            selector: meta.selector,
            is_component: meta.is_component,
            is_generic: !flat.record.type_parameters.is_empty(),
            is_structural: meta.is_structural,
            is_standalone: own.is_standalone,
            is_explicitly_deferred,
            deferred_blocks,
            preserve_whitespaces: meta.preserve_whitespaces,
            export_as: meta.export_as.clone(),
            match_source: meta.match_source,
            type_parameters: type_parameters.map(|(parameters, _)| parameters),
            inputs,
            outputs: meta.outputs.clone(),
            requires_inline_type_ctor,
            added_type_ctor,
            ng_template_guards: guards.collect(),
            has_ng_template_context_guard: own.has_ng_template_context_guard,
            has_ng_field_directive: own.has_ng_field_directive,
            coerced_input_fields: flat.coerced_input_fields.clone(),
            restricted_input_fields: flat.restricted_input_fields.clone(),
            string_literal_input_fields: flat.string_literal_input_fields.clone(),
            undeclared_input_fields: flat.undeclared_input_fields.clone(),
            public_methods: flat.public_methods.clone(),
            ng_content_selectors: meta.ng_content_selectors.clone(),
            animation_trigger_names: meta.animation_trigger_names.clone(),
        }
    }

    /// Finds a place for the type constructor of a directive whose bounds cannot be named here, and
    /// makes sure that it is written there.
    fn add_type_ctor(
        &mut self,
        class: ClassId,
        inputs: &ClassPropertyMapping<TcbInputMapping<'t>>,
        coerced_input_fields: &[&'t str],
    ) -> Option<AddedTypeCtor<'t>> {
        let ReferenceEmitEnvironment { services, context_file, .. } = self.env.base;
        let added = self.env.added_type_ctors.as_deref_mut()?;
        if self.env.copied_source_origin == Some(class.file) {
            if added.members.iter().all(|member| member.class != class) {
                added.members.push(TypeCtorMember {
                    class,
                    inputs: inputs.clone(),
                    coerced_input_fields: coerced_input_fields.to_vec(),
                });
            }
            return Some(AddedTypeCtor::Member);
        }
        let place = services.emitter.added_type_ctor(class, context_file.into);
        let Some((module, name)) = place else { return Some(AddedTypeCtor::Impossible) };
        if !added.exports.contains(&class) {
            added.exports.push(class);
        }
        let [module, name] = [module, name].map(|text| &*services.allocator.alloc_str(&text));
        Some(AddedTypeCtor::Export { module, name })
    }

    fn print_transform_type(&mut self, ty: TransformType<'r>) -> &'t str {
        match ty {
            TransformType::Unknown => "unknown",
            TransformType::Type { text, file, owner } => {
                let mut out = String::new();
                self.env.base.emit_type(text, file, owner, EmitFlags::Transform, &mut out);
                self.env.base.services.allocator.alloc_str(&out)
            }
        }
    }

    /// `None` for a class without type parameters. `bounds` is how to refer to what is in theirs.
    fn adapt_generics(
        &mut self,
        class: ClassId,
        generic_context_behavior: TcbGenericContextBehavior,
        bounds: EmitFlags,
    ) -> Option<Generics<'t>> {
        let env = &mut self.env.base;
        let services = env.services;
        let record = services.emitter.class(class);
        if record.type_parameters.is_empty() {
            return None;
        }
        let type_parameters = if generic_context_behavior == TcbGenericContextBehavior::UseEmitter
            && can_emit_type_parameters(services.emitter, class, env.context_file.into, bounds)
        {
            let parameters = record.type_parameters.iter().enumerate().map(|(index, parameter)| {
                let mut representation = String::new();
                emit_type_parameter(env, class, parameter, bounds, &mut representation);
                finish_type_parameter(&services, record, index, representation)
            });
            parameters.collect()
        } else {
            generate_tcb_type_parameters(&services, class, &env.context_file)
        };
        let type_arguments =
            type_parameters.iter().map(|parameter| match generic_context_behavior {
                TcbGenericContextBehavior::FallbackToAny => "any",
                _ => parameter.name,
            });
        let type_arguments = type_arguments.collect();
        Some((type_parameters, type_arguments))
    }

    /// Finds the way to refer to a class.
    fn extract_reference_metadata(&self, reference: &Reference<'r>) -> TcbReferenceMetadata<'t> {
        let services = self.env.base.services;
        let class = reference.class;
        let name = services.emitter.class(class).place.0.name;
        let metadata = TcbReferenceMetadata {
            name: &services.emitter.class(class).name,
            module_name: None,
            is_local: true,
            unexported_diagnostic: None,
            key: services.class_key(class),
            node_name_span: Some(name),
            node_file_path: Some(services.emitter.path(class.file)),
        };

        // When the compiler operates in `CopySourceToTcb` mode, it creates a separate shim file
        // and copies the entire source content of the original file into it. From a pure text
        // perspective in that shim file, the original classes are local.
        //
        // However, during the generation phase here, the compiler is still working with the
        // records of the original file. If we fall through to standard reference resolution below,
        // the emitter would assume it needs to generate an import. For non-exported symbols, that
        // auto-import would fail.
        let into = self.env.base.context_file.into;
        let is_copied = self.env.copied_source_origin == Some(class.file);
        // Versions that inline fewer blocks have to import the class into this one.
        let is_imported = self.env.is_type_check_file
            && !services.config.changes.has(Change::InlinesForUnexportedDirectives);
        if is_copied && (!is_imported || can_reference_type(services.emitter, reference, into)) {
            return metadata;
        }

        let mut emitted = services.emitter.emit_class(reference, into, EmitFlags::Value);
        let source = self.env.copied_source_origin.filter(|_| !is_imported);
        if let (Err(_), Some(source)) = (&emitted, source) {
            // Nobody can import it, but `ngc` writes the block into the source file. What that
            // calls the class is also known in the copy.
            let source = EmitInto::SourceFile(source);
            if let Ok(name) = services.emitter.emit_class(reference, source, EmitFlags::Value) {
                emitted = Ok(name);
            }
        }
        match emitted {
            Ok(Emitted::Local(name)) => TcbReferenceMetadata { name, ..metadata },
            Ok(Emitted::Imported { module, name }) => TcbReferenceMetadata {
                name,
                module_name: Some(services.text(module)),
                is_local: false,
                ..metadata
            },
            Err(reason) => TcbReferenceMetadata {
                is_local: false,
                unexported_diagnostic: Some(services.allocator.alloc_str(&reason)),
                ..metadata
            },
        }
    }
}

/// `isExplicitlyDeferred` and `deferredBlocks`
fn deferral<'t>(deferral: &'t Deferral<'t>) -> (bool, Option<Vec<&'t str>>) {
    match deferral {
        Deferral::None => (false, None),
        Deferral::AnyBlock => (true, None),
        Deferral::Blocks(blocks) => (true, Some(blocks.clone())),
    }
}

impl<'t, 'r: 't> TcbEnvironment<'t> for BlockEnvironment<'_, 't, '_, 'r> {
    fn config(&self) -> &TypeCheckingConfig {
        self.env.base.services.config
    }

    fn reference_tcb_value(&mut self, reference: &TcbReferenceMetadata<'t>) -> TcbExpr {
        self.env.base.reference_tcb_value(reference)
    }

    fn reference_external_symbol(&mut self, module_name: &str, name: &str) -> TcbExpr {
        self.env.base.reference_external_symbol(module_name, name)
    }

    fn pipe_inst(&mut self, pipe: &TcbPipeMetadata<'t>) -> TcbExpr {
        self.env.pipe_inst(pipe)
    }

    fn type_ctor_for(&mut self, dir: &TcbDirectiveMetadata<'t>) -> TcbExpr {
        self.env.type_ctor_for(dir)
    }

    fn get_prelude_statements(&mut self) -> Vec<TcbExpr> {
        self.env.get_prelude_statements()
    }

    fn directive(&mut self, id: DirectiveId) -> &'t TcbDirectiveMetadata<'t> {
        let cell = &self.class.conversions.directives[id.index()];
        if let Some(known) = cell.get() {
            return known;
        }
        let converted = self.convert_directive(id);
        cell.get_or_init(|| converted)
    }
}
