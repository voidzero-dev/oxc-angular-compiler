//! The metadata of a directive or component.

use oxc_allocator::Allocator;
use oxc_angular_binder::dom_element_schema::SchemaMetadata;
use oxc_angular_compiler::parser::InterpolationMarkers;
use oxc_span::Span;

use super::{Expression, Local, Name, Place, SymbolRef, TypeText, Value};

/// The metadata of a directive (`DirectiveMeta`).
#[derive(Clone, Debug, Default, PartialEq)]
pub struct DirectiveRecord {
    /// The selector, unless it has none.
    pub selector: Option<Name>,
    /// The names in `exportAs`.
    pub export_as: Option<Box<[Name]>>,
    /// Whether it is standalone.
    pub is_standalone: bool,
    /// Whether it is signal based (`signals: true`).
    pub is_signal: bool,
    /// Whether the decorator has an error that this file decides. The registry adds the errors in
    /// what the decorator lists.
    pub is_poisoned: bool,
    /// Whether an error in what only a component has takes the metadata away, so that it is no
    /// directive for anything else. The errors in what other files say of its `hostDirectives` and
    /// of the parameters of its constructor come first, and are the only ones then.
    pub stops_at_component: bool,
    /// What a class that extends this one has too.
    pub members: InheritedMembers,
    /// The class properties of the inputs that are in the `inputs` of the decorator.
    pub input_fields_from_metadata_array: Box<[Name]>,
    /// The class properties of the queries.
    pub queries: Box<[Name]>,
    /// What the queries look for, if other files say what that is. Most are classes. The index only
    /// has to know if one is a value that no query can look for.
    pub open_predicates: Local<Box<[Value]>>,
    /// `hostDirectives`: an array of references and objects.
    pub host_directives: Option<Expression>,
    /// The template guards.
    pub ng_template_guards: Box<[TemplateGuard]>,
    /// Whether the class has a static `ngTemplateContextGuard`.
    pub has_ng_template_context_guard: bool,
    /// Whether the class has the member `[ɵNgFieldDirective]`.
    pub has_ng_field_directive: bool,
    /// `providers`.
    pub providers: Option<Expression>,
    /// What is bound to the host. Only its own check file has it.
    pub host: Local<Option<Box<HostBindings>>>,
    /// The styles of a component, those of `styles` first.
    pub styles: Local<Box<[StyleSource]>>,
    /// The `<ng-content>`s of the template. `None` for a directive of a source file, and if a
    /// declaration file does not say. If it does, it says it for a directive too.
    pub ng_content_selectors: Option<NgContentSelectors>,
    /// What only a component has.
    pub component: Option<Box<ComponentRecord>>,
    /// The decorator.
    pub decorator: Option<Place>,
}

/// The metadata that a directive has together with that of its base classes; see
/// [`crate::inheritance`].
#[derive(Clone, Debug, Default, PartialEq)]
pub struct InheritedMembers {
    /// The inputs. A property has one.
    pub inputs: Box<[InputRecord]>,
    /// The outputs. A property has one.
    pub outputs: Box<[OutputRecord]>,
    /// Whether it injects a `TemplateRef`.
    pub is_structural: bool,
    /// The inputs with an `ngAcceptInputType_*` member or a transform.
    pub coerced_input_fields: Box<[Name]>,
    /// The inputs that are private, protected or readonly.
    pub restricted_input_fields: Box<[Name]>,
    /// The inputs whose name is written as a string.
    pub string_literal_input_fields: Box<[Name]>,
    /// The inputs that the class has no member for.
    pub undeclared_input_fields: Box<[Name]>,
    /// The names of the public methods.
    pub public_methods: Box<[Name]>,
}

/// An input (`InputMapping`).
#[derive(Clone, Debug, PartialEq)]
pub struct InputRecord {
    /// The property of the class.
    pub class_property_name: Name,
    /// The name in templates.
    pub binding_property_name: Name,
    /// Whether it is required.
    pub required: bool,
    /// Whether it is a signal.
    pub is_signal: bool,
    /// The `transform`, if it decides the type of what can be bound. That of a signal does not.
    pub transform: Option<Box<InputTransform>>,
}

/// The type that the `transform` of an input takes (`DecoratorInputTransform`).
#[derive(Clone, Debug, PartialEq)]
pub enum InputTransform {
    /// The type `unknown`, which is not written anywhere.
    Unknown,
    /// A type of this file.
    Type(TypeText),
    /// That of a function of another file.
    Function(TransformFunction),
}

/// A function of another file that is the `transform` of an input.
#[derive(Clone, Debug, PartialEq)]
pub struct TransformFunction {
    /// The function. What it takes is the [`FunctionRecord::transform`] there.
    ///
    /// [`FunctionRecord::transform`]: super::FunctionRecord::transform
    pub symbol: SymbolRef,
    /// See [`Referenced::named_by`](super::Referenced::named_by).
    pub named_by: Option<Name>,
    /// Where it is named.
    pub place: Place,
    /// What an error is at if this has a value that is no function: the argument of the `@Input`,
    /// or the `inputs` of the class.
    pub container: Place,
    /// Which one of the `inputs` of the class it is of, if it is one of them.
    pub position: Option<u32>,
}

/// An output.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct OutputRecord {
    /// The property of the class.
    pub class_property_name: Name,
    /// The name in templates.
    pub binding_property_name: Name,
}

/// A static `ngTemplateGuard_*` member (`TemplateGuardMeta`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TemplateGuard {
    /// The input it is for.
    pub input_name: Name,
    /// How it narrows.
    pub kind: GuardKind,
}

/// The type of a [`TemplateGuard`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum GuardKind {
    /// By a call of the guard.
    Invocation,
    /// By the expression that is bound itself.
    Binding,
}

/// A declaration that imports something for `deferredImports` and that other code needs too.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct KeptImport {
    /// The declaration.
    pub place: Place,
    /// The names in the `imports` of earlier components of the file that are all there is of such
    /// code. It can go if the templates of these need the classes only in `@defer` blocks. Empty if
    /// there is more.
    pub entries: Box<[Place]>,
}

/// What only a component has.
#[derive(Clone, Debug, PartialEq)]
pub struct ComponentRecord {
    /// The template; `None` in a declaration file, or if there is none.
    pub template: Local<Option<TemplateSource>>,
    /// `imports`.
    pub imports: Option<Expression>,
    /// `deferredImports`.
    pub deferred_imports: Option<DeferredImports>,
    /// The declarations that import something for `deferredImports` and that other code needs too.
    pub kept_deferred_imports: Local<Box<[KeptImport]>>,
    /// The components of another framework in `imports`.
    pub foreign_imports: Option<Box<[Name]>>,
    /// `encapsulation` or `changeDetection`, the first that has a value of `@angular/core`. It is an
    /// error if that is not there.
    pub core_enum: Local<Option<(&'static str, Place)>>,
    /// `viewProviders`.
    pub view_providers: Option<Expression>,
    /// `schemas`, unless it is a component of a declaration file.
    pub schemas: Option<Box<[SchemaMetadata]>>,
    /// The names of the triggers in `animations`.
    pub animation_trigger_names: Option<AnimationTriggerNames>,
    /// Whether the template preserves whitespaces.
    pub preserve_whitespaces: bool,
    /// `interpolation`, in a version that has it.
    pub interpolation: Local<Option<Box<Interpolation>>>,
    /// Whether the template names directives by their class, and not by selector.
    pub is_selectorless: bool,
    /// The names of the file that a selectorless template uses.
    pub local_referenced_symbols: Option<Box<[Name]>>,
}

/// What starts and ends an interpolation in a template, if not `{{` and `}}`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Interpolation {
    /// The start marker.
    pub start: Name,
    /// The end marker.
    pub end: Name,
}

impl Interpolation {
    /// The markers for the template parser.
    pub fn markers<'a>(&self, allocator: &'a Allocator) -> InterpolationMarkers<'a> {
        InterpolationMarkers {
            start: allocator.alloc_str(&self.start),
            end: allocator.alloc_str(&self.end),
        }
    }
}

/// The `<ng-content>`s of a component.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum NgContentSelectors {
    /// The `select` of each `<ng-content>` of an inline template, or as a declaration file has
    /// them; `*` for one without.
    Known(Box<[Name]>),
    /// Those of the file that the template is in
    /// ([`TemplateRecord`](super::TemplateRecord)).
    InTemplateFile,
}

/// Where the template of a component is (`TemplateSourceMapping`).
#[derive(Clone, Debug)]
pub enum TemplateSource {
    /// The content of a string literal or template literal, without the quotes (`direct`).
    Inline {
        /// The bytes in the file. The text has the escapes of the literal.
        text: Span,
        /// Where it starts, in UTF-16 units.
        start: u32,
    },
    /// The value of another expression (`indirect`). Positions in it are none of the file.
    Indirect {
        /// The value.
        text: Box<str>,
        /// The expression.
        place: Place,
    },
    /// A file (`external`).
    External {
        /// `templateUrl`.
        url: Name,
        /// The expression.
        place: Place,
    },
}

/// Where a style of a component is. Type checking does not need it: it is there for who watches the
/// files, or checks that they exist.
#[derive(Clone, Debug)]
pub enum StyleSource {
    /// The content of a string literal or template literal, without the quotes.
    Inline {
        /// The bytes in the file. The text has the escapes of the literal.
        text: Span,
        /// Where it starts, in UTF-16 units.
        start: u32,
    },
    /// The value of another expression.
    Indirect {
        /// The value.
        text: Box<str>,
        /// The expression.
        place: Place,
    },
    /// A file.
    External {
        /// The entry of `styleUrls`, or the `styleUrl`.
        url: Name,
        /// The expression.
        place: Place,
    },
    /// A file that a `<link>` in the inline template names.
    Linked {
        /// Its `href`.
        url: Name,
        /// The template.
        place: Place,
    },
}

/// `deferredImports`. An array before Angular 22.3, and an object of arrays, one for each
/// `@defer` block, from there on.
#[derive(Clone, Debug, PartialEq)]
pub enum DeferredImports {
    /// The array, or an object with something of another file in it.
    List {
        /// What it is.
        list: Expression,
        /// The places of the blocks that are written in it, by their names.
        blocks: Local<Box<[(Name, Place)]>>,
    },
    /// An object.
    ByBlock {
        /// The names of the blocks, with the array of each.
        blocks: Box<[(Name, Expression)]>,
        /// The whole object.
        place: Place,
    },
}

impl DeferredImports {
    /// Where the expression is.
    pub fn place(&self) -> Place {
        match self {
            Self::List { list, .. } => list.place,
            Self::ByBlock { place, .. } => *place,
        }
    }
}

/// The names of animation triggers (`LegacyAnimationTriggerNames`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct AnimationTriggerNames {
    /// Whether some names could not be evaluated.
    pub includes_dynamic_animations: bool,
    /// The names that could.
    pub static_trigger_names: Box<[Name]>,
}

/// What is bound to the host of a directive: the arguments of `create_host_element` in
/// `oxc_angular_tcb`, which has the types of the same names with borrowed texts.
#[derive(Clone, Debug, Default)]
pub struct HostBindings {
    /// The properties of `host` in the decorator.
    pub literal: Box<[HostLiteralBinding]>,
    /// The members with `@HostBinding`.
    pub bindings: Box<[HostBindingMember]>,
    /// The members with `@HostListener`.
    pub listeners: Box<[HostListenerMember]>,
}

/// A node of a host binding, with its bytes in the file.
#[derive(Clone, Debug)]
pub struct HostNode {
    /// What it is.
    pub kind: HostNodeKind,
    /// Where it is.
    pub span: Span,
}

/// The kind of a [`HostNode`].
#[derive(Clone, Debug)]
pub enum HostNodeKind {
    /// A string: its value, with the escapes read. Its source is the slice of the file.
    String(Name),
    /// An identifier.
    Identifier(Name),
    /// Anything else, which is not checked.
    Other,
}

/// A property of `host`.
#[derive(Clone, Debug)]
pub struct HostLiteralBinding {
    /// The key.
    pub key: HostNode,
    /// The value.
    pub value: HostNode,
    /// The property.
    pub span: Span,
}

/// A member with a `@HostBinding`.
#[derive(Clone, Debug)]
pub struct HostBindingMember {
    /// The name of the member.
    pub member_name: HostNode,
    /// The member.
    pub member_span: Span,
    /// The arguments of the decorator.
    pub arguments: Box<[HostNode]>,
    /// The decorator.
    pub decorator_span: Span,
}

/// A member with a `@HostListener`.
#[derive(Clone, Debug)]
pub struct HostListenerMember {
    /// The first argument of the decorator.
    pub event_name: Option<HostNode>,
    /// The name of the member.
    pub member_name: HostNode,
    /// The member.
    pub member_span: Span,
    /// The elements of the second argument of the decorator.
    pub arguments: Box<[HostNode]>,
    /// The decorator.
    pub decorator_span: Span,
}
