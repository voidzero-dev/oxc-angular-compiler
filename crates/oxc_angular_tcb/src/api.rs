//! Ported from `@angular/compiler`, `src/typecheck/api.ts`.
//!
//! `'t` is the time for which the template's AST and all metadata are borrowed, `'a` the arena of
//! the AST. Strings are slices of the metadata's owner: the project index, or a golden file.
//!
//! A `Set` of names is a `Vec` without duplicates in the order of the set. They are small, and a
//! diagnostic lists some of them.

use oxc_angular_binder::changes::Changes;
use oxc_angular_binder::dom_element_schema::SchemaMetadata;
use oxc_angular_binder::offsets::{OffsetMap, SourceRange};
use oxc_angular_binder::property_mapping::{Binding, ClassPropertyMapping, InputOrOutput};
use oxc_angular_binder::t2_api::{DirectiveId, LegacyAnimationTriggerNames, MatchSource};
use oxc_angular_binder::t2_binder::R3BoundTarget;
use rustc_hash::FxHashMap;

use crate::ops::codegen::TcbExpr;

/// What a type constructor is generated from.
#[derive(Clone, Copy, Debug)]
pub struct TypeCtorMetadata<'m, 't> {
    /// The name of the requested type constructor function.
    pub fn_name: &'m str,
    /// Whether to generate a body for the function or not.
    pub body: bool,
    /// Input field names in the type which should be included as constructor input
    /// (`fields.inputs`).
    pub inputs: &'m ClassPropertyMapping<TcbInputMapping<'t>>,
    /// Field names which have type coercion enabled.
    pub coerced_input_fields: &'m [&'t str],
}

/// A reference to a class.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TcbReferenceMetadata<'t> {
    /// The name of the class.
    pub name: &'t str,
    /// The module path where the symbol is located, or `None` if local/ambient.
    pub module_name: Option<&'t str>,
    /// True if the symbol successfully emitted locally (no external import required).
    pub is_local: bool,
    /// If the reference could not be externally emitted, this string holds the diagnostic reason
    /// why.
    pub unexported_diagnostic: Option<&'t str>,
    /// Key used to uniquely identify the target of this reference: `<file>#<offset>` of the
    /// class's name, or of the class.
    pub key: &'t str,
    /// The span of the target's node name, if available.
    pub node_name_span: Option<SourceRange>,
    /// The absolute path to the file containing the reference node, if available.
    pub node_file_path: Option<&'t str>,
}

/// A type parameter of a directive or component.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TcbTypeParameter<'t> {
    /// Its name.
    pub name: &'t str,
    /// `T extends Bound`.
    pub representation: &'t str,
    /// `T extends Bound = any`.
    pub representation_with_default: &'t str,
}

/// An input of a directive.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TcbInputMapping<'t> {
    /// The names, and whether it is a signal.
    pub binding: Binding<'t>,
    /// Whether the input is required.
    pub required: bool,
    /// Representation of the transform type of the input, if available. Printing it can add
    /// imports; see [`TcbEnvironment::directive`].
    pub transform_type: Option<&'t str>,
}

impl InputOrOutput for TcbInputMapping<'_> {
    fn class_property_name(&self) -> &str {
        self.binding.class_property_name
    }

    fn binding_property_name(&self) -> &str {
        self.binding.binding_property_name
    }

    fn is_signal(&self) -> bool {
        self.binding.is_signal
    }
}

/// A pipe that is available in the template.
#[derive(Clone, Debug)]
pub struct TcbPipeMetadata<'t> {
    /// The name in templates.
    pub name: &'t str,
    /// The pipe's class.
    pub reference: TcbReferenceMetadata<'t>,
    /// Whether it is in `@Component.deferredImports`.
    pub is_explicitly_deferred: bool,
    /// The names of the `@defer` blocks it is allowed in, if the imports are given per block.
    pub deferred_blocks: Option<Vec<&'t str>>,
}

/// The type of a template guard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TemplateGuardType {
    /// A call to the template guard function is emitted so that its return type can result in
    /// narrowing of the input type.
    Invocation,
    /// The input binding expression itself is used as template guard.
    Binding,
}

/// Metadata that describes a template guard for one of the directive's inputs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TemplateGuardMeta<'t> {
    /// The input name that this guard should be applied to.
    pub input_name: &'t str,
    /// Represents the type of the template guard.
    pub guard_type: TemplateGuardType,
}

/// The type constructor of a directive whose bounds a check file cannot name, if it is written for a
/// check file that has no code in a source file
/// ([`TypeCheckingConfig::use_inline_type_constructors`]). Upstream infers nothing for it.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum AddedTypeCtor<'t> {
    /// The static method `ngTypeCtor` of the class, which the check file has a copy of.
    Member,
    /// An interface with its signature that the file of the directive exports, for the type checker
    /// only.
    Export {
        /// The specifier of the file.
        module: &'t str,
        /// The name of the interface.
        name: &'t str,
    },
    /// There is no place for one. An instance is `any`: with `any` for the type parameters only,
    /// a type that is chosen by one would be the union of all.
    Impossible,
}

/// What a block needs to know of a directive.
#[derive(Clone, Debug)]
pub struct TcbDirectiveMetadata<'t> {
    /// The directive. Upstream compares and maps the metadata objects themselves; use this for it.
    pub id: DirectiveId,
    /// The directive's class (`ref`).
    pub reference: TcbReferenceMetadata<'t>,
    /// The name of the class.
    pub name: &'t str,
    /// The selector, unless the directive has none.
    pub selector: Option<&'t str>,
    /// Whether it is a component.
    pub is_component: bool,
    /// Whether the class has type parameters.
    pub is_generic: bool,
    /// Whether it is a structural directive: it injects a `TemplateRef`.
    pub is_structural: bool,
    /// Whether it is standalone.
    pub is_standalone: bool,
    /// Whether it is in `@Component.deferredImports`.
    pub is_explicitly_deferred: bool,
    /// The names of the `@defer` blocks it is allowed in, if the imports are given per block.
    pub deferred_blocks: Option<Vec<&'t str>>,
    /// Whether the template of the component preserves whitespaces.
    pub preserve_whitespaces: bool,
    /// The names in `exportAs`.
    pub export_as: Option<Vec<&'t str>>,
    /// Tracks how the directive was matched.
    pub match_source: MatchSource,
    /// Type parameters of the directive, if available.
    pub type_parameters: Option<Vec<TcbTypeParameter<'t>>>,
    /// The inputs.
    pub inputs: ClassPropertyMapping<TcbInputMapping<'t>>,
    /// The outputs.
    pub outputs: ClassPropertyMapping<Binding<'t>>,
    /// Whether its type constructor has to be a member of the class.
    pub requires_inline_type_ctor: bool,
    /// What there is in place of it. `None` where upstream decides.
    pub added_type_ctor: Option<AddedTypeCtor<'t>>,
    /// The `ngTemplateGuard_*` members.
    pub ng_template_guards: Vec<TemplateGuardMeta<'t>>,
    /// Whether the class has an `ngTemplateContextGuard`.
    pub has_ng_template_context_guard: bool,
    /// Whether the class has the member `[ɵNgFieldDirective]`.
    pub has_ng_field_directive: bool,
    /// The inputs with an `ngAcceptInputType_*` member.
    pub coerced_input_fields: Vec<&'t str>,
    /// The inputs that are private, protected or readonly.
    pub restricted_input_fields: Vec<&'t str>,
    /// The inputs whose name is written as a string.
    pub string_literal_input_fields: Vec<&'t str>,
    /// The inputs that the class has no member for.
    pub undeclared_input_fields: Vec<&'t str>,
    /// The names of the public methods.
    pub public_methods: Vec<&'t str>,
    /// If the directive is a component, the selectors of its `ng-content` elements.
    pub ng_content_selectors: Option<Vec<&'t str>>,
    /// The legacy animations of the component.
    pub animation_trigger_names: Option<LegacyAnimationTriggerNames<'t>>,
}

/// The class that a block is for.
#[derive(Clone, Debug)]
pub struct TcbComponentMetadata<'t> {
    /// The class (`ref`).
    pub reference: TcbReferenceMetadata<'t>,
    /// Its type parameters, if it has any.
    pub type_parameters: Option<Vec<TcbTypeParameter<'t>>>,
    /// What stands for them in the type of the class.
    pub type_arguments: Option<Vec<&'t str>>,
}

/// Identifies a type-check block in its file, such as `tcb1`.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub struct TypeCheckId<'t>(pub &'t str);

/// What a type-check block is generated from.
#[derive(Clone, Debug)]
pub struct TcbTypeCheckBlockMetadata<'t, 'a> {
    /// The id of the block.
    pub id: TypeCheckId<'t>,
    /// Semantic information about the template or the host bindings.
    pub bound_target: &'t R3BoundTarget<'t, 'a>,
    /// Pipes used in the template, by their name.
    pub pipes: Option<&'t FxHashMap<&'t str, TcbPipeMetadata<'t>>>,
    /// Schemas that apply to this template.
    pub schemas: &'t [SchemaMetadata],
    /// Whether the component is standalone.
    pub is_standalone: bool,
    /// Whether the component preserves whitespaces.
    pub preserve_whitespaces: bool,
    /// Where the nodes of the template are in its file. Upstream's spans know this.
    pub template_offsets: &'t OffsetMap,
    /// Where the nodes of the host element are in the class's file: the map of the whole file.
    pub host_offsets: &'t OffsetMap,
}

/// Interface representing the environment needed for TCB generation.
///
/// **The order of the calls is part of the output.** The environment numbers its imports (`i1`),
/// pipes (`_pipe1`) and type constructors (`_ctor1`) in the order it is first asked for them. So
/// a port must ask when upstream asks, and also where it does not use the answer. The golden
/// files list the calls that changed the environment.
///
/// No method can fail. A reference that cannot be written is an error of the program, for which
/// upstream throws a `FatalDiagnosticError`: the environment then keeps the error, returns any
/// expression, and its owner discards the block.
pub trait TcbEnvironment<'t> {
    /// The type-checking options.
    fn config(&self) -> &TypeCheckingConfig;

    /// Writes a reference to a class as a value.
    fn reference_tcb_value(&mut self, reference: &TcbReferenceMetadata<'t>) -> TcbExpr;

    /// Writes a reference to an export of a module, such as `ɵassertType` of `@angular/core`.
    fn reference_external_symbol(&mut self, module_name: &str, name: &str) -> TcbExpr;

    /// Get an expression referring to an instance of the given pipe.
    fn pipe_inst(&mut self, pipe: &TcbPipeMetadata<'t>) -> TcbExpr;

    /// Get an expression referring to a type constructor for the given directive.
    fn type_ctor_for(&mut self, dir: &TcbDirectiveMetadata<'t>) -> TcbExpr;

    /// The statements that the block has to start with: the pipes and type constructors of an
    /// inline block. A type-check file writes them at its top instead, and returns none here.
    fn get_prelude_statements(&mut self) -> Vec<TcbExpr>;

    /// Converts a directive of the bound target (`convertDir` in
    /// `compiler-cli/src/ngtsc/typecheck/src/tcb_adapter.ts`).
    ///
    /// The first conversion of a directive can add imports, for the types of its type parameters
    /// and input transforms. Upstream converts when the block generator asks the bound target for
    /// a directive. [`Context`](crate::ops::context::Context) has these queries, and they are the
    /// only ones that call this.
    fn directive(&mut self, id: DirectiveId) -> &'t TcbDirectiveMetadata<'t>;
}

/// What to do about a problem that is not an error of the language.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum DiagnosticSeverity {
    /// Report an error.
    Error,
    /// Report a warning.
    #[default]
    Warning,
    /// Report nothing.
    Suppress,
}

/// The type-checking options, which ngtsc derives from the `angularCompilerOptions`.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
#[expect(clippy::struct_excessive_bools, reason = "upstream's options")]
pub struct TypeCheckingConfig {
    /// Whether to check the left-hand side type of binding operations.
    pub check_type_of_input_bindings: bool,
    /// Whether to honor the access modifiers on input bindings for the component/directive.
    pub honor_access_modifiers_for_input_bindings: bool,
    /// Whether to use strict null types for input bindings for directives.
    pub strict_null_input_bindings: bool,
    /// Whether to check text attributes that happen to be consumed by a directive or component.
    pub check_type_of_attributes: bool,
    /// Whether to check the left-hand side type of binding operations to DOM properties.
    pub check_type_of_dom_bindings: bool,
    /// Whether to infer the type of the `$event` variable in event bindings for directive outputs
    /// or animation events.
    pub check_type_of_output_events: bool,
    /// Whether to infer the type of the `$event` variable in event bindings for animations.
    pub check_type_of_animation_events: bool,
    /// Whether to infer the type of the `$event` variable in event bindings to DOM events.
    pub check_type_of_dom_events: bool,
    /// Whether to report event bindings on elements with matched directives whose name matches
    /// neither an output of the matched directives nor a known native DOM event.
    pub check_unclaimed_event_names: bool,
    /// Whether to infer the type of local references to DOM elements.
    pub check_type_of_dom_references: bool,
    /// Whether to infer the type of local references.
    pub check_type_of_non_dom_references: bool,
    /// Whether to adjust the output of the TCB to ensure compatibility with the
    /// `TemplateTypeChecker`.
    pub enable_template_type_checker: bool,
    /// Whether to include type information from pipes in the type-checking operation.
    pub check_type_of_pipes: bool,
    /// Whether to narrow the types of template contexts.
    pub apply_template_context_guards: bool,
    /// Whether to use a strict type for null-safe navigation operations.
    pub strict_safe_navigation_types: bool,
    /// Whether to descend into template bodies and check any bindings there.
    pub check_template_bodies: bool,
    /// Whether to always apply DOM schema checks in template bodies, independently of the
    /// `check_template_bodies` setting.
    pub always_check_schema_in_template_bodies: bool,
    /// Whether to check if control flow syntax will prevent a node from being projected.
    pub control_flow_preventing_content_projection: DiagnosticSeverity,
    /// Whether to check if `@Component.imports` contains unused symbols.
    pub unused_standalone_imports: DiagnosticSeverity,
    /// Whether to use any generic types of the context component.
    pub use_context_generic_type: bool,
    /// Whether or not to infer types for object and array literals in the template.
    pub strict_literal_types: bool,
    /// Whether to use inline type constructors.
    pub use_inline_type_constructors: bool,
    /// Whether the type of two-way bindings should be widened to allow `WritableSignal`.
    pub allow_signals_in_two_way_bindings: bool,
    /// Whether the type of DOM events should be asserted with '@angular/core' 'ɵassertType'.
    pub allow_dom_event_assertion: bool,
    /// Whether to descend into the bodies of control flow blocks (`@if`, `@switch` and `@for`).
    pub check_control_flow_bodies: bool,
    /// Whether to validate unknown element tags even when matched by attribute directives.
    pub check_unknown_elements: bool,
    /// Whether to check if unknown properties are bound to `<ng-template>`.
    pub check_type_of_ng_template_bindings: bool,
    /// Whether a variable gets an empty array without the parentheses that upstream writes:
    /// `var _t1 = []`. The type of such a variable depends on what is done with it. TypeScript 5
    /// and 6 look through parentheses to see that, and TypeScript 7 does not.
    pub bare_empty_arrays: bool,
    /// What the version of Angular does like the newest one.
    pub changes: Changes,
}
