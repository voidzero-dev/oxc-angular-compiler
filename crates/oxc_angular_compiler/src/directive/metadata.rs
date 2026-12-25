//! Directive metadata structures.
//!
//! Ported from Angular's `render3/view/api.ts`.

use std::collections::hash_map::Entry;

use oxc_allocator::{Allocator, Vec};
use oxc_ast::ast::Class;
use oxc_span::Span;
use oxc_str::Ident;
use rustc_hash::FxHashMap;

use crate::factory::R3DependencyMetadata;
use crate::output::ast::{
    LiteralExpr, LiteralMapEntry, LiteralMapExpr, LiteralValue, OutputAstBuilder, OutputExpression,
};

/// Metadata for an individual input on a directive.
///
/// Corresponds to Angular's `R3InputMetadata` interface.
#[derive(Debug)]
pub struct R3InputMetadata<'a> {
    /// The property name on the class.
    pub class_property_name: Ident<'a>,

    /// The binding property name (can differ from class property name).
    pub binding_property_name: Ident<'a>,

    /// Whether this input is required.
    pub required: bool,

    /// Whether this is a signal-based input.
    pub is_signal: bool,

    /// Transform function for the input.
    /// Null if there is no transform, or if this is a signal input.
    pub transform_function: Option<OutputExpression<'a>>,
}

impl<'a> R3InputMetadata<'a> {
    /// Create a simple input with matching class and binding names.
    pub fn simple(name: Ident<'a>) -> Self {
        Self {
            class_property_name: name.clone(),
            binding_property_name: name,
            required: false,
            is_signal: false,
            transform_function: None,
        }
    }

    /// Create a required input.
    pub fn required(name: Ident<'a>) -> Self {
        Self {
            class_property_name: name.clone(),
            binding_property_name: name,
            required: true,
            is_signal: false,
            transform_function: None,
        }
    }

    /// Create a signal-based input.
    pub fn signal(name: Ident<'a>) -> Self {
        Self {
            class_property_name: name.clone(),
            binding_property_name: name,
            required: false,
            is_signal: true,
            transform_function: None,
        }
    }
}

/// Metadata for a query (view or content).
///
/// Corresponds to Angular's `R3QueryMetadata` interface.
#[derive(Debug)]
pub struct R3QueryMetadata<'a> {
    /// Name of the property on the class to update with query results.
    pub property_name: Ident<'a>,

    /// Whether to read only the first matching result.
    pub first: bool,

    /// The query predicate (type expression or string selectors).
    pub predicate: QueryPredicate<'a>,

    /// Whether to include only direct children or all descendants.
    pub descendants: bool,

    /// If the QueryList should fire change event only if actual change occurred.
    pub emit_distinct_changes_only: bool,

    /// An expression representing a type to read from each matched node.
    pub read: Option<OutputExpression<'a>>,

    /// Whether this query should collect only static results.
    pub is_static: bool,

    /// Whether the query is signal-based.
    pub is_signal: bool,

    /// Whether a `Type` predicate was written `forwardRef(() => X)` in the
    /// source and unwrapped during extraction. The partial emitter re-wraps
    /// it (`convertFromMaybeForwardRefExpression` in render3/util.ts); the
    /// full emitter leaves it bare because query calls run after class
    /// initialization.
    pub is_forward_ref: bool,
}

/// Query predicate type.
#[derive(Debug)]
pub enum QueryPredicate<'a> {
    /// Type or InjectionToken expression.
    Type(OutputExpression<'a>),

    /// String selectors.
    Selectors(Vec<'a, Ident<'a>>),
}

impl<'a> R3QueryMetadata<'a> {
    /// Create a new query metadata with defaults.
    pub fn new(allocator: &'a Allocator, property_name: Ident<'a>) -> Self {
        Self {
            property_name,
            first: false,
            predicate: QueryPredicate::Selectors(Vec::new_in(&allocator)),
            descendants: true,
            emit_distinct_changes_only: true,
            read: None,
            is_static: false,
            is_signal: false,
            is_forward_ref: false,
        }
    }
}

/// Host metadata for bindings and listeners.
///
/// Corresponds to Angular's `R3HostMetadata` interface.
#[derive(Debug)]
pub struct R3HostMetadata<'a> {
    /// A mapping of attribute binding keys to expressions.
    pub attributes: Vec<'a, (Ident<'a>, OutputExpression<'a>)>,

    /// A mapping of event binding keys to unparsed expressions.
    pub listeners: Vec<'a, (Ident<'a>, Ident<'a>)>,

    /// A mapping of property binding keys to unparsed expressions.
    pub properties: Vec<'a, (Ident<'a>, Ident<'a>)>,

    /// Special style attribute value.
    pub style_attr: Option<Ident<'a>>,

    /// Special class attribute value.
    pub class_attr: Option<Ident<'a>>,
}

impl<'a> R3HostMetadata<'a> {
    /// Create a new empty host metadata.
    pub fn new(allocator: &'a Allocator) -> Self {
        Self {
            attributes: Vec::new_in(&allocator),
            listeners: Vec::new_in(&allocator),
            properties: Vec::new_in(&allocator),
            style_attr: None,
            class_attr: None,
        }
    }

    /// Check if there are any host bindings.
    pub fn has_bindings(&self) -> bool {
        !self.attributes.is_empty()
            || !self.listeners.is_empty()
            || !self.properties.is_empty()
            || self.style_attr.is_some()
            || self.class_attr.is_some()
    }
}

// =============================================================================
// Host binding merge (shared by @Directive and @Component)
// =============================================================================

/// The `@HostBinding` and `@HostListener` members of a class, keyed like `host:`
/// entries: `[hostPropertyName]` → `this.member` (or `this['member']`), and
/// `(eventName)` → `member(args)`.
pub struct MemberHostBindings<'a> {
    /// `[hostPropertyName]` → `this.member` / `this['member']`, for each
    /// `@HostBinding`.
    pub properties: std::vec::Vec<(Ident<'a>, Ident<'a>)>,
    /// `(eventName)` → `member(args)`, for each `@HostListener`.
    pub listeners: std::vec::Vec<(Ident<'a>, Ident<'a>)>,
}

impl<'a> MemberHostBindings<'a> {
    /// Reads the `@HostBinding` / `@HostListener` members of `class`, in
    /// member order (the order ngtsc's `filterToMembersWithDecorator` visits).
    pub fn of(
        allocator: &'a Allocator,
        class: &'a Class<'a>,
        consts: Option<&super::StringConsts<'a>>,
    ) -> Self {
        let wrap = |open: char, name: &str, close: char| {
            Ident::from(allocator.alloc_str(&format!("{open}{name}{close}")))
        };
        let properties =
            super::property_decorators::extract_host_bindings_in(allocator, class, consts)
                .into_iter()
                .map(|(host_prop, class_prop)| {
                    // ngtsc reads the member through `this`, so a member named
                    // `true` or `my-prop` is not parsed as a literal or a minus:
                    // `getSafePropertyAccessString('this', member.name)`
                    // (compiler-cli/src/ngtsc/annotations/directive/src/shared.ts).
                    let value = safe_property_access("this", class_prop.as_str());
                    (wrap('[', host_prop.as_str(), ']'), Ident::from(allocator.alloc_str(&value)))
                })
                .collect();
        // Listener values are not wrapped in `this`, like ngtsc:
        // `bindings.listeners[eventName] = `${member.name}(${args.join(',')})``
        let listeners =
            super::property_decorators::extract_host_listeners_in(allocator, class, consts)
                .into_iter()
                .map(|(event_name, method_name, args)| {
                    let args = args.iter().map(Ident::as_str).collect::<std::vec::Vec<_>>();
                    let handler = format!("{}({})", method_name.as_str(), args.join(","));
                    (
                        wrap('(', event_name.as_str(), ')'),
                        Ident::from(allocator.alloc_str(&handler)),
                    )
                })
                .collect();
        Self { properties, listeners }
    }

    /// Whether the class has no `@HostBinding` / `@HostListener` member.
    pub fn is_empty(&self) -> bool {
        self.properties.is_empty() && self.listeners.is_empty()
    }
}

/// Angular's `getSafePropertyAccessString(accessor, name)`
/// (compiler/src/render3/util.ts): `accessor.name` when `name` matches
/// `/^[$A-Z_][0-9A-Z_$]*$/i` (ASCII only), else `accessor['name']` with only
/// `'`, `\`, LF and CR escaped (`escapeIdentifier(name, false)` in
/// compiler/src/output/abstract_emitter.ts).
fn safe_property_access(accessor: &str, name: &str) -> String {
    let legal =
        name.bytes().next().is_some_and(|b| b.is_ascii_alphabetic() || b == b'_' || b == b'$')
            && name.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'$');
    if legal {
        return format!("{accessor}.{name}");
    }
    let mut out = format!("{accessor}['");
    for c in name.chars() {
        match c {
            '\'' => out.push_str("\\'"),
            '\\' => out.push_str("\\\\"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            c => out.push(c),
        }
    }
    out.push_str("']");
    out
}

/// Merges the `@HostBinding` / `@HostListener` members into the bindings read
/// from `host:`, the way ngtsc's `extractHostBindings` does, and puts every
/// kind in the order ngtsc emits it.
///
/// ngtsc keeps each kind in a plain object (`parseHostBindings`) and assigns
/// each member into it (`bindings.properties[name] = ...`), so:
/// - a member replaces the `host:` entry (or the earlier member) with the same
///   key, where that entry was, and each key is bound once;
/// - the entries are in the order they were first written, except that keys
///   that are array indices (`'2'`, `'[10]'`) come first, in ascending order,
///   like the keys of any JS object;
/// - a listener or property named exactly `__proto__` is dropped:
///   `listeners['__proto__'] = '…'` runs the prototype setter, which ignores
///   a string, so ngtsc never compiles that binding.
///
/// Used by both the directive and the component metadata, so `host:` and the
/// member decorators combine the same way for both.
pub fn merge_host_bindings<'a, V>(
    properties: &mut Vec<'a, (Ident<'a>, Ident<'a>)>,
    listeners: &mut Vec<'a, (Ident<'a>, Ident<'a>)>,
    attributes: &mut Vec<'a, (Ident<'a>, V)>,
    members: MemberHostBindings<'a>,
) {
    assign_all(properties, members.properties, |(key, _)| *key);
    assign_all(listeners, members.listeners, |(key, _)| *key);
    // ngtsc's `parseHostBindings` (compiler/src/render3/view/compiler.ts) and
    // `extractHostBindings` assign into a plain `{}`, so a `__proto__` key is lost.
    properties.retain(|(key, _)| strip_host_key(key.as_str(), '[', ']') != "__proto__");
    listeners.retain(|(key, _)| strip_host_key(key.as_str(), '(', ')') != "__proto__");
    sort_like_object_keys(properties, |key| strip_host_key(key, '[', ']'));
    sort_like_object_keys(listeners, |key| strip_host_key(key, '(', ')'));
    sort_like_object_keys(attributes, |key| key);
}

/// Assigns `values` to `entries` like to the keys of a JavaScript object: a key
/// that is there keeps its position and takes the new value.
pub(super) fn assign_all<'a, T>(
    entries: &mut Vec<'a, T>,
    values: impl IntoIterator<Item = T>,
    key: impl Fn(&T) -> Ident<'a>,
) {
    let mut values = values.into_iter().peekable();
    if values.peek().is_none() {
        return;
    }
    let mut indices: FxHashMap<Ident<'a>, usize> =
        entries.iter().enumerate().map(|(index, entry)| (key(entry), index)).collect();
    for value in values {
        match indices.entry(key(&value)) {
            Entry::Occupied(index) => entries[*index.get()] = value,
            Entry::Vacant(index) => {
                index.insert(entries.len());
                entries.push(value);
            }
        }
    }
}

/// Whether a host attribute, property or listener is `animate.leave`, as
/// ngtsc's `hasAnimationHostBinding` checks for `ɵɵAnimationsFeature()` (see
/// [`crate::AngularVersion::needs_animations_feature`]). The keys may keep
/// their `[…]` / `(…)` brackets.
pub fn has_animate_leave_host_binding<'k>(
    attributes: impl IntoIterator<Item = &'k str>,
    properties: impl IntoIterator<Item = &'k str>,
    listeners: impl IntoIterator<Item = &'k str>,
) -> bool {
    const ANIMATE_LEAVE: &str = "animate.leave";
    attributes.into_iter().any(|key| key == ANIMATE_LEAVE)
        || properties.into_iter().any(|key| strip_host_key(key, '[', ']') == ANIMATE_LEAVE)
        || listeners.into_iter().any(|key| strip_host_key(key, '(', ')') == ANIMATE_LEAVE)
}

/// Whether an element of the template has an `animate.leave` attribute, input
/// or output, as Angular's `analyzeTemplateForAnimations` checks for
/// `ɵɵAnimationsFeature()` (v20.2.0 to v20.3.0). Like Angular it looks at
/// elements only, in every view (control flow blocks, `@defer`,
/// `<ng-template>` children), and not at an `<ng-template>`'s own attributes.
///
/// The input names follow Angular's, which differ from Oxc's in two cases. A
/// `[class.x]` input is skipped: Angular names it by the part after `class.`
/// up to the next dot, so it is never `animate.leave`, while Oxc keeps the rest
/// of the name. A legacy `[@x]` input is named without its `@`, as in Angular.
pub fn template_uses_animate_leave(nodes: &[crate::ast::r3::R3Node<'_>]) -> bool {
    use crate::ast::expression::BindingType;
    use crate::ast::r3::{R3Element, R3Visitor, visit_all};

    const ANIMATE_LEAVE: &str = "animate.leave";

    struct Finder {
        found: bool,
    }

    impl<'a> R3Visitor<'a> for Finder {
        fn visit_element(&mut self, element: &R3Element<'a>) {
            if element.attributes.iter().any(|attr| attr.name == ANIMATE_LEAVE)
                || element.inputs.iter().any(|input| {
                    let name = input.name.as_str();
                    match input.binding_type {
                        BindingType::Class => false,
                        BindingType::LegacyAnimation => {
                            name.strip_prefix('@').unwrap_or(name) == ANIMATE_LEAVE
                        }
                        _ => name == ANIMATE_LEAVE,
                    }
                })
                || element.outputs.iter().any(|output| output.name == ANIMATE_LEAVE)
            {
                self.found = true;
                return;
            }
            self.visit_element_children(element);
        }
    }

    let mut finder = Finder { found: false };
    visit_all(&mut finder, nodes);
    finder.found
}

/// Whether ngtsc's `analyzeTemplateForAnimations` finds an `animate.enter` or
/// `animate.leave` attribute or binding on an element. It looks at the name of
/// a binding only, so `[class.animate.enter]` counts too.
pub fn template_uses_animations(nodes: &[crate::ast::r3::R3Node<'_>]) -> bool {
    use crate::ast::r3::{R3Element, R3Visitor, visit_all};

    struct Finder {
        found: bool,
    }

    impl<'a> R3Visitor<'a> for Finder {
        fn visit_element(&mut self, element: &R3Element<'a>) {
            let is_animation = |name: &str| {
                matches!(name.strip_prefix('@').unwrap_or(name), "animate.enter" | "animate.leave")
            };
            self.found |= element.attributes.iter().any(|attr| is_animation(&attr.name))
                || element.inputs.iter().any(|input| is_animation(&input.name));
            if !self.found {
                self.visit_element_children(element);
            }
        }
    }

    let mut finder = Finder { found: false };
    visit_all(&mut finder, nodes);
    finder.found
}

/// `key` without the brackets of a `[property]` / `(event)` host key: the key
/// ngtsc's `parseHostBindings` stores the binding under.
pub fn strip_host_key(key: &str, open: char, close: char) -> &str {
    key.strip_prefix(open).and_then(|k| k.strip_suffix(close)).unwrap_or(key)
}

/// Puts `entries` in the order a JS object enumerates the same keys (written
/// once each): array-index keys first in ascending order, then the rest in
/// insertion order (ECMAScript's `OrdinaryOwnPropertyKeys`).
pub(super) fn sort_like_object_keys<'a, V>(
    entries: &mut Vec<'a, (Ident<'a>, V)>,
    object_key: impl Fn(&str) -> &str,
) {
    // A stable sort, so the other keys keep their order.
    if entries.iter().any(|(key, _)| array_index(object_key(key.as_str())).is_some()) {
        entries.sort_by_key(|(key, _)| {
            array_index(object_key(key.as_str())).map_or((1, 0), |index| (0, index))
        });
    }
}

/// The value of `key` when it's an array index: the canonical decimal form of
/// an integer below 2³² − 1.
fn array_index(key: &str) -> Option<u32> {
    if key.is_empty() || key.len() > 10 || !key.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    if key.len() > 1 && key.starts_with('0') {
        return None;
    }
    key.parse::<u32>().ok().filter(|&n| n != u32::MAX)
}

/// The expression by which a file refers to a class of another file: `X`, the
/// local name of an import or a variable that holds the class, or `ns.X` read
/// off `import * as ns`.
///
/// Reference: `Reference.getExpressionIn` in compiler-cli
#[derive(Debug, Clone, Copy)]
pub struct NameInFile<'a> {
    /// The `ns` of `ns.X`.
    pub namespace: Option<Ident<'a>>,
    /// The `X`.
    pub name: Ident<'a>,
}

impl<'a> NameInFile<'a> {
    /// The expression itself: `X` or `ns.X`.
    pub fn to_expression(self, allocator: &'a Allocator) -> OutputExpression<'a> {
        match self.namespace {
            Some(namespace) => OutputAstBuilder::export_read(
                allocator,
                OutputAstBuilder::variable(allocator, namespace),
                self.name,
            ),
            None => OutputAstBuilder::variable(allocator, self.name),
        }
    }
}

/// Host directive metadata.
///
/// Corresponds to Angular's `R3HostDirectiveMetadata` interface.
#[derive(Debug)]
pub struct R3HostDirectiveMetadata<'a> {
    /// An expression representing the host directive class.
    pub directive: OutputExpression<'a>,

    /// What the file refers to the class by, for the compiled output: it is
    /// used instead of `directive`, which the `.d.ts` is written with.
    pub name_in_file: Option<NameInFile<'a>>,

    /// Whether the expression is a forward reference.
    pub is_forward_reference: bool,

    /// Whether `inputs` or `outputs` was written, even as an empty array.
    /// ngtsc keeps those as non-null mappings, so the entry is passed to
    /// `ɵɵHostDirectivesFeature` as `{ directive }` instead of the bare class.
    pub has_mapping_keys: bool,

    /// Inputs from the host directive that will be exposed on the host.
    /// Key: public name, Value: internal name
    pub inputs: Vec<'a, (Ident<'a>, Ident<'a>)>,

    /// Outputs from the host directive that will be exposed on the host.
    /// Key: public name, Value: internal name
    pub outputs: Vec<'a, (Ident<'a>, Ident<'a>)>,
}

/// Metadata needed to compile a directive.
///
/// Corresponds to Angular's `R3DirectiveMetadata` interface.
#[derive(Debug)]
pub struct R3DirectiveMetadata<'a> {
    /// Name of the directive type.
    pub name: Ident<'a>,

    /// An expression representing a reference to the directive itself.
    pub r#type: OutputExpression<'a>,

    /// Where the class has its name, as a [`crate::output::source_map::file_span`].
    pub type_span: Span,

    /// Number of generic type parameters of the type itself.
    pub type_argument_count: u32,

    /// Dependencies of the directive's constructor.
    pub deps: Option<Vec<'a, R3DependencyMetadata<'a>>>,

    /// Unparsed selector of the directive, or None if there was no selector.
    pub selector: Option<Ident<'a>>,

    /// Content queries made by the directive.
    pub queries: Vec<'a, R3QueryMetadata<'a>>,

    /// View queries made by the directive.
    pub view_queries: Vec<'a, R3QueryMetadata<'a>>,

    /// Host metadata (bindings, listeners, attributes).
    pub host: R3HostMetadata<'a>,

    /// Whether the directive uses NgOnChanges.
    pub uses_on_changes: bool,

    /// The control directive definition of a `ɵngControlCreate` method.
    pub control_create: Option<ControlCreate<'a>>,

    /// Inputs of the directive.
    pub inputs: Vec<'a, R3InputMetadata<'a>>,

    /// Outputs of the directive (class property name -> binding property name).
    pub outputs: Vec<'a, (Ident<'a>, Ident<'a>)>,

    /// Whether or not the directive inherits from another class.
    pub uses_inheritance: bool,

    /// Export names for template references.
    pub export_as: Vec<'a, Ident<'a>>,

    /// The list of providers defined in the directive.
    pub providers: Option<OutputExpression<'a>>,

    /// Whether this is a standalone directive.
    pub is_standalone: bool,

    /// Whether this is a signal-based directive.
    pub is_signal: bool,

    /// Additional directives applied to the directive host.
    pub host_directives: Vec<'a, R3HostDirectiveMetadata<'a>>,
}

/// The private control directive contract of a directive with a
/// `ɵngControlCreate` method (`extractControlDirectiveDefinition` in ngtsc).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ControlCreate<'a> {
    /// The input the directive passes through to the control: `X` for a
    /// `ControlDirectiveHost<'X'>` parameter.
    pub pass_through_input: Option<Ident<'a>>,
}

impl<'a> ControlCreate<'a> {
    /// `'X'`, or `null`.
    pub(crate) fn pass_through_literal(&self, allocator: &'a Allocator) -> OutputExpression<'a> {
        let value = self.pass_through_input.map_or(LiteralValue::Null, LiteralValue::String);
        OutputExpression::Literal(oxc_allocator::Box::new_in(
            LiteralExpr { value, source_span: None },
            &allocator,
        ))
    }

    /// The `controlCreate` of a partial declaration.
    pub(crate) fn partial_entry(&self, allocator: &'a Allocator) -> LiteralMapEntry<'a> {
        let mut entries = Vec::new_in(&allocator);
        let value = self.pass_through_literal(allocator);
        entries.push(LiteralMapEntry::new(Ident::from("passThroughInput"), value, false));
        LiteralMapEntry::new(
            Ident::from("controlCreate"),
            OutputExpression::LiteralMap(oxc_allocator::Box::new_in(
                LiteralMapExpr { entries, source_span: None },
                &allocator,
            )),
            false,
        )
    }
}

impl<'a> R3DirectiveMetadata<'a> {
    /// Check if this directive has any features that need to be emitted.
    pub fn has_features(&self) -> bool {
        self.providers.is_some()
            || !self.host_directives.is_empty()
            || self.uses_inheritance
            || self.uses_on_changes
            || self.control_create.is_some()
    }
}

/// Builder for R3DirectiveMetadata.
pub struct R3DirectiveMetadataBuilder<'a> {
    name: Option<Ident<'a>>,
    r#type: Option<OutputExpression<'a>>,
    type_span: Span,
    type_argument_count: u32,
    deps: Option<Vec<'a, R3DependencyMetadata<'a>>>,
    selector: Option<Ident<'a>>,
    queries: Vec<'a, R3QueryMetadata<'a>>,
    view_queries: Vec<'a, R3QueryMetadata<'a>>,
    host: R3HostMetadata<'a>,
    uses_on_changes: bool,
    control_create: Option<ControlCreate<'a>>,
    inputs: Vec<'a, R3InputMetadata<'a>>,
    outputs: Vec<'a, (Ident<'a>, Ident<'a>)>,
    uses_inheritance: bool,
    export_as: Vec<'a, Ident<'a>>,
    providers: Option<OutputExpression<'a>>,
    is_standalone: bool,
    is_signal: bool,
    host_directives: Vec<'a, R3HostDirectiveMetadata<'a>>,
}

impl<'a> R3DirectiveMetadataBuilder<'a> {
    /// Create a new builder.
    pub fn new(allocator: &'a Allocator) -> Self {
        Self {
            name: None,
            r#type: None,
            type_span: Span::empty(0),
            type_argument_count: 0,
            deps: None,
            selector: None,
            queries: Vec::new_in(&allocator),
            view_queries: Vec::new_in(&allocator),
            host: R3HostMetadata::new(allocator),
            uses_on_changes: false,
            control_create: None,
            inputs: Vec::new_in(&allocator),
            outputs: Vec::new_in(&allocator),
            uses_inheritance: false,
            export_as: Vec::new_in(&allocator),
            providers: None,
            is_standalone: true, // Default to standalone in modern Angular
            is_signal: false,
            host_directives: Vec::new_in(&allocator),
        }
    }

    /// Set the directive name.
    pub fn name(mut self, name: Ident<'a>) -> Self {
        self.name = Some(name);
        self
    }

    /// Set the directive type expression.
    pub fn r#type(mut self, type_expr: OutputExpression<'a>) -> Self {
        self.r#type = Some(type_expr);
        self
    }

    /// Set where the class has its name.
    pub fn type_span(mut self, span: Span) -> Self {
        self.type_span = span;
        self
    }

    /// Set the type argument count.
    pub fn type_argument_count(mut self, count: u32) -> Self {
        self.type_argument_count = count;
        self
    }

    /// Set the constructor dependencies.
    pub fn deps(mut self, deps: Vec<'a, R3DependencyMetadata<'a>>) -> Self {
        self.deps = Some(deps);
        self
    }

    /// Set the selector.
    pub fn selector(mut self, selector: Ident<'a>) -> Self {
        self.selector = Some(selector);
        self
    }

    /// Add a content query.
    pub fn add_query(mut self, query: R3QueryMetadata<'a>) -> Self {
        self.queries.push(query);
        self
    }

    /// Add a view query.
    pub fn add_view_query(mut self, query: R3QueryMetadata<'a>) -> Self {
        self.view_queries.push(query);
        self
    }

    /// Set the host metadata.
    pub fn host(mut self, host: R3HostMetadata<'a>) -> Self {
        self.host = host;
        self
    }

    /// Set whether the directive uses ngOnChanges.
    pub fn uses_on_changes(mut self, uses: bool) -> Self {
        self.uses_on_changes = uses;
        self
    }

    /// Set the control directive definition.
    #[must_use]
    pub fn control_create(mut self, control_create: Option<ControlCreate<'a>>) -> Self {
        self.control_create = control_create;
        self
    }

    /// Add an input.
    pub fn add_input(mut self, input: R3InputMetadata<'a>) -> Self {
        self.inputs.push(input);
        self
    }

    /// Add an output.
    pub fn add_output(mut self, class_name: Ident<'a>, binding_name: Ident<'a>) -> Self {
        self.outputs.push((class_name, binding_name));
        self
    }

    /// Set whether the directive uses inheritance.
    pub fn uses_inheritance(mut self, uses: bool) -> Self {
        self.uses_inheritance = uses;
        self
    }

    /// Add an export name.
    pub fn add_export_as(mut self, export_name: Ident<'a>) -> Self {
        self.export_as.push(export_name);
        self
    }

    /// Set the providers expression.
    pub fn providers(mut self, providers: OutputExpression<'a>) -> Self {
        self.providers = Some(providers);
        self
    }

    /// Set whether the directive is standalone.
    pub fn is_standalone(mut self, standalone: bool) -> Self {
        self.is_standalone = standalone;
        self
    }

    /// Set whether the directive is signal-based.
    pub fn is_signal(mut self, signal: bool) -> Self {
        self.is_signal = signal;
        self
    }

    /// Add a host directive.
    pub fn add_host_directive(mut self, host_directive: R3HostDirectiveMetadata<'a>) -> Self {
        self.host_directives.push(host_directive);
        self
    }

    /// Extract directive metadata from class property and method decorators.
    ///
    /// This includes @Input, @Output, @ViewChild, @ViewChildren, @ContentChild,
    /// @ContentChildren, @HostBinding, and @HostListener decorators.
    ///
    /// # Arguments
    /// * `allocator` - The allocator for creating new nodes
    /// * `class` - The class AST node to extract metadata from
    ///
    /// # Returns
    /// The builder with all extracted metadata added.
    pub fn extract_from_class(
        self,
        allocator: &'a Allocator,
        class: &'a Class<'a>,
        source_text: Option<&'a str>,
    ) -> Self {
        self.extract_from_class_in(allocator, class, source_text, None)
    }

    /// [`Self::extract_from_class`], resolving query predicates that reference
    /// same-file consts (`@ViewChild(SELECTOR)`) the way ngtsc does.
    pub(crate) fn extract_from_class_in(
        mut self,
        allocator: &'a Allocator,
        class: &'a Class<'a>,
        source_text: Option<&'a str>,
        consts: Option<&super::StringConsts<'a>>,
    ) -> Self {
        // Extract inputs from @Input decorators
        let inputs = super::property_decorators::extract_input_metadata_in(
            allocator,
            class,
            source_text,
            consts,
        );
        for input in inputs {
            self = self.add_input(input);
        }

        // Extract outputs from @Output decorators
        let outputs =
            super::property_decorators::extract_output_metadata_in(allocator, class, consts);
        for (class_name, binding_name) in outputs {
            self = self.add_output(class_name, binding_name);
        }

        // Extract view queries from @ViewChild/@ViewChildren
        let view_queries = super::property_decorators::extract_view_queries_in(
            allocator,
            class,
            source_text,
            consts,
        );
        for query in view_queries {
            self = self.add_view_query(query);
        }

        // Extract content queries from @ContentChild/@ContentChildren
        let content_queries = super::property_decorators::extract_content_queries_in(
            allocator,
            class,
            source_text,
            consts,
        );
        for query in content_queries {
            self = self.add_query(query);
        }

        // Merge @HostBinding / @HostListener into the `host:` bindings (set
        // with `Self::host` beforehand, if any), as ngtsc does.
        let members = MemberHostBindings::of(allocator, class, consts);
        let host = &mut self.host;
        merge_host_bindings(
            &mut host.properties,
            &mut host.listeners,
            &mut host.attributes,
            members,
        );

        self
    }

    /// Build the metadata.
    ///
    /// Returns None if required fields (name, type) are missing.
    pub fn build(self) -> Option<R3DirectiveMetadata<'a>> {
        let name = self.name?;
        let r#type = self.r#type?;

        Some(R3DirectiveMetadata {
            name,
            r#type,
            type_span: self.type_span,
            type_argument_count: self.type_argument_count,
            deps: self.deps,
            selector: self.selector,
            queries: self.queries,
            view_queries: self.view_queries,
            host: self.host,
            uses_on_changes: self.uses_on_changes,
            control_create: self.control_create,
            inputs: self.inputs,
            outputs: self.outputs,
            uses_inheritance: self.uses_inheritance,
            export_as: self.export_as,
            providers: self.providers,
            is_standalone: self.is_standalone,
            is_signal: self.is_signal,
            host_directives: self.host_directives,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::output::ast::OutputAstBuilder;
    use oxc_ast::ast::{Declaration, ExportDefaultDeclarationKind, Statement};
    use oxc_parser::Parser;
    use oxc_span::SourceType;

    /// Helper function to parse code and extract the first class.
    fn parse_class<'a>(allocator: &'a Allocator, code: &'a str) -> Option<&'a Class<'a>> {
        let source_type = SourceType::tsx();
        let parser_ret = Parser::new(allocator, code, source_type).parse();
        let program = allocator.alloc(parser_ret.program);

        for stmt in &program.body {
            let class = match stmt {
                Statement::ClassDeclaration(class) => Some(class.as_ref()),
                Statement::ExportDefaultDeclaration(export) => match &export.declaration {
                    ExportDefaultDeclarationKind::ClassDeclaration(class) => Some(class.as_ref()),
                    _ => None,
                },
                Statement::ExportDeclaration(export) => match &export.declaration {
                    Declaration::ClassDeclaration(class) => Some(class.as_ref()),
                    _ => None,
                },
                _ => None,
            };

            if class.is_some() {
                return class;
            }
        }

        None
    }

    // =========================================================================
    // R3DirectiveMetadataBuilder Tests
    // =========================================================================

    #[test]
    fn test_builder_basic() {
        let allocator = Allocator::default();
        let builder = R3DirectiveMetadataBuilder::new(&allocator)
            .name(Ident::from("TestDirective"))
            .r#type(OutputAstBuilder::variable(&allocator, Ident::from("TestDirective")))
            .selector(Ident::from("[test]"));

        let metadata = builder.build();
        assert!(metadata.is_some());

        let metadata = metadata.unwrap();
        assert_eq!(metadata.name.as_str(), "TestDirective");
        assert_eq!(metadata.selector.as_ref().map(|s| s.as_str()), Some("[test]"));
        assert!(metadata.is_standalone); // Default is true
    }

    #[test]
    fn test_builder_missing_name_returns_none() {
        let allocator = Allocator::default();
        let builder = R3DirectiveMetadataBuilder::new(&allocator)
            .r#type(OutputAstBuilder::variable(&allocator, Ident::from("TestDirective")));

        let metadata = builder.build();
        assert!(metadata.is_none());
    }

    #[test]
    fn test_builder_missing_type_returns_none() {
        let allocator = Allocator::default();
        let builder =
            R3DirectiveMetadataBuilder::new(&allocator).name(Ident::from("TestDirective"));

        let metadata = builder.build();
        assert!(metadata.is_none());
    }

    // =========================================================================
    // extract_from_class Integration Tests
    // =========================================================================

    #[test]
    fn test_extract_from_class_with_inputs() {
        let allocator = Allocator::default();
        let code = r#"
            class TestDirective {
                @Input() name: string;
                @Input('aliasedValue') value: number;
                @Input({ required: true }) requiredInput: string;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let builder = R3DirectiveMetadataBuilder::new(&allocator)
            .name(Ident::from("TestDirective"))
            .r#type(OutputAstBuilder::variable(&allocator, Ident::from("TestDirective")))
            .extract_from_class(&allocator, class.unwrap(), Some(code));

        let metadata = builder.build();
        assert!(metadata.is_some());

        let metadata = metadata.unwrap();
        assert_eq!(metadata.inputs.len(), 3);

        // Check first input
        assert_eq!(metadata.inputs[0].class_property_name.as_str(), "name");
        assert_eq!(metadata.inputs[0].binding_property_name.as_str(), "name");
        assert!(!metadata.inputs[0].required);

        // Check aliased input
        assert_eq!(metadata.inputs[1].class_property_name.as_str(), "value");
        assert_eq!(metadata.inputs[1].binding_property_name.as_str(), "aliasedValue");

        // Check required input
        assert_eq!(metadata.inputs[2].class_property_name.as_str(), "requiredInput");
        assert!(metadata.inputs[2].required);
    }

    #[test]
    fn test_extract_from_class_with_outputs() {
        let allocator = Allocator::default();
        let code = r#"
            class TestDirective {
                @Output() clicked = new EventEmitter<void>();
                @Output('valueChanged') onChange = new EventEmitter<string>();
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let builder = R3DirectiveMetadataBuilder::new(&allocator)
            .name(Ident::from("TestDirective"))
            .r#type(OutputAstBuilder::variable(&allocator, Ident::from("TestDirective")))
            .extract_from_class(&allocator, class.unwrap(), Some(code));

        let metadata = builder.build();
        assert!(metadata.is_some());

        let metadata = metadata.unwrap();
        assert_eq!(metadata.outputs.len(), 2);

        // Check first output
        assert_eq!(metadata.outputs[0].0.as_str(), "clicked");
        assert_eq!(metadata.outputs[0].1.as_str(), "clicked");

        // Check aliased output
        assert_eq!(metadata.outputs[1].0.as_str(), "onChange");
        assert_eq!(metadata.outputs[1].1.as_str(), "valueChanged");
    }

    #[test]
    fn test_extract_from_class_with_view_queries() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @ViewChild(ChildComponent) child: ChildComponent;
                @ViewChildren(ItemComponent) items: QueryList<ItemComponent>;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let builder = R3DirectiveMetadataBuilder::new(&allocator)
            .name(Ident::from("TestComponent"))
            .r#type(OutputAstBuilder::variable(&allocator, Ident::from("TestComponent")))
            .extract_from_class(&allocator, class.unwrap(), Some(code));

        let metadata = builder.build();
        assert!(metadata.is_some());

        let metadata = metadata.unwrap();
        assert_eq!(metadata.view_queries.len(), 2);

        // ViewChild has first = true
        assert_eq!(metadata.view_queries[0].property_name.as_str(), "child");
        assert!(metadata.view_queries[0].first);

        // ViewChildren has first = false
        assert_eq!(metadata.view_queries[1].property_name.as_str(), "items");
        assert!(!metadata.view_queries[1].first);
    }

    #[test]
    fn test_extract_from_class_with_content_queries() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @ContentChild(PanelComponent) panel: PanelComponent;
                @ContentChildren(TabComponent) tabs: QueryList<TabComponent>;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let builder = R3DirectiveMetadataBuilder::new(&allocator)
            .name(Ident::from("TestComponent"))
            .r#type(OutputAstBuilder::variable(&allocator, Ident::from("TestComponent")))
            .extract_from_class(&allocator, class.unwrap(), Some(code));

        let metadata = builder.build();
        assert!(metadata.is_some());

        let metadata = metadata.unwrap();
        assert_eq!(metadata.queries.len(), 2);

        // ContentChild has first = true
        assert_eq!(metadata.queries[0].property_name.as_str(), "panel");
        assert!(metadata.queries[0].first);

        // ContentChildren has first = false
        assert_eq!(metadata.queries[1].property_name.as_str(), "tabs");
        assert!(!metadata.queries[1].first);
    }

    #[test]
    fn test_extract_from_class_with_host_bindings() {
        let allocator = Allocator::default();
        let code = r#"
            class TestDirective {
                @HostBinding('class.active') isActive: boolean;
                @HostBinding('attr.role') role: string = 'button';
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let builder = R3DirectiveMetadataBuilder::new(&allocator)
            .name(Ident::from("TestDirective"))
            .r#type(OutputAstBuilder::variable(&allocator, Ident::from("TestDirective")))
            .extract_from_class(&allocator, class.unwrap(), Some(code));

        let metadata = builder.build();
        assert!(metadata.is_some());

        let metadata = metadata.unwrap();
        assert_eq!(metadata.host.properties.len(), 2);

        // Check host bindings - keys are wrapped with brackets
        assert_eq!(metadata.host.properties[0].0.as_str(), "[class.active]");
        assert_eq!(metadata.host.properties[0].1.as_str(), "this.isActive");

        assert_eq!(metadata.host.properties[1].0.as_str(), "[attr.role]");
        assert_eq!(metadata.host.properties[1].1.as_str(), "this.role");
    }

    #[test]
    fn test_extract_from_class_with_host_listeners() {
        let allocator = Allocator::default();
        let code = r#"
            class TestDirective {
                @HostListener('click')
                onClick() {}

                @HostListener('mouseenter')
                onMouseEnter() {}
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let builder = R3DirectiveMetadataBuilder::new(&allocator)
            .name(Ident::from("TestDirective"))
            .r#type(OutputAstBuilder::variable(&allocator, Ident::from("TestDirective")))
            .extract_from_class(&allocator, class.unwrap(), Some(code));

        let metadata = builder.build();
        assert!(metadata.is_some());

        let metadata = metadata.unwrap();
        assert_eq!(metadata.host.listeners.len(), 2);

        // Check host listeners - keys are wrapped with parentheses, method expressions include ()
        assert_eq!(metadata.host.listeners[0].0.as_str(), "(click)");
        assert_eq!(metadata.host.listeners[0].1.as_str(), "onClick()");

        assert_eq!(metadata.host.listeners[1].0.as_str(), "(mouseenter)");
        assert_eq!(metadata.host.listeners[1].1.as_str(), "onMouseEnter()");
    }

    #[test]
    fn test_extract_from_class_with_all_decorator_types() {
        let allocator = Allocator::default();
        let code = r#"
            class TestComponent {
                @Input() inputValue: string;
                @Output() outputEvent = new EventEmitter<string>();
                @ViewChild(ChildComponent) child: ChildComponent;
                @ContentChild('panel') panel: ElementRef;
                @HostBinding('class.active') isActive: boolean;

                @HostListener('click')
                onClick() {}
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let builder = R3DirectiveMetadataBuilder::new(&allocator)
            .name(Ident::from("TestComponent"))
            .r#type(OutputAstBuilder::variable(&allocator, Ident::from("TestComponent")))
            .extract_from_class(&allocator, class.unwrap(), Some(code));

        let metadata = builder.build();
        assert!(metadata.is_some());

        let metadata = metadata.unwrap();

        // Verify all decorator types were extracted
        assert_eq!(metadata.inputs.len(), 1);
        assert_eq!(metadata.outputs.len(), 1);
        assert_eq!(metadata.view_queries.len(), 1);
        assert_eq!(metadata.queries.len(), 1);
        assert_eq!(metadata.host.properties.len(), 1);
        assert_eq!(metadata.host.listeners.len(), 1);
    }

    #[test]
    fn test_extract_from_class_empty_class() {
        let allocator = Allocator::default();
        let code = r#"
            class EmptyDirective {
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        let builder = R3DirectiveMetadataBuilder::new(&allocator)
            .name(Ident::from("EmptyDirective"))
            .r#type(OutputAstBuilder::variable(&allocator, Ident::from("EmptyDirective")))
            .extract_from_class(&allocator, class.unwrap(), Some(code));

        let metadata = builder.build();
        assert!(metadata.is_some());

        let metadata = metadata.unwrap();

        // All collections should be empty
        assert_eq!(metadata.inputs.len(), 0);
        assert_eq!(metadata.outputs.len(), 0);
        assert_eq!(metadata.view_queries.len(), 0);
        assert_eq!(metadata.queries.len(), 0);
        assert_eq!(metadata.host.properties.len(), 0);
        assert_eq!(metadata.host.listeners.len(), 0);
    }

    #[test]
    fn test_extract_from_class_preserves_existing_metadata() {
        let allocator = Allocator::default();
        let code = r#"
            class TestDirective {
                @Input() fromClass: string;
            }
        "#;

        let class = parse_class(&allocator, code);
        assert!(class.is_some());

        // Pre-add an input before extract_from_class
        let builder = R3DirectiveMetadataBuilder::new(&allocator)
            .name(Ident::from("TestDirective"))
            .r#type(OutputAstBuilder::variable(&allocator, Ident::from("TestDirective")))
            .add_input(R3InputMetadata::simple(Ident::from("existingInput")))
            .extract_from_class(&allocator, class.unwrap(), Some(code));

        let metadata = builder.build();
        assert!(metadata.is_some());

        let metadata = metadata.unwrap();

        // Should have both the pre-added input and the extracted one
        assert_eq!(metadata.inputs.len(), 2);
        assert_eq!(metadata.inputs[0].class_property_name.as_str(), "existingInput");
        assert_eq!(metadata.inputs[1].class_property_name.as_str(), "fromClass");
    }

    #[test]
    fn test_safe_property_access() {
        // What Angular's `getSafePropertyAccessString('this', name)` returns.
        for (name, expected) in [
            ("m", "this.m"),
            ("$ok", "this.$ok"),
            ("_x", "this._x"),
            ("$", "this.$"),
            ("class", "this.class"),
            ("true", "this.true"),
            ("this", "this.this"),
            ("my-prop", "this['my-prop']"),
            ("café", "this['café']"),
            ("it's", r"this['it\'s']"),
            (r"a\b", r"this['a\\b']"),
            ("line\nbreak", r"this['line\nbreak']"),
            ("cr\rx", r"this['cr\rx']"),
            ("", "this['']"),
            ("1abc", "this['1abc']"),
            ("a\tb", "this['a\tb']"),
            ("\"q\"", "this['\"q\"']"),
            ("a{{b}}", "this['a{{b}}']"),
        ] {
            assert_eq!(safe_property_access("this", name), expected, "for {name:?}");
        }
    }
}
